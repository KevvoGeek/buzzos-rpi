//! binstall — instalador de BuzzOS
mod ui;

use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use ui::*;

const TARGET: &str = "/mnt/buzzos-target";
/// Primer arranque de la Raspberry Pi (--firstboot): el sistema ya está en la tarjeta y se configura en su sitio
static IN_PLACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn in_place() -> bool { IN_PLACE.load(std::sync::atomic::Ordering::Relaxed) }
/// raíz del sistema que se configura: el disco de destino, o «» (la raíz actual) en el primer arranque
fn tgt() -> &'static str { if in_place() { "" } else { TARGET } }
const DEFAULT_SOURCE: &str = "/run/buzzos/sfs";
const STEPS: usize = 7;

#[derive(Debug, Clone, Default)]
struct Plan {
    disk: String,
    swap_gib: u64,
    hostname: String,
    timezone: String,
    keymap: String,
    locale: String,
    user: String,
    user_pw: String,
    autologin: bool,
    /// archivo con la sesión de Buzzster iniciada en el instalador gráfico
    session: Option<String>,
    /// estadísticas: (código de tienda, nombre, enviar)
    stats: Option<(String, String, bool)>,
    root_pw: String,
    source: String,
    /// true = solo consola (sin escritorio)
    minimal: bool,
    /// modo TV: escritorio con la pantalla de inicio buzz-tv a pantalla completa (entra solo al encender)
    tv: bool,
}

/// Paquetes que se quitan del sistema instalado: el instalador siempre; el escritorio en la instalación mínima
const INSTALLER_PKGS: [&str; 2] = ["buzz-installer", "binstall"];
const DESKTOP_PKGS: [&str; 8] = ["wordcraft", "gridcraft", "deckcraft", "brave-browser", "buzz-rdp", "buzz-desktop", "tela-circle-icon-theme", "fluent-icon-theme"];

fn removal_list(minimal: bool) -> Vec<&'static str> {
    let mut v = INSTALLER_PKGS.to_vec();
    if minimal { v.extend(DESKTOP_PKGS); }
    v
}

/// Tamaño aproximado del sistema instalado (bytes) según el perfil, a partir de los paquetes del origen
/// (escritorio, mínima)
fn profile_sizes(source: &str) -> (u64, u64) {
    let total = Copier::scan(Path::new(source));
    (total.saturating_sub(removed_bytes(source, false)), total.saturating_sub(removed_bytes(source, true)))
}

fn removed_bytes(source: &str, minimal: bool) -> u64 {
    let mut args = vec!["--root".to_string(), source.to_string(), "remove".into(), "--cascade".into(), "--dry-run".into()];
    args.extend(removal_list(minimal).iter().filter(|p| Path::new(source).join("var/lib/bpm/local").join(p).exists()).map(|s| s.to_string()));
    let out = Command::new("bpm").args(&args).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut removed = 0u64;
    for pkg in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let files = fs::read_to_string(Path::new(source).join("var/lib/bpm/local").join(pkg).join("files")).unwrap_or_default();
        for f in files.lines() {
            if let Ok(m) = fs::symlink_metadata(Path::new(source).join(f.trim_end_matches('/'))) { if m.is_file() { removed += m.len(); } }
        }
    }
    removed
}

/// Quita del disco de destino el instalador (y el escritorio si es mínima), con sus dependencias huérfanas
fn remove_packages(p: &Plan) {
    let pkgs: Vec<&str> = removal_list(p.minimal).into_iter().filter(|n| Path::new(&format!("{}/var/lib/bpm/local/{n}", tgt())).exists()).collect();
    if pkgs.is_empty() { return; }
    info(if p.minimal { "quitando el escritorio y el instalador (instalación mínima)" } else { "quitando el instalador del sistema instalado" });
    chroot(&format!("bpm remove --cascade {}", pkgs.join(" ")), None).unwrap_or_else(|e| die(&e));
    if p.minimal {
        // sin escritorio no hace falta el autoarranque gráfico ni las cachés de fuentes/iconos
        let _ = fs::remove_file(format!("{}/etc/profile.d/buzz-session.sh", tgt()));
    }
    ok(if p.minimal { "instalación mínima: solo consola" } else { "instalador retirado del sistema instalado" });
}

#[derive(Debug, Clone)]
struct Disk { dev: String, size: u64, model: String, removable: bool }

fn die(m: &str) -> ! {
    if ui::machine() { println!("@ERROR {}", m.replace('\n', " ")); } else { eprintln!("\n{R}error:{N} {m}"); }
    exit(1)
}

fn sh(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd} {} falló:\n{}", args.join(" "), String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}
fn must(cmd: &str, args: &[&str]) -> String { sh(cmd, args).unwrap_or_else(|e| die(&e)) }

fn chroot(cmd: &str, stdin: Option<&str>) -> Result<(), String> {
    let mut c = if in_place() { let mut c = Command::new("/bin/bash"); c.args(["-c", cmd]); c } else { let mut c = Command::new("chroot"); c.args([TARGET, "/bin/bash", "-c", cmd]); c };
    let mut c = c
        .env_clear().env("PATH", "/usr/bin:/usr/sbin").env("HOME", "/root")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| e.to_string())?;
    if let Some(s) = stdin { c.stdin.take().unwrap().write_all(s.as_bytes()).map_err(|e| e.to_string())?; }
    let out = c.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(format!("chroot '{cmd}': {}", String::from_utf8_lossy(&out.stderr))); }
    Ok(())
}

fn human(n: u64) -> String {
    let u = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 4 { v /= 1024.0; i += 1; }
    format!("{v:.1} {}", u[i])
}

/// Dispositivo que contiene el medio live (para no ofrecerlo como destino)
fn live_disks() -> Vec<String> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    mounts.lines().filter_map(|l| l.split_whitespace().next())
        .filter(|d| d.starts_with("/dev/"))
        .map(|d| d.trim_start_matches("/dev/").to_string()).collect()
}

fn disks() -> Vec<Disk> {
    let live = live_disks();
    let mut v = Vec::new();
    for e in fs::read_dir("/sys/block").into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if ["loop", "ram", "sr", "zram", "fd", "dm-", "md"].iter().any(|p| name.starts_with(p)) { continue; }
        let base = e.path();
        let size = fs::read_to_string(base.join("size")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0) * 512;
        if size < 4 << 30 { continue; }
        if live.iter().any(|l| l.starts_with(&name)) { continue; }
        let model = fs::read_to_string(base.join("device/model")).unwrap_or_default().trim().to_string();
        let removable = fs::read_to_string(base.join("removable")).map(|s| s.trim() == "1").unwrap_or(false);
        v.push(Disk { dev: format!("/dev/{name}"), size, model, removable });
    }
    v.sort_by(|a, b| a.dev.cmp(&b.dev));
    v
}

fn part(disk: &str, n: u32) -> String {
    if disk.chars().last().map(|c| c.is_ascii_digit()).unwrap_or(false) { format!("{disk}p{n}") } else { format!("{disk}{n}") }
}

fn timezones() -> Vec<String> {
    let mut v = Vec::new();
    let base = Path::new("/usr/share/zoneinfo");
    for region in ["Europe", "America", "Africa", "Asia", "Atlantic", "Australia", "Pacific"] {
        for e in fs::read_dir(base.join(region)).into_iter().flatten().flatten() {
            if e.path().is_file() { v.push(format!("{region}/{}", e.file_name().to_string_lossy())); }
        }
    }
    v.sort();
    v
}

// ------------------------------------------------------------------ recogida de datos

fn interactive(source: String) -> Plan {
    let mut p = Plan { source, ..Default::default() };
    header(1, STEPS, "Bienvenida");
    println!("Este asistente instalará {Y}BuzzOS{N} en un disco de este equipo.");
    println!("Firmware detectado: {B}{}{N}\n", if is_uefi() { "UEFI" } else { "BIOS (legacy)" });
    if !confirm("¿Empezar?", true) { exit(0); }

    let (sd, sm) = profile_sizes(&p.source);
    let kinds = [format!("Escritorio BuzzOS (recomendado)  ~{}", human(sd)),
                 format!("Mínima: solo consola (servidores) ~{}", human(sm))];
    p.minimal = choose("Tipo de instalación", &kinds, 0) == 1;

    header(2, STEPS, "Disco de destino");
    let ds = disks();
    if ds.is_empty() { die("no se encontró ningún disco de al menos 4 GiB"); }
    let opts: Vec<String> = ds.iter().map(|d| format!("{:<14} {:>10}  {}{}", d.dev, human(d.size), d.model,
        if d.removable { " (extraíble)" } else { "" })).collect();
    let d = &ds[choose("Elige el disco", &opts, 0)];
    p.disk = d.dev.clone();
    let max_swap = (d.size >> 30) / 4;
    let s = ask(&format!("Tamaño de swap en GiB (0 = sin swap, máx {max_swap})"), "2");
    p.swap_gib = s.parse::<u64>().unwrap_or(2).min(max_swap);

    header(3, STEPS, "Región e idioma");
    let tzs = timezones();
    loop {
        let t = ask("Zona horaria (p. ej. Europe/Madrid, America/Mexico_City; '?' para listar)", "Europe/Madrid");
        if t == "?" { for c in tzs.chunks(4) { println!("  {}", c.iter().map(|z| format!("{z:<28}")).collect::<String>()); } continue; }
        if t == "UTC" || tzs.contains(&t) { p.timezone = t; break; }
        println!("{R}zona desconocida{N}");
    }
    let kms = ["es", "la-latin1", "us", "uk", "fr", "de", "it", "pt-latin1"].map(String::from);
    p.keymap = kms[choose("Distribución de teclado", &kms, 0)].clone();
    let locs = ["es_ES.UTF-8", "es_MX.UTF-8", "en_US.UTF-8", "en_GB.UTF-8", "fr_FR.UTF-8", "de_DE.UTF-8", "it_IT.UTF-8"].map(String::from);
    p.locale = locs[choose("Idioma del sistema", &locs, 0)].clone();

    header(4, STEPS, "Equipo y usuarios");
    loop {
        p.hostname = ask("Nombre del equipo", "buzzos");
        if !p.hostname.is_empty() && p.hostname.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { break; }
        println!("{R}solo letras, números y guiones{N}");
    }
    p.root_pw = password("Contraseña de root");
    loop {
        p.user = ask("Nombre de tu usuario (vacío = ninguno)", "");
        if p.user.is_empty() || (p.user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
            && p.user.chars().next().unwrap().is_ascii_lowercase() && p.user != "root") { break; }
        println!("{R}nombre no válido (minúsculas, empieza por letra){N}");
    }
    if !p.user.is_empty() {
        p.user_pw = password(&format!("Contraseña de {}", p.user));
        p.autologin = !ask("¿Iniciar sesión automáticamente? (S/n)", "s").to_lowercase().starts_with('n');
    }

    header(5, STEPS, "Resumen");
    println!("  Disco          {B}{}{N}  ({})", p.disk, human(d.size));
    println!("  Particiones    bios_grub 1 MiB · EFI 512 MiB{} · raíz ext4 (resto)",
        if p.swap_gib > 0 { format!(" · swap {} GiB", p.swap_gib) } else { String::new() });
    println!("  Tipo           {}", if p.minimal { "mínima (solo consola)" } else { "escritorio BuzzOS" });
    println!("  Equipo         {}", p.hostname);
    println!("  Zona / teclado {} / {}", p.timezone, p.keymap);
    println!("  Idioma         {}", p.locale);
    println!("  Usuario        {}", if p.user.is_empty() { "(solo root)" } else { &p.user });
    println!("\n{R}¡ATENCIÓN!{N} se borrará {B}todo{N} el contenido de {}.", p.disk);
    if line("Escribe BORRAR para continuar: ") != "BORRAR" { println!("cancelado; no se ha modificado nada"); exit(0); }
    p
}

fn from_args(args: &[String], source: String) -> Plan {
    let mut m: HashMap<String, String> = HashMap::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(k) = a.strip_prefix("--") {
            if k == "auto" || k == "reboot" || k == "machine" { continue; }
            m.insert(k.to_string(), it.next().cloned().unwrap_or_else(|| die(&format!("falta valor para --{k}"))));
        }
    }
    let g = |k: &str, d: &str| m.get(k).cloned().unwrap_or(d.to_string());
    let p = Plan {
        session: m.get("buzzster-session").cloned(),
        stats: m.get("stats").map(|v| { let g = |k: &str| m.get(k).map(|t| t.chars().filter(|c| !c.is_control()).take(80).collect()).unwrap_or_default(); (g("shop"), g("shop-name"), v == "1") }),
        disk: if m.contains_key("firstboot") { String::new() } else { m.get("disk").cloned().unwrap_or_else(|| die("--auto requiere --disk")) },
        swap_gib: g("swap", "0").parse().unwrap_or(0),
        hostname: g("hostname", "buzzos"), timezone: g("timezone", "UTC"), keymap: g("keymap", "es"),
        locale: g("locale", "es_ES.UTF-8"), user: g("user", ""), user_pw: g("password", "buzzos"), autologin: g("autologin", "0") == "1", minimal: g("profile", "desktop") == "minimal", tv: g("profile", "desktop") == "tv",
        root_pw: g("root-password", "buzzos"), source,
    };
    if m.contains_key("firstboot") { return p; }
    if !Path::new(&p.disk).exists() { die(&format!("{} no existe", p.disk)); }
    let short = p.disk.trim_start_matches("/dev/");
    if live_disks().iter().any(|l| l.starts_with(short)) {
        die(&format!("{} está en uso (montado o es el medio live); no se instalará encima", p.disk));
    }
    p
}

fn is_uefi() -> bool { Path::new("/sys/firmware/efi").exists() }

// ------------------------------------------------------------------ instalación

fn partition(p: &Plan) -> (String, String, Option<String>) {
    info(&format!("particionando {}", p.disk));
    let _ = Command::new("swapoff").arg("-a").status();
    for e in fs::read_to_string("/proc/mounts").unwrap_or_default().lines() {
        let dev = e.split_whitespace().next().unwrap_or("");
        if dev.starts_with(&p.disk) { let _ = sh("umount", &["-l", dev]); }
    }
    let _ = sh("wipefs", &["-a", &p.disk]);
    let mut script = String::from("label: gpt\n");
    script += "size=1MiB, type=21686148-6449-6E6F-744E-656564454649, name=\"bios_grub\"\n";
    script += "size=512MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name=\"EFI\"\n";
    if p.swap_gib > 0 { script += &format!("size={}GiB, type=0657FD6D-A4AB-43C4-84E5-0933C84B4F4F, name=\"swap\"\n", p.swap_gib); }
    script += "type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name=\"BuzzOS\"\n";
    let mut c = Command::new("sfdisk").args(["--wipe", "always", "-q", &p.disk])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap_or_else(|e| die(&e.to_string()));
    c.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    if !out.status.success() { die(&format!("sfdisk: {}", String::from_utf8_lossy(&out.stderr))); }
    let _ = sh("udevadm", &["settle"]);
    let (efi, swap, root) = if p.swap_gib > 0 {
        (part(&p.disk, 2), Some(part(&p.disk, 3)), part(&p.disk, 4))
    } else { (part(&p.disk, 2), None, part(&p.disk, 3)) };
    for _ in 0..50 { if Path::new(&root).exists() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    if !Path::new(&root).exists() { die(&format!("{root} no apareció tras particionar")); }
    ok("tabla GPT creada");

    info("creando sistemas de archivos");
    must("mkfs.vfat", &["-F", "32", "-n", "EFI", &efi]);
    if let Some(s) = &swap { must("mkswap", &["-L", "swap", s]); }
    must("mkfs.ext4", &["-q", "-F", "-L", "BuzzOS", &root]);
    ok("ext4, FAT32 y swap listos");
    (root, efi, swap)
}

/// Copia de árbol preservando permisos, propietarios, enlaces duros, simbólicos y nodos
struct Copier { total: u64, done: u64, last: std::time::Instant, links: HashMap<(u64, u64), PathBuf> }

fn cstr(p: &Path) -> CString { CString::new(p.as_os_str().as_bytes()).unwrap() }

impl Copier {
    fn scan(p: &Path) -> u64 {
        let mut t = 0;
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                if let Ok(m) = e.path().symlink_metadata() {
                    t += if m.is_dir() { Copier::scan(&e.path()) } else { m.len().max(1) };
                }
            }
        }
        t
    }

    fn meta(&self, dst: &Path, m: &fs::Metadata, link: bool) {
        let c = cstr(dst);
        unsafe {
            libc::lchown(c.as_ptr(), m.uid(), m.gid());
            if !link { libc::chmod(c.as_ptr(), m.mode() & 0o7777); }
            let ts = [libc::timespec { tv_sec: m.atime(), tv_nsec: m.atime_nsec() }, libc::timespec { tv_sec: m.mtime(), tv_nsec: m.mtime_nsec() }];
            libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), libc::AT_SYMLINK_NOFOLLOW);
        }
    }

    fn copy(&mut self, src: &Path, dst: &Path) -> std::io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(src)?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let (s, d) = (e.path(), dst.join(e.file_name()));
            let m = s.symlink_metadata()?;
            let ft = m.file_type();
            if ft.is_dir() {
                if !d.exists() { fs::create_dir(&d)?; }
                self.copy(&s, &d)?;
                self.meta(&d, &m, false);
                continue;
            }
            if m.nlink() > 1 && !ft.is_symlink() {
                if let Some(first) = self.links.get(&(m.dev(), m.ino())) {
                    fs::hard_link(first, &d)?;
                    self.tick(m.len().max(1));
                    continue;
                }
                self.links.insert((m.dev(), m.ino()), d.clone());
            }
            if ft.is_symlink() {
                std::os::unix::fs::symlink(fs::read_link(&s)?, &d)?;
                self.meta(&d, &m, true);
            } else if ft.is_file() {
                let mut i = fs::File::open(&s)?;
                let mut o = fs::File::create(&d)?;
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    let n = i.read(&mut buf)?;
                    if n == 0 { break; }
                    o.write_all(&buf[..n])?;
                    self.tick(n as u64);
                }
                drop(o);
                self.meta(&d, &m, false);
                continue;
            } else {
                // dispositivos, fifos, sockets
                let c = cstr(&d);
                unsafe { libc::mknod(c.as_ptr(), m.mode(), m.rdev()); }
                self.meta(&d, &m, false);
            }
            self.tick(m.len().max(1));
        }
        Ok(())
    }

    fn tick(&mut self, n: u64) {
        self.done += n;
        if self.last.elapsed().as_millis() > 150 {
            self.last = std::time::Instant::now();
            progress(self.done, self.total, &format!("{} / {}", human(self.done), human(self.total)));
        }
    }
}

fn mount_target(root: &str) {
    fs::create_dir_all(TARGET).unwrap();
    must("mount", &[root, TARGET]);
    fs::create_dir_all(format!("{TARGET}/boot/efi")).unwrap();
}

fn bind_virtual(on: bool) {
    let list = ["dev", "dev/pts", "proc", "sys", "run"];
    if on {
        for d in list {
            let t = format!("{TARGET}/{d}");
            let _ = fs::create_dir_all(&t);
            let _ = sh("mount", &["--bind", &format!("/{d}"), &t]);
        }
        if Path::new("/sys/firmware/efi/efivars").exists() {
            let _ = sh("mount", &["--bind", "/sys/firmware/efi/efivars", &format!("{TARGET}/sys/firmware/efi/efivars")]);
        }
    } else {
        let _ = sh("umount", &[&format!("{TARGET}/sys/firmware/efi/efivars")]);
        for d in list.iter().rev() { let _ = sh("umount", &["-l", &format!("{TARGET}/{d}")]); }
    }
}

fn blkid(dev: &str, tag: &str) -> String { must("blkid", &["-s", tag, "-o", "value", dev]).trim().to_string() }

/// parts = (raíz, EFI, swap) del disco nuevo; None en el primer arranque de la Pi (su fstab ya es el bueno)
fn configure(p: &Plan, parts: Option<(&str, &str, &Option<String>)>) {
    let t = |f: &str| format!("{}/{f}", tgt());
    if let Some((root, efi, swap)) = parts {
    let ruuid = blkid(root, "UUID");
    let euuid = blkid(efi, "UUID");
    let mut fstab = format!("# /etc/fstab — generado por binstall\n# <fs>  <punto>  <tipo>  <opciones>  <dump>  <fsck>\nUUID={ruuid}  /          ext4  defaults,noatime  1 1\nUUID={euuid}  /boot/efi  vfat  umask=0077        0 2\n");
    if let Some(s) = swap { fstab += &format!("UUID={}  swap       swap  pri=1             0 0\n", blkid(s, "UUID")); }
    // sistemas de archivos virtuales: los scripts de arranque de LFS (mountvirtfs) los montan desde aquí
    fstab += "\n# sistemas de archivos virtuales\nproc      /proc          proc      nosuid,noexec,nodev  0 0\nsysfs     /sys           sysfs     nosuid,noexec,nodev  0 0\ndevpts    /dev/pts       devpts    gid=5,mode=620       0 0\ntmpfs     /run           tmpfs     defaults             0 0\ndevtmpfs  /dev           devtmpfs  mode=0755,nosuid     0 0\ntmpfs     /dev/shm       tmpfs     nosuid,nodev         0 0\ncgroup2   /sys/fs/cgroup cgroup2   nosuid,noexec,nodev  0 0\n";
    fs::write(t("etc/fstab"), fstab).unwrap();
    }
    fs::write(t("etc/hostname"), format!("{}\n", p.hostname)).unwrap();
    fs::write(t("etc/hosts"), format!("127.0.0.1 localhost\n127.0.1.1 {0}.localdomain {0}\n::1       localhost ip6-localhost ip6-loopback\n", p.hostname)).unwrap();
    let _ = fs::remove_file(t("etc/localtime"));
    std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{}", p.timezone), t("etc/localtime")).unwrap();
    fs::write(t("etc/locale.conf"), format!("LANG={}\n", p.locale)).unwrap();
    let console = fs::read_to_string(t("etc/sysconfig/console")).unwrap_or_default();
    let console: String = console.lines().filter(|l| !l.starts_with("KEYMAP=")).map(|l| format!("{l}\n")).collect();
    fs::write(t("etc/sysconfig/console"), format!("{console}KEYMAP=\"{}\"\n", p.keymap)).unwrap();
    ok("fstab, red, hora, idioma y teclado configurados");

    if let Some((shop, name, send)) = &p.stats {
        let _ = fs::write(t("etc/buzzster-instalacion"), format!("# lo usa buzz-cloud para contar instalaciones; se apaga en Configuración > Cuentas\nid={}\ntienda={shop}\nnombre={name}\nvirtual={}\nenviar={}\n", hardware(), is_virtual() as u8, *send as u8));
    }

    chroot("chpasswd", Some(&format!("root:{}\n", p.root_pw))).unwrap_or_else(|e| die(&e));
    if !p.user.is_empty() {
        chroot(&format!("useradd -m -G wheel,audio,video,input,cdrom -s /bin/bash {}", p.user), None).unwrap_or_else(|e| die(&e));
        chroot("chpasswd", Some(&format!("{}:{}\n", p.user, p.user_pw))).unwrap_or_else(|e| die(&e));
        if let Some(f) = &p.session {
            // que falle la cuenta no estropea la instalación: se puede entrar después desde Configuración
            let r = (|| -> std::io::Result<()> {
                use std::{io::Write, os::unix::fs::OpenOptionsExt};
                let d = fs::read(f)?; let dir = t(&format!("home/{}/.local/share/buzzster", p.user)); fs::create_dir_all(&dir)?;
                fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(format!("{dir}/sesion"))?.write_all(&d)
            })();
            let own = chroot(&format!("chmod 700 /home/{0}/.local /home/{0}/.local/share /home/{0}/.local/share/buzzster && chown -R {0}: /home/{0}/.local", p.user), None);
            if r.is_ok() && own.is_ok() { ok("cuenta de Buzzster lista"); } else { info("no se pudo guardar la sesión de Buzzster: inicia sesión desde Configuración"); }
        }
        // con la pantalla de inicio buzz-dm el inicio automático va en su configuración
        // (si luego se quita el escritorio, su script lo pasa a agetty)
        let auto = if p.autologin { p.user.as_str() } else { "" };
        let _ = fs::write(t("etc/buzz-dm.conf"), format!("# buzz-dm: inicio de sesión de BuzzOS\n# autologin=USUARIO entra solo al arrancar (al cerrar sesión se pide contraseña)\nautologin={auto}\n"));
        if p.tv {
            // modo TV: buzz-session arranca el shell sin barra y con buzz-tv delante
            let _ = fs::write(t("etc/buzzos-tv"), "# modo TV de BuzzOS (en la Raspberry Pi es el único modo)\n");
            ok("modo TV activado");
        }
        if p.autologin {
            // tty1 entra sola con el usuario y /etc/profile.d/buzz-session.sh abre el escritorio
            let it = fs::read_to_string(t("etc/inittab")).unwrap_or_default();
            let it = it.replace("/sbin/agetty --noclear tty1 9600", &format!("/sbin/agetty --noclear --autologin {} tty1 9600", p.user));
            fs::write(t("etc/inittab"), it).unwrap();
            ok(&format!("inicio de sesión automático para {}", p.user));
        }
        ok(&format!("usuario {} creado (grupo wheel)", p.user));
    }
    ok("contraseña de root establecida");
}

fn bootloader(p: &Plan, root: &str) {
    info("instalando GRUB (BIOS + UEFI)");
    chroot(&format!("grub-install --target=i386-pc {}", p.disk), None).unwrap_or_else(|e| die(&e));
    chroot("grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable --no-nvram", None).unwrap_or_else(|e| die(&e));
    if Path::new(&format!("{TARGET}/usr/lib/grub/i386-efi")).exists() {
        let _ = chroot("grub-install --target=i386-efi --efi-directory=/boot/efi --removable --no-nvram", None);
    }
    let puuid = blkid(root, "PARTUUID");
    let fsuuid = blkid(root, "UUID");
    let kernel = fs::read_dir(format!("{TARGET}/boot")).unwrap().flatten()
        .map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.starts_with("vmlinuz"))
        .unwrap_or_else(|| die("no hay kernel en /boot"));
    let opts = format!("root=PARTUUID={puuid} ro quiet splash loglevel=3");
    let cfg = format!(r#"# /boot/grub/grub.cfg — generado por binstall
# (en UEFI arranca primero buzzboot; GRUB queda para el arranque BIOS y como «modo avanzado»)
set default=0
set timeout=5
insmod part_gpt
insmod ext2
insmod all_video
insmod png
search --no-floppy --fs-uuid --set=root {fsuuid}
set gfxmode=auto
set gfxpayload=keep
insmod gfxterm
terminal_output gfxterm
if [ -f /boot/grub/themes/buzzos/theme.txt ] ; then
  loadfont /boot/grub/themes/buzzos/inter-14.pf2
  loadfont /boot/grub/themes/buzzos/inter-20.pf2
  loadfont /boot/grub/themes/buzzos/inter-32.pf2
  set theme=/boot/grub/themes/buzzos/theme.txt
  export theme
else
  loadfont /usr/share/grub/unicode.pf2
fi

# entradas de los kernels: las mantiene buzzboot-update al actualizar
if [ -f /boot/grub/kernels.cfg ] ; then
  source /boot/grub/kernels.cfg
else
  menuentry "BuzzOS" --class buzzos {{
    linux /boot/{kernel} {opts}
  }}
fi
if [ "$grub_platform" = "efi" ] ; then
  menuentry "Configuración del firmware UEFI" --class power {{
    fwsetup
  }}
fi
menuentry "Reiniciar" --class power {{
  reboot
}}
menuentry "Apagar el equipo" --class power {{
  halt
}}
"#);
    fs::write(format!("{TARGET}/boot/grub/grub.cfg"), cfg).unwrap();
    // buzzboot: gestor de arranque UEFI de BuzzOS (pasa a ser \EFI\BOOT\BOOTX64.EFI; GRUB queda detrás)
    if Path::new(&format!("{TARGET}/usr/sbin/buzzboot-update")).exists() {
        let _ = fs::create_dir_all(format!("{TARGET}/etc/buzzboot"));
        fs::write(format!("{TARGET}/etc/buzzboot/options"), format!("{opts}\n")).unwrap();
        match chroot("buzzboot-update", None) {
            Ok(()) => ok("buzzboot instalado (arranque UEFI)"),
            Err(e) => info(&format!("buzzboot no se pudo instalar ({e}); se arrancará con GRUB")),
        }
    }
    ok("GRUB instalado");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("binstall — instalador de BuzzOS\n\nuso: binstall                 (asistente interactivo)\n      binstall --auto --disk /dev/sdX [--hostname H] [--user U --password P]\n               [--root-password P] [--timezone Z] [--keymap K] [--locale L]\n               [--swap GiB] [--source DIR] [--reboot]");
        return;
    }
    if args.iter().any(|a| a == "--machine") { ui::MACHINE.store(true, std::sync::atomic::Ordering::Relaxed); }
    // consultas para el instalador gráfico (no requieren root)
    if args.iter().any(|a| a == "--list-disks") {
        for d in disks() { println!("{}\t{}\t{}\t{}", d.dev, d.size, if d.model.is_empty() { "Disco" } else { &d.model }, d.removable as u8); }
        return;
    }
    if args.iter().any(|a| a == "--list-timezones") { println!("UTC"); for t in timezones() { println!("{t}"); } return; }
    if args.iter().any(|a| a == "--profile-sizes") {
        // para el instalador gráfico: tamaño aproximado de cada tipo de instalación
        let source = args.windows(2).find(|w| w[0] == "--source").map(|w| w[1].clone())
            .unwrap_or_else(|| std::env::var("BINSTALL_SOURCE").unwrap_or(DEFAULT_SOURCE.into()));
        let (d, m) = profile_sizes(&source);
        println!("desktop\t{d}\nminimal\t{m}");
        return;
    }
    if args.iter().any(|a| a == "--firmware") { println!("{}", if is_uefi() { "UEFI" } else { "BIOS" }); return; }
    if unsafe { libc::geteuid() } != 0 { die("ejecuta el instalador como root"); }
    if args.iter().any(|a| a == "--firstboot") { firstboot(&args); return; }
    let source = args.windows(2).find(|w| w[0] == "--source").map(|w| w[1].clone())
        .unwrap_or_else(|| std::env::var("BINSTALL_SOURCE").unwrap_or(DEFAULT_SOURCE.into()));
    if !Path::new(&source).join("usr/bin").exists() { die(&format!("origen de instalación no válido: {source}")); }
    let auto = args.iter().any(|a| a == "--auto");
    let p = if auto { from_args(&args, source) } else { interactive(source) };

    header(6, STEPS, "Instalando");
    let (root, efi, swap) = partition(&p);
    mount_target(&root);
    info("calculando tamaño del sistema");
    progress(0, 1, "preparando la copia");
    let mut c = Copier { total: Copier::scan(Path::new(&p.source)), done: 0, last: std::time::Instant::now(), links: HashMap::new() };
    c.copy(Path::new(&p.source), Path::new(TARGET)).unwrap_or_else(|e| die(&format!("copiando el sistema: {e}")));
    progress(c.total, c.total, "completado");
    println!();
    must("mount", &[&efi, &format!("{TARGET}/boot/efi")]);
    let _ = fs::set_permissions(format!("{TARGET}/tmp"), fs::Permissions::from_mode(0o1777));
    ok(&format!("sistema copiado ({})", human(c.total)));

    header(7, STEPS, "Configuración final");
    bind_virtual(true);
    configure(&p, Some((&root, &efi, &swap)));
    remove_packages(&p);
    bootloader(&p, &root);
    bind_virtual(false);
    let _ = sh("sync", &[]);
    let _ = sh("umount", &[&format!("{TARGET}/boot/efi")]);
    let _ = sh("umount", &[TARGET]);
    if ui::machine() { println!("@DONE"); return; }
    println!("\n{G}¡BuzzOS está instalado!{N} Retira el medio de instalación y reinicia.");
    if args.iter().any(|a| a == "--reboot") || (!auto && confirm("¿Reiniciar ahora?", true)) {
        let _ = Command::new("reboot").status();
    }
}

/// Primer arranque de la Raspberry Pi: usuario, idioma y modo TV sobre el sistema de la tarjeta.
/// La partición raíz ya la agrandó el script de arranque pi-firstboot.
fn firstboot(args: &[String]) {
    if !Path::new("/etc/buzzos-firstboot").exists() { die("este sistema ya está configurado (falta /etc/buzzos-firstboot)"); }
    IN_PLACE.store(true, std::sync::atomic::Ordering::Relaxed);
    let p = if args.iter().any(|a| a == "--auto") { from_args(args, "/".into()) } else { firstboot_questions() };
    if ui::machine() { header(7, STEPS, "Configuración") } else { header(4, 4, "Configuración") }
    // la sesión del asistente entraba sola como root en tty1: eso se deshace aquí
    let it = fs::read_to_string("/etc/inittab").unwrap_or_default();
    let _ = fs::write("/etc/inittab", it.replace("/sbin/agetty --noclear --autologin root tty1 9600", "/sbin/agetty --noclear tty1 9600")
        .replace("/sbin/agetty -L --autologin root 115200", "/sbin/agetty -L 115200"));   // y por el puerto serie se pide contraseña
    configure(&p, None);
    remove_packages(&p);
    // si había escritorio, buzz-desktop deja buzz-dm en tty1 al instalarse; con la mínima, vuelve agetty
    if p.minimal {
        let it = fs::read_to_string("/etc/inittab").unwrap_or_default();
        let it: String = it.lines().map(|l| if l.starts_with("1:2345:respawn:") { format!("1:2345:respawn:/sbin/agetty --noclear{} tty1 9600\n", if p.autologin && !p.user.is_empty() { format!(" --autologin {}", p.user) } else { String::new() }) } else { format!("{l}\n") }).collect();
        let _ = fs::write("/etc/inittab", it);
    }
    for f in ["/etc/buzzos-firstboot", "/etc/buzzos-live"] { let _ = fs::remove_file(f); }
    let _ = sh("sync", &[]);
    ok("BuzzOS está listo");
    if ui::machine() { println!("@DONE"); } else { println!("\nReinicia para entrar en el modo TV: escribe {Y}reboot{N}"); }
}

/// Primer arranque sin pantalla gráfica (o por el puerto serie): las mismas preguntas, en texto
fn firstboot_questions() -> Plan {
    let mut p = Plan { source: "/".into(), ..Default::default() };
    header(1, 4, "Bienvenida");
    println!("Vamos a preparar {Y}BuzzOS{N} en esta Raspberry Pi.\n");
    // en la Raspberry Pi solo existe el modo TV
    p.tv = true; p.autologin = true;
    header(2, 4, "Región e idioma");
    let tzs = timezones();
    loop {
        let t = ask("Zona horaria (p. ej. Europe/Madrid, America/Mexico_City; '?' para listar)", "Europe/Madrid");
        if t == "?" { for c in tzs.chunks(4) { println!("  {}", c.iter().map(|z| format!("{z:<28}")).collect::<String>()); } continue; }
        if t == "UTC" || tzs.contains(&t) { p.timezone = t; break; }
        println!("{R}zona desconocida{N}");
    }
    let kms = ["es", "la-latin1", "us", "uk", "fr", "de", "it", "pt-latin1"].map(String::from);
    p.keymap = kms[choose("Distribución de teclado", &kms, 0)].clone();
    let locs = ["es_ES.UTF-8", "es_MX.UTF-8", "en_US.UTF-8", "en_GB.UTF-8", "fr_FR.UTF-8", "de_DE.UTF-8", "it_IT.UTF-8"].map(String::from);
    p.locale = locs[choose("Idioma del sistema", &locs, 0)].clone();
    header(3, 4, "Equipo y usuarios");
    loop {
        p.hostname = ask("Nombre del equipo", "buzzos-pi");
        if !p.hostname.is_empty() && p.hostname.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { break; }
        println!("{R}solo letras, números y guiones{N}");
    }
    p.root_pw = password("Contraseña de root");
    loop {
        p.user = ask("Nombre de tu usuario", "");
        if !p.user.is_empty() && p.user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
            && p.user.chars().next().unwrap().is_ascii_lowercase() && p.user != "root" { break; }
        println!("{R}nombre no válido (minúsculas, empieza por letra){N}");
    }
    p.user_pw = password(&format!("Contraseña de {}", p.user));
    p
}

/// Resumen del hardware: el mismo al reinstalar, y de él no se pueden sacar los números de serie que lo forman
fn hardware() -> String {
    use sha2::Digest;
    let r = |p: String| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let mut v: Vec<String> = ["product_uuid", "board_serial", "product_serial", "board_name"].iter().map(|f| r(format!("/sys/class/dmi/id/{f}"))).collect();
    // hay placas con números de serie de relleno, iguales en todas: la tarjeta de red de la placa las distingue
    let mut n: Vec<String> = fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| fs::canonicalize(p.join("device")).is_ok_and(|d| { let d = d.to_string_lossy(); d.contains("/pci") && !d.contains("/usb") })).map(|p| r(p.join("address").display().to_string())).collect();
    n.sort(); v.extend(n.into_iter().take(1));
    sha2::Sha256::digest(format!("buzzos/instalacion|{}", v.join("|"))).iter().map(|b| format!("{b:02x}")).collect()
}
fn is_virtual() -> bool {
    fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines().any(|l| l.starts_with("flags") && l.split_whitespace().any(|f| f == "hypervisor"))
}

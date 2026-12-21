//! Discos externos y móviles para el panel del Explorador. Los discos los monta badmin; los móviles, aft-mtp-mount (MTP) sin ser root.
use std::{fs, path::{Path, PathBuf}, process::Command};

#[derive(Clone, PartialEq, Debug)]
pub struct Drive { pub id: String, pub name: String, pub phone: bool, pub at: Option<PathBuf>, pub size: u64 }

fn read(p: impl AsRef<Path>) -> String { fs::read_to_string(p).unwrap_or_default().trim().to_string() }

fn unescape(s: &str, pre: &[u8], radix: u32, n: usize) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let d = b[i..].starts_with(pre).then(|| b.get(i + pre.len()..i + pre.len() + n)).flatten().and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, radix).ok());
        match d { Some(v) => { out.push(v); i += pre.len() + n; } None => { out.push(b[i]); i += 1; } }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// (número de dispositivo, carpeta). Por número: la raíz figura como «/dev/root» y no por su nombre
fn mounts() -> Vec<(String, PathBuf)> {
    read("/proc/self/mountinfo").lines().filter_map(|l| { let f: Vec<_> = l.split(' ').collect(); Some((f.get(2)?.to_string(), unescape(f.get(4)?, b"\\", 8, 3).into())) }).collect()
}
fn phone_dir(id: &str) -> Option<PathBuf> { std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("mtp").join(id)) }

pub fn list() -> Vec<Drive> {
    let (m, swaps) = (mounts(), read("/proc/swaps"));
    let mut v = vec![];
    for e in fs::read_dir("/sys/class/block").into_iter().flatten().flatten() {
        let (n, p) = (e.file_name().to_string_lossy().into_owned(), e.path());
        if ["loop", "ram", "zram", "dm-", "md"].iter().any(|x| n.starts_with(x)) { continue; }
        // lo que averiguó udev al conectarlo: formato y etiqueta
        let u = read(format!("/run/udev/data/b{}", read(p.join("dev"))));
        let get = |k: &str| u.lines().find_map(|l| l.strip_prefix("E:")?.strip_prefix(k)?.strip_prefix('=')).map(|s| unescape(s, b"\\x", 16, 2));
        let Some(fs_) = get("ID_FS_TYPE") else { continue };
        if !["vfat", "exfat", "ntfs", "ext2", "ext3", "ext4", "iso9660", "BitLocker", "crypto_LUKS"].contains(&fs_.as_str()) { continue; }
        let dev = format!("/dev/{n}");
        let num = read(p.join("dev"));
        let used: Vec<&PathBuf> = m.iter().filter(|x| x.0 == num).map(|x| &x.1).collect();
        let at = used.iter().find(|a| !a.starts_with("/run/media")).or(used.first()).map(|a| a.to_path_buf());
        // ni el sistema ni su intercambio ni la partición de arranque
        if at.as_ref().is_some_and(|a| !a.starts_with("/run/media")) || swaps.lines().any(|l| l.starts_with(&format!("{dev} "))) { continue; }
        if get("ID_PART_ENTRY_TYPE").is_some_and(|t| ["c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "e3c9e316-0b5c-4db8-817d-f92df00215ae", "0xef"].contains(&t.as_str())) { continue; }
        let size = read(p.join("size")).parse::<u64>().unwrap_or(0) * 512;
        if size == 0 { continue; }
        let name = get("ID_FS_LABEL_ENC").or_else(|| get("ID_FS_LABEL")).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).unwrap_or_else(|| format!("Disco de {}", crate::human(size)));
        v.push(Drive { id: dev, name, phone: false, at, size });
    }
    if Path::new("/usr/bin/aft-mtp-mount").exists() {
        for e in fs::read_dir("/sys/bus/usb/devices").into_iter().flatten().flatten() {
            let (n, p) = (e.file_name().to_string_lossy().into_owned(), e.path());
            let Some((dev, _)) = n.split_once(':') else { continue };
            // interfaz de imagen/MTP (06/01/01), o la de fabricante que se llama «MTP»
            let mtp = (read(p.join("bInterfaceClass")), read(p.join("bInterfaceSubClass"))) == ("06".into(), "01".into()) || read(p.join("interface")).contains("MTP");
            if !mtp || v.iter().any(|d: &Drive| d.id == dev) { continue; }
            let d = Path::new("/sys/bus/usb/devices").join(dev);
            let name = Some(read(d.join("product"))).filter(|s| !s.is_empty()).unwrap_or_else(|| "Móvil".into());
            let at = phone_dir(dev).filter(|a| m.iter().any(|x| x.1 == *a));
            v.push(Drive { id: dev.into(), name, phone: true, at, size: 0 });
        }
    }
    for (name, dir) in shares() { v.push(Drive { id: format!("smb:{}", dir.display()), name, phone: false, at: Some(dir), size: 0 }); }
    v.sort_by(|a, b| (a.phone, &a.name, &a.id).cmp(&(b.phone, &b.name, &b.id)));
    v
}

fn out(c: &mut Command) -> Result<String, String> {
    let o = c.output().map_err(|e| e.to_string())?;
    if o.status.success() { return Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()); }
    let e = String::from_utf8_lossy(&o.stderr);
    Err(e.lines().last().unwrap_or("error").trim_start_matches("badmin: ").to_string())
}

/// Lo abre si hace falta y devuelve su carpeta. Puede tardar: fuera del hilo de la ventana
pub fn open(d: &Drive) -> Result<PathBuf, String> {
    if let Some(a) = &d.at { return Ok(a.clone()); }
    if !d.phone { return out(Command::new("badmin").args(["mount", &d.id])).map(PathBuf::from); }
    let dir = phone_dir(&d.id).ok_or("no hay XDG_RUNTIME_DIR")?;
    // si se desconectó sin expulsar queda un montaje muerto
    let _ = Command::new("fusermount3").args(["-u", "-z", "-q"]).arg(&dir).output();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let fail = "No se puede abrir el móvil. Desbloquéalo y, en el aviso de USB, elige «Transferencia de archivos».";
    // la salida se descarta: el programa sigue de fondo con ella abierta y esperar a leerla no acabaría nunca
    let ok = Command::new("aft-mtp-mount").arg(&dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map_err(|e| e.to_string())?.success();
    if !ok { return Err(fail.into()); }
    if fs::read_dir(&dir).map(|mut r| r.next().is_none()).unwrap_or(true) { let _ = out(Command::new("fusermount3").arg("-u").arg(&dir)); return Err(fail.into()); }
    Ok(dir)
}

pub fn eject(d: &Drive) -> Result<(), String> {
    if let Some(dir) = d.id.strip_prefix("smb:") { return admin(&["smb-umount", dir], "").map(|_| ()); }
    if !d.phone { return out(Command::new("badmin").args(["umount", &d.id])).map(|_| ()); }
    let dir = phone_dir(&d.id).ok_or("no hay XDG_RUNTIME_DIR")?;
    out(Command::new("fusermount3").arg("-u").arg(&dir)).map_err(|_| "Hay archivos del móvil abiertos: cierra los programas que los usan.".to_string())?;
    let _ = fs::remove_dir(&dir);
    Ok(())
}

/// Texto sin los colores de terminal («ESC[1;31m»)
pub fn plain(t: &str) -> String {
    let (mut o, mut it) = (String::new(), t.chars().peekable());
    while let Some(c) = it.next() {
        if c != '\x1b' { o.push(c); continue; }
        if it.next_if_eq(&'[').is_some() { for c in it.by_ref() { if ('@'..='~').contains(&c) { break; } } }
    }
    o
}
#[test]
fn sin_colores() { assert_eq!(plain("\x1b[1;31merror:\x1b[0m no hay red"), "error: no hay red"); }

/// Orden de administrador con `badmin`; `input` va por su entrada (contraseñas: nunca en la línea de órdenes, que la ven todos)
pub fn admin(args: &[&str], input: &str) -> Result<String, String> {
    use std::{io::Write, process::Stdio};
    let mut c = Command::new("badmin").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| if e.kind() == std::io::ErrorKind::PermissionDenied { "Hace falta una cuenta de administrador.".to_string() } else { e.to_string() })?;
    if let Some(mut i) = c.stdin.take() { let _ = i.write_all(input.as_bytes()); }
    let o = c.wait_with_output().map_err(|e| e.to_string())?; if o.status.success() { return Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()); }
    let e = plain(&String::from_utf8_lossy(&o.stderr)); let e = e.lines().last().unwrap_or("error").trim_start_matches("badmin: ").trim_start_matches("error: "); let mut k = e.chars(); Err(k.next().map(|f| f.to_uppercase().collect::<String>() + k.as_str()).unwrap_or_default())
}

#[derive(Clone, PartialEq, Debug)]
pub struct UsbDisk { pub dev: String, pub name: String, pub size: u64 }
/// Discos USB enteros en los que se puede grabar (badmin lo vuelve a comprobar)
pub fn usb_disks() -> Vec<UsbDisk> {
    let m = mounts(); let mut v = vec![];
    for e in fs::read_dir("/sys/block").into_iter().flatten().flatten() {
        let (n, p) = (e.file_name().to_string_lossy().into_owned(), e.path()); let size = read(p.join("size")).parse::<u64>().unwrap_or(0) * 512;
        if size == 0 || read(p.join("ro")) == "1" || !fs::canonicalize(&p).is_ok_and(|c| c.components().any(|c| c.as_os_str().to_string_lossy().starts_with("usb"))) { continue; }
        let nums: Vec<String> = std::iter::once(read(p.join("dev"))).chain(fs::read_dir(&p).into_iter().flatten().flatten().filter(|e| e.path().join("partition").exists()).map(|e| read(e.path().join("dev")))).collect();
        if m.iter().any(|x| nums.contains(&x.0) && !x.1.starts_with("/run/media")) { continue; }
        let name = format!("{} {}", read(p.join("device/vendor")), read(p.join("device/model"))); v.push(UsbDisk { dev: format!("/dev/{n}"), name: if name.trim().is_empty() { "Disco USB".into() } else { name.trim().into() }, size });
    } v.sort_by(|a, b| a.dev.cmp(&b.dev)); v
}

/// Carpetas de red abiertas: (nombre, carpeta)
pub fn shares() -> Vec<(String, PathBuf)> { read("/proc/self/mountinfo").lines().filter_map(|l| { let (a, b) = l.split_once(" - ")?; if b.split(' ').next()? != "cifs" { return None; } let d: PathBuf = unescape(a.split(' ').nth(4)?, b"\\", 8, 3).into(); Some((d.file_name()?.to_string_lossy().into_owned(), d)) }).collect() }
/// «\\equipo\carpeta\sub», «//equipo/carpeta» o «smb://equipo/carpeta» → (equipo, carpeta, resto)
pub fn unc(s: &str) -> Option<(String, String, String)> { let s = s.trim().replace('\\', "/"); let r = s.strip_prefix("smb://").or_else(|| s.strip_prefix("//"))?; let mut p = r.splitn(3, '/'); let h = p.next()?.to_string(); if h.is_empty() { return None; } Some((h, p.next().unwrap_or("").into(), p.next().unwrap_or("").trim_matches('/').into())) }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn rutas_de_red() { let t = |s| unc(s).map(|(a, b, c)| format!("{a}|{b}|{c}")); assert_eq!(t(r"\\PC-ANA\Fotos\2026\x").as_deref(), Some("PC-ANA|Fotos|2026/x")); assert_eq!(t("smb://10.0.0.2/a b").as_deref(), Some("10.0.0.2|a b|")); assert_eq!(t("//pc").as_deref(), Some("pc||")); assert_eq!(t("/etc"), None); assert_eq!(t("//"), None); }
}

//! Puntos de restauración: antes de cada cambio de paquetes se guarda lo que va a cambiar, para poder volver atrás.
//!
//! /var/lib/bpm/undo/N/  meta.toml · files/ (lo que había, con enlaces duros) · local/ (fichas de los paquetes)
//! /var/lib/bpm/undo.titulo   texto para el menú de arranque (buzzboot-update añade la entrada si existe)
//! /var/lib/bpm/rescue        copia de este bpm: el menú lo arranca como init, sin depender de nada más del sistema
//!
//! Los enlaces duros son seguros porque bpm nunca escribe encima de un archivo: crea otro y lo renombra. Lo de /etc,
//! que sí se edita en su sitio, se copia. Los puntos se deshacen siempre del más nuevo al más viejo.
use crate::ops::{self, msg, warn};
use crate::pkg::{self, Db};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::os::unix::fs::{lchown, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind { Upgrade, Install, Remove }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub old: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub new: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    #[serde(skip)] pub id: u32,
    pub kind: Kind,
    pub when: String,
    /// rutas que no existían (las que acaban en / son directorios)
    #[serde(default)] pub created: Vec<String>,
    /// configuración que no existía: al deshacer se aparta como .bpksave
    #[serde(default)] pub created_conf: Vec<String>,
    /// fichas guardadas de otros paquetes a los que se les quitan archivos
    #[serde(default)] pub owners: Vec<String>,
    #[serde(default, rename = "change")] pub changes: Vec<Change>,
}

impl Point {
    pub fn title(&self) -> String {
        let n = self.changes.len();
        let what = match (self.kind, n) {
            (Kind::Upgrade, 1) => format!("actualización de {}", self.changes[0].name),
            (Kind::Upgrade, _) => format!("actualización de {n} paquetes"),
            (Kind::Install, _) => format!("instalación de {}", self.main()),
            (Kind::Remove, _) => format!("desinstalación de {}", self.main()),
        };
        format!("{what}, {}", self.when)
    }
    fn main(&self) -> String {
        let last = self.changes.last().map(|c| c.name.clone()).unwrap_or_default();
        if self.changes.len() > 1 { format!("{last} y {} más", self.changes.len() - 1) } else { last }
    }
}

/// Lo que se va a hacer, para preparar el punto
pub enum Plan<'a> { Install(Kind, &'a [PathBuf]), Remove(&'a [String]) }

fn dir(db: &Db) -> PathBuf { db.base().join("undo") }

/// Solo en un sistema instalado: al construir una imagen no hay nada que deshacer
pub fn enabled(db: &Db) -> bool { db.root == Path::new("/") && (Path::new("/etc/buzzboot/options").exists() || pi()) }
/// Raspberry Pi: hay puntos de restauración («bpm rollback»), pero no menú de arranque
/// (con /boot en su partición: al construir la imagen, dentro del chroot, no se guardan)
pub fn pi() -> bool {
    let dev = |p: &str| fs::metadata(p).map(|m| m.dev()).ok();
    Path::new("/etc/buzzos-pi").exists() && dev("/boot") != dev("/")
}

pub fn list(db: &Db) -> Vec<Point> {
    let mut v: Vec<Point> = fs::read_dir(dir(db)).into_iter().flatten().flatten().filter_map(|e| {
        let id = e.file_name().to_str()?.parse().ok()?;
        let mut p: Point = toml::from_str(&fs::read_to_string(e.path().join("meta.toml")).ok()?).ok()?;
        p.id = id; Some(p)
    }).collect();
    v.sort_by_key(|p| p.id);
    v
}

fn now() -> String {
    Command::new("date").arg("+%d/%m/%Y %H:%M").output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// Copia `from` en `to` tal cual (enlace simbólico o archivo, con dueño y permisos)
fn copy_exact(from: &Path, to: &Path) -> Result<()> {
    let m = from.symlink_metadata()?;
    if m.file_type().is_symlink() { std::os::unix::fs::symlink(fs::read_link(from)?, to)?; let _ = lchown(to, Some(m.uid()), Some(m.gid())); }
    else {
        fs::copy(from, to)?;
        let _ = lchown(to, Some(m.uid()), Some(m.gid())); // antes que los permisos: chown quita el bit setuid
        fs::set_permissions(to, m.permissions())?;
    }
    Ok(())
}

fn make_dirs(from: &Path, to: &Path, rel: &Path) -> Result<()> {
    let mut acc = PathBuf::new();
    for c in rel.components() {
        acc.push(c);
        let d = to.join(&acc);
        if d.symlink_metadata().is_ok() { continue; }
        fs::create_dir(&d).with_context(|| d.display().to_string())?;
        if let Ok(m) = from.join(&acc).metadata() {
            let _ = lchown(&d, Some(m.uid()), Some(m.gid()));
            fs::set_permissions(&d, fs::Permissions::from_mode(m.mode() & 0o7777))?;
        }
    }
    Ok(())
}

/// Guarda el estado actual de todo lo que `plan` va a tocar. Si falla, no se debe seguir con el cambio.
pub fn save(db: &Db, plan: Plan) -> Result<Point> {
    let (mut changes, mut paths, mut conf, mut owners) = (Vec::new(), BTreeSet::<String>::new(), HashSet::<String>::new(), BTreeSet::new());
    let kind = match plan {
        Plan::Install(kind, files) => {
            for f in files {
                let (info, entries) = pkg::read_bpk_list(f)?;
                let old = db.get(&info.name).ok();
                if let Some(o) = &old {
                    paths.extend(db.files(&info.name)?);
                    // configuración del usuario: una actualización no la toca, salvo que la versión nueva ya no la traiga (entonces la quita)
                    conf.extend(o.backup.iter().chain(&info.backup).map(|b| b.trim_start_matches('/').to_string())
                        .filter(|b| entries.contains(b) && !ops::conf_untouched(db, &info.name, b))); // la que nadie ha tocado sí se releva
                }
                let fresh = old.is_none();
                if fresh { conf.extend(info.backup.iter().map(|b| b.trim_start_matches('/').to_string()).filter(|b| entries.contains(b))); }
                paths.extend(entries);
                owners.extend(info.replaces.iter().filter(|r| db.is_installed(r)).cloned());
                changes.push(Change { name: info.name, old: old.map(|o| o.version), new: Some(info.version) });
            }
            kind
        }
        Plan::Remove(names) => {
            for n in names {
                paths.extend(db.files(n)?);
                changes.push(Change { name: n.clone(), old: Some(db.get(n)?.version), new: None });
            }
            Kind::Remove
        }
    };
    owners.retain(|o| !changes.iter().any(|c| &c.name == o));
    let id = list(db).last().map_or(1, |p| p.id + 1);
    let (tmp, dest) = (dir(db).join("nuevo"), dir(db).join(id.to_string()));
    let _ = fs::remove_dir_all(&tmp);
    let files = tmp.join("files");
    fs::create_dir_all(&files)?;
    fs::set_permissions(dir(db), fs::Permissions::from_mode(0o700))?; // hay copias de binarios setuid y de /etc
    let (mut created, mut created_conf) = (Vec::new(), Vec::new());
    for p in &paths {
        let rel = p.trim_end_matches('/');
        let from = db.root.join(rel);
        let Ok(m) = from.symlink_metadata() else {
            if conf.contains(rel) { created_conf.push(p.clone()) } else { created.push(p.clone()) }
            continue;
        };
        if conf.contains(rel) { continue; }
        if p.ends_with('/') || m.is_dir() { make_dirs(&db.root, &files, Path::new(rel))?; continue; }
        if let Some(d) = Path::new(rel).parent() { make_dirs(&db.root, &files, d)?; }
        let to = files.join(rel);
        if to.symlink_metadata().is_ok() { continue; }
        if rel.starts_with("etc/") || fs::hard_link(&from, &to).is_err() { copy_exact(&from, &to).with_context(|| format!("guardando /{rel}"))?; }
    }
    let local = tmp.join("local");
    for n in changes.iter().filter(|c| c.old.is_some()).map(|c| &c.name).chain(&owners) {
        fs::create_dir_all(local.join(n))?;
        for e in fs::read_dir(db.local().join(n))? { let e = e?; fs::copy(e.path(), local.join(n).join(e.file_name()))?; }
    }
    let p = Point { id, kind, when: now(), created, created_conf, owners: owners.into_iter().collect(), changes };
    fs::write(tmp.join("meta.toml"), toml::to_string(&p)?)?;
    unsafe { libc::sync() };
    fs::rename(&tmp, &dest)?;
    prune(db);
    Ok(p)
}

/// Se conservan las dos últimas actualizaciones y lo posterior; como mucho, 20 puntos
fn prune(db: &Db) {
    let mut v = list(db);
    while v.len() > 1 && (v.len() > 20 || v.iter().filter(|p| p.kind == Kind::Upgrade).count() > 2) {
        let _ = fs::remove_dir_all(dir(db).join(v.remove(0).id.to_string()));
    }
}

/// Guarda el punto y prepara el menú de arranque. Se llama justo antes de empezar a cambiar cosas
pub fn begin(db: &Db, plan: Plan) -> Result<()> {
    if !enabled(db) { return Ok(()); }
    save(db, plan).context("no se pudo guardar el punto de restauración; no se ha cambiado nada")?;
    let (to, tmp) = (db.base().join("rescue"), db.base().join("rescue.new"));
    fs::copy("/proc/self/exe", &tmp)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
    fs::rename(tmp, to)?;
    menu(db);
    settle(db);
    Ok(())
}

/// Todo al disco. En BIOS hace falta además vaciar el diario de ext4: GRUB no lo lee, y tras un corte de luz vería lo de antes.
/// Congelar y descongelar el sistema de archivos es la forma de conseguirlo (lo mismo hace ostree)
pub fn settle(db: &Db) {
    if !enabled(db) { return; }
    unsafe { libc::sync() };
    if Path::new("/sys/firmware/efi").exists() || pi() { return; }
    const FIFREEZE: libc::c_ulong = 0xC004_5877; const FITHAW: libc::c_ulong = 0xC004_5878;
    use std::os::fd::AsRawFd;
    let Ok(d) = fs::File::open("/boot") else { return };
    unsafe {
        // nada puede interrumpirnos entre medias
        let (mut all, mut old): (libc::sigset_t, libc::sigset_t) = (std::mem::zeroed(), std::mem::zeroed());
        libc::sigfillset(&mut all); libc::sigprocmask(libc::SIG_BLOCK, &all, &mut old);
        if libc::ioctl(d.as_raw_fd(), FIFREEZE as _, 0) == 0 { while libc::ioctl(d.as_raw_fd(), FITHAW as _, 0) != 0 && *libc::__errno_location() == libc::EINTR {} }
        libc::sigprocmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
    }
}

/// Punto al que vuelve el menú de arranque: la última actualización (y lo instalado después) o, si no hay, lo último
pub fn boot_target(v: &[Point]) -> Option<&Point> { v.iter().rev().find(|p| p.kind == Kind::Upgrade).or(v.last()) }

fn menu(db: &Db) {
    let (f, v) = (db.base().join("undo.titulo"), list(db));
    let old = fs::read_to_string(&f).ok();
    let new = boot_target(&v).map(|p| format!("{}\n", p.title()));
    if old == new { return; }
    match &new { Some(t) => { let _ = fs::write(&f, t); } None => { let _ = fs::remove_file(&f); } }
    if db.root == Path::new("/") && !pi() {
        let o = Command::new("/usr/sbin/buzzboot-update").output();
        let why = match &o { Ok(o) if o.status.success() => return, Ok(o) => String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("").to_string(), Err(e) => e.to_string() };
        warn(format!("no se pudo actualizar el menú de arranque ({why}); «bpm rollback» sí funcionará"));
    }
}

/// Deshace los puntos desde el último hasta `id` incluido. `rescue`: desde el arranque, con el sistema quizá roto
pub fn rollback(db: &Db, id: u32, rescue: bool) -> Result<()> {
    let v = list(db);
    if !v.iter().any(|p| p.id == id) { bail!("no existe el punto {id} («bpm history»)"); }
    for p in v.iter().rev().take_while(|p| p.id >= id) {
        msg(format!("deshaciendo: {}", p.title()));
        undo(db, p, rescue).with_context(|| format!("deshaciendo el punto {}", p.id))?;
        unsafe { libc::sync() };
        fs::remove_dir_all(dir(db).join(p.id.to_string()))?;
    }
    menu(db);
    Ok(())
}

/// Se puede repetir entero si se corta a medias: el punto solo se borra al acabar
fn undo(db: &Db, p: &Point, rescue: bool) -> Result<()> {
    let base = dir(db).join(p.id.to_string());
    let scripts = enabled(db) || rescue;
    let script = |n: &str| fs::read_to_string(db.local().join(n).join("install")).ok();
    let run = |sc: &Option<String>, f: &str, a: &[&str]| if let (Some(s), true) = (sc, scripts) {
        if let Err(e) = ops::run_script(&db.root, s, f, a) { warn(format!("{f}: {e:#}")); }
    };
    // despedida de lo que se quita (parar servicios…); en el rescate no hay nada en marcha ni shell de fiar
    let mut gone = Vec::new();
    for c in p.changes.iter().rev().filter(|c| c.new.is_some()) {
        if !db.is_installed(&c.name) { continue; }
        let sc = script(&c.name);
        match &c.old {
            Some(o) if !rescue => run(&sc, "pre_upgrade", &[o]),
            None => { if !rescue { run(&sc, "pre_remove", &[c.new.as_deref().unwrap_or("")]); } gone.push((c, sc)); }
            _ => {}
        }
    }
    // primero vuelve lo que había; cada archivo se sustituye de golpe
    let files = base.join("files");
    restore(&files, &files, &db.root)?;
    for f in &p.created_conf {
        let t = db.root.join(f.trim_end_matches('/'));
        if t.is_file() { let _ = fs::rename(&t, format!("{}.bpksave", t.display())); }
    }
    let mut created = p.created.clone();
    created.sort_by(|a, b| b.cmp(a));
    for f in &created {
        let t = db.root.join(f.trim_end_matches('/'));
        if f.ends_with('/') { let _ = fs::remove_dir(&t); } else { let _ = fs::remove_file(&t); let _ = fs::remove_file(part(&t)); }
    }
    // fichas
    for c in &p.changes { let _ = fs::remove_dir_all(db.local().join(&c.name)); }
    for e in fs::read_dir(base.join("local")).into_iter().flatten().flatten() {
        let d = db.local().join(e.file_name());
        fs::create_dir_all(&d)?;
        for f in fs::read_dir(e.path())? {
            let f = f?; let tmp = d.join(".nuevo");
            fs::copy(f.path(), &tmp)?; fs::rename(&tmp, d.join(f.file_name()))?;
        }
    }
    if db.root == Path::new("/") { let _ = Command::new("/usr/sbin/ldconfig").status(); }
    if rescue { let _ = Command::new("/usr/bin/mount").arg("/boot/efi").status(); } // para el menú de arranque
    for (c, sc) in &gone { run(sc, "post_remove", &[c.new.as_deref().unwrap_or("")]); }
    for c in &p.changes {
        match (&c.old, &c.new) {
            (Some(o), Some(n)) => run(&script(&c.name), "post_upgrade", &[o, n]),
            (Some(o), None) => run(&script(&c.name), "post_install", &[o]),
            _ => {}
        }
    }
    Ok(())
}

/// Nombre con el que bpm escribe un archivo antes de ponerlo en su sitio
fn part(p: &Path) -> PathBuf { let mut t = p.to_path_buf().into_os_string(); t.push(".bpktmp"); t.into() }

fn restore(base: &Path, d: &Path, root: &Path) -> Result<()> {
    for e in fs::read_dir(d).with_context(|| d.display().to_string())? {
        let e = e?; let from = e.path(); let rel = from.strip_prefix(base)?; let to = root.join(rel);
        if e.file_type()?.is_dir() { make_dirs(base, root, rel)?; restore(base, &from, root)?; continue; }
        let tmp = part(&to);
        let _ = fs::remove_file(&tmp); // también el que dejara una actualización cortada
        if let (Ok(a), Ok(b)) = (from.symlink_metadata(), to.symlink_metadata()) {
            if (a.dev(), a.ino()) == (b.dev(), b.ino()) { continue; } // no llegó a cambiar
            if b.is_dir() { fs::remove_dir(&to).map_err(|e| anyhow!("/{}: {e}", rel.display()))?; }
        }
        // en /etc siempre una copia: el punto sigue intacto si hay que repetir
        if rel.starts_with("etc") || fs::hard_link(&from, &tmp).is_err() { copy_exact(&from, &tmp)?; }
        fs::rename(&tmp, &to).with_context(|| to.display().to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------- rescate: este programa como init

fn key() -> u8 {
    use std::io::Read;
    let mut b = [0u8; 1];
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        let ok = libc::tcgetattr(0, &mut t) == 0; let old = t;
        t.c_lflag &= !(libc::ICANON | libc::ECHO);
        if ok { libc::tcflush(0, libc::TCIFLUSH); libc::tcsetattr(0, libc::TCSANOW, &t); }
        if std::io::stdin().read_exact(&mut b).is_err() { std::thread::sleep(std::time::Duration::from_secs(10)); }
        if ok { libc::tcsetattr(0, libc::TCSANOW, &old); }
    }
    b[0]
}

pub fn rescue() -> ! {
    fn mount(src: &str, at: &str, fs: &str, flags: libc::c_ulong) -> bool {
        let c = |s: &str| std::ffi::CString::new(s).unwrap();
        let _ = fs::create_dir(at);
        unsafe { libc::mount(c(src).as_ptr(), c(at).as_ptr(), c(fs).as_ptr(), flags, std::ptr::null()) == 0 }
    }
    mount("proc", "/proc", "proc", 0); mount("sysfs", "/sys", "sysfs", 0);
    mount("devtmpfs", "/dev", "devtmpfs", 0); mount("tmpfs", "/run", "tmpfs", 0);
    for (l, t) in [("fd", "fd"), ("stdin", "fd/0"), ("stdout", "fd/1"), ("stderr", "fd/2")] { let _ = std::os::unix::fs::symlink(format!("/proc/self/{t}"), format!("/dev/{l}")); } // aún no hay udev
    unsafe { std::env::set_var("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"); std::env::set_var("TERM", "linux"); std::env::set_var("LC_ALL", "C.UTF-8"); }
    std::thread::sleep(std::time::Duration::from_millis(1500)); // que el teclado USB termine de aparecer y calle el kernel
    println!("\x1b[2J\x1b[H\n  \x1b[1;36mBuzzOS\x1b[0m · Deshacer la última actualización\n");
    let db = Db::new(Path::new("/"));
    let res = (|| -> Result<()> {
        let v = list(&db);
        let Some(t) = boot_target(&v) else { println!("  No hay ninguna actualización que deshacer."); return Ok(()) };
        println!("  Se va a deshacer:");
        for p in v.iter().rev().take_while(|p| p.id >= t.id) {
            println!("   - {}", p.title());
            for c in p.changes.iter().take(12) { println!("       {}: {} -> {}", c.name, c.new.as_deref().unwrap_or("(nada)"), c.old.as_deref().unwrap_or("se quita")); }
            if p.changes.len() > 12 { println!("       y {} más", p.changes.len() - 12); }
        }
        println!("\n  Tus documentos y tus ajustes no se tocan.\n\n  \x1b[1mIntro\x1b[0m  deshacer       \x1b[1mEsc\x1b[0m  cancelar y arrancar normal");
        loop { match key() { b'\r' | b'\n' => break, 27 => { println!("\n  Cancelado."); return Ok(()) } _ => {} } }
        println!();
        if !mount("", "/", "", libc::MS_REMOUNT | libc::MS_NOATIME) { bail!("no se puede escribir en el disco: {}", std::io::Error::last_os_error()); }
        let _ = fs::remove_file(db.base().join("db.lck")); // de una actualización cortada
        rollback(&db, t.id, true)?;
        println!("\n  \x1b[1;32mHecho.\x1b[0m El sistema vuelve a estar como antes.");
        Ok(())
    })();
    if let Err(e) = res { println!("\n  \x1b[1;31mNo se pudo terminar:\x1b[0m {e:#}\n  Se puede volver a intentar. Pulsa una tecla para reiniciar."); key(); }
    println!("  Reiniciando...");
    unsafe {
        libc::sync(); std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = Command::new("/usr/bin/umount").arg("/boot/efi").status();
        mount("", "/", "", libc::MS_REMOUNT | libc::MS_RDONLY); libc::sync();
        libc::reboot(libc::RB_AUTOBOOT);
    }
    loop { std::thread::sleep(std::time::Duration::from_secs(60)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pkg::PkgInfo;

    /// Todo el árbol menos lo de bpm: ruta, permisos y contenido
    fn snap(root: &Path) -> Vec<(String, u32, Vec<u8>)> {
        fn go(r: &Path, d: &Path, v: &mut Vec<(String, u32, Vec<u8>)>) {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path(); let rel = p.strip_prefix(r).unwrap().display().to_string();
                if rel.starts_with("var/lib/bpm/undo") { continue; }
                let m = p.symlink_metadata().unwrap();
                let data = if m.is_dir() { vec![] } else if m.file_type().is_symlink() { fs::read_link(&p).unwrap().to_string_lossy().into_owned().into_bytes() } else { fs::read(&p).unwrap() };
                v.push((rel, m.mode(), data)); if m.is_dir() { go(r, &p, v); }
            }
        }
        let mut v = Vec::new(); go(root, root, &mut v); v.sort(); v
    }

    #[test]
    fn ida_y_vuelta() {
        let t = std::env::temp_dir().join(format!("bpm-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let db = Db::new(&t.join("root")); fs::create_dir_all(&db.root).unwrap();
        let o = ops::InstallOpts { force: false, no_scripts: true, no_deps: true };
        let mk = |name: &str, v: &str, rep: &[&str], fs_: &[(&str, &str, u32)]| {
            let d = t.join("pkg"); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
            for (p, data, mode) in fs_ {
                let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap();
                if let Some(l) = data.strip_prefix("->") { std::os::unix::fs::symlink(l, &p).unwrap(); continue; }
                fs::write(&p, data).unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(*mode)).unwrap();
            }
            let i = PkgInfo { name: name.into(), version: v.into(), replaces: rep.iter().map(|s| s.to_string()).collect(), backup: vec!["etc/a.conf".into(), "etc/vieja.conf".into()], ..Default::default() };
            let out = t.join(format!("{name}-{v}.bpk")); ops::pack(&d, &i, None, &out).unwrap(); out
        };
        let base = mk("base", "1", &[], &[("usr/lib/libc.so", "c1", 0o755), ("usr/lib/otra", "x", 0o644)]);
        let a1 = mk("a", "1", &[], &[("usr/bin/a", "a1", 0o4755), ("usr/bin/l", "->a", 0), ("usr/viejo/f", "f", 0o600), ("etc/a.conf", "uno", 0o644), ("etc/vieja.conf", "v", 0o640), ("etc/init.d/a", "i1", 0o754)]);
        let a2 = mk("a", "2", &[], &[("usr/bin/a", "a2", 0o4755), ("usr/bin/l", "->b", 0), ("usr/nuevo/sub/g", "g", 0o644), ("etc/a.conf", "dos", 0o644), ("etc/init.d/a", "i2", 0o754)]);
        let libc = mk("libc", "2", &["base"], &[("usr/lib/libc.so", "c2", 0o755)]);
        for f in [&base, &a1] { ops::install_file(&db, f, &o).unwrap(); }
        fs::write(db.root.join("etc/a.conf"), "del usuario").unwrap();
        let s0 = snap(&db.root);
        // actualización con relevo de archivos, y encima una instalación y una desinstalación
        let up = [libc, a2];
        save(&db, Plan::Install(Kind::Upgrade, &up)).unwrap();
        for f in &up { ops::install_file(&db, f, &o).unwrap(); }
        let _ = fs::remove_file(db.root.join("etc/a.conf.bpknew"));
        let s1 = snap(&db.root); assert_ne!(s0, s1);
        let b = [mk("b", "1", &[], &[("usr/bin/b", "b", 0o755)])];
        save(&db, Plan::Install(Kind::Install, &b)).unwrap(); ops::install_file(&db, &b[0], &o).unwrap();
        save(&db, Plan::Remove(&["a".into()])).unwrap(); ops::remove(&db, "a", false, true).unwrap();
        assert!(!db.is_installed("a")); let _ = fs::remove_file(db.root.join("etc/a.conf.bpksave"));
        let ids: Vec<_> = list(&db).iter().map(|p| p.id).collect(); assert_eq!(ids, [1, 2, 3]);
        assert_eq!(boot_target(&list(&db)).unwrap().id, 1);
        rollback(&db, 2, false).unwrap(); assert_eq!(snap(&db.root), s1);
        rollback(&db, 1, false).unwrap(); assert_eq!(snap(&db.root), s0);
        assert!(list(&db).is_empty() && rollback(&db, 1, false).is_err());
        // cortada a medias: solo se llegó a instalar el primero
        save(&db, Plan::Install(Kind::Upgrade, &up)).unwrap(); ops::install_file(&db, &up[0], &o).unwrap();
        for f in ["usr/bin/a.bpktmp", "usr/nuevo.bpktmp"] { fs::write(db.root.join(f), "a medias").unwrap(); } // el segundo no es de ningún archivo del punto
        rollback(&db, 1, false).unwrap(); fs::remove_file(db.root.join("usr/nuevo.bpktmp")).unwrap(); assert_eq!(snap(&db.root), s0);
        // solo se conservan dos actualizaciones
        for _ in 0..4 { save(&db, Plan::Install(Kind::Upgrade, &up)).unwrap(); }
        let ids: Vec<_> = list(&db).iter().map(|p| p.id).collect(); assert_eq!(ids, [3, 4]);
        let _ = fs::remove_dir_all(&t);
    }
}

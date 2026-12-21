//! Copias de seguridad: motor propio, sin programas externos.
//!
//! En el disco elegido:  Copia de seguridad BuzzOS/usuario@equipo/Actual/…            lo último de cada archivo
//!                                                              /Anteriores/FECHA/…   lo que se cambió o se borró
//! Son archivos normales: se pueden abrir desde cualquier equipo. Nunca se sobrescribe nada sin guardar antes lo anterior.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DIR: &str = "Copia de seguridad BuzzOS";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Every { Day, Week, Manual }

#[derive(Clone, PartialEq, Debug)]
pub struct Conf { pub folders: Vec<PathBuf>, pub uuid: String, pub disk: String, pub every: Every, pub keep_days: u64 }

pub fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into())) }
fn conf_path() -> PathBuf { home().join(".config/buzz-backup.conf") }
fn state_path() -> PathBuf { home().join(".local/state/buzz-backup") }
pub fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

impl Default for Conf {
    fn default() -> Self {
        let f = ["DOCUMENTS", "PICTURES", "DESKTOP"].iter().map(|k| crate::user_dir(k)).filter(|d| *d != home() && d.is_dir()).collect();
        Conf { folders: f, uuid: String::new(), disk: String::new(), every: Every::Week, keep_days: 90 }
    }
}
impl Conf {
    pub fn load() -> Conf { fs::read_to_string(conf_path()).map(|s| Conf::parse(&s)).unwrap_or_default() }
    fn parse(s: &str) -> Conf {
        let mut c = Conf { folders: vec![], uuid: String::new(), disk: String::new(), every: Every::Week, keep_days: 90 };
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            match k { "carpeta" => c.folders.push(v.into()), "disco" => c.uuid = v.into(), "nombre" => c.disk = v.into(),
                "cada" => c.every = match v { "dia" => Every::Day, "manual" => Every::Manual, _ => Every::Week }, "conservar" => c.keep_days = v.parse().unwrap_or(90), _ => {} }
        }
        c
    }
    fn text(&self) -> String {
        format!("{}disco={}\nnombre={}\ncada={}\nconservar={}\n", self.folders.iter().map(|f| format!("carpeta={}\n", f.display())).collect::<String>(), self.uuid, self.disk,
            match self.every { Every::Day => "dia", Every::Week => "semana", Every::Manual => "manual" }, self.keep_days)
    }
    pub fn save(&self) -> std::io::Result<()> { put(&conf_path(), &self.text()) }
    /// ¿Toca copiar? Con algo de margen: «cada día» a la misma hora no debe saltarse ninguno
    pub fn due(&self, last: Option<u64>, now: u64) -> bool {
        let every = match self.every { Every::Day => 22 * 3600, Every::Week => 7 * 86400 - 7200, Every::Manual => return false };
        !self.uuid.is_empty() && !self.folders.is_empty() && last.is_none_or(|l| now.saturating_sub(l) >= every || l > now + 3600)
    }
}
fn put(p: &Path, s: &str) -> std::io::Result<()> {
    if let Some(d) = p.parent() { fs::create_dir_all(d)?; }
    let t = p.with_extension("nuevo"); fs::write(&t, s)?; fs::rename(t, p)
}

/// Última copia: cuándo terminó la última buena, y el texto de la última (buena o no)
#[derive(Clone, Default, Debug)]
pub struct State { pub last_ok: Option<u64>, pub ok: bool, pub text: String }
pub fn state() -> State {
    let s = fs::read_to_string(state_path()).unwrap_or_default(); let mut l = s.lines();
    State { last_ok: l.next().and_then(|x| x.parse().ok()).filter(|x| *x > 0), ok: l.next() == Some("ok"), text: l.next().unwrap_or("").into() }
}
pub fn save_state(r: &Result<Report, String>) {
    let (ok, text) = match r { Ok(r) => (r.errors.is_empty(), r.text()), Err(e) => (false, e.clone()) };
    // con algún archivo suelto sin copiar, la copia cuenta como hecha (no se repite cada diez minutos) pero se avisa
    let last = if r.is_ok() { now() } else { state().last_ok.unwrap_or(0) };
    let _ = put(&state_path(), &format!("{last}\n{}\n{}\n", if ok { "ok" } else { "mal" }, text.replace('\n', " ")));
}

#[derive(Clone, Default, Debug)]
pub struct Report { pub copied: usize, pub bytes: u64, pub old: usize, pub same: usize, pub errors: Vec<String> }
impl Report {
    pub fn text(&self) -> String {
        let mut s = if self.copied + self.old == 0 { "Todo estaba ya copiado".to_string() } else if self.copied == 0 { if self.old == 1 { "Nada nuevo; un archivo borrado del equipo se guarda en «Anteriores»".to_string() } else { format!("Nada nuevo; {} archivos borrados del equipo se guardan en «Anteriores»", self.old) } } else { format!("{} archivos copiados ({})", self.copied, crate::human(self.bytes)).replacen("1 archivos copiados", "1 archivo copiado", (self.copied == 1) as usize) };
        if !self.errors.is_empty() { s += &format!(" · {} no se pudieron copiar: {}", self.errors.len(), self.errors[0]); }
        s
    }
}

/// Avance: bytes hechos, bytes en total
pub type Progress<'a> = &'a dyn Fn(u64, u64);

fn posix(p: &Path) -> bool {
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
    unsafe { libc::statfs(c.as_ptr(), &mut s) == 0 && [0xEF53, 0x9123_683E, 0x5846_5342, 0x0102_1994, 0x794c_7630, 0xF2F5_2010].contains(&(s.f_type as i64)) }
}
fn free(p: &Path) -> Option<u64> {
    let mut s: libc::statfs = unsafe { std::mem::zeroed() }; let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_bsize as u64)
}

const BAD: &str = "<>:\"|?*\\";
/// Nombre válido en discos de Windows (FAT, exFAT, NTFS). Reversible: los caracteres que no admiten van como %XX
fn enc(n: &str) -> String {
    let (mut o, b) = (String::new(), n.as_bytes());
    for (i, c) in n.char_indices() {
        let hex = c == '%' && b.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
        if BAD.contains(c) || (c as u32) < 32 || hex || (i + 1 == n.len() && (c == '.' || c == ' ')) { o += &format!("%{:02X}", c as u32) } else { o.push(c) }
    }
    o
}
fn dec(n: &str) -> String {
    let (b, mut o, mut i) = (n.as_bytes(), vec![], 0);
    while i < b.len() {
        match (b[i] == b'%').then(|| n.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok()).filter(|v| *v < 128) { Some(v) => { o.push(v); i += 3 } None => { o.push(b[i]); i += 1 } }
    }
    String::from_utf8_lossy(&o).into_owned()
}
fn map(rel: &Path, f: fn(&str) -> String) -> PathBuf { rel.components().map(|c| match c.as_os_str().to_str() { Some(s) => PathBuf::from(f(s)), None => PathBuf::from(c.as_os_str()) }).collect() }

struct Item { from: PathBuf, rel: PathBuf, size: u64, mtime: SystemTime, link: bool }

fn skip(p: &Path, home: &Path) -> bool { p == home.join(".cache") || p.starts_with(home.join(".local/share/Trash")) }

fn walk(d: &Path, rel: &Path, avoid: &Path, home: &Path, out: &mut Vec<Item>, bad: &mut Vec<(PathBuf, String)>) {
    let rd = match fs::read_dir(d) { Ok(r) => r, Err(e) => { bad.push((rel.into(), format!("{}: {}", d.display(), why(&e)))); return } };
    for e in rd {
        let e = match e { Ok(e) => e, Err(e) => { bad.push((rel.into(), format!("{}: {}", d.display(), why(&e)))); continue } };
        let (p, r) = (e.path(), rel.join(e.file_name()));
        if p == avoid || skip(&p, home) { continue; }
        let Ok(m) = p.symlink_metadata() else { continue }; // se borró mientras tanto
        if m.is_dir() { walk(&p, &r, avoid, home, out, bad); }
        else if m.is_file() || m.file_type().is_symlink() { out.push(Item { from: p, rel: r, size: if m.is_file() { m.len() } else { 0 }, mtime: m.modified().unwrap_or(UNIX_EPOCH), link: !m.is_file() }); }
    }
}

fn why(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ENOSPC) => "no queda espacio en el disco".into(), Some(libc::EFBIG) => "es demasiado grande para el formato de ese disco (FAT32 admite hasta 4 GB)".into(),
        Some(libc::EACCES) => "sin permiso para leerlo".into(), Some(libc::EROFS) => "el disco es de solo lectura".into(), Some(libc::EIO) | Some(libc::ENODEV) => "el disco no responde".into(), _ => e.to_string(),
    }
}
/// Errores del propio disco de destino: no tiene sentido seguir
fn fatal(e: &std::io::Error) -> bool { matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EROFS | libc::EIO | libc::ENODEV)) }

fn same(a: SystemTime, b: SystemTime, posix: bool) -> bool {
    // FAT no admite fechas anteriores a 1980
    let old = UNIX_EPOCH + Duration::from_secs(315_532_800 + 2 * 86400);
    if !posix && a < old && b < old { return true; }
    let d = a.duration_since(b).unwrap_or_else(|e| e.duration());
    // FAT guarda la hora de dos en dos segundos y sin zona: el cambio de hora la desplaza una hora justa
    // en Linux la hora se guarda exacta
    d <= if posix { Duration::from_micros(1) } else { Duration::from_secs(2) } || (!posix && d.abs_diff(Duration::from_secs(3600)) <= Duration::from_secs(2))
}

/// Con horas de dos en dos segundos, un archivo recién cambiado puede parecer el mismo: se compara el contenido
fn doubtful(it: &Item) -> bool { SystemTime::now().duration_since(it.mtime).map_or(true, |d| d < Duration::from_secs(8 * 86400)) && it.size <= 4 << 20 }
fn equal(a: &Path, b: &Path) -> bool { matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y) }

fn copy(it: &Path, to: &Path, posix: bool, cancel: &AtomicBool, tick: &mut dyn FnMut(u64)) -> std::io::Result<()> {
    let mut tmp = to.as_os_str().to_owned(); tmp.push(".parcial"); let tmp = PathBuf::from(tmp);
    let r = (|| {
        let mut i = fs::File::open(it)?; let m = i.metadata()?;
        let mut o = fs::File::create(&tmp)?;
        let mut b = vec![0u8; 1 << 20];
        loop {
            if cancel.load(Ordering::Relaxed) { return Err(std::io::Error::other("cancelado")); }
            let n = i.read(&mut b)?; if n == 0 { break; }
            o.write_all(&b[..n])?; tick(n as u64);
        }
        if posix { o.set_permissions(fs::Permissions::from_mode(m.permissions().mode() & 0o777))?; }
        o.set_modified(m.modified()?)?;
        o.sync_data()
    })();
    if let Err(e) = r { let _ = fs::remove_file(&tmp); return Err(e); }
    fs::rename(&tmp, to)
}

fn parent(p: &Path) -> std::io::Result<()> { match p.parent() { Some(d) => fs::create_dir_all(d), None => Ok(()) } }

/// Dónde va cada carpeta dentro de la copia
fn rel_of(f: &Path, home: &Path) -> PathBuf {
    match f.strip_prefix(home) { Ok(r) => r.to_path_buf(), Err(_) => Path::new("_Fuera de la carpeta personal").join(f.strip_prefix("/").unwrap_or(f)) }
}

/// Copia `folders` en `base` (…/usuario@equipo). `stamp`: nombre de la carpeta para lo anterior
pub fn run(folders: &[PathBuf], home: &Path, base: &Path, keep_days: u64, stamp: &str, cancel: &AtomicBool, progress: Progress) -> Result<Report, String> {
    let top = base.parent().unwrap_or(base).to_path_buf();
    let (cur, old) = (base.join("Actual"), base.join("Anteriores").join(stamp));
    fs::create_dir_all(&cur).map_err(|e| format!("No se puede escribir en el disco: {}", why(&e)))?;
    let px = posix(&cur);
    let mut rep = Report::default();
    // sin carpetas repetidas ni unas dentro de otras
    let mut fl: Vec<&PathBuf> = folders.iter().collect(); fl.sort(); fl.dedup();
    let fl: Vec<&PathBuf> = fl.iter().filter(|f| !fl.iter().any(|g| g != *f && f.starts_with(g))).copied().collect();
    let (mut items, mut bad, mut roots) = (vec![], vec![], vec![]);
    for f in fl {
        if !f.is_dir() { rep.errors.push(format!("{}: no existe", f.display())); continue; } // y su copia se queda como está
        let r = rel_of(f, home); walk(f, &r, &top, home, &mut items, &mut bad); roots.push(r);
    }
    let mapped = |r: &Path| if px { r.to_path_buf() } else { map(r, enc) };
    // en discos de Windows «Foto» y «foto» son el mismo archivo
    let (mut seen, mut lower) = (HashSet::new(), HashMap::new());
    let mut todo = vec![];
    for it in items {
        let m = mapped(&it.rel);
        if !px { if let Some(o) = lower.insert(m.to_string_lossy().to_lowercase(), it.from.clone()) { rep.errors.push(format!("{}: en ese disco se confunde con {}", it.from.display(), o.display())); continue; } }
        seen.insert(m.clone());
        let to = cur.join(&m);
        if it.link {
            if !px { continue; } // FAT no tiene enlaces, y el archivo al que apuntan ya se copia por su lado
            if fs::read_link(&to).ok() == fs::read_link(&it.from).ok() { rep.same += 1; continue; }
        } else if to.symlink_metadata().is_ok_and(|x| x.is_file() && x.len() == it.size && same(x.modified().unwrap_or(UNIX_EPOCH), it.mtime, px)) && (px || !doubtful(&it) || equal(&it.from, &to)) { rep.same += 1; continue; }
        todo.push((it, m));
    }
    let total: u64 = todo.iter().map(|t| t.0.size).sum();
    if free(&cur).is_some_and(|f| f < total + (16 << 20)) { return Err(format!("No hay espacio en el disco: hacen falta {} y quedan {}", crate::human(total), crate::human(free(&cur).unwrap_or(0)))); }
    let retire = |m: &Path| -> std::io::Result<()> { let to = old.join(m); parent(&to)?; fs::rename(cur.join(m), to) };
    let mut done = 0u64; progress(0, total);
    for (it, m) in todo {
        if cancel.load(Ordering::Relaxed) { return Err("Copia cancelada. Lo ya copiado se conserva.".into()); }
        let to = cur.join(&m); let start = done;
        // primero se copia entero al lado; solo entonces se aparta el anterior y se pone el nuevo
        let side = { let mut s = to.as_os_str().to_owned(); s.push(".nuevo.parcial"); PathBuf::from(s) };
        let r = parent(&to).and_then(|_| if it.link { let _ = fs::remove_file(&side); std::os::unix::fs::symlink(fs::read_link(&it.from)?, &side) }
            else { copy(&it.from, &side, px, cancel, &mut |n| { done += n; progress(done.min(total), total) }) })
            .and_then(|_| { let had = to.symlink_metadata().is_ok(); if had { retire(&m)?; } fs::rename(&side, &to)?; Ok(had) });
        match r {
            Ok(had) => { rep.copied += 1; rep.bytes += it.size; rep.old += had as usize; }
            Err(e) => {
                let _ = fs::remove_file(&side);
                if cancel.load(Ordering::Relaxed) { return Err("Copia cancelada. Lo ya copiado se conserva.".into()); }
                if fatal(&e) { return Err(format!("La copia se ha interrumpido: {}", why(&e))); }
                if e.kind() != std::io::ErrorKind::NotFound || it.from.exists() { rep.errors.push(format!("{}: {}", it.from.display(), why(&e))); }
            }
        }
        done = start + it.size; progress(done.min(total), total);
    }
    // lo borrado del equipo pasa a Anteriores; salvo en carpetas que no se han podido leer
    for r in &roots {
        let mr = mapped(r); let (mut have, mut b2) = (vec![], vec![]);
        if cur.join(&mr).is_dir() { walk(&cur.join(&mr), &mr, Path::new(""), Path::new("/nada"), &mut have, &mut b2); }
        for h in have {
            if seen.contains(&h.rel) || bad.iter().any(|(b, _)| h.rel.starts_with(mapped(b))) { continue; }
            if h.rel.to_string_lossy().ends_with(".nuevo.parcial") { let _ = fs::remove_file(&h.from); continue; } // de una copia cortada
            match retire(&h.rel) { Ok(_) => rep.old += 1, Err(e) => rep.errors.push(format!("{}: {}", h.rel.display(), why(&e))) }
        }
        if bad.is_empty() { tidy(&cur.join(&mr)); }
    }
    rep.errors.extend(bad.into_iter().map(|b| b.1));
    prune(&base.join("Anteriores"), keep_days);
    if let Ok(d) = fs::File::open(&cur) { use std::os::fd::AsRawFd; unsafe { libc::syncfs(d.as_raw_fd()); } }
    Ok(rep)
}

/// Quita las carpetas que se han quedado vacías (no la de arriba)
fn tidy(d: &Path) { for e in fs::read_dir(d).into_iter().flatten().flatten() { if e.file_type().is_ok_and(|t| t.is_dir()) { tidy(&e.path()); let _ = fs::remove_dir(e.path()); } } }

pub fn stamp(t: u64) -> String { date(t, "+%Y-%m-%d %H.%M.%S") }
pub fn date(t: u64, f: &str) -> String { crate::sys::run("date", &["-d", &format!("@{t}"), f]).unwrap_or_default().trim().to_string() }

fn prune(d: &Path, keep: u64) {
    let lim = stamp(now().saturating_sub(keep * 86400));
    if keep == 0 || lim.len() != 19 { return; }
    for e in fs::read_dir(d).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        // solo carpetas con el nombre exacto que ponemos nosotros
        let ours = n.len() == 19 && n.bytes().enumerate().all(|(i, c)| match i { 4 | 7 => c == b'-', 10 => c == b' ', 13 | 16 => c == b'.', _ => c.is_ascii_digit() });
        if ours && n < lim { let _ = fs::remove_dir_all(e.path()); }
    }
}

/// Copias que hay en un disco: (nombre usuario@equipo, carpeta, fecha de la última modificación)
pub fn copies(mount: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<_> = fs::read_dir(mount.join(DIR)).into_iter().flatten().flatten().filter(|e| e.path().join("Actual").is_dir()).map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
    v.sort(); v
}

/// Trae de la copia lo que falte en `home`. Lo que ya existe no se toca, aunque sea distinto: se cuenta en `same`
pub fn restore(base: &Path, home: &Path, cancel: &AtomicBool, progress: Progress) -> Result<Report, String> {
    let cur = base.join("Actual"); let px = posix(&cur); let (mut items, mut bad, mut rep) = (vec![], vec![], Report::default());
    walk(&cur, Path::new(""), Path::new(""), Path::new("/nada"), &mut items, &mut bad);
    let total: u64 = items.iter().map(|i| i.size).sum(); let mut done = 0;
    if items.is_empty() { return Err("Esa copia está vacía".into()); }
    for it in items {
        if cancel.load(Ordering::Relaxed) { return Err("Cancelado. Lo ya recuperado se conserva.".into()); }
        let start = done; done += it.size;
        if it.rel.starts_with("_Fuera de la carpeta personal") { continue; }
        let to = home.join(if px { it.rel.clone() } else { map(&it.rel, dec) });
        if to.symlink_metadata().is_ok() { rep.same += 1; progress(done, total); continue; }
        let mut n = start;
        let r = parent(&to).and_then(|_| if it.link { std::os::unix::fs::symlink(fs::read_link(&it.from)?, &to) } else { copy(&it.from, &to, px, cancel, &mut |b| { n += b; progress(n.min(total), total) }) });
        match r { Ok(_) => { rep.copied += 1; rep.bytes += it.size; } Err(e) if fatal(&e) => return Err(format!("Se ha interrumpido: {}", why(&e))), Err(e) => rep.errors.push(format!("{}: {}", to.display(), why(&e))) }
    }
    rep.errors.extend(bad.into_iter().map(|b| b.1));
    Ok(rep)
}

// ---------------------------------------------------------------- discos

pub fn uuid_of(dev: &str) -> Option<String> {
    fs::read_dir("/dev/disk/by-uuid").ok()?.flatten().find(|e| fs::canonicalize(e.path()).is_ok_and(|p| p == Path::new(dev))).map(|e| e.file_name().to_string_lossy().into_owned())
}
pub fn disks() -> Vec<(String, crate::drives::Drive)> { crate::drives::list().into_iter().filter(|d| !d.phone).filter_map(|d| Some((uuid_of(&d.id)?, d))).collect() }
pub fn me() -> String {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).or_else(|| crate::sys::run("id", &["-un"]).ok()).unwrap_or_default();
    format!("{}@{}", user.trim(), fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim())
}

/// Una sola copia a la vez, sea de la ventana o la programada
pub struct Lock(#[allow(dead_code)] fs::File);
pub fn lock() -> Option<Lock> {
    use std::os::fd::AsRawFd;
    let f = fs::File::create(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("buzz-backup.lock")).ok()?;
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(Lock(f))
}

/// La copia completa según la configuración: abre el disco, copia, apunta el resultado y, si lo abrió ella, lo cierra
pub fn go(c: &Conf, cancel: &AtomicBool, progress: Progress) -> Result<Report, String> {
    let _l = lock().ok_or("Ya hay una copia en marcha")?;
    let (_, d) = disks().into_iter().find(|(u, _)| *u == c.uuid).ok_or_else(|| format!("El disco «{}» no está conectado", c.disk))?;
    if c.folders.is_empty() { return Err("No hay ninguna carpeta elegida".into()); }
    let at = crate::drives::open(&d)?;
    let r = run(&c.folders, &home(), &at.join(DIR).join(me()), c.keep_days, &stamp(now()), cancel, progress);
    save_state(&r);
    if d.at.is_none() { if let Some(d) = crate::drives::list().into_iter().find(|x| x.id == d.id) { let _ = crate::drives::eject(&d); } }
    r
}

/// Copias programadas: lo arranca la sesión y se queda de fondo
pub fn daemon() {
    let say = |t: &str, b: &str| { let _ = std::process::Command::new("notify-send").args(["-a", "Copias de seguridad", t, b]).status(); };
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 15); }
    let (mut tried, mut warned) = (0u64, 0u64);
    std::thread::sleep(Duration::from_secs(std::env::var("BUZZ_BACKUP_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(120)));
    loop {
        let (c, s, t) = (Conf::load(), state(), now());
        if c.due(s.last_ok, t) && t.saturating_sub(tried) > 3600 {
            if disks().iter().any(|d| d.0 == c.uuid) {
                match go(&c, &AtomicBool::new(false), &|_, _| {}) {
                    Ok(r) if r.errors.is_empty() => {} // sin molestar: se ve en la app
                    Ok(r) => say("Copia hecha, con avisos", &r.text()),
                    Err(e) => say("No se pudo hacer la copia", &e),
                }
                tried = now();
            } else {
                // solo si lleva bastante retraso, y una vez al día
                let late = if c.every == Every::Day { 3 } else { 10 };
                if s.last_ok.is_some_and(|l| t.saturating_sub(l) > late * 86400) && t.saturating_sub(warned) > 86400 {
                    say("Conecta el disco de las copias", &format!("La última copia es de hace {} días. Conecta «{}» y se hará sola.", (t - s.last_ok.unwrap_or(t)) / 86400, c.disk)); warned = t;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(p: &Path, s: &str, t: u64) { parent(p).unwrap(); fs::write(p, s).unwrap(); fs::File::options().write(true).open(p).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(t)).unwrap(); }
    fn r(p: PathBuf) -> String { fs::read_to_string(&p).unwrap_or_else(|e| format!("<{e}>")) }

    #[test]
    fn copia_cambios_borrados_y_vuelta() {
        // BUZZ_BACKUP_DEST: probar en otro disco (p. ej. exFAT)
        const T: u64 = 1_790_000_000;
        let t = std::env::temp_dir().join(format!("buzz-backup-{}", std::process::id())); let _ = fs::remove_dir_all(&t);
        let h = t.join("home"); let b = std::env::var("BUZZ_BACKUP_DEST").map(PathBuf::from).unwrap_or(t.join("usb")).join(DIR).join("yo@pc"); let px = { fs::create_dir_all(&b).unwrap(); posix(&b) };
        let f = [h.join("Documentos"), h.join("Documentos/dentro"), h.join("Fotos")]; let no = AtomicBool::new(false);
        w(&f[0].join("a.txt"), "uno", T); w(&f[0].join("raro: ¿qué? 100%25.txt"), "r", 1000); w(&f[1].join("b"), "b", T); w(&f[2].join("c.jpg"), "foto", T + 1); std::os::unix::fs::symlink("a.txt", f[0].join("enlace")).unwrap();
        let go = |s: &str| run(&f, &h, &b, 0, s, &no, &|a, t| assert!(a <= t)).unwrap();
        let n = if px { 5 } else { 4 };
        let x = go("1"); assert_eq!((x.copied, x.old, x.errors.len()), (n, 0, 0), "{x:?}");
        w(&b.join("Actual/Documentos/z.nuevo.parcial"), "a medias", 1); let x = go("2"); assert!(!b.join("Actual/Documentos/z.nuevo.parcial").exists()); assert_eq!((x.copied, x.same, x.old), (0, n, 0), "{x:?}"); assert!(!b.join("Anteriores/2").exists());
        // cambio, borrado y archivo nuevo
        w(&f[0].join("a.txt"), "dos", T + 100); fs::remove_file(f[2].join("c.jpg")).unwrap(); w(&f[2].join("n/d.jpg"), "nueva", T + 2);
        let x = go("3"); assert_eq!((x.copied, x.old, x.errors.len()), (2, 2, 0), "{x:?}");
        assert_eq!(r(b.join("Actual/Documentos/a.txt")), "dos"); assert_eq!(r(b.join("Anteriores/3/Documentos/a.txt")), "uno"); assert_eq!(r(b.join("Anteriores/3/Fotos/c.jpg")), "foto"); assert!(!b.join("Actual/Fotos/c.jpg").exists());
        // cambiado justo después de copiarlo y con el mismo tamaño
        let q = f[0].join("rapido"); fs::write(&q, "uno").unwrap(); go("3a"); fs::write(&q, "dos").unwrap(); assert_eq!(go("3b").copied, 1); assert_eq!(r(b.join("Actual/Documentos/rapido")), "dos"); assert_eq!(r(b.join("Anteriores/3b/Documentos/rapido")), "uno");
        fs::remove_file(&q).unwrap(); go("3c");
        // una carpeta que desaparece entera (disco sin montar) no se da por borrada
        fs::rename(&f[2], h.join("Otra")).unwrap(); let x = go("4"); assert_eq!((x.old, x.errors.len()), (0, 1)); assert_eq!(r(b.join("Actual/Fotos/n/d.jpg")), "nueva");
        // recuperar en otro equipo: lo que falta vuelve y lo que hay no se toca
        let h2 = t.join("home2"); w(&h2.join("Documentos/a.txt"), "mío", 9000);
        let x = restore(&b, &h2, &no, &|_, _| {}).unwrap(); assert_eq!((x.copied, x.same, x.errors.len()), (n - 1, 1, 0), "{x:?}");
        assert_eq!(r(h2.join("Documentos/a.txt")), "mío"); assert_eq!(r(h2.join("Documentos/raro: ¿qué? 100%25.txt")), "r"); assert_eq!(r(h2.join("Fotos/n/d.jpg")), "nueva");
        assert_eq!(h2.join("Fotos/n/d.jpg").metadata().unwrap().modified().unwrap(), UNIX_EPOCH + Duration::from_secs(T + 2));
        // cancelar no deja archivos a medias
        w(&h.join("Otra/x"), "x", 1); no.store(true, Ordering::Relaxed); assert!(run(&[h.join("Otra")], &h, &b, 0, "5", &no, &|_, _| {}).is_err());
        let mut left = vec![]; walk(&b, Path::new(""), Path::new(""), Path::new("/"), &mut left, &mut vec![]); assert!(!left.iter().any(|i| i.rel.to_string_lossy().contains("parcial")));
        let _ = fs::remove_dir_all(&t); let _ = fs::remove_dir_all(b);
    }
    #[test]
    fn nombres_y_fechas() {
        for n in ["normal.txt", "a:b", "100%", "%41", "fin.", "ñ?*", "50% hoy"] { assert_eq!(dec(&enc(n)), n); assert!(!enc(n).contains(|c| BAD.contains(c))); }
        let c = Conf { folders: vec!["/h/a=b".into()], uuid: "AB-1".into(), disk: "Mi disco".into(), every: Every::Day, keep_days: 30 }; assert_eq!(Conf::parse(&c.text()), c);
        assert!(c.due(None, 100) && !c.due(Some(1000), 1000 + 3600) && c.due(Some(1000), 1000 + 86400) && !Conf { every: Every::Manual, ..c.clone() }.due(None, 1) && !Conf { uuid: "".into(), ..c }.due(None, 1));
    }
    #[test]
    fn solo_caducan_las_nuestras() {
        let t = std::env::temp_dir().join(format!("buzz-prune-{}", std::process::id()));
        let recent = stamp(now() - 3600);
        for n in ["2020-01-01 10.00.00", "2020-mis cosas", &recent] { fs::create_dir_all(t.join(n)).unwrap(); }
        prune(&t, 90); assert!(!t.join("2020-01-01 10.00.00").exists() && t.join("2020-mis cosas").exists() && t.join(&recent).exists()); let _ = fs::remove_dir_all(t);
    }
}

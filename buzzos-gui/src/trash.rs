//! Papelera de reciclaje, con el formato de freedesktop.org (la entienden también gio y los programas GTK/Qt):
//! ~/.local/share/Trash en el disco de la carpeta personal y «.Trash-UID» en la raíz de cada uno de los demás.
//! En cada una, files/NOMBRE es lo eliminado e info/NOMBRE.trashinfo dice de dónde venía y cuándo se eliminó.
use std::{
    fs, io,
    os::unix::{ffi::{OsStrExt, OsStringExt}, fs::{DirBuilderExt, MetadataExt, PermissionsExt}},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// dónde está ahora y su .trashinfo
    pub path: PathBuf, pub info: PathBuf,
    /// dónde estaba
    pub from: PathBuf,
    /// «AAAA-MM-DDThh:mm:ss», hora local
    pub when: String,
}
impl Item { pub fn name(&self) -> String { self.from.file_name().unwrap_or_default().to_string_lossy().into_owned() } }

#[derive(Debug)]
pub enum Why {
    /// ese disco no admite papelera: solo se puede eliminar del todo
    NoTrash,
    Err(String),
}

fn uid() -> u32 { fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0) }

/// Papelera de la carpeta personal
pub fn home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share")).join("Trash")
}

/// Raíz del disco en el que está una carpeta
fn top(dir: &Path) -> Option<PathBuf> {
    let mut d = dir.canonicalize().ok()?;
    let dev = fs::metadata(&d).ok()?.dev();
    while let Some(p) = d.parent().filter(|p| fs::metadata(p).is_ok_and(|m| m.dev() == dev)) { d = p.to_path_buf(); }
    Some(d)
}

/// Una papelera ajena o que sea un enlace no vale: llevaría los archivos a donde quisiera otro
fn mine(t: &Path) -> bool { t.symlink_metadata().is_ok_and(|m| m.is_dir() && (m.uid() == uid() || fs::metadata(t.parent().unwrap_or(t)).is_ok_and(|p| p.uid() == m.uid()))) }

fn ready(t: &Path) -> io::Result<()> {
    for d in [t.to_path_buf(), t.join("files"), t.join("info")] {
        match fs::DirBuilder::new().recursive(d == *t).mode(0o700).create(&d) { Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e), _ => {} }
    }
    if mine(t) { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
}

fn enc(p: &Path) -> String {
    p.as_os_str().as_bytes().iter().map(|&b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
fn dec(s: &str) -> PathBuf {
    let (b, mut o, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => { o.push(c); i += 3; }
            (c, _) => { o.push(c); i += 1; }
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(o))
}

/// Carpeta real y nombre, sin seguir el propio elemento si es un enlace
fn real(p: &Path) -> Option<PathBuf> { Some(p.parent()?.canonicalize().ok()?.join(p.file_name()?)) }

fn say(name: &str, e: io::Error) -> Why {
    Why::Err(match e.kind() { io::ErrorKind::PermissionDenied => format!("«{name}»: no tienes permiso"), _ => format!("«{name}»: {e}") })
}

/// Manda algo a la papelera de su disco. Es un cambio de nombre: no copia nada y no depende del tamaño
pub fn put(p: &Path) -> Result<Item, Why> {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
    let full = real(p).ok_or_else(|| Why::Err(format!("«{name}» no se puede eliminar")))?;
    let meta = full.symlink_metadata().map_err(|e| say(&name, e))?;
    let ht = home();
    let hreal = { let _ = ready(&ht); ht.canonicalize().unwrap_or_else(|_| ht.clone()) };
    if hreal.starts_with(&full) { return Err(Why::Err(format!("«{name}» contiene la Papelera y no se puede eliminar"))); }
    let dir = full.parent().unwrap();
    let dev = fs::metadata(dir).map_err(|e| say(&name, e))?.dev();
    // un disco montado no se tira: se expulsa
    if meta.is_dir() && meta.dev() != dev { return Err(Why::Err(format!("«{name}» es un disco; expúlsalo en vez de eliminarlo"))); }
    let (t, base) = if fs::metadata(&ht).is_ok_and(|m| m.dev() == dev) { (ht, None) } else {
        let top = top(dir).ok_or(Why::NoTrash)?;
        let t = top.join(format!(".Trash-{}", uid()));
        ready(&t).map_err(|_| Why::NoTrash)?;
        (t, Some(top))
    };
    if full.starts_with(&hreal) || full.starts_with(&t) { return Err(Why::Err(format!("«{name}» ya está en la Papelera"))); }
    ready(&t).map_err(|_| Why::NoTrash)?;
    let when = chrono_now();
    let shown = base.as_ref().and_then(|b| full.strip_prefix(b).ok()).unwrap_or(&full);
    let text = format!("[Trash Info]\nPath={}\nDeletionDate={when}\n", enc(shown));
    // el .trashinfo creado en exclusiva reserva el nombre; los muy largos se acortan para que quepa la extensión
    let short: String = { let mut s = name.clone(); while s.len() > 200 { s.pop(); } s };
    let (stem, ext) = match short.rsplit_once('.') { Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")), _ => (short.clone(), String::new()) };
    for n in 1..100_000u32 {
        let nm = if n == 1 { short.clone() } else { format!("{stem}.{n}{ext}") };
        let (dst, info) = (t.join("files").join(&nm), t.join("info").join(format!("{nm}.trashinfo")));
        if dst.symlink_metadata().is_ok() { continue; }
        match fs::OpenOptions::new().write(true).create_new(true).open(&info) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Why::NoTrash),
            Ok(mut f) => {
                if let Err(e) = io::Write::write_all(&mut f, text.as_bytes()) { let _ = fs::remove_file(&info); return Err(say(&name, e)); }
                if let Err(e) = fs::rename(&full, &dst) {
                    let _ = fs::remove_file(&info);
                    return Err(if matches!(e.raw_os_error(), Some(18 | 38 | 95)) { Why::NoTrash } else { say(&name, e) });
                }
                return Ok(Item { path: dst, info, from: full, when });
            }
        }
    }
    Err(Why::NoTrash)
}

fn chrono_now() -> String {
    // la hora local la da date: evita cargar otra biblioteca solo para esto
    std::process::Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| s.len() == 19).unwrap_or_else(|| "1970-01-01T00:00:00".into())
}

/// Papeleras que hay: la personal y la de cada disco montado en /run/media
fn all() -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut v = vec![(home(), None)];
    let me = uid();
    for l in fs::read_to_string("/proc/self/mounts").unwrap_or_default().lines() {
        let Some(m) = l.split(' ').nth(1).filter(|m| m.starts_with("/run/media/") || m.starts_with("/mnt") || *m == "/tmp" || *m == "/home") else { continue };
        let top = PathBuf::from(m.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\"));
        v.push((top.join(format!(".Trash-{me}")), Some(top)));
    }
    v.retain(|(t, _)| mine(t));
    v
}

/// Lo que hay en todas las papeleras, lo último eliminado primero
pub fn list() -> Vec<Item> {
    let mut v = vec![];
    for (t, top) in all() {
        for e in fs::read_dir(t.join("files")).into_iter().flatten().flatten() {
            let mut n = e.file_name(); n.push(".trashinfo");
            let info = t.join("info").join(n);
            let text = fs::read_to_string(&info).unwrap_or_default();
            let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')));
            let p = get("Path").map(dec);
            // una ruta relativa no puede salirse de su disco
            let from = match (p, &top) {
                (Some(p), _) if p.is_absolute() && p.file_name().is_some() => p,
                (Some(p), Some(top)) if p.file_name().is_some() && p.components().all(|c| matches!(c, Component::Normal(_))) => top.join(p),
                // sin datos de origen: a la carpeta personal, con el nombre que tenga
                _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(e.file_name()),
            };
            v.push(Item { path: e.path(), info, from, when: get("DeletionDate").unwrap_or("").chars().take(19).collect() });
        }
    }
    v.sort_by(|a, b| b.when.cmp(&a.when).then(a.from.cmp(&b.from)));
    v
}

pub fn is_empty() -> bool { all().iter().all(|(t, _)| fs::read_dir(t.join("files")).map_or(true, |mut d| d.next().is_none())) }

pub fn find(p: &Path) -> Option<Item> {
    if !p.components().any(|c| matches!(c, Component::Normal(n) if n == "Trash" || n.as_bytes().starts_with(b".Trash-"))) { return None; }
    list().into_iter().find(|i| i.path == p)
}

/// Devuelve algo a su sitio (o a `dir`). Nunca pisa lo que haya ahora: si el nombre está cogido le pone «(2)»
pub fn restore(i: &Item, dir: Option<&Path>) -> Result<PathBuf, String> {
    let name = i.name();
    let err = |e: io::Error| match say(&name, e) { Why::Err(m) => m, Why::NoTrash => String::new() };
    let dir = dir.or(i.from.parent()).unwrap_or(Path::new("/")).to_path_buf();
    fs::create_dir_all(&dir).map_err(err)?;
    let to = crate::free_name(&dir, &name);
    match fs::rename(&i.path, &to) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(18) => {
            // a otro disco: se copia entero y solo entonces se quita de la papelera
            if let Err(e) = crate::copy_rec(&i.path, &to) { let _ = wipe(&to); return Err(err(e)); }
            wipe(&i.path).map_err(err)?;
        }
        Err(e) => return Err(err(e)),
    }
    let _ = fs::remove_file(&i.info);
    Ok(to)
}

/// Elimina del todo, sin seguir enlaces. Las carpetas propias de solo lectura se abren para poder vaciarlas
pub fn wipe(p: &Path) -> io::Result<()> {
    let m = p.symlink_metadata()?;
    if !m.is_dir() { return fs::remove_file(p); }
    if m.mode() & 0o700 != 0o700 { let _ = fs::set_permissions(p, fs::Permissions::from_mode(m.mode() | 0o700)); }
    for e in fs::read_dir(p)? { wipe(&e?.path())?; }
    fs::remove_dir(p)
}

/// Elimina del todo algo que está en la papelera
pub fn purge(i: &Item) -> Result<(), String> {
    match wipe(&i.path) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(match say(&i.name(), e) { Why::Err(m) => m, Why::NoTrash => String::new() }), _ => {} }
    let _ = fs::remove_file(&i.info);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn papelera() {
        let t = std::env::temp_dir().join(format!("buzz-trash-{}", std::process::id()));
        let _ = wipe(&t);
        fs::create_dir_all(t.join("docs/sub")).unwrap();
        let t = t.canonicalize().unwrap();
        unsafe { std::env::set_var("XDG_DATA_HOME", t.join("data")); }
        let f = t.join("docs/añ o%20.txt");
        fs::write(&f, "uno").unwrap();
        let a = put(&f).unwrap();
        assert!(!f.exists() && a.path.starts_with(t.join("data/Trash/files")));
        // dos con el mismo nombre conviven y cada uno recuerda lo suyo
        fs::write(&f, "dos").unwrap();
        let b = put(&f).unwrap();
        assert_ne!(a.path, b.path);
        let l: Vec<_> = list().into_iter().filter(|i| i.path.starts_with(&t)).collect();
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|i| i.from == f && i.when.len() == 19));
        // restaurar no pisa lo que haya ahora, y rehace la carpeta si ya no está
        fs::write(&f, "nuevo").unwrap();
        let r = restore(&a, None).unwrap();
        assert_eq!((fs::read_to_string(&f).unwrap(), fs::read_to_string(&r).unwrap()), ("nuevo".into(), "uno".into()));
        let d = put(&t.join("docs")).unwrap();
        let r = restore(&b, None).unwrap();
        assert_eq!((r.clone(), fs::read_to_string(&r).unwrap()), (f.clone(), "dos".into()));
        // ni la papelera, ni quien la contiene, ni lo que ya está dentro
        assert!(put(&t.join("data/Trash")).is_err() && put(&t).is_err() && put(&d.path).is_err());
        assert!(find(&d.path).is_some() && find(&r).is_none());
        // un enlace se tira él, no a donde apunta; y vaciar tampoco lo sigue
        fs::write(t.join("queda"), "x").unwrap();
        std::os::unix::fs::symlink(t.join("queda"), t.join("enlace")).unwrap();
        purge(&put(&t.join("enlace")).unwrap()).unwrap();
        std::os::unix::fs::symlink(&t, d.path.join("sub/fuera")).unwrap();
        fs::set_permissions(d.path.join("sub"), fs::Permissions::from_mode(0o500)).unwrap();
        purge(&d).unwrap();
        assert!(t.join("queda").exists() && !d.path.exists() && !d.info.exists());
        assert!(list().iter().all(|i| !i.path.starts_with(&t)));
        wipe(&t).unwrap();
    }
}

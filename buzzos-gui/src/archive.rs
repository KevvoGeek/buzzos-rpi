//! Archivos comprimidos: lee ZIP, 7z, RAR, TAR.*, ISO, CAB, DEB, BPK… y crea ZIP, 7z y TAR.* con libarchive.
//! La biblioteca se carga al usarla (libarchive.so.13), así compilar no necesita sus cabeceras.
//! La extracción la hace este módulo, no libarchive: nada sale de la carpeta destino (ni con «..», ni con rutas
//! absolutas, ni a través de enlaces simbólicos) y nunca se sobrescribe un archivo que ya exista.
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Mutex, OnceLock};

type P = *mut c_void;

macro_rules! api {
    ($($name:ident: fn($($t:ty),*) -> $r:ty;)*) => {
        #[allow(non_snake_case)]
        struct Api { $($name: unsafe extern "C" fn($($t),*) -> $r,)* _lib: Library }
        impl Api {
            fn load() -> Result<Api, String> {
                extern "C" { fn setlocale(c: c_int, l: *const c_char) -> *mut c_char; }
                // SAFETY: firmas copiadas de archive.h / archive_entry.h (ABI estable de libarchive.so.13)
                unsafe {
                    // libarchive convierte los nombres según LC_CTYPE: hace falta un UTF-8
                    for l in [c"", c"C.UTF-8", c"es_ES.UTF-8"] {
                        let r = setlocale(0, l.as_ptr());
                        if !r.is_null() && CStr::from_ptr(r).to_string_lossy().to_lowercase().replace('-', "").contains("utf8") { break; }
                    }
                    let lib = Library::new("libarchive.so.13").map_err(|e| format!("falta libarchive: {e}"))?;
                    Ok(Api { $($name: *lib.get(concat!("archive_", stringify!($name), "\0").as_bytes()).map_err(|e| e.to_string())?,)* _lib: lib })
                }
            }
        }
    };
}
api! {
    error_string: fn(P) -> *const c_char;
    filter_bytes: fn(P, c_int) -> i64;
    read_new: fn() -> P;
    read_free: fn(P) -> c_int;
    read_support_filter_all: fn(P) -> c_int;
    read_support_format_all: fn(P) -> c_int;
    read_support_format_raw: fn(P) -> c_int;
    read_add_passphrase: fn(P, *const c_char) -> c_int;
    read_open_filename: fn(P, *const c_char, usize) -> c_int;
    read_next_header: fn(P, *mut P) -> c_int;
    read_data_block: fn(P, *mut *const c_void, *mut usize, *mut i64) -> c_int;
    entry_pathname_utf8: fn(P) -> *const c_char;
    entry_pathname: fn(P) -> *const c_char;
    entry_symlink: fn(P) -> *const c_char;
    entry_hardlink: fn(P) -> *const c_char;
    entry_size: fn(P) -> i64;
    entry_mtime: fn(P) -> i64;
    entry_filetype: fn(P) -> u32;
    entry_perm: fn(P) -> u32;
    entry_is_encrypted: fn(P) -> c_int;
    write_new: fn() -> P;
    write_free: fn(P) -> c_int;
    write_close: fn(P) -> c_int;
    write_set_format_zip: fn(P) -> c_int;
    write_set_format_7zip: fn(P) -> c_int;
    write_set_format_pax_restricted: fn(P) -> c_int;
    write_add_filter_gzip: fn(P) -> c_int;
    write_add_filter_xz: fn(P) -> c_int;
    write_add_filter_zstd: fn(P) -> c_int;
    write_set_options: fn(P, *const c_char) -> c_int;
    write_set_passphrase: fn(P, *const c_char) -> c_int;
    write_open_filename: fn(P, *const c_char) -> c_int;
    write_header: fn(P, P) -> c_int;
    write_data: fn(P, *const c_void, usize) -> isize;
    entry_new: fn() -> P;
    entry_free: fn(P) -> ();
    entry_set_pathname_utf8: fn(P, *const c_char) -> ();
    entry_set_symlink_utf8: fn(P, *const c_char) -> ();
    entry_set_size: fn(P, i64) -> ();
    entry_set_mtime: fn(P, i64, i64) -> ();
    entry_set_filetype: fn(P, u32) -> ();
    entry_set_perm: fn(P, u32) -> ();
}

fn api() -> Result<&'static Api, String> {
    static A: OnceLock<Result<Api, String>> = OnceLock::new();
    A.get_or_init(Api::load).as_ref().map_err(|e| e.clone())
}

const EOF: c_int = 1;
const WARN: c_int = -20;
const REG: u32 = 0o100000;
const LNK: u32 = 0o120000;
const DIR: u32 = 0o040000;

#[derive(Debug, Clone, PartialEq)]
pub enum Error { Password, WrongPassword, Cancelled, Other(String) }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Password => write!(f, "El archivo está protegido con contraseña"), Error::WrongPassword => write!(f, "La contraseña no es correcta"),
            Error::Cancelled => write!(f, "Cancelado"), Error::Other(s) => write!(f, "{s}"),
        }
    }
}
impl From<String> for Error { fn from(s: String) -> Self { Error::Other(s) } }
type Res<T> = Result<T, Error>;

/// Avance compartido con la interfaz
#[derive(Default)]
pub struct Progress { pub done: AtomicU64, pub total: AtomicU64, pub cancel: AtomicBool, pub current: Mutex<String> }
impl Progress {
    pub fn frac(&self) -> f32 { let t = self.total.load(Relaxed); if t == 0 { 0.0 } else { (self.done.load(Relaxed) as f32 / t as f32).min(1.0) } }
    fn check(&self) -> Res<()> { if self.cancel.load(Relaxed) { Err(Error::Cancelled) } else { Ok(()) } }
}

/// Elemento de un archivo; `path` ya está limpio (relativo, sin «..»)
#[derive(Debug, Clone, PartialEq)]
pub struct Item { pub path: String, pub dir: bool, pub link: bool, pub size: u64, pub mtime: i64, pub encrypted: bool }

const EXTS: [&str; 24] = ["zip", "7z", "rar", "tar", "tgz", "txz", "tbz", "tbz2", "tzst", "gz", "xz", "bz2", "zst", "lz4", "lzma", "cab", "iso", "cpio", "deb", "rpm", "bpk", "jar", "lha", "xar"];
/// ¿Es un archivo comprimido por su extensión?
pub fn is_archive(name: &str) -> bool { name.rsplit_once('.').is_some_and(|(a, e)| !a.is_empty() && EXTS.contains(&e.to_lowercase().as_str())) }

/// Nombre sin la extensión («fotos.tar.gz» → «fotos»)
pub fn stem(name: &str) -> String {
    let mut s = name;
    if let Some((a, e)) = s.rsplit_once('.') { if !a.is_empty() && EXTS.contains(&e.to_lowercase().as_str()) { s = a; } }
    if s.len() > 4 && s.is_char_boundary(s.len() - 4) && s[s.len() - 4..].eq_ignore_ascii_case(".tar") { s = &s[..s.len() - 4]; }
    s.to_string()
}

/// Ruta relativa segura, o None si intenta salir de la carpeta o está vacía
fn clean(p: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in Path::new(p).components() {
        match c { Component::Normal(x) => out.push(x), Component::CurDir | Component::RootDir => {}, _ => return None }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

unsafe fn text(p: *const c_char) -> String { if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } }

struct Reader { a: P, api: &'static Api, raw_name: Option<String>, pass: bool }
impl Drop for Reader { fn drop(&mut self) { unsafe { (self.api.read_free)(self.a); } } }
impl Reader {
    fn open(path: &Path, pass: Option<&str>) -> Res<Reader> {
        let api = api()?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lower = name.to_lowercase();
        // un .gz/.xz… que no es un tar lleva un único archivo sin nombre
        let single = [".gz", ".xz", ".bz2", ".zst", ".lz4", ".lzma"].iter().any(|e| lower.ends_with(e));
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::Other("ruta no válida".into()))?;
        unsafe {
            let a = (api.read_new)();
            if a.is_null() { return Err(Error::Other("sin memoria".into())); }
            let r = Reader { a, api, raw_name: single.then(|| stem(&name)), pass: pass.is_some() };
            (api.read_support_filter_all)(a); (api.read_support_format_all)(a);
            if single { (api.read_support_format_raw)(a); }
            if let Some(p) = pass {
                let p = CString::new(p).map_err(|_| Error::WrongPassword)?;
                if (api.read_add_passphrase)(a, p.as_ptr()) != 0 { return Err(r.err()); }
            }
            if (api.read_open_filename)(a, c.as_ptr(), 1 << 16) != 0 { return Err(r.err()); }
            Ok(r)
        }
    }
    fn err(&self) -> Error {
        let s = unsafe { text((self.api.error_string)(self.a)) };
        let l = s.to_lowercase();
        if l.contains("incorrect passphrase") { Error::WrongPassword }
        else if l.contains("passphrase") { if self.pass { Error::WrongPassword } else { Error::Password } }
        else if l.contains("encrypt") || l.contains("crypto") { Error::Other("Está cifrado con un método que BuzzOS no puede abrir todavía (RAR o 7z con contraseña)".into()) }
        else if l.contains("unrecognized archive format") { Error::Other("No es un archivo comprimido o está dañado".into()) }
        else if l.contains("truncated") { Error::Other(format!("El archivo está incompleto o dañado ({s})")) }
        else if s.is_empty() { Error::Other("No se pudo leer el archivo".into()) } else { Error::Other(s) }
    }
    /// Siguiente elemento: (entrada, ruta original)
    fn next(&self) -> Res<Option<(P, String)>> {
        unsafe {
            let mut e: P = std::ptr::null_mut();
            let r = (self.api.read_next_header)(self.a, &mut e);
            if r == EOF { return Ok(None); }
            if r < WARN { return Err(self.err()); }
            let mut n = text((self.api.entry_pathname_utf8)(e));
            if n.is_empty() { n = text((self.api.entry_pathname)(e)); }
            if n == "data" { if let Some(r) = &self.raw_name { n = r.clone(); } }
            Ok(Some((e, n)))
        }
    }
    fn data(&self, mut f: impl FnMut(&[u8], u64) -> Res<()>) -> Res<()> {
        loop {
            let (mut p, mut n, mut off) = (std::ptr::null(), 0usize, 0i64);
            let r = unsafe { (self.api.read_data_block)(self.a, &mut p, &mut n, &mut off) };
            if r == EOF { return Ok(()); }
            if r < WARN { return Err(self.err()); }
            // SAFETY: libarchive garantiza n bytes válidos en p hasta la siguiente llamada
            if n > 0 && !p.is_null() { f(unsafe { std::slice::from_raw_parts(p as *const u8, n) }, off.max(0) as u64)?; }
        }
    }
    fn track(&self, pr: &Progress) { pr.done.store(unsafe { (self.api.filter_bytes)(self.a, -1) }.max(0) as u64, Relaxed); }
}

/// Contenido del archivo (sin extraer)
pub fn list(path: &Path, pass: Option<&str>) -> Res<Vec<Item>> {
    let r = Reader::open(path, pass)?;
    let mut v = vec![];
    while let Some((e, name)) = r.next()? {
        let Some(p) = clean(&name) else { continue };
        let a = r.api;
        unsafe {
            let ft = (a.entry_filetype)(e);
            v.push(Item { path: p.to_string_lossy().into_owned(), dir: ft == DIR, link: ft == LNK, size: (a.entry_size)(e).max(0) as u64,
                mtime: (a.entry_mtime)(e), encrypted: (a.entry_is_encrypted)(e) == 1 });
        }
        if v.len() > 500_000 { return Err(Error::Other("Tiene demasiados elementos".into())); }
    }
    Ok(v)
}

/// Nombre libre en la misma carpeta: «foto (2).png»
pub fn free_path(p: &Path) -> PathBuf {
    if p.symlink_metadata().is_err() { return p.to_path_buf(); }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let st = if is_archive(&name) { stem(&name) } else { name.rsplit_once('.').filter(|(a, _)| !a.is_empty()).map(|(a, _)| a.to_string()).unwrap_or(name.clone()) };
    let ext = name[st.len()..].to_string();
    (2..).map(|n| p.with_file_name(format!("{st} ({n}){ext}"))).find(|q| q.symlink_metadata().is_err()).unwrap()
}

/// Crea las carpetas de `rel` dentro de `dest` sin atravesar enlaces simbólicos
fn make_dirs(dest: &Path, rel: &Path) -> Res<PathBuf> {
    let mut p = dest.to_path_buf();
    for c in rel.components() {
        p.push(c);
        match p.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(Error::Other(format!("«{}» ya existe y no es una carpeta", p.display()))),
            Err(_) => fs::create_dir(&p).map_err(|e| Error::Other(format!("{}: {e}", p.display())))?,
        }
    }
    Ok(p)
}

/// ¿El enlace `rel` → `target` se queda dentro de la carpeta extraída?
fn link_inside(rel: &Path, target: &str) -> bool {
    if target.is_empty() || target.starts_with('/') { return false; }
    let mut depth = rel.components().count() as i32 - 1;
    for c in Path::new(target).components() {
        match c { Component::Normal(_) => depth += 1, Component::ParentDir => { depth -= 1; if depth < 0 { return false; } }, Component::CurDir => {}, _ => return false }
    }
    true
}

#[derive(Debug, Default, PartialEq)]
pub struct Summary { pub files: u64, pub bytes: u64, pub skipped: u64, pub renamed: u64 }

/// Extrae en `dest` (se crea). `only`: rutas elegidas (archivos o carpetas con su contenido); vacío = todo
pub fn extract(path: &Path, dest: &Path, only: &[String], pass: Option<&str>, pr: &Progress) -> Res<Summary> {
    pr.total.store(fs::metadata(path).map(|m| m.len()).unwrap_or(0), Relaxed);
    let io = |p: &Path, e: std::io::Error| Error::Other(format!("{}: {e}", p.display()));
    fs::create_dir_all(dest).map_err(|e| io(dest, e))?;
    let r = Reader::open(path, pass)?;
    let a = r.api;
    let mut sum = Summary::default();
    let mut links: Vec<(PathBuf, String)> = vec![];
    let mut dirs: Vec<(PathBuf, i64)> = vec![];
    // archivo extraído para cada ruta original (los enlaces duros se resuelven copiando)
    let mut written: std::collections::HashMap<PathBuf, PathBuf> = Default::default();
    while let Some((e, name)) = r.next()? {
        pr.check()?; r.track(pr);
        let Some(rel) = clean(&name) else { sum.skipped += 1; continue };
        let rs = rel.to_string_lossy();
        if !only.is_empty() && !only.iter().any(|o| rs == o.as_str() || rs.strip_prefix(o.as_str()).is_some_and(|t| t.starts_with('/'))) { continue; }
        *pr.current.lock().unwrap() = rs.to_string();
        let (ft, perm, mtime, hard, sym) = unsafe { ((a.entry_filetype)(e), (a.entry_perm)(e), (a.entry_mtime)(e), text((a.entry_hardlink)(e)), text((a.entry_symlink)(e))) };
        if ft == DIR && hard.is_empty() { let d = make_dirs(dest, &rel)?; dirs.push((d, mtime)); continue; }
        let parent = make_dirs(dest, rel.parent().unwrap_or(Path::new("")))?;
        let want = parent.join(rel.file_name().unwrap());
        if !hard.is_empty() {
            match clean(&hard).and_then(|h| written.get(&h).cloned()) {
                Some(src) => { let to = free_path(&want); fs::copy(&src, &to).map_err(|e| io(&to, e))?; sum.files += 1; written.insert(rel, to); }
                None => sum.skipped += 1,
            }
            continue;
        }
        if ft == LNK { if link_inside(&rel, &sym) { links.push((want, sym)); } else { sum.skipped += 1; } continue; }
        // dispositivos, tuberías…: no se crean
        if ft != REG && ft != 0 { sum.skipped += 1; continue; }
        let to = free_path(&want);
        if to != want { sum.renamed += 1; }
        // create_new: si algo aparece en ese sitio entre medias, falla en vez de pisarlo. Sin setuid/setgid
        let mode = if perm & 0o111 != 0 { 0o755 } else { 0o644 };
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&to).map_err(|e| io(&to, e))?;
        let res = r.data(|b, off| {
            pr.check()?; r.track(pr);
            use std::os::unix::fs::FileExt;
            f.write_all_at(b, off).map_err(|e| io(&to, e))?; sum.bytes += b.len() as u64; Ok(())
        });
        if let Err(e) = res { drop(f); let _ = fs::remove_file(&to); return Err(e); }
        // huecos al final de un archivo disperso
        let size = unsafe { (a.entry_size)(e) }.max(0) as u64;
        if f.metadata().is_ok_and(|m| m.len() < size) { let _ = f.set_len(size); }
        set_mtime(&f, mtime);
        let _ = f.flush();
        sum.files += 1; written.insert(rel, to);
    }
    // al final, para que ningún archivo se escriba a través de ellos
    for (p, t) in links { if std::os::unix::fs::symlink(&t, free_path(&p)).is_ok() { sum.files += 1; } else { sum.skipped += 1; } }
    for (d, t) in dirs.iter().rev() { if let Ok(f) = fs::File::open(d) { set_mtime(&f, *t); } }
    pr.done.store(pr.total.load(Relaxed), Relaxed);
    Ok(sum)
}

fn set_mtime(f: &fs::File, t: i64) {
    if t > 0 { let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t as u64)); }
}

/// Lee todo sin escribir nada: comprueba sumas y contraseña
pub fn test(path: &Path, pass: Option<&str>, pr: &Progress) -> Res<Summary> {
    pr.total.store(fs::metadata(path).map(|m| m.len()).unwrap_or(0), Relaxed);
    let r = Reader::open(path, pass)?;
    let mut s = Summary::default();
    while let Some((_, n)) = r.next()? {
        *pr.current.lock().unwrap() = n;
        r.data(|b, _| { pr.check()?; r.track(pr); s.bytes += b.len() as u64; Ok(()) })?;
        s.files += 1;
    }
    Ok(s)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format { Zip, SevenZip, TarGz, TarXz, TarZst }
impl Format {
    pub const ALL: [Format; 5] = [Format::Zip, Format::SevenZip, Format::TarGz, Format::TarXz, Format::TarZst];
    pub fn ext(self) -> &'static str { match self { Format::Zip => "zip", Format::SevenZip => "7z", Format::TarGz => "tar.gz", Format::TarXz => "tar.xz", Format::TarZst => "tar.zst" } }
    pub fn label(self) -> &'static str {
        match self { Format::Zip => "ZIP (compatible con todo)", Format::SevenZip => "7z (ocupa menos)", Format::TarGz => "TAR.GZ", Format::TarXz => "TAR.XZ (ocupa menos)", Format::TarZst => "TAR.ZST (el más rápido)" }
    }
}

/// Comprime archivos y carpetas en `out` (no puede existir). Con contraseña solo en ZIP (AES-256)
pub fn create(out: &Path, inputs: &[PathBuf], fmt: Format, pass: Option<&str>, pr: &Progress) -> Res<Summary> {
    if out.symlink_metadata().is_ok() { return Err(Error::Other(format!("Ya existe «{}»", out.display()))); }
    if pass.is_some() && fmt != Format::Zip { return Err(Error::Other("La contraseña solo está disponible en ZIP".into())); }
    // lista de lo que entra: (ruta en disco, nombre dentro)
    let mut all: Vec<(PathBuf, String, fs::Metadata)> = vec![];
    for i in inputs {
        let base = i.file_name().ok_or_else(|| Error::Other("ruta no válida".into()))?.to_string_lossy().into_owned();
        let mut stack = vec![(i.clone(), base)];
        while let Some((p, n)) = stack.pop() {
            pr.check()?;
            let m = p.symlink_metadata().map_err(|e| Error::Other(format!("{}: {e}", p.display())))?;
            if m.is_dir() {
                let mut kids: Vec<_> = fs::read_dir(&p).map_err(|e| Error::Other(format!("{}: {e}", p.display())))?.flatten().map(|e| (e.path(), format!("{n}/{}", e.file_name().to_string_lossy()))).collect();
                kids.sort_by(|a, b| b.1.cmp(&a.1)); stack.extend(kids);
            } else if !m.is_file() && !m.file_type().is_symlink() { continue; }
            all.push((p, n, m));
        }
    }
    pr.total.store(all.iter().filter(|x| x.2.is_file()).map(|x| x.2.len()).sum::<u64>().max(1), Relaxed);
    // se escribe con otro nombre y se renombra al terminar: un fallo no deja un archivo a medias
    let tmp = out.with_file_name(format!(".{}.parte{}", out.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let r = write_all(&tmp, &all, fmt, pass, pr).and_then(|s| fs::rename(&tmp, out).map(|_| s).map_err(|e| Error::Other(e.to_string())));
    if r.is_err() { let _ = fs::remove_file(&tmp); }
    r
}

fn write_all(out: &Path, all: &[(PathBuf, String, fs::Metadata)], fmt: Format, pass: Option<&str>, pr: &Progress) -> Res<Summary> {
    let a = api()?;
    struct W(P, &'static Api);
    impl Drop for W { fn drop(&mut self) { unsafe { (self.1.write_free)(self.0); } } }
    let c = |s: &str| CString::new(s).map_err(|_| Error::Other("nombre no válido".into()));
    let mut sum = Summary::default();
    unsafe {
        let w = W((a.write_new)(), a);
        let fail = || Error::Other(text((a.error_string)(w.0)));
        let ok = |r: c_int| if r < WARN { Err(fail()) } else { Ok(()) };
        match fmt {
            Format::Zip => ok((a.write_set_format_zip)(w.0))?, Format::SevenZip => ok((a.write_set_format_7zip)(w.0))?,
            _ => ok((a.write_set_format_pax_restricted)(w.0))?,
        }
        match fmt {
            Format::TarGz => ok((a.write_add_filter_gzip)(w.0))?, Format::TarXz => ok((a.write_add_filter_xz)(w.0))?, Format::TarZst => ok((a.write_add_filter_zstd)(w.0))?, _ => {}
        }
        let opts = match fmt { Format::Zip if pass.is_some() => "zip:hdrcharset=UTF-8,zip:encryption=aes256", Format::Zip => "zip:hdrcharset=UTF-8", Format::TarXz => "xz:threads=0", Format::TarZst => "zstd:threads=0", _ => "" };
        if !opts.is_empty() { let r = (a.write_set_options)(w.0, c(opts)?.as_ptr()); if pass.is_some() { if r != 0 { return Err(fail()); } } }
        if let Some(p) = pass { if (a.write_set_passphrase)(w.0, c(p)?.as_ptr()) != 0 { return Err(fail()); } }
        ok((a.write_open_filename)(w.0, CString::new(out.as_os_str().as_bytes()).map_err(|_| Error::Other("ruta no válida".into()))?.as_ptr()))?;
        let mut buf = vec![0u8; 1 << 17];
        for (p, name, m) in all {
            pr.check()?; *pr.current.lock().unwrap() = name.clone();
            struct E(P, &'static Api);
            impl Drop for E { fn drop(&mut self) { unsafe { (self.1.entry_free)(self.0); } } }
            let e = E((a.entry_new)(), a);
            (a.entry_set_pathname_utf8)(e.0, c(name)?.as_ptr());
            (a.entry_set_mtime)(e.0, m.mtime(), 0);
            (a.entry_set_perm)(e.0, m.permissions().mode() & 0o777);
            if m.is_dir() { (a.entry_set_filetype)(e.0, DIR); ok((a.write_header)(w.0, e.0))?; continue; }
            if m.file_type().is_symlink() {
                let t = fs::read_link(p).map_err(|e| Error::Other(e.to_string()))?;
                (a.entry_set_filetype)(e.0, LNK); (a.entry_set_symlink_utf8)(e.0, c(&t.to_string_lossy())?.as_ptr());
                ok((a.write_header)(w.0, e.0))?; sum.files += 1; continue;
            }
            let mut f = fs::File::open(p).map_err(|e| Error::Other(format!("{}: {e}", p.display())))?;
            (a.entry_set_filetype)(e.0, REG); (a.entry_set_size)(e.0, m.len() as i64);
            ok((a.write_header)(w.0, e.0))?;
            let mut left = m.len();
            while left > 0 {
                pr.check()?;
                let want = buf.len().min(left as usize);
                let n = f.read(&mut buf[..want]).map_err(|e| Error::Other(format!("{}: {e}", p.display())))?;
                if n == 0 { return Err(Error::Other(format!("«{name}» cambió mientras se comprimía"))); }
                if (a.write_data)(w.0, buf.as_ptr().cast(), n) < 0 { return Err(fail()); }
                left -= n as u64; sum.bytes += n as u64; pr.done.fetch_add(n as u64, Relaxed);
            }
            sum.files += 1;
        }
        ok((a.write_close)(w.0))?;
    }
    Ok(sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("buzz-arch-{}-{n}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); d }
    fn sample(d: &Path) -> PathBuf {
        let s = d.join("Año ñ"); fs::create_dir_all(s.join("sub/vacía")).unwrap();
        fs::write(s.join("hola €.txt"), "hola\n".repeat(5000)).unwrap(); fs::write(s.join("sub/cero"), "").unwrap();
        fs::write(s.join("sub/run.sh"), "#!/bin/sh\n").unwrap(); fs::set_permissions(s.join("sub/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("../hola €.txt", s.join("sub/enlace")).unwrap(); s
    }
    #[test]
    fn ida_y_vuelta_en_todos_los_formatos() {
        let d = dir("rt"); let s = sample(&d);
        for f in Format::ALL {
            let out = d.join(format!("a.{}", f.ext())); let pr = Progress::default();
            create(&out, &[s.clone()], f, None, &pr).unwrap();
            let l = list(&out, None).unwrap();
            assert!(l.iter().any(|i| i.path == "Año ñ/hola €.txt" && i.size == 25000), "{f:?} {l:?}");
            let to = d.join(format!("x-{}", f.ext())); let r = extract(&out, &to, &[], None, &pr).unwrap();
            assert_eq!(r.skipped, 0, "{f:?}");
            assert_eq!(fs::read(to.join("Año ñ/hola €.txt")).unwrap(), fs::read(s.join("hola €.txt")).unwrap());
            assert!(to.join("Año ñ/sub/vacía").is_dir() && to.join("Año ñ/sub/cero").is_file());
            assert!(fs::metadata(to.join("Año ñ/sub/run.sh")).unwrap().mode() & 0o111 != 0, "{f:?}");
            assert_eq!(fs::read_link(to.join("Año ñ/sub/enlace")).unwrap(), Path::new("../hola €.txt"));
            assert!(test(&out, None, &pr).unwrap().files >= 4);
            assert!(create(&out, &[s.clone()], f, None, &pr).is_err(), "no debe sobrescribir");
        }
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn contrasena() {
        let d = dir("pw"); let s = sample(&d); let z = d.join("p.zip"); let pr = Progress::default();
        create(&z, &[s], Format::Zip, Some("clave ñ"), &pr).unwrap();
        assert!(list(&z, None).unwrap().iter().any(|i| i.encrypted));
        assert_eq!(extract(&z, &d.join("o1"), &[], None, &pr), Err(Error::Password));
        assert_eq!(extract(&z, &d.join("o2"), &[], Some("otra"), &pr), Err(Error::WrongPassword));
        assert_eq!(extract(&z, &d.join("o3"), &[], Some("clave ñ"), &pr).unwrap().skipped, 0);
        assert!(!fs::read(&z).unwrap().windows(10).any(|w| w == b"hola\nhola\n"));
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn solo_lo_elegido_sin_pisar_y_cancelar() {
        let d = dir("sel"); let s = sample(&d); let z = d.join("a.zip"); let pr = Progress::default();
        create(&z, &[s], Format::Zip, None, &pr).unwrap();
        let o = d.join("o");
        assert_eq!(extract(&z, &o, &["Año ñ/sub".into()], None, &pr).unwrap().files, 3);
        assert!(!o.join("Año ñ/hola €.txt").exists());
        fs::write(o.join("Año ñ/sub/run.sh"), "mío").unwrap();
        assert!(extract(&z, &o, &[], None, &pr).unwrap().renamed >= 1);
        assert_eq!(fs::read_to_string(o.join("Año ñ/sub/run.sh")).unwrap(), "mío");
        assert!(o.join("Año ñ/sub/run (2).sh").exists());
        pr.cancel.store(true, Relaxed);
        assert_eq!(extract(&z, &d.join("c"), &[], None, &pr), Err(Error::Cancelled));
        assert_eq!(create(&d.join("b.zip"), &[o], Format::Zip, None, &pr), Err(Error::Cancelled));
        assert!(!fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("parte") || e.file_name() == "b.zip"));
        fs::remove_dir_all(d).unwrap();
    }
    /// tar hecho a mano con rutas maliciosas
    fn evil(entries: &[(&str, u8, &str, &str)]) -> Vec<u8> {
        let mut t = vec![];
        for (name, kind, link, data) in entries {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes()); h[100..107].copy_from_slice(b"0004755");
            h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes()); h[136..147].copy_from_slice(b"00000000001");
            h[156] = *kind; h[157..157 + link.len()].copy_from_slice(link.as_bytes()); h[257..265].copy_from_slice(b"ustar\x0000");
            h[148..156].copy_from_slice(b"        "); let s: u32 = h.iter().map(|b| *b as u32).sum(); h[148..155].copy_from_slice(format!("{s:06o}\0").as_bytes());
            t.extend(h); t.extend(data.as_bytes()); t.resize(t.len().div_ceil(512) * 512, 0);
        }
        t.extend([0u8; 1024]); t
    }
    #[test]
    fn nada_sale_de_la_carpeta() {
        let d = dir("evil"); let fuera = d.join("fuera"); fs::create_dir(&fuera).unwrap(); let f = d.join("m.tar");
        let abs = fuera.join("abs"); let (abs, fs_) = (abs.to_str().unwrap(), fuera.to_str().unwrap());
        fs::write(&f, evil(&[("../fuera/a", b'0', "", "x"), (abs, b'0', "", "x"), ("l", b'2', fs_, ""), ("l/b", b'0', "", "x"), ("m", b'2', "../fuera", ""), ("m/c", b'0', "", "x"),
            ("ok/d", b'0', "", "x"), ("h", b'1', "../fuera/z", ""), ("fifo", b'6', "", ""), ("a/ln", b'2', "../../fuera", "")])).unwrap();
        let o = d.join("o"); let r = extract(&f, &o, &[], None, &Progress::default()).unwrap();
        assert_eq!(fs::read_dir(&fuera).unwrap().count(), 0, "se escribió fuera");
        assert!(o.join("ok/d").is_file() && r.skipped >= 5, "{r:?}");
        assert_eq!(fs::metadata(o.join("ok/d")).unwrap().mode() & 0o7000, 0, "sin setuid");
        assert!(!fs::read_dir(&o).unwrap().flatten().any(|e| e.path().is_symlink()));
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn gz_suelto_y_danados() {
        let d = dir("gz"); fs::write(d.join("nota.txt"), "hola").unwrap();
        assert!(std::process::Command::new("gzip").arg(d.join("nota.txt")).status().unwrap().success());
        extract(&d.join("nota.txt.gz"), &d.join("o"), &[], None, &Progress::default()).unwrap();
        assert_eq!(fs::read_to_string(d.join("o/nota.txt")).unwrap(), "hola");
        fs::write(d.join("malo.zip"), "esto no es un zip").unwrap();
        assert!(matches!(list(&d.join("malo.zip"), None), Err(Error::Other(_))));
        assert_eq!((stem("a.tar.gz"), stem("b.zip"), stem("c.d.7z"), stem(".zip")), ("a".into(), "b".into(), "c.d".into(), ".zip".into()));
        assert!(is_archive("X.ZIP") && !is_archive("x.txt") && !is_archive("zip"));
        fs::remove_dir_all(d).unwrap();
    }
}

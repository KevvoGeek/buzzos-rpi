//! TwoDrive: una carpeta igual en todos los equipos, copias de otras carpetas y envíos de un equipo a otro.
//! Cada archivo se parte en trozos de 8 MiB que se cifran aquí; el servidor no ve ni los nombres.
use crate::{account::un64, account::b64, crypto::{self, Key}, local, Error, Result, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, HashSet}, fs, io::{Read, Write}, os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt}, path::{Component, Path, PathBuf}, time::{Duration, SystemTime}};

const CHUNK: usize = 8 << 20;
/// lo borrado se guarda un mes en el servidor
const KEEP: u64 = 30 * 86400 * 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub path: String, pub size: u64, /// en segundos
    pub mtime: i64, pub exec: bool, pub hash: String, pub chunks: Vec<String>, pub from: String,
    /// en la papelera desde (milisegundos)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub trash: Option<u64>,
    /// versión anterior (solo en las copias)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub old: Option<Box<Old>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Old { pub at: u64, pub size: u64, pub mtime: i64, pub hash: String, pub chunks: Vec<String> }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Seen { mtime: i64, nsec: i64, size: u64, ino: u64, hash: String }
#[derive(Default, Serialize, Deserialize)]
struct Index { #[serde(default)] user: String, #[serde(default)] rev: i64, #[serde(default)] files: BTreeMap<String, (i64, File)>, /// lo último que estaba igual aquí y allí
    #[serde(default)] seen: BTreeMap<String, Seen> }

/// Lo que se va contando a la interfaz
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Status { pub state: String, pub detail: String, pub left: usize, pub at: u64 }
pub fn status_path() -> PathBuf { crate::data_dir().join("estado.json") }
pub fn status() -> Status { fs::read(status_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }

pub struct Folder<'a> {
    pub s: &'a Session, col: &'static str, pub root: PathBuf, index: PathBuf, ix: Index,
    /// copia: solo se sube, y se guarda la versión anterior
    backup: bool,
    pub say: Box<dyn FnMut(&str, usize) + 'a>,
    pub stop: Box<dyn Fn() -> bool + 'a>,
}

/// Ruta relativa limpia: lo que venga de fuera no puede salirse de la carpeta
pub fn clean(p: &str) -> Option<PathBuf> {
    let q = Path::new(p); if p.is_empty() || p.len() > 4000 || p.contains('\0') || !q.components().all(|c| matches!(c, Component::Normal(_))) { return None; } Some(q.components().collect())
}
/// La carpeta que contiene el archivo, creándola si hace falta y sin atravesar enlaces
fn safe_parent(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut d = root.to_path_buf();
    for c in rel.parent().into_iter().flat_map(|p| p.components()) {
        d.push(c);
        match fs::symlink_metadata(&d) { Ok(m) if m.is_dir() => {} Ok(_) => return Err(local(format!("{} no es una carpeta", d.display()))), Err(_) => fs::create_dir(&d).map_err(local)? }
    }
    Ok(d)
}
fn skip(n: &str) -> bool { n.starts_with(".buzz-") || n.starts_with(".~") || n.ends_with(".part") || n.ends_with(".crdownload") || n == ".Trash-1000" || n == "lost+found" }
fn seen_of(m: &fs::Metadata, hash: String) -> Seen { Seen { mtime: m.mtime(), nsec: m.mtime_nsec(), size: m.len(), ino: m.ino(), hash } }

pub fn scan(root: &Path) -> std::io::Result<BTreeMap<String, fs::Metadata>> {
    let mut out = BTreeMap::new(); let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d)? {
            let e = e?; let n = e.file_name(); let Some(n) = n.to_str() else { continue }; if skip(n) { continue; }
            let m = match e.path().symlink_metadata() { Ok(m) => m, Err(_) => continue };
            if m.is_dir() { todo.push(e.path()); } else if m.is_file() { if let Some(r) = e.path().strip_prefix(root).ok().and_then(|p| p.to_str()) { out.insert(r.to_string(), m); } }
        }
    }
    Ok(out)
}
fn hash_file(p: &Path) -> std::io::Result<String> { let mut f = fs::File::open(p)?; let mut h = Sha256::new(); std::io::copy(&mut f, &mut h)?; Ok(hex::encode(h.finalize())) }

/// Sube un archivo en trozos: (tamaño, huella, trozos). Si cambia mientras se sube, no vale
pub fn upload(s: &Session, p: &Path, stop: &dyn Fn() -> bool) -> Result<(u64, String, Vec<String>)> {
    let key = s.key("blob"); let mut f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p).map_err(local)?; let before = f.metadata().map_err(local)?;
    let (mut h, mut ids, mut size) = (Sha256::new(), vec![], 0u64); let mut b = vec![];
    let r = (|| loop {
        if stop() { return Err(Error::Local("Interrumpido".into())); }
        b.clear(); (&mut f).take(CHUNK as u64).read_to_end(&mut b).map_err(local)?; if b.is_empty() { return Ok(()); }
        h.update(&b); size += b.len() as u64; let id = crypto::new_id(); let c = key.seal(&id, &b); let mut n = 0;
        loop { match s.blob_put(&id, &c) { Ok(()) => break, Err(Error::Offline(_)) if n < 3 => { n += 1; std::thread::sleep(Duration::from_secs(2 << n)); } Err(e) => return Err(e) } } ids.push(id);
    })();
    let after = f.metadata().map_err(local)?; let moved = after.len() != size || after.mtime() != before.mtime() || after.mtime_nsec() != before.mtime_nsec();
    if r.is_err() || moved { for i in &ids { let _ = s.blob_del(i); } r?; return Err(local("El archivo ha cambiado mientras se subía")); }
    Ok((size, hex::encode(h.finalize()), ids))
}
/// Baja un archivo a `to` (que no existe hasta que está completo y comprobado)
pub fn download(s: &Session, chunks: &[String], hash: &str, mtime: i64, exec: bool, to: &Path) -> Result<()> {
    let key = s.key("blob"); let t = to.with_file_name(format!(".buzz-{}", crypto::new_id()));
    let r = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(if exec { 0o755 } else { 0o644 }).open(&t).map_err(local)?; let mut h = Sha256::new();
        for id in chunks { let d = key.open(id, &s.blob_get(id)?).ok_or_else(|| local("Un trozo del archivo está dañado"))?; h.update(&d); f.write_all(&d).map_err(local)?; }
        if hex::encode(h.finalize()) != hash { return Err(local("El archivo descargado no coincide con el original")); }
        f.sync_all().map_err(local)?; let _ = f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(mtime.max(0) as u64)); fs::rename(&t, to).map_err(local)
    })();
    if r.is_err() { let _ = fs::remove_file(&t); } r
}

/// Papelera del sistema (la misma del explorador)
fn to_trash(p: &Path) -> std::io::Result<()> {
    let t = crate::home().join(".local/share/Trash"); fs::create_dir_all(t.join("files"))?; fs::create_dir_all(t.join("info"))?;
    let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned(); let mut k = 0;
    let when = { let s = crate::store::now_ms() as libc::time_t / 1000; let mut m: libc::tm = unsafe { std::mem::zeroed() }; unsafe { libc::localtime_r(&s, &mut m) }; format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", m.tm_year + 1900, m.tm_mon + 1, m.tm_mday, m.tm_hour, m.tm_min, m.tm_sec) };
    let enc: String = p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    loop {
        let name = if k == 0 { n.clone() } else { format!("{n}.{k}") }; let i = t.join("info").join(format!("{name}.trashinfo"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&i) {
            Ok(mut f) => { write!(f, "[Trash Info]\nPath={enc}\nDeletionDate={when}\n")?; return fs::rename(p, t.join("files").join(&name)).inspect_err(|_| { let _ = fs::remove_file(&i); }); }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => k += 1, Err(e) => return Err(e),
        }
    }
}
fn free(p: &Path, tag: &str) -> PathBuf {
    let (stem, ext) = (p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
    (1..).map(|i| p.with_file_name(if i == 1 { format!("{stem} ({tag}){ext}") } else { format!("{stem} ({tag} {i}){ext}") })).find(|q| q.symlink_metadata().is_err()).unwrap()
}

#[derive(Default, Debug, PartialEq, Clone)]
pub struct Done { pub up: usize, pub down: usize, pub gone: usize, pub clash: Vec<String>, pub failed: Vec<(String, String)> }

impl<'a> Folder<'a> {
    pub fn cloud(s: &'a Session, root: PathBuf) -> Result<Self> { Self::open(s, "archivos", root, crate::data_dir().join("nube.json"), false) }
    /// `root` es la carpeta personal: las copias guardan rutas relativas a ella
    pub fn backup(s: &'a Session, root: PathBuf) -> Result<Self> { Self::open(s, "copias", root, crate::data_dir().join("copias.json"), true) }
    pub fn open(s: &'a Session, col: &'static str, root: PathBuf, index: PathBuf, backup: bool) -> Result<Self> {
        let ix: Index = match fs::read(&index) { Ok(b) => serde_json::from_slice(&b).unwrap_or_default(), Err(_) => Index::default() };
        // otra cuenta: se empieza de cero (lo de la carpeta se sube a la nueva)
        let ix = if ix.user == s.user { ix } else { Index { user: s.user.clone(), ..Default::default() } };
        Ok(Folder { s, col, root, index, ix, backup, say: Box::new(|_, _| {}), stop: Box::new(|| false) })
    }
    fn save(&self) -> Result<()> { crate::write_private(&self.index, &serde_json::to_vec(&self.ix).unwrap()).map_err(local) }
    fn key(&self) -> Key { self.s.key(&format!("col/{}", self.col)) }
    /// El mismo archivo tiene el mismo número en todos los equipos, sin que el servidor sepa de qué ruta sale
    fn id(&self, path: &str) -> String { hex::encode(&self.s.key(&format!("ruta/{}/{path}", self.col)).0[..16]) }
    pub fn files(&self) -> impl Iterator<Item = &File> { self.ix.files.values().map(|f| &f.1) }

    pub fn pull(&mut self) -> Result<()> {
        let key = self.key();
        loop {
            let v = self.s.call("GET", &format!("/v1/items/{}?since={}", self.col, self.ix.rev), None)?; let rev = v["rev"].as_i64().unwrap_or(self.ix.rev);
            for i in v["items"].as_array().into_iter().flatten() {
                let id = i["id"].as_str().unwrap_or_default(); let r = i["rev"].as_i64().unwrap_or(0);
                if i["deleted"] == true { self.ix.files.retain(|p, _| hex::encode(&self.s.key(&format!("ruta/{}/{p}", self.col)).0[..16]) != id); continue; }
                let f: File = key.open(&format!("{}/{id}", self.col), &un64(&i["data"])?).and_then(|d| serde_json::from_slice(&d).ok()).ok_or_else(|| local("Hay archivos en la cuenta que no se pueden descifrar"))?;
                if clean(&f.path).is_none() || self.id(&f.path) != id { continue; } self.ix.files.insert(f.path.clone(), (r, f));
            }
            let more = v["more"] == true && rev > self.ix.rev; self.ix.rev = rev.max(self.ix.rev); self.save()?; if !more { return Ok(()); }
        }
    }
    /// Guarda la ficha. Si otro equipo la cambió antes: Err(conflict), y en la siguiente vuelta se decide
    fn put(&mut self, f: File) -> Result<()> {
        let id = self.id(&f.path); let rev = self.ix.files.get(&f.path).map_or(0, |x| x.0); let data = self.key().seal(&format!("{}/{id}", self.col), &serde_json::to_vec(&f).unwrap());
        let mut r = self.s.call("PUT", &format!("/v1/items/{}/{id}", self.col), Some(json!({ "rev": rev, "data": b64(&data) })));
        // lo que queda de uno borrado para siempre también tiene versión
        if let (Err(Error::Server(c, _)), 0) = (&r, rev) { if c == "conflict" { if let Some(n) = self.gone_rev(&id)? { r = self.s.call("PUT", &format!("/v1/items/{}/{id}", self.col), Some(json!({ "rev": n, "data": b64(&data) }))); } } }
        self.ix.files.insert(f.path.clone(), (r?["rev"].as_i64().unwrap_or(0), f)); Ok(())
    }
    fn gone_rev(&self, id: &str) -> Result<Option<i64>> {
        let mut since = 0;
        loop { let v = self.s.call("GET", &format!("/v1/items/{}?since={since}", self.col), None)?; if let Some(i) = v["items"].as_array().into_iter().flatten().find(|i| i["id"] == id) { return Ok((i["deleted"] == true).then(|| i["rev"].as_i64().unwrap_or(0))); }
            let r = v["rev"].as_i64().unwrap_or(0); if v["more"] != true || r <= since { return Ok(None); } since = r; }
    }
    fn purge(&mut self, path: &str) -> Result<()> {
        let Some((rev, f)) = self.ix.files.get(path).cloned() else { return Ok(()) };
        self.s.call("DELETE", &format!("/v1/items/{}/{}", self.col, self.id(path)), Some(json!({ "rev": rev })))?; self.ix.files.remove(path);
        for c in f.chunks.iter().chain(f.old.iter().flat_map(|o| &o.chunks)) { let _ = self.s.blob_del(c); } Ok(())
    }

    /// Deja iguales la carpeta y la cuenta
    pub fn sync(&mut self) -> Result<Done> {
        // la carpeta tiene una marca: si falta (disco sin montar, carpeta borrada entera) no se toma como «lo ha borrado todo»
        let mark = self.root.join(".buzz-carpeta");
        if self.ix.seen.is_empty() && self.ix.files.is_empty() || !self.root.exists() && self.ix.seen.is_empty() { fs::create_dir_all(&self.root).map_err(local)?; }
        if !mark.exists() { if self.ix.seen.is_empty() { fs::create_dir_all(&self.root).map_err(local)?; fs::write(&mark, "Esta carpeta se sincroniza con TwoDrive. No borres este archivo.\n").map_err(local)?; }
            else { return Err(local(format!("No se encuentra la carpeta {}. No se ha borrado nada de la nube", self.root.display()))); } }
        self.pull()?; let here = scan(&self.root).map_err(local)?; let mut d = Done::default(); let now = crate::store::now_ms();
        let all: Vec<String> = here.keys().chain(self.ix.files.keys()).chain(self.ix.seen.keys()).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        // vaciar casi toda la carpeta de golpe suele ser un accidente: todo va a la papelera de la nube, nunca se pierde
        let total = all.len();
        for (n, p) in all.into_iter().enumerate() {
            if (self.stop)() { break; }
            if let Err(e) = self.one(&p, here.get(&p), now, total - n, &mut d) {
                match e { Error::Offline(_) => { self.save()?; return Err(e); } Error::Server(ref c, _) if matches!(c.as_str(), "token" | "verify" | "full" | "disk") => { self.save()?; return Err(e); } Error::Server(ref c, _) if c == "conflict" => {} e => d.failed.push((p, e.to_string())) }
            }
            if n % 50 == 49 { self.save()?; }
        }
        for p in self.ix.files.iter().filter(|(_, f)| f.1.trash.is_some_and(|t| now.saturating_sub(t) > KEEP)).map(|(p, _)| p.clone()).collect::<Vec<_>>() { let _ = self.purge(&p); }
        self.save()?; Ok(d)
    }
    fn one(&mut self, p: &str, m: Option<&fs::Metadata>, now: u64, left: usize, d: &mut Done) -> Result<()> {
        let Some(rel) = clean(p) else { return Ok(()) }; let full = self.root.join(&rel);
        let far = self.ix.files.get(p).map(|f| f.1.clone()).filter(|f| f.trash.is_none()); let base = self.ix.seen.get(p).cloned();
        // ¿ha cambiado aquí? Primero la ficha del disco, que es barata, y solo si difiere, el contenido
        let mine = match m {
            None => None,
            Some(m) => Some(match &base { Some(b) if (b.mtime, b.nsec, b.size, b.ino) == (m.mtime(), m.mtime_nsec(), m.len(), m.ino()) => b.hash.clone(), _ => {
                // recién tocado: puede estar a medio escribir
                if SystemTime::now().duration_since(m.modified().map_err(local)?).is_ok_and(|t| t < Duration::from_secs(2)) { return Ok(()); }
                hash_file(&full).map_err(local)? } }),
        };
        let was = base.as_ref().map(|b| b.hash.as_str()); let theirs = far.as_ref().map(|f| f.hash.as_str());
        match (mine.as_deref(), theirs) {
            (None, None) => { self.ix.seen.remove(p); }
            (Some(a), Some(b)) if a == b => { if let Some(m) = m { self.ix.seen.insert(p.into(), seen_of(m, a.into())); } }
            // solo cambió allí
            (a, Some(_)) if a == was || a.is_none() && was.is_none() => {
                let f = far.unwrap(); (self.say)(&format!("Bajando {p}"), left); safe_parent(&self.root, &rel)?;
                // en el último momento: que no lo hayan cambiado mientras tanto
                if !same_file(&full, m) { return Ok(()); }
                download(self.s, &f.chunks, &f.hash, f.mtime, f.exec, &full)?; let m = full.symlink_metadata().map_err(local)?; self.ix.seen.insert(p.into(), seen_of(&m, f.hash)); d.down += 1;
            }
            // lo borraron allí y aquí no se ha tocado
            (Some(a), None) if Some(a) == was => { if !same_file(&full, m) { return Ok(()); } to_trash(&full).map_err(local)?; self.ix.seen.remove(p); self.prune(&rel); d.gone += 1; }
            // solo cambió aquí (o es nuevo, o lo borraron allí pero aquí se siguió editando)
            (Some(_), t) if t == was || t.is_none() => { (self.say)(&format!("Subiendo {p}"), left); self.push(p, &full, None)?; d.up += 1; }
            // lo borraron aquí
            (None, Some(t)) if Some(t) == was => { let mut f = far.unwrap(); f.trash = Some(now); self.put(f)?; self.ix.seen.remove(p); d.gone += 1; }
            (None, Some(_)) => { self.ix.seen.remove(p); return self.one(p, m, now, left, d); }
            // cambió en los dos sitios: se guardan los dos
            (Some(_), _) => {
                let to = free(&full, &format!("de {}", crate::account::device_name().replace('/', "-"))); if !same_file(&full, m) { return Ok(()); } fs::rename(&full, &to).map_err(local)?; self.ix.seen.remove(p);
                d.clash.push(to.strip_prefix(&self.root).unwrap_or(&to).display().to_string()); return self.one(p, None, now, left, d);
            }
        }
        Ok(())
    }
    /// Sube el archivo y su ficha
    fn push(&mut self, p: &str, full: &Path, old: Option<Box<Old>>) -> Result<()> {
        let m = full.symlink_metadata().map_err(local)?; let (size, hash, chunks) = upload(self.s, full, &*self.stop)?; let prev = self.ix.files.get(p).map(|f| f.1.clone());
        let f = File { path: p.into(), size, mtime: m.mtime(), exec: m.permissions().mode() & 0o100 != 0, hash: hash.clone(), chunks: chunks.clone(), from: self.s.device.clone(), trash: None, old: old.clone() };
        if let Err(e) = self.put(f) { for c in &chunks { let _ = self.s.blob_del(c); } return Err(e); }
        self.ix.seen.insert(p.into(), seen_of(&m, hash));
        // los trozos que ya no usa nadie
        if let Some(q) = prev { let keep: HashSet<&String> = old.iter().flat_map(|o| &o.chunks).collect(); for c in q.chunks.iter().chain(q.old.iter().flat_map(|o| &o.chunks)).filter(|c| !keep.contains(c)) { let _ = self.s.blob_del(c); } }
        Ok(())
    }
    fn prune(&self, rel: &Path) { let mut d = rel.parent(); while let Some(p) = d.filter(|p| !p.as_os_str().is_empty()) { if fs::remove_dir(self.root.join(p)).is_err() { break; } d = p.parent(); } }

    /// Copia de seguridad de estas carpetas (relativas a la personal). Guarda la versión anterior de lo que cambia
    pub fn back_up(&mut self, dirs: &[String]) -> Result<Done> {
        assert!(self.backup); self.pull()?; let mut d = Done::default(); let mut here = BTreeMap::new(); let now = crate::store::now_ms(); let mut ok_dirs = vec![];
        for dir in dirs { let Some(r) = clean(dir) else { continue }; let full = self.root.join(&r); if !full.is_dir() { d.failed.push((dir.clone(), "No se encuentra la carpeta".into())); continue; }
            match scan(&full) { Ok(v) => { ok_dirs.push(format!("{dir}/")); here.extend(v.into_iter().map(|(k, m)| (format!("{dir}/{k}"), m))); } Err(e) => d.failed.push((dir.clone(), e.to_string())) } }
        let total = here.len();
        for (n, (p, m)) in here.iter().enumerate() {
            if (self.stop)() { break; } let far = self.ix.files.get(p).map(|f| f.1.clone());
            if let (Some(b), Some(f)) = (self.ix.seen.get(p), &far) { if f.trash.is_none() && b.hash == f.hash && (b.mtime, b.nsec, b.size, b.ino) == (m.mtime(), m.mtime_nsec(), m.len(), m.ino()) { continue; } }
            let full = self.root.join(p); let r = (|| { let h = hash_file(&full).map_err(local)?;
                if let Some(f) = &far { if f.hash == h { if f.trash.is_some() { let mut f = f.clone(); f.trash = None; self.put(f)?; } self.ix.seen.insert(p.clone(), seen_of(m, h)); return Ok(false); } }
                (self.say)(&format!("Copiando {p}"), total - n); self.push(p, &full, far.as_ref().map(|f| Box::new(Old { at: now, size: f.size, mtime: f.mtime, hash: f.hash.clone(), chunks: f.chunks.clone() })))?; Ok(true) })();
            match r { Ok(true) => d.up += 1, Ok(false) => {} Err(e @ Error::Offline(_)) => { self.save()?; return Err(e); } Err(Error::Server(c, m)) if matches!(c.as_str(), "token" | "verify" | "full" | "disk") => { self.save()?; return Err(Error::Server(c, m)); } Err(e) => d.failed.push((p.clone(), e.to_string())) }
            if n % 50 == 49 { self.save()?; }
        }
        // lo borrado aquí se conserva un mes más en la copia
        let lost: Vec<String> = self.ix.files.iter().filter(|(p, f)| f.1.trash.is_none() && !here.contains_key(*p) && ok_dirs.iter().any(|d| p.starts_with(d.as_str()))).map(|(p, _)| p.clone()).collect();
        for p in lost { if let Some((_, mut f)) = self.ix.files.get(&p).cloned() { f.trash = Some(now); self.put(f)?; self.ix.seen.remove(&p); d.gone += 1; } }
        for p in self.ix.files.iter().filter(|(_, f)| f.1.trash.is_some_and(|t| now.saturating_sub(t) > KEEP)).map(|(p, _)| p.clone()).collect::<Vec<_>>() { let _ = self.purge(&p); }
        self.save()?; Ok(d)
    }
    /// Recupera a `to` lo que empiece por `prefix`; lo que ya esté igual se deja. Nunca sobrescribe: lo distinto va al lado
    pub fn restore(&mut self, prefix: &str, trashed: bool, to: &Path) -> Result<usize> {
        self.pull()?; fs::create_dir_all(to).map_err(local)?; let v: Vec<File> = self.files().filter(|f| (f.path == prefix || prefix.is_empty() || f.path.starts_with(&format!("{prefix}/"))) && f.trash.is_some() == trashed).cloned().collect(); let total = v.len(); let mut n = 0;
        for (i, f) in v.iter().enumerate() {
            let Some(rel) = clean(&f.path) else { continue }; (self.say)(&format!("Recuperando {}", f.path), total - i); let mut full = safe_parent(to, &rel)?.join(rel.file_name().unwrap());
            if full.symlink_metadata().is_ok() { if hash_file(&full).is_ok_and(|h| h == f.hash) { continue; } full = free(&full, "recuperado"); } download(self.s, &f.chunks, &f.hash, f.mtime, f.exec, &full)?; n += 1;
        }
        Ok(n)
    }
}

/// Trozos de los que no habla ninguna ficha: subidas que se cortaron. Se espera tres días por si otro equipo aún está en ello
pub fn sweep(s: &Session, folders: &[&Folder], extra: &[String]) -> Result<usize> {
    let used: HashSet<&str> = folders.iter().flat_map(|f| f.files()).flat_map(|f| f.chunks.iter().chain(f.old.iter().flat_map(|o| &o.chunks))).chain(extra).map(|s| s.as_str()).collect();
    let v = s.call("GET", "/v1/blobs", None)?; let now = v["now"].as_i64().unwrap_or(0); let mut n = 0;
    for (id, at) in v["blobs"].as_object().into_iter().flatten() { if !used.contains(id.as_str()) && now - at.as_i64().unwrap_or(now) > 3 * 86400 { s.blob_del(id)?; n += 1; } } Ok(n)
}
/// ¿Sigue siendo el mismo archivo que cuando se miró?
fn same_file(p: &Path, m: Option<&fs::Metadata>) -> bool { match (p.symlink_metadata(), m) { (Err(_), None) => true, (Ok(a), Some(b)) => (a.ino(), a.len(), a.mtime(), a.mtime_nsec()) == (b.ino(), b.len(), b.mtime(), b.mtime_nsec()), _ => false } }

// ---------------------------------------------------------------- Buzz Drop: de un equipo a otro de la misma cuenta
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Drop { pub to: String, pub from: String, pub name: String, pub size: u64, pub mtime: i64, pub hash: String, pub chunks: Vec<String>, pub at: u64 }
const DROPS: &str = "envios";
pub fn send(s: &Session, to: &str, p: &Path) -> Result<()> {
    let m = fs::metadata(p).map_err(local)?; if !m.is_file() { return Err(local("Solo se pueden enviar archivos")); } let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| local("El nombre del archivo no se puede enviar"))?.to_string();
    let p = p.canonicalize().map_err(local)?; let (size, hash, chunks) = upload(s, &p, &|| false)?;
    let d = Drop { to: to.into(), from: crate::account::device_name(), name, size, mtime: m.mtime(), hash, chunks: chunks.clone(), at: crate::store::now_ms() }; let id = crypto::new_id();
    let r = s.call("PUT", &format!("/v1/items/{DROPS}/{id}"), Some(json!({ "rev": 0, "data": b64(&s.key("col/envios").seal(&format!("{DROPS}/{id}"), &serde_json::to_vec(&d).unwrap())) })));
    if r.is_err() { for c in &chunks { let _ = s.blob_del(c); } } r.map(|_| ())
}
/// Envíos pendientes de cualquiera: (id, versión, envío)
pub fn drops(s: &Session) -> Result<Vec<(String, i64, Drop)>> {
    let (mut since, mut out) = (0, vec![]); let k = s.key("col/envios");
    loop { let v: Value = s.call("GET", &format!("/v1/items/{DROPS}?since={since}"), None)?;
        for i in v["items"].as_array().into_iter().flatten().filter(|i| i["deleted"] != true) { let id = i["id"].as_str().unwrap_or_default(); if let Some(d) = k.open(&format!("{DROPS}/{id}"), &un64(&i["data"])?).and_then(|d| serde_json::from_slice(&d).ok()) { out.push((id.to_string(), i["rev"].as_i64().unwrap_or(0), d)); } }
        let r = v["rev"].as_i64().unwrap_or(since); if v["more"] != true || r <= since { return Ok(out); } since = r; }
}
/// Recoge lo enviado a este equipo en `dir`: (quién, dónde ha quedado)
pub fn receive(s: &Session, dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut got = vec![];
    for (id, rev, d) in drops(s)? {
        let old = crate::store::now_ms().saturating_sub(d.at) > 14 * 86400 * 1000; if d.to != s.device && !old { continue; }
        if d.to == s.device { let n = d.name.replace('/', "_"); let n = if n.is_empty() || n == "." || n == ".." || n.contains('\0') { "archivo".into() } else { n.trim_start_matches('.').to_string() }; let n = if n.is_empty() { "archivo".into() } else { n };
            fs::create_dir_all(dir).map_err(local)?; let mut p = dir.join(n); if p.symlink_metadata().is_ok() { p = (2..).map(|i| { let (a, b) = (p.file_stem().unwrap_or_default().to_string_lossy(), p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()); p.with_file_name(format!("{a} ({i}){b}")) }).find(|q| q.symlink_metadata().is_err()).unwrap(); }
            download(s, &d.chunks, &d.hash, d.mtime, false, &p)?; got.push((d.from.clone(), p)); }
        s.call("DELETE", &format!("/v1/items/{DROPS}/{id}"), Some(json!({ "rev": rev })))?; for c in &d.chunks { let _ = s.blob_del(c); }
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rutas() { for p in ["a", "a/b c/ñ.txt", "..a/b"] { assert!(clean(p).is_some(), "{p}"); } for p in ["", "/etc/passwd", "../x", "a/../../x", "a\0b", ".", "a/./../b"] { assert!(clean(p).is_none(), "{p}"); }
        let d = std::env::temp_dir().join(format!("bzc-{}", crypto::new_id())); fs::create_dir_all(&d).unwrap(); std::os::unix::fs::symlink("/tmp", d.join("fuera")).unwrap(); assert!(safe_parent(&d, Path::new("fuera/x")).is_err()); assert!(safe_parent(&d, Path::new("n/m/x")).unwrap().is_dir()); fs::remove_dir_all(&d).unwrap(); }
}

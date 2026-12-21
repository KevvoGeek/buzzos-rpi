//! Colecciones de registros (notas, calendario, contraseñas…): se guardan aquí, funcionan sin conexión y, si hay cuenta, se sincronizan.
//! En el servidor solo hay datos cifrados; en el disco, un archivo que solo lee su dueño
use crate::{account::{b64, un64}, crypto, local, Error, Result, Session};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs::File, os::fd::AsRawFd, path::PathBuf, time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone, Default, Serialize, Deserialize)]
struct Rec {
    /// versión del servidor sobre la que se ha trabajado (0: aún no está allí)
    #[serde(default)] rev: i64,
    #[serde(default)] dirty: bool,
    /// cuándo se cambió, en milisegundos: si dos equipos cambian lo mismo, gana el último
    #[serde(default)] at: u64,
    /// None: borrado, pendiente de avisar
    v: Option<Value>,
}
#[derive(Default, Serialize, Deserialize)]
struct Disk { #[serde(default)] user: String, #[serde(default)] rev: i64, #[serde(default)] recs: BTreeMap<String, Rec> }

#[derive(Clone)]
pub struct Store { col: &'static str, path: PathBuf }
struct Lock(#[allow(dead_code)] File);

pub fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

impl Store {
    pub fn open(col: &'static str) -> Self { Self::at(col, crate::data_dir().join("datos")) }
    pub fn at(col: &'static str, dir: PathBuf) -> Self { Store { col, path: dir.join(format!("{col}.json")) } }
    /// Entre procesos: la app y el sincronizador no se pisan
    fn lock(&self, name: &str) -> Result<Lock> {
        if let Some(d) = self.path.parent() { use std::os::unix::fs::DirBuilderExt; std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).map_err(local)?; }
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.path.with_extension(name)).map_err(local)?;
        loop { if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0 { return Ok(Lock(f)); } let e = std::io::Error::last_os_error(); if e.kind() != std::io::ErrorKind::Interrupted { return Err(local(e)); } }
    }
    fn read(&self) -> Result<Disk> {
        match std::fs::read(&self.path) {
            Ok(b) => serde_json::from_slice(&b).map_err(|_| { // nunca se sobrescribe algo que no se entiende
                local(format!("El archivo {} está dañado", self.path.display())) }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Disk::default()), Err(e) => Err(local(e)),
        }
    }
    fn change<T>(&self, f: impl FnOnce(&mut Disk) -> T) -> Result<T> { let _l = self.lock("lock")?; let mut d = self.read()?; let r = f(&mut d); crate::write_private(&self.path, &serde_json::to_vec(&d).unwrap()).map_err(local)?; Ok(r) }

    /// (id, contenido) de todo lo que no está borrado. Lo que no encaje en `T` se salta, pero no se pierde
    pub fn list<T: DeserializeOwned>(&self) -> Result<Vec<(String, T)>> { Ok(self.read()?.recs.into_iter().filter_map(|(k, r)| Some((k, serde_json::from_value(r.v?).ok()?))).collect()) }
    pub fn put<T: Serialize>(&self, id: &str, v: &T) -> Result<()> { let v = serde_json::to_value(v).map_err(local)?; self.change(|d| { let r = d.recs.entry(id.into()).or_default(); if r.v.as_ref() != Some(&v) { r.v = Some(v); r.dirty = true; r.at = now_ms(); } }) }
    pub fn add<T: Serialize>(&self, v: &T) -> Result<String> { let id = crypto::new_id(); self.put(&id, v)?; Ok(id) }
    pub fn remove(&self, id: &str) -> Result<()> { self.change(|d| if d.recs.get(id).is_some_and(|r| r.rev == 0) { d.recs.remove(id); } else if let Some(r) = d.recs.get_mut(id) { r.v = None; r.dirty = true; r.at = now_ms(); }) }
    /// Cambia cuando otro proceso o equipo guarda algo
    pub fn stamp(&self) -> Option<SystemTime> { std::fs::metadata(&self.path).ok()?.modified().ok() }

    /// Baja lo nuevo y sube lo cambiado. Devuelve true si algo de aquí ha cambiado
    pub fn sync(&self, s: &Session) -> Result<bool> {
        let _l = self.lock("sync")?; let key = s.key(&format!("col/{}", self.col)); let path = format!("/v1/items/{}", self.col); let mut changed = false;
        // otra cuenta: las versiones no valen. Lo que había aquí sin cuenta se sube a la primera; lo de otra cuenta no se mezcla
        let other = self.change(|d| if d.user == s.user { false } else if d.user.is_empty() { d.user = s.user.clone(); d.rev = 0; for r in d.recs.values_mut() { r.rev = 0; r.dirty = true; } false } else { true })?;
        if other { let old = self.read()?.user; std::fs::rename(&self.path, self.path.with_extension(format!("{}.json", &old[..old.len().min(8)]))).map_err(local)?; self.change(|d| d.user = s.user.clone())?; changed = true; }
        // quien descifra comprueba también que el registro es el que dice ser (su nombre va dentro del sello)
        let open = |id: &str, i: &Value| -> Result<(u64, Option<Value>)> {
            if i["deleted"] == true { return Ok((0, None)); }
            let p = key.open(&format!("{}/{id}", self.col), &un64(&i["data"])?).ok_or_else(|| local("Hay datos en la cuenta que no se pueden descifrar"))?;
            let mut p: Value = serde_json::from_slice(&p).map_err(local)?; Ok((p["at"].as_u64().unwrap_or(0), Some(p["v"].take())))
        };
        // gana el cambio más reciente. Un borrado del servidor no se lleva por delante algo cambiado aquí después
        let merge = |d: &mut Disk, id: &str, rev: i64, at: u64, v: Option<Value>| -> bool {
            let r = d.recs.entry(id.into()).or_default(); if rev <= r.rev { return false; } let mine = r.dirty && r.v.is_some() && (v.is_none() || r.at > at); r.rev = rev;
            if mine { return false; } let ch = r.v != v; r.dirty = false; r.at = at; if v.is_none() { d.recs.remove(id); } else { r.v = v; } ch
        };
        loop {
            let since = self.read()?.rev; let v = s.call("GET", &format!("{path}?since={since}"), None)?;
            let (rev, more) = (v["rev"].as_i64().unwrap_or(since), v["more"] == true); let items = v["items"].as_array().cloned().unwrap_or_default();
            let mut got = vec![]; let mut bad = None;
            for i in &items { let id = i["id"].as_str().unwrap_or(""); match open(id, i) { Ok((at, v)) => got.push((id.to_string(), i["rev"].as_i64().unwrap_or(0), at, v)), Err(e) => bad = Some(e) } }
            changed |= self.change(|d| { let mut c = false; for (id, rev, at, v) in got { c |= merge(d, &id, rev, at, v); } if bad.is_none() { d.rev = rev.max(d.rev); } c })?;
            if let Some(e) = bad { return Err(e); } if !more || rev <= since { break; }
        }
        // lo subido se apunta por tandas: escribir el archivo entero por cada registro sería muy lento
        let mut sent: Vec<(String, i64, u64)> = vec![];
        let note = |sent: &mut Vec<(String, i64, u64)>| -> Result<()> { if sent.is_empty() { return Ok(()); } self.change(|d| for (id, rev, at) in sent.drain(..) { let gone = d.recs.get_mut(&id).is_some_and(|x| { x.rev = rev; if x.at == at { x.dirty = false; } x.v.is_none() && !x.dirty }); if gone { d.recs.remove(&id); } }) };
        let mut again = 0;
        for (id, r) in self.read()?.recs.into_iter().filter(|r| r.1.dirty) {
            let mut r = r;
            loop {
                let u = format!("{path}/{id}");
                let res = match &r.v { Some(v) => s.call("PUT", &u, Some(json!({ "rev": r.rev, "data": b64(&key.seal(&format!("{}/{id}", self.col), json!({ "at": r.at, "v": v }).to_string().as_bytes())) }))), None => s.call("DELETE", &u, Some(json!({ "rev": r.rev }))) };
                match res {
                    Ok(v) => { sent.push((id.clone(), v["rev"].as_i64().unwrap_or(0), r.at)); if sent.len() >= 100 { note(&mut sent)?; } break; }
                    // otro equipo llegó antes: se mira lo suyo y se decide
                    Err(Error::Server(c, _)) if c == "conflict" && again < 50 => {
                        again += 1; let v = s.call("GET", &format!("{path}?since={}", r.rev), None)?; let Some(i) = v["items"].as_array().and_then(|a| a.iter().find(|i| i["id"] == id.as_str())) else { break };
                        let (at, v) = open(&id, i)?; let rev = i["rev"].as_i64().unwrap_or(0); changed |= self.change(|d| merge(d, &id, rev, at, v))?;
                        match self.read()?.recs.get(&id).filter(|r| r.dirty) { Some(n) => r = n.clone(), None => break }
                    }
                    Err(e) => { note(&mut sent)?; return Err(e); }
                }
            }
        }
        note(&mut sent)?; Ok(changed)
    }
}

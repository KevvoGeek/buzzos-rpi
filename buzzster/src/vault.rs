//! Buzz Pass: contraseñas con su propia contraseña maestra, distinta de la de la cuenta. Aquí y en el servidor solo hay datos cifrados.
//! Cada bóveda tiene una clave al azar guardada bajo la maestra; si dos equipos crearon la suya sin conexión, conviven hasta que se unen
use crate::{crypto::{self, derive, Key, Kdf, KDF}, local, Error, Result, Store};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize, Zeroize)]
#[serde(default)]
pub struct Entry { pub nombre: String, pub usuario: String, pub clave: String, pub web: String, pub notas: String, /// secreto de los códigos de 6 cifras (base32)
    pub totp: String }
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Rec { Master { sal: String, kdf: Kdf, llave: String }, Item { k: String, c: String } }
pub struct Vault { st: Store, main: String, keys: BTreeMap<String, Key> }
fn un(t: &str) -> Vec<u8> { B64.decode(t).unwrap_or_default() }

/// Una contraseña con la que no se tarda nada en dar no protege nada
pub fn weak(pw: &str) -> Option<&'static str> { if pw.chars().count() < 10 { Some("Tiene que tener 10 caracteres o más") } else if pw.chars().collect::<std::collections::HashSet<_>>().len() < 5 { Some("Es demasiado fácil de adivinar") } else { None } }

impl Vault {
    pub fn exists(st: &Store) -> Result<bool> { Ok(st.list::<Rec>()?.iter().any(|r| matches!(r.1, Rec::Master { .. }))) }
    fn wrap(id: &str, k: &Key, pw: &str) -> Result<Rec> { let sal = crypto::random::<16>(); let (_, w) = derive(pw, &sal, KDF)?; Ok(Rec::Master { sal: B64.encode(sal), kdf: KDF, llave: B64.encode(w.seal(&format!("boveda/{id}"), &k.0)) }) }
    pub fn create(st: Store, pw: &str) -> Result<Vault> {
        if let Some(e) = weak(pw) { return Err(local(e)); } if Self::exists(&st)? { return Err(local("Ya hay una bóveda. Ábrela con su contraseña")); }
        let (id, k) = (crypto::new_id(), Key::new()); st.put(&id, &Self::wrap(&id, &k, pw)?)?; Ok(Vault { st, main: id.clone(), keys: [(id, k)].into() })
    }
    fn try_all(st: &Store, pw: &str) -> Result<BTreeMap<String, Key>> {
        let mut o = BTreeMap::new(); for (id, r) in st.list::<Rec>()? { if let Rec::Master { sal, kdf, llave } = r { let (_, w) = derive(pw, &un(&sal), kdf)?; if let Some(k) = w.open_key(&format!("boveda/{id}"), &un(&llave)) { o.insert(id, k); } } } Ok(o)
    }
    pub fn open(st: Store, pw: &str) -> Result<Vault> { let keys = Self::try_all(&st, pw)?; let main = keys.keys().next().cloned().ok_or_else(|| local("La contraseña no es correcta"))?; let v = Vault { st, main, keys }; v.join()?; Ok(v) }
    /// Abre también otra bóveda (la creó otro equipo) y la une a esta. Devuelve cuántas se han podido abrir
    pub fn add(&mut self, pw: &str) -> Result<usize> { let mut n = 0; for (id, k) in Self::try_all(&self.st, pw)? { if !self.keys.contains_key(&id) { self.keys.insert(id, k); n += 1; } } self.join()?; Ok(n) }
    /// Pasa todo lo que se puede leer a una sola clave. La llave vieja se borra al final: un corte a medias no pierde nada
    fn join(&self) -> Result<()> {
        if self.keys.len() < 2 { return Ok(()); } for (id, e) in self.list()?.0 { let Some((_, Rec::Item { k, .. })) = self.st.list::<Rec>()?.into_iter().find(|r| r.0 == id) else { continue }; if k != self.main { self.put(&id, &e)?; } }
        for id in self.keys.keys().filter(|i| **i != self.main) { self.st.remove(id)?; } Ok(())
    }
    /// (lo que se puede leer, cuántas no: son de otra bóveda)
    pub fn list(&self) -> Result<(Vec<(String, Entry)>, usize)> {
        let (mut v, mut no) = (vec![], 0); for (id, r) in self.st.list::<Rec>()? { if let Rec::Item { k, c } = r { match self.keys.get(&k).and_then(|k| k.open(&format!("clave/{id}"), &un(&c))).map(Zeroizing::new).and_then(|d| serde_json::from_slice(&d).ok()) { Some(e) => v.push((id, e)), None => no += 1 } } }
        v.sort_by_key(|x: &(String, Entry)| x.1.nombre.to_lowercase()); Ok((v, no))
    }
    pub fn put(&self, id: &str, e: &Entry) -> Result<()> { let d = Zeroizing::new(serde_json::to_vec(e).map_err(local)?); self.st.put(id, &Rec::Item { k: self.main.clone(), c: B64.encode(self.keys[&self.main].seal(&format!("clave/{id}"), &d)) }) }
    pub fn remove(&self, id: &str) -> Result<()> { self.st.remove(id) }
    pub fn stamp(&self) -> Option<std::time::SystemTime> { self.st.stamp() }
    pub fn change(&self, old: &str, new: &str) -> Result<()> { if let Some(e) = weak(new) { return Err(local(e)); } if !Self::try_all(&self.st, old)?.contains_key(&self.main) { return Err(Error::Local("La contraseña de ahora no es correcta".into())); } self.st.put(&self.main, &Self::wrap(&self.main, &self.keys[&self.main], new)?) }
}

/// Contraseña al azar. Sin signos que se confundan; con al menos uno de cada tipo
pub fn generate(len: usize, signs: bool) -> String {
    let sets: &[&[u8]] = &[b"abcdefghijkmnpqrstuvwxyz", b"ABCDEFGHJKLMNPQRSTUVWXYZ", b"23456789", b"!#$%&*+-=?@_"]; let sets = if signs { sets } else { &sets[..3] }; let all: Vec<u8> = sets.concat();
    // se descartan los valores que darían ventaja a unas letras sobre otras
    let pick = || loop { let b = crypto::random::<1>()[0] as usize; if b < 256 / all.len() * all.len() { return all[b % all.len()]; } };
    loop { let p: Vec<u8> = (0..len.clamp(8, 64)).map(|_| pick()).collect(); if sets.iter().all(|s| p.iter().any(|c| s.contains(c))) { return String::from_utf8(p).unwrap(); } }
}
/// Código de 6 cifras (RFC 6238) y segundos que le quedan. Admite el secreto o la dirección otpauth:// entera
pub fn totp(secret: &str, now: u64) -> Option<(String, u64)> {
    use hmac::Mac; let s = secret.split_once("secret=").map_or(secret, |x| x.1.split('&').next().unwrap_or("")); let (mut a, mut n, mut k) = (0u32, 0, vec![]);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '=') { let v = match c.to_ascii_uppercase() { c @ 'A'..='Z' => c as u32 - 65, c @ '2'..='7' => c as u32 - 24, _ => return None }; a = a << 5 | v; n += 5; if n >= 8 { n -= 8; k.push((a >> n) as u8); a &= (1 << n) - 1; } }
    if k.len() < 8 { return None; } let mut m = hmac::Hmac::<sha1::Sha1>::new_from_slice(&k).ok()?; m.update(&(now / 30).to_be_bytes()); let h = m.finalize().into_bytes(); let o = (h[19] & 15) as usize; let v = u32::from_be_bytes(h[o..o + 4].try_into().ok()?) & 0x7fff_ffff; Some((format!("{:06}", v % 1_000_000), 30 - now % 30))
}
/// Lee el CSV que exportan Chrome, Brave, Edge, Firefox, Bitwarden y KeePassXC
pub fn import(csv: &str) -> std::result::Result<Vec<Entry>, &'static str> {
    let mut rows = vec![vec![]]; let (mut f, mut q) = (Zeroizing::new(String::new()), false); let mut it = csv.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = it.next() { match c { '"' if q && it.peek() == Some(&'"') => { f.push('"'); it.next(); } '"' => q = !q, ',' if !q => rows.last_mut().unwrap().push(std::mem::take(&mut *f)), '\n' if !q => { rows.last_mut().unwrap().push(std::mem::take(&mut *f)); rows.push(vec![]); } '\r' if !q => {} c => f.push(c) } }
    if !f.is_empty() || !rows.last().unwrap().is_empty() { rows.last_mut().unwrap().push(std::mem::take(&mut *f)); }
    let head: Vec<String> = rows[0].iter().map(|h| h.trim().to_lowercase()).collect(); let col = |n: &[&str]| n.iter().find_map(|n| head.iter().position(|h| h == n));
    let Some(pw) = col(&["password", "login_password"]) else { return Err("No es un archivo de contraseñas en CSV") }; let (n, u, w, no, t) = (col(&["name", "title"]), col(&["username", "login_username"]), col(&["url", "login_uri"]), col(&["note", "notes"]), col(&["totp", "login_totp"]));
    Ok(rows[1..].iter().filter(|r| r.len() > 1).map(|r| { let g = |i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default(); let web = g(w); let host = web.split("//").last().unwrap_or("").split('/').next().unwrap_or("").to_string(); let nm = g(n); Entry { nombre: if nm.is_empty() { host } else { nm }, usuario: g(u), clave: g(Some(pw)), web, notas: g(no), totp: g(t) } }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn e(n: &str) -> Entry { Entry { nombre: n.into(), clave: "s3creta".into(), ..Default::default() } }
    #[test]
    fn boveda() {
        let d = std::env::temp_dir().join(format!("bzv-{}", crypto::new_id())); let st = |n: &str| Store::at("boveda", d.join(n)); const P: &str = "maestra larga 1";
        assert!(Vault::create(st("a"), "corta").is_err()); let v = Vault::create(st("a"), P).unwrap(); assert!(Vault::create(st("a"), P).is_err()); v.put("x", &e("banco")).unwrap(); assert!(Vault::open(st("a"), "maestra larga 2").is_err());
        let raw = std::fs::read_to_string(d.join("a/boveda.json")).unwrap(); assert!(!raw.contains("banco") && !raw.contains("s3creta")); assert!(v.change("otra", "nueva maestra").is_err()); v.change(P, "nueva maestra").unwrap(); assert!(Vault::open(st("a"), P).is_err());
        // otro equipo creó la suya: tras sincronizar conviven, y al dar su contraseña se unen
        let o = Vault::create(st("b"), "la del otro equipo").unwrap(); o.put("y", &e("correo")).unwrap(); let s = st("a"); for (id, r) in st("b").list::<serde_json::Value>().unwrap() { s.put(&id, &r).unwrap(); }
        let mut v = Vault::open(st("a"), "nueva maestra").unwrap(); let l = v.list().unwrap(); assert_eq!((l.0.len(), l.1), (1, 1)); assert_eq!(v.add("no es").unwrap(), 0); assert_eq!(v.add("la del otro equipo").unwrap(), 1); let v = Vault::open(st("a"), "nueva maestra").unwrap(); let l = v.list().unwrap(); assert_eq!((l.0.len(), l.1), (2, 0)); assert!(Vault::open(st("a"), "la del otro equipo").is_err());
        // cambiar de sitio dos claves cifradas se nota
        let all = s.list::<serde_json::Value>().unwrap(); let g = |i: &str| all.iter().find(|r| r.0 == i).unwrap().1.clone(); s.put("x", &g("y")).unwrap(); assert_eq!(v.list().unwrap().1, 1); std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn codigos() { let s = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"; for (t, c) in [(59, "287082"), (1111111109, "081804"), (20000000000, "353130")] { assert_eq!(totp(s, t).unwrap().0, c); } assert_eq!(totp(&format!("otpauth://totp/x?secret={s}&issuer=y"), 59).unwrap(), ("287082".into(), 1)); assert!(totp("", 0).is_none() && totp("no vale 1", 0).is_none());
        for _ in 0..50 { let p = generate(20, true); assert!(p.len() == 20 && p.contains(|c: char| c.is_ascii_digit()) && p.contains(|c: char| c.is_ascii_punctuation())); assert!(!generate(12, false).contains(|c: char| c.is_ascii_punctuation())); } }
    #[test]
    fn csv() { let v = import("\u{feff}name,url,username,password,note\r\n,https://a.org/x,ana,\"p,\"\"1\",\"dos\nlíneas\"\r\nB,,b,q,\r\n").ok().unwrap(); assert_eq!(v.len(), 2); assert!(v[0].nombre == "a.org" && v[0].clave == "p,\"1" && v[0].notas == "dos\nlíneas" && v[1].nombre == "B"); assert!(import("hola").is_err()); }
}

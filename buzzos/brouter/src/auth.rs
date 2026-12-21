//! Contraseña de administración y sesiones
use argon2::{password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString}, Argon2};
use std::{collections::HashMap, io::Read, path::PathBuf, sync::Mutex, time::{Duration, Instant}};

const LIFE: Duration = Duration::from_secs(12 * 3600);
const IDLE: Duration = Duration::from_secs(3600);

pub struct Auth { file: PathBuf, open: Mutex<HashMap<String, (Instant, Instant)>>, bad: Mutex<HashMap<String, (u32, Instant)>>, busy: Mutex<()> }

fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("/dev/urandom"); b }
fn hash(p: &str) -> String { Argon2::default().hash_password(p.as_bytes(), &SaltString::encode_b64(&random::<16>()).unwrap()).unwrap().to_string() }

impl Auth {
    pub fn new(file: PathBuf) -> Self { Auth { file, open: Default::default(), bad: Default::default(), busy: Mutex::new(()) } }
    pub fn ready(&self) -> bool { self.file.exists() }
    fn store(&self, p: &str) -> Result<(), String> {
        if p.chars().count() < 10 { return Err("La contraseña tiene que tener al menos 10 caracteres".into()); }
        crate::write(&self.file, &hash(p), 0o600)
    }
    /// Primera vez: quien abre la web desde casa pone la contraseña
    pub fn create(&self, p: &str) -> Result<String, String> { let _b = self.busy.lock().unwrap(); if self.ready() { return Err("La contraseña ya está puesta".into()); } self.store(p)?; Ok(self.session()) }
    fn session(&self) -> String { let t: String = random::<32>().iter().map(|b| format!("{b:02x}")).collect(); let n = Instant::now(); let mut o = self.open.lock().unwrap(); o.retain(|_, s| s.0.elapsed() < LIFE && s.1.elapsed() < IDLE); o.insert(t.clone(), (n, n)); t }
    fn right(&self, p: &str) -> bool { let h = std::fs::read_to_string(&self.file).unwrap_or_default(); let r = PasswordHash::new(h.trim()).is_ok_and(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok()); r }
    /// `from`: IP del navegador. Cada fallo seguido alarga la espera, hasta cinco minutos
    pub fn login(&self, p: &str, from: &str) -> Result<String, String> {
        let _b = self.busy.lock().unwrap(); // de una en una: argon2 usa memoria a propósito
        if let Some((n, t)) = self.bad.lock().unwrap().get(from) { let w = if *n < 5 { 0 } else { 5u64.saturating_mul(1 << (n - 5).min(6)).min(300) }; let e = t.elapsed().as_secs(); if e < w { return Err(format!("Demasiados intentos: espera {} segundos", w - e)); } }
        if p.len() <= 1024 && self.right(p) { self.bad.lock().unwrap().remove(from); return Ok(self.session()); }
        let mut b = self.bad.lock().unwrap(); if b.len() > 1000 { b.clear(); } let e = b.entry(from.into()).or_insert((0, Instant::now())); *e = (e.0 + 1, Instant::now());
        Err("Contraseña incorrecta".into())
    }
    pub fn change(&self, old: &str, new: &str, keep: &str) -> Result<(), String> { let _b = self.busy.lock().unwrap(); if !self.right(old) { return Err("La contraseña actual no es esa".into()); } self.store(new)?; self.open.lock().unwrap().retain(|k, _| k == keep); Ok(()) }
    pub fn confirm(&self, p: &str) -> Result<(), String> { let _b = self.busy.lock().unwrap(); if self.right(p) { Ok(()) } else { Err("Contraseña incorrecta".into()) } }
    pub fn valid(&self, t: &str) -> bool { let mut o = self.open.lock().unwrap(); match o.get_mut(t) { Some(s) if s.0.elapsed() < LIFE && s.1.elapsed() < IDLE => { s.1 = Instant::now(); true } Some(_) => { o.remove(t); false } None => false } }
    pub fn logout(&self, t: &str) { self.open.lock().unwrap().remove(t); }
}

#[cfg(test)]
mod tests {
    #[test]
    fn entrar() {
        let f = std::env::temp_dir().join(format!("brouter-auth-{}", std::process::id())); let _ = std::fs::remove_file(&f); let a = super::Auth::new(f.clone());
        assert!(a.create("corta").is_err() && !a.ready()); let t = a.create("una contraseña larga").unwrap(); assert!(a.valid(&t) && !a.valid("") && a.create("otra contraseña").is_err());
        for _ in 0..5 { assert_eq!(a.login("mala", "1").unwrap_err(), "Contraseña incorrecta"); }
        assert!(a.login("una contraseña larga", "1").unwrap_err().contains("espera")); let u = a.login("una contraseña larga", "2").unwrap();
        assert!(a.change("x", "otra contraseña", &u).is_err()); a.change("una contraseña larga", "otra contraseña", &u).unwrap(); assert!(a.valid(&u) && !a.valid(&t)); a.logout(&u); assert!(!a.valid(&u));
        std::fs::remove_file(f).unwrap();
    }
}

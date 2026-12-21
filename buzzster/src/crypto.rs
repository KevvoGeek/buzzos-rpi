use crate::{local, Result};
use chacha20poly1305::{aead::{Aead, KeyInit, Payload}, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

pub fn random<const N: usize>() -> [u8; N] { let mut b = [0; N]; getrandom::fill(&mut b).expect("sin números aleatorios"); b }
pub fn new_id() -> String { hex::encode(random::<16>()) }

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Key(pub [u8; 32]);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kdf { pub m: u32, pub t: u32, pub p: u32 }
/// 64 MiB y tres vueltas: medio segundo en un equipo modesto
pub const KDF: Kdf = Kdf { m: 65536, t: 3, p: 1 };

impl Key {
    pub fn new() -> Self { Key(random()) }
    /// Clave para un uso concreto. Con usos distintos salen claves sin relación entre sí
    pub fn sub(&self, what: &str) -> Key {
        let mut o = [0; 32]; hkdf::Hkdf::<sha2::Sha256>::new(None, &self.0).expand(format!("buzzster/1/{what}").as_bytes(), &mut o).unwrap(); Key(o)
    }
    /// `ctx` queda atado a los datos: no se pueden cambiar de sitio sin que se note
    pub fn seal(&self, ctx: &str, d: &[u8]) -> Vec<u8> {
        let n = random::<24>(); let c = XChaCha20Poly1305::new((&self.0).into()).encrypt(XNonce::from_slice(&n), Payload { msg: d, aad: ctx.as_bytes() }).expect("cifrar");
        [&n[..], &c].concat()
    }
    pub fn open(&self, ctx: &str, d: &[u8]) -> Option<Vec<u8>> {
        if d.len() < 40 { return None; }
        XChaCha20Poly1305::new((&self.0).into()).decrypt(XNonce::from_slice(&d[..24]), Payload { msg: &d[24..], aad: ctx.as_bytes() }).ok()
    }
    pub fn open_key(&self, ctx: &str, d: &[u8]) -> Option<Key> { let mut v = self.open(ctx, d)?; let k = v.as_slice().try_into().ok().map(Key); v.zeroize(); k }
}
impl Default for Key { fn default() -> Self { Self::new() } }

/// De la contraseña: (clave de acceso, clave que abre la maestra)
pub fn derive(pw: &str, salt: &[u8], k: Kdf) -> Result<(Key, Key)> {
    // un servidor manipulado podría pedir una derivación floja para adivinar la contraseña
    if k.m < KDF.m || k.t < KDF.t || k.m > 1 << 20 || k.t > 20 || !(1..=8).contains(&k.p) || salt.len() != 16 { return Err(local("El servidor ha enviado datos no válidos")); }
    let mut o = [0; 64];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, argon2::Params::new(k.m, k.t, k.p, Some(64)).map_err(local)?).hash_password_into(pw.as_bytes(), salt, &mut o).map_err(local)?;
    let r = (Key(o[..32].try_into().unwrap()), Key(o[32..].try_into().unwrap())); o.zeroize(); Ok(r)
}

const B32: &[u8; 32] = b"ABCDEFGHJKMNPQRSTVWXYZ0123456789";
/// Código de recuperación: 32 letras y cifras en grupos de cuatro, sin las que se confunden (I, L, O, U)
pub fn recovery_code() -> String {
    let v: String = random::<32>().iter().map(|b| B32[*b as usize & 31] as char).collect();
    v.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-")
}
/// (clave de acceso, clave que abre la maestra). Son 160 bits al azar: no hace falta derivación lenta
pub fn recovery_keys(code: &str) -> Option<(Key, Key)> {
    let c: String = code.to_uppercase().chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| match c { 'O' => '0', 'I' | 'L' => '1', c => c }).collect();
    if c.len() != 32 || !c.bytes().all(|b| B32.contains(&b)) { return None; }
    use sha2::Digest; let k = Key(sha2::Sha256::digest(c.as_bytes()).into()); Some((k.sub("rec/auth"), k.sub("rec/wrap")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sellar() {
        let k = Key::new(); let c = k.seal("a/1", b"hola"); assert_eq!(k.open("a/1", &c).unwrap(), b"hola"); assert!(k.open("a/2", &c).is_none()); assert!(Key::new().open("a/1", &c).is_none());
        for i in 0..c.len() { let mut d = c.clone(); d[i] ^= 1; assert!(k.open("a/1", &d).is_none()); } assert!(k.open("a/1", &c[..39]).is_none()); assert_ne!(k.sub("x").0, k.sub("y").0);
        assert_eq!(k.seal("", &k.0).len(), 72);
    }
    #[test]
    fn recuperar() { let c = recovery_code(); assert_eq!(c.len(), 39); let a = recovery_keys(&c).unwrap(); let b = recovery_keys(&format!(" {} ", c.to_lowercase().replace('-', " "))).unwrap(); assert_eq!(a.0 .0, b.0 .0); assert_ne!(a.0 .0, a.1 .0); assert!(recovery_keys("ABCD").is_none()); assert!(recovery_keys(&c.replace(&c[..1], "U")).is_none()); }
    #[test]
    fn floja() { assert!(derive("x", &[0; 16], Kdf { m: 8, t: 1, p: 1 }).is_err()); let (a, b) = derive("clave", &[1; 16], KDF).unwrap(); assert_ne!(a.0, b.0); assert_eq!(a.0, derive("clave", &[1; 16], KDF).unwrap().0 .0); assert_ne!(a.0, derive("clavE", &[1; 16], KDF).unwrap().0 .0); }
}

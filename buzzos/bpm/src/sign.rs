//! Firmas ed25519 de los índices de repositorio.
//!
//! El servidor firma `index.toml` con su clave privada y publica `index.toml.sig` (hex). Los clientes
//! guardan las claves públicas de confianza en /etc/bpm/keys/*.pub y rechazan índices remotos sin firma válida
//! (el índice lleva el SHA-256 de cada paquete, así que firmarlo protege también los .bpk).
use anyhow::{anyhow, bail, Context, Result};
pub use ed25519_dalek::SigningKey;
use ed25519_dalek::{Signature, Signer, Verifier, VerifyingKey};
use std::{fs, path::Path};

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
fn unhex(s: &str) -> Result<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 { bail!("hexadecimal no válido"); }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| anyhow!("hexadecimal no válido: {e}"))).collect()
}

/// Crea un par de claves: devuelve (privada, pública) en hexadecimal
pub fn keygen() -> Result<(String, String)> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow!("sin aleatoriedad del sistema: {e}"))?;
    let k = SigningKey::from_bytes(&seed);
    Ok((hex(&seed), hex(k.verifying_key().as_bytes())))
}

pub fn load_secret(path: &Path) -> Result<SigningKey> {
    let b = unhex(&fs::read_to_string(path).with_context(|| format!("leyendo {}", path.display()))?)?;
    let seed: [u8; 32] = b.try_into().map_err(|_| anyhow!("{}: clave privada de tamaño incorrecto", path.display()))?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn public_of(k: &SigningKey) -> String { hex(k.verifying_key().as_bytes()) }

pub fn sign(k: &SigningKey, data: &[u8]) -> String { hex(&k.sign(data).to_bytes()) }

/// Escribe <archivo>.sig junto al archivo
pub fn sign_file(k: &SigningKey, file: &Path) -> Result<()> {
    let data = fs::read(file)?;
    fs::write(format!("{}.sig", file.display()), sign(k, &data) + "\n")?;
    Ok(())
}

/// Comprueba la firma con las claves de `keys_dir` (*.pub); devuelve el nombre de la clave que firma
pub fn verify(data: &[u8], sig_hex: &str, keys_dir: &Path) -> Result<String> {
    let sig = Signature::from_slice(&unhex(sig_hex)?).map_err(|_| anyhow!("firma con formato incorrecto"))?;
    let mut tried = 0;
    for e in fs::read_dir(keys_dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("pub") { continue; }
        let Ok(b) = fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|s| unhex(&s)) else { continue };
        let Ok(arr) = <[u8; 32]>::try_from(b.as_slice()) else { continue };
        let Ok(vk) = VerifyingKey::from_bytes(&arr) else { continue };
        tried += 1;
        if vk.verify(data, &sig).is_ok() { return Ok(p.file_stem().unwrap().to_string_lossy().into_owned()); }
    }
    if tried == 0 { bail!("no hay claves de confianza en {}", keys_dir.display()); }
    bail!("la firma no corresponde a ninguna clave de confianza de {}", keys_dir.display())
}

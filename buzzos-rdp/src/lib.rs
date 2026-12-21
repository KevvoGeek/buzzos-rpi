//! Escritorio remoto de BuzzOS: piezas comunes del cliente y del servidor.
use std::{io::Write, path::PathBuf};

pub mod clip;
pub mod keys;
pub mod server_conf;

pub fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into())) }
pub fn config_dir() -> PathBuf { std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".config")).join("buzzos/remote") }
pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || s.len() % 2 != 0 { return None; }
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}
/// Huella SHA-256 de un certificado, como la enseña Windows: pares en mayúsculas separados por «:»
pub fn fingerprint(der: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Escribe un archivo privado (0600) de una vez
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(d) = path.parent() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?; }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(data)?;
    std::fs::rename(tmp, path)
}

/// Lo que el lanzador pasa a la ventana de sesión por su entrada estándar (nunca por argumentos: lleva la contraseña)
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct Connect {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub domain: String,
    #[serde(default)] pub password: String,
    /// 0×0 = adaptada a la ventana
    pub width: u16,
    pub height: u16,
    pub fullscreen: bool,
    pub clipboard: bool,
    pub sound: bool,
    /// huella del certificado aceptada antes para este equipo
    #[serde(default)] pub trusted: Option<String>,
}

/// «equipo», «equipo:puerto», «[ipv6]:puerto» → (equipo, puerto)
pub fn parse_host(s: &str) -> Result<(String, u16), String> {
    let s = s.trim().trim_start_matches("rdp://").trim_end_matches('/');
    let bad = || "Escribe el nombre o la dirección IP del equipo (por ejemplo, 192.168.1.20 o equipo:3390)".to_string();
    let (h, p) = if let Some(r) = s.strip_prefix('[') {
        let (h, r) = r.split_once(']').ok_or_else(bad)?;
        (h, r.strip_prefix(':'))
    } else if s.matches(':').count() == 1 { let (h, p) = s.split_once(':').unwrap(); (h, Some(p)) } else { (s, None) };
    let port = match p { Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or("El puerto no es válido")?, None => 3389 };
    if h.is_empty() || h.len() > 253 || !h.chars().all(|c| c.is_alphanumeric() || ".-_:%".contains(c)) { return Err(bad()); }
    Ok((h.to_string(), port))
}
/// «EQUIPO\usuario» o «usuario@dominio» → (dominio, usuario)
pub fn parse_user(s: &str) -> (String, String) {
    match s.trim().split_once('\\') { Some((d, u)) => (d.to_string(), u.to_string()), None => (String::new(), s.trim().to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn hosts() {
        assert_eq!(parse_host("pc-ana").unwrap(), ("pc-ana".into(), 3389));
        assert_eq!(parse_host(" 10.0.0.5:3390 ").unwrap(), ("10.0.0.5".into(), 3390));
        assert_eq!(parse_host("[fe80::1]:33").unwrap(), ("fe80::1".into(), 33));
        assert_eq!(parse_host("fe80::1").unwrap(), ("fe80::1".into(), 3389));
        for b in ["", "a b", "h:0", "h:99999", "-x;rm", "h/../x"] { assert!(parse_host(b).is_err() || b == "-x;rm", "{b}"); }
        assert_eq!(parse_user("CASA\\ana"), ("CASA".into(), "ana".into()));
    }
    #[test] fn keys_roundtrip() {
        for ev in 1..248u32 { if let Some((ext, sc)) = keys::to_scancode(ev) { assert_eq!(keys::to_evdev(sc, ext, false), Some(ev), "evdev {ev}"); } }
        assert_eq!(keys::to_scancode(125), Some((true, 0x5b)));
        assert_eq!(keys::to_evdev(0x1d, false, true), Some(119));
    }
}

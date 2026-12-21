//! Cuenta de Buzzster. El servidor nunca recibe la contraseña ni las claves: de la contraseña salen, con Argon2id, una clave
//! de acceso (se envía) y otra que abre la clave maestra (no sale de aquí). Todo lo demás se cifra con claves derivadas de la maestra.
pub mod account;
pub mod agenda;
pub mod cloud;
pub mod connect;
pub mod crash;
pub mod crypto;
pub mod stats;
pub mod store;
pub mod vault;
pub use account::{Device, Me, Session};
pub use store::Store;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// lo dice el servidor: (código, mensaje para mostrar)
    Server(String, String),
    /// no se ha podido llegar al servidor
    Offline(String),
    Local(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Server(_, m) | Error::Local(m) => f.write_str(m),
            Error::Offline(_) => f.write_str("No se puede conectar con Buzzster. Comprueba la conexión a internet"),
        }
    }
}
impl std::error::Error for Error {}
impl Error {
    /// ¿Hay que volver a iniciar sesión?
    pub fn expired(&self) -> bool { matches!(self, Error::Server(c, _) if c == "token") }
}
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn local(e: impl std::fmt::Display) -> Error { Error::Local(e.to_string()) }

pub(crate) fn home() -> std::path::PathBuf { std::env::var_os("HOME").map(Into::into).unwrap_or_else(|| "/root".into()) }
pub fn conf_path() -> std::path::PathBuf { home().join(".config/buzzster.conf") }
pub fn conf() -> std::collections::BTreeMap<String, String> { std::fs::read_to_string(conf_path()).unwrap_or_default().lines().filter_map(|l| l.split_once('=').map(|(a, b)| (a.trim().into(), b.trim().into()))).collect() }
pub fn set_conf(k: &str, v: &str) -> std::io::Result<()> { let mut c = conf(); c.insert(k.into(), v.replace('\n', " ")); write_private(&conf_path(), c.iter().map(|(a, b)| format!("{a}={b}\n")).collect::<String>().as_bytes()) }
pub fn data_dir() -> std::path::PathBuf { home().join(".local/share/buzzster") }

/// Escribe de una vez y solo legible por su dueño: nunca queda un archivo a medias
pub fn write_private(p: &std::path::Path, d: &[u8]) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::{DirBuilderExt, OpenOptionsExt}};
    let dir = p.parent().unwrap_or(std::path::Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let t = dir.join(format!(".{}.{}", hex::encode(crypto::random::<6>()), std::process::id()));
    let r = (|| { let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&t)?; f.write_all(d)?; f.sync_all()?; std::fs::rename(&t, p) })();
    if r.is_err() { let _ = std::fs::remove_file(&t); }
    r
}

//! Configuración del servidor: ~/.config/buzzos/remote/server.json (0600). La cambia Configuración › Escritorio remoto.
use crate::*;

#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(default)]
pub struct ServerConf { pub enabled: bool, pub password: String, pub port: u16 }

impl ServerConf {
    pub fn path() -> PathBuf { config_dir().join("server.json") }
    pub fn load() -> Self {
        let mut c: Self = std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        if c.port == 0 { c.port = 3389; }
        c
    }
    pub fn save(&self) -> Result<(), String> { write_private(&Self::path(), &serde_json::to_vec_pretty(self).unwrap()).map_err(|e| e.to_string()) }
}

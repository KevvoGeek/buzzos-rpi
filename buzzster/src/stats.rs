//! Estadísticas: una vez al día, que este equipo sigue en uso, con la versión y —si la hay— la tienda que lo instaló.
//! El instalador deja en /etc/buzzster-instalacion un resumen del hardware (no los números de serie). Cada usuario puede apagarlo
use crate::{account, conf, crypto, data_dir, local, set_conf, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::{SystemTime, UNIX_EPOCH}};

pub const FILE: &str = "/etc/buzzster-instalacion";
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Install { pub id: String, pub shop: String, pub name: String, pub virt: bool, pub send: bool }
fn parse(t: &str) -> Install { let m: BTreeMap<&str, &str> = t.lines().filter_map(|l| l.split_once('=')).collect(); let g = |k| m.get(k).copied().unwrap_or("").to_string(); Install { id: g("id"), shop: g("tienda"), name: g("nombre"), virt: g("virtual") == "1", send: g("enviar") == "1" } }
pub fn install() -> Install { parse(&std::fs::read_to_string(FILE).unwrap_or_default()) }
/// Lo que eligió el usuario; si no ha tocado nada, lo que se dijo al instalar
pub fn on() -> bool { conf().get("estadisticas").map_or_else(|| install().send, |v| v == "1") }
pub fn set(on: bool) -> std::io::Result<()> { set_conf("estadisticas", if on { "1" } else { "0" }) }
pub fn version() -> String { std::fs::read_to_string("/etc/os-release").unwrap_or_default().lines().find_map(|l| l.strip_prefix("VERSION=")).map(|v| v.trim_matches('"').into()).unwrap_or_else(|| "desconocida".into()) }
/// «k3f9 2mxq» → «K3F9-2MXQ», si tiene forma de código
pub fn shop_code(t: &str) -> Option<String> { let c: String = t.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect(); (c.len() == 8 && c.bytes().all(|b| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(&b))).then(|| format!("{}-{}", &c[..4], &c[4..])) }
/// Nombre de la tienda de un código
pub fn shop(code: &str) -> Result<String> { account::call(&account::server(), None, "GET", &format!("/v1/shops/{code}"), None).map(|v| v["name"].as_str().unwrap_or("").into()) }

fn day() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) }
/// Envía lo de hoy si toca. true: hecho o no hacía falta
pub fn ping() -> Result<bool> {
    if !on() { return Ok(true); } let c = conf(); let today = day().to_string(); if c.get("estadisticas_dia") == Some(&today) { return Ok(true); }
    let i = install(); let id = if i.id.len() == 64 { i.id } else { let p = data_dir().join("instalacion"); match std::fs::read_to_string(&p) { Ok(t) if t.len() == 64 => t, _ => { let t = hex::encode(crypto::random::<32>()); crate::write_private(&p, t.as_bytes()).map_err(local)?; t } } };
    let body: Value = json!({ "hw": account::b64(&hex::decode(&id).map_err(local)?), "shop": i.shop, "version": version(), "virtual": i.virt });
    let r = account::call(&account::server(), None, "POST", "/v1/installs", Some(body.clone()));
    // una tienda que ya no existe no impide contar el equipo
    let r = match r { Err(crate::Error::Server(c, _)) if c == "shop" => { let mut b = body; b["shop"] = json!(""); account::call(&account::server(), None, "POST", "/v1/installs", Some(b)) } r => r }; r?;
    set_conf("estadisticas_dia", &today).map_err(local)?; Ok(true)
}
#[cfg(test)]
mod tests { use super::*; #[test] fn tienda() { assert_eq!(shop_code(" k3f9 2mxq"), Some("K3F9-2MXQ".into())); for t in ["", "K3F9-2MX", "K3F9-2MX0", "K3F9-2MXÑ", "K3F9-2MXQQ"] { assert_eq!(shop_code(t), None, "{t}"); } let i = parse("id=ab\ntienda=K3F9-2MXQ\nnombre=Pepe = Hijos\nvirtual=0\nenviar=1\n"); assert_eq!((i.name.as_str(), i.virt, i.send), ("Pepe = Hijos", false, true)); } }

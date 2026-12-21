use crate::{crypto::{self, Kdf, Key, KDF}, local, Error, Result};
use base64::{prelude::BASE64_STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};

/// Dirección del servidor si nadie la cambia en /etc/buzzster.conf (`server = https://…`)
pub const SERVER: &str = "https://cuenta.buzzster.xyz";

pub fn server() -> String {
    std::env::var("BUZZSTER_SERVER").ok().or_else(|| std::fs::read_to_string("/etc/buzzster.conf").ok().and_then(|t| t.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "server").map(|(_, v)| v.trim().trim_matches('"').to_string()))))
        .filter(|s| !s.is_empty()).unwrap_or_else(|| SERVER.into()).trim_end_matches('/').to_string()
}
/// Sin cifrar solo se habla con este equipo o con una red privada (pruebas y servidores en casa)
pub fn safe_url(u: &str) -> bool {
    if u.starts_with("https://") { return true; }
    let Some(h) = u.strip_prefix("http://") else { return false }; let h = h.split('/').next().unwrap_or(""); if h.contains('@') { return false; }
    let h = h.rsplit_once(':').map_or(h, |(a, _)| a);
    h == "localhost" || h.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback() || a.is_private())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session { pub server: String, pub email: String, pub name: String, pub user: String, pub device: String, pub verified: bool, token: String, master: String }

#[derive(Clone, Debug, Deserialize)]
pub struct Me { pub email: String, pub name: String, pub verified: bool, pub quota: u64, pub used: u64 }
#[derive(Clone, Debug, Deserialize)]
pub struct Device { pub id: String, pub name: String, pub seen: i64, pub online: bool, pub this: bool }

pub(crate) fn agent(secs: Option<u64>) -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(10))).timeout_recv_response(Some(Duration::from_secs(60))).timeout_global(secs.map(Duration::from_secs))
        .max_redirects(0).user_agent("BuzzOS").build().into()
}
pub(crate) fn b64(d: &[u8]) -> String { B64.encode(d) }
pub(crate) fn un64(v: &Value) -> Result<Vec<u8>> { v.as_str().and_then(|s| B64.decode(s).ok()).ok_or_else(|| local("El servidor ha enviado datos no válidos")) }

fn net(e: ureq::Error) -> Error { Error::Offline(e.to_string()) }
pub(crate) fn finish(mut r: ureq::http::Response<ureq::Body>) -> Result<Value> {
    let st = r.status().as_u16();
    let v: Value = r.body_mut().with_config().limit(64 << 20).read_json().unwrap_or(Value::Null);
    if st == 200 { return Ok(v); }
    // sin la respuesta propia del servidor (por ejemplo, nginx con el servicio parado): cuenta como «sin conexión»
    match (v["error"].as_str(), v["message"].as_str()) {
        (Some(c), Some(m)) => Err(Error::Server(c.into(), m.chars().filter(|c| !c.is_control()).take(300).collect())),
        _ => Err(Error::Offline(format!("respuesta {st}"))),
    }
}
/// Una petición con JSON. `m`: GET, POST, PUT o DELETE
pub(crate) fn call(url: &str, token: Option<&str>, m: &str, path: &str, body: Option<Value>) -> Result<Value> {
    if !safe_url(url) { return Err(local("La dirección del servidor tiene que empezar por https://")); }
    let r = ureq::http::Request::builder().method(m).uri(format!("{url}{path}")).header("Content-Type", "application/json");
    let r = match token { Some(t) => r.header("Authorization", format!("Bearer {t}")), None => r };
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut a = agent(Some(90)).configure_request(r.body(body).map_err(local)?); a = a.allow_non_standard_methods(true);
    finish(agent(Some(90)).run(a.build()).map_err(net)?)
}

/// Los campos que cambian con la contraseña
fn locked(pw: &str, mk: &Key) -> Result<Value> {
    let salt = crypto::random::<16>(); let (auth, wrap) = crypto::derive(pw, &salt, KDF)?;
    Ok(json!({ "salt": b64(&salt), "kdf": KDF, "auth": b64(&auth.0), "wrapped": b64(&wrap.seal("mk/password", &mk.0)) }))
}
fn with(mut a: Value, b: Value) -> Value { if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) { a.extend(b); } a }
fn norm(e: &str) -> String { e.trim().to_lowercase() }
/// Al menos diez caracteres y no una de las de siempre: es lo único que protege los datos si roban el servidor
pub fn check_password(pw: &str) -> std::result::Result<(), &'static str> {
    let n = pw.chars().count(); let d = pw.chars().collect::<std::collections::HashSet<_>>().len(); let l = pw.to_lowercase();
    if n < 10 { return Err("La contraseña debe tener al menos 10 caracteres"); }
    if d < 5 || ["1234567890", "contraseña", "password", "qwertyuiop", "buzzster"].iter().any(|b| l.starts_with(b) && n < b.chars().count() + 5) { return Err("Esa contraseña es muy fácil de adivinar"); }
    Ok(())
}
pub fn device_name() -> String {
    let h = std::fs::read_to_string("/etc/hostname").unwrap_or_default(); let h: String = h.trim().chars().filter(|c| !c.is_control()).take(60).collect(); if h.is_empty() { "BuzzOS".into() } else { h }
}

fn field(v: &Value, k: &str) -> Result<String> { v[k].as_str().map(String::from).ok_or_else(|| local("El servidor ha enviado datos no válidos")) }
impl Session {
    fn from(server: &str, email: &str, v: &Value, mk: &Key) -> Result<Session> {
        Ok(Session { server: server.into(), email: norm(email), name: field(v, "name")?, user: field(v, "user")?, device: field(v, "device")?, verified: v["verified"] == true, token: field(v, "token")?, master: b64(&mk.0) })
    }
    /// Crea la cuenta: la sesión y el código de recuperación, que solo se ve esta vez
    pub fn register(server: &str, email: &str, name: &str, pw: &str, device: &str) -> Result<(Session, String)> {
        check_password(pw).map_err(local)?;
        let (mk, code) = (Key::new(), crypto::recovery_code()); let (ra, rw) = crypto::recovery_keys(&code).unwrap();
        let q = json!({ "email": norm(email), "name": name.trim(), "device": device, "rec_auth": b64(&ra.0), "rec_wrapped": b64(&rw.seal("mk/recovery", &mk.0)) });
        let v = call(server, None, "POST", "/v1/register", Some(with(q, locked(pw, &mk)?)))?;
        Ok((Self::from(server, email, &v, &mk)?, code))
    }
    fn auth(server: &str, email: &str, pw: &str) -> Result<(Key, Key)> {
        let p = call(server, None, "POST", "/v1/prelogin", Some(json!({ "email": norm(email) })))?;
        let k: Kdf = serde_json::from_value(p["kdf"].clone()).map_err(local)?; crypto::derive(pw, &un64(&p["salt"])?, k)
    }
    pub fn login(server: &str, email: &str, pw: &str, device: &str) -> Result<Session> {
        let (auth, wrap) = Self::auth(server, email, pw)?;
        let v = call(server, None, "POST", "/v1/login", Some(json!({ "email": norm(email), "auth": b64(&auth.0), "device": device })))?;
        let mk = wrap.open_key("mk/password", &un64(&v["wrapped"])?).ok_or_else(|| local("No se ha podido abrir la clave de la cuenta"))?;
        Self::from(server, email, &v, &mk)
    }
    /// Contraseña olvidada: con el código de recuperación se pone otra y los datos se conservan
    pub fn recover(server: &str, email: &str, code: &str, new: &str, device: &str) -> Result<Session> {
        check_password(new).map_err(local)?;
        let (ra, rw) = crypto::recovery_keys(code).ok_or_else(|| local("Ese código de recuperación no está completo"))?;
        let q = json!({ "email": norm(email), "rec_auth": b64(&ra.0), "device": device });
        let v = call(server, None, "POST", "/v1/recover", Some(q.clone()))?;
        let mk = rw.open_key("mk/recovery", &un64(&v["rec_wrapped"])?).ok_or_else(|| local("No se ha podido abrir la clave de la cuenta"))?;
        let v = call(server, None, "PUT", "/v1/recover", Some(with(q, locked(new, &mk)?)))?; Self::from(server, email, &v, &mk)
    }

    // ---------------------------------------------------------------- la sesión de este usuario
    pub fn path() -> PathBuf { crate::data_dir().join("sesion") }
    pub fn load() -> Option<Session> { serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok() }
    pub fn save(&self) -> Result<()> { self.save_to(&Self::path()) }
    pub fn save_to(&self, p: &std::path::Path) -> Result<()> { crate::write_private(p, &serde_json::to_vec(self).unwrap()).map_err(local) }
    /// Cierra la sesión aquí aunque no haya conexión
    pub fn logout(self) { let _ = self.call("DELETE", &format!("/v1/devices/{}", self.device), None); let _ = std::fs::remove_file(Self::path()); }

    pub fn call(&self, m: &str, path: &str, body: Option<Value>) -> Result<Value> { call(&self.server, Some(&self.token), m, path, body) }
    pub(crate) fn token(&self) -> &str { &self.token }
    pub fn key(&self, what: &str) -> Key { Key(B64.decode(&self.master).ok().and_then(|v| v.try_into().ok()).unwrap_or_else(crypto::random)).sub(what) }
    pub fn me(&self) -> Result<Me> { serde_json::from_value(self.call("GET", "/v1/me", None)?).map_err(local) }
    pub fn devices(&self) -> Result<Vec<Device>> { serde_json::from_value(self.call("GET", "/v1/devices", None)?).map_err(local) }
    pub fn remove_device(&self, id: &str) -> Result<()> { self.call("DELETE", &format!("/v1/devices/{id}"), None).map(|_| ()) }
    pub fn verify(&mut self, code: &str) -> Result<()> { self.call("POST", "/v1/verify", Some(json!({ "code": code.trim() })))?; self.verified = true; Ok(()) }
    pub fn resend(&self) -> Result<()> { self.call("POST", "/v1/verify/send", None).map(|_| ()) }
    pub fn change_password(&self, old: &str, new: &str) -> Result<()> {
        check_password(new).map_err(local)?; let (a, wrap) = Self::auth(&self.server, &self.email, old)?; let _ = wrap;
        let mk = Key(B64.decode(&self.master).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| local("La sesión está dañada"))?);
        self.call("PUT", "/v1/password", Some(with(json!({ "old": b64(&a.0) }), locked(new, &mk)?))).map(|_| ())
    }
    pub fn delete_account(&self, pw: &str) -> Result<()> { let (a, _) = Self::auth(&self.server, &self.email, pw)?; self.call("DELETE", "/v1/me", Some(json!({ "auth": b64(&a.0) })))?; let _ = std::fs::remove_file(Self::path()); Ok(()) }

    // ---------------------------------------------------------------- trozos de archivo
    pub fn blob_put(&self, id: &str, sealed: &[u8]) -> Result<()> {
        let r = agent(None).put(format!("{}/v1/blobs/{id}", self.server)).header("Authorization", format!("Bearer {}", self.token)).send(sealed).map_err(net)?;
        // repetir una subida que ya llegó no es un error
        match finish(r) { Err(Error::Server(c, _)) if c == "exists" => Ok(()), r => r.map(|_| ()) }
    }
    pub fn blob_get(&self, id: &str) -> Result<Vec<u8>> {
        let mut r = agent(None).get(format!("{}/v1/blobs/{id}", self.server)).header("Authorization", format!("Bearer {}", self.token)).call().map_err(net)?;
        if r.status() != 200 { return Err(finish(r).err().unwrap_or(Error::Offline("respuesta rara".into()))); }
        r.body_mut().with_config().limit((8 << 20) + 64).read_to_vec().map_err(net)
    }
    pub fn blob_del(&self, id: &str) -> Result<()> { self.call("DELETE", &format!("/v1/blobs/{id}"), None).map(|_| ()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direcciones() {
        for u in ["https://a.b", "http://127.0.0.1:80", "http://10.0.2.2:9", "http://192.168.1.4/x", "http://localhost:1"] { assert!(safe_url(u), "{u}"); }
        for u in ["http://a.b", "http://8.8.8.8", "ftp://x", "http://10.0.0.1@malo.org", "http://10.0.0.1.malo.org", ""] { assert!(!safe_url(u), "{u}"); }
    }
    #[test]
    fn claves_flojas() { for p in ["corta", "aaaaaaaaaaaa", "1234567890", "Contraseña1", "password123"] { assert!(check_password(p).is_err(), "{p}"); } for p in ["caballo correcto", "x7Kp2mQz9w"] { assert!(check_password(p).is_ok(), "{p}"); } }
}

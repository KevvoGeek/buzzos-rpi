//! DDNS: un nombre fijo que apunta a casa aunque la operadora cambie la dirección.
//! Las contraseñas llegan a curl por su entrada, así que no se ven en la lista de procesos.
use crate::{apply::log, conf::*};
use serde_json::{json, Value};
use std::{io::Write, net::Ipv4Addr, process::{Command, Stdio}, sync::Mutex, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

pub fn check(c: &Conf) -> Result<(), String> {
    let d = &c.ddns; if !d.activo { return Ok(()); } let no = |b: bool, m: &str| if b { Ok(()) } else { Err(m.to_string()) }; let plain = |s: &str| s.len() <= 500 && s.bytes().all(|b| b.is_ascii_graphic());
    no(d.nombre.contains('.') && d.nombre.len() <= 253 && d.nombre.split('.').all(host), "El nombre de DDNS va completo, por ejemplo micasa.duckdns.org")?;
    if d.servicio == Servicio::Propio { return no((d.url.starts_with("https://") || d.url.starts_with("http://")) && plain(&d.url), "La dirección de DDNS empieza por https://"); }
    no(!d.clave.is_empty() && plain(&d.clave), "Falta la clave de DDNS")?; no(d.servicio == Servicio::Duckdns || d.servicio == Servicio::Cloudflare || d.servicio == Servicio::Desec || (!d.usuario.is_empty() && plain(&d.usuario) && !d.usuario.contains(':')), "Falta el usuario de DDNS")?;
    no(d.servicio != Servicio::Duckdns || d.nombre.ends_with(".duckdns.org"), "El nombre de DuckDNS acaba en .duckdns.org")
}
fn enc(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }
pub fn curl(opts: &[(&str, String)]) -> Result<String, String> {
    let mut t = String::from("silent\nfail-with-body\nmax-time = 25\nipv4\nproto = \"=http,https\"\nuser-agent = \"BuzzOS-Router/0.1\"\n"); for (k, v) in opts { t += &format!("{k} = \"{}\"\n", v.replace('\\', "\\\\").replace('"', "\\\"")); }
    let mut p = Command::new("curl").args(["-q", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("curl: {e}"))?; let _ = p.stdin.take().unwrap().write_all(t.as_bytes()); let o = p.wait_with_output().map_err(|e| e.to_string())?;
    let r = String::from_utf8_lossy(&o.stdout).trim().chars().take(20000).collect::<String>(); if o.status.success() { Ok(r) } else if o.status.code() == Some(22) { Err("El servicio ha rechazado los datos".into()) } else { Err("No se ha podido hablar con el servicio".into()) }
}
pub fn public(i: Ipv4Addr) -> bool { let o = i.octets(); !(i.is_private() || i.is_loopback() || i.is_link_local() || i.is_unspecified() || (o[0] == 100 && o[1] & 0xc0 == 64)) }
/// La de la conexión si es pública; si hay otro router delante, la que se ve desde fuera
pub fn address(wan: &str) -> Result<Ipv4Addr, String> {
    if let Some(i) = wan.split('/').next().and_then(|a| a.parse().ok()).filter(|i| public(*i)) { return Ok(i); }
    curl(&[("url", "https://1.1.1.1/cdn-cgi/trace".into())])?.lines().find_map(|l| l.strip_prefix("ip=")?.parse().ok()).ok_or_else(|| "No se ha podido saber la IP pública".into())
}
/// La IP pública de ahora (la que se ve desde fuera), para el Resumen: con otro router delante no es la del WAN
static PUBLICA: std::sync::Mutex<(String, Option<Ipv4Addr>)> = std::sync::Mutex::new((String::new(), None));
pub fn publica() -> Option<Ipv4Addr> { PUBLICA.lock().unwrap_or_else(|e| e.into_inner()).1 }
/// Se vuelve a mirar al cambiar el WAN y cada 10 minutos (cada minuto mientras no se sepa)
pub fn watch_publica(wan: impl Fn() -> String) {
    let mut next = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5)); let w = wan(); let (old, known) = { let p = PUBLICA.lock().unwrap_or_else(|e| e.into_inner()); (p.0.clone(), p.1.is_some()) };
        if w == old && std::time::Instant::now() < next { continue; }
        let ip = if w.is_empty() { None } else { address(&w).ok() };
        let keep = ip.is_none() && w == old && known; if !keep { *PUBLICA.lock().unwrap_or_else(|e| e.into_inner()) = (w, ip); }
        next = std::time::Instant::now() + std::time::Duration::from_secs(if ip.is_some() { 600 } else { 60 });
    }
}
/// Lo que contestan los servicios con el protocolo de DynDNS
fn dyn2(r: &str) -> Result<(), String> { match r.split_whitespace().next().unwrap_or("") { "good" | "nochg" => Ok(()), "badauth" => Err("El servicio dice que el usuario o la clave no valen".into()), "nohost" | "notfqdn" => Err("El servicio no conoce ese nombre".into()), "abuse" => Err("El servicio ha bloqueado ese nombre".into()), _ => Err("El servicio no ha aceptado el cambio".into()) } }
fn send(d: &Ddns, ip: Ipv4Addr) -> Result<(), String> {
    let nic = |h: &str, u: &str| curl(&[("url", format!("https://{h}/nic/update?hostname={}&myip={ip}", d.nombre)), ("user", format!("{u}:{}", d.clave))]).and_then(|r| dyn2(&r));
    match d.servicio {
        Servicio::Duckdns => { let r = curl(&[("url", format!("https://www.duckdns.org/update?domains={}&token={}&ip={ip}", d.nombre.trim_end_matches(".duckdns.org"), enc(&d.clave)))])?; if r.starts_with("OK") { Ok(()) } else { Err("El servicio dice que el nombre o la clave no valen".into()) } }
        Servicio::Noip => nic("dynupdate.no-ip.com", &d.usuario), Servicio::Dynu => nic("api.dynu.com", &d.usuario), Servicio::Desec => nic("update.dedyn.io", &d.nombre),
        Servicio::Propio => curl(&[("url", d.url.replace("{ip}", &ip.to_string()).replace("{nombre}", &d.nombre))]).map(|_| ()),
        Servicio::Cloudflare => {
            let api = "https://api.cloudflare.com/client/v4/zones"; let ask = |u: String, more: &[(&str, String)]| -> Result<Value, String> { let mut o = vec![("url", u), ("header", format!("Authorization: Bearer {}", d.clave)), ("header", "Content-Type: application/json".into())]; o.extend_from_slice(more); serde_json::from_str(&curl(&o)?).map_err(|_| "El servicio ha contestado algo raro".into()) };
            let mut z = Some(d.nombre.as_str()); let mut id = None; while let Some(n) = z.filter(|n| n.contains('.')) { if let Some(i) = ask(format!("{api}?name={n}"), &[])?["result"][0]["id"].as_str() { id = Some(i.to_string()); break; } z = n.split_once('.').map(|x| x.1); }
            let u = format!("{api}/{}/dns_records", id.ok_or("Esa clave de Cloudflare no ve el dominio")?); let r = ask(format!("{u}?type=A&name={}", d.nombre), &[])?; let old = &r["result"][0];
            if old["content"].as_str() == Some(&ip.to_string()) { return Ok(()); } let mut b = json!({ "type": "A", "name": d.nombre, "content": ip.to_string(), "ttl": 60 });
            // sin la nube naranja: por ella no pasan ni la VPN ni los puertos abiertos
            let r = if let Some(i) = old["id"].as_str() { ask(format!("{u}/{}", enc(i)), &[("request", "PATCH".into()), ("data-raw", json!({ "content": ip.to_string() }).to_string())])? } else { b["proxied"] = json!(false); ask(u, &[("data-raw", b.to_string())])? };
            if r["success"] == true { Ok(()) } else { Err("El servicio no ha aceptado el cambio".into()) }
        }
    }
}
#[derive(Default)]
struct State { ip: String, date: u64, error: String, now: bool }
static S: Mutex<State> = Mutex::new(State { ip: String::new(), date: 0, error: String::new(), now: false });
pub fn again() { S.lock().unwrap().now = true; }
pub fn status(demo: bool) -> Value { if demo { return json!({ "ip": "203.0.113.24", "fecha": 1_797_811_200u64, "error": "" }); } let s = S.lock().unwrap(); json!({ "ip": s.ip, "fecha": s.date, "error": s.error }) }
/// Avisa al servicio solo si cambia la dirección o los datos, y una vez al día. Un fallo se reintenta cada vez más tarde:
/// los servicios bloquean a quien insiste
pub fn watch(get: impl Fn() -> (Ddns, String)) {
    let (mut done, mut next, mut look, mut wait) = (None::<(Ddns, String, Option<Ipv4Addr>, Instant)>, Instant::now(), Instant::now(), 60u64);
    loop {
        std::thread::sleep(Duration::from_secs(2)); let force = std::mem::take(&mut S.lock().unwrap().now); let (d, wan) = get(); if !d.activo { done = None; continue; } if wan.is_empty() { continue; }
        let same = done.as_ref().is_some_and(|x| x.0 == d && x.1 == wan); if !same || force { wait = 60; } else if Instant::now() < next && Instant::now() < look { continue; }
        // detrás de otro router, la pública puede cambiar sin que cambie la nuestra: se mira cada diez minutos
        look = Instant::now() + Duration::from_secs(600); let mut sent = done.as_ref().and_then(|x| x.2).filter(|_| same && !force); let mut when = done.as_ref().map_or_else(Instant::now, |x| x.3);
        let r = address(&wan).and_then(|ip| { if sent == Some(ip) && when.elapsed() < Duration::from_secs(86400) { return Ok(false); } if same && !force && Instant::now() < next { return Ok(false); } send(&d, ip).map(|_| { sent = Some(ip); when = Instant::now(); true }) });
        let mut s = S.lock().unwrap(); match r { Ok(true) => { *s = State { ip: sent.map(|i| i.to_string()).unwrap_or_default(), date: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs()), ..Default::default() }; wait = 60; next = Instant::now() + Duration::from_secs(600); } Ok(false) => next = next.max(Instant::now() + Duration::from_secs(60)), Err(e) => { log(format!("ddns: {e}")); s.error = e; sent = None; next = Instant::now() + Duration::from_secs(wait); look = next; wait = (wait * 2).min(3600); } }
        drop(s); done = Some((d, wan, sent, when));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comprobar() {
        let mut c = Conf::default(); check(&c).unwrap(); c.ddns = Ddns { activo: true, nombre: "micasa.duckdns.org".into(), clave: "a-b".into(), ..Default::default() }; check(&c).unwrap();
        for f in [|d: &mut Ddns| d.nombre = "micasa".into(), |d: &mut Ddns| d.nombre = "a b.duckdns.org".into(), |d: &mut Ddns| d.clave.clear(), |d: &mut Ddns| d.clave = "a\nurl = x".into(), |d: &mut Ddns| d.servicio = Servicio::Noip, |d: &mut Ddns| { d.servicio = Servicio::Propio; d.url = "file:///etc/shadow".into() }] { let mut x = c.clone(); f(&mut x.ddns); assert!(check(&x).is_err()); }
        assert!(!public("100.64.1.1".parse().unwrap()) && !public("192.168.1.2".parse().unwrap()) && public("203.0.113.5".parse().unwrap())); assert!(dyn2("good 1.2.3.4").is_ok() && dyn2("badauth").is_err() && dyn2("").is_err()); assert_eq!(enc("a&b="), "a%26b%3D");
    }
}

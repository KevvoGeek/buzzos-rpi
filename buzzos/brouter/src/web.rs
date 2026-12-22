//! Servidor web: los archivos del escritorio y la API. Solo escucha en casa (el cortafuegos no deja llegar desde internet)
use crate::{auth::Auth, conf::{self, Conf}, stat};
use serde_json::{json, Value};
use std::{io::Read, net::SocketAddr, path::PathBuf, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tiny_http::{Header, Method, Request, Response, Server};

include!(concat!(env!("OUT_DIR"), "/files.rs"));

/// Tiempo para confirmar un cambio antes de que se deshaga solo
const CONFIRM: Duration = Duration::from_secs(60);
pub struct Ctx { pub dir: PathBuf, pub auth: Auth, pub conf: Mutex<Conf>, pub back: Mutex<Option<(Conf, Instant)>>, pub demo: bool, pub tls: Option<Arc<crate::tls::Tls>>, pub apply: Box<dyn Fn(&Conf) -> Result<(), String> + Send + Sync> }

type Res = Result<Value, (u16, String)>;
fn bad<T>(m: impl Into<String>) -> Result<T, (u16, String)> { Err((400, m.into())) }
fn head(r: &Request, k: &'static str) -> String { r.headers().iter().find(|h| h.field.equiv(k)).map(|h| h.value.as_str().to_string()).unwrap_or_default() }
fn cookie(r: &Request) -> String { head(r, "Cookie").split(';').find_map(|c| c.trim().strip_prefix("brouter=").map(str::to_string)).unwrap_or_default() }

/// El engaño necesita un nombre de dominio ajeno: las direcciones IP escritas tal cual no valen para eso
fn known(n: &str, dominio: &str) -> bool { n.parse::<std::net::Ipv4Addr>().is_ok() || n.starts_with('[') || n == "router" || n == "localhost" || n == format!("router.{dominio}") }

/// Las claves no salen del router: la web recibe «» y, si devuelve «», se conserva la que había
fn hide(mut c: Conf) -> Conf { c.wifi.clave.clear(); c.wan.clave.clear(); c.ddns.clave.clear(); c.vigilar.clave.clear(); c.bgp.vecinos.iter_mut().for_each(|v| { v.clave.clear(); v.aviso_token.clear(); }); c }
fn keep(mut n: Conf, old: &Conf) -> Conf { if n.wifi.clave.is_empty() { n.wifi.clave = old.wifi.clave.clone(); } if n.vigilar.clave.is_empty() && n.vigilar.envio == old.vigilar.envio { n.vigilar.clave = old.vigilar.clave.clone(); } if n.ddns.clave.is_empty() { n.ddns.clave = old.ddns.clave.clone(); } if n.wan.clave.is_empty() { n.wan.clave = old.wan.clave.clone(); } for v in n.bgp.vecinos.iter_mut().filter(|v| v.clave.is_empty()) { if let Some(o) = old.bgp.vecinos.iter().find(|o| o.ip == v.ip) { v.clave = o.clave.clone(); } } for v in n.bgp.vecinos.iter_mut().filter(|v| v.aviso_token.is_empty()) { if let Some(o) = old.bgp.vecinos.iter().find(|o| o.nombre == v.nombre) { v.aviso_token = o.aviso_token.clone(); } } n }

impl Ctx {
    fn save(&self, c: &Conf) -> Result<(), String> { crate::write(&self.dir.join("router.toml"), &toml::to_string(c).map_err(|e| e.to_string())?, 0o600) }
    /// Aplica `n`. Al disco no llega hasta que se confirma: un corte de luz a mitad también vuelve a lo de antes
    fn change(&self, mut n: Conf) -> Result<(), String> {
        let old = self.conf.lock().unwrap().lan.clone(); crate::dn42::tidy(&mut n); crate::bgp::tidy(&mut n); conf::renumber(&old, &mut n); conf::check(&n)?;
        let mut back = self.back.lock().unwrap(); let mut cur = self.conf.lock().unwrap();
        if let Err(e) = (self.apply)(&n) { let _ = (self.apply)(&cur); return Err(e); }
        // al cambiar el Wi-Fi o la red hay que volver a conectarse antes de poder confirmar: más tiempo
        let t = if (&n.wifi, &n.lan) != (&cur.wifi, &cur.lan) { CONFIRM * 3 } else { CONFIRM };
        let old = back.take().map_or_else(|| cur.clone(), |b| b.0); *cur = n; *back = Some((old, Instant::now() + t)); drop(back); self.after(&cur); Ok(())
    }
    fn confirm(&self) -> Result<(), String> { let mut b = self.back.lock().unwrap(); if b.is_none() { return Err("Ese cambio ya se había deshecho".into()); } self.save(&self.conf.lock().unwrap())?; *b = None; crate::setup::note(&self.conf.lock().unwrap()); Ok(()) }
    /// Antes de quitar un complemento se apaga y se olvidan sus ajustes
    fn drop_plugin(&self, n: &str) -> Result<(), String> {
        if self.back.lock().unwrap().is_some() { return Err("Confirma antes el cambio pendiente".into()); }
        let mut c = self.conf.lock().unwrap(); let mut x = c.clone(); if x.complementos.remove(n).is_none() { return Ok(()); } (self.apply)(&x)?; self.save(&x)?; *c = x; Ok(())
    }
    fn after(&self, c: &Conf) { if let Some(t) = &self.tls { t.refresh(c); } }
    pub fn undo(&self, late: bool) { let mut b = self.back.lock().unwrap(); if b.as_ref().is_some_and(|b| !late || b.1 <= Instant::now()) { let old = b.take().unwrap().0; let mut c = self.conf.lock().unwrap(); if let Err(e) = (self.apply)(&old) { eprintln!("brouter: al deshacer: {e}"); } *c = old; self.after(&c); } }

    /// Si la antena no arranca en 5 GHz (canal no permitido, zona…), pasa a 2,4: sin Wi-Fi nadie podría entrar a arreglarlo
    fn rescue(&self) {
        if !crate::apply::AP_FAIL.swap(false, std::sync::atomic::Ordering::Relaxed) { return; }
        let _b = self.back.lock().unwrap(); let mut c = self.conf.lock().unwrap();
        // lo primero, la red de invitados: hay antenas que no pueden con dos redes, y sin ella la de casa vuelve
        if c.invitados.activo { let mut n = c.clone(); n.invitados.activo = false; let t = "El Wi-Fi no arrancaba con la red de invitados puesta: la he apagado para que vuelva la de casa"; eprintln!("brouter: {t}"); crate::vigila::add("wifi", t);
            match (self.apply)(&n) { Ok(()) => { *c = n; if _b.is_none() { let _ = self.save(&c); } } Err(e) => eprintln!("brouter: {e}") } return; }
        if c.wifi.banda != 5 || !crate::apply::has(&c.wifi.puerto) { return; }
        // primero otro canal: hay antenas y países que no dejan usar los altos
        let mut n = c.clone(); let t = if c.wifi.canal > 48 { n.wifi.canal = 36; "El Wi-Fi no arrancaba en ese canal de 5 GHz: se ha pasado al 36" } else { (n.wifi.banda, n.wifi.canal) = (2, 6); "El Wi-Fi no arrancaba en 5 GHz: se ha pasado a 2,4 GHz" }; eprintln!("brouter: {t}"); crate::vigila::add("wifi", t);
        match (self.apply)(&n) { Ok(()) => { *c = n; if _b.is_none() { let _ = self.save(&c); } } Err(e) => eprintln!("brouter: {e}") }
    }
    /// Se ha enchufado o quitado la antena elegida. En el disco no se toca: la elección sigue siendo la misma
    fn antenna(&self, seen: &mut (String, u8)) {
        let b = self.back.lock().unwrap(); if self.demo || b.is_some() { return; } let mut c = self.conf.lock().unwrap(); if !c.wifi.activo { return; } let p = crate::antena::port(&c.wifi); if p == c.wifi.puerto { seen.1 = 0; return; }
        // unos segundos iguales, por si solo se está reiniciando
        if seen.0 != p { *seen = (p, 0); return; } seen.1 += 1; if seen.1 < 5 { return; } seen.1 = 0; let mut n = c.clone(); n.wifi.puerto = p.clone(); let elegida = crate::antena::list(false).iter().any(|a| a.puerto == p && a.mac == c.wifi.mac);
        crate::vigila::add("wifi", if elegida || c.wifi.mac.is_empty() { "El Wi-Fi vuelve a usar la antena elegida" } else { "La antena elegida no está: el Wi-Fi usa la del router" }); match (self.apply)(&n) { Ok(()) => *c = n, Err(e) => eprintln!("brouter: {e}") }
    }

    fn api(&self, m: &Method, p: &str, body: &Value, who: &str, from: &str) -> Res {
        let s = |k: &str| body[k].as_str().unwrap_or("").to_string(); let e = |r: Result<(), String>| r.map(|_| json!({})).map_err(|e| (400, e));
        match (m, p) {
            (Method::Get, "estado") => { let mut e = stat::estado(&self.conf.lock().unwrap(), self.demo); e.pendiente = self.back.lock().unwrap().as_ref().map(|b| b.1.saturating_duration_since(Instant::now()).as_secs()); let mut v = serde_json::to_value(e).unwrap(); // tras una actualización, las páginas que estaban abiertas se recargan solas
                v["web"] = { use std::hash::{Hash, Hasher}; let mut h = std::hash::DefaultHasher::new(); for f in FILES { f.2.hash(&mut h); } format!("{:x}", h.finish()) }.into(); v["vigila"] = crate::vigila::brief(&self.conf.lock().unwrap(), self.demo); v["sin_anuncios"] = crate::anuncios::sin_anuncios().into(); v["portal"] = crate::portal::instalado().into(); v["invitados"] = crate::portal::cuantos().into(); v["publica"] = crate::ddns::publica().map(|i| i.to_string()).unwrap_or_default().into(); Ok(v) }
            (Method::Get, "informe") => Ok(crate::vigila::informe(&self.conf.lock().unwrap()).into()),
            (Method::Get, "conf") => Ok(serde_json::to_value(hide(self.conf.lock().unwrap().clone())).unwrap()),
            (Method::Get, "rutas") => Ok(stat::rutas(self.demo)),
            (Method::Get, "bgp") => Ok(serde_json::to_value(if self.demo { vec![] } else { crate::bgp::sesiones() }).unwrap()),
            (Method::Get, "dn42") => Ok(json!({ "publica": if self.demo { "demostracion0000000000000000000000000000000=".into() } else { crate::dn42::public() } })),
            (Method::Get, "actualiza") => Ok(crate::actualiza::status(self.demo)),
            (Method::Post, "actualiza" | "reiniciar" | "apagar" | "restablecer") if self.demo => bad("En la demo no se cambia el sistema"),
            (Method::Post, _) if matches!(p, "actualiza" | "reiniciar" | "apagar") && self.back.lock().unwrap().is_some() => bad("Confirma antes el cambio pendiente"),
            (Method::Post, "actualiza") => e(match s("que").as_str() { "buscar" => crate::tienda::spawn("buscar", "", crate::actualiza::search), "actualizar" => crate::tienda::spawn("actualizar", "", crate::actualiza::upgrade), "volver" => crate::tienda::spawn("volver", "", crate::actualiza::rollback), _ => Err("No existe".into()) }),
            (Method::Post, "restablecer") => {
                if crate::tienda::task().get("error").is_some_and(Value::is_null) { return bad("Espera a que termine lo que está en marcha"); }
                e(self.auth.confirm(&s("clave")).and_then(|_| crate::write(&self.dir.join("restablecer"), "", 0o600)).map(|_| { std::thread::spawn(|| { std::thread::sleep(Duration::from_millis(500)); crate::actualiza::reboot(false) }); }))
            }
            (Method::Post, "reiniciar" | "apagar") => { if crate::tienda::task().get("error").is_some_and(Value::is_null) { return bad("Espera a que termine lo que está en marcha"); } let off = p == "apagar"; std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(500)); crate::actualiza::reboot(off) }); Ok(json!({})) }
            (Method::Get, "anuncios") => Ok(if self.demo { crate::anuncios::demo() } else { let c = self.conf.lock().unwrap().clone(); crate::anuncios::status(&c) }),
            (Method::Post, "anuncios") => { let q = s("que"); match q.as_str() {
                "pausar" => e(if self.demo { Ok(()) } else { crate::anuncios::pause(body["minutos"].as_u64().unwrap_or(5).max(1)) }), "seguir" => e(if self.demo { Ok(()) } else { crate::anuncios::pause(0) }), "buscar" => { crate::anuncios::again(); Ok(json!({})) } "borrar" => { crate::anuncios::clear(); Ok(json!({})) }
                // no toca la red: entra sin tener que confirmarlo
                "permitir" | "bloquear" => { let Some(d) = crate::anuncios::domain(&s("dominio")) else { return bad("Eso no es un dominio") }; if self.back.lock().unwrap().is_some() { return bad("Confirma antes el cambio pendiente"); } let mut c = self.conf.lock().unwrap(); let mut n = c.clone(); let a = &mut n.anuncios; a.permitir.retain(|x| *x != d); a.bloquear.retain(|x| *x != d); if q == "permitir" { a.permitir.push(d) } else { a.bloquear.push(d) } conf::check(&n).map_err(|e| (400, e))?; self.save(&n).map_err(|e| (400, e))?; *c = n; Ok(json!({})) }
                _ => bad("No existe") } }
            (Method::Get, "parental") => Ok(crate::parental::status(&self.conf.lock().unwrap())),
            (Method::Post, "parental") => { if self.demo { return bad("En la demo no se cambia el sistema"); } let c = self.conf.lock().unwrap().clone(); e(crate::parental::order(&c, &s("que"), &s("nombre"), body["minutos"].as_u64().unwrap_or(0))) }
            (Method::Get, "antenas") => Ok(json!({ "lista": crate::antena::list(self.demo), "usb": crate::antena::usb(self.demo) })),
            (Method::Get, "registro") => Ok(crate::vigila::journal(self.demo)),
            (Method::Get, "avisos") => Ok(crate::vigila::list(self.demo)),
            (Method::Post, "avisos") => { let v = self.conf.lock().unwrap().vigilar.clone(); match s("que").as_str() { "leidos" => { crate::vigila::read(); Ok(json!({})) } "borrar" => { crate::vigila::clear(); Ok(json!({})) } "chat" if self.demo => Ok(json!([["123456789", "Ana (@ana)"]])), "chat" => { let k = s("clave"); crate::vigila::chats(if k.is_empty() { &v.clave } else { &k }).map_err(|e| (400, e)) }
                "probar" => e(if self.demo { Err("En la demo no se cambia el sistema".into()) } else { crate::vigila::send(&v, "Esto es una prueba: los avisos llegan bien") }), _ => bad("No existe") } }
            (Method::Post, "diagnostico") => { let c = self.conf.lock().unwrap().clone(); Ok(crate::vigila::diagnose(&c, self.demo)) }
            (Method::Post, "consumo") => Ok(crate::vigila::days(&s("mac"), self.demo)),
            // dar o negar permiso a un equipo nuevo: entra ya, sin tener que confirmarlo
            (Method::Post, "equipo") => {
                let m = s("mac"); if !conf::mac(&m) { return bad("Datos no válidos"); } if self.back.lock().unwrap().is_some() { return bad("Confirma antes el cambio pendiente"); } let mut c = self.conf.lock().unwrap(); let mut n = c.clone(); let si = s("que") == "permitir";
                if si { if !n.vigilar.aprobados.contains(&m) { n.vigilar.aprobados.push(m.clone()); } } else { n.vigilar.aprobados.retain(|x| *x != m); }
                match n.equipos.iter_mut().find(|e| e.mac == m) { Some(e) => e.bloqueado = !si, None if !si => n.equipos.push(conf::Equipo { mac: m, bloqueado: true, ..Default::default() }), None => {} }
                conf::check(&n).map_err(|e| (400, e))?; if let Err(e) = (self.apply)(&n) { let _ = (self.apply)(&c); return bad(e); } self.save(&n).map_err(|e| (400, e))?; *c = n; Ok(json!({}))
            }
            (Method::Get, "ddns") => Ok(crate::ddns::status(self.demo)),
            (Method::Post, "ddns") => { crate::ddns::again(); Ok(json!({})) }
            (Method::Get, "vpn") => Ok(if self.demo { json!({ "wg": [] }) } else { crate::vpn::status() }),
            // crea el cliente y devuelve su archivo: es la única vez que se ve su clave privada
            (Method::Post, "vpn") if self.demo => bad("En la demo no se crean claves"),
            (Method::Post, "vpn") => {
                if self.back.lock().unwrap().is_some() { return bad("Confirma antes el cambio pendiente"); }
                let mut c = self.conf.lock().unwrap(); let mut n = c.clone(); let wan = stat::estado(&c, false).wan.ip; let name = s("nombre"); let x = |e: String| (400, e);
                let t = if s("tipo") == "ovpn" { let t = crate::vpn::new_ovpn(&c, &name, &wan).map_err(x)?; n.vpn.ovpn.clientes.push(conf::ClienteOv { activo: true, nombre: name }); t } else { let (k, t) = crate::vpn::new_wg(&c, &name, &wan).map_err(x)?; n.vpn.wg.clientes.push(k); t };
                conf::check(&n).map_err(x)?; if let Err(e) = (self.apply)(&n) { let _ = (self.apply)(&c); return bad(e); } self.save(&n).map_err(x)?; *c = n;
                Ok(json!({ "archivo": t, "qr": if s("tipo") == "ovpn" { vec![] } else { crate::setup::qr(&t) } }))
            }
            (Method::Get, "tienda") => Ok(crate::tienda::list(&self.conf.lock().unwrap(), self.demo)),
            (Method::Post, "tienda") if self.demo => bad("En la demo no se instala nada"),
            (Method::Post, "tienda") => e(match s("que").as_str() { "instalar" => crate::tienda::job("instalar", &s("nombre")), "quitar" => { let n = s("nombre"); self.drop_plugin(&n).and_then(|_| crate::tienda::job("quitar", &n)) } "buscar" => crate::tienda::spawn("buscar", "", crate::actualiza::search), _ => Err("No existe".into()) }),
            (Method::Get, "qr-wifi") => Ok(json!({ "qr": crate::setup::qr(&crate::setup::wifi_text(&self.conf.lock().unwrap())) })),
            (Method::Get, "reglas") => Ok(json!({ "nft": crate::gen::nft(&self.conf.lock().unwrap()) })),
            (Method::Put, "conf") => { let n: Conf = match serde_json::from_value(body.clone()) { Ok(n) => n, Err(e) => return bad(format!("Datos no válidos: {e}")) }; let n = keep(n, &self.conf.lock().unwrap()); e(self.change(n)) }
            (Method::Post, "confirmar") => e(self.confirm()),
            (Method::Post, "deshacer") => { self.undo(false); Ok(json!({})) }
            (Method::Post, "clave") => e(self.auth.change(&s("actual"), &s("nueva"), who)),
            (Method::Post, "salir") => { self.auth.logout(who); Ok(json!({})) }
            _ => { let _ = from; Err((404, "No existe".into())) }
        }
    }

    fn handle(&self, mut r: Request) {
        let h = |k: &str, v: &str| Header::from_bytes(k, v).unwrap();
        let safe = |mut x: Response<std::io::Cursor<Vec<u8>>>| { for (k, v) in [("X-Content-Type-Options", "nosniff"), ("X-Frame-Options", "DENY"), ("Referrer-Policy", "no-referrer"), ("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")] { x.add_header(h(k, v)); } x };
        // por HTTPS, la conexión llega desde dentro y «peers» dice quién está al otro lado
        let peer = r.remote_addr().copied(); let tls = peer.filter(|a| a.ip().is_loopback()).and_then(|a| self.tls.as_ref()?.peers.lock().unwrap().get(&a.port()).copied());
        let from = tls.or(peer.map(|a| a.ip())).map(|a| a.to_string()).unwrap_or_default();
        // solo por la dirección del router o su nombre: una web de fuera no puede hacerse pasar por ella (DNS rebinding)
        let (host, c) = (head(&r, "Host"), self.conf.lock().unwrap().lan.clone()); let name = host.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(host.as_str(), |(n, _)| n);
        if !known(name, &c.dominio) { let _ = r.respond(safe(Response::from_string(format!("Abre http://{}", c.ip)).with_status_code(421))); return; }
        let url = r.url().split('?').next().unwrap_or("/").to_string();
        if url == "/ca.crt" && self.tls.is_some() { let x = match std::fs::read(self.dir.join("ca.crt")) { Ok(d) => Response::from_data(d).with_header(h("Content-Type", "application/x-x509-ca-cert")).with_header(h("Content-Disposition", "attachment; filename=\"buzzos-router.crt\"")), Err(_) => Response::from_string("No existe").with_status_code(404) }; let _ = r.respond(safe(x)); return; }
        // la contraseña nunca viaja sin cifrar
        if self.tls.is_some() && tls.is_none() { let _ = r.respond(safe(Response::from_string("").with_status_code(if url.starts_with("/api/") { 403 } else { 302 }).with_header(h("Location", &format!("https://{name}/"))))); return; }
        let Some(p) = url.strip_prefix("/api/") else {
            let x = match FILES.iter().find(|f| f.0 == url) { Some((_, t, d)) if *r.method() == Method::Get => Response::from_data(*d).with_header(h("Content-Type", t)).with_header(h("Cache-Control", if url.starts_with("/g/") || url.ends_with(".ttf") { "max-age=86400" } else { "no-cache" })), _ => Response::from_string("No existe").with_status_code(404) };
            let _ = r.respond(safe(x)); return;
        };
        let (who, m) = (cookie(&r), r.method().clone()); let mut set = None;
        let out: Res = (|| {
            // un formulario de otra web no puede poner esta cabecera
            if m != Method::Get && head(&r, "X-Brouter") != "1" { return Err((403, "Petición no permitida".into())); }
            let mut b = String::new(); if m != Method::Get { let mut l = r.as_reader().take(1 << 20); if l.read_to_string(&mut b).is_err() { return bad("Datos no válidos"); } }
            let v: Value = if b.is_empty() { Value::Null } else { serde_json::from_str(&b).map_err(|_| (400, "Datos no válidos".to_string()))? };
            match (&m, p) {
                (Method::Get, "sesion") => return Ok(json!({ "dentro": self.auth.valid(&who), "nueva": !self.auth.ready() })),
                (Method::Post, "entrar" | "crear") => { let k = v["clave"].as_str().unwrap_or(""); set = Some(if p == "crear" { self.auth.create(k) } else { self.auth.login(k, &from).inspect_err(|_| if !self.demo { crate::vigila::wrong_password(&from) }) }.map_err(|e| (400, e))?); return Ok(json!({})); }
                _ => {}
            }
            if !self.auth.valid(&who) { return Err((401, "Hay que entrar".into())); }
            self.api(&m, p, &v, &who, &from)
        })();
        let (code, v) = match out { Ok(v) => (200, v), Err((c, e)) => (c, json!({ "error": e })) };
        let mut x = Response::from_string(v.to_string()).with_status_code(code).with_header(h("Content-Type", "application/json")).with_header(h("Cache-Control", "no-store"));
        if let Some(t) = set { x.add_header(h("Set-Cookie", &format!("brouter={t}; Path=/; HttpOnly; SameSite=Strict{}", if tls.is_some() { "; Secure" } else { "" }))); }
        let _ = r.respond(safe(x));
    }
}

pub fn serve(ctx: Arc<Ctx>, listen: &str) -> Result<(), String> {
    if let Some(t) = ctx.tls.clone() {
        let ip = listen.rsplit_once(':').map_or("0.0.0.0", |x| x.0); let l = std::net::TcpListener::bind(format!("{ip}:443")).map_err(|e| format!("{ip}:443: {e}"))?;
        let port: u16 = listen.rsplit_once(':').and_then(|x| x.1.parse().ok()).unwrap_or(80); std::thread::spawn(move || t.serve(l, SocketAddr::from(([127, 0, 0, 1], port))));
    }
    let s = Arc::new(Server::http(listen).map_err(|e| format!("{listen}: {e}"))?); eprintln!("brouter: web en http://{listen}");
    for _ in 0..4 { let (s, c) = (s.clone(), ctx.clone()); std::thread::spawn(move || while let Ok(r) = s.recv() { c.handle(r); }); }
    let mut seen = Default::default(); loop { std::thread::sleep(Duration::from_secs(1)); ctx.undo(true); ctx.rescue(); ctx.antenna(&mut seen); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nombres() { for n in ["0.0.0.0", "192.168.77.1", "router", "router.casa", "localhost"] { assert!(known(n, "casa"), "{n}"); } for n in ["", "malo.com", "192.168.77.1.malo.com", "router.malo.com"] { assert!(!known(n, "casa"), "{n}"); } }
    #[test]
    fn cambios_que_se_deshacen() {
        let dir = std::env::temp_dir().join(format!("brouter-web-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let mut c = Conf::default(); c.wifi.clave = "clave del wifi".into();
        let x = Ctx { auth: Auth::new(dir.join("clave")), conf: Mutex::new(c.clone()), back: Mutex::new(None), demo: true, tls: None, dir: dir.clone(), apply: Box::new(|c| if c.lan.dominio == "falla" { Err("no".into()) } else { Ok(()) }) };
        let put = |f: &dyn Fn(&mut Conf)| { let mut n = hide(x.conf.lock().unwrap().clone()); f(&mut n); x.api(&Method::Put, "conf", &serde_json::to_value(n).unwrap(), "", "") };
        assert!(!x.api(&Method::Get, "conf", &Value::Null, "", "").unwrap().to_string().contains("clave del wifi"));
        put(&|c| c.lan.horas = 24).unwrap(); put(&|c| c.lan.horas = 48).unwrap();
        assert!(!dir.join("router.toml").exists()); x.undo(true); assert_eq!(x.conf.lock().unwrap().lan.horas, 48); // aún no ha vencido
        x.undo(false); assert_eq!(*x.conf.lock().unwrap(), c); assert!(x.confirm().is_err());
        put(&|c| c.lan.horas = 24).unwrap(); x.confirm().unwrap(); x.undo(false); let s: Conf = toml::from_str(&std::fs::read_to_string(dir.join("router.toml")).unwrap()).unwrap(); assert_eq!((s.lan.horas, s.wifi.clave.as_str()), (24, "clave del wifi"));
        assert!(put(&|c| c.lan.ip = "1.1.1.1".into()).is_err() && put(&|c| c.lan.dominio = "falla".into()).is_err()); assert_eq!(x.conf.lock().unwrap().lan.dominio, "casa");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

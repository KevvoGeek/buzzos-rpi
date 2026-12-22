//! Control parental y página de bloqueo.
//! Cada perfil junta unos equipos (por su IP fija, que es como los reconoce el DNS) y dice qué se les filtra y cuándo se quedan sin
//! internet. El filtro va en el DNS (zonas RPZ de unbound con la etiqueta del perfil); los cortes, en el cortafuegos (un conjunto de
//! MAC que se pone al día cada pocos segundos, sin recargar nada más). Los cortes a mano viven en memoria: al reiniciar se olvidan.
use crate::{apply::sh, conf::*};
use serde_json::{json, Value};
use std::{collections::{BTreeSet, HashMap}, fmt::Write, sync::Mutex, time::{SystemTime, UNIX_EPOCH}};

/// A dónde llevan los nombres bloqueados: no son de nadie (RFC 5737) y el router los atiende sin tenerlos
pub const IP_ANUNCIOS: &str = "192.0.2.53";
pub const IP_CONTROL: &str = "192.0.2.54";
pub const PUERTO_ANUNCIOS: u16 = 8053;
pub const PUERTO_CONTROL: u16 = 8054;
/// Listas de las categorías (las mismas personas que las de anuncios)
pub const ADULTOS: &str = "https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/wildcard/nsfw-onlydomains.txt";
pub const APUESTAS: &str = "https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/wildcard/gambling-onlydomains.txt";

const REDES: &[&str] = &["tiktok.com", "tiktokv.com", "tiktokcdn.com", "tiktokcdn-eu.com", "byteoversea.com", "ibytedtos.com", "musical.ly", "instagram.com", "cdninstagram.com", "facebook.com", "facebook.net", "fbcdn.net", "fb.com", "fb.me", "messenger.com",
    "snapchat.com", "sc-cdn.net", "snapkit.com", "snap-dev.net", "twitter.com", "x.com", "twimg.com", "t.co", "reddit.com", "redd.it", "redditmedia.com", "redditstatic.com", "discord.com", "discord.gg", "discordapp.com", "discordapp.net",
    "pinterest.com", "pinimg.com", "tumblr.com", "threads.net", "threads.com", "bsky.app", "bsky.social", "twitch.tv", "ttvnw.net", "jtvnw.net", "kick.com", "likee.video", "triller.co", "bereal.com", "vk.com", "omegle.com"];
/// DNS cifrado y relés privados: con ellos el equipo se saltaría el filtro
const DOH: &[&str] = &["dns.google", "dns.google.com", "8888.google", "cloudflare-dns.com", "one.one.one.one", "1dot1dot1dot1.cloudflare-dns.com", "dns.quad9.net", "dns9.quad9.net", "dns10.quad9.net", "dns11.quad9.net", "doh.opendns.com",
    "dns.adguard-dns.com", "dns.adguard.com", "dns.nextdns.io", "doh.cleanbrowsing.org", "doh.mullvad.net", "dns.mullvad.net", "doh.dns.sb", "dns.controld.com", "freedns.controld.com", "mask.icloud.com", "mask-h2.icloud.com", "use-application-dns.net"];
const DOH_IP: &str = "8.8.8.8, 8.8.4.4, 1.1.1.1, 1.0.0.1, 9.9.9.9, 149.112.112.112, 208.67.222.222, 208.67.220.220, 94.140.14.14, 94.140.15.15, 45.90.28.0, 45.90.30.0";
const DOH_IP6: &str = "2001:4860:4860::8888, 2001:4860:4860::8844, 2606:4700:4700::1111, 2606:4700:4700::1001, 2620:fe::fe, 2620:fe::9";
const GOOGLE: &[&str] = &["com", "es", "com.mx", "com.ar", "cl", "com.co", "com.pe", "co.ve", "com.ec", "com.uy", "com.py", "com.bo", "co.cr", "com.do", "com.gt", "com.br", "pt", "co.uk", "ie", "de", "fr", "it", "nl", "be", "ch", "at", "pl", "ca", "com.au", "us", "ad"];

/// Respuestas de la búsqueda segura: no cuentan como bloqueos
pub fn safe(n: &str) -> bool { let n = n.strip_prefix("www.").unwrap_or(n); n.starts_with("google.") || ["youtube.com", "m.youtube.com", "youtubei.googleapis.com", "youtube.googleapis.com", "youtube-nocookie.com", "bing.com", "duckduckgo.com"].contains(&n) }
pub fn mins(t: &str) -> Option<u32> { let (h, m) = t.trim().split_once(':')?; let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?); (h < 24 && m < 60 && t.trim().len() <= 5).then_some(h * 60 + m) }

pub fn check(c: &Conf) -> Result<(), String> {
    let p = &c.parental.perfiles; if p.len() > 20 { return Err("Hay demasiados perfiles".into()); }
    let mut seen = BTreeSet::new();
    for (i, x) in p.iter().enumerate() {
        let n = x.nombre.trim(); if n.is_empty() || n.len() > 40 || n.chars().any(char::is_control) { return Err("Cada perfil necesita un nombre (como mucho 40 letras)".into()); }
        if p[..i].iter().any(|y| y.nombre.trim() == n) { return Err(format!("Hay dos perfiles con el nombre «{n}»")); }
        if x.equipos.len() > 50 || x.bloquear.len() > 2000 || x.permitir.len() > 2000 || x.franjas.len() > 30 { return Err(format!("«{n}»: hay demasiadas entradas")); }
        for m in &x.equipos {
            if !c.equipos.iter().any(|e| e.mac == *m && !e.ip.is_empty()) { return Err(format!("«{n}»: para el control parental, guarda antes siempre la misma IP a cada equipo")); }
            if !seen.insert(m.clone()) { return Err("Un equipo solo puede estar en un perfil".into()); }
        }
        for d in x.bloquear.iter().chain(&x.permitir) { if crate::anuncios::domain(d).as_deref() != Some(d) { return Err(format!("«{d}» no es un dominio: por ejemplo ejemplo.com")); } }
        for f in &x.franjas { if f.dias.is_empty() || f.dias.len() > 7 || f.dias.iter().any(|d| *d > 6) || mins(&f.desde).is_none() || mins(&f.hasta).is_none() { return Err(format!("«{n}»: cada rato sin internet necesita días y horas, como 22:00")); } }
    }
    Ok(())
}

/// Perfiles encendidos con algún equipo, con su número (la etiqueta del DNS es «pN»)
pub fn active(c: &Conf) -> Vec<(usize, &Perfil)> { c.parental.perfiles.iter().enumerate().filter(|(_, p)| p.activo && !p.equipos.is_empty()).collect() }
fn ips<'a>(c: &'a Conf, p: &'a Perfil) -> impl Iterator<Item = &'a str> { c.equipos.iter().filter(|e| p.equipos.contains(&e.mac) && !e.ip.is_empty()).map(|e| e.ip.as_str()) }
/// IP → etiquetas de los perfiles en los que está
pub fn tags(c: &Conf) -> HashMap<String, Vec<String>> { let mut m: HashMap<String, Vec<String>> = HashMap::new(); for (i, p) in active(c) { for ip in ips(c, p) { m.entry(ip.into()).or_default().push(format!("p{i}")); } } m }
/// Qué categorías de listas hacen falta: (zona, dirección, etiquetas)
pub fn cats(c: &Conf) -> Vec<(&'static str, &'static str, String)> {
    let a = active(c); let t = |f: fn(&Perfil) -> bool| a.iter().filter(|(_, p)| f(p)).map(|(i, _)| format!("p{i}")).collect::<Vec<_>>().join(" ");
    [("adultos", ADULTOS, t(|p| p.adultos)), ("apuestas", APUESTAS, t(|p| p.apuestas))].into_iter().filter(|x| !x.2.is_empty()).collect()
}
/// Respuesta para un nombre bloqueado: la dirección de la página, o «no existe»
pub fn rec(c: &Conf, ip: &str) -> String { if c.anuncios.pagina { format!("A {ip}") } else { "CNAME .".into() } }
pub fn put(z: &mut String, d: &str, r: &str) { let _ = write!(z, "{d} {r}\n*.{d} {r}\n"); }
pub fn head(name: &str) -> String { format!("$ORIGIN {name}.\n$TTL 300\n@ SOA localhost. root.localhost. 1 3600 600 86400 300\n@ NS localhost.\n") }
/// Zona propia de un perfil: lo suyo permitido y bloqueado, el DNS cifrado, las redes y la búsqueda segura
pub fn zone(c: &Conf, i: usize) -> String {
    let p = &c.parental.perfiles[i]; let r = rec(c, IP_CONTROL); let mut z = head(&format!("perfil{i}"));
    for d in &p.permitir { put(&mut z, d, "CNAME rpz-passthru."); }
    let mine = |d: &str| p.permitir.iter().any(|x| x == d);
    for d in DOH { if !mine(d) { let _ = writeln!(z, "{d} CNAME ."); } }
    for d in p.bloquear.iter().map(String::as_str).chain(if p.redes { REDES } else { &[] }.iter().copied()) { if !mine(d) { put(&mut z, d, &r); } }
    if p.seguro {
        for t in GOOGLE { for n in [format!("google.{t}"), format!("www.google.{t}")] { let _ = writeln!(z, "{n} CNAME forcesafesearch.google.com."); } }
        for n in ["www.youtube.com", "m.youtube.com", "youtube.com", "youtubei.googleapis.com", "youtube.googleapis.com", "www.youtube-nocookie.com"] { let _ = writeln!(z, "{n} CNAME restrictmoderate.youtube.com."); }
        for n in ["bing.com", "www.bing.com"] { let _ = writeln!(z, "{n} CNAME strict.bing.com."); }
        for n in ["duckduckgo.com", "www.duckduckgo.com"] { let _ = writeln!(z, "{n} CNAME safe.duckduckgo.com."); }
    }
    z
}

// ---------------------------------------------------------------- horarios y cortes
/// Cortes y permisos a mano: perfil → (sin internet, hasta cuándo; 0 = hasta que se devuelva)
static OVR: Mutex<Option<HashMap<String, (bool, u64)>>> = Mutex::new(None);
/// MAC sin internet ahora mismo (lo que tiene el cortafuegos)
static CUT: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// (día de la semana, 0 = lunes; minuto del día), en la hora de casa
fn local() -> Option<(u32, u32)> { let o = sh(&["date", "+%u %H %M"]).ok()?; let v: Vec<u32> = o.split_whitespace().filter_map(|x| x.parse().ok()).collect(); (v.len() == 3).then(|| (v[0] - 1, v[1] * 60 + v[2])) }
/// Minutos que quedan del rato sin internet en el que estamos, si estamos en uno
pub fn franja(p: &Perfil, wd: u32, min: u32) -> Option<u32> {
    let m = wd * 1440 + min; let mut left = None;
    for f in &p.franjas { let (Some(a), Some(b)) = (mins(&f.desde), mins(&f.hasta)) else { continue }; let len = if b > a { b - a } else { b + 1440 - a };
        for d in &f.dias { let s = *d as u32 * 1440 + a; for x in [m, m + 10080] { if x >= s && x < s + len { left = Some(left.unwrap_or(0).max(s + len - x)); } } } }
    left
}
/// (sin internet, por qué, hasta cuándo)
fn state(p: &Perfil, t: Option<(u32, u32)>, ov: Option<(bool, u64)>, now: u64) -> (bool, &'static str, u64) {
    if let Some((cut, until)) = ov.filter(|o| o.1 == 0 || o.1 > now) { return (cut, if cut { "pausa" } else { "permiso" }, until); }
    match t.and_then(|(d, m)| franja(p, d, m)) { Some(l) => (true, "horario", now / 60 * 60 + l as u64 * 60), None => (false, "", 0) }
}
fn ovr<R>(f: impl FnOnce(&mut HashMap<String, (bool, u64)>) -> R) -> R { f(OVR.lock().unwrap().get_or_insert_with(HashMap::new)) }
pub fn status(c: &Conf) -> Value {
    let (t, n) = (local(), now());
    json!({ "perfiles": c.parental.perfiles.iter().map(|p| { let (cut, why, until) = state(p, t, ovr(|o| o.get(&p.nombre).copied()), n); json!({ "nombre": p.nombre, "cortado": cut && p.activo, "motivo": why, "hasta": until }) }).collect::<Vec<_>>() })
}
/// «cortar» (minutos; 0 = hasta devolverlo) o «devolver» (si es por el horario, hasta que acabe ese rato)
pub fn order(c: &Conf, que: &str, nombre: &str, minutos: u64) -> Result<(), String> {
    let p = c.parental.perfiles.iter().find(|p| p.nombre == nombre).ok_or("Ese perfil no existe")?; let n = now();
    ovr(|o| match que {
        "cortar" => { o.insert(p.nombre.clone(), (true, if minutos == 0 { 0 } else { n + minutos.min(10080) * 60 })); Ok(()) }
        "devolver" => { o.remove(&p.nombre); let (cut, why, until) = state(p, local(), None, n); if cut && why == "horario" { o.insert(p.nombre.clone(), (false, until)); } Ok(()) }
        _ => Err("No existe".to_string()),
    })?;
    tick(c); Ok(())
}
fn macs(c: &Conf) -> BTreeSet<String> {
    let (t, n) = (local(), now()); ovr(|o| o.retain(|k, v| (v.1 == 0 || v.1 > n) && c.parental.perfiles.iter().any(|p| p.nombre == *k)));
    active(c).into_iter().filter(|(_, p)| state(p, t, ovr(|o| o.get(&p.nombre).copied()), n).0).flat_map(|(_, p)| p.equipos.iter().cloned()).collect()
}
/// Pone al día el conjunto del cortafuegos si ha cambiado
pub fn tick(c: &Conf) {
    let m = macs(c); let mut g = CUT.lock().unwrap(); if *g == m { return; }
    let mut s = String::from("flush set inet brouter parental\n"); if !m.is_empty() { let _ = writeln!(s, "add element inet brouter parental {{ {} }}", m.iter().cloned().collect::<Vec<_>>().join(", ")); }
    match crate::apply::nft(&s) { Ok(()) => *g = m, Err(e) => crate::apply::log(format!("control parental: {e}")) }
}
pub fn watch(conf: impl Fn() -> Conf) { loop { tick(&conf()); std::thread::sleep(std::time::Duration::from_secs(10)); } }

/// (declaración del conjunto, reenvío antes de lo ya establecido, entrada, NAT de entrada)
pub fn nft(c: &Conf) -> [String; 4] {
    let cut = CUT.lock().unwrap(); let set = format!("  set parental {{ type ether_addr;{} }}\n", if cut.is_empty() { String::new() } else { format!(" elements = {{ {} }};", cut.iter().cloned().collect::<Vec<_>>().join(", ")) });
    let mut f = String::from("    ether saddr @parental reject with icmpx admin-prohibited\n");
    let all: Vec<_> = active(c).into_iter().flat_map(|(_, p)| p.equipos.iter().cloned()).collect();
    if !all.is_empty() { let m = all.join(", "); let _ = write!(f, "    ether saddr {{ {m} }} ip daddr {{ {DOH_IP} }} meta l4proto {{ tcp, udp }} th dport {{ 443, 853 }} reject\n    ether saddr {{ {m} }} ip6 daddr {{ {DOH_IP6} }} meta l4proto {{ tcp, udp }} th dport {{ 443, 853 }} reject\n"); }
    let (mut i, mut p) = (String::new(), String::new());
    if c.anuncios.pagina && (c.anuncios.activo || !active(c).is_empty()) {
        // por HTTPS no hay forma honrada de enseñar la página: se corta al momento (los navegadores prueban entonces por HTTP)
        let _ = writeln!(f, "    ip daddr {{ {IP_ANUNCIOS}, {IP_CONTROL} }} meta l4proto tcp reject with tcp reset\n    ip daddr {{ {IP_ANUNCIOS}, {IP_CONTROL} }} reject");
        let _ = writeln!(i, "    iifname \"br0\" tcp dport {{ {PUERTO_ANUNCIOS}, {PUERTO_CONTROL} }} accept");
        let _ = writeln!(p, "    iifname \"br0\" ip daddr {IP_ANUNCIOS} tcp dport 80 redirect to :{PUERTO_ANUNCIOS}\n    iifname \"br0\" ip daddr {IP_CONTROL} tcp dport 80 redirect to :{PUERTO_CONTROL}");
    }
    [set, f, i, p]
}

// ---------------------------------------------------------------- la página
fn esc(s: &str) -> String { s.chars().take(200).map(|c| match c { '<' => "&lt;".into(), '>' => "&gt;".into(), '&' => "&amp;".into(), '"' => "&quot;".into(), '\'' => "&#39;".into(), c if c.is_control() => String::new(), c => c.to_string() }).collect() }
pub fn page(host: &str, control: bool, en: bool, router: &str) -> String {
    let d = esc(host.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(host, |x| x.0));
    let (t, why, ask) = match (control, en) {
        (false, false) => ("Página bloqueada", "El router de casa bloquea esta dirección: está en una lista de anuncios, rastreadores o webs peligrosas.", "Si crees que es un error, quien administra el router puede permitirla en <b>Anuncios</b>."),
        (true, false) => ("Página bloqueada", "El control parental de casa no deja abrir esta web desde este equipo.", "Si la necesitas, pídeselo a quien administra el router."),
        (false, true) => ("Page blocked", "Your home router blocks this address: it is on a list of ads, trackers or dangerous sites.", "If you think this is a mistake, whoever manages the router can allow it in <b>Ads</b>."),
        (true, true) => ("Page blocked", "Parental controls at home don't allow this site on this device.", "If you need it, ask whoever manages the router."),
    };
    let r = esc(router);
    format!("<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{t}</title><style>body{{margin:0;min-height:100vh;display:grid;place-items:center;font:16px/1.5 system-ui,sans-serif;background:#10131a;color:#e8eaf0}}main{{max-width:30em;margin:24px;padding:32px;border-radius:16px;background:#1b2030;box-shadow:0 8px 32px #0006}}h1{{margin:0 0 8px;font-size:1.5em}}code{{display:block;margin:16px 0;padding:10px 12px;border-radius:8px;background:#0c0f16;color:#ff8a7a;word-break:break-all}}small{{color:#9aa3b5}}svg{{width:48px;height:48px}}</style></head><body><main><svg viewBox=\"0 0 48 48\" fill=\"none\" stroke=\"{}\" stroke-width=\"3\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M24 5l16 6v11c0 10-6.5 17.5-16 21C14.5 39.5 8 32 8 22V11z\"/><path d=\"M18 18l12 12M30 18L18 30\"/></svg><h1>{t}</h1><code>{d}</code><p>{why}</p><p><small>{ask}<br>BuzzOS Router · {r}</small></p></main></body></html>",
        if en { "en" } else { "es" }, if control { "#b69cff" } else { "#ff8a7a" })
}
/// Atiende la página en los dos puertos a los que el cortafuegos manda lo bloqueado
pub fn serve(router: impl Fn() -> String + Send + Sync + 'static) {
    let router = std::sync::Arc::new(router);
    for (port, control) in [(PUERTO_ANUNCIOS, false), (PUERTO_CONTROL, true)] {
        let Ok(s) = tiny_http::Server::http(format!("0.0.0.0:{port}")) else { crate::apply::log(format!("página de bloqueo: no se puede abrir el puerto {port}")); continue };
        let s = std::sync::Arc::new(s);
        for _ in 0..2 { let (s, router) = (s.clone(), router.clone()); std::thread::spawn(move || while let Ok(r) = s.recv() {
            let hd = |k: &'static str| r.headers().iter().find(|h| h.field.equiv(k)).map(|h| h.value.as_str().to_string()).unwrap_or_default();
            let en = !hd("Accept-Language").to_lowercase().starts_with("es"); let body = page(&hd("Host"), control, en, &router());
            let h = |k: &str, v: &str| tiny_http::Header::from_bytes(k, v).unwrap();
            let _ = r.respond(tiny_http::Response::from_string(body).with_status_code(403).with_header(h("Content-Type", "text/html; charset=utf-8")).with_header(h("Cache-Control", "no-store")).with_header(h("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'")));
        }); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn perfil() -> Perfil { Perfil { nombre: "Peques".into(), equipos: vec!["aa:bb:cc:00:11:22".into()], franjas: vec![Franja { dias: vec![0, 1, 2, 3, 6], desde: "22:00".into(), hasta: "07:30".into() }], ..Default::default() } }
    #[test]
    fn horario() {
        let p = perfil();
        assert_eq!(franja(&p, 0, 22 * 60), Some(570)); assert_eq!(franja(&p, 1, 7 * 60), Some(30)); assert_eq!(franja(&p, 1, 7 * 60 + 30), None);
        assert_eq!(franja(&p, 4, 23 * 60), None); // viernes no
        assert_eq!(franja(&p, 0, 60), Some(390)); // lunes a la 1: viene del domingo
        assert_eq!(state(&p, Some((0, 23 * 60)), None, 600).0, true); assert_eq!(state(&p, Some((0, 23 * 60)), Some((false, 0)), 600).1, "permiso"); assert_eq!(state(&p, Some((4, 12 * 60)), Some((true, 500)), 600).0, false);
    }
    #[test]
    fn comprobar() {
        let mut c = crate::anuncios::tests::sample(); c.parental.perfiles = vec![perfil()]; check(&c).unwrap();
        c.parental.perfiles[0].franjas[0].hasta = "25:00".into(); assert!(check(&c).is_err()); c.parental.perfiles[0].franjas.clear();
        c.parental.perfiles[0].equipos.push("aa:bb:cc:00:99:99".into()); assert!(check(&c).is_err()); c.parental.perfiles[0].equipos.pop();
        c.parental.perfiles.push(perfil()); assert!(check(&c).is_err()); c.parental.perfiles[1].nombre = "Otro".into(); assert!(check(&c).unwrap_err().contains("un perfil"));
    }
    #[test]
    fn zona_y_pagina() {
        let mut c = crate::anuncios::tests::sample(); let mut p = perfil(); p.redes = true; p.bloquear = vec!["juegos.com".into()]; p.permitir = vec!["dns.google".into()]; c.parental.perfiles = vec![p];
        let z = zone(&c, 0); assert!(z.contains("*.tiktok.com A 192.0.2.54\n") && z.contains("juegos.com A 192.0.2.54\n") && z.contains("www.google.es CNAME forcesafesearch.google.com.") && z.contains("dns.google CNAME rpz-passthru.") && !z.contains("dns.google CNAME .\n") && z.contains("cloudflare-dns.com CNAME .\n"));
        assert_eq!(tags(&c)["192.168.77.10"], vec!["p0"]); assert_eq!(cats(&c), vec![("adultos", ADULTOS, "p0".to_string()), ("apuestas", APUESTAS, "p0".to_string())]);
        let x = page("<b>malo.com:80", true, false, "192.168.77.1"); assert!(x.contains("&lt;b&gt;malo.com</code>") && x.contains("control parental"));
        c.anuncios.pagina = false; assert!(zone(&c, 0).contains("juegos.com CNAME .\n"));
    }
}

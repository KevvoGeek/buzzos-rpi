//! Lo que el router vigila solo: equipos nuevos, cortes de internet, consumo de cada equipo y avisos. Y el diagnóstico de
//! «¿por qué no va internet?». El consumo se cuenta en bytes por equipo y día: ni páginas, ni horas, ni destinos.
use crate::{apply::{log, sh, VAR}, conf::*, ddns, stat};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, net::{Ipv4Addr, SocketAddr, TcpStream}, path::Path, process::Command, sync::Mutex, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// Día local, contado desde 1970, y día del mes
fn today() -> (i64, i64) { unsafe { let t = now() as _; let mut m: libc::tm = std::mem::zeroed(); libc::localtime_r(&t, &mut m); ((now() as i64 + m.tm_gmtoff as i64) / 86400, m.tm_mday as i64) } }

/// Informe técnico para pegarlo cuando algo de red no va: direcciones, reglas, rutas (también las de BGP), bird y el
/// cortafuegos de reenvío, y pings desde el router con cada origen. Sin claves: no lee la configuración
pub fn informe(c: &crate::conf::Conf) -> String {
    let mut o = String::new();
    let mut run = |t: &str, a: &[&str]| { let r = Command::new("timeout").arg("8").args(a).output(); let x = r.map(|r| String::from_utf8_lossy(&r.stdout).into_owned() + &String::from_utf8_lossy(&r.stderr)).unwrap_or_else(|e| e.to_string());
        let x: String = x.lines().take(80).collect::<Vec<_>>().join("\n"); o += &format!("### {t}\n{x}\n\n"); };
    run("ip -6 addr", &["ip", "-6", "-br", "addr"]); run("ip -4 addr", &["ip", "-4", "-br", "addr"]);
    run("ip -6 rule", &["ip", "-6", "rule"]); run("ip -4 rule", &["ip", "-4", "rule"]);
    run("ip -6 route (main)", &["ip", "-6", "route"]); run("ip -6 route (BGP)", &["ip", "-6", "route", "show", "table", crate::bgp::TABLE]);
    run("ip -4 route (main)", &["ip", "-4", "route"]); run("ip -4 route (BGP)", &["ip", "-4", "route", "show", "table", crate::bgp::TABLE]);
    run("túneles", &["ip", "-d", "link", "show", "type", "gre"]);
    run("bird: sesiones", &["birdc", "-s", "/run/bird/bird.ctl", "show", "protocols"]); run("bird: ruta por defecto v6", &["birdc", "-s", "/run/bird/bird.ctl", "show", "route", "for", "::/0", "all"]);
    run("sysctl", &["sh", "-c", "for k in net.ipv6.conf.all.forwarding net.ipv6.conf.wan.accept_ra net.ipv6.conf.wan.forwarding net.ipv6.conf.br0.accept_ra; do printf '%s = ' $k; cat /proc/sys/$(echo $k | tr . /); done"]);
    run("cortafuegos: reenvío", &["nft", "list", "chain", "inet", "brouter", "reenvio"]);
    let casa6 = crate::bgp::casa(c).1.map(|a| a.split('/').next().unwrap_or("").to_string());
    for v in c.bgp.vecinos.iter().filter(|v| c.bgp.activo && v.activo && !v.mia6.is_empty()) { let a = v.mia6.split('/').next().unwrap_or(""); run(&format!("ping desde el túnel «{}» ({a})", v.nombre), &["ping", "-6", "-c", "2", "-W", "2", "-I", a, "2606:4700:4700::1111"]); }
    if let Some(a) = casa6.filter(|a| !a.is_empty()) { run(&format!("ping desde casa ({a})"), &["ping", "-6", "-c", "2", "-W", "2", "-I", &a, "2606:4700:4700::1111"]); }
    o
}
/// ¿Se resuelve el nombre en menos de «seg» segundos? Lo hace brouter mismo: en el AC2100 no hay getent
fn resuelve(n: &str, seg: u64) -> bool {
    let (tx, rx) = std::sync::mpsc::channel(); let n = format!("{n}:443");
    std::thread::spawn(move || { use std::net::ToSocketAddrs; let _ = tx.send(n.to_socket_addrs().is_ok_and(|mut a| a.any(|x| x.is_ipv4()))); });
    rx.recv_timeout(std::time::Duration::from_secs(seg)).unwrap_or(false)
}
pub fn check(c: &Conf) -> Result<(), String> {
    let v = &c.vigilar; let no = |b: bool, m: &str| if b { Ok(()) } else { Err(m.to_string()) };
    no(v.aprobados.len() <= 2000 && v.aprobados.iter().all(|m| mac(m)), "Hay un equipo permitido que no es válido")?;
    match v.envio {
        Envio::No => Ok(()),
        Envio::Telegram => { no(token(&v.clave), "Falta el token del bot de Telegram")?; no(!v.destino.is_empty() && v.destino.trim_start_matches(['-', '@']).bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'), "Falta el número de chat de Telegram") }
    }
}

/// (reenvío, tabla aparte que solo cuenta)
pub fn nft(c: &Conf) -> [String; 2] {
    let v = &c.vigilar; let wan = c.wan_if();
    let f = if v.nuevos != Nuevos::Aprobar { String::new() } else if v.aprobados.is_empty() { "    iifname \"br0\" oifname != \"br0\" drop\n".into() } else { format!("    iifname \"br0\" oifname != \"br0\" ether saddr != {{ {} }} drop\n", v.aprobados.join(", ")) };
    [f, format!("table inet brouter_cuenta\ndelete table inet brouter_cuenta\ntable inet brouter_cuenta {{
  set sube {{ type ether_addr; size 4096; flags dynamic; counter; }}
  set baja4 {{ type ipv4_addr; size 4096; flags dynamic; counter; }}
  set baja6 {{ type ipv6_addr; size 16384; flags dynamic, timeout; timeout 2d; counter; }}
  chain cuenta {{
    type filter hook forward priority filter + 10; policy accept;
    iifname \"br0\" oifname \"{wan}\" update @sube {{ ether saddr }}
    iifname \"{wan}\" oifname \"br0\" meta nfproto ipv4 update @baja4 {{ ip daddr }}
    iifname \"{wan}\" oifname \"br0\" meta nfproto ipv6 update @baja6 {{ ip6 daddr }}
  }}
}}
")]
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Aviso { t: u64, tipo: String, texto: String, leido: bool }
/// Lo que se guarda en la tarjeta: `dias` es equipo → día → [baja, sube]
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved { avisos: Vec<Aviso>, vistos: BTreeMap<String, [u64; 2]>, dias: BTreeMap<String, BTreeMap<i64, [u64; 2]>>, novedades: String }
#[derive(Default)]
struct State { s: Saved, ready: bool, dirty: bool, prev: HashMap<String, u64>, speed: HashMap<String, [f64; 2]>, polled: Option<Instant>, ip: HashMap<String, String>, queue: Vec<String>, down: Option<u64>, net: Option<bool>, fails: Vec<Instant>, sent_error: String, wifi: Vec<(u64, String, String)>, air: std::collections::VecDeque<String> }
static S: Mutex<Option<State>> = Mutex::new(None);
fn with<R>(f: impl FnOnce(&mut State) -> R) -> R { f(S.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(State::default)) }
fn file() -> String { format!("{VAR}/vigila.json") }
fn save() { if let Some(t) = with(|s| if std::mem::take(&mut s.dirty) { serde_json::to_string(&s.s).ok() } else { None }) { if let Err(e) = crate::write(Path::new(&file()), &t, 0o600) { log(e); } } }

pub fn add(tipo: &str, texto: impl Into<String>) { let texto = texto.into(); with(|s| { s.s.avisos.push(Aviso { t: now(), tipo: tipo.into(), texto: texto.clone(), leido: false }); let n = s.s.avisos.len(); if n > 200 { s.s.avisos.drain(..n - 200); } s.queue.push(texto); if s.queue.len() > 50 { s.queue.remove(0); } s.dirty = true; }) }
/// Contraseñas mal puestas en la web: a la quinta en diez minutos, aviso
pub fn wrong_password(from: &str) { let hit = with(|s| { s.fails.retain(|t| t.elapsed() < Duration::from_secs(600)); s.fails.push(Instant::now()); s.fails.len() == 5 }); if hit { add("clave", format!("Alguien ha fallado 5 veces la contraseña del router desde {from}")); } }

fn neighbours() -> HashMap<String, String> { ["-4", "-6"].iter().flat_map(|f| sh(&["ip", f, "neigh", "show", "dev", "br0"]).unwrap_or_default().lines().filter_map(|l| { let w: Vec<_> = l.split_whitespace().collect(); let i = w.iter().position(|x| *x == "lladdr")?; Some((w.first()?.to_string(), w.get(i + 1)?.to_string())) }).collect::<Vec<_>>()).collect() }
/// Los contadores: «conjunto elemento» → bytes
fn counters(t: &str) -> HashMap<String, u64> {
    let v: Value = serde_json::from_str(t).unwrap_or_default(); let mut m = HashMap::new();
    for s in v["nftables"].as_array().into_iter().flatten().filter_map(|x| x.get("set")) { let n = s["name"].as_str().unwrap_or(""); for e in s["elem"].as_array().into_iter().flatten() { let e = &e["elem"]; if let (Some(k), Some(b)) = (e["val"].as_str(), e["counter"]["bytes"].as_u64()) { m.insert(format!("{n} {k}"), b); } } } m
}
fn count(s: &mut State, cur: HashMap<String, u64>, day: i64) {
    let dt = s.polled.map(|p| p.elapsed().as_secs_f64()).unwrap_or(0.); s.polled = Some(Instant::now()); let mut add: HashMap<String, [u64; 2]> = HashMap::new();
    for (k, b) in &cur { let (set, e) = k.split_once(' ').unwrap_or(("", "")); let Some(m) = (if set == "sube" { Some(e.to_string()) } else { s.ip.get(e).cloned() }) else { continue };
        // si se han recargado las reglas, el contador empieza otra vez de cero
        let old = s.prev.get(k).copied().unwrap_or(0); add.entry(m).or_default()[(set == "sube") as usize] += if *b >= old { b - old } else { *b }; }
    // de lo que todavía no se sabe de quién es se guarda la cuenta de antes: se apunta cuando se sepa
    let prev = std::mem::take(&mut s.prev); s.prev = cur.into_iter().map(|(k, b)| { let known = k.starts_with("sube ") || k.split_once(' ').is_some_and(|x| s.ip.contains_key(x.1)); let v = if known { b } else { prev.get(&k).copied().unwrap_or(0).min(b) }; (k, v) }).collect();
    s.speed = add.iter().map(|(m, b)| (m.clone(), if dt > 0.5 { [b[0] as f64 / dt, b[1] as f64 / dt] } else { [0.; 2] })).collect();
    for (m, b) in add { if b == [0, 0] || s.s.dias.len() > 2000 { continue; } let d = s.s.dias.entry(m).or_default().entry(day).or_default(); d[0] += b[0]; d[1] += b[1]; s.dirty = true; }
}
/// Resumen para la web: por equipo, [baja ahora, sube ahora, hoy, hoy, mes, mes]
pub fn brief(c: &Conf, demo: bool) -> Value {
    if demo { return json!({ "sin": 2, "internet": true, "nuevos": ["aa:bb:cc:00:11:04"], "consumo": { "aa:bb:cc:00:11:01": [310000.0, 24000.0, 1_840_000_000u64, 212_000_000u64, 31_400_000_000u64, 4_100_000_000u64], "aa:bb:cc:00:11:02": [1200.0, 900.0, 640_000_000u64, 95_000_000u64, 18_200_000_000u64, 2_900_000_000u64], "aa:bb:cc:00:11:03": [3_100_000.0, 41_000.0, 9_800_000_000u64, 130_000_000u64, 142_000_000_000u64, 1_700_000_000u64] } }); }
    let (d, md) = today(); with(|s| { let mut m: BTreeMap<&String, [f64; 6]> = BTreeMap::new();
        for (k, v) in &s.s.dias { let e = m.entry(k).or_default(); for (x, b) in v { if *x == d { e[2] = b[0] as f64; e[3] = b[1] as f64; } if *x > d - md { e[4] += b[0] as f64; e[5] += b[1] as f64; } } } for (k, v) in &s.speed { let e = m.entry(k).or_default(); (e[0], e[1]) = (v[0], v[1]); }
        let nuevos: Vec<_> = if c.vigilar.nuevos == Nuevos::Aprobar { s.s.vistos.keys().filter(|m| !c.vigilar.aprobados.contains(m) && !c.equipos.iter().any(|e| e.mac == **m && e.bloqueado)).collect() } else { vec![] };
        json!({ "sin": s.s.avisos.iter().filter(|a| !a.leido).count(), "internet": s.net, "consumo": m, "nuevos": nuevos }) })
}
/// Lo gastado los últimos 30 días por un equipo, del más antiguo a hoy
pub fn days(m: &str, demo: bool) -> Value { let d = today().0; if demo { return json!((0..30u64).map(|i| [(i * 7919 % 13 + 2) * 400_000_000, (i * 31 % 7 + 1) * 40_000_000]).collect::<Vec<_>>()); } with(|s| json!((0..30).map(|i| s.s.dias.get(m).and_then(|x| x.get(&(d - 29 + i))).copied().unwrap_or_default()).collect::<Vec<_>>())) }
pub fn list(demo: bool) -> Value { if demo { let t = now(); return json!({ "lista": [{ "t": t - 300, "tipo": "equipo", "texto": "Equipo nuevo en casa: 192.168.77.104", "leido": false }, { "t": t - 7200, "tipo": "internet", "texto": "Ha vuelto internet. Ha estado caído 4 min", "leido": false }, { "t": t - 86400, "tipo": "novedad", "texto": "Hay 2 actualizaciones para el router", "leido": true }], "error": "" }); } with(|s| json!({ "lista": s.s.avisos.iter().rev().collect::<Vec<_>>(), "error": s.sent_error })) }
pub fn read() { with(|s| { for a in &mut s.s.avisos { a.leido = true; } s.dirty = true; }) }
pub fn clear() { with(|s| { s.s.avisos.clear(); s.dirty = true; }) }

/// El mismo diccionario de la web, para los avisos que salen del router
fn tr(t: &str) -> String {
    static D: &str = include_str!("../web/en.txt");
    // la plantilla más larga es la más concreta
    let mut all: Vec<(&str, &str)> = D.lines().filter_map(|l| l.split_once('\t')).collect(); if let Some(x) = all.iter().find(|x| x.0 == t) { return x.1.into(); } all.retain(|x| x.0.contains("{}")); all.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
    for (a, b) in all {
        let p: Vec<_> = a.split("{}").collect(); let Some(mut r) = t.strip_prefix(p[0]) else { continue }; let mut got = vec![]; let mut ok = true;
        for (i, x) in p[1..].iter().enumerate() { let at = if i + 2 == p.len() { r.ends_with(x).then(|| r.len() - x.len()) } else { r.find(x) }; match at { Some(n) if n > 0 => { got.push(&r[..n]); r = &r[n + x.len()..]; } _ => { ok = false; break; } } }
        if ok { let mut o = String::new(); for (i, x) in b.split("{}").enumerate() { o += x; if i + 1 < p.len() { o += got[i]; } } return o; } }
    t.into()
}
fn token(t: &str) -> bool { t.split_once(':').is_some_and(|(a, b)| !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.len() > 10 && b.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')) }
/// El token va dentro de la dirección, que curl recibe por la entrada: no se ve en la lista de procesos
fn bot(clave: &str, que: &str, v: Value) -> Result<Value, String> {
    if !token(clave) { return Err("Falta el token del bot de Telegram".into()); } let base = std::env::var("BUZZ_TELEGRAM").unwrap_or_else(|_| "https://api.telegram.org".into());
    let r = ddns::curl(&[("url", format!("{base}/bot{clave}/{que}")), ("header", "Content-Type: application/json".into()), ("data-raw", v.to_string())]).map_err(|e| if e.contains("rechazado") { "Telegram no acepta ese token o ese chat".into() } else { e })?;
    serde_json::from_str(&r).map_err(|_| "Telegram ha contestado algo que no se entiende".into())
}
/// Quién ha escrito al bot, del más reciente al más antiguo: [número, nombre]. No se da ninguno por bueno: lo elige la persona
pub fn chats(clave: &str) -> Result<Value, String> {
    let r = bot(clave, "getUpdates", json!({ "limit": 100, "allowed_updates": ["message"] }))?; let mut l: Vec<[String; 2]> = vec![];
    for c in r["result"].as_array().into_iter().flatten().rev().map(|x| &x["message"]["chat"]) { let Some(id) = c["id"].as_i64().map(|i| i.to_string()) else { continue }; if l.iter().any(|x| x[0] == id) { continue; }
        let n = ["title", "first_name", "last_name"].iter().filter_map(|k| c[*k].as_str()).collect::<Vec<_>>().join(" "); let u = c["username"].as_str().map(|u| format!(" (@{u})")).unwrap_or_default(); l.push([id, format!("{n}{u}").chars().take(80).collect()]); }
    if l.is_empty() { return Err("Nadie ha escrito al bot: ábrelo en Telegram, pulsa Iniciar y vuelve a buscar".into()); } Ok(json!(l))
}
pub fn send(v: &Vigilar, t: &str) -> Result<(), String> {
    let t = if v.ingles { tr(t) } else { t.to_string() };
    match v.envio {
        Envio::No => Ok(()),
        Envio::Telegram => bot(&v.clave, "sendMessage", json!({ "chat_id": v.destino, "text": format!("BuzzOS Router: {t}") })).map(|_| ()),
    }
}

fn reach(a: &str) -> Option<u64> { let t = Instant::now(); TcpStream::connect_timeout(&a.parse::<SocketAddr>().ok()?, Duration::from_secs(2)).ok().map(|_| t.elapsed().as_millis() as u64) }
fn online() -> bool { reach("1.1.1.1:443").or_else(|| reach("9.9.9.9:443")).is_some() }
fn long(s: u64) -> String { if s < 60 { format!("{s} s") } else if s < 3600 { format!("{} min", s / 60) } else { format!("{} h {} min", s / 3600, s % 3600 / 60) } }

pub fn start() {
    let r = std::fs::read_to_string(file()); let first = r.is_err(); let s: Saved = r.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    with(|x| { x.s = s; x.ready = !first; });
}
/// Equipos: el primer arranque los da por conocidos, hasta que se termina el asistente
fn devices(c: &Conf, seen: &[stat::Visto]) {
    let quiet = !c.listo || c.vigilar.nuevos == Nuevos::Nada; let t = now();
    let new: Vec<String> = with(|s| { let ready = s.ready; if c.listo { s.ready = true; } seen.iter().filter(|e| e.conectado).filter_map(|e| { let k = s.s.vistos.contains_key(&e.mac); if !k && s.s.vistos.len() >= 2000 { return None; } let v = s.s.vistos.entry(e.mac.clone()).or_insert([t, t]); if t > v[1] + 3600 || !k { v[1] = t; s.dirty = true; } (!k && ready && !quiet).then(|| if e.nombre.is_empty() { e.ip.clone() } else { format!("{} ({})", e.nombre, e.ip) }) }).collect() });
    for n in new { add("equipo", if c.vigilar.nuevos == Nuevos::Aprobar { format!("Un equipo nuevo pide permiso: {n}") } else { format!("Equipo nuevo en casa: {n}") }); }
}
/// «<3>AP-STA-CONNECTED aa:…» → (equipo, qué ha pasado)
fn wifi_event(l: &str) -> Option<(String, &'static str)> {
    let l = l.trim(); let l = if l.starts_with('<') { l.split_once('>')?.1 } else { l }; let mut w = l.split_whitespace(); let q = match w.next()? { "AP-STA-CONNECTED" => "entra", "AP-STA-DISCONNECTED" => "sale", "AP-STA-POSSIBLE-PSK-MISMATCH" => "clave", _ => return None }; let m = w.next()?.to_lowercase(); mac(&m).then_some((m, q))
}
/// Escucha a hostapd por su canal de control: quién entra al Wi-Fi y quién no puede. Solo en memoria
/// `second`: la segunda antena (la de 2,4 GHz de los routers de doble banda)
pub fn wifi_watch(second: bool, get: impl Fn() -> Conf) {
    use std::os::unix::net::UnixDatagram;
    let me = format!("{}/wifi{}.sock", crate::apply::RUN, if second { "2" } else { "" }); let mut buf = [0u8; 4096];
    loop {
        std::thread::sleep(Duration::from_secs(2)); let c = get(); let port = if second { c.wifi.puerto2.clone() } else { c.wifi.puerto.clone() }; if !c.wifi.activo || port.is_empty() { continue; } let _ = std::fs::remove_file(&me);
        let Ok(s) = UnixDatagram::bind(&me) else { continue }; let _ = s.set_read_timeout(Some(Duration::from_secs(20))); if s.connect(format!("/run/hostapd/{port}")).is_err() || s.send(b"ATTACH").is_err() { continue; }
        let mut quiet = 0;
        loop { match s.recv(&mut buf) {
            Ok(n) => { quiet = 0; if let Some((m, q)) = wifi_event(&String::from_utf8_lossy(&buf[..n])) { with(|s| { s.wifi.push((now(), m, q.into())); let n = s.wifi.len(); if n > 200 { s.wifi.drain(..n - 200); } }); } }
            // si hostapd se ha reiniciado, su canal es otro: hay que volver a apuntarse
            Err(_) => { quiet += 1; if quiet > 1 || s.send(b"PING").is_err() { break; } }
        } }
    }
}
/// hostapd cuenta mucho: al registro va lo importante; el detalle de cada intento, solo a la memoria
pub fn antenna_line(l: &str) {
    let has = |k: &[&str]| k.iter().any(|x| l.contains(x));
    if has(&["interface state", "AP-", "CTRL-EVENT", "not allowed", "Could not", "does not support", "not support", "Unable", "Failed to remove", "Hardware", "4WAY-HS-COMPLETED"]) || (l.contains(": STA ") && has(&["associated", "authenticated", "handshake completed", "deauth"]) && !l.contains("event")) { eprintln!("wifi: {l}"); }
    let low = l.to_lowercase(); if ["probe", "beacon", "hexdump"].iter().any(|x| low.contains(x)) { return; }
    if ["assoc", "auth", "pmk", "sae", "rsn", "status", "reject", "mismatch", " sta ", "ack", "eapol", "handshake", "timeout"].iter().any(|x| low.contains(x)) { let (h, m) = { let t = now() as _; let mut tm: libc::tm = unsafe { std::mem::zeroed() }; unsafe { libc::localtime_r(&t, &mut tm) }; (tm.tm_hour * 100 + tm.tm_min, tm.tm_sec) }; with(|s| { s.air.push_back(format!("{:02}:{:02}:{m:02} {}", h / 100, h % 100, l.chars().take(220).collect::<String>())); if s.air.len() > 500 { s.air.pop_front(); } }); }
}
/// Lo que ha pasado en el Wi-Fi y las últimas líneas del registro del router
pub fn journal(demo: bool) -> Value {
    if demo { let t = now(); return json!({ "wifi": [[t - 40, "aa:bb:cc:00:11:04", "clave"], [t - 900, "aa:bb:cc:00:11:01", "entra"]], "texto": "brouter: ejemplo", "nucleo": "usb 1-1: ejemplo", "antena": "12:00:00 ejemplo" }); }
    use std::io::{Read, Seek, SeekFrom}; let mut b = vec![]; if let Ok(mut f) = std::fs::File::open("/var/log/brouter.log") { let n = f.metadata().map_or(0, |m| m.len()); let _ = f.seek(SeekFrom::Start(n.saturating_sub(40_000))); let _ = f.take(40_000).read_to_end(&mut b); }
    let t = String::from_utf8_lossy(&b); let l: Vec<_> = t.lines().collect(); let t = l[l.len().saturating_sub(200)..].join("\n");
    let k = sh(&["dmesg"]).unwrap_or_default(); let k: Vec<_> = k.lines().filter(|l| { let l = l.to_lowercase(); ["usb", "wlan", "firmware", "brcm", "80211", "under-voltage", "undervoltage"].iter().any(|x| l.contains(x)) }).collect(); let k = k[k.len().saturating_sub(80)..].join("\n"); with(|s| json!({ "wifi": s.wifi.iter().rev().collect::<Vec<_>>(), "texto": t, "nucleo": k, "antena": s.air.iter().cloned().collect::<Vec<_>>().join("\n") }))
}
pub fn watch(get: impl Fn() -> Conf) {
    let (mut n, mut bad, mut hot, born) = (0u64, 0u32, false, Instant::now());
    loop {
        std::thread::sleep(Duration::from_secs(5)); n += 1; let c = get(); let ip = neighbours(); let cur = counters(&sh(&["nft", "-j", "list", "table", "inet", "brouter_cuenta"]).unwrap_or_default()); let day = today().0; with(|s| { s.ip.extend(ip); if s.ip.len() > 20000 { s.ip.clear(); } count(s, cur, day) });
        if n % 2 == 0 { let e = stat::estado(&c, false); devices(&c, &e.equipos); if e.temperatura > 82. && !hot { hot = true; add("calor", format!("El router está a {} °C: dale aire", e.temperatura as u32)); } else if e.temperatura < 70. { hot = false; } }
        if n % 6 == 0 && born.elapsed() > Duration::from_secs(60) {
            if online() { bad = 0; let was = with(|s| { s.net = Some(true); s.down.take() }); if let Some(t) = was { if c.vigilar.cortes { add("internet", format!("Ha vuelto internet. Ha estado caído {}", long(now().saturating_sub(t)))); } } }
            else { bad += 1; if bad == 3 { with(|s| { s.net = Some(false); s.down = Some(now().saturating_sub(65)); }); log("no hay internet"); } }
        }
        if n % 60 == 0 && c.actualizar.modo != ModoAct::No { let p = crate::actualiza::pending(); let k = p.iter().map(|x| format!("{} {}", x.0, x.2)).collect::<Vec<_>>().join(","); if with(|s| { let d = s.s.novedades != k; if d { s.s.novedades = k; s.dirty = true; } d }) && !p.is_empty() { add("novedad", if p.len() == 1 { "Hay 1 actualización para el router".into() } else { format!("Hay {} actualizaciones para el router", p.len()) }); } }
        // lo que se quiere mandar espera a que haya internet
        if n % 3 == 0 { let q = with(|s| if s.net == Some(false) { vec![] } else { std::mem::take(&mut s.queue) }); if c.vigilar.envio != Envio::No { let mut it = q.into_iter(); while let Some(t) = it.next() { if let Err(e) = send(&c.vigilar, &t) { with(|s| { if e.contains("hablar") { let mut r = vec![t]; r.extend(it.by_ref()); r.append(&mut s.queue); s.queue = r; } s.sent_error = e; }); break; } with(|s| s.sent_error.clear()); } } }
        if n % 720 == 0 { with(|s| { for v in s.s.dias.values_mut() { v.retain(|d, _| *d > day - 62); } s.s.dias.retain(|_, v| !v.is_empty()); let t = now(); s.s.vistos.retain(|m, v| v[1] + 180 * 86400 > t || c.vigilar.aprobados.contains(m)); }); }
        // la tarjeta se gasta escribiendo: como mucho cada cuarto de hora, salvo si hay un aviso nuevo
        if n % 180 == 0 || with(|s| s.dirty && s.s.avisos.last().is_some_and(|a| a.t + 6 > now())) { save(); }
    }
}

/// Pasos del diagnóstico: (qué se mira, «bien» «ojo» o «mal», qué pasa). Se para donde no tiene sentido seguir
pub fn diagnose(c: &Conf, demo: bool) -> Value {
    let mut v: Vec<(&str, &str, String)> = vec![]; let end = |v: Vec<(&str, &str, String)>| json!(v);
    if demo { return json!([["Cable", "bien", "Hay señal en eth0"], ["Dirección", "bien", "203.0.113.24"], ["Router de la operadora", "bien", "203.0.113.1 contesta"], ["Internet", "ojo", "Va, pero se pierden 2 de cada 10 intentos"], ["DNS", "bien", "Los nombres se resuelven en 24 ms"], ["Webs", "bien", "Se abren bien"], ["IPv6", "bien", "Funciona"]]); }
    let link = c.wan_link(); let e = stat::estado(c, false); let rd = |p: &str| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    if !crate::apply::has(&link) { v.push(("Cable", "mal", format!("No encuentro el puerto {link}: mira cuál está puesto en Internet"))); return end(v); }
    if rd(&format!("/sys/class/net/{link}/carrier")) != "1" { v.push(("Cable", "mal", "No hay señal: el cable está suelto o el aparato del otro lado está apagado".into())); return end(v); } v.push(("Cable", "bien", format!("Hay señal en {link}")));
    let ip = e.wan.ip.split('/').next().unwrap_or("").to_string();
    if ip.is_empty() { v.push(("Dirección", "mal", match c.wan.modo { WanMode::Pppoe => "La operadora no acepta la conexión: revisa el usuario y la contraseña", _ => "El router de la operadora no da dirección: reinícialo, o mira si tu operadora necesita PPPoE o una VLAN" }.into())); return end(v); }
    let private = ip.parse::<Ipv4Addr>().is_ok_and(|i| !ddns::public(i)); v.push(("Dirección", if private { "ojo" } else { "bien" }, if private { format!("{ip}. Hay otro router delante: internet va bien, pero para abrir puertos o entrar por la VPN hay que abrirlos también en él") } else { ip.clone() }));
    let gw = sh(&["ip", "-4", "route", "show", "default"]).unwrap_or_default().split_whitespace().skip_while(|w| *w != "via").nth(1).map(String::from);
    if let Some(g) = &gw { let p = Command::new("ping").args(["-c", "2", "-W", "2", g]).output().is_ok_and(|o| o.status.success()); let near = p || sh(&["ip", "neigh", "show", g]).is_ok_and(|n| n.contains("lladdr") && !n.contains("FAILED")); v.push(("Router de la operadora", if near { "bien" } else { "mal" }, if p { format!("{g} contesta") } else if near { format!("{g} está ahí, aunque no contesta al ping") } else { format!("{g} no contesta: reinícialo y revisa el cable") })); if !near { return end(v); } }
    else if c.wan.modo != WanMode::Pppoe { v.push(("Router de la operadora", "mal", "No hay salida puesta: revisa la puerta de enlace en Internet".into())); return end(v); }
    let t: Vec<_> = std::thread::scope(|s| (0..10).map(|i| s.spawn(move || { std::thread::sleep(Duration::from_millis(i * 120)); reach(if i % 2 == 0 { "1.1.1.1:443" } else { "9.9.9.9:443" }) })).collect::<Vec<_>>().into_iter().map(|h| h.join().ok().flatten()).collect());
    let ok: Vec<u64> = t.iter().flatten().copied().collect(); let lost = 10 - ok.len(); let ms = ok.iter().sum::<u64>() / ok.len().max(1) as u64;
    if ok.is_empty() { v.push(("Internet", "mal", "No se llega a ningún sitio: la avería está en la operadora o en su router. Reinícialo y, si sigue igual, llámales".into())); return end(v); }
    v.push(("Internet", if lost > 0 || ms > 250 { "ojo" } else { "bien" }, if lost > 0 { format!("Va, pero se pierden {lost} de cada 10 intentos") } else if ms > 250 { format!("Va, pero muy lento: tarda {ms} ms") } else { format!("Funciona, tarda {ms} ms") }));
    let s = Instant::now(); let dns = resuelve("www.wikipedia.org", 8);
    if !dns { let old = now() < 1_797_811_200; v.push(("DNS", "mal", if old { "La hora del router está mal y así los nombres no se pueden comprobar: espera unos minutos a que se ponga en hora" } else { "Los nombres no se resuelven: reinicia el router. Si sigue, la operadora puede estar cortando el DNS" }.into())); return end(v); } v.push(("DNS", "bien", format!("Los nombres se resuelven en {} ms", s.elapsed().as_millis())));
    let web = ["https://www.wikipedia.org/", "https://www.debian.org/"].iter().any(|u| sh(&["curl", "-sS", "-o", "/dev/null", "-m", "8", u]).is_ok()); v.push(("Webs", if web { "bien" } else { "mal" }, if web { "Se abren bien" } else { "Hay conexión, pero las webs no se abren: puede haber una página de la operadora pidiendo algo, o un MTU demasiado grande" }.into()));
    if c.ipv6.modo != Modo6::No { let six = reach("[2606:4700:4700::1111]:443").is_some(); v.push(("IPv6", "bien", if six { "Funciona" } else { "Tu operadora no lo da, o no está puesto. No hace falta para navegar" }.into())); }
    end(v)
}
#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample() -> Conf { let mut c = Conf::default(); c.wifi.clave = "una clave larga".into(); c.vigilar.nuevos = Nuevos::Aprobar; c.vigilar.aprobados = vec!["aa:bb:cc:00:11:22".into()]; c }
    #[test]
    fn cuentas() {
        let j = |a: u64, b: u64| format!(r#"{{"nftables":[{{"metainfo":{{}}}},{{"set":{{"name":"sube","elem":[{{"elem":{{"val":"aa:bb:cc:00:11:22","counter":{{"packets":1,"bytes":{a}}}}}}}]}}}},{{"set":{{"name":"baja4","elem":[{{"elem":{{"val":"192.168.77.9","counter":{{"packets":1,"bytes":{b}}}}}}}]}}}}]}}"#);
        let mut s = State::default(); count(&mut s, counters(&j(100, 1000)), 5); assert_eq!(s.s.dias["aa:bb:cc:00:11:22"][&5], [0, 100]);
        s.ip.insert("192.168.77.9".into(), "aa:bb:cc:00:11:22".into()); count(&mut s, counters(&j(150, 1500)), 5); assert_eq!(s.s.dias["aa:bb:cc:00:11:22"][&5], [1500, 150]);
        count(&mut s, counters(&j(10, 20)), 6); assert_eq!(s.s.dias["aa:bb:cc:00:11:22"][&6], [20, 10]);
    }
    #[test]
    fn avisos_del_wifi() {
        assert_eq!(wifi_event("<3>AP-STA-CONNECTED AA:bb:cc:00:11:22 auth_alg=open"), Some(("aa:bb:cc:00:11:22".into(), "entra"))); assert_eq!(wifi_event("<3>AP-STA-POSSIBLE-PSK-MISMATCH aa:bb:cc:00:11:22").unwrap().1, "clave");
        for x in ["OK\n", "PONG\n", "<3>AP-STA-CONNECTED <b>", "<3>CTRL-EVENT-TERMINATING ", "<", ""] { assert!(wifi_event(x).is_none()); }
    }
    #[test]
    fn idioma_y_datos() {
        assert_eq!(tr("Ha vuelto internet. Ha estado caído 4 min"), "The internet is back. It was down for 4 min"); assert_eq!(tr("zzz"), "zzz"); assert_eq!(tr("Equipo nuevo en casa: tele (192.168.77.5)"), "New device at home: tele (192.168.77.5)"); assert_eq!(long(3700), "1 h 1 min");
        let c = sample(); check(&c).unwrap(); let bad = |f: &dyn Fn(&mut Vigilar)| { let mut c = sample(); f(&mut c.vigilar); assert!(check(&c).is_err()); };
        bad(&|v| v.aprobados = vec!["x; drop".into()]); bad(&|v| { v.envio = Envio::Telegram; v.clave = "1:a/../b".into(); v.destino = "1".into() });
        let mut c = sample(); c.vigilar.envio = Envio::Telegram; c.vigilar.clave = "123:abcdefghijklmno".into(); c.vigilar.destino = "-100".into(); check(&c).unwrap();
    }
}

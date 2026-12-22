//! Bloqueador de anuncios y rastreadores para toda la casa, al estilo de Pi-hole pero dentro del DNS del router.
//! Las listas públicas se convierten en una zona de respuestas (RPZ) de unbound, que se cambia sin reiniciarlo. También corta los
//! rastreadores que se esconden detrás de otro nombre (CNAME). El historial vive solo en memoria: no se escribe en la tarjeta.
use crate::{apply::{log, sh, RUN, VAR}, conf::*};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap, HashSet, VecDeque}, fmt::Write, path::Path, sync::Mutex, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

/// Las listas, en una zona grande que solo se recarga cuando cambian (recargarla deja el DNS parado un momento); lo puesto a mano,
/// en otra pequeña que va antes y entra al instante
const ZONA: &str = "anuncios";
const MIOS: &str = "mios";
fn dir() -> String { format!("{VAR}/dns") }
fn zf(n: &str) -> String { format!("{}/{n}.rpz", dir()) }
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// Nombre de dominio bien escrito, en minúsculas y sin punto final
pub fn domain(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches('.').to_lowercase(); let s = s.strip_prefix("*.").unwrap_or(&s);
    (s.len() <= 240 && s.contains('.') && s.parse::<std::net::IpAddr>().is_err() && s.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))).then(|| s.to_string())
}
/// En routers con muy poca memoria (Redmi AC2100, 128 MiB) no hay bloqueo de anuncios: unbound va sin listas
pub fn sin_anuncios() -> bool { Path::new("/etc/buzzos-mt7621").exists() }
pub fn check(c: &Conf) -> Result<(), String> {
    if sin_anuncios() && (c.anuncios.activo || c.anuncios.forzar) { return Err("Este router no tiene memoria suficiente para bloquear anuncios".into()); }
    let a = &c.anuncios; let no = |b: bool, m: String| if b { Ok(()) } else { Err(m) };
    no(a.listas.len() <= 40 && a.permitir.len() <= 5000 && a.bloquear.len() <= 5000 && a.libres.len() <= 200, "Hay demasiadas entradas".into())?;
    for l in &a.listas { no((l.url.starts_with("https://") || l.url.starts_with("http://")) && l.url.len() <= 500 && l.url.bytes().all(|b| b.is_ascii_graphic()) && l.nombre.len() <= 80 && !l.nombre.chars().any(char::is_control), format!("La dirección de la lista «{}» no es válida", l.nombre))?; }
    for d in a.permitir.iter().chain(&a.bloquear) { no(domain(d).as_deref() == Some(d), format!("«{d}» no es un dominio: por ejemplo ejemplo.com"))?; }
    for m in &a.libres { no(c.equipos.iter().any(|e| e.mac == *m && !e.ip.is_empty()), "Para no bloquear anuncios en un equipo, guárdale antes siempre la misma IP".into())?; }
    Ok(())
}
fn free(c: &Conf) -> impl Iterator<Item = &Equipo> { c.equipos.iter().filter(|e| c.anuncios.libres.contains(&e.mac) && !e.ip.is_empty()) }

/// (dentro de «server:», después). Zonas por orden, gana la primera: lo de cada perfil, sus categorías, lo mío y las listas
pub fn unbound(c: &Conf) -> [String; 2] {
    let (ads, perf) = (c.anuncios.activo, crate::parental::active(c)); if !ads && perf.is_empty() { return Default::default(); }
    let names: Vec<String> = perf.iter().map(|(i, _)| format!("p{i}")).collect();
    let mut s = format!("    module-config: \"respip validator iterator\"\n    log-replies: yes\n    log-tag-queryreply: yes\n    define-tag: \"casa libre{}\"\n", names.iter().map(|n| format!(" {n}")).collect::<String>());
    // la etiqueta va en las mismas redes que «access-control»: unbound solo mira la entrada más concreta
    if ads { for n in [c.lan_net().as_str(), "fe80::/10", &c.vpn.wg.red, &c.vpn.ovpn.red] { let _ = writeln!(s, "    access-control-tag: {n} \"casa\""); } }
    let mut t: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if ads { for e in free(c) { t.entry(e.ip.clone()).or_default().push("libre".into()); } }
    for (ip, v) in crate::parental::tags(c) { let x = t.entry(ip).or_insert_with(|| if ads { vec!["casa".into()] } else { vec![] }); x.extend(v); }
    for (ip, v) in &t { let _ = writeln!(s, "    access-control-tag: {ip}/32 \"{}\"", v.join(" ")); }
    // al ver que este nombre no existe, los navegadores dejan de saltarse el DNS de casa
    if ads && c.anuncios.forzar { s += "    local-zone: \"use-application-dns.net.\" always_nxdomain\n"; }
    let z = |n: &str, tags: &str| format!("rpz:\n    name: \"{n}\"\n    zonefile: \"{}\"\n    rpz-log: yes\n    rpz-log-name: \"{n}\"\n    tags: \"{tags}\"\n", zf(n));
    let mut r = String::new(); for (i, _) in &perf { r += &z(&format!("perfil{i}"), &format!("p{i}")); } for (n, _, tags) in crate::parental::cats(c) { r += &z(n, &tags); }
    if ads { r += &z(MIOS, "casa"); r += &z(ZONA, "casa"); }
    [s, r]
}
/// (reenvío, NAT de entrada). Con «forzar», las preguntas a otros DNS acaban en el del router
pub fn nft(c: &Conf) -> [String; 3] {
    let a = &c.anuncios; if !a.activo { return Default::default(); } let macs: Vec<_> = free(c).map(|e| e.mac.as_str()).collect(); let (mut e, mut f, mut p) = (String::new(), String::new(), String::new());
    // a los equipos libres se les reconoce por su IPv4: que no pregunten por IPv6
    let m = format!("{{ {} }}", macs.join(", ")); if !macs.is_empty() { let _ = writeln!(e, "    iifname \"br0\" ether saddr {m} meta nfproto ipv6 meta l4proto {{ tcp, udp }} th dport 53 reject"); }
    if a.forzar { let no = if macs.is_empty() { String::new() } else { format!("ether saddr != {m} ") };
        let _ = writeln!(f, "    iifname \"br0\" oifname \"{}\" {no}meta l4proto {{ tcp, udp }} th dport 853 reject", c.wan_if());
        let _ = writeln!(p, "    iifname \"br0\" {no}fib daddr type != local meta l4proto {{ tcp, udp }} th dport 53 redirect to :53"); }
    [e, f, p]
}

/// Entiende listas «hosts», de dominios sueltos y de bloqueadores del navegador (||dominio^); lo demás se pasa por alto
fn parse(t: &str, block: &mut HashSet<String>, allow: &mut HashSet<String>) {
    for l in t.lines() {
        let l = l.trim(); if l.is_empty() || l.starts_with(['#', '!', '[']) { continue; }
        if let Some(d) = l.strip_prefix("@@||") { if let Some(d) = d.strip_suffix('^').and_then(domain) { allow.insert(d); } continue; }
        if let Some(d) = l.strip_prefix("||") { if let Some(d) = d.strip_suffix('^').and_then(domain) { block.insert(d); } continue; }
        // «ejemplo.com##.anuncio» es para el navegador: solo es comentario lo que va tras un espacio
        let mut w = l.split_whitespace().take_while(|w| !w.starts_with('#')); let (Some(a), b) = (w.next(), w.next()) else { continue };
        match b { Some(b) if a == "0.0.0.0" || a == "127.0.0.1" || a == "::" || a == "::1" => { if let Some(d) = domain(b).filter(|d| d != "localhost.localdomain") { block.insert(d); } } None => { if let Some(d) = domain(a) { block.insert(d); } } _ => {} }
    }
}
fn parents(d: &str) -> impl Iterator<Item = &str> { let mut s = Some(d); std::iter::from_fn(move || { s = s?.split_once('.').map(|x| x.1); s }) }
fn texts(t: &[String]) -> (HashSet<String>, HashSet<String>) { let (mut b, mut ok) = (HashSet::new(), HashSet::new()); for t in t { parse(t, &mut b, &mut ok); } (b, ok) }
/// cuántos dominios de las listas caben: sin tope salvo en equipos pequeños (el Redmi AC2100 tiene 128 MiB)
pub fn tope(ram: u64) -> usize { if ram > 0 && ram < 384 { 20_000 } else { usize::MAX } }
/// el tope de ahora (0 = aún sin calcular); baja a la mitad cada vez que el sistema mata a unbound por falta de memoria
static TOPE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static REHACER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn tope_ahora() -> usize { use std::sync::atomic::Ordering::Relaxed; let t = TOPE.load(Relaxed); if t > 0 { t } else { let t = tope(crate::gen::ram_mib()); TOPE.store(t, Relaxed); t } }
/// unbound ha muerto por falta de memoria: listas más cortas (nunca menos de 2000 dominios) y rehacerlas sin volver a bajarlas
pub fn menos(n: usize) -> usize {
    use std::sync::atomic::Ordering::Relaxed; let t = tope_ahora(); let nuevo = if t == usize::MAX { n / 2 } else { t / 2 }.max(2000);
    if nuevo < t { TOPE.store(nuevo, Relaxed); REHACER.store(true, Relaxed); log(format!("unbound se ha quedado sin memoria: las listas se quedan en {nuevo} dominios")); } nuevo
}
/// Zona de las listas y cuántos dominios corta. Un subdominio sobra si ya cae con el de arriba; lo que las propias listas permiten, fuera
pub fn big(name: &str, b: &HashSet<String>, ok: &HashSet<String>, rec: &str) -> (String, usize) {
    let v0: Vec<&String> = b.iter().filter(|d| !ok.contains(*d)).collect(); let all: HashSet<&String> = v0.iter().copied().collect();
    let mut v: Vec<&String> = v0.into_iter().filter(|d| !parents(d).any(|p| all.contains(&p.to_string()))).collect();
    let cap = tope_ahora();
    if v.len() > cap {
        // poca RAM: unbound gasta unos 450 bytes por dominio. Se quedan los de arriba, que cortan también sus subdominios
        eprintln!("brouter: {name}: {} dominios; con esta RAM se cargan {cap}", v.len());
        v.sort_unstable_by(|a, b| a.matches('.').count().cmp(&b.matches('.').count()).then(a.len().cmp(&b.len())).then(a.cmp(b))); v.truncate(cap);
    }
    v.sort_unstable();
    let mut z = String::with_capacity(v.len() * 70 + 500); z += &crate::parental::head(name); for d in &v { crate::parental::put(&mut z, d, rec); } (z, v.len())
}
/// Lo puesto a mano y lo que permiten las listas («@@||»): va antes que las listas, y lo permitido gana
pub fn mine(a: &Anuncios, ok: &[String], rec: &str) -> String {
    let mut z = crate::parental::head(MIOS); let mut ok: Vec<&String> = ok.iter().filter(|d| !a.bloquear.contains(*d)).collect(); ok.sort_unstable();
    for d in a.permitir.iter().chain(ok.into_iter().filter(|d| !a.permitir.contains(*d))) { crate::parental::put(&mut z, d, "CNAME rpz-passthru."); }
    for d in a.bloquear.iter().filter(|d| !a.permitir.contains(*d)) { crate::parental::put(&mut z, d, rec); } z
}
/// Zona completa de las listas y lo mío, junto (para las pruebas)
#[cfg(test)]
pub fn compile(a: &Anuncios, lists: &[String]) -> (String, usize) { let (b, ok) = texts(lists); let (z, n) = big(ZONA, &b, &ok, "CNAME ."); let ok: Vec<String> = ok.into_iter().collect(); (mine(a, &ok, "CNAME .") + &z, n + a.bloquear.len()) }

#[derive(Default)]
struct Hour { hour: u64, all: u32, cut: u32, dom: HashMap<String, (u32, u32)>, who: HashMap<String, (u32, u32)> }
struct Ask { t: u64, who: String, name: String, kind: String, cut: bool, cache: bool, zona: String }
#[derive(Default)]
struct State { hours: VecDeque<Hour>, last: VecDeque<Ask>, cut: VecDeque<(String, String, String)>, count: usize, ok: Vec<String>, date: u64, errors: BTreeMap<String, String>, sizes: BTreeMap<String, usize>, pause: Option<Instant>, busy: bool, again: bool, keep: bool }
static S: Mutex<Option<State>> = Mutex::new(None);
fn with<R>(f: impl FnOnce(&mut State) -> R) -> R { f(S.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(State::default)) }

/// Una línea del registro de unbound; falso si no es de preguntas
pub fn line(l: &str) -> bool {
    if let Some((_, r)) = l.split_once("rpz: applied ") {
        if r.contains("rpz-passthru") || r.contains("rpz-disabled") { return true; } let zona = r.split_whitespace().next().unwrap_or("").trim_matches(['[', ']']).to_string(); let w: Vec<_> = r.split_whitespace().collect(); let Some(i) = w.iter().position(|x| x.contains('@')) else { return true }; let (Some(who), Some(n)) = (w[i].split('@').next(), w.get(i + 1)) else { return true }; let n = n.trim_end_matches('.').to_lowercase(); if crate::parental::safe(&n) { return true; }
        with(|s| { s.cut.push_back((who.into(), n, zona)); if s.cut.len() > 200 { s.cut.pop_front(); } }); return true;
    }
    let Some((_, r)) = l.split_once("reply: ") else { return false }; let w: Vec<_> = r.split_whitespace().collect(); if w.len() < 7 { return true; } let (who, name) = (w[0], w[1].trim_end_matches('.').to_lowercase()); if who == "127.0.0.1" || who == "::1" { return true; }
    with(|s| {
        let zona = s.cut.iter().position(|c| c.0 == who && c.1 == name).and_then(|i| s.cut.remove(i)).map(|c| c.2); let (cut, t) = (zona.is_some(), now());
        if s.hours.back().is_none_or(|h| h.hour != t / 3600) { s.hours.push_back(Hour { hour: t / 3600, ..Default::default() }); while s.hours.len() > 24 { s.hours.pop_front(); } }
        let keep = s.keep; let h = s.hours.back_mut().unwrap(); h.all += 1; h.cut += cut as u32; if !keep { return; }
        for (m, k, max) in [(&mut h.dom, name.as_str(), 8000), (&mut h.who, who, 500)] { if let Some(x) = m.get_mut(k) { x.0 += 1; x.1 += cut as u32; } else if m.len() < max { m.insert(k.into(), (1, cut as u32)); } }
        s.last.push_back(Ask { t, who: who.into(), name, kind: w[2].into(), cut, cache: w[6] == "1", zona: zona.unwrap_or_default() }); if s.last.len() > 3000 { s.last.pop_front(); }
    }); true
}
/// Dirección → equipo: por IPv6 cada equipo pregunta con varias
fn names(c: &Conf) -> HashMap<String, String> {
    let mut m = HashMap::new(); let by = |mac: &str| c.equipos.iter().find(|e| e.mac == mac);
    let leases: HashMap<String, String> = std::fs::read_to_string(format!("{VAR}/prestadas")).unwrap_or_default().lines().filter_map(|l| { let w: Vec<_> = l.split_whitespace().collect(); Some((w.get(1)?.to_string(), w.get(3).filter(|n| **n != "*")?.to_string())) }).collect();
    for l in sh(&["ip", "neigh", "show", "dev", "br0"]).unwrap_or_default().lines() { let w: Vec<_> = l.split_whitespace().collect(); if let (Some(ip), Some(i)) = (w.first(), w.iter().position(|x| *x == "lladdr")) { if let Some(mac) = w.get(i + 1) { if let Some(n) = by(mac).map(|e| e.nombre.clone()).filter(|n| !n.is_empty()).or_else(|| leases.get(*mac).cloned()) { m.insert(ip.to_string(), n); } } } }
    for e in &c.equipos { if !e.ip.is_empty() && !e.nombre.is_empty() { m.insert(e.ip.clone(), e.nombre.clone()); } } m
}
pub fn status(c: &Conf) -> Value {
    let names = names(c); let who = |ip: &str| names.get(ip).cloned().unwrap_or_else(|| ip.into());
    with(|s| {
        let h = now() / 3600; while s.hours.front().is_some_and(|x| x.hour + 24 <= h) { s.hours.pop_front(); }
        let hours: Vec<_> = (0..24).map(|i| { let k = (h + 1 + i).saturating_sub(24); s.hours.iter().find(|x| x.hour == k).map_or([0, 0], |x| [x.all, x.cut]) }).collect();
        let (mut d, mut w): (HashMap<&str, (u32, u32)>, HashMap<String, (u32, u32)>) = Default::default();
        for x in &s.hours { for (k, v) in &x.dom { let e = d.entry(k).or_default(); e.0 += v.0; e.1 += v.1; } for (k, v) in &x.who { let e = w.entry(who(k)).or_default(); e.0 += v.0; e.1 += v.1; } }
        let top = |cut: bool| { let mut v: Vec<_> = d.iter().map(|(k, v)| (*k, if cut { v.1 } else { v.0 - v.1 })).filter(|x| x.1 > 0).collect(); v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0))); v.truncate(10); v };
        let mut quien: Vec<_> = w.into_iter().map(|(k, v)| (k, v.0, v.1)).collect(); quien.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0))); quien.truncate(10);
        let ultimas: Vec<_> = s.last.iter().rev().take(500).map(|q| json!([q.t, who(&q.who), q.name, q.kind, q.cut, q.cache, q.zona])).collect();
        json!({ "horas": hours, "dominios": s.count, "fecha": s.date, "bloqueados": top(true), "pedidos": top(false), "quien": quien, "ultimas": ultimas, "errores": s.errors, "tamanos": s.sizes, "ocupado": s.busy, "pausa": s.pause.map(|p| p.saturating_duration_since(Instant::now()).as_secs()) })
    })
}
fn control(a: &[&str]) -> Result<(), String> { let f = format!("{RUN}/unbound.conf"); sh(&[&["unbound-control", "-c", &f][..], a].concat()).map(|_| ()) }
pub fn pause(min: u64) -> Result<(), String> {
    if min == 0 { with(|s| s.pause = None); control(&["rpz_enable", ZONA])?; return control(&["rpz_enable", MIOS]); }
    control(&["rpz_disable", ZONA])?; control(&["rpz_disable", MIOS])?; with(|s| s.pause = Some(Instant::now() + Duration::from_secs(min.min(1440) * 60))); Ok(())
}
pub fn again() { with(|s| s.again = true) }
/// cuántos dominios hay ahora en las listas
pub fn cargados() -> usize { with(|s| s.count) }
pub fn clear() { with(|s| { s.hours.clear(); s.last.clear(); }) }

/// unbound no arranca bien sin sus zonas: antes de la primera descarga ya vale lo puesto a mano
pub fn prepare(c: &Conf) -> Result<(), String> {
    with(|s| { s.keep = c.anuncios.registro; if !s.keep { s.last.clear(); for h in &mut s.hours { h.dom.clear(); h.who.clear(); } } });
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    for (n, z) in small(c) { if std::fs::read_to_string(zf(&n)).ok().as_deref() != Some(z.as_str()) { crate::write(Path::new(&zf(&n)), &z, 0o644)?; } }
    for n in crate::parental::cats(c).iter().map(|x| x.0).chain(c.anuncios.activo.then_some(ZONA)) { if !Path::new(&zf(n)).exists() { crate::write(Path::new(&zf(n)), &crate::parental::head(n), 0o644)?; } }
    Ok(())
}
/// Las zonas pequeñas: lo mío y la de cada perfil
fn small(c: &Conf) -> Vec<(String, String)> {
    let mut v: Vec<_> = crate::parental::active(c).into_iter().map(|(i, _)| (format!("perfil{i}"), crate::parental::zone(c, i))).collect();
    if c.anuncios.activo { v.push((MIOS.into(), mine(&c.anuncios, &with(|s| s.ok.clone()), &crate::parental::rec(c, crate::parental::IP_ANUNCIOS)))); } v
}
fn file(url: &str) -> String { let h = url.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)); format!("{}/lista-{h:016x}", dir()) }
/// Baja la lista si falta o tiene más de un día. Una descarga mala no sustituye a la buena
fn fetch(l: &Lista, force: bool) -> Result<(), String> {
    let f = file(&l.url); let old = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()); if !force && old.is_some_and(|o| o <= Duration::from_secs(86400)) { return Ok(()); } let t = format!("{f}.t");
    let r = sh(&["curl", "-fsSL", "--proto", "=http,https", "--proto-redir", "=http,https", "--connect-timeout", "10", "-m", "120", "--max-filesize", "60000000", "-o", &t, "--", &l.url]).and_then(|_| { let x = String::from_utf8_lossy(&std::fs::read(&t).map_err(|e| e.to_string())?).into_owned(); let (mut b, mut k) = Default::default(); parse(&x, &mut b, &mut k); if b.is_empty() { Err("La lista no trae ningún dominio".into()) } else { std::fs::rename(&t, &f).map_err(|e| e.to_string()) } });
    if r.is_err() { let _ = std::fs::remove_file(&t); } r
}
/// Escribe una zona si ha cambiado y se la pide a unbound. Falso si algo ha fallado
fn put_zone(n: &str, z: &str) -> bool {
    if std::fs::read(zf(n)).is_ok_and(|o| o == z.as_bytes()) { return true; }
    if let Err(e) = crate::write(Path::new(&zf(n)), z, 0o644) { log(e); return false; }
    // si unbound aún no la conoce (se acaba de añadir), la leerá al arrancar
    let _ = control(&["auth_zone_reload", n]); true
}
/// Rehace las zonas de listas con lo que haya, bajando antes lo que falte. Devuelve si todo ha ido bien
fn update(c: &Conf, force: bool) -> bool {
    let _ = std::fs::create_dir_all(dir()); let (mut errors, mut sizes) = (BTreeMap::new(), BTreeMap::new());
    let mut want: Vec<(String, Lista, bool)> = vec![]; // (zona, lista, es de anuncios)
    if c.anuncios.activo { for l in c.anuncios.listas.iter().filter(|l| l.activo) { want.push((ZONA.into(), l.clone(), true)); } }
    for (n, u, _) in crate::parental::cats(c) { want.push((n.into(), Lista { activo: true, nombre: n.into(), url: u.into() }, false)); }
    // todas a la vez: un servidor que no contesta no retrasa a las demás
    let got: Vec<_> = std::thread::scope(|k| { let v: Vec<_> = want.iter().map(|(_, l, _)| k.spawn(move || fetch(l, force))).collect(); v.into_iter().map(|t| t.join().unwrap_or(Err("".into()))).collect() });
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ((n, l, ad), r) in want.iter().zip(got) {
        if let Err(e) = r { log(format!("lista {}: {e}", l.nombre)); if *ad { errors.insert(l.url.clone(), if e.starts_with("La lista") { e } else { "No se ha podido descargar".into() }); } }
        if let Ok(b) = std::fs::read(file(&l.url)) { let t = String::from_utf8_lossy(&b).into_owned(); if *ad { let (mut x, mut k) = Default::default(); parse(&t, &mut x, &mut k); sizes.insert(l.url.clone(), x.len()); } by.entry(n.clone()).or_default().push(t); }
    }
    let mut ok = errors.is_empty(); let mut count = 0;
    for (n, t) in &by {
        let (b, allow) = texts(t); let (rec, n2) = if n == ZONA { (crate::parental::rec(c, crate::parental::IP_ANUNCIOS), ZONA) } else { (crate::parental::rec(c, crate::parental::IP_CONTROL), n.as_str()) };
        let (z, k) = big(n2, &b, &allow, &rec); ok &= put_zone(n2, &z);
        if n == ZONA { count = k; let mut a: Vec<String> = allow.into_iter().collect(); a.sort_unstable(); with(|s| s.ok = a); }
    }
    with(|s| { s.count = count + c.anuncios.bloquear.len(); s.date = now(); s.errors = errors; s.sizes = sizes; }); ok
}
/// Las zonas pequeñas al momento; las de listas al cambiar estas, y para ponerlas al día, de madrugada (recargarlas para el DNS un momento)
pub fn watch(conf: impl Fn() -> Conf) {
    let (mut done, mut retry, mut next, mut look) = (None::<(Vec<String>, bool)>, false, Instant::now(), Instant::now());
    loop {
        std::thread::sleep(Duration::from_secs(1)); if with(|s| s.pause.is_some_and(|p| p <= Instant::now())) { let _ = pause(0); }
        let c = conf(); if !c.anuncios.activo && crate::parental::active(&c).is_empty() { done = None; continue; }
        for (n, z) in small(&c) { put_zone(&n, &z); }
        let force = with(|s| std::mem::take(&mut s.again)); let rehacer = REHACER.swap(false, std::sync::atomic::Ordering::Relaxed);
        let key = (c.anuncios.listas.iter().filter(|l| l.activo && c.anuncios.activo).map(|l| l.url.clone()).chain(crate::parental::cats(&c).into_iter().map(|x| x.1.to_string())).collect::<Vec<_>>(), c.anuncios.pagina);
        // cada día, entre las 3 y las 6 de la mañana (se mira la hora cada 5 minutos)
        let mut night = false; if Instant::now() >= look { look = Instant::now() + Duration::from_secs(300); night = sh(&["date", "+%H"]).ok().and_then(|h| h.trim().parse::<u32>().ok()).is_some_and(|h| (3..6).contains(&h)); if night { look = Instant::now() + Duration::from_secs(20 * 3600); } }
        if !(force || rehacer || night || done.as_ref() != Some(&key) || retry && Instant::now() >= next) { continue; }
        // recién encendido todavía no hay por dónde bajar nada
        if done.is_none() && ["-4", "-6"].iter().all(|f| sh(&["ip", f, "route", "show", "default"]).unwrap_or_default().trim().is_empty()) { continue; }
        with(|s| s.busy = true); let ok = update(&c, force || night); with(|s| s.busy = false);
        retry = !ok; next = Instant::now() + Duration::from_secs(60); done = Some(key);
    }
}
pub fn demo() -> Value {
    let t = now(); let hours: Vec<_> = (0..24u32).map(|i| { let n = 60 + (i * 37 % 23) * 14 + if i > 9 { 180 } else { 0 }; [n, n * (14 + i % 9) / 100] }).collect(); let q = |s: u64, w: &str, n: &str, c: bool, k: bool, z: &str| json!([t - s, w, n, "A", c, k, z]);
    json!({ "horas": hours, "dominios": 246318, "fecha": t - 7200, "bloqueados": [["app-measurement.com", 212], ["doubleclick.net", 187], ["ads.samsung.com", 96], ["graph.facebook.com", 71], ["smetrics.example.com", 40]], "pedidos": [["www.wikipedia.org", 310], ["buzzster.xyz", 204], ["time.cloudflare.com", 120], ["i.ytimg.com", 98]], "quien": [["tele", 2210, 731], ["movil-de-ana", 1840, 322], ["portatil", 1522, 160]],
        "ultimas": [q(2, "tele", "ads.samsung.com", true, false, "anuncios"), q(5, "portatil", "www.wikipedia.org", false, true, ""), q(7, "tablet-de-leo", "www.tiktok.com", true, false, "perfil0"), q(9, "movil-de-ana", "app-measurement.com", true, false, "anuncios"), q(14, "portatil", "buzzster.xyz", false, false, "")], "errores": {}, "tamanos": {}, "ocupado": false, "pausa": null })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample() -> Conf { let mut c = Conf::default(); c.wifi.clave = "una clave larga".into(); c.equipos = vec![Equipo { mac: "aa:bb:cc:00:11:22".into(), ip: "192.168.77.10".into(), ..Default::default() }]; c.anuncios.libres = vec!["aa:bb:cc:00:11:22".into()]; c }
    #[test]
    fn tope_ram() { assert_eq!(tope(123), 20_000); assert_eq!(tope(0), usize::MAX); assert_eq!(tope(4096), usize::MAX); }
    #[test]
    fn listas() {
        let a = Anuncios { permitir: vec!["bien.com".into(), "www.malo.com".into()], bloquear: vec!["mio.com".into()], ..Default::default() };
        let (z, n) = compile(&a, &["# x\n0.0.0.0 ads.com\n0.0.0.0 a.ads.com # nota\n127.0.0.1 localhost\n0.0.0.0 0.0.0.0\n".into(), "malo.com\nx.bien.com\nmal o.com\n;rm -rf\n".into(), "||red.net^\n@@||ok.org^\n||ok.org^\n||x.com^$third-party\nejemplo.com##.anuncio\n".into()]);
        for w in ["\nads.com CNAME .\n", "\nmalo.com CNAME .\n", "\nred.net CNAME .\n", "\nmio.com CNAME .\n", "\nwww.malo.com CNAME rpz-passthru.\n", "\n*.bien.com CNAME rpz-passthru.\n", "\nok.org CNAME rpz-passthru.\n"] { assert!(z.contains(w), "{w}: {z}"); }
        for w in ["a.ads.com", "localhost CNAME", "x.com", "rm", "ejemplo", "0.0.0.0", "ok.org CNAME .", "mio.com CNAME rpz"] { assert!(!z.contains(&format!("\n{w}")), "{w}"); } assert_eq!(n, 5);
        // lo permitido va antes que las listas: unbound se queda con la primera zona que acierta
        assert!(z.find("*.bien.com CNAME rpz-passthru.").unwrap() < z.find("x.bien.com CNAME .").unwrap());
    }
    #[test]
    fn comprobar() {
        check(&sample()).unwrap(); let bad = |f: &dyn Fn(&mut Conf)| { let mut c = sample(); f(&mut c); assert!(check(&c).is_err()); };
        bad(&|c| c.equipos[0].ip.clear()); bad(&|c| c.anuncios.permitir = vec!["a\nb.com".into()]); bad(&|c| c.anuncios.listas[0].url = "file:///etc/shadow".into()); bad(&|c| c.anuncios.listas[0].url = "-o/x".into());
        assert_eq!(crate::gen::unbound(&sample()).matches("rpz:").count(), 2);
        let mut c = sample(); c.parental.perfiles = vec![Perfil { nombre: "Peques".into(), equipos: vec!["aa:bb:cc:00:11:22".into()], ..Default::default() }]; let u = crate::gen::unbound(&c);
        assert!(u.contains("access-control-tag: 192.168.77.10/32 \"libre p0\"") && u.find("name: \"perfil0\"").unwrap() < u.find("name: \"adultos\"").unwrap() && u.find("name: \"adultos\"").unwrap() < u.find("name: \"mios\"").unwrap());
        c.anuncios.activo = false; let u = crate::gen::unbound(&c); assert!(u.contains("/32 \"p0\"") && !u.contains("name: \"mios\"") && !u.contains("tags: \"casa\""));
    }
    #[test]
    fn registro() {
        with(|s| s.keep = true); assert!(line("[1] unbound[9:0] info: rpz: applied [anuncios] ads.com. nxdomain 192.168.77.5@999 www.ads.com. A IN")); assert!(line("[1] unbound[9:0] reply: 192.168.77.5 www.ads.com. A IN NXDOMAIN 0.000000 1 30")); assert!(line("[1] unbound[9:0] reply: 192.168.77.5 ok.com. A IN NOERROR 0.01 0 30")); assert!(!line("[1] unbound[9:0] error: x"));
        let v = status(&Conf::default()); assert_eq!(v["horas"][23], json!([2, 1])); assert_eq!(v["bloqueados"][0], json!(["www.ads.com", 1]));
    }
}

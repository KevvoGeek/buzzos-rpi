//! bfw — cortafuegos de BuzzOS sobre nftables
//!
//!   bfw on|off              activa o desactiva (y lo recuerda)
//!   bfw allow|deny REGLA    REGLA: ssh, rdp, enrutado, 8080, 8080/tcp, 5000-5010/udp
//!   bfw status              estado y reglas · bfw rules: lo que se carga en nftables
//!   bfw app permitir|preguntar|bloquear|olvidar /RUTA    qué puede hacer un programa
//!   bfw recibir si|no /RUTA                              si puede recibir conexiones
//!   bfw nuevos permitir|preguntar|bloquear               los programas que aún no tienen regla
//!   bfw bloquear|desbloquear IP, RED/24 o DOMINIO        destinos
//!   bfw rastreadores on|off                              lista de dominios de anuncios y rastreo
//!   bfw pausa MINUTOS       sin cortafuegos un rato (0: volver a activarlo)
//!   bfw conexiones          lo último que se ha conectado
//!   bfw apply|flush|daemon  para el servicio
//!
//! Las conexiones nuevas pasan por «bfw daemon», que busca de qué programa son (ver daemon.rs). Si el servicio no está en
//! marcha o el kernel no puede, lo que sale pasa y queda el filtro básico de entrada.
//!
//! Se bloquea lo que llega de fuera sin haberlo pedido; lo que sale y sus respuestas pasan siempre. Solo toca su propia tabla
//! («inet buzzos»), y no filtra lo que el equipo reenvía: las reglas de nft de cada uno conviven con estas.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::IpAddr;
use std::process::{exit, Command, Stdio};

mod daemon;
mod net;
mod queue;

/// Marca de los paquetes que hay que rechazar, y colas: salida, entrada y respuestas DNS
pub const MARK: u32 = 0xbf1_0c4;
pub const OUT: u16 = 4177;
pub const IN: u16 = 4178;
pub const DNS: u16 = 4179;
/// uid del servicio unbound (fijo en su paquete) y marca de sus conexiones
const UNBOUND: u32 = 88;
const PAUSE: &str = "/run/bfw.pausa";
const CONF: &str = "/etc/bfw/bfw.conf";

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Rule { #[default] Allow, Ask, Block }
impl Rule {
    pub fn name(self) -> &'static str { match self { Rule::Allow => "permitir", Rule::Ask => "preguntar", Rule::Block => "bloquear" } }
    fn parse(s: &str) -> Option<Rule> { [Rule::Allow, Rule::Ask, Rule::Block].into_iter().find(|r| r.name() == s) }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Conf { on: bool, allow: Vec<String>, new: Rule, apps: BTreeMap<String, Rule>, recv: BTreeSet<String>, dest: BTreeSet<String>, lists: bool }
impl Default for Conf { fn default() -> Self { Conf { on: true, allow: vec![], new: Rule::Allow, apps: Default::default(), recv: Default::default(), dest: Default::default(), lists: false } } }

fn path(s: &str) -> Option<String> { (s.starts_with('/') && s.len() < 4096 && !s.chars().any(char::is_control)).then(|| s.to_string()) }
/// Destino en forma canónica: IP, red o dominio (que incluye lo que cuelga de él)
fn dest(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches('.').to_lowercase();
    if let Some((a, n)) = s.split_once('/') {
        let (a, n) = (a.parse::<IpAddr>().ok()?, n.parse::<u8>().ok()?); let max = if a.is_ipv4() { 32 } else { 128 };
        return (n > 0 && n <= max).then(|| format!("{}/{n}", masked(a, n)));
    }
    if let Ok(a) = s.parse::<IpAddr>() { return Some(a.to_string()); }
    let ok = s.len() < 254 && s.contains('.') && s.split('.').all(|l| !l.is_empty() && l.len() < 64 && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')) && s.rsplit('.').next().is_some_and(|t| t.bytes().any(|c| c.is_ascii_alphabetic()));
    ok.then_some(s)
}
pub fn masked(a: IpAddr, n: u8) -> IpAddr {
    match a { IpAddr::V4(x) => std::net::Ipv4Addr::from(u32::from(x) & u32::MAX.checked_shl(32 - n as u32).unwrap_or(0)).into(), IpAddr::V6(x) => std::net::Ipv6Addr::from(u128::from(x) & u128::MAX.checked_shl(128 - n as u32).unwrap_or(0)).into() }
}

const KNOWN: [(&str, &str, &[&str]); 3] = [
    ("ssh", "Servidor SSH", &["tcp dport 22 accept"]),
    ("rdp", "Escritorio remoto", &["tcp dport 3389 accept"]),
    ("enrutado", "BGP, OSPF, BFD y Babel (BIRD)", &["tcp dport 179 accept", "meta l4proto 89 accept", "udp dport { 3784, 3785, 4784, 6696 } accept"]),
];

/// Forma canónica de una regla, o None si no vale
fn rule(s: &str) -> Option<String> {
    if KNOWN.iter().any(|k| k.0 == s) { return Some(s.into()); }
    let (p, proto) = s.split_once('/').unwrap_or((s, ""));
    if !matches!(proto, "" | "tcp" | "udp") { return None; }
    let n = |x: &str| x.parse::<u16>().ok().filter(|v| *v > 0 && x.len() <= 5 && x.bytes().all(|c| c.is_ascii_digit()));
    let p = match p.split_once('-') { Some((a, b)) => { let (a, b) = (n(a)?, n(b)?); if a >= b { return None; } format!("{a}-{b}") } None => n(p)?.to_string() };
    Some(if proto.is_empty() { p } else { format!("{p}/{proto}") })
}

fn parse(s: &str) -> Conf {
    let mut c = Conf::default();
    for l in s.lines().map(str::trim) {
        if let Some(v) = l.strip_prefix("activo=") { c.on = v.trim() != "no"; }
        if let Some(v) = l.strip_prefix("permitir=") { if let Some(r) = rule(v.trim()) { if !c.allow.contains(&r) { c.allow.push(r); } } else { eprintln!("bfw: regla no válida en {CONF}: {v}"); } }
        if let Some(v) = l.strip_prefix("nuevos=") { c.new = Rule::parse(v.trim()).unwrap_or_default(); }
        if let Some((r, p)) = l.strip_prefix("app=").and_then(|v| v.split_once(' ')) { if let (Some(r), Some(p)) = (Rule::parse(r), path(p)) { c.apps.insert(p, r); } }
        if let Some(p) = l.strip_prefix("recibir=").and_then(path) { c.recv.insert(p); }
        if let Some(d) = l.strip_prefix("bloquear=").and_then(dest) { c.dest.insert(d); }
        if let Some(v) = l.strip_prefix("rastreadores=") { c.lists = v.trim() == "bloquear"; }
    }
    c
}

pub fn text(c: &Conf) -> String {
    let mut s = format!("# Cortafuegos de BuzzOS. Se cambia en la aplicación Cortafuegos o con «bfw»\nactivo={}\n", if c.on { "si" } else { "no" });
    for r in &c.allow { s += &format!("permitir={r}\n"); }
    s += &format!("nuevos={}\nrastreadores={}\n", c.new.name(), if c.lists { "bloquear" } else { "permitir" });
    for (p, r) in &c.apps { s += &format!("app={} {p}\n", r.name()); }
    for p in &c.recv { s += &format!("recibir={p}\n"); }
    for d in &c.dest { s += &format!("bloquear={d}\n"); }
    s
}

/// `apps`: con el filtro por programa (el kernel tiene que poder)
fn ruleset(c: &Conf, apps: bool) -> String {
    let mut s = String::from("table inet buzzos\ndelete table inet buzzos\ntable inet buzzos {\n  chain entrada {\n    type filter hook input priority filter; policy drop;\n");
    // el DNS del equipo (unbound) contesta por lo: ahí se ven los nombres y se cortan los rastreadores. Lo que unbound habla con
    // los servidores no se toca (ni es lo que pidió el programa ni se puede cambiar sin romper la firma DNSSEC)
    if apps { s += &format!("    iif lo udp sport 53 ct state established queue flags bypass to {DNS}\n"); }
    s += "    iif lo accept\n";
    if apps { s += &format!("    udp sport 53 ct mark != {UNBOUND} ct state established queue flags bypass to {DNS}\n"); }
    s += "    ct state established,related accept\n    ct state invalid drop\n";
    // lo imprescindible para que la red funcione: ping y errores, vecinos y anuncios de IPv6, DHCP y descubrimiento local (mDNS)
    s += "    icmp type { echo-request, destination-unreachable, time-exceeded, parameter-problem } accept\n    icmpv6 type { echo-request, destination-unreachable, packet-too-big, time-exceeded, parameter-problem } accept\n";
    s += "    icmpv6 type { nd-router-solicit, nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert, nd-redirect } ip6 hoplimit 255 accept\n    icmpv6 type { mld-listener-query, mld-listener-report, mld-listener-done, mld2-listener-report } accept\n";
    s += "    udp sport 67 udp dport 68 accept\n    ip6 saddr fe80::/10 udp dport 546 accept\n    ip daddr 224.0.0.251 udp dport 5353 accept\n    ip6 daddr ff02::fb udp dport 5353 accept\n";
    for r in &c.allow {
        if let Some(k) = KNOWN.iter().find(|k| k.0 == r) { for l in k.2 { s += &format!("    {l}\n"); } continue; }
        let (p, proto) = r.split_once('/').unwrap_or((r, ""));
        for x in ["tcp", "udp"] { if proto.is_empty() || proto == x { s += &format!("    {x} dport {p} accept\n"); } }
    }
    if apps {
        // lo que no está permitido por puerto: puede estarlo por programa. Sin servicio, la cola sin «bypass» descarta
        s += &format!("    fib daddr type != local drop\n    meta l4proto {{ tcp, udp }} ct state new limit rate 300/second burst 300 packets queue to {IN}\n  }}\n");
        s += &format!("  chain salida {{\n    type filter hook output priority filter; policy accept;\n    oif lo accept\n    meta skuid {UNBOUND} meta l4proto {{ tcp, udp }} th dport 53 ct mark set {UNBOUND} accept\n    meta l4proto {{ tcp, udp }} ct state new queue flags bypass to {OUT}\n  }}\n");
        s += &format!("  chain rechazo {{\n    type filter hook output priority filter + 1; policy accept;\n    meta mark {MARK} reject with icmpx admin-prohibited\n");
    }
    s + "  }\n}\n"
}

fn nft(input: &str) -> Result<(), String> {
    let mut ch = Command::new("/usr/sbin/nft").args(["-f", "-"]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("no se pudo ejecutar nft: {e}"))?;
    ch.stdin.take().unwrap().write_all(input.as_bytes()).map_err(|e| e.to_string())?;
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() { return Ok(()); }
    let e = String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").to_string();
    Err(if !loaded_kernel() { "este kernel no tiene cortafuegos: reinicia con el kernel nuevo".into() } else { e })
}
fn loaded_kernel() -> bool { Command::new("/usr/sbin/nft").args(["list", "tables"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) }
fn active() -> bool { Command::new("/usr/sbin/nft").args(["list", "chain", "inet", "buzzos", "entrada"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) }

fn flush() -> Result<(), String> { nft("table inet buzzos\ndelete table inet buzzos\n") }
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
pub fn paused() -> Option<u64> { std::fs::read_to_string(PAUSE).ok()?.trim().parse().ok().filter(|t| *t > now() && *t < now() + 86_500) }
pub fn apply(c: &Conf) -> Result<(), String> {
    if !c.on || paused().is_some() { return flush(); }
    nft(&ruleset(c, true)).or_else(|_| nft(&ruleset(c, false)))
}
pub fn load() -> Conf { parse(&std::fs::read_to_string(CONF).unwrap_or_default()) }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut c = load();
    let old = c.clone();
    let die = |e: &str| -> ! { eprintln!("bfw: {e}"); exit(1) };
    match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["status"] => {
            let act = active();
            if let Some(t) = paused() { println!("en pausa: vuelve en {} min", (t - now()).div_ceil(60)); }
            println!("cortafuegos: {}", if act { "activo" } else if unsafe { libc::geteuid() } != 0 { if c.on { "activado en la configuración (usa sudo para comprobarlo)" } else { "desactivado" } } else if c.on { "PARADO (debería estar activo)" } else { "desactivado" });
            for r in &c.allow { println!("  permitido: {r}{}", KNOWN.iter().find(|k| k.0 == r).map(|k| format!("  ({})", k.1)).unwrap_or_default()); }
            return;
        }
        ["rules"] => { print!("{}", ruleset(&c, true)); return; }
        ["daemon"] => { if let Err(e) = daemon::run() { die(&e); } return; }
        ["conexiones"] => { daemon::show().unwrap_or_else(|e| die(&e)); return; }
        ["apply"] => { apply(&c).unwrap_or_else(|e| die(&e)); return; }
        ["flush"] => { flush().unwrap_or_else(|e| die(&e)); return; }
        ["on"] => { c.on = true; let _ = std::fs::remove_file(PAUSE); }
        ["app", r, p] => { let p = path(p).unwrap_or_else(|| die("falta la ruta completa del programa")); match Rule::parse(r) { Some(r) => { c.apps.insert(p, r); } None if *r == "olvidar" => { c.apps.remove(&p); c.recv.remove(&p); } None => die("usa permitir, preguntar, bloquear u olvidar") } }
        ["recibir", v @ ("si" | "no"), p] => { let p = path(p).unwrap_or_else(|| die("falta la ruta completa del programa")); if *v == "si" { c.recv.insert(p); } else { c.recv.remove(&p); } }
        ["nuevos", r] => c.new = Rule::parse(r).unwrap_or_else(|| die("usa permitir, preguntar o bloquear")),
        ["bloquear", d] => { c.dest.insert(dest(d).unwrap_or_else(|| die("destino no válido: una IP, una red como 10.1.0.0/16 o un dominio"))); }
        ["desbloquear", d] => { c.dest.remove(&dest(d).unwrap_or_else(|| die("destino no válido"))); }
        ["rastreadores", v @ ("on" | "off")] => c.lists = *v == "on",
        ["pausa", m] => {
            let m: u64 = m.parse().ok().filter(|m| *m <= 1440).unwrap_or_else(|| die("minutos, de 0 a 1440"));
            if unsafe { libc::geteuid() } != 0 { die("necesita permisos de administrador: usa sudo"); }
            let r = if m == 0 { std::fs::remove_file(PAUSE).or(Ok(())) } else { std::fs::write(PAUSE, (now() + m * 60).to_string()) };
            r.map_err(|e: std::io::Error| e.to_string()).and_then(|_| apply(&c)).unwrap_or_else(|e| die(&e)); println!("ok"); return;
        }
        ["off"] => c.on = false,
        ["allow", r] => { let r = rule(r).unwrap_or_else(|| die("regla no válida: usa ssh, rdp, enrutado, 8080, 8080/tcp o 5000-5010/udp")); if !c.allow.contains(&r) { c.allow.push(r); } }
        ["deny", r] => { let r = rule(r).unwrap_or_else(|| die("regla no válida")); c.allow.retain(|x| *x != r); }
        _ => { eprintln!("uso: bfw on|off|status|rules · bfw allow|deny ssh|rdp|enrutado|PUERTO[-PUERTO][/tcp|/udp]\n     bfw app permitir|preguntar|bloquear|olvidar RUTA · bfw recibir si|no RUTA · bfw nuevos permitir|preguntar|bloquear\n     bfw bloquear|desbloquear DESTINO · bfw rastreadores on|off · bfw pausa MINUTOS · bfw conexiones"); exit(2) }
    }
    if unsafe { libc::geteuid() } != 0 { die("necesita permisos de administrador: usa sudo"); }
    // primero se aplica y, si funciona, se guarda
    if let Err(e) = apply(&c) { let _ = apply(&old); die(&e); }
    let _ = std::fs::create_dir_all("/etc/bfw");
    std::fs::write(format!("{CONF}.new"), text(&c)).and_then(|_| std::fs::rename(format!("{CONF}.new"), CONF)).unwrap_or_else(|e| die(&e.to_string()));
    println!("ok");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reglas() {
        for (a, b) in [("ssh", Some("ssh")), ("8080", Some("8080")), ("0080/tcp", Some("80/tcp")), ("5000-5010/udp", Some("5000-5010/udp"))] { assert_eq!(rule(a).as_deref(), b); }
        for x in ["", "0", "65536", "10-5", "80/icmp", "80; drop", "+80", "a", "80/tcp/udp", "-1"] { assert_eq!(rule(x), None, "{x}"); }
    }
    #[test]
    fn ida_y_vuelta() {
        let mut c = Conf { on: false, allow: vec!["ssh".into(), "8080/tcp".into()], new: Rule::Ask, lists: true, ..Default::default() };
        c.apps.insert("/opt/Mi app/x".into(), Rule::Block); c.apps.insert("/usr/bin/curl".into(), Rule::Allow); c.recv.insert("/usr/bin/y".into()); c.dest.insert("10.1.0.0/16".into()); c.dest.insert("anuncios.com".into());
        assert_eq!(parse(&text(&c)), c);
        // la configuración de la versión anterior sigue valiendo
        assert!(parse("").on && parse("permitir=80;x\npermitir=ssh\npermitir=ssh").allow == ["ssh"] && parse("activo=si\npermitir=ssh").new == Rule::Allow);
        assert!(parse("app=bloquear relativo\napp=nada /x\nbloquear=a b\nrecibir=x") == Conf::default());
        for apps in [false, true] {
            let r = ruleset(&Conf { allow: vec!["9000".into(), "53/udp".into()], ..Default::default() }, apps);
            assert!(r.contains("tcp dport 9000") && r.contains("udp dport 9000") && r.contains("udp dport 53") && !r.contains("tcp dport 53") && !r.contains("dport 22") && r.contains("queue") == apps);
            assert_eq!(r.matches('{').count(), r.matches('}').count());
        }
    }
    #[test]
    fn destinos() {
        for (a, b) in [("10.1.2.3/16", Some("10.1.0.0/16")), ("1.2.3.4", Some("1.2.3.4")), ("2001:DB8::1/32", Some("2001:db8::/32")), ("Ads.Ejemplo.COM.", Some("ads.ejemplo.com")), ("localhost", None), ("0.0.0.0/0", None), ("1.2.3", None), ("a;b.com", None), ("", None), ("1.2.3.4/33", None)] { assert_eq!(dest(a).as_deref(), b, "{a}"); }
    }
}

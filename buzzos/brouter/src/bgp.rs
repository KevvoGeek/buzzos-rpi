//! BGP: de la configuración a Pathvector, que escribe y comprueba la de BIRD. Los cambios se cargan sin cortar las sesiones
use crate::{apply::{has, log, sh, RUN, VAR}, conf::*};
use serde::Serialize;
use serde_json::{json, Value};
use std::{fmt::Write, net::{IpAddr, Ipv4Addr}, path::Path, process::{Command, Stdio}, time::{Duration, Instant}};

pub const SOCK: &str = "/run/bird/bird.ctl";
/// Tabla del kernel de las rutas BGP cuando hay túneles o la casa usa mis prefijos: solo la usa lo que sale desde mis prefijos,
/// así el router y el NAT de siempre siguen por la operadora (y el túnel nunca se manda a sí mismo por dentro)
pub const TABLE: &str = "179";
pub fn link(n: &str) -> String { format!("bgp-{n}") }
fn tunnels(c: &Conf) -> Vec<&Vecino> { c.bgp.vecinos.iter().filter(|v| c.bgp.activo && v.activo && v.tunel != TunBgp::Ninguno).collect() }
/// ¿Van las rutas a su tabla?
pub fn aparte(c: &Conf) -> bool { c.bgp.activo && (c.bgp.casa || c.bgp.vecinos.iter().any(|v| v.activo && v.tunel != TunBgp::Ninguno)) }
/// «10.0.0.2/30» o «10.0.0.2» (con la máscara de fábrica)
fn with_len(a: &str, def4: u8, def6: u8) -> Option<(IpAddr, u8)> {
    let (ip, l) = a.split_once('/').map_or((a, None), |(x, y)| (x, Some(y)));
    let ip: IpAddr = ip.parse().ok()?; let max = if ip.is_ipv4() { 32 } else { 128 };
    let l = match l { Some(l) => l.parse().ok().filter(|n| *n <= max && *n > 0)?, None => if ip.is_ipv4() { def4 } else { def6 } }; Some((ip, l))
}
fn same_net(a: IpAddr, b: IpAddr, l: u8) -> bool { match (a, b) { (IpAddr::V4(x), IpAddr::V4(y)) => (u32::from(x) ^ u32::from(y)).checked_shr(32 - l as u32).unwrap_or(0) == 0, (IpAddr::V6(x), IpAddr::V6(y)) => (u128::from(x) ^ u128::from(y)).checked_shr(128 - l as u32).unwrap_or(0) == 0, _ => false } }
pub fn check_tunel(v: &Vecino) -> Result<(), String> {
    let no = |b: bool, m: String| if b { Ok(()) } else { Err(m) }; let q = &v.nombre; if v.tunel == TunBgp::Ninguno { return Ok(()); }
    no(q.len() <= 11, format!("Con túnel, el nombre «{q}» lleva como mucho 11 letras (el túnel se llama bgp-{q})"))?;
    no(!v.ip.is_empty() || !v.ip6.is_empty(), format!("Falta la IP de «{q}» dentro del túnel"))?;
    for (su, mia, v6, k) in [(&v.ip, &v.mia, false, "IPv4"), (&v.ip6, &v.mia6, true, "IPv6")] {
        if su.is_empty() { continue; }
        let s: IpAddr = su.parse().map_err(|_| format!("Su {k} en el túnel con «{q}» no es válida"))?; no(s.is_ipv6() == v6, format!("Su {k} en el túnel con «{q}» es de la otra familia"))?;
        let (m, l) = with_len(mia, 30, 64).filter(|(m, _)| m.is_ipv6() == v6).ok_or(format!("Falta tu {k} en el túnel con «{q}», como {}", if v6 { "fd00::2/64" } else { "10.0.0.2/30" }))?;
        no(m != s && same_net(m, s, l), format!("Tu {k} y la suya en el túnel con «{q}» tienen que ser distintas y de la misma red"))?;
    }
    match v.tunel {
        TunBgp::Gre => { let r: IpAddr = v.remoto.parse().map_err(|_| format!("Falta la IP pública de «{q}» (la de su lado del GRE)"))?;
            no(v.local.is_empty() || v.local.parse::<IpAddr>().is_ok_and(|l| l.is_ipv6() == r.is_ipv6()), format!("Tu IP pública para «{q}» no es válida"))?; }
        TunBgp::Wireguard => { no(crate::dn42::endpoint(&v.remoto), format!("El servidor de «{q}» va con su puerto: ejemplo.net:51820"))?; no(crate::dn42::wgkey(&v.publica), format!("La clave pública de «{q}» no es de WireGuard"))?; }
        TunBgp::Ninguno => {}
    }
    no(v.mtu == 0 || (1280..=1500).contains(&v.mtu), format!("El MTU de «{q}» va de 1280 a 1500"))
}
/// Mis prefijos para la casa: (IPv4, IPv6) que se usan en casa
pub fn casa(c: &Conf) -> (Option<(std::net::Ipv4Addr, u8)>, Option<String>) {
    if !c.bgp.activo || !c.bgp.casa { return (None, None); }
    let v4 = c.bgp.prefijos.iter().find_map(|p| match cidr(p) { Some((IpAddr::V4(n), l)) if (24..=29).contains(&l) => Some((n, l)), _ => None });
    let v6 = c.bgp.prefijos.iter().find_map(|p| match cidr(p) { Some((IpAddr::V6(n), l)) if l <= 64 => Some(format!("{}/64", std::net::Ipv6Addr::from(u128::from(n) | 1))), _ => None });
    (v4, v6)
}
/// La casa con mi IPv4: el router, la primera; el reparto, el resto. Al quitarlo, vuelve la red de fábrica
pub fn tidy(c: &mut Conf) {
    for v in &mut c.bgp.vecinos { for s in [&mut v.ip, &mut v.ip6, &mut v.mia, &mut v.mia6, &mut v.remoto, &mut v.local, &mut v.publica] { *s = s.trim().into(); } }
    match casa(c).0 {
        Some((n, l)) => { let o = n.octets(); let ip = std::net::Ipv4Addr::new(o[0], o[1], o[2], o[3] + 1); if c.lan.ip != ip.to_string() || c.lan.mascara != l {
            let e = (o[3] as u16 + (1u16 << (32 - l)) - 1) as u8; c.lan.ip = ip.to_string(); c.lan.mascara = l; (c.lan.desde, c.lan.hasta) = (o[3] + 2, e - 1); } }
        None => if c.bgp.prefijos.iter().any(|p| *p == c.lan_net()) && !(c.dn42.activo && c.dn42.red_casa) { let f = Lan::default(); (c.lan.ip, c.lan.mascara, c.lan.desde, c.lan.hasta) = (f.ip, f.mascara, f.desde, f.hasta); }
    }
}
/// Túneles, direcciones, reglas y la IPv6 de casa. Se puede repetir: solo toca lo que cambia
pub fn links(c: &Conf, tidy: bool) -> Result<(), String> {
    let live = tunnels(c);
    if tidy {
        for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with("bgp-") && !live.iter().any(|v| link(&v.nombre) == n) { let _ = sh(&["ip", "link", "del", &n]); } }
        for f in ["-4", "-6"] { for p in ["4298", "4300"] { while sh(&["ip", f, "rule", "del", "pref", p]).is_ok() {} } let _ = sh(&["ip", f, "route", "flush", "table", TABLE]); }
        if aparte(c) { for f in ["-4", "-6"] {
            sh(&["ip", f, "rule", "add", "pref", "4298", "lookup", "main", "suppress_prefixlength", "0"])?;
            for p in c.bgp.prefijos.iter().filter(|p| p.contains(':') == (f == "-6")) { sh(&["ip", f, "rule", "add", "pref", "4300", "from", p, "lookup", TABLE])?; }
            // sin ruta por BGP, lo de mis prefijos no sale por la operadora (la descartaría): se queda sin salida
            sh(&["ip", f, "route", "replace", "unreachable", "default", "table", TABLE, "metric", "4000000000"])?;
        } }
    }
    let casa6 = format!("{RUN}/bgp-casa6"); let want6 = casa(c).1.unwrap_or_default();
    if tidy { if let Ok(old) = std::fs::read_to_string(&casa6) { if old.trim() != want6 { let _ = sh(&["ip", "-6", "addr", "del", old.trim(), "dev", "br0"]); let _ = std::fs::remove_file(&casa6); } }
        if !want6.is_empty() { sh(&["ip", "-6", "addr", "replace", &want6, "dev", "br0", "nodad"])?; crate::write(Path::new(&casa6), &want6, 0o644)?; } }
    for v in live {
        let n = link(&v.nombre); let v6 = v.remoto.contains(':');
        let mut new = !has(&n);
        match v.tunel {
            TunBgp::Gre => {
                let mut a = vec!["ip", "link", "add", n.as_str(), "type", if v6 { "ip6gre" } else { "gre" }, "remote", v.remoto.as_str()]; if !v.local.is_empty() { a.extend(["local", v.local.as_str()]); } a.extend(["ttl", "255"]);
                let f = format!("{RUN}/{n}.tunel"); let want = format!("{a:?}");
                if new || std::fs::read_to_string(&f).ok().as_deref() != Some(&want) { if !new { sh(&["ip", "link", "del", &n])?; } sh(&a)?; crate::write(Path::new(&f), &want, 0o600)?; new = true; }
            }
            TunBgp::Wireguard => {
                if new { sh(&["ip", "link", "add", &n, "type", "wireguard"])?; }
                let t = format!("[Interface]\nPrivateKey = {}\n[Peer]\nPublicKey = {}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {}\nPersistentKeepalive = 25\n", crate::dn42::key()?, v.publica, v.remoto);
                let f = format!("{RUN}/{n}.conf");
                if new || std::fs::read_to_string(&f).ok().as_deref() != Some(&t) {
                    // sin internet todavía no se puede traducir el nombre del servidor: se reintenta en el repaso
                    let tmp = format!("{f}.nuevo"); crate::write(Path::new(&tmp), &t, 0o600)?; let r = Command::new("timeout").args(["4", "wg", "setconf", &n, &tmp]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
                    if r.status.success() { let _ = std::fs::rename(&tmp, &f); } else if tidy { log(format!("túnel {n}: {}", String::from_utf8_lossy(&r.stderr).trim())); }
                }
            }
            TunBgp::Ninguno => {}
        }
        if new || tidy {
            let mtu = if v.mtu > 0 { v.mtu } else { match (v.tunel, v6) { (TunBgp::Wireguard, _) => 1420, (_, true) => 1448, _ => 1476 } };
            sh(&["ip", "link", "set", &n, "mtu", &mtu.to_string()])?; let _ = sh(&["ip", "addr", "flush", "dev", &n, "scope", "global"]);
            if let Some((a, l)) = with_len(&v.mia, 30, 64).filter(|_| !v.ip.is_empty()) { sh(&["ip", "addr", "add", &format!("{a}/{l}"), "dev", &n])?; }
            if let Some((a, l)) = with_len(&v.mia6, 30, 64).filter(|_| !v.ip6.is_empty()) { sh(&["ip", "-6", "addr", "add", &format!("{a}/{l}"), "dev", &n, "nodad"])?; }
            sh(&["ip", "link", "set", &n, "up"])?;
        }
    }
    Ok(())
}
/// Cortafuegos: (entrada, reenvío). Por el túnel solo sale lo que va desde mis prefijos; lo que entra, solo lo que se pidió desde casa
pub fn nft(c: &Conf) -> [String; 2] {
    let (mut e, mut f) = (String::new(), String::new());
    let (p4, p6): (Vec<&String>, Vec<&String>) = c.bgp.prefijos.iter().partition(|p| !p.contains(':'));
    for v in tunnels(c) {
        let n = link(&v.nombre); let fam = if v.remoto.contains(':') { "ip6" } else { "ip" };
        if v.tunel == TunBgp::Gre { let _ = writeln!(e, "    {fam} saddr {} meta l4proto gre accept", v.remoto); }
        let _ = write!(e, "    iifname \"{n}\" icmp type echo-request limit rate 10/second accept\n    iifname \"{n}\" icmpv6 type echo-request limit rate 10/second accept\n");
        if !p4.is_empty() { let _ = writeln!(f, "    iifname \"br0\" oifname \"{n}\" ip saddr {{ {} }} accept", p4.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")); }
        if !p6.is_empty() { let _ = writeln!(f, "    iifname \"br0\" oifname \"{n}\" ip6 saddr {{ {} }} accept", p6.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")); }
    }
    [e, f]
}
fn q(s: &str) -> String { serde_json::to_string(s).unwrap() }

/// Configuración de Pathvector. Las opciones peligrosas de fábrica (ruta por defecto «inalcanzable») van siempre apagadas
pub fn yml(c: &Conf) -> String {
    let b = &c.bgp;
    let extra = if c.dn42.activo { format!("global-config: |\n  include \"{RUN}/dn42.conf\";\n") } else { String::new() };
    let mut s = format!("# escrito por brouter: los cambios se hacen en la web\nasn: {}\nrouter-id: {}\nbird-directory: {RUN}/bird/\nbird-binary: bird\nbird-socket: {SOCK}\ncache-directory: {VAR}/pathvector/\ndefault-route: false\naccept-default: {}\nkernel:\n  export: {}\n{}{extra}", b.asn, b.id, b.defecto, b.sistema, if aparte(c) { format!("  table: {TABLE}\n") } else { String::new() });
    if !b.rpki { s += "rpki-enable: false\n"; }
    if !b.prefijos.is_empty() { s += "prefixes:\n"; for p in &b.prefijos { let _ = writeln!(s, "  - {}", q(p)); } }
    // lo aprendido se marca con quién lo dio: así solo se reenvía a quien toca y nunca se hace de paso entre dos operadoras
    let small = b.asn; let m = |n: u8| format!("{small}:0:{n}"); let (own, cli) = (m(15), m(13));
    let _ = write!(s, "origin-communities: [\"{own}\"]\nlocal-communities: [\"{own}\"]\ntemplates:\n", );
    // (nombre, qué se le anuncia, marca, preferencia, extras): gana lo de mis downstream, luego los intercambios y al final lo de pago
    let some = format!("    announce: [\"{own}\", \"{cli}\"]\n"); let all = "    announce-all: true\n".to_string();
    for (n, out, mark, pref, extra) in [
        ("upstream", &some, m(12), 80, "    allow-local-as: true\n"),
        ("routeserver", &some, m(16), 90, "    enforce-first-as: false\n    enforce-peer-nexthop: false\n    filter-transit-asns: true\n"),
        ("peer", &some, m(14), 100, "    filter-transit-asns: true\n"),
        ("downstream", &all, cli.clone(), 200, "    filter-irr: true\n    allow-blackhole-community: true\n    filter-transit-asns: true\n"),
        ("rsclient", &all, cli.clone(), 100, "    rs-client: true\n    filter-irr: true\n    filter-transit-asns: true\n"),
    ] { let _ = write!(s, "  {n}:\n{out}    add-on-import: [\"{mark}\"]\n    remove-all-communities: {small}\n    local-pref: {pref}\n{extra}"); }
    // entre routers míos las marcas y preferencias viajan tal cual
    let _ = write!(s, "  ibgp:\n    announce-all: true\n    allow-local-as: true\n    set-local-pref: false\n    next-hop-self: true\n    enforce-first-as: false\n    enforce-peer-nexthop: false\n    filter-rpki: false\n    remove-private-asns: false\n");
    let v: Vec<_> = b.vecinos.iter().filter(|v| v.activo).collect();
    if !v.is_empty() { s += "peers:\n"; }
    for v in v {
        let _ = write!(s, "  {}:\n    asn: {}\n    template: {}\n    neighbors: [{}]\n", q(&v.nombre), v.asn, match v.tipo { Tipo::Upstream => "upstream", Tipo::Peer => "peer", Tipo::Downstream => "downstream", Tipo::Routeserver => "routeserver", Tipo::Rsclient => "rsclient", Tipo::Ibgp => "ibgp" }, [&v.ip, &v.ip6].iter().filter(|x| !x.is_empty()).map(|x| q(x)).collect::<Vec<_>>().join(", "));
        // redes privadas (DN42, laboratorio): sin los filtros que descartan números y direcciones que no son de internet
        if v.privado { s += "    filter-bogon-asns: false\n    filter-bogon-routes: false\n    filter-prefix-length: false\n    filter-rpki: false\n    filter-irr: false\n    remove-private-asns: false\n"; }
        if v.multihop { s += "    multihop: true\n"; }
        if !v.clave.is_empty() { let _ = writeln!(s, "    password: {}", q(&v.clave)); }
        if matches!(v.tipo, Tipo::Downstream | Tipo::Rsclient) { let _ = writeln!(s, "    as-set: {}", q(&if v.as_set.is_empty() { format!("AS{}", v.asn) } else { v.as_set.clone() })); }
        if v.limite > 0 { let _ = writeln!(s, "    import-limit4: {0}\n    import-limit6: {0}", v.limite); }
        if v.prepend > 0 { let _ = writeln!(s, "    prepends: {}", v.prepend); }
    }
    s
}

/// Genera y comprueba. Si BIRD ya está en marcha, Pathvector le manda recargar
pub fn apply(c: &Conf, running: bool) -> Result<(), String> {
    for d in [format!("{RUN}/bird"), format!("{VAR}/pathvector"), "/run/bird".into()] { std::fs::create_dir_all(&d).map_err(|e| format!("{d}: {e}"))?; }
    let d = format!("{RUN}/dn42.conf"); let t42 = if c.dn42.activo { crate::dn42::files()?; crate::dn42::bird(c) } else { String::new() };
    let same = std::fs::read_to_string(&d).unwrap_or_default() == t42; if !same { crate::write(Path::new(&d), &t42, 0o600)?; }
    let (f, t) = (format!("{RUN}/pathvector.yml"), yml(c));
    if !c.bgp.activo {
        // solo DN42: no hace falta Pathvector
        let _ = std::fs::remove_file(&f); let main = format!("{RUN}/bird/bird.conf"); let t = format!("# escrito por brouter\nlog stderr {{ warning, error, fatal, bug }};\nrouter id {};\nprotocol device {{}}\ninclude \"{d}\";\n", c.dn42.ip);
        if running && same && std::fs::read_to_string(&main).ok().as_deref() == Some(&t) { return Ok(()); }
        crate::write(Path::new(&main), &t, 0o600)?; let o = Command::new("bird").args(["-p", "-c", &main]).output().map_err(|e| format!("bird: {e}"))?;
        if !o.status.success() { return Err(format!("DN42: {}", String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect::<String>())); }
        if running { reload(); } return Ok(());
    }
    if running && same && std::fs::read_to_string(&f).ok().as_deref() == Some(&t) { return Ok(()); }
    let new = format!("{f}.prueba"); crate::write(Path::new(&new), &t, 0o600)?;
    let mut a = vec!["-c", &new, "generate"]; if !running { a.push("-n"); }
    let o = Command::new("pathvector").args(a).stdin(std::process::Stdio::null()).output().map_err(|e| format!("pathvector: {e}"))?;
    if !o.status.success() { let e = String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout); eprintln!("brouter: pathvector: {e}"); return Err(format!("BGP: {}", e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Pathvector ha fallado").chars().take(300).collect::<String>())); }
    std::fs::rename(&new, &f).map_err(|e| e.to_string())
}

pub fn reload() { let _ = Command::new("birdc").args(["-s", SOCK, "configure"]).output(); }

#[derive(Serialize, Default, Debug, PartialEq)]
pub struct Sesion { pub proto: String, pub nombre: String, pub arriba: bool, pub estado: String, pub desde: String, pub recibidas: u64, pub anunciadas: u64, pub asn: String, pub ip: String }
pub fn sesiones() -> Vec<Sesion> { parse(&Command::new("birdc").args(["-s", SOCK, "show", "protocols", "all"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()) }
fn parse(t: &str) -> Vec<Sesion> {
    let mut v: Vec<Sesion> = vec![]; let mut on = false;
    for l in t.lines() {
        if !l.starts_with(char::is_whitespace) { let f: Vec<_> = l.split_whitespace().collect(); on = f.len() >= 5 && f[1] == "BGP"; if on { v.push(Sesion { proto: f[0].into(), nombre: f[0].into(), arriba: f[3] == "up" && l.contains("Established"), desde: f[4].into(), estado: f.last().unwrap().to_string(), ..Default::default() }); } continue; }
        let (true, Some(s), l) = (on, v.last_mut(), l.trim()) else { continue };
        if let Some(d) = l.strip_prefix("Description:") { s.nombre = d.trim().into(); } else if let Some(d) = l.strip_prefix("Neighbor AS:") { s.asn = d.trim().into(); } else if let Some(d) = l.strip_prefix("Neighbor address:") { s.ip = d.trim().into(); }
        else if let Some(d) = l.strip_prefix("Routes:") { for p in d.split(',') { let mut w = p.split_whitespace(); if let (Some(n), Some(k)) = (w.next().and_then(|n| n.parse::<u64>().ok()), w.next()) { match k { "imported" => s.recibidas += n, "exported" => s.anunciadas += n, _ => {} } } } }
    }
    v
}

/// El identificador del túnel en el panel del proveedor: vale el UUID o el enlace de la consola
pub fn aviso_id(s: &str) -> String { s.split('/').map(str::trim).find(|p| p.len() == 36 && p.bytes().filter(|b| *b == b'-').count() == 4 && p.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).unwrap_or("").to_ascii_lowercase() }
fn avisa(v: &Vecino, asn: u32, ip: Ipv4Addr) -> Result<bool, String> {
    // la de casa detrás de otro router no le sirve a Lagrange: tiene que ser la que se ve desde fuera
    if !crate::ddns::public(ip) { return Err(format!("{ip} no es una IP pública")); }
    let base = if cfg!(test) { std::env::var("PRUEBA_LAGRANGE").unwrap_or_default() } else { String::new() }; let api = format!("{}/api/v1/bgptunnel/{}", if base.is_empty() { "https://lagrange.cloud" } else { &base }, aviso_id(&v.aviso_id)); let auth = ("header", format!("Authorization: Bearer {}", v.aviso_token));
    let err = |e: String| if e.contains("rechazado") { "Lagrange no acepta el token: puede que haya caducado. Pon uno nuevo en BGP → Vecinos".to_string() } else { e };
    let cur: Value = serde_json::from_str(&crate::ddns::curl(&[("url", api.clone()), auth.clone()]).map_err(err)?).unwrap_or_default();
    if cur["remoteAddress"].as_str() == Some(&ip.to_string()) { return Ok(false); }
    // lo demás se manda como está, para no cambiar sin querer la tabla completa o la ruta por defecto
    let b = json!({ "asn": cur["asn"].as_u64().unwrap_or(asn as u64), "remoteAddress": ip.to_string(), "full": cur["full"].as_bool().unwrap_or(true), "default": cur["default"].as_bool().unwrap_or(false) });
    let r: Value = serde_json::from_str(&crate::ddns::curl(&[("url", api), auth, ("request", "PATCH".into()), ("header", "Content-Type: application/json".into()), ("data-raw", b.to_string())]).map_err(err)?).unwrap_or_default();
    if r["remoteAddress"].as_str() == Some(&ip.to_string()) { Ok(true) } else { Err("Lagrange no ha guardado la IP nueva".into()) }
}
/// Mira la IP de casa cada pocos segundos (y la que se ve desde fuera cada diez minutos) y se la dice a los proveedores
/// que lo necesitan. Un fallo se reintenta cada vez más tarde, hasta una hora
pub fn watch(get: impl Fn() -> (Conf, String)) {
    let mut st: std::collections::HashMap<String, (String, Instant, u64, Option<Ipv4Addr>)> = Default::default(); let mut look = Instant::now(); // st: vecino → (WAN con la que se avisó, hasta cuándo no repetir, espera tras un fallo, IP avisada)
    loop {
        std::thread::sleep(Duration::from_secs(5)); let (c, wan) = get();
        let l: Vec<&Vecino> = c.bgp.vecinos.iter().filter(|v| c.bgp.activo && v.activo && v.tunel == TunBgp::Gre && v.aviso == AvisoIp::Lagrange && v.local.is_empty() && !v.aviso_token.is_empty()).collect();
        if l.is_empty() || wan.is_empty() { st.clear(); continue; }
        let key = |v: &Vecino| format!("{}|{}|{}", v.nombre, aviso_id(&v.aviso_id), v.aviso_token.len());
        if l.iter().all(|v| st.get(&key(v)).is_some_and(|x| (x.0 == wan || x.0.is_empty()) && Instant::now() < x.1)) && Instant::now() < look { continue; }
        look = Instant::now() + Duration::from_secs(600); let Ok(ip) = crate::ddns::address(&wan) else { continue };
        for v in l {
            let k = key(v); let e = st.entry(k).or_insert((String::new(), Instant::now(), 60, None)); if ((e.0 == wan && e.3 == Some(ip)) || e.0.is_empty()) && Instant::now() < e.1 { continue; }
            match avisa(v, c.bgp.asn, ip) {
                Ok(ch) => { if ch { log(&format!("bgp: {} sabe ya mi IP nueva {ip}", v.nombre)); crate::vigila::add("bgp", format!("Tu IP de internet ha cambiado a {ip}: ya se la he dicho a Lagrange para el túnel «{}»", v.nombre)); } *e = (wan.clone(), Instant::now() + Duration::from_secs(3600), 60, Some(ip)); }
                Err(m) => { log(&format!("bgp: aviso a {}: {m}", v.nombre)); if e.2 == 60 { crate::vigila::add("bgp", format!("No he podido decirle a Lagrange tu IP nueva ({ip}) para «{}»: {m}", v.nombre)); } e.0.clear(); e.1 = Instant::now() + Duration::from_secs(e.2); e.2 = (e.2 * 2).min(3600); }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Con BUZZ_BIRD y BUZZ_PATHVECTOR (rutas a los programas), los de verdad revisan cada modo
    #[test]
    fn modos() {
        let (Ok(bird), Ok(pv)) = (std::env::var("BUZZ_BIRD"), std::env::var("BUZZ_PATHVECTOR")) else { return }; let d = std::env::temp_dir().join(format!("brouter-bgp-{}", std::process::id())); std::fs::create_dir_all(d.join("bird")).unwrap(); let p = d.display();
        let mut c = crate::dn42::tests::sample(); let base = c.dn42.vecinos[0].clone(); c.dn42.vecinos.clear();
        for (i, t) in [Tipo42::Completo, Tipo42::Upstream, Tipo42::Peer, Tipo42::Downstream, Tipo42::Routeserver].into_iter().enumerate() { for (j, ip) in ["fe80::2", "fd99::2", "172.20.9.1"].iter().enumerate() { let mut v = base.clone(); v.nombre = format!("v{i}{j}"); v.puerto += (i * 3 + j) as u16; v.tipo = t; v.ip = ip.to_string(); if v.ip.starts_with('f') { v.ip += &format!("{i}"); } else { v.ip = format!("172.20.9.{}", i + 1); } c.dn42.vecinos.push(v); } }
        c.bgp = Bgp { activo: true, asn: 3333, id: "203.0.113.9".into(), prefijos: vec!["45.99.0.0/24".into(), "2a0c::/32".into()], ..Default::default() };
        for (i, t) in [Tipo::Upstream, Tipo::Peer, Tipo::Downstream, Tipo::Routeserver, Tipo::Rsclient, Tipo::Ibgp].into_iter().enumerate() { let reg = matches!(t, Tipo::Downstream | Tipo::Rsclient); c.bgp.vecinos.push(Vecino { activo: true, nombre: format!("n{i}"), asn: if t == Tipo::Ibgp { 3333 } else { 3340 + i as u32 }, ip: format!("203.0.113.{}", i + 10), tipo: t, privado: reg, ..Default::default() }); }
        c.bgp.vecinos.push(Vecino { activo: true, nombre: "gre".into(), asn: 209735, tunel: TunBgp::Gre, remoto: "62.164.141.10".into(), ip: "10.183.186.1".into(), mia: "10.183.186.2/30".into(), ip6: "fd:29dd::1".into(), mia6: "fd:29dd::2".into(), ..Default::default() });
        assert!(yml(&c).contains("table: 179"));
        check(&c).unwrap(); for v in ["4", "6"] { std::fs::write(d.join(format!("roa{v}.conf")), "").unwrap(); }
        std::fs::write(d.join("dn42.conf"), crate::dn42::bird(&c).replace(&format!("{VAR}/dn42/"), &format!("{p}/"))).unwrap();
        std::fs::write(d.join("a.yml"), yml(&c).replace("bird-binary: bird", &format!("bird-binary: {bird}")).replace(&format!("{VAR}/pathvector/"), &format!("{p}/")).replace(RUN, &p.to_string())).unwrap();
        let o = Command::new(pv).args(["-c", &format!("{p}/a.yml"), "generate", "-n"]).output().unwrap(); assert!(o.status.success(), "{}\n{}", String::from_utf8_lossy(&o.stderr), String::from_utf8_lossy(&o.stdout)); std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn sesiones() {
        let v = parse("BIRD 2.20 ready.\nName       Proto      Table      State  Since         Info\nkernel4    Kernel     master4    up     10:00:00.000\n  Routes:         3 imported, 9 exported, 0 preferred\nOPERADOR_AS65510_v4 BGP ---      up     10:01:02.000  Established\n  Description:    Operador\n  BGP state:          Established\n    Neighbor address: 203.0.113.1\n    Neighbor AS:      65510\n  Channel ipv4\n    Routes:         12 imported, 1 exported, 11 preferred\nOTRO BGP --- start 10:00:00 Connect\n");
        assert_eq!(v.len(), 2); assert_eq!((v[0].nombre.as_str(), v[0].arriba, v[0].recibidas, v[0].anunciadas, v[0].ip.as_str()), ("Operador", true, 12, 1, "203.0.113.1")); assert!(!v[1].arriba);
    }
}
#[cfg(test)]
mod prueba_aviso {
    use super::*;
    #[test]
    fn lagrange() {
        let u = "f6a92eea-391c-4507-a7d6-b6e180c4f690"; assert_eq!(aviso_id(u), u); assert_eq!(aviso_id(&format!("https://lagrange.cloud/console/tunnel/{}/view", u.to_uppercase())), u); assert_eq!(aviso_id("nada"), "");
        let mut c = crate::conf::Conf::default(); c.wifi.clave = "una clave larga".into(); c.bgp.activo = true; c.bgp.asn = 219315; c.bgp.id = "10.183.186.2".into(); c.bgp.prefijos = vec!["2a06:9801:7d5::/48".into()];
        c.bgp.vecinos.push(Vecino { activo: true, nombre: "lagrange".into(), asn: 209735, ip: "10.183.186.1".into(), ip6: "fd:29dd::1".into(), mia: "10.183.186.2/30".into(), mia6: "fd:29dd::2/64".into(), tunel: TunBgp::Gre, remoto: "62.164.141.10".into(), aviso: AvisoIp::Lagrange, aviso_id: u.into(), aviso_token: "abc/DEF+123==".into(), ..Default::default() });
        check(&c).unwrap();
        let bad = |f: &dyn Fn(&mut Vecino)| { let mut d = c.clone(); f(&mut d.bgp.vecinos[0]); assert!(check(&d).is_err()); };
        bad(&|v| v.local = "198.51.100.97".into()); bad(&|v| v.aviso_token.clear()); bad(&|v| v.aviso_id = "x".into()); bad(&|v| v.tunel = TunBgp::Wireguard);
    }
    #[test]
    #[ignore]
    fn lagrange_http() {
        let v = Vecino { aviso_id: "f6a92eea-391c-4507-a7d6-b6e180c4f690".into(), aviso_token: "abc/DEF+123==".into(), ..Default::default() }; let ip: Ipv4Addr = "198.51.100.50".parse().unwrap();
        assert_eq!(avisa(&v, 219315, ip), Ok(true)); assert_eq!(avisa(&v, 219315, ip), Ok(false));
        let mut w = v.clone(); w.aviso_token = "otro".into(); assert!(avisa(&w, 219315, "198.51.100.51".parse().unwrap()).unwrap_err().contains("caducado"));
    }
}

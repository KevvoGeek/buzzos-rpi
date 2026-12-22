//! DN42: red de aficionados al enrutamiento, con sus propias direcciones, números de AS y DNS (https://dn42.dev).
//! Va aparte de internet a propósito: sus rutas viven en otra tabla del kernel (42) y en otras tablas de BIRD, así que ni sus
//! rutas salen hacia internet ni las de internet llegan a DN42. Con cada vecino hay un túnel WireGuard «d42-NOMBRE».
use crate::{apply::{has, log, sh, RUN, VAR}, conf::*};
use std::{fmt::Write, io::Write as _, net::IpAddr, path::Path, process::{Command, Stdio}, time::{Duration, SystemTime}};

pub const TABLE: &str = "42";
const DNS: [&str; 2] = ["172.20.0.53", "fd42:d42:d42:54::1"];
/// Lo único que se acepta y se anuncia (https://dn42.dev/howto/Bird2)
const NETS4: &str = "172.20.0.0/14{21,29}, 172.20.0.0/24{28,32}, 172.21.0.0/24{28,32}, 172.22.0.0/24{28,32}, 172.23.0.0/24{28,32}, 172.31.0.0/16+, 10.100.0.0/14+, 10.127.0.0/16+, 10.0.0.0/8{15,24}";
const NETS6: &str = "fd00::/8{44,64}";
pub fn link(n: &str) -> String { format!("d42-{n}") }
fn dir() -> String { format!("{VAR}/dn42") }
fn first6(p: &str) -> String { p.split('/').next().and_then(|a| a.parse::<std::net::Ipv6Addr>().ok()).map(|a| std::net::Ipv6Addr::from(u128::from(a) | 1).to_string()).unwrap_or_default() }

/// Lo que se escribe a mano: sin espacios, y «172.23.38.1/26» (la IP del router con su máscara) vale como la red 172.23.38.0/26
pub fn tidy(c: &mut Conf) {
    let d = &mut c.dn42;
    for s in [&mut d.ip, &mut d.prefijo4, &mut d.prefijo6] { *s = s.trim().into(); }
    for v in &mut d.vecinos { for s in [&mut v.nombre, &mut v.punto, &mut v.publica, &mut v.ip, &mut v.mia] { *s = s.trim().into(); } }
    let net = |p: &str| -> Option<(String, IpAddr)> { let (a, l) = p.split_once('/')?; let l: u8 = l.parse().ok()?; match a.parse::<IpAddr>().ok()? {
        IpAddr::V4(i) if l <= 32 => Some((format!("{}/{l}", std::net::Ipv4Addr::from(u32::from(i) & u32::MAX.checked_shl(32 - l as u32).unwrap_or(0))), IpAddr::V4(i))),
        IpAddr::V6(i) if l <= 128 => Some((format!("{}/{l}", std::net::Ipv6Addr::from(u128::from(i) & u128::MAX.checked_shl(128 - l as u32).unwrap_or(0))), IpAddr::V6(i))), _ => None } };
    if let Some((n, a)) = net(&d.prefijo4) { if n != d.prefijo4 { if d.ip.is_empty() { d.ip = a.to_string(); } d.prefijo4 = n; } }
    if let Some((n, _)) = net(&d.prefijo6) { d.prefijo6 = n; }
    // la casa pasa a la red de DN42: el router con su IP de DN42 y el reparto dentro de la red. Las IP fijas de otra red se olvidan
    if d.activo && d.red_casa { if let Some((IpAddr::V4(n), l)) = cidr(&d.prefijo4) { if ip4(&d.ip).is_some() && (24..=29).contains(&l) && (c.lan.ip != d.ip || c.lan.mascara != l) {
        let (b, r) = (n.octets()[3], ip4(&d.ip).map_or(0, |i| i.octets()[3])); let e = (b as u16 + (1u16 << (32 - l)) - 1) as u8;
        c.lan.ip = d.ip.clone(); c.lan.mascara = l; (c.lan.desde, c.lan.hasta) = if r <= b + 1 { (r + 1, e - 1) } else { (b + 1, r - 1) };
       
    } } }
    // al dejar de usarla, la casa vuelve a la red de fábrica
    else if c.lan_net() == c.dn42.prefijo4 { let f = Lan::default(); (c.lan.ip, c.lan.mascara, c.lan.desde, c.lan.hasta) = (f.ip, f.mascara, f.desde, f.hasta); }
}
pub fn check(c: &Conf) -> Result<(), String> {
    let d = &c.dn42; let no = |b: bool, m: String| if b { Ok(()) } else { Err(m) }; if !d.activo { return Ok(()); }
    let in20 = |a: IpAddr| matches!(a, IpAddr::V4(i) if i.octets()[0] == 172 && (20..=23).contains(&i.octets()[1])); let fd = |a: IpAddr| matches!(a, IpAddr::V6(i) if i.octets()[0] == 0xfd);
    no(d.asn > 0, "Falta tu número de AS de DN42 (4242420000 a 4242423999)".into())?;
    let (n, l) = cidr(&d.prefijo4).filter(|(a, l)| in20(*a) && (21..=29).contains(l)).ok_or("Tu red IPv4 de DN42 es como 172.20.1.0/27")?;
    let ip = ip4(&d.ip).filter(|i| matches!(n, IpAddr::V4(b) if u32::from(*i) >> (32 - l) == u32::from(b) >> (32 - l))).ok_or("La IP del router en DN42 tiene que estar dentro de tu red")?;
    if d.red_casa { no(c.lan.ip == d.ip && c.lan_net() == d.prefijo4, "La red de casa tiene que ser la de DN42".into())?; } else { no(ip4(&c.lan.ip).is_some_and(|x| x.octets()[..3] != ip.octets()[..3]), "La red de casa y la de DN42 no pueden ser la misma".into())?; }
    no(d.prefijo6.is_empty() || cidr(&d.prefijo6).is_some_and(|(a, l)| fd(a) && (44..=64).contains(&l)), "Tu red IPv6 de DN42 es como fd12:3456:789a::/48".into())?;
    for (i, v) in d.vecinos.iter().enumerate() {
        let o = &d.vecinos[..i]; let q = &v.nombre;
        no(!q.is_empty() && q.len() <= 11 && q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), format!("El nombre «{q}» lleva hasta 11 letras minúsculas o números"))?;
        no(v.asn > 0, format!("Falta el AS de «{q}»"))?;
        no(wgkey(&v.publica), format!("La clave pública de «{q}» no es de WireGuard"))?;
        // el router siempre llama al vecino (cliente): funciona detrás de NAT y CGNAT y no abre puertos
        no(!v.punto.is_empty(), format!("Falta el servidor de «{q}»: ejemplo.net:20001"))?;
        no(endpoint(&v.punto), format!("La dirección de «{q}» va con su puerto: ejemplo.net:51820"))?;
        let a: IpAddr = v.ip.parse().map_err(|_| format!("La IP de «{q}» dentro del túnel no es válida"))?;
        no(in20(a) || fd(a) || v.ip.starts_with("fe80:"), format!("La IP de «{q}» tiene que ser de DN42 o empezar por fe80::"))?;
        no(!v.ip.starts_with("fe80:") || (v.mia.starts_with("fe80:") && v.mia.parse::<IpAddr>().is_ok() && v.mia != v.ip), format!("Con «{q}» hace falta también tu dirección fe80:: del túnel, distinta de la suya"))?;
        no(!o.iter().any(|x| x.nombre == v.nombre), format!("El nombre «{q}» ya lo usa otro vecino"))?;
    }
    Ok(())
}
pub fn wgkey(s: &str) -> bool { s.len() == 44 && s.ends_with('=') && s[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') }
pub fn endpoint(s: &str) -> bool {
    let Some((h, p)) = s.rsplit_once(':') else { return false }; if !p.parse::<u16>().is_ok_and(|p| p > 0) { return false; }
    match h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) { Some(h) => h.parse::<std::net::Ipv6Addr>().is_ok(), None => h.len() <= 253 && h.split('.').all(host) }
}

/// La parte de DN42 de la configuración de BIRD
pub fn bird(c: &Conf) -> String {
    let d = &c.dn42; let dir = dir();
    let mut s = format!("# DN42 — escrito por brouter: los cambios se hacen en la web\nroa4 table dn42r4;\nroa6 table dn42r6;\nipv4 table dn42v4;\nipv6 table dn42v6;\nprotocol static x42_roa4 {{ roa4 {{ table dn42r4; }};\ninclude \"{dir}/roa4.conf\";\n}}\nprotocol static x42_roa6 {{ roa6 {{ table dn42r6; }};\ninclude \"{dir}/roa6.conf\";\n}}\n");
    let ip6 = first6(&d.prefijo6);
    let _ = write!(s, "protocol static x42_mio4 {{ ipv4 {{ table dn42v4; }}; route {} unreachable; }}\n", d.prefijo4);
    if !ip6.is_empty() { let _ = write!(s, "protocol static x42_mio6 {{ ipv6 {{ table dn42v6; }}; route {} unreachable; }}\n", d.prefijo6); }
    for (v, src, on) in [("4", &d.ip, true), ("6", &ip6, !ip6.is_empty())] { let src = if on { format!("krt_prefsrc = {src}; ") } else { String::new() }; let _ = write!(s, "protocol kernel x42_k{v} {{ kernel table {TABLE}; scan time 20; ipv{v} {{ table dn42v{v}; import none; export filter {{ if source = RTS_STATIC then reject; {src}accept; }}; }}; }}\n"); }
    // solo direcciones de DN42, nunca las mías, y firmadas en el registro por quien las anuncia
    for (v, nets, mine) in [("4", NETS4, d.prefijo4.as_str()), ("6", NETS6, d.prefijo6.as_str())] {
        let own = if mine.is_empty() { String::new() } else { format!("    if net ~ [ {mine}+ ] then reject;\n") };
        // cada ruta se marca al entrar: 1, de un downstream mío; 2, de cualquier otro
        for (k, n) in [("d", 1), ("o", 2)] { let _ = write!(s, "filter x42_entra{v}{k} {{\n    if ! (net ~ [ {nets} ]) then reject;\n{own}    if roa_check(dn42r{v}, net, bgp_path.last) != ROA_VALID then reject;\n    bgp_large_community.delete([({me}, *, *)]);\n    bgp_large_community.add(({me}, 0, {n}));\n{pref}    accept;\n}}\n", me = d.asn, pref = if n == 1 { "    bgp_local_pref = 200;\n" } else { "" }); }
        // «todo» o solo lo mío y lo de mis downstream
        let _ = write!(s, "filter x42_todo{v} {{ if net ~ [ {nets} ] && source ~ [ RTS_STATIC, RTS_BGP ] then accept; reject; }}\nfilter x42_solo{v} {{ if net ~ [ {nets} ] && (source = RTS_STATIC || (source = RTS_BGP && ({me}, 0, 1) ~ bgp_large_community)) then accept; reject; }}\n", me = d.asn);
    }
    for v in d.vecinos.iter().filter(|v| v.activo) {
        let k = if v.tipo == Tipo42::Downstream { "d" } else { "o" }; let o = if matches!(v.tipo, Tipo42::Completo | Tipo42::Downstream) { "todo" } else { "solo" };
        let v6 = v.ip.contains(':'); let lim = "import limit 9000 action block;";
        let ch = |f: &str, extra: &str| format!("    ipv{f} {{ table dn42v{f}; {extra}import filter x42_entra{f}{k}; export filter x42_{o}{f}; {lim} }};\n");
        let _ = write!(s, "protocol bgp dn42_{n} {{\n    local {src}as {me};\n    neighbor {ip}{on} as {asn};\n    path metric 1;\n    graceful restart on;\n    enforce first as {fa};\n{a}{b}}}\n",
            fa = if v.tipo == Tipo42::Routeserver { "off" } else { "on" }, n = v.nombre, src = if v.ip.starts_with("fe80:") { format!("{} ", v.mia) } else if v6 { if ip6.is_empty() { String::new() } else { format!("{ip6} ") } } else { format!("{} ", d.ip) }, me = d.asn, ip = v.ip, on = if v.ip.starts_with("fe80:") { format!("%'{}'", link(&v.nombre)) } else { String::new() }, asn = v.asn,
            a = if v6 { ch("4", "extended next hop on; ") } else { ch("4", "") }, b = if v6 { ch("6", "") } else { String::new() });
    }
    s
}

/// WireGuard: clave del router, creada la primera vez
pub fn key() -> Result<String, String> {
    let f = format!("{}/clave", dir()); if let Ok(k) = std::fs::read_to_string(&f) { if wgkey(k.trim()) { return Ok(k.trim().into()); } }
    let k = sh(&["wg", "genkey"])?; crate::write(Path::new(&f), &k, 0o600)?; Ok(k.trim().into())
}
pub fn public() -> String { let f = || -> Option<String> { let k = key().ok()?; let mut p = Command::new("wg").arg("pubkey").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?; p.stdin.take()?.write_all(k.as_bytes()).ok()?; Some(String::from_utf8_lossy(&p.wait_with_output().ok()?.stdout).trim().to_string()) }; if std::fs::create_dir_all(dir()).is_err() { return String::new(); } f().unwrap_or_default() }

/// Túneles, direcciones y reglas de encaminamiento. Se puede repetir: solo toca lo que cambia
pub fn links(c: &Conf, tidy: bool) -> Result<(), String> {
    let d = &c.dn42; let on = d.activo; let live: Vec<_> = d.vecinos.iter().filter(|v| on && v.activo).collect();
    if tidy {
        for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with("d42-") && !live.iter().any(|v| link(&v.nombre) == n) || n == "dn42" && !on { let _ = sh(&["ip", "link", "del", &n]); } }
        // antes que DN42 va lo que el router ya conoce mejor (la casa…); la salida a internet, después
        for f in ["-4", "-6"] { for p in ["4199", "4200"] { while sh(&["ip", f, "rule", "del", "pref", p]).is_ok() {} } if on { sh(&["ip", f, "rule", "add", "pref", "4199", "lookup", "main", "suppress_prefixlength", "0"])?; sh(&["ip", f, "rule", "add", "pref", "4200", "lookup", TABLE])?; } }
    }
    // la IPv6 de DN42 en casa: se apunta cuál se puso para retirar esa y no otra
    let casa6 = format!("{RUN}/dn42-casa6"); let want6 = if on && d.red_casa && !d.prefijo6.is_empty() { format!("{}/64", first6(&d.prefijo6)) } else { String::new() };
    if tidy { if let Ok(old) = std::fs::read_to_string(&casa6) { if old.trim() != want6 { let _ = sh(&["ip", "-6", "addr", "del", old.trim(), "dev", "br0"]); let _ = std::fs::remove_file(&casa6); } } }
    if !on { return Ok(()); }
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    if !has("dn42") { sh(&["ip", "link", "add", "dn42", "type", "dummy"])?; } sh(&["ip", "link", "set", "dn42", "up"])?;
    if tidy { let _ = sh(&["ip", "addr", "flush", "dev", "dn42", "scope", "global"]); let a = first6(&d.prefijo6);
        // con la casa en DN42 las direcciones del router están en br0 (la IPv4 ya la pone la red de casa)
        if d.red_casa { if !want6.is_empty() { sh(&["ip", "-6", "addr", "replace", &want6, "dev", "br0", "nodad"])?; crate::write(Path::new(&casa6), &want6, 0o644)?; } }
        else { sh(&["ip", "addr", "add", &format!("{}/32", d.ip), "dev", "dn42"])?; if !a.is_empty() { sh(&["ip", "-6", "addr", "add", &format!("{a}/128"), "dev", "dn42", "nodad"])?; } } }
    let k = key()?;
    for v in live {
        // de antes, cuando el vecino podía llamar él: sin su servidor no hay túnel (la web lo pide al guardar)
        if v.punto.is_empty() { if tidy { log(format!("DN42: falta el servidor de «{}»", v.nombre)); } continue; }
        let n = link(&v.nombre); let new = !has(&n); if new { sh(&["ip", "link", "add", &n, "mtu", "1420", "type", "wireguard"])?; }
        let t = format!("[Interface]\nPrivateKey = {k}\n[Peer]\nPublicKey = {}\nAllowedIPs = 172.20.0.0/14, 172.31.0.0/16, 10.0.0.0/8, fd00::/8, fe80::/64\nEndpoint = {}\nPersistentKeepalive = 25\n", v.publica, v.punto);
        let f = format!("{RUN}/{n}.conf"); let same = !new && std::fs::read_to_string(&f).ok().as_deref() == Some(&t);
        if !same {
            // sin internet todavía no se puede traducir el nombre del vecino: se reintenta en el repaso
            let tmp = format!("{f}.nuevo"); crate::write(Path::new(&tmp), &t, 0o600)?; let r = Command::new("timeout").args(["4", "wg", "setconf", &n, &tmp]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
            if r.status.success() { let _ = std::fs::rename(&tmp, &f); } else if tidy { log(format!("túnel {n}: {}", String::from_utf8_lossy(&r.stderr).trim())); }
        }
        if new || tidy {
            let _ = sh(&["ip", "addr", "flush", "dev", &n]);
            if !v.mia.is_empty() { sh(&["ip", "-6", "addr", "add", &format!("{}/64", v.mia), "dev", &n, "nodad"])?; }
            sh(&["ip", "link", "set", &n, "up"])?;
            if !v.ip.starts_with("fe80:") { sh(&["ip", "route", "replace", &v.ip, "dev", &n, "proto", "78"])?; }
        }
    }
    Ok(())
}

/// Deja solo líneas «route RED max N as ASN;»: lo que llega de fuera nunca entra tal cual en BIRD
fn clean(t: &str, v6: bool) -> String {
    t.lines().filter_map(|l| { let w: Vec<_> = l.trim().strip_suffix(';')?.split(' ').collect(); let ["route", n, "max", m, "as", a] = w[..] else { return None }; let (ip, len) = cidr(n)?; let (m, a): (u8, u32) = (m.parse().ok()?, a.parse().ok()?); (ip.is_ipv6() == v6 && m >= len && m <= if v6 { 128 } else { 32 }).then(|| format!("route {n} max {m} as {a};\n")) }).collect()
}
/// Quién puede anunciar cada red, según el registro. Sin esta lista no se acepta ninguna ruta. Devuelve si ha cambiado
pub fn roa() -> bool {
    let mut new = false;
    for (v, v6) in [("4", false), ("6", true)] {
        let f = format!("{}/roa{v}.conf", dir()); let have = std::fs::metadata(&f).ok().filter(|m| m.len() > 0).and_then(|m| m.modified().ok()); if have.and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d < Duration::from_secs(3600)) { continue; }
        let Ok(o) = Command::new("curl").args(["-fsS", "-m", "40", "--max-filesize", "20000000", "--proto", "=https", &format!("https://dn42.burble.com/roa/dn42_roa_bird2_{v}.conf")]).stdin(Stdio::null()).output() else { continue };
        let t = clean(&String::from_utf8_lossy(&o.stdout), v6); if !o.status.success() || t.lines().count() < 100 { continue; }
        new |= crate::write(Path::new(&f), &t, 0o644).is_ok();
    }
    new
}
pub fn files() -> Result<(), String> { std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?; for v in ["4", "6"] { let f = format!("{}/roa{v}.conf", dir()); if !Path::new(&f).exists() { crate::write(Path::new(&f), "", 0o644)?; } } Ok(()) }

/// Reglas del cortafuegos: (entrada, reenvío antes de mirar conexiones, reenvío, salida con NAT)
pub fn nft(c: &Conf) -> [String; 4] {
    let d = &c.dn42; if !d.activo { return Default::default(); } let wan = c.wan_if();
    // los túneles los abre el router: la respuesta del vecino entra como conexión ya establecida
    let e = "    iifname \"d42-*\" tcp dport 179 accept\n    iifname \"d42-*\" icmp type echo-request accept\n    iifname \"d42-*\" icmpv6 type echo-request accept\n".to_string();
    // de paso entre vecinos: la vuelta puede ir por otro túnel, así que no se exige haber visto la conexión empezar
    let pre = "    iifname \"d42-*\" oifname \"d42-*\" accept\n".into();
    let f = format!("{}    oifname \"{wan}\" ip daddr 172.20.0.0/14 reject\n    oifname \"{wan}\" ip6 daddr fd00::/8 reject\n", if d.casa || d.red_casa { "    iifname { \"br0\", \"wgcasa\" } oifname \"d42-*\" accept\n" } else { "" });
    let ip6 = first6(&d.prefijo6); let mut n = format!("    oifname \"d42-*\" ip saddr != {{ 172.20.0.0/14, 10.0.0.0/8, 172.31.0.0/16 }} snat ip to {}\n{}    iifname \"wgcasa\" oifname \"d42-*\" ip saddr {} snat ip to {}\n", d.ip, if d.red_casa { String::new() } else { format!("    iifname \"br0\" oifname \"d42-*\" ip saddr {} snat ip to {}\n", c.lan_net(), d.ip) }, c.vpn.wg.red, d.ip);
    if !ip6.is_empty() { let _ = writeln!(n, "    iifname {{ \"br0\", \"wgcasa\" }} oifname \"d42-*\" ip6 saddr != {} snat ip6 to {ip6}", d.prefijo6); }
    [e, pre, f, n]
}
/// Los nombres .dn42 los contestan los servidores de DN42
pub fn unbound(c: &Conf) -> [String; 2] {
    if !c.dn42.activo || !c.dn42.dns { return Default::default(); }
    let rev: Vec<String> = (20..24).map(|n| format!("{n}.172.in-addr.arpa.")).chain(["d.f.ip6.arpa.".into()]).collect();
    let mut a = "    private-domain: \"dn42\"\n    domain-insecure: \"dn42\"\n".to_string(); for r in &rev { let _ = write!(a, "    local-zone: \"{r}\" nodefault\n    domain-insecure: \"{r}\"\n"); }
    let mut b = String::new(); for z in ["dn42.".to_string()].iter().chain(&rev) { let _ = write!(b, "forward-zone:\n    name: \"{z}\"\n"); for s in DNS { let _ = writeln!(b, "    forward-addr: {s}"); } } [a, b]
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample() -> Conf {
        let mut c = Conf::default(); c.wifi.clave = "una clave larga".into(); let k = "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=".to_string();
        c.dn42 = Dn42 { activo: true, asn: 4242420001, ip: "172.20.1.1".into(), prefijo4: "172.20.1.0/27".into(), prefijo6: "fd12:3456:789a::/48".into(), vecinos: vec![Par42 { activo: true, nombre: "uno".into(), asn: 4242420002, punto: "uno.ejemplo.net:20001".into(), puerto: 20002, publica: k, ip: "fe80::2".into(), mia: "fe80::1".into(), ..Default::default() }], ..Default::default() }; c
    }
    #[test]
    fn comprobar() {
        let c = sample(); check(&c).unwrap(); let b = bird(&c); assert!(b.contains("neighbor fe80::2%'d42-uno' as 4242420002") && b.contains("extended next hop on"));
        let bad = |f: &dyn Fn(&mut Dn42)| { let mut c = sample(); f(&mut c.dn42); assert!(check(&c).is_err(), "{:?}", c.dn42); };
        let mut t = sample(); t.dn42.prefijo4 = " 172.23.38.1/26 ".into(); t.dn42.ip.clear(); t.dn42.prefijo6 = "fd12:3456:789a::1/48".into(); tidy(&mut t); assert_eq!((t.dn42.prefijo4.as_str(), t.dn42.ip.as_str(), t.dn42.prefijo6.as_str()), ("172.23.38.0/26", "172.23.38.1", "fd12:3456:789a::/48")); check(&t).unwrap();
        let b = bird(&t); assert!(b.contains("ipv4 { table dn42v4; extended next hop on;") && b.contains("ipv6 { table dn42v6;") && b.matches("protocol bgp dn42_uno").count() == 1, "una sola sesión MP-BGP por IPv6");
        // la casa en la red de DN42
        let mut h = sample(); h.dn42.red_casa = true; h.equipos.push(Equipo { mac: "aa:bb:cc:dd:ee:01".into(), ip: "192.168.77.20".into(), ..Default::default() }); let old = h.lan.clone(); tidy(&mut h); renumber(&old, &mut h); check(&h).unwrap();
        assert_eq!((h.lan.ip.as_str(), h.lan_net().as_str(), h.lan.desde, h.lan.hasta, h.equipos[0].ip.as_str()), ("172.20.1.1", "172.20.1.0/27", 2, 30, "172.20.1.20"));
        let [_, _, f, n] = nft(&h); assert!(f.contains("iifname { \"br0\", \"wgcasa\" } oifname \"d42-*\" accept") && !n.contains("iifname \"br0\" oifname \"d42-*\" ip saddr"), "sin NAT para la casa: {n}");
        h.dn42.red_casa = false; tidy(&mut h); check(&h).unwrap(); assert_eq!(h.lan_net(), "192.168.77.0/24");
        bad(&|d| d.ip = "172.20.1.40".into()); bad(&|d| d.prefijo4 = "192.168.1.0/27".into()); bad(&|d| d.prefijo6 = "2001:db8::/48".into()); bad(&|d| d.vecinos[0].punto = "x y:1".into()); bad(&|d| d.vecinos[0].punto = "sin-puerto".into()); bad(&|d| d.vecinos[0].punto.clear());
        bad(&|d| d.vecinos[0].nombre = "a\nb".into()); bad(&|d| d.vecinos[0].publica = "corta".into()); bad(&|d| d.vecinos[0].mia.clear()); bad(&|d| d.vecinos[0].ip = "8.8.8.8".into()); bad(&|d| d.vecinos.push(d.vecinos[0].clone()));
    }
    #[test]
    fn lista_roa() { assert_eq!(clean("# x\nroute 172.20.0.0/24 max 28 as 4242420001;\nroute 172.20.0.0/24 max 28 as 1; }\nprotocol pipe {}\nroute fd00::/48 max 64 as 5;\nroute 172.20.0.0/24 max 99 as 1;\n", false), "route 172.20.0.0/24 max 28 as 4242420001;\n"); }
}
#[cfg(test)]
mod prueba_casa {
    use super::*;
    /// Encender y apagar «la casa es mi red de DN42» con equipos de IP fija y puertos abiertos
    #[test]
    fn ida_y_vuelta() {
        let mut c = tests::sample(); c.dn42.prefijo4 = "172.23.38.0/26".into(); c.dn42.ip = "172.23.38.1".into();
        c.equipos = vec![Equipo { mac: "02:00:00:00:00:29".into(), ip: "192.168.77.29".into(), ..Default::default() }, Equipo { mac: "02:00:00:00:00:99".into(), ip: "192.168.77.200".into(), ..Default::default() }];
        c.abrir = vec![Abrir { activo: true, nombre: "web".into(), proto: Proto::Tcp, puertos: "443".into(), destino: "192.168.77.29".into(), puerto: 0 }]; check(&c).unwrap();
        let go = |c: &Conf, f: &dyn Fn(&mut Conf)| { let old = c.lan.clone(); let mut n = c.clone(); f(&mut n); tidy(&mut n); crate::bgp::tidy(&mut n); renumber(&old, &mut n); check(&n).map(|_| n) };
        let d = go(&c, &|n| n.dn42.red_casa = true).unwrap(); assert_eq!((d.lan.ip.as_str(), d.equipos[0].ip.as_str(), d.equipos[1].ip.as_str(), d.abrir[0].destino.as_str()), ("172.23.38.1", "172.23.38.29", "", "172.23.38.29"));
        let e = go(&d, &|n| n.dn42.red_casa = false).unwrap(); assert_eq!((e.lan.ip.as_str(), e.equipos[0].ip.as_str(), e.abrir[0].destino.as_str()), ("192.168.77.1", "192.168.77.29", "192.168.77.29"));
        let f = go(&d, &|n| n.dn42.activo = false).unwrap(); assert_eq!(f.equipos[0].ip, "192.168.77.29");
        let g = go(&c, &|n| { n.lan.ip = "10.0.0.1".into(); }).unwrap(); assert_eq!(g.equipos[1].ip, "10.0.0.200");
    }
}

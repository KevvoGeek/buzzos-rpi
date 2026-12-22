//! VPN para entrar en casa (WireGuard y OpenVPN) y túneles entre redes (GRE, GRETAP y VXLAN).
//! Las claves privadas de los móviles y portátiles se crean aquí, se enseñan una vez y no se guardan.
use crate::{apply::{has, log, sh, Prog, RUN, VAR}, conf::*};
use rcgen::*;
use std::{collections::BTreeMap, fmt::Write, io::Write as _, net::IpAddr, path::Path, process::{Command, Stdio}};
use time::OffsetDateTime;

const WG: &str = "wgcasa";
const OV: &str = "ovpn0";
fn dir() -> String { format!("{VAR}/vpn") }
pub fn tun(n: &str) -> String { format!("tun-{n}") }
/// Dirección número `n` de una red /24
fn at(net: &str, n: u8) -> String { let o = net.split('/').next().and_then(ip4).unwrap_or(std::net::Ipv4Addr::UNSPECIFIED).octets(); format!("{}.{}.{}.{n}", o[0], o[1], o[2]) }
fn at6(net: &str, n: u8) -> String { net.split('/').next().and_then(|a| a.parse::<std::net::Ipv6Addr>().ok()).map(|a| std::net::Ipv6Addr::from(u128::from(a) | n as u128).to_string()).unwrap_or_default() }
fn wgkey(s: &str) -> bool { s.len() == 44 && s.ends_with('=') && s[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') }

pub fn check(c: &Conf) -> Result<(), String> {
    let no = |b: bool, m: String| if b { Ok(()) } else { Err(m) }; let v = &c.vpn;
    no(v.wg.clientes.len() <= 200 && v.ovpn.clientes.len() <= 200 && c.tuneles.len() <= 50, "Hay demasiadas entradas".into())?;
    no(v.servidor.is_empty() || v.servidor.parse::<IpAddr>().is_ok() || (v.servidor.len() <= 253 && v.servidor.split('.').all(host)), "La dirección pública es un nombre o una IP, sin puerto".into())?;
    let mut nets = vec![c.lan_net()];
    for (on, n, what) in [(v.wg.activo, &v.wg.red, "WireGuard"), (v.ovpn.activo, &v.ovpn.red, "OpenVPN")] { if !on { continue; }
        no(cidr(n).is_some_and(|(a, l)| l == 24 && matches!(a, IpAddr::V4(i) if i.is_private())), format!("La red de {what} es privada y acaba en .0/24, por ejemplo 10.77.0.0/24"))?; no(!nets.contains(n), format!("La red de {what} ya se usa en otro sitio"))?; nets.push(n.clone()); }
    for p in [v.wg.puerto, v.ovpn.puerto] { no(p >= 1024, "El puerto de la VPN tiene que ser 1024 o más".into())?; }
    no(!(v.wg.activo && v.ovpn.activo && !v.ovpn.tcp && v.wg.puerto == v.ovpn.puerto), "WireGuard y OpenVPN no pueden usar el mismo puerto".into())?;
    if v.wg.activo { no(!c.dn42.activo || !c.dn42.vecinos.iter().any(|x| x.puerto == v.wg.puerto), "Ese puerto ya lo usa un vecino de DN42".into())?; }
    for (i, k) in v.wg.clientes.iter().enumerate() { let o = &v.wg.clientes[..i];
        no(host(&k.nombre), format!("El nombre «{}» solo puede llevar letras, números y guiones", k.nombre))?; no(wgkey(&k.publica), format!("La clave pública de «{}» no es de WireGuard", k.nombre))?; no((2..=254).contains(&k.numero), "Dirección de VPN no válida".into())?;
        no(!o.iter().any(|x| x.nombre == k.nombre || x.numero == k.numero || x.publica == k.publica), format!("«{}» está repetido", k.nombre))?; }
    for (i, k) in v.ovpn.clientes.iter().enumerate() { no(host(&k.nombre), format!("El nombre «{}» solo puede llevar letras, números y guiones", k.nombre))?; no(!v.ovpn.clientes[..i].iter().any(|x| x.nombre == k.nombre), format!("«{}» está repetido", k.nombre))?; }
    for (i, t) in c.tuneles.iter().enumerate() { let q = &t.nombre; let o = &c.tuneles[..i];
        no(!q.is_empty() && q.len() <= 11 && q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), format!("El nombre «{q}» lleva hasta 11 letras minúsculas o números"))?;
        let r: IpAddr = t.remoto.parse().map_err(|_| format!("Falta la IP del otro extremo de «{q}»"))?;
        no(t.local.is_empty() || t.local.parse::<IpAddr>().is_ok_and(|l| l.is_ipv4() == r.is_ipv4()), format!("La IP de este lado de «{q}» no es válida"))?;
        no(t.tipo != TipoTun::Vxlan || (1..1 << 24).contains(&t.clave), format!("VXLAN necesita un número de red (VNI) en «{q}»"))?;
        no(t.tipo != TipoTun::Vxlan || t.puerto > 0, format!("Falta el puerto de «{q}»"))?;
        no(t.mtu == 0 || (1280..=9000).contains(&t.mtu), "El MTU va de 1280 a 9000 (0: automático)".into())?;
        no(!t.puente || t.tipo != TipoTun::Gre, "GRE no lleva Ethernet: para unirlo a la red de casa usa GRETAP o VXLAN".into())?;
        no(t.puente || t.ip.is_empty() || t.ip.split_once('/').is_some_and(|(a, n)| a.parse::<IpAddr>().is_ok_and(|a| n.parse::<u8>().is_ok_and(|n| n <= if a.is_ipv4() { 32 } else { 128 }))), format!("La dirección de «{q}» va con su longitud, por ejemplo 10.0.0.1/30"))?;
        for n in &t.redes { no(cidr(n).is_some_and(|c| c.1 > 0) && *n != c.lan_net(), format!("«{n}» no es una red válida para «{q}»"))?; }
        no(!o.iter().any(|x| x.nombre == t.nombre || (x.remoto == t.remoto && x.tipo == t.tipo && x.clave == t.clave)), format!("«{q}» está repetido"))?;
    }
    Ok(())
}

fn key() -> Result<String, String> { let f = format!("{}/wg.clave", dir()); if let Ok(k) = std::fs::read_to_string(&f) { if wgkey(k.trim()) { return Ok(k.trim().into()); } } std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?; let k = sh(&["wg", "genkey"])?; crate::write(Path::new(&f), &k, 0o600)?; Ok(k.trim().into()) }
fn public(k: &str) -> Result<String, String> { let mut p = Command::new("wg").arg("pubkey").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("wg: {e}"))?; p.stdin.take().unwrap().write_all(k.as_bytes()).map_err(|e| e.to_string())?; Ok(String::from_utf8_lossy(&p.wait_with_output().map_err(|e| e.to_string())?.stdout).trim().into()) }

fn server(c: &Conf, wan: &str) -> Result<String, String> { let s = if c.vpn.servidor.is_empty() && c.ddns.activo { c.ddns.nombre.clone() } else if c.vpn.servidor.is_empty() { wan.split('/').next().unwrap_or("").to_string() } else { c.vpn.servidor.clone() }; if s.is_empty() { Err("Falta la dirección pública del router".into()) } else { Ok(if s.contains(':') { format!("[{s}]") } else { s }) } }
/// Cliente nuevo de WireGuard: lo que se guarda y lo que se enseña una vez
pub fn new_wg(c: &Conf, name: &str, wan: &str) -> Result<(ClienteWg, String), String> {
    let w = &c.vpn.wg; let s = server(c, wan)?; let k = sh(&["wg", "genkey"])?.trim().to_string(); let numero = (2..=254u8).find(|n| !w.clientes.iter().any(|x| x.numero == *n)).ok_or("No quedan direcciones libres")?;
    let t = format!("[Interface]\nPrivateKey = {k}\nAddress = {}/32, {}/128\nDNS = {}\n\n[Peer]\nPublicKey = {}\nAllowedIPs = {}\nEndpoint = {s}:{}\nPersistentKeepalive = 25\n", at(&w.red, numero), at6(&w.red6, numero), c.lan.ip, public(&key()?)?, if w.todo { "0.0.0.0/0, ::/0".to_string() } else { format!("{}, {}{}", c.lan_net(), w.red, if c.dn42.activo && c.dn42.casa { ", 172.20.0.0/14, 172.31.0.0/16, 10.100.0.0/14, 10.127.0.0/16, fd00::/8" } else { "" }) }, w.puerto);
    Ok((ClienteWg { activo: true, nombre: name.into(), numero, publica: public(&k)? }, t))
}

// --- OpenVPN: autoridad propia, solo para esto
fn stamp(p: &mut CertificateParams, cn: &str) { let mut d = DistinguishedName::new(); d.push(DnType::CommonName, cn); p.distinguished_name = d; let now = OffsetDateTime::now_utc().unix_timestamp().max(1_797_811_200); let t = |s| OffsetDateTime::from_unix_timestamp(s).unwrap(); p.not_before = t(1_797_811_200 - 30 * 86400); p.not_after = t(now + 3650 * 86400); }
fn pki() -> Result<(), String> {
    let d = dir(); if Path::new(&format!("{d}/ov-ta.key")).exists() { return Ok(()); } std::fs::create_dir_all(&d).map_err(|e| e.to_string())?; let e = |x: rcgen::Error| x.to_string();
    let k = KeyPair::generate().map_err(e)?; let mut p = CertificateParams::default(); stamp(&mut p, "BuzzOS Router VPN"); p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0)); p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign]; let x = p.self_signed(&k).map_err(e)?;
    crate::write(Path::new(&format!("{d}/ov-ca.key")), &k.serialize_pem(), 0o600)?; crate::write(Path::new(&format!("{d}/ov-ca.crt")), &x.pem(), 0o644)?;
    let (c, k) = cert("router", true)?; crate::write(Path::new(&format!("{d}/ov-srv.crt")), &c, 0o644)?; crate::write(Path::new(&format!("{d}/ov-srv.key")), &k, 0o600)?;
    let ta = format!("{d}/ov-ta.key"); sh(&["openvpn", "--genkey", "secret", &ta])?; let _ = std::fs::set_permissions(&ta, std::os::unix::fs::PermissionsExt::from_mode(0o600)); Ok(())
}
fn cert(cn: &str, srv: bool) -> Result<(String, String), String> {
    let e = |x: rcgen::Error| x.to_string(); let rd = |f: &str| std::fs::read_to_string(format!("{}/{f}", dir())).map_err(|e| e.to_string());
    let ca = Issuer::from_ca_cert_pem(&rd("ov-ca.crt")?, KeyPair::from_pem(&rd("ov-ca.key")?).map_err(e)?).map_err(e)?; let k = KeyPair::generate().map_err(e)?; let mut p = CertificateParams::default(); stamp(&mut p, cn);
    p.use_authority_key_identifier_extension = true; p.key_usages = vec![KeyUsagePurpose::DigitalSignature]; p.extended_key_usages = vec![if srv { ExtendedKeyUsagePurpose::ServerAuth } else { ExtendedKeyUsagePurpose::ClientAuth }]; Ok((p.signed_by(&k, &ca).map_err(e)?.pem(), k.serialize_pem()))
}
pub fn new_ovpn(c: &Conf, name: &str, wan: &str) -> Result<String, String> {
    if !host(name) { return Err(format!("El nombre «{name}» solo puede llevar letras, números y guiones")); }
    let o = &c.vpn.ovpn; let s = server(c, wan)?; pki()?; let (crt, k) = cert(name, false)?; let rd = |f: &str| std::fs::read_to_string(format!("{}/{f}", dir())).map_err(|e| e.to_string());
    Ok(format!("client\ndev tun\nproto {}\nremote {} {}\nnobind\npersist-tun\nremote-cert-tls server\nverify-x509-name router name\ntls-version-min 1.2\nverb 3\n<ca>\n{}</ca>\n<cert>\n{crt}</cert>\n<key>\n{k}</key>\n<tls-crypt>\n{}</tls-crypt>\n", if o.tcp { "tcp-client" } else { "udp" }, s.trim_matches(['[', ']']), o.puerto, rd("ov-ca.crt")?, rd("ov-ta.key")?))
}
/// Solo entra quien tenga su archivo en «ov-clientes»: al borrarlo de la web, su certificado deja de valer
pub fn progs(c: &Conf) -> BTreeMap<String, Prog> {
    let o = &c.vpn.ovpn; if !o.activo { return BTreeMap::new(); } let (d, f) = (dir(), format!("{RUN}/openvpn.conf"));
    let mut t = format!("# escrito por brouter: los cambios se hacen en la web\ndev {OV}\ndev-type tun\nproto {}\nport {}\ntopology subnet\nserver {} 255.255.255.0\nca {d}/ov-ca.crt\ncert {d}/ov-srv.crt\nkey {d}/ov-srv.key\ndh none\ntls-crypt {d}/ov-ta.key\ntls-version-min 1.2\nremote-cert-tls client\nclient-config-dir {d}/ov-clientes\nccd-exclusive\nkeepalive 10 60\npersist-tun\npersist-key\nverb 1\npush \"dhcp-option DNS {}\"\n", if o.tcp { "tcp-server" } else { "udp" }, o.puerto, at(&o.red, 0), c.lan.ip);
    t += &if o.todo { "push \"redirect-gateway def1\"\npush \"block-ipv6\"\n".to_string() } else { format!("push \"route {} {}\"\n", c.lan_net().split('/').next().unwrap_or(""), c.lan_netmask()) };
    let quien: Vec<_> = o.clientes.iter().filter(|k| k.activo).map(|k| k.nombre.as_str()).collect(); let _ = writeln!(t, "# {}", quien.join(" "));
    [("openvpn".to_string(), Prog { cmd: vec!["openvpn".into(), "--config".into(), f.clone()], files: vec![(f, t)] })].into()
}

/// Interfaces de WireGuard y de los túneles
pub fn links(c: &Conf) -> Result<(), String> {
    let w = &c.vpn.wg; let live: Vec<_> = c.tuneles.iter().filter(|t| t.activo).collect();
    for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with("tun-") && !live.iter().any(|t| tun(&t.nombre) == n) || n == WG && !w.activo { let _ = sh(&["ip", "link", "del", &n]); } }
    if w.activo {
        if !has(WG) { sh(&["ip", "link", "add", WG, "mtu", "1420", "type", "wireguard"])?; }
        let mut t = format!("[Interface]\nPrivateKey = {}\nListenPort = {}\n", key()?, w.puerto); for k in w.clientes.iter().filter(|k| k.activo) { let _ = write!(t, "[Peer]\nPublicKey = {}\nAllowedIPs = {}/32, {}/128\n", k.publica, at(&w.red, k.numero), at6(&w.red6, k.numero)); }
        // syncconf no corta a los que ya están conectados
        let f = format!("{RUN}/{WG}.conf"); crate::write(Path::new(&f), &t, 0o600)?; sh(&["wg", "syncconf", WG, &f])?;
        sh(&["ip", "addr", "replace", &format!("{}/24", at(&w.red, 1)), "dev", WG])?; sh(&["ip", "-6", "addr", "replace", &format!("{}/64", at6(&w.red6, 1)), "dev", WG])?; sh(&["ip", "link", "set", WG, "up"])?;
    }
    if c.vpn.ovpn.activo { pki()?; let d = format!("{}/ov-clientes", dir()); std::fs::create_dir_all(&d).map_err(|e| e.to_string())?; let k: Vec<_> = c.vpn.ovpn.clientes.iter().filter(|k| k.activo).map(|k| &k.nombre).collect();
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() { if !k.iter().any(|n| e.file_name().to_string_lossy() == n.as_str()) { let _ = std::fs::remove_file(e.path()); } } for n in k { crate::write(Path::new(&format!("{d}/{n}")), "", 0o644)?; } }
    for t in live { if let Err(e) = tunnel(t) { log(format!("túnel {}: {e}", t.nombre)); return Err(format!("No se ha podido crear el túnel «{}»: {e}", t.nombre)); } }
    Ok(())
}
fn tunnel(t: &Tunel) -> Result<(), String> {
    let n = tun(&t.nombre); let v6 = t.remoto.contains(':'); let (k, p) = (t.clave.to_string(), t.puerto.to_string());
    let mut a = vec!["ip", "link", "add", &n, "type"]; a.push(match (t.tipo, v6) { (TipoTun::Gre, false) => "gre", (TipoTun::Gre, true) => "ip6gre", (TipoTun::Gretap, false) => "gretap", (TipoTun::Gretap, true) => "ip6gretap", (TipoTun::Vxlan, _) => "vxlan" });
    if t.tipo == TipoTun::Vxlan { a.extend(["id", &k, "dstport", &p]); } else if t.clave > 0 { a.extend(["key", &k]); }
    a.extend(["remote", &t.remoto]); if !t.local.is_empty() { a.extend(["local", &t.local]); }
    if t.tipo != TipoTun::Vxlan { a.extend(["ttl", "64"]); }
    // si no ha cambiado nada, se deja como está
    let f = format!("{RUN}/{n}.tunel"); let want = format!("{a:?}"); let same = has(&n) && std::fs::read_to_string(&f).ok().as_deref() == Some(&want);
    if !same { if has(&n) { sh(&["ip", "link", "del", &n])?; } sh(&a)?; crate::write(Path::new(&f), &want, 0o600)?; }
    if t.mtu > 0 { sh(&["ip", "link", "set", &n, "mtu", &t.mtu.to_string()])?; }
    if t.puente { sh(&["ip", "link", "set", &n, "master", "br0", "up"])?; return Ok(()); }
    if same { let _ = sh(&["ip", "link", "set", &n, "nomaster"]); } let _ = sh(&["ip", "addr", "flush", "dev", &n, "scope", "global"]);
    if !t.ip.is_empty() { sh(&["ip", "addr", "add", &t.ip, "dev", &n])?; } sh(&["ip", "link", "set", &n, "up"])?;
    for r in &t.redes { sh(&["ip", if r.contains(':') { "-6" } else { "-4" }, "route", "replace", r, "dev", &n, "proto", "79"])?; } Ok(())
}

/// Reglas del cortafuegos: (entrada, reenvío, NAT)
pub fn nft(c: &Conf) -> [String; 3] {
    let (mut e, mut f, mut n) = (String::new(), String::new(), String::new()); let wan = c.wan_if(); let v = &c.vpn; let mut dev = vec![];
    if v.wg.activo { let _ = writeln!(e, "    iifname \"{wan}\" udp dport {} accept", v.wg.puerto); dev.push((WG, &v.wg.red)); let _ = writeln!(n, "    ip6 saddr {} oifname \"{wan}\" masquerade", v.wg.red6); }
    if v.ovpn.activo { let _ = writeln!(e, "    iifname \"{wan}\" {} dport {} accept", if v.ovpn.tcp { "tcp" } else { "udp" }, v.ovpn.puerto); dev.push((OV, &v.ovpn.red)); }
    // quien entra por la VPN es como si estuviera en casa
    for (i, net) in dev { let _ = write!(e, "    iifname \"{i}\" ip saddr {net} tcp dport {{ 53, 80, 443 }} accept\n    iifname \"{i}\" ip saddr {net} udp dport 53 accept\n    iifname \"{i}\" icmp type echo-request accept\n"); let _ = write!(f, "    iifname \"{i}\" oifname {{ \"br0\", \"{wan}\" }} accept\n    iifname \"br0\" oifname \"{i}\" accept\n"); let _ = writeln!(n, "    ip saddr {net} oifname \"{wan}\" masquerade"); }
    for t in c.tuneles.iter().filter(|t| t.activo) {
        let (i, fam) = (tun(&t.nombre), if t.remoto.contains(':') { "ip6" } else { "ip" }); let _ = match t.tipo { TipoTun::Vxlan => writeln!(e, "    {fam} saddr {} udp dport {} accept", t.remoto, t.puerto), _ => writeln!(e, "    {fam} saddr {} meta l4proto gre accept", t.remoto) };
        if t.puente { continue; } let _ = write!(e, "    iifname \"{i}\" icmp type echo-request accept\n    iifname \"{i}\" icmpv6 type echo-request accept\n"); let _ = writeln!(f, "    iifname \"br0\" oifname \"{i}\" accept"); if t.casa { let _ = writeln!(f, "    iifname \"{i}\" oifname \"br0\" accept"); }
    }
    [e, f, n]
}
pub fn status() -> serde_json::Value {
    let w: Vec<_> = sh(&["wg", "show", WG, "dump"]).unwrap_or_default().lines().skip(1).filter_map(|l| { let f: Vec<_> = l.split('\t').collect(); Some(serde_json::json!({ "publica": f.first()?, "visto": f.get(4)?.parse::<u64>().ok()?, "rx": f.get(5)?.parse::<u64>().ok()?, "tx": f.get(6)?.parse::<u64>().ok()? })) }).collect(); serde_json::json!({ "wg": w })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample() -> Conf {
        let mut c = Conf::default(); c.wifi.clave = "una clave larga".into(); c.vpn.wg = Wg { activo: true, clientes: vec![ClienteWg { activo: true, nombre: "movil".into(), numero: 2, publica: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=".into() }], ..Default::default() }; c.vpn.ovpn.activo = true; c.vpn.ovpn.clientes = vec![ClienteOv { activo: true, nombre: "pc".into() }];
        for (i, t) in [TipoTun::Gre, TipoTun::Gretap, TipoTun::Vxlan].into_iter().enumerate() { c.tuneles.push(Tunel { activo: true, nombre: format!("t{i}"), tipo: t, remoto: if i == 1 { "2001:db8::9".into() } else { "203.0.113.9".into() }, clave: 7, ip: format!("10.9.{i}.1/30"), redes: vec![format!("10.4{i}.0.0/16")], casa: true, ..Default::default() }); } c
    }
    #[test]
    fn comprobar() {
        let c = sample(); check(&c).unwrap(); assert!(progs(&c)["openvpn"].files[0].1.contains("ccd-exclusive"));
        let bad = |f: &dyn Fn(&mut Conf)| { let mut c = sample(); f(&mut c); assert!(check(&c).is_err()); };
        bad(&|c| c.vpn.wg.red = c.lan_net()); bad(&|c| c.vpn.ovpn.red = c.vpn.wg.red.clone()); bad(&|c| c.vpn.servidor = "a b".into()); bad(&|c| c.vpn.ovpn.clientes[0].nombre = "../x".into()); bad(&|c| c.tuneles[0].puente = true); bad(&|c| c.tuneles[2].clave = 0);
        bad(&|c| c.tuneles[0].remoto = "x".into()); bad(&|c| c.tuneles[0].local = "::1".into()); bad(&|c| c.tuneles[0].redes = vec!["0.0.0.0/0".into()]); bad(&|c| c.tuneles[1].nombre = "t0".into());
    }
}

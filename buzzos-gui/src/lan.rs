//! Descubrimiento en la red local por mDNS (impresoras y nombres «equipo.local») y preguntas IPP a impresoras. Todo lo que llega lo
//! escribe cualquiera de la red: se leen solo los campos necesarios, con límites, y nunca se usa como orden
use std::{collections::HashMap, io::{Read, Write}, net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket}, os::fd::FromRawFd, time::{Duration, Instant}};
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

/// Direcciones IPv4 propias, sin la de bucle
fn mine() -> Vec<Ipv4Addr> {
    let mut v = vec![]; unsafe { let mut p = std::ptr::null_mut(); if libc::getifaddrs(&mut p) != 0 { return v; } let mut c = p;
        while !c.is_null() { let a = &*c; if !a.ifa_addr.is_null() && (*a.ifa_addr).sa_family == libc::AF_INET as u16 && a.ifa_flags & libc::IFF_LOOPBACK as u32 == 0 { let s = &*(a.ifa_addr as *const libc::sockaddr_in); v.push(Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr))); } c = a.ifa_next; } libc::freeifaddrs(p); } v
}
/// Se escucha en el 5353 (compartido): el cortafuegos solo deja entrar lo que va al grupo, no respuestas sueltas
fn socket(me: &[Ipv4Addr]) -> Option<UdpSocket> {
    unsafe { let f = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0); if f < 0 { return None; } let s = UdpSocket::from_raw_fd(f); let on = 1i32;
        for o in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] { libc::setsockopt(f, libc::SOL_SOCKET, o, &on as *const _ as _, 4); }
        let a = libc::sockaddr_in { sin_family: libc::AF_INET as _, sin_port: 5353u16.to_be(), sin_addr: libc::in_addr { s_addr: 0 }, sin_zero: [0; 8] }; if libc::bind(f, &a as *const _ as _, std::mem::size_of_val(&a) as _) != 0 { return None; }
        for i in me { let _ = s.join_multicast_v4(&GROUP, i); } let _ = s.set_multicast_ttl_v4(255); Some(s) }
}
fn ask(s: &UdpSocket, me: &[Ipv4Addr], names: &[(String, u16)]) {
    use std::os::fd::AsRawFd; let mut q = vec![0, 0, 0, 0, 0, names.len() as u8, 0, 0, 0, 0, 0, 0];
    for (n, t) in names { for l in n.split('.').filter(|l| !l.is_empty() && l.len() < 64) { q.push(l.len() as u8); q.extend(l.as_bytes()); } q.push(0); q.extend(t.to_be_bytes()); q.extend([0, 1]); }
    for i in me { let a = libc::in_addr { s_addr: u32::from(*i).to_be() }; unsafe { libc::setsockopt(s.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MULTICAST_IF, &a as *const _ as _, 4); } let _ = s.send_to(&q, (GROUP, 5353)); }
}
#[derive(Debug, PartialEq, Clone)]
enum Data { Ptr(String), Srv(u16, String), Txt(Vec<String>), A(Ipv4Addr) }
/// Nombre con compresión; `None` si está mal formado o da vueltas. Los puntos dentro de una etiqueta van como «\.»
fn name(d: &[u8], at: &mut usize) -> Option<String> {
    let (mut p, mut out, mut back, mut hops) = (*at, String::new(), None, 0);
    loop { let n = *d.get(p)? as usize; if n & 0xc0 == 0xc0 { hops += 1; if hops > 20 { return None; } back.get_or_insert(p + 2); p = (n & 0x3f) << 8 | *d.get(p + 1)? as usize; continue; } if n & 0xc0 != 0 { return None; } p += 1; if n == 0 { break; }
        if !out.is_empty() { out.push('.'); } out += &String::from_utf8_lossy(d.get(p..p + n)?).replace('.', "\\."); if out.len() > 1000 { return None; } p += n; }
    *at = back.unwrap_or(p); Some(out)
}
fn parse(d: &[u8]) -> Option<Vec<(String, Data)>> {
    let u = |p: usize| Some(u16::from_be_bytes([*d.get(p)?, *d.get(p + 1)?])); if d.get(2)? & 0x80 == 0 { return None; } let mut p = 12; for _ in 0..u(4)? { name(d, &mut p)?; p += 4; }
    let mut v = vec![]; for _ in 0..u(6)? as usize + u(8)? as usize + u(10)? as usize { let Some(n) = name(d, &mut p) else { break }; let (Some(t), Some(len)) = (u(p), u(p + 8)) else { break }; p += 10; let end = p + len as usize; if end > d.len() { break; } let mut r = p;
        let x = match t { 12 => name(d, &mut r).map(Data::Ptr), 33 if len > 6 => { r += 6; u(p + 4).zip(name(d, &mut r)).map(|(a, b)| Data::Srv(a, b)) } 1 if len == 4 => Some(Data::A(Ipv4Addr::new(d[p], d[p + 1], d[p + 2], d[p + 3]))),
            16 => { let mut t = vec![]; while r < end { let n = d[r] as usize; if r + 1 + n > end { break; } t.push(String::from_utf8_lossy(&d[r + 1..r + 1 + n]).into_owned()); r += 1 + n; } Some(Data::Txt(t)) } _ => None };
        if let Some(x) = x { v.push((n.to_lowercase(), x)); } p = end; }
    Some(v)
}
fn collect(names: &[(String, u16)], wait: Duration, stop: impl Fn(&[(String, Data)]) -> bool) -> Vec<(String, Data)> {
    let me = mine(); let Some(s) = socket(&me) else { return vec![] }; let _ = s.set_read_timeout(Some(Duration::from_millis(200))); let t0 = Instant::now(); let mut next = 0; let mut v: Vec<(String, Data)> = vec![]; let mut b = [0u8; 9000];
    while t0.elapsed() < wait {
        if t0.elapsed().as_millis() >= next { let mut q = names.to_vec(); // lo que falte de lo ya encontrado
            for (_, x) in &v { if let Data::Ptr(i) = x { let l = i.to_lowercase(); if !v.iter().any(|y| y.0 == l && matches!(y.1, Data::Srv(..))) { q.push((i.replace("\\.", "\u{1}"), 33)); } } if let Data::Srv(_, h) = x { let l = h.to_lowercase(); if !v.iter().any(|y| y.0 == l && matches!(y.1, Data::A(_))) { q.push((h.clone(), 1)); } } }
            q.retain(|q| !q.0.contains('\u{1}')); q.truncate(30); ask(&s, &me, &q); next = next * 2 + 700; }
        if let Ok((n, _)) = s.recv_from(&mut b) { for r in parse(&b[..n]).unwrap_or_default() { if v.len() < 2000 && !v.contains(&r) { v.push(r); } } if stop(&v) { break; } }
    } v
}
/// Convierte lo que escribió el usuario en una dirección: IP, nombre de DNS o «equipo»/«equipo.local» por mDNS
pub fn resolve(host: &str) -> Option<IpAddr> {
    let h = host.trim().trim_end_matches('.').to_lowercase(); if let Ok(i) = h.parse() { return Some(i); } if h.is_empty() || h.len() > 200 || !h.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) { return None; }
    let dns = || (h.as_str(), 0).to_socket_addrs().ok()?.map(|a| a.ip()).min_by_key(|i| i.is_ipv6()); let local = h.ends_with(".local"); if !local { if let Some(i) = dns() { return Some(i); } if h.contains('.') { return None; } }
    let n = if local { h.clone() } else { format!("{h}.local") }; let is = |r: &(String, Data)| match r { (k, Data::A(i)) if *k == n => Some(IpAddr::V4(*i)), _ => None };
    collect(&[(n.clone(), 1)], Duration::from_secs(3), |v| v.iter().any(|r| is(r).is_some())).iter().find_map(is)
}
#[derive(Clone, Debug, PartialEq)]
pub struct Printer { pub name: String, pub uri: String, pub place: String }
fn printable(s: &str) -> String { s.chars().filter(|c| !c.is_control()).take(100).collect::<String>().trim().to_string() }
fn printers_in(v: &[(String, Data)]) -> Vec<Printer> {
    let mut out: HashMap<String, Printer> = HashMap::new();
    for (svc, x) in v { let (Data::Ptr(inst), true) = (x, svc == "_ipp._tcp.local" || svc == "_ipps._tcp.local") else { continue }; let k = inst.to_lowercase(); let Some((port, host)) = v.iter().find_map(|r| match &r.1 { Data::Srv(p, h) if r.0 == k => Some((*p, h.to_lowercase())), _ => None }) else { continue };
        let Some(ip) = v.iter().find_map(|r| match r.1 { Data::A(i) if r.0 == host => Some(i), _ => None }) else { continue }; let txt: Vec<&String> = v.iter().filter(|r| r.0 == k).filter_map(|r| if let Data::Txt(t) = &r.1 { Some(t) } else { None }).flatten().collect();
        let get = |n: &str| txt.iter().find_map(|t| { let (a, b) = t.split_once('=')?; a.eq_ignore_ascii_case(n).then(|| b.to_string()) }); let rp = get("rp").unwrap_or_else(|| "ipp/print".into()); if !rp.chars().all(|c| c.is_ascii_alphanumeric() || "/-_.".contains(c)) { continue; }
        let tls = svc.starts_with("_ipps"); let title = inst.split("._ipp").next().unwrap_or(inst).replace("\\.", "."); let p = Printer { name: printable(&title), uri: format!("ipp{}://{ip}:{port}/{}", if tls { "s" } else { "" }, rp.trim_start_matches('/')), place: get("note").map(|n| printable(&n)).filter(|n| !n.is_empty()).unwrap_or_else(|| ip.to_string()) };
        // la misma impresora se anuncia con y sin cifrado: basta una (sin cifrar, que es la que todas aceptan con su certificado propio)
        if !tls || !out.contains_key(&p.name) { out.insert(p.name.clone(), p); } }
    let mut v: Vec<Printer> = out.into_values().collect(); v.sort_by(|a, b| a.name.cmp(&b.name)); v
}
pub fn printers() -> Vec<Printer> { let mut v = printers_in(&collect(&[("_ipp._tcp.local".into(), 12), ("_ipps._tcp.local".into(), 12)], Duration::from_secs(4), |_| false));
    // impresoras USB modernas: ipp-usb las ofrece en este mismo equipo
    for p in 60000..60004u16 { let u = format!("ipp://localhost:{p}/ipp/print"); if let Some(n) = model(&u) { v.insert(0, Printer { name: n, uri: u, place: "USB".into() }); } } v }
/// Pregunta a una impresora IPP cómo se llama
pub fn model(uri: &str) -> Option<String> {
    let r = uri.strip_prefix("ipp://")?; let (hp, path) = r.split_once('/')?; let a: SocketAddr = hp.to_socket_addrs().ok()?.min_by_key(|a| a.is_ipv6())?; let mut b = vec![2, 0, 0, 0x0b, 0, 0, 0, 1, 1];
    let mut put = |t: u8, n: &str, v: &str| { b.push(t); b.extend((n.len() as u16).to_be_bytes()); b.extend(n.as_bytes()); b.extend((v.len() as u16).to_be_bytes()); b.extend(v.as_bytes()); };
    put(0x47, "attributes-charset", "utf-8"); put(0x48, "attributes-natural-language", "es"); put(0x45, "printer-uri", uri); put(0x44, "requested-attributes", "printer-make-and-model"); b.push(3);
    let mut s = TcpStream::connect_timeout(&a, Duration::from_millis(1500)).ok()?; let _ = s.set_read_timeout(Some(Duration::from_secs(3))); let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    s.write_all(format!("POST /{path} HTTP/1.1\r\nHost: {hp}\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes()).ok()?; s.write_all(&b).ok()?; let mut o = vec![]; let _ = s.take(65536).read_to_end(&mut o); found(&o)
}
fn found(o: &[u8]) -> Option<String> { const K: &[u8] = b"\x00\x16printer-make-and-model"; let p = o.windows(K.len()).position(|w| w == K)? + K.len(); let n = u16::from_be_bytes([*o.get(p)?, *o.get(p + 1)?]) as usize; let s = printable(&String::from_utf8_lossy(o.get(p + 2..p + 2 + n.min(200))?)); (!s.is_empty()).then_some(s) }
pub fn open_port(ip: IpAddr, port: u16) -> bool { TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(1500)).is_ok() }

/// Abre una carpeta de red. «DOMINIO\usuario» también vale como usuario
pub fn connect(host: &str, share: &str, user: &str, pass: &str) -> Result<std::path::PathBuf, String> {
    let ip = resolve(host).ok_or_else(|| format!("No se encuentra el equipo «{host}» en la red. Prueba con su dirección IP."))?;
    let (dom, user) = user.split_once('\\').unwrap_or(("", user)); crate::drives::admin(&["smb-mount", &ip.to_string(), share, user, dom, if host.parse::<std::net::IpAddr>().is_ok() { "" } else { host }], pass).map(std::path::PathBuf::from)
}
#[cfg(test)]
mod tests { use super::*;
    fn n(s: &str) -> Vec<u8> { let mut v = vec![]; for l in s.split('.') { v.push(l.len() as u8); v.extend(l.as_bytes()); } v.push(0); v }
    fn rr(name: &[u8], t: u16, d: Vec<u8>) -> Vec<u8> { let mut v = name.to_vec(); v.extend(t.to_be_bytes()); v.extend([0, 1, 0, 0, 0, 120]); v.extend((d.len() as u16).to_be_bytes()); v.extend(d); v }
    #[test]
    fn impresora() {
        let inst = { let mut v = vec![7]; v.extend(b"HP v1.5"); v.extend([0xc0, 12]); v }; // «_ipp._tcp.local» está en el 12
        let mut d = vec![0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0]; d.extend(rr(&n("_ipp._tcp.local"), 12, inst.clone())); let mut srv = vec![0, 0, 0, 0, 2, 119]; srv.extend(n("imp.local")); d.extend(rr(&inst, 33, srv)); let mut t = vec![12]; t.extend(b"rp=ipp/print"); t.push(9); t.extend("note=Sal\n".as_bytes()); d.extend(rr(&inst, 16, t)); d.extend(rr(&n("imp.local"), 1, vec![192, 168, 1, 9]));
        let v = printers_in(&parse(&d).unwrap()); assert_eq!(v, [Printer { name: "HP v1.5".into(), uri: "ipp://192.168.1.9:631/ipp/print".into(), place: "Sal".into() }]);
        // basura y cortes: ni se cuelga ni falla
        for i in 0..d.len() { let _ = parse(&d[..i]); let mut x = d.clone(); x[i] = 0xff; let _ = parse(&x); } let mut l = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0]; l.extend([0xc0, 12, 0, 1]); assert_eq!(parse(&l).unwrap(), []);
    }
    #[test]
    fn modelo() { assert_eq!(found(b"xx\x41\x00\x16printer-make-and-model\x00\x05HP 10\x03").as_deref(), Some("HP 10")); assert_eq!(found(b"\x00\x16printer-make-and-model\x00"), None); assert_eq!(resolve("a/b"), None); assert_eq!(resolve("10.0.0.1"), "10.0.0.1".parse().ok()); }
}

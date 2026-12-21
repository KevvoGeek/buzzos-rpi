//! Piezas sin estado: paquetes IP, respuestas DNS y de qué programa es una conexión
use std::{collections::HashMap, net::{IpAddr, Ipv4Addr, Ipv6Addr}, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Flow { pub tcp: bool, pub src: IpAddr, pub sport: u16, pub dst: IpAddr, pub dport: u16 }

/// Cabeceras de un paquete: (flujo, dónde empieza la cabecera TCP/UDP)
pub fn packet(p: &[u8]) -> Option<(Flow, usize)> {
    let (src, dst, proto, at): (IpAddr, IpAddr, u8, usize) = match p.first()? >> 4 {
        4 if p.len() >= 20 => {
            if u16::from_be_bytes([p[6], p[7]]) & 0x1fff != 0 { return None; } // trozo que no es el primero
            (Ipv4Addr::new(p[12], p[13], p[14], p[15]).into(), Ipv4Addr::new(p[16], p[17], p[18], p[19]).into(), p[9], (p[0] & 15) as usize * 4)
        }
        6 if p.len() >= 40 => {
            let ip = |a: usize| Ipv6Addr::from(<[u8; 16]>::try_from(&p[a..a + 16]).unwrap()).into();
            let (mut n, mut at) = (p[6], 40);
            // cabeceras de extensión
            for _ in 0..8 { if !matches!(n, 0 | 43 | 60) { break; } let h = p.get(at..at + 2)?; n = h[0]; at += (h[1] as usize + 1) * 8; }
            (ip(8), ip(24), n, at)
        }
        _ => return None,
    };
    if proto != 6 && proto != 17 { return None; }
    let h = p.get(at..at + 4)?;
    Some((Flow { tcp: proto == 6, src, sport: u16::from_be_bytes([h[0], h[1]]), dst, dport: u16::from_be_bytes([h[2], h[3]]) }, at))
}

/// Nombre dentro de un mensaje DNS, en minúsculas, y dónde sigue
fn name(m: &[u8], mut at: usize) -> Option<(String, usize)> {
    let (mut s, mut end, mut hops) = (String::new(), None, 0);
    loop {
        let n = *m.get(at)? as usize;
        match n {
            0 => return Some((s, end.unwrap_or(at + 1))),
            1..=63 => {
                let l = m.get(at + 1..at + 1 + n)?;
                if s.len() + n > 254 || !l.iter().all(|c| c.is_ascii_graphic()) { return None; }
                if !s.is_empty() { s.push('.'); }
                s.extend(l.iter().map(|c| c.to_ascii_lowercase() as char)); at += 1 + n;
            }
            192.. => { hops += 1; if hops > 16 { return None; } if end.is_none() { end = Some(at + 2); } at = (n & 63) << 8 | *m.get(at + 1)? as usize; }
            _ => return None,
        }
    }
}

pub struct Answer { pub name: String, pub ips: Vec<IpAddr>, question_end: usize }
/// Respuesta DNS con una pregunta: qué se preguntó y las direcciones
pub fn dns(m: &[u8]) -> Option<Answer> {
    let w = |a: usize| m.get(a..a + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    if w(2)? & 0x8000 == 0 || w(4)? != 1 { return None; }
    let (q, at) = name(m, 12)?; let question_end = at + 4; m.get(..question_end)?;
    let (mut at, mut ips) = (question_end, vec![]);
    for _ in 0..w(6)?.min(64) {
        let Some((_, a)) = name(m, at) else { break }; let (Some(t), Some(len)) = (w(a), w(a + 8)) else { break };
        let Some(d) = m.get(a + 10..a + 10 + len as usize) else { break };
        match (t, d.len()) { (1, 4) => ips.push(Ipv4Addr::new(d[0], d[1], d[2], d[3]).into()), (28, 16) => ips.push(Ipv6Addr::from(<[u8; 16]>::try_from(d).unwrap()).into()), _ => {} }
        at = a + 10 + len as usize;
    }
    Some(Answer { name: q, ips, question_end })
}

fn sum(parts: &[&[u8]]) -> u16 {
    let mut s = 0u32;
    for p in parts { for c in p.chunks(2) { s += u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32; } }
    while s >> 16 != 0 { s = (s & 0xffff) + (s >> 16); }
    !(s as u16)
}
/// El mismo paquete, pero contestando «ese nombre no existe»
pub fn nxdomain(p: &[u8], udp: usize, a: &Answer) -> Vec<u8> {
    let mut o = p[..udp + 8 + a.question_end].to_vec();
    let ulen = (o.len() - udp) as u16;
    let d = udp + 8;
    o[d + 3] = o[d + 3] & 0xf0 | 3; // NXDOMAIN
    o[d + 6..d + 12].fill(0); // sin respuestas
    o[udp + 4..udp + 6].copy_from_slice(&ulen.to_be_bytes()); o[udp + 6..udp + 8].fill(0);
    let (ph, proto): (Vec<u8>, [u8; 4]) = if o[0] >> 4 == 4 {
        let t = (o.len() as u16).to_be_bytes(); o[2..4].copy_from_slice(&t); o[10..12].fill(0);
        let c = sum(&[&o[..udp]]).to_be_bytes(); o[10..12].copy_from_slice(&c);
        (o[12..20].to_vec(), [0, 17, (ulen >> 8) as u8, ulen as u8])
    } else { let t = ((o.len() - 40) as u16).to_be_bytes(); o[4..6].copy_from_slice(&t); (o[8..40].to_vec(), [0, 17, (ulen >> 8) as u8, ulen as u8]) };
    let c = match sum(&[&ph, &proto, &o[udp..]]) { 0 => 0xffff, c => c }; o[udp + 6..udp + 8].copy_from_slice(&c.to_be_bytes());
    o
}

/// «0100007F:0035» de /proc/net: cada 4 bytes van en el orden de la máquina
fn addr(s: &str) -> Option<(IpAddr, u16)> {
    let (a, p) = s.split_once(':')?; let mut b = Vec::with_capacity(16);
    for i in (0..a.len()).step_by(8) { b.extend(u32::from_str_radix(a.get(i..i + 8)?, 16).ok()?.to_ne_bytes()); }
    let ip: IpAddr = match b.len() { 4 => Ipv4Addr::from(<[u8; 4]>::try_from(b).ok()?).into(), 16 => Ipv6Addr::from(<[u8; 16]>::try_from(b).ok()?).into(), _ => return None };
    Some((ip.to_canonical(), u16::from_str_radix(p, 16).ok()?))
}
/// Socket de una tabla de /proc/net: (inodo, uid). `local`/`remote` son los de este equipo y el otro
pub fn find(table: &str, local: (IpAddr, u16), remote: (IpAddr, u16), listening: bool) -> Option<(u64, u32)> {
    let mut best = None;
    for l in table.lines().skip(1) {
        let mut f = l.split_ascii_whitespace().skip(1);
        let (Some(a), Some(b), Some(st)) = (f.next(), f.next(), f.next()) else { continue };
        // comparar antes el puerto, que es lo barato
        if a.rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok()) != Some(local.1) { continue; }
        let (Some(a), Some(b)) = (addr(a), addr(b)) else { continue };
        let mut f = f.skip(3); let (Some(uid), Some(ino)) = (f.next().and_then(|v| v.parse().ok()), f.nth(1).and_then(|v| v.parse::<u64>().ok())) else { continue };
        if ino == 0 { continue; }
        let here = a.0 == local.0 || a.0.is_unspecified();
        if here && b == remote { return Some((ino, uid)); }
        // sin conectar (UDP) o escuchando
        if here && b.1 == 0 && (!listening || st == "0A" || st == "07") { best = best.or(Some((ino, uid))); }
    }
    best
}

#[derive(Debug, Clone, PartialEq)]
pub struct Owner { pub exe: String, pub uid: u32 }
#[derive(Default)]
pub struct Procs { cache: HashMap<u64, u32> }
impl Procs {
    pub fn owner(&mut self, tcp: bool, local: (IpAddr, u16), remote: (IpAddr, u16), listening: bool) -> Option<Owner> {
        let l = (local.0.to_canonical(), local.1); let r = (remote.0.to_canonical(), remote.1);
        let files: [&str; 2] = if tcp { ["/proc/net/tcp", "/proc/net/tcp6"] } else { ["/proc/net/udp", "/proc/net/udp6"] };
        let (ino, uid) = files.iter().find_map(|f| find(&std::fs::read_to_string(f).ok()?, l, r, listening))?;
        Some(Owner { exe: self.pid(ino).and_then(exe).unwrap_or_default(), uid })
    }
    fn pid(&mut self, ino: u64) -> Option<u32> {
        let want = format!("socket:[{ino}]");
        let has = |pid: u32| std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().any(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.as_os_str() == want.as_str()));
        if let Some(p) = self.cache.get(&ino) { if has(*p) { return Some(*p); } }
        if self.cache.len() > 4000 { self.cache.clear(); }
        // los que ya han salido a la red, primero; después, del más nuevo al más viejo
        let mut known: Vec<u32> = self.cache.values().copied().collect(); known.sort_unstable(); known.dedup();
        let mut all: Vec<u32> = std::fs::read_dir("/proc").ok()?.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        let p = known.into_iter().chain(all).find(|p| has(*p))?; self.cache.insert(ino, p); Some(p)
    }
}
pub fn exe(pid: u32) -> Option<String> {
    let p: PathBuf = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?; let s = p.to_str()?;
    let s = s.strip_suffix(" (deleted)").unwrap_or(s); // actualizado mientras estaba abierto
    (s.starts_with('/') && !s.contains(['\n', '\t'])).then(|| public(s).to_string())
}
/// Wine reparte las conexiones entre varios ejecutables suyos: para las reglas son un solo programa
fn public(s: &str) -> &str { if s.starts_with("/usr/lib/wine/") || s == "/usr/bin/wineserver" { "/usr/bin/wine" } else { s } }

#[cfg(test)]
pub mod tests {
    use super::*;
    #[test]
    fn wine_es_un_programa() { for p in ["/usr/lib/wine/x86_64-unix/wine", "/usr/bin/wineserver", "/usr/bin/wine"] { assert_eq!(public(p), "/usr/bin/wine"); } assert_eq!(public("/usr/bin/curl"), "/usr/bin/curl"); }
    pub fn reply(v6: bool) -> (Vec<u8>, usize) {
        let mut d = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0]; for l in ["Ads", "ejemplo", "com"] { d.push(l.len() as u8); d.extend(l.bytes()); } d.extend([0, 0, 1, 0, 1]);
        d.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 4, 1, b'x', 0xc0, 16]); d.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 9, 8, 7, 6]);
        let mut u = vec![0, 53, 0x9c, 0x40]; u.extend(((d.len() + 8) as u16).to_be_bytes()); u.extend([0, 0]); u.extend(&d);
        let mut p = if v6 { let mut h = vec![0x60, 0, 0, 0]; h.extend((u.len() as u16).to_be_bytes()); h.extend([17, 64]); h.extend([0xfe; 32]); h }
            else { let mut h = vec![0x45, 0]; h.extend(((u.len() + 20) as u16).to_be_bytes()); h.extend([0, 0, 0, 0, 64, 17, 0, 0, 10, 0, 2, 3, 10, 0, 2, 15]); h };
        let at = p.len(); p.extend(u); (p, at)
    }
    #[test]
    fn respuesta_dns_y_nxdomain() {
        for v6 in [false, true] {
            let (p, at) = reply(v6); let (f, a) = packet(&p).unwrap(); assert_eq!((a, f.sport, f.dport, f.tcp), (at, 53, 40000, false));
            let r = dns(&p[at + 8..]).unwrap(); assert_eq!((r.name.as_str(), r.ips.clone()), ("ads.ejemplo.com", vec!["9.8.7.6".parse().unwrap()]));
            let n = nxdomain(&p, at, &r); let (_, a) = packet(&n).unwrap(); let m = &n[a + 8..];
            assert_eq!((m[3] & 15, &m[4..12], dns(m).unwrap().ips.len()), (3, &[0, 1, 0, 0, 0, 0, 0, 0][..], 0));
            // sumas de comprobación correctas: al sumarlo todo da cero
            let l = (n.len() - a) as u16; let ph: &[u8] = if v6 { &n[8..40] } else { assert_eq!(sum(&[&n[..20]]), 0); &n[12..20] };
            assert_eq!(sum(&[ph, &[0, 17, (l >> 8) as u8, l as u8], &n[a..]]), 0);
        }
        // basura: nunca revienta
        let (p, at) = reply(false); for i in 0..p.len() { let _ = packet(&p[..i]); let _ = dns(&p[at + 8..].get(..i).unwrap_or(&[])); let mut q = p.clone(); q[i] ^= 0xff; if let Some((_, a)) = packet(&q) { let _ = q.get(a + 8..).and_then(dns); } }
        let mut b = vec![0, 0, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 0]; b.extend([0xc0, 12, 0, 1, 0, 1]); assert!(dns(&b).is_none());
    }
    #[test]
    fn tablas_de_proc() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0F02000A:9C40 04030201:01BB 02 00000001:00000000 01:00000064 00000000  1000        0 777 2 0\n   1: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 888 1 0\n";
        let i = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(find(t, (i("10.0.2.15"), 40000), (i("1.2.3.4"), 443), false), Some((777, 1000)));
        assert_eq!(find(t, (i("10.0.2.15"), 40000), (i("1.2.3.5"), 443), false), None);
        assert_eq!(find(t, (i("10.0.2.15"), 22), (i("9.9.9.9"), 5), true), Some((888, 0)));
        assert_eq!(addr("0000000000000000FFFF00000F02000A:0016"), Some((i("10.0.2.15"), 22)));
    }
    /// De verdad: una conexión de esta misma prueba
    #[test]
    fn encuentra_este_programa() {
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let c = std::net::TcpStream::connect(s.local_addr().unwrap()).unwrap();
        let (l, r) = (c.local_addr().unwrap(), c.peer_addr().unwrap()); let me = std::env::current_exe().unwrap();
        let mut p = Procs::default(); for _ in 0..2 { assert_eq!(p.owner(true, (l.ip(), l.port()), (r.ip(), r.port()), false).unwrap().exe, me.to_str().unwrap()); }
        let u = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap(); assert!(p.owner(false, (u.ip(), u.port()), ("1.1.1.1".parse().unwrap(), 53), false).is_none(), "socket ya cerrado");
    }
}

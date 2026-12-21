//! HTTPS con una autoridad propia de este router. Su certificado solo vale para el router y las redes privadas, así que
//! instalarlo en el móvil no permite suplantar ninguna otra web. Las claves no salen de /etc/brouter.
use crate::conf::Conf;
use rcgen::*;
use rustls::{pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer}, ServerConfig, ServerConnection};
use std::{collections::HashMap, io::{ErrorKind, Read, Write}, net::{IpAddr, SocketAddr, TcpListener, TcpStream}, os::fd::AsRawFd, path::{Path, PathBuf}, sync::{atomic::{AtomicUsize, Ordering::Relaxed}, Arc, Mutex}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use time::OffsetDateTime;

/// La Pi arranca sin hora: hasta que la ponga la red, nunca antes de esta fecha
const MIN: u64 = 1_797_811_200; // 2026-12-21
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).max(MIN) }
const DAY: u64 = 86400;

pub struct Tls { dir: PathBuf, cur: Mutex<(String, u64, Arc<ServerConfig>)>, pub peers: Mutex<HashMap<u16, IpAddr>> }

fn names(p: &mut CertificateParams, cn: &str) { let mut d = DistinguishedName::new(); d.push(DnType::CommonName, cn); d.push(DnType::OrganizationName, "BuzzOS Router"); p.distinguished_name = d; }
fn from(p: &mut CertificateParams, days: u64) { let t = |s: u64| OffsetDateTime::from_unix_timestamp(s as i64).unwrap(); p.not_before = t(MIN - 30 * DAY); p.not_after = t(now() + days * DAY); }

fn make(dir: &Path, c: &Conf) -> Result<(String, u64, Arc<ServerConfig>), String> {
    let e = |x: rcgen::Error| x.to_string(); let rd = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let (want, dom) = (format!("{} {}", c.lan.ip, c.lan.dominio), &c.lan.dominio);
    let mark = rd("https.txt"); let mut w = mark.lines(); let (have, born) = (w.next().unwrap_or("").to_string(), w.next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0));
    if have != want || now() > born + 300 * DAY || rd("https.crt").is_empty() || rd("https.key").is_empty() {
        // la autoridad vale para un nombre de red: si cambia, se hace otra
        if have.split(' ').nth(1) != Some(dom) || rd("ca.crt").is_empty() || rd("ca.key").is_empty() {
            let k = KeyPair::generate().map_err(e)?; let mut p = CertificateParams::default(); names(&mut p, "BuzzOS Router (tu casa)"); from(&mut p, 3650);
            p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0)); p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
            let ip = |a: [u8; 4], n| GeneralSubtree::IpAddress(CidrSubnet::from_v4_prefix(a, n));
            p.name_constraints = Some(NameConstraints { permitted_subtrees: vec![GeneralSubtree::DnsName("router".into()), GeneralSubtree::DnsName(format!("router.{dom}")), ip([10, 0, 0, 0], 8), ip([172, 16, 0, 0], 12), ip([192, 168, 0, 0], 16)], excluded_subtrees: vec![] });
            let x = p.self_signed(&k).map_err(e)?; crate::write(&dir.join("ca.key"), &k.serialize_pem(), 0o600)?; crate::write(&dir.join("ca.crt"), &x.pem(), 0o644)?;
        }
        let ca = Issuer::from_ca_cert_pem(&rd("ca.crt"), KeyPair::from_pem(&rd("ca.key")).map_err(e)?).map_err(e)?;
        let k = KeyPair::generate().map_err(e)?; let mut p = CertificateParams::new(vec!["router".to_string(), format!("router.{dom}"), c.lan.ip.clone()]).map_err(e)?;
        names(&mut p, "router"); from(&mut p, 397); p.use_authority_key_identifier_extension = true; p.key_usages = vec![KeyUsagePurpose::DigitalSignature]; p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let x = p.signed_by(&k, &ca).map_err(e)?;
        crate::write(&dir.join("https.key"), &k.serialize_pem(), 0o600)?; crate::write(&dir.join("https.crt"), &x.pem(), 0o644)?; crate::write(&dir.join("https.txt"), &format!("{want}\n{}\n", now()), 0o644)?;
    }
    let born = rd("https.txt").lines().nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    let chain = [rd("https.crt"), rd("ca.crt")].iter().map(|t| CertificateDer::from_pem_slice(t.as_bytes()).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_slice(rd("https.key").as_bytes()).map_err(|e| e.to_string())?;
    #[allow(deprecated)] // el aviso es por los algoritmos poscuánticos, que «ring» no trae
    let cfg = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().map_err(|e| e.to_string())?.with_no_client_auth().with_single_cert(chain, key).map_err(|e| e.to_string())?;
    Ok((want, born, Arc::new(cfg)))
}

impl Tls {
    pub fn new(dir: &Path, c: &Conf) -> Result<Tls, String> { Ok(Tls { dir: dir.into(), cur: Mutex::new(make(dir, c)?), peers: Mutex::default() }) }
    /// Certificado nuevo si han cambiado la IP o el nombre, o si se acerca su fin
    pub fn refresh(&self, c: &Conf) { let mut g = self.cur.lock().unwrap(); if g.0 != format!("{} {}", c.lan.ip, c.lan.dominio) || now() > g.1 + 300 * DAY { match make(&self.dir, c) { Ok(n) => *g = n, Err(e) => eprintln!("brouter: https: {e}") } } }
    /// Atiende HTTPS y pasa cada conexión, ya descifrada, al servidor web de dentro
    pub fn serve(self: Arc<Self>, l: TcpListener, inner: SocketAddr) {
        static N: AtomicUsize = AtomicUsize::new(0);
        for s in l.incoming().flatten() {
            if N.load(Relaxed) >= 128 { continue; } N.fetch_add(1, Relaxed); let me = self.clone();
            std::thread::spawn(move || { let mut port = 0; let _ = me.pipe(s, inner, &mut port); if port != 0 { me.peers.lock().unwrap().remove(&port); } N.fetch_sub(1, Relaxed); });
        }
    }
    fn pipe(&self, mut s: TcpStream, inner: SocketAddr, port: &mut u16) -> std::io::Result<()> {
        let bad = |e: rustls::Error| std::io::Error::new(ErrorKind::InvalidData, e); let from = s.peer_addr()?.ip(); s.set_nodelay(true)?; s.set_read_timeout(Some(Duration::from_secs(10)))?; s.set_write_timeout(Some(Duration::from_secs(20)))?;
        let cfg = self.cur.lock().unwrap().2.clone(); let mut t = ServerConnection::new(cfg).map_err(bad)?; let end = Instant::now() + Duration::from_secs(20);
        while t.is_handshaking() { if Instant::now() > end { return Err(ErrorKind::TimedOut.into()); } t.complete_io(&mut s)?; }
        let mut b = TcpStream::connect(inner)?; b.set_nodelay(true)?; b.set_write_timeout(Some(Duration::from_secs(20)))?; *port = b.local_addr()?.port(); self.peers.lock().unwrap().insert(*port, from);
        let mut buf = [0u8; 16384];
        loop {
            // lo que ya estuviera descifrado, antes de esperar
            loop { match t.reader().read(&mut buf) { Ok(0) => return Ok(()), Ok(n) => b.write_all(&buf[..n])?, Err(e) if e.kind() == ErrorKind::WouldBlock => break, Err(e) => return Err(e) } }
            while t.wants_write() { t.write_tls(&mut s)?; }
            let mut f = [s.as_raw_fd(), b.as_raw_fd()].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            if unsafe { libc::poll(f.as_mut_ptr(), 2, 75_000) } <= 0 { return Ok(()); }
            if f[0].revents != 0 { if t.read_tls(&mut s)? == 0 { return Ok(()); } let r = t.process_new_packets().map_err(bad); if r.is_err() { let _ = t.write_tls(&mut s); } r?; }
            if f[1].revents != 0 { let n = b.read(&mut buf)?; if n == 0 { t.send_close_notify(); while t.wants_write() { t.write_tls(&mut s)?; } return Ok(()); } t.writer().write_all(&buf[..n])?; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn certificado() {
        let d = std::env::temp_dir().join(format!("brouter-tls-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap(); let mut c = Conf::default(); let r = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        let t = Tls::new(&d, &c).unwrap(); let (ca, k) = (r("ca.crt"), r("https.crt")); drop(Tls::new(&d, &c).unwrap()); assert_eq!(k, r("https.crt"));
        c.lan.ip = "10.1.1.1".into(); t.refresh(&c); assert!(k != r("https.crt") && ca == r("ca.crt")); c.lan.dominio = "otra".into(); t.refresh(&c); assert!(ca != r("ca.crt"));
        std::fs::remove_dir_all(d).unwrap();
    }
}

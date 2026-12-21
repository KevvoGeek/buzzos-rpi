//! Puente cifrado entre dos equipos de la cuenta a través del servidor (Buzz Connect). Lleva cualquier conexión TCP: hoy, el escritorio remoto.
//! El servidor solo une los dos extremos: no tiene la clave con la que hablan
use crate::{account::{b64, safe_url}, crypto::{self, Key}, local, Error, Result, Session};
use chacha20poly1305::{aead::{Aead, KeyInit}, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::VecDeque, io::{self, BufRead, BufReader, Read, Write}, net::{TcpStream, ToSocketAddrs}, os::fd::AsRawFd, sync::Arc, time::{Duration, Instant}};

const FRAME: usize = 16 << 10;

/// Lo que llega por el canal de avisos
#[derive(Debug, Clone, Deserialize)]
pub struct Event { #[serde(rename = "type")] pub kind: String, #[serde(default)] pub col: String, #[serde(default)] pub from: String, #[serde(default)] pub data: String }
/// Se queda escuchando; `f` devuelve false para dejarlo. Termina cuando se corta la conexión
pub fn events(s: &Session, mut f: impl FnMut(Event) -> bool) -> Result<()> {
    if !safe_url(&s.server) { return Err(local("Dirección no válida")); }
    let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(10))).timeout_recv_response(Some(Duration::from_secs(20))).timeout_recv_body(None).max_redirects(0).user_agent("BuzzOS").build().into();
    let r = a.get(format!("{}/v1/events", s.server)).header("Authorization", format!("Bearer {}", s.token())).call().map_err(|e| Error::Offline(e.to_string()))?;
    if r.status() != 200 { return crate::account::finish(r).map(|_| ()); }
    for l in BufReader::new(r.into_body().into_with_config().limit(u64::MAX).reader()).lines() { let l = l.map_err(|e| Error::Offline(e.to_string()))?; if l.len() > 64 << 10 { break; } if let Ok(e) = serde_json::from_str(&l) { if !f(e) { return Ok(()); } } }
    Err(Error::Offline("cerrado".into()))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Signal { pub kind: String, pub room: String, pub at: u64 }
pub fn signal(s: &Session, to: &str, kind: &str, room: &str) -> Result<()> {
    let d = s.key("senal").seal(to, &serde_json::to_vec(&Signal { kind: kind.into(), room: room.into(), at: crate::store::now_ms() }).unwrap()); s.call("POST", &format!("/v1/devices/{to}/signal"), Some(json!({ "data": b64(&d) }))).map(|_| ())
}
/// Un aviso para este equipo, si es auténtico y reciente
pub fn read_signal(s: &Session, e: &Event) -> Option<Signal> {
    let d = crate::account::un64(&json!(e.data)).ok()?; let g: Signal = serde_json::from_slice(&s.key("senal").open(&s.device, &d)?).ok()?; (crate::store::now_ms().abs_diff(g.at) < 120_000 && g.room.len() == 32 && g.room.bytes().all(|b| b.is_ascii_hexdigit())).then_some(g)
}

/// Conexión con el servidor, con TLS o sin él
pub struct Wire { tcp: TcpStream, tls: Option<Box<rustls::ClientConnection>>, out: VecDeque<u8>, eof: bool }
impl Wire {
    /// Entra en la sala y espera al otro equipo (hasta 45 s)
    pub fn open(s: &Session, room: &str) -> Result<Wire> {
        if !safe_url(&s.server) { return Err(local("Dirección no válida")); } let off = |e: &dyn std::fmt::Display| Error::Offline(e.to_string());
        let (tls, rest) = match s.server.strip_prefix("https://") { Some(r) => (true, r), None => (false, s.server.trim_start_matches("http://")) }; let (host, base) = rest.split_once('/').map_or((rest, String::new()), |(h, p)| (h, format!("/{p}")));
        let (name, port) = match host.rsplit_once(':') { Some((h, p)) => (h, p.parse::<u16>().map_err(local)?), None => (host, if tls { 443 } else { 80 }) };
        let mut tcp = None; for a in (name, port).to_socket_addrs().map_err(|e| off(&e))? { if let Ok(t) = TcpStream::connect_timeout(&a, Duration::from_secs(8)) { tcp = Some(t); break; } }
        let tcp = tcp.ok_or_else(|| off(&"sin respuesta"))?; let _ = tcp.set_nodelay(true); tcp.set_read_timeout(Some(Duration::from_secs(45))).map_err(local)?; tcp.set_write_timeout(Some(Duration::from_secs(20))).map_err(local)?;
        let tls = if tls {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let mut c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().map_err(local)?.with_root_certificates(roots).with_no_client_auth(); c.alpn_protocols = vec![b"http/1.1".to_vec()];
            Some(Box::new(rustls::ClientConnection::new(Arc::new(c), name.to_string().try_into().map_err(local)?).map_err(local)?))
        } else { None };
        let mut w = Wire { tcp, tls, out: VecDeque::new(), eof: false };
        w.send_all(format!("GET {base}/v1/relay/{room} HTTP/1.1\r\nHost: {host}\r\nUpgrade: buzz-relay\r\nConnection: Upgrade\r\nAuthorization: Bearer {}\r\n\r\n", s.token()).as_bytes()).map_err(|e| off(&e))?;
        // la respuesta se lee byte a byte para no comerse lo que viene detrás
        let mut h = vec![]; while !h.ends_with(b"\r\n\r\n") { let mut b = [0]; w.recv_exact(&mut b).map_err(|_| Error::Server("offline".into(), "El otro equipo no ha respondido".into()))?; h.push(b[0]); if h.len() > 8192 { return Err(off(&"respuesta rara")); } }
        if !h.starts_with(b"HTTP/1.1 101") { return Err(Error::Server("offline".into(), "El otro equipo no ha respondido".into())); }
        Ok(w)
    }
    fn send_all(&mut self, d: &[u8]) -> io::Result<()> { match &mut self.tls { Some(c) => rustls::Stream::new(c.as_mut(), &mut self.tcp).write_all(d), None => self.tcp.write_all(d) } }
    fn recv_exact(&mut self, b: &mut [u8]) -> io::Result<()> { match &mut self.tls { Some(c) => rustls::Stream::new(c.as_mut(), &mut self.tcp).read_exact(b), None => self.tcp.read_exact(b) } }
    fn wants_write(&self) -> bool { self.tls.as_ref().map_or(!self.out.is_empty(), |c| c.wants_write()) }
    fn push(&mut self, d: &[u8]) -> io::Result<()> { match &mut self.tls { Some(c) => c.writer().write_all(d), None => { self.out.extend(d); Ok(()) } } }
    /// Sin bloquear: manda lo que quepa
    fn flush(&mut self) -> io::Result<()> {
        while self.wants_write() { let r = match &mut self.tls { Some(c) => c.write_tls(&mut self.tcp), None => { let (a, _) = self.out.as_slices(); let r = self.tcp.write(a); if let Ok(n) = r { self.out.drain(..n); } r } }; match r { Ok(0) => return Err(io::ErrorKind::WriteZero.into()), Ok(_) => {} Err(e) if e.kind() == io::ErrorKind::WouldBlock => break, Err(e) => return Err(e) } } Ok(())
    }
    fn pull(&mut self, to: &mut Vec<u8>) -> io::Result<()> {
        let mut b = [0; 32 << 10];
        loop {
            let r = match &mut self.tls { Some(c) => match c.read_tls(&mut self.tcp) { Ok(0) => Ok(0), Ok(_) => { c.process_new_packets().map_err(io::Error::other)?; loop { match c.reader().read(&mut b) { Ok(0) => { self.eof = true; break; } Ok(n) => to.extend(&b[..n]), Err(e) if e.kind() == io::ErrorKind::WouldBlock => break, Err(e) => return Err(e) } } if self.eof { return Ok(()); } continue } Err(e) => Err(e) }, None => self.tcp.read(&mut b) };
            match r { Ok(0) => { self.eof = true; return Ok(()); } Ok(n) => to.extend(&b[..n]), Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()), Err(e) if e.kind() == io::ErrorKind::Interrupted => {} Err(e) => return Err(e) }
            if to.len() > 1 << 20 { return Ok(()); }
        }
    }
}

struct Half { c: XChaCha20Poly1305, n: u64 }
impl Half {
    fn new(k: &Key) -> Self { Half { c: XChaCha20Poly1305::new((&k.0).into()), n: 0 } }
    fn nonce(&mut self) -> XNonce { let mut b = [0; 24]; b[..8].copy_from_slice(&self.n.to_le_bytes()); self.n += 1; b.into() }
    fn seal(&mut self, d: &[u8]) -> Vec<u8> { let n = self.nonce(); let c = self.c.encrypt(&n, d).expect("cifrar"); [&(c.len() as u32).to_le_bytes()[..], &c].concat() }
    fn open(&mut self, d: &[u8]) -> Option<Vec<u8>> { let n = self.nonce(); self.c.decrypt(&n, d).ok() }
}

/// Une una conexión local con la sala hasta que uno de los dos cierra. `caller`: quien llamó
pub fn bridge(s: &Session, mut w: Wire, room: &str, caller: bool, mut app: TcpStream) -> Result<()> {
    let io = |e: io::Error| Error::Offline(e.to_string());
    // cada extremo pone 32 bytes al azar: la clave es nueva en cada conexión aunque alguien repita lo grabado
    let mine = crypto::random::<32>(); w.send_all(&mine).map_err(io)?; let mut other = [0; 32]; w.recv_exact(&mut other).map_err(io)?; if mine == other { return Err(local("El puente no es fiable")); }
    let (a, b) = if caller { (mine, other) } else { (other, mine) }; let k = s.key("puente"); let side = |n: &str| Half::new(&k.sub(&format!("{room}/{}/{}/{n}", hex::encode(a), hex::encode(b)))); let (mut tx, mut rx) = if caller { (side("ida"), side("vuelta")) } else { (side("vuelta"), side("ida")) };
    w.tcp.set_nonblocking(true).map_err(io)?; app.set_nonblocking(true).map_err(io)?; let _ = app.set_nodelay(true);
    let (mut net, mut to_app, mut last) = (Vec::new(), VecDeque::<u8>::new(), Instant::now()); let mut heard = Instant::now(); let mut closing = false;
    // lo que llegó pegado al saludo
    w.pull(&mut net).map_err(io)?;
    loop {
        while net.len() >= 4 {
            let n = u32::from_le_bytes(net[..4].try_into().unwrap()) as usize; if !(16..=FRAME + 16).contains(&n) { return Err(local("El puente no es fiable")); } if net.len() < 4 + n { break; }
            let d = rx.open(&net[4..4 + n]).ok_or_else(|| local("El puente no es fiable"))?; net.drain(..4 + n); to_app.extend(d); heard = Instant::now();
        }
        while !to_app.is_empty() { let r = app.write(to_app.as_slices().0); match r { Ok(0) => return Ok(()), Ok(n) => { to_app.drain(..n); } Err(e) if e.kind() == io::ErrorKind::WouldBlock => break, Err(_) => return Ok(()) } }
        w.flush().map_err(io)?; if w.eof && to_app.is_empty() || closing && !w.wants_write() { return Ok(()); }
        // un latido cada 30 s mantiene abierta la conexión; si el otro lleva dos minutos callado, se da por perdido
        if last.elapsed() > Duration::from_secs(30) { w.push(&tx.seal(&[])).map_err(io)?; last = Instant::now(); } if heard.elapsed() > Duration::from_secs(120) { return Err(Error::Offline("el otro equipo no responde".into())); }
        let full = w.out.len() > 1 << 20 || w.wants_write(); let mut p = [libc::pollfd { fd: w.tcp.as_raw_fd(), events: if to_app.len() < 1 << 20 { libc::POLLIN } else { 0 } | if w.wants_write() { libc::POLLOUT } else { 0 }, revents: 0 },
            libc::pollfd { fd: app.as_raw_fd(), events: if full || closing { 0 } else { libc::POLLIN } | if to_app.is_empty() { 0 } else { libc::POLLOUT }, revents: 0 }];
        unsafe { libc::poll(p.as_mut_ptr(), 2, 5000) };
        if p[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 { w.pull(&mut net).map_err(io)?; }
        if p[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 && !full { let mut b = [0; FRAME]; match app.read(&mut b) { Ok(0) => closing = true, Ok(n) => { w.push(&tx.seal(&b[..n])).map_err(io)?; last = Instant::now(); } Err(e) if e.kind() == io::ErrorKind::WouldBlock => {} Err(_) => closing = true } }
    }
}
/// Llama a otro equipo y une con él la conexión local
pub fn call(s: &Session, device: &str, kind: &str, app: TcpStream) -> Result<()> {
    let room = crypto::new_id(); signal(s, device, kind, &room)?; let w = Wire::open(s, &room)?; bridge(s, w, &room, true, app)
}
/// Contesta a una llamada uniéndola con un servicio de este equipo
pub fn answer(s: &Session, room: &str, port: u16) -> Result<()> { let app = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(5)).map_err(local)?; bridge(s, Wire::open(s, room)?, room, false, app) }

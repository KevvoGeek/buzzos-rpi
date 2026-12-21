//! buzz-rdpd — servidor de escritorio remoto de BuzzOS (RDP). Comparte la sesión abierta: lo arranca buzz-session
//! con el usuario de la sesión si está activado en Configuración › Sistema › Escritorio remoto.
//!   buzz-rdpd            sirve según ~/.config/buzzos/remote/server.json (termina si está desactivado)
//!   buzz-rdpd --status   «on|off PUERTO USUARIO HUELLA»
//!   buzz-rdpd --enable   activa (contraseña por la entrada estándar; vacía = conservar la que haya)
//!   buzz-rdpd --disable
//! Siempre exige NLA: el cliente se autentica dentro de TLS antes de ver nada o de ocupar la sesión.
use buzz_rdp::{clip, fingerprint, hex, keys, server_conf::ServerConf, unhex, write_private};
use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp_server::*;
use std::{
    collections::HashMap, io::{BufRead, BufReader, Write}, net::{IpAddr, SocketAddr}, num::{NonZeroU16, NonZeroUsize},
    os::unix::{fs::FileExt, net::UnixStream}, path::PathBuf, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Arc, Mutex}, time::{Duration, Instant},
};
use tokio::sync::mpsc;

fn runtime() -> PathBuf { PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() }))) }
fn user() -> String {
    let p = unsafe { libc::getpwuid(libc::getuid()) };
    if p.is_null() { return "usuario".into(); }
    unsafe { std::ffi::CStr::from_ptr((*p).pw_name) }.to_string_lossy().into_owned()
}

// -------------------------------------------------------------------- enlace con el escritorio (buzz-shell)

type ClipDone = Box<dyn FnOnce(String) + Send>;
#[derive(Default)]
struct Link {
    sock: Mutex<Option<UnixStream>>,
    peer: Mutex<String>,
    has_text: AtomicBool,
    waiting: Mutex<Vec<ClipDone>>,
    events: Mutex<Option<mpsc::UnboundedSender<ServerEvent>>>,
}
impl Link {
    fn send(&self, line: &str) {
        let mut g = self.sock.lock().unwrap();
        if let Some(s) = g.as_mut() { if s.write_all(format!("{line}\n").as_bytes()).is_err() { *g = None; } }
    }
    fn close(&self) { if let Some(s) = self.sock.lock().unwrap().take() { let _ = s.shutdown(std::net::Shutdown::Both); } self.waiting.lock().unwrap().clear(); }
    fn clip_sender(self: &Arc<Self>) -> clip::Send_ {
        let l = self.clone();
        Arc::new(move |m: ClipboardMessage| { if let Some(e) = l.events.lock().unwrap().as_ref() { let _ = e.send(ServerEvent::Clipboard(m)); } })
    }
}
impl clip::Local for Link {
    fn has_text(&self) -> bool { self.has_text.load(SeqCst) }
    fn text(&self, done: ClipDone) { self.waiting.lock().unwrap().push(done); self.send("clipget"); }
    fn store(&self, t: String) { if t.len() <= clip::MAX { self.send(&format!("cliptext {}", hex(t.as_bytes()))); } }
}

// -------------------------------------------------------------------- pantalla

struct Screen { link: Arc<Link> }
struct Updates { rx: mpsc::Receiver<DisplayUpdate>, link: Arc<Link>, id: UnixStream }
impl Drop for Updates {
    // al terminar la sesión el escritorio suelta las teclas y avisa de la desconexión (salvo que ya haya otra)
    fn drop(&mut self) { let _ = self.id.shutdown(std::net::Shutdown::Both); let _ = &self.link; }
}

fn shell_size() -> Option<(u16, u16)> {
    let mut s = UnixStream::connect(runtime().join("buzz-shell.sock")).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    s.write_all(b"outputs\n").ok()?;
    let mut l = String::new(); BufReader::new(s).read_line(&mut l).ok()?;
    let c = l.split_whitespace().find_map(|w| w.strip_prefix("current="))?;
    let (w, h) = c.split('@').next()?.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

#[async_trait::async_trait]
impl RdpServerDisplay for Screen {
    async fn size(&mut self) -> DesktopSize { let (width, height) = shell_size().unwrap_or((1280, 800)); DesktopSize { width, height } }
    async fn updates(&mut self, _c: DisplayContext) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let err = |e: std::io::Error| ServerError::io("escritorio", e);
        self.link.close();
        let mut s = UnixStream::connect(runtime().join("buzz-shell.sock")).map_err(err)?;
        let who = self.link.peer.lock().unwrap().clone();
        s.write_all(format!("remote {who}\n").as_bytes()).map_err(err)?;
        let mut rd = BufReader::new(s.try_clone().map_err(err)?);
        let mut l = String::new();
        s.set_read_timeout(Some(Duration::from_secs(10))).map_err(err)?;
        rd.read_line(&mut l).map_err(err)?;
        if l.trim() != "ok" { return Err(ServerError::reason("escritorio", format!("el escritorio no acepta la conexión: {}", l.trim()))); }
        s.set_read_timeout(None).map_err(err)?;
        let raw = std::fs::File::open(runtime().join("buzz-remote.raw")).map_err(err)?;
        let id = s.try_clone().map_err(err)?;
        let first = shell_size();
        *self.link.sock.lock().unwrap() = Some(s);
        self.link.send("frame full");
        let (tx, rx) = mpsc::channel(2);
        let link = self.link.clone();
        std::thread::spawn(move || reader(rd, raw, link, tx, first));
        Ok(Box::new(Updates { rx, link: self.link.clone(), id }))
    }
    // la resolución es la de la pantalla de este equipo: el cliente escala la imagen
    async fn offers_display_control(&mut self) -> bool { false }
    fn request_redraw(&mut self, _a: ironrdp::pdu::geometry::InclusiveRectangle) { self.link.send("frame full"); }
}

/// Lee lo que manda el escritorio: fotogramas (zona cambiada) y portapapeles
fn reader(mut rd: BufReader<UnixStream>, raw: std::fs::File, link: Arc<Link>, tx: mpsc::Sender<DisplayUpdate>, mut size: Option<(u16, u16)>) {
    let mut cursor = String::new();
    let mut l = String::new();
    loop {
        l.clear();
        match rd.read_line(&mut l) { Ok(0) | Err(_) => return, Ok(_) => {} }
        let mut it = l.split_whitespace();
        match it.next() {
            Some("frame") => {
                let v: Vec<u16> = it.by_ref().take(6).filter_map(|x| x.parse().ok()).collect();
                let &[w, h, x, y, zw, zh] = &v[..] else { return };
                let cur = it.next().unwrap_or("default").to_string();
                let resized = size.is_some_and(|s| s != (w, h));
                size = Some((w, h));
                if resized {
                    if tx.blocking_send(DisplayUpdate::Resize(DesktopSize { width: w, height: h })).is_err() { return; }
                    link.send("frame full"); continue;
                }
                if cur != cursor {
                    let u = match cur.as_str() { "hidden" => DisplayUpdate::HidePointer, "text" => DisplayUpdate::RGBAPointer(ibeam()), _ => DisplayUpdate::DefaultPointer };
                    cursor = cur;
                    if tx.blocking_send(u).is_err() { return; }
                }
                if let (Some(nw), Some(nh)) = (NonZeroU16::new(zw), NonZeroU16::new(zh)) {
                    let (stride, row) = (w as usize * 4, zw as usize * 4);
                    let mut data = vec![0u8; row * zh as usize];
                    for (j, r) in data.chunks_exact_mut(row).enumerate() {
                        if raw.read_exact_at(r, ((y as usize + j) * stride + x as usize * 4) as u64).is_err() { return; }
                    }
                    let b = BitmapUpdate { x, y, width: nw, height: nh, format: PixelFormat::BgrA32, data: data.into(), stride: NonZeroUsize::new(row).unwrap() };
                    if tx.blocking_send(DisplayUpdate::Bitmap(b)).is_err() { return; }
                }
                // el siguiente se pide cuando este ya está en cola: con una red lenta baja solo la frecuencia
                link.send("frame");
            }
            Some("clip") => { link.has_text.store(true, SeqCst); clip::announce(&link.clip_sender()); }
            Some("cliptext") => {
                let t = it.next().and_then(unhex).map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default();
                let w = std::mem::take(&mut *link.waiting.lock().unwrap());
                for d in w { d(t.clone()); }
            }
            _ => {}
        }
    }
}

/// Cursor de texto (barra en I) de 16×20, blanco con borde negro. Filas de abajo arriba, BGRA
fn ibeam() -> RGBAPointer {
    const ART: [&str; 20] = ["................", "...####.####....", "...#ooo#ooo#....", "...####o####....", "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......",
        "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......", "......#o#.......", "...####o####....", "...#ooo#ooo#....", "...####.####....", "................"];
    let data = ART.iter().rev().flat_map(|r| r.bytes().flat_map(|c| match c { b'#' => [0, 0, 0, 255], b'o' => [255, 255, 255, 255], _ => [0u8; 4] })).collect();
    RGBAPointer { cache_index: 0, width: 16, height: 20, hot_x: 7, hot_y: 10, data }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> { Ok(self.rx.recv().await) }
}

// -------------------------------------------------------------------- teclado y ratón

struct Input { link: Arc<Link>, high: Option<u16> }
fn btn(b: MouseButton) -> u32 { match b { MouseButton::Left => 0x110, MouseButton::Right => 0x111, MouseButton::Middle => 0x112, MouseButton::X1 => 0x113, MouseButton::X2 => 0x114, _ => 0x110 } }
impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, e: KeyboardEvent) {
        match e {
            KeyboardEvent::Pressed { code, extended, extended1 } => if let Some(k) = keys::to_evdev(code, extended, extended1) { self.link.send(&format!("key {k} 1")); },
            KeyboardEvent::Released { code, extended, extended1 } => if let Some(k) = keys::to_evdev(code, extended, extended1) { self.link.send(&format!("key {k} 0")); },
            // teclados de móvil: caracteres UTF-16 sueltos
            KeyboardEvent::UnicodePressed(u) => {
                let c = match (self.high.take(), u) { (None, 0xd800..=0xdbff) => { self.high = Some(u); return; } (Some(h), l) => char::decode_utf16([h, l]).next(), (None, u) => char::decode_utf16([u]).next() };
                if let Some(Ok(c)) = c { self.link.send(&format!("char {:x}", c as u32)); }
            }
            _ => {}
        }
    }
    fn mouse(&mut self, e: MouseEvent) {
        match e {
            MouseEvent::Move { x, y } => self.link.send(&format!("move {x} {y}")),
            MouseEvent::Button { x, y, button, pressed } => self.link.send(&format!("move {x} {y}\nbutton {} {}", btn(button), pressed as u8)),
            // en RDP positivo es hacia arriba; en Wayland, hacia abajo
            MouseEvent::VerticalScroll { value } => self.link.send(&format!("axis {} 0", -(value as i32))),
            MouseEvent::HorizontalScroll { value } => self.link.send(&format!("axis 0 {value}")),
            _ => {}
        }
    }
}

// -------------------------------------------------------------------- portapapeles y conexiones

struct Clip { link: Arc<Link> }
impl CliprdrBackendFactory for Clip { fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> { Box::new(clip::Backend { local: self.link.clone(), send: self.link.clip_sender() }) } }
impl ServerEventSender for Clip { fn set_sender(&mut self, s: mpsc::UnboundedSender<ServerEvent>) { *self.link.events.lock().unwrap() = Some(s); } }
impl CliprdrServerFactory for Clip {}

/// Registro y freno de intentos: como mucho 8 conexiones por minuto desde la misma dirección
struct Guard { link: Arc<Link>, seen: HashMap<IpAddr, Vec<Instant>> }
impl ConnectionHandler for Guard {
    fn on_accept(&mut self, peer: SocketAddr) -> bool {
        let min = Duration::from_secs(60);
        self.seen.retain(|_, v| { v.retain(|t| t.elapsed() < min); !v.is_empty() });
        let v = self.seen.entry(peer.ip()).or_default();
        if v.len() >= 8 { eprintln!("buzz-rdpd: demasiados intentos desde {}", peer.ip()); return false; }
        v.push(Instant::now());
        eprintln!("buzz-rdpd: conexión desde {peer}");
        let ip = match peer.ip() { IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a)), a => a };
        *self.link.peer.lock().unwrap() = ip.to_string();
        true
    }
    fn on_authenticated(&mut self, ok: bool, why: Option<&str>) { eprintln!("buzz-rdpd: autenticación {} {}", if ok { "correcta" } else { "RECHAZADA" }, why.unwrap_or("")); }
    fn on_disconnected(&mut self, peer: SocketAddr, d: Duration, e: Option<&ServerError>) -> PostConnectionAction {
        eprintln!("buzz-rdpd: {peer} desconectado tras {} s{}", d.as_secs(), e.map(|e| format!(" ({})", e.report())).unwrap_or_default());
        PostConnectionAction::Continue
    }
}

/// Certificado propio del equipo, creado la primera vez
fn identity() -> anyhow::Result<TlsIdentityCtx> {
    let dir = buzz_rdp::config_dir();
    let (c, k) = (dir.join("server-cert.pem"), dir.join("server-key.pem"));
    if !c.exists() || !k.exists() {
        let host = std::fs::read_to_string("/etc/hostname").map(|h| h.trim().to_string()).ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "buzzos".into());
        let key = rcgen::KeyPair::generate()?;
        let mut p = rcgen::CertificateParams::new(vec![host.clone()])?;
        p.distinguished_name = rcgen::DistinguishedName::new();
        p.distinguished_name.push(rcgen::DnType::CommonName, host);
        write_private(&k, key.serialize_pem().as_bytes())?;
        write_private(&c, p.self_signed(&key)?.pem().as_bytes())?;
    }
    TlsIdentityCtx::init_from_paths(&c, &k).map_err(|e| anyhow::anyhow!("{}", e.report()))
}

fn main() {
    let mut conf = ServerConf::load();
    let fail = |e: String| -> ! { eprintln!("buzz-rdpd: {e}"); std::process::exit(1) };
    match std::env::args().nth(1).as_deref() {
        Some("--status") => {
            let fp = identity().map(|i| fingerprint(&i.certs[0])).unwrap_or_else(|_| "-".into());
            println!("{} {} {} {fp}", if conf.enabled { "on" } else { "off" }, conf.port, user()); return;
        }
        Some("--enable") => {
            let mut p = String::new();
            let _ = std::io::stdin().read_line(&mut p);
            let p = p.trim_end_matches(['\r', '\n']);
            if !p.is_empty() { conf.password = p.into(); }
            if conf.password.chars().count() < 8 { fail("la contraseña debe tener al menos 8 caracteres".into()); }
            conf.enabled = true;
            if let Err(e) = conf.save() { fail(e); }
            println!("ok"); return;
        }
        Some("--disable") => { conf.enabled = false; if let Err(e) = conf.save() { fail(e); } println!("ok"); return; }
        Some(o) => fail(format!("opción desconocida: {o} (usa --status, --enable o --disable)")),
        None => {}
    }
    if !conf.enabled || conf.password.chars().count() < 8 { eprintln!("buzz-rdpd: el escritorio remoto está desactivado"); return; }
    if unsafe { libc::getuid() } == 0 { fail("no se comparte la sesión de root".into()); }
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "error".into())).init();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");
    if let Err(e) = rt.block_on(serve(conf)) { fail(format!("{e:#}")); }
}

async fn serve(conf: ServerConf) -> anyhow::Result<()> {
    let id = identity()?;
    let acceptor = id.make_acceptor().map_err(|e| anyhow::anyhow!("{}", e.report()))?;
    let link = Arc::new(Link::default());
    // IPv6 con IPv4 incluido; si el equipo no tiene IPv6, solo IPv4
    let v6 = std::net::TcpListener::bind("[::]:0").is_ok();
    let addr: SocketAddr = if v6 { ([0u16; 8], conf.port).into() } else { ([0, 0, 0, 0], conf.port).into() };
    let mut srv = RdpServer::builder().with_addr(addr)
        .with_hybrid(acceptor, id.pub_key.clone())
        .with_input_handler(Input { link: link.clone(), high: None })
        .with_display_handler(Screen { link: link.clone() })
        .with_cliprdr_factory(Some(Box::new(Clip { link: link.clone() })))
        .with_connection_handler(Some(Box::new(Guard { link: link.clone(), seen: HashMap::new() })))
        .build();
    srv.set_credentials(Some(Credentials { username: user(), password: conf.password, domain: None }));
    eprintln!("buzz-rdpd: escuchando en el puerto {}", conf.port);
    Box::pin(srv.run()).await.map_err(|e| anyhow::anyhow!("{}", e.report()))
}

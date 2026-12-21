//! buzz-rdp-session — ventana de una sesión remota. La abre buzz-rdp y le pasa la conexión (JSON) por la entrada
//! estándar; contesta con líneas JSON: {"ev":"cert|connected|failed|closed", …}. Es un proceso aparte para recibir
//! las teclas por su posición física (así valen todas las distribuciones) y pintar la imagen directamente.
use buzz_rdp::{clip, fingerprint, keys, Connect};
use ironrdp::{client::{config::{ConfigBuilder, Destination}, output_channel::output_channel, rdp::{RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent}},
    cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory}, connector::ConnectorErrorKind,
    input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations}};
use std::{io::Write, num::NonZeroU32, rc::Rc, sync::{Arc, Mutex}, time::{Duration, Instant}};
use winit::{
    application::ApplicationHandler, dpi::{LogicalSize, PhysicalPosition},
    event::{ElementState, MouseButton as WB, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{KeyCode, PhysicalKey}, platform::{scancode::PhysicalKeyExtScancode, wayland::WindowAttributesExtWayland},
    window::{CustomCursor, Fullscreen, Window, WindowId},
};

fn say(v: serde_json::Value) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }

enum Msg { Out(RdpOutputEvent), Cert { fp: String, why: String }, End }

struct App {
    conf: Connect,
    proxy: EventLoopProxy<Msg>,
    input: Option<RdpInputSender>,
    db: Database,
    win: Option<Rc<Window>>,
    surf: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    fb: Vec<u32>,
    size: (u32, u32),
    asked: (u16, u16),
    /// el otro equipo no cambia de resolución (p. ej. BuzzOS): la imagen se escala
    fixed: bool,
    resize_at: Option<Instant>,
    full: bool,
    /// barra de conexión visible (pantalla completa, ratón arriba del todo)
    bar: bool,
    mouse: (f64, f64),
    clip: Arc<LocalClip>,
    send_clip: Option<clip::Send_>,
    font: fontdue::Font,
    cert: bool,
    done: bool,
    mods: (bool, bool),
}

#[derive(Default)]
struct LocalClip { cb: Mutex<Option<smithay_clipboard::Clipboard>>, last: Mutex<String> }
unsafe impl Send for LocalClip {}
unsafe impl Sync for LocalClip {}
impl LocalClip { fn load(&self) -> Option<String> { self.cb.lock().unwrap().as_ref()?.load().ok().filter(|t| !t.is_empty() && t.len() <= clip::MAX) } }
impl clip::Local for LocalClip {
    fn has_text(&self) -> bool { !self.last.lock().unwrap().is_empty() }
    fn text(&self, done: Box<dyn FnOnce(String) + Send>) { let t = self.last.lock().unwrap().clone(); done(t); }
    fn store(&self, t: String) { *self.last.lock().unwrap() = t.clone(); if let Some(c) = self.cb.lock().unwrap().as_ref() { c.store(t); } }
}
struct ClipFactory { local: Arc<LocalClip>, send: clip::Send_ }
impl CliprdrBackendFactory for ClipFactory { fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> { Box::new(clip::Backend { local: self.local.clone(), send: self.send.clone() }) } }

const BAR_H: u32 = 34;

impl App {
    fn start(&mut self, w: u16, h: u16) {
        let c = self.conf.clone();
        let proxy = self.proxy.clone();
        self.asked = (w, h);
        let (tx, mut rx) = output_channel(64);
        let host = if c.host.contains(':') { format!("[{}]:{}", c.host, c.port) } else { format!("{}:{}", c.host, c.port) };
        let (p2, trusted) = (proxy.clone(), c.trusted.clone());
        let cfg = Destination::new(host).map_err(|e| e.to_string()).and_then(|d| {
            let mut b = ConfigBuilder::new().with_destination(d).with_username(c.user.clone()).with_password(c.password.clone())
                .with_desktop_width(w).with_desktop_height(h).with_credssp(true).with_tls(true).with_autologon(true).with_server_pointer(true)
                // identificación del cliente; versión y ruta, como las de FreeRDP, que es lo que esperan los Windows antiguos
                .with_client_name(std::fs::read_to_string("/etc/hostname").map(|h| h.trim().chars().take(15).collect::<String>()).unwrap_or_default())
                .with_client_build(18363).with_client_dir("C:\\Windows\\System32\\mstscax.dll").with_platform(ironrdp::pdu::rdp::capability_sets::MajorPlatformType::UNIX)
                .with_sound(c.sound).with_tcp_connect_attempt_timeout(Duration::from_secs(12))
                .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
                // certificado propio (lo normal en Windows y BuzzOS): solo vale si el usuario ya aceptó esa misma huella
                .with_certificate_validation_callback(Arc::new(move |der: &[u8], _host: &str, why: &str| {
                    let fp = fingerprint(der);
                    if trusted.as_deref() == Some(fp.as_str()) { return true; }
                    let _ = p2.send_event(Msg::Cert { fp, why: why.to_string() });
                    false
                }));
            if !c.domain.is_empty() { b = b.with_domain(c.domain.clone()); }
            b.build().map_err(|e| e.to_string())
        });
        let cfg = match cfg { Ok(c) => c, Err(e) => { say(serde_json::json!({"ev": "failed", "msg": e})); self.done = true; return; } };
        let mut client = RdpClient::new(cfg, tx).with_desktop_updates();
        let input = client.input_sender();
        if c.clipboard {
            let i = input.clone();
            let send: clip::Send_ = Arc::new(move |m: ClipboardMessage| { let _ = i.try_send(RdpInputEvent::Clipboard(m)); });
            self.send_clip = Some(send.clone());
            client = client.with_cliprdr_backend_factory(Box::new(ClipFactory { local: self.clip.clone(), send }));
        }
        self.input = Some(input);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");
            rt.block_on(async move {
                let p = proxy.clone();
                let pump = tokio::spawn(async move { while let Some(e) = rx.recv().await { if p.send_event(Msg::Out(e)).is_err() { break; } } });
                // el futuro del cliente no es Send: se ejecuta en este hilo
                Box::pin(client.run()).await;
                let _ = tokio::time::timeout(Duration::from_secs(2), pump).await;
                let _ = proxy.send_event(Msg::End);
            });
        });
    }

    fn send(&self, e: RdpInputEvent) { if let Some(i) = &self.input { let _ = i.try_send(e); } }
    fn ops(&mut self, o: impl IntoIterator<Item = Operation>) { let ev = self.db.apply(o); if !ev.is_empty() { self.send(RdpInputEvent::FastPath(ev)); } }

    fn open_window(&mut self, el: &ActiveEventLoop) {
        if self.win.is_some() { return; }
        let a = Window::default_attributes().with_title(format!("{} - Conexión a Escritorio remoto", self.conf.host)).with_name("buzz-rdp-session", "")
            .with_inner_size(LogicalSize::new(self.size.0.max(320), self.size.1.max(200))).with_min_inner_size(LogicalSize::new(320, 200))
            .with_fullscreen(self.full.then_some(Fullscreen::Borderless(None)));
        let w = match el.create_window(a) { Ok(w) => Rc::new(w), Err(e) => { self.finish(el, "failed", &e.to_string()); return; } };
        let s = softbuffer::Context::new(w.clone()).and_then(|c| softbuffer::Surface::new(&c, w.clone()));
        match s { Ok(s) => self.surf = Some(s), Err(e) => { self.finish(el, "failed", &e.to_string()); return; } }
        use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        if let Ok(RawDisplayHandle::Wayland(d)) = w.display_handle().map(|h| h.as_raw()) {
            // el portapapeles se cierra en `exiting`, antes que la conexión Wayland de winit
            *self.clip.cb.lock().unwrap() = Some(unsafe { smithay_clipboard::Clipboard::new(d.display.as_ptr()) });
        }
        w.request_redraw();
        self.win = Some(w);
        say(serde_json::json!({"ev": "connected", "width": self.size.0, "height": self.size.1}));
    }

    fn finish(&mut self, el: &ActiveEventLoop, ev: &str, msg: &str) {
        if !self.done { self.done = true; say(serde_json::json!({"ev": ev, "msg": msg})); }
        el.exit();
    }

    /// Zona de la ventana que ocupa la imagen (x, y, ancho, alto)
    fn view(&self) -> (u32, u32, u32, u32) {
        let Some(w) = &self.win else { return (0, 0, 1, 1) };
        let s = w.inner_size(); let (ww, wh, iw, ih) = (s.width.max(1), s.height.max(1), self.size.0.max(1), self.size.1.max(1));
        if (ww, wh) == (iw, ih) { return (0, 0, iw, ih); }
        let k = (ww as f64 / iw as f64).min(wh as f64 / ih as f64);
        let (vw, vh) = (((iw as f64 * k) as u32).clamp(1, ww), ((ih as f64 * k) as u32).clamp(1, wh));
        ((ww - vw) / 2, (wh - vh) / 2, vw, vh)
    }
    fn remote_pos(&self, x: f64, y: f64) -> MousePosition {
        let (vx, vy, vw, vh) = self.view();
        let f = |p: f64, o: u32, v: u32, n: u32| (((p - o as f64) * n as f64 / v as f64) as i64).clamp(0, n as i64 - 1) as u16;
        MousePosition { x: f(x, vx, vw, self.size.0.max(1)), y: f(y, vy, vh, self.size.1.max(1)) }
    }

    fn image(&mut self, buf: &[u32], w: u32, h: u32, r: Option<(u32, u32, u32, u32)>) {
        if self.size != (w, h) || self.fb.len() != (w * h) as usize { self.size = (w, h); self.fb = vec![0; (w * h) as usize]; }
        let (x, y, rw, rh) = r.unwrap_or((0, 0, w, h));
        if buf.len() != (rw * rh) as usize || x + rw > w || y + rh > h { return; }
        for j in 0..rh as usize {
            let d = (y as usize + j) * w as usize + x as usize;
            self.fb[d..d + rw as usize].copy_from_slice(&buf[j * rw as usize..(j + 1) * rw as usize]);
        }
        if let Some(w) = &self.win { w.request_redraw(); }
    }

    /// Botones de la barra: restaurar, minimizar, cerrar (x inicial, ancho)
    fn bar_rect(&self, ww: u32) -> (u32, u32) { let w = 420.min(ww); ((ww - w) / 2, w) }

    fn draw(&mut self) {
        let (vx, vy, vw, vh) = self.view();
        let Some(win) = self.win.clone() else { return };
        let s = win.inner_size(); let (ww, wh) = (s.width.max(1), s.height.max(1));
        let (bx, bw) = self.bar_rect(ww);
        let Some(surf) = self.surf.as_mut() else { return };
        if surf.resize(NonZeroU32::new(ww).unwrap(), NonZeroU32::new(wh).unwrap()).is_err() { return; }
        let Ok(mut b) = surf.buffer_mut() else { return };
        let (iw, ih) = self.size;
        if self.fb.len() == (iw * ih) as usize && iw > 0 {
            if (vw, vh, ww, wh) == (iw, ih, iw, ih) { b.copy_from_slice(&self.fb); }
            else {
                b.fill(0);
                // escalado bilineal con enteros (8 bits de fracción)
                let xs: Vec<(usize, u32)> = (0..vw).map(|x| { let p = ((x as u64 * 2 + 1) * iw as u64 * 256 / (vw as u64 * 2)).saturating_sub(128).min((iw as u64 - 1) * 256); ((p >> 8) as usize, (p & 255) as u32) }).collect();
                for y in 0..vh {
                    let p = ((y as u64 * 2 + 1) * ih as u64 * 256 / (vh as u64 * 2)).saturating_sub(128).min((ih as u64 - 1) * 256);
                    let (y0, fy) = ((p >> 8) as usize, (p & 255) as u32);
                    let y1 = (y0 + 1).min(ih as usize - 1);
                    let (r0, r1) = (&self.fb[y0 * iw as usize..(y0 + 1) * iw as usize], &self.fb[y1 * iw as usize..(y1 + 1) * iw as usize]);
                    let o = ((y + vy) * ww + vx) as usize;
                    for (d, &(x0, fx)) in b[o..o + vw as usize].iter_mut().zip(&xs) {
                        let x1 = (x0 + 1).min(iw as usize - 1);
                        let l = |a: u32, b: u32, f: u32| { let m = 0xff00ffu32; ((((a & m) * (256 - f) + (b & m) * f) >> 8) & m) | ((((a >> 8) & m) * (256 - f) + ((b >> 8) & m) * f) & 0xff00ff00) };
                        *d = l(l(r0[x0], r0[x1], fx), l(r1[x0], r1[x1], fx), fy) & 0xffffff;
                    }
                }
            }
        } else { b.fill(0x202020); }
        if self.bar && self.full {
            for y in 0..BAR_H.min(wh) { for x in bx..bx + bw { b[(y * ww + x) as usize] = if y == BAR_H - 1 { 0x0078d4 } else { 0x2b2b2b }; } }
            let mut put = |x: i32, y: i32, a: u32| if x >= 0 && y >= 0 && (x as u32) < ww && (y as u32) < wh { let d = &mut b[(y as u32 * ww + x as u32) as usize]; let m = |s: u32| { let v = (*d >> s) & 255; (v + (255 - v) * a / 255) << s }; *d = m(16) | m(8) | m(0); };
            let mut tx = bx as f32 + 14.0;
            for ch in self.conf.host.chars().take(32) {
                let (m, g) = self.font.rasterize(ch, 14.0);
                for j in 0..m.height { for i in 0..m.width { put(tx as i32 + m.xmin + i as i32, 22 - m.height as i32 - m.ymin + j as i32, g[j * m.width + i] as u32); } }
                tx += m.advance_width;
            }
            let r = (bx + bw) as i32;
            for i in 0..10 { put(r - 115, 12 + i, 255); put(r - 106, 12 + i, 255); put(r - 115 + i, 12, 255); put(r - 115 + i, 21, 255); // ventana
                put(r - 75 + i, 17, 255); // minimizar
                put(r - 29 + i, 12 + i, 255); put(r - 20 - i, 12 + i, 255); } // cerrar
        }
        win.pre_present_notify();
        let _ = b.present();
    }

    fn toggle_full(&mut self) {
        let ev = self.db.release_all(); if !ev.is_empty() { self.send(RdpInputEvent::FastPath(ev)); }
        self.full = !self.full; self.bar = false;
        if let Some(w) = &self.win { w.set_fullscreen(self.full.then_some(Fullscreen::Borderless(None))); w.request_redraw(); }
    }

    fn check_clip(&self) {
        let Some(s) = &self.send_clip else { return };
        // leer el portapapeles espera a su dueño: en otro hilo
        let (c, s) = (self.clip.clone(), s.clone());
        std::thread::spawn(move || if let Some(t) = c.load() {
            let mut l = c.last.lock().unwrap();
            if *l != t { *l = t; drop(l); clip::announce(&s); }
        });
    }

    fn error_text(k: &ConnectorErrorKind, report: String) -> String {
        match k {
            ConnectorErrorKind::AccessDenied | ConnectorErrorKind::Credssp(_) => "No se pudo iniciar sesión: el usuario o la contraseña no son correctos, o esa cuenta no tiene permiso para conectarse a distancia.".into(),
            ConnectorErrorKind::Negotiation(_) => format!("El equipo remoto no admite el tipo de seguridad que se le pide. ({report})"),
            _ if report.contains("refused") => "El equipo rechazó la conexión. Comprueba que tiene activado el Escritorio remoto.".into(),
            _ if report.contains("lookup") || report.contains("resolve") || report.contains("not known") => "No se encuentra ningún equipo con ese nombre.".into(),
            _ if report.contains("timed out") || report.contains("imeout") || report.contains("unreachable") => "El equipo no contesta. Comprueba que está encendido, en la misma red y con el Escritorio remoto activado.".into(),
            _ => format!("No se pudo conectar: {report}"),
        }
    }
}

impl ApplicationHandler<Msg> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.input.is_some() || self.done { return; }
        let mon = el.available_monitors().next().map(|m| m.size()).filter(|s| s.width > 0).map(|s| (s.width, s.height)).unwrap_or((1280, 800));
        let (w, h) = if self.conf.width > 0 { (self.conf.width as u32, self.conf.height as u32) } else if self.full { mon } else { (mon.0 * 4 / 5, (mon.1 * 4 / 5).saturating_sub(40)) };
        self.size = (w.clamp(640, 8192) & !1, h.clamp(400, 8192) & !1);
        self.start(self.size.0 as u16, self.size.1 as u16);
        if self.done { el.exit(); }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, m: Msg) {
        match m {
            Msg::Cert { fp, why } => { self.cert = true; self.done = true; say(serde_json::json!({"ev": "cert", "fp": fp, "why": why})); el.exit(); }
            Msg::End => self.finish(el, "closed", "La sesión remota ha terminado."),
            Msg::Out(e) => match e {
                RdpOutputEvent::DesktopSize(s) => { self.fixed = (s.width, s.height) != self.asked; }
                RdpOutputEvent::Image { buffer, width, height } => { self.image(&buffer, width.get() as u32, height.get() as u32, None); self.open_window(el); }
                RdpOutputEvent::DesktopUpdate(u) => {
                    let (b, w, h, r) = u.into_parts();
                    self.image(&b, w.get() as u32, h.get() as u32, Some((r.left as u32, r.top as u32, (r.right - r.left) as u32 + 1, (r.bottom - r.top) as u32 + 1)));
                    self.open_window(el);
                }
                RdpOutputEvent::ConnectionFailure(e) => { let t = Self::error_text(e.kind(), e.report().to_string()); self.finish(el, "failed", &t); }
                RdpOutputEvent::PointerDefault => if let Some(w) = &self.win { w.set_cursor(winit::window::CursorIcon::Default); w.set_cursor_visible(true); },
                RdpOutputEvent::PointerHidden => if let Some(w) = &self.win { w.set_cursor_visible(false); },
                RdpOutputEvent::PointerBitmap(p) => if let Some(w) = &self.win {
                    if let Ok(c) = CustomCursor::from_rgba(p.bitmap_data.clone(), p.width, p.height, p.hotspot_x.min(p.width.saturating_sub(1)), p.hotspot_y.min(p.height.saturating_sub(1))) { w.set_cursor(el.create_custom_cursor(c)); w.set_cursor_visible(true); }
                },
                RdpOutputEvent::Terminated(r) => match r { Ok(why) => { eprintln!("fin: {why}"); self.finish(el, "closed", "La sesión remota ha terminado."); } Err(e) => { let t = e.report().to_string(); self.finish(el, "failed", &format!("Se perdió la conexión con el equipo remoto. ({t})")); } },
                _ => {}
            },
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(t) = self.resize_at {
            if Instant::now() >= t {
                self.resize_at = None;
                if let Some(s) = self.win.as_ref().map(|w| w.inner_size()) {
                    let (w, h) = ((s.width.clamp(200, 8192) & !1) as u16, (s.height.clamp(200, 8192) & !1) as u16);
                    if !self.fixed && (w as u32, h as u32) != self.size { self.asked = (w, h); self.send(RdpInputEvent::Resize { width: w, height: h, scale_factor: 100, physical_size: None }); }
                }
            } else { el.set_control_flow(ControlFlow::WaitUntil(t)); return; }
        }
        el.set_control_flow(ControlFlow::Wait);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, e: WindowEvent) {
        match e {
            WindowEvent::CloseRequested => { self.send(RdpInputEvent::Close); self.finish(el, "closed", ""); }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) => {
                if self.conf.width == 0 { self.resize_at = Some(Instant::now() + Duration::from_millis(500)); }
                if let Some(w) = &self.win { w.request_redraw(); }
            }
            WindowEvent::Focused(true) => self.check_clip(),
            WindowEvent::Focused(false) => { let ev = self.db.release_all(); if !ev.is_empty() { self.send(RdpInputEvent::FastPath(ev)); } self.mods = (false, false); }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let down = event.state == ElementState::Pressed;
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::ControlLeft | KeyCode::ControlRight) => self.mods.0 = down,
                    PhysicalKey::Code(KeyCode::AltLeft) => self.mods.1 = down,
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::Pause) if self.mods == (true, true) => { if down && !event.repeat { self.toggle_full(); } return; }
                    _ => {}
                }
                let Some((ext, sc)) = event.physical_key.to_scancode().and_then(keys::to_scancode) else { return };
                let s = Scancode::from_u8(ext, sc);
                self.ops([if down { Operation::KeyPressed(s) } else { Operation::KeyReleased(s) }]);
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => {
                self.mouse = (x, y);
                if self.full {
                    let ww = self.win.as_ref().map(|w| w.inner_size().width).unwrap_or(1);
                    let (bx, bw) = self.bar_rect(ww);
                    let inside = x >= bx as f64 && x < (bx + bw) as f64;
                    let show = if self.bar { inside && y < BAR_H as f64 } else { inside && y < 2.0 };
                    if show != self.bar { self.bar = show; if let Some(w) = &self.win { w.request_redraw(); } }
                    if self.bar { return; }
                }
                let p = self.remote_pos(x, y); self.ops([Operation::MouseMove(p)]);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                if self.bar && self.full {
                    if !down || button != WB::Left { return; }
                    let ww = self.win.as_ref().map(|w| w.inner_size().width).unwrap_or(1);
                    let (bx, bw) = self.bar_rect(ww);
                    let d = (bx + bw) as f64 - self.mouse.0;
                    if d < 44.0 { self.send(RdpInputEvent::Close); self.finish(el, "closed", ""); }
                    else if d < 88.0 { if let Some(w) = &self.win { w.set_minimized(true); } self.bar = false; }
                    else if d < 132.0 { self.toggle_full(); }
                    return;
                }
                let b = match button { WB::Left => MouseButton::Left, WB::Right => MouseButton::Right, WB::Middle => MouseButton::Middle, WB::Back => MouseButton::X1, WB::Forward => MouseButton::X2, _ => return };
                let p = self.remote_pos(self.mouse.0, self.mouse.1);
                self.ops([Operation::MouseMove(p), if down { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) }]);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (h, v) = match delta { MouseScrollDelta::LineDelta(x, y) => (x * 120.0, y * 120.0), MouseScrollDelta::PixelDelta(p) => (p.x as f32 * 8.0, p.y as f32 * 8.0) };
                for (vert, n) in [(true, v), (false, -h)] {
                    let n = n.clamp(-255.0, 255.0) as i16;
                    if n != 0 { self.ops([Operation::WheelRotations(WheelRotations { is_vertical: vert, rotation_units: n })]); }
                }
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) { *self.clip.cb.lock().unwrap() = None; self.surf = None; }
}

fn main() {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "error".into())).init();
    let mut l = String::new();
    let _ = std::io::stdin().read_line(&mut l);
    let conf: Connect = match serde_json::from_str(&l) { Ok(c) => c, Err(_) => { eprintln!("buzz-rdp-session lo abre la aplicación Conexión a Escritorio remoto (buzz-rdp)"); std::process::exit(2); } };
    let el = match EventLoop::<Msg>::with_user_event().build() { Ok(e) => e, Err(e) => { say(serde_json::json!({"ev": "failed", "msg": e.to_string()})); std::process::exit(1); } };
    let font = fontdue::Font::from_bytes(&include_bytes!("../../../buzzos-gui/assets/fonts/Inter-Regular.ttf")[..], Default::default()).expect("fuente");
    let mut app = App { full: conf.fullscreen, conf, proxy: el.create_proxy(), input: None, db: Database::new(), win: None, surf: None, fb: vec![], size: (0, 0), asked: (0, 0), fixed: false, resize_at: None,
        bar: false, mouse: (0.0, 0.0), clip: Default::default(), send_clip: None, font, cert: false, done: false, mods: (false, false) };
    let _ = el.run_app(&mut app);
    // la conexión vive en otro hilo: un momento para que se despida del otro equipo
    if !app.cert { std::thread::sleep(Duration::from_millis(300)); }
    std::process::exit(0);
}

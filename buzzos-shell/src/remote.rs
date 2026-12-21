//! Escritorio remoto: lo que el servidor RDP (buzz-rdpd) necesita del compositor. Va por el socket privado del
//! shell ($XDG_RUNTIME_DIR/buzz-shell.sock, 0600): tras «remote NOMBRE» la conexión queda abierta con estas líneas:
//!   → frame [full]            pide el siguiente fotograma; se contesta cuando haya cambios (o al momento con «full»)
//!   ← frame ANCHO ALTO X Y W H CURSOR   píxeles BGRA en $XDG_RUNTIME_DIR/buzz-remote.raw y zona que cambió
//!   → key CÓDIGO_EVDEV 0|1 · move X Y · button CÓDIGO 0|1 · axis VERTICAL HORIZONTAL (en v120) · char U+ (hex)
//!   → cliptext TEXTO_EN_HEX   copia ese texto en el portapapeles;  → clipget pide el actual
//!   ← clip                    hay texto nuevo en el portapapeles;   ← cliptext TEXTO_EN_HEX
use crate::{ state::{Backend, Buzz}};
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{Axis, AxisSource, ButtonState, KeyState},
        renderer::{damage::OutputDamageTracker, gles::{GlesRenderer, GlesTexture}, Bind, ExportMem, Offscreen, TextureMapping},
    },
    input::{keyboard::xkb, pointer::{AxisFrame, CursorImageStatus}},
    output::Output,
    reexports::calloop::{self, timer::{TimeoutAction, Timer}},
    utils::{Buffer, Rectangle, Size, Transform},
};
use std::{
    collections::HashSet, fs::File, io::{Read, Write},
    os::{fd::OwnedFd, unix::{fs::{FileExt, OpenOptionsExt}, net::UnixStream}},
    path::PathBuf, time::{Duration, Instant},
};

const MAX_LINE: usize = 8 << 20;
pub const MAX_CLIP: usize = 2 << 20;

pub struct Remote {
    id: u64,
    out: UnixStream,
    raw: File,
    buf: Vec<u8>,
    /// fotograma pedido y aún sin contestar (true = entero)
    want: Option<bool>,
    tex: Option<(GlesTexture, OutputDamageTracker, Size<i32, smithay::utils::Physical>)>,
    cursor: &'static str,
    keys: HashSet<u32>,
    buttons: HashSet<u32>,
}

fn runtime() -> PathBuf { PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())) }
pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || s.len() % 2 != 0 { return None; }
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect()
}
/// Escribe sin bloquear el escritorio: si el otro lado no lee, se corta la conexión
fn send(mut s: &UnixStream, line: &str) -> bool { s.write_all(format!("{line}\n").as_bytes()).is_ok() }

impl Buzz {
    pub fn remote_start(&mut self, s: UnixStream, name: &str) {
        self.remote_stop();
        let path = runtime().join("buzz-remote.raw");
        let _ = std::fs::remove_file(&path);
        let Ok(raw) = std::fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&path) else { send(&s, "error no se pudo crear la memoria compartida"); return };
        let (Ok(out), Ok(rd)) = (s.try_clone(), s.try_clone()) else { return };
        if !send(&s, "ok") { return; }
        let _ = s.set_nonblocking(true);
        self.remote_seq += 1;
        let id = self.remote_seq;
        self.remote = Some(Remote { id, out, raw, buf: vec![], want: None, tex: None, cursor: "", keys: HashSet::new(), buttons: HashSet::new() });
        let src = calloop::generic::Generic::new(rd, calloop::Interest::READ, calloop::Mode::Level);
        let _ = self.handle.insert_source(src, move |_, s, st| {
            let mut tmp = [0u8; 65536];
            loop {
                if st.remote.as_ref().map(|r| r.id) != Some(id) { return Ok(calloop::PostAction::Remove); }
                match (&**s).read(&mut tmp) {
                    Ok(0) => { st.remote_stop(); return Ok(calloop::PostAction::Remove); }
                    Ok(n) => st.remote_data(&tmp[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(calloop::PostAction::Continue),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => { st.remote_stop(); return Ok(calloop::PostAction::Remove); }
                }
            }
        });
        // hasta 30 fotogramas por segundo, y solo si se han pedido y hay cambios
        let _ = self.handle.insert_source(Timer::from_duration(Duration::from_millis(33)), move |_, _, st| {
            if st.remote.as_ref().map(|r| r.id) != Some(id) { return TimeoutAction::Drop; }
            st.remote_tick();
            TimeoutAction::ToDuration(Duration::from_millis(33))
        });
        crate::notify::post("Escritorio remoto", "buzz-rdp", "Escritorio remoto conectado", format!("{name} está viendo y controlando este equipo."), crate::notify::Click::App, true);
        self.shell.remote = true;
        self.shell.dirty = true;
    }

    /// Fin de la sesión remota: suelta lo que quedara pulsado
    pub fn remote_stop(&mut self) {
        let Some(r) = self.remote.take() else { return };
        for k in r.keys { self.on_key((k + 8).into(), KeyState::Released, self.now_ms()); }
        for b in r.buttons { self.on_button(b, ButtonState::Released, self.now_ms()); }
        let _ = r.out.shutdown(std::net::Shutdown::Both);
        let _ = std::fs::remove_file(runtime().join("buzz-remote.raw"));
        self.shell.remote = false;
        crate::notify::post("Escritorio remoto", "buzz-rdp", "Escritorio remoto desconectado", "Ya nadie controla este equipo a distancia.", crate::notify::Click::App, true);
        self.shell.dirty = true;
    }

    pub fn now_ms(&self) -> u32 { self.start.elapsed().as_millis() as u32 }

    fn remote_data(&mut self, d: &[u8]) {
        let Some(r) = self.remote.as_mut() else { return };
        r.buf.extend_from_slice(d);
        if r.buf.len() > MAX_LINE { self.remote_stop(); return; }
        let Some(end) = r.buf.iter().rposition(|&b| b == b'\n') else { return };
        let rest = r.buf.split_off(end + 1);
        let lines = std::mem::replace(&mut r.buf, rest);
        for l in String::from_utf8_lossy(&lines).lines() { self.remote_cmd(l); }
    }

    fn remote_cmd(&mut self, l: &str) {
        let mut it = l.split_whitespace();
        let cmd = it.next().unwrap_or("");
        let (a, b) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
        if matches!(cmd, "key" | "char" | "move" | "button" | "axis") {
            // cuenta como uso del equipo: enciende la pantalla y reinicia la inactividad
            self.last_input = Instant::now(); self.slept = false;
            if self.shell.blank { self.shell.blank = false; self.shell.dirty = true; }
        }
        let t = self.now_ms();
        match cmd {
            "frame" => if let Some(r) = self.remote.as_mut() { r.want = Some(a == "full" || r.want == Some(true)); },
            "key" => {
                let Ok(k) = a.parse::<u32>() else { return };
                if k == 0 || k > 247 { return; }
                let Some(r) = self.remote.as_mut() else { return };
                let down = b == "1";
                // la repetición la genera cada aplicación: las pulsaciones repetidas no se reenvían
                if if down { !r.keys.insert(k) } else { !r.keys.remove(&k) } { return; }
                self.on_key((k + 8).into(), if down { KeyState::Pressed } else { KeyState::Released }, t);
            }
            "char" => if let Some(c) = u32::from_str_radix(a, 16).ok().and_then(char::from_u32) { self.remote_char(c); },
            "move" => {
                let (Ok(x), Ok(y)) = (a.parse::<i32>(), b.parse::<i32>()) else { return };
                let (w, h) = self.output_size();
                self.on_motion((x.clamp(0, w - 1) as f64, y.clamp(0, h - 1) as f64).into(), t);
            }
            "button" => {
                let Ok(k) = a.parse::<u32>() else { return };
                if !(0x110..=0x117).contains(&k) { return; }
                let Some(r) = self.remote.as_mut() else { return };
                let down = b == "1";
                if if down { !r.buttons.insert(k) } else { !r.buttons.remove(&k) } { return; }
                self.on_button(k, if down { ButtonState::Pressed } else { ButtonState::Released }, t);
            }
            "axis" => {
                if self.shell.greeter.is_some() { return; }
                let (v, h) = (a.parse::<i32>().unwrap_or(0).clamp(-12000, 12000), b.parse::<i32>().unwrap_or(0).clamp(-12000, 12000));
                if self.shell.launcher { self.scroll_start(v as f64 / 120.0); return; }
                let mut f = AxisFrame::new(t).source(AxisSource::Wheel);
                if h != 0 { f = f.value(Axis::Horizontal, h as f64 / 8.0).v120(Axis::Horizontal, h); }
                if v != 0 { f = f.value(Axis::Vertical, v as f64 / 8.0).v120(Axis::Vertical, v); }
                let ptr = self.seat.get_pointer().unwrap();
                ptr.axis(self, f); ptr.frame(self);
            }
            "cliptext" => if let Some(s) = unhex(a).filter(|d| d.len() <= MAX_CLIP).and_then(|d| String::from_utf8(d).ok()) { self.set_clipboard_text(s); },
            "clipget" => self.remote_clip_get(),
            _ => {}
        }
    }

    /// Carácter suelto (teclados de móvil): busca la tecla que lo escribe en la distribución actual
    fn remote_char(&mut self, c: char) {
        let want = xkb::utf32_to_keysym(c as u32);
        let kb = self.seat.get_keyboard().unwrap();
        let found = kb.with_xkb_state(self, |ctx| {
            let x = ctx.xkb().lock().unwrap();
            let lay = x.active_layout().0;
            let map = unsafe { x.keymap() };
            let mut best: Option<(u32, u32)> = None;
            for code in 9..=255u32 {
                for lv in 0..map.num_levels_for_key(code.into(), lay).min(4) {
                    if map.key_get_syms_by_level(code.into(), lay, lv).contains(&want) && best.is_none_or(|b| lv < b.1) { best = Some((code - 8, lv)); }
                }
            }
            best
        });
        let k = match c { '\r' | '\n' => Some((28, 0)), '\t' => Some((15, 0)), '\u{8}' => Some((14, 0)), _ => found };
        let Some((k, lv)) = k else { return };
        // nivel 1 = Mayús, 2 = AltGr, 3 = Mayús+AltGr
        let mut seq = vec![];
        if lv & 1 == 1 { seq.push(42); }
        if lv & 2 == 2 { seq.push(100); }
        seq.push(k);
        let t = self.now_ms();
        for &k in &seq { self.on_key((k + 8).into(), KeyState::Pressed, t); }
        for &k in seq.iter().rev() { self.on_key((k + 8).into(), KeyState::Released, t); }
    }

    fn remote_tick(&mut self) {
        let Some(r) = self.remote.as_ref() else { return };
        let Some(full) = r.want else { return };
        let cursor = match &self.cursor_status { CursorImageStatus::Hidden => "hidden", CursorImageStatus::Named(smithay::input::pointer::CursorIcon::Text) => "text", _ => "default" };
        let mut r = self.remote.take().unwrap();
        let res = match std::mem::replace(&mut self.backend, Backend::None) {
            Backend::Udev(mut u) => {
                let x = match (u.renderer(), self.primary()) { (Some(g), Some(o)) => grab(self, &mut r, g, &o, full), _ => None };
                self.backend = Backend::Udev(u); x
            }
            Backend::Winit(mut w) => {
                let o = w.output.clone();
                let x = grab(self, &mut r, w.backend.renderer(), &o, full);
                self.backend = Backend::Winit(w); x
            }
            Backend::None => None,
        };
        let line = match res {
            Some((w, h, d)) => Some(format!("frame {w} {h} {} {} {} {} {cursor}", d.0, d.1, d.2, d.3)),
            // solo ha cambiado el puntero
            None if cursor != r.cursor => self.output_size_opt().map(|(w, h)| format!("frame {w} {h} 0 0 0 0 {cursor}")),
            None => None,
        };
        let mut ok = true;
        if let Some(l) = line { r.want = None; r.cursor = cursor; ok = send(&r.out, &l); }
        self.remote = Some(r);
        if !ok { self.remote_stop(); }
    }

    fn output_size_opt(&self) -> Option<(i32, i32)> { let s = self.output_size(); (s.0 > 0).then_some(s) }

    // ---------------------------------------------------------------- portapapeles (texto)
    pub fn set_clipboard_text(&mut self, s: String) {
        self.clip_png = None;
        let s = std::sync::Arc::new(s); self.shell.clips.add(crate::clip::Data::Text(s.clone()));
        self.clip_text = Some(s);
        let m = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT", "STRING"].map(String::from).to_vec();
        smithay::wayland::selection::data_device::set_data_device_selection(&self.dh, &self.seat, m, ());
    }

    /// Una aplicación ha copiado algo: se avisa al equipo remoto si es texto
    pub fn remote_clip_changed(&mut self, mimes: &[String]) {
        self.clip_mime = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].iter().find(|m| mimes.iter().any(|x| x == *m)).map(|m| m.to_string());
        if self.clip_mime.is_some() { if let Some(r) = &self.remote { send(&r.out, "clip"); } }
    }

    fn remote_clip_get(&mut self) {
        let Some(out) = self.remote.as_ref().and_then(|r| r.out.try_clone().ok()) else { return };
        if let Some(t) = self.clip_text.clone() { send(&out, &format!("cliptext {}", hex(&t.as_bytes()[..t.len().min(MAX_CLIP)]))); return; }
        let Some(m) = self.clip_mime.clone() else { send(&out, "cliptext "); return };
        let Ok((rd, wr)) = UnixStream::pair() else { return };
        let _ = rd.set_read_timeout(Some(Duration::from_secs(3)));
        if smithay::wayland::selection::data_device::request_data_device_client_selection(&self.seat, m, OwnedFd::from(wr)).is_err() { send(&out, "cliptext "); return; }
        let (tx, ch) = calloop::channel::channel::<Vec<u8>>();
        // la aplicación escribe a su ritmo: se lee en otro hilo y se contesta desde el bucle del escritorio
        let _ = self.handle.insert_source(ch, move |e, _, st| if let calloop::channel::Event::Msg(d) = e {
            if st.remote.is_some() { send(&out, &format!("cliptext {}", hex(&d))); }
        });
        std::thread::spawn(move || { let mut d = vec![]; let _ = rd.take(MAX_CLIP as u64).read_to_end(&mut d); let _ = tx.send(d); });
    }
}

/// Dibuja la escena en una textura propia; si algo cambió, deja los píxeles en el archivo compartido y devuelve la zona
fn grab(st: &mut Buzz, rem: &mut Remote, r: &mut GlesRenderer, output: &Output, full: bool) -> Option<(i32, i32, (i32, i32, i32, i32))> {
    let size = output.current_mode()?.size;
    let els = st.elements(r, output, false);
    let bsize: Size<i32, Buffer> = (size.w, size.h).into();
    let fresh = rem.tex.as_ref().is_none_or(|t| t.2 != size);
    if fresh {
        let tex: GlesTexture = r.create_buffer(Fourcc::Abgr8888, bsize).ok()?;
        rem.tex = Some((tex, OutputDamageTracker::new(size, output.current_scale().fractional_scale(), Transform::Normal), size));
    }
    let (tex, dt, _) = rem.tex.as_mut()?;
    let mut fb = r.bind(tex).ok()?;
    let damage = dt.render_output(r, &mut fb, if fresh { 0 } else { 1 }, &els, [0.08, 0.08, 0.1, 1.0]).ok()?.damage.cloned();
    let all = (0, 0, size.w, size.h);
    let zone = if fresh || full { all } else {
        let d = damage.filter(|d| !d.is_empty())?;
        let (mut x0, mut y0, mut x1, mut y1) = (size.w, size.h, 0, 0);
        for q in &d { x0 = x0.min(q.loc.x); y0 = y0.min(q.loc.y); x1 = x1.max(q.loc.x + q.size.w); y1 = y1.max(q.loc.y + q.size.h); }
        (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(size.w), y1.min(size.h));
        if x1 <= x0 || y1 <= y0 { return None; }
        (x0, y0, x1 - x0, y1 - y0)
    };
    let map = r.copy_framebuffer(&fb, Rectangle::from_size(bsize), Fourcc::Abgr8888).ok()?;
    let flipped = map.flipped();
    let data = r.map_texture(&map).ok()?;
    let (w, h) = (size.w as usize, size.h as usize);
    if fresh { rem.raw.set_len((w * h * 4) as u64).ok()?; }
    let (x, y, zw, zh) = (zone.0 as usize, zone.1 as usize, zone.2 as usize, zone.3 as usize);
    let mut row = vec![0u8; zw * 4];
    for j in y..y + zh {
        let src = if flipped { j } else { h - 1 - j };
        let s = &data[(src * w + x) * 4..(src * w + x + zw) * 4];
        for (o, i) in row.chunks_exact_mut(4).zip(s.chunks_exact(4)) { o.copy_from_slice(&[i[2], i[1], i[0], 255]); }
        rem.raw.write_all_at(&row, ((j * w + x) * 4) as u64).ok()?;
    }
    Some((size.w, size.h, zone))
}

//! Recortes: capturas de pantalla. Solo el compositor puede leer la pantalla, así que la captura, la
//! capa de selección (pantalla congelada y oscurecida), el guardado y el portapapeles viven aquí.
//! La app «Recortes» (buzz-snip) los pide por el socket $XDG_RUNTIME_DIR/buzz-shell.sock.
//!
//! Atajos (como en Windows 11): Impr Pant o Win+Mayús+S → recorte; Win+Impr Pant → pantalla completa;
//! Alt+Impr Pant → ventana activa. Se guardan en ~/Imágenes/Capturas de pantalla y se copian al portapapeles.
use crate::{
    draw::*,
    shell::{to_buffer, Action, Shell, TITLE_H},
    state::{Backend, Buzz},
};
use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    desktop::Window,
    output::Output,
};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode { Rect, Window, Full }

pub struct Snip {
    pub shot: Pixmap,
    pub dimmed: Option<MemoryRenderBuffer>,
    pub mode: Mode,
    pub anchor: Option<(i32, i32)>,
    pub cur: (i32, i32),
    /// ventanas visibles con su barra de título, de delante hacia atrás
    pub wins: Vec<(i32, i32, i32, i32)>,
    pub reply: Option<UnixStream>,
    /// es para grabar (con o sin micrófono), no para una captura
    pub rec: Option<bool>,
}

impl Snip {
    /// Zona elegida ahora mismo (x, y, ancho, alto)
    pub fn selection(&self) -> Option<(i32, i32, i32, i32)> {
        match self.mode {
            Mode::Rect => {
                let (a, c) = (self.anchor?, self.cur);
                let (x0, y0, x1, y1) = (a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1));
                (x1 - x0 >= 2 && y1 - y0 >= 2).then_some((x0, y0, x1 - x0, y1 - y0))
            }
            Mode::Window => self.wins.iter().copied().find(|&(x, y, w, h)| self.cur.0 >= x && self.cur.0 < x + w && self.cur.1 >= y && self.cur.1 < y + h),
            Mode::Full => Some((0, 0, self.shot.width() as i32, self.shot.height() as i32)),
        }
    }
}

/// Aviso de la esquina (como las notificaciones de Windows)
pub fn crop(pm: &Pixmap, (x, y, w, h): (i32, i32, i32, i32)) -> Option<Pixmap> {
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(pm.width() as i32), (y + h).min(pm.height() as i32));
    if x1 <= x0 || y1 <= y0 { return None; }
    let mut out = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)?;
    out.draw_pixmap(-x0, -y0, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    Some(out)
}

fn captures_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()));
    let pics = crate::userdirs::dir("PICTURES");
    let pics = if pics == home { home.join("Imágenes") } else { pics };
    pics.join("Capturas de pantalla")
}

/// Dibuja toda la escena (sin cursor) en una textura fuera de pantalla y la lee
pub fn capture_frame(st: &mut Buzz, r: &mut GlesRenderer, output: &Output) -> Option<Pixmap> {
    use smithay::backend::{allocator::Fourcc, renderer::{damage::OutputDamageTracker, gles::GlesTexture, Bind, ExportMem, Offscreen, TextureMapping}};
    use smithay::utils::{Buffer, Rectangle, Size, Transform as T};
    let size = output.current_mode()?.size;
    let scale = output.current_scale().fractional_scale();
    let els = st.elements(r, output, false);
    let bsize: Size<i32, Buffer> = (size.w, size.h).into();
    let mut tex: GlesTexture = r.create_buffer(Fourcc::Abgr8888, bsize).ok()?;
    let mapping = {
        let mut fb = r.bind(&mut tex).ok()?;
        let mut dt = OutputDamageTracker::new(size, scale, T::Normal);
        dt.render_output(r, &mut fb, 0, &els, [0.08, 0.08, 0.1, 1.0]).ok()?;
        r.copy_framebuffer(&fb, Rectangle::from_size(bsize), Fourcc::Abgr8888).ok()?
    };
    let flipped = mapping.flipped();
    let data = r.map_texture(&mapping).ok()?;
    let (w, h) = (size.w as usize, size.h as usize);
    let mut px = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        // GL guarda las filas de abajo arriba salvo que la copia ya venga volteada
        let src = if flipped { row } else { h - 1 - row };
        px.extend_from_slice(&data[src * w * 4..(src + 1) * w * 4]);
    }
    // la pantalla es opaca: alfa 255 (tiny-skia trabaja con alfa premultiplicado)
    for p in px.chunks_exact_mut(4) { p[3] = 255; }
    Pixmap::from_vec(px, tiny_skia::IntSize::from_wh(w as u32, h as u32)?)
}

fn reply(s: Option<UnixStream>, msg: &str) {
    if let Some(mut s) = s { let _ = writeln!(s, "{msg}"); }
}

impl Buzz {
    pub fn grab_screen(&mut self) -> Option<Pixmap> {
        match self.backend {
            Backend::Udev(_) => crate::udev::capture(self),
            Backend::Winit(_) => crate::winit::capture(self),
            Backend::None => None,
        }
    }

    fn window_rect(&self, w: &Window) -> Option<(i32, i32, i32, i32)> {
        let loc = self.space.element_location(w)?;
        let g = w.geometry();
        let t = if self.has_deco(w) { TITLE_H } else { 0 };
        Some((loc.x, loc.y - t, g.size.w, g.size.h + t))
    }

    /// Abre la capa de recorte con la pantalla congelada (en modo pantalla completa guarda al momento)
    pub fn snip_start(&mut self, mode: Mode, reply_to: Option<UnixStream>, rec: Option<bool>) {
        if self.shell.snip.is_some() || self.shell.greeter.is_some() { reply(reply_to, "busy"); return; }
        self.shell.close_popups();
        crate::notify::hide_popups();
        let Some(shot) = self.grab_screen() else { reply(reply_to, "error no se pudo leer la pantalla"); self.snip_restore(); return };
        let wins = self.space.elements().rev().cloned().collect::<Vec<_>>().iter().filter_map(|w| self.window_rect(w)).collect();
        let p = self.pointer_location.to_i32_round::<i32>();
        self.shell.snip = Some(Snip { shot, dimmed: None, mode, anchor: None, cur: (p.x, p.y), wins, reply: reply_to, rec });
        if mode == Mode::Full { self.snip_finish(); }
        self.shell.dirty = true;
    }

    pub fn snip_cancel(&mut self) {
        if let Some(s) = self.shell.snip.take() { reply(s.reply, "cancel"); }
        self.snip_restore();
        self.shell.dirty = true;
    }

    pub fn snip_finish(&mut self) {
        let Some(s) = self.shell.snip.take() else { return };
        if let (Some(mic), Some(r)) = (s.rec, s.selection()) { reply(s.reply, "ok"); self.snip_hidden.clear(); self.rec_start(Some(r), mic); self.shell.dirty = true; return; }
        match s.selection().and_then(|r| crop(&s.shot, r)) {
            Some(pm) => self.save_capture(&pm, s.reply),
            None => { reply(s.reply, "cancel"); self.snip_restore(); }
        }
        self.shell.dirty = true;
    }

    /// Win+Impr Pant (pantalla) y Alt+Impr Pant (ventana activa): sin capa de selección
    pub fn snip_now(&mut self, window: bool) {
        if self.shell.greeter.is_some() { return; }
        let rect = if window { self.focused().and_then(|w| self.window_rect(&w)) } else { None };
        if window && rect.is_none() { return; }
        crate::notify::hide_popups();
        let Some(shot) = self.grab_screen() else { return };
        let pm = match rect { Some(r) => crop(&shot, r), None => Some(shot) };
        if let Some(pm) = pm { self.save_capture(&pm, None); }
    }

    fn save_capture(&mut self, pm: &Pixmap, reply_to: Option<UnixStream>) {
        let dir = captures_dir();
        let path = dir.join(format!("Captura de pantalla {}.png", chrono::Local::now().format("%Y-%m-%d %H%M%S")));
        let res = pm.encode_png().map_err(|e| e.to_string())
            .and_then(|png| std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &png)).map(|_| png).map_err(|e| e.to_string()));
        match res {
            Ok(png) => {
                self.set_clipboard_png(png);
                let p = path.to_string_lossy().into_owned();
                // si lo pidió la app Recortes, ella ya lo enseña
                if reply_to.is_none() { crate::notify::post("Recortes", "buzz-snip", "Captura copiada al portapapeles", "Se guardó en Imágenes › Capturas de pantalla. Haz clic para abrirla.", crate::notify::Click::Capture(p.clone()), false); }
                reply(reply_to, &format!("ok {p}"));
            }
            Err(e) => {
                tracing::warn!("no se pudo guardar la captura: {e}");
                crate::notify::post("Recortes", "buzz-snip", "No se pudo guardar la captura", e.clone(), crate::notify::Click::App, true);
                reply(reply_to, &format!("error {e}"));
            }
        }
        self.snip_restore();
    }

    /// Pone una imagen PNG en el portapapeles (la sirve el propio compositor)
    pub fn set_clipboard_png(&mut self, png: Vec<u8>) {
        self.clip_text = None; self.clip_mime = None;
        let png = Arc::new(png); self.clip_png_added(png.clone());
        self.clip_png = Some(png);
        smithay::wayland::selection::data_device::set_data_device_selection(&self.dh, &self.seat, vec!["image/png".into()], ());
    }

    /// Vuelve a mostrar las ventanas de Recortes que se ocultaron para la captura
    fn snip_restore(&mut self) {
        for w in std::mem::take(&mut self.snip_hidden) { self.restore(&w); }
    }

    /// Órdenes por el socket del shell (una línea; la respuesta va por la misma conexión)
    pub fn ipc(&mut self, s: UnixStream) {
        let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
        let mut line = String::new();
        if BufReader::new(&s).read_line(&mut line).is_err() { return; }
        let mut it = line.split_whitespace();
        match it.next() {
            // snip rect|window|full RETRASO_MS → «ok RUTA», «cancel» o «error …» al terminar
            // record rect|window|full RETRASO_MS [mic] → «ok» al empezar; «record stop» la termina
            Some("record") if line.trim() == "record stop" => { self.rec_stop(); reply(Some(s), "ok"); }
            Some(c @ ("snip" | "record")) => {
                let mode = match it.next() { Some("window") => Mode::Window, Some("full") => Mode::Full, _ => Mode::Rect };
                if c == "record" && self.rec.is_some() { reply(Some(s), "error ya se está grabando"); return; }
                let delay = it.next().and_then(|d| d.parse::<u64>().ok()).unwrap_or(0).min(30_000);
                let rec = (c == "record").then(|| it.next() == Some("mic"));
                // la ventana de Recortes no sale en la captura
                let snips: Vec<Window> = self.space.elements().filter(|w| crate::state::title_of(w).1 == "buzz-snip").cloned().collect();
                for w in &snips { self.minimize(w); }
                self.snip_hidden = snips;
                self.shell.dirty = true;
                let wait = Duration::from_millis(delay.max(350));
                let _ = self.handle.insert_source(calloop::timer::Timer::from_duration(wait), move |_, _, st| {
                    st.snip_start(mode, s.try_clone().ok(), rec);
                    calloop::timer::TimeoutAction::Drop
                });
            }
            // remote NOMBRE → la conexión queda abierta para el servidor de escritorio remoto (ver remote.rs)
            Some("remote") => {
                let name: String = line.trim().strip_prefix("remote").unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(80).collect();
                let _ = s.set_read_timeout(None);
                self.remote_start(s, &name);
            }
            // admin HEX… → pide permiso y lo abre como root: «ok», «cancel», «busy» o «error …» (ver admin.rs)
            Some("admin") => match s.try_clone() { Ok(c) => self.admin_start(it, c), Err(_) => {} },
            // clip RUTA.png → copia esa imagen al portapapeles
            Some("clip") => {
                let p = line.trim_start().strip_prefix("clip").unwrap_or("").trim().to_string();
                let ok = p.to_lowercase().ends_with(".png") && std::fs::read(&p).map(|d| self.set_clipboard_png(d)).is_ok();
                reply(Some(s), if ok { "ok" } else { "error no se pudo leer la imagen" });
            }
            // awake [audio] → hay un vídeo (o música) en marcha: ni apagar la pantalla ni suspender (con música, solo no suspender)
            Some("awake") => { if it.next() == Some("audio") { self.playing = Some(std::time::Instant::now()); } else { self.last_input = std::time::Instant::now(); } reply(Some(s), "ok"); }
            // modo TV: «tv-app NOMBRE» abre o recupera una app de la tele; «tv-home» va a la portada; «tv-pip close» cierra el vídeo de la esquina
            Some("tv-app") if self.shell.tv => { let n = it.next().unwrap_or("").to_string(); let ok = n.starts_with("buzz-tv-") && n.chars().all(|c| c.is_ascii_lowercase() || c == '-'); if ok { self.tv_app(&n); } reply(Some(s), if ok { "ok" } else { "error nombre no válido" }); }
            Some("tv-home") if self.shell.tv => { self.tv_home(); reply(Some(s), "ok"); }
            Some("tv-pip") if self.shell.tv => { if it.next() == Some("close") { if let Some(t) = self.space.elements().find(|w| crate::state::is_player(w)).and_then(|w| w.toplevel().cloned()) { t.send_close(); } } reply(Some(s), "ok"); }
            // luz nocturna: «night on|off|get» → «on»/«off»
            Some("night") => {
                match it.next() { Some("on") => self.shell.set_night(true), Some("off") => self.shell.set_night(false), _ => {} }
                self.shell.dirty = true;
                reply(Some(s), if self.shell.night { "on" } else { "off" });
            }
            // pantalla: «outputs» y «mode ANCHOxALTO@HZ» (los usa Configuración › Pantalla)
            Some("outputs") => { let r = self.outputs_info(); reply(Some(s), &r); }
            Some("mode") => { let r = self.screen_cmd(&["mode", it.next().unwrap_or("")]); reply(Some(s), &r); }
            Some("screen") => { let a: Vec<&str> = it.collect(); let r = self.screen_cmd(&a); reply(Some(s), &r); }
            _ => reply(Some(s), "error orden desconocida"),
        }
    }
}

use smithay::reexports::calloop;

/// Socket de órdenes del shell en $XDG_RUNTIME_DIR/buzz-shell.sock (solo para el usuario de la sesión)
pub fn listen(handle: &calloop::LoopHandle<'static, Buzz>) {
    let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") else { return };
    let path = PathBuf::from(dir).join("buzz-shell.sock");
    let _ = std::fs::remove_file(&path);
    let l = match UnixListener::bind(&path) { Ok(l) => l, Err(e) => { tracing::warn!("socket del shell: {e}"); return } };
    let _ = l.set_nonblocking(true);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let src = calloop::generic::Generic::new(l, calloop::Interest::READ, calloop::Mode::Level);
    let _ = handle.insert_source(src, |_, l, st| {
        while let Ok((s, _)) = l.accept() { let _ = s.set_nonblocking(false); st.ipc(s); }
        Ok(calloop::PostAction::Continue)
    });
}

// ------------------------------------------------------------------ dibujo

impl Shell {
    pub fn snip_sig(&self) -> String {
        self.snip.as_ref().map(|s| format!("{:?}{:?}{:?}", s.mode, s.anchor, if s.mode == Mode::Rect && s.anchor.is_none() { None } else { s.selection() })).unwrap_or_default()
    }

    /// Capa de recorte: barra de modos, zona elegida a todo brillo y el resto oscurecido
    pub fn draw_snip(&mut self) {
        let (sw, _) = self.size;
        let Some(mode) = self.snip.as_ref().map(|s| s.mode) else { return };
        // barra de herramientas arriba, centrada
        let items: [(Action, u8); 4] = [(Action::SnipMode(0), 0), (Action::SnipMode(1), 1), (Action::SnipMode(2), 2), (Action::SnipCancel, 3)];
        let (bw, bh) = (4.0 * 44.0 + 17.0, 52.0);
        let (bx, by) = ((sw as f32 - bw) / 2.0, 16.0);
        let mut pm = Pixmap::new(bw as u32, bh as u32).unwrap();
        round_rect(&mut pm, 0.0, 0.0, bw, bh, 8.0, rgba(0x2c2c2c, 0.97));
        round_rect_stroke(&mut pm, 0.5, 0.5, bw - 1.0, bh - 1.0, 8.0, rgba(0xffffff, 0.12), 1.0);
        for (i, (a, kind)) in items.into_iter().enumerate() {
            let x = 6.0 + i as f32 * 44.0 + if kind == 3 { 5.0 } else { 0.0 };
            let on = matches!(kind, 0..=2) && [Mode::Rect, Mode::Window, Mode::Full][kind as usize] == mode;
            if on { round_rect(&mut pm, x, 6.0, 40.0, 40.0, 5.0, rgba(accent(), 0.28)); }
            else if self.hov(&a) { round_rect(&mut pm, x, 6.0, 40.0, 40.0, 5.0, rgba(0xffffff, 0.08)); }
            let (cx, cy) = (x + 20.0, 26.0);
            let c = rgb(if on { accent() } else { 0xffffff });
            match kind {
                0 => { // rectángulo de trazo discontinuo
                    for k in 0..4 { let t = k as f32 * 6.0; line(&mut pm, cx - 10.0 + t, cy - 7.0, cx - 6.5 + t, cy - 7.0, c, 1.5); line(&mut pm, cx - 10.0 + t, cy + 7.0, cx - 6.5 + t, cy + 7.0, c, 1.5); }
                    for k in 0..3 { let t = k as f32 * 5.0; line(&mut pm, cx - 10.0, cy - 7.0 + t, cx - 10.0, cy - 4.0 + t, c, 1.5); line(&mut pm, cx + 10.0, cy - 7.0 + t, cx + 10.0, cy - 4.0 + t, c, 1.5); }
                }
                1 => { round_rect_stroke(&mut pm, cx - 10.0, cy - 8.0, 20.0, 16.0, 2.0, c, 1.5); line(&mut pm, cx - 10.0, cy - 4.0, cx + 10.0, cy - 4.0, c, 1.5); }
                2 => { round_rect_stroke(&mut pm, cx - 11.0, cy - 8.0, 22.0, 14.0, 2.0, c, 1.5); line(&mut pm, cx - 4.0, cy + 9.0, cx + 4.0, cy + 9.0, c, 1.5); line(&mut pm, cx, cy + 6.0, cx, cy + 9.0, c, 1.5); }
                _ => { line(&mut pm, cx - 6.0, cy - 6.0, cx + 6.0, cy + 6.0, c, 1.5); line(&mut pm, cx + 6.0, cy - 6.0, cx - 6.0, cy + 6.0, c, 1.5); }
            }
            if kind == 2 { rect(&mut pm, x + 46.0, 12.0, 1.0, 28.0, rgba(0xffffff, 0.12)); }
            self.hit_at((bx + x) as i32, (by + 6.0) as i32, 40, 40, a);
        }
        self.push(&pm, bx as i32, by as i32);

        // zona elegida
        let sel = self.snip.as_ref().and_then(|s| s.selection().and_then(|r| crop(&s.shot, r).map(|p| (r, p))));
        if let Some(((x, y, w, h), mut p)) = sel {
            round_rect_stroke(&mut p, 0.5, 0.5, w as f32 - 1.0, h as f32 - 1.0, 0.0, rgb(0xffffff), 1.0);
            self.push(&p, x, y);
        }
        // pantalla congelada oscurecida (se prepara una vez)
        let s = self.snip.as_mut().unwrap();
        if s.dimmed.is_none() {
            let mut d = s.shot.clone();
            let (w, h) = (d.width() as f32, d.height() as f32);
            rect(&mut d, 0.0, 0.0, w, h, rgba(0x000000, 0.45));
            s.dimmed = Some(to_buffer(&d));
        }
        let buf = s.dimmed.clone().unwrap();
        self.layers.push(crate::shell::Layer { buf, x: 0, y: 0 });
    }

}

//! buzz-tv-player — el reproductor del modo TV. Todas las apps (TDT, Vídeos, YouTube, Twitch…) le pasan aquí lo que hay que ver
//! (tv::play), y solo hay uno: al pulsar Inicio, buzz-shell lo encoge a una esquina sin cortar nada y sigue por encima de
//! las demás apps. Desde la portada se vuelve a ampliar o se cierra.
use buzz_apps::{fluent::glyph, run_app_as, theme, tv::{self, mmss, OkKey, Play}, video::{Engine, Status}};
use futures::StreamExt;
use gpui::{canvas, div, point, prelude::*, px, rgb, rgba, size, AnyElement, Bounds, Context, FontWeight, KeyDownEvent, Pixels, RenderImage, SharedString, Window};
use std::{cell::Cell, path::PathBuf, process::{Child, Command, Stdio}, rc::Rc, sync::Arc, time::{Duration, Instant, SystemTime}};

const ME: &str = "buzz-tv-player";

struct Player {
    focus: gpui::FocusHandle, ok: OkKey, play: Play, at: usize, seen: Option<SystemTime>,
    eng: Result<Engine, String>, img: Option<Arc<RenderImage>>, old: Vec<Arc<RenderImage>>, area: Rc<Cell<Bounds<Pixels>>>, st: Status,
    osd: Instant, awake: Instant, ended: bool, zap: Option<Child>, tune: u32, vol: f32, opts: Option<usize>, subs_on: bool, widest: f32, msg: Option<(SharedString, Instant)>,
}

fn asked() -> Option<SystemTime> { std::fs::metadata(tv::play_file()).and_then(|m| m.modified()).ok() }

impl Player {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Arc<RenderImage>>();
        cx.spawn(async move |this, cx| while let Some(mut f) = rx.next().await {
            while let Ok(n) = rx.try_recv() { f = n; }
            if this.update(cx, |s: &mut Player, cx| { if let Some(o) = s.img.replace(f) { s.old.push(o); } cx.notify(); }).is_err() { break; }
        }).detach();
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this.update_in(cx, |s: &mut Player, w, cx| s.tick(w, cx)).is_err() { break; }
        }).detach();
        cx.on_release(|s, _| s.leave()).detach();
        let mut s = Player { focus: cx.focus_handle(), ok: Default::default(), play: Play::default(), at: 0, seen: None, eng: Engine::new(move |f| { let _ = tx.unbounded_send(f); }), img: None, old: vec![], area: Rc::new(Cell::new(Bounds::default())),
            st: Status::default(), osd: Instant::now(), awake: Instant::now(), ended: false, zap: None, tune: 0, vol: tv::volume(), opts: None, subs_on: false, widest: 0., msg: None };
        s.focus.focus(w, cx); s.read(cx); s
    }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }
    fn cmd(&self, a: &[&str]) { if let Ok(e) = &self.eng { e.cmd(a); } }
    fn tdt(&self) -> bool { !self.play.channels.is_empty() }
    fn live(&self) -> bool { self.tdt() || self.play.clips.get(self.at).is_some_and(|c| c.live) }

    /// Otra app ha pedido algo nuevo
    fn read(&mut self, cx: &mut Context<Self>) {
        self.seen = asked();
        let Some(p) = std::fs::read(tv::play_file()).ok().and_then(|d| serde_json::from_slice::<Play>(&d).ok()) else { return };
        self.remember(); let at = p.at; self.play = p; self.start(at, cx);
    }
    fn stop_zap(&mut self) { if let Some(mut c) = self.zap.take() { let _ = c.kill(); let _ = c.wait(); } }
    fn start(&mut self, i: usize, cx: &mut Context<Self>) {
        self.stop_zap(); self.tune += 1; self.at = i; self.ended = false; self.opts = None; self.subs_on = false; self.osd = Instant::now();
        self.old.extend(self.img.take()); self.st = Status::default(); tv::audio_take(ME);
        let volume = format!("{}", (self.vol * 100.).round());
        if let Some(ch) = self.play.channels.get(i).cloned() {
            tv::now_set(ME, Some((&ch.name, "TDT"))); self.cmd(&["stop"]);
            // dvbv5-zap sintoniza y deja el canal (vídeo, audio, PAT y PMT) en el DVR; el motor lo lee como un archivo
            let conf = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-tv/canales.conf");
            match Command::new("dvbv5-zap").args(["-a", "0", "-f", &tv::frontend(ch.t2), "-c"]).arg(conf).args(["-p", "-r", &ch.name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() { Ok(c) => self.zap = Some(c), Err(_) => { self.say("Falta dvbv5-zap: instala el paquete v4l-utils"); return; } }
            let n = self.tune;
            cx.spawn(async move |this, cx| { cx.background_executor().timer(Duration::from_millis(1500)).await; let _ = this.update(cx, |s, cx| if s.tune == n { if let Ok(e) = &s.eng { e.open_url("/dev/dvb/adapter0/dvr0", None, None, 0.); e.set("volume", &volume); } cx.notify(); }); }).detach();
        } else if let Some(c) = self.play.clips.get(i).cloned() {
            tv::now_set(ME, Some((&c.title, &c.sub)));
            let from = if c.live { 0. } else { tv::place(&c.key) };
            if from > 0. { self.say(format!("Sigue donde lo dejaste, en {}", mmss(from))); }
            if let Ok(e) = &self.eng { e.open_url(&c.url, c.audio.as_deref(), c.agent.as_deref(), from); e.set("volume", &volume); }
        }
        cx.notify();
    }
    fn remember(&self) {
        if let Some(c) = self.play.clips.get(self.at) { if !c.live && self.st.secs > 120. { tv::set_place(&c.key, if self.st.pos > 20. && self.st.pos < self.st.secs * 0.95 && !self.st.ended { self.st.pos } else { 0. }); } }
    }
    fn leave(&mut self) { self.remember(); self.stop_zap(); tv::now_set(ME, None); }
    fn quit(&mut self) { self.leave(); std::process::exit(0); }

    fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut ch = false;
        if asked() != self.seen { self.read(cx); }
        if self.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { self.msg = None; ch = true; }
        if let Ok(e) = &self.eng {
            let s = e.status(); let (a, k) = (self.area.get().size, w.scale_factor());
            // se descodifica al tamaño con el que se ve: en la esquina gasta mucho menos
            if s.w > 0 && s.h > 0 && a.width > px(1.) { let r = (f32::from(a.width) * k / s.w as f32).min(f32::from(a.height) * k / s.h as f32).min(1.0); e.size(((s.w as f32 * r).round() as u32).max(2), ((s.h as f32 * r).round() as u32).max(2)); }
            if s.pos as u64 != self.st.pos as u64 || s.paused != self.st.paused || s.loaded != self.st.loaded || s.ended != self.st.ended || s.error != self.st.error { ch = true; }
            if let (Some(e), None) = (&s.error, &self.st.error) { eprintln!("buzz-tv-player: no se puede ver: {e}"); tv::now_set(ME, None); }
            self.st = s;
        }
        if self.st.playing() {
            if !tv::audio_mine(ME) { self.cmd(&["set", "pause", "yes"]); }
            else if self.awake.elapsed().as_secs() >= 20 { self.awake = Instant::now(); buzz_apps::tell_shell("awake"); }
        }
        // al acabar, el siguiente de la lista; si no hay más, se vuelve a la app
        if self.st.ended && !self.ended { self.ended = true; if self.at + 1 < self.play.clips.len() { if let Some(c) = self.play.clips.get(self.at) { tv::set_place(&c.key, 0.); } self.start(self.at + 1, cx); } else if !self.live() { self.quit(); } }
        if self.osd.elapsed().as_secs() == 4 { ch = true; }
        if ch { cx.notify(); }
    }
    fn set_vol(&mut self, d: f32) { self.vol = (self.vol + d).clamp(0., 1.); tv::set_volume(self.vol); let t = format!("{}", (self.vol * 100.).round()); self.cmd(&["set", "volume", &t]); self.say(format!("Volumen {t} %")); }
    fn pause(&mut self) { if self.st.paused { tv::audio_take(ME); if self.play.clips.get(self.at).is_some_and(|c| c.live) { let i = self.at; if let (Ok(e), Some(c)) = (&self.eng, self.play.clips.get(i)) { e.open_url(&c.url, c.audio.as_deref(), c.agent.as_deref(), 0.); return; } } } self.cmd(&["cycle", "pause"]); }

    fn key(&mut self, k: &str, cx: &mut Context<Self>) {
        self.osd = Instant::now();
        let back = matches!(k, "escape" | "backspace");
        if let Some(i) = self.opts {
            match k { "up" => self.opts = Some(0), "down" => self.opts = Some(1), _ if back => self.opts = None,
                "enter" | "hold" if i == 0 => match (self.subs_on, self.play.clips.get(self.at).and_then(|c| c.subs.clone())) { (false, Some(u)) => { self.subs_on = true; self.cmd(&["sub-add", &u, "select"]); self.say("Subtítulos"); } _ => self.cmd(&["cycle", "sub"]) },
                "enter" | "hold" => self.cmd(&["cycle", "audio"]), _ => {} }
            return;
        }
        let n = self.play.channels.len();
        match k {
            _ if back => self.quit(),
            "hold" => self.opts = Some(0), "enter" if n > 0 => self.opts = Some(0),
            "up" if n > 0 => self.start((self.at + 1) % n, cx), "down" if n > 0 => self.start((self.at + n - 1) % n, cx),
            "up" => self.set_vol(0.05), "down" => self.set_vol(-0.05),
            "right" if self.live() => self.set_vol(0.05), "left" if self.live() => self.set_vol(-0.05),
            "right" => self.cmd(&["seek", "10"]), "left" => self.cmd(&["seek", "-10"]),
            "enter" | "space" => self.pause(), "s" | "c" => self.cmd(&["cycle", "sub"]), "a" => self.cmd(&["cycle", "audio"]), _ => {}
        }
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        for o in self.old.drain(..) { let _ = window.drop_image(o); }
        let vw = f32::from(window.viewport_size().width); self.widest = self.widest.max(vw);
        let small = vw < self.widest * 0.6;
        let (st, img, area, tdt) = (self.st.clone(), self.img.clone(), self.area.clone(), self.tdt());
        let (iw, ih) = (st.w as f32, st.h as f32);
        let (title, sub) = match (self.play.channels.get(self.at), self.play.clips.get(self.at)) { (Some(c), _) => (format!("{}  {}", self.at + 1, c.name), String::new()), (_, Some(c)) => (c.title.clone(), c.sub.clone()), _ => Default::default() };
        let err = self.eng.as_ref().err().cloned().or(st.error.clone());
        let show = !small && (self.osd.elapsed().as_secs() < 4 || st.paused || img.is_none());
        let hints: Vec<&str> = if tdt { vec!["↑ ↓  canal", "← →  volumen", "OK  subtítulos e idioma", "Inicio  ver en una esquina", "Atrás  salir"] } else if self.live() { vec!["OK  pausa", "↑ ↓  volumen", "Inicio  ver en una esquina", "Atrás  salir"] }
            else { vec!["OK  pausa", "← →  10 s", "↑ ↓  volumen", "Mantén OK  subtítulos e idioma", "Inicio  ver en una esquina", "Atrás  salir"] };
        let opts: Option<AnyElement> = self.opts.filter(|_| !small).map(|sel| tv::dialog(div().w(px(620.)).flex().flex_col().gap_4().child(div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child("Subtítulos e idioma"))
            .children([("captions", "Subtítulos", "Cambiar o quitar"), ("volume", "Idioma del audio", "Cambiar al siguiente")].into_iter().enumerate().map(|(i, (g, t, s))| tv::row(("o", i), g, t, s, "", sel == i)))
            .child(div().text_size(px(16.)).text_color(rgba(0xffffff88)).child("↑ ↓  elegir    OK  cambiar    Atrás  cerrar"))).into_any_element());
        div().size_full().relative().overflow_hidden().bg(rgb(0x000000)).text_color(theme::text()).font_family(theme::FONT).track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| { if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k, cx); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, _, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter", cx); cx.notify(); }))
            .child(canvas(move |b, _, _| area.set(b), move |b, _, w, _| {
                let Some(i) = img else { return }; if iw < 1. || ih < 1. { return; }
                let r = (f32::from(b.size.width) / iw).min(f32::from(b.size.height) / ih); let (w2, h2) = (px(iw * r), px(ih * r));
                let _ = w.paint_image(b, Bounds::new(b.center() - point(w2 / 2., h2 / 2.), size(w2, h2)), Default::default(), i, 0, false);
            }).absolute().size_full())
            .when(self.img.is_none() || err.is_some(), |d| d.child(div().absolute().inset_0().flex().flex_col().items_center().justify_center().gap_4().text_size(px(if small { 15. } else { 24. })).text_color(rgba(0xffffffcc))
                .child(glyph(if tdt { "video" } else { "play" }, if small { 28. } else { 64. }).text_color(theme::accent()))
                .child(match &err { Some(e) => format!("No se puede ver: {e}"), None if st.loaded && st.w == 0 => if tdt { "Emisora de radio".into() } else { "Solo tiene sonido".into() }, None => if tdt { "Sintonizando…".into() } else { "Abriendo…".into() } })))
            .when(small, |d| d.child(div().absolute().inset_0().border_2().border_color(rgba(0xffffff40))).when(st.paused, |d| d.child(div().absolute().bottom_2().left_2().child(glyph("pause", 26.)))))
            .when(show, |d| d.child(div().absolute().left_0().right_0().bottom_0().px(px(tv::PAD)).pt(px(60.)).pb(px(48.)).flex().flex_col().gap_4()
                .bg(gpui::linear_gradient(0., gpui::linear_color_stop(rgba(0x000000e0), 0.), gpui::linear_color_stop(rgba(0x00000000), 1.)))
                .child(div().flex().items_end().gap_6().child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().text_size(px(34.)).font_weight(FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title)).when(!sub.is_empty(), |d| d.child(div().text_size(px(20.)).text_color(rgba(0xffffffaa)).child(sub))))
                    .when(self.live() && !tdt, |d| d.child(div().px_3().py_1().rounded(px(6.)).bg(rgb(0xc62828)).text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("EN DIRECTO")))
                    .child(div().text_size(px(30.)).font_weight(FontWeight::LIGHT).child(tv::now().0)))
                .when(!self.live() && st.secs > 0., |d| d.child(div().flex().items_center().gap_4().text_size(px(20.)).child(mmss(st.pos))
                    .child(div().flex_1().h(px(6.)).rounded_full().bg(rgba(0xffffff33)).child(div().h_full().rounded_full().bg(theme::accent()).w(gpui::relative((st.pos / st.secs).clamp(0., 1.) as f32)))).child(mmss(st.secs))))
                .child(div().flex().gap_6().text_size(px(16.)).text_color(rgba(0xffffffaa)).children(hints.into_iter().map(|t| div().child(t))))))
            .when_some(opts, |d, o| d.child(o))
            .when_some(self.msg.clone().filter(|_| !small), |d, (t, _)| d.child(tv::toast(t)))
    }
}

fn main() { run_app_as("Reproductor", 1920., 1080., Some(ME.into()), |w, cx| Player::new(w, cx)); }

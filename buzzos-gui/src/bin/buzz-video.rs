//! buzz-video — reproductor de vídeo de BuzzOS
//!   buzz-video            los vídeos de ~/Vídeos
//!   buzz-video ARCHIVO    lo reproduce (y desde ahí, los demás de su carpeta)
use buzz_apps::{fluent::{self, glyph}, free_name, human, root, run_app, theme, video::{self, Engine, Status}};
use gpui::{canvas, div, point, prelude::*, px, rgb, rgba, size, uniform_list, Bounds, Context, FocusHandle, KeyDownEvent, Pixels, Point, RenderImage, SharedString, Window};
use std::{cell::Cell, io::{BufRead, BufReader}, os::unix::net::{UnixListener, UnixStream}, path::{Path, PathBuf}, rc::Rc, sync::Arc, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq)]
enum Menu { Ctx, Subs, Audio, Speed }
struct Video {
    focus: FocusHandle, eng: Result<Engine, String>, st: Status,
    file: Option<PathBuf>, files: Vec<PathBuf>, lib: Vec<(PathBuf, u64)>, sel: usize,
    img: Option<Arc<RenderImage>>, old: Vec<Arc<RenderImage>>, area: Rc<Cell<Bounds<Pixels>>>,
    vol: f32, muted: bool, drag: Option<(f64, Instant)>,
    /// último movimiento del ratón: los controles se esconden solos
    moved: Instant, mouse: Point<Pixels>, over: bool, hidden: bool,
    menu: Option<(Point<Pixels>, Menu)>, msg: Option<(SharedString, Instant)>, awake: Option<Instant>,
    sock: Option<PathBuf>, scroll: gpui::UniformListScrollHandle,
}

fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
fn places() -> PathBuf { home().join(".cache/buzz-video/posiciones") }
fn cfg() -> PathBuf { home().join(".config/buzz-video") }
fn mmss(s: f64) -> String { let s = s.max(0.0) as u64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }
fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }
fn walk(d: &Path, v: &mut Vec<(PathBuf, u64)>, depth: usize) {
    if depth > 8 || v.len() > 20_000 { return; }
    let mut e: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().collect(); e.sort_by_key(|e| e.file_name());
    for e in e {
        if e.file_name().to_string_lossy().starts_with('.') { continue; }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { walk(&e.path(), v, depth + 1); } else if video::is_video(&e.path()) { v.push((e.path(), std::fs::metadata(e.path()).map(|m| m.len()).unwrap_or(0))); }
    }
}
/// Dónde se quedó cada vídeo (los 200 últimos), una línea «segundos<tab>ruta»
fn place(p: &Path) -> f64 { std::fs::read_to_string(places()).unwrap_or_default().lines().filter_map(|l| l.split_once('\t')).find(|x| Path::new(x.1) == p).and_then(|x| x.0.parse().ok()).unwrap_or(0.0) }
fn set_place(p: &Path, at: f64) {
    let old = std::fs::read_to_string(places()).unwrap_or_default();
    let mut v: Vec<String> = old.lines().filter(|l| l.split_once('\t').is_some_and(|x| Path::new(x.1) != p)).map(String::from).collect();
    if at > 0.0 && !p.to_string_lossy().contains('\n') { v.insert(0, format!("{at:.1}\t{}", p.display())); }
    v.truncate(200); let _ = std::fs::create_dir_all(places().parent().unwrap()); let tmp = places().with_extension("tmp");
    if std::fs::write(&tmp, v.join("\n")).is_ok() { let _ = std::fs::rename(tmp, places()); }
}

/// Las claves de los menús son texto fijo: cada una se guarda una sola vez
fn intern(s: String) -> &'static str {
    static T: std::sync::Mutex<std::collections::BTreeSet<&'static str>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut t = T.lock().unwrap();
    if let Some(x) = t.get(s.as_str()) { return x; }
    let x: &'static str = Box::leak(s.into_boxed_str()); t.insert(x); x
}

impl Video {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Arc<RenderImage>>();
        let eng = Engine::new(move |f| { let _ = tx.unbounded_send(f); });
        let vol = std::fs::read_to_string(cfg()).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(1.0f32).clamp(0.0, 1.0);
        let mut s = Video { focus: cx.focus_handle(), eng, st: Status::default(), file: None, files: vec![], lib: vec![], sel: 0, img: None, old: vec![], area: Rc::new(Cell::new(Bounds::default())), vol, muted: false, drag: None,
            moved: Instant::now(), mouse: Point::default(), over: false, hidden: false, menu: None, msg: None, awake: None, sock: None, scroll: gpui::UniformListScrollHandle::new() };
        s.focus.focus(w, cx); s.apply_vol(); s.serve(w, cx);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(mut f) = rx.next().await {
                // si la ventana va con retraso, solo interesa el último
                while let Ok(n) = rx.try_recv() { f = n; }
                if this.update(cx, |s: &mut Video, cx| { if s.file.is_some() { if let Some(o) = s.img.replace(f) { s.old.push(o); } cx.notify(); } }).is_err() { break; }
            }
        }).detach();
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            if this.update_in(cx, |s: &mut Video, w, cx| s.tick(w, cx)).is_err() { break; }
        }).detach();
        cx.on_release(|s, _| { s.remember(); if let Some(p) = &s.sock { let _ = std::fs::remove_file(p); } }).detach();
        match std::env::args().nth(1).and_then(|a| std::path::absolute(a).ok()) { Some(p) => s.open(p, w, cx), None => s.scan(cx) }
        s
    }
    fn scan(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async { let d = buzz_apps::user_dir("VIDEOS"); let mut v = vec![]; if d != home() { walk(&d, &mut v, 0); } v }).await;
            let _ = this.update(cx, |s, cx| { s.lib = v; s.sel = 0; cx.notify(); });
        }).detach();
    }
    /// Teclas multimedia (llegan por buzz-music --toggle…)
    fn serve(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("buzz-video.sock")) else { return };
        // puede haber varias ventanas: las teclas van a la primera
        if UnixStream::connect(&p).is_ok() { return; }
        let _ = std::fs::remove_file(&p);
        let Ok(l) = UnixListener::bind(&p) else { return };
        self.sock = Some(p);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        std::thread::spawn(move || for s in l.incoming().flatten() { let _ = s.set_read_timeout(Some(Duration::from_secs(1))); let mut t = String::new(); if BufReader::new(s).read_line(&mut t).is_ok() && tx.unbounded_send(t).is_err() { return; } });
        cx.spawn_in(w, async move |this, cx| { use futures::StreamExt; while let Some(l) = rx.next().await {
            if this.update_in(cx, |s: &mut Video, w, cx| { match l.trim() { "toggle" => s.toggle(), "next" => s.step(1, w, cx), "prev" => s.step(-1, w, cx), "stop" => s.home(w, cx), _ => {} } cx.notify(); }).is_err() { break; }
        } }).detach();
    }

    fn cmd(&self, a: &[&str]) { if let Ok(e) = &self.eng { e.cmd(a); } }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }
    fn remember(&self) { if let (Some(p), true) = (&self.file, self.st.secs > 120.0) { set_place(p, if self.st.pos > 20.0 && self.st.pos < self.st.secs * 0.95 && !self.st.ended { self.st.pos } else { 0.0 }); } }
    fn open(&mut self, p: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if p.is_dir() { let mut v = vec![]; walk(&p, &mut v, 0); self.lib = v; return; }
        self.remember();
        let from = place(&p);
        let mut v: Vec<PathBuf> = p.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| video::is_video(p)).collect();
        v.sort_by_key(|p| name(p).to_lowercase()); self.files = v;
        w.set_window_title(&format!("{} - Vídeos", name(&p)));
        // que no suenen los dos a la vez
        let _ = std::process::Command::new("buzz-music").arg("--pause").spawn().map(|mut c| std::thread::spawn(move || c.wait()));
        if let Ok(e) = &self.eng { e.open(&p, from); }
        self.msg = None; if from > 0.0 { self.say(format!("Sigue donde lo dejaste, en {} · Inicio para empezar de nuevo", mmss(from))); }
        self.file = Some(p); self.st = Status { speed: 1.0, ..Default::default() }; self.moved = Instant::now(); self.old.extend(self.img.take()); self.menu = None; self.over = false;
        cx.notify();
    }
    fn home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember(); self.cmd(&["stop"]); self.file = None; self.old.extend(self.img.take()); self.st = Status::default(); self.hidden = false; self.msg = None;
        if w.is_fullscreen() { w.toggle_fullscreen(); } w.set_window_title("Vídeos"); self.scan(cx);
    }
    fn step(&mut self, d: i32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.file.as_ref().and_then(|f| self.files.iter().position(|p| p == f)) else { return };
        if let Some(p) = usize::try_from(i as i32 + d).ok().and_then(|i| self.files.get(i)).cloned() { self.open(p, w, cx); }
    }
    fn toggle(&mut self) { if self.file.is_none() { return; } if self.st.ended { self.cmd(&["seek", "0", "absolute"]); self.cmd(&["set", "pause", "no"]); } else { self.cmd(&["cycle", "pause"]); } self.moved = Instant::now(); }
    fn seek(&mut self, to: f64) { if self.st.loaded { let to = to.clamp(0.0, (self.st.secs - 0.5).max(0.0)); self.drag = Some((to, Instant::now())); self.moved = Instant::now(); self.cmd(&["seek", &format!("{to}"), "absolute"]); } }
    fn apply_vol(&self) { self.cmd(&["set", "volume", &format!("{}", self.vol * 100.0)]); self.cmd(&["set", "mute", if self.muted { "yes" } else { "no" }]); }
    fn set_vol(&mut self, v: f32) { self.vol = v.clamp(0.0, 1.0); self.muted = false; self.apply_vol(); self.moved = Instant::now(); let _ = std::fs::create_dir_all(cfg().parent().unwrap()); let _ = std::fs::write(cfg(), format!("{}", self.vol)); }

    fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.file.is_none() { return; }
        let Ok(e) = &self.eng else { return };
        let s = e.status();
        let a = self.area.get().size; let k = w.scale_factor();
        if s.w > 0 && s.h > 0 && a.width > px(1.) {
            let r = (f32::from(a.width) * k / s.w as f32).min(f32::from(a.height) * k / s.h as f32);
            // más píxeles de los que tiene el vídeo solo hacen falta para que los subtítulos salgan nítidos
            let subs = s.tracks.iter().any(|t| t.kind == "sub" && t.on);
            let r = if subs { r.min((1920.0 / s.w as f32).max(1.0)) } else { r.min(1.0) };
            e.size(((s.w as f32 * r).round() as u32).max(2), ((s.h as f32 * r).round() as u32).max(2));
        }
        if s.playing() && self.awake.is_none_or(|t| t.elapsed().as_secs() >= 20) { self.awake = Some(Instant::now()); buzz_apps::tell_shell("awake"); }
        let idle = self.moved.elapsed() > Duration::from_millis(2500);
        let hide = s.playing() && idle && self.menu.is_none() && !self.over && self.img.is_some();
        let stale = self.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5); if stale { self.msg = None; }
        let ch = stale || hide != self.hidden || s.pos as u64 != self.st.pos as u64 || s.paused != self.st.paused || s.ended != self.st.ended || s.loaded != self.st.loaded || s.error != self.st.error || s.tracks != self.st.tracks || s.speed != self.st.speed || s.secs != self.st.secs;
        if hide && !self.hidden { cx.hide_cursor_until_mouse_moves(); }
        self.hidden = hide; self.st = s;
        if ch { cx.notify(); }
    }

    fn act(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match k {
            "toggle" => self.toggle(), "next" => self.step(1, w, cx), "prev" => self.step(-1, w, cx), "full" => w.toggle_fullscreen(), "home" => self.home(w, cx),
            "shot" => {
                let d = buzz_apps::user_dir("PICTURES"); let _ = std::fs::create_dir_all(&d);
                let stem = self.file.as_ref().and_then(|f| f.file_stem()).unwrap_or_default().to_string_lossy().into_owned();
                let to = free_name(&d, &format!("{stem} {}.png", mmss(self.st.pos).replace(':', ".")));
                self.cmd(&["screenshot-to-file", &to.to_string_lossy(), "subtitles"]); self.say(format!("Fotograma guardado en Imágenes: {}", name(&to)));
            }
            "folder" => if let Some(d) = self.file.as_ref().and_then(|f| f.parent()) { let _ = std::process::Command::new("buzz-files").arg(d).spawn(); },
            k => if let Some((p, v)) = k.split_once(':') { self.cmd(&["set", p, v]); },
        }
    }
    fn menu_items(&self, m: Menu) -> Vec<fluent::MenuEntry> {
        use fluent::entry;
        let tracks = |kind: &str, prop: &str| self.st.tracks.iter().filter(|t| t.kind == kind).map(|t| entry(intern(format!("{prop}:{}", t.id)), if t.on { "check" } else { "" }, t.name.clone())).collect::<Vec<_>>();
        match m {
            Menu::Subs => { let t = tracks("sub", "sid"); let off = !self.st.tracks.iter().any(|t| t.kind == "sub" && t.on); let mut v = vec![entry("sid:no", if off { "check" } else { "" }, if t.is_empty() { "Sin subtítulos (arrastra aquí un .srt)" } else { "Desactivados" })]; v.extend(t); v }
            Menu::Audio => tracks("audio", "aid"),
            Menu::Speed => [("0.5", "0,5×"), ("0.75", "0,75×"), ("1", "Normal"), ("1.25", "1,25×"), ("1.5", "1,5×"), ("2", "2×")].iter().map(|(v, l)| entry(intern(format!("speed:{v}")), if (self.st.speed - v.parse::<f64>().unwrap()).abs() < 0.01 { "check" } else { "" }, *l)).collect(),
            Menu::Ctx => { let i = self.file.as_ref().and_then(|f| self.files.iter().position(|p| p == f)).unwrap_or(0);
                vec![entry("toggle", if self.st.playing() { "pause" } else { "play" }, if self.st.playing() { "Pausar" } else { "Reproducir" }).shortcut("Espacio"), entry("prev", "prev", "Vídeo anterior").shortcut("P").enabled(i > 0), entry("next", "next", "Vídeo siguiente").shortcut("N").enabled(i + 1 < self.files.len()).sep(),
                entry("full", "fullscreen", "Pantalla completa").shortcut("F"), entry("shot", "picture", "Guardar este fotograma").shortcut("S").enabled(self.img.is_some()).sep(), entry("folder", "folder", "Abrir la carpeta que lo contiene"), entry("home", "view-list", "Ver todos los vídeos")] }
        }
    }

    fn library(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let body = if self.lib.is_empty() {
            div().flex_1().flex().flex_col().items_center().justify_center().gap_2().text_color(fluent::text2()).child(glyph("video", 48.).text_color(theme::accent())).child(div().text_sm().child("Todavía no hay vídeos"))
                .child(div().text_xs().child("Guárdalos en tu carpeta Vídeos, o arrastra uno aquí")).into_any_element()
        } else {
            uniform_list("lib", self.lib.len(), cx.processor(|s: &mut Video, r: std::ops::Range<usize>, _, cx| r.map(|i| {
                let (p, n) = s.lib[i].clone();
                div().id(("v", i)).w_full().h(px(52.)).flex().items_center().gap_3().px_5().cursor_pointer().when(s.sel == i, |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                    .on_click(cx.listener(move |s, _, w, cx| { s.sel = i; s.open(p.clone(), w, cx); }))
                    .child(glyph("video", 22.).text_color(theme::accent()))
                    .child(div().flex_1().min_w_0().text_sm().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name(&s.lib[i].0)))
                    .child(div().text_xs().text_color(fluent::text2()).child(human(n)))
            }).collect())).track_scroll(&self.scroll).flex_1().into_any_element()
        };
        div().flex_1().min_h_0().flex().flex_col().child(div().px_5().pt_5().pb_3().text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Vídeos")).child(body).into_any_element()
    }
}

impl Render for Video {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // los fotogramas ya vistos, fuera de la memoria de la gráfica
        for o in self.old.drain(..) { let _ = window.drop_image(o); }
        let w = f32::from(window.viewport_size().width);
        let viewing = self.file.is_some();
        let lib = if viewing { None } else { Some(self.library(cx)) };
        if self.drag.is_some_and(|d| d.1.elapsed() > Duration::from_millis(500)) { self.drag = None; }
        let (st, pos) = (self.st.clone(), self.drag.map(|d| d.0).unwrap_or(self.st.pos));
        let err = self.eng.as_ref().err().cloned().or_else(|| st.error.clone());
        let (img, area, vw, vh) = (self.img.clone(), self.area.clone(), st.w as f32, st.h as f32);
        let show = viewing && !self.hidden;
        let audios = st.tracks.iter().filter(|t| t.kind == "audio").count();
        let btn = |id: &'static str, g: &str, cx: &mut Context<Self>| { let _ = &cx; fluent::command(id, g, None) };
        let open_menu = |m: Menu| move |s: &mut Video, ev: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Video>| { let n = s.menu_items(m).len() as f32; s.menu = Some((point(ev.position().x - px(120.), ev.position().y - px(n * 34. + 34.)), m)); cx.notify(); };

        root().track_focus(&self.focus).when(viewing, |d| d.bg(rgb(0x000000)))
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                let k = ev.keystroke.key.as_str();
                if ev.keystroke.modifiers.control || ev.keystroke.modifiers.alt { return; }
                if s.menu.is_some() && k == "escape" { s.menu = None; cx.notify(); return; }
                if s.file.is_none() {
                    match k { "down" => s.sel = (s.sel + 1).min(s.lib.len().saturating_sub(1)), "up" => s.sel = s.sel.saturating_sub(1), "enter" => if let Some(v) = s.lib.get(s.sel) { let p = v.0.clone(); s.open(p, w, cx); }, _ => {} }
                    s.scroll.scroll_to_item(s.sel, gpui::ScrollStrategy::Center); cx.notify(); return;
                }
                match k {
                    "space" | "k" => s.toggle(), "right" => s.seek(s.drag.map_or(s.st.pos, |d| d.0) + 5.0), "left" => s.seek(s.drag.map_or(s.st.pos, |d| d.0) - 5.0), "l" => s.seek(s.st.pos + 10.0), "j" => s.seek(s.st.pos - 10.0),
                    "home" => s.seek(0.0), "end" => s.seek(s.st.secs), "up" => s.set_vol(s.vol + 0.05), "down" => s.set_vol(s.vol - 0.05), "m" => { s.muted = !s.muted; s.apply_vol(); }
                    "f" | "f11" | "enter" => w.toggle_fullscreen(), "escape" => if w.is_fullscreen() { w.toggle_fullscreen(); } else { s.home(w, cx); }, "n" => s.step(1, w, cx), "p" => s.step(-1, w, cx), "s" => s.act("shot", w, cx), "c" => s.cmd(&["cycle", "sub"]),
                    "." => s.cmd(&["frame-step"]), "," => s.cmd(&["frame-back-step"]), _ => {}
                }
                cx.notify();
            }))
            .on_drop(cx.listener(|s, d: &gpui::ExternalPaths, w, cx| if let Some(p) = d.paths().first() {
                if s.file.is_some() && video::is_sub(p) { s.cmd(&["sub-add", &p.to_string_lossy(), "select"]); s.say(format!("Subtítulos: {}", name(p))); } else { s.open(p.clone(), w, cx); }
                cx.notify();
            }))
            .children(lib)
            .when(viewing, |d| d.child(div().id("view").relative().flex_1().min_h_0().overflow_hidden()
                .on_mouse_move(cx.listener(|s, ev: &gpui::MouseMoveEvent, w, cx| {
                    // al aparecer o irse los controles llegan movimientos sin que el ratón se mueva
                    if ev.position == s.mouse { return; }
                    s.mouse = ev.position; s.moved = Instant::now(); s.over = ev.position.y > w.viewport_size().height - px(96.) && !w.is_fullscreen();
                    if s.hidden { s.hidden = false; cx.notify(); }
                }))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(|s, ev: &gpui::MouseDownEvent, _, cx| { s.menu = Some((ev.position, Menu::Ctx)); cx.notify(); }))
                .on_scroll(cx.listener(|s, ev: &gpui::ScrollEvent, _, cx| { let y = f32::from(ev.delta.pixel_delta(px(40.)).y); if y != 0.0 { s.set_vol(s.vol + y.signum() * 0.05); s.say(format!("Volumen {} %", (s.vol * 100.).round())); cx.notify(); } }))
                .child(div().id("pic").absolute().inset_0().on_click(cx.listener(|s, ev: &gpui::ClickEvent, w, cx| { s.focus.focus(w, cx); if ev.click_count() == 2 { w.toggle_fullscreen(); } s.toggle(); cx.notify(); }))
                    .child(canvas({ let a = area.clone(); move |b, _, _| a.set(b) }, move |b, _, w, _| {
                        let Some(i) = img else { return };
                        if vw < 1.0 || vh < 1.0 { return; }
                        let r = (f32::from(b.size.width) / vw).min(f32::from(b.size.height) / vh);
                        let (iw, ih) = (px(vw * r), px(vh * r));
                        let _ = w.paint_image(b, Bounds::new(b.center() - point(iw / 2., ih / 2.), size(iw, ih)), Default::default(), i, 0, false);
                    }).absolute().size_full()))
                .when(self.img.is_none() || err.is_some(), |d| d.child(div().absolute().inset_0().flex().flex_col().items_center().justify_center().gap_3().text_sm().text_color(fluent::text2())
                    .child(glyph(if st.loaded && st.w == 0 { "music" } else { "video" }, 44.)).child(match &err { Some(e) => format!("No se puede reproducir: {e}"), None if st.loaded && st.w == 0 => "Solo tiene sonido".into(), None => "Abriendo…".into() })))
                .when_some(self.msg.clone(), |d, (t, _)| d.child(div().absolute().top(px(16.)).left_0().right_0().flex().justify_center().child(div().px_4().py_2().rounded(px(6.)).bg(rgba(0x202020e0)).border_1().border_color(fluent::stroke()).text_sm().child(t))))
                .when(show, |d| d.child(div().id("bar").occlude().absolute().left_0().right_0().bottom_0().px_4().pt_2().pb_3().flex().flex_col().gap_1().bg(rgba(0x1c1c1ce6)).border_t_1().border_color(fluent::stroke())
                    .on_mouse_move(cx.listener(|s, _, _, _| s.moved = Instant::now()))
                    .child(div().flex().items_center().gap_3().text_xs()
                        .child(div().w(px(50.)).text_right().child(mmss(pos)))
                        .child({ let e = cx.entity(); let secs = st.secs; fluent::slider("seek", if secs > 0.0 { (pos / secs) as f32 } else { 0.0 }, (w - 156.).max(60.), st.loaded && secs > 0.0, move |f, _, cx| e.update(cx, |s, cx| { s.seek(f as f64 * secs); cx.notify(); })) })
                        .child(div().w(px(50.)).child(mmss(st.secs))))
                    .child(div().flex().items_center()
                        .child(div().flex_1().flex().items_center().gap_1()
                            .child(btn("mute", if self.muted || self.vol == 0.0 { "mute" } else { "volume" }, cx).on_click(cx.listener(|s, _, _, cx| { s.muted = !s.muted; s.apply_vol(); cx.notify(); })))
                            .child({ let e = cx.entity(); fluent::slider("vol", if self.muted { 0.0 } else { self.vol }, 100., true, move |f, _, cx| e.update(cx, |s, cx| { s.set_vol(f); cx.notify(); })) }))
                        .child(div().flex().items_center().gap_1()
                            .child(btn("prev", "prev", cx).on_click(cx.listener(|s, _, w, cx| s.step(-1, w, cx))))
                            .child(btn("b10", "skip-back", cx).on_click(cx.listener(|s, _, _, cx| { s.seek(s.st.pos - 10.0); cx.notify(); })))
                            .child(div().id("play").size(px(40.)).mx_1().rounded_full().bg(theme::accent()).hover(|s| s.bg(theme::accent_hover())).cursor_pointer().flex().items_center().justify_center()
                                .child(glyph(if st.ended { "repeat" } else if st.playing() { "pause" } else { "play" }, 18.).text_color(theme::on_accent())).on_click(cx.listener(|s, _, _, cx| { s.toggle(); cx.notify(); })))
                            .child(btn("f10", "skip-forward", cx).on_click(cx.listener(|s, _, _, cx| { s.seek(s.st.pos + 10.0); cx.notify(); })))
                            .child(btn("next", "next", cx).on_click(cx.listener(|s, _, w, cx| s.step(1, w, cx)))))
                        .child(div().flex_1().flex().items_center().justify_end().gap_1()
                            .when(audios > 1, |d| d.child(btn("aud", "music", cx).on_click(cx.listener(open_menu(Menu::Audio)))))
                            .child(btn("subs", "captions", cx).on_click(cx.listener(open_menu(Menu::Subs))))
                            .child(btn("speed", "performance", cx).on_click(cx.listener(open_menu(Menu::Speed))))
                            .child(btn("full", "fullscreen", cx).on_click(cx.listener(|_, _, w, _| w.toggle_fullscreen())))))))))
            .when_some(self.menu.filter(|_| viewing), |d, (p, m)| {
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(p, self.menu_items(m), move |k, w, cx| a.update(cx, |s, cx| { s.act(k, w, cx); cx.notify(); }), move |_, cx| b.update(cx, |s, cx| { s.menu = None; cx.notify(); })))
            })
    }
}

fn main() { run_app("Vídeos", 1100., 700., Video::new); }

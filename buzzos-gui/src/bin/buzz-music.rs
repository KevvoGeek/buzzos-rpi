//! buzz-music — reproductor de música de BuzzOS
//!   buzz-music [ARCHIVO|CARPETA…]   abre la biblioteca (~/Música) y, si se dan, los reproduce
//!   buzz-music --toggle|--next|--prev|--stop   teclas multimedia: se lo dice a la ventana abierta
use buzz_apps::{audio::{self, Player, Status, Tags}, fluent::{self, glyph}, pic, root, run_app, theme, SearchField};
use gpui::{div, img, prelude::*, px, rgb, uniform_list, Context, FocusHandle, KeyDownEvent, ObjectFit, RenderImage, SharedString, Window};
use std::{collections::{HashMap, HashSet}, io::{BufRead, BufReader, Write}, os::unix::net::{UnixListener, UnixStream}, path::{Path, PathBuf}, sync::Arc, time::{Duration, UNIX_EPOCH}};

#[derive(Clone)]
struct Track { path: PathBuf, t: Tags }
#[derive(Clone, PartialEq)]
enum View { Songs, Albums, Artists, Album(String, String), Artist(String), Queue }
#[derive(Clone, Copy, PartialEq)]
enum Repeat { Off, All, One }

struct Music {
    focus: FocusHandle, search: SearchField, player: Player, st: Status,
    lib: Vec<Arc<Track>>, scanning: bool, view: View, sel: Option<usize>,
    /// lo que suena: la lista, el orden en que se recorre y por dónde va
    queue: Vec<Arc<Track>>, order: Vec<usize>, at: usize,
    shuffle: bool, repeat: Repeat, vol: f32, muted: bool,
    covers: HashMap<PathBuf, Option<Arc<RenderImage>>>, asked: HashSet<PathBuf>,
    menu: Option<(gpui::Point<gpui::Pixels>, usize)>, msg: Option<SharedString>,
    scroll: gpui::UniformListScrollHandle, fails: usize,
    /// al arrastrar la barra de tiempo, dónde está el dedo (para que no salte atrás)
    drag: Option<(f64, std::time::Instant)>,
    /// último aviso al escritorio de que no suspenda
    awake: Option<std::time::Instant>,
}

fn cfg() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-music") }
fn cache() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/buzz-music") }
fn sock() -> Option<PathBuf> { std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("buzz-music.sock")) }
fn mmss(s: f64) -> String { let s = s.max(0.0) as u64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }

fn walk(d: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 || out.len() > 100_000 { return; }
    let mut v: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().collect();
    v.sort_by_key(|e| e.file_name());
    for e in v {
        if e.file_name().to_string_lossy().starts_with('.') { continue; }
        let Ok(t) = e.file_type() else { continue };
        // un enlace a una carpeta puede dar vueltas sin fin: solo se siguen los de archivos
        if t.is_dir() { walk(&e.path(), out, depth + 1); } else if audio::is_audio(&e.path()) && e.path().is_file() { out.push(e.path()); }
    }
}

fn stamp(p: &Path) -> String { std::fs::metadata(p).map(|m| format!("{}-{}", m.len(), m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0))).unwrap_or_default() }

/// Lee las etiquetas en varios hilos; las de archivos que no han cambiado salen de la caché
fn read_all(paths: Vec<PathBuf>, keep: bool) -> Vec<Arc<Track>> {
    const SEP: char = '\u{1f}';
    let file = cache().join("biblioteca");
    let old: HashMap<String, Tags> = std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|l| {
        let f: Vec<&str> = l.split(SEP).collect();
        let &[p, st, title, artist, album, track, disc, secs] = f.as_slice() else { return None };
        Some((format!("{p}{SEP}{st}"), Tags { title: title.into(), artist: artist.into(), album: album.into(), track: track.parse().ok()?, disc: disc.parse().ok()?, secs: secs.parse().ok()? }))
    }).collect();
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(4);
    let (next, done) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new(vec![]));
    std::thread::scope(|s| for _ in 0..n { s.spawn(|| loop {
        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(p) = paths.get(i) else { break };
        let key = format!("{}{SEP}{}", p.display(), stamp(p));
        // un archivo estropeado no puede tirar el programa
        let t = old.get(&key).cloned().unwrap_or_else(|| std::panic::catch_unwind(|| audio::tags(p)).unwrap_or_else(|_| Tags { title: p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), ..Default::default() }));
        done.lock().unwrap().push((i, key, Arc::new(Track { path: p.clone(), t })));
    }); });
    let mut v = done.into_inner().unwrap(); v.sort_by_key(|x| x.0);
    if keep {
        let c = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
        let t: String = v.iter().filter(|x| !x.2.path.to_string_lossy().contains(['\n', SEP])).map(|(_, k, x)| format!("{k}{SEP}{}{SEP}{}{SEP}{}{SEP}{}{SEP}{}{SEP}{}\n", c(&x.t.title), c(&x.t.artist), c(&x.t.album), x.t.track, x.t.disc, x.t.secs)).collect();
        let _ = std::fs::create_dir_all(cache()); let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, t).is_ok() { let _ = std::fs::rename(&tmp, &file); }
    }
    v.into_iter().map(|x| x.2).collect()
}

fn key(s: &str) -> String { s.to_lowercase().chars().map(|c| match c { 'á' | 'à' | 'ä' | 'â' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' => 'i', 'ó' | 'ò' | 'ö' | 'ô' => 'o', 'ú' | 'ù' | 'ü' => 'u', 'ñ' => 'n', c => c }).collect() }

impl Music {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut search = SearchField::new("Buscar canción, artista o álbum", cx); search.width = 300.;
        let mut m = Music { focus: cx.focus_handle(), search, player: Player::new(), st: Status::default(), lib: vec![], scanning: true, view: View::Songs, sel: None,
            queue: vec![], order: vec![], at: 0, shuffle: false, repeat: Repeat::Off, vol: 0.8, muted: false, covers: HashMap::new(), asked: HashSet::new(), menu: None, msg: None,
            scroll: gpui::UniformListScrollHandle::new(), fails: 0, drag: None, awake: None };
        for l in std::fs::read_to_string(cfg()).unwrap_or_default().lines() {
            match l.split_once('=') { Some(("volumen", v)) => m.vol = v.parse().unwrap_or(0.8f32).clamp(0.0, 1.0), Some(("aleatorio", v)) => m.shuffle = v == "1", Some(("repetir", v)) => m.repeat = match v { "todo" => Repeat::All, "una" => Repeat::One, _ => Repeat::Off }, _ => {} }
        }
        m.player.volume(m.vol);
        m.focus.focus(w, cx);
        m.scan(cx);
        let args: Vec<PathBuf> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).filter_map(|a| std::path::absolute(a).ok()).collect();
        if !args.is_empty() { m.open(args, true, cx); }
        m.serve(w, cx);
        // el estado del motor, cinco veces por segundo mientras suena
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            if this.update(cx, |m: &mut Music, cx| m.tick(cx)).is_err() { break; }
        }).detach();
        m
    }

    /// Órdenes de otras ejecuciones: abrir más archivos y las teclas multimedia
    fn serve(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = sock() else { return };
        let _ = std::fs::remove_file(&p);
        let Ok(l) = UnixListener::bind(&p) else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        std::thread::spawn(move || for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            for l in BufReader::new(s).lines().map_while(Result::ok).take(10_000) { if tx.unbounded_send(l).is_err() { return; } }
            if tx.unbounded_send("fin".into()).is_err() { return; }
        });
        cx.spawn_in(w, async move |this, cx| {
            use futures::StreamExt;
            let mut files = vec![];
            while let Some(l) = rx.next().await {
                let r = this.update_in(cx, |m: &mut Music, w, cx| {
                    match l.as_str() {
                        "toggle" => m.toggle(), "next" => m.skip(1), "prev" => m.skip(-1), "stop" => m.stop(), "pause" => if m.st.playing { m.player.pause(true); m.st = m.player.status(); },
                        "fin" => if !files.is_empty() { m.open(std::mem::take(&mut files), true, cx); w.activate_window(); },
                        l => if let Some(p) = l.strip_prefix("abrir ") { files.push(PathBuf::from(p)); },
                    }
                    cx.notify();
                });
                if r.is_err() { break; }
            }
        }).detach();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.scanning = true;
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async {
                let d = buzz_apps::user_dir("MUSIC");
                let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
                let mut p = vec![]; if d != home { walk(&d, &mut p, 0); }
                let mut v = read_all(p, true);
                v.sort_by_cached_key(|t| (key(&t.t.title), t.path.clone()));
                v
            }).await;
            let _ = this.update(cx, |m, cx| { m.lib = v; m.scanning = false; m.sel = None; cx.notify(); });
        }).detach();
    }

    /// Archivos y carpetas de fuera de la biblioteca
    fn open(&mut self, paths: Vec<PathBuf>, play: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async move {
                let mut p = vec![]; for x in paths { if x.is_dir() { walk(&x, &mut p, 0); } else if x.is_file() { p.push(x); } }
                read_all(p, false)
            }).await;
            let _ = this.update(cx, |m, cx| {
                if v.is_empty() { m.msg = Some("Ahí no hay música que se pueda reproducir".into()); }
                else if play { m.start(v, 0); m.view = View::Queue; } else { m.add(v, false); }
                cx.notify();
            });
        }).detach();
    }

    fn now(&self) -> Option<&Arc<Track>> { self.order.get(self.at).and_then(|&i| self.queue.get(i)) }

    /// Orden nuevo, con la elegida la primera si es aleatorio
    fn reorder(&mut self, cur: usize) {
        self.order = (0..self.queue.len()).collect(); self.at = cur;
        if self.shuffle && !self.queue.is_empty() {
            let mut r = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
            self.order.remove(cur);
            for i in (1..self.order.len()).rev() { r ^= r << 13; r ^= r >> 7; r ^= r << 17; self.order.swap(i, (r % (i as u64 + 1)) as usize); }
            self.order.insert(0, cur); self.at = 0;
        }
    }

    fn start(&mut self, v: Vec<Arc<Track>>, i: usize) { self.queue = v; self.reorder(i); self.fails = 0; self.msg = None; self.play_now(); }
    fn play_now(&mut self) { if let Some(t) = self.now().cloned() { self.player.play(&t.path); self.prepare(); self.st = self.player.status(); } }
    fn following(&self) -> Option<usize> {
        if self.order.is_empty() { None } else if self.repeat == Repeat::One { Some(self.at) } else if self.at + 1 < self.order.len() { Some(self.at + 1) } else if self.repeat == Repeat::All { Some(0) } else { None }
    }
    fn prepare(&self) { self.player.set_next(self.following().map(|n| self.queue[self.order[n]].path.clone())); }

    fn skip(&mut self, d: i32) {
        if self.order.is_empty() { return; }
        // como en todos: «anterior» vuelve al principio si ya ha pasado un poco
        if d < 0 && (self.st.pos > 3.0 || self.at == 0 && self.repeat != Repeat::All) { self.player.seek(0.0); return; }
        let n = self.order.len() as i32; let to = self.at as i32 + d;
        if to >= n && self.repeat == Repeat::Off { return; }
        self.at = to.rem_euclid(n) as usize; self.fails = 0; self.play_now();
    }
    fn toggle(&mut self) {
        if self.st.path.is_none() || self.st.ended { if self.queue.is_empty() { let v = self.shown(); if !v.is_empty() { self.start(v, self.sel.unwrap_or(0)); } } else { if self.st.ended { self.at = 0; } self.play_now(); } }
        else { self.player.pause(self.st.playing); }
        self.st = self.player.status();
    }
    fn stop(&mut self) { self.player.stop(); self.st = self.player.status(); }

    /// Añade a la cola, al final o detrás de la que suena
    fn add(&mut self, v: Vec<Arc<Track>>, next: bool) {
        if self.queue.is_empty() { return self.start(v, 0); }
        let (n, from) = (v.len(), self.queue.len());
        self.queue.extend(v);
        if next { let at = self.at + 1; self.order.splice(at..at, from..from + n); } else { self.order.extend(from..from + n); }
        self.msg = Some(if n == 1 { "Añadida a la cola".into() } else { format!("{n} canciones añadidas a la cola").into() });
        self.prepare();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut s = self.player.status();
        // un archivo que no suena no tiene tiempo: que no se quede el del anterior
        if s.error.is_some() && !s.playing { s.pos = 0.0; s.secs = 0.0; }
        let moved = s.advanced != self.st.advanced;
        let changed = moved || s.playing != self.st.playing || s.pos as u64 != self.st.pos as u64 || s.error != self.st.error || s.secs != self.st.secs || s.playing && (s.pos - self.st.pos).abs() > 0.15;
        let new_err = s.error.is_some() && s.error != self.st.error;
        self.st = s;
        if moved { if let Some(n) = self.following() { self.at = n; } self.prepare(); }
        if new_err {
            let name = self.now().map(|t| t.t.title.clone()).unwrap_or_default();
            let e = self.st.error.clone().unwrap_or_default();
            self.msg = Some(format!("No se pudo reproducir «{name}»: {e}").into());
            // un archivo malo no para la lista; si el problema es la salida de sonido, sí
            if !e.contains("salida de sonido") && !e.contains("biblioteca de sonido") { self.fails += 1; if self.fails < self.order.len().min(20) && self.at + 1 < self.order.len() { self.at += 1; let m = self.msg.clone(); self.play_now(); self.msg = m; } }
        } else if self.st.playing && self.st.pos > 1.0 { self.fails = 0; }
        if self.st.playing && self.awake.is_none_or(|t| t.elapsed().as_secs() >= 20) { self.awake = Some(std::time::Instant::now()); buzz_apps::tell_shell("awake audio"); }
        if changed { cx.notify(); }
    }

    fn save(&self) { let _ = std::fs::create_dir_all(cfg().parent().unwrap()); let _ = std::fs::write(cfg(), format!("volumen={}\naleatorio={}\nrepetir={}\n", self.vol, self.shuffle as u8, match self.repeat { Repeat::Off => "no", Repeat::All => "todo", Repeat::One => "una" })); }
    fn set_vol(&mut self, v: f32) { self.vol = v.clamp(0.0, 1.0); self.muted = false; self.player.volume(self.vol); self.save(); }
    fn set_shuffle(&mut self) { self.shuffle = !self.shuffle; if let Some(&c) = self.order.get(self.at) { self.reorder(c); } self.prepare(); self.save(); }
    fn set_repeat(&mut self) { self.repeat = match self.repeat { Repeat::Off => Repeat::All, Repeat::All => Repeat::One, Repeat::One => Repeat::Off }; self.prepare(); self.save(); }
    fn seek(&mut self, to: f64) { if self.st.path.is_some() { let to = to.clamp(0.0, (self.st.secs - 0.2).max(0.0)); self.drag = Some((to, std::time::Instant::now())); self.player.seek(to); } }

    fn shown(&self) -> Vec<Arc<Track>> {
        let q = key(self.search.text.trim());
        let hit = |t: &Arc<Track>| q.split_whitespace().all(|w| key(&t.t.title).contains(w) || key(&t.t.artist).contains(w) || key(&t.t.album).contains(w));
        match &self.view {
            View::Queue => self.order.iter().map(|&i| self.queue[i].clone()).collect(),
            View::Album(a, _) if q.is_empty() => { let mut v: Vec<_> = self.lib.iter().filter(|t| &t.t.album == a && self.album_dir(t) == self.view_dir()).cloned().collect(); v.sort_by(|a, b| (a.t.disc, a.t.track, &a.path).cmp(&(b.t.disc, b.t.track, &b.path))); v }
            View::Artist(a) if q.is_empty() => { let mut v: Vec<_> = self.lib.iter().filter(|t| &t.t.artist == a).cloned().collect(); v.sort_by(|a, b| (&a.t.album, a.t.disc, a.t.track).cmp(&(&b.t.album, b.t.disc, b.t.track))); v }
            _ => self.lib.iter().filter(|t| hit(t)).cloned().collect(),
        }
    }
    // dos álbumes pueden llamarse igual («Grandes éxitos»): se distinguen por la carpeta
    fn album_dir(&self, t: &Track) -> String { t.path.parent().map(|p| p.display().to_string()).unwrap_or_default() }
    fn view_dir(&self) -> String { if let View::Album(_, d) = &self.view { d.clone() } else { String::new() } }

    /// (nombre, subtítulo, vista, canción para la carátula)
    fn groups(&self) -> Vec<(String, String, View, PathBuf)> {
        let q = key(self.search.text.trim());
        let mut m: std::collections::BTreeMap<(String, String), (String, String, View, PathBuf, usize)> = Default::default();
        for t in &self.lib {
            if self.view == View::Albums {
                let d = self.album_dir(t);
                let e = m.entry((key(&t.t.album), d.clone())).or_insert_with(|| (if t.t.album.is_empty() { "Sin álbum".into() } else { t.t.album.clone() }, t.t.artist.clone(), View::Album(t.t.album.clone(), d), t.path.clone(), 0));
                if e.1 != t.t.artist { e.1 = "Varios artistas".into(); } e.4 += 1;
            } else {
                let e = m.entry((key(&t.t.artist), t.t.artist.clone())).or_insert_with(|| (if t.t.artist.is_empty() { "Artista desconocido".into() } else { t.t.artist.clone() }, String::new(), View::Artist(t.t.artist.clone()), t.path.clone(), 0));
                e.4 += 1; e.1 = if e.4 == 1 { "1 canción".into() } else { format!("{} canciones", e.4) };
            }
        }
        m.into_values().filter(|g| q.is_empty() || key(&g.0).contains(&q) || key(&g.1).contains(&q)).map(|g| (g.0, g.1, g.2, g.3)).collect()
    }

    fn go(&mut self, v: View) { self.view = v; self.sel = None; self.search.text.clear(); self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top); }

    /// Carátula ya lista; si no, la pide y se ve cuando llegue
    fn cover(&mut self, p: &Path, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(c) = self.covers.get(p) { return c.clone(); }
        if self.asked.len() < 6 && self.asked.insert(p.to_path_buf()) {
            let q = p.to_path_buf();
            cx.spawn(async move |this, cx| {
                let r = q.clone();
                let c = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| audio::cover(&r).and_then(|d| pic::small(&d, 320))).ok().flatten() }).await;
                let _ = this.update(cx, |m, cx| { m.asked.remove(&q); if m.covers.len() > 300 { m.covers.clear(); } m.covers.insert(q, c); cx.notify(); });
            }).detach();
        }
        None
    }

    fn art(&mut self, p: Option<PathBuf>, size: f32, cx: &mut Context<Self>) -> gpui::Div {
        let c = p.and_then(|p| self.cover(&p, cx));
        let d = div().size(px(size)).flex_none().rounded(px(size.min(80.) * 0.09)).overflow_hidden().bg(rgb(theme::mix(theme::accent_hex(), 0x202020, 0.72))).flex().items_center().justify_center();
        match c { Some(i) => d.child(img(i).size_full().object_fit(ObjectFit::Cover)), None => d.child(glyph("music", size * 0.42).text_color(theme::accent())) }
    }

    fn menu_action(&mut self, k: &str, _cx: &mut Context<Self>) {
        let Some((_, i)) = self.menu.take() else { return };
        let v = self.shown();
        let Some(t) = v.get(i).cloned() else { return };
        match k {
            "play" => if self.view == View::Queue { self.at = i; self.play_now(); } else { self.start(v, i) },
            "next" => self.add(vec![t], true), "queue" => self.add(vec![t], false),
            "remove" => if i != self.at { let q = self.order.remove(i); let _ = q; if i < self.at { self.at -= 1; } self.prepare(); },
            "album" => { let d = self.album_dir(&t); self.go(View::Album(t.t.album.clone(), d)); }
            "artist" => self.go(View::Artist(t.t.artist.clone())),
            "folder" => if let Some(d) = t.path.parent() { let _ = std::process::Command::new("buzz-files").arg(d).spawn(); },
            _ => {}
        }
    }
    fn click(&mut self, i: usize, n: usize) { self.sel = Some(i); if n >= 2 { if self.view == View::Queue { self.at = i; self.fails = 0; self.play_now(); } else { let v = self.shown(); self.start(v, i); } } }
}

impl Render for Music {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = f32::from(window.viewport_size().width);
        let grid = matches!(self.view, View::Albums | View::Artists);
        let tracks = if grid { vec![] } else { self.shown() };
        let groups = if grid { self.groups() } else { vec![] };
        let cur = self.now().cloned();
        let title = match &self.view { View::Songs => "Canciones".into(), View::Albums => "Álbumes".into(), View::Artists => "Artistas".into(), View::Queue => "Cola de reproducción".into(),
            View::Album(a, _) => if a.is_empty() { "Sin álbum".to_string() } else { a.clone() }, View::Artist(a) => if a.is_empty() { "Artista desconocido".into() } else { a.clone() } };
        let total: f64 = tracks.iter().map(|t| t.t.secs).sum();
        let sub = if grid { String::new() } else { format!("{} · {}", if tracks.len() == 1 { "1 canción".into() } else { format!("{} canciones", tracks.len()) }, if total >= 3600.0 { format!("{} h {} min", total as u64 / 3600, total as u64 / 60 % 60) } else { format!("{} min", (total / 60.0).ceil() as u64) }) };
        let head_art = match &self.view { View::Album(..) => tracks.first().map(|t| t.path.clone()), _ => None };
        let head_art = head_art.map(|p| self.art(Some(p), 96., cx));
        let (c_art, c_alb) = (w >= 620., w >= 820.);
        let inside = matches!(self.view, View::Album(..) | View::Artist(_));
        let nav = |id: &'static str, ic: &str, l: &str, v: View, on: bool, cx: &mut Context<Self>| fluent::nav_item(id, glyph(ic, 16.), l.to_string(), on).on_click(cx.listener(move |m, _, w, cx| { m.go(v.clone()); m.focus.focus(w, cx); cx.notify(); }));
        let st = self.st.clone();
        // tras soltar la barra, el motor tarda un momento en llegar
        if self.drag.is_some_and(|d| d.1.elapsed() > Duration::from_millis(500)) { self.drag = None; }
        let pos = self.drag.map(|d| d.0).unwrap_or(st.pos);
        let on = |b: bool| if b { theme::accent() } else { fluent::text2() };
        let bar_w = (w - 700.).clamp(120., 620.);
        let playing = cur.as_ref().map(|t| t.path.clone()).filter(|_| st.path.is_some());
        let cover = { let p = cur.as_ref().map(|t| t.path.clone()); self.art(p, 56., cx) };
        let per = (((w - 232.) / 176.) as usize).max(1);

        root().track_focus(&self.focus)
            .on_key_down(cx.listener(|m, ev: &KeyDownEvent, w, cx| {
                let (k, c) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers.control);
                let typing = m.search.focus.is_focused(w);
                if m.menu.is_some() && k == "escape" { m.menu = None; }
                else if c && k == "f" { m.search.focus.focus(w, cx); }
                else if c && k == "right" { m.skip(1); } else if c && k == "left" { m.skip(-1); }
                else if c && k == "up" { m.set_vol(m.vol + 0.05); } else if c && k == "down" { m.set_vol(m.vol - 0.05); }
                else if typing && (k == "escape" || k == "enter" || k == "down") { if k == "escape" { m.search.text.clear(); } m.focus.focus(w, cx); m.sel = (k != "escape").then_some(0); }
                else if typing { if m.search.key(ev) { if matches!(m.view, View::Queue | View::Album(..) | View::Artist(_)) { m.view = View::Songs; } m.sel = None; } }
                else { match k {
                    "space" => m.toggle(), "right" => m.seek(m.st.pos + 5.0), "left" => m.seek(m.st.pos - 5.0), "m" => { m.muted = !m.muted; m.player.volume(if m.muted { 0.0 } else { m.vol }); }
                    "up" | "down" => { let n = m.shown().len(); if n > 0 && !matches!(m.view, View::Albums | View::Artists) { let i = match (m.sel, k) { (None, _) => 0, (Some(i), "up") => i.saturating_sub(1), (Some(i), _) => (i + 1).min(n - 1) }; m.sel = Some(i); m.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center); } }
                    "enter" => if let Some(i) = m.sel { m.click(i, 2) },
                    "backspace" => match m.view { View::Album(..) => m.go(View::Albums), View::Artist(_) => m.go(View::Artists), _ => {} },
                    _ => {}
                } }
                cx.notify();
            }))
            .on_drop(cx.listener(|m, d: &gpui::ExternalPaths, _, cx| { let play = m.queue.is_empty(); m.open(d.paths().to_vec(), play, cx); }))
            .child(div().flex().flex_1().min_h_0()
                .child(div().w(px(200.)).flex_none().flex().flex_col().gap(px(2.)).p_2()
                    .child(nav("n-songs", "music", "Canciones", View::Songs, self.view == View::Songs, cx))
                    .child(nav("n-albums", "library", "Álbumes", View::Albums, matches!(self.view, View::Albums | View::Album(..)), cx))
                    .child(nav("n-artists", "person", "Artistas", View::Artists, matches!(self.view, View::Artists | View::Artist(_)), cx))
                    .child(fluent::hsep())
                    .child(nav("n-queue", "view-list", "Cola de reproducción", View::Queue, self.view == View::Queue, cx))
                    .child(div().flex_1())
                    .child(fluent::nav_item("n-folder", glyph("folder", 16.), "Abrir carpeta", false).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-files").arg(buzz_apps::user_dir("MUSIC")).spawn(); }))
                    .child(fluent::nav_item("n-scan", glyph("refresh", 16.), if self.scanning { "Buscando…" } else { "Actualizar" }, false).on_click(cx.listener(|m, _, _, cx| { if !m.scanning { m.scan(cx); cx.notify(); } }))))
                .child(div().flex().flex_col().flex_1().min_w_0().bg(fluent::layer()).rounded_tl(px(8.)).border_t_1().border_l_1().border_color(fluent::stroke())
                    .child(div().flex().items_center().gap_4().px_5().pt_4().pb_3()
                        .when(inside, |d| d.child(fluent::command("back", "back", None).on_click(cx.listener(|m, _, _, cx| { let v = if matches!(m.view, View::Album(..)) { View::Albums } else { View::Artists }; m.go(v); cx.notify(); }))))
                        .children(head_art)
                        .child(div().flex_1().min_w_0().child(div().text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title)).child(div().text_xs().text_color(fluent::text2()).child(sub)))
                        .when(!tracks.is_empty() && self.view != View::Queue, |d| d.child(buzz_apps::button("play-all", "Reproducir todo", buzz_apps::Kind::Primary).on_click(cx.listener(|m, _, _, cx| { let v = m.shown(); let i = if m.shuffle { std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as usize).unwrap_or(0) % v.len().max(1) } else { 0 }; if !v.is_empty() { m.start(v, i); } cx.notify(); }))))
                        .child(fluent::search_box(&self.search, window)))
                    .when_some(self.msg.clone(), |d, t| d.child(div().id("msg").px_5().pb_2().cursor_pointer().child(fluent::info_bar(if t.starts_with("No ") || t.starts_with("Ah") { fluent::Severity::Error } else { fluent::Severity::Info }, t)).on_click(cx.listener(|m, _, _, cx| { m.msg = None; cx.notify(); }))))
                    .when(tracks.is_empty() && groups.is_empty(), |d| d.child(div().flex_1().flex().flex_col().items_center().justify_center().gap_2().text_color(fluent::text2())
                        .child(glyph("music", 48.).text_color(theme::accent()))
                        .child(div().text_sm().child(if self.scanning { "Buscando tu música…" } else if !self.search.text.is_empty() { "Nada coincide con la búsqueda" } else if self.view == View::Queue { "La cola está vacía" } else { "Todavía no hay música" }))
                        .when(!self.scanning && self.search.text.is_empty() && self.view != View::Queue, |d| d.child(div().text_xs().child("Guarda canciones en tu carpeta Música y pulsa Actualizar, o arrástralas aquí")))))
                    .when(!groups.is_empty(), |d| {
                        let round = self.view == View::Artists;
                        let n = groups.len().div_ceil(per);
                        d.child(uniform_list("grid", n, cx.processor(move |m: &mut Music, r: std::ops::Range<usize>, _, cx| r.map(|row| {
                            div().flex().gap_2().px_3().children(groups.iter().enumerate().skip(row * per).take(per).map(|(i, (name, sub, v, p))| {
                                let v = v.clone();
                                let a = m.art(Some(p.clone()), 148., cx);
                                div().id(("g", i)).w(px(168.)).h(px(216.)).p(px(10.)).flex().flex_col().gap_1().rounded(px(6.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
                                    .on_click(cx.listener(move |m, _, _, cx| { m.go(v.clone()); cx.notify(); }))
                                    .child(a.when(round, |d| d.rounded_full()))
                                    .child(div().mt_1().text_sm().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name.clone()))
                                    .child(div().text_xs().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(sub.clone()))
                            }))
                        }).collect())).track_scroll(&self.scroll).flex_1())
                    })
                    .when(!tracks.is_empty(), |d| {
                        let (sel, queue, at) = (self.sel, self.view == View::Queue, self.at);
                        let now_on = st.playing;
                        d.child(div().flex().items_center().h(px(30.)).px_5().text_xs().text_color(fluent::text2()).border_b_1().border_color(fluent::stroke())
                            .child(div().w(px(36.)).flex_none().child("#")).child(div().flex_1().child("Título")).when(c_art, |d| d.child(div().w(px(180.)).child("Artista"))).when(c_alb, |d| d.child(div().w(px(200.)).child("Álbum"))).child(div().w(px(56.)).text_right().child("Duración")))
                        .child(uniform_list("songs", tracks.len(), cx.processor(move |_m, r: std::ops::Range<usize>, _, cx| r.map(|i| {
                            let t = &tracks[i];
                            let cur = if queue { i == at && playing.is_some() } else { playing.as_ref() == Some(&t.path) };
                            let cell = |w: f32, s: &str| div().w(px(w)).flex_none().pr_3().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.to_string());
                            div().id(("s", i)).w_full().h(px(38.)).flex().items_center().px_5().text_sm().cursor_pointer().when(sel == Some(i), |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                                .on_click(cx.listener(move |m, ev: &gpui::ClickEvent, w, cx| { m.focus.focus(w, cx); m.click(i, ev.click_count()); cx.notify(); }))
                                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |m, ev: &gpui::MouseDownEvent, _, cx| { m.sel = Some(i); m.menu = Some((ev.position, i)); cx.notify(); }))
                                .child(div().w(px(36.)).flex_none().text_color(fluent::text2()).child(if cur { glyph(if now_on { "volume" } else { "pause" }, 14.).text_color(theme::accent()).into_any_element() } else { div().child(format!("{}", i + 1)).into_any_element() }))
                                .child(div().flex_1().min_w_0().pr_3().overflow_hidden().whitespace_nowrap().text_ellipsis().when(cur, |d| d.text_color(theme::accent())).child(t.t.title.clone()))
                                .when(c_art, |d| d.child(cell(180., &t.t.artist))).when(c_alb, |d| d.child(cell(200., &t.t.album)))
                                .child(div().w(px(56.)).flex_none().text_right().text_color(fluent::text2()).child(mmss(t.t.secs)))
                        }).collect())).track_scroll(&self.scroll).flex_1())
                    })))
            // barra de reproducción
            .child(div().h(px(88.)).flex_none().flex().items_center().gap_3().px_4().border_t_1().border_color(fluent::stroke())
                .child(cover)
                .child(div().w(px(190.)).flex_none().overflow_hidden()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(cur.as_ref().map(|t| t.t.title.clone()).unwrap_or_else(|| "Nada en reproducción".into())))
                    .child(div().text_xs().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(cur.as_ref().map(|t| t.t.artist.clone()).unwrap_or_default())))
                .child(div().flex_1().flex().flex_col().items_center().gap_1()
                    .child(div().flex().items_center().gap_1()
                        .child(fluent::command("shuffle", "shuffle", None).relative().child(div().absolute().inset_0().flex().items_center().justify_center().child(glyph("shuffle", 16.).text_color(on(self.shuffle)))).on_click(cx.listener(|m, _, _, cx| { m.set_shuffle(); cx.notify(); })))
                        .child(fluent::command("prev", "prev", None).on_click(cx.listener(|m, _, _, cx| { m.skip(-1); cx.notify(); })))
                        .child(div().id("play").size(px(40.)).mx_1().rounded_full().bg(theme::accent()).hover(|s| s.bg(theme::accent_hover())).cursor_pointer().flex().items_center().justify_center()
                            .child(glyph(if st.playing { "pause" } else { "play" }, 18.).text_color(theme::on_accent())).on_click(cx.listener(|m, _, _, cx| { m.toggle(); cx.notify(); })))
                        .child(fluent::command("next", "next", None).on_click(cx.listener(|m, _, _, cx| { m.skip(1); cx.notify(); })))
                        .child(fluent::command("repeat", "repeat", None).relative().child(div().absolute().inset_0().flex().items_center().justify_center().child(glyph(if self.repeat == Repeat::One { "repeat-one" } else { "repeat" }, 16.).text_color(on(self.repeat != Repeat::Off)))).on_click(cx.listener(|m, _, _, cx| { m.set_repeat(); cx.notify(); }))))
                    .child(div().flex().items_center().gap_3().text_xs().text_color(fluent::text2())
                        .child(div().w(px(46.)).text_right().child(mmss(pos)))
                        .child({ let e = cx.entity(); let secs = st.secs; fluent::slider("seek", if secs > 0.0 { (pos / secs) as f32 } else { 0.0 }, bar_w, st.path.is_some() && secs > 0.0, move |f, _, cx| e.update(cx, |m, cx| { m.seek(f as f64 * secs); cx.notify(); })) })
                        .child(div().w(px(46.)).child(mmss(st.secs)))))
                .child(div().w(px(190.)).flex_none().flex().items_center().justify_end().gap_2()
                    .child(fluent::command("mute", if self.muted || self.vol == 0.0 { "mute" } else { "volume" }, None).on_click(cx.listener(|m, _, _, cx| { m.muted = !m.muted; m.player.volume(if m.muted { 0.0 } else { m.vol }); cx.notify(); })))
                    .child({ let e = cx.entity(); fluent::slider("vol", if self.muted { 0.0 } else { self.vol }, 120., true, move |f, _, cx| e.update(cx, |m, cx| { m.set_vol(f); cx.notify(); })) })))
            .when_some(self.menu, |d, (p, i)| {
                use fluent::entry;
                let (a, b) = (cx.entity(), cx.entity());
                let mut v = vec![entry("play", "play", "Reproducir").shortcut("Intro")];
                if self.view == View::Queue { v.push(entry("remove", "close", "Quitar de la cola").enabled(i != self.at).sep()); }
                else { v.extend([entry("next", "next", "Reproducir a continuación"), entry("queue", "view-list", "Añadir a la cola").sep()]); }
                v.extend([entry("album", "library", "Ir al álbum"), entry("artist", "person", "Ir al artista").sep(), entry("folder", "folder", "Abrir la carpeta que la contiene")]);
                d.child(fluent::context_menu(p, v, move |k, _, cx| a.update(cx, |m, cx| { m.menu_action(k, cx); cx.notify(); }), move |_, cx| b.update(cx, |m, cx| { m.menu = None; cx.notify(); })))
            })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().and_then(|a| a.strip_prefix("--")).filter(|a| ["toggle", "next", "prev", "stop", "pause"].contains(a));
    // con un vídeo abierto, las teclas multimedia son para él
    if let Some(c) = cmd.filter(|c| *c != "pause") {
        if let Some(mut s) = std::env::var_os("XDG_RUNTIME_DIR").and_then(|d| UnixStream::connect(PathBuf::from(d).join("buzz-video.sock")).ok()) { let _ = writeln!(s, "{c}"); return; }
    }
    // una sola ventana: si ya está abierta, se lo decimos a ella
    if let Some(mut s) = sock().and_then(|p| UnixStream::connect(p).ok()) {
        if let Some(c) = cmd { let _ = writeln!(s, "{c}"); return; }
        for a in &args { if let Ok(p) = std::path::absolute(a) { let _ = writeln!(s, "abrir {}", p.display()); } }
        if !args.is_empty() { return; }
    }
    if cmd.is_some() { return; }
    run_app("Música", 1080., 700., Music::new);
}

//! buzz-photos — visor de imágenes de BuzzOS
//!   buzz-photos            las fotos de ~/Imágenes
//!   buzz-photos ARCHIVO    esa imagen (y con las flechas, las demás de su carpeta)
use buzz_apps::{button, copy_rec, fluent::{self, glyph}, free_name, human, pic::{self, Pic}, root, run_app, theme, trash, Kind};
use gpui::{canvas, div, img, point, prelude::*, px, rgb, size, uniform_list, Bounds, Context, FocusHandle, KeyDownEvent, ObjectFit, Pixels, Point, RenderImage, SharedString, Window};
use std::{cell::Cell, collections::{HashMap, HashSet}, path::{Path, PathBuf}, rc::Rc, sync::Arc, time::{Duration, Instant, UNIX_EPOCH}};

struct Photos {
    focus: FocusHandle,
    /// las imágenes entre las que se pasa, y la que se ve (None: la galería)
    files: Vec<PathBuf>, at: Option<usize>,
    home: Vec<PathBuf>, scanning: bool,
    pic: Option<Arc<Pic>>, err: Option<SharedString>,
    /// las últimas abiertas y la siguiente, para pasar sin esperar
    cache: Vec<(PathBuf, u32, Arc<Pic>)>, loading: HashSet<(PathBuf, u32)>,
    /// cuartos de vuelta a la derecha
    turn: u32,
    /// None: ajustada a la ventana. Si no, píxeles de pantalla por píxel de la imagen
    zoom: Option<f32>, pan: Point<Pixels>, drag: Option<(Point<Pixels>, Point<Pixels>)>,
    area: Rc<Cell<Bounds<Pixels>>>,
    frame: usize, frame_gen: usize,
    thumbs: HashMap<PathBuf, Option<Arc<RenderImage>>>, asked: HashSet<PathBuf>,
    info: bool, show: usize, menu: Option<Point<Pixels>>, msg: Option<(bool, SharedString, Instant)>,
    scroll: gpui::UniformListScrollHandle, sel: usize,
    undo: Option<trash::Item>,
}

fn list(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| pic::is_image(p) && p.is_file()).collect();
    v.sort_by_cached_key(|p| natural(&p.file_name().unwrap_or_default().to_string_lossy()));
    v
}
/// «foto2» antes que «foto10», como en el Explorador de Windows
fn natural(s: &str) -> Vec<(bool, u64, String)> {
    let (mut v, mut n, mut t) = (vec![], String::new(), String::new());
    for c in s.to_lowercase().chars().chain(['\0']) {
        if c.is_ascii_digit() && n.len() < 18 { if !t.is_empty() { v.push((true, 0, std::mem::take(&mut t))); } n.push(c); }
        else { if !n.is_empty() { v.push((false, n.parse().unwrap_or(0), String::new())); n.clear(); } if c != '\0' { t.push(c); } }
    }
    if !t.is_empty() { v.push((true, 0, t)); }
    v
}
fn walk(d: &Path, v: &mut Vec<(std::time::SystemTime, PathBuf)>, depth: usize) {
    if depth > 8 || v.len() > 50_000 { return; }
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with('.') { continue; }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { walk(&e.path(), v, depth + 1); }
        else if pic::is_image(&e.path()) { if let Ok(m) = std::fs::metadata(e.path()) { v.push((m.modified().unwrap_or(UNIX_EPOCH), e.path())); } }
    }
}
fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }

impl Photos {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut s = Photos { focus: cx.focus_handle(), files: vec![], at: None, home: vec![], scanning: false, pic: None, err: None, cache: vec![], loading: HashSet::new(), turn: 0, zoom: None, pan: point(px(0.), px(0.)), drag: None,
            area: Rc::new(Cell::new(Bounds::default())), frame: 0, frame_gen: 0, thumbs: HashMap::new(), asked: HashSet::new(), info: false, show: 0, menu: None, msg: None, scroll: gpui::UniformListScrollHandle::new(), sel: 0, undo: None };
        s.focus.focus(w, cx);
        match std::env::args().nth(1).and_then(|a| std::path::absolute(a).ok()) { Some(p) => s.open_path(p, w, cx), None => s.scan(cx) }
        s
    }

    fn open_path(&mut self, p: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if p.is_dir() { self.files = list(&p); self.home = self.files.clone(); self.at = None; return; }
        self.files = p.parent().map(list).unwrap_or_default();
        // aunque su extensión no sea de imagen: si la han abierto con esto, se intenta
        let i = self.files.iter().position(|f| *f == p).unwrap_or_else(|| { self.files.insert(0, p); 0 });
        self.go(i, w, cx);
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.scanning = true;
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async {
                let (d, home) = (buzz_apps::user_dir("PICTURES"), PathBuf::from(std::env::var_os("HOME").unwrap_or_default()));
                let mut v = vec![]; if d != home { walk(&d, &mut v, 0); }
                v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                v.into_iter().map(|x| x.1).collect::<Vec<_>>()
            }).await;
            let _ = this.update(cx, |s, cx| { s.home = v; s.scanning = false; cx.notify(); });
        }).detach();
    }

    fn cur(&self) -> Option<&PathBuf> { self.at.and_then(|i| self.files.get(i)) }

    fn go(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if i >= self.files.len() { return; }
        self.at = Some(i); self.turn = 0; self.zoom = None; self.pan = point(px(0.), px(0.)); self.frame = 0; self.err = None; self.menu = None;
        w.set_window_title(&format!("{} - Fotos", name(&self.files[i])));
        self.fetch(cx);
    }

    /// Pone la imagen actual; si no está cargada la pide, y adelanta la siguiente
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur().cloned() else { return };
        self.frame_gen += 1;
        match self.cache.iter().position(|c| c.0 == p && c.1 == self.turn) {
            Some(i) => { let c = self.cache.remove(i); self.pic = Some(c.2.clone()); self.cache.push(c); self.animate(cx); let n = self.at.map(|a| a + 1).and_then(|a| self.files.get(a)).cloned(); if let Some(n) = n { self.load(n, 0, cx); } }
            None => { self.pic = None; self.load(p, self.turn, cx); }
        }
    }

    fn load(&mut self, p: PathBuf, turn: u32, cx: &mut Context<Self>) {
        if self.cache.iter().any(|c| c.0 == p && c.1 == turn) || self.loading.len() > 4 || !self.loading.insert((p.clone(), turn)) { return; }
        cx.spawn(async move |this, cx| {
            let q = p.clone();
            let r = cx.background_executor().spawn(async move {
                // un archivo retorcido no puede cerrar el visor
                std::panic::catch_unwind(|| if turn == 0 { pic::load(&q) } else { pic::pixels(&q, 2048).map(|m| Pic::new(rotated(m, turn))) }).unwrap_or_else(|_| Err("el archivo está dañado".into()))
            }).await;
            let _ = this.update(cx, |s: &mut Photos, cx| {
                s.loading.remove(&(p.clone(), turn));
                let mine = s.cur() == Some(&p) && s.turn == turn;
                match r {
                    Ok(x) => {
                        let x = Arc::new(x);
                        // como mucho 500 MB, y siempre la que se está viendo
                        s.cache.push((p.clone(), turn, x));
                        while s.cache.len() > 1 && (s.cache.len() > 4 || s.cache.iter().map(|c| c.2.bytes).sum::<usize>() > 500 << 20) {
                            let Some(i) = s.cache.iter().position(|c| !(s.cur() == Some(&c.0) && c.1 == s.turn)) else { break };
                            s.cache.remove(i);
                        }
                        if mine { s.fetch(cx); }
                    }
                    Err(e) => if mine { s.err = Some(e.into()); },
                }
                // si mientras tanto se pasó a otra y no cabía en la espera, ahora sí
                if s.pic.is_none() && s.err.is_none() && !mine { if let Some(c) = s.cur().cloned() { let t = s.turn; s.load(c, t, cx); } }
                cx.notify();
            });
        }).detach();
    }

    fn animate(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.pic.clone().filter(|p| !p.delays.is_empty()) else { return };
        let g = self.frame_gen;
        cx.spawn(async move |this, cx| { let mut i = 0; loop {
            cx.background_executor().timer(Duration::from_millis(p.delays[i] as u64)).await;
            i = (i + 1) % p.delays.len();
            if !this.update(cx, |s: &mut Photos, cx| { let ok = s.frame_gen == g; if ok { s.frame = i; cx.notify(); } ok }).unwrap_or(false) { break; }
        } }).detach();
    }

    fn step(&mut self, d: i32, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(i), n) = (self.at, self.files.len() as i32) else { return };
        if n > 1 { self.go((i as i32 + d).rem_euclid(n) as usize, w, cx); }
    }

    fn slideshow(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.show > 0 { self.show = 0; return; }
        if self.at.is_none() || self.files.len() < 2 { return; }
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let me = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed); self.show = me;
        if !w.is_fullscreen() { w.toggle_fullscreen(); }
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            if !this.update_in(cx, |s: &mut Photos, w, cx| { let ok = s.show == me; if ok { s.step(1, w, cx); cx.notify(); } ok }).unwrap_or(false) { break; }
        }).detach();
    }

    /// Píxeles de la pantalla por píxel de la imagen para que quepa (sin agrandar las pequeñas)
    fn fit(&self, scale: f32) -> f32 {
        let (Some(p), a) = (&self.pic, self.area.get().size) else { return 1.0 };
        let (aw, ah) = (f32::from(a.width) * scale, f32::from(a.height) * scale);
        (aw / p.w as f32).min(ah / p.h as f32).min(1.0).max(0.001)
    }
    fn zoom_to(&mut self, to: f32, around: Option<Point<Pixels>>, w: &Window) {
        if self.pic.is_none() { return; }
        let k = w.scale_factor(); let fit = self.fit(k);
        let old = self.zoom.unwrap_or(fit);
        let to = to.clamp(fit.min(0.05), 32.0);
        // el punto bajo el puntero se queda quieto
        let c = self.area.get().center(); let m = around.unwrap_or(c) - c;
        let r = to / old;
        self.pan = point(m.x - (m.x - self.pan.x) * r, m.y - (m.y - self.pan.y) * r);
        self.zoom = if (to - fit).abs() < fit * 0.01 { None } else { Some(to) };
        self.clamp(k);
    }
    /// Que no se pueda arrastrar fuera de la vista
    fn clamp(&mut self, k: f32) {
        let Some(p) = &self.pic else { return };
        let (z, a) = (self.zoom.unwrap_or_else(|| self.fit(k)) / k, self.area.get().size);
        let lim = |img: f32, area: Pixels| px(((img * z - f32::from(area)) / 2.0).max(0.0));
        let (x, y) = (lim(p.w as f32, a.width), lim(p.h as f32, a.height));
        self.pan = point(self.pan.x.clamp(-x, x), self.pan.y.clamp(-y, y));
    }

    fn rotate(&mut self, d: u32, cx: &mut Context<Self>) { if self.at.is_some() && self.err.is_none() { self.turn = (self.turn + d) % 4; self.zoom = None; self.pan = point(px(0.), px(0.)); self.frame = 0; self.fetch(cx); } }

    fn say(&mut self, ok: bool, t: impl Into<SharedString>) { self.msg = Some((ok, t.into(), Instant::now())); }

    fn delete(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(i), Some(p)) = (self.at, self.cur().cloned()) else { return };
        match trash::put(&p) {
            Ok(it) => { self.undo = Some(it); self.say(true, format!("«{}» está en la Papelera · Ctrl+Z para deshacer", name(&p))); }
            Err(trash::Why::NoTrash) => return self.say(false, "Este disco no tiene Papelera. Elimínala desde el Explorador de archivos"),
            Err(trash::Why::Err(e)) => return self.say(false, format!("No se pudo eliminar: {e}")),
        }
        self.files.remove(i); self.home.retain(|f| *f != p); self.cache.retain(|c| c.0 != p);
        if self.files.is_empty() { self.at = None; self.pic = None; w.set_window_title("Fotos"); } else { self.go(i.min(self.files.len() - 1), w, cx); }
    }
    fn restore(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.undo.take() else { return };
        match trash::restore(&t, None) { Ok(p) => { self.msg = None; self.home.insert(0, p.clone()); self.open_path(p, w, cx); } Err(e) => self.say(false, format!("No se pudo restaurar: {e}")) }
    }

    /// Trabajo con la imagen completa, fuera del hilo de la ventana
    fn work(&mut self, busy: &'static str, f: impl FnOnce(PathBuf, u32) -> Result<String, String> + Send + 'static, cx: &mut Context<Self>) {
        let (Some(p), t) = (self.cur().cloned(), self.turn) else { return };
        self.say(true, busy);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { f(p, t) }).await;
            let _ = this.update(cx, |s, cx| { match r { Ok(m) => s.say(true, m), Err(e) => s.say(false, e) } cx.notify(); });
        }).detach();
    }

    fn act(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match k {
            "copy" => self.work("Copiando…", |p, t| {
                let dir = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "no hay sesión gráfica")?;
                let f = PathBuf::from(&dir).join(format!("buzz-photos-{}.png", std::process::id()));
                pic::pixels(&p, 2048).map(|m| rotated(m, t))?.save(&f).map_err(|e| e.to_string())?;
                use std::io::{BufRead, Write};
                let r = std::os::unix::net::UnixStream::connect(PathBuf::from(dir).join("buzz-shell.sock")).and_then(|mut s| { writeln!(s, "clip {}", f.display())?; let mut l = String::new(); std::io::BufReader::new(s).read_line(&mut l)?; Ok(l) });
                let _ = std::fs::remove_file(&f);
                match r { Ok(l) if l.trim() == "ok" => Ok("Imagen copiada al portapapeles".into()), _ => Err("No se pudo copiar la imagen".into()) }
            }, cx),
            "path" => if let Some(p) = self.cur() { cx.write_to_clipboard(gpui::ClipboardItem::new_string(p.display().to_string())); self.say(true, "Ruta copiada"); },
            "wall" => self.work("Poniendo el fondo…", |p, t| {
                let h = PathBuf::from(std::env::var_os("HOME").ok_or("no hay carpeta personal")?);
                let d = h.join(".local/share/backgrounds"); std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                // una copia: así el fondo sigue aunque la foto se mueva o esté en un pendrive
                let n = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let jpg = p.extension().is_some_and(|e| ["jpg", "jpeg"].contains(&e.to_string_lossy().to_lowercase().as_str()));
                let to = free_name(&d, &format!("fondo-{n}.{}", if jpg { "jpg" } else { "png" }));
                let m = rotated(pic::pixels(&p, 3840)?, t);
                let m = if m.width().max(m.height()) > 5120 { image::DynamicImage::ImageRgba8(m).resize(5120, 5120, image::imageops::FilterType::Triangle).to_rgba8() } else { m };
                pic::save(&m, &to)?;
                let c = h.join(".config/buzz-shell"); std::fs::create_dir_all(&c).map_err(|e| e.to_string())?;
                let old = std::fs::read_to_string(c.join("wallpaper")).unwrap_or_default();
                std::fs::write(c.join("wallpaper"), format!("{}\n", to.display())).map_err(|e| e.to_string())?;
                // la copia anterior que hicimos ya no hace falta
                let old = PathBuf::from(old.trim()); if old.parent() == Some(&d) && name(&old).starts_with("fondo-") { let _ = std::fs::remove_file(old); }
                Ok("Listo: ya es tu fondo de escritorio".into())
            }, cx),
            "save" => self.work("Guardando…", |p, t| {
                let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let e = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let e = if ["jpg", "jpeg"].contains(&e.as_str()) { e } else { "png".into() };
                let to = free_name(p.parent().ok_or("no se puede guardar ahí")?, &format!("{stem} {}.{e}", if t == 0 { "copia" } else { "girada" }));
                if t == 0 && p.extension().is_some_and(|x| x.to_string_lossy().to_lowercase() == e) { copy_rec(&p, &to).map_err(|e| format!("No se pudo guardar: {e}"))?; } else { pic::save(&rotated(pic::pixels(&p, 2048)?, t), &to).map_err(|e| format!("No se pudo guardar: {e}"))?; }
                Ok(format!("Guardada como «{}»", name(&to)))
            }, cx),
            "folder" => if let Some(d) = self.cur().and_then(|p| p.parent()) { let _ = std::process::Command::new("buzz-files").arg(d).spawn(); },
            "info" => self.info = !self.info,
            "show" => self.slideshow(w, cx), "full" => w.toggle_fullscreen(),
            "delete" => self.delete(w, cx),
            _ => {}
        }
    }

    fn thumb(&mut self, p: &Path, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(t) = self.thumbs.get(p) { return t.clone(); }
        if self.asked.len() < 4 && self.asked.insert(p.to_path_buf()) {
            let q = p.to_path_buf();
            cx.spawn(async move |this, cx| {
                let r = q.clone();
                let t = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| pic::thumb(&r)).ok().flatten() }).await;
                let _ = this.update(cx, |s, cx| { s.asked.remove(&q); if s.thumbs.len() > 600 { s.thumbs.clear(); } s.thumbs.insert(q, t); cx.notify(); });
            }).detach();
        }
        None
    }

    fn gallery(&mut self, w: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.home.is_empty() {
            return div().flex_1().flex().flex_col().items_center().justify_center().gap_2().text_color(fluent::text2())
                .child(glyph("picture", 48.).text_color(theme::accent())).child(div().text_sm().child(if self.scanning { "Buscando tus fotos…" } else { "Todavía no hay fotos" }))
                .when(!self.scanning, |d| d.child(div().text_xs().child("Guárdalas en tu carpeta Imágenes, o arrastra una aquí"))).into_any_element();
        }
        let per = (((w - 24.) / 188.) as usize).max(1);
        let cell = (w - 24.) / per as f32;
        uniform_list("gal", self.home.len().div_ceil(per), cx.processor(move |s: &mut Photos, r: std::ops::Range<usize>, _, cx| r.map(|row| {
            let v: Vec<(usize, PathBuf)> = s.home.iter().cloned().enumerate().skip(row * per).take(per).collect();
            div().flex().px_3().children(v.into_iter().map(|(i, p)| {
                let t = s.thumb(&p, cx);
                div().id(("t", i)).w(px(cell)).h(px(cell * 0.8)).p(px(3.)).cursor_pointer()
                    .on_click(cx.listener(move |s, _, w, cx| { s.files = s.home.clone(); s.sel = i; s.go(i, w, cx); cx.notify(); }))
                    .child(div().size_full().rounded(px(4.)).overflow_hidden().bg(fluent::card_bg()).border_2().border_color(if s.sel == i { theme::accent() } else { gpui::rgba(0) }).hover(|s| s.opacity(0.85)).flex().items_center().justify_center()
                        .map(|d| match t { Some(t) => d.child(img(t).size_full().object_fit(ObjectFit::Cover)), None => d.child(glyph("picture", 22.).text_color(fluent::text3())) }))
            }))
        }).collect())).track_scroll(&self.scroll).flex_1().into_any_element()
    }
}

fn rotated(m: image::RgbaImage, turn: u32) -> image::RgbaImage { match turn % 4 { 1 => image::imageops::rotate90(&m), 2 => image::imageops::rotate180(&m), 3 => image::imageops::rotate270(&m), _ => m } }

impl Render for Photos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (full, k, w) = (window.is_fullscreen(), window.scale_factor(), f32::from(window.viewport_size().width));
        if self.msg.as_ref().is_some_and(|m| m.0 && m.2.elapsed() > Duration::from_secs(5)) { self.msg = None; }
        let cur = self.cur().cloned();
        let viewing = cur.is_some();
        let strip: Vec<(usize, PathBuf, Option<Arc<RenderImage>>)> = match self.at {
            Some(a) if !full && self.files.len() > 1 => { let n = ((w / 68.) as usize).clamp(3, 31); let from = a.saturating_sub(n / 2).min(self.files.len().saturating_sub(n)); let v: Vec<_> = (from..(from + n).min(self.files.len())).map(|i| (i, self.files[i].clone())).collect(); v.into_iter().map(|(i, p)| { let t = self.thumb(&p, cx); (i, p, t) }).collect() }
            _ => vec![],
        };
        let shown = self.zoom.unwrap_or_else(|| self.fit(k));
        let gallery = if viewing { None } else { Some(self.gallery(w, cx)) };
        let meta = cur.as_ref().and_then(|p| std::fs::metadata(p).ok());
        let (pic, frame, zoom, pan, area) = (self.pic.clone(), self.frame, self.zoom, self.pan, self.area.clone());
        let has = self.pic.is_some();
        let can = |on: bool| if on { theme::text() } else { fluent::text3() };
        let arrow = |id: &'static str, g: &str, d: i32, cx: &mut Context<Self>| div().id(id).size(px(44.)).rounded_full().bg(gpui::rgba(0x202020b0)).hover(|s| s.bg(gpui::rgba(0x3a3a3ae0))).cursor_pointer().flex().items_center().justify_center().child(glyph(g, 18.))
            .on_click(cx.listener(move |s, _, w, cx| { s.show = 0; s.step(d, w, cx); cx.notify(); }));

        root().track_focus(&self.focus).when(full, |d| d.bg(rgb(0x000000)))
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                let (k, c) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers.control);
                let ch = ev.keystroke.key_char.as_deref().unwrap_or("");
                if s.menu.is_some() && k == "escape" { s.menu = None; cx.notify(); return; }
                if s.at.is_none() {
                    let per = (((f32::from(w.viewport_size().width) - 24.) / 188.) as usize).max(1);
                    let n = s.home.len();
                    if n > 0 { match k {
                        "right" => s.sel = (s.sel + 1).min(n - 1), "left" => s.sel = s.sel.saturating_sub(1), "down" => s.sel = (s.sel + per).min(n - 1), "up" => s.sel = s.sel.saturating_sub(per),
                        "enter" => { s.files = s.home.clone(); let i = s.sel; s.go(i, w, cx); } "z" if c => s.restore(w, cx), _ => {}
                    } s.scroll.scroll_to_item(s.sel / per, gpui::ScrollStrategy::Center); }
                    cx.notify(); return;
                }
                let z = s.zoom.unwrap_or_else(|| s.fit(w.scale_factor()));
                match k {
                    "c" if c => s.act("copy", w, cx), "s" if c => s.act("save", w, cx), "z" if c => s.restore(w, cx), "r" if !c => s.rotate(if ev.keystroke.modifiers.shift { 3 } else { 1 }, cx),
                    "right" | "pagedown" | "space" => { s.show = 0; s.step(1, w, cx); } "left" | "pageup" | "backspace" => { s.show = 0; s.step(-1, w, cx); }
                    "home" => s.go(0, w, cx), "end" => { let n = s.files.len() - 1; s.go(n, w, cx); }
                    "delete" => s.delete(w, cx), "f11" | "f" => w.toggle_fullscreen(), "f5" => s.slideshow(w, cx), "i" => s.info = !s.info,
                    "escape" => if s.show > 0 || w.is_fullscreen() { s.show = 0; if w.is_fullscreen() { w.toggle_fullscreen(); } } else if !s.home.is_empty() { s.at = None; s.pic = None; w.set_window_title("Fotos"); },
                    _ if ch == "+" || k == "=" => s.zoom_to(z * 1.25, None, w), _ if ch == "-" => s.zoom_to(z / 1.25, None, w),
                    "0" => { s.zoom = None; s.pan = point(px(0.), px(0.)); } "1" => s.zoom_to(1.0, None, w),
                    _ => {}
                }
                cx.notify();
            }))
            .on_drop(cx.listener(|s, d: &gpui::ExternalPaths, w, cx| { if let Some(p) = d.paths().first() { s.open_path(p.clone(), w, cx); cx.notify(); } }))
            .when(!full, |d| d.child(div().flex().flex_none().items_center().gap_1().px_3().py_2().border_b_1().border_color(fluent::stroke())
                .child(fluent::command("gal", "view-grid", Some("Todas las fotos")).on_click(cx.listener(|s, _, w, cx| { s.at = None; s.pic = None; s.err = None; w.set_window_title("Fotos"); s.scan(cx); cx.notify(); })))
                .child(div().flex_1().min_w_0().px_2().text_sm().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(match &cur { Some(p) => name(p), None if self.home.is_empty() => String::new(), None => format!("{} fotos", self.home.len()) }))
                .when(viewing, |d| d
                    .child(fluent::command("zo", "zoom-out", None).on_click(cx.listener(move |s, _, w, cx| { s.zoom_to(shown / 1.25, None, w); cx.notify(); })))
                    .child(div().id("pct").w(px(52.)).text_center().text_xs().cursor_pointer().child(if has { format!("{} %", (shown * 100.).round()) } else { String::new() }).on_click(cx.listener(|s, _, w, cx| { s.zoom_to(1.0, None, w); cx.notify(); })))
                    .child(fluent::command("zi", "zoom-in", None).on_click(cx.listener(move |s, _, w, cx| { s.zoom_to(shown * 1.25, None, w); cx.notify(); })))
                    .child(fluent::command("fit", "fit", None).on_click(cx.listener(|s, _, _, cx| { s.zoom = None; s.pan = point(px(0.), px(0.)); cx.notify(); })))
                    .child(fluent::vsep())
                    .child(fluent::command("rot", "rotate", None).on_click(cx.listener(|s, _, _, cx| { s.rotate(1, cx); cx.notify(); })))
                    .child(fluent::command("del", "delete", None).on_click(cx.listener(|s, _, w, cx| { s.delete(w, cx); cx.notify(); })))
                    .child(fluent::command("info", "info", None).when(self.info, |d| d.bg(fluent::subtle_strong())).on_click(cx.listener(|s, _, _, cx| { s.info = !s.info; cx.notify(); })))
                    .child(fluent::vsep())
                    .child(fluent::command("show", "slideshow", None).text_color(can(self.files.len() > 1)).on_click(cx.listener(|s, _, w, cx| { s.slideshow(w, cx); cx.notify(); })))
                    .child(fluent::command("full", "fullscreen", None).on_click(cx.listener(|_, _, w, _| w.toggle_fullscreen())))
                    .child(fluent::command("more", "more", None).on_click(cx.listener(|s, ev: &gpui::ClickEvent, _, cx| { let p = ev.position(); s.menu = Some(point(p.x, p.y + px(14.))); cx.notify(); }))))))
            .when(self.turn != 0 && !full, |d| d.child(div().flex_none().flex().items_center().gap_3().px_4().py_2().text_sm().bg(fluent::card_bg()).child(div().flex_1().child("La has girado solo para verla.")).child(button("save-rot", "Guardar una copia girada", Kind::Primary).on_click(cx.listener(|s, _, w, cx| { s.act("save", w, cx); cx.notify(); })))))
            .when_some(self.msg.clone().filter(|_| !full), |d, (ok, t, _)| d.child(div().id("msg").flex_none().px_3().pt_2().cursor_pointer().child(fluent::info_bar(if ok { fluent::Severity::Info } else { fluent::Severity::Error }, t)).on_click(cx.listener(|s, _, _, cx| { s.msg = None; cx.notify(); }))))
            .children(gallery)
            .when(viewing, |d| d.child(div().flex().flex_1().min_h_0()
                .child(div().id("view").relative().flex_1().min_w_0().overflow_hidden().when(!full, |d| d.bg(rgb(0x191919)))
                    .when(self.zoom.is_some(), |d| d.cursor(if self.drag.is_some() { gpui::CursorStyle::ClosedHand } else { gpui::CursorStyle::OpenHand }))
                    .on_scroll(cx.listener(|s, ev: &gpui::ScrollEvent, w, cx| {
                        let y = f32::from(ev.delta.pixel_delta(px(40.)).y); if y == 0.0 { return; }
                        let z = s.zoom.unwrap_or_else(|| s.fit(w.scale_factor()));
                        s.zoom_to(z * (y / 200.0).clamp(-0.5, 0.5).exp(), Some(ev.position), w); cx.notify();
                    }))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, ev: &gpui::MouseDownEvent, w, cx| {
                        s.focus.focus(w, cx);
                        if ev.click_count == 2 { if s.zoom.is_some() { s.zoom = None; s.pan = point(px(0.), px(0.)); } else { let f = s.fit(w.scale_factor()); s.zoom_to(if f < 0.99 { 1.0 } else { 2.0 }, Some(ev.position), w); } }
                        else if s.zoom.is_some() { s.drag = Some((ev.position, s.pan)); }
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|s, ev: &gpui::MouseMoveEvent, w, cx| if let Some((from, pan)) = s.drag {
                        if ev.pressed_button != Some(gpui::MouseButton::Left) { s.drag = None; } else { s.pan = pan + (ev.position - from); s.clamp(w.scale_factor()); }
                        cx.notify();
                    }))
                    .on_mouse_up(gpui::MouseButton::Left, cx.listener(|s, _, _, cx| { s.drag = None; cx.notify(); }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(|s, ev: &gpui::MouseDownEvent, _, cx| { s.menu = Some(ev.position); cx.notify(); }))
                    .child(canvas({ let a = area.clone(); let me = cx.entity(); move |b, _, cx| { if a.get() != b { a.set(b); me.update(cx, |_, cx| cx.notify()); } } }, move |b, _, w, _| {
                        let Some(p) = &pic else { return };
                        let z = zoom.unwrap_or_else(|| (f32::from(b.size.width) * k / p.w as f32).min(f32::from(b.size.height) * k / p.h as f32).min(1.0));
                        let (iw, ih) = (p.w as f32 * z / k, p.h as f32 * z / k);
                        let at = Bounds::new(b.center() + pan - point(px(iw / 2.), px(ih / 2.)), size(px(iw), px(ih)));
                        let l = p.level(iw * k);
                        let _ = w.paint_image(b, at, Default::default(), l.clone(), if p.delays.is_empty() { 0 } else { frame.min(p.delays.len() - 1) }, false);
                    }).absolute().size_full())
                    .when(!has, |d| d.child(div().absolute().inset_0().flex().flex_col().items_center().justify_center().gap_3().text_sm().text_color(fluent::text2())
                        .child(glyph("picture", 40.)).child(match &self.err { Some(e) => format!("No se puede ver: {e}"), None => "Abriendo…".into() })))
                    .when(self.files.len() > 1 && self.show == 0, |d| d
                        .child(div().absolute().left(px(12.)).top_0().bottom_0().flex().items_center().child(arrow("prev", "chevron-left", -1, cx)))
                        .child(div().absolute().right(px(12.)).top_0().bottom_0().flex().items_center().child(arrow("next", "chevron-right", 1, cx)))))
                .when(self.info && !full, |d| d.child(div().w(px(270.)).flex_none().p_4().flex().flex_col().gap_3().border_l_1().border_color(fluent::stroke()).text_sm()
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Información"))
                    .children([("Nombre", cur.as_ref().map(|p| name(p))), ("Medidas", self.pic.as_ref().filter(|_| !cur.as_ref().is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")))).map(|p| format!("{} × {} píxeles{}", p.w, p.h, if p.w as u64 * p.h as u64 >= 1_000_000 { format!(" ({:.1} MP)", p.w as f64 * p.h as f64 / 1e6) } else { String::new() }))),
                        ("Tamaño", meta.as_ref().map(|m| human(m.len()))), ("Modificada", cur.as_ref().and_then(|p| std::process::Command::new("date").arg("-r").arg(p).arg("+%d/%m/%Y %H:%M").output().ok()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())),
                        ("Fotogramas", self.pic.as_ref().filter(|p| !p.delays.is_empty()).map(|p| p.delays.len().to_string())), ("Carpeta", cur.as_ref().and_then(|p| p.parent()).map(|p| p.display().to_string()))]
                        .into_iter().filter_map(|(a, b)| b.map(|b| div().child(div().text_xs().text_color(fluent::text2()).child(a)).child(b))))))))
            .when(!strip.is_empty(), |d| d.child(div().flex_none().h(px(72.)).flex().items_center().justify_center().gap_1().px_2().border_t_1().border_color(fluent::stroke()).overflow_hidden()
                .children(strip.into_iter().map(|(i, _, t)| div().id(("st", i)).size(px(if self.at == Some(i) { 60. } else { 50. })).flex_none().rounded(px(4.)).overflow_hidden().cursor_pointer().bg(fluent::card_bg()).border_2().border_color(if self.at == Some(i) { theme::accent() } else { gpui::rgba(0) }).hover(|s| s.opacity(0.8))
                    .on_click(cx.listener(move |s, _, w, cx| { s.show = 0; s.go(i, w, cx); cx.notify(); })).when_some(t, |d, t| d.child(img(t).size_full().object_fit(ObjectFit::Cover)))))))
            .when_some(self.menu.filter(|_| viewing), |d, p| {
                use fluent::entry;
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(p, vec![entry("copy", "copy", "Copiar imagen").shortcut("Ctrl+C").enabled(has), entry("path", "link", "Copiar como ruta de acceso"), entry("save", "save", if self.turn == 0 { "Guardar una copia" } else { "Guardar una copia girada" }).shortcut("Ctrl+S").enabled(has).sep(),
                    entry("wall", "desktop", "Establecer como fondo de escritorio").enabled(has), entry("show", "slideshow", "Presentación").shortcut("F5").enabled(self.files.len() > 1), entry("full", "fullscreen", "Pantalla completa").shortcut("F11").sep(),
                    entry("folder", "folder", "Abrir la carpeta que la contiene"), entry("info", "info", "Información").shortcut("I"), entry("delete", "delete", "Eliminar").shortcut("Supr").danger().sep()],
                    move |k, w, cx| a.update(cx, |s, cx| { s.act(k, w, cx); cx.notify(); }), move |_, cx| b.update(cx, |s, cx| { s.menu = None; cx.notify(); })))
            })
    }
}

fn main() { run_app("Fotos", 1100., 740., Photos::new); }

#[cfg(test)]
mod tests {
    #[test]
    fn orden() {
        let mut v = vec!["foto10.jpg", "Foto2.jpg", "foto1.jpg", "a.png", "2024-01.png", "foto2b.jpg"];
        v.sort_by_cached_key(|s| super::natural(s));
        assert_eq!(v, ["2024-01.png", "a.png", "foto1.jpg", "Foto2.jpg", "foto2b.jpg", "foto10.jpg"]);
    }
}

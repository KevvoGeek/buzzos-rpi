//! buzz-pdf [ARCHIVO] — visor de PDF: páginas seguidas, zoom, buscar, seleccionar y copiar texto, imprimir
use buzz_apps::{button, fluent::{self, command, glyph}, pdf::{self, Ask, Ch, Doc, Fail, Out}, root, run_app, theme, user_dir, Kind, SearchField};
use futures::{channel::mpsc::unbounded, StreamExt};
use gpui::{canvas, div, img, point, prelude::*, px, rgb, rgba, Bounds, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, RenderImage, ScrollDelta, SharedString, Window};
use std::{cell::Cell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

const GAP: f32 = 12.;
/// puntos del PDF (1/72") → píxeles (1/96")
const DPI: f32 = 96. / 72.;
#[derive(Clone, Copy, PartialEq)]
enum Fit { Width, Page, Free }
struct App {
    path: Option<PathBuf>, doc: Option<Doc>, err: Option<SharedString>, pw: Option<SearchField>, zoom: f32, fit: Fit, off: Point<f32>, area: Rc<Cell<Bounds<Pixels>>>, imgs: HashMap<usize, (f32, Option<Arc<RenderImage>>)>, asked: HashMap<usize, f32>, texts: HashMap<usize, Arc<Vec<Ch>>>,
    find: SearchField, finding: bool, hits: Vec<(usize, usize, usize)>, hit: usize, page: SearchField, sel: Option<((usize, usize), (usize, usize))>, drag: bool, bar: bool, list: Vec<PathBuf>, focus: FocusHandle, old: Vec<Arc<RenderImage>>,
}
type Cx<'a> = Context<'a, App>;
fn low(s: &str) -> String { s.to_lowercase().chars().map(|c| match c { 'á' | 'à' | 'ä' | 'â' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' | 'î' => 'i', 'ó' | 'ò' | 'ö' | 'ô' => 'o', 'ú' | 'ù' | 'ü' | 'û' => 'u', c if c.is_whitespace() => ' ', c => c }).collect() }

impl App {
    fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let mut find = SearchField::new("Buscar en el documento", cx); find.width = 240.; let mut page = SearchField::new("", cx); page.width = 52.;
        let mut a = App { path: None, doc: None, err: None, pw: None, zoom: 1., fit: Fit::Width, off: point(0., 0.), area: Default::default(), imgs: HashMap::new(), asked: HashMap::new(), texts: HashMap::new(), find, finding: false, hits: vec![], hit: 0, page, sel: None, drag: false, bar: false, list: vec![], focus: cx.focus_handle(), old: vec![] };
        a.focus.focus(w, cx); match std::env::args_os().nth(1) { Some(p) => a.open(std::path::absolute(&p).unwrap_or(p.into()), "", w, cx), None => a.recent() } a
    }
    fn recent(&mut self) { let mut v: Vec<_> = ["DOWNLOAD", "DOCUMENTS", "DESKTOP"].iter().flat_map(|d| std::fs::read_dir(user_dir(d)).into_iter().flatten().flatten()).filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf"))).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect(); v.sort(); self.list = v.into_iter().rev().map(|x| x.1).take(30).collect(); }
    fn open(&mut self, p: PathBuf, pw: &str, w: &mut Window, cx: &mut Cx) {
        let (tx, mut rx) = unbounded(); self.err = None;
        match pdf::open(&p, pw, move |o| tx.unbounded_send(o).is_ok()) {
            Ok(d) => { w.set_window_title(&format!("{} - PDF", p.file_name().unwrap_or_default().to_string_lossy())); self.pw = None; self.doc = Some(d); self.imgs.clear(); self.asked.clear(); self.texts.clear(); self.hits.clear(); self.sel = None; self.off = point(0., 0.); self.focus.focus(w, cx);
                cx.spawn(async move |this, cx| { while let Some(o) = rx.next().await { if this.update(cx, |a, cx| { a.got(o); cx.notify(); }).is_err() { break; } } }).detach(); }
            Err(Fail::Password) => { let bad = self.pw.is_some(); let mut f = SearchField::new("Contraseña", cx); f.secret = true; f.focus.focus(w, cx); self.pw = Some(f); if bad { self.err = Some("La contraseña no es correcta".into()); } }
            Err(Fail::Other(e)) => { self.err = Some(format!("No se puede abrir {}: {e}", p.display()).into()); self.recent(); }
        }
        self.path = Some(p); cx.notify();
    }
    fn got(&mut self, o: Out) { match o {
        Out::Page { n, scale, img } => { let i = img.and_then(|(w, h, d)| image::RgbaImage::from_raw(w, h, d)).map(|m| Arc::new(RenderImage::new(vec![image::Frame::new(m)]))); if let Some((_, Some(x))) = self.imgs.insert(n, (scale, i)) { self.old.push(x); } if self.asked.get(&n) == Some(&scale) { self.asked.remove(&n); } }
        Out::Text { n, t } => { self.texts.insert(n, t); if self.finding { self.search(false); } }
    } }
    fn scale(&self) -> f32 {
        let Some(d) = &self.doc else { return 1. }; let a = self.area.get().size; let (aw, ah) = ((f32::from(a.width) - 2. * GAP - 10.).max(50.), (f32::from(a.height) - 2. * GAP).max(50.)); let m = d.sizes.iter().fold(1f32, |m, s| m.max(s.0)); let i = self.top(self.zoom * DPI).0;
        match self.fit { Fit::Free => self.zoom * DPI, Fit::Width => (aw / m).min(2. * DPI), Fit::Page => (aw / d.sizes[i].0).min(ah / d.sizes[i].1) }
    }
    /// (página que está arriba, dónde empieza)
    fn top(&self, s: f32) -> (usize, f32) { let Some(d) = &self.doc else { return (0, 0.) }; let mid = self.off.y + f32::from(self.area.get().size.height) * 0.4; let mut y = GAP; for (i, p) in d.sizes.iter().enumerate() { let h = p.1 * s + GAP; if y + h > mid || i + 1 == d.sizes.len() { return (i, y); } y += h; } (0, GAP) }
    fn y_of(&self, n: usize, s: f32) -> f32 { GAP + self.doc.iter().flat_map(|d| d.sizes.iter().take(n)).map(|p| p.1 * s + GAP).sum::<f32>() }
    fn size(&self, s: f32) -> (f32, f32) { let Some(d) = &self.doc else { return (0., 0.) }; (d.sizes.iter().fold(0f32, |m, p| m.max(p.0 * s)) + 2. * GAP, self.y_of(d.sizes.len(), s)) }
    fn clamp(&mut self, s: f32) { let (w, h) = self.size(s); let a = self.area.get().size; self.off = point(self.off.x.clamp(0., (w - f32::from(a.width)).max(0.)), self.off.y.clamp(0., (h - f32::from(a.height)).max(0.))); }
    fn set_zoom(&mut self, z: f32, at: Option<Point<Pixels>>) {
        let s0 = self.scale(); let a = self.area.get(); let p = at.map_or(point(f32::from(a.size.width) / 2., f32::from(a.size.height) / 2.), |p| point(f32::from(p.x - a.origin.x), f32::from(p.y - a.origin.y))); self.fit = Fit::Free; self.zoom = z.clamp(0.1, 6.); let k = self.scale() / s0;
        self.off = point((self.off.x + p.x) * k - p.x, (self.off.y + p.y) * k - p.y); self.clamp(self.scale());
    }
    fn go(&mut self, n: usize) { let s = self.scale(); let c = self.doc.as_ref().map_or(1, |d| d.sizes.len()); self.off.y = self.y_of(n.min(c - 1), s) - GAP; self.clamp(s); }
    /// Letra bajo el ratón (o la más cercana de esa página)
    fn at(&self, p: Point<Pixels>, near: bool) -> Option<(usize, usize)> {
        let (s, a) = (self.scale(), self.area.get()); let d = self.doc.as_ref()?; let y = f32::from(p.y - a.origin.y) + self.off.y; let mut t = GAP; let mut n = 0; for (i, z) in d.sizes.iter().enumerate() { n = i; if y < t + z.1 * s + GAP { break; } if i + 1 < d.sizes.len() { t += z.1 * s + GAP; } }
        let x0 = self.x_of(n, s); let (x, y) = ((f32::from(p.x - a.origin.x) - x0) / s, (y - t) / s); let v = self.texts.get(&n)?; let dist = |c: &Ch| { let dx = (c.x - x).max(x - c.x - c.w).max(0.); let dy = (c.y - y).max(y - c.y - c.h).max(0.); dx + dy * 4. };
        let (i, c) = v.iter().enumerate().filter(|(_, c)| c.w > 0.).min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))?; (near || dist(c) < 2.).then_some((n, i))
    }
    fn x_of(&self, n: usize, s: f32) -> f32 { let w = f32::from(self.area.get().size.width); let m = self.size(s).0.max(w); (m - self.doc.as_ref().map_or(0., |d| d.sizes[n].0) * s) / 2. - self.off.x }
    fn range(&self) -> Option<((usize, usize), (usize, usize))> { self.sel.map(|(a, b)| (a.min(b), a.max(b))) }
    fn copy(&self, cx: &mut Cx) { let Some((a, b)) = self.range() else { return }; let mut s = String::new(); for n in a.0..=b.0 { if let Some(t) = self.texts.get(&n) { let (i, j) = (if n == a.0 { a.1 } else { 0 }, if n == b.0 { b.1 + 1 } else { t.len() }); t[i.min(t.len())..j.min(t.len())].iter().for_each(|c| s.push_str(&c.c)); if n < b.0 { s.push('\n'); } } } if !s.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(s)); } }
    fn search(&mut self, jump: bool) {
        let keep = self.hits.get(self.hit).copied(); self.hits.clear(); let q: Vec<char> = low(self.find.text.trim()).chars().collect(); let n = self.doc.as_ref().map_or(0, |d| d.sizes.len()); if q.is_empty() { return; }
        for p in 0..n { let Some(t) = self.texts.get(&p) else { if let (Some(d), false) = (&self.doc, self.asked.contains_key(&(p + (1 << 40)))) { let _ = d.ask.send(Ask::Text(p)); self.asked.insert(p + (1 << 40), 0.); } continue };
            // cada carácter con la letra del PDF de la que sale: una letra puede ser «fi»
            let v: Vec<(char, usize)> = t.iter().enumerate().flat_map(|(i, c)| low(&c.c).chars().map(move |c| (c, i)).collect::<Vec<_>>()).collect(); let mut i = 0;
            while i + q.len() <= v.len() && self.hits.len() < 5000 { if q.iter().zip(&v[i..]).all(|(a, b)| *a == b.0) { self.hits.push((p, v[i].1, v[i + q.len() - 1].1)); i += q.len(); } else { i += 1; } } }
        self.hit = keep.and_then(|k| self.hits.iter().position(|h| *h == k)).unwrap_or(0); if jump || keep.is_none() { let from = self.top(self.scale()).0; self.hit = self.hits.iter().position(|h| h.0 >= from).unwrap_or(0); self.show_hit(); }
    }
    fn show_hit(&mut self) { let Some((p, i, _)) = self.hits.get(self.hit).copied() else { return }; let s = self.scale(); let Some(c) = self.texts.get(&p).and_then(|t| t.get(i)) else { return }; let (y, x, h) = (self.y_of(p, s) + c.y * s, self.x_of(p, s) + self.off.x + c.x * s, f32::from(self.area.get().size.height)); if y < self.off.y + 20. || y > self.off.y + h - 60. { self.off.y = y - h / 3.; } if x < self.off.x || x > self.off.x + f32::from(self.area.get().size.width) - 40. { self.off.x = x - 80.; } self.clamp(s); }
    fn next(&mut self, back: bool) { let n = self.hits.len(); if n > 0 { self.hit = if back { (self.hit + n - 1) % n } else { (self.hit + 1) % n }; self.show_hit(); } }
    fn print(&mut self) { if let Some(p) = &self.path { if let Err(e) = std::process::Command::new("buzz-printers").arg("--print").arg(p).spawn() { self.err = Some(format!("No se puede imprimir: {e}").into()); } } }
    fn close_find(&mut self, w: &mut Window, cx: &mut Cx) { self.finding = false; self.hits.clear(); self.focus.focus(w, cx); }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let k = &e.keystroke; let key = k.key.as_str(); let ctrl = k.modifiers.control; let h = f32::from(self.area.get().size.height);
        if let Some(f) = &mut self.pw { match key { "enter" => { let (p, t) = (self.path.clone().unwrap(), f.text.clone()); self.open(p, &t, w, cx); } _ => { f.key(e); } } return; }
        if self.doc.is_none() { return; }
        if ctrl { match key { "f" => { self.finding = true; self.find.focus.focus(w, cx); self.find.select_all(); self.search(true); } "c" if !self.find.focus.is_focused(w) => self.copy(cx), "p" => self.print(), "+" | "=" => self.set_zoom(self.scale() / DPI * 1.2, None), "-" => self.set_zoom(self.scale() / DPI / 1.2, None), "0" => self.fit = Fit::Width, "home" => self.go(0), "end" => self.go(usize::MAX), "a" if !self.find.focus.is_focused(w) => { let n = self.doc.as_ref().unwrap().sizes.len(); for p in 0..n { if !self.texts.contains_key(&p) { let _ = self.doc.as_ref().unwrap().ask.send(Ask::Text(p)); } } self.sel = Some(((0, 0), (n - 1, usize::MAX - 1))); } _ => {} } return; }
        if self.find.focus.is_focused(w) { match key { "enter" => self.next(k.modifiers.shift), "escape" => self.close_find(w, cx), _ => if self.find.key(e) { self.hits.clear(); self.search(true); } } return; }
        if self.page.focus.is_focused(w) { match key { "enter" => { if let Ok(n) = self.page.text.trim().parse::<usize>() { self.go(n.max(1) - 1); } self.focus.focus(w, cx); } "escape" => self.focus.focus(w, cx), _ => { self.page.key(e); } } return; }
        match key { "down" => self.off.y += 60., "up" => self.off.y -= 60., "left" => self.off.x -= 60., "right" => self.off.x += 60., "pagedown" => self.off.y += h * 0.9, "space" => self.off.y += if k.modifiers.shift { -h * 0.9 } else { h * 0.9 }, "pageup" => self.off.y -= h * 0.9, "home" => self.off.y = 0., "end" => self.off.y = f32::MAX, "f3" => self.next(k.modifiers.shift), "escape" => { self.sel = None; if self.finding { self.close_find(w, cx); } } "f11" => w.toggle_fullscreen(), _ => {} } let s = self.scale(); self.clamp(s);
    }
    fn pages(&mut self, w: &mut Window, cx: &mut Cx) -> Vec<gpui::AnyElement> {
        for i in self.old.drain(..) { let _ = w.drop_image(i); }
        let s = self.scale(); self.clamp(s); let a = self.area.get().size; let h = f32::from(a.height); if h < 1. { cx.notify(); return vec![]; } let want = s * w.scale_factor(); let Some(d) = &self.doc else { return vec![] }; let mut y = GAP - self.off.y; let mut near = vec![]; let mut o = vec![]; let sel = self.range();
        for (n, p) in d.sizes.iter().enumerate() {
            let (pw, ph) = (p.0 * s, p.1 * s); let vis = y < h && y + ph > 0.;
            if y < h * 2. && y + ph > -h {
                near.push(n); if self.imgs.get(&n).is_none_or(|i| i.0 != want) && self.asked.get(&n) != Some(&want) { let _ = d.ask.send(Ask::Page(n, want)); if !self.texts.contains_key(&n) { let _ = d.ask.send(Ask::Text(n)); } self.asked.insert(n, want); }
            }
            if vis {
                let x = self.x_of(n, s); let mut marks: Vec<(f32, f32, f32, f32, u32)> = vec![];
                if let Some(t) = self.texts.get(&n) {
                    // letras seguidas de la misma línea, en una sola banda
                    let mut band = |i: usize, j: usize, c: u32| { let mut cur: Option<(f32, f32, f32, f32)> = None; for g in t.iter().take(j.saturating_add(1)).skip(i) { if g.c == "\n" { if let Some(b) = cur.take() { marks.push((b.0, b.1, b.2, b.3, c)); } continue; } cur = Some(match cur { Some(b) if (b.1 - g.y).abs() < g.h => (b.0.min(g.x), b.1.min(g.y), b.2.max(g.x + g.w), b.3.max(g.y + g.h)), Some(b) => { marks.push((b.0, b.1, b.2, b.3, c)); (g.x, g.y, g.x + g.w, g.y + g.h) } None => (g.x, g.y, g.x + g.w, g.y + g.h) }); } if let Some(b) = cur { marks.push((b.0, b.1, b.2, b.3, c)); } };
                    if let Some((a, b)) = sel { if a.0 <= n && n <= b.0 { band(if n == a.0 { a.1 } else { 0 }, if n == b.0 { b.1 } else { usize::MAX - 1 }, 0x0078d455); } }
                    for (i, m) in self.hits.iter().enumerate().filter(|m| m.1 .0 == n) { band(m.1, m.2, if i == self.hit { 0xff8c0088 } else { 0xffe10066 }); }
                }
                let i = self.imgs.get(&n).map(|i| i.1.clone());
                o.push(div().absolute().left(px(x)).top(px(y)).w(px(pw)).h(px(ph)).bg(rgb(0xffffff)).shadow_md().map(|d| match i { Some(Some(i)) => d.child(img(i).size_full()), Some(None) => d.child(div().p_4().text_sm().text_color(rgb(0x444444)).child("Esta página no se puede mostrar")), None => d })
                    .children(marks.into_iter().map(|(x0, y0, x1, y1, c)| div().absolute().left(px(x0 * s)).top(px(y0 * s)).w(px((x1 - x0).max(1.) * s)).h(px((y1 - y0) * s)).bg(rgba(c)))).into_any_element());
            }
            y += ph + GAP;
        }
        // lo que queda lejos se suelta
        let far: Vec<usize> = self.imgs.keys().copied().filter(|n| !near.contains(n)).collect(); for n in far { if let Some((_, Some(i))) = self.imgs.remove(&n) { let _ = w.drop_image(i); } } self.asked.retain(|n, _| *n >= 1 << 40 || near.contains(n)); o
    }
}

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let base = root().track_focus(&self.focus).on_key_down(cx.listener(|a, e: &KeyDownEvent, w, cx| { a.key(e, w, cx); cx.notify(); })).on_drop(cx.listener(|a, d: &gpui::ExternalPaths, w, cx| if let Some(p) = d.paths().first().cloned() { a.open(p, "", w, cx); }));
        let err = self.err.clone().map(|e| div().px_4().py_2().child(fluent::info_bar(fluent::Severity::Error, e)));
        if let Some(f) = &self.pw { return base.children(err).child(div().flex_1().flex().flex_col().items_center().justify_center().gap_3().child(glyph("lock", 36.).text_color(theme::accent())).child("Este PDF está protegido con contraseña").child(f.render(w)).child(button("ok", "Abrir", Kind::Primary).on_click(cx.listener(|a, _, w, cx| { let (p, t) = (a.path.clone().unwrap(), a.pw.as_ref().unwrap().text.clone()); a.open(p, &t, w, cx); })))); }
        if self.doc.is_none() { let none = self.list.is_empty();
            return base.children(err).child(div().id("l").flex_1().overflow_y_scroll().p_6().flex().flex_col().gap_1().child(div().text_xl().pb_2().child("Tus PDF")).when(none, |d| d.child(div().text_sm().text_color(fluent::text2()).child("No hay ninguno en Descargas, Documentos ni Escritorio. También puedes arrastrar uno aquí."))).children(self.list.iter().enumerate().map(|(i, p)| { let q = p.clone(); fluent::nav_item(("p", i), glyph("document", 16.), p.file_name().unwrap_or_default().to_string_lossy().into_owned(), false).on_click(cx.listener(move |a, _, w, cx| a.open(q.clone(), "", w, cx))) }))); }
        let pages = self.pages(w, cx); let s = self.scale(); let (cur, n) = (self.top(s).0, self.doc.as_ref().map_or(0, |d| d.sizes.len())); if !self.page.focus.is_focused(w) { self.page.text = (cur + 1).to_string(); } let area = self.area.clone(); let th = self.size(s).1; let h = f32::from(self.area.get().size.height); let me = cx.entity_id();
        base.child(div().flex().items_center().gap_1().px_3().h(px(48.)).flex_none().border_b_1().border_color(fluent::stroke()).child(self.page.render(w)).child(div().text_sm().text_color(fluent::text2()).child(format!("de {n}"))).child(fluent::vsep())
                .child(command("out", "zoom-out", None).on_click(cx.listener(|a, _, _, cx| { a.set_zoom(a.scale() / DPI / 1.2, None); cx.notify(); }))).child(div().w(px(46.)).text_sm().text_center().child(format!("{:.0} %", s / DPI * 100.))).child(command("in", "zoom-in", None).on_click(cx.listener(|a, _, _, cx| { a.set_zoom(a.scale() / DPI * 1.2, None); cx.notify(); })))
                .child(command("fit", "fit", Some(if self.fit == Fit::Width { "Página entera" } else { "Ajustar al ancho" })).on_click(cx.listener(|a, _, _, cx| { let n = a.top(a.scale()).0; a.fit = if a.fit == Fit::Width { Fit::Page } else { Fit::Width }; a.go(n); cx.notify(); })))
                .child(div().flex_1()).when(self.finding, |d| d.child(self.find.render(w)).child(div().w(px(70.)).text_xs().text_color(fluent::text2()).child(if self.find.text.trim().is_empty() { String::new() } else if self.hits.is_empty() { "Nada".into() } else { format!("{} de {}", self.hit + 1, self.hits.len()) })).child(command("pv", "up", None).on_click(cx.listener(|a, _, _, cx| { a.next(true); cx.notify(); }))).child(command("nx", "chevron-down", None).on_click(cx.listener(|a, _, _, cx| { a.next(false); cx.notify(); }))))
                .child(command("find", if self.finding { "close" } else { "search" }, None).on_click(cx.listener(|a, _, w, cx| { if a.finding { a.close_find(w, cx); } else { a.finding = true; a.find.focus.focus(w, cx); a.search(true); } cx.notify(); }))).child(command("print", "printer", None).on_click(cx.listener(|a, _, _, cx| { a.print(); cx.notify(); })))).children(err)
            .child(div().id("doc").relative().flex_1().min_h_0().overflow_hidden().bg(rgb(0x181818)).cursor_text().child(canvas(move |b, _, cx| { if area.replace(b) != b { cx.notify(me); } }, |_, _, _, _| {}).absolute().size_full()).children(pages)
                .on_scroll_wheel(cx.listener(|a, e: &gpui::ScrollWheelEvent, _, cx| { let d = match e.delta { ScrollDelta::Pixels(p) => point(f32::from(p.x), f32::from(p.y)), ScrollDelta::Lines(l) => point(l.x * 40., l.y * 40.) }; if e.modifiers.control { a.set_zoom(a.scale() / DPI * if d.y > 0. { 1.1 } else { 1. / 1.1 }, Some(e.position)); } else { a.off = if e.modifiers.shift { point(a.off.x - d.y, a.off.y) } else { point(a.off.x - d.x, a.off.y - d.y) }; a.clamp(a.scale()); } cx.notify(); }))
                .on_mouse_down(MouseButton::Left, cx.listener(|a, e: &gpui::MouseDownEvent, w, cx| { a.focus.focus(w, cx); a.drag = true; a.sel = a.at(e.position, false).map(|p| (p, p)); if let (2.., Some((p, _))) = (e.click_count, a.sel) { let t = &a.texts[&p.0]; let sp = |c: &Ch| c.c.trim().is_empty(); let (mut i, mut j) = (p.1, p.1); while i > 0 && !sp(&t[i - 1]) { i -= 1; } while j + 1 < t.len() && !sp(&t[j + 1]) { j += 1; } a.sel = Some(((p.0, i), (p.0, j))); a.drag = false; } cx.notify(); }))
                .on_mouse_move(cx.listener(|a, e: &gpui::MouseMoveEvent, _, cx| { if e.pressed_button != Some(MouseButton::Left) { a.drag = false; a.bar = false; return; } if a.bar { let b = a.area.get(); let s = a.scale(); a.off.y = f32::from(e.position.y - b.origin.y) / f32::from(b.size.height) * a.size(s).1 - f32::from(b.size.height) / 2.; a.clamp(s); cx.notify(); } else if a.drag { if let Some(p) = a.at(e.position, true) { a.sel = Some((a.sel.map_or(p, |s| s.0), p)); cx.notify(); } } }))
                .on_mouse_up(MouseButton::Left, cx.listener(|a, _, _, cx| { if a.drag && a.sel.is_some_and(|s| s.0 == s.1) { a.sel = None; } a.drag = false; a.bar = false; cx.notify(); }))
                .when(th > h + 1., |d| d.child(div().id("bar").absolute().right(px(0.)).top(px(0.)).h_full().w(px(14.)).cursor_default().on_mouse_down(MouseButton::Left, cx.listener(|a, _, _, cx| { a.bar = true; cx.stop_propagation(); })).child(div().absolute().right(px(3.)).w(px(6.)).rounded_full().bg(rgba(0xffffff66)).top(px(self.off.y / th * h)).h(px((h * h / th).max(28.)))))))
    }
}
fn main() { run_app("PDF", 900., 720., App::new); }

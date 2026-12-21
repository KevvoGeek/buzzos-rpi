//! Cuadro de texto de varias líneas con letra proporcional, para notas y descripciones. Ocupa el hueco que le den
use crate::{edit::{pos, Buf, Pos}, fluent::{self, entry}, theme};
use gpui::{canvas, div, fill, point, prelude::*, px, rgb, rgba, size, App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, SharedString, TextRun, Window, WrappedLine};
use std::{cell::RefCell, rc::Rc, time::Duration};

pub struct Changed;
#[derive(Default)]
struct Geo { b: Bounds<Pixels>, lines: Vec<(f32, WrappedLine)>, total: f32 }
pub struct TextArea { b: Buf, pub focus: FocusHandle, placeholder: SharedString, size: f32, scroll: f32, follow: bool, drag: bool, blink: bool, menu: Option<Point<Pixels>>, goal: Option<f32>, geo: Rc<RefCell<Geo>> }
impl EventEmitter<Changed> for TextArea {}

impl TextArea {
    pub fn new(text: &str, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_millis(530)).await; if this.update(cx, |t: &mut Self, cx| { t.blink = !t.blink; cx.notify(); }).is_err() { break; } }).detach();
        TextArea { b: Self::buf(text), focus: cx.focus_handle(), placeholder: placeholder.into(), size: 14., scroll: 0., follow: false, drag: false, blink: true, menu: None, goal: None, geo: Default::default() }
    }
    fn buf(t: &str) -> Buf { Buf::decode(t.replace("\r\n", "\n").as_bytes()).unwrap_or_default() }
    pub fn text(&self) -> String { self.b.all() }
    pub fn set(&mut self, t: &str, cx: &mut Context<Self>) { if self.text() != t { self.b = Self::buf(t); self.scroll = 0.; cx.notify(); } }
    fn lh(&self) -> f32 { (self.size * 1.5).round() }
    fn at(&self, p: Point<Pixels>) -> Pos {
        let g = self.geo.borrow(); let y = f32::from(p.y - g.b.origin.y) + self.scroll; let Some(l) = g.lines.iter().rposition(|x| x.0 <= y.max(0.)).filter(|l| *l < self.b.lines.len()) else { return pos(0, 0) };
        let (top, w) = &g.lines[l]; let s = &self.b.lines[l]; let mut c = match w.closest_index_for_position(point(p.x - g.b.origin.x, px((y - top).max(0.))), px(self.lh())) { Ok(i) | Err(i) => i }.min(s.len()); while !s.is_char_boundary(c) { c -= 1; } pos(l, c)
    }
    /// Dónde cae el cursor dentro del texto
    fn caret(&self, p: Pos) -> (f32, f32) { let g = self.geo.borrow(); g.lines.get(p.l).map_or((0., 0.), |(y, w)| { let q = w.position_for_index(p.c.min(w.len()), px(self.lh())).unwrap_or_default(); (f32::from(q.x), y + f32::from(q.y)) }) }
    fn step(&mut self, rows: f32, keep: bool) {
        let (x, y) = self.caret(self.b.cur); let x = *self.goal.get_or_insert(x); let (o, total) = { let g = self.geo.borrow(); (g.b.origin, g.total) }; let ny = y + rows * self.lh() + self.lh() / 2.;
        let p = if ny < 0. { pos(0, 0) } else if ny > total { self.b.end() } else { self.at(point(o.x + px(x), o.y + px(ny - self.scroll))) }; let g = self.goal; self.b.go(p, keep); self.goal = g;
    }
    fn act(&mut self, k: &str, cx: &mut Context<Self>) {
        let mut ch = false;
        match k {
            "copy" | "cut" => if let Some(t) = self.b.selected() { cx.write_to_clipboard(ClipboardItem::new_string(t)); if k == "cut" { self.b.erase(true, false); ch = true; } },
            "paste" => if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.b.insert(&t, false); ch = true; },
            "undo" => ch = self.b.undo(), "redo" => ch = self.b.redo(), "all" => { let e = self.b.end(); self.b.go(pos(0, 0), false); self.b.go(e, true); } _ => {}
        }
        self.after(ch, cx);
    }
    fn after(&mut self, changed: bool, cx: &mut Context<Self>) { self.follow = true; self.blink = true; if changed { self.goal = None; cx.emit(Changed); } cx.notify(); }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke; let m = &k.modifiers; let (ctrl, shift) = (m.control, m.shift); let b = &mut self.b; let mut ch = false; let goal = self.goal.take();
        match k.key.as_str() {
            "z" if ctrl && shift => return self.eat("redo", cx), "z" if ctrl => return self.eat("undo", cx), "y" if ctrl => return self.eat("redo", cx), "x" if ctrl => return self.eat("cut", cx), "c" if ctrl => return self.eat("copy", cx), "v" if ctrl => return self.eat("paste", cx), "a" if ctrl => return self.eat("all", cx),
            "left" | "right" => { let f = k.key == "right"; let p = match b.sel() { Some((s, e)) if !shift && !ctrl => if f { e } else { s }, _ if ctrl => b.word(b.cur, f), _ if f => b.next(b.cur), _ => b.prev(b.cur) }; b.go(p, shift); }
            "up" | "down" | "pageup" | "pagedown" => { self.goal = goal; let page = (f32::from(self.geo.borrow().b.size.height) / self.lh() - 1.).max(1.); self.step(match k.key.as_str() { "up" => -1., "down" => 1., "pageup" => -page, _ => page }, shift); }
            "home" => { let l = if ctrl { 0 } else { b.cur.l }; b.go(pos(l, 0), shift); } "end" => { let p = if ctrl { b.end() } else { pos(b.cur.l, b.lines[b.cur.l].len()) }; b.go(p, shift); }
            "enter" if !ctrl => { b.newline(); ch = true; } "backspace" => { b.erase(false, ctrl); ch = true; } "delete" => { b.erase(true, ctrl); ch = true; }
            _ => match &k.key_char { Some(c) if (!ctrl || m.alt) && !m.platform && !c.is_empty() && !c.chars().any(char::is_control) => { b.insert(c, true); ch = true; } _ => return },
        }
        cx.stop_propagation(); self.after(ch, cx);
    }
    fn eat(&mut self, k: &str, cx: &mut Context<Self>) { cx.stop_propagation(); self.act(k, cx); }
}

impl Render for TextArea {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (lh, fs) = (self.lh(), self.size); let on = self.focus.is_focused(w); let (cur, sel) = (self.b.cur, self.b.sel()); let empty = self.b.lines.len() == 1 && self.b.lines[0].is_empty();
        let (text, hint, geo, geo2, me, caret) = (SharedString::from(self.text()), self.placeholder.clone(), self.geo.clone(), self.geo.clone(), cx.weak_entity(), on && self.blink);
        let (follow, scroll) = (std::mem::take(&mut self.follow), self.scroll);
        let font = w.text_style().font();
        div().id("area").relative().size_full().track_focus(&self.focus).key_context("area").cursor_text().overflow_hidden().on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|t, e: &gpui::MouseDownEvent, w, cx| { t.focus.focus(w, cx); let p = t.at(e.position); t.goal = None; match e.click_count { 1 => { t.b.go(p, e.modifiers.shift); t.drag = true; } 2 => { let (a, z) = t.b.word_at(p); t.b.go(a, false); t.b.go(z, true); } _ => { let n = t.b.lines[p.l].len(); t.b.go(pos(p.l, 0), false); t.b.go(pos(p.l, n), true); } } t.blink = true; cx.notify(); }))
            .on_mouse_down(MouseButton::Right, cx.listener(|t, e: &gpui::MouseDownEvent, w, cx| { cx.stop_propagation(); t.focus.focus(w, cx); let p = t.at(e.position); if !t.b.sel().is_some_and(|(a, z)| a <= p && p <= z) { t.b.go(p, false); } t.menu = Some(e.position); cx.notify(); }))
            .on_mouse_move(cx.listener(|t, e: &gpui::MouseMoveEvent, _, cx| if t.drag { if e.pressed_button == Some(MouseButton::Left) { let p = t.at(e.position); t.b.go(p, true); t.follow = true; cx.notify(); } else { t.drag = false; } }))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.drag = false))
            .on_scroll(cx.listener(move |t, e: &gpui::ScrollEvent, _, cx| { let g = t.geo.borrow(); let max = (g.total - f32::from(g.b.size.height)).max(0.); drop(g); t.scroll = (t.scroll - f32::from(e.delta.pixel_delta(px(lh)).y)).clamp(0., max); cx.notify(); }))
            .child(canvas(move |b, w, cx| {
                let run = |t: &SharedString, c: u32| TextRun { len: t.len(), font: font.clone(), color: rgb(c).into(), background_color: None, underline: None, strikethrough: None }; let wide = (b.size.width - px(8.)).max(px(20.)); let mut ls = vec![]; let mut y = 0.;
                for l in w.text_system().shape_text(text.clone(), px(fs), &[run(&text, 0xffffff)], Some(wide), None).unwrap_or_default() { let h = f32::from(l.size(px(lh)).height); ls.push((y, l)); y += h; }
                let h = f32::from(b.size.height); let max = (y - h).max(0.); let mut s = scroll.min(max);
                if follow { if let Some((ly, l)) = ls.get(cur.l) { let cy = ly + l.position_for_index(cur.c, px(lh)).map_or(0., |p| f32::from(p.y)); if cy < s { s = cy; } else if cy + lh > s + h { s = cy + lh - h; } } }
                if (s - scroll).abs() > 0.5 { let me = me.clone(); cx.defer(move |cx| { let _ = me.update(cx, |t, cx| { t.scroll = s; cx.notify(); }); }); }
                let hint = (empty).then(|| w.text_system().shape_text(hint.clone(), px(fs), &[run(&hint, 0x9e9e9e)], Some(wide), None).unwrap_or_default());
                *geo.borrow_mut() = Geo { b, lines: ls, total: y }; (hint, s)
            }, move |b, (hint, s), w, cx: &mut App| {
                let g = geo2.borrow(); let o = point(b.origin.x, b.origin.y - px(s)); let row = px(lh);
                w.with_content_mask(Some(gpui::ContentMask { bounds: b }), |w| {
                    if let Some(h) = hint { let mut y = o.y; for l in h { let _ = l.paint(point(o.x, y), row, gpui::TextAlign::Left, None, w, cx); y += l.size(row).height; } }
                    for (i, (y, l)) in g.lines.iter().enumerate() {
                        let top = o.y + px(*y); let hh = l.size(row).height; if top + hh < b.origin.y || top > b.origin.y + b.size.height { continue; }
                        if let Some((a, z)) = sel.filter(|(a, z)| a.l <= i && i <= z.l) {
                            let (pa, pz) = (l.position_for_index(if a.l < i { 0 } else { a.c }, row).unwrap_or_default(), l.position_for_index(if z.l > i { l.len() } else { z.c }, row).unwrap_or_default()); let mut y = pa.y;
                            while y <= pz.y { let x0 = if y == pa.y { pa.x } else { px(0.) }; let x1 = if y == pz.y { pz.x + if z.l > i { px(5.) } else { px(0.) } } else { b.size.width }; w.paint_quad(fill(Bounds::new(point(o.x + x0, top + y), size((x1 - x0).max(px(0.)), row)), rgba(0x2f7fd0a0))); y += row; }
                        }
                        let _ = l.paint(point(o.x, top), row, gpui::TextAlign::Left, None, w, cx);
                        if caret && i == cur.l { let p = l.position_for_index(cur.c.min(l.len()), row).unwrap_or_default(); w.paint_quad(fill(Bounds::new(point((o.x + p.x).round(), top + p.y + px(2.)), size(px(1.5), row - px(4.))), rgb(0xffffff))); }
                    }
                    let h = f32::from(b.size.height); if g.total > h { let t = (h / g.total * h).max(24.); w.paint_quad(fill(Bounds::new(point(b.origin.x + b.size.width - px(5.), b.origin.y + px(s / (g.total - h) * (h - t))), size(px(3.), px(t))), rgba(0xffffff48)).corner_radii(px(2.))); }
                });
            }).size_full())
            .when_some(self.menu, |d, p| { let some = self.b.sel().is_some(); d.child(fluent::context_menu(p, vec![entry("undo", "undo", "Deshacer").shortcut("Ctrl+Z").enabled(self.b.can_undo()).sep(), entry("cut", "cut", "Cortar").shortcut("Ctrl+X").enabled(some), entry("copy", "copy", "Copiar").shortcut("Ctrl+C").enabled(some), entry("paste", "paste", "Pegar").shortcut("Ctrl+V"), entry("all", "select-all", "Seleccionar todo").shortcut("Ctrl+A")],
                { let me = cx.weak_entity(); move |k, _, cx| { let _ = me.update(cx, |t, cx| { t.menu = None; t.act(k, cx); }); } }, { let me = cx.weak_entity(); move |_, cx| { let _ = me.update(cx, |t, cx| { t.menu = None; cx.notify(); }); } })) })
    }
}
/// El cuadro con marco, como los campos de una línea
pub fn framed(a: &gpui::Entity<TextArea>, h: f32, w: &Window, cx: &App) -> gpui::Div { let on = a.read(cx).focus.is_focused(w); div().h(px(h)).w_full().px_3().py_2().rounded(px(4.)).bg(if on { rgb(0x1c1c1c) } else { rgb(0x2d2d2d) }).border_1().border_color(rgba(0xffffff14)).when(on, |d| d.border_b_2().border_color(theme::accent())).child(a.clone()) }

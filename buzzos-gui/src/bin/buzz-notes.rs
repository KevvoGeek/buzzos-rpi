//! buzz-notes — notas rápidas. Se guardan solas y, con cuenta de Buzzster, son las mismas en todos los equipos
use buzz_apps::{area::{Changed, TextArea}, fluent::{self, entry, glyph}, root, run_app, theme, SearchField};
use buzzster::{agenda::Note, Store};
use chrono::{Local, TimeZone};
use gpui::{div, prelude::*, px, rgb, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Pixels, Point, SharedString, Window};
use std::time::Duration;

const COLORS: [(u32, &str); 7] = [(0xf2c811, "Amarillo"), (0x6fcf6f, "Verde"), (0xe58ac5, "Rosa"), (0xa98be0, "Morado"), (0x5cb8e6, "Azul"), (0x9e9e9e, "Gris"), (0xe8825a, "Naranja")];
struct App { store: Store, all: Vec<(String, Note)>, cur: Option<(String, Entity<TextArea>)>, stamp: Option<std::time::SystemTime>, dirty: bool, find: SearchField, menu: Option<(Point<Pixels>, String)>, undo: Option<(String, Note)>, err: Option<SharedString>, focus: FocusHandle }

impl App {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut find = SearchField::new("Buscar notas", cx); find.width = 232.; let mut a = App { store: Store::open("notas"), all: vec![], cur: None, stamp: None, dirty: false, find, menu: None, undo: None, err: None, focus: cx.focus_handle() };
        a.load(cx); if let Some(id) = a.all.first().map(|n| n.0.clone()) { a.open(id, w, cx); } else { a.add(w, cx); }
        w.on_window_should_close(cx, { let me = cx.weak_entity(); move |_, cx| { let _ = me.update(cx, |a, _| a.save()); true } });
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_millis(700)).await; if this.update(cx, |a, cx| { a.save(); if a.store.stamp() != a.stamp { a.load(cx); cx.notify(); } }).is_err() { break; } }).detach(); a
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.stamp = self.store.stamp(); let mine = self.cur.as_ref().and_then(|c| self.all.iter().find(|n| n.0 == c.0)).filter(|n| self.dirty || n.1.texto.is_empty()).cloned();
        match self.store.list::<Note>() { Ok(mut v) => { if let Some(m) = mine { match v.iter_mut().find(|n| n.0 == m.0) { Some(n) if self.dirty => *n = m, None => v.push(m), _ => {} } } self.all = v; } Err(e) => { self.err = Some(format!("No se han podido leer las notas: {e}").into()); return; } }
        self.sort(); if let Some((id, t)) = self.cur.clone() { match self.all.iter().find(|n| n.0 == id) { Some(n) if !self.dirty => { let x = n.1.texto.clone(); t.update(cx, |t, cx| t.set(&x, cx)); } None if !self.dirty && !t.read(cx).text().is_empty() => self.cur = None, _ => {} } }
    }
    fn sort(&mut self) { self.all.sort_by_key(|n| (!n.1.fijada, -n.1.editada)); }
    fn open(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.save(); let Some(n) = self.all.iter().find(|n| n.0 == id) else { return }; let t = n.1.texto.clone(); let e = cx.new(|cx| TextArea::new(&t, "Escribe una nota…", cx));
        cx.subscribe(&e, |a, e, _: &Changed, cx| { let t = e.read(cx).text(); if let Some((id, _)) = &a.cur { if let Some(n) = a.all.iter_mut().find(|n| n.0 == *id) { n.1.texto = t; n.1.editada = Local::now().timestamp(); a.dirty = true; } } cx.notify(); }).detach();
        e.read(cx).focus.clone().focus(w, cx); self.cur = Some((id, e)); cx.notify();
    }
    /// Una nota vacía no se guarda hasta que tenga algo
    fn add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.save(); self.find.text.clear(); if let Some(id) = self.all.iter().find(|n| n.1.texto.trim().is_empty()).map(|n| n.0.clone()) { return self.open(id, w, cx); }
        let c = self.cur.as_ref().and_then(|c| self.all.iter().find(|n| n.0 == c.0)).map_or(0, |n| n.1.color); let id = buzzster::crypto::new_id(); self.all.insert(0, (id.clone(), Note { color: c, editada: Local::now().timestamp(), ..Default::default() })); self.open(id, w, cx);
    }
    fn put(&mut self, id: &str) { if let Some(n) = self.all.iter().find(|n| n.0 == id) { if let Err(e) = self.store.put(id, &n.1) { self.err = Some(format!("No se ha podido guardar: {e}").into()); } else { self.err = None; } } }
    fn save(&mut self) { if !std::mem::take(&mut self.dirty) { return; } let before = self.store.stamp(); if let Some((id, _)) = self.cur.clone() { self.put(&id); if self.err.is_some() { self.dirty = true; } } if before == self.stamp { self.stamp = self.store.stamp(); } }
    fn act(&mut self, k: &str, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None; self.save();
        match k {
            "del" => if let Some(i) = self.all.iter().position(|n| n.0 == id) { let n = self.all.remove(i); if let Err(e) = self.store.remove(&id) { self.err = Some(e.to_string().into()); } self.stamp = self.store.stamp(); if !n.1.texto.trim().is_empty() { self.undo = Some(n); } if self.cur.as_ref().is_some_and(|c| c.0 == id) { self.cur = None; if let Some(id) = self.all.get(i.min(self.all.len().max(1) - 1)).map(|n| n.0.clone()) { self.open(id, w, cx); } } },
            "back" => if let Some(n) = self.undo.take() { let id = n.0.clone(); self.all.push(n); self.put(&id); self.sort(); self.open(id, w, cx); },
            "pin" => { if let Some(n) = self.all.iter_mut().find(|n| n.0 == id) { n.1.fijada = !n.1.fijada; } self.put(&id); self.sort(); }
            c => if let (Some(n), Ok(c)) = (self.all.iter_mut().find(|n| n.0 == id), c.parse()) { n.1.color = c; self.put(&id); },
        }
        cx.notify();
    }
}
fn when(t: i64) -> String { let (d, n) = (Local.timestamp_opt(t, 0).single().unwrap_or_default(), Local::now()); if d.date_naive() == n.date_naive() { d.format("%H:%M").to_string() } else { d.format("%d/%m/%Y").to_string() } }

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.find.text.to_lowercase(); let cur = self.cur.as_ref().map(|c| c.0.clone()); let note = cur.as_ref().and_then(|c| self.all.iter().find(|n| n.0 == *c)).cloned();
        let list: Vec<_> = self.all.iter().filter(|n| q.is_empty() || n.1.texto.to_lowercase().contains(&q)).enumerate().map(|(i, (id, n))| {
            let mut l = n.texto.lines().filter(|l| !l.trim().is_empty()); let (a, b) = (l.next().unwrap_or("Nota nueva").chars().take(80).collect::<String>(), l.next().unwrap_or("").chars().take(80).collect::<String>()); let (x, y) = (id.clone(), id.clone());
            div().id(("n", i)).flex().rounded(px(6.)).overflow_hidden().cursor_pointer().bg(if cur.as_ref() == Some(id) { fluent::subtle_strong() } else { fluent::card_bg() }).hover(|s| s.bg(fluent::subtle_strong())).child(div().w(px(4.)).flex_none().bg(rgb(COLORS[n.color as usize % 7].0)))
                .child(div().flex_1().min_w_0().px_3().py_2().flex().flex_col().gap(px(2.)).child(div().flex().items_center().gap_2().child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(a)).when(n.fijada, |d| d.child(glyph("pin", 12.))))
                    .child(div().flex().gap_2().text_xs().text_color(fluent::text2()).child(div().flex_1().min_w_0().truncate().child(b)).child(when(n.editada))))
                .on_click(cx.listener(move |a, _, w, cx| a.open(x.clone(), w, cx))).on_mouse_down(MouseButton::Right, cx.listener(move |a, e: &gpui::MouseDownEvent, _, cx| { a.menu = Some((e.position, y.clone())); cx.notify(); }))
        }).collect();
        let none = list.is_empty();
        root().track_focus(&self.focus).on_key_down(cx.listener(|a, e: &KeyDownEvent, w, cx| { let k = &e.keystroke; if k.modifiers.control && k.key == "n" { a.add(w, cx); } else if k.modifiers.control && k.key == "f" { a.find.focus.focus(w, cx); a.find.select_all(); } else if a.find.focus.is_focused(w) { a.find.key(e); } cx.notify(); })).relative().flex_row()
            .child(div().w(px(256.)).flex_none().h_full().flex().flex_col().gap_2().p_3().border_r_1().border_color(fluent::stroke())
                .child(div().flex().items_center().justify_between().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Notas")).child(fluent::command("add", "plus", Some("Nueva")).on_click(cx.listener(|a, _, w, cx| a.add(w, cx))))).child(self.find.render(w))
                .child(div().id("list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1().children(list).when(none, |d| d.child(div().p_3().text_sm().text_color(fluent::text2()).child(if q.is_empty() { "No hay notas" } else { "Ninguna nota contiene eso" }))))
                .when(self.undo.is_some(), |d| d.child(div().flex().items_center().justify_between().text_sm().child("Nota eliminada").child(fluent::command("back", "undo", Some("Deshacer")).on_click(cx.listener(|a, _, w, cx| a.act("back", String::new(), w, cx)))))))
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().when_some(note, |d, (id, n)| { let (i1, i2) = (id.clone(), id.clone());
                d.child(div().h(px(4.)).flex_none().bg(rgb(COLORS[n.color as usize % 7].0))).child(div().flex().items_center().gap_2().px_3().h(px(44.)).flex_none()
                    .children(COLORS.iter().enumerate().map(|(i, (c, _))| { let id = id.clone(); div().id(("c", i)).size(px(18.)).rounded_full().bg(rgb(*c)).cursor_pointer().when(i == n.color as usize % 7, |d| d.border_2().border_color(theme::text())).on_click(cx.listener(move |a, _, w, cx| a.act(&i.to_string(), id.clone(), w, cx))) }))
                    .child(div().flex_1()).child(fluent::command("pin", "pin", Some(if n.fijada { "Desfijar" } else { "Fijar" })).on_click(cx.listener(move |a, _, w, cx| a.act("pin", i1.clone(), w, cx)))).child(fluent::command("del", "delete", None).on_click(cx.listener(move |a, _, w, cx| a.act("del", i2.clone(), w, cx)))))
                    .child(div().flex_1().min_h_0().px_4().pb_3().child(self.cur.as_ref().unwrap().1.clone())) })
                .when_some(self.err.clone(), |d, e| d.child(div().p_2().child(fluent::info_bar(fluent::Severity::Error, e)))))
            .when_some(self.menu.clone(), |d, (p, id)| { let pin = self.all.iter().any(|n| n.0 == id && n.1.fijada); let (m1, m2) = (cx.weak_entity(), cx.weak_entity()); d.child(fluent::context_menu(p, vec![entry("pin", "pin", if pin { "Desfijar" } else { "Fijar arriba" }).sep(), entry("del", "delete", "Eliminar").danger()], move |k, w, cx| { let id = id.clone(); let _ = m1.update(cx, |a, cx| a.act(k, id, w, cx)); }, move |_, cx| { let _ = m2.update(cx, |a, cx| { a.menu = None; cx.notify(); }); })) })
    }
}
fn main() { run_app("Notas", 820., 560., App::new); }

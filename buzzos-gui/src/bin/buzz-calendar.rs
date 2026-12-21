//! buzz-calendar — calendario por meses con avisos. Con cuenta de Buzzster es el mismo en todos los equipos
use buzz_apps::{area::{self, TextArea}, button, fluent, root, run_app, theme, Kind, SearchField};
use buzzster::{agenda::{self, Event, EVERY}, Store};
use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveTime};
use gpui::{div, prelude::*, px, rgb, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, SharedString, Window};
use std::time::Duration;

const MONTHS: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
const WEEK: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
const COLORS: [u32; 6] = [0x4cc2ff, 0x6fcf6f, 0xf2c811, 0xe8825a, 0xe58ac5, 0xa98be0];
const WARN: [(Option<u32>, &str); 6] = [(None, "Sin aviso"), (Some(0), "Al empezar"), (Some(10), "10 minutos antes"), (Some(30), "30 minutos antes"), (Some(60), "1 hora antes"), (Some(1440), "1 día antes")];
struct Form { id: Option<String>, e: Event, on: NaiveDate, title: SearchField, day: SearchField, from: SearchField, to: SearchField, place: SearchField, notes: Entity<TextArea>, drop: Option<u8>, err: Option<SharedString>, ask: bool }
struct App { store: Store, all: Vec<(String, Event)>, stamp: Option<std::time::SystemTime>, day: NaiveDate, form: Option<Form>, err: Option<SharedString>, focus: FocusHandle }

/// «9», «930», «9:30», «9.30»
fn time(t: &str) -> Option<NaiveTime> { let t = t.trim(); let (h, m) = match t.split_once([':', '.', 'h']) { Some((h, m)) => (h, if m.is_empty() { "0" } else { m }), None if t.len() > 2 && t.is_ascii() => t.split_at(t.len() - 2), None => (t, "0") }; NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0) }
/// «24/12», «24/12/26», «24-12-2026»
fn date(t: &str, year: i32) -> Option<NaiveDate> { let v: Vec<u32> = t.trim().split(['/', '-', '.']).map(|x| x.trim().parse().ok()).collect::<Option<_>>()?; match v[..] { [d, m] => NaiveDate::from_ymd_opt(year, m, d), [d, m, y] => NaiveDate::from_ymd_opt(if y < 100 { 2000 + y as i32 } else { y as i32 }, m, d), _ => None }.filter(|d| (1900..2200).contains(&d.year())) }

impl App {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle(); focus.focus(w, cx); let mut a = App { store: Store::open("calendario"), all: vec![], stamp: None, day: Local::now().date_naive(), form: None, err: None, focus }; a.load();
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_secs(1)).await; if this.update(cx, |a, cx| if a.store.stamp() != a.stamp { a.load(); cx.notify(); }).is_err() { break; } }).detach(); a
    }
    fn load(&mut self) { self.stamp = self.store.stamp(); match self.store.list() { Ok(v) => { self.all = v; self.err = None; } Err(e) => self.err = Some(format!("No se ha podido leer el calendario: {e}").into()) } }
    fn on(&self, a: NaiveDate, b: NaiveDate) -> Vec<(NaiveDate, usize)> { let mut v: Vec<_> = self.all.iter().enumerate().flat_map(|(i, (_, e))| e.days(a, b).into_iter().map(move |d| (d, i))).collect(); v.sort_by_key(|(d, i)| (*d, self.all[*i].1.hora)); v }
    fn edit(&mut self, i: Option<usize>, day: NaiveDate, w: &mut Window, cx: &mut Context<Self>) {
        let (id, e) = match i { Some(i) => { let (a, b) = self.all[i].clone(); (Some(a), b) } None => (None, Event { fecha: day, aviso: Some(10), hora: None, ..Default::default() }) };
        let f = |p: &'static str, v: String, wd: f32, cx: &mut Context<Self>| { let mut s = SearchField::new(p, cx); s.text = v; s.width = wd; s }; let h = |t: Option<NaiveTime>| t.map_or(String::new(), |t| t.format("%H:%M").to_string());
        let notes = cx.new(|cx| TextArea::new(&e.notas, "Notas", cx)); let fo = Form { title: f("Título", e.titulo.clone(), 412., cx), day: f("día/mes/año", day_of(&e, day).format("%d/%m/%Y").to_string(), 130., cx), from: f("todo el día", h(e.hora), 120., cx), to: f("hasta", h(e.fin), 120., cx), place: f("Lugar", e.lugar.clone(), 412., cx), id, e, on: day, notes, drop: None, err: None, ask: false };
        fo.title.focus.focus(w, cx); self.form = Some(fo); cx.notify();
    }
    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return }; let mut e = f.e.clone(); e.titulo = f.title.text.trim().into(); e.lugar = f.place.text.trim().into(); e.notas = f.notes.read(cx).text();
        let r = (|| { if e.titulo.is_empty() { return Err("Ponle un título"); } let d = date(&f.day.text, f.on.year()).ok_or("Esa fecha no es válida")?; if d != day_of(&f.e, f.on) { e.fecha = d; e.salvo.clear(); }
            e.hora = if f.from.text.trim().is_empty() { None } else { Some(time(&f.from.text).ok_or("La hora de inicio no es válida")?) }; e.fin = if f.to.text.trim().is_empty() { None } else { Some(time(&f.to.text).ok_or("La hora de fin no es válida")?) };
            if e.fin.is_some() && e.hora.is_none() { return Err("Falta la hora de inicio"); } if e.fin.is_some_and(|x| Some(x) < e.hora) { return Err("Termina antes de empezar"); } Ok(d) })();
        match r { Err(m) => f.err = Some(m.into()), Ok(d) => { let r = match &f.id { Some(i) => self.store.put(i, &e), None => self.store.add(&e).map(|_| ()) }; match r { Ok(()) => { self.form = None; self.day = d; self.load(); self.focus.focus(w, cx); } Err(x) => f.err = Some(format!("No se ha podido guardar: {x}").into()) } } } cx.notify();
    }
    /// `one`: solo este día de una serie
    fn remove(&mut self, one: bool, w: &mut Window, cx: &mut Context<Self>) { let Some(f) = self.form.take() else { return }; let Some(id) = f.id else { return }; let r = if one { let mut e = f.e; e.salvo.push(f.on); self.store.put(&id, &e) } else { self.store.remove(&id) }; self.load(); if let Err(e) = r { self.err = Some(e.to_string().into()); } self.focus.focus(w, cx); cx.notify(); }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if let Some(f) = &mut self.form {
            match k.key.as_str() { "escape" if f.drop.is_some() => f.drop = None, "escape" => { self.form = None; self.focus.focus(w, cx); } "enter" => return self.save(w, cx),
                "tab" => { let n = f.notes.read(cx).focus.clone(); let v = [f.title.focus.clone(), f.day.focus.clone(), f.from.focus.clone(), f.to.focus.clone(), f.place.focus.clone(), n]; let i = v.iter().position(|x| x.is_focused(w)).unwrap_or(0); v[(i + if k.modifiers.shift { 5 } else { 1 }) % 6].focus(w, cx); }
                _ => for x in [&mut f.title, &mut f.day, &mut f.from, &mut f.to, &mut f.place] { if x.focus.is_focused(w) { x.key(e); f.err = None; break; } } }
        } else { let d = self.day; let n = match k.key.as_str() { "left" => d.pred_opt(), "right" => d.succ_opt(), "up" => d.checked_sub_days(Days::new(7)), "down" => d.checked_add_days(Days::new(7)), "pageup" => d.checked_sub_months(Months::new(1)), "pagedown" => d.checked_add_months(Months::new(1)), "home" => Some(Local::now().date_naive()), "enter" => return self.edit(None, d, w, cx), "n" if k.modifiers.control => return self.edit(None, d, w, cx), _ => None }; if let Some(n) = n { self.day = n; } }
        cx.notify();
    }
    fn form(&self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.form.as_ref().unwrap(); let l = |t: &'static str, e: gpui::AnyElement| div().flex().flex_col().gap_1().child(div().text_xs().text_color(fluent::text2()).child(t)).child(e);
        let drop = |k: u8, cur: &'static str, all: Vec<&'static str>, cx: &mut Context<Self>| div().relative().child(fluent::dropdown(("dd", k as usize), cur, 200.).on_click(cx.listener(move |a, _, _, cx| { if let Some(f) = &mut a.form { f.drop = if f.drop == Some(k) { None } else { Some(k) }; } cx.notify(); })))
            .when(f.drop == Some(k), |d| d.child(gpui::deferred(div().absolute().bottom(px(36.)).left_0().w(px(200.)).p_1().rounded(px(8.)).bg(rgb(0x2c2c2c)).border_1().border_color(fluent::stroke()).shadow_lg().occlude().children(all.into_iter().enumerate().map(|(i, t)| div().id(("o", i)).px_3().py_1().rounded(px(4.)).text_sm().cursor_pointer().hover(|s| s.bg(fluent::subtle_strong())).child(t).on_click(cx.listener(move |a, _, _, cx| { if let Some(f) = &mut a.form { f.drop = None; if k == 0 { f.e.repite = EVERY[i].0; } else { f.e.aviso = WARN[i].0; } } cx.notify(); }))))))).into_any_element();
        let rep = EVERY.iter().find(|x| x.0 == f.e.repite).map_or("", |x| x.1); let warn = WARN.iter().find(|x| x.0 == f.e.aviso).map_or("Personalizado", |x| x.1); let series = f.e.repite != agenda::Every::Nunca && f.id.is_some();
        div().absolute().top_0().left_0().size_full().bg(gpui::rgba(0x00000080)).occlude().flex().items_center().justify_center().child(div().w(px(460.)).p_6().rounded(px(8.)).bg(theme::bg()).border_1().border_color(fluent::stroke()).shadow_lg().flex().flex_col().gap_3()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(if f.id.is_some() { "Editar evento" } else { "Nuevo evento" })).child(f.title.render(w))
            .child(div().flex().gap_3().child(l("Fecha", f.day.render(w).into_any_element())).child(l("De", f.from.render(w).into_any_element())).child(l("A", f.to.render(w).into_any_element()))).child(f.place.render(w))
            .child(div().flex().gap_3().child(l("Repetir", drop(0, rep, EVERY.iter().map(|x| x.1).collect(), cx))).child(l("Aviso", drop(1, warn, WARN.iter().map(|x| x.1).collect(), cx)))).child(area::framed(&f.notes, 84., w, cx))
            .child(div().flex().gap_2().children(COLORS.iter().enumerate().map(|(i, c)| div().id(("c", i)).size(px(20.)).rounded_full().bg(rgb(*c)).cursor_pointer().when(f.e.color as usize % 6 == i, |d| d.border_2().border_color(theme::text())).on_click(cx.listener(move |a, _, _, cx| { if let Some(f) = &mut a.form { f.e.color = i as u8; } cx.notify(); })))))
            .when_some(f.err.clone(), |d, e| d.child(div().text_sm().text_color(theme::danger()).child(e)))
            .child(if f.ask { div().flex().gap_2().child(button("one", "Solo este día", Kind::Normal).on_click(cx.listener(|a, _, w, cx| a.remove(true, w, cx)))).child(button("all", "Toda la serie", Kind::Danger).on_click(cx.listener(|a, _, w, cx| a.remove(false, w, cx)))).child(button("no", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { if let Some(f) = &mut a.form { f.ask = false; } cx.notify(); }))) }
                else { div().flex().gap_2().child(button("ok", "Guardar", Kind::Primary).on_click(cx.listener(|a, _, w, cx| a.save(w, cx)))).child(button("no", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, w, cx| { a.form = None; a.focus.focus(w, cx); cx.notify(); }))).child(div().flex_1()).when(f.id.is_some(), |d| d.child(button("del", "Eliminar", Kind::Danger).on_click(cx.listener(move |a, _, w, cx| if series { if let Some(f) = &mut a.form { f.ask = true; } cx.notify(); } else { a.remove(false, w, cx) })))) }))
    }
}
/// El día que se enseña en el formulario: en una serie, el primero
fn day_of(e: &Event, on: NaiveDate) -> NaiveDate { if e.repite == agenda::Every::Nunca && e.titulo.is_empty() { on } else { e.fecha } }

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (today, day) = (Local::now().date_naive(), self.day); let first = day.with_day(1).unwrap(); let a = first - Days::new(first.weekday().num_days_from_monday() as u64); let b = a + Days::new(41); let ev = self.on(a, b);
        let room = ((f32::from(w.viewport_size().height) - 120.) / 6. - 30.).max(0.); let fit = (room / 19.) as usize;
        let cell = |d: NaiveDate, cx: &mut Context<Self>| { let v: Vec<usize> = ev.iter().filter(|x| x.0 == d).map(|x| x.1).collect(); let n = v.len(); let show = if n > fit { fit.saturating_sub(1) } else { n };
            div().id(("d", d.num_days_from_ce() as usize)).flex_1().min_w_0().h_full().p_1().flex().flex_col().gap(px(1.)).overflow_hidden().border_r_1().border_b_1().border_color(fluent::stroke()).cursor_pointer().when(d == day, |x| x.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle())).when(d.month() != day.month(), |x| x.text_color(fluent::text3()))
                .child(div().size(px(24.)).flex_none().rounded_full().flex().items_center().justify_center().text_xs().when(d == today, |x| x.bg(theme::accent()).text_color(rgb(0x000000)).font_weight(FontWeight::BOLD)).child(d.day().to_string()))
                .children(v.iter().take(show).map(|i| { let e = &self.all[*i].1; let i = *i; div().id(("e", i)).h(px(18.)).flex_none().px_1().flex().items_center().gap_1().rounded(px(3.)).text_size(px(11.)).overflow_hidden().hover(|s| s.bg(fluent::subtle_strong())).child(div().w(px(3.)).h(px(12.)).flex_none().rounded_full().bg(rgb(COLORS[e.color as usize % 6]))).child(div().flex_1().min_w_0().truncate().child(match e.hora { Some(h) => format!("{} {}", h.format("%H:%M"), e.titulo), None => e.titulo.clone() })).on_click(cx.listener(move |a, _, w, cx| { cx.stop_propagation(); a.day = d; a.edit(Some(i), d, w, cx); })) }))
                .when(n > show, |x| x.child(div().px_1().text_size(px(11.)).text_color(fluent::text2()).child(format!("{} más", n - show))))
                .on_click(cx.listener(move |a, e: &gpui::ClickEvent, w, cx| { a.day = d; a.focus.focus(w, cx); if e.click_count() == 2 { a.edit(None, d, w, cx); } cx.notify(); })) };
        let weeks: Vec<_> = (0..6).map(|r| div().flex_1().min_h_0().flex().children((0..7).map(|c| cell(a + Days::new(r * 7 + c), cx)).collect::<Vec<_>>())).collect();
        let list: Vec<_> = ev.iter().filter(|x| x.0 == day).map(|(d, i)| { let (d, i) = (*d, *i); let e = &self.all[i].1; let h = match (e.hora, e.fin) { (Some(a), Some(b)) => format!("{} – {}", a.format("%H:%M"), b.format("%H:%M")), (Some(a), None) => a.format("%H:%M").to_string(), _ => "Todo el día".into() };
            div().id(("l", i)).flex().rounded(px(6.)).bg(fluent::card_bg()).overflow_hidden().cursor_pointer().hover(|s| s.bg(fluent::subtle_strong())).child(div().w(px(4.)).flex_none().bg(rgb(COLORS[e.color as usize % 6]))).child(div().flex_1().min_w_0().px_3().py_2().flex().flex_col().child(div().text_sm().child(e.titulo.clone())).child(div().text_xs().text_color(fluent::text2()).child(if e.lugar.is_empty() { h } else { format!("{h} · {}", e.lugar) }))).on_click(cx.listener(move |a, _, w, cx| a.edit(Some(i), d, w, cx))) }).collect(); let none = list.is_empty();
        let go = |id: &'static str, g: &'static str, f: fn(NaiveDate) -> Option<NaiveDate>, cx: &mut Context<Self>| fluent::command(id, g, None).on_click(cx.listener(move |a, _, _, cx| { if let Some(d) = f(a.day) { a.day = d; } cx.notify(); }));
        root().track_focus(&self.focus).on_key_down(cx.listener(Self::key)).relative().flex_row()
            .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(div().flex_none().h(px(52.)).px_3().flex().items_center().gap_1().child(go("p", "chevron-left", |d| d.checked_sub_months(Months::new(1)), cx)).child(go("n", "chevron-right", |d| d.checked_add_months(Months::new(1)), cx)).child(div().px_2().text_lg().font_weight(FontWeight::SEMIBOLD).child(format!("{} de {}", MONTHS[day.month0() as usize], day.year()))).child(div().flex_1()).child(button("hoy", "Hoy", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.day = Local::now().date_naive(); cx.notify(); }))))
                .child(div().flex_none().h(px(26.)).flex().border_b_1().border_color(fluent::stroke()).text_xs().text_color(fluent::text2()).children(WEEK.map(|d| div().flex_1().px_2().child(d)))).child(div().flex_1().min_h_0().flex().flex_col().children(weeks)))
            .child(div().w(px(260.)).flex_none().h_full().p_4().flex().flex_col().gap_2().border_l_1().border_color(fluent::stroke()).child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("{} {} de {}", WEEK[day.weekday().num_days_from_monday() as usize], day.day(), MONTHS[day.month0() as usize]))).child(div().id("ls").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1().children(list).when(none, |d| d.child(div().text_sm().text_color(fluent::text2()).child("Nada este día."))))
                .when_some(self.err.clone(), |d, e| d.child(div().text_sm().text_color(theme::danger()).child(e))).child(div().flex().child(button("add", "Nuevo evento", Kind::Primary).on_click(cx.listener(|a, _, w, cx| { let d = a.day; a.edit(None, d, w, cx) })))))
            .when(self.form.is_some(), |d| d.child(self.form(w, cx)))
    }
}
fn main() { run_app("Calendario", 1040., 680., App::new); }
#[cfg(test)]
mod tests { use super::*; #[test] fn leer() { let h = |a, b| NaiveTime::from_hms_opt(a, b, 0); for (t, r) in [("9", h(9, 0)), ("930", h(9, 30)), ("21:05", h(21, 5)), ("7.15", h(7, 15)), ("18h", h(18, 0)), ("25", None), ("9:70", None), ("x", None), ("ñ9ñ", None)] { assert_eq!(time(t), r, "{t}"); } let d = |a, b, c| NaiveDate::from_ymd_opt(a, b, c); for (t, r) in [("24/12", d(2026, 12, 24)), ("1-2-27", d(2027, 2, 1)), ("31/2/2026", None), ("24", None)] { assert_eq!(date(t, 2026), r, "{t}"); } } }

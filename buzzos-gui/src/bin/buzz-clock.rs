//! buzz-clock — reloj: alarmas, temporizador y cronómetro. Las alarmas suenan aunque la app esté cerrada: las vigila buzz-cloud, que abre esto con --alarm
use buzz_apps::{audio::Player, button, fluent::{self, glyph}, root, run_app, run_app_as, theme, Kind, SearchField};
use buzzster::agenda::{self, Alarm};
use chrono::{Local, NaiveTime};
use gpui::{div, prelude::*, px, rgb, Context, FocusHandle, FontWeight, KeyDownEvent, SharedString, Window};
use std::{path::PathBuf, time::{Duration, Instant}};

const DAYS: [&str; 7] = ["L", "M", "X", "J", "V", "S", "D"];
/// Un «bip-bip» suave de 4 segundos, hecho aquí: no hace falta ningún archivo de sonido
fn tone() -> PathBuf {
    let p = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or("/tmp".into())).join("buzz-alarma.wav"); const R: u32 = 44100; let n = R * 4; let mut d = Vec::with_capacity(n as usize * 2 + 44);
    d.extend(b"RIFF"); d.extend((36 + n * 2).to_le_bytes()); d.extend(b"WAVEfmt "); d.extend(16u32.to_le_bytes()); d.extend(1u16.to_le_bytes()); d.extend(1u16.to_le_bytes()); d.extend(R.to_le_bytes()); d.extend((R * 2).to_le_bytes()); d.extend(2u16.to_le_bytes()); d.extend(16u16.to_le_bytes()); d.extend(b"data"); d.extend((n * 2).to_le_bytes());
    for i in 0..n { let t = i as f32 / R as f32; let mut v = 0.; for (at, f) in [(0., 880.), (0.22, 1108.7), (0.44, 1318.5), (2., 880.), (2.22, 1108.7), (2.44, 1318.5)] { let x = t - at; if x > 0. && x < 1.2 { v += (x * f * std::f32::consts::TAU).sin() * (-x * 5.).exp() * (x * 200.).min(1.); } } d.extend(((v * 0.35).clamp(-1., 1.) * 32767.) .to_le_bytes_i16()); }
    let _ = std::fs::write(&p, d); p
}
trait I16 { fn to_le_bytes_i16(self) -> [u8; 2]; } impl I16 for f32 { fn to_le_bytes_i16(self) -> [u8; 2] { (self as i16).to_le_bytes() } }
struct Ring { p: Player, f: PathBuf, n: u64 }
impl Ring { fn new() -> Self { let (p, f) = (Player::new(), tone()); p.play(&f); p.set_next(Some(f.clone())); Ring { p, f, n: 0 } } fn tick(&mut self) { let s = self.p.status(); if s.advanced != self.n { self.n = s.advanced; self.p.set_next(Some(self.f.clone())); } else if s.ended { self.p.play(&self.f); self.p.set_next(Some(self.f.clone())); } } }
impl Drop for Ring { fn drop(&mut self) { self.p.stop(); } }

// ---------------------------------------------------------------- ventana de la alarma
struct Ringing { id: String, name: String, time: String, ring: Option<Ring>, since: Instant, focus: FocusHandle }
impl Ringing {
    fn new(id: String, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let a = agenda::alarms().into_iter().find(|a| a.id == id).unwrap_or_default(); let focus = cx.focus_handle(); focus.focus(w, cx);
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_millis(500)).await; if this.update(cx, |r: &mut Self, cx| { if let Some(x) = &mut r.ring { x.tick(); }
            // diez minutos sin que nadie conteste: se calla y queda el aviso en pantalla
            if r.since.elapsed() > Duration::from_secs(600) && r.ring.take().is_some() { cx.notify(); } }).is_err() { break; } }).detach();
        Ringing { id, name: if a.nombre.is_empty() { "Alarma".into() } else { a.nombre }, time: Local::now().format("%H:%M").to_string(), ring: Some(Ring::new()), since: Instant::now(), focus }
    }
}
impl Render for Ringing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        root().track_focus(&self.focus).on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| if matches!(e.keystroke.key.as_str(), "escape" | "enter") { cx.quit(); })).items_center().justify_center().gap_3()
            .child(glyph("bell", 36.).text_color(theme::accent())).child(div().text_size(px(52.)).font_weight(FontWeight::LIGHT).child(self.time.clone())).child(div().text_lg().child(self.name.clone()))
            .when(self.ring.is_none(), |d| d.child(div().text_sm().text_color(fluent::text2()).child("Ha sonado y nadie ha contestado")))
            .child(div().flex().gap_3().child(button("z", "Posponer 10 minutos", Kind::Normal).on_click(cx.listener(|r, _, _, cx| { agenda::snooze(&r.id, 10); cx.quit(); }))).child(button("ok", "Detener", Kind::Primary).on_click(cx.listener(|_, _, _, cx| cx.quit()))))
    }
}

// ---------------------------------------------------------------- reloj
#[derive(PartialEq, Clone, Copy)]
enum Tab { Alarms, Timer, Stop }
struct App { tab: Tab, al: Vec<Alarm>, edit: Option<Alarm>, name: SearchField, total: u64, end: Option<Instant>, left: Duration, ring: Option<Ring>, run: Option<Instant>, acc: Duration, laps: Vec<Duration>, focus: FocusHandle, err: Option<SharedString> }
fn hms(d: Duration) -> String { let s = d.as_secs(); if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) } }
impl App {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle(); focus.focus(w, cx); let mut name = SearchField::new("Nombre (opcional)", cx); name.width = 300.;
        cx.spawn(async move |this, cx| { let mut n = 0u32; loop { cx.background_executor().timer(Duration::from_millis(50)).await; n += 1; if this.update(cx, |a: &mut Self, cx| {
            if a.end.is_some_and(|e| e <= Instant::now()) { a.end = None; a.left = Duration::ZERO; a.ring = Some(Ring::new()); let _ = std::process::Command::new("notify-send").args(["-a", "Reloj", "-i", "buzz-clock", "Temporizador", "Se ha acabado el tiempo"]).spawn(); }
            if let Some(r) = &mut a.ring { r.tick(); } if n % 40 == 0 && a.edit.is_none() { a.al = agenda::alarms(); a.sort(); }
            if a.run.is_some() && a.tab == Tab::Stop || a.end.is_some() && n % 4 == 0 || n % 20 == 0 { cx.notify(); } }).is_err() { break; } } }).detach();
        let mut a = App { tab: Tab::Alarms, al: agenda::alarms(), edit: None, name, total: 300, end: None, left: Duration::ZERO, ring: None, run: None, acc: Duration::ZERO, laps: vec![], focus, err: None }; a.sort(); a
    }
    fn sort(&mut self) { self.al.sort_by_key(|a| a.hora); }
    /// Se parte siempre de lo que hay en el disco: el vigilante también lo cambia
    fn change(&mut self, f: impl FnOnce(&mut Vec<Alarm>)) { let mut v = agenda::alarms(); f(&mut v); self.err = agenda::set_alarms(&v).err().map(|e| format!("No se ha podido guardar: {e}").into()); self.al = v; self.sort(); }
    fn spin(&self, id: &'static str, v: String, cx: &mut Context<Self>, f: fn(&mut Self, i64)) -> impl IntoElement {
        div().id(id).flex().flex_col().items_center().on_scroll(cx.listener(move |a, e: &gpui::ScrollEvent, _, cx| { let y = f32::from(e.delta.pixel_delta(px(20.)).y); if y != 0. { f(a, if y > 0. { 1 } else { -1 }); } cx.stop_propagation(); cx.notify(); }))
            .child(div().id("u").p_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle())).child(glyph("up", 16.)).on_click(cx.listener(move |a, _, _, cx| { f(a, 1); cx.notify(); })))
            .child(div().text_size(px(44.)).line_height(px(52.)).font_weight(FontWeight::LIGHT).child(v)).child(div().id("d").p_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle())).child(glyph("chevron-down", 16.)).on_click(cx.listener(move |a, _, _, cx| { f(a, -1); cx.notify(); })))
    }
    fn until(a: &Alarm) -> String {
        let Some(t) = a.next(Local::now()) else { return "Desactivada".into() }; let m = (t - Local::now()).num_seconds().max(0) / 60 + 1; let l = if m >= 1440 { format!("{} d {} h", m / 1440, m / 60 % 24) } else if m >= 60 { format!("{} h {} min", m / 60, m % 60) } else { format!("{m} min") };
        if a.luego.is_some() { format!("Pospuesta: suena en {l}") } else { format!("Suena en {l}") }
    }
    fn alarms(&mut self, w: &Window, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(e) = self.edit.clone() {
            let new = !self.al.iter().any(|a| a.id == e.id); let id = e.id.clone();
            return div().flex().flex_col().gap_4().child(div().flex().items_center().gap_3().child(self.spin("h", e.hora.format("%H").to_string(), cx, |a, d| if let Some(e) = &mut a.edit { e.hora += chrono::Duration::hours(d); })).child(div().text_size(px(40.)).child(":")).child(self.spin("m", e.hora.format("%M").to_string(), cx, |a, d| if let Some(e) = &mut a.edit { e.hora += chrono::Duration::minutes(d); })))
                .child(self.name.render(w)).child(div().flex().flex_col().gap_2().child(div().text_sm().child("Repetir")).child(div().flex().gap_2().children(DAYS.iter().enumerate().map(|(i, d)| div().id(("d", i)).size(px(32.)).rounded_full().flex().items_center().justify_center().text_sm().cursor_pointer().map(|x| if e.dias[i] { x.bg(theme::accent()).text_color(rgb(0x000000)) } else { x.bg(fluent::subtle_strong()) }).child(*d).on_click(cx.listener(move |a, _, _, cx| { if let Some(e) = &mut a.edit { e.dias[i] = !e.dias[i]; } cx.notify(); })))))
                    .child(div().text_xs().text_color(fluent::text2()).child(if e.dias == [false; 7] { "Sonará una sola vez" } else { "Sonará cada semana esos días" })))
                .child(div().flex().gap_2().child(button("ok", "Guardar", Kind::Primary).on_click(cx.listener(|a, _, _, cx| { if let Some(mut e) = a.edit.take() { e.nombre = a.name.text.trim().chars().take(80).collect(); e.activa = true; e.luego = None; e.desde = Local::now().timestamp(); a.change(|v| { v.retain(|x| x.id != e.id); v.push(e); }); } cx.notify(); })))
                    .child(button("no", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.edit = None; cx.notify(); }))).when(!new, |d| d.child(button("del", "Eliminar", Kind::Danger).on_click(cx.listener(move |a, _, _, cx| { let id = id.clone(); a.edit = None; a.change(|v| v.retain(|x| x.id != id)); cx.notify(); })))));
        }
        let rows: Vec<_> = self.al.iter().cloned().enumerate().map(|(i, a)| { let (e, id) = (a.clone(), a.id.clone()); let days = if a.dias == [false; 7] { "Una vez".into() } else if a.dias == [true; 7] { "Todos los días".into() } else { DAYS.iter().zip(a.dias).filter(|d| d.1).map(|d| *d.0).collect::<Vec<_>>().join(" ") };
            fluent::card().id(("a", i)).flex_row().items_center().gap_4().px_4().py_3().cursor_pointer().hover(|s| s.bg(fluent::subtle_strong())).when(!a.activa, |d| d.opacity(0.6)).child(div().text_size(px(30.)).font_weight(FontWeight::LIGHT).child(a.hora.format("%H:%M").to_string()))
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().truncate().child(if a.nombre.is_empty() { "Alarma".to_string() } else { a.nombre.clone() })).child(div().text_xs().text_color(fluent::text2()).child(format!("{days} · {}", Self::until(&a)))))
                .child(div().id("t").child(fluent::toggle(a.activa)).on_click(cx.listener(move |s, _, _, cx| { cx.stop_propagation(); let id = id.clone(); s.change(|v| if let Some(a) = v.iter_mut().find(|a| a.id == id) { a.activa = !a.activa; a.luego = None; a.desde = Local::now().timestamp(); }); cx.notify(); })))
                .on_click(cx.listener(move |s, _, _, cx| { s.name.text = e.nombre.clone(); s.edit = Some(e.clone()); cx.notify(); })) }).collect();
        let none = rows.is_empty(); div().flex().flex_col().gap_2().children(rows).when(none, |d| d.child(div().py_8().text_sm().text_color(fluent::text2()).child("No tienes alarmas."))).child(div().pt_2().flex().child(button("new", "Nueva alarma", Kind::Primary).on_click(cx.listener(|a, _, _, cx| { a.name.text.clear(); a.edit = Some(Alarm { id: buzzster::crypto::new_id(), hora: NaiveTime::from_hms_opt(7, 0, 0).unwrap(), ..Default::default() }); cx.notify(); }))))
            .child(div().text_xs().text_color(fluent::text2()).child("Suenan con la app cerrada, pero el equipo tiene que estar encendido y con la sesión abierta."))
    }
    fn timer(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let on = self.end.is_some() || self.left > Duration::ZERO; let left = self.end.map_or(self.left, |e| e.saturating_duration_since(Instant::now()) + Duration::from_millis(999)); let t = self.total;
        div().flex().flex_col().items_center().gap_4().pt_4().map(|d| if self.ring.is_some() { d.child(glyph("bell", 40.).text_color(theme::accent())).child(div().text_lg().child("Se ha acabado el tiempo")).child(button("st", "Detener", Kind::Primary).on_click(cx.listener(|a, _, _, cx| { a.ring = None; cx.notify(); }))) }
            else if on { let f = left.as_secs_f32() / t.max(1) as f32; d.child(div().text_size(px(72.)).font_weight(FontWeight::LIGHT).child(hms(left))).child(div().w(px(320.)).child(buzz_apps::meter(f.min(1.), theme::accent()))).child(div().flex().gap_2()
                .child(button("pp", if self.end.is_some() { "Pausar" } else { "Seguir" }, Kind::Primary).on_click(cx.listener(|a, _, _, cx| { match a.end.take() { Some(e) => a.left = e.saturating_duration_since(Instant::now()), None => a.end = Some(Instant::now() + a.left) } cx.notify(); }))).child(button("x", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.end = None; a.left = Duration::ZERO; cx.notify(); })))) }
            else { fn add(a: &mut App, by: i64) { a.total = (a.total as i64 + by).clamp(0, 99 * 3600 + 3599) as u64; }
                d.child(div().flex().items_center().gap_2().child(self.spin("th", format!("{:02}", t / 3600), cx, |a, d| add(a, d * 3600))).child(div().text_size(px(40.)).child(":")).child(self.spin("tm", format!("{:02}", t / 60 % 60), cx, |a, d| add(a, d * 60))).child(div().text_size(px(40.)).child(":")).child(self.spin("ts", format!("{:02}", t % 60), cx, |a, d| add(a, d))))
                    .child(div().flex().gap_2().children([1u64, 5, 10, 15, 30, 60].map(|m| button(SharedString::from(format!("q{m}")), if m == 60 { "1 h".into() } else { format!("{m} min") }, Kind::Normal).on_click(cx.listener(move |a, _, _, cx| { a.total = m * 60; cx.notify(); })))))
                    .child(button("go", "Empezar", Kind::Primary).when(t == 0, |b| b.opacity(0.5)).on_click(cx.listener(|a, _, _, cx| { if a.total > 0 { a.end = Some(Instant::now() + Duration::from_secs(a.total)); } cx.notify(); }))) }).child(div().text_xs().text_color(fluent::text2()).child("El temporizador necesita esta ventana abierta (puede estar minimizada)."))
    }
    fn stopwatch(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.acc + self.run.map_or(Duration::ZERO, |r| r.elapsed()); let f = |d: Duration| format!("{},{:02}", hms(d), d.subsec_millis() / 10); let run = self.run.is_some(); let laps = self.laps.clone();
        div().flex().flex_col().items_center().gap_4().pt_4().child(div().text_size(px(64.)).font_weight(FontWeight::LIGHT).font_family(theme::MONO).child(f(t))).child(div().flex().gap_2().child(button("go", if run { "Parar" } else if t.is_zero() { "Empezar" } else { "Seguir" }, Kind::Primary).on_click(cx.listener(|a, _, _, cx| { match a.run.take() { Some(r) => a.acc += r.elapsed(), None => a.run = Some(Instant::now()) } cx.notify(); })))
            .child(button("lap", if run { "Vuelta" } else { "Poner a cero" }, Kind::Normal).on_click(cx.listener(move |a, _, _, cx| { if let Some(r) = a.run { a.laps.push(a.acc + r.elapsed()); } else { a.acc = Duration::ZERO; a.laps.clear(); } cx.notify(); }))))
            .child(div().w(px(340.)).flex().flex_col().text_sm().children((0..laps.len()).rev().take(100).map(|i| div().flex().justify_between().py_1().border_b_1().border_color(fluent::stroke()).child(format!("Vuelta {}", i + 1)).child(f(laps[i] - if i > 0 { laps[i - 1] } else { Duration::ZERO })).child(div().text_color(fluent::text2()).child(f(laps[i]))))))
    }
}
impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab; let body = match tab { Tab::Alarms => self.alarms(w, cx), Tab::Timer => self.timer(cx), Tab::Stop => self.stopwatch(cx) };
        root().track_focus(&self.focus).on_key_down(cx.listener(|a, e: &KeyDownEvent, w, cx| { if a.edit.is_some() && a.name.focus.is_focused(w) { a.name.key(e); } else if e.keystroke.key == "escape" { a.edit = None; } cx.notify(); })).flex_row()
            .child(div().w(px(190.)).flex_none().h_full().p_2().flex().flex_col().gap_1().border_r_1().border_color(fluent::stroke()).children([(Tab::Alarms, "bell", "Alarmas"), (Tab::Timer, "timer", "Temporizador"), (Tab::Stop, "clock", "Cronómetro")].map(|(t, g, l)| fluent::nav_item(l, glyph(g, 16.), l, t == tab).on_click(cx.listener(move |a, _, _, cx| { a.tab = t; cx.notify(); })))))
            .child(div().id("b").flex_1().min_w_0().h_full().overflow_y_scroll().p_6().child(body).when_some(self.err.clone(), |d, e| d.child(fluent::info_bar(fluent::Severity::Error, e))))
    }
}
fn main() { let a: Vec<String> = std::env::args().collect(); match a.iter().position(|x| x == "--alarm").and_then(|i| a.get(i + 1)).cloned() { Some(id) => run_app_as("Alarma", 440., 320., Some("buzz-clock".into()), move |w, cx| Ringing::new(id, w, cx)), None => run_app("Reloj", 700., 520., App::new) } }

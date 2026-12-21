//! buzz-tv-tiempo — El tiempo para el modo TV: ahora y los próximos 7 días con Open-Meteo (datos abiertos, sin cuenta).
//! La ciudad se busca con el teclado en pantalla; se pueden guardar varias y pasar de una a otra con ↑ ↓.
use buzz_apps::{fluent::glyph, run_app_as, theme, tv::{self, Osk, OskEv}};
use gpui::{div, prelude::*, px, rgba, Context, FontWeight, KeyDownEvent, SharedString, Window};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::{Duration, Instant}};

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Place { name: String, #[serde(default)] admin1: String, #[serde(default)] country: String, latitude: f64, longitude: f64 }
#[derive(Deserialize)] struct Geo { #[serde(default)] results: Vec<Place> }
#[derive(Deserialize, Clone, Default)] struct Current { temperature_2m: f64, apparent_temperature: f64, relative_humidity_2m: f64, wind_speed_10m: f64, weather_code: u32, is_day: u8 }
#[derive(Deserialize, Clone, Default)] struct Daily { time: Vec<String>, weather_code: Vec<u32>, temperature_2m_max: Vec<f64>, temperature_2m_min: Vec<f64>, precipitation_probability_max: Vec<Option<f64>> }
#[derive(Deserialize, Clone, Default)] struct Forecast { current: Current, daily: Daily }

fn agent() -> ureq::Agent { ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).user_agent("BuzzOS-Tiempo/0.1").build().into() }
fn enc(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }
fn search(q: &str) -> Result<Vec<Place>, String> {
    let mut r = agent().get(&format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=8&language=es&format=json", enc(q))).call().map_err(|_| "Sin conexión con el servicio del tiempo".to_string())?;
    Ok(r.body_mut().read_json::<Geo>().map_err(|e| e.to_string())?.results)
}
fn forecast(p: &Place) -> Result<Forecast, String> {
    let url = format!("https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max&timezone=auto&forecast_days=7", p.latitude, p.longitude);
    let mut r = agent().get(&url).call().map_err(|_| "Sin conexión con el servicio del tiempo".to_string())?;
    r.body_mut().read_json::<Forecast>().map_err(|e| e.to_string())
}
fn places_file() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-tv/tiempo.json") }
fn load() -> Vec<Place> { std::fs::read(places_file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default() }
fn save(v: &[Place]) { let p = places_file(); let _ = std::fs::create_dir_all(p.parent().unwrap()); if let Ok(d) = serde_json::to_vec_pretty(v) { let _ = std::fs::write(p, d); } }

/// Código WMO → (icono, texto)
fn sky(code: u32, day: bool) -> (&'static str, &'static str) {
    match code {
        0 => (if day { "sun" } else { "moon" }, "Despejado"), 1 => (if day { "sun" } else { "moon" }, "Casi despejado"), 2 => ("cloud-sun", "Algunas nubes"), 3 => ("cloud", "Nublado"),
        45 | 48 => ("fog", "Niebla"), 51..=57 => ("rain", "Llovizna"), 61..=67 => ("rain", "Lluvia"), 71..=77 => ("snow", "Nieve"),
        80..=82 => ("rain", "Chubascos"), 85 | 86 => ("snow", "Chubascos de nieve"), 95..=99 => ("storm", "Tormenta"), _ => ("cloud", ""),
    }
}
fn weekday(date: &str, i: usize) -> String {
    if i == 0 { return "Hoy".into(); } if i == 1 { return "Mañana".into(); }
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map(|d| { use chrono::Datelike; ["Lunes", "Martes", "Miércoles", "Jueves", "Viernes", "Sábado", "Domingo"][d.weekday().num_days_from_monday() as usize].to_string() }).unwrap_or_default()
}

enum Mode { View, Typing(Osk), Pick(Vec<Place>, usize) }

struct Tiempo { focus: gpui::FocusHandle, ok: tv::OkKey, places: Vec<Place>, at: usize, data: Option<Forecast>, mode: Mode, loading: bool, msg: Option<(SharedString, Instant)>, fetched: Instant }

impl Tiempo {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let places = load();
        let mode = if places.is_empty() { Mode::Typing(Osk::new("", false)) } else { Mode::View };
        let mut s = Tiempo { focus: cx.focus_handle(), ok: Default::default(), places, at: 0, data: None, mode, loading: false, msg: None, fetched: Instant::now() };
        s.refresh(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            if this.update(cx, |s, cx| { if s.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { s.msg = None; } if s.fetched.elapsed().as_secs() >= 1800 { s.refresh(cx); } cx.notify(); }).is_err() { break; }
        }).detach();
        s.focus.focus(w, cx);
        s
    }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.places.get(self.at).cloned() else { return };
        self.loading = true; self.fetched = Instant::now();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { forecast(&p) }).await;
            let _ = this.update(cx, |s, cx| { s.loading = false; match r { Ok(f) => s.data = Some(f), Err(e) => s.say(e) } cx.notify(); });
        }).detach();
    }
    fn key(&mut self, k: &str, ch: Option<&str>, cx: &mut Context<Self>) {
        let k = if k == "hold" && !matches!(self.mode, Mode::View) { "enter" } else { k };
        match std::mem::replace(&mut self.mode, Mode::View) {
            Mode::Typing(mut o) => match o.key(k, ch) {
                OskEv::Done => { let q = o.text.trim().to_string(); if q.is_empty() { self.mode = Mode::Typing(o); return; }
                    self.say("Buscando…");
                    cx.spawn(async move |this, cx| {
                        let r = cx.background_executor().spawn(async move { search(&q) }).await;
                        let _ = this.update(cx, |s, cx| { match r { Ok(v) if !v.is_empty() => s.mode = Mode::Pick(v, 0), Ok(_) => { s.say("No se ha encontrado esa ciudad"); s.mode = Mode::Typing(o); } Err(e) => { s.say(e); s.mode = Mode::Typing(o); } } cx.notify(); });
                    }).detach(); }
                OskEv::Cancel => if self.places.is_empty() { std::process::exit(0) },
                OskEv::None => self.mode = Mode::Typing(o),
            },
            Mode::Pick(v, i) => match k {
                "up" => self.mode = Mode::Pick(v, i.saturating_sub(1)),
                "down" => { let n = v.len(); self.mode = Mode::Pick(v, (i + 1).min(n - 1)) }
                "enter" => { let p = v[i].clone(); if !self.places.contains(&p) { self.places.push(p); save(&self.places); } self.at = self.places.len() - 1; self.data = None; self.refresh(cx); }
                "escape" | "backspace" => self.mode = Mode::Typing(Osk::new("", false)),
                _ => self.mode = Mode::Pick(v, i),
            },
            Mode::View => match k {
                "up" | "left" => if self.at > 0 { self.at -= 1; self.data = None; self.refresh(cx); },
                "down" | "right" => if self.at + 1 < self.places.len() { self.at += 1; self.data = None; self.refresh(cx); },
                "enter" | "a" => self.mode = Mode::Typing(Osk::new("", false)),
                "delete" | "q" | "hold" => if !self.places.is_empty() { self.places.remove(self.at); save(&self.places); self.at = self.at.saturating_sub(1); self.data = None; if self.places.is_empty() { self.mode = Mode::Typing(Osk::new("", false)); } else { self.refresh(cx); } },
                "escape" | "backspace" => std::process::exit(0),
                _ => {}
            },
        }
    }
}

impl Render for Tiempo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        let place = self.places.get(self.at);
        let sub = place.map(|p| [p.admin1.as_str(), p.country.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
        let title = place.map(|p| p.name.clone()).unwrap_or_else(|| "El tiempo".into());
        let body = match &self.data {
            Some(f) => {
                let c = &f.current; let (g, t) = sky(c.weather_code, c.is_day == 1);
                div().flex_1().min_h_0().px(px(tv::PAD)).flex().flex_col().gap(px(48.))
                    .child(div().flex().items_center().gap(px(48.))
                        .child(glyph(g, 180.).text_color(theme::accent()))
                        .child(div().flex().flex_col().gap_2()
                            .child(div().text_size(px(120.)).font_weight(FontWeight::LIGHT).child(format!("{:.0}°", c.temperature_2m)))
                            .child(div().text_size(px(30.)).child(t.to_string())))
                        .child(div().flex().flex_col().gap_3().ml(px(40.)).text_size(px(22.)).text_color(rgba(0xffffffcc))
                            .child(format!("Sensación de {:.0}°", c.apparent_temperature)).child(format!("Humedad {:.0} %", c.relative_humidity_2m)).child(format!("Viento {:.0} km/h", c.wind_speed_10m))))
                    .child(div().flex().gap_5().children((0..f.daily.time.len().min(7)).map(|i| {
                        let (g, t) = sky(f.daily.weather_code.get(i).copied().unwrap_or(0), true);
                        let rain = f.daily.precipitation_probability_max.get(i).copied().flatten().unwrap_or(0.);
                        div().flex_1().min_w_0().overflow_hidden().px_2().py_5().rounded(px(14.)).bg(if i == 0 { rgba(0xffffff1f) } else { rgba(0xffffff0d) }).flex().flex_col().items_center().gap_3()
                            .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(weekday(&f.daily.time[i], i)))
                            .child(glyph(g, 64.).text_color(theme::text()))
                            .child(div().text_size(px(16.)).text_color(rgba(0xffffffaa)).child(t.to_string()))
                            .child(div().flex().gap_3().text_size(px(26.)).child(format!("{:.0}°", f.daily.temperature_2m_max.get(i).copied().unwrap_or(0.))).child(div().text_color(rgba(0xffffff88)).child(format!("{:.0}°", f.daily.temperature_2m_min.get(i).copied().unwrap_or(0.)))))
                            .child(div().text_size(px(16.)).text_color(rgba(0xffffffaa)).child(if rain >= 10. { format!("Lluvia {rain:.0} %") } else { " ".into() }))
                    })))
                    .into_any_element()
            }
            None => div().flex_1().flex().items_center().justify_center().text_size(px(26.)).text_color(rgba(0xffffffaa)).child(if self.loading { "Cargando el tiempo…" } else if self.places.is_empty() { "" } else { "Sin datos" }).into_any_element(),
        };
        let overlay = match &self.mode {
            Mode::Typing(o) => Some(tv::dialog(o.view("¿De qué ciudad quieres ver el tiempo?")).into_any_element()),
            Mode::Pick(v, i) => Some(tv::dialog(div().w(px(900.)).flex().flex_col().gap_3().child(div().text_size(px(24.)).child("¿Cuál de ellas?"))
                .children(v.iter().enumerate().map(|(k, p)| tv::row(("p", k), "home", p.name.clone(), [p.admin1.as_str(), p.country.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(", "), "", k == *i)))).into_any_element()),
            Mode::View => None,
        };
        let n = self.places.len();
        tv::backdrop().track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| { if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k, ev.keystroke.key_char.as_deref(), cx); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, _, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter", None, cx); cx.notify(); }))
            .child(tv::header("sun", title, if n > 1 { format!("{sub} · {} de {n}", self.at + 1) } else { sub }))
            .child(body)
            .child(tv::hints(&[("← →", "otra ciudad"), ("OK", "añadir ciudad"), ("Mantén OK", "quitar esta"), ("Atrás", "salir")]))
            .child(div().absolute().bottom(px(32.)).right(px(tv::PAD)).text_size(px(13.)).text_color(rgba(0xffffff66)).child("Datos: Open-Meteo.com (CC BY 4.0)"))
            .when_some(overlay, |d, o| d.child(o))
            .when_some(self.msg.clone(), |d, (t, _)| d.child(tv::toast(t)))
    }
}

fn main() { run_app_as("El tiempo", 1920., 1080., Some("buzz-tv-tiempo".into()), |w, cx| Tiempo::new(w, cx)); }

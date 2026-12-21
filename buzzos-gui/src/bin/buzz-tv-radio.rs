//! buzz-tv-radio — Radio para el modo TV: emisoras de internet del directorio abierto radio-browser.info
//! (comunitario y sin cuenta). Filas: tus favoritas, las más escuchadas, noticias, música y deportes.
//! OK escucha o para; mantener OK (o F) guarda o quita de favoritas; sigue sonando aunque se vuelva al inicio de la tele.
use buzz_apps::{pic, run_app_as, theme, tv::{self, Art, Card}, video::Engine};
use gpui::{div, prelude::*, px, rgba, Context, FontWeight, KeyDownEvent, RenderImage, SharedString, Window};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::Arc, time::{Duration, Instant}};

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Station { stationuuid: String, name: String, url_resolved: String, #[serde(default)] favicon: String, #[serde(default)] tags: String }

const SERVERS: [&str; 3] = ["https://de1.api.radio-browser.info", "https://fi1.api.radio-browser.info", "https://at1.api.radio-browser.info"];
const ROWS: [(&str, &str); 4] = [("Las más escuchadas", ""), ("Noticias", "&tag=news"), ("Música", "&tag=music"), ("Deportes", "&tag=sports")];

fn agent() -> ureq::Agent { ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).user_agent("BuzzOS-Radio/0.1").build().into() }
fn fetch(q: &str) -> Vec<Station> {
    for s in SERVERS {
        let url = format!("{s}/json/stations/search?countrycode=ES&order=clickcount&reverse=true&limit=40&hidebroken=true{q}");
        if let Ok(mut r) = agent().get(&url).call() { if let Ok(v) = r.body_mut().with_config().limit(8 << 20).read_json::<Vec<Station>>() { return v.into_iter().filter(|x| x.url_resolved.starts_with("http")).collect(); } }
    }
    vec![]
}
fn favs_file() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-tv/radio-favoritas.json") }
fn load_favs() -> Vec<Station> { std::fs::read(favs_file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default() }
fn save_favs(v: &[Station]) { let p = favs_file(); let _ = std::fs::create_dir_all(p.parent().unwrap()); if let Ok(d) = serde_json::to_vec_pretty(v) { let _ = std::fs::write(p, d); } }
fn logo(url: &str) -> Option<Arc<RenderImage>> {
    if !url.starts_with("http") { return None; }
    let mut r = agent().get(url).call().ok()?;
    let d = r.body_mut().with_config().limit(4 << 20).read_to_vec().ok()?;
    pic::small(&d, 256)
}

const ME: &str = "buzz-tv-radio";

struct Radio {
    focus: gpui::FocusHandle, ok: tv::OkKey, awake: Instant,
    rows: Vec<(String, Vec<Station>)>, row: usize, col: Vec<usize>,
    logos: HashMap<String, Option<Arc<RenderImage>>>, asked: HashSet<String>,
    eng: Option<Result<Engine, String>>, on: Option<Station>, loading: bool,
    msg: Option<(SharedString, Instant)>,
}

impl Radio {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut s = Radio { focus: cx.focus_handle(), ok: Default::default(), awake: Instant::now(), rows: vec![("Favoritas".into(), load_favs())], row: 0, col: vec![0; ROWS.len() + 1], logos: HashMap::new(), asked: HashSet::new(), eng: None, on: None, loading: true, msg: None };
        if s.rows[0].1.is_empty() { s.row = 1; }
        s.rows.extend(ROWS.iter().map(|(t, _)| (t.to_string(), vec![])));
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async { ROWS.iter().map(|(_, q)| fetch(q)).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |s, cx| { for (i, l) in v.into_iter().enumerate() { s.rows[i + 1].1 = l; } s.loading = false; if s.rows.iter().all(|r| r.1.is_empty()) { s.say("No se pudo cargar el directorio de emisoras: ¿hay conexión a internet?"); } cx.notify(); });
        }).detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |s, cx| { s.background(); if s.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { s.msg = None; } cx.notify(); }).is_err() { break; }
        }).detach();
        s.focus.focus(w, cx);
        s
    }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }
    fn logo(&mut self, st: &Station, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(l) = self.logos.get(&st.stationuuid) { return l.clone(); }
        if !self.asked.insert(st.stationuuid.clone()) { return None; }
        let (id, url) = (st.stationuuid.clone(), st.favicon.clone());
        cx.spawn(async move |this, cx| {
            let l = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| logo(&url)).ok().flatten() }).await;
            let _ = this.update(cx, |s, cx| { s.logos.insert(id, l); cx.notify(); });
        }).detach();
        None
    }
    fn play(&mut self, st: Station) {
        if self.on.as_ref() == Some(&st) { if let Some(Ok(e)) = &self.eng { e.cmd(&["stop"]); } self.on = None; tv::now_set(ME, None); return; }
        if self.eng.is_none() { self.eng = Some(Engine::new(|_| {})); }
        match self.eng.as_ref().unwrap() {
            Ok(e) => { e.cmd(&["loadfile", &st.url_resolved]); e.cmd(&["set", "volume", &format!("{}", (tv::volume() * 100.).round())]); e.cmd(&["set", "pause", "no"]); self.say(format!("Escuchando {}", st.name.trim())); tv::audio_take(ME); tv::now_set(ME, Some((st.name.trim(), "Radio"))); self.on = Some(st); }
            Err(e) => { let m = e.clone(); self.say(m); }
        }
    }
    /// Otra app ha empezado a sonar: la radio se para. Mientras suena, la tele no se suspende
    fn background(&mut self) {
        if self.on.is_none() { return; }
        if !tv::audio_mine(ME) { if let Some(Ok(e)) = &self.eng { e.cmd(&["stop"]); } self.on = None; tv::now_set(ME, None); }
        else if self.awake.elapsed().as_secs() >= 20 { self.awake = Instant::now(); buzz_apps::tell_shell("awake audio"); }
    }
    fn fav(&mut self, st: Station) {
        let f = &mut self.rows[0].1;
        if let Some(i) = f.iter().position(|x| x.stationuuid == st.stationuuid) { f.remove(i); self.say("Quitada de favoritas"); } else { f.insert(0, st); self.say("Guardada en favoritas"); }
        save_favs(&self.rows[0].1); self.col[0] = self.col[0].min(self.rows[0].1.len().saturating_sub(1));
    }
    fn key(&mut self, k: &str) {
        let n = self.rows.len();
        let cur = self.rows[self.row].1.get(self.col[self.row]).cloned();
        match k {
            "up" => { let mut r = self.row; while r > 0 { r -= 1; if !self.rows[r].1.is_empty() { self.row = r; break; } } }
            "down" => { let mut r = self.row; while r + 1 < n { r += 1; if !self.rows[r].1.is_empty() { self.row = r; break; } } }
            "left" => self.col[self.row] = self.col[self.row].saturating_sub(1),
            "right" => { let m = self.rows[self.row].1.len(); if self.col[self.row] + 1 < m { self.col[self.row] += 1; } }
            "enter" | "space" => if let Some(s) = cur { self.play(s) },
            "f" | "hold" => if let Some(s) = cur { self.fav(s) },
            // si suena algo se queda en segundo plano; si no, se cierra
            "escape" | "backspace" => if self.on.is_some() { buzz_apps::tell_shell("tv-home") } else { std::process::exit(0) },
            _ => {}
        }
    }
}

impl Render for Radio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        let vw = f32::from(window.viewport_size().width);
        let (w, h, gap) = (220., 160., 24.);
        let fit = ((vw - 2. * tv::PAD) / (w + gap)).floor().max(1.) as usize;
        let rows: Vec<(usize, String, Vec<Station>)> = self.rows.iter().enumerate().filter(|(_, r)| !r.1.is_empty()).map(|(i, r)| (i, r.0.clone(), r.1.clone())).collect();
        let skip = rows.iter().position(|r| r.0 == self.row).unwrap_or(0).saturating_sub(1);
        let favs: HashSet<String> = self.rows[0].1.iter().map(|s| s.stationuuid.clone()).collect();
        let views: Vec<_> = rows.into_iter().skip(skip).map(|(r, title, list)| {
            let col = self.col[r]; let start = col.saturating_sub(fit.saturating_sub(2));
            let cards: Vec<_> = list.iter().enumerate().skip(start).take(fit + 1).map(|(i, st)| {
                let art = self.logo(st, cx).map(Art::Pic).unwrap_or(Art::Glyph("radio"));
                let playing = self.on.as_ref().is_some_and(|o| o.stationuuid == st.stationuuid);
                let sub = if playing { "Sonando".to_string() } else if favs.contains(&st.stationuuid) { "★ Favorita".into() } else { st.tags.split(',').take(2).collect::<Vec<_>>().join(", ") };
                let s2 = st.clone();
                tv::card(("r", r * 1000 + i), &Card::new(st.name.trim(), sub, art, if playing { 0x1e6f5c } else { 0x2d3a55 }), self.row == r && col == i, w, h)
                    .on_click(cx.listener(move |s, _, _, cx| { s.row = r; s.col[r] = i; s.play(s2.clone()); cx.notify(); }))
            }).collect();
            div().flex().flex_col().gap_4().px(px(tv::PAD))
                .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(if self.row == r { theme::text() } else { rgba(0xffffffaa) }).child(title))
                .child(div().flex().gap(px(gap)).py_1().children(cards))
        }).collect();
        let sub = match &self.on { Some(s) => format!("Sonando: {}", s.name.trim()), None if self.loading => "Cargando emisoras…".into(), None => "Emisoras de radio de España por internet".into() };
        tv::backdrop().track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| { if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, _, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter"); cx.notify(); }))
            .child(tv::header("radio", "Radio", sub))
            .child(div().flex_1().min_h_0().overflow_hidden().flex().flex_col().gap(px(36.)).children(views))
            .child(tv::hints(&[("← → ↑ ↓", "moverse"), ("OK", "escuchar o parar"), ("Mantén OK", "favorita"), ("Atrás", if self.on.is_some() { "salir, sigue sonando" } else { "salir" })]))
            .child(div().absolute().bottom(px(32.)).right(px(tv::PAD)).text_size(px(13.)).text_color(rgba(0xffffff66)).child("Directorio de emisoras: radio-browser.info"))
            .when_some(self.msg.clone(), |d, (t, _)| d.child(tv::toast(t)))
    }
}

fn main() { run_app_as("Radio", 1920., 1080., Some("buzz-tv-radio".into()), |w, cx| Radio::new(w, cx)); }

//! Base de las apps de vídeo por internet del modo TV (YouTube, Twitch): filas de tarjetas, búsqueda con el teclado en pantalla,
//! canales guardados y reproducción en buzz-tv-player. Cada servicio solo dice qué filas tiene y cómo se cargan.
use crate::{pic, run_app_as, theme, tv::{self, Art, Card, OkKey, Osk, OskEv}};
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, FontWeight, KeyDownEvent, RenderImage, SharedString, Window};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::Arc, time::{Duration, Instant}};

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind { #[default] Video, Live, Page, Search }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chan { pub id: String, pub name: String }
/// Una tarjeta. `id`: el del vídeo o el directo; en las páginas (categorías, canales), la consulta que las abre
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item { pub id: String, pub title: String, pub sub: String, pub thumb: String, #[serde(default)] pub badge: String, #[serde(default)] pub kind: Kind, #[serde(default)] pub chan: Option<Chan> }

pub trait Service: Send + Sync + 'static {
    const APP: &'static str; const NAME: &'static str; const ICON: &'static str; const COLOR: u32; const ASK: &'static str;
    /// Filas de la portada: título y consulta
    fn home() -> Vec<(&'static str, &'static str)>;
    /// Filas al buscar un texto
    fn search(q: &str) -> Vec<(String, String)>;
    fn load(q: &str, saved: &[Chan]) -> Result<Vec<Item>, String>;
    fn open(i: &Item) -> Result<tv::Clip, String>;
    /// Cada cuánto se vuelven a pedir las filas (los directos cambian)
    const REFRESH: u64;
}

pub fn agent(name: &str) -> ureq::Agent { ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(true).user_agent(name).build().into() }
/// El motivo de un fallo de red, para enseñarlo en la tele
pub fn why(e: ureq::Error) -> String { match e { ureq::Error::StatusCode(c) => format!("El servicio ha respondido con el error {c}"), _ => "No hay conexión con el servicio".into() } }

#[derive(Default, Serialize, Deserialize)]
struct Store { #[serde(default)] saved: Vec<Chan>, #[serde(default)] seen: Vec<Item> }
fn file<S: Service>() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-tv").join(format!("{}.json", S::APP.trim_start_matches("buzz-tv-"))) }

struct Row { title: String, q: String, items: Vec<Item>, state: Option<Result<(), String>> }
struct Page { title: String, rows: Vec<Row>, row: usize, col: Vec<usize>, at: Instant }

pub struct App<S: Service> {
    focus: gpui::FocusHandle, ok: OkKey, pages: Vec<Page>, store: Store, osk: Option<Osk>, last: String, opening: bool,
    pics: HashMap<String, Option<Arc<RenderImage>>>, asked: HashSet<String>, msg: Option<(SharedString, Instant)>, _s: std::marker::PhantomData<S>,
}

impl<S: Service> App<S> {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let store: Store = std::fs::read(file::<S>()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let mut s = App { focus: cx.focus_handle(), ok: Default::default(), pages: vec![], store, osk: None, last: String::new(), opening: false, pics: HashMap::new(), asked: HashSet::new(), msg: None, _s: Default::default() };
        let mut rows = vec![("".to_string(), "acciones".to_string())]; rows.extend(S::home().into_iter().map(|(a, b)| (a.to_string(), b.to_string())));
        s.push(S::NAME.into(), rows, cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |s, cx| {
                if s.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { s.msg = None; }
                if s.pages.last().is_some_and(|p| p.at.elapsed().as_secs() >= S::REFRESH) { let n = s.pages.len() - 1; s.pages[n].at = Instant::now(); s.fetch(n, cx); }
                cx.notify();
            }).is_err() { break; }
        }).detach();
        s.focus.focus(w, cx); s
    }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }
    fn save(&self) { let p = file::<S>(); let _ = std::fs::create_dir_all(p.parent().unwrap()); if let Ok(d) = serde_json::to_vec_pretty(&self.store) { let t = p.with_extension("tmp"); if std::fs::write(&t, d).is_ok() { let _ = std::fs::rename(t, p); } } }

    fn push(&mut self, title: String, rows: Vec<(String, String)>, cx: &mut Context<Self>) {
        let n = rows.len();
        self.pages.push(Page { title, rows: rows.into_iter().map(|(title, q)| Row { title, q, items: vec![], state: None }).collect(), row: 0, col: vec![0; n], at: Instant::now() });
        self.fetch(self.pages.len() - 1, cx);
    }
    /// Pide todas las filas de una página a la vez; las que tardan no frenan a las demás
    fn fetch(&mut self, page: usize, cx: &mut Context<Self>) {
        let title = self.pages[page].title.clone();
        for r in 0..self.pages[page].rows.len() {
            let q = self.pages[page].rows[r].q.clone();
            match q.as_str() {
                "acciones" => { let row = &mut self.pages[page].rows[r]; row.items = vec![Item { title: "Buscar".into(), sub: S::ASK.into(), kind: Kind::Search, ..Default::default() }]; row.state = Some(Ok(())); continue; }
                "seguir" => { let v: Vec<Item> = tv::place_list().into_iter().filter_map(|(at, k)| { let id = k.strip_prefix(&format!("{}:", S::APP))?.to_string(); let mut i = self.store.seen.iter().find(|i| i.id == id)?.clone(); i.sub = format!("Desde el minuto {}", tv::mmss(at)); Some(i) }).take(15).collect(); let row = &mut self.pages[page].rows[r]; row.items = v; row.state = Some(Ok(())); continue; }
                _ => {}
            }
            let (saved, t2) = (self.store.saved.clone(), title.clone());
            let job = cx.background_executor().spawn(async move { S::load(&q, &saved) });
            cx.spawn(async move |this, cx| { let v = job.await; let _ = this.update(cx, |s, cx| {
                let Some(p) = s.pages.get_mut(page).filter(|p| p.title == t2) else { return };
                match v { Ok(mut v) => { for i in &mut v { i.title = clean(&i.title); i.sub = clean(&i.sub); } p.rows[r].items = v; p.rows[r].state = Some(Ok(())); p.col[r] = p.col[r].min(p.rows[r].items.len().saturating_sub(1)); } Err(e) => p.rows[r].state = Some(Err(e)) }
                // en los resultados no hay fila de arriba: el foco va a la primera que tenga algo
                if p.rows[p.row].items.is_empty() { if let Some(i) = p.rows.iter().position(|r| !r.items.is_empty()) { p.row = i; } }
                cx.notify(); }); }).detach();
        }
    }
    fn pic(&mut self, url: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if !url.starts_with("https://") { return None; }
        if let Some(p) = self.pics.get(url) { return p.clone(); }
        if !self.asked.insert(url.to_string()) { return None; }
        let (u, k) = (url.to_string(), url.to_string());
        let job = cx.background_executor().spawn(async move { let d = agent("BuzzOS-TV/0.1").get(&u).call().ok()?.body_mut().with_config().limit(4 << 20).read_to_vec().ok()?; std::panic::catch_unwind(|| pic::small(&d, 360)).ok().flatten() });
        cx.spawn(async move |this, cx| { let p = job.await; let _ = this.update(cx, |s, cx| { s.pics.insert(k, p); cx.notify(); }); }).detach();
        None
    }
    fn cur(&self) -> Option<Item> { let p = self.pages.last()?; p.rows.get(p.row)?.items.get(p.col[p.row]).cloned() }

    fn act(&mut self, i: Item, cx: &mut Context<Self>) {
        match i.kind {
            Kind::Search => self.osk = Some(Osk::new(&self.last, false)),
            Kind::Page => self.push(i.title.clone(), vec![(i.title, i.id)], cx),
            _ => {
                if self.opening { return; } self.opening = true; self.say(format!("Abriendo {}…", i.title));
                let i2 = i.clone(); let job = cx.background_executor().spawn(async move { S::open(&i2) });
                cx.spawn(async move |this, cx| { let r = job.await; let _ = this.update(cx, |s, cx| { s.opening = false; match r {
                    Ok(mut c) => { s.msg = None; if i.kind == Kind::Video { c.key = format!("{}:{}", S::APP, i.id); s.store.seen.retain(|x| x.id != i.id); s.store.seen.insert(0, i); s.store.seen.truncate(100); s.save(); }
                        tv::play(&tv::Play { clips: vec![c], ..Default::default() }); }
                    Err(e) => s.say(e) } cx.notify(); }); }).detach();
            }
        }
    }
    fn mark(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.cur().and_then(|i| i.chan) else { return };
        if let Some(p) = self.store.saved.iter().position(|x| x.id == c.id) { self.store.saved.remove(p); self.say(format!("{} ya no está en tus canales", c.name)); } else { self.say(format!("{} guardado en tus canales", c.name)); self.store.saved.insert(0, c); }
        self.save(); self.fetch(0, cx);
    }
    fn key(&mut self, k: &str, ch: Option<&str>, cx: &mut Context<Self>) {
        if let Some(mut o) = self.osk.take() {
            match o.key(if k == "hold" { "enter" } else { k }, ch) { OskEv::None => self.osk = Some(o), OskEv::Cancel => {}
                OskEv::Done => { let q = o.text.trim().to_string(); if !q.is_empty() { self.last = q.clone(); self.push(format!("«{q}»"), S::search(&q), cx); } } }
            return;
        }
        let Some(p) = self.pages.last_mut() else { return };
        let len = p.rows[p.row].items.len();
        match k {
            "up" => if let Some(i) = (0..p.row).rev().find(|i| !p.rows[*i].items.is_empty()) { p.row = i; },
            "down" => if let Some(i) = (p.row + 1..p.rows.len()).find(|i| !p.rows[*i].items.is_empty()) { p.row = i; },
            "left" => p.col[p.row] = p.col[p.row].saturating_sub(1), "right" => if p.col[p.row] + 1 < len { p.col[p.row] += 1; },
            "escape" | "backspace" => if self.pages.len() > 1 { self.pages.pop(); self.fetch(self.pages.len() - 1, cx); } else { std::process::exit(0); },
            "hold" => if self.cur().is_some_and(|i| i.chan.is_some()) { self.mark(cx) } else if let Some(i) = self.cur() { self.act(i, cx) },
            "enter" | "space" => if let Some(i) = self.cur() { self.act(i, cx) },
            _ => {}
        }
    }
}

impl<S: Service> Render for App<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        let vw = f32::from(window.viewport_size().width);
        let (w, h, gap) = (340., 191., 24.);
        let fit = ((vw - 2. * tv::PAD) / (w + gap)).floor().max(1.) as usize;
        let n = self.pages.len() - 1; let sel = self.pages[n].row; let title = self.pages[n].title.clone();
        let saved: HashSet<String> = self.store.saved.iter().map(|c| c.id.clone()).collect();
        // las filas vacías solo se ven si han fallado
        let rows: Vec<(usize, String, Vec<Item>, usize, Option<String>)> = self.pages[n].rows.iter().enumerate().filter(|(_, r)| !r.items.is_empty() || matches!(r.state, Some(Err(_)))).map(|(i, r)| (i, r.title.clone(), r.items.clone(), self.pages[n].col[i], r.state.as_ref().and_then(|s| s.as_ref().err().cloned()))).collect();
        let busy = self.pages[n].rows.iter().any(|r| r.state.is_none());
        let skip = rows.iter().position(|r| r.0 == sel).unwrap_or(0).saturating_sub(1);
        let empty = rows.iter().all(|r| r.2.is_empty() || r.0 == 0 && n == 0);
        let views: Vec<AnyElement> = rows.into_iter().skip(skip).take(5).map(|(r, title, items, col, err)| {
            let start = col.saturating_sub(fit.saturating_sub(2));
            let search = items.first().is_some_and(|i| i.kind == Kind::Search);
            let cards: Vec<AnyElement> = items.iter().enumerate().skip(start).take(fit + 1).map(|(i, it)| {
                let on = r == sel && i == col; let it2 = it.clone();
                let click = cx.listener(move |s: &mut Self, _: &gpui::ClickEvent, _, cx| { let p = s.pages.last_mut().unwrap(); p.row = r; p.col[r] = i; s.act(it2.clone(), cx); cx.notify(); });
                if search { return div().w(px(620.)).child(tv::row(("b", i), "search", it.title.clone(), it.sub.clone(), "", on).on_click(click)).into_any_element(); }
                let art = self.pic(&it.thumb, cx).map(Art::Pic).unwrap_or(Art::Glyph(S::ICON));
                let star = it.chan.as_ref().is_some_and(|c| saved.contains(&c.id));
                div().relative().flex_none().child(tv::card(("c", r * 1000 + i), &Card::new(it.title.clone(), if star { format!("★ {}", it.sub) } else { it.sub.clone() }, art, S::COLOR), on, w, h).on_click(click))
                    .when(!it.badge.is_empty(), |d| d.child(div().absolute().top(px(h - 36.)).right(px(10.)).px_2().py(px(2.)).rounded(px(5.)).bg(if it.kind == Kind::Live { rgba(0xc62828f0) } else { rgba(0x000000c0) }).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(it.badge.clone()))).into_any_element()
            }).collect();
            div().flex().flex_col().gap_3().px(px(tv::PAD))
                .when(!title.is_empty(), |d| d.child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(if r == sel { theme::text() } else { rgba(0xffffffaa) }).child(title)))
                .when_some(err.filter(|_| items.is_empty()), |d, e| d.child(div().text_size(px(18.)).text_color(rgb(0xffb454)).child(e)))
                .child(div().flex().gap(px(gap)).children(cards)).into_any_element()
        }).collect();
        let hold = self.cur().and_then(|i| i.chan).map(|c| if saved.contains(&c.id) { "quitar de tus canales" } else { "guardar el canal" });
        let mut keys = vec![("← → ↑ ↓", "moverse"), ("OK", "abrir")]; if let Some(h) = hold { keys.push(("Mantén OK", h)); } keys.push(("Atrás", if n > 0 { "volver" } else { "salir" }));
        if self.osk.is_some() { keys = vec![("← → ↑ ↓", "moverse"), ("OK", "escribir"), ("Atrás", "cancelar")]; }
        tv::backdrop().track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| { if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k, ev.keystroke.key_char.as_deref(), cx); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, _, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter", None, cx); cx.notify(); }))
            .child(tv::header(S::ICON, title, if busy { "Cargando…" } else { "App no oficial" }))
            .child(div().flex_1().min_h_0().overflow_hidden().flex().flex_col().gap(px(28.)).children(views)
                .when(empty && !busy, |d| d.child(div().px(px(tv::PAD)).pt(px(60.)).text_size(px(24.)).text_color(rgba(0xffffffaa)).child("No se ha encontrado nada"))))
            .child(tv::hints(&keys))
            .when_some(self.osk.as_ref(), |d, o| d.child(tv::dialog(o.view(S::ASK))))
            .when_some(self.msg.clone(), |d, (t, _)| d.child(tv::toast(t)))
    }
}

/// Los títulos traen emojis y la tele no tiene letra para dibujarlos: sin esto salen cuadraditos
pub fn clean(t: &str) -> String {
    let s: String = t.chars().filter(|c| !matches!(*c as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf | 0x2b00..=0x2bff | 0xfe00..=0xfe0f | 0x200d | 0x20e3 | 0xe0000..=0xe007f)).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn run<S: Service>() { run_app_as(S::NAME, 1920., 1080., Some(S::APP.into()), |w, cx| App::<S>::new(w, cx)); }

/// Calidad que la Raspberry Pi mueve bien: hasta 1080p a 30 imágenes, o 720p si va a 60. None: demasiado
pub fn rank(h: u64, fps: u64) -> Option<u64> { if h > 1080 || (h > 720 && fps > 31) { None } else { Some(h * 100 + fps) } }

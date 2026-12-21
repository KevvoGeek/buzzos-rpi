//! Piezas comunes de las apps del modo TV de BuzzOS (pantalla grande, a 3 metros, con mando o teclado):
//! fondo, cabecera con la hora, tarjetas con foco, cuadrícula y lista navegables con las flechas, pie con las teclas
//! y un teclado en pantalla para escribir con el mando. Mismo diseño Fluent que el escritorio, más grande.
use crate::{fluent::glyph, theme};
use gpui::{div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, AnyElement, Div, FontWeight, ObjectFit, RenderImage, SharedString, Stateful};
use std::{path::PathBuf, sync::Arc};

/// Margen lateral de todas las pantallas (zona segura de la tele)
pub const PAD: f32 = 80.;

/// Icono propio de BuzzOS TV (assets/tv-icons); si falta el archivo, un dibujo de línea
pub fn icon(name: &str, or: &'static str) -> Art {
    let d = std::env::var("BUZZ_TV_ICONS").unwrap_or_else(|_| "/usr/share/buzzos/icons".into());
    let p = PathBuf::from(d).join(format!("{name}.svg"));
    if p.is_file() { Art::Icon(p) } else { Art::Glyph(or) }
}

#[derive(Clone)]
pub enum Art { Icon(PathBuf), Glyph(&'static str), Pic(Arc<RenderImage>) }

#[derive(Clone)]
pub struct Card { pub title: String, pub sub: String, pub art: Art, pub color: u32 }
impl Card {
    pub fn new(title: impl Into<String>, sub: impl Into<String>, art: Art, color: u32) -> Self { Card { title: title.into(), sub: sub.into(), art, color } }
}

/// Fondo de todas las pantallas: el color de acento, muy oscuro
pub fn backdrop() -> Div {
    div().size_full().relative().flex().flex_col().font_family(theme::FONT).text_color(theme::text())
        .bg(linear_gradient(160., linear_color_stop(rgb(theme::mix(theme::accent_hex(), 0x0a0a14, 0.78)), 0.), linear_color_stop(rgb(0x0b0b10), 1.)))
}

/// «20:45» y «lunes 21 de diciembre»
pub fn now() -> (String, String) {
    use chrono::{Datelike, Timelike};
    let n = chrono::Local::now();
    const D: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
    const M: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
    (format!("{:02}:{:02}", n.hour(), n.minute()), format!("{} {} de {}", D[n.weekday().num_days_from_monday() as usize], n.day(), M[n.month0() as usize]))
}

/// Título de la pantalla a la izquierda y la hora a la derecha
pub fn header(icon: &'static str, title: impl Into<SharedString>, sub: impl Into<SharedString>) -> Div {
    let (clock, _) = now();
    div().flex().items_end().px(px(PAD)).pt(px(48.)).pb(px(28.))
        .child(div().flex().flex_col().gap_1().flex_1().min_w_0()
            .child(div().flex().items_center().gap_3().child(glyph(icon, 34.).text_color(theme::accent()))
                .child(div().text_size(px(36.)).font_weight(FontWeight::SEMIBOLD).child(title.into())))
            .child(div().text_size(px(18.)).text_color(rgba(0xffffffaa)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(sub.into())))
        .child(div().text_size(px(40.)).font_weight(FontWeight::LIGHT).child(clock))
}

/// El botón OK del mando (Intro): una pulsación corta actúa al soltar («enter»); mantenerlo pulsado es otra orden («hold»)
#[derive(Default)]
pub struct OkKey(Option<std::time::Instant>);
impl OkKey {
    /// Tecla pulsada o repetida: devuelve la orden que hay que atender ya, si la hay
    pub fn down<'a>(&mut self, k: &'a str, held: bool) -> Option<&'a str> {
        if k != "enter" { return Some(k); }
        if !held { self.0 = Some(std::time::Instant::now()); return None; }
        if self.0.is_some_and(|t| t.elapsed().as_millis() >= 600) { self.0 = None; return Some("hold"); }
        None
    }
    /// Tecla soltada: true si era un OK corto (se pulsó en esta app y no se llegó a mantener)
    pub fn up(&mut self, k: &str) -> bool { k == "enter" && self.0.take().is_some() }
}

/// Pie con los botones del mando que sirven en esta pantalla
pub fn hints(keys: &[(&str, &str)]) -> Div {
    div().flex().gap_6().px(px(PAD)).pb(px(32.)).pt_3().text_size(px(15.)).text_color(rgba(0xffffff88))
        .children(keys.iter().map(|(k, v)| div().flex().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgba(0xffffffcc)).child(k.to_string())).child(v.to_string())))
}

fn art(a: &Art, size: f32) -> AnyElement {
    match a {
        Art::Pic(i) => gpui::img(i.clone()).size_full().object_fit(ObjectFit::Cover).into_any_element(),
        Art::Icon(p) => gpui::img(p.clone()).size(px(size)).flex_none().into_any_element(),
        Art::Glyph(g) => glyph(g, size * 0.75).text_color(rgb(0xffffff)).into_any_element(),
    }
}

/// Tarjeta: imagen o icono arriba (fondo de color) y el título debajo; con foco, borde de acento y sombra
pub fn card(id: impl Into<gpui::ElementId>, c: &Card, on: bool, w: f32, h: f32) -> Stateful<Div> {
    div().id(id).flex_none().w(px(w)).flex().flex_col().gap_2().cursor_pointer()
        .child(div().w_full().h(px(h)).rounded(px(14.)).overflow_hidden().flex().items_center().justify_center()
            .bg(linear_gradient(150., linear_color_stop(rgb(theme::mix(c.color, 0xffffff, 0.08)), 0.), linear_color_stop(rgb(theme::mix(c.color, 0x000000, 0.35)), 1.)))
            .border_3().border_color(if on { theme::accent() } else { rgba(0xffffff14) })
            .when(on, |d| d.shadow_lg())
            .child(art(&c.art, match c.art { Art::Pic(_) => h, Art::Icon(_) => (h * 0.66).min(150.), Art::Glyph(_) => (h * 0.42).min(88.) })))
        .child(div().px_1().text_size(px(19.)).font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .text_color(if on { theme::text() } else { rgba(0xffffffcc) }).overflow_hidden().whitespace_nowrap().text_ellipsis().child(c.title.clone()))
        .when(!c.sub.is_empty(), |d| d.child(div().px_1().text_size(px(15.)).text_color(rgba(0xffffff88)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(c.sub.clone())))
}

/// Columnas que caben a lo ancho
pub fn cols(view_w: f32, card_w: f32, gap: f32) -> usize { (((view_w - 2. * PAD + gap) / (card_w + gap)).floor() as usize).max(1) }

/// Flechas en una cuadrícula de `n` elementos y `cols` columnas. None: se sale por arriba (vuelve a la fila de encima)
pub fn grid_key(k: &str, sel: usize, n: usize, cols: usize) -> Option<usize> {
    if n == 0 { return Some(0); }
    Some(match k {
        "left" => sel.saturating_sub(1),
        "right" => (sel + 1).min(n - 1),
        "up" => { if sel < cols { return None; } sel - cols }
        "down" => if sel + cols < n { sel + cols } else if sel / cols < (n - 1) / cols { n - 1 } else { sel },
        _ => sel,
    })
}

/// Cuadrícula de tarjetas que se desplaza para que la elegida quede siempre a la vista
pub fn grid(ids: &'static str, cards: &[Card], sel: usize, cols: usize, w: f32, h: f32, view_h: f32, on_click: impl Fn(usize) -> Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>) -> Div {
    let gap = 28.;
    let row_h = h + 74. + gap;
    let fit = ((view_h / row_h).floor() as usize).max(1);
    let row = sel / cols.max(1);
    let top = row.saturating_sub(fit.saturating_sub(1));
    let rows = cards.chunks(cols.max(1)).enumerate().skip(top).take(fit + 1);
    div().flex_1().min_h_0().overflow_hidden().px(px(PAD)).flex().flex_col().gap(px(gap))
        .children(rows.map(|(r, ch)| div().flex().gap(px(gap)).children(ch.iter().enumerate().map(|(j, c)| {
            let i = r * cols + j;
            let f = on_click(i);
            card((ids, i), c, i == sel, w, h).on_click(move |e, w, cx| f(e, w, cx))
        }))))
}

/// Fila de una lista (ajustes, emisoras, canales): icono, texto, detalle y valor a la derecha
pub fn row(id: impl Into<gpui::ElementId>, icon: &'static str, title: impl Into<SharedString>, sub: impl Into<SharedString>, value: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let sub: SharedString = sub.into();
    div().id(id).w_full().h(px(84.)).flex_none().px_6().flex().items_center().gap_5().rounded(px(12.)).cursor_pointer()
        .bg(if on { rgba(0xffffff1f) } else { rgba(0xffffff08) })
        .border_2().border_color(if on { theme::accent() } else { rgba(0x00000000) })
        .child(glyph(icon, 30.).text_color(if on { theme::accent() } else { rgba(0xffffffcc) }))
        .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
            .child(div().text_size(px(22.)).font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title.into()))
            .when(!sub.is_empty(), |d| d.child(div().text_size(px(16.)).text_color(rgba(0xffffff99)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(sub))))
        .child(div().text_size(px(20.)).text_color(rgba(0xffffffcc)).child(value.into()))
}

/// Lista vertical con desplazamiento
pub fn list(rows: Vec<AnyElement>, sel: usize, view_h: f32) -> Div {
    let fit = ((view_h / 96.).floor() as usize).max(1);
    let top = sel.saturating_sub(fit.saturating_sub(2));
    div().flex_1().min_h_0().overflow_hidden().px(px(PAD)).flex().flex_col().gap_3().children(rows.into_iter().skip(top).take(fit + 1))
}

/// Mensaje que se ve unos segundos arriba
pub fn toast(t: impl Into<SharedString>) -> Div {
    div().absolute().top(px(28.)).left_0().right_0().flex().justify_center()
        .child(div().px_6().py_3().rounded(px(10.)).bg(rgba(0x202028f0)).border_1().border_color(rgba(0xffffff22)).text_size(px(19.)).child(t.into()))
}

/// Ventana en el centro de la pantalla, por encima de todo
pub fn dialog(body: impl IntoElement) -> Div {
    div().absolute().top_0().left_0().size_full().bg(rgba(0x000000b8)).flex().items_center().justify_center()
        .child(div().max_w(px(1100.)).p(px(40.)).rounded(px(18.)).bg(rgb(0x1c1c22)).border_1().border_color(rgba(0xffffff22)).shadow_lg().flex().flex_col().gap_5().child(body))
}

// ------------------------------------------------------------------ teclado en pantalla

const KEYS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjklñ", "zxcvbnm-_."];
const SPECIAL: [&str; 4] = ["Mayús", "Espacio", "Borrar", "Aceptar"];

/// Teclado para escribir con el mando (las flechas eligen, Intro pulsa). Con un teclado de verdad se escribe directamente.
#[derive(Clone, Default)]
pub struct Osk { pub text: String, pub secret: bool, pub row: usize, pub col: usize, pub shift: bool }
pub enum OskEv { None, Done, Cancel }
impl Osk {
    pub fn new(text: &str, secret: bool) -> Self { Osk { text: text.into(), secret, row: 1, ..Default::default() } }
    fn width(r: usize) -> usize { if r < 4 { 10 } else { 4 } }
    pub fn key(&mut self, k: &str, ch: Option<&str>) -> OskEv {
        match k {
            "escape" => return OskEv::Cancel,
            "left" => self.col = self.col.saturating_sub(1),
            "right" => self.col = (self.col + 1).min(Self::width(self.row) - 1),
            "up" => if self.row > 0 { if self.row == 4 { self.col = (self.col * 10 / 4).min(9); } self.row -= 1; },
            "down" => if self.row < 4 { self.row += 1; if self.row == 4 { self.col = (self.col * 4 / 10).min(3); } },
            "backspace" => { self.text.pop(); }
            "enter" => {
                if self.row == 4 { match self.col { 0 => self.shift = !self.shift, 1 => self.text.push(' '), 2 => { self.text.pop(); } _ => return OskEv::Done } }
                else if let Some(c) = KEYS[self.row].chars().nth(self.col) { self.text.extend(if self.shift { c.to_uppercase().collect::<Vec<_>>() } else { vec![c] }); }
            }
            // con un teclado de verdad, Intro acepta: el foco pasa a «Aceptar»
            _ => if let Some(c) = ch.filter(|c| !c.is_empty() && !c.chars().any(char::is_control)) { if self.text.chars().count() < 63 { self.text.push_str(c); } self.row = 4; self.col = 3; },
        }
        OskEv::None
    }
    pub fn view(&self, label: &str) -> Div {
        let shown = if self.secret { "•".repeat(self.text.chars().count()) } else { self.text.clone() };
        let key = |t: String, on: bool, w: f32| div().w(px(w)).h(px(64.)).rounded(px(10.)).flex().items_center().justify_center().text_size(px(24.))
            .bg(if on { theme::accent() } else { rgba(0xffffff14) }).text_color(if on { theme::on_accent() } else { theme::text() }).child(t);
        div().flex().flex_col().gap_4()
            .child(div().text_size(px(22.)).child(label.to_string()))
            .child(div().h(px(64.)).px_5().rounded(px(10.)).bg(rgba(0x00000066)).border_2().border_color(theme::accent()).flex().items_center().text_size(px(26.)).child(format!("{shown}▏")))
            .children((0..4).map(|r| div().flex().gap_2().children(KEYS[r].chars().enumerate().map(move |(c, k)| key(if self.shift { k.to_uppercase().collect() } else { k.to_string() }, self.row == r && self.col == c, 86.)))))
            .child(div().flex().gap_2().children(SPECIAL.iter().enumerate().map(|(c, k)| key(if c == 0 && self.shift { "MAYÚS".into() } else { k.to_string() }, self.row == 4 && self.col == c, 211.))))
    }
}

/// Lanza un programa sin esperarlo
pub fn spawn(cmd: &str) { let _ = std::process::Command::new("sh").arg("-c").arg(format!("exec {cmd}")).stdin(std::process::Stdio::null()).spawn(); }

// ------------------------------------------------------------------ reproducción compartida entre las apps de la tele

/// Un vídeo o un directo. `key`: con qué nombre se recuerda por dónde iba (la ruta, si es un archivo)
#[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Clip { pub title: String, #[serde(default)] pub sub: String, pub url: String, #[serde(default)] pub audio: Option<String>, #[serde(default)] pub agent: Option<String>, #[serde(default)] pub live: bool, #[serde(default)] pub key: String, #[serde(default)] pub subs: Option<String> }
/// Canal de TDT, tal como está en canales.conf
#[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Channel { pub name: String, pub radio: bool, pub t2: bool }
/// Lo que se le pide a buzz-tv-player: una lista de vídeos o la TDT (si hay canales), empezando por `at`
#[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Play { #[serde(default)] pub clips: Vec<Clip>, #[serde(default)] pub channels: Vec<Channel>, pub at: usize }

fn runtime(f: &str) -> PathBuf { PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join(f) }
fn put(f: &str, d: &[u8]) { let (p, t) = (runtime(f), runtime(&format!("{f}.{}", std::process::id()))); if std::fs::write(&t, d).is_ok() { let _ = std::fs::rename(t, p); } }
pub fn play_file() -> PathBuf { runtime("buzz-tv-play.json") }
/// Todo el vídeo de la tele se ve en buzz-tv-player: así puede quedarse en una esquina mientras se usa otra app
pub fn play(p: &Play) { if let Ok(d) = serde_json::to_vec(p) { put("buzz-tv-play.json", &d); crate::tell_shell("tv-app buzz-tv-player"); } }

/// El sonido es de una sola app: la última que empieza. Las demás lo miran y se pausan
pub fn audio_take(app: &str) { put("buzz-tv-audio", app.as_bytes()); }
pub fn audio_mine(app: &str) -> bool { std::fs::read_to_string(runtime("buzz-tv-audio")).map_or(true, |t| t.is_empty() || t == app) }

/// Lo que suena o se ve en segundo plano, para enseñarlo en la portada
#[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Now { pub app: String, pub pid: u32, pub title: String, pub sub: String }
pub fn now_set(app: &str, v: Option<(&str, &str)>) {
    let f = format!("buzz-tv-now-{app}");
    match v { Some((t, s)) => if let Ok(d) = serde_json::to_vec(&Now { app: app.into(), pid: std::process::id(), title: t.into(), sub: s.into() }) { put(&f, &d); }, None => { let _ = std::fs::remove_file(runtime(&f)); } }
}
pub fn now_get(app: &str) -> Option<Now> {
    let n: Now = serde_json::from_slice(&std::fs::read(runtime(&format!("buzz-tv-now-{app}"))).ok()?).ok()?;
    // si la app se cerró de golpe, su nota ya no vale
    std::fs::read_to_string(format!("/proc/{}/comm", n.pid)).ok().filter(|c| c.trim_end().starts_with("buzz-tv")).map(|_| n)
}

// dónde se quedó cada vídeo: el mismo archivo que la app Vídeos del escritorio
fn places() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/buzz-video/posiciones") }
pub fn place_list() -> Vec<(f64, String)> { std::fs::read_to_string(places()).unwrap_or_default().lines().filter_map(|l| l.split_once('\t')).filter_map(|(a, b)| Some((a.parse().ok()?, b.to_string()))).collect() }
pub fn place(k: &str) -> f64 { place_list().into_iter().find(|x| x.1 == k).map_or(0.0, |x| x.0) }
pub fn set_place(k: &str, at: f64) {
    if k.is_empty() { return; }
    let mut v: Vec<String> = place_list().into_iter().filter(|x| x.1 != k).map(|(a, b)| format!("{a:.1}\t{b}")).collect();
    if at > 0.0 && !k.contains('\n') { v.insert(0, format!("{at:.1}\t{k}")); }
    v.truncate(200); let _ = std::fs::create_dir_all(places().parent().unwrap());
    let tmp = places().with_extension("tmp"); if std::fs::write(&tmp, v.join("\n")).is_ok() { let _ = std::fs::rename(tmp, places()); }
}
pub fn mmss(s: f64) -> String { let s = s.max(0.0) as u64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }
/// Hay sintonizadores con dos frontends (la Astrometa: RTL2832 para la TDT y CXD2837ER, que añade DVB-T2):
/// la TDT normal va por el primero y DVB-T2 por el último
pub fn frontend(t2: bool) -> String { if !t2 { return "0".into(); } (0..4).rev().find(|n| std::path::Path::new(&format!("/dev/dvb/adapter0/frontend{n}")).exists()).unwrap_or(0).to_string() }

/// Volumen del modo TV (0..1), compartido por todas sus apps
pub fn volume() -> f32 { std::fs::read_to_string(vol_file()).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0.8f32).clamp(0., 1.) }
pub fn set_volume(v: f32) { let p = vol_file(); let _ = std::fs::create_dir_all(p.parent().unwrap()); let _ = std::fs::write(p, format!("{:.2}", v.clamp(0., 1.))); }
fn vol_file() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-tv/volumen") }

#[cfg(test)]
mod ok_tests {
    use super::OkKey;
    #[test]
    fn corto_y_largo() {
        let mut o = OkKey::default();
        assert_eq!(o.down("left", false), Some("left"));
        assert!(!o.up("enter"), "soltar un OK pulsado en otra app no hace nada");
        assert_eq!(o.down("enter", false), None); assert_eq!(o.down("enter", true), None); assert!(o.up("enter"));
        assert_eq!(o.down("enter", false), None); std::thread::sleep(std::time::Duration::from_millis(620));
        assert_eq!(o.down("enter", true), Some("hold")); assert_eq!(o.down("enter", true), None); assert!(!o.up("enter"));
    }
}

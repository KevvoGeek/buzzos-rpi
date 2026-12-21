//! Controles de estilo Fluent (Windows 11) para las apps de BuzzOS: navegación con marca de color,
//! barras de comandos, interruptores, casillas, tarjetas de ajustes, barras de aviso…
//! Los iconos de línea (assets/glyphs) son originales de BuzzOS y se tiñen con el color del texto.
use crate::{theme, SearchField};
use gpui::{div, prelude::*, px, rgb, rgba, svg, Div, FontWeight, Rgba, SharedString, Stateful, Window};
use std::borrow::Cow;

static GLYPHS: &[(&str, &[u8])] = &[
    ("pause", include_bytes!("../assets/glyphs/pause.svg")),
    ("next", include_bytes!("../assets/glyphs/next.svg")),
    ("prev", include_bytes!("../assets/glyphs/prev.svg")),
    ("shuffle", include_bytes!("../assets/glyphs/shuffle.svg")),
    ("repeat", include_bytes!("../assets/glyphs/repeat.svg")),
    ("repeat-one", include_bytes!("../assets/glyphs/repeat-one.svg")),
    ("rotate", include_bytes!("../assets/glyphs/rotate.svg")),
    ("zoom-in", include_bytes!("../assets/glyphs/zoom-in.svg")),
    ("zoom-out", include_bytes!("../assets/glyphs/zoom-out.svg")),
    ("fit", include_bytes!("../assets/glyphs/fit.svg")),
    ("fullscreen", include_bytes!("../assets/glyphs/fullscreen.svg")),
    ("slideshow", include_bytes!("../assets/glyphs/slideshow.svg")),
    ("captions", include_bytes!("../assets/glyphs/captions.svg")),
    ("skip-back", include_bytes!("../assets/glyphs/skip-back.svg")),
    ("skip-forward", include_bytes!("../assets/glyphs/skip-forward.svg")),
    ("undo", include_bytes!("../assets/glyphs/undo.svg")),
    ("eject", include_bytes!("../assets/glyphs/eject.svg")),
    ("terminal", include_bytes!("../assets/glyphs/terminal.svg")),
    ("win-min", include_bytes!("../assets/glyphs/win-min.svg")),
    ("win-max", include_bytes!("../assets/glyphs/win-max.svg")),
    ("win-restore", include_bytes!("../assets/glyphs/win-restore.svg")),
    ("apps", include_bytes!("../assets/glyphs/apps.svg")),
    ("link", include_bytes!("../assets/glyphs/link.svg")),
    ("save", include_bytes!("../assets/glyphs/save.svg")),
    ("wifi-1", include_bytes!("../assets/glyphs/wifi-1.svg")),
    ("wifi-2", include_bytes!("../assets/glyphs/wifi-2.svg")),
    ("wifi-3", include_bytes!("../assets/glyphs/wifi-3.svg")),
    ("wifi-4", include_bytes!("../assets/glyphs/wifi-4.svg")),
    ("wifi-off", include_bytes!("../assets/glyphs/wifi-off.svg")),
    ("ethernet", include_bytes!("../assets/glyphs/ethernet.svg")),
    ("volume", include_bytes!("../assets/glyphs/volume.svg")),
    ("mute", include_bytes!("../assets/glyphs/mute.svg")),
    ("mic", include_bytes!("../assets/glyphs/mic.svg")),
    ("sun", include_bytes!("../assets/glyphs/sun.svg")),
    ("moon", include_bytes!("../assets/glyphs/moon.svg")),
    ("battery", include_bytes!("../assets/glyphs/battery.svg")),
    ("broom", include_bytes!("../assets/glyphs/broom.svg")),
    ("snip-rect", include_bytes!("../assets/glyphs/snip-rect.svg")),
    ("snip-window", include_bytes!("../assets/glyphs/snip-window.svg")),
    ("snip-full", include_bytes!("../assets/glyphs/snip-full.svg")),
    ("select-all", include_bytes!("../assets/glyphs/select-all.svg")),
    ("back", include_bytes!("../assets/glyphs/back.svg")),
    ("check", include_bytes!("../assets/glyphs/check.svg")),
    ("chevron-down", include_bytes!("../assets/glyphs/chevron-down.svg")),
    ("chevron-left", include_bytes!("../assets/glyphs/chevron-left.svg")),
    ("chevron-right", include_bytes!("../assets/glyphs/chevron-right.svg")),
    ("clock", include_bytes!("../assets/glyphs/clock.svg")),
    ("close", include_bytes!("../assets/glyphs/close.svg")),
    ("computer", include_bytes!("../assets/glyphs/computer.svg")),
    ("copy", include_bytes!("../assets/glyphs/copy.svg")),
    ("cpu", include_bytes!("../assets/glyphs/cpu.svg")),
    ("pin", include_bytes!("../assets/glyphs/pin.svg")),
    ("calendar", include_bytes!("../assets/glyphs/calendar.svg")),
    ("bell", include_bytes!("../assets/glyphs/bell.svg")),
    ("timer", include_bytes!("../assets/glyphs/timer.svg")),
    ("bluetooth", include_bytes!("../assets/glyphs/bluetooth.svg")),
    ("printer", include_bytes!("../assets/glyphs/printer.svg")),
    ("record", include_bytes!("../assets/glyphs/record.svg")),
    ("key", include_bytes!("../assets/glyphs/key.svg")),
    ("usb", include_bytes!("../assets/glyphs/usb.svg")),
    ("cut", include_bytes!("../assets/glyphs/cut.svg")),
    ("delete", include_bytes!("../assets/glyphs/delete.svg")),
    ("desktop", include_bytes!("../assets/glyphs/desktop.svg")),
    ("document", include_bytes!("../assets/glyphs/document.svg")),
    ("download", include_bytes!("../assets/glyphs/download.svg")),
    ("end-task", include_bytes!("../assets/glyphs/end-task.svg")),
    ("eye", include_bytes!("../assets/glyphs/eye.svg")),
    ("folder", include_bytes!("../assets/glyphs/folder.svg")),
    ("forward", include_bytes!("../assets/glyphs/forward.svg")),
    ("globe", include_bytes!("../assets/glyphs/globe.svg")),
    ("home", include_bytes!("../assets/glyphs/home.svg")),
    ("info", include_bytes!("../assets/glyphs/info.svg")),
    ("keyboard", include_bytes!("../assets/glyphs/keyboard.svg")),
    ("library", include_bytes!("../assets/glyphs/library.svg")),
    ("shield", include_bytes!("../assets/glyphs/shield.svg")),
    ("lock", include_bytes!("../assets/glyphs/lock.svg")),
    ("memory", include_bytes!("../assets/glyphs/memory.svg")),
    ("menu", include_bytes!("../assets/glyphs/menu.svg")),
    ("more", include_bytes!("../assets/glyphs/more.svg")),
    ("music", include_bytes!("../assets/glyphs/music.svg")),
    ("network", include_bytes!("../assets/glyphs/network.svg")),
    ("package", include_bytes!("../assets/glyphs/package.svg")),
    ("palette", include_bytes!("../assets/glyphs/palette.svg")),
    ("paste", include_bytes!("../assets/glyphs/paste.svg")),
    ("performance", include_bytes!("../assets/glyphs/performance.svg")),
    ("person", include_bytes!("../assets/glyphs/person.svg")),
    ("picture", include_bytes!("../assets/glyphs/picture.svg")),
    ("play", include_bytes!("../assets/glyphs/play.svg")),
    ("plus", include_bytes!("../assets/glyphs/plus.svg")),
    ("power", include_bytes!("../assets/glyphs/power.svg")),
    ("processes", include_bytes!("../assets/glyphs/processes.svg")),
    ("refresh", include_bytes!("../assets/glyphs/refresh.svg")),
    ("rename", include_bytes!("../assets/glyphs/rename.svg")),
    ("restart", include_bytes!("../assets/glyphs/restart.svg")),
    ("run", include_bytes!("../assets/glyphs/run.svg")),
    ("search", include_bytes!("../assets/glyphs/search.svg")),
    ("services", include_bytes!("../assets/glyphs/services.svg")),
    ("settings", include_bytes!("../assets/glyphs/settings.svg")),
    ("sort", include_bytes!("../assets/glyphs/sort.svg")),
    ("star", include_bytes!("../assets/glyphs/star.svg")),
    ("stop", include_bytes!("../assets/glyphs/stop.svg")),
    ("storage", include_bytes!("../assets/glyphs/storage.svg")),
    ("system", include_bytes!("../assets/glyphs/system.svg")),
    ("taskbar", include_bytes!("../assets/glyphs/taskbar.svg")),
    ("update", include_bytes!("../assets/glyphs/update.svg")),
    ("up", include_bytes!("../assets/glyphs/up.svg")),
    ("user-add", include_bytes!("../assets/glyphs/user-add.svg")),
    ("video", include_bytes!("../assets/glyphs/video.svg")),
    ("view-grid", include_bytes!("../assets/glyphs/view-grid.svg")),
    ("view-list", include_bytes!("../assets/glyphs/view-list.svg")),
    ("cloud", include_bytes!("../assets/glyphs/cloud.svg")),
    ("cloud-sun", include_bytes!("../assets/glyphs/cloud-sun.svg")),
    ("rain", include_bytes!("../assets/glyphs/rain.svg")),
    ("snow", include_bytes!("../assets/glyphs/snow.svg")),
    ("storm", include_bytes!("../assets/glyphs/storm.svg")),
    ("fog", include_bytes!("../assets/glyphs/fog.svg")),
    ("radio", include_bytes!("../assets/glyphs/radio.svg")),
];

/// Fuente de recursos de GPUI con los iconos de línea incrustados (rutas «glyphs/NOMBRE.svg»)
pub struct Glyphs;
impl gpui::AssetSource for Glyphs {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_start_matches("glyphs/").trim_end_matches(".svg");
        Ok(GLYPHS.iter().find(|(n, _)| *n == name).map(|(_, b)| Cow::Borrowed(*b)))
    }
    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(GLYPHS.iter().map(|(n, _)| SharedString::from(format!("glyphs/{n}.svg"))).collect())
    }
}

// ---------------------------------------------------------------- colores Fluent (oscuro)
/// Velo para «hover» de controles sutiles
pub fn subtle() -> Rgba { rgba(0xffffff0f) }
pub fn subtle_strong() -> Rgba { rgba(0xffffff17) }
/// Trazo de separadores y bordes de controles
pub fn stroke() -> Rgba { rgba(0xffffff14) }
/// Fondo de tarjetas
pub fn card_bg() -> Rgba { rgb(0x2b2b2b) }
/// Capa del contenido (la zona derecha de Configuración o del Explorador)
pub fn layer() -> Rgba { rgb(0x272727) }
pub fn text2() -> Rgba { rgb(0xc5c5c5) }
pub fn text3() -> Rgba { rgb(0x9e9e9e) }

/// Icono de línea teñido
pub fn glyph(name: &str, size: f32) -> gpui::Svg {
    svg().path(SharedString::from(format!("glyphs/{name}.svg"))).size(px(size)).flex_none().text_color(theme::text())
}

/// Botón de la barra de comandos (icono y, si se da, texto)
pub fn command(id: impl Into<gpui::ElementId>, icon: &str, label: Option<&str>) -> Stateful<Div> {
    let d = div().id(id).h(px(32.)).flex().flex_none().items_center().gap_2().rounded(px(4.)).cursor_pointer().text_sm()
        .hover(|s| s.bg(subtle())).active(|s| s.bg(rgba(0xffffff0a)))
        .child(glyph(icon, 16.));
    match label { Some(l) => d.px(px(10.)).child(l.to_string()), None => d.w(px(36.)).justify_center() }
}

/// Separador vertical de la barra de comandos
pub fn vsep() -> Div { div().w(px(1.)).h(px(22.)).mx_1().bg(stroke()) }
/// Separador horizontal
pub fn hsep() -> Div { div().h(px(1.)).w_full().my_1().bg(stroke()) }

/// Elemento del panel de navegación: fondo suave y marca de color si está seleccionado
pub fn nav_item(id: impl Into<gpui::ElementId>, icon: impl IntoElement, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    div().id(id).relative().h(px(36.)).flex().flex_none().items_center().gap_3().px_3().rounded(px(4.)).cursor_pointer().text_sm()
        .when(selected, |d| d.bg(subtle()))
        .hover(|s| s.bg(subtle()))
        .when(selected, |d| d.child(div().absolute().left(px(0.)).top(px(10.)).w(px(3.)).h(px(16.)).rounded_full().bg(theme::accent())))
        .child(icon).map(|d| { let l: SharedString = label.into(); if l.is_empty() { d } else { d.child(l) } })
}

/// Interruptor (ToggleSwitch)
pub fn toggle(on: bool) -> Div {
    let d = div().w(px(40.)).h(px(20.)).flex_none().rounded_full().flex().items_center().px(px(4.));
    if on {
        d.bg(theme::accent()).justify_end().child(div().size(px(12.)).rounded_full().bg(rgb(0x000000)))
    } else {
        d.border_1().border_color(text2()).bg(rgba(0x0000001a)).child(div().size(px(12.)).rounded_full().bg(text2()))
    }
}

/// Casilla (CheckBox)
pub fn checkbox(on: bool) -> Div {
    let d = div().size(px(20.)).flex_none().rounded(px(4.)).flex().items_center().justify_center();
    if on { d.bg(theme::accent()).child(glyph("check", 14.).text_color(rgb(0x000000))) }
    else { d.border_1().border_color(text3()).bg(rgba(0x0000001a)) }
}

/// Botón de opción (RadioButton)
pub fn radio(on: bool) -> Div {
    let d = div().size(px(20.)).flex_none().rounded_full().flex().items_center().justify_center();
    if on { d.bg(theme::accent()).child(div().size(px(8.)).rounded_full().bg(rgb(0x000000))) }
    else { d.border_1().border_color(text3()).bg(rgba(0x0000001a)) }
}

/// Tarjeta (fondo de capa, esquinas de 4 px y borde muy suave)
pub fn card() -> Div {
    div().flex().flex_col().rounded(px(4.)).bg(card_bg()).border_1().border_color(rgba(0x0000004d))
}

/// Fila de Configuración: icono, título, descripción y control a la derecha
pub fn setting_row(icon: &str, title: impl Into<SharedString>, desc: Option<String>, control: impl IntoElement) -> Div {
    card().flex_row().items_center().gap_4().px_4().py_3().min_h(px(68.))
        .child(glyph(icon, 20.))
        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(2.))
            .child(div().text_sm().child(title.into()))
            .when_some(desc, |d, t| d.child(div().text_xs().text_color(text2()).child(t))))
        .child(control)
}

/// Título de página con migas: «Sistema › Información»
pub fn page_title(parts: &[&str]) -> Div {
    let n = parts.len();
    div().flex().items_center().gap_3().mb_5().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD)
        .children(parts.iter().enumerate().map(move |(i, p)| {
            let last = i + 1 == n;
            div().flex().items_center().gap_3()
                .child(div().text_color(if last { theme::text() } else { text2() }).child(p.to_string()))
                .when(!last, |d| d.child(glyph("chevron-right", 18.).text_color(text2())))
        }))
}

/// Título de una sección dentro de una página
pub fn section(t: impl Into<SharedString>) -> Div {
    div().text_sm().font_weight(FontWeight::SEMIBOLD).mt_5().mb_2().child(t.into())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Severity { Info, Success, Error }

/// Barra de aviso (InfoBar)
pub fn info_bar(kind: Severity, text: impl Into<SharedString>) -> Div {
    let (bg, dot, icon) = match kind {
        Severity::Success => (rgb(0x393d1b), rgb(0x6ccb5f), "check"),
        Severity::Error => (rgb(0x442726), rgb(0xff99a4), "close"),
        Severity::Info => (rgb(0x2b2b2b), theme::accent(), "info"),
    };
    div().flex().items_center().gap_3().px_4().py(px(10.)).rounded(px(4.)).bg(bg).border_1().border_color(rgba(0x00000033)).text_sm()
        .child(div().size(px(16.)).flex_none().rounded_full().bg(dot).flex().items_center().justify_center().child(glyph(icon, 11.).text_color(rgb(0x000000))))
        .child(div().flex_1().child(text.into()))
}

/// Cuadro de búsqueda con la lupa a la derecha
pub fn search_box(field: &SearchField, window: &Window) -> Div {
    div().relative().flex_none().w(px(field.width)).child(field.render(window))
        .child(div().absolute().right(px(10.)).top(px(8.)).child(glyph("search", 14.).text_color(text2())))
}

/// Avatar genérico (silueta) o con inicial
pub fn avatar(size: f32) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(rgb(0x4a4a4a)).flex().items_center().justify_center()
        .child(glyph("person", size * 0.5).text_color(rgb(0xdadada)))
}

/// Color de fondo «mapa de calor» del Administrador de tareas (0..1)
pub fn heat(frac: f32) -> Rgba {
    let f = frac.clamp(0.0, 1.0);
    let a = if f < 0.01 { 0.0 } else { 0.12 + 0.5 * f };
    Rgba { r: 1.0, g: 0.78, b: 0.0, a }
}

// ------------------------------------------------------------ menú contextual (clic derecho)

/// Elemento de un menú contextual: `key` identifica la acción que recibe `pick`
#[derive(Clone)]
pub struct MenuEntry { pub key: &'static str, pub icon: &'static str, pub label: SharedString, pub shortcut: Option<&'static str>, pub sep: bool, pub enabled: bool, pub danger: bool }
pub fn entry(key: &'static str, icon: &'static str, label: impl Into<SharedString>) -> MenuEntry {
    MenuEntry { key, icon, label: label.into(), shortcut: None, sep: false, enabled: true, danger: false }
}
impl MenuEntry {
    /// línea separadora antes de este elemento
    pub fn sep(mut self) -> Self { self.sep = true; self }
    pub fn shortcut(mut self, s: &'static str) -> Self { self.shortcut = Some(s); self }
    pub fn enabled(mut self, on: bool) -> Self { self.enabled = on; self }
    pub fn danger(mut self) -> Self { self.danger = true; self }
}

/// Menú contextual de Windows 11 en `pos` (coordenadas de la ventana). `pick(key)` al elegir un
/// elemento; `close` al pulsar fuera o al elegir. Se dibuja por encima de todo (deferred + anchored).
pub fn context_menu(pos: gpui::Point<gpui::Pixels>, entries: Vec<MenuEntry>,
                    pick: impl Fn(&'static str, &mut Window, &mut gpui::App) + 'static,
                    close: impl Fn(&mut Window, &mut gpui::App) + 'static) -> impl IntoElement {
    let pick = std::rc::Rc::new(pick);
    let close = std::rc::Rc::new(close);
    let out = close.clone();
    let rows: Vec<gpui::AnyElement> = entries.into_iter().enumerate().flat_map(|(i, e)| {
        let mut v: Vec<gpui::AnyElement> = vec![];
        if e.sep { v.push(div().h(px(1.)).mx(px(-4.)).my(px(4.)).bg(stroke()).into_any_element()); }
        let color = if !e.enabled { text3() } else if e.danger { theme::danger() } else { theme::text() };
        let (p, c, key) = (pick.clone(), close.clone(), e.key);
        v.push(div().id(("ctx-item", i)).h(px(32.)).flex().items_center().gap(px(12.)).px(px(10.)).rounded(px(4.)).text_color(color)
            .when(e.enabled, |d| d.cursor_pointer().hover(|s| s.bg(subtle_strong()))
                .on_click(move |_, w, cx| { c(w, cx); p(key, w, cx); }))
            .child(div().w(px(16.)).flex_none().when(!e.icon.is_empty(), |d| d.child(glyph(e.icon, 16.).text_color(color))))
            .child(div().flex_1().child(e.label.clone()))
            .when_some(e.shortcut, |d, s| d.child(div().pl(px(16.)).text_xs().text_color(text3()).child(s)))
            .into_any_element());
        v
    }).collect();
    gpui::deferred(gpui::anchored().position(pos).snap_to_window_with_margin(px(8.)).child(
        div().id("ctx-menu").occlude().min_w(px(240.)).max_w(px(380.)).p(px(4.)).rounded(px(8.))
            .bg(rgb(0x2c2c2c)).border_1().border_color(rgba(0xffffff1f)).shadow_lg().flex().flex_col().text_sm()
            // pulsar fuera lo cierra (el clic derecho fuera abre otro menú en su lugar)
            .on_mouse_down_out(move |ev: &gpui::MouseDownEvent, w, cx| { if ev.button != gpui::MouseButton::Right { out(w, cx); } })
            .children(rows))).with_priority(10)
}

// ------------------------------------------------------------ deslizador

/// Deslizador de Windows 11 (0.0–1.0). `on_change` al pulsar y al arrastrar; `on_release` al soltar
pub fn slider(id: impl Into<gpui::ElementId>, value: f32, width: f32, enabled: bool,
              on_change: impl Fn(f32, &mut Window, &mut gpui::App) + 'static) -> impl IntoElement {
    use std::{cell::Cell, rc::Rc};
    let v = value.clamp(0.0, 1.0);
    let bounds: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>> = Rc::new(Cell::new(None));
    let on_change = Rc::new(on_change);
    let frac = |b: &Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>, x: gpui::Pixels| -> Option<f32> {
        let b = b.get()?;
        Some(((x - b.origin.x) / b.size.width).clamp(0.0, 1.0))
    };
    let (b1, b2, b3) = (bounds.clone(), bounds.clone(), bounds);
    let (c1, c2) = (on_change.clone(), on_change);
    let fill = if enabled { theme::accent() } else { text3() };
    div().id(id).w(px(width)).h(px(22.)).relative().when(enabled, |d| d.cursor_pointer())
        .child(gpui::canvas(move |b, _, _| b3.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        .child(div().absolute().left_0().top(px(9.)).h(px(4.)).w_full().rounded_full().bg(rgba(0xffffff8a)))
        .child(div().absolute().left_0().top(px(9.)).h(px(4.)).w(px(width * v)).rounded_full().bg(fill))
        .child(div().absolute().left(px(width * v - 10.)).top(px(1.)).size(px(20.)).rounded_full().bg(rgb(0x454545))
            .border_1().border_color(rgba(0xffffff17)).flex().items_center().justify_center()
            .child(div().size(px(12.)).rounded_full().bg(fill)))
        .when(enabled, |d| d
            .on_mouse_down(gpui::MouseButton::Left, move |ev, w, cx| { if let Some(f) = frac(&b1, ev.position.x) { c1(f, w, cx); } })
            .on_mouse_move(move |ev, w, cx| {
                if ev.pressed_button == Some(gpui::MouseButton::Left) { if let Some(f) = frac(&b2, ev.position.x) { c2(f, w, cx); } }
            }))
}

/// Desplegable sencillo (botón con el valor y una flecha)
pub fn dropdown(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, width: f32) -> Stateful<Div> {
    div().id(id).w(px(width)).h(px(32.)).px_3().flex().items_center().justify_between().rounded(px(4.)).cursor_pointer()
        .bg(rgb(0x2d2d2d)).border_1().border_color(stroke()).hover(|s| s.bg(rgb(0x323232))).text_sm()
        .child(label.into()).child(glyph("chevron-down", 12.).text_color(text2()))
}

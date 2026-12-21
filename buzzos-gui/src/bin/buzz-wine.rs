//! buzz-wine — programas de Windows en BuzzOS (los ejecuta Wine)
//!   buzz-wine              lo instalado y las herramientas
//!   buzz-wine ARCHIVO      abre un .exe, .msi, .bat o .lnk (pregunta la primera vez)
use buzz_apps::{button, fluent::{self, glyph}, icons, root, run_app, run_app_as, sys, theme, wine::{self, Program}, Kind};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString, Window};
use std::{path::PathBuf, time::Duration};

/// Instala Wine: root directamente; un administrador, con badmin
fn install() -> Result<(), String> {
    let r = if sys::is_root() { sys::run("bpm", &["install", "-y", "wine"]) } else { sys::run("badmin", &["pkg", "install", "wine"]) };
    match r { Ok(_) if wine::installed() => Ok(()), Ok(o) | Err(o) => Err(o.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("No se pudo instalar Wine").trim().to_string()) }
}
fn round(icon: &str, col: gpui::Rgba) -> Div { div().size(px(60.)).flex_none().rounded_full().bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph(icon, 28.).text_color(col)) }

// ---- abrir un archivo ----
#[derive(Clone, PartialEq)]
enum Step { Need, Installing, Ask, Preparing, Opening, Failed(SharedString) }
struct Open { file: PathBuf, step: Step }
impl Open {
    fn new(file: PathBuf, cx: &mut Context<Self>) -> Self { let mut s = Open { file, step: Step::Need }; s.next(cx); s }
    fn next(&mut self, cx: &mut Context<Self>) {
        self.step = if !self.file.is_file() { Step::Failed("El archivo ya no está ahí.".into()) } else if !wine::installed() { Step::Need } else if !wine::known(&self.file) { Step::Ask } else { self.go(cx); return };
        cx.notify();
    }
    fn install(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Installing; cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { install() }).await;
            let _ = this.update(cx, |s, cx| match r { Ok(()) => s.next(cx), Err(e) => { s.step = Step::Failed(e.into()); cx.notify(); } });
        }).detach();
    }
    fn go(&mut self, cx: &mut Context<Self>) {
        self.step = if wine::ready() { Step::Opening } else { Step::Preparing }; cx.notify();
        let f = self.file.clone();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { wine::prepare() }).await;
            if let Err(e) = r { let _ = this.update(cx, |s, cx| { s.step = Step::Failed(e.into()); cx.notify(); }); return; }
            let _ = this.update(cx, |s, cx| { s.step = Step::Opening; cx.notify(); });
            let r = cx.background_executor().spawn(async move { wine::run(&f) }).await;
            let _ = this.update(cx, |s, cx| match r { Ok(()) => cx.quit(), Err(e) => { s.step = Step::Failed(if e.is_empty() { "El programa se cerró nada más abrirse.".into() } else { e.into() }); cx.notify(); } });
        }).detach();
    }
}
impl Render for Open {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let dir = self.file.parent().map(|d| d.display().to_string()).unwrap_or_default();
        let (icon, col, title, text): (_, _, SharedString, SharedString) = match &self.step {
            Step::Need => ("download", theme::accent(), "Falta un componente".into(), format!("Para abrir «{name}» hace falta Wine, que ejecuta programas de Windows en BuzzOS. Se descarga una sola vez del repositorio y pide permiso de administrador.").into()),
            Step::Installing => ("download", theme::accent(), "Instalando Wine…".into(), "Puede tardar unos minutos. El programa se abrirá al terminar.".into()),
            Step::Ask => ("shield", theme::accent(), "¿Abrir este programa?".into(), "Podrá leer y cambiar tus archivos, igual que cualquier otro que abras. Ábrelo solo si confías en el sitio del que lo has sacado.".into()),
            Step::Preparing => ("apps", theme::accent(), "Preparando Windows…".into(), "Solo pasa la primera vez: se crea el disco C: en tu carpeta personal.".into()),
            Step::Opening => ("apps", theme::accent(), format!("Abriendo {name}…").into(), "".into()),
            Step::Failed(e) => ("info", theme::danger(), "No se pudo abrir".into(), e.clone()),
        };
        let quit = |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| cx.quit();
        let mut b = div().flex().justify_end().gap_2().px_6().py_4().bg(fluent::layer());
        b = match &self.step {
            Step::Need => b.child(button("yes", "Instalar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| s.install(cx)))).child(button("no", "Ahora no", Kind::Normal).on_click(quit)),
            Step::Ask => b.child(button("yes", "Abrir", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { wine::allow(&s.file); s.go(cx) }))).child(button("no", "Cancelar", Kind::Normal).on_click(quit)),
            Step::Failed(_) => b.child(button("log", "Ver detalles", Kind::Normal).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-edit").arg(wine::log()).spawn(); })).child(button("no", "Cerrar", Kind::Primary).on_click(quit)),
            _ => b.child(button("bg", "Ocultar", Kind::Normal).on_click(|_, w, _| w.minimize_window())),
        };
        root().child(div().flex().flex_1().min_h_0().gap_5().px_6().py_6().child(round(icon, col))
            .child(div().flex().flex_col().flex_1().min_w_0().gap_2()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_sm().text_color(fluent::text2()).child(text))
                .when(self.step == Step::Ask, |d| d.child(fluent::card().mt_2().px_4().py_3().gap_1().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name)).child(div().text_xs().text_color(fluent::text2()).truncate().child(dir))))))
            .child(b)
    }
}

// ---- la ventana principal ----
struct App { list: Vec<Program>, running: bool, have: bool, ready: bool, busy: Option<SharedString>, msg: Option<(bool, SharedString)>, sure: bool }
impl App {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| loop {
            let n = cx.background_executor().spawn(async { (wine::programs(), wine::running(), wine::installed(), wine::ready()) }).await;
            if this.update(cx, |s: &mut App, cx| if (&s.list, s.running, s.have, s.ready) != (&n.0, n.1, n.2, n.3) { (s.list, s.running, s.have, s.ready) = n; cx.notify(); }).is_err() { return; }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        }).detach();
        App { list: wine::programs(), running: false, have: wine::installed(), ready: wine::ready(), busy: None, msg: None, sure: false }
    }
    fn work(&mut self, text: &'static str, done: &'static str, f: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        if self.busy.is_some() { return; }
        self.busy = Some(text.into()); self.msg = None; self.sure = false; cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { f() }).await;
            let _ = this.update(cx, |s, cx| { s.busy = None; s.have = wine::installed(); s.ready = wine::ready(); s.list = wine::programs(); s.running = wine::running();
                s.msg = match r { Ok(()) if done.is_empty() => None, Ok(()) => Some((true, done.into())), Err(e) => Some((false, e.into())) }; cx.notify(); });
        }).detach();
    }
    /// Prepara «C:» si hace falta y abre una herramienta de Wine
    fn tool(&mut self, name: &'static str, cx: &mut Context<Self>) {
        self.work(if self.ready { "Abriendo…" } else { "Preparando Windows… (solo la primera vez)" }, "", move || { wine::prepare()?; wine::tool(&[name]) }, cx);
    }
}
impl Render for App {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy.is_some();
        let (title, sub): (SharedString, SharedString) = if let Some(b) = &self.busy { (b.clone(), "Espera un momento".into()) }
            else if !self.have { ("Wine no está instalado".into(), "Es el componente que ejecuta los programas de Windows. Se descarga del repositorio de BuzzOS.".into()) }
            else { ("Todo listo".into(), "Haz doble clic en un .exe o .msi y se abrirá como cualquier otro programa.".into()) };
        let status = fluent::card().flex_row().items_center().gap_5().px_5().py_5().child(round(if self.have { "apps" } else { "download" }, theme::accent()))
            .child(div().flex().flex_col().flex_1().min_w_0().gap_1().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_xs().text_color(fluent::text2()).child(sub)))
            .child(if busy { div().into_any_element() } else if !self.have { button("inst", "Instalar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| s.work("Instalando Wine…", "Wine está instalado", install, cx))).into_any_element() }
                else { button("browse", "Buscar un instalador", Kind::Primary).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-files").arg(buzz_apps::user_dir("DOWNLOAD")).spawn(); }).into_any_element() });
        let mut list = div().flex().flex_col().gap_1();
        if self.list.is_empty() { list = list.child(fluent::setting_row("apps", "Todavía no hay ninguno", Some("Los programas que instales saldrán aquí y en el menú Inicio".into()), div())); }
        for (i, p) in self.list.iter().enumerate() {
            let q = p.clone();
            list = list.child(fluent::card().flex_row().items_center().gap_4().px_4().h(px(60.)).child(icons::icon(&[&p.icon, "application-x-executable"], 28., "▣"))
                .child(div().flex().flex_col().flex_1().min_w_0().child(div().text_sm().truncate().child(p.name.clone())).when(!p.group.is_empty() && p.group != p.name, |d| d.child(div().text_xs().text_color(fluent::text2()).truncate().child(p.group.clone()))))
                .when(self.have, |d| d.child(button(format!("open{i}"), "Abrir", Kind::Normal).on_click(move |_, _, _| wine::open(&q)))));
        }
        let tools = div().flex().flex_col().gap_1()
            .child(fluent::setting_row("delete", "Desinstalar un programa", Some("Con su propio desinstalador".into()), button("un", "Abrir", Kind::Normal).on_click(cx.listener(|s, _, _, cx| s.tool("uninstaller", cx)))))
            .child(fluent::setting_row("settings", "Configuración de Wine", Some("Versión de Windows que ven los programas, gráficos, sonido y unidades".into()), button("cfg", "Abrir", Kind::Normal).on_click(cx.listener(|s, _, _, cx| s.tool("winecfg", cx)))))
            .when(self.ready, |d| d.child(fluent::setting_row("storage", "Disco C:", Some(wine::prefix().join("drive_c").display().to_string()), button("c", "Abrir", Kind::Normal).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-files").arg(wine::prefix().join("drive_c")).spawn(); }))))
            .when(self.running, |d| d.child(fluent::setting_row("end-task", "Cerrar todos los programas de Windows", Some("Para cuando uno se queda colgado. Se pierde lo que no hayas guardado".into()), button("kill", "Cerrar todos", Kind::Normal).on_click(cx.listener(|s, _, _, cx| s.work("Cerrando…", "Programas cerrados", || { wine::close_all(); Ok(()) }, cx))))))
            .when(self.ready, |d| d.child(fluent::setting_row("undo", "Empezar de cero", Some(if self.sure { "¿Seguro? Se quitan todos los programas de Windows y lo que hayan guardado en C:. Irá a la Papelera".into() } else { "Quita todos los programas de Windows y vuelve a preparar C:".into() }),
                div().flex().gap_2().when(self.sure, |d| d.child(button("no", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.sure = false; cx.notify(); }))))
                    .child(button("reset", if self.sure { "Quitar todo" } else { "Empezar de cero" }, if self.sure { Kind::Danger } else { Kind::Normal }).on_click(cx.listener(|s, _, _, cx| { if s.sure { s.work("Quitando…", "Hecho: la carpeta anterior está en la Papelera", wine::reset, cx) } else { s.sure = true; cx.notify(); } }))))));
        root().child(div().id("page").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_8().py_6().gap_1()
            .child(fluent::page_title(&["Programas de Windows"])).child(status)
            .when_some(self.msg.clone(), |d, (ok, m)| d.child(div().pt_2().child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, m))))
            .child(fluent::section(format!("Instalados{}", if self.list.is_empty() { String::new() } else { format!(" ({})", self.list.len()) }))).child(list)
            .when(self.have, |d| d.child(fluent::section("Herramientas")).child(tools)))
    }
}

fn main() {
    match std::env::args_os().nth(1) {
        Some(f) => { let f = PathBuf::from(f); let f = f.canonicalize().unwrap_or(f); run_app_as("Programas de Windows", 560., 300., Some("buzz-wine-open".into()), move |_, cx| Open::new(f, cx)) }
        None => run_app("Programas de Windows", 900., 700., |_, cx| App::new(cx)),
    }
}

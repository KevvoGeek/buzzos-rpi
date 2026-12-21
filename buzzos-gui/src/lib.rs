//! Biblioteca común de las apps gráficas de BuzzOS: tema, widgets y acceso al sistema
pub mod account_ui;
pub mod backup;
pub mod calc;
pub mod firewall;
pub mod sys;
pub mod theme;
pub mod icons;
pub mod fluent;
pub mod taskmgr;
pub mod archive;
pub mod drives;
pub mod edit;
pub mod term;
pub mod trash;
pub mod audio;
pub mod video;
pub mod wine;
pub mod area;
pub mod pdf;
pub mod find;
pub mod lan;
pub mod bt;
pub mod pic;
pub mod phone;
pub mod tv;
pub mod nettv;

use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, Div, Render, SharedString,
    Stateful, Window, WindowBounds, WindowOptions, TitlebarOptions,
};

/// Abre la ventana principal de una app y termina el proceso al cerrarla
pub fn run_app<V: Render + 'static>(title: &'static str, w: f32, h: f32, build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static) {
    // el app_id es el nombre del ejecutable, igual que su .desktop (así el dock los relaciona)
    run_app_as(title, w, h, std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())), build)
}
/// Con otro app_id: ventanas sueltas que no deben heredar el tamaño de la principal
pub fn run_app_as<V: Render + 'static>(title: &'static str, w: f32, h: f32, app_id: Option<String>, build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static) {
    buzzster::crash::install(app_id.as_deref().unwrap_or("app"));
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).try_init();
    gpui_platform::application().with_assets(fluent::Glyphs).run(move |cx: &mut App| {
        load_fonts(cx);
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
            app_id,
            ..Default::default()
        };
        // para probar los informes de fallos
        if std::env::var_os("BUZZ_DEMO_PANIC").is_some() { panic!("fallo de prueba en {}", std::env::var("HOME").unwrap_or_default()); }
        cx.open_window(opts, |window, cx| cx.new(|cx| build(window, cx))).detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        cx.activate(true);
    });
}

/// Fuentes incrustadas: las apps no dependen de la configuración de fontconfig del sistema
pub fn load_fonts(cx: &App) {
    use std::borrow::Cow;
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSansMono.ttf")),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) { log::error!("no se pudieron cargar las fuentes: {e}"); }
}

/// Contenedor raíz de cada ventana: fuente, fondo y color de texto de BuzzOS
pub fn root() -> Div {
    div().size_full().flex().flex_col().font_family(theme::FONT).bg(theme::bg()).text_color(theme::text())
}

/// Botón con el estilo de BuzzOS
pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, kind: Kind) -> Stateful<Div> {
    let (bg, fg, hover) = match kind {
        Kind::Primary => (theme::accent(), theme::on_accent(), theme::accent_hover()),
        Kind::Danger => (gpui::rgb(0xc42b1c), theme::text(), gpui::rgb(0xd13c2d)),
        Kind::Normal => (theme::panel_hi(), theme::text(), gpui::rgb(0x3c3c3c)),
    };
    // botón Fluent: 4 px de radio, borde fino y algo más de aire
    div().id(id.into()).px(px(14.)).py(px(5.)).rounded(px(4.)).bg(bg).text_color(fg).text_sm()
        .border_1().border_color(gpui::rgba(0xffffff12))
        .cursor_pointer().hover(move |s| s.bg(hover)).child(label.into())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Primary, Normal, Danger }

/// Barra de título interna de cada app
pub fn header(title: &str, subtitle: impl Into<SharedString>) -> Div {
    // cabecera integrada en la ventana (sin barra separada, como las apps de Windows 11)
    div().flex().items_center().gap_3().px_5().pt_4().pb_3().bg(theme::bg())
        .child({
            let names: &[&str] = match title {
                "Archivos" => &["system-file-manager"], "Monitor" => &["utilities-system-monitor"],
                "Servicios" => &["preferences-system-services"], "Tienda" => &["org.gnome.Software", "system-software-install"],
                _ => &["distributor-logo"],
            };
            match icons::icon_path(names, 32) {
                Some(p) => gpui::img(p).size(px(28.)).into_any_element(),
                None => div().text_color(theme::accent()).text_lg().child("⬢").into_any_element(),
            }
        })
        .child(div().text_color(theme::text()).text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string()))
        .child(div().text_color(theme::muted()).text_sm().child(subtitle.into()))
}

/// Barra de progreso horizontal (0.0 - 1.0)
pub fn meter(frac: f32, color: gpui::Rgba) -> Div {
    let f = frac.clamp(0.0, 1.0);
    div().h(px(8.)).w_full().rounded_full().bg(theme::panel_hi())
        .child(div().h_full().rounded_full().bg(color).w(gpui::relative(f)))
}

mod field;
pub use field::SearchField;

pub fn human(n: u64) -> String {
    let u = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 4 { v /= 1024.0; i += 1; }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", u[i]) }
}

/// Carpeta personal XDG («DESKTOP», «DOWNLOAD», «DOCUMENTS», «PICTURES», «MUSIC», «VIDEOS») según
/// ~/.config/user-dirs.dirs (la crea buzz-shell al entrar); si no está, el nombre en español
pub fn user_dir(kind: &str) -> std::path::PathBuf {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into()));
    let def = match kind { "DESKTOP" => "Escritorio", "DOWNLOAD" => "Descargas", "DOCUMENTS" => "Documentos", "PICTURES" => "Imágenes",
        "MUSIC" => "Música", "VIDEOS" => "Vídeos", "TEMPLATES" => "Plantillas", "PUBLICSHARE" => "Público", _ => "" };
    let key = format!("XDG_{kind}_DIR=");
    std::fs::read_to_string(home.join(".config/user-dirs.dirs")).ok()
        .and_then(|c| c.lines().find_map(|l| l.trim().strip_prefix(&key).map(|v| v.trim().trim_matches('"').to_string())))
        .map(|v| match v.strip_prefix("$HOME") { Some(r) => home.join(r.trim_start_matches('/')), None => v.into() })
        .unwrap_or_else(|| home.join(def))
}

/// Copia recursiva (archivos, carpetas y enlaces)
pub fn copy_rec(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let m = from.symlink_metadata()?;
    if m.file_type().is_symlink() { std::os::unix::fs::symlink(std::fs::read_link(from)?, to) }
    else if m.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? { let e = e?; copy_rec(&e.path(), &to.join(e.file_name()))?; }
        Ok(())
    } else {
        // create_new: nunca se escribe encima de otro archivo
        let mut o = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        std::io::copy(&mut std::fs::File::open(from)?, &mut o)?;
        // los permisos y la fecha, si el disco de destino los admite (FAT y móviles, no)
        let _ = o.set_permissions(m.permissions());
        if let Ok(t) = m.modified() { let _ = o.set_modified(t); }
        Ok(())
    }
}

/// Nombre libre en `dir` («archivo (2).txt»)
pub fn free_name(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    let taken = |p: &std::path::Path| p.symlink_metadata().is_ok();
    if !taken(&p) { return p; }
    let (stem, ext) = match name.rsplit_once('.') { Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")), _ => (name.to_string(), String::new()) };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !taken(p)).unwrap()
}


/// Una orden al escritorio, sin esperar respuesta
pub fn tell_shell(line: impl Into<String>) {
    let l = line.into();
    std::thread::spawn(move || if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        use std::io::{Read, Write};
        if let Ok(mut s) = std::os::unix::net::UnixStream::connect(std::path::PathBuf::from(d).join("buzz-shell.sock")) { let _ = writeln!(s, "{l}"); let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2))); let _ = s.read(&mut [0; 64]); }
    });
}

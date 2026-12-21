//! buzz-settings — Configuración de BuzzOS (diseño de la Configuración de Windows 11)
//!
//! Lo personal (color, fondo, iconos, barra de tareas) se guarda en ~/.config/buzz-shell y el shell lo aplica en caliente.
//! Lo del sistema (teclado, zona horaria, nombre del equipo, inicio automático) pasa por `badmin`,
//! un ayudante setuid que solo pueden usar los administradores (grupo wheel).
use buzz_apps::{button, fluent::{self, glyph}, icons, root, run_app, sys, theme, Kind, SearchField};
use gpui::{div, prelude::*, px, rgb, AnyElement, App, ClickEvent, Context, FontWeight, KeyDownEvent, SharedString, Window};
use std::{collections::HashSet, fs, path::PathBuf};

#[path = "settings/pages.rs"]
mod pages;
#[path = "settings/account.rs"]
mod account;
#[path = "settings/devices.rs"]
mod devices;

#[derive(Clone, Copy, PartialEq)]
enum Sec { System, About, Appearance, Taskbar, Accounts, Time, Keyboard, Network, Display, Sound, Power, Storage, Remote, Apps, Updates, Devices }

impl Sec {
    /// Categoría del panel izquierdo a la que pertenece (las subpáginas marcan a su madre)
    fn top(self) -> Sec { match self { Sec::About => Sec::System, Sec::Taskbar => Sec::Appearance, Sec::Keyboard => Sec::Time,
        Sec::Display | Sec::Sound | Sec::Power | Sec::Storage | Sec::Remote => Sec::System, s => s } }
}

/// Categorías: icono de línea y su color (como los iconos de colores de la Configuración de Windows 11)
const NAV: [(Sec, &str, &str, u32); 8] = [
    (Sec::System, "Sistema", "system", 0x4cc2ff),
    (Sec::Devices, "Bluetooth y dispositivos", "bluetooth", 0x4cc2ff),
    (Sec::Network, "Red e Internet", "wifi-4", 0x60cdff),
    (Sec::Appearance, "Personalización", "palette", 0xf7a35c),
    (Sec::Accounts, "Cuentas", "person", 0x6ccb5f),
    (Sec::Time, "Hora e idioma", "globe", 0x60cdff),
    (Sec::Apps, "Aplicaciones", "apps", 0xc3a6ff),
    (Sec::Updates, "BuzzOS Update", "update", 0x4cc2ff),
];

/// Zonas horarias que se muestran sin buscar
const TZ_COMMON: [&str; 12] = ["Europe/Madrid", "Atlantic/Canary", "America/Mexico_City", "America/Bogota", "America/Lima", "America/Santiago",
    "America/Argentina/Buenos_Aires", "America/Caracas", "America/New_York", "Europe/London", "Europe/Paris", "UTC"];

/// Índice del buscador: (texto, descripción, página)
const INDEX: [(&str, &str, Sec); 42] = [
    ("Bluetooth", "Bluetooth y dispositivos", Sec::Devices), ("Impresoras", "Bluetooth y dispositivos", Sec::Devices),
    ("Nombre del equipo", "Sistema", Sec::System), ("Información", "Sistema · especificaciones del dispositivo", Sec::About),
    ("Procesador y memoria", "Sistema › Información", Sec::About), ("Fondo de escritorio", "Personalización", Sec::Appearance),
    ("Colores y color de énfasis", "Personalización", Sec::Appearance), ("Tema de iconos", "Personalización", Sec::Appearance),
    ("Barra de tareas", "Personalización › Barra de tareas", Sec::Taskbar), ("Anclar aplicaciones", "Personalización › Barra de tareas", Sec::Taskbar),
    ("Usuarios", "Cuentas · otros usuarios", Sec::Accounts), ("Cuenta de Buzzster", "Cuentas · iniciar sesión, espacio y equipos", Sec::Accounts), ("Agregar una cuenta", "Cuentas", Sec::Accounts),
    ("Inicio de sesión automático", "Cuentas · opciones de inicio de sesión", Sec::Accounts), ("Zona horaria", "Hora e idioma", Sec::Time),
    ("Fecha y hora", "Hora e idioma", Sec::Time), ("Distribución del teclado", "Hora e idioma › Teclado", Sec::Keyboard),
    ("Wi-Fi", "Red e Internet", Sec::Network), ("Ethernet", "Red e Internet", Sec::Network),
    ("Dirección IP", "Red e Internet · DHCP o manual", Sec::Network), ("Servidores DNS", "Red e Internet", Sec::Network),
    ("Resolución de pantalla", "Sistema › Pantalla", Sec::Display), ("Brillo", "Sistema › Pantalla", Sec::Display),
    ("Luz nocturna", "Sistema › Pantalla", Sec::Display), ("Volumen", "Sistema › Sonido", Sec::Sound),
    ("Micrófono", "Sistema › Sonido", Sec::Sound), ("Dispositivo de salida", "Sistema › Sonido", Sec::Sound),
    ("Apagar la pantalla", "Sistema › Energía", Sec::Power), ("Suspender", "Sistema › Energía", Sec::Power),
    ("Modo de energía", "Sistema › Energía", Sec::Power), ("Batería", "Sistema › Energía", Sec::Power),
    ("Espacio en disco", "Sistema › Almacenamiento", Sec::Storage), ("Archivos temporales", "Sistema › Almacenamiento", Sec::Storage),
    ("Escritorio remoto (RDP)", "Sistema › Escritorio remoto", Sec::Remote), ("Controlar este equipo a distancia", "Sistema › Escritorio remoto", Sec::Remote),
    ("Desinstalar aplicaciones", "Aplicaciones", Sec::Apps), ("Actualizaciones", "BuzzOS Update", Sec::Updates),
    ("Repositorios", "BuzzOS Update · bpm", Sec::Updates), ("Volver a la versión anterior", "BuzzOS Update · deshacer actualización", Sec::Updates),
    ("Cortafuegos", "Red e Internet · puertos permitidos", Sec::Network), ("Hora automática", "Hora e idioma · servidores de hora", Sec::Time),
    ("Copias de seguridad", "Sistema › Almacenamiento", Sec::Storage),
];

const KEYMAPS: [(&str, &str); 8] = [("es", "Español"), ("la-latin1", "Latinoamericano"), ("us", "Inglés (EE. UU.)"), ("uk", "Inglés (Reino Unido)"),
    ("fr", "Francés"), ("de", "Alemán"), ("it", "Italiano"), ("pt-latin1", "Portugués")];

/// Iconos de muestra para la vista previa de cada tema
const PREVIEW: [&str; 5] = ["folder", "user-home", "utilities-terminal", "system-file-manager", "accessories-text-editor"];

struct DesktopApp { id: String, name: String, icon: String }

struct Settings {
    sec: Sec,
    msg: Option<(bool, SharedString)>,
    open: HashSet<&'static str>,
    query: SearchField,
    themes: Vec<String>,
    theme: String,
    wallpaper: String,
    wp_path: SearchField,
    apps: Vec<DesktopApp>,
    pinned: Vec<String>,
    keymap: String,
    tz_all: Vec<String>,
    timezone: String,
    tz: SearchField,
    host: SearchField,
    autologin: Option<String>,
    admin: bool,
    user: String,
    nu_name: SearchField,
    nu_pw1: SearchField,
    nu_pw2: SearchField,
    nu_admin: bool,
    x: pages::Extra,
    dv: devices::Devices,
    bz: account::Account,
}

/// (usuario, administrador)
fn users() -> Vec<(String, bool)> {
    let wheel: Vec<String> = fs::read_to_string("/etc/group").unwrap_or_default().lines()
        .find(|l| l.starts_with("wheel:")).and_then(|l| l.split(':').nth(3)).map(|m| m.split(',').map(String::from).collect()).unwrap_or_default();
    fs::read_to_string("/etc/passwd").unwrap_or_default().lines().filter_map(|l| {
        let f: Vec<_> = l.split(':').collect();
        let uid: u32 = f.get(2)?.parse().ok()?;
        (uid >= 1000 && uid < 60000).then(|| (f[0].to_string(), wheel.contains(&f[0].to_string())))
    }).collect()
}

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into())) }
fn user_cfg(name: &str) -> PathBuf { home().join(".config/buzz-shell").join(name) }
fn read_cfg(name: &str) -> Option<String> {
    fs::read_to_string(user_cfg(name)).ok().or_else(|| fs::read_to_string(format!("/etc/buzz-shell/{name}")).ok())
}

const WALLPAPERS: [(&str, &str); 5] = [("haz", "Haz"), ("ondas", "Ondas"), ("aurora", "Aurora"), ("flor", "Flor"), ("panal", "Panal")];

/// Miniatura de un fondo integrado con el color de énfasis actual (la dibuja buzz-shell; se guarda en caché)
fn wallpaper_thumb(style: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache/buzz-settings");
    let p = dir.join(format!("wp-{style}-{:06x}.png", theme::accent_hex()));
    if p.exists() { return Some(p); }
    fs::create_dir_all(&dir).ok()?;
    let ok = std::process::Command::new("buzz-shell").args(["--render-wallpaper", style, &p.to_string_lossy(), "320", "180", &format!("{:06x}", theme::accent_hex())])
        .status().map(|s| s.success()).unwrap_or(false);
    ok.then_some(p)
}

fn icon_themes() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir("/usr/share/icons").into_iter().flatten().flatten()
        .filter(|e| e.path().join("index.theme").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        // solo temas completos (con iconos de aplicaciones), no temas de cursor ni hicolor
        .filter(|n| n != "hicolor" && n != "default" && !n.starts_with('.'))
        .filter(|n| { let d = PathBuf::from("/usr/share/icons").join(n); ["scalable/apps", "48x48/apps", "64x64/apps", "scalable"].iter().any(|s| d.join(s).is_dir()) })
        .collect();
    v.sort();
    v
}

fn desktop_apps() -> Vec<DesktopApp> {
    let mut v: Vec<DesktopApp> = fs::read_dir("/usr/share/applications").into_iter().flatten().flatten().filter_map(|e| {
        let p = e.path();
        if p.extension()? != "desktop" { return None; }
        let txt = fs::read_to_string(&p).ok()?;
        let get = |k: &str| txt.lines().find_map(|l| l.strip_prefix(k)).map(|s| s.trim().to_string());
        if get("NoDisplay=").as_deref() == Some("true") { return None; }
        Some(DesktopApp { id: p.file_stem()?.to_string_lossy().into_owned(), name: get("Name=")?, icon: get("Icon=").unwrap_or_default() })
    }).collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    v
}

fn current_keymap() -> String {
    fs::read_to_string("/etc/sysconfig/console").unwrap_or_default().lines()
        .find_map(|l| l.strip_prefix("KEYMAP=")).map(|s| s.trim_matches('"').to_string()).unwrap_or_else(|| "us".into())
}

fn current_timezone() -> String {
    fs::read_link("/etc/localtime").ok().and_then(|p| p.to_string_lossy().split("zoneinfo/").nth(1).map(String::from)).unwrap_or_else(|| "UTC".into())
}

fn timezones() -> Vec<String> {
    // directamente de /usr/share/zoneinfo (el instalador no está en el sistema instalado)
    let base = std::path::Path::new("/usr/share/zoneinfo");
    let mut v = vec!["UTC".to_string()];
    for region in ["Africa", "America", "Antarctica", "Asia", "Atlantic", "Australia", "Europe", "Indian", "Pacific"] {
        let mut todo = vec![base.join(region)];
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() { todo.push(p); } else if let Ok(rel) = p.strip_prefix(base) { v.push(rel.to_string_lossy().into_owned()); }
            }
        }
    }
    v.sort();
    if v.is_empty() { v = ["UTC", "Europe/Madrid", "America/Mexico_City", "America/Bogota", "America/Argentina/Buenos_Aires"].map(String::from).to_vec(); }
    v
}

fn current_autologin() -> Option<String> {
    // con buzz-dm
    if let Ok(c) = fs::read_to_string("/etc/buzz-dm.conf") {
        if fs::read_to_string("/etc/inittab").unwrap_or_default().contains("/usr/sbin/buzz-dm") {
            return c.lines().find_map(|l| l.strip_prefix("autologin=")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        }
    }
    let it = fs::read_to_string("/etc/inittab").ok()?;
    let line = it.lines().find(|l| l.starts_with("1:2345:respawn:"))?;
    let mut w = line.split_whitespace();
    while let Some(t) = w.next() { if t == "--autologin" { return w.next().map(String::from); } }
    None
}

fn in_wheel(user: &str) -> bool {
    if sys::is_root() { return true; }
    fs::read_to_string("/etc/group").unwrap_or_default().lines()
        .any(|l| { let f: Vec<_> = l.split(':').collect(); f.first() == Some(&"wheel") && f.get(3).is_some_and(|m| m.split(',').any(|u| u == user)) })
}

fn hostname() -> String { fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_string() }

fn about() -> Vec<(&'static str, String)> {
    let osr = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let get = |k: &str| osr.lines().find_map(|l| l.strip_prefix(k)).map(|s| s.trim_matches('"').to_string()).unwrap_or_default();
    let cpu = fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines()
        .find_map(|l| l.strip_prefix("model name").map(|s| s.trim_start_matches([' ', '\t', ':']).to_string())).unwrap_or_default();
    let cores = fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines().filter(|l| l.starts_with("processor")).count();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    let m = sys::mem();
    let disk = sys::run("df", &["-h", "--output=used,size", "/"]).ok().and_then(|o| o.lines().nth(1).map(|l| {
        let f: Vec<_> = l.split_whitespace().collect(); format!("{} usados de {}", f.first().unwrap_or(&""), f.get(1).unwrap_or(&""))
    })).unwrap_or_default();
    vec![
        ("Nombre del dispositivo", hostname()),
        ("Procesador", format!("{cpu} · {cores} núcleos")),
        ("RAM instalada", buzz_apps::human(m.total)),
        ("Disco (/)", disk),
        ("Activo desde", sys::uptime()),
        ("Edición", format!("{} {}", get("NAME="), get("VERSION="))),
        ("Base", format!("Linux From Scratch ({})", get("BUILD_ID="))),
        ("Kernel", kernel),
        ("Paquetes", format!("{} instalados con bpm", sys::installed().len())),
        ("Escritorio", "buzz-shell (Wayland, Rust + Smithay) · apps GPUI".into()),
    ]
}

impl Settings {
    fn new(cx: &mut Context<Self>) -> Self {
        let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_else(|_| if sys::is_root() { "root".into() } else { String::new() });
        let mut tz = SearchField::new("Buscar una ciudad o región", cx); tz.width = 320.;
        let mut query = SearchField::new("Buscar una configuración", cx); query.width = 266.;
        let mut host = SearchField::new("buzzos", cx); host.width = 260.; host.text = hostname();
        let mut nu_name = SearchField::new("nombre (minúsculas)", cx); nu_name.width = 260.;
        let mut nu_pw1 = SearchField::new("contraseña", cx); nu_pw1.width = 260.; nu_pw1.secret = true;
        let mut nu_pw2 = SearchField::new("repite la contraseña", cx); nu_pw2.width = 260.; nu_pw2.secret = true;
        let theme = read_cfg("icon-theme").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Fluent-yellow-dark".into());
        let pinned = read_cfg("dock").map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()).unwrap_or_default();
        Settings {
            sec: start_page(), msg: None, open: ["wallpaper", "tz", "kb", "specs", "os"].into_iter().collect(), query, themes: icon_themes(), theme,
            wallpaper: read_cfg("wallpaper").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "haz".into()),
            wp_path: { let mut f = SearchField::new("/home/…/imagen.jpg", cx); f.width = 300.; f }, apps: desktop_apps(), pinned,
            keymap: current_keymap(), tz_all: timezones(), timezone: current_timezone(), tz, host,
            autologin: current_autologin(), admin: in_wheel(&user), user,
            nu_name, nu_pw1, nu_pw2, nu_admin: false, x: pages::Extra::new(cx), dv: Default::default(), bz: account::Account::new(cx),
        }
    }

    fn save_user(&mut self, name: &str, data: String) {
        let p = user_cfg(name);
        let r = fs::create_dir_all(p.parent().unwrap()).and_then(|_| fs::write(&p, data));
        self.msg = Some(match r { Ok(()) => (true, "Guardado. El escritorio ya lo está aplicando.".into()), Err(e) => (false, format!("No se pudo guardar: {e}").into()) });
    }

    fn admin(&mut self, action: &str, value: &str, ok: &str) -> bool {
        let r = if sys::is_root() || self.admin { sys::run("badmin", &[action, value]) } else { Err("solo los administradores (grupo wheel) pueden cambiar esto".into()) };
        match r {
            Ok(_) => { self.msg = Some((true, ok.to_string().into())); true }
            Err(e) => { self.msg = Some((false, e.trim().trim_start_matches("badmin: ").to_string().into())); false }
        }
    }

    fn fields(&mut self) -> Vec<&mut SearchField> {
        let mut v = vec![&mut self.query];
        if !v[0].text.is_empty() { return v; }
        match self.sec {
            Sec::Time if self.open.contains("tz") => v.push(&mut self.tz),
            Sec::System if self.open.contains("host") => v.push(&mut self.host),
            Sec::Appearance if self.open.contains("wallpaper") => v.push(&mut self.wp_path),
            Sec::Accounts => { v.extend(self.bz.fields(&self.open)); if self.open.contains("add") { v.push(&mut self.nu_name); v.push(&mut self.nu_pw1); v.push(&mut self.nu_pw2); } }
            sec => v.extend(self.x.fields(sec)),
        }
        v
    }

    fn toggle(&mut self, k: &'static str) { if !self.open.remove(k) { self.open.insert(k); } }

    fn go(&mut self, sec: Sec) { self.sec = sec; self.msg = None; self.query.text.clear(); self.x.menu = None; self.refresh(true); }

    fn create_user(&mut self) {
        let name = self.nu_name.text.trim().to_string();
        if self.nu_pw1.text.is_empty() { self.msg = Some((false, "Escribe una contraseña".into())); return; }
        if self.nu_pw1.text != self.nu_pw2.text { self.msg = Some((false, "Las contraseñas no coinciden".into())); return; }
        if !(sys::is_root() || self.admin) { self.msg = Some((false, "Solo los administradores pueden crear usuarios".into())); return; }
        let r = (|| -> Result<(), String> {
            use std::io::Write;
            let mut ch = std::process::Command::new("badmin").args(["useradd", &name, if self.nu_admin { "1" } else { "0" }])
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped())
                .spawn().map_err(|e| e.to_string())?;
            ch.stdin.take().unwrap().write_all(self.nu_pw1.text.as_bytes()).map_err(|e| e.to_string())?;
            let o = ch.wait_with_output().map_err(|e| e.to_string())?;
            if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("badmin: ").to_string()) }
        })();
        match r {
            Ok(()) => {
                self.msg = Some((true, format!("Usuario «{name}» creado (con acceso al escritorio{})", if self.nu_admin { " y permisos de administrador" } else { "" }).into()));
                self.nu_name.text.clear(); self.nu_pw1.text.clear(); self.nu_pw2.text.clear(); self.nu_admin = false;
            }
            Err(e) => self.msg = Some((false, e.into())),
        }
    }


    fn page(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let admin = self.admin;
        let open = self.open.clone();
        let lock = move || div().when(!admin, |d| d.mb_3().child(fluent::info_bar(fluent::Severity::Info, "Algunas opciones de esta página necesitan una cuenta de administrador (grupo wheel).")));
        // búsqueda
        if !self.query.text.trim().is_empty() {
            let q = self.query.text.to_lowercase();
            let hits: Vec<_> = INDEX.iter().filter(|(t, d, _)| t.to_lowercase().contains(&q) || d.to_lowercase().contains(&q)).collect();
            return div().flex().flex_col().gap_1()
                .child(fluent::page_title(&["Resultados de la búsqueda"]))
                .when(hits.is_empty(), |d| d.child(div().text_sm().text_color(fluent::text2()).child("No hay resultados. Prueba con otras palabras.")))
                .children(hits.into_iter().enumerate().map(|(i, (t, d, sec))| {
                    let sec = *sec;
                    link(("hit", i), "search", t, Some(d.to_string()), cx.listener(move |s, _, _, cx| { s.go(sec); cx.notify(); }))
                }))
                .into_any_element();
        }
        match self.sec {
            Sec::Devices => return self.devices_page(w, cx),
            Sec::Network => return self.network_page(w, cx),
            Sec::Display => return self.display_page(w, cx),
            Sec::Sound => return self.sound_page(w, cx),
            Sec::Power => return self.power_page(w, cx),
            Sec::Storage => return self.storage_page(w, cx),
            Sec::Remote => return self.remote_page(w, cx),
            Sec::Apps => return self.apps_page(w, cx),
            Sec::Updates => return self.updates_page(w, cx),
            _ => {}
        }
        match self.sec {
            Sec::System => {
                let host = hostname();
                let wp = wallpaper_thumb(&self.wallpaper);
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Sistema"]))
                    // cabecera con el equipo
                    .child(div().flex().items_center().gap_5().mb_4()
                        .child(desktop_preview(wp, 192., 108.))
                        .child(div().flex().flex_col().gap_1()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(if host.is_empty() { "buzzos".to_string() } else { host.clone() }))
                            .child(div().text_sm().text_color(fluent::text2()).child(os_pretty()))
                            .child(div().id("rename").mt_1().text_sm().text_color(theme::accent()).cursor_pointer().hover(|s| s.underline()).child("Cambiar nombre")
                                .on_click(cx.listener(|s, _, w, cx| { s.open.insert("host"); s.host.focus.focus(w, cx); cx.notify(); })))))
                    .child(lock())
                    .child(expander(("x", 0), "computer", "Nombre del equipo", Some(format!("{host} · así se ve el equipo en la red")), open.contains("host"),
                        cx.listener(|s, _, _, cx| { s.toggle("host"); cx.notify(); }),
                        div().flex().items_center().gap_2().child(self.host.render(w))
                            .child(button("save-host", "Guardar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| {
                                let h = s.host.text.trim().to_string();
                                s.admin("hostname", &h, &format!("El equipo ahora se llama «{h}»"));
                                cx.notify();
                            })))))
                    .child(self.system_links(cx))
                    .child(link("about", "info", "Información", Some("Especificaciones del dispositivo, versión de BuzzOS".into()),
                        cx.listener(|s, _, _, cx| { s.go(Sec::About); cx.notify(); })))
                    .child(link("to-time", "clock", "Fecha y hora", Some(format!("Zona horaria {}", self.timezone)),
                        cx.listener(|s, _, _, cx| { s.go(Sec::Time); cx.notify(); })))
                    .child(link("to-kb", "keyboard", "Teclado", Some(KEYMAPS.iter().find(|k| k.0 == self.keymap).map(|k| k.1.to_string()).unwrap_or(self.keymap.clone())),
                        cx.listener(|s, _, _, cx| { s.go(Sec::Keyboard); cx.notify(); })))
                    .into_any_element()
            }
            Sec::About => {
                let info = about();
                let (dev, os): (Vec<_>, Vec<_>) = info.into_iter().partition(|(k, _)| ["Nombre del dispositivo", "Procesador", "RAM instalada", "Disco (/)", "Activo desde"].contains(k));
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Sistema", "Información"]))
                    .child(fluent::card().flex_row().items_center().gap_4().px_4().py_4().mb_1()
                        .child(div().size(px(56.)).rounded(px(6.)).bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph("computer", 30.).text_color(theme::accent())))
                        .child(div().flex().flex_col().flex_1().child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(hostname())).child(div().text_xs().text_color(fluent::text2()).child("Equipo con BuzzOS")))
                        .child(button("rn2", "Cambiar el nombre de este equipo", Kind::Normal).on_click(cx.listener(|s, _, w, cx| { s.go(Sec::System); s.open.insert("host"); s.host.focus.focus(w, cx); cx.notify(); }))))
                    .child(expander(("x", 1), "info", "Especificaciones del dispositivo", None, open.contains("specs"),
                        cx.listener(|s, _, _, cx| { s.toggle("specs"); cx.notify(); }), kv_table(dev)))
                    .child(expander(("x", 2), "system", "Especificaciones de BuzzOS", None, open.contains("os"),
                        cx.listener(|s, _, _, cx| { s.toggle("os"); cx.notify(); }), kv_table(os)))
                    .into_any_element()
            }
            Sec::Appearance => {
                let cur = self.theme.clone();
                let cur_acc = theme::accent_hex();
                let cur_wp = self.wallpaper.clone();
                let wp_name = WALLPAPERS.iter().find(|w| w.0 == cur_wp).map(|w| w.1.to_string()).unwrap_or_else(|| "Imagen propia".into());
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Personalización"]))
                    .child(div().flex().items_center().gap_5().mb_4()
                        .child(desktop_preview(wallpaper_thumb(&cur_wp), 300., 169.))
                        .child(div().flex().flex_col().gap_2().w(px(260.))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Elige tu estilo"))
                            .child(div().text_xs().text_color(fluent::text2()).child("El fondo, el color de énfasis y los iconos se aplican al momento en todo el escritorio."))))
                    .child(expander(("x", 3), "picture", "Fondo", Some(format!("{wp_name} · los fondos de BuzzOS toman tu color de énfasis")), open.contains("wallpaper"),
                        cx.listener(|s, _, _, cx| { s.toggle("wallpaper"); cx.notify(); }),
                        div().flex().flex_col().gap_3()
                            .child(div().text_xs().text_color(fluent::text2()).child("Imágenes recientes"))
                            .child(div().flex().flex_wrap().gap_2().children(WALLPAPERS.iter().enumerate().map(|(i, (id, name))| {
                                let id = id.to_string();
                                let on = cur_wp == id;
                                div().id(("wp", i)).w(px(128.)).h(px(72.)).rounded(px(4.)).overflow_hidden().cursor_pointer().border_2()
                                    .border_color(if on { theme::accent() } else { gpui::rgba(0x00000000) })
                                    .hover(|s| s.border_color(fluent::text3()))
                                    .on_click(cx.listener(move |s, _, _, cx| { s.wallpaper = id.clone(); s.save_user("wallpaper", format!("{}\n", id)); cx.notify(); }))
                                    .child(match wallpaper_thumb(WALLPAPERS[i].0) { Some(p) => gpui::img(p).size_full().into_any_element(), None => div().size_full().bg(theme::accent_dim()).child(name.to_string()).into_any_element() })
                            })))
                            .child(fluent::hsep())
                            .child(div().text_sm().child("Elegir una foto (ruta completa de un PNG o JPEG)"))
                            .child(div().flex().items_center().gap_2()
                                .child(self.wp_path.render(w))
                                .child(button("wp-use", "Examinar fotos", Kind::Normal).on_click(cx.listener(|s, _, _, cx| {
                                    let p = s.wp_path.text.trim().to_string();
                                    if !p.starts_with('/') || ![".png", ".jpg", ".jpeg"].iter().any(|e| p.to_lowercase().ends_with(e)) || !std::path::Path::new(&p).is_file() {
                                        s.msg = Some((false, "Indica la ruta completa de una imagen .png o .jpg que exista".into()));
                                    } else { s.wallpaper = p.clone(); s.save_user("wallpaper", format!("{p}\n")); }
                                    cx.notify();
                                }))))))
                    .child(expander(("x", 4), "palette", "Colores", Some("Color de énfasis de botones, selecciones, barra de tareas y fondo".into()), open.contains("colors"),
                        cx.listener(|s, _, _, cx| { s.toggle("colors"); cx.notify(); }),
                        div().flex().flex_col().gap_2()
                            .child(div().text_xs().text_color(fluent::text2()).child("Colores de BuzzOS"))
                            .child(div().flex().flex_wrap().gap_2().children(theme::ACCENTS.iter().enumerate().map(|(i, (name, c))| {
                                let c = *c;
                                let on = c == cur_acc;
                                div().id(("acc", i)).size(px(44.)).rounded(px(4.)).cursor_pointer().bg(rgb(c)).relative()
                                    .border_2().border_color(if on { theme::text() } else { rgb(c) })
                                    .hover(|s| s.border_color(fluent::text2()))
                                    .on_click(cx.listener(move |s, _, _, cx| { theme::set_accent(c); s.save_user("accent", format!("{c:06x}\n")); cx.notify(); }))
                                    .when(on, |d| d.child(div().absolute().right(px(2.)).top(px(2.)).size(px(16.)).rounded_full().bg(rgb(0x000000)).flex().items_center().justify_center()
                                        .child(glyph("check", 11.).text_color(rgb(c)))))
                                    .child(div().absolute().bottom(px(-18.)).left(px(0.)).w(px(44.)).text_center().text_xs().text_color(fluent::text3()).child(name.to_string()))
                            })))
                            .child(div().h(px(18.)))))
                    .child(expander(("x", 5), "apps", "Temas de iconos", Some(format!("{cur} · iconos del menú Inicio, la barra de tareas y las apps")), open.contains("icons"),
                        cx.listener(|s, _, _, cx| { s.toggle("icons"); cx.notify(); }),
                        div().flex().flex_wrap().gap_2().children(self.themes.iter().enumerate().map(|(i, t)| {
                            let name = t.clone();
                            let active = *t == cur;
                            div().id(("theme", i)).w(px(214.)).p_3().rounded(px(4.)).cursor_pointer().flex().flex_col().gap_2()
                                .bg(fluent::subtle()).border_2().border_color(if active { theme::accent() } else { gpui::rgba(0x00000000) })
                                .hover(|s| s.bg(fluent::subtle_strong()))
                                .on_click(cx.listener(move |s, _, _, cx| { s.theme = name.clone(); s.save_user("icon-theme", format!("{}\n", name)); cx.notify(); }))
                                .child(div().flex().gap_2().children(PREVIEW.iter().map(|n| theme_icon(t, n))))
                                .child(div().flex().items_center().gap_2().text_xs().child(fluent::radio(active).size(px(16.))).child(t.clone()))
                        }))))
                    .child(link("taskbar", "taskbar", "Barra de tareas", Some("Aplicaciones ancladas a la barra de tareas".into()),
                        cx.listener(|s, _, _, cx| { s.go(Sec::Taskbar); cx.notify(); })))
                    .into_any_element()
            }
            Sec::Taskbar => {
                let pinned = self.pinned.clone();
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Personalización", "Barra de tareas"]))
                    .child(fluent::section("Aplicaciones ancladas").mt_0())
                    .child(div().text_xs().text_color(fluent::text2()).mb_2().child("Las ventanas abiertas aparecen siempre en la barra; aquí eliges qué apps quedan ancladas."))
                    .children(self.apps.iter().enumerate().map(|(i, a)| {
                        let on = pinned.contains(&a.id);
                        let id = a.id.clone();
                        fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(60.))
                            .child(icons::icon(&[a.icon.as_str(), "application-x-executable"], 24., "▣"))
                            .child(div().flex().flex_col().flex_1().child(div().text_sm().child(a.name.clone())).child(div().text_xs().text_color(fluent::text2()).child(a.id.clone())))
                            .child(div().text_sm().text_color(fluent::text2()).child(if on { "Activado" } else { "Desactivado" }))
                            .child(div().id(("pin", i)).cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(p) = s.pinned.iter().position(|x| *x == id) { s.pinned.remove(p); } else { s.pinned.push(id.clone()); }
                                let data = s.pinned.join("\n") + "\n";
                                s.save_user("dock", data);
                                cx.notify();
                            })))
                    }))
                    .into_any_element()
            }
            Sec::Accounts => {
                let nu_admin = self.nu_admin;
                let auto = self.autologin.clone();
                let me = if self.user.is_empty() { "?".to_string() } else { self.user.clone() };
                let all = users();
                let others: Vec<_> = all.iter().filter(|(u, _)| *u != me).cloned().collect();
                let all_names: Vec<String> = all.iter().map(|u| u.0.clone()).collect();
                let buzzster = div().flex().flex_col().child(self.account_card(w, cx)).child(self.stats_card(cx));
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Cuentas"]))
                    .child(div().flex().items_center().gap_4().mb_4()
                        .child(fluent::avatar(88.))
                        .child(div().flex().flex_col().gap_1()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(me.to_uppercase()))
                            .child(div().text_sm().text_color(fluent::text2()).child("Cuenta local"))
                            .child(div().text_sm().text_color(fluent::text2()).child(if admin { "Administrador" } else { "Usuario estándar" }))))
                    .child(buzzster)
                    .child(lock())
                    .child(fluent::section("Otros usuarios"))
                    .when(others.is_empty(), |d| d.child(fluent::card().px_4().py_3().text_sm().text_color(fluent::text2()).child("No hay más usuarios en este equipo.")))
                    .children(others.into_iter().map(|(u, adm)| {
                        fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(60.))
                            .child(fluent::avatar(32.))
                            .child(div().flex().flex_col().flex_1().child(div().text_sm().child(u)).child(div().text_xs().text_color(fluent::text2()).child("Cuenta local")))
                            .child(div().text_xs().text_color(fluent::text2()).child(if adm { "Administrador" } else { "Usuario estándar" }))
                    }))
                    .child(expander(("x", 6), "user-add", "Agregar otro usuario", Some("Cada usuario tiene su propia carpeta y su propio escritorio".into()), open.contains("add"),
                        cx.listener(|s, _, w, cx| { s.toggle("add"); if s.open.contains("add") { s.nu_name.focus.focus(w, cx); } cx.notify(); }),
                        div().flex().flex_col().gap_3()
                            .child(form_row("Nombre de usuario", self.nu_name.render(w)))
                            .child(form_row("Contraseña", self.nu_pw1.render(w)))
                            .child(form_row("Confirmar contraseña", self.nu_pw2.render(w)))
                            .child(div().id("nu-admin").flex().items_center().gap_3().cursor_pointer().text_sm()
                                .on_click(cx.listener(|s, _, _, cx| { s.nu_admin = !s.nu_admin; cx.notify(); }))
                                .child(fluent::checkbox(nu_admin)).child("Administrador (puede cambiar la configuración del sistema)"))
                            .child(div().flex().justify_end().child(button("nu-create", "Agregar cuenta", Kind::Primary)
                                .on_click(cx.listener(|s, _, _, cx| { s.create_user(); cx.notify(); }))))))
                    .child(fluent::section("Opciones de inicio de sesión"))
                    .child(expander(("x", 7), "lock", "Iniciar sesión automáticamente",
                        Some(match &auto { Some(u) => format!("Activado: al encender se entra como {u} sin contraseña"), None => "Desactivado: se pide usuario y contraseña al encender".into() }),
                        open.contains("auto"), cx.listener(|s, _, _, cx| { s.toggle("auto"); cx.notify(); }),
                        div().flex().flex_col().gap_1()
                            .child(option(("al", 0), "No, pedir siempre la contraseña", auto.is_none(), cx.listener(|s, _, _, cx| {
                                if s.admin("autologin", "off", "Inicio de sesión automático desactivado") { s.autologin = None; } cx.notify();
                            })))
                            .children(all_names.into_iter().enumerate().map(|(i, u)| {
                                let un = u.clone();
                                option(("al", i + 1), &format!("Sí, entrar como {u}"), auto.as_deref() == Some(u.as_str()), cx.listener(move |s, _, _, cx| {
                                    if s.admin("autologin", &un, &format!("Inicio de sesión automático con {un}")) { s.autologin = Some(un.clone()); } cx.notify();
                                }))
                            }))))
                    .into_any_element()
            }
            Sec::Time => {
                let q = self.tz.text.to_lowercase();
                let cur = self.timezone.clone();
                let time = sys::run("date", &["+%H:%M"]).unwrap_or_default();
                let date = sys::run("date", &["+%A, %-d de %B de %Y"]).unwrap_or_default();
                let list: Vec<String> = if q.is_empty() {
                    let mut v = vec![cur.clone()];
                    v.extend(TZ_COMMON.iter().map(|s| s.to_string()).filter(|t| *t != cur && self.tz_all.contains(t)));
                    v
                } else { self.tz_all.iter().filter(|t| t.to_lowercase().replace('_', " ").contains(&q)).take(40).cloned().collect() };
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Hora e idioma"]))
                    .child(div().flex().items_end().gap_4().mb_4()
                        .child(div().text_size(px(44.)).font_weight(FontWeight::SEMIBOLD).child(time.trim().to_string()))
                        .child(div().pb_2().text_sm().text_color(fluent::text2()).child(date.trim().to_string())))
                    .child(lock())
                    .child(self.autotime_row(cx))
                    .child(expander(("x", 8), "globe", "Zona horaria", Some(cur.replace('_', " ")), open.contains("tz"),
                        cx.listener(|s, _, _, cx| { s.toggle("tz"); cx.notify(); }),
                        div().flex().flex_col().gap_1()
                            .child(div().mb_2().child(fluent::search_box(&self.tz, w)))
                            .when(q.is_empty(), |d| d.child(div().text_xs().text_color(fluent::text2()).mb_1().child("Zonas frecuentes · escribe para buscar entre todas")))
                            .children(list.into_iter().enumerate().map(|(i, t)| {
                                let active = t == cur;
                                let tz = t.clone();
                                option(("tz", i), &t.replace('_', " "), active, cx.listener(move |s, _, _, cx| {
                                    if s.admin("timezone", &tz, &format!("Zona horaria: {tz}")) { s.timezone = tz.clone(); }
                                    cx.notify();
                                }))
                            }))))
                    .child(link("kb", "keyboard", "Teclado", Some(format!("Distribución: {}", KEYMAPS.iter().find(|k| k.0 == self.keymap).map(|k| k.1).unwrap_or(&self.keymap))),
                        cx.listener(|s, _, _, cx| { s.go(Sec::Keyboard); cx.notify(); })))
                    .into_any_element()
            }
            Sec::Keyboard => {
                let cur = self.keymap.clone();
                div().flex().flex_col().gap_1()
                    .child(fluent::page_title(&["Hora e idioma", "Teclado"]))
                    .child(lock())
                    .child(expander(("x", 9), "keyboard", "Distribución del teclado", Some("En las consolas se aplica al momento; en el escritorio, al volver a iniciar sesión".into()), open.contains("kb"),
                        cx.listener(|s, _, _, cx| { s.toggle("kb"); cx.notify(); }),
                        div().flex().flex_col().gap_1().children(KEYMAPS.iter().enumerate().map(|(i, (code, name))| {
                            option(("km", i), &format!("{name}  ·  {code}"), *code == cur, cx.listener(move |s, _, _, cx| {
                                let label = KEYMAPS.iter().find(|k| k.0 == *code).map(|k| k.1).unwrap_or(code);
                                if s.admin("keymap", code, &format!("Teclado: {label}. En el escritorio se aplica al volver a iniciar sesión.")) { s.keymap = code.to_string(); }
                                cx.notify();
                            }))
                        }))))
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

fn os_pretty() -> String {
    let osr = fs::read_to_string("/etc/os-release").unwrap_or_default();
    osr.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|s| s.trim_matches('"').to_string()).unwrap_or_else(|| "BuzzOS".into())
}

/// Miniatura del escritorio: fondo con una barra de tareas en pequeño
fn desktop_preview(wp: Option<PathBuf>, w: f32, h: f32) -> gpui::Div {
    let bar = (h * 0.09).max(8.);
    div().w(px(w)).h(px(h)).flex_none().relative().rounded(px(6.)).overflow_hidden().border_4().border_color(rgb(0x111111)).bg(theme::accent_dim())
        .when_some(wp, |d, p| d.child(gpui::img(p).size_full()))
        .child(div().absolute().left(px(0.)).bottom(px(0.)).w_full().h(px(bar)).bg(gpui::rgba(0x202020e6)).flex().items_center().justify_center().gap(px(bar * 0.3))
            .child(div().size(px(bar * 0.55)).rounded(px(1.)).bg(theme::accent()))
            .children((0..4).map(move |_| div().size(px(bar * 0.55)).rounded(px(1.)).bg(gpui::rgba(0xffffff80)))))
}

/// Fila que lleva a otra página (con › a la derecha)
fn link(id: impl Into<gpui::ElementId>, icon: &str, title: &str, desc: Option<String>, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    div().id(id).cursor_pointer().on_click(f)
        .child(fluent::setting_row(icon, title.to_string(), desc, glyph("chevron-right", 16.)).hover(|s| s.bg(rgb(0x323232))))
}

/// Fila desplegable (Expander de Windows 11)
fn expander(id: (&'static str, usize), icon: &str, title: &str, desc: Option<String>, open: bool,
            f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, body: impl IntoElement) -> gpui::Div {
    fluent::card()
        .child(div().id(id).cursor_pointer().rounded(px(4.)).hover(|s| s.bg(rgb(0x323232))).on_click(f)
            .child(div().flex().items_center().gap_4().px_4().py_3().min_h(px(68.))
                .child(glyph(icon, 20.))
                .child(div().flex().flex_col().flex_1().gap(px(2.)).child(div().text_sm().child(title.to_string()))
                    .when_some(desc, |d, t| d.child(div().text_xs().text_color(fluent::text2()).child(t))))
                .child(glyph(if open { "chevron-down" } else { "chevron-right" }, 14.).when(open, |g| g.text_color(fluent::text2())))))
        .when(open, |d| d.child(div().border_t_1().border_color(gpui::rgba(0x0000004d)).px(px(56.)).py_4().child(body)))
}

fn kv_table(rows: Vec<(&'static str, String)>) -> gpui::Div {
    div().flex().flex_col().gap_2().children(rows.into_iter().map(|(k, v)| {
        div().flex().text_sm().child(div().w(px(200.)).text_color(fluent::text2()).child(k)).child(div().flex_1().child(v))
    }))
}

fn form_row(label: &str, field: impl IntoElement) -> gpui::Div {
    div().flex().items_center().child(div().w(px(200.)).text_sm().child(label.to_string())).child(field)
}

fn theme_icon(theme_name: &str, icon: &str) -> AnyElement {
    // buscar el icono dentro de ESE tema (vista previa), no del tema activo
    let base = PathBuf::from("/usr/share/icons").join(theme_name);
    let cands = ["scalable/places", "scalable/apps", "48x48/places", "48x48/apps", "64x64/apps", "64x64/places", "scalable"];
    for c in cands {
        for ext in ["svg", "png"] {
            let p = base.join(c).join(format!("{icon}.{ext}"));
            if p.exists() { return gpui::img(p).size(px(32.)).into_any_element(); }
        }
    }
    icons::icon(&[icon], 32., "▣")
}

fn option(id: (&'static str, usize), label: &str, on: bool,
          f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex().items_center().gap_3().px_2().py(px(6.)).rounded(px(4.)).cursor_pointer().text_sm()
        .hover(|s| s.bg(fluent::subtle()))
        .on_click(f).child(fluent::radio(on)).child(label.to_string())
}

impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top = self.sec.top();
        let msg = self.msg.clone();
        let page = self.page(w, cx);
        let menu = self.page_menu(cx);
        let me = if self.user.is_empty() { "?".to_string() } else { self.user.clone() };
        let role = if self.admin { "Administrador" } else { "Usuario estándar" };
        root()
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                let key = ev.keystroke.key.clone();
                let focused = s.fields().iter().any(|f| f.focus.is_focused(w));
                let in_query = s.query.focus.is_focused(w);
                if focused && key == "tab" {
                    let fs = s.fields();
                    let n = fs.iter().position(|f| f.focus.is_focused(w)).map(|i| (i + 1) % fs.len()).unwrap_or(0);
                    let h = fs[n].focus.clone(); drop(fs); h.focus(w, cx);
                } else if in_query && key == "enter" {
                    let q = s.query.text.to_lowercase();
                    if let Some((_, _, sec)) = INDEX.iter().find(|(t, d, _)| t.to_lowercase().contains(&q) || d.to_lowercase().contains(&q)) { s.go(*sec); }
                } else if in_query && key == "escape" {
                    s.query.text.clear();
                } else if focused && key == "enter" && s.page_enter(w, cx) {
                } else if key == "escape" && s.x.menu.is_some() {
                    s.x.menu = None;
                } else if focused && key == "enter" && s.sec == Sec::Accounts {
                    if s.nu_name.focus.is_focused(w) || s.nu_pw1.focus.is_focused(w) || s.nu_pw2.focus.is_focused(w) { s.create_user(); } else { s.bz_enter(w, cx); }
                } else if focused && key == "enter" && s.sec == Sec::System {
                    let h = s.host.text.trim().to_string();
                    s.admin("hostname", &h, &format!("El equipo ahora se llama «{h}»"));
                } else if let Some(f) = s.fields().into_iter().find(|f| f.focus.is_focused(w)) {
                    f.key(ev);
                }
                cx.notify();
            }))
            .child(div().flex().flex_1().min_h_0()
                // panel izquierdo: cuenta, buscador y categorías
                .child(div().w(px(290.)).flex_none().flex().flex_col().gap(px(2.)).px_3().pt_2()
                    .child(div().id("me").flex().items_center().gap_3().px_1().py_2().mb_2().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
                        .on_click(cx.listener(|s, _, _, cx| { s.go(Sec::Accounts); cx.notify(); }))
                        .child(fluent::avatar(60.))
                        .child(div().flex().flex_col().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(me)).child(div().text_xs().text_color(fluent::text2()).child(role))))
                    .child(div().mb_2().child(fluent::search_box(&self.query, w)))
                    .children(NAV.iter().enumerate().map(|(i, (s, name, ic, col))| {
                        let s = *s;
                        fluent::nav_item(("sec", i), glyph(ic, 18.).text_color(rgb(*col)), name.to_string(), s == top && self.query.text.is_empty())
                            .on_click(cx.listener(move |st, _, _, cx| { st.go(s); cx.notify(); }))
                    })))
                .child(div().id("page").flex_1().min_w_0().flex().flex_col().overflow_y_scroll().pl_4().pr_8().pb_8().pt_3()
                    .when_some(msg, |r, (ok, m)| r.child(div().mb_3().child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, m))))
                    .child(page)))
            .children(menu)
    }
}

/// Página inicial: `buzz-settings --page system|about|appearance|taskbar|accounts|time|keyboard|network|display|sound|power|storage|remote|apps|updates`
/// (la usan los menús contextuales del escritorio y de la barra de tareas)
fn start_page() -> Sec {
    let args: Vec<String> = std::env::args().collect();
    let name = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1))
        .or_else(|| args.iter().find_map(|a| a.strip_prefix("--page=").map(|_| a)))
        .map(|a| a.trim_start_matches("--page=").to_string()).unwrap_or_default();
    match name.as_str() {
        "about" => Sec::About, "appearance" | "personalization" => Sec::Appearance, "taskbar" => Sec::Taskbar,
        "accounts" => Sec::Accounts, "time" => Sec::Time, "keyboard" => Sec::Keyboard,
        "bluetooth" | "devices" => Sec::Devices, "network" | "wifi" => Sec::Network, "display" => Sec::Display, "sound" => Sec::Sound, "power" => Sec::Power,
        "storage" => Sec::Storage, "remote" => Sec::Remote, "apps" => Sec::Apps, "update" | "updates" => Sec::Updates, _ => Sec::System,
    }
}

fn main() {
    run_app("Configuración", 1100., 720., |w, cx| {
        let mut s = Settings::new(cx);
        s.refresh(true);
        s.query.focus.focus(w, cx);
        // refresco periódico (estado de la red, batería, cuenta atrás de la resolución…)
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            if this.update(cx, |s, cx| { s.bt_tick(s.sec == Sec::Devices, cx); if matches!(s.sec, Sec::Network | Sec::Display | Sec::Power | Sec::Sound | Sec::Accounts) { if s.sec == Sec::Accounts { s.bz_tick(); } cx.notify(); } }).is_err() { break; }
        }).detach();
        s
    });
}

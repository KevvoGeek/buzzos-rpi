//! Interfaz del shell, de estilo Fluent (Windows 11): barra de tareas centrada, menú Inicio,
//! configuración rápida, calendario y decoraciones de ventana. Cada capa se dibuja en memoria con tiny-skia.
use crate::draw::*;
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    desktop::Window,
    utils::{Logical, Point, Rectangle, Transform},
};
use crate::icons::Icons;
use std::{collections::HashMap, process::Command, time::{Instant, SystemTime}};
use tiny_skia::Pixmap;

#[path = "desk.rs"]
pub mod desk;

/// Ya no hay barra superior: las ventanas pueden llegar arriba del todo
pub const BAR_H: i32 = 0;
/// Barra de tareas (abajo)
pub const TB_H: i32 = 48;
pub const TITLE_H: i32 = 32;
/// Zona por fuera de la ventana donde se puede tirar del borde
pub const EDGE: i32 = 8;
const GAP: i32 = 12;

pub struct App { pub name: String, pub exec: String, pub id: String, pub icon: Option<Pixmap>, pub comment: String,
    /// tareas propias de la app («Nueva ventana de incógnito»…): nombre y orden
    pub acts: Vec<(String, String)>,
    /// su .desktop
    pub file: String }

#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    Launcher, Quick, Calendar, CalMove(i32), AllApps, Power,
    Launch(usize), Window(usize), Run(String), OpenFile(String),
    /// Win+P: cómo se usan las pantallas
    Project(String),
    Drives, Eject(String), Lock, Tablet, Night, Terminal, VolMute, VolBar, ShowDesktop, Logout, Reboot, Poweroff,
    // menús contextuales (clic derecho)
    Pin(String), Unpin(String), StartPin(String), StartUnpin(String), Refresh,
    /// mover un anclado de Inicio: -1, 1 o 0 (al principio)
    StartMove(String, i32),
    /// cerrar todas las ventanas de una app
    CloseAll(usize),
    WinMin(usize), WinMax(usize), WinClose(usize), Nop,
    // recortes
    SnipMode(u8), SnipCancel, RecStop, OpenCapture(String),
    Clip(u32), ClipDel(u32), ClipPin(u32), ClipClear,
    NoteAct(u32, String), NoteClose(u32), NotesClear, NoteDnd,
    // pantalla de bienvenida (buzz-dm)
    GUnlock, GUser(usize), GSubmit, GPower, GPoweroff, GReboot,
    /// «No» al permiso de administrador
    AskNo,
    /// Papelera del escritorio
    Trash,
    DeskSort,
}

/// Elemento de un menú contextual (clic derecho); `sep` dibuja una línea antes
#[derive(Clone, Debug, PartialEq)]
pub struct CtxItem { pub label: String, pub icon: &'static [&'static str], pub action: Action, pub sep: bool }
fn item(label: impl Into<String>, icon: &'static [&'static str], action: Action) -> CtxItem { CtxItem { label: label.into(), icon, action, sep: false } }
fn sep(mut i: CtxItem) -> CtxItem { i.sep = true; i }

/// Estado de la pantalla de bienvenida (`buzz-shell --greeter`, la lanza buzz-dm)
pub struct Greeter {
    /// (usuario, nombre para mostrar)
    pub users: Vec<(String, String)>,
    pub sel: usize,
    pub pw: String,
    /// false: pantalla de bloqueo (reloj); true: pedir contraseña
    pub unlocked: bool,
    pub error: Option<String>,
    pub busy: bool,
    pub power: bool,
    /// sesión bloqueada (Win+L): un solo usuario y la contraseña la comprueba buzz-unlock
    pub lock: bool,
    /// en vez de bloquear, se pide permiso para abrir un programa como administrador (admin.rs)
    pub ask: Option<crate::admin::Ask>,
    sent: String,
    done: bool,
    tx: std::sync::mpsc::Sender<String>,
    rx: std::sync::mpsc::Receiver<String>,
}

impl Greeter {
    pub fn new() -> Self {
        let mut users: Vec<(String, String)> = std::fs::read_to_string("/etc/passwd").unwrap_or_default().lines().filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let sh = f.get(6).copied().unwrap_or("");
            if !(1000..60000).contains(&uid) || sh.ends_with("nologin") || sh.ends_with("false") { return None; }
            let gecos = f.get(4).and_then(|g| g.split(',').next()).filter(|g| !g.trim().is_empty()).unwrap_or(f[0]);
            Some((f[0].to_string(), gecos.to_string()))
        }).collect();
        // sin usuarios normales (sistema live): root
        if users.is_empty() { users.push(("root".into(), "root".into())); }
        let last = std::fs::read_to_string(Self::last_path()).unwrap_or_default();
        let sel = users.iter().position(|(u, _)| *u == last.trim()).unwrap_or(0);
        // las respuestas de buzz-dm llegan por la entrada estándar
        let (tx, rx) = std::sync::mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            let tx = tx2;
            use std::io::BufRead;
            for l in std::io::stdin().lock().lines() { let Ok(l) = l else { break }; if tx.send(l).is_err() { break; } }
        });
        Greeter { users, sel, pw: String::new(), unlocked: false, error: None, busy: false, power: false, lock: false, ask: None, sent: String::new(), done: false, tx, rx }
    }
    /// Bloqueo de la sesión actual; None si el usuario no tiene contraseña con la que volver a entrar
    pub fn locked() -> Option<Self> {
        if !Command::new("/usr/bin/buzz-unlock").arg("--can").status().is_ok_and(|s| s.success()) { return None; }
        let user = status().user;
        let shown = std::fs::read_to_string("/etc/passwd").unwrap_or_default().lines().find_map(|l| { let f: Vec<&str> = l.split(':').collect();
            (f[0] == user).then(|| f.get(4).and_then(|g| g.split(',').next()).filter(|g| !g.trim().is_empty()).unwrap_or(f[0]).to_string()) }).unwrap_or_else(|| user.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        Some(Greeter { users: vec![(user, shown)], sel: 0, pw: String::new(), unlocked: false, error: None, busy: false, power: false, lock: true, ask: None, sent: String::new(), done: false, tx, rx })
    }
    fn last_path() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join("last-user")
    }
    /// Envía la contraseña a buzz-dm
    pub fn submit(&mut self) {
        if self.busy { return; }
        if self.lock {
            if self.ask.is_some() { if self.pw.is_empty() { return; } self.sent = self.pw.clone(); }
            let (pw, tx) = (std::mem::take(&mut self.pw), self.tx.clone());
            self.busy = true; self.error = None;
            std::thread::spawn(move || {
                use std::{io::Write, process::Stdio};
                let r = Command::new("/usr/bin/buzz-unlock").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().and_then(|mut c| { c.stdin.take().unwrap().write_all(pw.as_bytes())?; c.wait_with_output() });
                let _ = tx.send(match r {
                    Ok(o) if o.status.success() => "OK".into(),
                    Ok(o) => format!("FAIL {}", String::from_utf8_lossy(&o.stdout).trim()),
                    Err(e) => format!("FAIL {e}"),
                });
            });
            return;
        }
        let user = self.users[self.sel].0.clone();
        let _ = std::fs::write(Self::last_path(), &user);
        use std::io::Write;
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "AUTH {user}\t{}", self.pw);
        let _ = o.flush();
        self.busy = true; self.error = None;
    }
    pub fn request(&self, what: &str) {
        if self.lock { spawn(if what == "REBOOT" { "bpower reboot" } else { "bpower poweroff" }); return; }
        use std::io::Write;
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{what}");
        let _ = o.flush();
    }
    /// Respuesta de buzz-dm: true si cambió algo
    fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(l) = self.rx.try_recv() {
            changed = true;
            if l == "OK" { if self.lock { self.done = true; continue; } std::process::exit(0); }
            if let Some(m) = l.strip_prefix("FAIL ") { self.error = Some(m.to_string()); self.pw.clear(); self.sent.clear(); self.busy = false; }
        }
        changed
    }
    pub fn select(&mut self, i: usize) { if i != self.sel { self.sel = i; self.pw.clear(); self.error = None; } self.unlocked = true; self.power = false; }
}

#[derive(Clone)]
pub struct WinInfo { pub window: Window, pub title: String, pub app_id: String, pub focused: bool, pub minimized: bool }

pub struct Layer { pub buf: MemoryRenderBuffer, pub x: i32, pub y: i32 }

/// Archivo reciente para «Recomendado»
#[derive(Clone)]
pub struct Recent { pub path: String, pub name: String, pub when: SystemTime, pub dir: bool }

pub fn to_buffer(pm: &Pixmap) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(pm.data(), Fourcc::Abgr8888, (pm.width() as i32, pm.height() as i32), 1, Transform::Normal, None)
}

pub fn spawn(cmd: &str) {
    tracing::info!("lanzando: {cmd}");
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(format!("exec {cmd}")).env_remove("RUST_LOG").stdin(std::process::Stdio::null());
    // sin la consola desde la que arrancó la sesión: queda detrás del escritorio y, si algo pregunta ahí, nadie lo ve
    unsafe { std::os::unix::process::CommandExt::pre_exec(&mut c, || { libc::setsid(); Ok(()) }); }
    match c.spawn() {
        Ok(mut c) => { std::thread::spawn(move || { let _ = c.wait(); }); }
        Err(e) => tracing::warn!("no se pudo lanzar {cmd}: {e}"),
    }
}

/// Lee las aplicaciones de los archivos .desktop
pub fn load_apps(icons: &mut crate::icons::Icons) -> Vec<App> {
    let mut dirs = vec!["/usr/share/applications".to_string(), "/usr/local/share/applications".to_string()];
    if let Ok(h) = std::env::var("HOME") { dirs.push(format!("{h}/.local/share/applications")); }
    if let Ok(x) = std::env::var("BUZZ_SHELL_APPS") { dirs = vec![x]; }
    let mut apps: Vec<App> = vec![];
    let mut lists: Vec<(bool, Vec<std::path::PathBuf>)> = dirs.iter().map(|d| (false, std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect())).collect();
    lists.push((true, crate::winapps::files()));
    for (win, mut files) in lists {
        files.sort();
        for f in files {
            let Ok(txt) = std::fs::read_to_string(&f) else { continue };
            if win && !crate::winapps::is_wine(&txt) { continue; }
            let clean = |v: &str| if win { crate::winapps::command(&txt) } else { v.split_whitespace().filter(|a| !a.starts_with('%')).collect::<Vec<_>>().join(" ") };
            let (mut acts, mut in_act): (Vec<(String, String)>, bool) = (vec![], false);
            let (mut name, mut name_es, mut exec, mut icon, mut comment, mut hidden, mut in_entry) = (String::new(), String::new(), String::new(), String::new(), String::new(), false, false);
            for l in txt.lines() {
                let l = l.trim();
                if l.starts_with('[') {
                    in_entry = l == "[Desktop Entry]";
                    in_act = l.starts_with("[Desktop Action ");
                    if in_act { acts.push((String::new(), String::new())); }
                    continue;
                }
                let Some((k, v)) = l.split_once('=') else { continue };
                if let (true, Some(a)) = (in_act, acts.last_mut()) {
                    match k.trim() {
                        "Name" if a.0.is_empty() => a.0 = v.trim().into(), "Name[es]" => a.0 = v.trim().into(),
                        "Exec" => a.1 = clean(v), _ => {}
                    }
                }
                if !in_entry { continue; }
                match k.trim() {
                    "Name" => name = v.trim().into(),
                    "Name[es]" => name_es = v.trim().into(),
                    "Exec" => exec = clean(v),
                    "Icon" => icon = v.trim().into(),
                    "Comment" | "Comment[es]" => comment = v.trim().into(),
                    "NoDisplay" | "Hidden" => hidden |= v.trim() == "true",
                    "Type" => hidden |= v.trim() != "Application",
                    _ => {}
                }
            }
            if hidden || exec.is_empty() { continue; }
            let id = f.file_stem().unwrap().to_string_lossy().to_lowercase();
            // «Uninstall» lo usan muchos: el menú del programa forma parte del nombre
            let id = if win { format!("win:{}", f.to_string_lossy().rsplit_once("/applications/wine/").map_or(id.clone(), |x| x.1.trim_end_matches(".desktop").trim_start_matches("Programs/").to_lowercase())) } else { id };
            if win && apps.iter().any(|a| a.id.starts_with("win:") && a.name == name && a.exec == exec) { continue; }
            if apps.iter().any(|a| a.id == id) { continue; }
            apps.push(App { name: if name_es.is_empty() { name } else { name_es }, exec, icon: icons.get(&[&icon, &id, "application-x-executable"], 128), id, comment,
                acts: acts.into_iter().filter(|a| !a.0.is_empty() && !a.1.is_empty()).take(6).collect(), file: f.to_string_lossy().into_owned() });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Icono de la barra de tareas pulsado (y quizá arrastrándose)
pub struct TaskDrag { pub key: String, pub act: Action, pub start: i32, pub x: i32, pub moved: bool }

pub struct Shell {
    /// las pantallas; la primera es la principal
    pub rects: Vec<Rectangle<i32, Logical>>,
    /// dónde estaba cada una antes de un cambio
    pub placed: Vec<(String, Rectangle<i32, Logical>)>,
    /// iconos que dan las propias ventanas, por app_id
    pub win_icons: HashMap<String, Pixmap>,
    /// orden de los iconos de la barra en esta sesión, anclados y abiertos
    task_order: Vec<String>,
    pub task_drag: Option<TaskDrag>,
    /// puntero de cambio de tamaño, encima de un borde o tirando de él
    pub edge_cursor: Option<&'static str>,
    /// se está arrastrando el volumen
    pub vol_drag: bool,
    /// centro del icono de expulsar
    pub drives_x: i32,
    /// recién desbloqueado: hay que devolver el teclado a la ventana de delante
    pub just_unlocked: bool,
    vol_bar: (f32, f32),
    pub fonts: Fonts,
    pub icons: Icons,
    pub apps: Vec<App>,
    pub pinned: Vec<String>,
    /// menú Inicio abierto
    pub launcher: bool,
    pub query: String,
    /// configuración rápida abierta
    pub quick: bool,
    pub calendar: bool,
    pub cal_offset: i32,
    /// menú de apagado abierto, anclado en este punto (pantalla)
    pub power: Option<(i32, i32)>,
    /// dónde está el botón de apagado visible (para anclar su menú)
    pub power_anchor: Option<(i32, i32)>,
    /// menú contextual abierto: punto del clic y elementos
    pub ctx: Option<(i32, i32, Vec<CtxItem>)>,
    pub all_apps: bool,
    pub scroll: usize,
    pub night: bool,
    /// historial del portapapeles (Win+V)
    pub clips: crate::clip::Clips,
    /// capa de recorte abierta (Impr Pant / Win+Mayús+S)
    pub snip: Option<crate::snip::Snip>,
    /// aviso en la esquina
    /// notificaciones emergentes a la vista
    pub pops: Vec<crate::notify::Note>,
    pub note_scroll: usize,
    /// hay una ventana en pantalla completa delante
    pub full: bool,
    /// alguien controla el equipo por escritorio remoto
    pub remote: bool,
    /// grabando la pantalla desde entonces
    pub rec: Option<std::time::Instant>,
    pub tablet_forced: Option<bool>,
    /// modo TV (BuzzOS en la tele): sin barra, todo a pantalla completa y la tecla Inicio vuelve a buzz-tv
    pub tv: bool,
    /// modo TV: el reproductor está en una esquina
    pub pip: bool,
    /// Ratones conectados que se han movido. Algunos mandos dicen que también son ratón: por eso no basta con que esté conectado
    pub mice: std::collections::HashSet<String>,
    pub hover: Option<Action>,
    pub dirty: bool,
    pub minimized: Vec<Window>,
    pub size: (i32, i32),
    pub layers: Vec<Layer>,           // de arriba a abajo
    pub wallpaper: Option<Layer>,
    /// luz nocturna: velo cálido sobre todo
    pub night_layer: Option<Layer>,
    blur: Option<Pixmap>,
    pub hits: Vec<(Rectangle<i32, Logical>, Action)>,
    pub windows: Vec<WinInfo>,        // las de la barra, en el orden de Action::Window
    recent: Vec<Recent>,
    tray: String,
    clock: (String, String),
    apps_sig: String,
    apps_seen: bool,
    /// hay algo en la Papelera
    trash_full: bool,
    /// iconos del escritorio (detrás de las ventanas)
    desk: desk::Desk,
    /// programas recién instalados
    news: Vec<(String, SystemTime)>,
    cfg_sig: String,
    cfg_checked: Instant,
    /// Energía: apagar la pantalla / suspender tras tantos segundos sin usar el equipo (0 = nunca)
    pub screen_off: u64,
    pub sleep_after: u64,
    /// pantalla «apagada» por inactividad
    pub blank: bool,
    sig: String,
    pub cursors: HashMap<&'static str, (MemoryRenderBuffer, (i32, i32))>,
    /// modo pantalla de bienvenida
    pub greeter: Option<Greeter>,
}

/// Archivo de configuración: primero el del usuario (~/.config/buzz-shell, lo escribe Ajustes), luego /etc/buzz-shell
pub fn config_path(name: &str) -> Option<std::path::PathBuf> {
    let user = std::env::var("HOME").ok().map(|h| std::path::PathBuf::from(h).join(".config/buzz-shell").join(name));
    user.filter(|p| p.exists()).or_else(|| Some(std::path::Path::new("/etc/buzz-shell").join(name)).filter(|p| p.exists()))
}
/// Guarda (o quita, con None) un ajuste del usuario
pub fn set_config(name: &str, v: Option<&str>) {
    let Some(h) = std::env::var_os("HOME") else { return };
    let p = std::path::PathBuf::from(h).join(".config/buzz-shell").join(name);
    let _ = match v { Some(v) => std::fs::create_dir_all(p.parent().unwrap()).and_then(|_| std::fs::write(&p, v)), None => std::fs::remove_file(&p) };
}
pub fn config(name: &str) -> Option<String> { config_path(name).and_then(|p| std::fs::read_to_string(p).ok()) }

/// Firma de los archivos de configuración (ruta + fecha) para recargar en caliente
/// ~/.config/buzz-shell/power: «screen_off=MIN» y «sleep=MIN» (0 = nunca). Por defecto: pantalla a los 10 min, sin suspender
pub fn power_cfg() -> (u64, u64) {
    let c = config("power").unwrap_or_default();
    let get = |k: &str, d: u64| c.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(d);
    (get("screen_off=", 10) * 60, get("sleep=", 0) * 60)
}

fn config_sig() -> String {
    ["icon-theme", "dock", "accent", "wallpaper", "start", "power"].iter().map(|n| match config_path(n) {
        Some(p) => format!("{}:{:?};", p.display(), std::fs::metadata(&p).and_then(|m| m.modified()).ok()),
        None => ";".into(),
    }).collect()
}

/// Cambia al instalar o quitar programas. La carpeta de bpm se toca al final, cuando los iconos ya están en su sitio
fn apps_sig() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/bpm/local", &format!("{home}/.local/share/applications")].iter()
        .map(|d| format!("{:?};", std::fs::metadata(d).and_then(|m| m.modified()).ok())).collect::<String>() + &crate::winapps::stamp()
}

/// ¿Hay algo en la Papelera de la carpeta personal?
fn trash_full() -> bool {
    let d = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    std::fs::read_dir(d.join("Trash/files")).is_ok_and(|mut d| d.next().is_some())
}

fn load_accent() { set_accent(config("accent").and_then(|s| parse_hex(&s)).unwrap_or(DEFAULT_ACCENT)); }
fn wallpaper_style() -> String { config("wallpaper").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "haz".into()) }

/// Terminal: $BUZZ_TERMINAL, si no buzz-terminal, foot o weston-terminal
pub fn terminal() -> String {
    std::env::var("BUZZ_TERMINAL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let has = |b: &str| std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(b).exists());
        if has("buzz-terminal") { "buzz-terminal".into() } else if has("foot") { "foot".into() } else { "weston-terminal".into() }
    })
}

/// Guarda una lista en ~/.config/buzz-shell/NOMBRE (una entrada por línea)
pub fn save_lines(name: &str, v: &[String]) {
    let Ok(h) = std::env::var("HOME") else { return };
    let d = std::path::Path::new(&h).join(".config/buzz-shell");
    let _ = std::fs::create_dir_all(&d);
    if let Err(e) = std::fs::write(d.join(name), v.join("\n") + "\n") { tracing::warn!("no se pudo guardar {name}: {e}"); }
}

fn lines_of(name: &str) -> Option<Vec<String>> {
    config(name).map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect())
}
/// Una sola vez: quien tenía anclada la terminal de antes (foot) pasa a tener la de BuzzOS en el mismo sitio
fn migrate_terminal() {
    let Some(d) = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/buzz-shell")) else { return };
    let mark = d.join(".terminal");
    let Ok(t) = std::fs::read_to_string(d.join("dock")) else { return };
    if mark.exists() { return; }
    let has = t.lines().any(|l| l.trim() == "buzz-terminal");
    let v: Vec<String> = t.lines().filter_map(|l| if l.trim() != "foot" { Some(l.to_string()) } else if has { None } else { Some("buzz-terminal".into()) }).collect();
    if std::fs::write(&mark, "").is_ok() { save_lines("dock", &v); }
}

fn load_pinned() -> Vec<String> {
    lines_of("dock").unwrap_or_else(|| ["buzz-files", "brave-browser", "buzz-terminal", "buzz-store", "buzz-settings"].map(String::from).to_vec())
}

/// «Cerrar sesión»: deja una marca para que la sesión de consola termine y se pida usuario y contraseña
/// (aunque esté activo el inicio automático); la lee /etc/profile.d/buzz-session.sh
pub fn mark_logout() {
    if let Ok(d) = std::env::var("XDG_RUNTIME_DIR") { let _ = std::fs::write(std::path::Path::new(&d).join("buzz-logout"), b""); }
}

/// Comillas simples para /bin/sh
fn sh_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// Archivos modificados hace poco en la carpeta personal (sin ocultos, 3 niveles)
/// Programas instalados después de la primera vez que se miró: (id, cuándo). La lista de los ya vistos va en «vistas»
fn new_apps(apps: &[App]) -> Vec<(String, SystemTime)> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let old: Option<HashMap<String, u64>> = lines_of("vistas").map(|v| v.iter().filter_map(|l| l.rsplit_once(' ').and_then(|(a, t)| Some((a.to_string(), t.parse().ok()?)))).collect());
    // la primera vez nada es nuevo
    let seen: Vec<(String, u64)> = apps.iter().map(|a| (a.id.clone(), match &old { None => 0, Some(m) => m.get(&a.id).copied().unwrap_or(now) })).collect();
    if old.as_ref().is_none_or(|m| m.len() != seen.len() || seen.iter().any(|s| !m.contains_key(&s.0))) {
        save_lines("vistas", &seen.iter().map(|(a, t)| format!("{a} {t}")).collect::<Vec<_>>());
    }
    let mut v: Vec<_> = seen.into_iter().filter(|s| now.saturating_sub(s.1) < 7 * 86400).collect();
    v.sort_by_key(|s| std::cmp::Reverse(s.1));
    v.into_iter().map(|(a, t)| (a, SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(t))).collect()
}

fn recent_files() -> Vec<Recent> {
    let Ok(home) = std::env::var("HOME") else { return vec![] };
    let mut out = vec![];
    let mut todo = vec![(std::path::PathBuf::from(&home), 0)];
    let mut seen = 0;
    while let Some((d, depth)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            seen += 1; if seen > 4000 { break; }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') { continue; }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() { if depth < 3 { todo.push((e.path(), depth + 1)); } continue; }
            if let Ok(t) = m.modified() { out.push(Recent { path: e.path().to_string_lossy().into_owned(), name, when: t, dir: false }); }
        }
    }
    out.sort_by(|a, b| b.when.cmp(&a.when));
    out.truncate(6);
    out
}

fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s { 0..=59 => "ahora mismo".into(), 60..=3599 => format!("hace {} min", s / 60), 3600..=86399 => format!("hace {} h", s / 3600),
        86400..=172799 => "ayer".into(), _ => format!("hace {} días", s / 86400) }
}

fn file_icon(path: &str, dir: bool) -> Vec<&'static str> {
    if dir { return vec!["folder"]; }
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "svg" | "gif" | "webp" => vec!["image-x-generic"],
        "rs" | "sh" | "py" | "toml" | "json" | "c" | "h" | "js" => vec!["text-x-script", "text-x-generic"],
        "pdf" => vec!["application-pdf", "text-x-generic"],
        "exe" | "msi" | "bat" | "lnk" => vec!["application-x-ms-dos-executable", "application-x-executable"],
        "tar" | "zst" | "gz" | "xz" | "bpk" | "zip" => vec!["package-x-generic", "application-x-archive"],
        "mp3" | "ogg" | "flac" | "wav" => vec!["audio-x-generic"],
        "mp4" | "mkv" | "webm" => vec!["video-x-generic"],
        _ => vec!["text-x-generic"],
    }
}

/// Abre un archivo: carpetas e imágenes en Archivos, el resto en el editor
const BROWSER: &str = "/usr/bin/brave-browser";
const BROWSER_EXTS: [&str; 10] = ["html", "htm", "xhtml", "pdf", "png", "jpg", "jpeg", "svg", "gif", "webp"];

pub fn open_file(path: &str) {
    let p = std::path::Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // acceso directo a un programa de Windows en el escritorio
    if let Some(c) = crate::winapps::shortcut(p) { return spawn(&c); }
    if ["exe", "msi", "bat", "lnk"].contains(&ext.as_str()) && std::path::Path::new("/usr/bin/buzz-wine").exists() { return spawn(&format!("buzz-wine {}", sh_quote(path))); }
    if p.is_dir() { spawn(&format!("buzz-files {}", sh_quote(path))); }
    else if ["zip", "7z", "rar", "tar", "tgz", "txz", "gz", "xz", "bz2", "zst", "bpk", "iso"].contains(&ext.as_str()) && std::path::Path::new("/usr/bin/buzz-archive").exists() { spawn(&format!("buzz-archive {}", sh_quote(path))); }
    else if let Some(app) = [("docx doc docm odt rtf", "wordcraft"), ("xlsx xls xlsm ods csv tsv", "gridcraft"), ("pptx ppt pptm ppsx odp", "deckcraft")].iter()
        .find(|x| x.0.split(' ').any(|k| k == ext) && std::path::Path::new("/usr/bin").join(x.1).exists()).map(|x| x.1) { spawn(&format!("{app} {}", sh_quote(path))); }
    else if let Some(app) = [("png apng jpg jpeg jfif gif webp bmp tif tiff ico svg tga qoi hdr", "buzz-photos"), ("mp3 flac ogg oga opus m4a m4b aac wav aif aiff mka weba", "buzz-music"), ("mp4 m4v mkv webm avi mov mpg mpeg wmv flv ogv 3gp ts m2ts mts vob divx", "buzz-video"), ("mp4 m4v mkv webm avi mov mpg mpeg wmv flv ogv 3gp", "mpv")].iter()
        .find(|x| x.0.split(' ').any(|k| k == ext) && std::path::Path::new("/usr/bin").join(x.1).exists()).map(|x| x.1) { spawn(&format!("{app} {}", sh_quote(path))); }
    // el navegador, si está instalado, abre páginas y PDF
    else if BROWSER_EXTS.contains(&ext.as_str()) && std::path::Path::new(BROWSER).exists() { spawn(&format!("{BROWSER} {}", sh_quote(path))); }
    else if ["png", "jpg", "jpeg", "svg", "gif", "webp", "pdf", "mp3", "ogg", "mp4", "mkv"].contains(&ext.as_str()) {
        spawn(&format!("buzz-files {}", sh_quote(&p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default())));
    } else if std::path::Path::new("/usr/bin/buzz-edit").exists() { spawn(&format!("buzz-edit {}", sh_quote(path))); }
    else { spawn(&format!("{} -e bedit {}", terminal(), sh_quote(path))); }
}

const DIAS: [&str; 7] = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
const MESES: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];

/// Fondo de un botón según el estado del ratón (estilo Fluent: velos blancos muy suaves)
pub(crate) fn hover_bg(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, hov: bool, active: bool) {
    if active { round_rect(pm, x, y, w, h, r, rgba(0xffffff, if hov { 0.12 } else { 0.08 })); round_rect_stroke(pm, x + 0.5, y + 0.5, w - 1.0, h - 1.0, r, rgba(0xffffff, 0.06), 1.0); }
    else if hov { round_rect(pm, x, y, w, h, r, rgba(0xffffff, 0.07)); }
}

impl Shell {
    /// Si Ajustes cambió algo (tema de iconos, barra, color, fondo), recargar (como mucho cada 2 s)
    fn check_config(&mut self) {
        if self.cfg_checked.elapsed() < std::time::Duration::from_secs(2) { return; }
        self.cfg_checked = Instant::now();
        // la red y la batería cambian sin que cambie nada más: se miran aquí, cada 2 s
        if !self.apps_seen && self.greeter.is_none() { self.apps_seen = true; self.news = new_apps(&self.apps); }
        let st = status();
        let tray = format!("{:?}{:?}", st.net, st.battery);
        if tray != self.tray { self.tray = tray; self.dirty = true; }
        self.trash_full = trash_full();
        if self.greeter.is_none() { self.desk_scan(); }
        let a = apps_sig();
        if a != self.apps_sig {
            tracing::info!("programas instalados o quitados: recargo la lista");
            self.apps_sig = a;
            self.icons = Icons::new();
            self.apps = load_apps(&mut self.icons);
            self.apps_seen = false;
            // un menú abierto apunta a las apps por su posición en la lista anterior
            self.ctx = None;
            self.dirty = true;
        }
        let sig = config_sig();
        if sig == self.cfg_sig { return; }
        tracing::info!("configuración cambiada: recargo iconos, barra, color y fondo");
        self.cfg_sig = sig;
        load_accent();
        self.icons = Icons::new();
        self.apps = load_apps(&mut self.icons);
        let pinned = load_pinned();
        if pinned != self.pinned { self.pinned = pinned; self.task_order.clear(); }
        (self.screen_off, self.sleep_after) = power_cfg();
        self.wallpaper = None;
        self.dirty = true;
    }

    pub fn new() -> Self {
        load_accent();
        migrate_terminal();
        let pinned = load_pinned();
        let tablet_forced = std::env::var("BUZZ_SHELL_TABLET").ok().or_else(|| config("tableta")).map(|v| v.trim() == "1");
        let mut icons = Icons::new();
        let apps = load_apps(&mut icons);
        let mut s = Shell { clips: crate::clip::Clips::load(), task_order: vec![], task_drag: None, edge_cursor: None, just_unlocked: false, drives_x: 0, vol_drag: false, vol_bar: (0.0, 1.0), fonts: Fonts::new(), icons, apps, pinned, launcher: false, query: String::new(), quick: false, calendar: false, cal_offset: 0,
            power: None, power_anchor: None, ctx: None, all_apps: false, scroll: 0, night: config("luz-nocturna").is_some(), snip: None, rec: None, pops: vec![], note_scroll: 0, full: false, remote: false, tablet_forced, pip: false, mice: Default::default(), tv: std::env::var("BUZZ_SHELL_TV").is_ok_and(|v| v == "1"),
            hover: None, dirty: true, minimized: vec![], size: (0, 0), layers: vec![], wallpaper: None, night_layer: None, blur: None, hits: vec![], windows: vec![],
            rects: vec![], placed: vec![], win_icons: HashMap::new(), recent: vec![], tray: String::new(), clock: Default::default(), sig: String::new(), cursors: HashMap::new(), apps_sig: apps_sig(), apps_seen: false, trash_full: false, desk: Default::default(), news: vec![], cfg_sig: config_sig(), cfg_checked: Instant::now(), greeter: None,
            screen_off: power_cfg().0, sleep_after: power_cfg().1, blank: false };
        s.make_cursors();
        s
    }

    /// Luz nocturna: se recuerda al reiniciar
    pub fn set_night(&mut self, on: bool) { if on != self.night { self.night = on; self.dirty = true; set_config("luz-nocturna", on.then_some("1")); } }
    pub fn set_tablet(&mut self, on: bool) { self.tablet_forced = Some(on); set_config("tableta", Some(if on { "1" } else { "0" })); }
    /// Modo tableta: ventanas a pantalla completa y sin decoración
    pub fn tablet(&self) -> bool { if self.tv { return true; } self.tablet_forced.unwrap_or(self.size.0 > 0 && self.size.0 < 1000) }

    /// Zona útil para ventanas (todo menos la barra de tareas)
    pub fn work_area(&self) -> Rectangle<i32, Logical> {
        if self.tv { return Rectangle::new((0, 0).into(), (self.size.0, self.size.1.max(100)).into()); }
        Rectangle::new((0, 0).into(), (self.size.0, (self.size.1 - TB_H).max(100)).into())
    }

    /// ¿Es la barra de tareas? (solo la hay en la pantalla principal)
    pub fn on_bar(&self, p: Point<i32, Logical>) -> bool { !self.tv && (0..self.size.0).contains(&p.x) && (self.size.1 - TB_H..self.size.1).contains(&p.y) }
    pub fn size_hint(&mut self, s: (i32, i32)) { if s != self.size { self.size = s; self.wallpaper = None; } }
    pub fn any_popup(&self) -> bool { self.launcher || self.quick || self.calendar || self.power.is_some() || self.ctx.is_some() || self.clips.open }
    pub fn close_popups(&mut self) {
        self.launcher = false; self.quick = false; self.calendar = false; self.power = None; self.ctx = None; self.clips.open = false;
        self.all_apps = false; self.scroll = 0; self.query.clear(); self.dirty = true;
    }
    /// Abre o cierra el menú Inicio
    pub fn toggle_start(&mut self) {
        let open = !self.launcher;
        self.close_popups();
        if open { self.launcher = true; self.recent = recent_files(); if self.greeter.is_none() { self.news = new_apps(&self.apps); } }
    }

    pub fn hit(&self, p: Point<f64, Logical>) -> Option<Action> {
        if self.bar_hidden() && self.pops.is_empty() { return None; }
        let p = p.to_i32_round::<i32>();
        self.hits.iter().find(|(r, _)| r.contains(p)).map(|(_, a)| a.clone())
    }
    /// Con una ventana en pantalla completa la barra no se ve, salvo que se abra un menú (tecla Windows)
    pub fn bar_hidden(&self) -> bool { (self.full || self.tv) && !self.any_popup() }
    /// ¿El punto está sobre la interfaz del shell (y no sobre una ventana)?
    pub fn covers(&self, p: Point<f64, Logical>) -> bool {
        if self.greeter.is_some() { return true; }
        if self.bar_hidden() { return self.hit(p).is_some(); }
        let pi = p.to_i32_round::<i32>();
        self.on_bar(pi) || self.hit(p).is_some()
            || (self.launcher && self.start_rect().contains(pi))
            || (self.quick && self.quick_rect().contains(pi))
            || (self.calendar && (self.cal_rect().contains(pi) || self.notes_rect().contains(pi)))
            || self.power.is_some_and(|_| self.power_rect().contains(pi))
            || (self.clips.open && self.clip_rect().contains(pi))
            || self.ctx.is_some() && self.ctx_rect().contains(pi)
    }
    // ------------------------------------------------------------ menús contextuales
    const CTX_ROW: i32 = 36;
    const CTX_SEP: i32 = 9;
    pub fn ctx_rect(&self) -> Rectangle<i32, Logical> {
        let Some((x, y, items)) = &self.ctx else { return Rectangle::default() };
        let w = 250.max(items.iter().map(|i| i.label.chars().count() as i32 * 7 + 70).max().unwrap_or(0)).min(420);
        let h = 8 + items.iter().map(|i| Self::CTX_ROW + if i.sep { Self::CTX_SEP } else { 0 }).sum::<i32>();
        // dentro de la pantalla donde se abrió
        let s = self.rects.iter().find(|r| r.contains((*x, *y))).copied().unwrap_or(Rectangle::from_size(self.size.into()));
        let nx = if x + w > s.loc.x + s.size.w - 4 { (x - w).max(s.loc.x + 4) } else { *x };
        let ny = if y + h > s.loc.y + s.size.h - 4 { (y - h).max(s.loc.y + 4) } else { *y };
        Rectangle::new((nx, ny).into(), (w, h).into())
    }
    /// Win+P
    pub fn project_menu(&self) -> Vec<CtxItem> {
        let p = |s: &str| Action::Project(s.into());
        vec![item("Solo pantalla principal", &["computer", "video-display"], p("first")), item("Duplicado", &["edit-copy", "video-display"], p("mirror")),
            item("Ampliar", &["video-display"], p("extend")), item("Solo segunda pantalla", &["video-display"], p("second")),
            sep(item("Configuración de pantalla", &["preferences-desktop-display", "preferences-system"], Action::Run("buzz-settings --page display".into())))]
    }
    /// Abre un menú contextual en (x, y)
    pub fn open_ctx(&mut self, x: i32, y: i32, items: Vec<CtxItem>) {
        // el menú Inicio sigue abierto detrás si el clic fue dentro de él
        let keep_start = self.launcher && self.start_rect().contains((x, y));
        self.close_popups();
        if keep_start { self.launcher = true; }
        if !items.is_empty() { self.ctx = Some((x, y, items)); }
        self.dirty = true;
    }
    /// Clic derecho en el escritorio
    pub fn trash_menu(&self) -> Vec<CtxItem> {
        let mut v = vec![item("Abrir", &["document-open", "folder-open"], Action::Trash)];
        if self.trash_full { v.push(sep(item("Vaciar Papelera de reciclaje", &["edit-delete", "user-trash"], Action::Run("buzz-files --empty-trash".into())))); }
        v
    }
    pub fn desktop_menu(&self) -> Vec<CtxItem> {
        vec![
            item("Actualizar", &["view-refresh", "reload"], Action::Refresh),
            sep(item("Abrir en Terminal", &["utilities-terminal", "terminal"], Action::Terminal)),
            item("Explorador de archivos", &["system-file-manager", "folder"], Action::Run("buzz-files".into())),
            item("Ordenar iconos", &["view-sort-ascending", "view-grid"], Action::DeskSort),
            sep(item("Configuración de pantalla", &["preferences-desktop-display", "video-display"], Action::Run("buzz-settings --page system".into()))),
            item("Personalizar", &["preferences-desktop-theme", "preferences-desktop-wallpaper"], Action::Run("buzz-settings --page appearance".into())),
        ]
    }
    /// Clic derecho en una zona vacía de la barra de tareas
    /// Icono de expulsar: un renglón por cada disco o móvil abierto
    pub fn drives_menu(&self) -> Vec<CtxItem> {
        let v = crate::tray::get();
        let mut m: Vec<CtxItem> = v.iter().map(|d| item(format!("Expulsar {}", d.name), &["media-eject"], Action::Eject(d.id.clone()))).collect();
        if let Some(l) = m.pop() { m.push(sep(l)); }
        m.extend(v.iter().filter_map(|d| Some(item(format!("Abrir {}", d.name), &["folder-open", "folder"], Action::OpenFile(d.at.as_ref()?.display().to_string())))));
        m
    }
    pub fn taskbar_menu(&self) -> Vec<CtxItem> {
        vec![
            item("Administrador de tareas", &["utilities-system-monitor", "gnome-system-monitor"], Action::Run("buzz-monitor".into())),
            sep(item("Configuración de la barra de tareas", &["preferences-desktop", "preferences-system"], Action::Run("buzz-settings --page taskbar".into()))),
        ]
    }
    fn pin_items(&self, a: usize) -> [CtxItem; 2] {
        let id = self.apps[a].id.clone();
        [if self.start_pins().contains(&a) { item("Desanclar de Inicio", &["window-unpin", "list-remove"], Action::StartUnpin(id.clone())) }
            else { item("Anclar a Inicio", &["window-pin", "list-add"], Action::StartPin(id.clone())) },
         if self.pinned.contains(&id) { item("Desanclar de la barra de tareas", &["window-unpin", "list-remove"], Action::Unpin(id)) }
            else { item("Anclar a la barra de tareas", &["window-pin", "list-add"], Action::Pin(id)) }]
    }
    /// Tareas que ofrece la propia app
    fn act_items(&self, a: usize) -> Vec<CtxItem> { self.apps[a].acts.iter().map(|(n, e)| item(n.clone(), &["window-new", "list-add"], Action::Run(e.clone()))).collect() }
    /// Las apps de BuzzOS vienen con el sistema: no se ofrecen para desinstalar
    fn uninstall(&self, a: usize) -> Option<CtxItem> {
        let x = &self.apps[a];
        (!x.id.starts_with("buzz") && x.file.starts_with("/usr/share/")).then(|| sep(item("Desinstalar…", &["edit-delete", "user-trash"], Action::Run(format!("buzz-store --owner {}", sh_quote(&x.file))))))
    }
    /// Clic derecho en un botón de la barra de tareas
    pub fn task_menu(&self, app: Option<usize>, win: Option<usize>) -> Vec<CtxItem> {
        let mut v = vec![];
        if let Some(a) = app {
            v.extend(self.act_items(a));
            let open = item(if win.is_some() { format!("Abrir otra ventana de {}", self.apps[a].name) } else { self.apps[a].name.clone() }, &["window-new", "system-run"], Action::Launch(a));
            v.push(if v.is_empty() { open } else { sep(open) });
            let [s, b] = self.pin_items(a);
            v.push(sep(b)); v.push(s);
        }
        if let Some(w) = win.and_then(|i| self.windows.get(i)) {
            let i = win.unwrap();
            let max = crate::state::Buzz::is_maximized(&w.window);
            v.push(sep(if w.minimized { item("Mostrar", &["window-restore"], Action::Window(i)) } else { item("Minimizar", &["window-minimize"], Action::WinMin(i)) }));
            v.push(item(if max { "Restaurar" } else { "Maximizar" }, &["window-restore", "window-maximize"], Action::WinMax(i)));
            v.push(sep(item("Cerrar ventana", &["window-close", "application-exit"], Action::WinClose(i))));
            let n = app.map_or(0, |a| self.windows.iter().filter(|w| self.app_for(w) == Some(a)).count());
            if let (Some(a), 2..) = (app, n) { v.push(item(format!("Cerrar las {n} ventanas"), &["window-close", "application-exit"], Action::CloseAll(a))); }
        }
        v
    }
    /// Clic derecho en una app del menú Inicio
    pub fn start_menu_for(&self, a: usize) -> Vec<CtxItem> {
        let mut v = vec![item("Abrir", &["document-open", "system-run"], Action::Launch(a))];
        v.extend(self.act_items(a));
        let [s, b] = self.pin_items(a);
        v.push(sep(s)); v.push(b);
        // ordenar los anclados, en la página principal de Inicio
        let pins = self.start_pins();
        if let (Some(k), true) = (pins.iter().position(|p| *p == a), self.query.is_empty() && !self.all_apps) {
            let id = self.apps[a].id.clone();
            let mut m = vec![];
            if k > 0 { m.push(item("Mover al principio", &["go-first", "go-top"], Action::StartMove(id.clone(), 0))); m.push(item("Mover a la izquierda", &["go-previous"], Action::StartMove(id.clone(), -1))); }
            if k + 1 < pins.len() { m.push(item("Mover a la derecha", &["go-next"], Action::StartMove(id, 1))); }
            if !m.is_empty() { m[0].sep = true; }
            v.extend(m);
        }
        v.extend(self.uninstall(a));
        v
    }
    /// Clic derecho en un archivo de «Recomendado»
    pub fn recent_menu(&self, p: &str) -> Vec<CtxItem> {
        let dir = std::path::Path::new(p).parent().map(|d| d.display().to_string()).unwrap_or_default();
        vec![item("Abrir", &["document-open", "system-run"], Action::OpenFile(p.into())), item("Abrir la carpeta que lo contiene", &["folder-open", "folder"], Action::OpenFile(dir))]
    }
    pub fn start_move(&mut self, id: &str, d: i32) {
        let mut ids: Vec<String> = self.start_pins().iter().map(|&i| self.apps[i].id.clone()).collect();
        let Some(k) = ids.iter().position(|x| x == id) else { return };
        let x = ids.remove(k);
        ids.insert(if d == 0 { 0 } else { (k as i32 + d).clamp(0, ids.len() as i32) as usize }, x);
        save_lines("start", &ids);
    }
    /// Clic derecho en la barra de título de una ventana
    pub fn window_menu(&self, i: usize, maximized: bool) -> Vec<CtxItem> {
        vec![
            item(if maximized { "Restaurar" } else { "Maximizar" }, &["window-restore", "window-maximize"], Action::WinMax(i)),
            item("Minimizar", &["window-minimize"], Action::WinMin(i)),
            sep(item("Cerrar", &["window-close", "application-exit"], Action::WinClose(i))),
        ]
    }
    /// Anclar o desanclar en la barra de tareas (se guarda en ~/.config/buzz-shell/dock, como hace Configuración)
    pub fn set_pinned(&mut self, id: &str, on: bool) {
        self.pinned.retain(|p| p != id);
        if on { self.pinned.push(id.to_string()); }
        save_lines("dock", &self.pinned);
    }
    pub fn set_start_pinned(&mut self, id: &str, on: bool) {
        let mut ids: Vec<String> = self.start_pins().iter().map(|&i| self.apps[i].id.clone()).collect();
        ids.retain(|p| p != id);
        if on { ids.insert(0, id.to_string()); }
        save_lines("start", &ids);
    }
    fn start_rect(&self) -> Rectangle<i32, Logical> {
        let (w, h) = (640.min(self.size.0 - 2 * GAP), 700.min(self.size.1 - TB_H - 2 * GAP));
        Rectangle::new(((self.size.0 - w) / 2, self.size.1 - TB_H - GAP - h).into(), (w, h).into())
    }
    fn quick_rect(&self) -> Rectangle<i32, Logical> {
        let (w, h) = (360, 330 + if crate::volume::get().is_some() { 44 } else { 0 });
        Rectangle::new((self.size.0 - w - GAP, self.size.1 - TB_H - GAP - h).into(), (w, h).into())
    }
    fn cal_rect(&self) -> Rectangle<i32, Logical> {
        let (w, h) = (340, 390);
        Rectangle::new((self.size.0 - w - GAP, self.size.1 - TB_H - GAP - h).into(), (w, h).into())
    }
    fn power_rect(&self) -> Rectangle<i32, Logical> {
        let (ax, ay) = self.power.unwrap_or((0, 0));
        let (w, h) = (210, 4 * 40 + 12);
        Rectangle::new(((ax - w + 30).clamp(4, self.size.0 - w - 4), ay - h - 6).into(), (w, h).into())
    }

    pub fn filtered(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        let mut v: Vec<usize> = (0..self.apps.len()).filter(|&i| q.is_empty() || self.apps[i].name.to_lowercase().contains(&q)
            || self.apps[i].id.contains(&q) || self.apps[i].comment.to_lowercase().contains(&q)).collect();
        // primero las que empiezan por la búsqueda
        v.sort_by_key(|&i| !self.apps[i].name.to_lowercase().starts_with(&q));
        v
    }

    /// Apps ancladas en Inicio: archivo «start» o, si no hay, las de la barra y luego el resto
    fn start_pins(&self) -> Vec<usize> {
        let ids = lines_of("start").unwrap_or_else(|| {
            let mut v = self.pinned.clone();
            v.extend(self.apps.iter().map(|a| a.id.clone()).filter(|id| !self.pinned.contains(id)));
            v
        });
        ids.iter().filter_map(|id| self.apps.iter().position(|a| &a.id == id)).take(18).collect()
    }

    pub fn app_for_ids(&self, app_id: &str, title: &str) -> Option<usize> {
        // la ventana de una sesión remota es de «Conexión a Escritorio remoto»
        let app_id = if app_id == "buzz-rdp-session" { "buzz-rdp" } else { app_id };
        // el programa de verdad de GParted se llama de otra forma que su .desktop
        let app_id = if app_id.eq_ignore_ascii_case("gpartedbin") { "gparted" } else { app_id };
        let id = app_id.to_lowercase();
        let t = title.to_lowercase();
        let exe = |a: &App| a.exec.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_lowercase();
        // primero el .desktop con ese id exacto (foot → foot.desktop, no bedit.desktop que también ejecuta foot)
        let by_id = |a: &App| a.id.to_lowercase() == id || id.ends_with(&format!(".{}", a.id.to_lowercase()));
        if id.is_empty() { return self.apps.iter().position(|a| !t.is_empty() && t == a.name.to_lowercase()); }
        self.apps.iter().position(by_id)
            .or_else(|| self.apps.iter().position(|a| exe(a) == id))
            // Wine se presenta con el nombre del .exe; un «Desinstalar» que use el mismo no cuenta
            .or_else(|| id.ends_with(".exe").then(|| self.apps.iter().position(|a| a.id.starts_with("win:") && crate::winapps::exe_of(&a.exec) == id)).flatten())
            .or_else(|| self.apps.iter().position(|a| !t.is_empty() && t == a.name.to_lowercase()))
    }
    pub fn app_for(&self, w: &WinInfo) -> Option<usize> { self.app_for_ids(&w.app_id, &w.title) }
    /// Icono pequeño para la barra de título
    pub fn title_icon(&self, app_id: &str, title: &str) -> Option<Pixmap> {
        self.app_for_ids(app_id, title).and_then(|i| self.apps[i].icon.clone()).or_else(|| self.win_icons.get(app_id).cloned())
    }

    /// Vuelve a dibujar las capas si cambió algo (ventanas, hora, estado)
    pub fn update(&mut self, wins: Vec<WinInfo>, size: (i32, i32)) {
        self.check_config();
        if self.greeter.is_none() { self.draw_desk(); }
        let now = chrono::Local::now();
        let clock = (now.format("%H:%M").to_string(), now.format("%d/%m/%Y").to_string());
        if let Some(g) = self.greeter.as_mut() { if g.poll() { self.dirty = true; } }
        if let Some(g) = self.greeter.take_if(|g| g.done) { if let Some(a) = g.ask { a.launch(g.sent); } self.just_unlocked = true; self.dirty = true; }
        let hold = match &self.hover { Some(Action::NoteAct(id, _) | Action::NoteClose(id)) => Some(*id), _ => None };
        crate::notify::tick(hold);
        // a pantalla completa (vídeos, juegos) solo saltan los urgentes; con el centro abierto, ninguno
        let (quiet, open) = (self.bar_hidden(), self.calendar);
        self.pops = crate::notify::all().into_iter().filter(|n| n.until.is_some() && !open && (!quiet || n.urgent)).collect();
        if self.pops.len() > 3 { self.pops.drain(..self.pops.len() - 3); }
        let gsig = self.greeter.as_ref().map(|g| format!("{}|{}|{}|{:?}|{}|{}|{}", g.sel, g.pw.len(), g.unlocked, g.error, g.busy, g.power,
            if g.busy { (std::time::UNIX_EPOCH.elapsed().map(|d| d.as_millis()).unwrap_or(0) / 120) as u64 } else { 0 })).unwrap_or_default();
        let sig = gsig + &format!("{:?}|{:?}|{}|{}|{}|{}|{:?}|{}|{}|{}|{:?}|{:?}|{}|{}", size, clock, self.launcher, self.quick, self.calendar, self.cal_offset,
            (&self.power, self.ctx.as_ref().map(|c| (c.0, c.1, c.2.len()))), self.all_apps, self.scroll, self.night, self.hover, self.tablet_forced, self.query, self.recent.len())
            + &format!("{}{:?}{:?}", self.blank, crate::tray::get(), self.rec.map(|t| t.elapsed().as_secs())) + &self.snip_sig() + &self.clips.sig() + &format!("{}/{}/{}/{}", crate::notify::generation(), crate::notify::unread(), self.note_scroll, self.full)
            + &wins.iter().map(|w| format!("{}/{}/{}/{}", w.title, w.app_id, w.focused, w.minimized)).collect::<String>();
        if !self.dirty && sig == self.sig && self.wallpaper.is_some() { return; }
        if size != self.size || self.wallpaper.is_none() {
            self.size = size;
            let wp = wallpaper(size.0 as u32, size.1 as u32, &wallpaper_style());
            self.blur = Some(blurred(&wp));
            self.wallpaper = Some(Layer { buf: to_buffer(&wp), x: 0, y: 0 });
            let mut n = Pixmap::new(size.0.max(1) as u32, size.1.max(1) as u32).unwrap();
            n.fill(rgba(0xff8a2a, 0.17));
            self.night_layer = Some(Layer { buf: to_buffer(&n), x: 0, y: 0 });
        }
        tracing::trace!("reconstruyo capas");
        self.sig = sig; self.clock = clock; self.dirty = false;
        self.windows = wins;
        self.layers.clear(); self.hits.clear();
        if self.blank {
            let mut b = Pixmap::new(size.0.max(1) as u32, size.1.max(1) as u32).unwrap();
            b.fill(tiny_skia::Color::BLACK);
            self.push(&b, 0, 0);
            return;
        }
        if self.greeter.as_ref().is_some_and(|g| g.ask.is_some()) { self.draw_admin(); return; }
        if self.greeter.is_some() { self.draw_greeter(); return; }
        if self.snip.is_some() { self.draw_snip(); return; }
        // de delante hacia atrás (las zonas de clic también)
        if !self.pops.is_empty() { self.draw_pops(); }
        if self.bar_hidden() { return; }
        if self.ctx.is_some() { self.draw_ctx(); }
        if self.clips.open { self.draw_clips(); }
        if self.power.is_some() { self.draw_power(); }
        if self.launcher { self.draw_start(); }
        if self.quick { self.draw_quick(); }
        if self.calendar { self.draw_calendar(); self.draw_notes(); }
        self.draw_taskbar();
    }

    pub(crate) fn push(&mut self, pm: &Pixmap, x: i32, y: i32) { self.layers.push(Layer { buf: to_buffer(pm), x, y }); }
    pub(crate) fn hit_at(&mut self, x: i32, y: i32, w: i32, h: i32, a: Action) { self.hits.push((Rectangle::new((x, y).into(), (w, h).into()), a)); }
    pub(crate) fn hov(&self, a: &Action) -> bool { self.hover.as_ref() == Some(a) }

    /// Elementos de la barra: (acción, nombre, índice de app, hay ventanas, alguna enfocada, clave para ordenarlos)
    fn task_items(&self) -> Vec<(Action, String, Option<usize>, bool, bool, String)> {
        let mut items = vec![];
        let mut used = vec![false; self.windows.len()];
        for p in &self.pinned {
            let Some(ai) = self.apps.iter().position(|a| &a.id == p) else { continue };
            let ws: Vec<usize> = (0..self.windows.len()).filter(|&i| self.app_for(&self.windows[i]) == Some(ai)).collect();
            for &i in &ws { used[i] = true; }
            let act = ws.first().map(|&i| Action::Window(i)).unwrap_or(Action::Launch(ai));
            items.push((act, self.apps[ai].name.clone(), Some(ai), !ws.is_empty(), ws.iter().any(|&i| self.windows[i].focused), p.clone()));
        }
        for (i, w) in self.windows.iter().enumerate() {
            if used[i] { continue; }
            let ai = self.app_for(w);
            if let Some(a) = ai { if items.iter().any(|it| it.2 == Some(a)) { continue; } }
            items.push((Action::Window(i), if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() }, ai, true, w.focused, ai.map(|a| self.apps[a].id.clone()).unwrap_or_else(|| w.app_id.clone())));
        }
        // el orden elegido arrastrando; lo que no estaba va detrás
        items.sort_by_key(|it| self.task_order.iter().position(|k| *k == it.5).unwrap_or(usize::MAX));
        items
    }

    /// Pulsar un icono de la barra: la acción espera a soltar, por si se arrastra. Devuelve si era un icono de app
    pub fn task_press(&mut self, a: &Action, x: i32) -> bool {
        if !matches!(a, Action::Launch(_) | Action::Window(_)) { return false; }
        let Some(key) = self.task_items().into_iter().find(|it| it.0 == *a).map(|it| it.5) else { return false };
        self.task_drag = Some(TaskDrag { key, act: a.clone(), start: x, x, moved: false });
        true
    }

    pub fn task_motion(&mut self, x: i32) {
        let items = self.task_items();
        let Some(d) = self.task_drag.as_mut() else { return };
        d.x = x;
        if !d.moved && (x - d.start).abs() < 8 { return; }
        d.moved = true;
        self.dirty = true;
        // misma geometría que draw_taskbar: Inicio y búsqueda van delante
        let x0 = (self.size.0 - (items.len() as i32 + 2) * 44) / 2 + 88;
        let to = ((x - x0).max(0) / 44).min(items.len() as i32 - 1) as usize;
        let mut order: Vec<String> = items.into_iter().map(|it| it.5).collect();
        if let Some(from) = order.iter().position(|k| *k == d.key) { let k = order.remove(from); order.insert(to, k); }
        self.task_order = order;
    }

    /// Soltar: guarda el orden nuevo, o devuelve la acción si solo era un clic
    pub fn task_release(&mut self) -> Option<Action> {
        let d = self.task_drag.take()?;
        self.dirty = true;
        if !d.moved { return Some(d.act); }
        let mut p: Vec<String> = self.task_order.iter().filter(|k| self.pinned.contains(k)).cloned().collect();
        // las ancladas que ya no están instaladas no se ven, pero no se pierden
        p.extend(self.pinned.iter().filter(|k| !self.task_order.contains(k)).cloned());
        if p != self.pinned { self.pinned = p; save_lines("dock", &self.pinned); }
        None
    }

    /// Win+1…9: lo mismo que pulsar ese icono
    pub fn task_action(&self, n: usize) -> Option<Action> { self.task_items().into_iter().nth(n).map(|it| it.0) }

    pub fn vol_to(&self, x: f64) {
        let (x0, w) = self.vol_bar;
        crate::volume::send(crate::volume::Cmd::Set((((x as f32 - x0) / w).clamp(0.0, 1.0) * 100.0).round() as u8));
    }

    pub(crate) fn icon(&mut self, pm: &mut Pixmap, app: Option<usize>, name: &str, x: f32, y: f32, size: f32) {
        // sin icono instalado: el que la propia ventana haya dado
        let own = if app.is_none_or(|a| self.apps[a].icon.is_none()) { self.windows.iter().find(|w| w.title == name || w.app_id == name).and_then(|w| self.win_icons.get(&w.app_id)).cloned() } else { None };
        let themed = if own.is_some() { own } else if app.is_none() { self.icons.get(&[&name.to_lowercase()], 128) } else { None };
        if let Some(icon) = app.and_then(|a| self.apps[a].icon.clone()).or(themed) {
            blit_scaled(pm, &icon, x, y, size);
        } else {
            round_rect(pm, x, y, size, size, size * 0.22, rgb(name_color(name)));
            let l: String = name.chars().next().unwrap_or('?').to_uppercase().collect();
            self.fonts.draw_centered(pm, &l, x + size / 2.0, y + size * 0.68, size * 0.5, true, 0x16161a);
        }
    }
    fn themed(&mut self, pm: &mut Pixmap, names: &[&str], x: f32, y: f32, size: f32) -> bool {
        match self.icons.get(names, (size * 2.0) as u32) { Some(ic) => { blit_scaled(pm, &ic, x, y, size); true } None => false }
    }

    fn draw_taskbar(&mut self) {
        let (sw, sh) = self.size;
        let (w, y0) = (sw.max(1), sh - TB_H);
        let mut pm = Pixmap::new(w as u32, TB_H as u32).unwrap();
        let blur = self.blur.take();
        mica(&mut pm, blur.as_ref(), 0.0, y0 as f32, -2.0, 0.0, w as f32 + 4.0, TB_H as f32 + 10.0, 0.0, 0.80);
        self.blur = blur;
        rect(&mut pm, 0.0, 0.0, w as f32, 1.0, rgba(0xffffff, 0.08));
        // centro: Inicio, búsqueda y apps
        let items = self.task_items();
        let cell = 44.0f32;
        let n = items.len() + 2;
        let mut x = ((w as f32 - n as f32 * cell) / 2.0).round();
        let bt = 4.0;
        let bh = TB_H as f32 - 8.0;
        let mut tip: Option<(String, f32)> = None;
        // Inicio
        let hov = self.hov(&Action::Launcher);
        hover_bg(&mut pm, x + 2.0, bt, cell - 4.0, bh, 6.0, hov, self.launcher);
        logo(&mut pm, x + cell / 2.0, TB_H as f32 / 2.0, 24.0);
        if hov { tip = Some(("Inicio".into(), x + cell / 2.0)); }
        self.hit_at(x as i32, y0, cell as i32, TB_H, Action::Launcher);
        x += cell;
        // búsqueda (abre Inicio: se escribe directamente)
        let search = Action::Run("@search".into());
        let hov = self.hov(&search);
        hover_bg(&mut pm, x + 2.0, bt, cell - 4.0, bh, 6.0, hov, false);
        if !self.themed(&mut pm, &["system-search", "edit-find"], x + 12.0, 14.0, 20.0) {
            let c = rgb(TEXT);
            pm.stroke_path(&tiny_skia::PathBuilder::from_circle(x + 20.0, 22.0, 6.5).unwrap(), &paint(c), &tiny_skia::Stroke { width: 1.6, ..Default::default() }, tiny_skia::Transform::identity(), None);
            line(&mut pm, x + 25.0, 27.0, x + 30.0, 32.0, c, 1.8);
        }
        if hov { tip = Some(("Buscar".into(), x + cell / 2.0)); }
        self.hit_at(x as i32, y0, cell as i32, TB_H, search);
        x += cell;
        let drag = self.task_drag.as_ref().filter(|d| d.moved).map(|d| (d.key.clone(), d.x as f32));
        let (first, count) = (x, items.len() as f32);
        let mut held = None;
        for (act, name, app, running, focused, key) in items {
            if let Some((k, _)) = &drag { if *k == key { held = Some((name, app)); x += cell; continue; } }
            let hov = self.hov(&act);
            hover_bg(&mut pm, x + 2.0, bt, cell - 4.0, bh, 6.0, hov, focused);
            self.icon(&mut pm, app, &name, x + 10.0, 12.0, 24.0);
            if running {
                let iw = if focused { 16.0 } else { 6.0 };
                round_rect(&mut pm, x + (cell - iw) / 2.0, TB_H as f32 - 7.0, iw, 3.0, 1.5, rgb(if focused { accent() } else { DIM }));
            }
            if hov { tip = Some((name.clone(), x + cell / 2.0)); }
            self.hit_at(x as i32, y0, cell as i32, TB_H, act);
            x += cell;
        }
        if let (Some((name, app)), Some((_, dx))) = (held, drag) {
            let dx = (dx - cell / 2.0).clamp(first, first + (count - 1.0) * cell);
            hover_bg(&mut pm, dx + 2.0, bt, cell - 4.0, bh, 6.0, true, true);
            self.icon(&mut pm, app, &name, dx + 10.0, 12.0, 24.0);
            tip = None;
        }
        // derecha: «mostrar escritorio», reloj y bandeja
        let sd = 10.0;
        let hov = self.hov(&Action::ShowDesktop);
        rect(&mut pm, w as f32 - sd, 12.0, 1.0, TB_H as f32 - 24.0, rgba(0xffffff, if hov { 0.5 } else { 0.18 }));
        self.hit_at(w - sd as i32, y0, sd as i32, TB_H, Action::ShowDesktop);
        let (t, d) = self.clock.clone();
        let cw = self.fonts.width(&d, 12.0, false).max(self.fonts.width(&t, 12.0, false)) + 20.0;
        // campana: avisos sin leer (o «No molestar»)
        let bx = w as f32 - sd - 30.0;
        let (n, dnd) = (crate::notify::unread(), crate::notify::dnd());
        bell(&mut pm, bx + 5.0, 16.0, if n > 0 && !dnd { accent() } else { TEXT }, n > 0 && !dnd);
        if dnd { line(&mut pm, bx + 5.0, 31.0, bx + 21.0, 17.0, rgb(TEXT), 1.4); }
        let cx = bx - cw;
        hover_bg(&mut pm, cx, bt, cw + 30.0, bh, 6.0, self.hov(&Action::Calendar), self.calendar);
        let tw = self.fonts.width(&t, 12.0, false);
        self.fonts.draw(&mut pm, &t, cx + cw - 10.0 - tw, 21.0, 12.0, false, TEXT);
        let dw = self.fonts.width(&d, 12.0, false);
        self.fonts.draw(&mut pm, &d, cx + cw - 10.0 - dw, 38.0, 12.0, false, TEXT);
        self.hit_at(cx as i32, y0, cw as i32 + 30, TB_H, Action::Calendar);
        let st = status();
        let mut tray: Vec<&[&str]> = vec![];
        tray.push(if st.net.is_some() { &["network-wired-symbolic", "network-wired", "network-wired-activated", "network-transmit-receive"][..] } else { &["network-wired-disconnected-symbolic", "network-wired-disconnected", "network-offline"][..] });
        let vol = crate::volume::get();
        if let Some(v) = vol { tray.push(vol_icon(v)); }
        let bat_name = st.battery.map(|b| format!("battery-{:03}", (b / 10 * 10).min(100)));
        let bat_sym = bat_name.as_deref().map(|b| format!("{b}-symbolic"));
        let bat_names: Vec<&str> = bat_name.as_deref().map(|b| vec![bat_sym.as_deref().unwrap_or(b), b, "battery-good-symbolic", "battery-good", "battery"]).unwrap_or_default();
        if st.battery.is_some() { tray.push(&bat_names); }
        let qw = tray.len() as f32 * 26.0 + 16.0;
        let qx = cx - 4.0 - qw;
        hover_bg(&mut pm, qx, bt, qw, bh, 6.0, self.hov(&Action::Quick), self.quick);
        for (i, names) in tray.iter().enumerate() {
            let ix = qx + 8.0 + 4.0 + i as f32 * 26.0;
            if !self.themed(&mut pm, names, ix, 16.0, 16.0) { circle(&mut pm, ix + 8.0, 24.0, 4.0, rgb(if st.net.is_some() { TEXT } else { DIM })); }
        }
        self.hit_at(qx as i32, y0, qw as i32, TB_H, Action::Quick);
        let mut left = qx;
        // grabando: punto rojo y tiempo; al pulsarlo se para
        if let Some(t) = self.rec {
            let n = t.elapsed().as_secs(); let s = format!("{}:{:02}", n / 60, n % 60); let w = self.fonts.width(&s, 12.0, false) + 36.0; let ex = left - 2.0 - w; let hov = self.hov(&Action::RecStop);
            hover_bg(&mut pm, ex, bt, w, bh, 6.0, hov, false); circle(&mut pm, ex + 16.0, 24.0, 5.0, rgb(0xff5f5f)); self.fonts.draw(&mut pm, &s, ex + 27.0, 28.5, 12.0, false, TEXT);
            if hov { tip = Some(("Parar la grabación".into(), ex + w / 2.0)); } self.hit_at(ex as i32, y0, w as i32, TB_H, Action::RecStop); left = ex;
        }
        // expulsar: solo si hay algún disco o móvil abierto
        if !crate::tray::get().is_empty() {
            let ex = left - 38.0;
            let hov = self.hov(&Action::Drives);
            hover_bg(&mut pm, ex, bt, 36.0, bh, 6.0, hov, false);
            if !self.themed(&mut pm, &["media-eject-symbolic", "media-eject"], ex + 10.0, 16.0, 16.0) { circle(&mut pm, ex + 18.0, 24.0, 4.0, rgb(TEXT)); }
            self.drives_x = (ex + 18.0) as i32;
            if hov { tip = Some(("Quitar hardware de forma segura".into(), ex + 18.0)); }
            self.hit_at(ex as i32, y0, 36, TB_H, Action::Drives);
        }
        self.push(&pm, 0, y0);
        // información emergente
        if let Some((t, cx)) = tip {
            if !self.any_popup() {
                let t = self.fonts.ellipsize(&t, 12.0, false, 260.0);
                let tw = self.fonts.width(&t, 12.0, false) + 18.0;
                let mut tp = Pixmap::new(tw as u32 + 2, 30).unwrap();
                let tx = ((cx - tw / 2.0) as i32).clamp(4, sw - tw as i32 - 6);
                let ty = y0 - 38;
                let blur = self.blur.take();
                mica(&mut tp, blur.as_ref(), tx as f32, ty as f32, 0.0, 0.0, tw, 30.0, 5.0, 0.86);
                self.blur = blur;
                self.fonts.draw(&mut tp, &t, 9.0, 19.5, 12.0, false, TEXT);
                // la información va delante de la barra
                self.layers.insert(0, Layer { buf: to_buffer(&tp), x: tx, y: ty });
            }
        }
    }

    pub(crate) fn panel(&mut self, r: Rectangle<i32, Logical>) -> Pixmap {
        let mut pm = Pixmap::new(r.size.w.max(1) as u32, r.size.h.max(1) as u32).unwrap();
        let blur = self.blur.take();
        mica(&mut pm, blur.as_ref(), r.loc.x as f32, r.loc.y as f32, 0.0, 0.0, r.size.w as f32, r.size.h as f32, 8.0, 0.86);
        self.blur = blur;
        pm
    }

    /// Botón de texto pequeño («Todas las aplicaciones ›»)
    fn chip(&mut self, pm: &mut Pixmap, r: &Rectangle<i32, Logical>, label: &str, x_right: f32, y: f32, act: Action) {
        let tw = self.fonts.width(label, 12.0, false) + 20.0;
        let x = x_right - tw;
        let hov = self.hov(&act);
        round_rect(pm, x, y, tw, 26.0, 4.0, rgba(0xffffff, if hov { 0.10 } else { 0.06 }));
        round_rect_stroke(pm, x + 0.5, y + 0.5, tw - 1.0, 25.0, 4.0, rgba(0xffffff, 0.06), 1.0);
        self.fonts.draw(pm, label, x + 10.0, y + 17.5, 12.0, false, TEXT);
        self.hit_at(r.loc.x + x as i32, r.loc.y + y as i32, tw as i32, 26, act);
    }

    fn draw_start(&mut self) {
        let r = self.start_rect();
        let (w, h) = (r.size.w as f32, r.size.h as f32);
        let mut pm = self.panel(r);
        // buscador
        let (sx, sy, sw, shh) = (32.0, 26.0, w - 64.0, 36.0);
        round_rect(&mut pm, sx, sy, sw, shh, 18.0, rgba(0x000000, 0.28));
        round_rect_stroke(&mut pm, sx + 0.5, sy + 0.5, sw - 1.0, shh - 1.0, 18.0, rgba(0xffffff, 0.10), 1.0);
        rect(&mut pm, sx + 18.0, sy + shh - 2.0, sw - 36.0, 2.0, rgb(accent()));
        if !self.themed(&mut pm, &["system-search", "edit-find"], sx + 14.0, sy + 10.0, 16.0) {
            circle(&mut pm, sx + 22.0, sy + 18.0, 5.0, rgba(0xffffff, 0.5));
        }
        let q = self.query.clone();
        if q.is_empty() { self.fonts.draw(&mut pm, "Escribe aquí para buscar", sx + 42.0, sy + 23.0, 13.0, false, DIM); }
        else {
            let tw = self.fonts.draw(&mut pm, &q, sx + 42.0, sy + 23.0, 13.0, false, TEXT);
            rect(&mut pm, sx + 43.0 + tw, sy + 9.0, 1.5, 18.0, rgb(TEXT));
        }
        let foot = 64.0;
        let top = 84.0;
        if !q.is_empty() { self.start_results(&mut pm, &r, top, h - foot); }
        else if self.all_apps { self.start_all(&mut pm, &r, top, h - foot); }
        else { self.start_home(&mut pm, &r, top, h - foot); }
        // pie: usuario y botones
        rect(&mut pm, 1.0, h - foot, w - 2.0, foot - 16.0, rgba(0x000000, 0.18));
        if let Some(p) = rr_path(1.0, h - 16.0, w - 2.0, 15.0, 7.0) { pm.fill_path(&p, &paint(rgba(0x000000, 0.18)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None); }
        rect(&mut pm, 1.0, h - foot, w - 2.0, 1.0, rgba(0xffffff, 0.07));
        let st = status();
        let user_act = Action::Run("buzz-settings".into());
        let ux = 36.0;
        let uname = st.user.clone();
        let utw = self.fonts.width(&uname, 13.0, false);
        hover_bg(&mut pm, ux - 8.0, h - foot + 12.0, utw + 60.0, 40.0, 6.0, self.hov(&user_act) && false, false);
        circle(&mut pm, ux + 14.0, h - foot / 2.0, 15.0, rgb(mix(accent(), 0x000000, 0.15)));
        let ini: String = uname.chars().next().unwrap_or('?').to_uppercase().collect();
        self.fonts.draw_centered(&mut pm, &ini, ux + 14.0, h - foot / 2.0 + 5.5, 15.0, true, 0x101010);
        self.fonts.draw(&mut pm, &uname, ux + 38.0, h - foot / 2.0 + 4.5, 13.0, false, TEXT);
        let btns: [(Action, &[&str]); 3] = [(Action::Run("buzz-files".into()), &["system-file-manager", "folder"]),
            (Action::Run("buzz-settings".into()), &["preferences-system", "configure", "settings"]),
            (Action::Power, &["system-shutdown", "system-shutdown-panel"])];
        let mut bx = w - 32.0 - 40.0 * 3.0;
        for (a, names) in btns {
            let hov = self.hov(&a);
            let active = a == Action::Power && self.power.is_some();
            hover_bg(&mut pm, bx, h - foot + 12.0, 40.0, 40.0, 6.0, hov, active);
            if !self.themed(&mut pm, names, bx + 11.0, h - foot + 21.0, 18.0) { circle(&mut pm, bx + 20.0, h - foot / 2.0, 6.0, rgb(TEXT)); }
            if a == Action::Power { self.power_anchor = Some((r.loc.x + bx as i32 + 20, r.loc.y + (h - foot) as i32 + 12)); }
            self.hit_at(r.loc.x + bx as i32, r.loc.y + (h - foot) as i32 + 12, 40, 40, a);
            bx += 40.0;
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    fn start_home(&mut self, pm: &mut Pixmap, r: &Rectangle<i32, Logical>, top: f32, bottom: f32) {
        let w = r.size.w as f32;
        let pad = 40.0;
        self.fonts.draw(pm, "Anclado", pad, top + 22.0, 14.0, true, TEXT);
        self.chip(pm, r, "Todas las aplicaciones  ›", w - pad, top + 4.0, Action::AllApps);
        let pins = self.start_pins();
        let cols = 6usize;
        let cw = (w - 2.0 * (pad - 8.0)) / cols as f32;
        let ch = 84.0;
        let gy = top + 44.0;
        let max_rows = (((bottom - gy) * 0.55) / ch).floor().max(1.0) as usize;
        let rows = pins.len().div_ceil(cols).min(max_rows.min(3));
        for (k, &ai) in pins.iter().take(rows * cols).enumerate() {
            let (cx, cy) = (pad - 8.0 + (k % cols) as f32 * cw, gy + (k / cols) as f32 * ch);
            let act = Action::Launch(ai);
            hover_bg(pm, cx + 4.0, cy, cw - 8.0, ch - 6.0, 6.0, self.hov(&act), false);
            let name = self.apps[ai].name.clone();
            self.icon(pm, Some(ai), &name, cx + (cw - 32.0) / 2.0, cy + 12.0, 32.0);
            let t = self.fonts.ellipsize(&name, 12.0, false, cw - 12.0);
            self.fonts.draw_centered(pm, &t, cx + cw / 2.0, cy + 64.0, 12.0, false, TEXT);
            self.hit_at(r.loc.x + (cx + 4.0) as i32, r.loc.y + cy as i32, (cw - 8.0) as i32, (ch - 6.0) as i32, act);
        }
        // recomendado
        let ry = gy + rows as f32 * ch + 22.0;
        if ry + 60.0 > bottom { return; }
        self.fonts.draw(pm, "Recomendado", pad, ry + 18.0, 14.0, true, TEXT);
        let recent = self.recent.clone();
        let news: Vec<(usize, SystemTime)> = self.news.iter().filter_map(|(id, t)| Some((self.apps.iter().position(|a| &a.id == id)?, *t))).take(4).collect();
        if recent.is_empty() && news.is_empty() {
            self.fonts.draw(pm, "Los archivos que crees o abras aparecerán aquí.", pad, ry + 54.0, 12.5, false, DIM);
            return;
        }
        let colw = (w - 2.0 * (pad - 8.0)) / 2.0;
        let rh = 54.0;
        let max = (((bottom - ry - 34.0) / rh).floor().max(0.0) as usize) * 2;
        // primero lo recién instalado
        for (k, &(ai, t)) in news.iter().take(max.min(6)).enumerate() {
            let (x, y) = (pad - 8.0 + (k % 2) as f32 * colw, ry + 32.0 + (k / 2) as f32 * rh);
            let act = Action::Launch(ai);
            hover_bg(pm, x + 2.0, y, colw - 4.0, rh - 6.0, 6.0, self.hov(&act), false);
            let name = self.apps[ai].name.clone();
            self.icon(pm, Some(ai), &name, x + 12.0, y + 8.0, 32.0);
            let n = self.fonts.ellipsize(&name, 12.5, false, colw - 70.0);
            self.fonts.draw(pm, &n, x + 56.0, y + 21.0, 12.5, false, TEXT);
            self.fonts.draw(pm, &format!("Programa nuevo · {}", ago(t)), x + 56.0, y + 38.0, 11.5, false, DIM);
            self.hit_at(r.loc.x + (x + 2.0) as i32, r.loc.y + y as i32, (colw - 4.0) as i32, (rh - 6.0) as i32, act);
        }
        for (k, f) in recent.iter().take(max.min(6).saturating_sub(news.len())).enumerate() {
            let k = k + news.len();
            let (x, y) = (pad - 8.0 + (k % 2) as f32 * colw, ry + 32.0 + (k / 2) as f32 * rh);
            let act = Action::OpenFile(f.path.clone());
            hover_bg(pm, x + 2.0, y, colw - 4.0, rh - 6.0, 6.0, self.hov(&act), false);
            let names = file_icon(&f.path, f.dir);
            if !self.themed(pm, &names, x + 12.0, y + 8.0, 32.0) { round_rect(pm, x + 14.0, y + 10.0, 28.0, 28.0, 4.0, rgba(0xffffff, 0.2)); }
            let n = self.fonts.ellipsize(&f.name, 12.5, false, colw - 70.0);
            self.fonts.draw(pm, &n, x + 56.0, y + 21.0, 12.5, false, TEXT);
            self.fonts.draw(pm, &ago(f.when), x + 56.0, y + 38.0, 11.5, false, DIM);
            self.hit_at(r.loc.x + (x + 2.0) as i32, r.loc.y + y as i32, (colw - 4.0) as i32, (rh - 6.0) as i32, act);
        }
    }

    /// Lista alfabética con cabeceras de letra
    fn all_entries(&self) -> Vec<(Option<char>, Option<usize>)> {
        let mut v = vec![];
        let mut last = None;
        for (i, a) in self.apps.iter().enumerate() {
            let c = a.name.chars().next().map(|c| c.to_uppercase().next().unwrap_or(c)).unwrap_or('#');
            let c = if c.is_alphabetic() { c } else { '#' };
            if last != Some(c) { v.push((Some(c), None)); last = Some(c); }
            v.push((None, Some(i)));
        }
        v
    }
    pub fn all_rows(&self) -> usize { self.all_entries().len() }

    fn start_all(&mut self, pm: &mut Pixmap, r: &Rectangle<i32, Logical>, top: f32, bottom: f32) {
        let w = r.size.w as f32;
        let pad = 40.0;
        self.fonts.draw(pm, "Todas las aplicaciones", pad, top + 22.0, 14.0, true, TEXT);
        self.chip(pm, r, "‹  Atrás", w - pad, top + 4.0, Action::AllApps);
        let entries = self.all_entries();
        let mut y = top + 44.0;
        for (hdr, app) in entries.into_iter().skip(self.scroll) {
            let rh = if hdr.is_some() { 34.0 } else { 44.0 };
            if y + rh > bottom - 6.0 { break; }
            if let Some(c) = hdr {
                self.fonts.draw(pm, &c.to_string(), pad + 8.0, y + 22.0, 13.0, true, TEXT);
            } else if let Some(ai) = app {
                let act = Action::Launch(ai);
                hover_bg(pm, pad - 6.0, y, w - 2.0 * pad + 12.0, rh - 4.0, 6.0, self.hov(&act), false);
                let name = self.apps[ai].name.clone();
                self.icon(pm, Some(ai), &name, pad + 4.0, y + 6.0, 28.0);
                self.fonts.draw(pm, &name, pad + 46.0, y + 25.0, 13.0, false, TEXT);
                self.hit_at(r.loc.x + (pad - 6.0) as i32, r.loc.y + y as i32, (w - 2.0 * pad + 12.0) as i32, (rh - 4.0) as i32, act);
            }
            y += rh;
        }
        // barra de desplazamiento
        let total = self.all_rows().max(1) as f32;
        let track = bottom - top - 60.0;
        let th = (track * (track / 44.0 / total)).clamp(30.0, track);
        let ty = top + 48.0 + (track - th) * (self.scroll as f32 / total.max(1.0)).min(1.0);
        if th < track { round_rect(pm, w - 12.0, ty, 3.0, th, 1.5, rgba(0xffffff, 0.35)); }
    }

    fn start_results(&mut self, pm: &mut Pixmap, r: &Rectangle<i32, Logical>, top: f32, bottom: f32) {
        let w = r.size.w as f32;
        let pad = 40.0;
        let list = self.filtered();
        if list.is_empty() {
            let q = self.query.clone();
            self.fonts.draw_centered(pm, &format!("No hay resultados para «{q}»"), w / 2.0, top + 80.0, 13.5, false, DIM);
            return;
        }
        self.fonts.draw(pm, "Mejor coincidencia", pad, top + 22.0, 14.0, true, TEXT);
        let mut y = top + 38.0;
        for (k, &ai) in list.iter().enumerate() {
            let rh = if k == 0 { 76.0 } else { 48.0 };
            if y + rh > bottom - 6.0 { break; }
            if k == 1 { self.fonts.draw(pm, "Aplicaciones", pad, y + 24.0, 14.0, true, TEXT); y += 36.0; }
            let act = Action::Launch(ai);
            let hov = self.hov(&act);
            hover_bg(pm, pad - 6.0, y, w - 2.0 * pad + 12.0, rh - 4.0, 6.0, hov || (k == 0 && self.hover.is_none()), k == 0);
            let name = self.apps[ai].name.clone();
            let is = if k == 0 { 48.0 } else { 28.0 };
            self.icon(pm, Some(ai), &name, pad + 6.0, y + (rh - 4.0 - is) / 2.0, is);
            let tx = pad + 18.0 + is;
            self.fonts.draw(pm, &name, tx, y + rh / 2.0 - 4.0, if k == 0 { 15.0 } else { 13.0 }, k == 0, TEXT);
            let c = self.apps[ai].comment.clone();
            let sub = if c.is_empty() { "Aplicación".to_string() } else { format!("Aplicación · {c}") };
            let sub = self.fonts.ellipsize(&sub, 11.5, false, w - tx - pad - 20.0);
            self.fonts.draw(pm, &sub, tx, y + rh / 2.0 + 13.0, 11.5, false, DIM);
            if k == 0 { self.fonts.draw(pm, "Intro para abrir", w - pad - 110.0, y + rh / 2.0 + 4.0, 11.5, false, DIM); }
            self.hit_at(r.loc.x + (pad - 6.0) as i32, r.loc.y + y as i32, (w - 2.0 * pad + 12.0) as i32, (rh - 4.0) as i32, act);
            y += rh;
        }
    }

    fn draw_quick(&mut self) {
        let r = self.quick_rect();
        let (w, h) = (r.size.w as f32, r.size.h as f32);
        let mut pm = self.panel(r);
        let st = status();
        let monitor = self.apps.iter().position(|a| a.id == "buzz-monitor");
        let tiles: Vec<(Action, &str, bool, &[&str])> = vec![
            (Action::Run("buzz-settings".into()), "Red", st.net.is_some(), &["network-wired", "network-workgroup"]),
            (Action::Tablet, "Modo tableta", self.tablet(), &["input-tablet", "tablet", "computer"]),
            (Action::Night, "Luz nocturna", self.night, &["night-light", "weather-clear-night", "redshift"]),
            (Action::Terminal, "Terminal", false, &["utilities-terminal", "terminal"]),
            (monitor.map(Action::Launch).unwrap_or(Action::Run("buzz-monitor".into())), "Monitor", false, &["utilities-system-monitor"]),
            (Action::Run("buzz-settings".into()), "Configuración", false, &["preferences-system", "configure"]),
        ];
        let (pad, gap) = (20.0, 12.0);
        let tw = (w - 2.0 * pad - 2.0 * gap) / 3.0;
        for (k, (a, label, on, names)) in tiles.into_iter().enumerate() {
            let (x, y) = (pad + (k % 3) as f32 * (tw + gap), 22.0 + (k / 3) as f32 * 82.0);
            let hov = self.hov(&a) && !(k == 5 && false);
            if on {
                round_rect(&mut pm, x, y, tw, 48.0, 6.0, rgb(if hov { mix(accent(), 0xffffff, 0.12) } else { accent() }));
            } else {
                round_rect(&mut pm, x, y, tw, 48.0, 6.0, rgba(0xffffff, if hov { 0.12 } else { 0.07 }));
                round_rect_stroke(&mut pm, x + 0.5, y + 0.5, tw - 1.0, 47.0, 6.0, rgba(0xffffff, 0.07), 1.0);
            }
            if !self.themed(&mut pm, names, x + tw / 2.0 - 10.0, y + 14.0, 20.0) { circle(&mut pm, x + tw / 2.0, y + 24.0, 6.0, rgb(if on { 0x101010 } else { TEXT })); }
            self.fonts.draw_centered(&mut pm, label, x + tw / 2.0, y + 68.0, 12.0, false, TEXT);
            self.hit_at(r.loc.x + x as i32, r.loc.y + y as i32, tw as i32, 48, a);
        }
        // volumen: silenciar y deslizador
        let mut y = 22.0 + 2.0 * 82.0 + 4.0;
        if let Some(v) = crate::volume::get() {
            hover_bg(&mut pm, pad - 6.0, y - 4.0, 32.0, 32.0, 6.0, self.hov(&Action::VolMute), false);
            self.themed(&mut pm, vol_icon(v), pad + 2.0, y + 4.0, 16.0);
            self.hit_at(r.loc.x + pad as i32 - 6, r.loc.y + y as i32 - 4, 32, 32, Action::VolMute);
            let (bx, bw) = (pad + 40.0, w - 2.0 * pad - 40.0 - 40.0);
            let f = v.pct as f32 / 100.0;
            let c = if v.on { accent() } else { DIM };
            round_rect(&mut pm, bx, y + 10.0, bw, 4.0, 2.0, rgba(0xffffff, 0.3));
            round_rect(&mut pm, bx, y + 10.0, (bw * f).max(4.0), 4.0, 2.0, rgb(c));
            circle(&mut pm, bx + bw * f, y + 12.0, 9.0, rgb(0x454545));
            circle(&mut pm, bx + bw * f, y + 12.0, if self.hov(&Action::VolBar) || self.vol_drag { 6.5 } else { 5.0 }, rgb(c));
            let t = format!("{}", v.pct);
            let tw = self.fonts.width(&t, 12.0, false);
            self.fonts.draw(&mut pm, &t, w - pad - tw, y + 16.0, 12.0, false, TEXT);
            self.vol_bar = (r.loc.x as f32 + bx, bw);
            self.hit_at(r.loc.x + bx as i32 - 9, r.loc.y + y as i32 - 2, bw as i32 + 18, 28, Action::VolBar);
            y += 44.0;
        }
        // memoria y tiempo encendido
        self.fonts.draw(&mut pm, "Memoria", pad, y + 14.0, 12.0, false, MUTED);
        let mw = self.fonts.width(&st.mem, 12.0, false);
        self.fonts.draw(&mut pm, &st.mem, w - pad - mw, y + 14.0, 12.0, false, MUTED);
        round_rect(&mut pm, pad, y + 24.0, w - 2.0 * pad, 4.0, 2.0, rgba(0xffffff, 0.16));
        round_rect(&mut pm, pad, y + 24.0, ((w - 2.0 * pad) * st.mem_frac).max(4.0), 4.0, 2.0, rgb(accent()));
        self.fonts.draw(&mut pm, &format!("{}@{} · encendido {}", st.user, st.host, st.uptime), pad, y + 52.0, 11.5, false, DIM);
        // pie
        let foot = 52.0;
        rect(&mut pm, 1.0, h - foot, w - 2.0, foot - 16.0, rgba(0x000000, 0.18));
        if let Some(p) = rr_path(1.0, h - 16.0, w - 2.0, 15.0, 7.0) { pm.fill_path(&p, &paint(rgba(0x000000, 0.18)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None); }
        rect(&mut pm, 1.0, h - foot, w - 2.0, 1.0, rgba(0xffffff, 0.07));
        let bat = st.battery.map(|b| format!("{b} %")).unwrap_or_else(|| "Conectado a la corriente".into());
        let bat_icon = st.battery.map(|b| format!("battery-{:03}", (b / 10 * 10).min(100))).unwrap_or_else(|| "ac-adapter".into());
        let has = self.themed(&mut pm, &[&bat_icon, "battery-good", "ac-adapter"], pad, h - foot + 18.0, 16.0);
        self.fonts.draw(&mut pm, &bat, pad + if has { 24.0 } else { 0.0 }, h - foot / 2.0 + 4.5, 12.0, false, TEXT);
        let mut bx = w - pad - 80.0 + 4.0;
        for (a, names) in [(Action::Run("buzz-settings".into()), &["preferences-system", "configure"][..]), (Action::Power, &["system-shutdown", "system-shutdown-panel"][..])] {
            let hov = self.hov(&a);
            let active = a == Action::Power && self.power.is_some();
            hover_bg(&mut pm, bx, h - foot + 8.0, 36.0, 36.0, 6.0, hov, active);
            if !self.themed(&mut pm, names, bx + 10.0, h - foot + 18.0, 16.0) { circle(&mut pm, bx + 18.0, h - foot / 2.0, 5.0, rgb(TEXT)); }
            if a == Action::Power { self.power_anchor = Some((r.loc.x + bx as i32 + 18, r.loc.y + (h - foot) as i32 + 8)); }
            self.hit_at(r.loc.x + bx as i32, r.loc.y + (h - foot) as i32 + 8, 36, 36, a);
            bx += 40.0;
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    /// Aplicación instalada que corresponde al nombre con que se presenta en un aviso
    pub fn app_named(&self, n: &str) -> Option<usize> {
        let l = n.trim_end_matches(".desktop").to_lowercase();
        self.apps.iter().position(|a| a.id.to_lowercase() == l).or_else(|| self.apps.iter().position(|a| a.name.to_lowercase() == l))
            .or_else(|| self.apps.iter().position(|a| l.len() > 3 && a.id.to_lowercase().starts_with(&l)))
    }

    fn wrap(&mut self, t: &str, px: f32, bold: bool, w: f32, max: usize) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for par in t.lines().filter(|l| !l.trim().is_empty()) {
            let mut cur = String::new();
            for word in par.split_whitespace() {
                let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
                if !cur.is_empty() && self.fonts.width(&cand, px, bold) > w { out.push(std::mem::replace(&mut cur, word.to_string())); if out.len() > max { break; } } else { cur = cand; }
            }
            if !cur.is_empty() { out.push(cur); }
            if out.len() > max { break; }
        }
        if out.len() > max { out.truncate(max); if let Some(l) = out.last_mut() { l.push('…'); } }
        out.iter().map(|l| self.fonts.ellipsize(l, px, bold, w)).collect()
    }

    /// Dibuja un aviso en una tarjeta de ancho `w` y devuelve su imagen; las zonas de clic, respecto a (x, y0) con `up` hacia arriba
    fn note_card(&mut self, n: &crate::notify::Note, w: f32, lines: usize) -> (Pixmap, Vec<(Rectangle<i32, Logical>, Action)>) {
        let img = n.image.as_ref().map(|_| 60.0).unwrap_or(0.0);
        let tw = w - 32.0 - img;
        let title = self.wrap(&n.title, 13.0, true, tw, 2);
        let body = self.wrap(&n.body, 12.0, false, tw, lines);
        let acts: Vec<(String, String)> = n.actions.iter().filter(|a| a.0 != "default" && !a.1.is_empty()).take(3).cloned().collect();
        let text_h = title.len() as f32 * 18.0 + body.len() as f32 * 16.0;
        let h = 38.0 + text_h.max(if img > 0.0 { 50.0 } else { 0.0 }) + if acts.is_empty() { 12.0 } else { 52.0 };
        let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
        let main = Action::NoteAct(n.id, "default".into());
        round_rect(&mut pm, 0.0, 0.0, w, h, 8.0, rgba(if self.hov(&main) { 0x353535 } else { 0x2b2b2b }, 0.98));
        round_rect_stroke(&mut pm, 0.5, 0.5, w - 1.0, h - 1.0, 8.0, rgba(0xffffff, 0.10), 1.0);
        // cabecera: app, hora y cerrar
        let app = self.app_named(&n.app);
        let name = app.map(|a| self.apps[a].name.clone()).unwrap_or_else(|| if n.app.is_empty() { "Aplicación".into() } else { n.app.clone() });
        if n.icon.is_empty() || !self.themed(&mut pm, &[&n.icon], 16.0, 11.0, 16.0) { self.icon(&mut pm, app, &name, 16.0, 11.0, 16.0); }
        let when = n.when.format("%H:%M").to_string();
        let name = self.fonts.ellipsize(&name, 12.0, false, w - 140.0);
        self.fonts.draw(&mut pm, &name, 40.0, 23.5, 12.0, false, 0xc5c5c5);
        let ww = self.fonts.width(&when, 11.0, false);
        self.fonts.draw(&mut pm, &when, w - 44.0 - ww, 23.5, 11.0, false, 0x9a9a9a);
        let mut hits = vec![];
        let x = Action::NoteClose(n.id);
        if self.hov(&x) { round_rect(&mut pm, w - 34.0, 7.0, 24.0, 24.0, 4.0, rgba(0xffffff, 0.10)); }
        for (a, b) in [(-4.0, 4.0), (4.0, -4.0)] { line(&mut pm, w - 22.0 - 4.0, 19.0 + a, w - 22.0 + 4.0, 19.0 + b, rgb(0xc5c5c5), 1.2); }
        hits.push((Rectangle::new(((w - 34.0) as i32, 7).into(), (24, 24).into()), x));
        if let Some(i) = &n.image { let s = 48.0 / i.width().max(i.height()) as f32; pm.draw_pixmap(0, 0, i.as_ref(), &tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() }, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, 16.0, 38.0), None); }
        let mut y = 50.0;
        for l in &title { self.fonts.draw(&mut pm, l, 16.0 + img, y, 13.0, true, 0xffffff); y += 18.0; }
        for l in &body { self.fonts.draw(&mut pm, l, 16.0 + img, y - 1.0, 12.0, false, 0xc5c5c5); y += 16.0; }
        if !acts.is_empty() {
            let bw = (w - 32.0 - 8.0 * (acts.len() - 1) as f32) / acts.len() as f32;
            for (i, (k, t)) in acts.into_iter().enumerate() {
                let (bx, by) = (16.0 + i as f32 * (bw + 8.0), h - 44.0);
                let a = Action::NoteAct(n.id, k);
                round_rect(&mut pm, bx, by, bw, 32.0, 4.0, rgba(0xffffff, if self.hov(&a) { 0.14 } else { 0.08 }));
                let t = self.fonts.ellipsize(&t, 12.0, false, bw - 12.0);
                self.fonts.draw_centered(&mut pm, &t, bx + bw / 2.0, by + 20.5, 12.0, false, TEXT);
                hits.push((Rectangle::new((bx as i32, by as i32).into(), (bw as i32, 32).into()), a));
            }
        }
        hits.push((Rectangle::new((0, 0).into(), (w as i32, h as i32).into()), main));
        (pm, hits)
    }

    /// Emergentes, abajo a la derecha; el último abajo
    fn draw_pops(&mut self) {
        let (sw, sh) = self.size;
        let mut bottom = sh - if self.bar_hidden() { 12 } else { TB_H + 12 };
        for n in self.pops.clone().iter().rev() {
            let (pm, hits) = self.note_card(n, 364.0, 4);
            let (x, y) = (sw - 364 - 12, bottom - pm.height() as i32);
            if y < 8 { break; }
            for (r, a) in hits { self.hit_at(x + r.loc.x, y + r.loc.y, r.size.w, r.size.h, a); }
            self.push(&pm, x, y);
            bottom = y - 10;
        }
    }

    /// Centro de notificaciones, encima del calendario
    pub fn notes_rect(&self) -> Rectangle<i32, Logical> {
        let c = self.cal_rect();
        let n = crate::notify::all().len() as i32;
        let h = if n == 0 { 104 } else { 56 + n * 110 }.min(c.loc.y - 2 * GAP).max(0);
        Rectangle::new((c.loc.x, c.loc.y - GAP - h).into(), (c.size.w, h).into())
    }
    fn draw_notes(&mut self) {
        let r = self.notes_rect();
        if r.size.h < 60 { return; }
        let (w, h) = (r.size.w as f32, r.size.h as f32);
        let mut pm = self.panel(r);
        self.fonts.draw(&mut pm, "Notificaciones", 20.0, 33.0, 14.0, true, TEXT);
        let (notes, dnd) = (crate::notify::all(), crate::notify::dnd());
        // «No molestar»
        let bx = w - 20.0 - 30.0 - if notes.is_empty() { 0.0 } else { 92.0 };
        hover_bg(&mut pm, bx, 13.0, 30.0, 30.0, 5.0, self.hov(&Action::NoteDnd), dnd);
        bell(&mut pm, bx + 7.0, 20.0, if dnd { accent() } else { TEXT }, false);
        line(&mut pm, bx + 7.0, 35.0, bx + 23.0, 21.0, rgb(if dnd { accent() } else { MUTED }), 1.4);
        self.hit_at(r.loc.x + bx as i32, r.loc.y + 13, 30, 30, Action::NoteDnd);
        if notes.is_empty() {
            self.fonts.draw_centered(&mut pm, if dnd { "No molestar activado: los avisos llegan en silencio" } else { "No hay notificaciones nuevas" }, w / 2.0, 78.0, 12.0, false, MUTED);
        } else {
            let a = Action::NotesClear;
            round_rect(&mut pm, w - 20.0 - 84.0, 14.0, 84.0, 28.0, 4.0, rgba(0xffffff, if self.hov(&a) { 0.14 } else { 0.08 }));
            self.fonts.draw_centered(&mut pm, "Borrar todo", w - 20.0 - 42.0, 32.5, 12.0, false, TEXT);
            self.hit_at(r.loc.x + (w - 104.0) as i32, r.loc.y + 14, 84, 28, a);
        }
        let mut y = 54;
        let mut left = notes.len().saturating_sub(self.note_scroll);
        for n in notes.iter().rev().skip(self.note_scroll) {
            let (card, hits) = self.note_card(n, w - 24.0, 2);
            if y + card.height() as i32 + if left > 1 { 26 } else { 8 } > h as i32 { break; }
            for (k, a) in hits { self.hit_at(r.loc.x + 12 + k.loc.x, r.loc.y + y + k.loc.y, k.size.w, k.size.h, a); }
            pm.draw_pixmap(12, y, card.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
            y += card.height() as i32 + 8;
            left -= 1;
        }
        if left > 0 { self.fonts.draw_centered(&mut pm, &format!("{left} más · usa la rueda del ratón"), w / 2.0, h - 9.0, 11.0, false, MUTED); }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    fn draw_calendar(&mut self) {
        use chrono::{Datelike, NaiveDate};
        let r = self.cal_rect();
        let w = r.size.w as f32;
        let mut pm = self.panel(r);
        let today = chrono::Local::now().date_naive();
        let long = format!("{}, {} de {}", DIAS[today.weekday().num_days_from_sunday() as usize], today.day(), MESES[today.month0() as usize]);
        let mut cap = long.chars();
        let long: String = cap.next().map(|c| c.to_uppercase().collect::<String>() + cap.as_str()).unwrap_or_default();
        self.fonts.draw(&mut pm, &long, 20.0, 34.0, 14.0, true, TEXT);
        rect(&mut pm, 1.0, 54.0, w - 2.0, 1.0, rgba(0xffffff, 0.07));
        let m0 = today.year() * 12 + today.month0() as i32 + self.cal_offset;
        let (y, m) = (m0.div_euclid(12), m0.rem_euclid(12) as u32 + 1);
        let first = NaiveDate::from_ymd_opt(y, m, 1).unwrap();
        self.fonts.draw(&mut pm, &format!("{} de {y}", MESES[m as usize - 1]), 20.0, 88.0, 14.0, true, TEXT);
        for (i, (a, g)) in [(Action::CalMove(-1), "‹"), (Action::CalMove(1), "›")].into_iter().enumerate() {
            let bx = w - 20.0 - 64.0 + i as f32 * 34.0;
            hover_bg(&mut pm, bx, 68.0, 30.0, 30.0, 5.0, self.hov(&a), false);
            self.fonts.draw_centered(&mut pm, g, bx + 15.0, 89.0, 18.0, false, TEXT);
            self.hit_at(r.loc.x + bx as i32, r.loc.y + 68, 30, 30, a);
        }
        let cw = (w - 28.0) / 7.0;
        for (i, d) in ["lu", "ma", "mi", "ju", "vi", "sá", "do"].iter().enumerate() {
            self.fonts.draw_centered(&mut pm, d, 14.0 + cw * (i as f32 + 0.5), 126.0, 12.0, false, MUTED);
        }
        let lead = first.weekday().num_days_from_monday() as i64;
        let start = first - chrono::Duration::days(lead);
        for k in 0..42i64 {
            let d = start + chrono::Duration::days(k);
            let (cx, cy) = (14.0 + cw * ((k % 7) as f32 + 0.5), 152.0 + (k / 7) as f32 * 38.0);
            let inmonth = d.month() == m;
            let txt = d.day().to_string();
            if d == today {
                circle(&mut pm, cx, cy, 16.0, rgb(accent()));
                self.fonts.draw_centered(&mut pm, &txt, cx, cy + 4.5, 13.0, true, 0x101010);
            } else {
                self.fonts.draw_centered(&mut pm, &txt, cx, cy + 4.5, 13.0, false, if inmonth { TEXT } else { 0x6e6e6e });
            }
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    fn draw_ctx(&mut self) {
        let r = self.ctx_rect();
        let w = r.size.w as f32;
        let Some((_, _, items)) = self.ctx.clone() else { return };
        let mut pm = self.panel(r);
        let mut y = 4.0;
        for it in items {
            if it.sep {
                rect(&mut pm, 0.0, y + 4.0, w, 1.0, rgba(0xffffff, 0.08));
                y += Self::CTX_SEP as f32;
            }
            hover_bg(&mut pm, 4.0, y, w - 8.0, Self::CTX_ROW as f32 - 2.0, 4.0, self.hov(&it.action), false);
            // el primer elemento del menú de una app de la barra lleva su icono
            let drew = match &it.action {
                Action::Launch(a) if it.icon.is_empty() => { let a = *a; let name = self.apps[a].name.clone(); self.icon(&mut pm, Some(a), &name, 14.0, y + 8.0, 18.0); true }
                _ => !it.icon.is_empty() && self.themed(&mut pm, it.icon, 15.0, y + 9.0, 16.0),
            };
            let _ = drew;
            self.fonts.draw(&mut pm, &it.label, 44.0, y + 22.0, 13.0, false, TEXT);
            self.hit_at(r.loc.x + 4, r.loc.y + y as i32, (w - 8.0) as i32, Self::CTX_ROW - 2, it.action.clone());
            y += Self::CTX_ROW as f32;
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    fn draw_power(&mut self) {
        let r = self.power_rect();
        let w = r.size.w as f32;
        let mut pm = self.panel(r);
        let items: [(Action, &str, &[&str]); 4] = [(Action::Lock, "Bloquear", &["system-lock-screen", "lock"]), (Action::Logout, "Cerrar sesión", &["system-log-out", "application-exit"]),
            (Action::Reboot, "Reiniciar", &["system-reboot", "view-refresh"]), (Action::Poweroff, "Apagar", &["system-shutdown", "system-shutdown-panel"])];
        for (i, (a, label, names)) in items.into_iter().enumerate() {
            let y = 6.0 + i as f32 * 40.0;
            hover_bg(&mut pm, 6.0, y, w - 12.0, 38.0, 5.0, self.hov(&a), false);
            if !self.themed(&mut pm, names, 18.0, y + 11.0, 16.0) { circle(&mut pm, 26.0, y + 19.0, 4.0, rgb(TEXT)); }
            self.fonts.draw(&mut pm, label, 46.0, y + 24.0, 13.0, false, TEXT);
            self.hit_at(r.loc.x + 6, r.loc.y + y as i32, (w - 12.0) as i32, 38, a);
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }

    // ------------------------------------------------------------ pantalla de bienvenida
    fn avatar(&mut self, pm: &mut Pixmap, cx: f32, cy: f32, r: f32) {
        circle(pm, cx, cy, r, rgba(0xffffff, 0.16));
        let mut mask = tiny_skia::Mask::new(pm.width(), pm.height()).unwrap();
        if let Some(c) = tiny_skia::PathBuilder::from_circle(cx, cy, r) { mask.fill_path(&c, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity()); }
        let fill = paint(rgba(0xffffff, 0.78));
        if let Some(h) = tiny_skia::PathBuilder::from_circle(cx, cy - r * 0.2, r * 0.3) { pm.fill_path(&h, &fill, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), Some(&mask)); }
        if let Some(b) = tiny_skia::PathBuilder::from_oval(tiny_skia::Rect::from_xywh(cx - r * 0.62, cy + r * 0.22, r * 1.24, r * 1.1).unwrap()) {
            pm.fill_path(&b, &fill, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), Some(&mask));
        }
    }

    fn draw_greeter(&mut self) {
        let (sw, sh) = self.size;
        let (w, h) = (sw.max(1) as f32, sh.max(1) as f32);
        let g = self.greeter.take().unwrap();
        let now = chrono::Local::now();
        if !g.unlocked {
            // pantalla de bloqueo: reloj y fecha grandes sobre el fondo
            use chrono::Datelike;
            let mut pm = Pixmap::new(sw.max(1) as u32, sh.max(1) as u32).unwrap();
            let shade = tiny_skia::LinearGradient::new(tiny_skia::Point::from_xy(0.0, 0.0), tiny_skia::Point::from_xy(0.0, h),
                vec![tiny_skia::GradientStop::new(0.0, rgba(0, 0.25)), tiny_skia::GradientStop::new(0.5, rgba(0, 0.0)), tiny_skia::GradientStop::new(1.0, rgba(0, 0.3))],
                tiny_skia::SpreadMode::Pad, tiny_skia::Transform::identity());
            if let Some(sh_) = shade { let mut p = tiny_skia::Paint::default(); p.shader = sh_; pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).unwrap(), &p, tiny_skia::Transform::identity(), None); }
            let t = now.format("%H:%M").to_string();
            let big = (h * 0.14).clamp(72.0, 150.0);
            self.fonts.draw_centered(&mut pm, &t, w / 2.0, h * 0.30, big, true, TEXT);
            let d = format!("{}, {} de {}", DIAS[now.weekday().num_days_from_sunday() as usize], now.day(), MESES[now.month0() as usize]);
            let mut c = d.chars();
            let d: String = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
            self.fonts.draw_centered(&mut pm, &d, w / 2.0, h * 0.30 + big * 0.42, (big * 0.2).max(18.0), false, TEXT);
            self.fonts.draw_centered(&mut pm, if g.lock { "Pulsa una tecla o haz clic para desbloquear" } else { "Pulsa una tecla o haz clic para iniciar sesión" }, w / 2.0, h - 60.0, 13.0, false, MUTED);
            self.greeter_corner(&mut pm, &g, w, h);
            self.hits.push((Rectangle::new((0, 0).into(), (sw, sh).into()), Action::GUnlock));
            self.push(&pm, 0, 0);
            self.greeter = Some(g);
            return;
        }
        // pantalla de entrada: fondo desenfocado y oscurecido
        let mut pm = match &self.blur { Some(b) => b.clone(), None => Pixmap::new(sw.max(1) as u32, sh.max(1) as u32).unwrap() };
        pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).unwrap(), &paint(rgba(0, 0.32)), tiny_skia::Transform::identity(), None);
        let (cx, cy) = (w / 2.0, h * 0.40);
        let r = (h * 0.1).clamp(56.0, 96.0);
        self.avatar(&mut pm, cx, cy, r);
        let (_, name) = g.users[g.sel].clone();
        self.fonts.draw_centered(&mut pm, &name, cx, cy + r + 46.0, 28.0, true, TEXT);
        let by = cy + r + 76.0;
        if g.busy {
            self.fonts.draw_centered(&mut pm, "Bienvenido", cx, by + 30.0, 20.0, false, TEXT);
            let k = (std::time::UNIX_EPOCH.elapsed().map(|d| d.as_millis()).unwrap_or(0) / 120) as usize;
            for i in 0..5 {
                let a = (k + i) as f32 * 0.6;
                circle(&mut pm, cx + a.cos() * 14.0, by + 62.0 + a.sin() * 14.0, 2.2 + i as f32 * 0.3, rgba(0xffffff, 0.35 + 0.13 * i as f32));
            }
        } else {
            // cuadro de contraseña con el botón de flecha
            let (bw, bh) = (296.0, 36.0);
            let bx = cx - bw / 2.0;
            round_rect(&mut pm, bx, by, bw, bh, 4.0, rgba(0x1c1c1c, 0.78));
            round_rect_stroke(&mut pm, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 4.0, rgba(0xffffff, 0.16), 1.0);
            rect(&mut pm, bx + 1.0, by + bh - 2.0, bw - 2.0, 2.0, rgb(accent()));
            if g.pw.is_empty() { self.fonts.draw(&mut pm, "Contraseña", bx + 12.0, by + 23.0, 13.0, false, DIM); }
            else {
                for i in 0..g.pw.chars().count().min(24) { circle(&mut pm, bx + 16.0 + i as f32 * 11.0, by + bh / 2.0, 3.4, rgb(TEXT)); }
            }
            let ab = (bx + bw - 34.0, by + 4.0, 30.0, 28.0);
            let hov = self.hov(&Action::GSubmit);
            round_rect(&mut pm, ab.0, ab.1, ab.2, ab.3, 3.0, if hov { rgb(mix(accent(), 0xffffff, 0.15)) } else { rgba(0xffffff, 0.10) });
            let col = rgb(if hov { 0x000000 } else { TEXT });
            line(&mut pm, ab.0 + 9.0, ab.1 + 14.0, ab.0 + 21.0, ab.1 + 14.0, col, 1.4);
            line(&mut pm, ab.0 + 16.0, ab.1 + 9.0, ab.0 + 21.0, ab.1 + 14.0, col, 1.4);
            line(&mut pm, ab.0 + 16.0, ab.1 + 19.0, ab.0 + 21.0, ab.1 + 14.0, col, 1.4);
            self.hits.push((Rectangle::new(((ab.0) as i32, ab.1 as i32).into(), (ab.2 as i32, ab.3 as i32).into()), Action::GSubmit));
            if let Some(e) = &g.error {
                let e = format!("{e}. Vuelve a intentarlo.");
                self.fonts.draw_centered(&mut pm, &e, cx, by + bh + 32.0, 13.0, false, TEXT);
            }
        }
        // otros usuarios, abajo a la izquierda
        if g.users.len() > 1 {
            let n = g.users.len().min(8);
            for (i, (_, nm)) in g.users.iter().take(n).enumerate() {
                let y = h - 24.0 - (n - i) as f32 * 56.0;
                let a = Action::GUser(i);
                let on = i == g.sel;
                let rw = 240.0;
                if on || self.hov(&a) { round_rect(&mut pm, 20.0, y, rw, 50.0, 4.0, rgba(0xffffff, if on { 0.16 } else { 0.09 })); }
                self.avatar(&mut pm, 46.0, y + 25.0, 18.0);
                let nm = self.fonts.ellipsize(nm, 14.0, false, rw - 70.0);
                self.fonts.draw(&mut pm, &nm, 74.0, y + 30.0, 14.0, false, TEXT);
                self.hits.push((Rectangle::new((20, y as i32).into(), (rw as i32, 50).into()), a));
            }
        }
        self.greeter_corner(&mut pm, &g, w, h);
        self.push(&pm, 0, 0);
        self.greeter = Some(g);
    }

    /// Esquina inferior derecha: red y apagado (con su menú)
    fn greeter_corner(&mut self, pm: &mut Pixmap, g: &Greeter, w: f32, h: f32) {
        let st = status();
        let (px_, py) = (w - 64.0, h - 64.0);
        let net: &[&str] = if st.net.is_some() { &["network-wired-symbolic", "network-wired", "network-wired-activated"] } else { &["network-wired-disconnected-symbolic", "network-wired-disconnected", "network-offline"] };
        self.themed(pm, net, px_ - 40.0, py + 10.0, 20.0);
        let hov = self.hov(&Action::GPower) || g.power;
        if hov { round_rect(pm, px_, py, 40.0, 40.0, 4.0, rgba(0xffffff, 0.14)); }
        if !self.themed(pm, &["system-shutdown", "system-shutdown-panel"], px_ + 10.0, py + 10.0, 20.0) {
            circle(pm, px_ + 20.0, py + 20.0, 7.0, rgb(TEXT));
        }
        self.hits.insert(0, (Rectangle::new((px_ as i32, py as i32).into(), (40, 40).into()), Action::GPower));
        if g.power {
            let (mw, mh) = (190.0, 2.0 * 40.0 + 12.0);
            let (mx, my) = (w - mw - 16.0, py - mh - 8.0);
            let blur = self.blur.take();
            mica(pm, blur.as_ref(), 0.0, 0.0, mx, my, mw, mh, 8.0, 0.86);
            self.blur = blur;
            for (i, (a, label, names)) in [(Action::GPoweroff, "Apagar", ["system-shutdown", "system-shutdown-panel"]), (Action::GReboot, "Reiniciar", ["system-reboot", "view-refresh"])].into_iter().enumerate() {
                let y = my + 6.0 + i as f32 * 40.0;
                if self.hov(&a) { round_rect(pm, mx + 6.0, y, mw - 12.0, 38.0, 5.0, rgba(0xffffff, 0.08)); }
                self.themed(pm, &names, mx + 18.0, y + 11.0, 16.0);
                self.fonts.draw(pm, label, mx + 46.0, y + 24.0, 13.0, false, TEXT);
                self.hits.insert(0, (Rectangle::new(((mx + 6.0) as i32, y as i32).into(), ((mw - 12.0) as i32, 38).into()), a));
            }
        }
    }

    fn make_cursors(&mut self) {
        // flecha blanca con borde negro
        let mut pm = Pixmap::new(24, 24).unwrap();
        let mut pb = tiny_skia::PathBuilder::new();
        for (i, (x, y)) in [(1.5, 1.5), (1.5, 18.5), (5.8, 14.6), (8.7, 21.0), (11.6, 19.7), (8.9, 13.4), (14.6, 13.4)].iter().enumerate() {
            if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) }
        }
        pb.close();
        let p = pb.finish().unwrap();
        pm.fill_path(&p, &paint(rgb(0xffffff)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        pm.stroke_path(&p, &paint(rgb(0x000000)), &tiny_skia::Stroke { width: 1.2, line_join: tiny_skia::LineJoin::Round, ..Default::default() }, tiny_skia::Transform::identity(), None);
        self.cursors.insert("default", (to_buffer(&pm), (2, 2)));
        // barra de texto
        let mut pm = Pixmap::new(12, 22).unwrap();
        for (x, y, w, h) in [(2.0, 1.0, 8.0, 3.0), (4.5, 1.0, 3.0, 20.0), (2.0, 18.0, 8.0, 3.0)] { rect(&mut pm, x, y, w, h, rgb(0x000000)); }
        for (x, y, w, h) in [(3.0, 2.0, 6.0, 1.0), (5.5, 2.0, 1.0, 18.0), (3.0, 19.0, 6.0, 1.0)] { rect(&mut pm, x, y, w, h, rgb(0xffffff)); }
        self.cursors.insert("text", (to_buffer(&pm), (6, 11)));
        // flechas dobles para cambiar el tamaño: una forma girada en cuatro direcciones
        for (name, deg) in [("ew", 0.0), ("ns", 90.0), ("nwse", 45.0), ("nesw", 135.0)] {
            let mut pm = Pixmap::new(26, 26).unwrap();
            let mut pb = tiny_skia::PathBuilder::new();
            for (i, (x, y)) in [(-10.0, 0.0), (-5.0, -5.0), (-5.0, -1.2), (5.0, -1.2), (5.0, -5.0), (10.0, 0.0), (5.0, 5.0), (5.0, 1.2), (-5.0, 1.2), (-5.0, 5.0)].iter().enumerate() {
                if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) }
            }
            pb.close();
            let t = tiny_skia::Transform::from_rotate(deg).post_translate(13.0, 13.0);
            let p = pb.finish().unwrap();
            pm.stroke_path(&p, &paint(rgb(0x000000)), &tiny_skia::Stroke { width: 2.2, line_join: tiny_skia::LineJoin::Round, ..Default::default() }, t, None);
            pm.fill_path(&p, &paint(rgb(0xffffff)), tiny_skia::FillRule::Winding, t, None);
            self.cursors.insert(name, (to_buffer(&pm), (13, 13)));
        }
        // mano para enlaces y botones: índice, tres dedos doblados, pulgar y palma (contorno negro, relleno blanco)
        let mut pm = Pixmap::new(22, 26).unwrap();
        let parts = [(7.0, 2.0, 4.0, 15.0, 2.0), (10.2, 8.5, 3.8, 9.0, 1.9), (13.2, 9.5, 3.6, 9.0, 1.8), (16.0, 11.0, 3.4, 9.0, 1.7), (7.0, 13.0, 12.4, 10.0, 4.0)];
        let mut tb = tiny_skia::PathBuilder::new();
        for (i, (x, y)) in [(2.6, 12.4), (5.0, 11.6), (9.0, 15.5), (11.0, 22.0), (8.6, 21.6)].iter().enumerate() { if i == 0 { tb.move_to(*x, *y) } else { tb.line_to(*x, *y) } }
        tb.close();
        let thumb = tb.finish().unwrap();
        for (grow, c) in [(1.2, 0x000000), (0.0, 0xffffff)] {
            for (x, y, w, h, r) in parts { round_rect(&mut pm, x - grow, y - grow, w + 2.0 * grow, h + 2.0 * grow, r + grow, rgb(c)); }
            pm.fill_path(&thumb, &paint(rgb(c)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            pm.stroke_path(&thumb, &paint(rgb(c)), &tiny_skia::Stroke { width: 1.0 + 2.0 * grow, line_join: tiny_skia::LineJoin::Round, ..Default::default() }, tiny_skia::Transform::identity(), None);
        }
        for x in [11.4, 14.0, 16.5] { line(&mut pm, x, 11.5, x, 16.0, rgb(0x000000), 0.8); }
        self.cursors.insert("pointer", (to_buffer(&pm), (9, 2)));
    }
}

const CAPTION_W: f32 = 46.0;

/// Barra de título de una ventana (decoración del lado del servidor), al estilo de Windows 11
pub fn titlebar(fonts: &mut Fonts, icon: Option<&Pixmap>, title: &str, w: i32, focused: bool, hover: Option<u8>) -> MemoryRenderBuffer {
    let mut pm = Pixmap::new(w.max(1) as u32, TITLE_H as u32).unwrap();
    let wf = w as f32;
    let bg = if focused { 0x202020 } else { 0x2b2b2b };
    round_rect(&mut pm, 0.0, 0.0, wf, TITLE_H as f32 + 12.0, 8.0, rgb(bg));
    round_rect_stroke(&mut pm, 0.5, 0.5, wf - 1.0, TITLE_H as f32 + 12.0, 8.0, rgba(0xffffff, if focused { 0.10 } else { 0.06 }), 1.0);
    let mut tx = 12.0;
    if let Some(ic) = icon { blit_scaled(&mut pm, ic, 12.0, 8.0, 16.0); tx = 38.0; }
    let t = fonts.ellipsize(title, 12.0, false, (wf - tx - 3.0 * CAPTION_W - 10.0).max(20.0));
    fonts.draw(&mut pm, &t, tx, 20.5, 12.0, false, if focused { TEXT } else { DIM });
    let fg = if focused { TEXT } else { DIM };
    for i in 0..3u8 {
        let bx = wf - CAPTION_W * (i as f32 + 1.0);
        let hov = hover == Some(i);
        if hov {
            if i == 0 {
                round_rect(&mut pm, bx, 0.0, CAPTION_W, TITLE_H as f32 + 12.0, 8.0, rgb(DANGER));
                rect(&mut pm, bx, 0.0, 10.0, TITLE_H as f32, rgb(DANGER));
            } else { rect(&mut pm, bx, 0.0, CAPTION_W, TITLE_H as f32, rgba(0xffffff, 0.08)); }
        }
        let (cx, cy) = (bx + CAPTION_W / 2.0, TITLE_H as f32 / 2.0);
        let c = rgb(if hov && i == 0 { 0xffffff } else { fg });
        match i {
            0 => { line(&mut pm, cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, c, 1.1); line(&mut pm, cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0, c, 1.1); }
            1 => round_rect_stroke(&mut pm, cx - 4.5, cy - 4.5, 9.0, 9.0, 1.5, c, 1.0),
            _ => line(&mut pm, cx - 5.0, cy + 0.5, cx + 5.0, cy + 0.5, c, 1.0),
        }
    }
    rect(&mut pm, 0.0, TITLE_H as f32 - 1.0, wf, 1.0, rgba(0x000000, 0.25));
    to_buffer(&pm)
}

/// Qué parte de la barra de título hay bajo el puntero: 0 cerrar, 1 maximizar, 2 minimizar, 3 título
pub fn titlebar_hit(geo: Rectangle<i32, Logical>, p: Point<f64, Logical>) -> Option<u8> {
    let (x, y) = (p.x - geo.loc.x as f64, p.y - (geo.loc.y - TITLE_H) as f64);
    if x < 0.0 || y < 0.0 || x >= geo.size.w as f64 || y >= TITLE_H as f64 { return None; }
    let from_right = geo.size.w as f64 - x;
    let i = (from_right / CAPTION_W as f64) as u8;
    Some(if i < 3 { i } else { 3 })
}

pub struct Status { pub user: String, pub host: String, pub uptime: String, pub mem: String, pub mem_frac: f32, pub net: Option<String>, pub battery: Option<u32>, pub os: String }

fn vol_icon(v: crate::volume::Volume) -> &'static [&'static str] {
    match (v.on, v.pct) {
        (false, _) | (_, 0) => &["audio-volume-muted-symbolic", "audio-volume-muted"],
        (_, 1..=33) => &["audio-volume-low-symbolic", "audio-volume-low"],
        (_, 34..=66) => &["audio-volume-medium-symbolic", "audio-volume-medium"],
        _ => &["audio-volume-high-symbolic", "audio-volume-high"],
    }
}

pub fn status() -> Status {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() { "usuario".into() } else { std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned() }
    });
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    let uptime = if up >= 3600 { format!("hace {} h {} min", up / 3600, up % 3600 / 60) } else { format!("hace {} min", up / 60) };
    let mi = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| mi.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0);
    let (tot, avail) = (get("MemTotal:"), get("MemAvailable:"));
    let mem = format!("{:.1} / {:.1} GiB", (tot - avail) as f64 / 1048576.0, tot as f64 / 1048576.0);
    let battery = std::fs::read_dir("/sys/class/power_supply").ok().and_then(|rd| rd.flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("BAT"))
        .and_then(|e| std::fs::read_to_string(e.path().join("capacity")).ok()?.trim().parse().ok()));
    let os = std::fs::read_to_string("/etc/os-release").ok().and_then(|s| s.lines().find(|l| l.starts_with("PRETTY_NAME="))
        .map(|l| l[12..].trim_matches('"').to_string())).unwrap_or_else(|| "BuzzOS".into());
    let mem_frac = if tot > 0 { (tot - avail) as f32 / tot as f32 } else { 0.0 };
    Status { user, host, uptime, mem, mem_frac, net: net_info(), battery, os }
}

/// Primera interfaz con IPv4 que no sea loopback
fn net_info() -> Option<String> {
    unsafe {
        let mut ifa: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifa) != 0 { return None; }
        let mut cur = ifa;
        let mut res = None;
        while !cur.is_null() {
            let a = &*cur;
            if !a.ifa_addr.is_null() && (*a.ifa_addr).sa_family as i32 == libc::AF_INET && a.ifa_flags & libc::IFF_LOOPBACK as u32 == 0 {
                let sin = &*(a.ifa_addr as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy();
                res = Some(format!("{name} · {ip}"));
                break;
            }
            cur = a.ifa_next;
        }
        libc::freeifaddrs(ifa);
        res
    }
}

/// Campana de notificaciones, de 16×16
fn bell(pm: &mut Pixmap, x: f32, y: f32, color: u32, full: bool) {
    let mut b = tiny_skia::PathBuilder::new();
    b.move_to(x + 2.5, y + 12.0); b.line_to(x + 13.5, y + 12.0); b.line_to(x + 12.2, y + 9.4); b.line_to(x + 12.2, y + 6.2);
    b.cubic_to(x + 12.2, y + 0.6, x + 3.8, y + 0.6, x + 3.8, y + 6.2); b.line_to(x + 3.8, y + 9.4); b.close();
    if let Some(p) = b.finish() {
        if full { pm.fill_path(&p, &paint(rgb(color)), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None); }
        pm.stroke_path(&p, &paint(rgb(color)), &tiny_skia::Stroke { width: 1.3, line_join: tiny_skia::LineJoin::Round, ..Default::default() }, tiny_skia::Transform::identity(), None);
    }
    line(pm, x + 6.3, y + 14.4, x + 9.7, y + 14.4, rgb(color), 1.4);
}

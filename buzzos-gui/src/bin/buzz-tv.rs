//! buzz-tv — el modo TV de BuzzOS: pantalla de inicio y las apps de la tele, todo con el mando (flechas, Intro, Atrás)
//!   Inicio   seguir viendo, las apps de serie y las que se instalen de la Tienda TV
//!   TDT      canales de televisión con un sintonizador USB (dvbv5 de v4l-utils; solo en el modo TV)
//!   Vídeos   carpeta Vídeos y memorias USB; sigue donde lo dejaste y pasa solo al siguiente capítulo
//!   Música   álbumes con su carátula; sigue sonando mientras se navega
//!   Fotos    miniaturas, pantalla completa y pase de diapositivas
//!   Tienda   apps para TV del repositorio (paquetes «tv-*»)
//!   Ajustes  volumen, Wi-Fi (con teclado en pantalla), Bluetooth (mandos, auriculares), antena, actualizaciones
//! El shell, en modo TV (BUZZ_SHELL_TV=1), trae esta ventana al frente con la tecla Inicio.
use buzz_apps::{audio, bt, drives, icons, pic, run_app_as, sys, theme, tv::{self, mmss, place_list, Art, Card, Channel, Osk, OskEv}, user_dir, video};
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, FontWeight, KeyDownEvent, ObjectFit, RenderImage, SharedString, Window};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scr { Home, Tdt, Videos, Music, Album, Photos, Store, Settings, Wifi, Bluetooth, Scan }

#[derive(Clone)]
enum Act { Open(Scr), Run(String), Resume(PathBuf), Back(String) }

#[derive(Clone)]
enum Item { Dir(PathBuf), Drive(drives::Drive), File(PathBuf) }

#[derive(Clone)]
struct Album { title: String, artist: String, tracks: Vec<(PathBuf, audio::Tags)> }

#[derive(Clone)]
struct Net { ssid: String, hex: String, secure: bool, signal: i32 }

/// Búsqueda de canales de TDT, en marcha o terminada (`end`: None mientras busca; si no, si llegó hasta el final)
struct Scan { step: usize, total: usize, freq: u64, t2: bool, start: Instant, took: Duration, found: Vec<Channel>, stop: Arc<AtomicBool>, end: Option<bool> }
enum ScanEv { Step(usize, u64, bool), Found(Vec<Channel>), End(bool) }

/// Lo que se está viendo a pantalla completa
enum View { None, Photo { list: Vec<PathBuf>, i: usize, slide: Option<Instant> } }

enum Ask { None, Update, Reboot, Install(String, bool), Wifi(String, String, Osk) }

const NO_NET: &str = "No se ha podido conectar con el servidor de BuzzOS. Revisa la conexión a internet";
/// Actualizaciones: qué se sabe y qué se está haciendo
enum Upd { Idle, Checking, Ok, Ready(usize, u64), Working(Arc<Mutex<Prog>>), Reboot, Fail(String) }
#[derive(Default)]
struct Prog { total: usize, down: usize, done: usize }
impl Prog {
    fn text(&self) -> String { if self.done > 0 { format!("Instalando {} de {} · no desenchufes la tele", self.done.min(self.total), self.total) } else { format!("Descargando… {} de {}", self.down.min(self.total), self.total) } }
    /// Una línea de la salida de bpm
    fn line(&mut self, l: &str) {
        if l.contains("descargando ") { self.down += 1; }
        if l.contains("actualizando ") || l.contains(" instalando ") { self.done += 1; if self.done > self.total { self.total = self.done; } }
    }
}
/// «badmin pkg upgrade», contando lo que va haciendo
fn upgrade(p: &Mutex<Prog>) -> Result<(), String> {
    use std::{io::{BufRead, BufReader, Read}, process::{Command, Stdio}};
    let mut c = Command::new("badmin").args(["pkg", "upgrade"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mut err = c.stderr.take().unwrap(); let t = std::thread::spawn(move || { let mut s = String::new(); let _ = err.read_to_string(&mut s); s });
    for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) { p.lock().unwrap().line(&l); }
    let ok = c.wait().map_err(|e| e.to_string())?.success(); let e = drives::plain(&t.join().unwrap_or_default()); eprint!("{e}");
    if ok { Ok(()) } else { Err(format!("No se ha podido actualizar: {}", e.lines().last().unwrap_or("error").trim().trim_start_matches("error: "))) }
}

struct Tv {
    focus: gpui::FocusHandle,
    scr: Scr, back: Vec<(Scr, usize)>,
    // inicio
    rows: Vec<(String, Vec<Card>, Vec<Act>, bool)>, hrow: usize, hcol: Vec<usize>,
    // listas y cuadrículas de cada pantalla
    sel: usize, cols: usize, view_h: f32,
    // vídeos y fotos: carpeta actual (None: el principio) y lo que hay
    dir: Option<PathBuf>, dirs: Vec<(Option<PathBuf>, usize)>, items: Vec<Item>, thumbs: HashMap<PathBuf, Option<Arc<RenderImage>>>, asked: HashSet<PathBuf>,
    // música
    albums: Vec<Album>, album: usize, covers: HashMap<PathBuf, Option<Arc<RenderImage>>>, scanning: bool,
    player: Option<audio::Player>, queue: Vec<PathBuf>, qi: usize, adv: u64, music_on: bool,
    view: View, awake: Instant, now: Vec<tv::Now>,
    pic_full: Option<(PathBuf, Arc<RenderImage>)>,
    channels: Vec<Channel>, scan: Option<Scan>, wifi_to: Option<String>,
    // ajustes
    vol: f32, nets: Vec<Net>, wifi_now: String, iface: Option<String>, bt: Option<bt::Bt>, bt_state: bt::State, bt_busy: bool, bt_poll: Instant,
    store: Vec<(String, String, bool)>, ask: Ask, ok: tv::OkKey,
    power: bool, pcol: usize, switching: bool,
    upd: Upd, upd_next: Instant, store_err: Option<String>,
    msg: Option<(SharedString, Instant)>, clock: String,
}

fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
fn cfg(f: &str) -> PathBuf { home().join(".config/buzz-tv").join(f) }
fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }
fn stem(p: &Path) -> String { p.file_stem().unwrap_or_default().to_string_lossy().into_owned() }
fn has(cmd: &str) -> bool { std::env::var("PATH").unwrap_or_default().split(':').any(|d| Path::new(d).join(cmd).exists()) }
/// Búsqueda simulada, para probar la pantalla sin sintonizador
fn demo_scan() -> bool { std::env::var_os("BUZZ_DEMO_SCAN").is_some() }
fn tuner() -> bool { demo_scan() || Path::new("/dev/dvb/adapter0/frontend0").exists() }
/// Apps instaladas que se declaran para TV (X-BuzzOS-TV=true en su .desktop)
fn tv_apps() -> Vec<(Card, Act)> {
    let mut v = vec![];
    for e in std::fs::read_dir("/usr/share/applications").into_iter().flatten().flatten() {
        let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
        let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(str::to_string);
        if get("X-BuzzOS-TV").as_deref() != Some("true") { continue; }
        let (Some(n), Some(exec)) = (get("Name"), get("Exec")) else { continue };
        let cmd = exec.split_whitespace().filter(|w| !w.starts_with('%')).collect::<Vec<_>>().join(" ");
        let ic = get("Icon").unwrap_or_default();
        let art = icons::icon_path(&[ic.as_str()], 128).map(Art::Icon).unwrap_or_else(|| tv::icon("tv-app", "apps"));
        let color = get("X-BuzzOS-TV-Color").and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok()).unwrap_or(0x2d3a55);
        v.push((Card::new(n, get("Comment").unwrap_or_default(), art, color), Act::Run(cmd)));
    }
    v.sort_by(|a, b| a.0.title.to_lowercase().cmp(&b.0.title.to_lowercase()));
    v
}

fn list_dir(d: &Path, keep: fn(&Path) -> bool) -> Vec<Item> {
    let mut e: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).collect();
    e.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let mut dirs: Vec<Item> = e.iter().filter(|e| e.path().is_dir()).map(|e| Item::Dir(e.path())).collect();
    dirs.extend(e.iter().filter(|e| e.path().is_file() && keep(&e.path())).map(|e| Item::File(e.path())));
    dirs
}

fn walk_audio(d: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 10 || out.len() > 50_000 { return; }
    let mut v: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().collect(); v.sort_by_key(|e| e.file_name());
    for e in v {
        if e.file_name().to_string_lossy().starts_with('.') { continue; }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { walk_audio(&e.path(), out, depth + 1); } else if audio::is_audio(&e.path()) { out.push(e.path()); }
    }
}

fn read_albums(dir: PathBuf) -> Vec<Album> {
    let mut files = vec![]; walk_audio(&dir, &mut files, 0);
    let mut by: Vec<Album> = vec![];
    let mut idx: HashMap<(String, String), usize> = HashMap::new();
    for f in files {
        let t = audio::tags(&f);
        let title = if t.album.is_empty() { f.parent().map(name).unwrap_or_default() } else { t.album.clone() };
        let k = (title.to_lowercase(), f.parent().map(|p| p.to_string_lossy().into_owned()).filter(|_| t.album.is_empty()).unwrap_or_default());
        let i = *idx.entry(k).or_insert_with(|| { by.push(Album { title: title.clone(), artist: t.artist.clone(), tracks: vec![] }); by.len() - 1 });
        if by[i].artist != t.artist && !t.artist.is_empty() && !by[i].artist.is_empty() { by[i].artist = "Varios artistas".into(); }
        by[i].tracks.push((f, t));
    }
    for a in &mut by { a.tracks.sort_by(|x, y| (x.1.disc, x.1.track, x.1.title.to_lowercase()).cmp(&(y.1.disc, y.1.track, y.1.title.to_lowercase()))); }
    by.sort_by(|a, b| (a.artist.to_lowercase(), a.title.to_lowercase()).cmp(&(b.artist.to_lowercase(), b.title.to_lowercase())));
    by
}

/// Canales del archivo de dvbv5-scan, sin repetir nombre
fn read_channels() -> Vec<Channel> { parse_channels(&std::fs::read_to_string(cfg("canales.conf")).unwrap_or_default()) }
fn parse_channels(t: &str) -> Vec<Channel> {
    let mut v: Vec<Channel> = vec![];
    let mut cur: Option<Channel> = None;
    let flush = |c: Option<Channel>, v: &mut Vec<Channel>| if let Some(c) = c { if !c.name.is_empty() && !v.iter().any(|x| x.name == c.name) { v.push(c); } };
    for l in t.lines() {
        let l = l.trim();
        if let Some(n) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) { flush(cur.take(), &mut v); cur = Some(Channel { name: n.trim().to_string(), radio: true, t2: false }); }
        else if let Some(c) = cur.as_mut() {
            if l.starts_with("VIDEO_PID") { c.radio = false; }
            if l.starts_with("DELIVERY_SYSTEM") && l.ends_with("DVBT2") { c.t2 = true; }
        }
    }
    flush(cur.take(), &mut v);
    // primero la tele, después las radios
    v.sort_by_key(|c| c.radio);
    v
}

/// Frecuencias de la TDT en España (canales 21 a 48 de UHF, tras el segundo dividendo digital), en DVB-T y DVB-T2
fn scan_plan() -> Vec<(u64, bool)> { (0..28u64).flat_map(|i| [false, true].map(|t2| ((474 + 8 * i) * 1_000_000, t2))).collect() }
/// Busca en una sola frecuencia; devuelve los canales en el formato de dvbv5-scan
fn scan_one(freq: u64, t2: bool, stop: &AtomicBool) -> String {
    if demo_scan() {
        std::thread::sleep(Duration::from_millis(400));
        let n = (freq / 1_000_000 - 474) / 8;
        return if !t2 && n % 5 == 1 { (1..=3).map(|k| format!("[Canal de prueba {n}-{k}]\n{}\tFREQUENCY = {freq}\n", if k < 3 { "\tVIDEO_PID = 101\n" } else { "" })).collect() } else { String::new() };
    }
    let (plan, out) = (cfg("frecuencia.conf"), cfg("canales-parte.conf"));
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::write(&plan, format!("[TDT]\n\tDELIVERY_SYSTEM = {}\n\tFREQUENCY = {freq}\n\tBANDWIDTH_HZ = 8000000\n", if t2 { "DVBT2" } else { "DVBT" }));
    let c = Command::new("dvbv5-scan").args(["-a", "0", "-f", &tv::frontend(t2)]).arg("-o").arg(&out).arg(&plan).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut c) = c {
        while matches!(c.try_wait(), Ok(None)) {
            if stop.load(Ordering::Relaxed) { let _ = c.kill(); let _ = c.wait(); break; }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let r = std::fs::read(&out).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let _ = std::fs::remove_file(&out); let _ = std::fs::remove_file(&plan);
    r
}

fn wifi_iface() -> Option<String> {
    std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().find(|e| e.path().join("wireless").exists()).map(|e| e.file_name().to_string_lossy().into_owned())
}
fn unhex(h: &str) -> String { let b: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect(); String::from_utf8_lossy(&b).into_owned() }
fn current_ssid(i: &str) -> String {
    let o = Command::new("iw").args(["dev", i, "link"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    o.lines().find_map(|l| l.trim().strip_prefix("SSID: ")).unwrap_or("").to_string()
}
fn ip_addr() -> String {
    let o = Command::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    o.lines().find_map(|l| l.split_whitespace().skip_while(|w| *w != "inet").nth(1)).map(|a| a.split('/').next().unwrap_or("").to_string()).unwrap_or_default()
}
fn ssh_on() -> bool { std::fs::read_to_string("/run/sshd.pid").is_ok_and(|t| std::path::Path::new(&format!("/proc/{}", t.trim())).exists() && !t.trim().is_empty()) }
/// HDMI-CEC (servicio bcec): activado, si enciende y apaga la tele, y la marca de la tele que ha contestado. None: este equipo no tiene
fn cec() -> Option<(bool, bool, Option<String>)> {
    if !(0..4).any(|n| Path::new(&format!("/dev/cec{n}")).exists()) { return None; }
    let t = std::fs::read_to_string("/etc/bcec/bcec.conf").ok()?; let on = |k: &str| !t.lines().any(|l| l.trim() == format!("{k}=no"));
    let tv = std::fs::read_dir("/run/bcec").into_iter().flatten().flatten().filter_map(|e| std::fs::read_to_string(e.path()).ok()).find(|t| t.contains("conectada=si")).map(|t| t.lines().find_map(|l| l.strip_prefix("tele=")).unwrap_or("").to_string());
    Some((on("activo"), on("energia"), tv))
}
fn model() -> String { std::fs::read_to_string("/proc/device-tree/model").map(|m| m.trim_end_matches('\0').to_string()).unwrap_or_else(|_| "PC".into()) }

impl Tv {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this.update_in(cx, |s: &mut Tv, w, cx| s.tick(w, cx)).is_err() { break; }
        }).detach();
        let mut s = Tv { focus: cx.focus_handle(), scr: Scr::Home, back: vec![], rows: vec![], hrow: 0, hcol: vec![], sel: 0, cols: 1, view_h: 600.,
            dir: None, dirs: vec![], items: vec![], thumbs: HashMap::new(), asked: HashSet::new(),
            albums: vec![], album: 0, covers: HashMap::new(), scanning: false, player: None, queue: vec![], qi: 0, adv: 0, music_on: false,
            view: View::None, awake: Instant::now(), now: vec![],
            pic_full: None, channels: read_channels(), scan: None, wifi_to: None,
            vol: tv::volume(), nets: vec![], wifi_now: String::new(), iface: wifi_iface(), bt: None, bt_state: bt::State::default(), bt_busy: false, bt_poll: Instant::now(),
            store: vec![], ask: Ask::None, ok: Default::default(), switching: false, power: false, pcol: 0, msg: None, clock: tv::now().0,
            upd: Upd::Idle, upd_next: Instant::now() + Duration::from_secs(45), store_err: None };
        s.build_home(); s.focus.focus(w, cx);
        s
    }

    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }

    // ------------------------------------------------------------ inicio

    fn build_home(&mut self) {
        let mut rows = vec![];
        // lo que sigue en marcha en otras apps: el vídeo de la esquina y la radio
        self.now = ["buzz-tv-player", "buzz-tv-radio"].iter().filter_map(|a| tv::now_get(a)).collect();
        if !self.now.is_empty() { rows.push(("Ahora".to_string(), self.now.iter().map(|n| if n.app == "buzz-tv-player" { Card::new(&*n.title, "Volver a pantalla completa", Art::Glyph("fullscreen"), 0x1b4f8f) } else { Card::new(&*n.title, "Sonando en Radio", Art::Glyph("radio"), 0x7a3b8f) }).collect(), self.now.iter().map(|n| Act::Back(n.app.clone())).collect(), false)); }
        let seguir: Vec<(f64, PathBuf)> = place_list().into_iter().map(|(a, p)| (a, PathBuf::from(p))).filter(|(_, p)| p.is_file()).take(10).collect();
        if !seguir.is_empty() {
            rows.push(("Seguir viendo".to_string(), seguir.iter().map(|(at, p)| Card::new(stem(p), format!("Desde el minuto {}", mmss(*at)), Art::Glyph("play"), 0x8b2c4a)).collect(),
                seguir.iter().map(|(_, p)| Act::Resume(p.clone())).collect(), false));
        }
        let c = |t: &str, s: &str, g: &'static str, col: u32| Card::new(t, s, match t { "TDT" => tv::icon("tv-tdt", g), "Vídeos" => tv::icon("tv-videos", g), "Música" => tv::icon("tv-musica", g), "Fotos" => tv::icon("tv-fotos", g), "Tienda TV" => tv::icon("tv-tienda", g), "Ajustes" => tv::icon("tv-ajustes", g), _ => Art::Glyph(g) }, col);
        let mut cards = vec![c("TDT", if self.channels.is_empty() { "Televisión por antena" } else { "Canales en directo" }, "video", 0x1b4f8f),
            c("Vídeos", "Películas y series", "play", 0x8b2c4a), c("Música", "Tus álbumes", "music", 0x1e6f5c), c("Fotos", "Imágenes y vídeos de la cámara", "picture", 0x6b3fa0)];
        let mut acts = vec![Act::Open(Scr::Tdt), Act::Open(Scr::Videos), Act::Open(Scr::Music), Act::Open(Scr::Photos)];
        cards.push(c("Tienda TV", "Más apps para la tele", "package", 0x8a6d1f)); acts.push(Act::Open(Scr::Store));
        cards.push(c("Ajustes", if matches!(self.upd, Upd::Ready(..)) { "Hay actualizaciones" } else { "Red, sonido, mandos, antena" }, "settings", 0x3a3a46)); acts.push(Act::Open(Scr::Settings));
        rows.push(("Para ti".to_string(), cards, acts, true));
        let apps = tv_apps();
        if apps.is_empty() { rows.push(("Mis apps".to_string(), vec![c("Consigue apps", "Radio, el tiempo y más, en la Tienda TV", "plus", 0x2b2b33)], vec![Act::Open(Scr::Store)], false)); }
        else { let (c, a): (Vec<_>, Vec<_>) = apps.into_iter().unzip(); rows.push(("Mis apps".to_string(), c, a, false)); }
        let n = rows.len();
        self.hcol.resize(n, 0); for (i, r) in rows.iter().enumerate() { self.hcol[i] = self.hcol[i].min(r.1.len().saturating_sub(1)); }
        // el foco empieza en «Para ti»
        if self.rows.is_empty() { self.hrow = rows.iter().position(|r| r.0 == "Para ti").unwrap_or(0); }
        // al aparecer o desaparecer filas, el foco se queda en la misma
        else if let Some(i) = self.rows.get(self.hrow).and_then(|o| rows.iter().position(|r| r.0 == o.0)) { if i != self.hrow { self.hcol[i] = 0; } self.hrow = i; }
        self.hrow = self.hrow.min(n - 1);
        self.rows = rows;
    }

    fn act(&mut self, a: Act, w: &mut Window, cx: &mut Context<Self>) {
        match a {
            Act::Open(s) => self.open(s, w, cx),
            Act::Run(c) => if c.starts_with("buzz-tv-") { buzz_apps::tell_shell(format!("tv-app {c}")) } else { tv::spawn(&c) },
            Act::Back(a) => buzz_apps::tell_shell(format!("tv-app {a}")),
            Act::Resume(p) => { let list = p.parent().map(|d| list_dir(d, video::is_video)).unwrap_or_default().into_iter().filter_map(|i| if let Item::File(f) = i { Some(f) } else { None }).collect::<Vec<_>>(); let i = list.iter().position(|x| *x == p).unwrap_or(0); self.play_video(if list.is_empty() { vec![p] } else { list }, i, cx); }
        }
    }

    fn open(&mut self, s: Scr, _w: &mut Window, cx: &mut Context<Self>) {
        self.back.push((self.scr, self.sel)); self.scr = s; self.sel = 0;
        match s {
            Scr::Videos => { self.dir = None; self.dirs.clear(); self.load_items(); }
            Scr::Photos => { self.dir = None; self.dirs.clear(); self.load_items(); }
            Scr::Music => if self.albums.is_empty() && !self.scanning { self.scan_music(user_dir("MUSIC"), cx) },
            Scr::Tdt => { self.channels = read_channels(); }
            Scr::Store => self.load_store(true, cx),
            Scr::Wifi => self.wifi_scan(cx),
            Scr::Bluetooth => self.bt_open(cx),
            _ => {}
        }
        cx.notify();
    }

    fn go_back(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.scr, Scr::Videos | Scr::Photos) { if let Some((d, sel)) = self.dirs.pop() { self.dir = d; self.load_items(); self.sel = sel; return; } }
        if self.scr == Scr::Bluetooth { if let (Some(b), Some(a)) = (self.bt.clone(), self.bt_state.adapter.clone()) { if self.bt_state.scanning { std::thread::spawn(move || { let _ = b.scan(&a, false); }); } } }
        match self.back.pop() { Some((s, sel)) => { self.scr = s; self.sel = sel; } None => self.scr = Scr::Home }
        if self.scr == Scr::Home { self.build_home(); }
        cx.notify();
    }

    // ------------------------------------------------------------ vídeos y fotos

    fn photos(&self) -> bool { self.scr == Scr::Photos }
    fn load_items(&mut self) {
        let keep: fn(&Path) -> bool = if self.photos() { pic::is_image } else { video::is_video };
        self.items = match &self.dir {
            Some(d) => list_dir(d, keep),
            None => {
                let base = user_dir(if self.photos() { "PICTURES" } else { "VIDEOS" });
                let mut v = if base != home() { list_dir(&base, keep) } else { vec![] };
                v.extend(drives::list().into_iter().filter(|d| !d.phone).map(Item::Drive));
                v
            }
        };
        self.sel = 0;
    }
    fn item_card(&self, it: &Item) -> Card {
        match it {
            Item::Dir(d) => Card::new(name(d), "Carpeta", Art::Glyph("folder"), 0x8a6d1f),
            Item::Drive(d) => Card::new(d.name.clone(), "Memoria USB", Art::Glyph("usb"), 0x2d5a8f),
            Item::File(f) if self.photos() => Card::new(stem(f), "", match self.thumbs.get(f) { Some(Some(t)) => Art::Pic(t.clone()), _ => Art::Glyph("picture") }, 0x2a2a35),
            Item::File(f) => { let at = tv::place(&f.to_string_lossy()); Card::new(stem(f), if at > 0.0 { format!("Sigue en {}", mmss(at)) } else { String::new() }, Art::Glyph("video"), 0x8b2c4a) }
        }
    }
    fn enter_item(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(it) = self.items.get(i).cloned() else { return };
        match it {
            Item::Dir(d) => { self.dirs.push((self.dir.take(), i)); self.dir = Some(d); self.load_items(); }
            Item::Drive(d) => match drives::open(&d) { Ok(p) => { self.dirs.push((self.dir.take(), i)); self.dir = Some(p); self.load_items(); } Err(e) => self.say(e) },
            Item::File(f) => {
                let files: Vec<PathBuf> = self.items.iter().filter_map(|x| if let Item::File(p) = x { Some(p.clone()) } else { None }).collect();
                let k = files.iter().position(|p| *p == f).unwrap_or(0);
                if self.photos() { self.view = View::Photo { list: files, i: k, slide: None }; self.load_full(cx); } else { self.play_video(files, k, cx); }
            }
        }
        cx.notify();
    }
    fn thumb(&mut self, p: &Path, cx: &mut Context<Self>) {
        if self.thumbs.contains_key(p) || !self.asked.insert(p.to_path_buf()) { return; }
        let q = p.to_path_buf();
        cx.spawn(async move |this, cx| {
            let r = q.clone();
            let t = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| pic::thumb(&r)).ok().flatten() }).await;
            let _ = this.update(cx, |s, cx| { s.asked.remove(&q); if s.thumbs.len() > 600 { s.thumbs.clear(); } s.thumbs.insert(q, t); cx.notify(); });
        }).detach();
    }
    fn load_full(&mut self, cx: &mut Context<Self>) {
        let View::Photo { list, i, .. } = &self.view else { return };
        let Some(p) = list.get(*i).cloned() else { return };
        cx.spawn(async move |this, cx| {
            let q = p.clone();
            let r = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| pic::load(&q).ok().map(|m| m.level(1920.).clone())).ok().flatten() }).await;
            let _ = this.update(cx, |s, cx| { match r { Some(img) => s.pic_full = Some((p, img)), None => s.say(format!("No se puede abrir {}", name(&p))) } cx.notify(); });
        }).detach();
    }

    // ------------------------------------------------------------ reproductor de vídeo y TDT

    fn apply_vol(&self) { if let Some(p) = &self.player { p.volume(self.vol); } }
    fn set_vol(&mut self, v: f32) { self.vol = v.clamp(0., 1.); tv::set_volume(self.vol); self.apply_vol(); self.say(format!("Volumen {} %", (self.vol * 100.).round())); }
    fn play_video(&mut self, list: Vec<PathBuf>, i: usize, _cx: &mut Context<Self>) {
        let clips = list.iter().map(|p| { let k = p.to_string_lossy().into_owned(); tv::Clip { title: stem(p), sub: p.parent().map(name).unwrap_or_default(), url: k.clone(), key: k, ..Default::default() } }).collect();
        tv::play(&tv::Play { clips, at: i, ..Default::default() });
    }
    fn watch(&mut self, i: usize, _cx: &mut Context<Self>) { self.sel = i; tv::play(&tv::Play { channels: self.channels.clone(), at: i, ..Default::default() }); }
    /// El sintonizador solo lo puede usar un programa: antes de buscar canales se cierra la TDT si se está viendo
    fn free_tuner(&self) -> bool { let on = tv::now_get("buzz-tv-player").is_some_and(|n| n.sub == "TDT"); if on { buzz_apps::tell_shell("tv-pip close"); } on }
    fn close_view(&mut self, cx: &mut Context<Self>) { self.view = View::None; self.pic_full = None; cx.notify(); }
    fn scan_busy(&self) -> bool { self.scan.as_ref().is_some_and(|s| s.end.is_none()) }
    fn tdt_scan(&mut self, cx: &mut Context<Self>) {
        if self.scan_busy() { return; }
        if !tuner() { self.say("No hay ningún sintonizador de TDT conectado"); return; }
        if !demo_scan() && !has("dvbv5-scan") { self.say("Falta dvbv5-scan: instala el paquete v4l-utils"); return; }
        let wait = self.free_tuner();
        let _ = std::fs::create_dir_all(cfg("canales.conf").parent().unwrap());
        let plan = scan_plan(); let stop = Arc::new(AtomicBool::new(false));
        self.scan = Some(Scan { step: 0, total: plan.len(), freq: plan[0].0, t2: false, start: Instant::now(), took: Duration::ZERO, found: vec![], stop: stop.clone(), end: None });
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<ScanEv>();
        std::thread::spawn(move || {
            // la TDT tarda un momento en soltar el sintonizador
            if wait { std::thread::sleep(Duration::from_millis(1500)); }
            let (mut all, mut hit) = (String::new(), 0u64);
            for (i, (freq, t2)) in plan.into_iter().enumerate() {
                if stop.load(Ordering::Relaxed) { break; }
                if tx.unbounded_send(ScanEv::Step(i, freq, t2)).is_err() { return; }
                if t2 && hit == freq { continue; } // ya hay TDT normal en esta frecuencia
                let r = scan_one(freq, t2, &stop);
                let new = parse_channels(&r);
                if !new.is_empty() { hit = freq; all += &r; all.push('\n'); let _ = tx.unbounded_send(ScanEv::Found(new)); }
            }
            let whole = !stop.load(Ordering::Relaxed);
            // si se detiene o no aparece nada, se conservan los canales de antes
            if whole && !all.is_empty() { let new = cfg("canales-nuevos.conf"); if std::fs::write(&new, &all).is_ok() { let _ = std::fs::rename(&new, cfg("canales.conf")); } }
            let _ = tx.unbounded_send(ScanEv::End(whole));
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(ev) = rx.next().await {
                let last = matches!(ev, ScanEv::End(_));
                let r = this.update(cx, |s, cx| {
                    let away = s.scr != Scr::Scan;
                    let Some(x) = s.scan.as_mut() else { return };
                    match ev {
                        ScanEv::Step(i, f, t2) => { x.step = i; x.freq = f; x.t2 = t2; }
                        ScanEv::Found(v) => for c in v { if !x.found.iter().any(|o| o.name == c.name) { x.found.push(c); } },
                        ScanEv::End(whole) => {
                            x.took = x.start.elapsed(); x.end = Some(whole); if whole { x.step = x.total; }
                            let n = x.found.len(); s.channels = read_channels();
                            if away && whole { s.say(if n == 0 { "Búsqueda de canales terminada: no se ha encontrado ninguno".to_string() } else { format!("Búsqueda terminada: {n} canales encontrados") }); }
                        }
                    }
                    cx.notify();
                });
                if r.is_err() || last { break; }
            }
        }).detach();
        cx.notify();
    }
    /// Intro en la pantalla de búsqueda: detener, ver la TDT o volver a buscar
    fn scan_enter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.scan.as_ref().map(|s| (s.end, s.found.is_empty())) {
            Some((None, _)) => { if let Some(s) = &self.scan { s.stop.store(true, Ordering::Relaxed); } }
            Some((Some(true), false)) => { self.go_back(w, cx); self.open(Scr::Tdt, w, cx); }
            _ => self.tdt_scan(cx),
        }
    }
    fn scan_view(&self) -> (AnyElement, Vec<(&'static str, &'static str)>) {
        let soft = rgba(0xffffffaa);
        let Some(s) = &self.scan else {
            return (div().flex().flex_col().size_full().child(tv::header("search", "Buscar canales de TDT", "")).child(empty("search", "No se ha podido empezar a buscar", "Conecta el sintonizador de TDT y la antena, y pulsa OK")).into_any_element(), vec![("OK", "buscar"), ("Atrás", "volver")]);
        };
        let pct = s.step as f32 / s.total.max(1) as f32;
        let clock = |d: Duration| format!("{}:{:02}", d.as_secs() / 60, d.as_secs() % 60);
        let took = if s.end.is_some() { s.took } else { s.start.elapsed() };
        // el tiempo que falta, según lo que ha tardado hasta ahora
        let left = if s.step >= 4 { let l = took.mul_f32((1. - pct) / pct); if l.as_secs() < 60 { "menos de 1 min".into() } else { format!("unos {} min", l.as_secs().div_ceil(60)) } } else { "calculando…".to_string() };
        let radios = s.found.iter().filter(|c| c.radio).count(); let tvs = s.found.len() - radios;
        let (title, sub) = match (s.end, s.found.is_empty()) {
            (None, _) if s.stop.load(Ordering::Relaxed) => ("Deteniendo…".to_string(), String::new()),
            (None, _) => (format!("Probando el canal {}", 21 + (s.freq / 1_000_000 - 474) / 8), format!("{} MHz · {}", s.freq / 1_000_000, if s.t2 { "TDT de segunda generación (DVB-T2)" } else { "TDT (DVB-T)" })),
            (Some(false), _) => ("Búsqueda detenida".into(), "Se conservan los canales que ya tenías".into()),
            (Some(true), true) => ("No se ha encontrado ningún canal".into(), "Comprueba el cable de la antena; si puedes, prueba en la toma de la pared".into()),
            (Some(true), false) => ("Búsqueda terminada".into(), "Los canales ya están guardados".into()),
        };
        let stat = |n: String, t: &str| div().flex().flex_col().gap_1().flex_1().px_6().py_4().rounded(px(12.)).bg(rgba(0xffffff12))
            .child(div().text_size(px(32.)).font_weight(FontWeight::SEMIBOLD).child(n)).child(div().text_size(px(16.)).text_color(soft).child(t.to_string()));
        let small = self.view_h < 640.;
        let names = s.found.iter().rev().take(if small { 12 } else { 40 }).map(|c| div().flex().items_center().gap_2().px_4().py_2().rounded(px(8.)).bg(rgba(0xffffff12)).text_size(px(18.))
            .child(buzz_apps::fluent::glyph(if c.radio { "music" } else { "video" }, 18.).text_color(theme::accent())).child(c.name.clone())).collect::<Vec<_>>();
        let body = div().flex_1().min_h_0().overflow_hidden().flex().flex_col().gap(px(if small { 16. } else { 28. })).px(px(tv::PAD)).pb_4()
            .child(div().flex().items_end().gap_6()
                .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                    .child(div().text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(19.)).text_color(soft).child(sub)))
                .child(div().flex_none().text_size(px(64.)).font_weight(FontWeight::LIGHT).child(format!("{} %", (pct * 100.) as u32))))
            .child(div().h(px(14.)).w_full().rounded_full().overflow_hidden().bg(rgba(0xffffff1f)).child(div().h_full().rounded_full().w(gpui::relative(pct)).bg(theme::accent())))
            .child(div().flex().gap_5()
                .child(stat(tvs.to_string(), if tvs == 1 { "canal de TV" } else { "canales de TV" })).child(stat(radios.to_string(), if radios == 1 { "emisora de radio" } else { "emisoras de radio" }))
                .child(stat(clock(took), "tiempo transcurrido")).when(s.end.is_none(), |d| d.child(stat(left, "tiempo restante"))))
            .when(!names.is_empty(), |d| d.child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Canales encontrados")).child(div().flex_1().min_h_0().overflow_hidden().flex().flex_wrap().content_start().gap_3().children(names)));
        let keys = match (s.end, s.found.is_empty()) { (None, _) => vec![("OK", "detener"), ("Atrás", "seguir buscando en segundo plano")], (Some(true), false) => vec![("OK", "ver la TDT"), ("Atrás", "volver")], _ => vec![("OK", "buscar otra vez"), ("Atrás", "volver")] };
        (div().flex().flex_col().size_full().child(tv::header("search", "Buscar canales de TDT", "")).child(body).into_any_element(), keys)
    }

    // ------------------------------------------------------------ música

    fn scan_music(&mut self, d: PathBuf, cx: &mut Context<Self>) {
        self.scanning = true;
        cx.spawn(async move |this, cx| {
            let v = cx.background_executor().spawn(async move { if d == home() { vec![] } else { read_albums(d) } }).await;
            let _ = this.update(cx, |s, cx| { s.albums = v; s.scanning = false; cx.notify(); });
        }).detach();
    }
    fn cover(&mut self, a: usize, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let p = self.albums.get(a)?.tracks.first()?.0.clone();
        if let Some(c) = self.covers.get(&p) { return c.clone(); }
        if !self.asked.insert(p.clone()) { return None; }
        cx.spawn(async move |this, cx| {
            let r = p.clone();
            let c = cx.background_executor().spawn(async move { std::panic::catch_unwind(|| audio::cover(&r).and_then(|d| pic::small(&d, 400)).or_else(|| {
                let dir = r.parent()?; ["cover.jpg", "folder.jpg", "cover.png", "front.jpg", "Folder.jpg", "Cover.jpg"].iter().map(|f| dir.join(f)).find(|f| f.is_file()).and_then(|f| pic::thumb(&f)) })).ok().flatten() }).await;
            let _ = this.update(cx, |s, cx| { s.asked.remove(&p); s.covers.insert(p, c); cx.notify(); });
        }).detach();
        None
    }
    fn play_track(&mut self, a: usize, t: usize) {
        let Some(al) = self.albums.get(a) else { return };
        self.queue = al.tracks.iter().map(|x| x.0.clone()).collect(); self.qi = t;
        if self.player.is_none() { self.player = Some(audio::Player::new()); }
        let p = self.player.as_ref().unwrap();
        p.volume(self.vol); p.play(&self.queue[t]); p.set_next(self.queue.get(t + 1).cloned()); self.adv = p.status().advanced; self.music_on = true; tv::audio_take("buzz-tv");
    }
    fn now_playing(&self) -> Option<(String, String, bool)> {
        let p = self.player.as_ref()?; if !self.music_on { return None; }
        let st = p.status(); let path = st.path.clone()?;
        let t = self.albums.iter().flat_map(|a| a.tracks.iter()).find(|x| x.0 == path).map(|x| x.1.clone()).unwrap_or_default();
        Some((if t.title.is_empty() { stem(&path) } else { t.title }, t.artist, st.playing))
    }

    // ------------------------------------------------------------ tienda

    fn load_store(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let fill = |s: &mut Tv| {
            let inst: HashSet<String> = sys::installed().into_iter().map(|p| p.name).collect();
            s.store = sys::available().into_iter().map(|(_, e)| e.info).filter(|p| p.name.starts_with("tv-")).map(|p| { let i = inst.contains(&p.name); (p.name, p.description, i) }).collect();
        };
        fill(self);
        if refresh && !matches!(self.upd, Upd::Working(_)) {
            self.store_err = None;
            cx.spawn(async move |this, cx| {
                let r = cx.background_executor().spawn(async { drives::admin(&["pkg", "update"], "") }).await;
                let _ = this.update(cx, |s, cx| { fill(s); s.store_err = r.err().map(|_| NO_NET.to_string()); if s.store_err.is_none() { s.upd_found(false); } cx.notify(); });
            }).detach();
        }
    }
    fn store_do(&mut self, n: String, install: bool, cx: &mut Context<Self>) {
        if let Upd::Working(_) = self.upd { self.say("Espera a que termine la actualización"); return; }
        self.say(if install { format!("Instalando {}…", nice(&n)) } else { format!("Quitando {}…", nice(&n)) });
        cx.spawn(async move |this, cx| {
            let m = n.clone();
            let r = cx.background_executor().spawn(async move { drives::admin(&["pkg", if install { "install" } else { "remove" }, &m], "") }).await;
            let _ = this.update(cx, |s, cx| { s.say(match r { Ok(_) => if install { "Instalada: ya está en Mis apps".to_string() } else { "Quitada".to_string() }, Err(e) => e }); s.load_store(false, cx); cx.notify(); });
        }).detach();
    }

    // ------------------------------------------------------------ ajustes

    fn settings_rows(&self) -> Vec<(&'static str, &'static str, String, String)> {
        let mut v = vec![("vol", "Volumen", "← → para subir o bajar".to_string(), format!("{} %", (self.vol * 100.).round()))];
        if self.iface.is_some() { v.push(("wifi", "Wi-Fi", if self.wifi_now.is_empty() { "Sin conectar".into() } else { format!("Conectado a {}", self.wifi_now) }, String::new())); }
        v.push(("bt", "Bluetooth", "Mandos, auriculares y altavoces".into(), String::new()));
        let ip = ip_addr();
        v.push(("net", "Red", if ip.is_empty() { "Sin conexión".into() } else { format!("Dirección IP {ip}") }, String::new()));
        let tdt = match self.scan.as_ref().filter(|x| x.end.is_none()) { Some(x) => format!("Buscando… {} % · {} encontrados · OK para ver el progreso", x.step * 100 / x.total, x.found.len()), None if tuner() => format!("{} canales guardados · tarda unos minutos, con la antena conectada", self.channels.len()), None => "Conecta un sintonizador de TDT USB".into() };
        v.push(("tdt", "Buscar canales de TDT", tdt, String::new()));
        let yes = |b: bool| if b { "Sí" } else { "No" }.to_string();
        if let Some((on, power, tv)) = cec() {
            v.push(("cec", "Mando de la tele (HDMI-CEC)", match tv { _ if !on => "Maneja BuzzOS TV con el mando de tu tele".into(), Some(t) if t.is_empty() => "La tele está conectada: ya puedes usar su mando".into(), Some(t) => format!("Tele {t} conectada: ya puedes usar su mando"), None => "La tele no contesta. Actívalo en sus ajustes: Anynet+, SimpLink, Bravia Sync…".into() }, yes(on)));
            if on { v.push(("cecp", "Encender y apagar la tele", "Al arrancar y al apagar BuzzOS TV".into(), yes(power))); }
        }
        if has("sshd") { let on = ssh_on(); v.push(("ssh", "Acceso por SSH", if on { format!("Desde otro equipo: ssh {}@{}", std::env::var("USER").unwrap_or_default(), if ip.is_empty() { "…" } else { &ip }) } else { "Para manejar este equipo desde otro con tu contraseña".into() }, yes(on))); }
        let (t, d) = match &self.upd {
            Upd::Idle => ("Buscar actualizaciones", "Del sistema y de las apps".to_string()), Upd::Checking => ("Buscar actualizaciones", "Buscando…".into()),
            Upd::Ok => ("Buscar actualizaciones", "Todo está al día".into()), Upd::Fail(e) => ("Buscar actualizaciones", e.clone()),
            Upd::Ready(n, b) => ("Instalar actualizaciones", format!("{} · {} de descarga", if *n == 1 { "1 paquete".into() } else { format!("{n} paquetes") }, mb(*b))),
            Upd::Working(p) => ("Actualizando", p.lock().unwrap().text()), Upd::Reboot => ("Actualizado", "Reinicia para terminar · OK para reiniciar".into()),
        };
        v.push(("upd", t, d, if matches!(self.upd, Upd::Ready(..)) { "●".into() } else { String::new() }));
        v.push(("about", "Acerca de", format!("{} · {}", sys::os_name(), model()), String::new()));
        if has("buzz-settings") { v.push(("adv", "Más ajustes", "Con teclado y ratón".into(), String::new())); }
        v.push(("power", "Apagar o reiniciar", String::new(), String::new()));
        v
    }
    fn settings_enter(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        match k {
            "wifi" => self.open(Scr::Wifi, w, cx),
            "bt" => self.open(Scr::Bluetooth, w, cx),
            "tdt" => { self.tdt_scan(cx); if self.scan_busy() { self.open(Scr::Scan, w, cx); } }
            "upd" => match self.upd { Upd::Checking | Upd::Working(_) => {}, Upd::Ready(..) => self.ask = Ask::Update, Upd::Reboot => self.ask = Ask::Reboot, _ => self.upd_check(true, cx) },
            "ssh" | "cec" | "cecp" => {
                if self.switching { return; } self.switching = true;
                let (args, ok): (Vec<&'static str>, &'static str) = match (k, cec()) {
                    ("ssh", _) => if ssh_on() { (vec!["ssh", "off"], "Acceso por SSH apagado") } else { (vec!["ssh", "on"], "SSH activado. Cualquiera de tu red que sepa tu contraseña puede entrar") },
                    ("cec", Some((true, ..))) => (vec!["cec", "activo", "off"], "HDMI-CEC apagado"), ("cec", _) => (vec!["cec", "activo", "on"], "HDMI-CEC activado"),
                    (_, Some((_, true, _))) => (vec!["cec", "energia", "off"], "La tele ya no se enciende ni se apaga con BuzzOS TV"), _ => (vec!["cec", "energia", "on"], "La tele se encenderá y se apagará con BuzzOS TV"),
                };
                cx.spawn(async move |this, cx| {
                    let r = cx.background_executor().spawn(async move { drives::admin(&args, "") }).await;
                    let _ = this.update(cx, |s, cx| { s.switching = false; s.say(match r { Ok(_) => ok.to_string(), Err(e) => e }); cx.notify(); });
                }).detach();
            }
            "adv" => tv::spawn("buzz-settings"),
            "power" => { self.power = true; self.pcol = 0; }
            _ => {}
        }
    }
    /// Mira en el índice ya descargado si hay algo más nuevo que lo instalado
    fn upd_found(&mut self, ask: bool) {
        if matches!(self.upd, Upd::Working(_) | Upd::Reboot) { return; }
        let v = sys::upgrades();
        self.upd = if v.is_empty() { Upd::Ok } else { Upd::Ready(v.len(), v.iter().map(|e| e.size).sum()) };
        if ask { if v.is_empty() { self.say("Todo está al día"); } else { self.ask = Ask::Update; } }
        self.build_home();
    }
    fn upd_check(&mut self, user: bool, cx: &mut Context<Self>) {
        self.upd_next = Instant::now() + Duration::from_secs(12 * 3600);
        if matches!(self.upd, Upd::Checking | Upd::Working(_) | Upd::Reboot) { return; }
        let before = matches!(self.upd, Upd::Ready(..));
        self.upd = Upd::Checking;
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { drives::admin(&["pkg", "update"], "") }).await;
            let _ = this.update(cx, |s, cx| {
                match r {
                    Ok(_) => { s.upd = Upd::Idle; let ask = user && s.scr == Scr::Settings && matches!(s.ask, Ask::None); s.upd_found(ask);
                        if !user && !before && matches!(s.upd, Upd::Ready(..)) && matches!(s.view, View::None) { s.say("Hay actualizaciones: Ajustes › Instalar actualizaciones"); } }
                    // sin red al encender: se vuelve a intentar en un rato, sin molestar
                    Err(_) => { s.upd = if user { s.say(NO_NET); Upd::Fail(NO_NET.into()) } else { s.upd_next = Instant::now() + Duration::from_secs(900); Upd::Idle }; }
                }
                cx.notify();
            });
        }).detach();
    }
    fn upd_install(&mut self, cx: &mut Context<Self>) {
        let Upd::Ready(n, _) = self.upd else { return };
        let apps = sys::upgrades().iter().all(|e| e.info.name.starts_with("tv-"));
        let p = Arc::new(Mutex::new(Prog { total: n, ..Default::default() })); self.upd = Upd::Working(p.clone());
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { upgrade(&p) }).await;
            let _ = this.update(cx, |s, cx| {
                match r { Ok(_) if apps => { s.upd = Upd::Ok; s.say("Apps actualizadas"); s.build_home(); } Ok(_) => { s.upd = Upd::Reboot; if matches!(s.ask, Ask::None) && matches!(s.view, View::None) { s.ask = Ask::Reboot; } } Err(e) => { s.say(e.clone()); s.upd = Upd::Fail(e); } }
                if s.scr == Scr::Store { s.load_store(false, cx); }
                cx.notify();
            });
        }).detach();
    }
    fn wifi_scan(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.iface.clone() else { return };
        self.wifi_now = current_ssid(&i);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { drives::admin(&["wifi-scan", &i], "") }).await;
            let _ = this.update(cx, |s, cx| { match r {
                Ok(o) => s.nets = o.lines().filter_map(|l| { let f: Vec<&str> = l.split('\t').collect(); Some(Net { signal: f.first()?.parse().ok()?, secure: *f.get(1)? == "1", ssid: unhex(f.get(2)?), hex: f.get(2)?.to_string() }) }).collect(),
                Err(e) => s.say(e) } cx.notify(); });
        }).detach();
    }
    /// Apagar a mitad de una actualización dejaría el sistema a medias
    fn power_do(&mut self, i: usize) {
        self.power = false;
        if i < 2 && matches!(self.upd, Upd::Working(_)) { self.say("Se está actualizando: espera a que termine para apagar"); return; }
        tv::spawn(["bpower poweroff", "bpower reboot", "buzz-unlock --lock"][i]);
    }
    fn wifi_connect(&mut self, hex: String, ssid: String, pw: String, cx: &mut Context<Self>) {
        let Some(i) = self.iface.clone() else { return };
        if self.wifi_to.is_some() { return; }
        self.wifi_to = Some(ssid.clone()); self.wifi_now.clear();
        cx.spawn(async move |this, cx| {
            let (i2, want) = (i.clone(), ssid.clone());
            // en los canales altos de 5 GHz puede tardar: se espera hasta 30 s a que conecte
            let r = cx.background_executor().spawn(async move {
                drives::admin(&["wifi-connect", &i2, &hex], &pw)?;
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(30) { if current_ssid(&i2) == want { return Ok(true); } std::thread::sleep(Duration::from_secs(1)); }
                Ok::<bool, String>(false)
            }).await;
            let _ = this.update(cx, |s, cx| {
                s.wifi_now = current_ssid(&i); s.wifi_to = None;
                s.say(match r { Ok(true) => format!("Conectado a {ssid}"), Ok(false) => "No se pudo conectar. Revisa la contraseña o acerca el equipo al router".into(), Err(e) => e });
                cx.notify();
            });
        }).detach();
    }
    fn bt_open(&mut self, cx: &mut Context<Self>) {
        if self.bt.is_some() { self.bt_refresh(cx); return; }
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { bt::Bt::open() }).await;
            let _ = this.update(cx, |s, cx| { match r { Ok(b) => { s.bt = Some(b); s.bt_refresh(cx); } Err(e) => s.say(e) } cx.notify(); });
        }).detach();
    }
    fn bt_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(b) = self.bt.clone() else { return };
        self.bt_poll = Instant::now();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { b.state() }).await;
            let _ = this.update(cx, |s, cx| { if let Ok(st) = r { s.bt_state = st; } cx.notify(); });
        }).detach();
    }
    fn bt_do(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(b) = self.bt.clone() else { return };
        let Some(a) = self.bt_state.adapter.clone() else { self.say("No hay Bluetooth en este equipo"); return };
        if self.bt_busy { return; }
        let (on, scanning) = (self.bt_state.on, self.bt_state.scanning);
        let dev = if i == 0 { None } else { self.bt_state.devs.get(i - 1).cloned() };
        if i > 0 && dev.is_none() { return; }
        self.bt_busy = true;
        if let Some(d) = &dev { self.say(if d.connected { format!("Desconectando {}…", d.name) } else if d.paired { format!("Conectando {}…", d.name) } else { format!("Emparejando {}… (ponlo en modo emparejamiento)", d.name) }); }
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move {
                match dev {
                    None if !on => b.power(&a, true),
                    None => b.scan(&a, !scanning),
                    Some(d) if d.connected => b.connect(&d.path, false),
                    Some(d) if d.paired => b.connect(&d.path, true),
                    Some(d) => b.pair(&d.path),
                }
            }).await;
            let _ = this.update(cx, |s, cx| { s.bt_busy = false; match r { Ok(_) => {} Err(e) => s.say(e) } s.bt_refresh(cx); cx.notify(); });
        }).detach();
    }

    // ------------------------------------------------------------ reloj y estado

    fn tick(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        let mut ch = false;
        let c = tv::now().0; if c != self.clock { self.clock = c; ch = true; }
        if self.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { self.msg = None; ch = true; }
        // buscando canales: el reloj avanza y la pantalla no se apaga
        if self.scan_busy() { if self.scr == Scr::Scan { ch = true; } if self.awake.elapsed().as_secs() >= 20 { self.awake = Instant::now(); buzz_apps::tell_shell("awake"); } }
        if let View::Photo { list, i, slide: Some(t) } = &mut self.view { if t.elapsed().as_secs() >= 6 { *i = (*i + 1) % list.len().max(1); *t = Instant::now(); self.load_full(cx); ch = true; } }
        // la portada enseña lo que sigue en marcha en otras apps
        if self.scr == Scr::Home { let n: Vec<tv::Now> = ["buzz-tv-player", "buzz-tv-radio"].iter().filter_map(|a| tv::now_get(a)).collect(); if n != self.now { self.build_home(); ch = true; } }
        if let (Some(p), true) = (&self.player, self.music_on) {
            let st = p.status();
            // otra app ha empezado a sonar; y mientras suena la música en segundo plano, la tele no se suspende
            if st.playing { if !tv::audio_mine("buzz-tv") { p.pause(true); } else if self.awake.elapsed().as_secs() >= 20 { self.awake = Instant::now(); buzz_apps::tell_shell("awake audio"); } }
            if st.advanced != self.adv { self.adv = st.advanced; self.qi += 1; p.set_next(self.queue.get(self.qi + 1).cloned()); ch = true; }
            if st.ended && !st.playing { self.music_on = false; ch = true; }
            if matches!(self.scr, Scr::Album | Scr::Music | Scr::Home) { ch = true; }
        }
        if self.scr == Scr::Bluetooth && self.bt_poll.elapsed().as_secs() >= 2 { self.bt_refresh(cx); }
        if let Some(b) = &self.bt { if b.ask.lock().unwrap().is_some() { ch = true; } }
        // busca actualizaciones por su cuenta al poco de encender y cada 12 horas; nunca instala nada sin preguntar
        if Instant::now() >= self.upd_next && !matches!(self.upd, Upd::Checking | Upd::Working(_) | Upd::Reboot) { self.upd_check(false, cx); }
        if let Upd::Working(_) = self.upd { ch = true; if self.awake.elapsed().as_secs() >= 20 { self.awake = Instant::now(); buzz_apps::tell_shell("awake"); } }
        if ch { cx.notify(); }
    }

    // ------------------------------------------------------------ teclas

    fn key(&mut self, k: &str, ch: Option<&str>, w: &mut Window, cx: &mut Context<Self>) {
        // OK mantenido: cerrar lo que está en marcha en la portada, o pausar la música; donde no significa nada vale como un OK normal
        let mut k = k;
        if k == "hold" {
            let busy = self.power || !matches!(self.ask, Ask::None) || self.bt.as_ref().is_some_and(|b| b.ask.lock().unwrap().is_some());
            // en la fila «Ahora», mantener OK cierra lo que está en marcha
            let now = if self.scr == Scr::Home && matches!(self.view, View::None) { match self.rows.get(self.hrow).and_then(|r| r.2.get(self.hcol[self.hrow])) { Some(Act::Back(a)) => Some(a.clone()), _ => None } } else { None };
            if let (false, Some(a)) = (busy, now) { if a == "buzz-tv-player" { buzz_apps::tell_shell("tv-pip close"); } else { tv::audio_take("nadie"); } return; }
            k = match self.view { _ if busy => "enter", View::None if self.music_on => "space", _ => "enter" };
        }
        if self.power {
            match k { "home" => self.power = false, "left" => self.pcol = self.pcol.saturating_sub(1), "right" => self.pcol = (self.pcol + 1).min(2),
                "enter" | "space" => self.power_do(self.pcol),
                "escape" | "backspace" | "p" | "f4" => self.power = false, _ => {} }
            return;
        }
        // preguntas del Bluetooth al emparejar
        if let Some(b) = &self.bt { let mut a = b.ask.lock().unwrap(); if let Some(q) = a.as_mut() {
            match k { "enter" => { if let Some(r) = q.reply.take() { let _ = r.send(true); } *a = None; } "escape" | "backspace" => { if let Some(r) = q.reply.take() { let _ = r.send(false); } *a = None; } _ => {} }
            return;
        } }
        // botón Inicio del mando: a la portada desde cualquier sitio. F5-F10 son los botones de apps del mando
        // (buzz-shell los traduce, ver tv_remote): van directos a su pantalla
        let direct = match k { "f5" => Some(Scr::Music), "f6" => None, "f7" => Some(Scr::Videos), "f8" => Some(Scr::Store), "f9" => Some(Scr::Settings), "f10" => Some(Scr::Tdt), _ => None };
        if k == "home" || k == "f6" || direct.is_some() {
            self.ask = Ask::None;
            if !matches!(self.view, View::None) { self.close_view(cx); }
            self.dirs.clear();
            while self.scr != Scr::Home { self.go_back(w, cx); }
            if k == "f6" { if has("buzz-tv-radio") { buzz_apps::tell_shell("tv-app buzz-tv-radio"); } else { self.say("Instala Radio desde la Tienda TV"); self.open(Scr::Store, w, cx); } }
            if let Some(s) = direct { self.open(s, w, cx); }
            cx.notify();
            return;
        }
        match std::mem::replace(&mut self.ask, Ask::None) {
            Ask::Install(n, inst) => { match k { "enter" => self.store_do(n, !inst, cx), "escape" | "backspace" => {}, _ => self.ask = Ask::Install(n, inst) } return; }
            Ask::Wifi(hex, ssid, mut osk) => { match osk.key(k, ch) { OskEv::Done => { if osk.text.chars().count() < 8 { self.say("La contraseña tiene al menos 8 caracteres"); self.ask = Ask::Wifi(hex, ssid, osk); } else { self.wifi_connect(hex, ssid, osk.text, cx); } } OskEv::Cancel => {}, OskEv::None => self.ask = Ask::Wifi(hex, ssid, osk) } return; }
            Ask::Update => { match k { "enter" => self.upd_install(cx), "escape" | "backspace" => {}, _ => self.ask = Ask::Update } return; }
            Ask::Reboot => { match k { "enter" => tv::spawn("bpower reboot"), "escape" | "backspace" => {}, _ => self.ask = Ask::Reboot } return; }
            Ask::None => {}
        }
        if k == "p" && !matches!(self.view, View::None) { } else if k == "f4" || (k == "p" && self.scr == Scr::Home) { self.power = true; self.pcol = 0; return; }
        // pantalla completa
        match &mut self.view {
            View::Photo { list, i, slide } => {
                let n = list.len().max(1);
                match k { "right" => { *i = (*i + 1) % n; *slide = slide.map(|_| Instant::now()); }, "left" => { *i = (*i + n - 1) % n; *slide = slide.map(|_| Instant::now()); },
                    "enter" | "space" => { *slide = if slide.is_some() { None } else { Some(Instant::now()) }; let on = slide.is_some(); self.say(if on { "Pase de diapositivas" } else { "Pase detenido" }); return; }
                    "escape" | "backspace" => { self.close_view(cx); return; } _ => return }
                self.load_full(cx); return; }
            View::None => {}
        }
        if k == "space" { if let Some(p) = &self.player { if self.music_on { let on = p.status().playing; if !on { tv::audio_take("buzz-tv"); } p.pause(on); return; } } }
        if matches!(k, "escape" | "backspace") { if self.scr != Scr::Home { self.go_back(w, cx); } return; }
        match self.scr {
            Scr::Home => {
                let n = self.rows.len();
                match k {
                    "up" => self.hrow = self.hrow.saturating_sub(1), "down" => if self.hrow + 1 < n { self.hrow += 1 },
                    "left" => self.hcol[self.hrow] = self.hcol[self.hrow].saturating_sub(1),
                    "right" => { let m = self.rows[self.hrow].1.len(); if self.hcol[self.hrow] + 1 < m { self.hcol[self.hrow] += 1; } }
                    "enter" => if let Some(a) = self.rows.get(self.hrow).and_then(|r| r.2.get(self.hcol[self.hrow])).cloned() { self.act(a, w, cx); },
                    _ => {}
                }
            }
            Scr::Videos | Scr::Photos => { if k == "enter" { self.enter_item(self.sel, cx); } else if let Some(s) = tv::grid_key(k, self.sel, self.items.len(), self.cols) { self.sel = s; } }
            Scr::Music => { if k == "enter" { if self.sel < self.albums.len() { self.album = self.sel; self.open(Scr::Album, w, cx); } } else if let Some(s) = tv::grid_key(k, self.sel, self.albums.len(), self.cols) { self.sel = s; } }
            Scr::Album => { let n = self.albums.get(self.album).map(|a| a.tracks.len()).unwrap_or(0);
                match k { "up" => self.sel = self.sel.saturating_sub(1), "down" => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
                    "enter" => { let cur = self.player.as_ref().and_then(|p| p.status().path); let this = self.albums.get(self.album).and_then(|a| a.tracks.get(self.sel)).map(|t| t.0.clone());
                        if cur.is_some() && cur == this && self.music_on { let p = self.player.as_ref().unwrap(); let on = p.status().playing; p.pause(on); } else { self.play_track(self.album, self.sel); } }
                    _ => {} } }
            Scr::Tdt => { let n = self.channels.len();
                match k { "up" => self.sel = self.sel.saturating_sub(1), "down" => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
                    // sin canales, Intro lleva al ajuste donde se buscan
                    "enter" => if self.scan_busy() { self.open(Scr::Scan, w, cx) } else if n > 0 { self.watch(self.sel, cx) } else { self.open(Scr::Settings, w, cx); self.sel = self.settings_rows().iter().position(|r| r.0 == "tdt").unwrap_or(0); }, _ => {} } }
            Scr::Store => { let n = self.store.len();
                match k { "enter" => if let Some((name, _, inst)) = self.store.get(self.sel).cloned() { self.ask = Ask::Install(name, inst); },
                    _ => if let Some(s) = tv::grid_key(k, self.sel, n, self.cols) { self.sel = s; } } }
            Scr::Settings => { let rows = self.settings_rows(); let n = rows.len();
                match k { "up" => self.sel = self.sel.saturating_sub(1), "down" => self.sel = (self.sel + 1).min(n - 1),
                    "left" if rows[self.sel].0 == "vol" => self.set_vol(self.vol - 0.05), "right" if rows[self.sel].0 == "vol" => self.set_vol(self.vol + 0.05),
                    "enter" => { let r = rows[self.sel].0; self.settings_enter(r, w, cx); } _ => {} } }
            Scr::Scan => if k == "enter" { self.scan_enter(w, cx) },
            Scr::Wifi => { let n = self.nets.len() + 1;
                match k { "up" => self.sel = self.sel.saturating_sub(1), "down" => self.sel = (self.sel + 1).min(n - 1),
                    "enter" => if self.sel == 0 { self.say("Buscando redes…"); self.wifi_scan(cx); } else if let Some(net) = self.nets.get(self.sel - 1).cloned() {
                        if net.secure { self.ask = Ask::Wifi(net.hex, net.ssid.clone(), Osk::new("", true)); } else { self.wifi_connect(net.hex, net.ssid, String::new(), cx); } }, _ => {} } }
            Scr::Bluetooth => { let n = self.bt_state.devs.len() + 1;
                match k { "up" => self.sel = self.sel.saturating_sub(1), "down" => self.sel = (self.sel + 1).min(n - 1), "enter" => self.bt_do(self.sel, cx), _ => {} } }
        }
    }

    // ------------------------------------------------------------ dibujo

    fn home_view(&mut self, vw: f32, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = self.rows.iter().enumerate().map(|(r, (title, cards, _, big))| {
            let small = self.view_h < 640.;
            let (w, h, gap) = match (*big, small) { (true, false) => (300., 190., 28.), (true, true) => (240., 140., 24.), (false, false) => (220., 140., 24.), (false, true) => (180., 100., 20.) };
            let col = self.hcol.get(r).copied().unwrap_or(0);
            let fit = ((vw - 2. * tv::PAD) / (w + gap)).floor().max(1.) as usize;
            let start = col.saturating_sub(fit.saturating_sub(2));
            let shift = start as f32 * (w + gap);
            let on_row = self.hrow == r;
            div().flex().flex_col().gap_4().px(px(tv::PAD))
                .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(if on_row { theme::text() } else { rgba(0xffffffaa) }).child(title.clone()))
                .child(div().overflow_hidden().child(div().flex().gap(px(gap)).ml(px(-shift)).py_1()
                    .children(cards.iter().enumerate().map(|(i, c)| tv::card(("h", r * 1000 + i), c, on_row && col == i, w, h)
                        .on_click(cx.listener(move |s, _, w, cx| { s.hrow = r; s.hcol[r] = i; if let Some(a) = s.rows.get(r).and_then(|x| x.2.get(i)).cloned() { s.act(a, w, cx); } cx.notify(); }))))))
                .into_any_element()
        }).collect();
        // la fila elegida, siempre a la vista
        let skip = self.hrow.saturating_sub(1);
        let user = std::env::var("USER").unwrap_or_default();
        let (clock, date) = tv::now();
        div().flex().flex_col().size_full()
            .child(div().flex().items_end().px(px(tv::PAD)).pt(px(if self.view_h < 640. { 32. } else { 52. })).pb(px(if self.view_h < 640. { 20. } else { 36. }))
                .child(div().flex().flex_col().gap_1().flex_1()
                    .child(div().flex().items_center().gap_3().child(gpui::img(PathBuf::from("/usr/share/pixmaps/buzzos.svg")).size(px(42.)))
                        .child(div().text_size(px(36.)).font_weight(FontWeight::SEMIBOLD).child(if user.is_empty() || user == "root" { "BuzzOS".to_string() } else { format!("Hola, {user}") })))
                    .child(div().text_size(px(19.)).text_color(rgba(0xffffffaa)).child(date)))
                .child(div().text_size(px(60.)).font_weight(FontWeight::LIGHT).child(clock)))
            .child(div().flex_1().min_h_0().overflow_hidden().flex().flex_col().gap(px(if self.view_h < 640. { 24. } else { 40. })).children(rows.into_iter().skip(skip)))
            .into_any_element()
    }

    fn photo_view(&self) -> AnyElement {
        let (cur, n, slide) = match &self.view { View::Photo { list, i, slide } => (list.get(*i).cloned(), list.len(), slide.is_some()), _ => (None, 0, false) };
        let img = self.pic_full.as_ref().filter(|(p, _)| Some(p) == cur.as_ref()).map(|x| x.1.clone());
        let i = match &self.view { View::Photo { i, .. } => *i, _ => 0 };
        div().size_full().relative().bg(rgb(0x000000)).flex().items_center().justify_center()
            .child(match img { Some(t) => gpui::img(t).size_full().object_fit(ObjectFit::Contain).into_any_element(), None => div().text_size(px(24.)).text_color(rgba(0xffffff99)).child("Abriendo…").into_any_element() })
            .child(div().absolute().left_0().right_0().bottom_0().px(px(tv::PAD)).pb(px(36.)).flex().gap_6().text_size(px(16.)).text_color(rgba(0xffffffaa))
                .child(format!("{} de {}", i + 1, n)).child(if slide { "OK  detener el pase" } else { "OK  pase de diapositivas" }).child("← →  anterior y siguiente").child("Atrás  salir"))
            .into_any_element()
    }

    fn body(&mut self, vw: f32, cx: &mut Context<Self>) -> (AnyElement, Vec<(&'static str, &'static str)>) {
        let nav = vec![("← → ↑ ↓", "moverse"), ("OK", "abrir"), ("Atrás", "volver")];
        let gridh = self.view_h;
        match self.scr {
            Scr::Home => (self.home_view(vw, cx), vec![("← → ↑ ↓", "moverse"), ("OK", "abrir"), ("Inicio", "volver aquí")]),
            Scr::Videos | Scr::Photos => {
                let photos = self.photos();
                let (w, h) = if photos { (300., 200.) } else { (300., 170.) };
                self.cols = tv::cols(vw, w, 28.);
                // miniaturas de lo que se ve
                if photos { let fit = (gridh / (h + 102.)).ceil() as usize + 1; let top = (self.sel / self.cols).saturating_sub(fit.saturating_sub(2)) * self.cols;
                    let want: Vec<PathBuf> = self.items.iter().skip(top).take(fit * self.cols + self.cols).filter_map(|i| if let Item::File(f) = i { Some(f.clone()) } else { None }).collect();
                    for p in want { self.thumb(&p, cx); } }
                let cards: Vec<Card> = self.items.iter().map(|i| self.item_card(i)).collect();
                let title = if photos { "Fotos" } else { "Vídeos" };
                let sub = self.dir.as_ref().map(|d| name(d)).unwrap_or_else(|| if photos { "Tu carpeta Imágenes y las memorias USB".into() } else { "Tu carpeta Vídeos y las memorias USB".into() });
                let body = if cards.is_empty() { empty(if photos { "picture" } else { "video" }, if photos { "No hay fotos aquí" } else { "No hay vídeos aquí" }, "Guárdalos en tu carpeta o conecta una memoria USB") }
                    else { let e = cx.entity(); tv::grid("g", &cards, self.sel, self.cols, w, h, gridh, move |i| { let e = e.clone(); Box::new(move |_, _, cx| e.update(cx, |s, cx| { s.sel = i; s.enter_item(i, cx); })) }).into_any_element() };
                (div().flex().flex_col().size_full().child(tv::header(if photos { "picture" } else { "video" }, title, sub)).child(body).into_any_element(), nav)
            }
            Scr::Music => {
                self.cols = tv::cols(vw, 240., 28.);
                let fit = (gridh / (240. + 102.)).ceil() as usize + 1; let top = (self.sel / self.cols).saturating_sub(fit.saturating_sub(2)) * self.cols;
                for a in top..(top + (fit + 1) * self.cols).min(self.albums.len()) { self.cover(a, cx); }
                let cards: Vec<Card> = (0..self.albums.len()).map(|i| { let a = &self.albums[i]; let p = a.tracks.first().map(|t| t.0.clone());
                    let art = p.and_then(|p| self.covers.get(&p).cloned().flatten()).map(Art::Pic).unwrap_or(Art::Glyph("music"));
                    Card::new(a.title.clone(), if a.artist.is_empty() { format!("{} canciones", a.tracks.len()) } else { a.artist.clone() }, art, 0x1e6f5c) }).collect();
                let body = if self.scanning { empty("music", "Buscando tu música…", "") } else if cards.is_empty() { empty("music", "No hay música", "Guárdala en tu carpeta Música") }
                    else { let e = cx.entity(); tv::grid("m", &cards, self.sel, self.cols, 240., 240., gridh, move |i| { let e = e.clone(); Box::new(move |_, w, cx| e.update(cx, |s, cx| { s.sel = i; s.album = i; s.open(Scr::Album, w, cx); })) }).into_any_element() };
                (div().flex().flex_col().size_full().child(tv::header("music", "Música", format!("{} álbumes", self.albums.len()))).child(body).into_any_element(), vec![("← → ↑ ↓", "moverse"), ("OK", "abrir"), ("Atrás", "volver")])
            }
            Scr::Album => {
                let Some(a) = self.albums.get(self.album).cloned() else { return (div().into_any_element(), nav) };
                let cover = self.cover(self.album, cx);
                let cur = self.player.as_ref().filter(|_| self.music_on).and_then(|p| p.status().path);
                let rows: Vec<AnyElement> = a.tracks.iter().enumerate().map(|(i, (p, t))| {
                    let now = cur.as_ref() == Some(p);
                    tv::row(("t", i), if now { "volume" } else { "music" }, if t.title.is_empty() { stem(p) } else { t.title.clone() }, if t.artist != a.artist { t.artist.clone() } else { String::new() }, if t.secs > 0.0 { mmss(t.secs) } else { String::new() }, self.sel == i)
                        .on_click(cx.listener(move |s, _, _, cx| { s.sel = i; s.play_track(s.album, i); cx.notify(); })).into_any_element()
                }).collect();
                let art = div().flex_none().size(px(380.)).rounded(px(16.)).overflow_hidden().bg(rgb(0x1e6f5c)).flex().items_center().justify_center()
                    .child(match cover { Some(c) => gpui::img(c).size_full().object_fit(ObjectFit::Cover).into_any_element(), None => buzz_apps::fluent::glyph("music", 120.).text_color(rgb(0xffffff)).into_any_element() });
                (div().flex().flex_col().size_full().child(tv::header("music", a.title.clone(), a.artist.clone()))
                    .child(div().flex_1().min_h_0().flex().gap_8().pl(px(tv::PAD)).child(art).child(div().flex_1().min_w_0().flex().flex_col().child(tv::list(rows, self.sel, gridh).pl_0()))).into_any_element(),
                    vec![("↑ ↓", "elegir"), ("OK", "reproducir o pausar"), ("Atrás", "volver")])
            }
            Scr::Tdt => {
                let sub = match (tuner(), self.channels.len()) { (false, 0) => "Conecta un sintonizador de TDT USB (por ejemplo, Astrometa DVB-T2)".to_string(), (_, 0) => "Todavía no hay canales".to_string(), (_, n) => format!("{n} canales") };
                let rows: Vec<AnyElement> = self.channels.iter().enumerate().map(|(i, c)| tv::row(("c", i), if c.radio { "music" } else { "video" }, format!("{}  {}", i + 1, c.name), if c.radio { "Radio" } else { "" }, "", self.sel == i)
                    .on_click(cx.listener(move |s, _, _, cx| { if !s.scan_busy() { s.watch(i, cx); } })).into_any_element()).collect();
                let body = if rows.is_empty() { empty("video", if tuner() { "Busca los canales en Ajustes" } else { "No hay ningún sintonizador conectado" }, if tuner() { "Ajustes › Buscar canales de TDT · OK para ir" } else { "Conecta un sintonizador de TDT USB y la antena" }) } else { tv::list(rows, self.sel, gridh).into_any_element() };
                (div().flex().flex_col().size_full().child(tv::header("video", "TDT", sub)).child(body).into_any_element(), vec![("↑ ↓", "elegir canal"), ("OK", "ver"), ("Atrás", "volver")])
            }
            Scr::Store => {
                self.cols = tv::cols(vw, 300., 28.);
                let cards: Vec<Card> = self.store.iter().map(|(n, d, inst)| Card::new(nice(n), if *inst { "✓ Instalada".to_string() } else { d.clone() }, app_art(n), app_color(n))).collect();
                let body = if let (true, Some(e)) = (cards.is_empty(), &self.store_err) { empty("package", "No se ha podido abrir la tienda", e) } else if cards.is_empty() { empty("package", "Buscando apps para TV…", "Hace falta conexión a internet") }
                    else { let e = cx.entity(); tv::grid("s", &cards, self.sel, self.cols, 300., 170., gridh, move |i| { let e = e.clone(); Box::new(move |_, _, cx| e.update(cx, |s, cx| { s.sel = i; if let Some((n, _, inst)) = s.store.get(i).cloned() { s.ask = Ask::Install(n, inst); } cx.notify(); })) }).into_any_element() };
                (div().flex().flex_col().size_full().child(tv::header("package", "Tienda TV", "Apps pensadas para la tele, del repositorio de BuzzOS")).child(body).into_any_element(), nav)
            }
            Scr::Settings => {
                let rows: Vec<AnyElement> = self.settings_rows().into_iter().enumerate().map(|(i, (k, t, sub, val))| {
                    let icon = match k { "vol" => "volume", "wifi" => "wifi-4", "bt" => "bluetooth", "net" => "network", "tdt" => "search", "upd" => "update", "about" => "info", "adv" => "settings", "cec" => "video", "ssh" => "terminal", _ => "power" };
                    tv::row(("s", i), icon, t, sub, val, self.sel == i).on_click(cx.listener(move |s, _, w, cx| { s.sel = i; s.settings_enter(k, w, cx); cx.notify(); })).into_any_element()
                }).collect();
                (div().flex().flex_col().size_full().child(tv::header("settings", "Ajustes", "Del modo TV")).child(tv::list(rows, self.sel, gridh)).into_any_element(), vec![("↑ ↓", "elegir"), ("← →", "cambiar el valor"), ("OK", "abrir"), ("Atrás", "volver")])
            }
            Scr::Scan => self.scan_view(),
            Scr::Wifi => {
                let mut rows = vec![tv::row("scan", "refresh", "Buscar redes", "", "", self.sel == 0).into_any_element()];
                rows.extend(self.nets.iter().enumerate().map(|(i, n)| { let g = if n.signal >= -55 { "wifi-4" } else if n.signal >= -67 { "wifi-3" } else if n.signal >= -78 { "wifi-2" } else { "wifi-1" };
                    tv::row(("w", i), g, n.ssid.clone(), if n.secure { "Protegida" } else { "Abierta" }, if self.wifi_to.as_ref() == Some(&n.ssid) { "Conectando…" } else if n.ssid == self.wifi_now { "Conectada" } else { "" }, self.sel == i + 1).into_any_element() }));
                (div().flex().flex_col().size_full().child(tv::header("wifi-4", "Wi-Fi", if let Some(n) = &self.wifi_to { format!("Conectando a {n}…") } else if self.wifi_now.is_empty() { "Sin conectar".to_string() } else { format!("Conectado a {}", self.wifi_now) })).child(tv::list(rows, self.sel, gridh)).into_any_element(), vec![("↑ ↓", "elegir"), ("OK", "conectar"), ("Atrás", "volver")])
            }
            Scr::Bluetooth => {
                let st = &self.bt_state;
                let first = if !st.on { ("Activar Bluetooth", "") } else if st.scanning { ("Buscando aparatos…", "OK para dejar de buscar") } else { ("Buscar aparatos", "Pon el mando o los auriculares en modo emparejamiento") };
                let mut rows = vec![tv::row("bt0", "search", first.0, first.1, "", self.sel == 0).into_any_element()];
                rows.extend(st.devs.iter().enumerate().map(|(i, d)| { let (g, kind) = bt::kind(&d.icon);
                    tv::row(("b", i), g, d.name.clone(), kind, if d.connected { "Conectado" } else if d.paired { "Emparejado" } else { "Nuevo" }, self.sel == i + 1).into_any_element() }));
                (div().flex().flex_col().size_full().child(tv::header("bluetooth", "Bluetooth", "Mandos, auriculares, altavoces y teclados")).child(tv::list(rows, self.sel, gridh)).into_any_element(), vec![("↑ ↓", "elegir"), ("OK", "emparejar, conectar o desconectar"), ("Atrás", "volver")])
            }
        }
    }
}

/// Icono de una app de la Tienda TV por el nombre de su paquete, esté instalada o no
fn app_art(n: &str) -> Art { match tv::icon(n, "apps") { Art::Glyph(_) => tv::icon("tv-app", "apps"), a => a } }
fn app_color(n: &str) -> u32 { match n { "tv-radio" => 0x7a3b8f, "tv-tiempo" => 0x2d6a9f, "tv-twitch" => 0x4a3a7a, _ => 0x2d3a55 } }
fn mb(b: u64) -> String { if b >= 1_000_000 { format!("{} MB", (b + 500_000) / 1_000_000) } else { "menos de 1 MB".into() } }
fn nice(n: &str) -> String { if n == "tv-tiempo" { return "El tiempo".into(); } let s = n.trim_start_matches("tv-").replace('-', " "); let mut c = s.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }

fn empty(g: &'static str, t: &str, s: &str) -> AnyElement {
    div().flex_1().flex().flex_col().items_center().justify_center().gap_3().text_color(rgba(0xffffffaa))
        .child(buzz_apps::fluent::glyph(g, 72.).text_color(theme::accent())).child(div().text_size(px(26.)).text_color(theme::text()).child(t.to_string())).child(div().text_size(px(18.)).child(s.to_string())).into_any_element()
}

impl Render for Tv {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        let vs = window.viewport_size();
        let (vw, vh) = (f32::from(vs.width), f32::from(vs.height));
        self.view_h = (vh - 260.).max(200.);
        let full: Option<AnyElement> = match self.view { View::None => None, View::Photo { .. } => Some(self.photo_view()) };
        let (body, keys) = if full.is_some() { (div().into_any_element(), vec![]) } else { self.body(vw, cx) };
        let np = if full.is_none() { self.now_playing() } else { None };
        let ask: Option<AnyElement> = match &self.ask {
            Ask::Install(n, inst) => Some(tv::dialog(div().flex().flex_col().gap_4().child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child(if *inst { format!("¿Quitar {}?", nice(n)) } else { format!("¿Instalar {}?", nice(n)) }))
                .child(div().text_size(px(18.)).text_color(rgba(0xffffffaa)).child("OK  sí      Atrás  no"))).into_any_element()),
            Ask::Wifi(_, ssid, osk) => Some(tv::dialog(osk.view(&format!("Contraseña de «{ssid}»"))).into_any_element()),
            Ask::Update => { let (n, b) = if let Upd::Ready(n, b) = self.upd { (n, b) } else { (0, 0) }; let q = |t: String| div().text_size(px(20.)).text_color(rgba(0xffffffcc)).child(t);
                Some(tv::dialog(div().flex().flex_col().gap_4().child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("¿Actualizar BuzzOS TV?"))
                    .child(q(format!("{} · {} de descarga", if n == 1 { "1 paquete".into() } else { format!("{n} paquetes") }, mb(b))))
                    .child(q("Puedes seguir viendo la tele. No la desenchufes hasta que termine; después habrá que reiniciar.".into()))
                    .child(div().text_size(px(18.)).text_color(rgba(0xffffffaa)).child("OK  actualizar      Atrás  ahora no"))).into_any_element()) }
            Ask::Reboot => Some(tv::dialog(div().flex().flex_col().gap_4().child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Actualización instalada"))
                .child(div().text_size(px(20.)).text_color(rgba(0xffffffcc)).child("Reinicia para empezar a usarla."))
                .child(div().text_size(px(18.)).text_color(rgba(0xffffffaa)).child("OK  reiniciar ahora      Atrás  más tarde"))).into_any_element()),
            Ask::None => None,
        };
        let bt_ask: Option<AnyElement> = self.bt.as_ref().and_then(|b| b.ask.lock().unwrap().as_ref().map(|q| tv::dialog(div().flex().flex_col().gap_4().child(div().text_size(px(24.)).child(q.text.clone()))
            .when(!q.code.is_empty(), |d| d.child(div().text_size(px(56.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::accent()).child(q.code.clone())))
            .child(div().text_size(px(18.)).text_color(rgba(0xffffffaa)).child(if q.confirm { "OK  sí      Atrás  no" } else { "Atrás  cerrar" }))).into_any_element()));
        let power = self.power.then(|| {
            let opts = [("power", "Apagar"), ("restart", "Reiniciar"), ("lock", "Bloquear")];
            tv::dialog(div().flex().flex_col().gap_5().child(div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child("¿Qué quieres hacer?"))
                .child(div().flex().gap_6().children(opts.iter().enumerate().map(|(i, (g, t))| tv::card(("p", i), &Card::new(*t, "", Art::Glyph(g), 0x2b2b33), self.pcol == i, 200., 140.)
                    .on_click(cx.listener(move |s, _, _, cx| { s.power_do(i); cx.notify(); })))))
                .child(div().text_size(px(16.)).text_color(rgba(0xffffff88)).child("← →  elegir    OK  aceptar    Atrás  volver"))).into_any_element()
        });
        tv::backdrop().track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| { if ev.keystroke.modifiers.control || ev.keystroke.modifiers.alt { return; } if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k, ev.keystroke.key_char.as_deref(), w, cx); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, w, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter", None, w, cx); cx.notify(); }))
            .when_some(full, |d, f| d.child(f))
            .when(self.view_is_none(), |d| d.child(div().flex().flex_col().size_full().child(div().flex_1().min_h_0().child(body))
                .when_some(np, |d, (t, a, on)| d.child(div().mx(px(tv::PAD)).mb_2().px_5().py_3().rounded(px(12.)).bg(rgba(0xffffff12)).flex().items_center().gap_4()
                    .child(buzz_apps::fluent::glyph(if on { "volume" } else { "pause" }, 24.).text_color(theme::accent()))
                    .child(div().flex_1().min_w_0().text_size(px(19.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(if a.is_empty() { t } else { format!("{t} · {a}") }))
                    .child(div().text_size(px(15.)).text_color(rgba(0xffffff99)).child(if on { "Mantén OK  pausa" } else { "Mantén OK  seguir" }))))
                .child(tv::hints(&keys))))
            .when_some(ask, |d, a| d.child(a))
            .when_some(bt_ask, |d, a| d.child(a))
            .when_some(power, |d, p| d.child(p))
            .when_some(self.msg.clone(), |d, (t, _)| d.child(tv::toast(t)))
    }
}
impl Tv { fn view_is_none(&self) -> bool { matches!(self.view, View::None) } }

fn main() {
    run_app_as("BuzzOS TV", 1920., 1080., Some("buzz-tv".into()), |w, cx| Tv::new(w, cx));
}

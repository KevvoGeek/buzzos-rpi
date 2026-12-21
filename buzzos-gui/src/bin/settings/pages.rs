//! Páginas de Configuración: Red e Internet, Pantalla, Sonido, Energía, Almacenamiento,
//! Aplicaciones y BuzzOS Update. Lo que necesita root pasa por `badmin` (solo administradores);
//! la resolución y la luz nocturna se piden a buzz-shell por su socket.
use super::{expander, kv_table, link, option, Sec, Settings};
use buzz_apps::{button, fluent::{self, glyph}, human, icons, sys, theme, Kind, SearchField};
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Window};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// ------------------------------------------------------------------ utilidades

fn read(p: impl AsRef<Path>) -> String { fs::read_to_string(p).unwrap_or_default().trim().to_string() }

/// Ejecuta badmin (ayudante setuid para administradores); `input` va por stdin (contraseñas)
pub fn badmin(args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut ch = Command::new("badmin").args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("no se pudo ejecutar badmin: {e}"))?;
    if let Some(i) = input { let _ = ch.stdin.take().unwrap().write_all(i.as_bytes()); }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    if o.status.success() { Ok(out) } else {
        let err = sys::strip_ansi(&String::from_utf8_lossy(&o.stderr));
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("error").trim().trim_start_matches("badmin: ").to_string();
        Err(if last.contains("solo los administradores") || last.contains("Permission denied") || last.contains("Permiso denegado") {
            "Esto necesita una cuenta de administrador (grupo wheel)".into() } else { last })
    }
}

/// Estado del servidor de escritorio remoto (buzz-rdpd)
#[derive(Clone)]
pub struct RemoteInfo { pub on: bool, pub running: bool, pub has_pw: bool, pub port: String, pub user: String, pub fp: String }

fn remote_status() -> Option<RemoteInfo> {
    if !Path::new("/usr/bin/buzz-rdpd").exists() { return None; }
    let o = run("buzz-rdpd", &["--status"]);
    let f: Vec<&str> = o.split_whitespace().collect();
    let conf = fs::read_to_string(super::home().join(".config/buzzos/remote/server.json")).unwrap_or_default();
    Some(RemoteInfo { on: f.first() == Some(&"on"), port: f.get(1)?.to_string(), user: f.get(2)?.to_string(), fp: f.get(3)?.to_string(),
        running: !run("pgrep", &["-x", "buzz-rdpd"]).trim().is_empty(), has_pw: conf.contains("\"password\": \"") && !conf.contains("\"password\": \"\"") })
}

/// Guarda el cambio y reinicia el servidor. La contraseña va por la entrada estándar, no en los argumentos
fn remote_apply(on: bool, pw: &str) -> Result<String, String> {
    let mut ch = Command::new("buzz-rdpd").arg(if on { "--enable" } else { "--disable" }).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = ch.stdin.take() { let _ = writeln!(i, "{pw}"); }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("buzz-rdpd: ").to_string()); }
    let uid = run("id", &["-u"]);
    run("pkill", &["-u", uid.trim(), "-x", "buzz-rdpd"]);
    if on {
        std::thread::sleep(Duration::from_millis(400));
        run("sh", &["-c", "mkdir -p ~/.cache; setsid buzz-rdpd >~/.cache/buzz-rdpd.log 2>&1 </dev/null &"]);
        std::thread::sleep(Duration::from_millis(900));
    }
    Ok(String::new())
}

/// Orden al shell (resolución, luz nocturna)
pub fn shell_cmd(cmd: &str) -> Result<String, String> {
    let dir = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "sin XDG_RUNTIME_DIR".to_string())?;
    let mut s = UnixStream::connect(Path::new(&dir).join("buzz-shell.sock")).map_err(|_| "el escritorio de BuzzOS no responde".to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    writeln!(s, "{cmd}").map_err(|e| e.to_string())?;
    let mut l = String::new();
    BufReader::new(s).read_line(&mut l).map_err(|e| e.to_string())?;
    let l = l.trim().to_string();
    match l.strip_prefix("error") { Some(e) => Err(e.trim().to_string()), None => Ok(l) }
}

fn run(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Trabajo en segundo plano y luego `done` en el hilo de la interfaz
fn bg<T: Send + 'static>(cx: &mut Context<Settings>, work: impl FnOnce() -> T + Send + 'static,
                         done: impl FnOnce(&mut Settings, T, &mut Context<Settings>) + 'static) {
    cx.spawn(async move |this, cx| {
        let r = cx.background_executor().spawn(async move { work() }).await;
        let _ = this.update(cx, |s, cx| { done(s, r, cx); cx.notify(); });
    }).detach();
}

fn ok_msg(s: &mut Settings, r: Result<String, String>, ok: &str) {
    s.msg = Some(match r { Ok(_) => (true, ok.to_string().into()), Err(e) => (false, e.into()) });
}

fn row(icon: &str, title: impl Into<String>, desc: Option<String>, control: impl IntoElement) -> gpui::Div {
    fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(68.))
        .child(glyph(icon, 20.))
        .child(div().flex().flex_col().flex_1().gap(px(2.)).child(div().text_sm().child(title.into()))
            .when_some(desc, |d, t| d.child(div().text_xs().text_color(fluent::text2()).child(t))))
        .child(control)
}

fn mins_label(m: u64) -> String {
    match m { 0 => "Nunca".into(), 1 => "1 minuto".into(), m if m < 60 => format!("{m} minutos"), 60 => "1 hora".into(), m => format!("{} horas", m / 60) }
}
const MINUTES: [u64; 13] = [0, 1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 120, 180];

// ------------------------------------------------------------------ red

#[derive(Clone, Default)]
pub struct Iface {
    pub name: String, pub wireless: bool, pub up: bool, pub carrier: bool, pub mac: String,
    pub ipv4: Vec<String>, pub ipv6: Vec<String>, pub speed: Option<i64>, pub rx: u64, pub tx: u64,
    pub ssid: Option<String>, pub signal: Option<i32>, pub saved_wifi: bool,
}

#[derive(Clone)]
pub struct WifiNet { pub hex: String, pub ssid: String, pub signal: i32, pub secure: bool }

/// Configuración de IP de una interfaz según /etc/dhcpcd.conf (bloque «# buzzos:IF»)
#[derive(Clone, Default)]
pub struct IpCfg { pub manual: bool, pub ip: String, pub gw: String, pub dns: Vec<String>, pub ip6: String }

fn ifaces() -> Vec<Iface> {
    let mut v = vec![];
    for e in fs::read_dir("/sys/class/net").into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if name == "lo" || !p.join("device").exists() { continue; }
        let wireless = p.join("wireless").exists() || p.join("phy80211").exists();
        let addr = run("ip", &["-o", "addr", "show", "dev", &name]);
        let mut ipv4 = vec![]; let mut ipv6 = vec![];
        for l in addr.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if let Some(i) = f.iter().position(|x| *x == "inet") { if let Some(a) = f.get(i + 1) { ipv4.push(a.to_string()); } }
            if let Some(i) = f.iter().position(|x| *x == "inet6") { if let Some(a) = f.get(i + 1) { if !a.starts_with("fe80") { ipv6.push(a.to_string()); } } }
        }
        let (mut ssid, mut signal) = (None, None);
        if wireless {
            for l in run("iw", &["dev", &name, "link"]).lines() {
                let t = l.trim();
                if let Some(s) = t.strip_prefix("SSID: ") { ssid = Some(s.to_string()); }
                if let Some(s) = t.strip_prefix("signal: ") { signal = s.trim_end_matches("dBm").trim().parse().ok(); }
            }
        }
        v.push(Iface {
            wireless, up: read(p.join("operstate")) == "up", carrier: read(p.join("carrier")) == "1", mac: read(p.join("address")),
            ipv4, ipv6, speed: read(p.join("speed")).parse().ok().filter(|s: &i64| *s > 0),
            rx: read(p.join("statistics/rx_bytes")).parse().unwrap_or(0), tx: read(p.join("statistics/tx_bytes")).parse().unwrap_or(0),
            ssid, signal, saved_wifi: Path::new(&format!("/etc/wpa_supplicant/wpa_supplicant-{name}.conf")).exists(), name,
        });
    }
    v.sort_by_key(|i| (i.wireless, i.name.clone()));
    v
}

fn gateway() -> Option<(String, String)> {
    let r = run("ip", &["-4", "route", "show", "default"]);
    let f: Vec<&str> = r.lines().next()?.split_whitespace().collect();
    let gw = f.iter().position(|x| *x == "via").and_then(|i| f.get(i + 1))?;
    let dev = f.iter().position(|x| *x == "dev").and_then(|i| f.get(i + 1))?;
    Some((gw.to_string(), dev.to_string()))
}

fn dns_servers() -> Vec<String> {
    read("/etc/resolv.conf").lines().filter_map(|l| l.strip_prefix("nameserver").map(|s| match s.trim() { "127.0.0.1" => "este equipo (unbound)".into(), x => x.to_string() })).collect()
}

fn ip_cfg(iface: &str) -> IpCfg {
    let conf = read("/etc/dhcpcd.conf");
    let (b, e) = (format!("# buzzos:{iface} begin"), format!("# buzzos:{iface} end"));
    let mut c = IpCfg::default();
    let mut inside = false;
    for l in conf.lines() {
        if l == b { inside = true; continue; }
        if l == e { break; }
        if !inside { continue; }
        if let Some(v) = l.strip_prefix("static ip_address=") { c.manual = true; c.ip = v.trim().into(); }
        if let Some(v) = l.strip_prefix("static ip6_address=") { c.ip6 = v.trim().into(); }
        if let Some(v) = l.strip_prefix("static routers=") { c.gw = v.trim().into(); }
        if let Some(v) = l.strip_prefix("static domain_name_servers=") { c.dns = v.split_whitespace().map(String::from).collect(); }
    }
    c
}

fn wifi_icon(dbm: i32) -> &'static str {
    if dbm >= -55 { "wifi-4" } else if dbm >= -67 { "wifi-3" } else if dbm >= -78 { "wifi-2" } else { "wifi-1" }
}

fn unhex(h: &str) -> String {
    let b: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect();
    String::from_utf8_lossy(&b).into_owned()
}

// ------------------------------------------------------------------ sonido

#[derive(Clone)]
pub struct Card { pub index: u32, pub id: String, pub name: String, pub out: Option<u32> }

fn cards() -> Vec<Card> {
    // /proc/asound/cards: « 0 [Intel          ]: HDA-Intel - HDA Intel PCH»
    read("/proc/asound/cards").lines().filter_map(|l| {
        let (i, rest) = l.trim_start().split_once(' ')?;
        let index = i.parse().ok()?;
        let name = rest.split_once(" - ").map(|x| x.1.trim().to_string()).unwrap_or_else(|| rest.trim().to_string());
        let dir = Path::new("/proc/asound").join(format!("card{index}"));
        // primer dispositivo con salida; una cámara o un micrófono no tienen ninguno
        let out = fs::read_dir(&dir).into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("pcm")?.strip_suffix('p')?.parse().ok()).min();
        Some(Card { index, id: read(dir.join("id")), name, out })
    }).collect()
}

/// Tarjeta predeterminada de ~/.asoundrc (por identificador, o por número en el formato antiguo)
fn default_card(cards: &[Card]) -> Option<u32> {
    let cur = read(super::home().join(".asoundrc"));
    let v = cur.lines().find_map(|l| l.strip_prefix("defaults.pcm.!card").or_else(|| l.strip_prefix("defaults.pcm.card"))).map(|v| v.trim().trim_matches('"').to_string())?;
    cards.iter().find(|c| c.id == v || v.parse() == Ok(c.index)).map(|c| c.index)
}

/// Control de volumen principal de la tarjeta (Master, PCM…) y su nivel/silencio
fn mixer(card: u32, capture: bool) -> Option<(String, f32, bool)> {
    let c = card.to_string();
    let list = run("amixer", &["-c", &c, "scontrols"]);
    let names: Vec<String> = list.lines().filter_map(|l| l.split('\'').nth(1).map(String::from)).collect();
    let prefs: &[&str] = if capture { &["Capture", "Mic", "Internal Mic"] } else { &["Master", "PCM", "Speaker", "Headphone", "Front"] };
    let name = prefs.iter().find(|p| names.iter().any(|n| n == *p))?.to_string();
    let out = run("amixer", &["-c", &c, "-M", "sget", &name]);
    let l = out.lines().find(|l| l.contains('%'))?;
    let pct: f32 = l.split('[').find_map(|s| s.strip_suffix("%] ").or_else(|| s.strip_suffix("%]")).and_then(|v| v.parse().ok()))?;
    let on = !l.contains("[off]");
    Some((name, pct / 100.0, on))
}

// ------------------------------------------------------------------ pantalla y energía

#[derive(Clone, Default)]
pub struct OutInfo { pub name: String, pub current: String, pub modes: Vec<String>, pub fixed: bool, pub side: String, pub layout: String }
impl OutInfo {
    /// «HDMI-A-1» → «HDMI 1»
    pub fn label(&self) -> String { let n = self.name.trim_start_matches("Virtual-"); if n != self.name { return format!("Pantalla virtual {n}"); } self.name.replace("eDP", "Pantalla integrada").replace("HDMI-A-", "HDMI ").replace("DP-", "DisplayPort ").replace('-', " ") }
}

/// Las conectadas; la principal, primero
fn outputs() -> Vec<OutInfo> { shell_cmd("outputs").map(|l| l.split('|').filter_map(output).collect()).unwrap_or_default() }
fn output(l: &str) -> Option<OutInfo> {
    let mut o = OutInfo::default();
    for kv in l.split_whitespace() {
        match kv.split_once('=') {
            Some(("name", v)) => o.name = v.into(),
            Some(("current", v)) => o.current = v.into(),
            Some(("modes", v)) => o.modes = v.split(',').filter(|m| !m.is_empty()).map(String::from).collect(),
            Some(("fixed", _)) => o.fixed = true,
            Some(("side", v)) => o.side = v.into(),
            Some(("layout", v)) => o.layout = v.into(),
            _ => {}
        }
    }
    Some(o)
}

fn backlight() -> Option<f32> {
    let d = fs::read_dir("/sys/class/backlight").ok()?.next()?.ok()?.path();
    let (c, m): (f32, f32) = (read(d.join("brightness")).parse().ok()?, read(d.join("max_brightness")).parse().ok()?);
    (m > 0.0).then(|| c / m)
}

#[derive(Clone)]
pub struct Battery { pub pct: u32, pub status: String }

fn battery() -> Option<Battery> {
    let d = fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).find(|p| read(p.join("type")) == "Battery")?;
    Some(Battery { pct: read(d.join("capacity")).parse().ok()?, status: read(d.join("status")) })
}

const LAYOUTS: [(&str, &str); 4] = [("extend", "Ampliar estas pantallas"), ("mirror", "Duplicar estas pantallas"), ("first", "Solo la principal"), ("second", "Solo la segunda")];
const SIDES: [(&str, &str); 4] = [("right", "A la derecha"), ("left", "A la izquierda"), ("above", "Encima"), ("below", "Debajo")];
fn mode_label(m: &str) -> String {
    let (wh, hz) = m.split_once('@').unwrap_or((m, ""));
    format!("{} × {}{}", wh.split('x').next().unwrap_or(""), wh.split('x').nth(1).unwrap_or(""), if hz.is_empty() { String::new() } else { format!("  ·  {hz} Hz") })
}

// ------------------------------------------------------------------ almacenamiento

#[derive(Clone)]
pub struct Disk { pub dev: String, pub mount: String, pub size: u64, pub used: u64 }

fn disks() -> Vec<Disk> {
    let o = run("df", &["-B1", "-x", "tmpfs", "-x", "devtmpfs", "-x", "squashfs", "-x", "overlay", "-x", "efivarfs", "--output=source,target,size,used"]);
    o.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() == 4 && f[0].starts_with("/dev/")).then(|| Disk { dev: f[0].into(), mount: f[1].into(), size: f[2].parse().unwrap_or(0), used: f[3].parse().unwrap_or(0) })
    }).collect()
}

fn du(p: &Path) -> u64 {
    let (mut total, mut stack) = (0u64, vec![p.to_path_buf()]);
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.path().symlink_metadata() else { continue };
            if m.is_dir() { stack.push(e.path()); } else { total += m.len(); }
        }
    }
    total
}

/// Reparto del espacio (lo que ocupa cada categoría)
fn usage() -> Vec<(&'static str, &'static str, u64)> {
    let h = super::home();
    let apps: u64 = sys::installed().iter().filter_map(|p| p.installed_size).sum();
    let named = [("Documentos", "document", "DOCUMENTS"), ("Descargas", "download", "DOWNLOAD"), ("Escritorio", "desktop", "DESKTOP"),
                 ("Imágenes", "picture", "PICTURES"), ("Música", "music", "MUSIC"), ("Vídeos", "video", "VIDEOS")];
    let mut v: Vec<(&'static str, &'static str, u64)> = vec![("Aplicaciones instaladas", "apps", apps)];
    let mut in_named = 0;
    for (n, ic, k) in named {
        let d = buzz_apps::user_dir(k);
        let s = if d == h { 0 } else { du(&d) };
        in_named += s; v.push((n, ic, s));
    }
    let temp = du(&h.join(".cache")) + du(Path::new("/var/cache/bpm"));
    v.push(("Archivos temporales", "broom", temp));
    let bin = du(&buzz_apps::trash::home());
    v.push(("Papelera de reciclaje", "delete", bin));
    let rest = du(&h).saturating_sub(in_named + bin + du(&h.join(".cache")));
    v.push(("Otros archivos personales", "folder", rest));
    v
}

// ------------------------------------------------------------------ estado

pub struct Extra {
    // red
    pub ifaces: Vec<Iface>, pub gw: Option<(String, String)>, pub dns: Vec<String>,
    pub wifi: Vec<WifiNet>, pub scanning: bool,
    pub remote: Option<RemoteInfo>, pub remote_pw: SearchField, pub fw_port: SearchField,
    pub wifi_sel: Option<String>, pub wifi_pw: SearchField, pub connecting: Option<(String, String, Instant)>,
    pub ip_edit: Option<String>, pub ip_manual: bool, pub ip_addr: SearchField, pub ip_gw: SearchField, pub ip_dns: SearchField, pub ip_six: SearchField,
    // sonido
    pub cards: Vec<Card>, pub card: u32, pub vol: Option<(String, f32, bool)>, pub mic: Option<(String, f32, bool)>,
    // pantalla
    pub outs: Vec<OutInfo>, pub sel: String, pub bright: Option<f32>, pub revert: Option<Instant>, pub night: bool, pub looked: Option<Instant>,
    // energía
    pub screen_off: u64, pub sleep: u64, pub profile: String, pub battery: Option<Battery>,
    // almacenamiento
    pub disks: Vec<Disk>, pub usage: Option<Vec<(&'static str, &'static str, u64)>>, pub usage_busy: bool,
    // aplicaciones y actualizaciones
    pub app_q: SearchField, pub pkgs: Vec<sys::PkgInfo>, pub confirm_rm: Option<String>, pub busy: Option<String>,
    pub upgrades: Vec<(String, String, String)>, pub checked: Option<std::time::SystemTime>, pub repos: Vec<(String, String)>,
    /// menú desplegable abierto: (posición, cuál)
    pub menu: Option<(gpui::Point<gpui::Pixels>, &'static str)>,
    pub last_refresh: Instant,
}

fn power_cfg() -> (u64, u64) {
    let c = read(super::user_cfg("power"));
    let get = |k: &str, d: u64| c.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
    (get("screen_off=", 10), get("sleep=", 0))
}

fn repos() -> Vec<(String, String)> {
    let c = read("/etc/bpm.conf");
    let mut v = vec![]; let mut name = String::new();
    for l in c.lines().map(str::trim) {
        if l.starts_with('#') { continue; }
        if let Some(n) = l.strip_prefix("name") { name = n.trim_start_matches([' ', '=']).trim_matches('"').to_string(); }
        if let Some(u) = l.strip_prefix("url") { v.push((name.clone(), u.trim_start_matches([' ', '=']).trim_matches('"').to_string())); }
    }
    v
}

fn last_check() -> Option<std::time::SystemTime> {
    let db = format!("{}/var/lib/bpm/sync", std::env::var("BPM_ROOT").unwrap_or_default().trim_end_matches('/'));
    fs::read_dir(db).ok()?.flatten().filter_map(|e| e.metadata().ok()?.modified().ok()).max()
}

/// (paquete, versión instalada, versión nueva)
fn upgrades() -> Vec<(String, String, String)> {
    let inst = sys::installed();
    let mut v: Vec<(String, String, String)> = vec![];
    for (_repo, e) in sys::available() {
        if let Some(i) = inst.iter().find(|i| i.name == e.info.name) {
            if sys::version::cmp(&e.info.version, &i.version).is_gt() && !v.iter().any(|x| x.0 == i.name) { v.push((i.name.clone(), i.version.clone(), e.info.version.clone())); }
        }
    }
    v
}

impl Extra {
    pub fn new(cx: &mut Context<Settings>) -> Self {
        let f = |ph: &'static str, w: f32, cx: &mut Context<Settings>| { let mut f = SearchField::new(ph, cx); f.width = w; f };
        let (screen_off, sleep) = power_cfg();
        let mut wifi_pw = f("Escribe la clave de seguridad de red", 300., cx); wifi_pw.secret = true;
        let mut remote_pw = f("contraseña de acceso remoto", 300., cx); remote_pw.secret = true;
        let fw_port = f("puerto: 8080, 8080/tcp o 5000-5010/udp", 320., cx);
        Extra {
            ifaces: vec![], gw: None, dns: vec![], wifi: vec![], scanning: false, remote: None, remote_pw, fw_port, wifi_sel: None, wifi_pw, connecting: None,
            ip_edit: None, ip_manual: false, ip_addr: f("192.168.1.20/24", 220., cx), ip_gw: f("192.168.1.1", 220., cx), ip_dns: f("1.1.1.1, 9.9.9.9", 220., cx), ip_six: f("2001:db8::20/64", 300., cx),
            cards: vec![], card: 0, vol: None, mic: None,
            outs: vec![], sel: String::new(), bright: None, revert: None, night: false, looked: None,
            screen_off, sleep, profile: { let p = read("/etc/sysconfig/power-profile"); if p.is_empty() { "balanced".into() } else { p } }, battery: None,
            disks: vec![], usage: None, usage_busy: false,
            app_q: f("Buscar aplicaciones", 300., cx), pkgs: vec![], confirm_rm: None, busy: None,
            upgrades: vec![], checked: None, repos: vec![], menu: None, last_refresh: Instant::now() - Duration::from_secs(60),
        }
    }

    /// Campos de texto de la página visible (para Tab y el teclado)
    pub fn fields(&mut self, sec: Sec) -> Vec<&mut SearchField> {
        match sec {
            Sec::Remote => vec![&mut self.remote_pw],
            Sec::Network => {
                let mut v = vec![&mut self.fw_port];
                if self.wifi_sel.is_some() { v.push(&mut self.wifi_pw); }
                if self.ip_edit.is_some() && self.ip_manual { v.push(&mut self.ip_addr); v.push(&mut self.ip_gw); }
                if self.ip_edit.is_some() { v.push(&mut self.ip_dns); v.push(&mut self.ip_six); }
                v
            }
            Sec::Apps => vec![&mut self.app_q],
            _ => vec![],
        }
    }
}

// ------------------------------------------------------------------ páginas

impl Settings {
    /// Datos de la página visible (se llama al entrar y cada 2 s)
    pub fn refresh(&mut self, force: bool) {
        if !force && self.x.last_refresh.elapsed() < Duration::from_millis(1800) { return; }
        self.x.last_refresh = Instant::now();
        match self.sec {
            Sec::Network => {
                self.x.ifaces = ifaces(); self.x.gw = gateway(); self.x.dns = dns_servers();
                // ¿terminó de conectarse a la WiFi?
                if let Some((iface, ssid, t0)) = self.x.connecting.clone() {
                    let i = self.x.ifaces.iter().find(|i| i.name == iface);
                    if i.is_some_and(|i| i.ssid.as_deref() == Some(ssid.as_str()) && !i.ipv4.is_empty()) {
                        self.msg = Some((true, format!("Conectado a «{ssid}»").into())); self.x.connecting = None;
                    } else if t0.elapsed() > Duration::from_secs(30) {
                        self.msg = Some((false, format!("No se pudo conectar a «{ssid}». Comprueba la contraseña y que la red esté al alcance.").into()));
                        self.x.connecting = None;
                    }
                }
            }
            Sec::Sound => {
                self.x.cards = cards(); self.x.card = default_card(&self.x.cards)
                    .or_else(|| self.x.cards.iter().find(|c| c.out.is_some()).or(self.x.cards.first()).map(|c| c.index)).unwrap_or(0);
                self.x.vol = mixer(self.x.card, false); self.x.mic = mixer(self.x.card, true);
            }
            Sec::Display => {
                if force || self.x.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) { self.x.looked = Some(Instant::now()); self.x.outs = outputs(); self.x.night = shell_cmd("night get").is_ok_and(|r| r == "on"); }
                self.x.bright = backlight();
                if let Some(t) = self.x.revert {
                    if t.elapsed() >= Duration::from_secs(15) {
                        self.x.revert = None;
                        let _ = shell_cmd("screen reload");
                        self.x.outs = outputs();
                        self.msg = Some((true, "Se ha vuelto a la configuración anterior".into()));
                    }
                }
            }
            Sec::Power => { self.x.battery = battery(); }
            Sec::Remote => { if force { self.x.remote = remote_status(); } }
            Sec::Storage => { if force { self.x.disks = disks(); } }
            Sec::Apps => { if force { self.x.pkgs = sys::installed(); } }
            Sec::Updates => { if force { self.x.upgrades = upgrades(); self.x.checked = last_check(); self.x.repos = repos(); } }
            _ => {}
        }
    }

    /// Intro en un campo de las páginas nuevas; true si lo ha usado
    pub fn page_enter(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.sec {
            Sec::Network if self.x.wifi_sel.is_some() && self.x.wifi_pw.focus.is_focused(w) => { self.wifi_connect(cx); true }
            Sec::Network if self.x.fw_port.focus.is_focused(w) => { let p = self.x.fw_port.text.trim().to_string(); if !p.is_empty() { self.firewall(vec!["allow".into(), p], cx); } true }
            Sec::Remote if self.x.remote_pw.focus.is_focused(w) => { self.remote_set(true, cx); true }
            Sec::Network if self.x.ip_edit.is_some() => { self.ip_save(cx); true }
            _ => false,
        }
    }

    // -------------------------------------------------- acciones de red

    fn wifi_scan(&mut self, iface: String, cx: &mut Context<Self>) {
        if self.x.scanning { return; }
        self.x.scanning = true;
        bg(cx, move || badmin(&["wifi-scan", &iface], None), |s, r, _| {
            s.x.scanning = false;
            match r {
                Ok(out) => s.x.wifi = out.lines().filter_map(|l| {
                    let f: Vec<&str> = l.split('\t').collect();
                    Some(WifiNet { signal: f.first()?.parse().ok()?, secure: *f.get(1)? == "1", ssid: unhex(f.get(2)?), hex: f.get(2)?.to_string() })
                }).collect(),
                Err(e) => s.msg = Some((false, e.into())),
            }
        });
    }

    fn wifi_connect(&mut self, cx: &mut Context<Self>) {
        let Some(hex) = self.x.wifi_sel.clone() else { return };
        let Some(iface) = self.x.ifaces.iter().find(|i| i.wireless).map(|i| i.name.clone()) else { return };
        let net = self.x.wifi.iter().find(|n| n.hex == hex).cloned();
        let ssid = net.as_ref().map(|n| n.ssid.clone()).unwrap_or_default();
        let pw = std::mem::take(&mut self.x.wifi_pw.text);
        if net.as_ref().is_some_and(|n| n.secure) && pw.len() < 8 { self.msg = Some((false, "La clave de seguridad de red tiene al menos 8 caracteres".into())); return; }
        self.msg = Some((true, format!("Conectando a «{ssid}»…").into()));
        let i2 = iface.clone();
        bg(cx, move || badmin(&["wifi-connect", &i2, &hex], Some(&pw)), move |s, r, _| match r {
            Ok(_) => { s.x.connecting = Some((iface, ssid, Instant::now())); s.x.wifi_sel = None; }
            Err(e) => s.msg = Some((false, e.into())),
        });
    }

    fn ip_save(&mut self, cx: &mut Context<Self>) {
        let Some(iface) = self.x.ip_edit.clone() else { return };
        let dns = self.x.ip_dns.text.replace(' ', "");
        let dns = if dns.is_empty() { "-".to_string() } else { dns };
        let six = match self.x.ip_six.text.trim() { "" => "-".to_string(), s => s.to_string() };
        let args: Vec<String> = if self.x.ip_manual {
            let gw = self.x.ip_gw.text.trim().to_string();
            vec!["net-ip".into(), iface.clone(), "static".into(), self.x.ip_addr.text.trim().into(), if gw.is_empty() { "-".into() } else { gw }, dns, six]
        } else { vec!["net-ip".into(), iface.clone(), "dhcp".into(), dns, six] };
        bg(cx, move || badmin(&args.iter().map(String::as_str).collect::<Vec<_>>(), None), move |s, r, _| {
            ok_msg(s, r.clone(), &format!("Configuración de IP de {iface} guardada"));
            if r.is_ok() { s.x.ip_edit = None; s.x.last_refresh -= Duration::from_secs(10); }
        });
    }

    fn ip_open(&mut self, iface: &str) {
        let c = ip_cfg(iface);
        self.x.ip_edit = Some(iface.to_string());
        self.x.ip_manual = c.manual;
        self.x.ip_addr.text = c.ip; self.x.ip_gw.text = c.gw; self.x.ip_dns.text = c.dns.join(", "); self.x.ip_six.text = c.ip6;
    }

    pub fn network_page(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        let open = self.open.clone();
        let ifs = self.x.ifaces.clone();
        let main = self.x.gw.as_ref().and_then(|(_, dev)| ifs.iter().find(|i| &i.name == dev)).cloned();
        let (icon, title, sub) = match &main {
            Some(i) if i.wireless => (i.signal.map(wifi_icon).unwrap_or("wifi-4"), i.ssid.clone().unwrap_or_else(|| "Wi-Fi".into()), format!("Wi-Fi ({}) · Conectado, con acceso a Internet", i.name)),
            Some(i) => ("ethernet", "Ethernet".to_string(), format!("{} · Conectado, con acceso a Internet", i.name)),
            None => ("wifi-off", "Sin conexión".to_string(), "No hay ninguna red con acceso a Internet".into()),
        };
        let mut page = div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Red e Internet"]))
            .child(fluent::card().flex_row().items_center().gap_4().px_5().py_4().mb_2()
                .child(div().size(px(56.)).rounded(px(6.)).bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph(icon, 30.).text_color(theme::accent())))
                .child(div().flex().flex_col().flex_1().gap(px(2.))
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_xs().text_color(fluent::text2()).child(sub)))
                .when_some(main.as_ref().and_then(|i| i.ipv4.first().cloned()), |d, ip| d.child(div().text_xs().text_color(fluent::text2()).child(format!("IPv4 {ip}")))));
        if ifs.is_empty() {
            page = page.child(fluent::info_bar(fluent::Severity::Error, "No se ha encontrado ninguna tarjeta de red. Si es WiFi, puede que falte su firmware (paquete linux-firmware-wifi)."));
        }
        for (k, i) in ifs.into_iter().enumerate() {
            let key: &'static str = if i.wireless { "net-wifi" } else { "net-eth" };
            let is_open = open.contains(key);
            let name = i.name.clone();
            let desc = if i.wireless {
                if !i.up && i.ssid.is_none() { "Desactivada".to_string() }
                else { match &i.ssid { Some(s) => format!("Conectado a {s}"), None if i.saved_wifi => "No conectado · hay una red guardada".into(), None => "No conectado".into() } }
            } else if i.carrier { format!("Conectado{}", i.speed.map(|s| format!(" · {s} Mbps")).unwrap_or_default()) } else { "Cable desconectado".into() };
            let body = if i.wireless { self.wifi_body(&i, w, cx) } else { self.iface_body(&i, w, cx) };
            let kk = key;
            page = page.child(expander(("net", k), if i.wireless { "wifi-4" } else { "ethernet" },
                &format!("{} ({name})", if i.wireless { "Wi-Fi" } else { "Ethernet" }), Some(desc), is_open,
                cx.listener(move |s, _, _, cx| { s.toggle(kk); s.x.wifi_sel = None; cx.notify(); }), body));
        }
        page = page.child(self.firewall_card(w, cx));
        page = page.child(link("net-adv", "network", "Configuración de red avanzada", Some(format!("Servidores DNS en uso: {}", if self.x.dns.is_empty() { "ninguno".into() } else { self.x.dns.join(", ") })),
            cx.listener(|s, _, _, cx| { s.toggle("net-eth"); cx.notify(); })));
        page.into_any_element()
    }

    /// Cortafuegos (bfw): se guarda y se aplica con badmin
    fn firewall_card(&mut self, w: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let Some(c) = std::fs::read_to_string("/etc/bfw/bfw.conf").ok() else { return div() };
        let on = !c.lines().any(|l| l.trim() == "activo=no");
        let allow: Vec<String> = c.lines().filter_map(|l| l.trim().strip_prefix("permitir=")).map(|s| s.trim().to_string()).collect();
        let known = [("ssh", "Servidor SSH", "Entrar a este equipo con ssh, si tienes el servidor en marcha", "/usr/sbin/sshd"),
            ("rdp", "Escritorio remoto", "Controlar este equipo a distancia, si lo has activado", "/usr/bin/buzz-rdpd"),
            ("enrutado", "Enrutamiento (BGP, OSPF, BFD)", "Sesiones con otros routers, para BIRD y pathvector", "/usr/sbin/bird")];
        let mut body = div().flex().flex_col().gap_3()
            .child(div().text_xs().text_color(fluent::text2()).child("Bloquea las conexiones que llegan de otros equipos sin haberlas pedido. Navegar, descargar y todo lo que inicias tú funciona igual."))
            .child(div().flex().items_center().child(div().flex_1().text_sm().child("Cortafuegos activado"))
                .child(div().id("fw-on").cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |s, _, _, cx| s.firewall(vec![if on { "off" } else { "on" }.into()], cx)))));
        if on {
            for (k, (id, t, d, bin)) in known.into_iter().enumerate() {
                if !std::path::Path::new(bin).exists() { continue; }
                let a = allow.iter().any(|x| x == id);
                body = body.child(div().flex().items_center().gap_4().child(div().flex().flex_col().flex_1().child(div().text_sm().child(t)).child(div().text_xs().text_color(fluent::text2()).child(d)))
                    .child(div().id(("fw-k", k)).cursor_pointer().child(fluent::toggle(a)).on_click(cx.listener(move |s, _, _, cx| s.firewall(vec![if a { "deny" } else { "allow" }.into(), id.into()], cx)))));
            }
            for (k, p) in allow.iter().filter(|a| !known.iter().any(|x| x.0 == *a)).cloned().enumerate() {
                let q = p.clone();
                body = body.child(div().flex().items_center().child(div().flex_1().text_sm().child(format!("Puerto {p}")))
                    .child(button(format!("fw-d{k}"), "Quitar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| s.firewall(vec!["deny".into(), q.clone()], cx)))));
            }
            body = body.child(div().flex().items_center().gap_2().child(self.x.fw_port.render(w))
                .child(button("fw-add", "Permitir", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { let p = s.x.fw_port.text.trim().to_string(); if !p.is_empty() { s.firewall(vec!["allow".into(), p], cx); } }))));
        }
        if std::path::Path::new("/usr/bin/buzz-firewall").exists() {
            body = body.child(div().flex().child(button("fw-open", "Ver programas y conexiones", Kind::Normal).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-firewall").spawn(); })));
        }
        expander(("fw", 0), "lock", "Cortafuegos", Some(if on { "Activado · bloquea las conexiones entrantes no permitidas".into() } else { "Desactivado".to_string() }), self.open.contains("fw"),
            cx.listener(|s, _, _, cx| { s.toggle("fw"); cx.notify(); }), body)
    }
    pub(crate) fn firewall(&mut self, args: Vec<String>, cx: &mut Context<Self>) {
        let add = args[0] == "allow";
        bg(cx, move || { let mut a = vec!["firewall"]; a.extend(args.iter().map(String::as_str)); badmin(&a, None) }, move |s, r, _| { if add && r.is_ok() { s.x.fw_port.text.clear(); } ok_msg(s, r, "Cortafuegos actualizado"); });
        cx.notify();
    }
    /// Hora por internet (servicio btime)
    pub fn autotime_row(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        if !std::path::Path::new("/usr/bin/btime").exists() { return div(); }
        let on = std::fs::read_dir("/etc/rc.d/rc3.d").into_iter().flatten().flatten().any(|e| { let n = e.file_name(); let n = n.to_string_lossy(); n.starts_with('S') && n.ends_with("btime") });
        let last = sys::run("btime", &["status"]).unwrap_or_else(|_| "todavía no se ha sincronizado".into());
        row("clock", "Ajustar la hora automáticamente", Some(if on { format!("Con servidores de internet · {}", last.trim()) } else { "Desactivado: el reloj se irá desviando".into() }),
            div().id("at-on").cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |_, _, _, cx| {
                bg(cx, move || { let r = badmin(&["autotime", if on { "off" } else { "on" }], None); if !on { std::thread::sleep(std::time::Duration::from_secs(3)); } r }, move |s, r, _| ok_msg(s, r, if on { "La hora ya no se ajusta sola" } else { "La hora se ajusta por internet" })); cx.notify();
            })))
    }

    /// Propiedades de una interfaz y su asignación de IP
    fn iface_body(&mut self, i: &Iface, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = ip_cfg(&i.name);
        let gw = self.x.gw.as_ref().filter(|g| g.1 == i.name).map(|g| g.0.clone()).unwrap_or_else(|| "—".into());
        let rows = vec![
            ("Asignación de IP", if c.manual { "Manual".to_string() } else { "Automática (DHCP)".into() }),
            ("Dirección IPv4", if i.ipv4.is_empty() { "—".into() } else { i.ipv4.join(", ") }),
            ("Dirección IPv6", if i.ipv6.is_empty() { "—".into() } else { i.ipv6.join(", ") }),
            ("Puerta de enlace", gw),
            ("Servidores DNS", if c.dns.is_empty() { format!("{} (automáticos)", if self.x.dns.is_empty() { "—".into() } else { self.x.dns.join(", ") }) } else { c.dns.join(", ") }),
            ("Dirección física (MAC)", i.mac.clone()),
            ("Velocidad", i.speed.map(|s| format!("{s} Mbps")).unwrap_or_else(|| "—".into())),
            ("Enviados / recibidos", format!("{} / {}", human(i.tx), human(i.rx))),
        ];
        let name = i.name.clone();
        let editing = self.x.ip_edit.as_deref() == Some(i.name.as_str());
        let manual = self.x.ip_manual;
        div().flex().flex_col().gap_3()
            .child(kv_table(rows))
            .when(!editing, |d| d.child(div().flex().child(button("ip-edit", "Editar la asignación de IP", Kind::Normal)
                .on_click(cx.listener(move |s, _, _, cx| { s.ip_open(&name); cx.notify(); })))))
            .when(editing, |d| d.child(div().flex().flex_col().gap_2().mt_2().p_4().rounded(px(6.)).bg(fluent::subtle())
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Editar la configuración de IP"))
                .child(option(("ipm", 0), "Automática (DHCP)", !manual, cx.listener(|s, _, _, cx| { s.x.ip_manual = false; cx.notify(); })))
                .child(option(("ipm", 1), "Manual", manual, cx.listener(|s, _, _, cx| { s.x.ip_manual = true; cx.notify(); })))
                .when(manual, |d| d
                    .child(super::form_row("Dirección IP / prefijo", self.x.ip_addr.render(w)))
                    .child(super::form_row("Puerta de enlace", self.x.ip_gw.render(w))))
                .child(super::form_row("DNS (opcional)", self.x.ip_dns.render(w)))
                .child(super::form_row("IPv6 fija (opcional)", self.x.ip_six.render(w)))
                .child(div().text_xs().text_color(fluent::text2()).child("Se suma a la IPv6 automática; la puerta de enlace IPv6 la anuncia el router."))
                .child(div().flex().gap_2().mt_2()
                    .child(button("ip-save", "Guardar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.ip_save(cx); cx.notify(); })))
                    .child(button("ip-cancel", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.x.ip_edit = None; cx.notify(); }))))))
            .into_any_element()
    }

    fn wifi_body(&mut self, i: &Iface, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let on = i.up || i.ssid.is_some();
        let (n1, n2, n3) = (i.name.clone(), i.name.clone(), i.name.clone());
        if on && self.x.wifi.is_empty() && !self.x.scanning { self.wifi_scan(i.name.clone(), cx); }
        let nets = self.x.wifi.clone();
        let sel = self.x.wifi_sel.clone();
        let cur = i.ssid.clone();
        let connecting = self.x.connecting.as_ref().map(|c| c.1.clone());
        div().flex().flex_col().gap_2()
            .child(div().flex().items_center().gap_3()
                .child(div().id("wifi-toggle").cursor_pointer().child(fluent::toggle(on))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let (i, st) = (n1.clone(), if on { "down" } else { "up" });
                        bg(cx, move || badmin(&["link", &i, st], None), move |s, r, _| { if let Err(e) = r { s.msg = Some((false, e.into())); } s.x.wifi.clear(); s.x.last_refresh -= Duration::from_secs(10); });
                        cx.notify(); let _ = s;
                    })))
                .child(div().text_sm().child(if on { "Activado" } else { "Desactivado" }))
                .child(div().flex_1())
                .when(on, |d| d.child(button("wifi-scan", if self.x.scanning { "Buscando redes…" } else { "Actualizar" }, Kind::Normal)
                    .on_click(cx.listener(move |s, _, _, cx| { s.wifi_scan(n2.clone(), cx); cx.notify(); })))))
            .when(on && nets.is_empty() && !self.x.scanning, |d| d.child(div().text_sm().text_color(fluent::text2()).child("No se ha encontrado ninguna red. Pulsa Actualizar para buscar otra vez.")))
            .children(nets.into_iter().enumerate().map(|(k, n)| {
                let here = cur.as_deref() == Some(n.ssid.as_str());
                let selected = sel.as_deref() == Some(n.hex.as_str());
                let hex = n.hex.clone();
                let status = if here { "Conectado".to_string() } else if connecting.as_deref() == Some(n.ssid.as_str()) { "Conectando…".into() } else if n.secure { "Protegida".into() } else { "Abierta".into() };
                let iface = n3.clone();
                div().flex().flex_col().rounded(px(6.)).when(selected, |d| d.bg(fluent::subtle()))
                    .child(div().id(("wifi", k)).flex().items_center().gap_3().px_3().py_2().rounded(px(6.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.x.wifi_sel = if s.x.wifi_sel.as_deref() == Some(hex.as_str()) { None } else { Some(hex.clone()) };
                            s.x.wifi_pw.text.clear(); s.x.wifi_pw.focus.focus(w, cx); cx.notify();
                        }))
                        .child(glyph(wifi_icon(n.signal), 18.))
                        .child(div().flex().flex_col().flex_1()
                            .child(div().text_sm().when(here, |d| d.font_weight(FontWeight::SEMIBOLD)).child(n.ssid.clone()))
                            .child(div().text_xs().text_color(fluent::text2()).child(status)))
                        .when(n.secure, |d| d.child(glyph("lock", 14.).text_color(fluent::text2()))))
                    .when(selected, |d| d.child(div().flex().flex_col().gap_2().px_3().pb_3().pl(px(44.))
                        .when(here, |d| d.child(div().flex().gap_2()
                            .child(button("wifi-forget", "Desconectar y olvidar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| {
                                let i = iface.clone();
                                bg(cx, move || badmin(&["wifi-forget", &i], None), |s, r, _| { ok_msg(s, r, "Red olvidada"); s.x.wifi_sel = None; s.x.last_refresh -= Duration::from_secs(10); });
                                cx.notify(); let _ = s;
                            })))))
                        .when(!here, |d| d
                            .when(n.secure, |d| d.child(div().text_xs().text_color(fluent::text2()).child("Escribe la clave de seguridad de red")).child(self.x.wifi_pw.render(w)))
                            .child(div().flex().gap_2()
                                .child(button("wifi-go", "Conectar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.wifi_connect(cx); cx.notify(); })))
                                .child(button("wifi-cancel", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.x.wifi_sel = None; cx.notify(); })))))))
            }))
            .child(fluent::hsep())
            .child(self.iface_body(i, w, cx))
            .into_any_element()
    }

    // -------------------------------------------------- sonido

    fn set_volume(&mut self, capture: bool, f: f32) {
        let card = self.x.card.to_string();
        let ctl = if capture { self.x.mic.as_ref().map(|m| m.0.clone()) } else { self.x.vol.as_ref().map(|v| v.0.clone()) };
        let Some(ctl) = ctl else { return };
        let pct = format!("{}%", (f * 100.0).round() as u32);
        let _ = Command::new("amixer").args(["-q", "-c", &card, "-M", "sset", &ctl, &pct, "unmute"]).stderr(Stdio::null()).status();
        let slot = if capture { &mut self.x.mic } else { &mut self.x.vol };
        if let Some(v) = slot.as_mut() { v.1 = f; v.2 = true; }
    }

    fn toggle_mute(&mut self, capture: bool) {
        let card = self.x.card.to_string();
        let slot = if capture { &mut self.x.mic } else { &mut self.x.vol };
        let Some(v) = slot.as_mut() else { return };
        let _ = Command::new("amixer").args(["-q", "-c", &card, "sset", &v.0, if v.2 { "mute" } else { "unmute" }]).stderr(Stdio::null()).status();
        v.2 = !v.2;
    }

    pub fn sound_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        let cards = self.x.cards.clone();
        let card = self.x.card;
        let vol = self.x.vol.clone();
        let mic = self.x.mic.clone();
        let no_alsa = Command::new("amixer").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err();
        let ent = cx.entity();
        let slider_for = |capture: bool, v: &Option<(String, f32, bool)>| {
            let e = ent.clone();
            fluent::slider(if capture { "mic-slider" } else { "vol-slider" }, v.as_ref().map(|v| v.1).unwrap_or(0.0), 280., v.is_some(),
                move |f, _, cx| e.update(cx, |s, cx| { s.set_volume(capture, f); cx.notify(); }))
        };
        let mute_btn = |id: &'static str, capture: bool, v: &Option<(String, f32, bool)>, cx: &mut Context<Self>| {
            let (pct, on) = v.as_ref().map(|v| (v.1, v.2)).unwrap_or((0.0, false));
            div().id(id).cursor_pointer().p_2().rounded(px(4.)).hover(|s| s.bg(fluent::subtle()))
                .child(glyph(if capture { if on { "mic" } else { "mute" } } else if on && pct > 0.0 { "volume" } else { "mute" }, 18.))
                .on_click(cx.listener(move |s, _, _, cx| { s.toggle_mute(capture); cx.notify(); }))
        };
        let pct = |v: &Option<(String, f32, bool)>| v.as_ref().map(|v| format!("{}", (v.1 * 100.0).round() as u32)).unwrap_or_default();
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Sistema", "Sonido"]))
            .when(no_alsa, |d| d.child(fluent::info_bar(fluent::Severity::Error, "Faltan las herramientas de sonido (paquete alsa-utils). Instálalo desde la Tienda.")))
            .when(!cards.iter().any(|c| c.out.is_some()) && !no_alsa, |d| d.child(fluent::info_bar(fluent::Severity::Info, "No se ha encontrado ninguna salida de sonido.")))
            .child(fluent::section("Salida").mt_0())
            .child(fluent::card().px_4().py_3().gap_2()
                .child(div().text_sm().child("Elige dónde reproducir el sonido"))
                .children(cards.iter().filter(|c| c.out.is_some()).enumerate().map(|(i, c)| {
                    let (id, dev) = (c.id.clone(), c.out.unwrap_or(0));
                    option(("card", i), &c.name, c.index == card, cx.listener(move |s, _, _, cx| {
                        let p = super::home().join(".asoundrc");
                        let cur = read(&p);
                        if cur.is_empty() || cur.starts_with("# BuzzOS") {
                            let _ = fs::write(&p, format!("# BuzzOS: salida de sonido predeterminada (la escribe Configuración)\n# elegida: {id}\ndefaults.pcm.!card \"{id}\"\ndefaults.pcm.device {dev}\ndefaults.ctl.!card \"{id}\"\n"));
                            s.msg = Some((true, "Salida cambiada. Cierra del todo las apps abiertas (también Brave) y vuelve a abrirlas para que la usen.".into()));
                        } else { s.msg = Some((false, "Tienes un ~/.asoundrc propio: cámbialo a mano".into())); }
                        s.x.last_refresh -= Duration::from_secs(10); cx.notify();
                    }))
                })))
            .child(row("volume", "Volumen", None, div().flex().items_center().gap_2()
                .child(mute_btn("vol-mute", false, &vol, cx)).child(slider_for(false, &vol))
                .child(div().w(px(36.)).text_sm().text_right().child(pct(&vol)))))
            .child(row("play", "Probar el sonido", Some("Reproduce un tono de prueba por los dos canales".into()),
                button("snd-test", "Probar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| {
                    // por la salida predeterminada, la misma que usan las apps
                    let r = Command::new("speaker-test").args(["-c", "2", "-t", "sine", "-f", "440", "-l", "1", "-D", "default"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                    if let Err(e) = r { s.msg = Some((false, format!("No se pudo reproducir: {e}").into())); }
                    cx.notify();
                }))))
            .child(fluent::section("Entrada"))
            .child(row("mic", "Micrófono", if mic.is_none() { Some("Esta tarjeta no tiene entrada de sonido".into()) } else { None }, div().flex().items_center().gap_2()
                .child(mute_btn("mic-mute", true, &mic, cx)).child(slider_for(true, &mic))
                .child(div().w(px(36.)).text_sm().text_right().child(pct(&mic)))))
            .into_any_element()
    }

    // -------------------------------------------------- pantalla

    /// La pantalla elegida en el dibujo (al entrar, la principal)
    fn screen(&self) -> Option<&OutInfo> { self.x.outs.iter().find(|o| o.name == self.x.sel).or(self.x.outs.first()) }
    /// Cambia algo de las pantallas; si no se confirma en 15 segundos, se deshace
    fn set_screen(&mut self, cmd: String, cx: &mut Context<Self>) {
        bg(cx, move || shell_cmd(&format!("screen {cmd}")), move |s, r, _| { s.x.outs = outputs(); match r {
            Ok(_) => { s.x.revert = Some(Instant::now()); s.msg = None; }
            Err(e) => s.msg = Some((false, format!("No se pudo cambiar: {e}").into())),
        } });
    }
    fn set_resolution(&mut self, m: String, cx: &mut Context<Self>) {
        let Some(o) = self.screen().filter(|o| o.current != m) else { return };
        let c = format!("mode {} {m}", o.name); self.set_screen(c, cx);
    }
    /// Dibujo con las pantallas en su sitio: se pulsa una para configurarla
    fn screens_map(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let on: Vec<(usize, OutInfo, (f32, f32))> = self.x.outs.iter().cloned().enumerate().map(|(i, o)| { let (w, h) = o.current.split('@').next().and_then(|m| m.split_once('x')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or((1280., 720.)); (i, o, (w, h)) }).collect();
        let sel = self.screen().map(|o| o.name.clone()).unwrap_or_default();
        let Some(p) = on.first().map(|x| x.2) else { return div().into_any_element() };
        // como las coloca el escritorio (screens.rs)
        let (mut r, mut l, mut a, mut b) = (p.0, 0f32, 0f32, p.1);
        let pos: Vec<(f32, f32)> = on.iter().map(|(i, o, (w, h))| if *i == 0 { (0., 0.) } else { match o.side.as_str() { "left" => { l -= w; (l, 0.) } "above" => { a -= h; (0., a) } "below" => { b += h; (0., b - h) } _ => { r += w; (r - w, 0.) } } }).collect();
        let (x0, y0) = (pos.iter().map(|p| p.0).fold(0., f32::min), pos.iter().map(|p| p.1).fold(0., f32::min));
        let (x1, y1) = on.iter().zip(&pos).fold((0f32, 0f32), |m, (o, p)| (m.0.max(p.0 + o.2 .0), m.1.max(p.1 + o.2 .1)));
        let k = (560. / (x1 - x0)).min(170. / (y1 - y0)).min(0.12);
        let mut map = div().relative().w(px((x1 - x0) * k)).h(px((y1 - y0) * k));
        for ((i, o, (w, h)), (x, y)) in on.into_iter().zip(pos) {
            let (me, off, n) = (o.name == sel, o.current == "off", o.name.clone());
            map = map.child(div().id(("screen", i)).absolute().left(px((x - x0) * k + 2.)).top(px((y - y0) * k + 2.)).w(px(w * k - 4.)).h(px(h * k - 4.)).rounded(px(4.)).cursor_pointer()
                .flex().items_center().justify_center().text_xl().font_weight(FontWeight::SEMIBOLD).bg(if me { theme::accent() } else { fluent::subtle_strong() }).text_color(if me { gpui::rgb(0x0b0b0b) } else { theme::text() })
                .when(off, |d| d.opacity(0.4)).child((i + 1).to_string())
                .on_click(cx.listener(move |s, _, _, cx| { s.x.sel = n.clone(); cx.notify(); })));
        }
        fluent::card().items_center().justify_center().py_5().mb_1().child(map).into_any_element()
    }

    pub fn display_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        let out = self.screen().cloned();
        let many = self.x.outs.len() > 1;
        let map = if many { Some(self.screens_map(cx)) } else { None };
        let first = self.x.outs.first().map(|o| o.name.clone()).unwrap_or_default();
        let layout = self.x.outs.first().map(|o| o.layout.clone()).unwrap_or_default();
        let bright = self.x.bright;
        let revert = self.x.revert;
        let ent = cx.entity();
        let night = self.x.night;
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Sistema", "Pantalla"]))
            .when_some(revert, |d, t| {
                let left = 15u64.saturating_sub(t.elapsed().as_secs());
                d.child(fluent::card().px_4().py_3().gap_2().mb_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("¿Quieres mantener esta configuración de pantalla?"))
                    .child(div().text_xs().text_color(fluent::text2()).child(format!("Se revertirá a la configuración anterior en {left} segundos.")))
                    .child(div().flex().gap_2()
                        .child(button("keep", "Mantener los cambios", Kind::Primary).on_click(cx.listener(|s, _, _, cx| {
                            if let Err(e) = shell_cmd("screen save") { s.msg = Some((false, e.into())); }
                            s.x.revert = None; cx.notify();
                        })))
                        .child(button("revert", "Revertir", Kind::Normal).on_click(cx.listener(|s, _, _, cx| {
                            if s.x.revert.take().is_some() { let _ = shell_cmd("screen reload"); s.x.outs = outputs(); }
                            cx.notify();
                        })))))
            })
            .when_some(map, |d, m| {
                let o = out.clone().unwrap_or_default(); let (n1, n2) = (o.name.clone(), o.name.clone());
                let l = LAYOUTS.iter().find(|l| l.0 == layout).map_or("Ampliar estas pantallas", |l| l.1);
                d.child(m)
                    .child(row("desktop", "Varias pantallas", Some("También con la tecla Windows + P".into()), fluent::dropdown("layout", l, 250.).on_click(cx.listener(|s, ev: &gpui::ClickEvent, _, cx| {
                        let p = ev.position(); s.x.menu = Some((gpui::point(p.x - px(220.), p.y + px(18.)), "layout")); cx.notify(); }))))
                    .when(o.name != first && layout == "extend", |d| d.child(row("library", format!("Posición de {}", o.label()), Some("Respecto a la pantalla principal".into()), fluent::dropdown("side", SIDES.iter().find(|s| s.0 == o.side).map_or("A la derecha", |s| s.1), 200.)
                        .on_click(cx.listener(|s, ev: &gpui::ClickEvent, _, cx| { let p = ev.position(); s.x.menu = Some((gpui::point(p.x - px(170.), p.y + px(18.)), "side")); cx.notify(); })))))
                    .child(row("check", "Pantalla principal", Some(if n1 == first { format!("{}: aquí están la barra de tareas y los iconos", o.label()) } else { format!("Pasa la barra de tareas a {}", o.label()) }),
                        if n1 == first { div().text_sm().text_color(fluent::text2()).child("Es la principal").into_any_element() } else { button("primary", "Convertir en principal", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.set_screen(format!("primary {n2}"), cx); cx.notify(); })).into_any_element() }))
            })
            .child(fluent::section("Brillo y color").when(!many, |d| d.mt_0()))
            .child(row("sun", "Brillo", Some(if bright.is_some() { "Ajusta el brillo de la pantalla integrada".into() } else { "Esta pantalla no permite cambiar el brillo desde el equipo".into() }),
                div().flex().items_center().gap_2()
                    .child(fluent::slider("bright", bright.unwrap_or(1.0), 280., bright.is_some(), move |f, _, cx| ent.update(cx, |s, cx| {
                        let v = ((f * 100.0).round() as u32).max(1);
                        s.x.bright = Some(v as f32 / 100.0);
                        let vs = v.to_string();
                        bg(cx, move || badmin(&["brightness", &vs], None), |s, r, _| if let Err(e) = r { s.msg = Some((false, e.into())); });
                        cx.notify();
                    })))
                    .when_some(bright, |d, b| d.child(div().w(px(36.)).text_sm().text_right().child(format!("{}", (b * 100.0).round() as u32))))))
            .child(row("moon", "Luz nocturna", Some("Colores más cálidos para descansar la vista por la noche".into()),
                div().id("night").cursor_pointer().flex().items_center().gap_2().child(div().text_sm().child(if night { "Activado" } else { "Desactivado" })).child(fluent::toggle(night))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        match shell_cmd(if night { "night off" } else { "night on" }) { Ok(r) => s.x.night = r == "on", Err(e) => s.msg = Some((false, e.into())) }
                        cx.notify();
                    }))))
            .child(fluent::section("Escala y diseño"))
            .child(match out {
                Some(o) if o.current == "off" => row("desktop", "Resolución de pantalla", Some(format!("{} está apagada con esta disposición", o.label())), div()),
                Some(o) if !o.fixed && !o.modes.is_empty() => {
                    let cur = mode_label(&o.current);
                    row("desktop", "Resolución de pantalla", Some(format!("Ajusta la resolución de {} (se recomienda la mayor)", o.label())),
                        fluent::dropdown("res", cur, 230.).on_click(cx.listener(|s, ev: &gpui::ClickEvent, _, cx| {
                            let p = ev.position(); s.x.menu = Some((gpui::point(p.x - px(200.), p.y + px(18.)), "res")); cx.notify();
                        })))
                }
                Some(o) => row("desktop", "Resolución de pantalla", Some("En una ventana la resolución la decide el escritorio anfitrión".into()), div().text_sm().child(mode_label(&o.current))),
                None => row("desktop", "Resolución de pantalla", Some("No se pudo consultar al escritorio".into()), div()),
            })
            .into_any_element()
    }

    // -------------------------------------------------- energía

    fn save_power(&mut self) {
        let (a, b) = (self.x.screen_off, self.x.sleep);
        self.save_user("power", format!("screen_off={a}\nsleep={b}\n"));
    }

    pub fn power_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        let open = self.open.clone();
        let (so, sl) = (self.x.screen_off, self.x.sleep);
        let prof = match self.x.profile.as_str() { "saver" => "Mejor eficiencia energética", "performance" => "Mejor rendimiento", _ => "Equilibrado" };
        let dd = |id: &'static str, label: String, which: &'static str, cx: &mut Context<Self>| {
            fluent::dropdown(id, label, 200.).on_click(cx.listener(move |s, ev: &gpui::ClickEvent, _, cx| {
                let p = ev.position(); s.x.menu = Some((gpui::point(p.x - px(170.), p.y + px(18.)), which)); cx.notify();
            }))
        };
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Sistema", "Energía"]))
            .when_some(self.x.battery.clone(), |d, b| d.child(fluent::card().flex_row().items_center().gap_4().px_5().py_4().mb_2()
                .child(glyph("battery", 30.).text_color(theme::accent()))
                .child(div().flex().flex_col().flex_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(format!("{} %", b.pct)))
                    .child(div().text_xs().text_color(fluent::text2()).child(match b.status.as_str() { "Charging" => "Cargando", "Full" => "Carga completa", "Discharging" => "Con batería", _ => "Batería" })))
                .child(div().w(px(200.)).child(buzz_apps::meter(b.pct as f32 / 100.0, theme::accent())))))
            .child(expander(("pw", 0), "desktop", "Pantalla y suspensión", Some("Cuándo se apaga la pantalla y cuándo se suspende el equipo si no lo usas".into()), open.contains("sleep"),
                cx.listener(|s, _, _, cx| { s.toggle("sleep"); cx.notify(); }),
                div().flex().flex_col().gap_3()
                    .child(div().flex().items_center().child(div().flex_1().text_sm().child("Apagar la pantalla después de")).child(dd("so", mins_label(so), "screen_off", cx)))
                    .child(div().flex().items_center().child(div().flex_1().text_sm().child("Suspender el equipo después de")).child(dd("sl", mins_label(sl), "sleep", cx)))
                    .child(div().text_xs().text_color(fluent::text2()).child("Mientras se reproduce un vídeo la pantalla no se apaga."))))
            .child(row("power", "Modo de energía", Some("Optimiza el equipo según el consumo y el rendimiento".into()), dd("prof", prof.into(), "profile", cx)))
            .into_any_element()
    }

    // -------------------------------------------------- escritorio remoto

    fn remote_set(&mut self, on: bool, cx: &mut Context<Self>) {
        let pw = self.x.remote_pw.text.clone();
        if on && pw.is_empty() && !self.x.remote.as_ref().is_some_and(|r| r.has_pw) { self.msg = Some((false, "Escribe primero la contraseña de acceso remoto".into())); return; }
        self.x.remote_pw.text.clear();
        bg(cx, move || { let r = remote_apply(on, &pw); (r, remote_status()) }, move |s, (r, st), _| {
            s.x.remote = st;
            ok_msg(s, r, if on { "Escritorio remoto activado" } else { "Escritorio remoto desactivado" });
        });
    }

    pub fn remote_page(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = self.x.remote.clone() else {
            return div().flex().flex_col().gap_1().child(fluent::page_title(&["Sistema", "Escritorio remoto"]))
                .child(fluent::info_bar(fluent::Severity::Info, "Instala el paquete «buzz-rdp» desde la Tienda para usar el escritorio remoto.")).into_any_element();
        };
        let on = r.on;
        let ips: Vec<String> = ifaces().into_iter().flat_map(|i| i.ipv4.into_iter().chain(i.ipv6)).map(|a| a.split('/').next().unwrap_or("").to_string()).collect();
        let kv = |k: &'static str, v: String| div().flex().gap_3().child(div().w(px(150.)).flex_none().text_sm().text_color(fluent::text2()).child(k)).child(div().text_sm().child(v));
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Sistema", "Escritorio remoto"]))
            .child(row("desktop", "Escritorio remoto", Some("Deja que otro equipo con BuzzOS o Windows vea y controle esta sesión mientras esté abierta".into()),
                div().id("rd-on").cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |s, _, _, cx| { s.remote_set(!on, cx); cx.notify(); }))))
            .child(fluent::card().px_5().py_4().gap_3()
                .child(div().text_sm().child(if r.has_pw { "Cambiar la contraseña de acceso remoto" } else { "Contraseña de acceso remoto" }))
                .child(div().text_xs().text_color(fluent::text2()).child("Es distinta de la de tu cuenta y solo sirve para conectarse a distancia. Al menos 8 caracteres: cualquiera que la sepa y llegue a este equipo por la red podrá controlarlo."))
                .child(div().flex().gap_2().child(self.x.remote_pw.render(w))
                    .child(button("rd-pw", if on { "Cambiar" } else { "Guardar y activar" }, Kind::Primary).on_click(cx.listener(|s, _, _, cx| {
                        if s.x.remote_pw.text.is_empty() { s.msg = Some((false, "Escribe la contraseña".into())); } else { s.remote_set(true, cx); } cx.notify();
                    })))))
            .when(on, |d| d.child(fluent::card().px_5().py_4().gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Para conectarte desde otro equipo"))
                .child(kv("Equipo", if ips.is_empty() { "sin red".into() } else { ips.iter().map(|i| if r.port == "3389" { i.clone() } else if i.contains(':') { format!("[{i}]:{}", r.port) } else { format!("{i}:{}", r.port) }).collect::<Vec<_>>().join("  o  ") }))
                .child(kv("Usuario", r.user.clone()))
                .child(kv("Contraseña", "la de acceso remoto".into()))
                .child(div().text_xs().text_color(fluent::text2()).pt_1().child("En Windows abre «Conexión a Escritorio remoto». La primera vez avisará de que no conoce el certificado; la huella debe ser esta:"))
                .child(div().text_xs().font_family("DejaVu Sans Mono").child(r.fp.clone()))
                .when(!r.running, |d| d.child(div().text_xs().text_color(theme::danger()).child("El servidor no está en marcha. Puede que otro programa use el puerto; mira ~/.cache/buzz-rdpd.log")))))
            .child(fluent::info_bar(fluent::Severity::Info, "Para entrar desde fuera de tu red usa una VPN; no abras el puerto en el router."))
            .into_any_element()
    }

    // -------------------------------------------------- almacenamiento

    pub fn storage_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        if self.x.usage.is_none() && !self.x.usage_busy {
            self.x.usage_busy = true;
            bg(cx, usage, |s, u, _| { s.x.usage = Some(u); s.x.usage_busy = false; });
        }
        let disks = self.x.disks.clone();
        let root_used = disks.iter().find(|d| d.mount == "/").map(|d| d.used).unwrap_or(1).max(1);
        let usage = self.x.usage.clone();
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Sistema", "Almacenamiento"]))
            .children(disks.into_iter().map(|d| {
                let f = d.used as f32 / d.size.max(1) as f32;
                fluent::card().px_5().py_4().gap_2().mb_1()
                    .child(div().flex().items_center().gap_3()
                        .child(glyph("storage", 20.))
                        .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(if d.mount == "/" { "Disco del sistema (/)".to_string() } else { format!("{} ({})", d.mount, d.dev) }))
                        .child(div().text_xs().text_color(fluent::text2()).child(format!("{} usados de {}", human(d.used), human(d.size)))))
                    .child(buzz_apps::meter(f, if f > 0.9 { theme::danger() } else { theme::accent() }))
                    .child(div().text_xs().text_color(fluent::text2()).child(format!("{} libres", human(d.size.saturating_sub(d.used)))))
            }))
            .when(std::path::Path::new("/usr/bin/buzz-backup").exists(), |d| d.child(link("bk", "save", "Copias de seguridad", Some("Guarda tus carpetas en un disco externo, a mano o de forma programada".into()),
                cx.listener(|_, _, _, _| { let _ = Command::new("buzz-backup").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn(); }))))
            .child(fluent::section("Cómo se usa el espacio"))
            .child(match usage {
                None => div().text_sm().text_color(fluent::text2()).py_2().child("Calculando…").into_any_element(),
                Some(u) => div().flex().flex_col().gap_1().children(u.into_iter().enumerate().map(|(i, (name, icon, size))| {
                    let clean = name == "Archivos temporales";
                    fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(60.))
                        .child(glyph(icon, 18.))
                        .child(div().flex().flex_col().flex_1().gap_1()
                            .child(div().flex().child(div().flex_1().text_sm().child(name)).child(div().text_xs().text_color(fluent::text2()).child(human(size))))
                            .child(buzz_apps::meter((size as f32 / root_used as f32).min(1.0), theme::accent())))
                        .when(name == "Papelera de reciclaje" && size > 0, |d| d.child(button("open-trash", "Abrir", Kind::Normal).on_click(|_, _, _| { let _ = std::process::Command::new("buzz-files").arg("--trash").spawn(); })))
                        .when(clean, |d| d.child(button(format!("clean-{i}"), "Limpiar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| {
                            // caché del usuario (lo suyo) y, si es administrador, los paquetes descargados de bpm
                            let c = super::home().join(".cache");
                            let mut n = 0u64;
                            for e in fs::read_dir(&c).into_iter().flatten().flatten() {
                                let p = e.path(); n += du(&p).max(p.metadata().map(|m| m.len()).unwrap_or(0));
                                let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
                            }
                            let extra = if s.admin { badmin(&["pkg", "clean"], None).ok().map(|o| format!(" · {}", o.trim())).unwrap_or_default() } else { String::new() };
                            s.msg = Some((true, format!("Se liberaron {}{extra}", human(n)).into()));
                            s.x.usage = None; s.x.disks = self::disks();
                            cx.notify();
                        }))))
                })).into_any_element(),
            })
            .into_any_element()
    }

    // -------------------------------------------------- aplicaciones

    pub fn apps_page(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        const PROTECTED: [&str; 14] = ["buzzos-base", "bpm", "badmin", "bpower", "bsh", "bsvc", "buzz-shell", "buzz-apps", "buzz-desktop", "linux", "glibc", "mesa", "seatd", "libxkbcommon"];
        let q = self.x.app_q.text.to_lowercase();
        let pkgs: Vec<sys::PkgInfo> = self.x.pkgs.iter().filter(|p| q.is_empty() || p.name.contains(&q) || p.description.to_lowercase().contains(&q)).cloned().collect();
        let total: u64 = self.x.pkgs.iter().filter_map(|p| p.installed_size).sum();
        let busy = self.x.busy.clone();
        let confirm = self.x.confirm_rm.clone();
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["Aplicaciones", "Aplicaciones instaladas"]))
            .child(div().flex().items_center().gap_3().mb_2()
                .child(fluent::search_box(&self.x.app_q, w))
                .child(div().flex_1())
                .child(div().text_xs().text_color(fluent::text2()).child(format!("{} paquetes · {}", self.x.pkgs.len(), human(total))))
                .child(button("to-store", "Abrir la Tienda", Kind::Normal).on_click(|_, _, _| { let _ = Command::new("buzz-store").spawn(); })))
            .when_some(busy, |d, b| d.child(fluent::info_bar(fluent::Severity::Info, b)))
            .children(pkgs.into_iter().enumerate().map(|(i, p)| {
                let protected = PROTECTED.contains(&p.name.as_str());
                let name = p.name.clone();
                let asking = confirm.as_deref() == Some(p.name.as_str());
                fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(60.))
                    .child(icons::icon(&[p.name.as_str(), "package-x-generic", "application-x-executable"], 28., "▣"))
                    .child(div().flex().flex_col().flex_1().min_w_0()
                        .child(div().text_sm().child(p.name.clone()))
                        .child(div().text_xs().text_color(fluent::text2()).overflow_hidden().child(if p.description.is_empty() { p.version.clone() } else { format!("{} · {}", p.version, p.description) })))
                    .child(div().w(px(90.)).text_xs().text_color(fluent::text2()).text_right().child(p.installed_size.map(human).unwrap_or_default()))
                    .child(if protected { div().w(px(130.)).text_xs().text_color(fluent::text3()).text_right().child("Parte del sistema").into_any_element() } else {
                        button(format!("rm-{i}"), if asking { "¿Desinstalar?" } else { "Desinstalar" }, if asking { Kind::Danger } else { Kind::Normal }).w(px(130.))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if s.x.confirm_rm.as_deref() != Some(name.as_str()) { s.x.confirm_rm = Some(name.clone()); cx.notify(); return; }
                                s.x.confirm_rm = None;
                                s.x.busy = Some(format!("Desinstalando {name}…"));
                                let (n, name) = (name.clone(), name.clone());
                                bg(cx, move || badmin(&["pkg", "remove", &n], None), move |s, r, _| {
                                    s.x.busy = None; ok_msg(s, r, &format!("{name} desinstalado")); s.x.pkgs = sys::installed();
                                });
                                cx.notify();
                            })).into_any_element()
                    })
            }))
            .into_any_element()
    }

    // -------------------------------------------------- BuzzOS Update

    fn pkg_job(&mut self, what: &'static str, label: &str, done: &'static str, cx: &mut Context<Self>) {
        if self.x.busy.is_some() { return; }
        self.x.busy = Some(label.to_string());
        self.msg = None;
        bg(cx, move || badmin(&["pkg", what], None), move |s, r, _| {
            s.x.busy = None;
            ok_msg(s, r, done);
            s.x.upgrades = upgrades(); s.x.checked = last_check(); s.x.pkgs = sys::installed();
        });
    }

    pub fn updates_page(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh(false);
        let open = self.open.clone();
        let ups = self.x.upgrades.clone();
        let busy = self.x.busy.clone();
        let busy_none = busy.is_none();
        let checked = self.x.checked.map(|t| {
            let secs = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
            if secs < 120 { "hace un momento".to_string() } else if secs < 7200 { format!("hace {} minutos", secs / 60) } else if secs < 172800 { format!("hace {} horas", secs / 3600) } else { format!("hace {} días", secs / 86400) }
        });
        let (icon_col, title) = if busy.is_some() { (theme::accent(), busy.clone().unwrap()) } else if ups.is_empty() { (theme::ok(), "Estás al día".to_string()) } else { (theme::accent(), format!("Hay {} actualizaciones disponibles", ups.len())) };
        let n = ups.len();
        let undo = std::fs::read_to_string("/var/lib/bpm/undo.titulo").ok().map(|t| t.trim().to_string()).filter(|t| t.starts_with("actualización") && self.admin && busy_none);
        div().flex().flex_col().gap_1()
            .child(fluent::page_title(&["BuzzOS Update"]))
            .child(fluent::card().flex_row().items_center().gap_5().px_5().py_5().mb_2()
                .child(div().size(px(64.)).rounded_full().bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph("update", 32.).text_color(icon_col)))
                .child(div().flex().flex_col().flex_1().gap_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_xs().text_color(fluent::text2()).child(match &checked { Some(c) => format!("Última comprobación: {c}"), None => "Todavía no se han buscado actualizaciones".into() })))
                .child(if n > 0 {
                    button("upg-all", "Descargar e instalar todo", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.pkg_job("upgrade", "Descargando e instalando actualizaciones…", "Actualizaciones instaladas", cx); cx.notify(); })).into_any_element()
                } else {
                    button("upd", "Buscar actualizaciones", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.pkg_job("update", "Buscando actualizaciones…", "Búsqueda completada", cx); cx.notify(); })).into_any_element()
                }))
            .when(!self.admin, |d| d.child(fluent::info_bar(fluent::Severity::Info, "Buscar e instalar actualizaciones necesita una cuenta de administrador (grupo wheel).")))
            .when(n > 0, |d| d.child(fluent::section("Actualizaciones disponibles").mt_0())
                .children(ups.into_iter().map(|(name, from, to)| fluent::card().flex_row().items_center().gap_4().px_4().min_h(px(52.))
                    .child(glyph("package", 18.))
                    .child(div().flex_1().text_sm().child(name))
                    .child(div().text_xs().text_color(fluent::text2()).child(format!("{from}  →  {to}"))))))
            .child(fluent::section("Más opciones"))
            .child(link("upd-again", "refresh", "Buscar actualizaciones ahora", Some("Descarga los índices firmados de los repositorios".into()),
                cx.listener(|s, _, _, cx| { s.pkg_job("update", "Buscando actualizaciones…", "Búsqueda completada", cx); cx.notify(); })))
            .when_some(undo, |d, t| d.child(expander(("up", 1), "refresh", "Volver a la versión anterior", Some(format!("Deshace la última {t}").into()), open.contains("undo"),
                cx.listener(|s, _, _, cx| { s.toggle("undo"); cx.notify(); }),
                div().flex().items_center().gap_4()
                    .child(div().flex_1().text_xs().text_color(fluent::text2()).child("Recupera los programas tal como estaban antes, y quita lo que hayas instalado después. Tus documentos y ajustes no se tocan. Si el equipo no arranca, la misma opción está en el menú de arranque."))
                    .child(button("undo-go", "Deshacer ahora", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.pkg_job("rollback", "Deshaciendo la última actualización…", "Hecho: reinicia el equipo para terminar", cx); cx.notify(); }))))))
            .child(expander(("up", 0), "globe", "Repositorios", Some("De dónde descarga BuzzOS sus paquetes (/etc/bpm.conf)".into()), open.contains("repos"),
                cx.listener(|s, _, _, cx| { s.toggle("repos"); cx.notify(); }),
                div().flex().flex_col().gap_2()
                    .children(self.x.repos.iter().map(|(n, u)| div().flex().text_sm().child(div().w(px(160.)).font_weight(FontWeight::SEMIBOLD).child(n.clone())).child(div().text_color(fluent::text2()).child(u.clone()))))
                    .child(div().text_xs().text_color(fluent::text2()).child("Los índices van firmados: solo se aceptan los firmados con una clave de /etc/bpm/keys."))))
            .into_any_element()
    }

    // -------------------------------------------------- desplegables

    pub fn page_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (pos, which) = self.x.menu?;
        use fluent::entry;
        let entries: Vec<fluent::MenuEntry> = match which {
            "res" => self.screen().map(|o| o.modes.iter().enumerate().map(|(i, m)| {
                let key: &'static str = Box::leak(format!("res:{i}").into_boxed_str());
                entry(key, if *m == o.current { "check" } else { "" }, mode_label(m))
            }).collect()).unwrap_or_default(),
            "layout" | "side" => {
                let (list, cur) = if which == "layout" { (&LAYOUTS, self.x.outs.first().map(|o| o.layout.clone())) } else { (&SIDES, self.screen().map(|o| o.side.clone())) };
                list.iter().map(|(k, l)| { let key: &'static str = Box::leak(format!("{which}:{k}").into_boxed_str()); entry(key, if cur.as_deref() == Some(*k) { "check" } else { "" }, *l) }).collect()
            }
            "screen_off" | "sleep" => MINUTES.iter().map(|m| {
                let key: &'static str = Box::leak(format!("{which}:{m}").into_boxed_str());
                let cur = if which == "sleep" { self.x.sleep } else { self.x.screen_off };
                entry(key, if *m == cur { "check" } else { "" }, mins_label(*m))
            }).collect(),
            _ => vec![
                entry("profile:saver", if self.x.profile == "saver" { "check" } else { "" }, "Mejor eficiencia energética"),
                entry("profile:balanced", if self.x.profile == "balanced" { "check" } else { "" }, "Equilibrado"),
                entry("profile:performance", if self.x.profile == "performance" { "check" } else { "" }, "Mejor rendimiento"),
            ],
        };
        let (a, b) = (cx.entity(), cx.entity());
        Some(fluent::context_menu(pos, entries,
            move |k, _, cx| a.update(cx, |s, cx| { s.x.menu = None; s.page_pick(k, cx); cx.notify(); }),
            move |_, cx| b.update(cx, |s, cx| { s.x.menu = None; cx.notify(); })).into_any_element())
    }

    fn page_pick(&mut self, key: &str, cx: &mut Context<Self>) {
        let (k, v) = key.split_once(':').unwrap_or((key, ""));
        match k {
            "layout" => self.set_screen(format!("layout {v}"), cx),
            "side" => if let Some(n) = self.screen().map(|o| o.name.clone()) { self.set_screen(format!("side {n} {v}"), cx); },
            "res" => { if let Some(m) = self.screen().and_then(|o| o.modes.get(v.parse::<usize>().unwrap_or(usize::MAX)).cloned()) { self.set_resolution(m, cx); } }
            "screen_off" => { self.x.screen_off = v.parse().unwrap_or(10); self.save_power(); }
            "sleep" => { self.x.sleep = v.parse().unwrap_or(0); self.save_power(); }
            "profile" => {
                let p = v.to_string();
                self.x.profile = p.clone();
                bg(cx, move || badmin(&["power-profile", &p], None), |s, r, _| ok_msg(s, r, "Modo de energía cambiado"));
            }
            _ => {}
        }
    }

    /// Enlaces de la página Sistema hacia las subpáginas
    pub fn system_links(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let out = self.x.outs.first().map(|o| mode_label(&o.current));
        let (so, _) = power_cfg();
        div().flex().flex_col().gap_1()
            .child(link("to-display", "desktop", "Pantalla", Some(out.map(|o| format!("Resolución {o}, brillo, luz nocturna")).unwrap_or_else(|| "Resolución, brillo, luz nocturna".into())),
                cx.listener(|s, _, _, cx| { s.go(Sec::Display); s.refresh(true); cx.notify(); })))
            .child(link("to-sound", "volume", "Sonido", Some("Volumen, dispositivo de salida, micrófono".into()),
                cx.listener(|s, _, _, cx| { s.go(Sec::Sound); s.refresh(true); cx.notify(); })))
            .child(link("to-power", "power", "Energía", Some(format!("Apagar la pantalla: {}, modo de energía", mins_label(so).to_lowercase())),
                cx.listener(|s, _, _, cx| { s.go(Sec::Power); s.refresh(true); cx.notify(); })))
            .child(link("to-storage", "storage", "Almacenamiento", Some("Espacio en disco, archivos temporales".into()),
                cx.listener(|s, _, _, cx| { s.go(Sec::Storage); s.refresh(true); cx.notify(); })))
            .child(link("to-remote", "link", "Escritorio remoto", Some("Controlar este equipo desde otro, con BuzzOS o Windows".into()),
                cx.listener(|s, _, _, cx| { s.go(Sec::Remote); s.refresh(true); cx.notify(); })))
    }
}

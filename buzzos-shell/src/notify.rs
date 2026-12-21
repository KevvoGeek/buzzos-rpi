//! Notificaciones del sistema: servicio org.freedesktop.Notifications (lo usan Brave, FileZilla y casi cualquier app)
//! y avisos del propio escritorio. El servicio vive en su hilo; el compositor solo lee la lista.
use std::{collections::HashMap, sync::{atomic::{AtomicU64, Ordering::Relaxed}, Mutex, OnceLock}, time::{Duration, Instant}};
use tiny_skia::Pixmap;
use zbus::zvariant::{OwnedValue, Value};

const MAX: usize = 50;
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";

#[derive(Clone)]
pub enum Click { App, Open(String), Run(String), Capture(String) }

#[derive(Clone)]
pub struct Note {
    pub id: u32, pub app: String, pub icon: String, pub title: String, pub body: String,
    /// botones: (clave, texto); la clave «default» es el clic en el aviso
    pub actions: Vec<(String, String)>,
    pub image: Option<Pixmap>, pub click: Click, pub when: chrono::DateTime<chrono::Local>,
    /// hasta cuándo se ve emergente; None: ya solo en el centro de notificaciones
    pub until: Option<Instant>, pub urgent: bool, pub transient: bool, dbus: bool,
}

static NOTES: Mutex<Vec<Note>> = Mutex::new(vec![]);
static GEN: AtomicU64 = AtomicU64::new(0);
static UNREAD: AtomicU64 = AtomicU64::new(0);
static CONN: OnceLock<zbus::blocking::Connection> = OnceLock::new();

pub fn generation() -> u64 { GEN.load(Relaxed) }
pub fn unread() -> u64 { UNREAD.load(Relaxed) }
pub fn all() -> Vec<Note> { NOTES.lock().unwrap().clone() }
pub fn read_all() { if UNREAD.swap(0, Relaxed) > 0 { GEN.fetch_add(1, Relaxed); } }

fn dnd_file() -> Option<std::path::PathBuf> { std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/buzz-shell/no-molestar")) }
pub fn dnd() -> bool { static D: OnceLock<bool> = OnceLock::new(); let first = *D.get_or_init(|| dnd_file().is_some_and(|f| f.exists())); DND.load(Relaxed) != first as u64 }
static DND: AtomicU64 = AtomicU64::new(0); // 1 si se cambió respecto al valor del arranque
pub fn toggle_dnd() {
    let on = !dnd();
    DND.fetch_xor(1, Relaxed); GEN.fetch_add(1, Relaxed);
    if let Some(f) = dnd_file() { if on { let _ = f.parent().map(std::fs::create_dir_all); let _ = std::fs::write(f, ""); } else { let _ = std::fs::remove_file(f); } }
}

fn add(mut n: Note, replaces: u32) -> u32 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if dnd() && !n.urgent { n.until = None; }
    let mut v = NOTES.lock().unwrap();
    let old = v.iter().position(|o| replaces != 0 && o.id == replaces && o.dbus == n.dbus);
    n.id = match old { Some(i) => v.remove(i).id, None => NEXT.fetch_add(1, Relaxed) as u32 };
    let id = n.id;
    if old.is_none() { UNREAD.fetch_add(1, Relaxed); }
    v.push(n);
    let cut = v.len().saturating_sub(MAX);
    v.drain(..cut);
    GEN.fetch_add(1, Relaxed);
    id
}

/// Aviso del propio escritorio
pub fn post(app: &str, icon: &str, title: impl Into<String>, body: impl Into<String>, click: Click, urgent: bool) {
    let image = if let Click::Capture(p) = &click { load_image(p) } else { None };
    add(Note { id: 0, app: app.into(), icon: icon.into(), title: title.into(), body: body.into(), actions: vec![], image, click, when: chrono::Local::now(),
        until: Some(Instant::now() + Duration::from_secs(6)), urgent, transient: false, dbus: false }, 0);
}

/// Pasa los emergentes caducados al centro de notificaciones. `hold`: el que está bajo el puntero no caduca
pub fn tick(hold: Option<u32>) {
    let now = Instant::now();
    let mut gone = vec![];
    let mut v = NOTES.lock().unwrap();
    for n in v.iter_mut() {
        if Some(n.id) == hold { if let Some(u) = n.until.as_mut() { *u = (*u).max(now + Duration::from_secs(2)); } }
        else if n.until.is_some_and(|u| now > u) { n.until = None; GEN.fetch_add(1, Relaxed); if n.transient { gone.push(n.id); } }
    }
    v.retain(|n| !gone.contains(&n.id));
    drop(v);
    for id in gone { closed(id, 1); }
}

/// Quita los emergentes (los deja en el centro)
pub fn hide_popups() { let mut any = false; for n in NOTES.lock().unwrap().iter_mut() { any |= n.until.take().is_some(); } if any { GEN.fetch_add(1, Relaxed); } }

pub fn close(id: u32) { if remove(id) { closed(id, 2); } }
pub fn clear() { let v = std::mem::take(&mut *NOTES.lock().unwrap()); UNREAD.store(0, Relaxed); GEN.fetch_add(1, Relaxed); for n in v { if n.dbus { closed(n.id, 2); } } }

fn remove(id: u32) -> bool {
    let mut v = NOTES.lock().unwrap();
    let Some(i) = v.iter().position(|n| n.id == id) else { return false };
    v.remove(i); GEN.fetch_add(1, Relaxed);
    let left = v.len() as u64; UNREAD.fetch_min(left, Relaxed);
    true
}

fn signal<B: serde::Serialize + zbus::zvariant::DynamicType + Send + 'static>(name: &'static str, body: B) {
    // fuera del hilo del compositor: el bus puede tardar
    if let Some(c) = CONN.get().cloned() { std::thread::spawn(move || { let _ = c.emit_signal(None::<&str>, PATH, IFACE, name, &body); }); }
}
fn closed(id: u32, why: u32) { signal("NotificationClosed", (id, why)); }

/// El usuario pulsa el aviso (clave «default») o uno de sus botones
pub fn invoke(id: u32, key: &str) -> Option<Note> {
    let n = NOTES.lock().unwrap().iter().find(|n| n.id == id).cloned()?;
    if n.dbus && n.actions.iter().any(|a| a.0 == key) { signal("ActionInvoked", (id, key.to_string())); }
    close(id);
    Some(n)
}

/// Texto sencillo: fuera etiquetas de formato y entidades, y con un límite razonable
pub fn plain(s: &str, max: usize) -> String {
    let mut o = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        o.push_str(&rest[..i]);
        let t = &rest[i..];
        let tag = t[1..].trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        match t.find('>') {
            Some(e) if ["b", "i", "u", "a", "img", "br", "p"].contains(&tag.as_str()) => { if tag == "br" || tag == "p" { o.push('\n'); } rest = &t[e + 1..]; }
            _ => { o.push('<'); rest = &t[1..]; }
        }
    }
    o.push_str(rest);
    for (a, b) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&amp;", "&")] { o = o.replace(a, b); }
    o.chars().filter(|c| *c == '\n' || !c.is_control()).take(max).collect::<String>().trim().to_string()
}

fn shrink(p: Pixmap) -> Option<Pixmap> {
    let s = (128.0 / p.width().max(p.height()) as f32).min(1.0);
    let mut o = Pixmap::new((p.width() as f32 * s).max(1.0) as u32, (p.height() as f32 * s).max(1.0) as u32)?;
    o.draw_pixmap(0, 0, p.as_ref(), &tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() }, tiny_skia::Transform::from_scale(s, s), None);
    Some(o)
}
fn load_image(p: &str) -> Option<Pixmap> {
    let p = p.strip_prefix("file://").unwrap_or(p);
    let m = std::fs::metadata(p).ok()?;
    if !p.starts_with('/') || !m.is_file() || m.len() > 32 << 20 { return None; }
    shrink(Pixmap::decode_png(&std::fs::read(p).ok()?).ok()?)
}

/// «image-data»: (ancho, alto, bytes por fila, hay alfa, bits, canales, datos). Viene de otra app: se comprueba todo
fn raw_image(v: &OwnedValue) -> Option<Pixmap> {
    let (w, h, stride, alpha, bits, ch, data): (i32, i32, i32, bool, i32, i32, Vec<u8>) = v.try_clone().ok()?.try_into().ok()?;
    raw(w, h, stride, alpha, bits, ch, &data)
}
pub fn raw(w: i32, h: i32, stride: i32, alpha: bool, bits: i32, ch: i32, data: &[u8]) -> Option<Pixmap> {
    if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) || bits != 8 || ch != if alpha { 4 } else { 3 } || stride < w * ch || stride > 1 << 16 { return None; }
    let (w, h, stride, ch) = (w as usize, h as usize, stride as usize, ch as usize);
    if data.len() < stride * (h - 1) + w * ch { return None; }
    let mut p = Pixmap::new(w as u32, h as u32)?;
    for (i, px) in p.pixels_mut().iter_mut().enumerate() {
        let o = (i / w) * stride + (i % w) * ch;
        *px = tiny_skia::ColorU8::from_rgba(data[o], data[o + 1], data[o + 2], if alpha { data[o + 3] } else { 255 }).premultiply();
    }
    shrink(p)
}

struct Server;
#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(&self, app_name: String, replaces_id: u32, app_icon: String, summary: String, body: String, actions: Vec<String>, hints: HashMap<String, OwnedValue>, expire_timeout: i32) -> u32 {
        let text = |k: &str| hints.get(k).and_then(|v| match &**v { Value::Str(s) => Some(s.to_string()), _ => None });
        let flag = |k: &str| hints.get(k).is_some_and(|v| matches!(&**v, Value::Bool(true)));
        let urgency = hints.get("urgency").and_then(|v| match &**v { Value::U8(u) => Some(*u), _ => None }).unwrap_or(1);
        let image = ["image-data", "image_data", "icon_data"].iter().find_map(|k| hints.get(*k).and_then(raw_image))
            .or_else(|| text("image-path").or_else(|| text("image_path")).and_then(|p| load_image(&p))).or_else(|| load_image(&app_icon));
        let urgent = urgency >= 2;
        let secs = match expire_timeout { _ if urgent && expire_timeout <= 0 => 86_400.0, 0 => 86_400.0, t if t > 0 => (t as f32 / 1000.0).clamp(2.0, 60.0), _ if urgency == 0 => 4.0, _ => 6.0 };
        let acts: Vec<(String, String)> = actions.chunks_exact(2).take(8).map(|c| (c[0].chars().take(200).collect(), plain(&c[1], 40))).collect();
        add(Note { id: 0, app: text("desktop-entry").unwrap_or_else(|| app_name.clone()).chars().take(80).collect(), icon: if app_icon.contains('/') { String::new() } else { app_icon.chars().take(80).collect() },
            title: plain(&summary, 200), body: plain(&body, 1000), actions: acts, image, click: Click::App, when: chrono::Local::now(),
            until: Some(Instant::now() + Duration::from_secs_f32(secs)), urgent, transient: flag("transient"), dbus: true }, replaces_id)
    }
    fn close_notification(&self, id: u32) { if remove(id) { closed(id, 3); } }
    fn get_capabilities(&self) -> Vec<&'static str> { vec!["body", "actions", "icon-static", "persistence"] }
    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) { ("buzz-shell", "BuzzOS", env!("CARGO_PKG_VERSION"), "1.2") }
}

pub fn start() {
    std::thread::spawn(|| {
        let c = zbus::blocking::connection::Builder::session().and_then(|b| b.serve_at(PATH, Server)).and_then(|b| b.name(IFACE)).and_then(|b| b.build());
        match c { Ok(c) => { let _ = CONN.set(c); } Err(e) => tracing::warn!("sin servicio de notificaciones para las apps: {e}") }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texto() {
        assert_eq!(plain("<b>Hola</b> a &lt;todos&gt; &amp; m\u{e1}s", 99), "Hola a <todos> & m\u{e1}s");
        assert_eq!(plain("2 < 3 y x<y", 99), "2 < 3 y x<y");
        assert_eq!(plain("uno<br/>dos\u{7}", 99), "uno\ndos");
        assert_eq!(plain("ááááá", 3), "ááá");
    }
    #[test]
    fn imagen_de_fuera() {
        assert!(raw(2, 2, 8, true, 8, 4, &[255; 16]).is_some());
        assert!(raw(2, 2, 7, false, 8, 3, &[1; 13]).is_some()); // la última fila puede venir sin relleno
        for bad in [raw(2, 2, 8, true, 8, 4, &[0; 15]), raw(0, 2, 8, true, 8, 4, &[0; 16]), raw(i32::MAX, i32::MAX, i32::MAX, true, 8, 4, &[0; 16]), raw(2, 2, 1, true, 8, 4, &[0; 16]), raw(2, 2, 8, true, 16, 4, &[0; 64])] { assert!(bad.is_none()); }
    }
}

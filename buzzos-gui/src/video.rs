//! Motor de vídeo: libmpv descodifica, sincroniza y lleva el sonido; los fotogramas se dibujan en nuestra ventana
use gpui::RenderImage;
use std::{ffi::{c_char, c_int, c_void, CStr, CString}, path::Path, ptr, sync::{atomic::{AtomicBool, Ordering}, Arc, Condvar, Mutex}};

pub const EXTS: &[&str] = &["mp4", "m4v", "mkv", "webm", "avi", "mov", "mpg", "mpeg", "wmv", "flv", "ts", "m2ts", "mts", "ogv", "3gp", "vob", "divx"];
pub const SUBS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub"];
fn has(p: &Path, v: &[&str]) -> bool { p.extension().is_some_and(|e| v.contains(&e.to_string_lossy().to_lowercase().as_str())) }
pub fn is_video(p: &Path) -> bool { has(p, EXTS) }
pub fn is_sub(p: &Path) -> bool { has(p, SUBS) }

type H = *mut c_void;
#[repr(C)] struct Event { id: c_int, error: c_int, user: u64, data: *mut c_void }
#[repr(C)] struct Prop { name: *const c_char, format: c_int, data: *mut c_void }
#[repr(C)] struct EndFile { reason: c_int, error: c_int }
#[repr(C)] #[derive(Clone, Copy)] struct Param { kind: c_int, data: *mut c_void }

struct Api {
    create: unsafe extern "C" fn() -> H, init: unsafe extern "C" fn(H) -> c_int, destroy: unsafe extern "C" fn(H),
    option: unsafe extern "C" fn(H, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(H, u64, *const *const c_char) -> c_int,
    get: unsafe extern "C" fn(H, *const c_char) -> *mut c_char, free: unsafe extern "C" fn(*mut c_void),
    observe: unsafe extern "C" fn(H, u64, *const c_char, c_int) -> c_int, wait: unsafe extern "C" fn(H, f64) -> *mut Event,
    r_create: unsafe extern "C" fn(*mut H, H, *mut Param) -> c_int, r_callback: unsafe extern "C" fn(H, extern "C" fn(*mut c_void), *mut c_void),
    r_update: unsafe extern "C" fn(H) -> u64, r_render: unsafe extern "C" fn(H, *mut Param) -> c_int, r_free: unsafe extern "C" fn(H),
}
fn api() -> Result<&'static Api, String> {
    static A: std::sync::OnceLock<Result<Api, String>> = std::sync::OnceLock::new();
    A.get_or_init(|| unsafe {
        let l = Box::leak(Box::new(libloading::Library::new("libmpv.so.2").map_err(|_| "falta el motor de vídeo: instala el paquete «mpv»")?));
        macro_rules! f { ($n:literal) => { *l.get(concat!($n, "\0").as_bytes()).map_err(|_| "el motor de vídeo instalado no es compatible")? } }
        Ok(Api { create: f!("mpv_create"), init: f!("mpv_initialize"), destroy: f!("mpv_terminate_destroy"), option: f!("mpv_set_option_string"), command: f!("mpv_command_async"), get: f!("mpv_get_property_string"), free: f!("mpv_free"),
            observe: f!("mpv_observe_property"), wait: f!("mpv_wait_event"), r_create: f!("mpv_render_context_create"), r_callback: f!("mpv_render_context_set_update_callback"), r_update: f!("mpv_render_context_update"), r_render: f!("mpv_render_context_render"), r_free: f!("mpv_render_context_free") })
    }).as_ref().map_err(|e| e.clone())
}
fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap() }

#[derive(Clone, Default, Debug, PartialEq)]
pub struct TrackInfo { pub id: String, pub kind: String, pub name: String, pub on: bool }
#[derive(Clone, Default, Debug)]
pub struct Status { pub loaded: bool, pub paused: bool, pub ended: bool, pub pos: f64, pub secs: f64, pub w: u32, pub h: u32, pub speed: f64, pub tracks: Vec<TrackInfo>, pub error: Option<String> }
impl Status { pub fn playing(&self) -> bool { self.loaded && !self.paused && !self.ended } }

/// Lo que comparten la ventana y el hilo que dibuja
#[derive(Default)]
struct Wake { frame: bool, redraw: bool, quit: bool, size: (u32, u32) }
type Shared = Arc<(Mutex<Wake>, Condvar)>;
extern "C" fn on_update(d: *mut c_void) { let s = unsafe { &*(d as *const (Mutex<Wake>, Condvar)) }; s.0.lock().unwrap().frame = true; s.1.notify_one(); }

#[derive(Clone, Copy)] struct Ptr(H);
unsafe impl Send for Ptr {}
impl Ptr { fn get(self) -> H { self.0 } }

pub struct Engine { a: &'static Api, h: H, st: Arc<Mutex<Status>>, wake: Shared, quit: Arc<AtomicBool>, threads: Vec<std::thread::JoinHandle<()>> }

/// El búfer donde dibuja mpv: alineado a 64 bytes para que use el camino rápido
struct Buf { p: *mut u8, l: std::alloc::Layout }
impl Buf { fn new(n: usize) -> Self { let l = std::alloc::Layout::from_size_align(n.max(64), 64).unwrap(); let p = unsafe { std::alloc::alloc_zeroed(l) }; if p.is_null() { std::alloc::handle_alloc_error(l); } Buf { p, l } } }
impl Drop for Buf { fn drop(&mut self) { unsafe { std::alloc::dealloc(self.p, self.l) } } }

impl Engine {
    /// `frame` recibe cada fotograma ya listo (desde otro hilo)
    pub fn new(frame: impl Fn(Arc<RenderImage>) + Send + 'static) -> Result<Self, String> {
        let a = api()?;
        unsafe {
            // mpv se niega a arrancar con otra configuración numérica
            extern "C" { fn setlocale(c: c_int, l: *const c_char) -> *mut c_char; }
            setlocale(1, c"C".as_ptr());
            let h = (a.create)(); if h.is_null() { return Err("no se pudo iniciar el motor de vídeo".into()); }
            for (k, v) in [("config", "no"), ("terminal", "no"), ("vo", "libmpv"), ("ao", "alsa,null"), ("hwdec", "vaapi-copy"), ("idle", "yes"), ("keep-open", "yes"), ("osd-level", "0"), ("input-default-bindings", "no"), ("ytdl", "no"), ("load-scripts", "no"),
                ("sub-auto", "fuzzy"), ("slang", "es,spa"), ("alang", "es,spa"), ("sws-scaler", "bilinear"), ("sws-fast", "yes"), ("demuxer-max-bytes", "80MiB"), ("demuxer-max-back-bytes", "30MiB"), ("audio-client-name", "BuzzOS"), ("autoload-files", "yes"), ("video-rotate", "no")] { (a.option)(h, c(k).as_ptr(), c(v).as_ptr()); }
            if (a.init)(h) < 0 { (a.destroy)(h); return Err("no se pudo iniciar el motor de vídeo".into()); }
            let mut r: H = ptr::null_mut();
            if (a.r_create)(&mut r, h, [Param { kind: 1, data: c"sw".as_ptr() as _ }, Param { kind: 0, data: ptr::null_mut() }].as_mut_ptr()) < 0 { (a.destroy)(h); return Err("no se pudo preparar la imagen".into()); }
            let (st, wake, quit) = (Arc::new(Mutex::new(Status { speed: 1.0, ..Default::default() })), Shared::default(), Arc::new(AtomicBool::new(false)));
            (a.r_callback)(r, on_update, Arc::as_ptr(&wake) as *mut c_void);
            for p in ["pause", "time-pos", "duration", "dwidth", "dheight", "eof-reached", "speed", "aid", "sid", "track-list/count"] { (a.observe)(h, 0, c(p).as_ptr(), 1); }
            let (hp, rp) = (Ptr(h), Ptr(r));
            let t1 = { let (st, quit, wake) = (st.clone(), quit.clone(), wake.clone()); std::thread::spawn(move || events(a, hp, st, quit, wake)) };
            let t2 = { let wake = wake.clone(); std::thread::spawn(move || draw(a, rp, wake, frame)) };
            Ok(Engine { a, h, st, wake, quit, threads: vec![t2, t1] })
        }
    }
    pub fn status(&self) -> Status { self.st.lock().unwrap().clone() }
    /// Orden de mpv; no espera a que termine
    pub fn cmd(&self, args: &[&str]) {
        let v: Vec<CString> = args.iter().map(|s| c(s)).collect();
        let mut p: Vec<*const c_char> = v.iter().map(|s| s.as_ptr()).collect(); p.push(ptr::null());
        unsafe { (self.a.command)(self.h, 0, p.as_ptr()); }
    }
    pub fn set(&self, k: &str, v: &str) { self.cmd(&["set", k, v]); }
    pub fn open(&self, p: &Path, from: f64) {
        use std::os::unix::ffi::OsStrExt;
        *self.st.lock().unwrap() = Status { speed: 1.0, ..Default::default() };
        self.set("speed", "1"); self.set("pause", "no"); self.set("start", &format!("{from}"));
        // el nombre puede no ser UTF-8
        let f = CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
        unsafe { (self.a.command)(self.h, 0, [c"loadfile".as_ptr(), f.as_ptr(), ptr::null()].as_ptr()); }
    }
    /// Vídeo de internet: dirección, pista de sonido aparte (si la hay) y con qué nombre se pide
    pub fn open_url(&self, url: &str, audio: Option<&str>, agent: Option<&str>, from: f64) {
        self.cmd(&["change-list", "audio-files", "clr", ""]); if let Some(a) = audio { self.cmd(&["change-list", "audio-files", "append", a]); }
        self.set("user-agent", agent.unwrap_or("BuzzOS-TV/0.1"));
        self.open(Path::new(url), from);
    }
    /// Tamaño en píxeles con el que se va a ver
    pub fn size(&self, w: u32, h: u32) { let mut s = self.wake.0.lock().unwrap(); if s.size != (w, h) { s.size = (w, h); s.redraw = true; self.wake.1.notify_one(); } }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // primero el que dibuja (libera su contexto), después mpv
        self.wake.0.lock().unwrap().quit = true; self.wake.1.notify_one();
        let t = std::mem::take(&mut self.threads); let mut t = t.into_iter();
        if let Some(d) = t.next() { let _ = d.join(); }
        self.quit.store(true, Ordering::SeqCst);
        if let Some(e) = t.next() { let _ = e.join(); }
        unsafe { (self.a.destroy)(self.h) }
    }
}

fn draw(a: &'static Api, r: Ptr, wake: Shared, frame: impl Fn(Arc<RenderImage>)) {
    let r = r.get();
    let mut buf = Buf::new(64);
    loop {
        let (new, redraw, (w, h)) = {
            let mut s = wake.0.lock().unwrap();
            while !s.frame && !s.redraw && !s.quit { s = wake.1.wait(s).unwrap(); }
            if s.quit { break; }
            (std::mem::take(&mut s.frame), std::mem::take(&mut s.redraw), s.size)
        };
        unsafe {
            let up = new && (a.r_update)(r) & 1 != 0;
            if !up && !redraw { continue; }
            // sin tamaño aún, se dibuja algo mínimo: si nadie recoge los fotogramas, mpv se para
            let (w, h) = (w.clamp(2, 8192), h.clamp(2, 8192));
            let mut stride = (w as usize * 4).next_multiple_of(64);
            if buf.l.size() < stride * h as usize { buf = Buf::new(stride * h as usize); }
            let mut size = [w as c_int, h as c_int];
            let n = (a.r_render)(r, [Param { kind: 17, data: size.as_mut_ptr() as _ }, Param { kind: 18, data: c"bgr0".as_ptr() as _ }, Param { kind: 19, data: &mut stride as *mut usize as _ }, Param { kind: 20, data: buf.p as _ }, Param { kind: 0, data: ptr::null_mut() }].as_mut_ptr());
            if n < 0 || w < 8 { continue; }
            let src = std::slice::from_raw_parts(buf.p, stride * h as usize);
            // el cuarto byte viene con basura: opaco. Fila a fila y sin saltos, para que el compilador lo haga de 4 en 4 píxeles
            let mut out = vec![0u8; w as usize * h as usize * 4];
            for (o, row) in out.chunks_exact_mut(w as usize * 4).zip(src.chunks_exact(stride)) {
                for (o, p) in o.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<4>().0) { *o = (u32::from_le_bytes(*p) | 0xff00_0000).to_le_bytes(); }
            }
            if let Some(m) = image::RgbaImage::from_raw(w, h, out) { frame(Arc::new(RenderImage::new(vec![image::Frame::new(m)]))); }
        }
    }
    unsafe { (a.r_free)(r) }
}

fn events(a: &'static Api, h: Ptr, st: Arc<Mutex<Status>>, quit: Arc<AtomicBool>, wake: Shared) {
    let h = h.get();
    let get = |k: &str| unsafe { let p = (a.get)(h, c(k).as_ptr()); if p.is_null() { None } else { let s = CStr::from_ptr(p).to_string_lossy().into_owned(); (a.free)(p as _); Some(s) } };
    // mpv solo avisa de lo que cambia: si el vídeo nuevo mide o dura lo mismo que el anterior, no dice nada
    let refresh = || {
        let g = |k: &str| get(k).and_then(|v| v.parse::<f64>().ok());
        let (w, hh, d, p, pause, end) = (g("dwidth"), g("dheight"), g("duration"), g("time-pos"), get("pause"), get("eof-reached"));
        let mut s = st.lock().unwrap();
        if let (Some(w), Some(h)) = (w, hh) { s.w = w as u32; s.h = h as u32; }
        if let Some(d) = d { s.secs = d; } if let Some(p) = p { s.pos = p; }
        s.paused = pause.as_deref() == Some("yes"); s.ended = end.as_deref() == Some("yes");
    };
    while !quit.load(Ordering::SeqCst) {
        let e = unsafe { &*(a.wait)(h, 0.1) };
        match e.id {
            // archivo nuevo, pistas o elección de pista
            8 => {
                // vídeos de móvil: mpv deja el giro a quien dibuja, y dibujando en memoria no lo hace nadie
                let n: usize = get("track-list/count").and_then(|v| v.parse().ok()).unwrap_or(0);
                let turn = (0..n.min(100)).find(|i| get(&format!("track-list/{i}/type")).as_deref() == Some("video")).and_then(|i| get(&format!("track-list/{i}/demux-rotation"))).unwrap_or_default();
                let vf = match turn.as_str() { "90" => "lavfi=[transpose=clock]", "180" => "lavfi=[hflip,vflip]", "270" => "lavfi=[transpose=cclock]", _ => "" };
                let v = [c("vf"), c("set"), c(vf)];
                unsafe { (a.command)(h, 0, [v[0].as_ptr(), v[1].as_ptr(), v[2].as_ptr(), ptr::null()].as_ptr()); }
                st.lock().unwrap().loaded = true; refresh(); wake.0.lock().unwrap().redraw = true; wake.1.notify_one(); }
            17 | 21 => refresh(),
            7 => {
                let f = unsafe { &*(e.data as *const EndFile) };
                let mut s = st.lock().unwrap();
                if f.reason == 4 { s.loaded = false; s.error = Some(match f.error { -13 => "no se puede leer el archivo", -15 => "no se pudo mostrar la imagen", -16 | -17 => "no es un vídeo, o está dañado", _ => "el archivo está dañado" }.into()); }
            }
            22 => {
                let p = unsafe { &*(e.data as *const Prop) };
                let name = unsafe { CStr::from_ptr(p.name) }.to_string_lossy();
                let v = if p.format == 1 { unsafe { CStr::from_ptr(*(p.data as *const *const c_char)) }.to_string_lossy().into_owned() } else { String::new() };
                let n: f64 = v.parse().unwrap_or(0.0);
                if matches!(&*name, "aid" | "sid" | "track-list/count") {
                    let count: usize = get("track-list/count").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let t = (0..count.min(100)).filter_map(|i| {
                        let g = |k: &str| get(&format!("track-list/{i}/{k}")).unwrap_or_default();
                        let (id, kind) = (g("id"), g("type")); if kind != "audio" && kind != "sub" { return None; }
                        let (lang, title) = (language(&g("lang")), g("title"));
                        let name = match (lang.is_empty(), title.is_empty()) { (true, true) => format!("Pista {id}"), (false, true) => lang, (true, false) => title, _ => format!("{lang} · {title}") };
                        Some(TrackInfo { on: g("selected") == "yes", id, kind, name })
                    }).collect();
                    st.lock().unwrap().tracks = t; continue;
                }
                let mut s = st.lock().unwrap();
                match &*name { "pause" => s.paused = v == "yes", "time-pos" => if !v.is_empty() { s.pos = n }, "duration" => s.secs = n, "dwidth" => s.w = n as u32, "dheight" => s.h = n as u32, "eof-reached" => s.ended = v == "yes", "speed" => s.speed = n, _ => {} }
            }
            _ => {}
        }
    }
}

fn language(l: &str) -> String {
    match l.split('-').next().unwrap_or("") { "es" | "spa" => "Español", "en" | "eng" => "Inglés", "fr" | "fre" | "fra" => "Francés", "de" | "ger" | "deu" => "Alemán", "it" | "ita" => "Italiano", "pt" | "por" => "Portugués", "ja" | "jpn" => "Japonés", "ca" | "cat" => "Catalán", "gl" | "glg" => "Gallego", "eu" | "eus" | "baq" => "Euskera", "ru" | "rus" => "Ruso", "zh" | "chi" | "zho" => "Chino", "ko" | "kor" => "Coreano", "und" => "", l => l }.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Necesita libmpv: se lanza dentro de BuzzOS con BUZZ_VIDEO=archivo
    #[test]
    fn motor() {
        let Some(f) = std::env::var_os("BUZZ_VIDEO") else { return };
        let n = Arc::new(Mutex::new((0usize, (0, 0), 0u8)));
        let m = n.clone();
        let e = Engine::new(move |i| { let s = i.size(0); let b = i.as_bytes(0).unwrap(); let mut m = m.lock().unwrap(); m.0 += 1; m.1 = (s.width.0, s.height.0); m.2 = b[3]; }).unwrap();
        e.size(960, 540); e.open(Path::new(&f), 2.0);
        std::thread::sleep(std::time::Duration::from_secs(5));
        let s = e.status(); let g = *n.lock().unwrap(); println!("{s:?} {g:?}");
        assert!(s.loaded && s.pos > 4.0 && s.w > 0 && g.0 > 60 && g.1 == (960, 540) && g.2 == 255);
        e.cmd(&["set", "pause", "yes"]); std::thread::sleep(std::time::Duration::from_millis(500)); e.size(480, 270); std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(n.lock().unwrap().1, (480, 270), "en pausa también se redibuja");
        e.open(Path::new("/etc/passwd"), 0.0); std::thread::sleep(std::time::Duration::from_secs(1)); assert!(e.status().error.is_some());
        drop(e);
    }
    /// Fotogramas por segundo y procesador en Full HD
    #[test]
    fn ritmo() {
        let Some(f) = std::env::var_os("BUZZ_VIDEO") else { return };
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let m = n.clone();
        let e = Engine::new(move |_| { m.fetch_add(1, Ordering::Relaxed); }).unwrap();
        e.size(1920, 1080); e.open(Path::new(&f), 0.0); std::thread::sleep(std::time::Duration::from_secs(2));
        let cpu = || { let s = std::fs::read_to_string("/proc/self/stat").unwrap(); let v: Vec<u64> = s.rsplit(')').next().unwrap().split_whitespace().skip(11).take(2).map(|x| x.parse().unwrap()).collect(); v[0] + v[1] };
        let (a, c0) = (n.load(Ordering::Relaxed), cpu()); std::thread::sleep(std::time::Duration::from_secs(6));
        println!("{:.1} fotogramas/s, {} % de un núcleo", (n.load(Ordering::Relaxed) - a) as f64 / 6.0, (cpu() - c0) / 6);
    }
    /// De un vídeo a otro en la misma ventana: ninguno puede quedarse en negro
    #[test]
    fn cadena() {
        let Some(d) = std::env::var_os("BUZZ_VIDEOS") else { return };
        let mut v: Vec<_> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()).collect(); v.sort();
        let n = Arc::new(Mutex::new((0usize, (0, 0), 0u64))); let m = n.clone();
        let last = Arc::new(Mutex::new(None)); let l = last.clone();
        let e = Engine::new(move |i| { *l.lock().unwrap() = Some(i.clone()); let s = i.size(0); let b = i.as_bytes(0).unwrap(); let mut m = m.lock().unwrap(); m.0 += 1; m.1 = (s.width.0, s.height.0); m.2 = b.as_chunks::<4>().0.iter().map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64).sum::<u64>() / (b.len() as u64 / 4); }).unwrap();
        let mut bad = vec![];
        for f in &v {
            e.open(f, 0.0); n.lock().unwrap().0 = 0;
            for _ in 0..12 { std::thread::sleep(std::time::Duration::from_millis(200)); let s = e.status(); if s.w > 0 { e.size(s.w, s.h); } }
            let (s, g) = (e.status(), *n.lock().unwrap()); println!("{f:?} {s:?} fotogramas {} tamaño {:?} brillo {}", g.0, g.1, g.2);
            if let Some(i) = last.lock().unwrap().take() { let s = i.size(0); let mut b = i.as_bytes(0).unwrap().to_vec(); for p in b.as_chunks_mut::<4>().0 { p.swap(0, 2); } let _ = image::RgbaImage::from_raw(s.width.0 as u32, s.height.0 as u32, b).unwrap().save(format!("/salida-{}.png", bad.len() + v.iter().position(|x| x == f).unwrap())); }
            if g.0 < 20 || g.2 < 30 || g.1 != (s.w as i32, s.h as i32) || s.w == 0 { bad.push(f.clone()); }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }
}

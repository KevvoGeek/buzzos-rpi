//! Motor del reproductor: descodifica en Rust (symphonia) y suena por ALSA, en su propio hilo.
//! La interfaz manda órdenes y consulta el estado; la canción siguiente se prepara antes para que no haya hueco.
use std::{
    ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU32, Ordering::Relaxed}, mpsc, Arc, Mutex},
    time::{Duration, Instant},
};
use symphonia::core::{
    codecs::{audio::{AudioDecoder, AudioDecoderOptions}, registry::CodecRegistry},
    common::Tier,
    errors::Error,
    formats::{probe::Hint, FormatReader, SeekMode, SeekTo, TrackType},
    io::MediaSourceStream,
    units::{Time, TimeBase},
};

pub const EXTS: [&str; 15] = ["mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wav", "aif", "aiff", "mka", "weba", "caf", "mp2"];
pub fn is_audio(p: &Path) -> bool { p.extension().is_some_and(|e| EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())) }

// ------------------------------------------------------------ descodificar

fn codecs() -> &'static CodecRegistry {
    static R: std::sync::OnceLock<CodecRegistry> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let mut r = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut r);
        r.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        r
    })
}

pub struct Reader { fmt: Box<dyn FormatReader>, dec: Box<dyn AudioDecoder>, track: u32, base: Option<TimeBase>, pub secs: f64, pub rate: u32, buf: Vec<f32>, skip_to: Option<f64> }

impl Reader {
    pub fn open(p: &Path) -> Result<Self, String> {
        let f = std::fs::File::open(p).map_err(|e| match e.kind() { std::io::ErrorKind::NotFound => "el archivo ya no está".to_string(), std::io::ErrorKind::PermissionDenied => "no tienes permiso para leerlo".into(), _ => e.to_string() })?;
        let mut hint = Hint::new();
        if let Some(e) = p.extension() { hint.with_extension(&e.to_string_lossy().to_lowercase()); }
        let bad = |_| "el formato no se reconoce o el archivo está dañado".to_string();
        let fmt = symphonia::default::get_probe().probe(&hint, MediaSourceStream::new(Box::new(f), Default::default()), Default::default(), Default::default()).map_err(bad)?;
        let t = fmt.default_track(TrackType::Audio).ok_or("no tiene sonido")?;
        let par = t.codec_params.as_ref().and_then(|c| c.audio()).ok_or("no tiene sonido")?.clone();
        let base = t.time_base.or_else(|| par.sample_rate.and_then(TimeBase::try_from_recip));
        let secs = match (base, t.duration, t.num_frames, par.sample_rate) {
            (Some(b), Some(d), _, _) => b.calc_duration_saturating(d).as_secs_f64(),
            (_, _, Some(n), Some(r)) if r > 0 => n as f64 / r as f64,
            // Matroska y WebM solo la dan para el archivo entero
            _ => { let m = fmt.media_info(); match (m.time_base, m.duration) { (Some(b), Some(d)) => b.calc_duration_saturating(d).as_secs_f64(), _ => 0.0 } }
        };
        let track = t.id;
        let dec = codecs().make_audio_decoder(&par, &AudioDecoderOptions::default()).map_err(|_| "ese tipo de sonido no se admite".to_string())?;
        Ok(Reader { fmt, dec, track, base, secs, rate: par.sample_rate.unwrap_or(48000), buf: vec![], skip_to: None })
    }

    /// Siguiente trozo en estéreo: segundo en que empieza y muestras. None al terminar
    pub fn next(&mut self, out: &mut Vec<f32>) -> Option<f64> {
        let mut bad = 0;
        loop {
            let pk = match self.fmt.next_packet() { Ok(Some(p)) => p, _ => return None };
            if pk.track_id != self.track { continue; }
            let mut at = self.base.map(|b| b.calc_time_saturating(pk.pts).as_secs_f64()).unwrap_or(0.0).max(0.0);
            let n = match self.dec.decode(&pk) {
                Ok(b) => { self.rate = b.spec().rate().max(1); let n = b.spec().channels().count().max(1); b.copy_to_vec_interleaved(&mut self.buf); n }
                Err(Error::DecodeError(_) | Error::IoError(_)) => { bad += 1; if bad > 500 { return None; } continue; }
                Err(_) => return None,
            };
            let mut s = &self.buf[..];
            // al saltar, el paquete puede empezar antes del punto pedido
            if let Some(to) = self.skip_to {
                let drop = (((to - at) * self.rate as f64).max(0.0) as usize) * n;
                if drop >= s.len() { continue; }
                s = &s[drop..]; at += (drop / n) as f64 / self.rate as f64; self.skip_to = None;
            }
            if s.is_empty() { continue; }
            out.clear();
            stereo(s, n, out);
            return Some(at);
        }
    }

    pub fn seek(&mut self, to: f64) -> bool {
        let to = to.max(0.0);
        // un poco antes, y se descarta: los primeros trozos tras un salto salen sucios (MP3 y Opus dependen de lo anterior)
        let Some(time) = Time::try_from_secs_f64((to - 0.12).max(0.0)) else { return false };
        let ok = self.fmt.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) }).is_ok();
        self.dec.reset();
        if ok { self.skip_to = Some(to); }
        ok
    }
}

fn stereo(s: &[f32], n: usize, out: &mut Vec<f32>) {
    match n {
        1 => for &x in s { out.extend([x, x]); },
        2 => out.extend_from_slice(s),
        // 5.1 y similares: frontales, central y traseros; el de graves se descarta
        _ => for f in s.chunks_exact(n) {
            let c = if n == 3 || n >= 5 { f[2] * 0.7 } else { 0.0 };
            let (i, has) = if n >= 6 { (4, true) } else if n == 5 { (3, true) } else { (2, n == 4) };
            let (bl, br) = if has { (f[i] * 0.5, f[i + 1] * 0.5) } else { (0.0, 0.0) };
            out.extend([(f[0] + c + bl) * 0.6, (f[1] + c + br) * 0.6]);
        },
    }
}

// ------------------------------------------------------------ ALSA (cargada al usarla)

type Pcm = *mut c_void;
struct Alsa {
    open: unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int,
    params: unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int,
    writei: unsafe extern "C" fn(Pcm, *const c_void, c_ulong) -> c_long,
    recover: unsafe extern "C" fn(Pcm, c_int, c_int) -> c_int,
    delay: unsafe extern "C" fn(Pcm, *mut c_long) -> c_int,
    drop: unsafe extern "C" fn(Pcm) -> c_int,
    drain: unsafe extern "C" fn(Pcm) -> c_int,
    close: unsafe extern "C" fn(Pcm) -> c_int,
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    refresh: unsafe extern "C" fn() -> c_int,
}
fn alsa() -> Option<&'static Alsa> {
    static A: std::sync::OnceLock<Option<Alsa>> = std::sync::OnceLock::new();
    A.get_or_init(|| unsafe {
        let l = Box::leak(Box::new(libloading::Library::new("libasound.so.2").ok()?));
        macro_rules! f { ($n:literal) => { *l.get(concat!($n, "\0").as_bytes()).ok()? } }
        Some(Alsa { open: f!("snd_pcm_open"), params: f!("snd_pcm_set_params"), writei: f!("snd_pcm_writei"), recover: f!("snd_pcm_recover"), delay: f!("snd_pcm_delay"),
            drop: f!("snd_pcm_drop"), drain: f!("snd_pcm_drain"), close: f!("snd_pcm_close"), strerror: f!("snd_strerror"), refresh: f!("snd_config_update_free_global") })
    }).as_ref()
}

struct Out { a: &'static Alsa, pcm: Pcm, rate: u32, buf: Vec<i32> }
impl Out {
    fn open(rate: u32) -> Result<Self, String> {
        let a = alsa().ok_or("falta la biblioteca de sonido (alsa-lib)")?;
        unsafe {
            // la salida elegida en Configuración puede haber cambiado
            (a.refresh)();
            let mut pcm: Pcm = std::ptr::null_mut();
            let mut r = (a.open)(&mut pcm, c"default".as_ptr(), 0, 0);
            if r >= 0 {
                // S32_LE, entrelazado, estéreo; ALSA convierte si la tarjeta usa otra cosa
                r = (a.params)(pcm, 10, 3, 2, rate, 1, 150_000);
                if r >= 0 { return Ok(Out { a, pcm, rate, buf: vec![] }); }
                (a.close)(pcm);
            }
            Err(if r == -16 { "otro programa tiene ocupada la salida de sonido".into() } else { format!("no se pudo abrir la salida de sonido ({})", CStr::from_ptr((a.strerror)(r)).to_string_lossy()) })
        }
    }
    fn write(&mut self, s: &[f32], vol: f32) -> Result<(), String> {
        self.buf.clear();
        self.buf.extend(s.iter().map(|x| ((x * vol).clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32));
        let mut at = 0;
        while at < self.buf.len() {
            let n = unsafe { (self.a.writei)(self.pcm, self.buf[at..].as_ptr().cast(), ((self.buf.len() - at) / 2) as c_ulong) };
            if n < 0 {
                let r = unsafe { (self.a.recover)(self.pcm, n as c_int, 1) };
                if r < 0 { return Err("se perdió la salida de sonido".into()); }
            } else { at += n as usize * 2; }
        }
        Ok(())
    }
    /// Segundos escritos que todavía no han sonado
    fn pending(&self) -> f64 { let mut d: c_long = 0; if unsafe { (self.a.delay)(self.pcm, &mut d) } < 0 { 0.0 } else { d.max(0) as f64 / self.rate as f64 } }
    fn drain(&mut self) { unsafe { (self.a.drain)(self.pcm); } }
}
impl Drop for Out { fn drop(&mut self) { unsafe { (self.a.drop)(self.pcm); (self.a.close)(self.pcm); } } }

// ------------------------------------------------------------ motor

enum Cmd { Play(PathBuf), Pause(bool), Seek(f64), Stop }

#[derive(Clone, Default)]
pub struct Status {
    pub path: Option<PathBuf>, pub playing: bool, pub pos: f64, pub secs: f64,
    /// sube cada vez que el motor pasa solo a la siguiente
    pub advanced: u64,
    /// terminó y no había siguiente
    pub ended: bool,
    pub error: Option<String>,
}

pub struct Player { tx: mpsc::Sender<Cmd>, st: Arc<Mutex<Status>>, next: Arc<Mutex<Option<PathBuf>>>, vol: Arc<AtomicU32> }

impl Player {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let p = Player { tx, st: Default::default(), next: Default::default(), vol: Arc::new(AtomicU32::new(1f32.to_bits())) };
        let (st, next, vol) = (p.st.clone(), p.next.clone(), p.vol.clone());
        std::thread::spawn(move || engine(rx, st, next, vol));
        p
    }
    pub fn status(&self) -> Status { self.st.lock().unwrap().clone() }
    pub fn play(&self, p: &Path) {
        { let mut s = self.st.lock().unwrap(); s.path = Some(p.into()); s.playing = true; s.pos = 0.0; s.ended = false; s.error = None; }
        let _ = self.tx.send(Cmd::Play(p.into()));
    }
    pub fn pause(&self, on: bool) { self.st.lock().unwrap().playing = !on; let _ = self.tx.send(Cmd::Pause(on)); }
    pub fn seek(&self, to: f64) { self.st.lock().unwrap().pos = to; let _ = self.tx.send(Cmd::Seek(to)); }
    pub fn stop(&self) { let _ = self.tx.send(Cmd::Stop); }
    pub fn set_next(&self, p: Option<PathBuf>) { *self.next.lock().unwrap() = p; }
    /// 0..1; la curva es cuadrática, que es como se percibe el volumen
    pub fn volume(&self, v: f32) { let v = v.clamp(0.0, 1.0); self.vol.store((v * v).to_bits(), Relaxed); }
}

fn engine(rx: mpsc::Receiver<Cmd>, st: Arc<Mutex<Status>>, next: Arc<Mutex<Option<PathBuf>>>, vol: Arc<AtomicU32>) {
    let mut rd: Option<Reader> = None;
    let mut out: Option<Out> = None;
    let mut playing = false;
    let mut buf: Vec<f32> = vec![];
    // cambio de canción ya descodificado que aún no ha empezado a oírse
    let mut swap: Option<(Instant, PathBuf, f64)> = None;
    let fail = |e: String| { let mut s = st.lock().unwrap(); s.error = Some(e); s.playing = false; };
    loop {
        let first = if playing { rx.try_recv().ok() } else { match rx.recv() { Ok(c) => Some(c), Err(_) => return } };
        // al arrastrar la barra llegan muchos saltos: solo cuenta el último
        let mut cmds: Vec<Cmd> = first.into_iter().collect();
        while let Ok(c) = rx.try_recv() { if matches!((&c, cmds.last()), (Cmd::Seek(_), Some(Cmd::Seek(_)))) { cmds.pop(); } cmds.push(c); }
        for c in cmds {
            match c {
                Cmd::Play(p) => {
                    out = None; swap = None;
                    match Reader::open(&p) {
                        Ok(r) => { let mut s = st.lock().unwrap(); s.secs = r.secs; s.path = Some(p); s.playing = true; s.error = None; drop(s); rd = Some(r); playing = true; }
                        Err(e) => { rd = None; playing = false; fail(e); }
                    }
                }
                Cmd::Pause(on) => {
                    if on { out = None; playing = false; if let (Some((_, p, secs)), mut s) = (swap.take(), st.lock().unwrap()) { s.path = Some(p); s.secs = secs; s.pos = 0.0; s.advanced += 1; } }
                    else if let Some(r) = rd.as_mut() { let pos = st.lock().unwrap().pos; r.seek(pos); playing = true; }
                    else { st.lock().unwrap().playing = false; }
                }
                Cmd::Seek(to) => if let Some(r) = rd.as_mut() {
                    if let Some((_, p, secs)) = swap.take() { let mut s = st.lock().unwrap(); s.path = Some(p); s.secs = secs; s.advanced += 1; }
                    out = None; r.seek(to); st.lock().unwrap().pos = to;
                },
                Cmd::Stop => { out = None; rd = None; playing = false; swap = None; *st.lock().unwrap() = Status::default(); }
            }
        }
        if !playing { continue; }
        let Some(r) = rd.as_mut() else { playing = false; continue };
        match r.next(&mut buf) {
            Some(at) => {
                if out.as_ref().is_some_and(|o| o.rate != r.rate) { if let Some(o) = out.as_mut() { o.drain(); } out = None; }
                if out.is_none() { match Out::open(r.rate) { Ok(o) => out = Some(o), Err(e) => { playing = false; fail(e); continue; } } }
                let o = out.as_mut().unwrap();
                let mut gone = None;
                // en trozos pequeños, para que el volumen y la pausa respondan enseguida
                for (i, c) in buf.chunks(4096).enumerate() {
                    if let Err(e) = o.write(c, f32::from_bits(vol.load(Relaxed))) { gone = Some(e); break; }
                    let pos = at + ((i * 2048 + c.len() / 2) as f64) / o.rate as f64 - o.pending();
                    let mut s = st.lock().unwrap();
                    if let Some((t, ..)) = &swap { if Instant::now() >= *t { let (_, p, secs) = swap.take().unwrap(); s.path = Some(p); s.secs = secs; s.advanced += 1; } }
                    if swap.is_none() { s.pos = pos.max(0.0); }
                }
                if let Some(e) = gone {
                    // se desenchufó o cambió la tarjeta: se prueba una vez con la que haya ahora
                    out = None; std::thread::sleep(Duration::from_millis(400));
                    match Out::open(r.rate) { Ok(o) => out = Some(o), Err(_) => { playing = false; fail(e); } }
                }
            }
            None => {
                let n = next.lock().unwrap().take();
                match n.map(|p| (Reader::open(&p), p)) {
                    Some((Ok(nr), p)) => {
                        let wait = out.as_ref().map(|o| o.pending()).unwrap_or(0.0);
                        swap = Some((Instant::now() + Duration::from_secs_f64(wait.min(1.0)), p, nr.secs));
                        rd = Some(nr);
                    }
                    other => {
                        if let Some(o) = out.as_mut() { o.drain(); }
                        out = None; rd = None; playing = false;
                        let mut s = st.lock().unwrap();
                        s.playing = false; s.ended = true;
                        // la siguiente no se puede leer: que decida la interfaz
                        if let Some((Err(e), p)) = other { s.path = Some(p); s.error = Some(e); s.advanced += 1; }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------ etiquetas

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Tags { pub title: String, pub artist: String, pub album: String, pub track: u32, pub disc: u32, pub secs: f64 }

pub fn tags(p: &Path) -> Tags {
    use lofty::{file::{AudioFile, TaggedFileExt}, tag::Accessor};
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut t = Tags { title: stem, ..Default::default() };
    if let Ok(f) = lofty::read_from_path(p) {
        t.secs = f.properties().duration().as_secs_f64();
        if let Some(g) = f.primary_tag().or_else(|| f.first_tag()) {
            let s = |x: Option<std::borrow::Cow<str>>| x.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
            if let Some(x) = s(g.title()) { t.title = x; }
            t.artist = s(g.artist()).unwrap_or_default(); t.album = s(g.album()).unwrap_or_default();
            t.track = g.track().unwrap_or(0); t.disc = g.disk().unwrap_or(0);
        }
    }
    if t.secs <= 0.0 { if let Ok(r) = Reader::open(p) { t.secs = r.secs; } }
    t
}

/// Carátula: la del archivo o, si no tiene, cover/folder/front en su carpeta
pub fn cover(p: &Path) -> Option<Vec<u8>> {
    use lofty::{file::TaggedFileExt, picture::PictureType};
    if let Ok(f) = lofty::read_from_path(p) {
        let pics: Vec<_> = f.tags().iter().flat_map(|t| t.pictures()).collect();
        if let Some(x) = pics.iter().find(|x| x.pic_type() == PictureType::CoverFront).or(pics.first()) { return Some(x.data().to_vec()); }
    }
    let mut v: Vec<_> = std::fs::read_dir(p.parent()?).ok()?.flatten().map(|e| e.path()).filter(|q| {
        let n = q.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        ["cover", "folder", "front", "portada", "album"].contains(&n.as_str()) && crate::pic::is_image(q)
    }).collect();
    v.sort();
    std::fs::read(v.first()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Frecuencia por cruces por cero
    fn freq(s: &[f32], rate: u32) -> f64 { let l: Vec<f32> = s.chunks(2).map(|c| c[0]).collect(); l.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 * rate as f64 / l.len() as f64 }
    #[test]
    fn formatos() {
        if !std::process::Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) { return; }
        let d = std::env::temp_dir().join(format!("buzz-audio-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        // 3 s a 440 Hz y 3 s a 880 Hz
        for (n, args) in [("a.mp3", "-c:a libmp3lame"), ("b.flac", "-c:a flac"), ("c.ogg", "-c:a libvorbis"), ("d.opus", "-c:a libopus"), ("e.m4a", "-c:a aac"), ("f.wav", "-c:a pcm_s16le"), ("g.mp3", "-c:a libmp3lame -ac 1 -ar 22050"), ("h.flac", "-c:a flac -ac 6"), ("i.weba", "-c:a libopus -f webm"), ("j.aiff", "")] {
            let p = d.join(n);
            let o = std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=440:d=3:r=44100,volume=3", "-f", "lavfi", "-i", "sine=880:d=3:r=44100,volume=3", "-filter_complex", "[0][1]concat=v=0:a=1,aformat=channel_layouts=stereo", "-metadata", "title=Canción ñ", "-metadata", "artist=Grupo", "-metadata", "album=Disco", "-metadata", "track=7"]).args(args.split_whitespace()).arg(&p).output().unwrap();
            assert!(o.status.success(), "{n}: {}", String::from_utf8_lossy(&o.stderr));
            let mut r = Reader::open(&p).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert!((r.secs - 6.0).abs() < 0.2, "{n}: dura {}", r.secs);
            let (mut b, mut all) = (vec![], vec![]);
            while r.next(&mut b).is_some() { all.extend_from_slice(&b); }
            let rate = r.rate; let k = rate as usize * 2;
            assert!((all.len() as f64 / k as f64 - 6.0).abs() < 0.2, "{n}: {} s", all.len() as f64 / k as f64);
            assert!((freq(&all[k..2 * k], rate) - 440.0).abs() < 4.0 && (freq(&all[4 * k..5 * k], rate) - 880.0).abs() < 6.0, "{n}: {} {}", freq(&all[k..2 * k], rate), freq(&all[4 * k..5 * k], rate));
            // saltar: cae donde toca, hacia delante y hacia atrás
            let mut r = Reader::open(&p).unwrap();
            for (to, hz) in [(4.0, 880.0), (1.0, 440.0)] {
                assert!(r.seek(to), "{n}: no salta");
                let (at, mut v) = (r.next(&mut b).unwrap(), b.clone());
                while v.len() < k / 2 { r.next(&mut b).unwrap(); v.extend_from_slice(&b); }
                assert!((at - to).abs() < 0.06 && (freq(&v, r.rate) - hz).abs() < 9.0, "{n}: pedí {to}, dio {at} a {} Hz", freq(&v, r.rate));
            }
            let t = tags(&p);
            assert!((t.secs - 6.0).abs() < 0.2, "{n}: {t:?}");
            if !["f.wav", "i.weba", "j.aiff"].contains(&n) { assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str(), t.track), ("Canción ñ", "Grupo", "Disco", 7), "{n}"); }
        }
        std::fs::write(d.join("z.mp3"), b"esto no es musica").unwrap();
        assert!(Reader::open(&d.join("z.mp3")).is_err() && Reader::open(&d.join("no.mp3")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

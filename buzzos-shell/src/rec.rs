//! Grabar la pantalla: Win+Alt+R (toda, al momento), Win+Mayús+R (elegir zona) o desde Recortes. Se para con Win+Alt+R o en la barra de tareas.
//! El compositor lee cada fotograma que cambia y ffmpeg lo comprime a H.264; si el equipo no llega, se saltan fotogramas en vez de frenar el escritorio
use crate::state::{Backend, Buzz};
use smithay::{
    backend::{allocator::Fourcc, renderer::{damage::OutputDamageTracker, gles::{GlesRenderer, GlesTexture}, Bind, ExportMem, Offscreen, TextureMapping}},
    output::Output, reexports::calloop::timer::{TimeoutAction, Timer}, utils::{Buffer, Physical, Rectangle, Size, Transform},
};
use std::{io::{Read, Write}, path::PathBuf, process::{Command, Stdio}, sync::{mpsc::{sync_channel, SyncSender, TrySendError}, Arc}, time::{Duration, Instant}};

type Frame = Arc<Vec<u8>>;
pub struct Rec { id: u64, pub since: Instant, area: (i32, i32, i32, i32), mic: bool, path: PathBuf, size: Size<i32, Physical>, tex: Option<(GlesTexture, OutputDamageTracker)>, tx: Option<SyncSender<Frame>>, last: Option<Frame>, todo: bool, sent: Instant }

fn post(t: &str, b: String, c: crate::notify::Click, bad: bool) { crate::notify::post("Recortes", "buzz-snip", t, b, c, bad); }
/// ffmpeg en su propio hilo: solo él espera
fn encoder(size: Size<i32, Physical>, (x, y, w, h): (i32, i32, i32, i32), flip: bool, mic: bool, path: PathBuf) -> Result<SyncSender<Frame>, String> {
    let mut c = Command::new("nice"); c.args(["-n", "5", "ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-use_wallclock_as_timestamps", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", size.w, size.h), "-framerate", "30", "-i", "pipe:0"]);
    if mic { c.args(["-f", "alsa", "-i", "default", "-c:a", "aac", "-b:a", "128k", "-shortest"]); }
    // H.264 necesita medidas pares
    c.args(["-vf", &format!("{}crop={}:{}:{x}:{y},format=yuv420p", if flip { "vflip," } else { "" }, w & !1, h & !1), "-r", "30", "-c:v", "libx264", "-preset", "superfast", "-crf", "23", "-threads", "3", "-movflags", "hybrid_fragmented"]).arg(&path).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut ch = c.spawn().map_err(|e| e.to_string())?; let (mut i, mut er) = (ch.stdin.take().unwrap(), ch.stderr.take().unwrap()); let (tx, rx) = sync_channel::<Frame>(1);
    std::thread::spawn(move || {
        let t = std::thread::spawn(move || { let mut s = String::new(); let _ = er.read_to_string(&mut s); s }); for f in rx { if i.write_all(&f).is_err() { break; } } drop(i);
        let ok = ch.wait().is_ok_and(|s| s.success()); let log = t.join().unwrap_or_default();
        if ok && path.metadata().is_ok_and(|m| m.len() > 0) { post("Grabación guardada", "Está en Vídeos › Grabaciones de pantalla. Haz clic para verla.".into(), crate::notify::Click::Open(path.to_string_lossy().into_owned()), false); }
        else { tracing::warn!("grabación: {log}"); post("No se pudo grabar la pantalla", if mic { "Comprueba que hay un micrófono conectado o graba sin él.".into() } else { log.lines().last().unwrap_or("").chars().take(160).collect() }, crate::notify::Click::App, true); if path.metadata().is_ok_and(|m| m.len() == 0) { let _ = std::fs::remove_file(&path); } }
    });
    Ok(tx)
}

impl Buzz {
    pub fn rec_start(&mut self, area: Option<(i32, i32, i32, i32)>, mic: bool) {
        if self.rec.is_some() || self.shell.greeter.is_some() { return; }
        let Some(size) = self.primary().and_then(|o| o.current_mode()).map(|m| m.size).or_else(|| if let Backend::Winit(w) = &self.backend { w.output.current_mode().map(|m| m.size) } else { None }) else { return };
        let (x, y, w, h) = area.unwrap_or((0, 0, size.w, size.h)); let (x0, y0, x1, y1) = (x.clamp(0, size.w), y.clamp(0, size.h), (x + w).clamp(0, size.w), (y + h).clamp(0, size.h));
        if x1 - x0 < 32 || y1 - y0 < 32 { post("No se pudo grabar la pantalla", "La zona elegida es demasiado pequeña.".into(), crate::notify::Click::App, true); return; }
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default()); let v = crate::userdirs::dir("VIDEOS"); let dir = if v == home { home.join("Vídeos") } else { v }.join("Grabaciones de pantalla");
        if let Err(e) = std::fs::create_dir_all(&dir) { post("No se pudo grabar la pantalla", e.to_string(), crate::notify::Click::App, true); return; }
        self.remote_seq += 1; let id = self.remote_seq; crate::notify::hide_popups();
        self.rec = Some(Rec { id, since: Instant::now(), area: (x0, y0, x1 - x0, y1 - y0), mic, path: dir.join(format!("Grabación {}.mp4", chrono::Local::now().format("%Y-%m-%d %H%M%S"))), size, tex: None, tx: None, last: None, todo: false, sent: Instant::now() });
        self.shell.rec = Some(Instant::now()); self.shell.dirty = true; let every = Duration::from_millis(33);
        let _ = self.handle.insert_source(Timer::from_duration(every), move |_, _, st| { if st.rec.as_ref().map(|r| r.id) != Some(id) { return TimeoutAction::Drop; } st.rec_tick(); TimeoutAction::ToDuration(every) });
    }
    /// Al soltar el canal, ffmpeg cierra el archivo y avisa cuando está
    pub fn rec_stop(&mut self) {
        let Some(r) = self.rec.take() else { return }; self.shell.rec = None; self.shell.dirty = true;
        // el último fotograma otra vez, para que el final dure lo que tiene que durar
        if let (Some(tx), Some(f)) = (r.tx, r.last) { std::thread::spawn(move || { let _ = tx.send(f); }); }
    }
    fn rec_tick(&mut self) {
        // ni la pantalla de bloqueo ni un cambio de resolución a medias
        if self.shell.greeter.is_some() { return self.rec_stop(); } self.last_input = Instant::now(); let Some(mut r) = self.rec.take() else { return };
        let res = match std::mem::replace(&mut self.backend, Backend::None) {
            Backend::Udev(mut u) => { let x = match (u.renderer(), self.primary()) { (Some(g), Some(o)) => grab(self, &mut r, g, &o), _ => Err(()) }; self.backend = Backend::Udev(u); x }
            Backend::Winit(mut w) => { let o = w.output.clone(); let x = grab(self, &mut r, w.backend.renderer(), &o); self.backend = Backend::Winit(w); x }
            Backend::None => Err(()),
        };
        let mut go = res.is_ok();
        if let Ok(Some((f, flip))) = res { r.last = Some(Arc::new(f)); r.todo = true; if r.tx.is_none() { match encoder(r.size, r.area, flip, r.mic, r.path.clone()) { Ok(t) => r.tx = Some(t), Err(e) => { post("No se pudo grabar la pantalla", e, crate::notify::Click::App, true); go = false; } } } }
        if r.todo || r.sent.elapsed().as_millis() > 400 { if let (Some(tx), Some(f)) = (&r.tx, &r.last) { match tx.try_send(f.clone()) { Ok(()) => { r.todo = false; r.sent = Instant::now(); } Err(TrySendError::Full(_)) => {} Err(_) => { r.tx = None; go = false; } } } }
        self.rec = Some(r); if !go { self.rec_stop(); }
    }
}
/// Ok(None): no ha cambiado nada. Err: la pantalla ya no es la misma
fn grab(st: &mut Buzz, rec: &mut Rec, r: &mut GlesRenderer, output: &Output) -> Result<Option<(Vec<u8>, bool)>, ()> {
    if output.current_mode().map(|m| m.size) != Some(rec.size) { return Err(()); } let els = st.elements(r, output, true); let b: Size<i32, Buffer> = (rec.size.w, rec.size.h).into(); let fresh = rec.tex.is_none();
    if fresh { rec.tex = Some((r.create_buffer(Fourcc::Abgr8888, b).map_err(|_| ())?, OutputDamageTracker::new(rec.size, output.current_scale().fractional_scale(), Transform::Normal))); }
    let (tex, dt) = rec.tex.as_mut().unwrap(); let mut fb = r.bind(tex).map_err(|_| ())?; let d = dt.render_output(r, &mut fb, if fresh { 0 } else { 1 }, &els, [0.08, 0.08, 0.1, 1.0]).map_err(|_| ())?.damage.is_some_and(|d| !d.is_empty());
    if !d && !fresh { return Ok(None); } let m = r.copy_framebuffer(&fb, Rectangle::from_size(b), Fourcc::Abgr8888).map_err(|_| ())?; let flip = !m.flipped(); Ok(Some((r.map_texture(&m).map_err(|_| ())?.to_vec(), flip)))
}

//! Volumen de la salida predeterminada (ALSA). Todo pasa por un hilo propio que llama a amixer: el compositor nunca espera.
use std::{process::{Command, Stdio}, sync::{mpsc::{channel, RecvTimeoutError, Sender}, Mutex, OnceLock}, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Volume { pub pct: u8, pub on: bool }
pub enum Cmd { Set(u8), Step(i8), Toggle }

static NOW: Mutex<Option<Volume>> = Mutex::new(None);
static TX: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();

/// Último volumen conocido; None si no hay tarjeta o no tiene control de volumen
pub fn get() -> Option<Volume> { *NOW.lock().unwrap() }

pub fn send(c: Cmd) {
    // el panel responde ya; el hilo confirma después con el valor real
    if let Some(v) = NOW.lock().unwrap().as_mut() {
        match c {
            Cmd::Set(p) => { v.pct = p.min(100); v.on = true; }
            Cmd::Step(d) => { v.pct = (v.pct as i16 + d as i16).clamp(0, 100) as u8; if d > 0 { v.on = true; } }
            Cmd::Toggle => v.on = !v.on,
        }
    }
    if let Some(t) = TX.get() { let _ = t.lock().unwrap().send(c); }
}

/// «  Front Left: Playback 59 [80%] [-15.00dB] [on]»
fn parse(out: &str) -> Option<Volume> {
    let l = out.lines().find(|l| l.contains("%]"))?;
    let pct = l.split('[').find_map(|s| s.split_once("%]")?.0.parse().ok())?;
    Some(Volume { pct, on: !l.contains("[off]") })
}

fn amixer(args: &[&str]) -> String {
    Command::new("amixer").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// El sonido de todas las tarjetas (volumen, silencio, micrófono) se guarda por usuario, y se pone al entrar o al
/// conectar una tarjeta: así sobrevive a los reinicios, y también a un corte de luz
struct Keep { file: std::path::PathBuf, cards: String, last: Option<Volume>, polls: u32 }
impl Keep {
    fn new() -> Option<Self> { Some(Keep { file: std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config/buzz-shell/sonido"), cards: String::new(), last: None, polls: 0 }) }
    fn alsactl(f: &std::path::Path, what: &str) -> bool {
        Command::new("/usr/sbin/alsactl").args(["-L", "-g", "-I", "-U", "-f"]).arg(f).arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }
    /// Tarjetas nuevas: se les pone lo guardado. Devuelve si ha cambiado algo
    fn restore(&mut self) -> bool {
        let now = std::fs::read_to_string("/proc/asound/cards").unwrap_or_default();
        if now == self.cards { return false; }
        self.cards = now;
        if self.file.exists() { Self::alsactl(&self.file, "restore"); }
        self.last = None; true
    }
    /// Cuando cambia el volumen y, por lo que se toque desde otro programa, cada medio minuto
    fn store(&mut self, v: Option<Volume>) {
        self.polls += 1;
        let first = self.last.is_none();
        if v == self.last && self.polls < 15 { return; }
        self.last = v; self.polls = 0;
        if v.is_none() || first && self.file.exists() { return; }
        // sobre una copia, para conservar lo de una tarjeta USB que ahora no esté puesta
        let tmp = self.file.with_extension("tmp");
        let _ = std::fs::create_dir_all(self.file.parent().unwrap());
        let old = std::fs::read(&self.file).unwrap_or_default();
        if old.is_empty() { let _ = std::fs::remove_file(&tmp); } else if std::fs::write(&tmp, &old).is_err() { return; }
        if !Self::alsactl(&tmp, "store") { let _ = std::fs::remove_file(&tmp); return; }
        let new = std::fs::read(&tmp).unwrap_or_default();
        if new.is_empty() || new == old { let _ = std::fs::remove_file(&tmp); } else { let _ = std::fs::rename(&tmp, &self.file); }
    }
}

/// Control principal de la tarjeta predeterminada (las USB no suelen tener «Master»)
fn read() -> Option<(String, Volume)> {
    if let Some(v) = parse(&amixer(&["-M", "sget", "Master"])) { return Some(("Master".into(), v)); }
    let list = amixer(&["scontrols"]);
    let names: Vec<&str> = list.lines().filter_map(|l| l.split('\'').nth(1)).collect();
    ["PCM", "Speaker", "Headphone", "Front"].iter().find(|n| names.contains(n))
        .and_then(|n| Some((n.to_string(), parse(&amixer(&["-M", "sget", n]))?)))
}

pub fn start() {
    let (tx, rx) = channel();
    if TX.set(Mutex::new(tx)).is_err() { return; }
    std::thread::spawn(move || {
        let mut ctl = "Master".to_string();
        let mut keep = Keep::new();
        if let Some(k) = &mut keep { k.restore(); if let Some((c, v)) = read() { ctl = c; *NOW.lock().unwrap() = Some(v); } }
        loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
                Ok(first) => {
                    // al arrastrar llegan muchas: de las «Set» seguidas solo cuenta la última
                    let mut q = vec![first];
                    q.extend(rx.try_iter());
                    for i in 0..q.len() {
                        match &q[i] {
                            Cmd::Set(_) if matches!(q.get(i + 1), Some(Cmd::Set(_))) => continue,
                            Cmd::Set(p) => amixer(&["-q", "-M", "sset", &ctl, &format!("{p}%"), "unmute"]),
                            Cmd::Step(d) if *d > 0 => amixer(&["-q", "-M", "sset", &ctl, &format!("{d}%+"), "unmute"]),
                            Cmd::Step(d) => amixer(&["-q", "-M", "sset", &ctl, &format!("{}%-", -d)]),
                            Cmd::Toggle => amixer(&["-q", "sset", &ctl, "toggle"]),
                        };
                    }
                }
            }
            if let Some(k) = &mut keep { k.restore(); }
            let r = read();
            if let Some(k) = &mut keep { k.store(r.as_ref().map(|x| x.1)); }
            if let Some((c, _)) = &r { ctl = c.clone(); }
            *NOW.lock().unwrap() = r.map(|x| x.1);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lee_amixer() {
        assert_eq!(parse("Simple mixer control 'Master',0\n  Mono: Playback 59 [80%] [-15.00dB] [on]\n"), Some(Volume { pct: 80, on: true }));
        assert_eq!(parse("  Front Left: Playback 0 [0%] [off]\n"), Some(Volume { pct: 0, on: false }));
        assert_eq!(parse("amixer: nada"), None);
    }
}

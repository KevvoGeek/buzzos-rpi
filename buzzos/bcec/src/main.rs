//! bcec — HDMI-CEC de BuzzOS TV. Presenta la Raspberry Pi a la tele como un reproductor. Los botones del mando de la tele los
//! convierte en teclas el propio kernel (rc-cec); aquí se contesta a lo que pregunta la tele, se la enciende al arrancar y se
//! la apaga al apagar. Habla con /dev/cec* directamente (linux/cec.h), sin libcec.
//!   bcec daemon    servicio (con activo=no en /etc/bcec/bcec.conf deja de presentarse y termina)
//!   bcec standby   apaga la tele, si energia=si y se está viendo BuzzOS
use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, os::fd::AsRawFd, process::exit, time::Duration};

#[repr(C)] #[derive(Clone, Copy, Default)]
struct Msg { tx_ts: u64, rx_ts: u64, len: u32, timeout: u32, sequence: u32, flags: u32, msg: [u8; 16], reply: u8, rx_status: u8, tx_status: u8, counts: [u8; 4] }
#[repr(C)] #[derive(Clone, Copy)]
struct LogAddrs { addr: [u8; 4], mask: u16, version: u8, num: u8, vendor: u32, flags: u32, name: [u8; 15], primary: [u8; 4], kind: [u8; 4], all: [u8; 4], features: [[u8; 12]; 4] }
#[repr(C)] #[derive(Clone, Copy, Default)]
struct Event { ts: u64, event: u32, flags: u32, raw: [u32; 16] }
#[repr(C)]
struct PollFd { fd: i32, events: i16, revents: i16 }
extern "C" { fn ioctl(fd: i32, req: u64, ...) -> i32; fn poll(p: *mut PollFd, n: u64, ms: i32) -> i32; }

const fn io(dir: u64, nr: u64, size: usize) -> u64 { dir << 30 | (size as u64) << 16 | (b'a' as u64) << 8 | nr }
const G_PHYS: u64 = io(2, 1, 2);
const G_LOG: u64 = io(2, 3, size_of::<LogAddrs>());
const S_LOG: u64 = io(3, 4, size_of::<LogAddrs>());
const TRANSMIT: u64 = io(3, 5, size_of::<Msg>());
const RECEIVE: u64 = io(3, 6, size_of::<Msg>());
const DQEVENT: u64 = io(3, 7, size_of::<Event>());
const S_MODE: u64 = io(1, 9, 4);
const NONE: u16 = 0xffff;   // dirección física sin cable o sin tele

struct Cec { f: File, name: String }

impl Cec {
    fn open(n: u32) -> Option<Cec> { let name = format!("cec{n}"); OpenOptions::new().read(true).write(true).open(format!("/dev/{name}")).ok().map(|f| Cec { f, name }) }
    fn call<T>(&self, req: u64, v: &mut T) -> bool { unsafe { ioctl(self.f.as_raw_fd(), req, v as *mut T) == 0 } }
    fn phys(&self) -> u16 { let mut p = NONE; if self.call(G_PHYS, &mut p) { p } else { NONE } }
    fn log(&self) -> LogAddrs { let mut l = blank(); self.call(G_LOG, &mut l); l }
    /// Nuestra dirección en el bus, si la tele ya nos la ha dado
    fn me(&self) -> Option<u8> { let l = self.log(); (l.mask != 0 && l.addr[0] < 15).then_some(l.addr[0]) }
    fn clear(&self) { let mut l = blank(); self.call(S_LOG, &mut l); }
    fn setup(&self) {
        let mode: u32 = 1 | 0x10;   // enviar y atender mensajes
        unsafe { ioctl(self.f.as_raw_fd(), S_MODE, &mode as *const u32); }
        self.clear();
        let mut l = blank(); l.num = 1; l.version = 5; l.flags = 1 | 2;   // CEC 1.4 · los botones de la tele, al sistema de entrada del kernel
        l.name[..9].copy_from_slice(b"BuzzOS TV"); l.primary[0] = 4; l.kind[0] = 3; l.all[0] = 0x10;   // reproductor
        if !self.call(S_LOG, &mut l) { eprintln!("bcec: {}: no se puede configurar: {}", self.name, std::io::Error::last_os_error()); }
    }
    /// Envía y, si se pide, espera la respuesta. None: la tele no lo ha recibido o no ha contestado
    fn send(&self, me: u8, to: u8, d: &[u8], reply: u8) -> Option<Msg> {
        let mut m = Msg { len: d.len() as u32 + 1, reply, timeout: if reply > 0 { 1000 } else { 0 }, ..Default::default() };
        m.msg[0] = me << 4 | to; m.msg[1..=d.len()].copy_from_slice(d);
        // rx_status 1: respuesta recibida; con 4 es una negativa (Feature Abort)
        (self.call(TRANSMIT, &mut m) && m.tx_status & 1 != 0 && (reply == 0 || m.rx_status & 1 != 0 && m.rx_status & 4 == 0)).then_some(m)
    }
    fn active(&self, me: u8) { let p = self.phys().to_be_bytes(); self.send(me, 15, &[0x82, p[0], p[1]], 0); }
}
fn blank() -> LogAddrs { LogAddrs { addr: [0xff; 4], mask: 0, version: 0, num: 0, vendor: 0xffff_ffff, flags: 0, name: [0; 15], primary: [0; 4], kind: [0; 4], all: [0; 4], features: [[0; 12]; 4] } }

fn brand(v: u32) -> &'static str {
    match v { 0x0000f0 => "Samsung", 0x00e091 => "LG", 0x080046 => "Sony", 0x00903e => "Philips", 0x008045 => "Panasonic", 0x000039 | 0x000ce7 => "Toshiba", 0x08001f => "Sharp", 0x6b746d => "Vizio", 0x00e036 => "Pioneer", 0x18c086 => "Broadcom", _ => "" }
}
/// Qué contestar a un mensaje y si después seguimos siendo lo que se ve en la tele
#[derive(Debug, PartialEq)]
enum Do { Nothing, Reply(Vec<u8>), Active, Abort }
fn answer(m: &[u8], phys: u16, seen: &mut bool) -> Do {
    let direct = m[0] & 15 != 15;
    let Some(&op) = m.get(1) else { return Do::Nothing };   // solo comprobaba si estamos
    let addr = |i: usize| m.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    match op {
        0x36 => { *seen = false; Do::Nothing }                                                   // la tele se apaga
        0x82 => { *seen = addr(2) == Some(phys); Do::Nothing }                                   // otro aparato pasa a verse
        0x80 if addr(4) == Some(phys) => { *seen = true; Do::Active }
        0x80 => { *seen = false; Do::Nothing }
        0x86 if addr(2) == Some(phys) => { *seen = true; Do::Active }                            // la tele ha elegido nuestra entrada
        0x86 => { *seen = false; Do::Nothing }
        0x85 => if *seen { Do::Active } else { Do::Nothing },
        0x8f => Do::Reply(vec![0x90, 0]),                                                        // ¿encendido? sí
        0x8d => Do::Reply(vec![0x8e, 0]),                                                        // menú: activo (algunas teles no mandan botones sin esto)
        0x00 | 0x44 | 0x45 | 0x47 | 0x87 | 0x8e | 0x90 | 0x9e => Do::Nothing,
        _ if direct => Do::Abort,
        _ => Do::Nothing,
    }
}

fn conf() -> (bool, bool) {
    let t = fs::read_to_string("/etc/bcec/bcec.conf").unwrap_or_default();
    let on = |k: &str| !t.lines().any(|l| l.split_once('=').is_some_and(|(a, b)| a.trim() == k && b.trim() == "no")); (on("activo"), on("energia"))
}
fn status_file(n: &str) -> String { format!("/run/bcec/{n}") }
fn save(n: &str, tv: &Option<String>, seen: bool) {
    let mut v = BTreeMap::new(); v.insert("tele", tv.clone().unwrap_or_default()); v.insert("conectada", if tv.is_some() { "si" } else { "no" }.into()); v.insert("activa", if seen { "si" } else { "no" }.into());
    let _ = fs::create_dir_all("/run/bcec"); let t: String = v.iter().map(|(a, b)| format!("{a}={b}\n")).collect();
    let tmp = status_file(&format!(".{n}")); if fs::write(&tmp, t).is_ok() { let _ = fs::rename(tmp, status_file(n)); }
}
/// Marca o nombre de la tele; None si no contesta (CEC apagado en sus ajustes)
fn find_tv(c: &Cec, me: u8) -> Option<String> {
    c.send(me, 0, &[], 0)?;
    if let Some(m) = c.send(me, 0, &[0x8c], 0x87) { let b = brand((m.msg[2] as u32) << 16 | (m.msg[3] as u32) << 8 | m.msg[4] as u32); if !b.is_empty() { return Some(b.into()); } }
    let n = c.send(me, 0, &[0x46], 0x47).map(|m| m.msg[2..(m.len as usize).clamp(2, 16)].iter().filter(|b| (32..127).contains(*b)).map(|b| *b as char).collect::<String>().trim().to_string()).unwrap_or_default();
    Some(n)
}

fn serve(c: Cec, power: bool) {
    let (mut seen, mut tv, mut woke) = (false, None, !power);
    c.setup(); save(&c.name, &tv, seen);
    loop {
        // al arrancar, una sola vez: muchas teles «reconectan» el cable al apagarse, y no hay que volver a encenderlas
        if let Some(me) = c.me() {
            if tv.is_none() { tv = find_tv(&c, me); if let Some(t) = &tv { eprintln!("bcec: {}: tele «{t}», entrada {:04x}", c.name, c.phys()); } save(&c.name, &tv, seen); }
            if !woke && tv.is_some() { woke = true; c.send(me, 0, &[0x04], 0); c.active(me); seen = true; save(&c.name, &tv, seen); }
        }
        let mut p = PollFd { fd: c.f.as_raw_fd(), events: 1 | 2, revents: 0 };
        // sin tele todavía: se vuelve a preguntar de vez en cuando
        let n = unsafe { poll(&mut p, 1, if tv.is_some() { -1 } else { 15_000 }) };
        if n < 0 { std::thread::sleep(Duration::from_secs(1)); continue; }
        if p.revents & 2 != 0 {
            let mut e = Event::default();
            // cambio de estado: sin cable no hay tele
            if c.call(DQEVENT, &mut e) && e.event == 1 && e.raw[0] as u16 == NONE && tv.is_some() { tv = None; seen = false; save(&c.name, &tv, seen); }
        }
        if p.revents & 1 != 0 {
            let mut m = Msg { timeout: 1000, ..Default::default() };
            if !c.call(RECEIVE, &mut m) { continue; }
            let was = seen; let d = &m.msg[..(m.len as usize).min(16)]; if d.is_empty() { continue; }
            let from = d[0] >> 4; let r = answer(d, c.phys(), &mut seen);
            if let Some(me) = c.me() { match r { Do::Nothing => {} Do::Reply(v) => { c.send(me, from, &v, 0); } Do::Active => { c.active(me); c.send(me, 0, &[0x8e, 0], 0); } Do::Abort => { c.send(me, from, &[0x00, d[1], 0], 0); } } }
            if was != seen { save(&c.name, &tv, seen); }
        }
        if p.revents & (8 | 16) != 0 { return; }
    }
}

fn main() {
    let (on, power) = conf(); let all = || (0..4).filter_map(Cec::open);
    match std::env::args().nth(1).as_deref() {
        Some("daemon") => {
            let _ = fs::remove_dir_all("/run/bcec");
            if !on { all().for_each(|c| c.clear()); return; }
            // el controlador de vídeo puede tardar en aparecer
            let mut v: Vec<Cec> = vec![]; for _ in 0..30 { v = all().collect(); if !v.is_empty() { break; } std::thread::sleep(Duration::from_secs(1)); }
            if v.is_empty() { eprintln!("bcec: esta salida de vídeo no tiene HDMI-CEC"); return; }
            let t: Vec<_> = v.into_iter().map(|c| std::thread::spawn(move || serve(c, power))).collect();
            for t in t { let _ = t.join(); }
        }
        Some("standby") => if on && power { for c in all() {
            // si se está viendo otra entrada, la tele no se toca
            let seen = fs::read_to_string(status_file(&c.name)).is_ok_and(|t| t.contains("activa=si"));
            if let (true, Some(me)) = (seen, c.me()) { c.send(me, 0, &[0x36], 0); }
        } },
        _ => { eprintln!("uso: bcec daemon|standby"); exit(1); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estructuras() { assert_eq!((size_of::<Msg>(), size_of::<LogAddrs>(), size_of::<Event>()), (56, 92, 80)); assert_eq!((G_PHYS, S_LOG, TRANSMIT, S_MODE), (0x80026101, 0xc05c6104, 0xc0386105, 0x40046109)); }
    #[test]
    fn mensajes() {
        let mut s = true;
        assert_eq!(answer(&[0x04, 0x8f], 0x1000, &mut s), Do::Reply(vec![0x90, 0]));
        assert_eq!(answer(&[0x0f, 0x36], 0x1000, &mut s), Do::Nothing); assert!(!s);
        assert_eq!(answer(&[0x0f, 0x85], 0x1000, &mut s), Do::Nothing);
        assert_eq!(answer(&[0x0f, 0x86, 0x10, 0], 0x1000, &mut s), Do::Active); assert!(s);
        assert_eq!(answer(&[0x0f, 0x80, 0x10, 0, 0x20, 0], 0x1000, &mut s), Do::Nothing); assert!(!s);
        assert_eq!(answer(&[0x04, 0x44, 0], 0x1000, &mut s), Do::Nothing);
        assert_eq!(answer(&[0x04, 0xc0], 0x1000, &mut s), Do::Abort); assert_eq!(answer(&[0x0f, 0xc0], 0x1000, &mut s), Do::Nothing);
        assert_eq!(answer(&[0x04], 0x1000, &mut s), Do::Nothing);
    }
}

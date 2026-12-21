//! btime — pone en hora el equipo por internet (SNTP, RFC 4330/5905)
//!
//!   btime daemon     servicio: al arrancar y después cada hora
//!   btime now        una vez
//!   btime status     última sincronización
//!
//! /etc/btime/btime.conf: líneas «server NOMBRE». Pregunta a varios y se queda con la mediana; si el reloj está lejos (más de
//! medio segundo) lo cambia de golpe, y si no, lo va corrigiendo poco a poco para que la hora nunca salte hacia atrás.
use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CONF: &str = "/etc/btime/btime.conf";
const STATE: &str = "/run/btime";
const EPOCH_1900: f64 = 2_208_988_800.0;
const ERA: f64 = 4_294_967_296.0;

fn now() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }

/// Marca NTP → segundos de Unix. `near`: la era (la de 2036 empieza otra vez en 0) más cercana a nuestra fecha de compilación o posterior
fn from_ntp(b: &[u8]) -> f64 {
    let s = u32::from_be_bytes(b[..4].try_into().unwrap()) as f64 + u32::from_be_bytes(b[4..8].try_into().unwrap()) as f64 / ERA;
    let t = s - EPOCH_1900;
    if t < 1_577_836_800.0 { t + ERA } else { t } // antes de 2020: es la era siguiente
}

/// Desfase (segundos que hay que sumar a nuestro reloj) y tiempo de ida y vuelta
fn parse(b: &[u8], origin: &[u8; 8], t1: f64, t4: f64) -> Result<(f64, f64), &'static str> {
    if b.len() < 48 { return Err("respuesta corta"); }
    if b[0] & 7 != 4 { return Err("no es una respuesta de servidor"); }
    if b[0] >> 6 == 3 { return Err("el servidor no está en hora"); }
    if b[1] == 0 { return Err("el servidor pide que no le preguntemos"); }
    if b[1] > 15 { return Err("el servidor no está en hora"); }
    if &b[24..32] != origin { return Err("respuesta que no hemos pedido"); }
    if b[40..48] == [0; 8] { return Err("respuesta sin hora"); }
    let (t2, t3) = (from_ntp(&b[32..40]), from_ntp(&b[40..48]));
    let delay = (t4 - t1) - (t3 - t2);
    if !(-0.01..=3.0).contains(&delay) { return Err("tarda demasiado"); }
    Ok((((t2 - t1) + (t3 - t4)) / 2.0, delay.max(0.0)))
}

fn ask(a: SocketAddr) -> Result<f64, String> {
    let s = UdpSocket::bind(if a.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(|e| e.to_string())?;
    s.connect(a).and_then(|_| s.set_read_timeout(Some(Duration::from_secs(3)))).map_err(|e| e.to_string())?;
    let mut q = [0u8; 48];
    q[0] = 0x23; // versión 4, cliente
    // en vez de nuestra hora, un número al azar: sirve para reconocer la respuesta y no delata el reloj
    let mut origin = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut origin)).map_err(|e| e.to_string())?;
    q[40..48].copy_from_slice(&origin);
    let (t1, i1) = (now(), Instant::now());
    s.send(&q).map_err(|e| e.to_string())?;
    let mut b = [0u8; 128];
    let n = s.recv(&mut b).map_err(|e| if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) { "no responde".into() } else { e.to_string() })?;
    parse(&b[..n], &origin, t1, t1 + i1.elapsed().as_secs_f64()).map(|(o, _)| o).map_err(Into::into)
}

/// Mediana de los desfases. Para un cambio grande hacen falta dos servidores que coincidan: uno solo puede estar equivocado
fn choose(mut v: Vec<f64>) -> Result<f64, String> {
    v.sort_by(f64::total_cmp);
    if v.is_empty() { return Err("ningún servidor ha respondido".into()); }
    let m = v[(v.len() - 1) / 2];
    if m.abs() > 1.0 && v.iter().filter(|o| (*o - m).abs() < 1.0).count() < 2 { return Err("los servidores no se ponen de acuerdo".into()); }
    Ok(m)
}

fn servers() -> Vec<String> {
    let v: Vec<String> = std::fs::read_to_string(CONF).unwrap_or_default().lines()
        .filter_map(|l| l.trim().strip_prefix("server ").map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect();
    if v.is_empty() { vec!["pool.ntp.org".into(), "time.cloudflare.com".into()] } else { v }
}

fn sync() -> Result<f64, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut n = 0;
    for s in servers() {
        let tx = tx.clone(); n += 1;
        std::thread::spawn(move || {
            // dos direcciones de cada nombre (pool.ntp.org da varias)
            let addrs: Vec<SocketAddr> = (s.as_str(), 123).to_socket_addrs().map(|a| a.collect()).unwrap_or_default();
            let (v4, v6): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|a| a.is_ipv4());
            let pick: Vec<_> = if v4.is_empty() { v6 } else { v4 };
            let hs: Vec<_> = pick.into_iter().take(2).map(|a| std::thread::spawn(move || (a, ask(a)))).collect();
            let _ = tx.send(hs.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>());
        });
    }
    let mut ok = Vec::new();
    for _ in 0..n {
        for (a, r) in rx.recv_timeout(Duration::from_secs(12)).unwrap_or_default() {
            match r { Ok(o) => ok.push(o), Err(e) => eprintln!("btime: {}: {e}", a.ip()) }
        }
    }
    let off = choose(ok)?;
    adjust(off)?;
    let t = now();
    let _ = std::fs::write(format!("{STATE}.new"), format!("{:.0} {off:.6}\n", t)).and_then(|_| std::fs::rename(format!("{STATE}.new"), STATE));
    Ok(off)
}

fn adjust(off: f64) -> Result<(), String> {
    let err = || std::io::Error::last_os_error().to_string();
    unsafe {
        if off.abs() < 0.5 {
            let d = libc::timeval { tv_sec: off.trunc() as _, tv_usec: (off.fract() * 1e6) as _ };
            if libc::adjtime(&d, std::ptr::null_mut()) != 0 { return Err(err()); }
        } else {
            let t = now() + off;
            let ts = libc::timespec { tv_sec: t.floor() as _, tv_nsec: ((t - t.floor()) * 1e9) as _ };
            if libc::clock_settime(libc::CLOCK_REALTIME, &ts) != 0 { return Err(err()); }
        }
    }
    // y el reloj de la placa, para el próximo arranque
    if off.abs() >= 0.5 {
        let local = std::fs::read_to_string("/etc/sysconfig/clock").is_ok_and(|c| c.lines().any(|l| matches!(l.trim(), "UTC=0" | "UTC=no" | "UTC=false")));
        let _ = std::process::Command::new("/usr/sbin/hwclock").args(["--systohc", if local { "--localtime" } else { "--utc" }]).status();
    }
    Ok(())
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("now") => match sync() {
            Ok(o) => println!("en hora (diferencia: {o:+.3} s)"),
            Err(e) => { eprintln!("btime: {e}"); std::process::exit(1) }
        },
        Some("status") => match std::fs::read_to_string(STATE).ok().and_then(|s| { let mut p = s.split_whitespace().map(|x| x.parse::<f64>().ok()); Some((p.next()??, p.next()??)) }) {
            Some((t, o)) => println!("última sincronización: hace {} min (diferencia: {o:+.3} s)", ((now() - t) / 60.0).max(0.0).round()),
            None => { println!("todavía no se ha sincronizado"); std::process::exit(1) }
        },
        Some("daemon") => {
            let mut wait = 5;
            loop {
                match sync() {
                    Ok(o) => { if o.abs() >= 0.5 { eprintln!("btime: reloj corregido {o:+.3} s"); } wait = 3600; }
                    Err(e) => { eprintln!("btime: {e}"); wait = if wait >= 3600 { 60 } else { (wait * 2).min(900) }; } // al arrancar, la red tarda un poco
                }
                // al volver de suspensión el reloj ha avanzado más que nosotros: se comprueba enseguida
                let (w0, m0) = (now(), Instant::now());
                for _ in 0..(wait / 5).max(1) {
                    std::thread::sleep(Duration::from_secs(5));
                    if ((now() - w0) - m0.elapsed().as_secs_f64()).abs() > 20.0 { break; }
                }
            }
        }
        _ => { eprintln!("uso: btime now|status|daemon"); std::process::exit(2) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ntp(t: f64) -> [u8; 8] {
        let s = (t + EPOCH_1900) % ERA; let mut b = [0; 8];
        b[..4].copy_from_slice(&(s.trunc() as u32).to_be_bytes()); b[4..].copy_from_slice(&((s.fract() * ERA) as u32).to_be_bytes()); b
    }
    fn reply(t2: f64, t3: f64) -> [u8; 48] { let mut b = [0u8; 48]; b[0] = 0x24; b[1] = 2; b[24..32].copy_from_slice(b"origen!!"); b[32..40].copy_from_slice(&ntp(t2)); b[40..48].copy_from_slice(&ntp(t3)); b }
    #[test]
    fn desfase() {
        for base in [1_797_000_000.0, 2_085_978_490.0, 2_100_000_000.0] { // también al cruzar 2036
            let (o, d) = parse(&reply(base + 10.05, base + 10.06), b"origen!!", base, base + 0.11).unwrap();
            assert!((o - 10.0).abs() < 1e-3 && (d - 0.1).abs() < 1e-3, "{o} {d}");
        }
    }
    #[test]
    fn rechaza_respuestas_malas() {
        let ok = reply(1_797_000_000.0, 1_797_000_000.0); let p = |b: &[u8]| parse(b, b"origen!!", 1_797_000_000.0, 1_797_000_000.1);
        assert!(p(&ok).is_ok() && p(&ok[..47]).is_err() && parse(&ok, b"otro....", 0.0, 0.1).is_err());
        for (i, v) in [(0, 0x23), (0, 0xe4), (1, 0), (1, 16)] { let mut b = ok; b[i] = v; assert!(p(&b).is_err()); }
        let mut b = ok; b[40..48].fill(0); assert!(p(&b).is_err());
    }
    #[test]
    fn mediana_y_acuerdo() {
        assert_eq!(choose(vec![0.01, 900.0, 0.02]).unwrap(), 0.02);
        assert!(choose(vec![900.0]).is_err() && choose(vec![]).is_err() && choose(vec![500.0, -300.0]).is_err());
        assert_eq!(choose(vec![900.1, 900.0]).unwrap(), 900.0); assert_eq!(choose(vec![0.3]).unwrap(), 0.3);
    }
}

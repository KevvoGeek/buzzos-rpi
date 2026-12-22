//! brouter — BuzzOS Router: red, cortafuegos, DHCP, Wi-Fi y escritorio web de administración
//!
//!   brouter daemon [--demo] [--escuchar IP:PUERTO] [--dir CARPETA]     --demo: no toca la red, para ver la web
//!   brouter reglas                                                     lo que se carga en nftables
mod actualiza;
mod apply;
mod auth;
mod portal;
mod bgp;
mod conf;
mod dn42;
mod gen;
mod setup;
mod stat;
mod tienda;
mod tls;
mod anuncios;
mod ddns;
mod antena;
mod disco;
mod vigila;
mod vpn;
mod parental;
mod rendimiento;
mod web;
use std::{path::{Path, PathBuf}, sync::{Arc, Mutex}};

/// Escribe al lado y renombra: nunca queda un archivo a medias
pub fn write(p: &Path, t: &str, mode: u32) -> Result<(), String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let tmp = p.with_extension("nuevo"); let _ = std::fs::remove_file(&tmp);
    let go = || -> std::io::Result<()> { let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?; f.write_all(t.as_bytes())?; f.sync_all()?; std::fs::rename(&tmp, p) };
    go().map_err(|e| format!("{}: {e}", p.display()))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let opt = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
    let dir = PathBuf::from(opt("--dir").unwrap_or_else(|| "/etc/brouter".into())); let demo = a.iter().any(|x| x == "--demo");
    let die = |m: String| -> ! { eprintln!("brouter: {m}"); std::process::exit(1) };
    let f = dir.join("router.toml");
    if !demo && a.first().map(String::as_str) == Some("daemon") { setup::factory(&dir, Path::new(apply::VAR)); }
    let mut c: conf::Conf = match std::fs::read_to_string(&f) { Ok(t) => toml::from_str(&t).unwrap_or_else(|e| die(format!("{}: {e}", f.display()))), Err(_) if demo || a.first().map(String::as_str) != Some("daemon") => conf::Conf::default(),
        // primer arranque
        Err(_) => { let c = setup::fresh(); if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| write(&f, &toml::to_string(&c).unwrap(), 0o600)) { die(e) } c } };
    if demo && c.wifi.clave.is_empty() { c.wifi.clave = "demostracion".into(); }
    match a.first().map(String::as_str) {
        Some("reglas") => print!("{}", gen::nft(&c)),
        Some("daemon") => {
            let sup = Arc::new(apply::Super::default());
            let tls = if demo { None } else { Some(Arc::new(tls::Tls::new(&dir, &c).unwrap_or_else(|e| die(e)))) };
            if !demo {
                setup::clock(&dir); setup::forgot(&dir); setup::note(&c); antena::ready(); setup::macs(&dir); antena::wait(&mut c);
                for i in 1.. { match apply::apply(&sup, &c) { Ok(()) => break, Err(e) => { eprintln!("brouter: {e}"); if i == 10 { break; } std::thread::sleep(std::time::Duration::from_secs(2)); } } }
                let s2 = sup.clone(); std::thread::spawn(move || loop { std::thread::sleep(std::time::Duration::from_millis(500)); s2.tend(); });
            }
            let s3 = sup.clone(); let ap: Box<dyn Fn(&conf::Conf) -> Result<(), String> + Send + Sync> = if demo { Box::new(|_| Ok(())) } else { Box::new(move |c| apply::apply(&s3, c)) };
            let ctx = Arc::new(web::Ctx { auth: auth::Auth::new(dir.join("clave")), dir, conf: Mutex::new(c), back: Mutex::new(None), demo, tls, apply: ap });
            if !demo { let x = ctx.clone(); std::thread::spawn(move || actualiza::watch(|| (x.conf.lock().unwrap().actualizar.clone(), x.back.lock().unwrap().is_some()))); }
            if !demo { let (x, s4) = (ctx.clone(), sup.clone()); std::thread::spawn(move || loop { std::thread::sleep(std::time::Duration::from_secs(10)); let c = x.conf.lock().unwrap(); apply::routes(&c, false); apply::refresh(&s4, &c); rendimiento::tune(&c); if c.dn42.activo { let _ = dn42::links(&c, false); } if c.bgp.activo { let _ = bgp::links(&c, false); } }); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || bgp::watch(|| { let c = x.conf.lock().unwrap().clone(); let w = if c.bgp.activo { stat::estado(&c, false).wan.ip } else { String::new() }; (c, w) })); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || portal::serve(move || x.conf.lock().unwrap().clone())); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || ddns::watch_publica(|| { let c = x.conf.lock().unwrap().clone(); stat::estado(&c, false).wan.ip })); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || ddns::watch(|| { let c = x.conf.lock().unwrap().clone(); if !c.ddns.activo { return (c.ddns, String::new()); } let w = stat::estado(&c, false).wan.ip; (c.ddns, w) })); }
            if !demo { vigila::start(); setup::hat(&ctx.conf.lock().unwrap(), &ctx.dir); let x = ctx.clone(); std::thread::spawn(move || vigila::wifi_watch(false, || x.conf.lock().unwrap().clone())); let x = ctx.clone(); std::thread::spawn(move || vigila::wifi_watch(true, || x.conf.lock().unwrap().clone())); let x = ctx.clone(); std::thread::spawn(move || vigila::watch(|| x.conf.lock().unwrap().clone())); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || anuncios::watch(|| x.conf.lock().unwrap().clone())); let x = ctx.clone(); std::thread::spawn(move || parental::watch(|| x.conf.lock().unwrap().clone())); let x = ctx.clone(); parental::serve(move || x.conf.lock().unwrap().lan.ip.clone()); }
            if !demo { let x = ctx.clone(); std::thread::spawn(move || loop { let on = x.conf.lock().unwrap().dn42.activo; if on && dn42::roa() { bgp::reload(); } std::thread::sleep(std::time::Duration::from_secs(30)); }); }
            if let Err(e) = web::serve(ctx, &opt("--escuchar").unwrap_or_else(|| if demo { "127.0.0.1:8099" } else { "0.0.0.0:80" }.into())) { sup.end(); die(e) }
        }
        // la pantalla HDMI (la lanza init en tty1): se repinta solo si cambia algo
        Some("pantalla") => { let mut last = String::new(); loop { if let Some(c) = std::fs::read_to_string(&f).ok().and_then(|t| toml::from_str::<conf::Conf>(&t).ok()) { let s = setup::screen(&c, stat::estado(&c, false).wan.ip.split('/').next().unwrap_or("")); if s != last { use std::io::Write; print!("{s}"); let _ = std::io::stdout().flush(); last = s; } } std::thread::sleep(std::time::Duration::from_secs(3)); } }
        Some("ampliar") => if let (Some(d), Some(n)) = (a.get(1), a.get(2).and_then(|n| n.parse().ok())) { disco::run(d, n).unwrap_or_else(|e| die(e)) } else { die("uso: brouter ampliar DISCO PARTICIÓN".into()) },
        _ => die("uso: brouter daemon [--demo] | reglas".into()),
    }
}

//! buzz-cloud — servicio de la cuenta de Buzzster: sincroniza la carpeta de la nube, notas, calendario y contraseñas, hace las copias,
//! recoge los envíos de otros equipos y contesta a Buzz Connect. Sin sesión iniciada no hace nada.
use buzzster::{cloud::{self, Folder, Status}, connect, Error, Session, Store};
use std::{collections::HashSet, fs, net::TcpListener, os::fd::AsRawFd, path::PathBuf, process::Command, sync::{atomic::{AtomicBool, Ordering::SeqCst}, mpsc, Arc}, time::{Duration, Instant, SystemTime}};

/// Datos de las apps que se sincronizan
const COLS: [&str; 4] = ["notas", "calendario", "boveda", "tareas"];

fn home() -> PathBuf { std::env::var_os("HOME").map(Into::into).unwrap_or_else(|| "/root".into()) }
pub fn folder() -> PathBuf { buzzster::conf().get("carpeta").filter(|c| c.starts_with('/')).map(Into::into).unwrap_or_else(|| home().join("TwoDrive")) }
fn on(k: &str, d: bool) -> bool { buzzster::conf().get(k).map_or(d, |v| v == "1") }
fn say(state: &str, detail: &str, left: usize) {
    let s = Status { state: state.into(), detail: detail.into(), left, at: buzzster::store::now_ms() / 1000 }; let o = cloud::status();
    if (&o.state, &o.detail, o.left) != (&s.state, &s.detail, s.left) { let _ = buzzster::write_private(&cloud::status_path(), &serde_json::to_vec(&s).unwrap()); }
}
fn notify(title: &str, body: &str) { let _ = Command::new("notify-send").args(["-a", "TwoDrive", "--", title, body]).spawn().map(|mut c| std::thread::spawn(move || c.wait())); }
fn downloads() -> PathBuf {
    let d = fs::read_to_string(home().join(".config/user-dirs.dirs")).ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("XDG_DOWNLOAD_DIR=").map(|v| v.trim_matches('"').replace("$HOME", &home().display().to_string())))); d.map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| home().join("Descargas"))
}

enum Msg { Changed(String), Call(String), Lost }

/// Escucha los avisos del servidor mientras dure la sesión
fn listen(s: Session, tx: mpsc::Sender<Msg>, live: Arc<AtomicBool>, up: Arc<AtomicBool>) {
    let mut seen: HashSet<String> = HashSet::new();
    while live.load(SeqCst) {
        let r = connect::events(&s, |e| {
            up.store(true, SeqCst);
            let _ = match e.kind.as_str() { "hello" => tx.send(Msg::Changed(String::new())), "items" => tx.send(Msg::Changed(e.col)), "signal" => match connect::read_signal(&s, &e) { Some(g) if g.kind == "remoto" && seen.insert(g.room.clone()) => tx.send(Msg::Call(g.room)), _ => Ok(()) }, _ => Ok(()) };
            live.load(SeqCst)
        });
        up.store(false, SeqCst); if r.is_err_and(|e| e.expired()) { let _ = tx.send(Msg::Lost); return; }
        for _ in 0..10 { if !live.load(SeqCst) { return; } std::thread::sleep(Duration::from_secs(1)); }
    }
}

fn backup_due() -> bool {
    let c = buzzster::conf(); let h: u64 = c.get("copias_horas").and_then(|v| v.parse().ok()).unwrap_or(24); let last: u64 = c.get("copias_ultima").and_then(|v| v.parse().ok()).unwrap_or(0);
    on("copias", false) && buzzster::store::now_ms() / 1000 >= last + h * 3600
}

/// Una vuelta completa. `what`: qué ha cambiado (vacío: todo)
fn round(s: &Session, what: &HashSet<String>, stop: &dyn Fn() -> bool) -> buzzster::Result<()> {
    let all = what.contains("");
    for c in COLS { if all || what.contains(c) { Store::open(c).sync(s)?; } }
    if all || what.contains("envios") { for (from, p) in cloud::receive(s, &downloads())? { notify(&format!("{from} te ha enviado un archivo"), &format!("{} está en Descargas", p.file_name().unwrap_or_default().to_string_lossy())); } }
    if on("nube", true) && (all || what.contains("archivos")) {
        let mut f = Folder::cloud(s, folder())?; f.say = Box::new(|t, n| say("trabajando", t, n)); f.stop = Box::new(stop); let d = f.sync()?;
        for c in &d.clash { notify("El mismo archivo cambió en dos equipos", &format!("Se han guardado los dos. El otro se llama «{c}»")); }
        if let Some((p, e)) = d.failed.first() { say("aviso", &format!("{p}: {e}"), d.failed.len()); return Ok(()); }
    }
    if backup_due() {
        let dirs: Vec<String> = buzzster::conf().get("copias_carpetas").cloned().unwrap_or_else(|| "Documentos:Imágenes:Escritorio".into()).split(':').filter(|d| !d.is_empty()).map(String::from).collect();
        let mut f = Folder::backup(s, home())?; f.say = Box::new(|t, n| say("trabajando", t, n)); f.stop = Box::new(stop); let d = f.back_up(&dirs)?;
        if !stop() { let _ = buzzster::set_conf("copias_ultima", &(buzzster::store::now_ms() / 1000).to_string()); if let Some((p, e)) = d.failed.first() { notify("La copia en la nube no está completa", &format!("{p}: {e}")); } }
    }
    say("al dia", "", 0); Ok(())
}

fn daemon() {
    let lock = buzzster::data_dir().join("servicio.lock"); let _ = buzzster::write_private(&buzzster::data_dir().join(".carpeta"), b""); let Ok(f) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock) else { return };
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 { eprintln!("buzz-cloud ya está en marcha"); return; }
    loop {
        let Some(s) = Session::load().filter(|s| s.verified) else { say("sin cuenta", "", 0); std::thread::sleep(Duration::from_secs(3)); continue };
        let stamp = |p: PathBuf| fs::metadata(p).and_then(|m| m.modified()).ok(); let ses = stamp(Session::path());
        let (tx, rx) = mpsc::channel(); let (live, up) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        { let (s, l, u) = (s.clone(), live.clone(), up.clone()); std::thread::spawn(move || listen(s, tx, l, u)); }
        let mut what: HashSet<String> = HashSet::new(); what.insert(String::new()); let mut stamps: Vec<Option<SystemTime>> = COLS.map(|c| Store::open(c).stamp()).to_vec();
        let (mut look, mut full, mut wait, mut swept) = (Instant::now(), Instant::now(), Duration::ZERO, None::<Instant>); let mut now = stamp(buzzster::data_dir().join("ahora"));
        loop {
            if stamp(Session::path()) != ses { break; } // sesión cerrada o cambiada
            let until = Instant::now() + Duration::from_secs(2);
            while let Some(t) = until.checked_duration_since(Instant::now()) { match rx.recv_timeout(t) {
                Ok(Msg::Changed(c)) => { what.insert(c); } Ok(Msg::Lost) => { let _ = fs::remove_file(Session::path()); notify("Se ha cerrado tu sesión de Buzzster", "Vuelve a entrar desde Configuración › Cuentas"); break; }
                Ok(Msg::Call(room)) => if on("connect", false) { let s = s.clone(); notify("Alguien con tu cuenta se conecta a este equipo", "Buzz Connect"); std::thread::spawn(move || if let Err(e) = connect::answer(&s, &room, 3389) { eprintln!("connect: {e}"); }); },
                Err(_) => break } }
            for (i, c) in COLS.iter().enumerate() { let n = Store::open(c).stamp(); if n != stamps[i] { stamps[i] = n; what.insert(c.to_string()); } }
            // la carpeta se mira cada 10 s (solo las fichas) y todo entero cada 10 minutos; «Sincronizar ahora» toca un archivo
            if look.elapsed() > Duration::from_secs(10) { look = Instant::now(); what.insert("archivos".into()); } if full.elapsed() > Duration::from_secs(600) || backup_due() && wait.is_zero() { full = Instant::now(); what.insert(String::new()); }
            let n = stamp(buzzster::data_dir().join("ahora")); if n != now { now = n; what.insert(String::new()); wait = Duration::ZERO; }
            if what.is_empty() { continue; } if !wait.is_zero() && look.elapsed() < Duration::from_secs(8) && !up.load(SeqCst) { continue; }
            let stop = || stamp(Session::path()) != ses;
            match round(&s, &what, &stop) {
                Ok(()) => { what.clear(); wait = Duration::ZERO; for (i, c) in COLS.iter().enumerate() { stamps[i] = Store::open(c).stamp(); }
                    if swept.is_none_or(|t| t.elapsed() > Duration::from_secs(86400)) && full.elapsed() > Duration::from_secs(60) { swept = Some(Instant::now());
                        let _ = (|| -> buzzster::Result<()> { let mut a = Folder::cloud(&s, folder())?; a.pull()?; let mut b = Folder::backup(&s, home())?; b.pull()?; let d: Vec<String> = cloud::drops(&s)?.into_iter().flat_map(|d| d.2.chunks).collect(); cloud::sweep(&s, &[&a, &b], &d).map(|_| ()) })(); } }
                Err(e) if e.expired() => { let _ = fs::remove_file(Session::path()); notify("Se ha cerrado tu sesión de Buzzster", "Vuelve a entrar desde Configuración › Cuentas"); break; }
                Err(Error::Offline(_)) => { say("sin conexion", "Se sincronizará cuando vuelva la conexión", 0); wait = Duration::from_secs(10); look = Instant::now(); }
                Err(e) => { say("error", &e.to_string(), 0); wait = Duration::from_secs(60); look = Instant::now() + Duration::from_secs(50); what.clear(); }
            }
        }
        live.store(false, SeqCst);
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let ses = || Session::load().unwrap_or_else(|| { eprintln!("Antes tienes que iniciar sesión en Configuración › Cuentas"); std::process::exit(1) }); let end = |r: buzzster::Result<()>| if let Err(e) = r { eprintln!("{e}"); std::process::exit(1) };
    match a[..] {
        [] | ["daemon"] => { std::thread::spawn(buzzster::agenda::watch);
            std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(20)); loop { let ok = buzzster::stats::ping().is_ok(); std::thread::sleep(Duration::from_secs(if ok { 1800 } else { 300 })); } }); daemon() }
        ["status"] => { let s = cloud::status(); println!("{}\t{}\t{}", s.state, s.detail, s.left); }
        ["sync"] => end(fs::write(buzzster::data_dir().join("ahora"), "").map_err(|e| Error::Local(e.to_string()))),
        ["devices"] => match ses().devices() { Ok(v) => for d in v { println!("{}\t{}\t{}\t{}", d.id, d.name, if d.online { "conectado" } else { "-" }, if d.this { "este" } else { "-" }); }, Err(e) => end(Err(e)) },
        ["send", to, ref files @ ..] if !files.is_empty() => { let s = ses(); for f in files { end(cloud::send(&s, to, f.as_ref())); } }
        ["restore", prefix, to] => { let s = ses(); match Folder::backup(&s, home()).and_then(|mut f| f.restore(prefix, false, to.as_ref())) { Ok(n) => println!("{n} archivos recuperados en {to}"), Err(e) => end(Err(e)) } }
        // abre el escritorio de otro equipo: un puerto local que lleva hasta allí
        ["connect", dev] => {
            let s = ses(); let l = TcpListener::bind("127.0.0.1:0").expect("puerto"); let port = l.local_addr().unwrap().port(); println!("{port}");
            let mut c = match Command::new("buzz-rdp").arg(format!("127.0.0.1:{port}")).spawn() { Ok(c) => c, Err(e) => { eprintln!("buzz-rdp: {e}"); std::process::exit(1) } };
            let dev = dev.to_string(); std::thread::spawn(move || for t in l.incoming().flatten() { let (s, d) = (s.clone(), dev.clone()); std::thread::spawn(move || if let Err(e) = connect::call(&s, &d, "remoto", t) { notify("Buzz Connect", &e.to_string()); }); }); let _ = c.wait();
        }
        _ => { eprintln!("uso: buzz-cloud [daemon|status|sync|devices|send EQUIPO ARCHIVO…|restore CARPETA DESTINO|connect EQUIPO]"); std::process::exit(2) }
    }
}

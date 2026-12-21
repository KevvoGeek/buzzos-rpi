//! buzz-dm — gestor de inicio de sesión de BuzzOS (como LightDM, pero mínimo y en Rust).
//!
//! Lo lanza init en tty1 (`1:2345:respawn:/usr/sbin/buzz-dm`) y trabaja como root:
//!  1. Al arrancar el equipo, si /etc/buzz-dm.conf tiene `autologin=USUARIO`, abre su sesión directamente.
//!  2. Si no (o después de cerrar sesión), lanza la pantalla de bienvenida: `buzz-shell --greeter`,
//!     sin privilegios, como el usuario de sistema `buzzdm`. La pantalla le pide al servicio por su
//!     salida estándar que compruebe una contraseña (`AUTH usuario<TAB>contraseña`) o que apague
//!     (`POWEROFF` / `REBOOT`); el servicio contesta `OK` o `FAIL motivo` por su entrada estándar.
//!  3. Con la contraseña correcta (comprobada contra /etc/shadow con crypt(3), yescrypt incluido)
//!     abre la sesión del usuario en tty1: `bash -l -c buzz-session` con su uid, grupos y entorno.
//!  4. Al cerrar la sesión vuelve al paso 2.
//! Si no hay tarjeta gráfica, ni buzz-shell, ni usuario buzzdm, o la pantalla falla una y otra vez,
//! deja paso a la consola de texto de siempre (agetty).
use std::{
    ffi::CString,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};


#[path = "../auth.rs"]
mod auth;
use auth::{check_password, getpw};

const TTY: &str = "/dev/tty1";
const GREETER_USER: &str = "buzzdm";

fn log(msg: &str) {
    // al registro del sistema y, si se puede, a la consola
    eprintln!("buzz-dm: {msg}");
    if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open("/var/log/buzz-dm.log") {
        let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%F %T"));
    }
}

fn console() -> ! {
    log("uso la consola de texto (agetty)");
    let e = Command::new("/sbin/agetty").args(["--noclear", "tty1", "9600"]).exec();
    log(&format!("no se pudo ejecutar agetty: {e}"));
    std::thread::sleep(Duration::from_secs(5));
    std::process::exit(1)
}



fn conf(key: &str) -> Option<String> {
    fs::read_to_string("/etc/buzz-dm.conf").ok()?.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string()))
        .filter(|v| !v.is_empty())
}


fn clear_tty() {
    if let Ok(mut t) = fs::OpenOptions::new().write(true).open(TTY) { let _ = t.write_all(b"\x1bc"); }
}

/// Distribución de teclado de la consola traducida a XKB (como buzz-session)
fn xkb_layout() -> String {
    let km = fs::read_to_string("/etc/sysconfig/console").ok().and_then(|s| s.lines()
        .find_map(|l| l.strip_prefix("KEYMAP=").map(|v| v.trim_matches('"').to_string()))).unwrap_or_else(|| "es".into());
    match km.as_str() { "la-latin1" => "latam".into(), "uk" => "gb".into(), "pt-latin1" => "pt".into(), o => o.split('-').next().unwrap_or("us").to_string() }
}

enum Greeted { Login(String), Failed }

/// Pantalla de bienvenida: devuelve el usuario que ha entrado
fn greeter() -> Greeted {
    let Some(g) = getpw(GREETER_USER) else { log("falta el usuario buzzdm"); return Greeted::Failed };
    let run = "/run/buzz-dm";
    let _ = fs::create_dir_all(run);
    let _ = std::os::unix::fs::chown(run, Some(g.uid), Some(g.gid));
    let _ = fs::set_permissions(run, fs::Permissions::from_mode(0o700));
    let mut cmd = Command::new("/usr/bin/buzz-shell");
    cmd.args(["--greeter", "--drm"]).env_clear()
        .env("PATH", "/usr/bin:/usr/sbin").env("HOME", run).env("USER", GREETER_USER).env("XDG_RUNTIME_DIR", run)
        .env("XKB_DEFAULT_LAYOUT", xkb_layout()).env("RUST_LOG", "warn")
        .stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(fs::File::create(format!("{run}/greeter.log")).map(Stdio::from).unwrap_or(Stdio::null()))
        .current_dir(run);
    let (uid, gid) = (g.uid, g.gid);
    let user = CString::new(GREETER_USER).unwrap();
    unsafe {
        cmd.pre_exec(move || {
            if libc::initgroups(user.as_ptr(), gid) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() { Ok(c) => c, Err(e) => { log(&format!("no se pudo lanzar la pantalla: {e}")); return Greeted::Failed } };
    let mut to = child.stdin.take().unwrap();
    let from = BufReader::new(child.stdout.take().unwrap());
    let mut result = Greeted::Failed;
    let mut fails = 0u32;
    for line in from.lines() {
        let Ok(line) = line else { break };
        if let Some(rest) = line.strip_prefix("AUTH ") {
            let (user, pass) = rest.split_once('\t').unwrap_or((rest, ""));
            match check_password(user, pass) {
                Ok(()) => { log(&format!("entra {user}")); let _ = writeln!(to, "OK"); result = Greeted::Login(user.to_string()); break; }
                Err(e) => {
                    fails += 1;
                    log(&format!("intento fallido para {user}: {e}"));
                    // frena los intentos a ciegas
                    std::thread::sleep(Duration::from_secs(fails.min(5) as u64));
                    let _ = writeln!(to, "FAIL {e}");
                }
            }
        } else if line == "POWEROFF" || line == "REBOOT" {
            log(&line);
            let _ = Command::new("/usr/sbin/shutdown").args([if line == "REBOOT" { "-r" } else { "-h" }, "now"]).status();
        }
    }
    drop(to);
    // la pantalla sale sola tras el OK; si no, se la cierra
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            _ if t.elapsed() > Duration::from_secs(5) => { let _ = child.kill(); let _ = child.wait(); break; }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    result
}

/// Abre la sesión de `user` en tty1 y espera a que termine
fn session(user: &str) {
    let Some(pw) = getpw(user) else { log(&format!("{user} no existe")); return };
    let rt = format!("/run/user/{}", pw.uid);
    let _ = fs::create_dir_all(&rt);
    let _ = std::os::unix::fs::chown(&rt, Some(pw.uid), Some(pw.gid));
    let _ = fs::set_permissions(&rt, fs::Permissions::from_mode(0o700));
    let _ = fs::remove_file(format!("{rt}/buzz-logout"));
    let _ = std::os::unix::fs::chown(TTY, Some(pw.uid), None);
    clear_tty();
    let shell = if pw.shell.is_empty() { "/bin/bash".to_string() } else { pw.shell.clone() };
    let (uid, gid) = (pw.uid, pw.gid);
    let cuser = CString::new(pw.name.clone()).unwrap();
    let mut cmd = Command::new("/bin/bash");
    // login shell: carga /etc/profile (PATH, idioma…); buzz-session.sh ve BUZZ_DM y no se lanza dos veces
    cmd.args(["-l", "-c", "exec buzz-session"]).env_clear()
        .env("HOME", &pw.home).env("USER", &pw.name).env("LOGNAME", &pw.name).env("SHELL", &shell)
        .env("PATH", "/usr/local/bin:/usr/bin:/usr/local/sbin:/usr/sbin").env("TERM", "linux")
        .env("XDG_RUNTIME_DIR", &rt).env("XDG_SESSION_TYPE", "wayland").env("XDG_SEAT", "seat0").env("BUZZ_DM", "1")
        .current_dir(if std::path::Path::new(&pw.home).is_dir() { pw.home.as_str() } else { "/" });
    for io in 0..3 {
        let f = fs::OpenOptions::new().read(true).write(true).open(TTY);
        match (io, f) {
            (0, Ok(f)) => { cmd.stdin(f); }
            (1, Ok(f)) => { cmd.stdout(f); }
            (_, Ok(f)) => { cmd.stderr(f); }
            _ => {}
        }
    }
    unsafe {
        cmd.pre_exec(move || {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY, 1);
            if libc::initgroups(cuser.as_ptr(), gid) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(mut c) => {
            let pid = c.id() as i32;
            let _ = c.wait();
            // lo que quede de la sesión (apps lanzadas desde el escritorio) se cierra con ella
            unsafe { libc::kill(-pid, libc::SIGTERM); }
            std::thread::sleep(Duration::from_millis(500));
            unsafe { libc::kill(-pid, libc::SIGKILL); }
        }
        Err(e) => log(&format!("no se pudo abrir la sesión de {user}: {e}")),
    }
    let _ = std::os::unix::fs::chown(TTY, Some(0), None);
    clear_tty();
    log(&format!("sesión de {user} cerrada"));
}

fn main() {
    if unsafe { libc::geteuid() } != 0 { eprintln!("buzz-dm: hay que ejecutarlo como root (lo lanza init)"); std::process::exit(1); }
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN); }
    let gpu = fs::read_dir("/dev/dri").map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("card"))).unwrap_or(false);
    if !gpu || !std::path::Path::new("/usr/bin/buzz-shell").exists() || getpw(GREETER_USER).is_none() { console(); }
    // inicio automático: solo la primera vez tras arrancar (al cerrar sesión se pide contraseña)
    let booted = std::path::Path::new("/run/buzz-dm.booted");
    if !booted.exists() {
        let _ = fs::write(booted, b"");
        if let Some(u) = conf("autologin").filter(|u| getpw(u).is_some()) {
            log(&format!("inicio automático de {u}"));
            session(&u);
        }
    }
    let mut quick_fails = 0;
    loop {
        let t = Instant::now();
        match greeter() {
            Greeted::Login(u) => { quick_fails = 0; session(&u); }
            Greeted::Failed => {
                if t.elapsed() < Duration::from_secs(15) { quick_fails += 1; } else { quick_fails = 0; }
                if quick_fails >= 3 { console(); }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

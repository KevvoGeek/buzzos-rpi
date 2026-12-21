//! buzz-unlock — comprueba la contraseña del usuario que lo ejecuta (setuid root), para la pantalla de bloqueo.
//!   buzz-unlock          contraseña por la entrada estándar; sale con 0 si es correcta, y si no escribe el motivo
//!   buzz-unlock --can    0 si ese usuario puede desbloquear con contraseña (para no bloquear a quien no tiene)
//! No admite comprobar a otros usuarios y cada fallo espera, así que no sirve para adivinar contraseñas deprisa.
#[path = "../auth.rs"]
mod auth;
use std::io::Read;

fn main() {
    let uid = unsafe { libc::getuid() };
    let name = unsafe { let p = libc::getpwuid(uid); if p.is_null() { None } else { Some(std::ffi::CStr::from_ptr((*p).pw_name).to_string_lossy().into_owned()) } };
    let Some(name) = name else { println!("Usuario desconocido"); std::process::exit(1) };
    if std::env::args().nth(1).as_deref() == Some("--can") {
        let ok = std::fs::read_to_string("/etc/shadow").unwrap_or_default().lines().any(|l| { let mut f = l.split(':'); f.next() == Some(&name) && f.next().is_some_and(|h| h.starts_with('$')) });
        std::process::exit(!ok as i32);
    }
    let mut pw = String::new();
    if std::io::stdin().take(1024).read_to_string(&mut pw).is_err() { println!("La contraseña no es correcta"); std::process::exit(1); }
    if let Err(e) = auth::check_password(&name, &pw) { std::thread::sleep(std::time::Duration::from_secs(1)); println!("{e}"); std::process::exit(1); }
}

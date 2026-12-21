//! Usuarios y contraseñas (/etc/shadow): lo usan buzz-dm y buzz-unlock, los dos como root.
use std::{ffi::{CStr, CString}, fs};

#[link(name = "crypt")]
extern "C" {
    fn crypt(key: *const libc::c_char, setting: *const libc::c_char) -> *mut libc::c_char;
}

#[allow(dead_code)]
pub struct Pw { pub name: String, pub uid: u32, pub gid: u32, pub home: String, pub shell: String }

pub fn getpw(name: &str) -> Option<Pw> {
    let c = CString::new(name).ok()?;
    unsafe {
        let p = libc::getpwnam(c.as_ptr());
        if p.is_null() { return None; }
        let s = |x: *const libc::c_char| CStr::from_ptr(x).to_string_lossy().into_owned();
        Some(Pw { name: s((*p).pw_name), uid: (*p).pw_uid, gid: (*p).pw_gid, home: s((*p).pw_dir), shell: s((*p).pw_shell) })
    }
}

/// ¿Puede entrar este usuario con esta contraseña?
pub fn check_password(user: &str, password: &str) -> Result<(), String> {
    let pw = getpw(user).ok_or("Ese usuario no existe")?;
    if pw.shell.ends_with("nologin") || pw.shell.ends_with("false") { return Err("Ese usuario no puede iniciar sesión".into()); }
    let shadow = fs::read_to_string("/etc/shadow").map_err(|e| format!("no se puede leer /etc/shadow: {e}"))?;
    let hash = shadow.lines().find_map(|l| { let f: Vec<&str> = l.split(':').collect(); (f.first() == Some(&user)).then(|| f.get(1).unwrap_or(&"").to_string()) })
        .ok_or("Ese usuario no tiene contraseña configurada")?;
    if hash.is_empty() { return if password.is_empty() { Ok(()) } else { Err("La contraseña no es correcta".into()) }; }
    if hash.starts_with('!') || hash.starts_with('*') { return Err("La cuenta está bloqueada".into()); }
    let (k, s) = (CString::new(password).map_err(|_| "contraseña no válida")?, CString::new(hash.as_str()).unwrap());
    let out = unsafe { crypt(k.as_ptr(), s.as_ptr()) };
    if out.is_null() { return Err("No se pudo comprobar la contraseña".into()); }
    let got = unsafe { CStr::from_ptr(out) }.to_string_lossy();
    if !got.starts_with('*') && got == hash { Ok(()) } else { Err("La contraseña no es correcta".into()) }
}

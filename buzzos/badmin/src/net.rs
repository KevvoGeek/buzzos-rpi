//! Carpetas de Windows (`smb-mount IP CARPETA USUARIO DOMINIO NOMBRE`, contraseña por la entrada estándar; `smb-umount CARPETA`) e impresoras (`printer …`)
use crate::{die, media};
use std::{ffi::CString, fs, io::Read, net::IpAddr, process::{Command, Stdio}};
extern "C" { fn mount(s: *const i8, t: *const i8, f: *const i8, fl: u64, d: *const std::ffi::c_void) -> i32; fn umount2(t: *const i8, f: i32) -> i32; }
const NOSUID: u64 = 2; const NODEV: u64 = 4; const NOFOLLOW: i32 = 8;
fn clean(s: &str, max: usize) -> bool { s.len() <= max && !s.chars().any(|c| c.is_control() || "/\\,\"*?<>|:;=".contains(c)) }

pub fn smb_mount(ip: &str, share: &str, user: &str, dom: &str, name: &str, uid: u32, gid: u32) {
    let ip: IpAddr = ip.parse().unwrap_or_else(|_| die("dirección no válida")); if share.is_empty() || !clean(share, 80) || !clean(user, 104) || !clean(dom, 64) || !clean(name, 64) { die("hay caracteres no válidos en el nombre"); }
    let mut pw = String::new(); let _ = std::io::stdin().take(1024).read_to_string(&mut pw); let pw = pw.trim_end_matches('\n'); if pw.chars().any(char::is_control) { die("contraseña no válida"); }
    let who = media::user_of(uid); let base = format!("/run/media/{who}"); fs::create_dir_all(&base).unwrap_or_else(|e| die(&e.to_string()));
    let label = media::safe_label(&format!("{share} en {}", if name.is_empty() { ip.to_string() } else { name.into() })).unwrap_or_else(|| die("nombre no válido"));
    let unc = format!("//{}/{share}", if ip.is_ipv6() { format!("{}.ipv6-literal.net", ip.to_string().replace(':', "-")) } else { ip.to_string() });
    let dir = (1..100).map(|i| if i == 1 { format!("{base}/{label}") } else { format!("{base}/{label} ({i})") }).find(|d| fs::create_dir(d).is_ok()).unwrap_or_else(|| die("no se pudo crear la carpeta"));
    // la coma separa opciones: dentro de la contraseña va doble
    let auth = if user.is_empty() { "guest,user=,pass=".to_string() } else { format!("user={user},pass={}", pw.replace(',', ",,")) };
    // file_mode: lo que haya allí solo lo ve quien lo abre. «vers=default» va de SMB 2.1 a 3.1.1; el 1 no existe en este núcleo
    let o = format!("ip={ip},unc=\\\\{}\\{share},{auth}{},uid={uid},gid={gid},forceuid,forcegid,file_mode=0600,dir_mode=0700,iocharset=utf8,soft", &unc[2..].split('/').next().unwrap(), if dom.is_empty() { String::new() } else { format!(",domain={dom}") });
    let c = |s: &str| CString::new(s).unwrap_or_else(|_| die("nombre no válido")); let (s, t, f, d) = (c(&unc), c(&dir), c("cifs"), c(&o));
    let _ = Command::new("/usr/sbin/modprobe").arg("cifs").env_clear().stderr(Stdio::null()).status();
    if unsafe { mount(s.as_ptr() as _, t.as_ptr() as _, f.as_ptr() as _, NOSUID | NODEV, d.as_ptr() as _) } != 0 {
        let e = std::io::Error::last_os_error(); let _ = fs::remove_dir(&dir);
        die(match e.raw_os_error() { Some(13 | 1) => "el usuario o la contraseña no son correctos, o no tiene permiso", Some(2 | 6) => "esa carpeta no está compartida en ese equipo", Some(110 | 111 | 112 | 113 | 115) => "el equipo no responde: comprueba que está encendido y comparte archivos", Some(95 | 22) => "el equipo solo ofrece SMB 1, que no es seguro", Some(19) => "reinicia el equipo para terminar la actualización", _ => &*Box::leak(format!("no se pudo conectar: {e}").into_boxed_str()) });
    }
    println!("{dir}");
}
pub fn smb_umount(dir: &str, uid: u32) {
    let pre = format!("/run/media/{}/", media::user_of(uid)); if !dir.starts_with(&pre) || dir[pre.len()..].contains('/') { die("esa carpeta no es de red"); }
    let m = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(); if !m.lines().any(|l| { let (a, b) = l.split_once(" - ").unwrap_or((l, "")); a.split(' ').nth(4).map(media::unescape).as_deref() == Some(dir) && b.split(' ').next() == Some("cifs") }) { die("esa carpeta no está conectada"); }
    let c = CString::new(dir).unwrap_or_else(|_| die("carpeta no válida")); if unsafe { umount2(c.as_ptr() as _, NOFOLLOW) } != 0 { die(if std::io::Error::last_os_error().raw_os_error() == Some(16) { "hay archivos abiertos: cierra los programas que los usan" } else { "no se pudo desconectar" }); } let _ = fs::remove_dir(dir); println!("ok");
}

fn queue(n: &str) -> bool { !n.is_empty() && n.len() <= 100 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && !n.starts_with('-') }
fn uri(u: &str) -> bool { ["ipp://", "ipps://", "usb://", "socket://", "lpd://"].iter().any(|p| u.starts_with(p)) && u.len() < 400 && u.chars().all(|c| c.is_ascii_alphanumeric() || "/:.-_?=&%+[]~".contains(c)) }
/// printer add COLA URI MODELO DESCRIPCIÓN · remove COLA · default COLA · find
pub fn printer(a: &[String]) {
    let v: Vec<&str> = a.iter().map(String::as_str).collect(); let sh = |p: &str, a: &[&str]| { let o = Command::new(p).args(a).env_clear().env("PATH", "/usr/sbin:/usr/bin").env("LC_ALL", "C").stdin(Stdio::null()).output().unwrap_or_else(|e| die(&e.to_string())); if !o.status.success() { die(String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("lpadmin: ")); } String::from_utf8_lossy(&o.stdout).into_owned() };
    match v[..] {
        ["add", q, u, m, d] if queue(q) && uri(u) && ["everywhere", "drv:///sample.drv/generpcl.ppd", "drv:///sample.drv/generic.ppd", "drv:///sample.drv/laserjet.ppd", "drv:///sample.drv/deskjet.ppd"].contains(&m) && d.len() <= 200 && !d.chars().any(char::is_control) => { sh("/usr/sbin/lpadmin", &["-p", q, "-E", "-v", u, "-m", m, "-D", d, "-o", "printer-is-shared=false", "-o", "printer-error-policy=retry-job"]); }
        ["remove", q] if queue(q) => { sh("/usr/sbin/lpadmin", &["-x", q]); } ["default", q] if queue(q) => { sh("/usr/sbin/lpadmin", &["-d", q]); }
        ["find"] => { print!("{}", sh("/usr/sbin/lpinfo", &["--timeout", "6", "--include-schemes", "usb", "-l", "-v"])); return; }
        _ => die("uso: badmin printer add COLA URI MODELO DESCRIPCIÓN | remove COLA | default COLA | find"),
    } println!("ok");
}
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn nombres() { assert!(clean("Mis fotos", 80) && clean("ñandú$", 80) && !clean("a,uid=0", 80) && !clean("../x", 80) && !clean("a\nb", 80)); assert!(queue("HP_Laser-1") && !queue("-x") && !queue("a b") && !queue("")); assert!(uri("ipp://192.168.1.5:631/ipp/print") && uri("usb://HP/LaserJet%201020?serial=A1") && !uri("file:///etc/shadow") && !uri("ipp://a b") && !uri("ipp://x;y")); }
}

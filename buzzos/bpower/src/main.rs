//! bpower — apaga o reinicia el equipo. Es setuid root y solo lo pueden ejecutar los usuarios del
//! escritorio (grupo video; lo instala root:video 4750), así que no hace falta ser administrador,
//! igual que en otros sistemas cualquier usuario sentado delante del equipo puede apagarlo.
//! Solo acepta exactamente «poweroff», «reboot» o «suspend»: no recibe más argumentos ni usa el entorno.
use std::{os::unix::process::CommandExt, process::{exit, Command}};

extern "C" {
    fn geteuid() -> u32;
    fn setuid(uid: u32) -> i32;
    fn setgid(gid: u32) -> i32;
}

fn die(msg: &str) -> ! { eprintln!("bpower: {msg}"); exit(1) }

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = match args.as_slice() {
        [a] if a == "poweroff" => "-h",
        [a] if a == "reboot" => "-r",
        [a] if a == "suspend" => "suspend",
        _ => die("uso: bpower poweroff|reboot|suspend"),
    };
    if unsafe { geteuid() } != 0 { die("debe instalarse como setuid root (root:video 4750)"); }
    // quien no esté en el grupo del archivo ni siquiera puede ejecutarlo (permisos 4750)
    if unsafe { setgid(0) } != 0 || unsafe { setuid(0) } != 0 { die("setuid"); }
    if flag == "suspend" {
        // suspender a RAM (o «freeze» si el equipo no admite S3); vuelve al despertar
        let st = std::fs::read_to_string("/sys/power/state").unwrap_or_default();
        let mode = if st.split_whitespace().any(|m| m == "mem") { "mem" } else if st.split_whitespace().any(|m| m == "freeze") { "freeze" } else { die("este equipo no puede suspenderse") };
        if let Err(e) = std::fs::write("/sys/power/state", mode) { die(&format!("no se pudo suspender: {e}")); }
        return;
    }
    let e = Command::new("/usr/sbin/shutdown").args([flag, "now"]).env_clear().env("PATH", "/usr/sbin:/usr/bin").exec();
    die(&format!("no se pudo ejecutar shutdown: {e}"));
}

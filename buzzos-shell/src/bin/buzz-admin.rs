//! buzz-admin ORDEN [ARGUMENTOS…] — abre un programa como administrador; el escritorio pregunta «Sí» o «No».
//! Sale con 0 si se abrió, 1 si se dijo que no o falló, y 3 si no hay un escritorio que pueda preguntar.
use std::{io::{BufRead, BufReader, Write}, os::unix::net::UnixStream, path::PathBuf, process::exit};

fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() || a[0].starts_with('-') { eprintln!("uso: buzz-admin ORDEN [ARGUMENTOS…]"); exit(2); }
    if !a[0].contains('/') {
        let Some(p) = ["/usr/sbin", "/usr/bin"].iter().map(|d| PathBuf::from(d).join(&a[0])).find(|p| p.is_file()) else { eprintln!("buzz-admin: no existe «{}»", a[0]); exit(1) };
        a[0] = p.display().to_string();
    } else if let Ok(p) = std::fs::canonicalize(&a[0]) { a[0] = p.display().to_string(); }
    let Some(mut s) = std::env::var_os("XDG_RUNTIME_DIR").and_then(|d| UnixStream::connect(PathBuf::from(d).join("buzz-shell.sock")).ok()) else { exit(3) };
    let hex = a.iter().map(|x| x.bytes().map(|b| format!("{b:02x}")).collect::<String>()).collect::<Vec<_>>();
    // un argumento vacío se perdería al separar por espacios
    if hex.iter().any(|h| h.is_empty()) { eprintln!("buzz-admin: argumento vacío"); exit(2); }
    let mut r = String::new();
    if writeln!(s, "admin {}", hex.join(" ")).is_err() || BufReader::new(&s).read_line(&mut r).is_err() { exit(3); }
    match r.trim() {
        "ok" => {}
        "cancel" => exit(1),
        // el escritorio abierto es anterior a esta función (recién actualizado, sin reiniciar)
        "" | "error orden desconocida" => exit(3),
        "busy" => { eprintln!("buzz-admin: el escritorio está bloqueado o ya está preguntando"); exit(1) }
        e => { eprintln!("buzz-admin: {}", e.trim_start_matches("error ")); exit(1) }
    }
}

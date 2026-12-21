//! Mini interfaz de texto del instalador
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Modo máquina: salida en líneas @ETIQUETA para el instalador gráfico
pub static MACHINE: AtomicBool = AtomicBool::new(false);
pub fn machine() -> bool { MACHINE.load(Ordering::Relaxed) }
fn emit(tag: &str, m: &str) { println!("@{tag} {m}"); let _ = io::stdout().flush(); }

pub const Y: &str = "\x1b[1;33m";
pub const G: &str = "\x1b[1;32m";
pub const R: &str = "\x1b[1;31m";
pub const B: &str = "\x1b[1m";
pub const D: &str = "\x1b[2m";
pub const N: &str = "\x1b[0m";

pub fn header(step: usize, total: usize, title: &str) {
    if machine() { emit("STEP", &format!("{step} {total} {title}")); return; }
    print!("\x1b[2J\x1b[H");
    println!("{Y}  ▄▄▄ BuzzOS ▄▄▄{N}  {D}instalador{N}\n");
    println!("{B}[{step}/{total}] {title}{N}");
    println!("{D}{}{N}", "─".repeat(60));
}

pub fn line(prompt: &str) -> String {
    print!("{Y}›{N} {prompt}");
    let _ = io::stdout().flush();
    let mut s = String::new();
    if io::stdin().read_line(&mut s).unwrap_or(0) == 0 { eprintln!("\nentrada cerrada; abortando"); std::process::exit(1); }
    s.trim().to_string()
}

pub fn ask(prompt: &str, default: &str) -> String {
    let p = if default.is_empty() { format!("{prompt}: ") } else { format!("{prompt} [{D}{default}{N}]: ") };
    let s = line(&p);
    if s.is_empty() { default.to_string() } else { s }
}

pub fn confirm(prompt: &str, default: bool) -> bool {
    loop {
        let s = line(&format!("{prompt} [{}]: ", if default { "S/n" } else { "s/N" })).to_lowercase();
        match s.as_str() {
            "" => return default,
            "s" | "si" | "sí" | "y" | "yes" => return true,
            "n" | "no" => return false,
            _ => println!("responde s o n"),
        }
    }
}

pub fn choose(prompt: &str, opts: &[String], default: usize) -> usize {
    for (i, o) in opts.iter().enumerate() { println!("  {B}{:>2}){N} {o}", i + 1); }
    loop {
        let s = ask(prompt, &(default + 1).to_string());
        match s.parse::<usize>() {
            Ok(n) if n >= 1 && n <= opts.len() => return n - 1,
            _ => println!("{R}opción no válida{N}"),
        }
    }
}

pub fn password(prompt: &str) -> String {
    loop {
        let a = read_hidden(&format!("{prompt}: "));
        if a.is_empty() { println!("{R}la contraseña no puede estar vacía{N}"); continue; }
        let b = read_hidden("Repite la contraseña: ");
        if a == b { return a; }
        println!("{R}no coinciden, inténtalo de nuevo{N}");
    }
}

fn read_hidden(prompt: &str) -> String {
    print!("{Y}›{N} {prompt}");
    let _ = io::stdout().flush();
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        let ok = libc::tcgetattr(0, &mut t) == 0;
        let old = t;
        if ok { t.c_lflag &= !libc::ECHO; libc::tcsetattr(0, libc::TCSANOW, &t); }
        let mut s = String::new();
        let _ = io::stdin().read_line(&mut s);
        if ok { libc::tcsetattr(0, libc::TCSANOW, &old); }
        println!();
        s.trim_end_matches(['\n', '\r']).to_string()
    }
}

pub fn ok(m: &str) { if machine() { emit("OK", m) } else { println!("{G}✔{N} {m}") } }
pub fn info(m: &str) { if machine() { emit("INFO", m) } else { println!("{Y}•{N} {m}") } }

pub fn progress(done: u64, total: u64, label: &str) {
    let pct = if total == 0 { 100 } else { (done * 100 / total).min(100) };
    if machine() { emit("PROGRESS", &format!("{pct} {label}")); return; }
    let w = 40;
    let fill = (pct as usize * w) / 100;
    print!("\r  {Y}{}{D}{}{N} {pct:>3}%  {label:<28}", "█".repeat(fill), "░".repeat(w - fill));
    let _ = io::stdout().flush();
}

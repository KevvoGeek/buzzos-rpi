//! bsvc — gestor de servicios SysV de BuzzOS (/etc/rc.d)
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::{exit, Command};

const RC: &str = "/etc/rc.d";
const G: &str = "\x1b[1;32m";
const R: &str = "\x1b[1;31m";
const Y: &str = "\x1b[1;33m";
const B: &str = "\x1b[1m";
const N: &str = "\x1b[0m";

fn rc() -> PathBuf { PathBuf::from(std::env::var("BSVC_RC").unwrap_or(RC.into())) }
fn initd() -> PathBuf { rc().join("init.d") }

fn die(m: &str) -> ! { eprintln!("{R}error:{N} {m}"); exit(1) }

/// Servicios disponibles (scripts ejecutables en init.d, salvo los auxiliares)
fn services() -> Vec<String> {
    let skip = ["functions", "rc", "README"];
    let mut v: Vec<String> = fs::read_dir(initd()).map(|d| d.flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !skip.contains(&n.as_str()) && !n.ends_with('~')).collect()).unwrap_or_default();
    v.sort();
    v
}

fn check_exists(s: &str) {
    if !initd().join(s).exists() { die(&format!("servicio '{s}' no existe en {}", initd().display())); }
}

/// Lee una cabecera LSB (Default-Start, Short-Description...)
fn lsb(s: &str, key: &str) -> Option<String> {
    let body = fs::read_to_string(initd().join(s)).ok()?;
    body.lines().find_map(|l| l.strip_prefix(&format!("# {key}:")).map(|v| v.trim().to_string()))
}

/// Enlaces S/K existentes de un servicio: (runlevel, nombre del enlace)
fn links(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for lvl in ["0", "1", "2", "3", "4", "5", "6", "S"] {
        let d = rc().join(format!("rc{lvl}.d"));
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.len() > 3 && &n[3..] == s && (n.starts_with('S') || n.starts_with('K')) {
                    out.push((lvl.to_string(), n));
                }
            }
        }
    }
    out
}

fn enabled_levels(s: &str) -> Vec<String> {
    links(s).into_iter().filter(|(_, n)| n.starts_with('S')).map(|(l, _)| l).collect()
}

fn run(s: &str, action: &str) -> i32 {
    check_exists(s);
    Command::new(initd().join(s)).arg(action).status().map(|st| st.code().unwrap_or(1)).unwrap_or_else(|e| die(&e.to_string()))
}

/// ¿Está en ejecución? Usa `status` del script y lo interpreta por su código / texto
fn is_running(s: &str) -> Option<bool> {
    let out = Command::new(initd().join(s)).arg("status").output().ok()?;
    let txt = String::from_utf8_lossy(&out.stdout).to_lowercase() + &String::from_utf8_lossy(&out.stderr).to_lowercase();
    if txt.contains("usage") { return None; }
    if txt.contains("not running") || txt.contains("stopped") { return Some(false); }
    if txt.contains("running") { return Some(true); }
    Some(out.status.success())
}

fn enable(s: &str, prio: Option<u32>, levels: Option<String>) {
    check_exists(s);
    let start: Vec<String> = levels.or_else(|| lsb(s, "Default-Start")).unwrap_or("3 4 5".into())
        .split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()).map(String::from).collect();
    let stop: Vec<String> = lsb(s, "Default-Stop").unwrap_or("0 1 6".into())
        .split_whitespace().map(String::from).collect();
    let p = prio.unwrap_or(50).min(99);
    disable(s, true);
    for l in &start {
        let link = rc().join(format!("rc{l}.d")).join(format!("S{p:02}{s}"));
        let _ = fs::create_dir_all(link.parent().unwrap());
        symlink(format!("../init.d/{s}"), &link).unwrap_or_else(|e| die(&format!("{}: {e}", link.display())));
    }
    for l in &stop {
        let link = rc().join(format!("rc{l}.d")).join(format!("K{:02}{s}", 100 - p.max(1)));
        let _ = fs::create_dir_all(link.parent().unwrap());
        let _ = symlink(format!("../init.d/{s}"), &link);
    }
    println!("{G}✔{N} {s} habilitado en los niveles {} (prioridad {p:02})", start.join(" "));
}

fn disable(s: &str, quiet: bool) {
    check_exists(s);
    let l = links(s);
    for (lvl, n) in &l { let _ = fs::remove_file(rc().join(format!("rc{lvl}.d")).join(n)); }
    if !quiet { println!("{Y}✘{N} {s} deshabilitado ({} enlaces eliminados)", l.len()); }
}

fn list() {
    println!("{B}{:<16} {:<10} {:<14} {}{N}", "SERVICIO", "ESTADO", "NIVELES", "DESCRIPCIÓN");
    for s in services() {
        let lv = enabled_levels(&s);
        let st = match is_running(&s) {
            Some(true) => format!("{G}activo{N}    "),
            Some(false) => format!("{R}parado{N}    "),
            None => "-         ".into(),
        };
        let desc = lsb(&s, "Short-Description").unwrap_or_default();
        println!("{:<16} {st} {:<14} {desc}", s, if lv.is_empty() { "-".into() } else { lv.join(",") });
    }
}

fn usage() -> ! {
    println!("bsvc — gestor de servicios de BuzzOS

uso: bsvc <orden> [servicio]
  list                      lista servicios, estado y niveles de ejecución
  start|stop|restart|reload|status <svc>
  enable <svc> [-p NN] [-l 345]   arranca el servicio al iniciar
  disable <svc>             deja de arrancarlo al iniciar
  runlevel                  muestra el nivel de ejecución actual");
    exit(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    let svc = || args.get(1).cloned().unwrap_or_else(|| die("falta el nombre del servicio"));
    let is_root = unsafe { geteuid() } == 0;
    let need_root = |c: &str| if !is_root { die(&format!("'{c}' requiere root")) };
    match cmd.as_str() {
        "list" | "ls" => list(),
        "start" | "stop" | "restart" | "reload" => { need_root(cmd); exit(run(&svc(), cmd)) }
        "status" => exit(run(&svc(), "status")),
        "enable" => {
            need_root(cmd);
            let (mut prio, mut levels) = (None, None);
            let mut it = args.iter().skip(2);
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-p" | "--priority" => prio = it.next().and_then(|v| v.parse().ok()),
                    "-l" | "--levels" => levels = it.next().cloned(),
                    _ => die(&format!("opción desconocida {a}")),
                }
            }
            enable(&svc(), prio, levels)
        }
        "disable" => { need_root(cmd); disable(&svc(), false) }
        "runlevel" => { let _ = Command::new("runlevel").status(); }
        "-h" | "--help" | "help" => usage(),
        c => die(&format!("orden desconocida '{c}' (bsvc help)")),
    }
}

extern "C" { fn geteuid() -> u32; }

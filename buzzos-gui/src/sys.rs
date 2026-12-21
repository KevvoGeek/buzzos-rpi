//! Acceso al sistema: /proc, base de datos de bpm y servicios SysV
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::process::Command;

// ------------------------------------------------------------------ CPU y memoria

#[derive(Clone, Copy, Default)]
pub struct CpuTimes { pub busy: u64, pub total: u64 }

/// Tiempos de CPU: índice 0 = total, 1.. = cada núcleo
pub fn cpu_times() -> Vec<CpuTimes> {
    fs::read_to_string("/proc/stat").unwrap_or_default().lines()
        .filter(|l| l.starts_with("cpu"))
        .map(|l| {
            let v: Vec<u64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
            let total: u64 = v.iter().take(8).sum();
            CpuTimes { busy: total - idle, total }
        }).collect()
}

pub fn cpu_usage(prev: &[CpuTimes], now: &[CpuTimes]) -> Vec<f32> {
    now.iter().zip(prev).map(|(n, p)| {
        let dt = n.total.saturating_sub(p.total);
        if dt == 0 { 0.0 } else { n.busy.saturating_sub(p.busy) as f32 / dt as f32 }
    }).collect()
}

pub struct Mem { pub total: u64, pub used: u64, pub swap_total: u64, pub swap_used: u64 }

pub fn mem() -> Mem {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let g = |k: &str| s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
    Mem { total: g("MemTotal:"), used: g("MemTotal:") - g("MemAvailable:"), swap_total: g("SwapTotal:"), swap_used: g("SwapTotal:") - g("SwapFree:") }
}

pub fn uptime() -> String {
    let s = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let secs = s.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    format!("{}d {}h {}m", secs / 86400, secs % 86400 / 3600, secs % 3600 / 60)
}

pub fn loadavg() -> String {
    fs::read_to_string("/proc/loadavg").unwrap_or_default().split_whitespace().take(3).collect::<Vec<_>>().join("  ")
}

pub fn os_name() -> String {
    fs::read_to_string("/etc/os-release").unwrap_or_default().lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or("BuzzOS".into())
}

// ------------------------------------------------------------------ procesos

#[derive(Clone)]
pub struct Proc { pub pid: u32, pub name: String, pub user: String, pub ticks: u64, pub rss: u64, pub cpu: f32, pub state: char }

fn users() -> HashMap<u32, String> {
    fs::read_to_string("/etc/passwd").unwrap_or_default().lines().filter_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        Some((f.get(2)?.parse().ok()?, f[0].to_string()))
    }).collect()
}

pub fn processes(prev: &HashMap<u32, u64>, dt_ticks: u64) -> Vec<Proc> {
    let users = users();
    let page = 4096u64;
    let mut v = Vec::new();
    for e in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let (Some(a), Some(b)) = (stat.find('('), stat.rfind(')')) else { continue };
        let name = stat[a + 1..b].to_string();
        let rest: Vec<&str> = stat[b + 2..].split_whitespace().collect();
        let state = rest.first().and_then(|s| s.chars().next()).unwrap_or('?');
        let ticks = rest.get(11).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) + rest.get(12).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let rss = rest.get(21).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * page;
        let uid = fs::read_to_string(format!("/proc/{pid}/status")).ok()
            .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u32>().ok()))
            .unwrap_or(0);
        let cpu = match prev.get(&pid) {
            // fracción de un núcleo (como top): dt_ticks son los jiffies de un núcleo en el intervalo
            Some(p) if dt_ticks > 0 => ticks.saturating_sub(*p) as f32 / dt_ticks as f32,
            _ => 0.0,
        };
        v.push(Proc { pid, name, user: users.get(&uid).cloned().unwrap_or(uid.to_string()), ticks, rss, cpu, state });
    }
    v
}

pub fn kill(pid: u32, sig: &str) -> Result<(), String> {
    run("kill", &[&format!("-{sig}"), &pid.to_string()]).map(|_| ())
}

// ------------------------------------------------------------------ bpm

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PkgInfo {
    pub name: String,
    pub version: String,
    #[serde(default)] pub description: String,
    #[serde(default)] pub license: String,
    #[serde(default)] pub depends: Vec<String>,
    #[serde(default)] pub installed_size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepoEntry { #[serde(flatten)] pub info: PkgInfo, #[serde(default)] pub size: u64 }

#[derive(Debug, Deserialize, Default)]
struct RepoIndex { #[serde(default, rename = "package")] packages: Vec<RepoEntry> }

fn bpm_db() -> String { format!("{}/var/lib/bpm", std::env::var("BPM_ROOT").unwrap_or_default().trim_end_matches('/')) }

pub fn installed() -> Vec<PkgInfo> {
    let mut v: Vec<PkgInfo> = fs::read_dir(format!("{}/local", bpm_db())).into_iter().flatten().flatten()
        .filter_map(|e| toml::from_str(&fs::read_to_string(e.path().join("info.toml")).ok()?).ok()).collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

pub fn file_count(name: &str) -> usize {
    fs::read_to_string(format!("{}/local/{name}/files", bpm_db())).map(|s| s.lines().count()).unwrap_or(0)
}

/// (repositorio, entrada) de todos los índices sincronizados
/// La misma comparación de versiones que usa bpm
#[path = "../../buzzos/bpm/src/version.rs"]
pub mod version;

/// Paquetes disponibles, uno por nombre: si está en varios repos, la versión más alta (a igualdad, el primer repo), como bpm
pub fn available() -> Vec<(String, RepoEntry)> {
    let mut v = Vec::new();
    for e in fs::read_dir(format!("{}/sync", bpm_db())).into_iter().flatten().flatten() {
        let repo = e.path().file_stem().unwrap().to_string_lossy().to_string();
        if let Ok(idx) = toml::from_str::<RepoIndex>(&fs::read_to_string(e.path()).unwrap_or_default()) {
            v.extend(idx.packages.into_iter().map(|p| (repo.clone(), p)));
        }
    }
    v.sort_by(|a: &(String, RepoEntry), b| a.1.info.name.cmp(&b.1.info.name)
        .then_with(|| version::cmp(&b.1.info.version, &a.1.info.version)).then_with(|| a.0.cmp(&b.0)));
    v.dedup_by(|b, a| a.1.info.name == b.1.info.name);
    v
}

/// Paquetes instalados con una versión más nueva en los repositorios (lo que haría «bpm upgrade»)
pub fn upgrades() -> Vec<RepoEntry> {
    let have: std::collections::HashMap<String, String> = installed().into_iter().map(|p| (p.name, p.version)).collect();
    available().into_iter().map(|(_, e)| e).filter(|e| have.get(&e.info.name).is_some_and(|v| version::cmp(&e.info.version, v).is_gt())).collect()
}

// ------------------------------------------------------------------ servicios

#[derive(Clone)]
pub struct Service { pub name: String, pub desc: String, pub running: Option<bool>, pub levels: Vec<String> }

const RC: &str = "/etc/rc.d";

pub fn services() -> Vec<Service> {
    let skip = ["functions", "rc", "README"];
    let mut names: Vec<String> = fs::read_dir(format!("{RC}/init.d")).into_iter().flatten().flatten()
        .map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !skip.contains(&n.as_str())).collect();
    names.sort();
    names.into_iter().map(|name| {
        let body = fs::read_to_string(format!("{RC}/init.d/{name}")).unwrap_or_default();
        let desc = body.lines().find_map(|l| l.strip_prefix("# Short-Description:").map(|v| v.trim().to_string())).unwrap_or_default();
        let mut levels = Vec::new();
        for l in ["S", "1", "2", "3", "4", "5"] {
            if fs::read_dir(format!("{RC}/rc{l}.d")).into_iter().flatten().flatten()
                .any(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with('S') && n.get(3..) == Some(name.as_str()) }) {
                levels.push(l.to_string());
            }
        }
        let running = Command::new(format!("{RC}/init.d/{name}")).arg("status").output().ok().and_then(|o| {
            let t = (String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr)).to_lowercase();
            if t.contains("usage") { None } else if t.contains("not running") || t.contains("stopped") { Some(false) }
            else if t.contains("running") { Some(true) } else { Some(o.status.success()) }
        });
        Service { name, desc, running, levels }
    }).collect()
}

// ------------------------------------------------------------------ utilidades

pub fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    let out = strip_ansi(&out);
    if o.status.success() { Ok(out) } else { Err(out) }
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' { while let Some(n) = it.next() { if n.is_ascii_alphabetic() { break; } } } else { out.push(c); }
    }
    out
}

pub fn is_root() -> bool { unsafe { libc_geteuid() == 0 } }
extern "C" { #[link_name = "geteuid"] fn libc_geteuid() -> u32; }

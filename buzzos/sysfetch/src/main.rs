//! sysfetch — información del sistema con el logo de BuzzOS
use std::fs;

const LOGO: &[&str] = &[
    r"      \   /       ",
    r"     .-'-'-.      ",
    r"  __/ ( o o)\__   ",
    r" /==\  \___/ /==\ ",
    r" \==/ /|||||\ \==/",
    r"     | ||||| |    ",
    r"      \|||||/     ",
    r"       '---'      ",
    r"   B u z z O S    ",
];

fn read(p: &str) -> String { fs::read_to_string(p).unwrap_or_default() }

fn os_release(key: &str) -> Option<String> {
    read("/etc/os-release").lines().find_map(|l| {
        l.strip_prefix(&format!("{key}=")).map(|v| v.trim_matches('"').to_string())
    })
}

fn uptime() -> String {
    let secs = read("/proc/uptime").split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    let mut s = String::new();
    if d > 0 { s += &format!("{d}d "); }
    if h > 0 { s += &format!("{h}h "); }
    s + &format!("{m}m")
}

fn mem() -> String {
    let info = read("/proc/meminfo");
    let get = |k: &str| info.lines().find(|l| l.starts_with(k))
        .and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let (total, avail) = (get("MemTotal:"), get("MemAvailable:"));
    format!("{} MiB / {} MiB", (total - avail) / 1024, total / 1024)
}

fn cpu() -> String {
    let info = read("/proc/cpuinfo");
    let model = info.lines().find(|l| l.starts_with("model name"))
        .and_then(|l| l.split(':').nth(1)).map(|s| s.trim().to_string()).unwrap_or("desconocida".into());
    let n = info.lines().filter(|l| l.starts_with("processor")).count();
    format!("{model} ({n})")
}

fn packages() -> String {
    let bpm = fs::read_dir("/var/lib/bpm/local").map(|d| d.count()).unwrap_or(0);
    format!("{bpm} (bpm)")
}

fn disk() -> String {
    // statvfs vía libc de musl
    #[repr(C)]
    struct Statvfs { bsize: u64, frsize: u64, blocks: u64, bfree: u64, bavail: u64, files: u64, ffree: u64, favail: u64, fsid: u64, flag: u64, namemax: u64, spare: [i32; 6] }
    extern "C" { fn statvfs(path: *const u8, buf: *mut Statvfs) -> i32; }
    let mut s: Statvfs = unsafe { std::mem::zeroed() };
    if unsafe { statvfs(b"/\0".as_ptr(), &mut s) } != 0 { return "-".into(); }
    let gib = |b: u64| b as f64 * s.frsize as f64 / 1073741824.0;
    format!("{:.1} GiB / {:.1} GiB", gib(s.blocks - s.bfree), gib(s.blocks))
}

fn main() {
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or("root".into());
    let host = read("/proc/sys/kernel/hostname").trim().to_string();
    let title = format!("{user}@{host}");
    let kernel = read("/proc/sys/kernel/osrelease").trim().to_string();
    let shell = std::env::var("SHELL").unwrap_or("-".into());
    let shell = shell.rsplit('/').next().unwrap_or("-").to_string();
    let term = std::env::var("TERM").unwrap_or("-".into());
    let init = fs::read_link("/proc/1/exe").map(|p| p.file_name().unwrap().to_string_lossy().to_string()).unwrap_or("init".into());
    let info: Vec<(String, String)> = vec![
        (title.clone(), String::new()),
        ("-".repeat(title.len()), String::new()),
        ("SO".into(), os_release("PRETTY_NAME").unwrap_or("BuzzOS".into())),
        ("Kernel".into(), kernel),
        ("Uptime".into(), uptime()),
        ("Paquetes".into(), packages()),
        ("Shell".into(), shell),
        ("Terminal".into(), term),
        ("Init".into(), init),
        ("CPU".into(), cpu()),
        ("Memoria".into(), mem()),
        ("Disco (/)".into(), disk()),
    ];
    let (y, c, r, b) = ("\x1b[1;33m", "\x1b[1;36m", "\x1b[0m", "\x1b[1m");
    let rows = LOGO.len().max(info.len() + 2);
    for i in 0..rows {
        let logo = LOGO.get(i).copied().unwrap_or("                  ");
        let line = match info.get(i) {
            Some((k, v)) if v.is_empty() => format!("{b}{k}{r}"),
            Some((k, v)) => format!("{c}{k}{r}: {v}"),
            None if i == info.len() + 1 => (40..48).map(|n| format!("\x1b[{n}m   ")).collect::<String>() + r,
            None => String::new(),
        };
        println!("{y}{logo}{r}  {line}");
    }
}

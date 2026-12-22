//! Lo que pasa ahora en el router: carga, temperatura, internet y equipos conectados
use crate::conf::Conf;
use serde::Serialize;
use std::{collections::BTreeMap, fs, process::Command};

#[derive(Serialize, Default)]
pub struct Estado { pub nombre: String, pub version: String, pub modelo: String, pub encendido: u64, pub cpu: [u64; 2], pub memoria: [u64; 2], pub disco: [u64; 2], pub temperatura: f32, pub hora: u64, pub wan: Red, pub lan: Red, pub equipos: Vec<Visto>, pub puertos: Vec<String>, pub pendiente: Option<u64>, pub demo: bool, pub acelera: bool }
#[derive(Serialize, Default)]
pub struct Red { pub interfaz: String, pub ip: String, pub ip6: String, pub activa: bool, pub rx: u64, pub tx: u64 }
#[derive(Serialize, Default, Clone)]
pub struct Visto { pub mac: String, pub ip: String, pub nombre: String, pub conectado: bool }

fn rd(p: &str) -> String { fs::read_to_string(p).unwrap_or_default().trim_end_matches(['\n', '\0']).to_string() }
fn red(i: &str) -> Red {
    let d = format!("/sys/class/net/{i}"); let n = |f: &str| rd(&format!("{d}/statistics/{f}")).parse().unwrap_or(0);
    let o = Command::new("ip").args(["-4", "-o", "addr", "show", "dev", i]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let ip = o.split_whitespace().skip_while(|w| *w != "inet").nth(1).unwrap_or("").to_string();
    let o = Command::new("ip").args(["-6", "-o", "addr", "show", "dev", i, "scope", "global"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let ip6 = o.lines().filter(|l| !l.contains("deprecated")).find_map(|l| l.split_whitespace().skip_while(|w| *w != "inet6").nth(1)).unwrap_or("").to_string();
    Red { interfaz: i.into(), ip6, activa: !ip.is_empty() && rd(&format!("{d}/carrier")) != "0", ip, rx: n("rx_bytes"), tx: n("tx_bytes") }
}
/// Equipos con dirección prestada y los que contestan en la red de casa
pub fn vistos(c: &Conf, leases: &str, neigh: &str) -> Vec<Visto> {
    let mut v: BTreeMap<String, Visto> = BTreeMap::new();
    for l in leases.lines() { let f: Vec<_> = l.split(' ').collect(); if f.len() >= 4 && crate::conf::mac(f[1]) { v.insert(f[1].into(), Visto { mac: f[1].into(), ip: f[2].into(), nombre: if f[3] == "*" { String::new() } else { f[3].chars().filter(|c| !c.is_control()).take(63).collect() }, conectado: false }); } }
    for l in neigh.lines() { let f: Vec<_> = l.split_whitespace().collect(); let Some(m) = f.iter().position(|x| *x == "lladdr").and_then(|i| f.get(i + 1)) else { continue };
        let on = f.last().is_some_and(|s| ["REACHABLE", "DELAY", "PROBE", "STALE"].contains(s)); let e = v.entry(m.to_string()).or_insert_with(|| Visto { mac: m.to_string(), ip: f[0].into(), ..Default::default() }); e.conectado |= on; }
    for q in &c.equipos { let e = v.entry(q.mac.clone()).or_insert_with(|| Visto { mac: q.mac.clone(), ip: q.ip.clone(), ..Default::default() }); if !q.nombre.is_empty() { e.nombre = q.nombre.clone(); } }
    v.into_values().collect()
}
/// La tabla de rutas de verdad (las primeras 500: con BGP puede haber un millón)
pub fn rutas(demo: bool) -> serde_json::Value {
    use std::io::{BufRead, BufReader};
    let mut v = vec![]; let mut n = 0u64;
    let mut add = |f: &str, l: &str| { n += 1; if v.len() >= 500 { return; } let w: Vec<_> = l.split_whitespace().collect(); let g = |k: &str| w.iter().position(|x| *x == k).and_then(|i| w.get(i + 1)).unwrap_or(&"").to_string();
        let kind = ["unreachable", "blackhole", "prohibit"].contains(w.first().unwrap_or(&"")); let d = w.get(kind as usize).unwrap_or(&"").to_string();
        if f == "-6" && (d.starts_with("fe80:") || d.starts_with("ff00:")) { n -= 1; return; }
        v.push(serde_json::json!({ "destino": if d == "default" { if f == "-4" { "0.0.0.0/0".into() } else { "::/0".to_string() } } else { d }, "via": if kind { "no se reenvía".into() } else { g("via") }, "dev": g("dev"), "origen": match g("proto").as_str() { "77" => "Tuya", "bird" => "BGP", "kernel" => "Conectada", "dhcp" | "ra" => "Operadora", _ => "Sistema" }, "metrica": g("metric") })); };
    if demo { for (f, l) in [("-4", "default via 203.0.113.1 dev eth0 proto dhcp metric 1002"), ("-4", "192.168.77.0/24 dev br0 proto kernel scope link"), ("-4", "203.0.113.0/24 dev eth0 proto dhcp scope link"), ("-6", "2001:db8:1::/64 dev br0 proto kernel metric 256"), ("-6", "default via fe80::1 dev eth0 proto ra metric 1002")] { add(f, l); } }
    else { for f in ["-4", "-6"] { let Ok(mut c) = Command::new("ip").args([f, "route", "show"]).stdout(std::process::Stdio::piped()).spawn() else { continue }; for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) { add(f, &l); } let _ = c.wait(); } }
    serde_json::json!({ "total": n, "rutas": v })
}
pub fn estado(c: &Conf, demo: bool) -> Estado {
    let cpu = { let s = rd("/proc/stat"); let v: Vec<u64> = s.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect(); let t: u64 = v.iter().sum(); [t - v.get(3).unwrap_or(&0) - v.get(4).unwrap_or(&0), t] };
    let mem = { let s = rd("/proc/meminfo"); let g = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).and_then(|l| l.split_whitespace().next()).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 1024; let t = g("MemTotal:"); [t.saturating_sub(g("MemAvailable:")), t] };
    let disco = unsafe { let mut s: libc::statvfs = std::mem::zeroed(); if libc::statvfs(c"/".as_ptr(), &mut s) == 0 { let b = s.f_frsize as u64; [(s.f_blocks as u64 - s.f_bfree as u64) * b, s.f_blocks as u64 * b] } else { [0, 0] } };
    let mut e = Estado { nombre: rd("/etc/hostname"), version: env!("CARGO_PKG_VERSION").into(), modelo: rd("/proc/device-tree/model"), encendido: rd("/proc/uptime").split('.').next().and_then(|s| s.parse().ok()).unwrap_or(0), cpu, memoria: mem, disco,
        acelera: demo || crate::rendimiento::can(), temperatura: rd("/sys/class/thermal/thermal_zone0/temp").parse::<f32>().unwrap_or(0.) / 1000., hora: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()), demo, ..Default::default() };
    // tarjetas de red de cable (las de verdad tienen «device»)
    e.puertos = fs::read_dir("/sys/class/net").into_iter().flatten().flatten().filter(|d| d.path().join("device").exists() && !d.path().join("wireless").exists() && !d.path().join("phy80211").exists() && !d.path().join("dsa").exists()).map(|d| d.file_name().to_string_lossy().into_owned()).collect(); e.puertos.sort();
    if demo {
        e.puertos = vec!["eth0".into(), "eth1".into()];
        let t = e.encendido; let wave = |a: u64, k: u64| a * 1_000_000 * t + (0..t % 600).map(|i| (i * 7919 % 13) * k).sum::<u64>();
        e.nombre = "buzzos-router".into(); e.modelo = "Raspberry Pi 5 Model B".into(); e.temperatura = 47.3; e.wan = Red { interfaz: c.wan_if(), ip: "203.0.113.24/24".into(), ip6: "2001:db8:ffff::24/128".into(), activa: true, rx: wave(4, 900_000), tx: wave(1, 200_000) }; e.lan = Red { interfaz: "br0".into(), ip: format!("{}/24", c.lan.ip), ip6: "2001:db8:1::1/64".into(), activa: true, rx: 0, tx: 0 };
        e.equipos = vistos(c, "0 aa:bb:cc:00:11:01 192.168.77.101 movil-de-ana *\n0 aa:bb:cc:00:11:02 192.168.77.102 portatil *\n0 aa:bb:cc:00:11:03 192.168.77.103 tele *\n0 aa:bb:cc:00:11:04 192.168.77.104 * *", "192.168.77.101 dev br0 lladdr aa:bb:cc:00:11:01 REACHABLE\n192.168.77.102 dev br0 lladdr aa:bb:cc:00:11:02 STALE\n192.168.77.103 dev br0 lladdr aa:bb:cc:00:11:03 FAILED");
        return e;
    }
    e.wan = red(&c.wan_if()); e.lan = red("br0");
    let n = Command::new("ip").args(["-4", "neigh", "show", "dev", "br0"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    e.equipos = vistos(c, &fs::read_to_string("/var/lib/brouter/prestadas").unwrap_or_default(), &n); e
}
#[cfg(test)]
mod tests {
    #[test]
    fn equipos() {
        let mut c = super::Conf::default(); c.equipos = vec![crate::conf::Equipo { mac: "aa:bb:cc:00:11:01".into(), nombre: "nas".into(), ..Default::default() }];
        let v = super::vistos(&c, "9 aa:bb:cc:00:11:01 192.168.77.101 x *\nbasura", "192.168.77.9 dev br0 lladdr aa:bb:cc:00:11:09 STALE\n192.168.77.101 dev br0 lladdr aa:bb:cc:00:11:01 FAILED\n192.168.77.7 dev br0 FAILED");
        assert_eq!(v.iter().map(|e| (e.nombre.as_str(), e.conectado)).collect::<Vec<_>>(), [("nas", false), ("", true)]);
    }
}

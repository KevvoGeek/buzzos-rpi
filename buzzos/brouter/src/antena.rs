//! Las antenas Wi-Fi del router: la de la placa y las que se enchufen por USB. Se recuerda la elegida por su MAC, porque el
//! núcleo reparte los nombres (wlan0, wlan1) según cuál aparezca antes
use crate::{apply::{log, sh}, conf::*};
use serde::Serialize;
use std::{collections::HashMap, path::Path, sync::Mutex};

#[derive(Serialize, Default, Clone, Debug, PartialEq)]
pub struct Antena { pub puerto: String, pub mac: String, pub nombre: String, pub driver: String, pub placa: bool, pub ap: bool, pub canales2: Vec<u8>, pub canales5: Vec<u8>, #[serde(skip)] pub ht40: [bool; 2], #[serde(skip)] pub sgi: [[bool; 2]; 2], #[serde(skip)] pub vht: bool, #[serde(skip)] pub tiene5: bool }

/// Lo que cuenta `iw phy NOMBRE info`
fn parse(t: &str, a: &mut Antena) {
    let mut band = 0; let mut ok = vec![];
    for l in t.lines().map(str::trim) {
        if l == "* AP" { a.ap = true; } if let Some(n) = l.strip_prefix("Band ") { band = n.trim_end_matches(':').parse().unwrap_or(0); }
        if band != 1 && band != 2 { continue; } let i = band - 1;
        match l { "HT20/HT40" => a.ht40[i] = true, "RX HT20 SGI" => a.sgi[i][0] = true, "RX HT40 SGI" => a.sgi[i][1] = true, _ => {} } if band == 2 && l.starts_with("VHT Capabilities") { a.vht = true; }
        if let Some((_, r)) = l.split_once(" MHz [") { a.tiene5 |= band == 2; let Some((n, r)) = r.split_once(']') else { continue }; if let Ok(n) = n.parse::<u8>() { if !["disabled", "no IR", "radar"].iter().any(|x| r.contains(x)) { ok.push((band, n)); } } }
    }
    a.canales2 = (1..=13).filter(|n| ok.contains(&(1, *n))).collect();
    // a 80 MHz hacen falta los cuatro canales del grupo
    a.canales5 = [[36, 40, 44, 48], [149, 153, 157, 161]].into_iter().filter(|g| g.iter().all(|n| ok.contains(&(2, *n)))).flatten().collect(); if a.tiene5 && a.canales5.is_empty() { a.canales5 = vec![36, 40, 44, 48]; }
}
fn ifaces() -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| Path::new(&format!("/sys/class/net/{n}/phy80211")).exists()).collect(); v.sort(); v }
fn rd(p: String) -> String { std::fs::read_to_string(p).unwrap_or_default().trim().to_string() }
fn base(p: String) -> String { std::fs::canonicalize(p).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default() }
fn on(p: &str, k: &str) -> bool { std::fs::canonicalize(format!("/sys/class/net/{p}/device")).is_ok_and(|p| p.to_string_lossy().contains(k)) }
fn on_board(p: &str) -> bool { !on(p, "/usb") && !on(p, "/pci") }
/// El Wi-Fi integrado del MT7622 (BPI-R64): también se inventa la MAC en cada arranque, y tarda un poco en aparecer
pub fn wmac(p: &str) -> bool { base(format!("/sys/class/net/{p}/device/driver")) == "mt7622-wmac" }
pub fn ready() { if !std::fs::read_to_string("/proc/device-tree/compatible").unwrap_or_default().contains("bpi-r64") { return; } for _ in 0..30 { if ifaces().iter().any(|p| wmac(p)) { return; } std::thread::sleep(std::time::Duration::from_millis(500)); } log("no aparece el Wi-Fi de la placa"); }
fn hw(p: &str) -> String { rd(format!("/sys/class/net/{p}/address")).to_lowercase() }
fn read(p: &str) -> Antena {
    let d = format!("/sys/class/net/{p}/device"); let placa = on_board(p); let usb = [rd(format!("{d}/../manufacturer")), rd(format!("{d}/../product"))].join(" ").trim().to_string();
    let mut a = Antena { puerto: p.into(), mac: hw(p), driver: base(format!("{d}/driver")), placa, nombre: if placa { "La del router".into() } else if on(p, "/pci") && !on(p, "/usb") { "Tarjeta mini PCIe".into() } else if usb.is_empty() { "USB".into() } else { usb.chars().take(60).collect() }, ..Default::default() };
    if let Ok(t) = sh(&["iw", "phy", &rd(format!("/sys/class/net/{p}/phy80211/name")), "info"]) { parse(&t, &mut a); } a
}
pub fn list(demo: bool) -> Vec<Antena> {
    if demo { let a = |p: &str, m: &str, n: &str, placa, c5: &[u8]| Antena { puerto: p.into(), mac: m.into(), nombre: n.into(), driver: if placa { "brcmfmac" } else { "mt7921u" }.into(), placa, ap: true, canales2: (1..=13).collect(), canales5: c5.to_vec(), ..Default::default() }; return vec![a("wlan0", "aa:00:00:00:00:01", "La del router", true, &[36, 40, 44, 48]), a("wlan1", "aa:00:00:00:00:02", "MediaTek Wireless_Device", false, &[36, 40, 44, 48, 149, 153, 157, 161])]; }
    ifaces().iter().map(|p| read(p)).collect()
}
/// Todo lo enchufado por USB, tenga controlador o no: [identificador, nombre, controlador]
pub fn usb(demo: bool) -> Vec<[String; 3]> {
    if demo { return vec![["0bda:1a2b".into(), "Realtek DISK".into(), "".into()]]; }
    let mut v: Vec<[String; 3]> = std::fs::read_dir("/sys/bus/usb/devices").into_iter().flatten().flatten().filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned(); let d = e.path().to_string_lossy().into_owned(); if n.contains(':') || n.starts_with("usb") || rd(format!("{d}/bDeviceClass")) == "09" { return None; }
        let mut k: Vec<String> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter(|x| x.file_name().to_string_lossy().starts_with(&format!("{n}:"))).map(|x| base(format!("{}/driver", x.path().display()))).filter(|x| !x.is_empty()).collect(); k.sort(); k.dedup();
        Some([format!("{}:{}", rd(format!("{d}/idVendor")), rd(format!("{d}/idProduct"))), format!("{} {}", rd(format!("{d}/manufacturer")), rd(format!("{d}/product"))).trim().chars().take(80).collect(), k.join(", ")]) }).collect(); v.sort(); v
}
static SEEN: Mutex<Option<HashMap<String, Antena>>> = Mutex::new(None);
/// Qué sabe hacer la antena. Se recuerda: si cambiara la respuesta, hostapd se reiniciaría sin motivo
pub fn of(p: &str) -> Option<Antena> {
    let m = hw(p); if m.is_empty() { return None; } let mut s = SEEN.lock().unwrap(); let s = s.get_or_insert_with(HashMap::new); let k = format!("{p} {m}"); if let Some(a) = s.get(&k) { return Some(a.clone()); }
    let a = read(p); if a.canales2.is_empty() && !a.tiene5 { return None; } s.insert(k, a.clone()); Some(a)
}
/// El nombre que tiene ahora la antena elegida. Si no está, la de la placa: sin Wi-Fi nadie podría entrar a arreglarlo
pub fn port(w: &Wifi) -> String {
    let v: Vec<(String, String, bool)> = ifaces().into_iter().filter(|p| *p != w.puerto2).map(|p| (p.clone(), hw(&p), on_board(&p))).collect(); pick(w, &v)
}
fn pick(w: &Wifi, v: &[(String, String, bool)]) -> String { v.iter().find(|x| !w.mac.is_empty() && x.1 == w.mac).or_else(|| v.iter().find(|x| x.2)).or_else(|| v.iter().find(|x| x.0 == w.puerto)).or(v.first()).map_or_else(|| w.puerto.clone(), |x| x.0.clone()) }
/// Al arrancar, las antenas USB tardan un poco en aparecer
pub fn wait(c: &mut Conf) { for _ in 0..20 { if c.wifi.mac.is_empty() || ifaces().iter().any(|p| hw(p) == c.wifi.mac) { break; } std::thread::sleep(std::time::Duration::from_millis(500)); } let p = port(&c.wifi); if p != c.wifi.puerto { log(format!("la antena elegida es ahora {p}")); c.wifi.puerto = p; } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacidades_y_nombres() {
        let t = "Wiphy phy1\n\tBand 1:\n\t\tCapabilities: 0x1\n\t\t\tHT20/HT40\n\t\t\tRX HT20 SGI\n\t\tFrequencies:\n\t\t\t* 2412.0 MHz [1] (20.0 dBm)\n\t\t\t* 2484.0 MHz [14] (disabled)\n\tBand 2:\n\t\t\tHT20/HT40\n\t\t\tRX HT40 SGI\n\t\tVHT Capabilities (0x1):\n\t\tFrequencies:\n\t\t\t* 5180.0 MHz [36] (23.0 dBm)\n\t\t\t* 5200.0 MHz [40] (23.0 dBm)\n\t\t\t* 5220.0 MHz [44] (23.0 dBm)\n\t\t\t* 5240.0 MHz [48] (23.0 dBm)\n\t\t\t* 5745.0 MHz [149] (disabled)\n\t\t\t* 5765.0 MHz [153] (13.0 dBm)\n\tSupported interface modes:\n\t\t * managed\n\t\t * AP\n";
        let mut a = Antena::default(); parse(t, &mut a); assert!(a.ap && a.vht && a.canales2 == [1] && a.canales5 == [36, 40, 44, 48] && a.ht40 == [true, true] && a.sgi == [[true, false], [false, true]]);
        let v = vec![("wlan0".to_string(), "aa:aa:aa:aa:aa:01".to_string(), false), ("wlan1".to_string(), "aa:aa:aa:aa:aa:02".to_string(), true)]; let mut w = Wifi::default(); assert_eq!(pick(&w, &v), "wlan1");
        w.mac = "aa:aa:aa:aa:aa:01".into(); assert_eq!(pick(&w, &v), "wlan0"); w.mac = "aa:aa:aa:aa:aa:09".into(); assert_eq!(pick(&w, &v), "wlan1"); assert_eq!(pick(&w, &[]), "wlan0");
    }
}

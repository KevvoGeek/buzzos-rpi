//! Primer arranque (Wi-Fi propio con clave al azar), código QR y lo que se ve por HDMI
use crate::conf::*;
use qrcodegen::{QrCode, QrCodeEcc};
use std::{io::Read, path::Path};

const BOOT: &str = "/boot/wifi.txt";
/// Para quien olvide la contraseña: crear este archivo en la tarjeta y encender
const FORGOT: &str = "/boot/olvide-la-clave.txt";

fn random(n: usize) -> String {
    // sin letras que se confundan al copiarlas de una pantalla
    const A: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789"; let mut f = std::fs::File::open("/dev/urandom").expect("urandom"); let mut o = String::new(); let mut b = [0u8];
    while o.len() < n { f.read_exact(&mut b).expect("urandom"); if (b[0] as usize) < 256 / A.len() * A.len() { o.push(A[b[0] as usize % A.len()] as char); } } o
}
/// Lo que cambia de una placa a otra. Para añadir una: su «compatible» del device-tree y sus puertos
fn board(compatible: &str, c: &mut Conf) {
    if compatible.split('\0').any(|x| x == "bananapi,bpi-r64") {
        // MT7622: un puerto WAN y cuatro LAN de verdad; su Wi-Fi integrado es de 2,4 GHz
        c.wan.puerto = "wan".into(); c.lan.modo = LanMode::Puertos; c.lan.puertos = (0..4).map(|i| format!("lan{i}")).collect(); (c.wifi.banda, c.wifi.canal) = (2, 6);
    } else if compatible.split('\0').any(|x| x == "xiaomi,redmi-router-ac2100") {
        // MT7621: «wan» y tres de casa; dos antenas, MT7615 en 5 GHz y MT7603 en 2,4 GHz, con la misma red
        c.wan.puerto = "wan".into(); c.lan.modo = LanMode::Puertos; c.lan.puertos = (1..4).map(|i| format!("lan{i}")).collect(); (c.wifi.banda, c.wifi.canal) = (5, 36);
        // 128 MiB: unbound a pelo, sin listas de anuncios
        (c.anuncios.activo, c.anuncios.forzar) = (false, false);
        let r = crate::antena::list(false); if let Some(a) = r.iter().find(|a| a.tiene5) { (c.wifi.puerto, c.wifi.mac) = (a.puerto.clone(), a.mac.clone()); }
        if let Some(b) = r.iter().find(|a| a.puerto != c.wifi.puerto) { c.wifi.puerto2 = b.puerto.clone(); }
    } else if compatible.split('\0').any(|x| x == "mti,malta") {
        // la placa MIPS de QEMU, para probar la imagen del MT7621: como un PC
        pc(&wired(), false, c);
    } else if pi5(compatible) {
        // con un HAT de red (Radxa Dual 2.5G…): el puerto de la Pi (eth0) trae internet y los del HAT son la casa, con el Wi-Fi
        let w = wired(); if w.first().map(String::as_str) == Some("eth0") { pc(&w, true, c); }
    }
}
fn pi5(compatible: &str) -> bool { compatible.split('\0').any(|x| x == "raspberrypi,5-model-b" || x == "raspberrypi,5-compute-module" || x == "raspberrypi,500") }
/// La Pi 5 trae apagado el PCIe externo, el de los HAT de red y NVMe. Se enciende una vez en /boot/config.txt (vale desde el siguiente
/// arranque) y, si aparecen puertos que la casa no usa, se avisa una vez para pasar al modo «Puertos»
pub fn hat(c: &Conf, dir: &Path) {
    if !std::fs::read_to_string("/proc/device-tree/compatible").is_ok_and(|t| pi5(&t)) || !Path::new("/etc/buzzos-router").exists() { return; }
    if let Ok(t) = std::fs::read_to_string(CONFIG) { if let Some(n) = pcie(&t) {
        let tmp = format!("{CONFIG}.brouter"); if std::fs::write(&tmp, n).and_then(|_| std::fs::rename(&tmp, CONFIG)).is_ok() { crate::vigila::add("red", "PCIe encendido para un HAT de red o NVMe: se usará desde el próximo reinicio"); }
    } }
    let w = wired(); let libres: Vec<&String> = w.iter().filter(|p| **p != c.wan.puerto && !c.lan.puertos.contains(p)).collect();
    let f = dir.join("puertos-vistos"); let ya = std::fs::read_to_string(&f).unwrap_or_default(); let k = libres.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(" ");
    if c.listo && !libres.is_empty() && ya.trim() != k {
        crate::vigila::add("red", format!("Puertos de red nuevos: {k}. Para usarlos con la casa: Red local → Los equipos se conectan por → Wi-Fi y puertos propios"));
        let _ = std::fs::write(&f, &k);
    }
}
const CONFIG: &str = "/boot/config.txt";
/// PCIe Gen3 en la Pi 5 (más ancho para el HAT; la Raspberry Pi no lo garantiza): se pone o se quita la línea. Vale desde el siguiente arranque
pub fn gen3(on: bool) {
    if !std::fs::read_to_string("/proc/device-tree/compatible").is_ok_and(|t| pi5(&t)) { return; }
    let Ok(t) = std::fs::read_to_string(CONFIG) else { return }; let Some(n) = gen3_text(&t, on) else { return };
    let tmp = format!("{CONFIG}.brouter");
    if std::fs::write(&tmp, n).and_then(|_| std::fs::rename(&tmp, CONFIG)).is_ok() { crate::vigila::add("red", if on { "PCIe Gen3 puesto: se usará desde el próximo reinicio" } else { "PCIe Gen3 quitado: vuelve a Gen2 desde el próximo reinicio" }); }
}
fn gen3_text(t: &str, on: bool) -> Option<String> {
    let has = t.lines().any(|l| l.trim().starts_with("dtparam=pciex1_gen=3"));
    if has == on { return None; }
    if on { return Some(format!("{}{}# PCIe Gen3 (Red local → Rendimiento): lo pone brouter\n[all]\ndtparam=pciex1_gen=3\n", t, if t.is_empty() || t.ends_with('\n') { "" } else { "\n" })); }
    Some(t.lines().filter(|l| { let l = l.trim(); !l.starts_with("dtparam=pciex1_gen=3") && !l.starts_with("# PCIe Gen3 (Red local") }).map(|l| format!("{l}\n")).collect())
}
fn pcie(t: &str) -> Option<String> {
    if t.lines().any(|l| { let l = l.trim(); l.starts_with("dtparam=pciex1") || l.starts_with("dtparam=nvme") }) { return None; }
    Some(format!("{}{}# PCIe externo (HAT de red o NVMe): lo enciende brouter\n[all]\ndtparam=pciex1\n", t, if t.is_empty() || t.ends_with('\n') { "" } else { "\n" }))
}
/// Un PC (sin device-tree) con varios puertos de red: el primero trae internet y los demás son la casa. Sin tarjeta Wi-Fi, se entra por cable
fn pc(wired: &[String], wifi: bool, c: &mut Conf) {
    if wired.len() < 2 { return; }
    c.wan.puerto = wired[0].clone(); c.lan.modo = LanMode::Puertos; c.lan.puertos = wired[1..].to_vec(); c.wifi.activo = wifi;
}
fn wired() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| Path::new(&format!("/sys/class/net/{n}/device")).exists() && !Path::new(&format!("/sys/class/net/{n}/phy80211")).exists() && std::fs::read_to_string(format!("/sys/class/net/{n}/type")).is_ok_and(|t| t.trim() == "1")).collect();
    v.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b))); v
}
/// Configuración de fábrica: cada router sale con su nombre y su clave de Wi-Fi
pub fn fresh() -> Conf { let mut c = Conf::default(); c.wifi.ssid = format!("BuzzOS-{}", random(4).to_uppercase()); c.wifi.clave = random(12); let x = |n: u32| { let mut b = [0u8; 2]; std::fs::File::open("/dev/urandom").expect("urandom").read_exact(&mut b).expect("urandom"); u16::from_be_bytes(b) as u32 >> (16 - n) }; c.vpn.wg.red6 = format!("fd{:02x}:{:x}:{:x}:77::/64", x(8), x(16), x(16)); match std::fs::read_to_string("/proc/device-tree/compatible") { Ok(t) => board(&t, &mut c), Err(_) => pc(&wired(), !crate::antena::list(false).is_empty(), &mut c) } c }
pub fn note(c: &Conf) {
    if !Path::new("/etc/buzzos-router").exists() { return; }
    if c.listo || !c.wifi.activo { let _ = std::fs::remove_file(BOOT); return; }
    let t = format!("BuzzOS Router\r\n\r\n1. Conecta el movil o el PC a este Wi-Fi:\r\n   Nombre: {}\r\n   Clave:  {}\r\n2. Abre https://{}\r\n   El navegador avisara la primera vez: es normal, el certificado es de tu router.\r\n\r\n1. Connect your phone or PC to the Wi-Fi above.\r\n2. Open the address above. The browser will warn you the first time: that is expected.\r\n\r\nEste archivo se borra solo al terminar el asistente. / This file is deleted once setup is done.\r\n", c.wifi.ssid, c.wifi.clave, c.lan.ip);
    if std::fs::read_to_string(BOOT).ok().as_deref() != Some(&t) { let _ = std::fs::write(BOOT, t); }
}
/// De fábrica: se pide desde la web (deja una marca y reinicia) o creando este archivo en la tarjeta. Se borra todo antes de leer
/// nada: configuración, contraseña, claves de VPN, certificado y listas. Solo se conserva la hora. La marca se quita lo último,
/// así que un apagón a medias lo repite
const FACTORY: &str = "/boot/restablecer.txt";
pub fn factory(dir: &Path, var: &Path) {
    let mark = dir.join("restablecer"); if !mark.exists() && !Path::new(FACTORY).exists() { return; }
    let mut bad = false; for (d, keep) in [(var, None), (dir, Some("hora"))] { for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); if p == mark || keep.is_some_and(|k| e.file_name() == k) { continue; }
        if let Err(x) = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) } { bad = true; eprintln!("brouter: {}: {x}", p.display()); } } }
    if !bad { let _ = std::fs::remove_file(FACTORY); let _ = std::fs::remove_file(&mark); eprintln!("brouter: router restablecido de fábrica"); }
}
/// Las placas sin pila arrancan con la hora muy atrasada y así fallan los certificados y las firmas del DNS:
/// se parte de la última hora conocida y btime la afina por internet
pub fn clock(dir: &Path) {
    let f = dir.join("hora"); let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let last = std::fs::read_to_string(&f).ok().and_then(|t| t.trim().parse::<u64>().ok()).unwrap_or(0).max(1_797_811_200);
    if now() < last { let t = libc::timeval { tv_sec: last as _, tv_usec: 0 }; unsafe { libc::settimeofday(&t, std::ptr::null()); } eprintln!("brouter: reloj atrasado; se parte de la última hora conocida"); }
    std::thread::spawn(move || loop { let _ = crate::write(&f, &now().to_string(), 0o644); std::thread::sleep(std::time::Duration::from_secs(1800)); });
}
/// Hay placas (la BPI-R64) sin direcciones MAC de fábrica: el núcleo inventa unas en cada arranque y la operadora vería cada vez
/// un router distinto. Se guardan las del primero
pub fn macs(dir: &Path) {
    let f = dir.join("macs"); let rd = |p: String| std::fs::read_to_string(p).unwrap_or_default().trim().to_string(); let mut t = std::fs::read_to_string(&f).unwrap_or_default(); let old = t.clone();
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| Path::new(&format!("/sys/class/net/{n}/device")).exists() && !Path::new(&format!("/sys/class/net/{n}/phy80211")).exists() || crate::antena::wmac(n) || n == "wan" || n.starts_with("lan")).collect(); v.sort();
    for n in v { if rd(format!("/sys/class/net/{n}/addr_assign_type")) != "1" && !crate::antena::wmac(&n) { continue; } let saved = t.lines().find_map(|l| l.strip_prefix(&format!("{n} "))).filter(|m| mac(m)).map(String::from);
        match saved { Some(m) => { for a in [&["ip", "link", "set", &n, "down"][..], &["ip", "link", "set", &n, "address", &m]] { if let Err(e) = crate::apply::sh(a) { eprintln!("brouter: {e}"); } } } None => t += &format!("{n} {}\n", rd(format!("/sys/class/net/{n}/address"))) } }
    if t != old { let _ = crate::write(&f, &t, 0o644); }
}
pub fn forgot(dir: &Path) { if Path::new(FORGOT).exists() { let _ = std::fs::remove_file(dir.join("clave")); let _ = std::fs::remove_file(FORGOT); eprintln!("brouter: contraseña de administración borrada"); } }

pub fn wifi_text(c: &Conf) -> String { let q = |s: &str| s.chars().flat_map(|c| if "\\;,:\"".contains(c) { vec!['\\', c] } else { vec![c] }).collect::<String>(); format!("WIFI:T:WPA;S:{};P:{};;", q(&c.wifi.ssid), q(&c.wifi.clave)) }
/// Filas de «0» y «1»
pub fn qr(t: &str) -> Vec<String> { let q = QrCode::encode_text(t, QrCodeEcc::Medium).expect("QR"); (0..q.size()).map(|y| (0..q.size()).map(|x| if q.get_module(x, y) { '1' } else { '0' }).collect()).collect() }

/// La pantalla: cómo entrar. La clave del Wi-Fi solo se enseña hasta terminar el asistente
pub fn screen(c: &Conf, wan: &str) -> String {
    let mut s = String::from("\x1b[H\x1b[2J\x1b[?25l\n  \x1b[1;36mBuzzOS Router\x1b[0m\n\n");
    s += &format!("  Internet: {}\n  Web:      https://{}\n\n", if wan.is_empty() { "\x1b[33msin conexion / offline\x1b[0m".into() } else { format!("\x1b[32mconectado / online\x1b[0m ({wan})") }, c.lan.ip);
    if !c.listo && !c.wifi.activo {
        s += &format!("  Para empezar, conecta un cable a un puerto de casa ({}) y abre la web\n  To start, plug a cable into a home port and open the web page\n\n  Internet: {}\n", c.lan.puertos.join(", "), c.wan.puerto);
    } else if !c.listo {
        s += &format!("  Para empezar, conectate a este Wi-Fi y abre la web\n  To start, join this Wi-Fi network and open the web page:\n\n  Nombre / Name:    \x1b[1m{}\x1b[0m\n  Clave / Password: \x1b[1m{}\x1b[0m\n\n", c.wifi.ssid, c.wifi.clave);
        let m = qr(&wifi_text(c)); let n = m.len() as i32; let at = |y: i32, x: i32| y >= 0 && x >= 0 && y < n && x < n && m[y as usize].as_bytes()[x as usize] == b'1';
        for y in (-2..n + 2).step_by(2) { s += "  \x1b[30;47m"; for x in -2..n + 2 { s.push(match (at(y, x), at(y + 1, x)) { (true, true) => '█', (true, false) => '▀', (false, true) => '▄', _ => ' ' }); } s += "\x1b[0m\n"; }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcie_una_vez() {
        let n = pcie("arm_64bit=1\n").unwrap(); assert!(n.ends_with("dtparam=pciex1\n") && n.starts_with("arm_64bit=1\n"));
        assert!(pcie(&n).is_none()); assert!(pcie("dtparam=nvme").is_none()); assert!(pcie("a").unwrap().starts_with("a\n#"));
        let g = gen3_text("a\ndtparam=pciex1\n", true).unwrap(); assert!(g.contains("dtparam=pciex1_gen=3") && gen3_text(&g, true).is_none());
        assert_eq!(gen3_text(&g, false).unwrap(), "a\ndtparam=pciex1\n[all]\n"); assert!(gen3_text("a\n", false).is_none());
        assert!(pi5("raspberrypi,5-model-b\0brcm,bcm2712\0") && !pi5("bananapi,bpi-r64\0"));
    }
    #[test]
    fn pc_con_cuatro_puertos() {
        let mut c = Conf::default(); pc(&["eth0".into(), "eth1".into(), "eth2".into(), "eth3".into()], false, &mut c); check(&c).unwrap();
        assert_eq!((c.wan_if().as_str(), c.members(), c.wifi.activo), ("eth0", vec!["eth1".to_string(), "eth2".into(), "eth3".into()], false));
        assert!(screen(&c, "").contains("eth1, eth2, eth3") && !screen(&c, "").contains("Wi-Fi"));
        let mut c = Conf::default(); pc(&["eth0".into()], false, &mut c); assert_eq!(c, Conf::default());
    }
    #[test]
    fn restablecer() {
        let t = std::env::temp_dir().join(format!("brouter-fabrica-{}", std::process::id())); let (d, v) = (t.join("etc"), t.join("var")); std::fs::create_dir_all(&d).unwrap(); std::fs::create_dir_all(v.join("vpn")).unwrap();
        for f in ["etc/router.toml", "etc/clave", "etc/hora", "var/vpn/wg.clave"] { std::fs::write(t.join(f), "x").unwrap(); }
        factory(&d, &v); assert!(d.join("clave").exists()); std::fs::write(d.join("restablecer"), "").unwrap(); factory(&d, &v);
        assert!(!d.join("router.toml").exists() && !d.join("clave").exists() && !d.join("restablecer").exists() && !v.join("vpn").exists() && d.join("hora").exists()); std::fs::remove_dir_all(t).unwrap();
    }
    #[test]
    fn de_fabrica() {
        let (mut a, b) = (fresh(), fresh()); check(&a).unwrap(); assert!(a.wifi.clave != b.wifi.clave && !a.listo); assert!(screen(&a, "").contains(&a.wifi.clave));
        let mut r = Conf { wifi: a.wifi.clone(), ..Default::default() }; board("bananapi,bpi-r64\0mediatek,mt7622\0", &mut r); check(&r).unwrap(); assert_eq!((r.wan_if().as_str(), r.members().len()), ("wan", 4));
        a.listo = true; assert!(!screen(&a, "1.2.3.4").contains(&a.wifi.clave)); a.wifi.ssid = "a;b".into(); a.wifi.clave = "x:12345678".into(); assert_eq!(wifi_text(&a), "WIFI:T:WPA;S:a\\;b;P:x\\:12345678;;"); assert!(qr("hola").len() >= 21);
    }
}
#[cfg(test)]
mod prueba_ac2100 {
    use super::*;
    #[test]
    fn redmi_ac2100() {
        let mut c = fresh(); board("xiaomi,redmi-router-ac2100\0mediatek,mt7621-soc\0", &mut c); c.wifi.puerto2 = "wlan1".into(); check(&c).unwrap(); assert!(!c.anuncios.activo && !c.anuncios.forzar);
        assert_eq!((c.wan_if().as_str(), c.members(), c.radios()), ("wan", vec!["lan1".to_string(), "lan2".into(), "lan3".into()], vec!["wlan0".to_string(), "wlan1".into()]));
        let h2 = crate::gen::hostapd2(&c).unwrap(); assert!(h2.contains("interface=wlan1") && h2.contains("hw_mode=g") && h2.contains("channel=6") && h2.contains("bridge=br0"));
        assert!(crate::gen::hostapd(&c).contains("hw_mode=a")); let mut d = c.clone(); d.wifi.puerto2 = "wlan0".into(); assert!(check(&d).is_err());
        d.wifi.puerto2 = "lan1".into(); assert!(check(&d).is_err());
    }
}

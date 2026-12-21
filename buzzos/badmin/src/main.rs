//! badmin — cambios de sistema para la app Ajustes.
//!
//! Se instala como `root:wheel 4750`: solo los administradores (grupo wheel) pueden ejecutarlo y
//! únicamente admite estas acciones, con argumentos validados:
//!   badmin timezone <Zona/Ciudad>    enlaza /etc/localtime
//!   badmin keymap <mapa>             KEYMAP= en /etc/sysconfig/console
//!   badmin hostname <nombre>         /etc/hostname, /etc/hosts y el nombre actual
//!   badmin autologin <usuario|off>   inicio de sesión automático en tty1 (/etc/buzz-dm.conf o /etc/inittab)
//!   badmin useradd <usuario> <0|1>   crea un usuario (1 = administrador); contraseña por stdin
//!   badmin net-ip <if> dhcp [dns,…|- [ipv6/prefijo]]       IP automática (DNS e IPv6 fija opcionales)
//!   badmin net-ip <if> static <ip/prefijo> <puerta|-> <dns,…|-> [ipv6/prefijo]   IP fija (bloque propio en /etc/dhcpcd.conf)
//!   badmin wifi-scan <if>                                 redes: «señal_dBm<TAB>segura(0|1)<TAB>ssid_en_hex»
//!   badmin wifi-connect <if> <ssid_en_hex>                se conecta; contraseña por stdin (vacía = red abierta)
//!   badmin wifi-forget <if>                               olvida la red y desconecta
//!   badmin link <if> <up|down>                            enciende o apaga la interfaz (p. ej. la WiFi)
//!   badmin brightness <1-100>                             brillo de la pantalla (/sys/class/backlight)
//!   badmin power-profile <saver|balanced|performance>     perfil de energía (gobernador de la CPU)
//!   badmin mount <disco> · umount <disco>                abre o expulsa un disco externo en /run/media
//!   badmin write-image <disco USB> <bytes>               graba la imagen que llega por stdin (ver image.rs)
//!   badmin smb-mount <ip> <carpeta> <usuario> <dominio> <nombre> · smb-umount <carpeta>   carpetas de Windows (ver net.rs)
//!   badmin printer <add|remove|default|find> …          impresoras de CUPS
//!   badmin autotime <on|off> · firewall <on|off|allow REGLA|deny REGLA|app …|recibir …|nuevos …|bloquear …|desbloquear …|rastreadores …|pausa …> (ver bfw)
//!   badmin pkg <install|remove> <paquete…> · pkg <update|upgrade|rollback|clean>   paquetes con bpm
mod image;
mod media;
mod net;
use std::{fs, io::{Read, Write}, path::Path, process::{exit, Command, Stdio}};

extern "C" {
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn setuid(uid: u32) -> i32;
    fn getgroups(size: i32, list: *mut u32) -> i32;
    fn getgid() -> u32;
}

fn die(msg: &str) -> ! { eprintln!("badmin: {msg}"); exit(1) }

fn wheel_gid() -> Option<u32> {
    fs::read_to_string("/etc/group").ok()?.lines()
        .find_map(|l| { let f: Vec<_> = l.split(':').collect(); (f.first() == Some(&"wheel")).then(|| f.get(2)?.parse().ok()).flatten() })
}

fn caller_is_admin() -> bool {
    if unsafe { getuid() } == 0 { return true; }
    let Some(w) = wheel_gid() else { return false };
    if unsafe { getgid() } == w { return true; }
    let mut g = [0u32; 256];
    let n = unsafe { getgroups(256, g.as_mut_ptr()) };
    n > 0 && g[..n as usize].contains(&w)
}

fn valid(s: &str, max: usize, extra: &[char]) -> bool {
    !s.is_empty() && s.len() <= max && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
}

fn run(prog: &str, args: &[&str]) {
    let _ = Command::new(prog).args(args).env_clear().env("PATH", "/usr/sbin:/usr/bin").status();
}

fn write_atomic(path: &str, data: &str) {
    let tmp = format!("{path}.badmin");
    fs::write(&tmp, data).and_then(|_| fs::rename(&tmp, path)).unwrap_or_else(|e| die(&format!("{path}: {e}")));
}

/// ¿Sigue en marcha el servicio que apuntó su número en este archivo?
fn alive(pid: &str) -> bool { fs::read_to_string(pid).is_ok_and(|t| t.trim().parse::<u32>().is_ok_and(|n| Path::new(&format!("/proc/{n}")).exists())) }

fn useradd(name: &str, admin: bool) {
    let ok_name = name.len() <= 32 && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok_name || name == "root" { die("nombre de usuario no válido (minúsculas y números, empezando por letra)"); }
    let mut pw = String::new();
    std::io::stdin().take(512).read_to_string(&mut pw).unwrap_or_else(|_| die("no se pudo leer la contraseña"));
    let pw = pw.trim_end_matches(['\n', '\r']);
    if pw.chars().count() < 4 { die("la contraseña debe tener al menos 4 caracteres"); }
    if pw.contains([':', '\n']) { die("la contraseña no puede contener «:»"); }
    let groups = if admin { "wheel,audio,video,input,cdrom" } else { "audio,video,input,cdrom" };
    let st = Command::new("/usr/sbin/useradd").args(["-m", "-G", groups, "-s", "/bin/bash", name])
        .env_clear().env("PATH", "/usr/sbin:/usr/bin").stderr(Stdio::piped()).output().unwrap_or_else(|e| die(&e.to_string()));
    if !st.status.success() { die(String::from_utf8_lossy(&st.stderr).trim()); }
    let mut ch = Command::new("/usr/sbin/chpasswd").env_clear().env("PATH", "/usr/sbin:/usr/bin")
        .stdin(Stdio::piped()).spawn().unwrap_or_else(|e| die(&e.to_string()));
    ch.stdin.take().unwrap().write_all(format!("{name}:{pw}\n").as_bytes()).unwrap_or_else(|e| die(&e.to_string()));
    if !ch.wait().is_ok_and(|s| s.success()) { die("no se pudo poner la contraseña"); }
}


// ------------------------------------------------------------------ red

fn valid_iface(i: &str) -> bool {
    valid(i, 15, &['-', '_', '.']) && Path::new(&format!("/sys/class/net/{i}")).exists()
}

fn ip_list(s: &str) -> Vec<String> {
    if s == "-" || s.is_empty() { return vec![]; }
    s.split(',').map(|x| x.trim().parse::<std::net::IpAddr>().unwrap_or_else(|_| die(&format!("DNS no válido: {x}"))).to_string()).collect()
}

/// Reescribe el bloque «# buzzos:IF» de /etc/dhcpcd.conf (sin bloque = todo por DHCP)
fn dhcpcd_block(iface: &str, lines: &[String]) {
    let conf = fs::read_to_string("/etc/dhcpcd.conf").unwrap_or_default();
    let (b, e) = (format!("# buzzos:{iface} begin"), format!("# buzzos:{iface} end"));
    let mut out = String::new();
    let mut skip = false;
    for l in conf.lines() {
        if l == b { skip = true; continue; }
        if l == e { skip = false; continue; }
        if !skip { out += l; out.push('\n'); }
    }
    if !lines.is_empty() {
        out += &format!("{b}\ninterface {iface}\n");
        for l in lines { out += l; out.push('\n'); }
        out += &format!("{e}\n");
    }
    write_atomic("/etc/dhcpcd.conf", &out);
}

fn dhcpcd_rebind(iface: &str) {
    let ok = Command::new("/usr/sbin/dhcpcd").args(["-n", iface]).env_clear().env("PATH", "/usr/sbin:/usr/bin")
        .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if !ok { run("/usr/sbin/dhcpcd", &["-q", "-b"]); }
}

/// IPv6 fija opcional («-» = solo la automática). La puerta de enlace IPv6 la anuncia siempre el router
fn ip6_line(v: Option<&String>, lines: &mut Vec<String>) {
    let Some(v) = v.filter(|v| !v.is_empty() && *v != "-") else { return };
    let (ip, pre) = v.split_once('/').unwrap_or((v, "64"));
    let ip: std::net::Ipv6Addr = ip.parse().unwrap_or_else(|_| die("dirección IPv6 no válida, p. ej. 2001:db8::20/64"));
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.to_ipv4_mapped().is_some() { die("esa dirección IPv6 no sirve para un equipo"); }
    let pre: u8 = pre.parse().ok().filter(|p| (1..=128).contains(p)).unwrap_or_else(|| die("prefijo IPv6 no válido (1-128)"));
    lines.push(format!("static ip6_address={ip}/{pre}"));
}

fn net_ip(iface: &str, mode: &str, rest: &[String]) {
    if !valid_iface(iface) { die("interfaz no válida"); }
    let mut lines = vec![];
    match (mode, rest) {
        ("dhcp", r) => {
            ip6_line(r.get(1), &mut lines);
            let dns = ip_list(r.first().map(String::as_str).unwrap_or("-"));
            if !dns.is_empty() { lines.push(format!("static domain_name_servers={}", dns.join(" "))); }
        }
        ("static", [cidr, gw, dns, v6 @ ..]) if v6.len() <= 1 => {
            let (ip, pre) = cidr.split_once('/').unwrap_or_else(|| die("la IP va con prefijo, p. ej. 192.168.1.20/24"));
            let ip: std::net::Ipv4Addr = ip.parse().unwrap_or_else(|_| die("dirección IP no válida"));
            let pre: u8 = pre.parse().ok().filter(|p| (1..=32).contains(p)).unwrap_or_else(|| die("prefijo no válido (1-32)"));
            lines.push(format!("static ip_address={ip}/{pre}"));
            if gw != "-" {
                let g: std::net::Ipv4Addr = gw.parse().unwrap_or_else(|_| die("puerta de enlace no válida"));
                lines.push(format!("static routers={g}"));
            }
            ip6_line(v6.first(), &mut lines);
            let dns = ip_list(dns);
            if !dns.is_empty() { lines.push(format!("static domain_name_servers={}", dns.join(" "))); }
        }
        _ => die("uso: badmin net-ip IF dhcp [DNS [IPV6/PREFIJO]] | static IP/PREFIJO PUERTA DNS [IPV6/PREFIJO]"),
    }
    dhcpcd_block(iface, &lines);
    dhcpcd_rebind(iface);
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// «SSID: a\x20b» de iw → bytes
fn iw_unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1] == b'x' {
            if let Some(v) = std::str::from_utf8(&b[i + 2..i + 4]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 4; continue; }
        }
        out.push(b[i]); i += 1;
    }
    out
}

/// País de la WiFi (canales y potencia permitidos): /etc/sysconfig/wifi-country o, si no existe, el de la zona horaria.
/// Sin país, algunas tarjetas no encuentran las redes de los canales 12 y 13, normales en Europa
fn wifi_country() -> Option<String> {
    let ok = |c: &str| c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase());
    if let Some(c) = fs::read_to_string("/etc/sysconfig/wifi-country").ok().map(|c| c.trim().to_uppercase()).filter(|c| ok(c)) { return Some(c); }
    let tz = fs::read_link("/etc/localtime").ok()?;
    let tab = fs::read_to_string("/usr/share/zoneinfo/zone.tab").ok()?;
    country_of(&tab, tz.to_str()?.split("zoneinfo/").nth(1)?).filter(|c| ok(c))
}
fn country_of(tab: &str, zone: &str) -> Option<String> {
    tab.lines().filter(|l| !l.starts_with('#')).find_map(|l| { let mut f = l.split('\t'); let c = f.next()?; (f.nth(1)? == zone).then(|| c.to_string()) })
}
fn set_country() {
    let Some(c) = wifi_country() else { return };
    let now = || Command::new("/usr/sbin/iw").args(["reg", "get"]).env_clear().output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default().lines().any(|l| l.starts_with(&format!("country {c}:")));
    if now() { return; }
    run("/usr/sbin/iw", &["reg", "set", &c]);
    // el cambio tarda un poco en llegar a la tarjeta
    for _ in 0..15 { std::thread::sleep(std::time::Duration::from_millis(200)); if now() { std::thread::sleep(std::time::Duration::from_millis(500)); break; } }
}

#[cfg(test)]
mod country_tests {
    #[test]
    fn pais() {
        let t = "# comentario\nES\t+4024-00341\tEurope/Madrid\tSpain (mainland)\nPT\t+3843-00908\tEurope/Lisbon\n";
        assert_eq!(super::country_of(t, "Europe/Madrid").as_deref(), Some("ES"));
        assert_eq!(super::country_of(t, "Europe/Lisbon").as_deref(), Some("PT"));
        assert_eq!(super::country_of(t, "Etc/UTC"), None);
    }
}

fn wifi_scan(iface: &str) {
    if !valid_iface(iface) { die("interfaz no válida"); }
    run("/usr/sbin/ip", &["link", "set", "dev", iface, "up"]);
    set_country();
    let mut o = None;
    // la tarjeta puede estar ocupada justo al encenderla: se reintenta
    for _ in 0..4 {
        let r = Command::new("/usr/sbin/iw").args(["dev", iface, "scan"]).env_clear().env("PATH", "/usr/sbin:/usr/bin").output();
        if let Ok(r) = r { if r.status.success() { o = Some(r.stdout); break; } }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    let out = String::from_utf8_lossy(&o.unwrap_or_else(|| die("no se pudo buscar redes (¿está encendida la WiFi?)"))).into_owned();
    let mut nets: Vec<(f32, bool, Vec<u8>)> = vec![];
    let mut cur: Option<(f32, bool, Vec<u8>)> = None;
    let flush = |c: Option<(f32, bool, Vec<u8>)>, nets: &mut Vec<(f32, bool, Vec<u8>)>| {
        if let Some(c) = c.filter(|c| !c.2.is_empty() && c.2.iter().any(|&b| b != 0)) {
            match nets.iter_mut().find(|n| n.2 == c.2) { Some(n) => { if c.0 > n.0 { *n = c; } } None => nets.push(c) }
        }
    };
    for l in out.lines() {
        let t = l.trim();
        if l.starts_with("BSS ") { flush(cur.take(), &mut nets); cur = Some((-100.0, false, vec![])); continue; }
        let Some(c) = cur.as_mut() else { continue };
        if let Some(v) = t.strip_prefix("signal:") { c.0 = v.trim().trim_end_matches("dBm").trim().parse().unwrap_or(-100.0); }
        else if let Some(v) = t.strip_prefix("SSID:") { c.2 = iw_unescape(v.trim_start_matches(' ')); }
        else if t.starts_with("RSN:") || t.starts_with("WPA:") || (t.starts_with("capability:") && t.contains("Privacy")) { c.1 = true; }
    }
    flush(cur.take(), &mut nets);
    nets.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (sig, sec, ssid) in nets { println!("{}\t{}\t{}", sig as i32, sec as u8, hex(&ssid)); }
}

fn wpa_stop(iface: &str) {
    let pidf = format!("/run/wpa_supplicant-{iface}.pid");
    if let Ok(p) = fs::read_to_string(&pidf) { run("/bin/kill", &[p.trim()]); }
    let _ = fs::remove_file(&pidf);
    std::thread::sleep(std::time::Duration::from_millis(400));
}

fn wifi_connect(iface: &str, ssid_hex: &str) {
    if !valid_iface(iface) { die("interfaz no válida"); }
    let ssid = unhex(ssid_hex).filter(|s| (1..=32).contains(&s.len())).unwrap_or_else(|| die("nombre de red no válido"));
    let mut pw = String::new();
    std::io::stdin().take(256).read_to_string(&mut pw).unwrap_or_else(|_| die("no se pudo leer la contraseña"));
    let pw = pw.trim_end_matches(['\n', '\r']);
    let auth = if pw.is_empty() { "\tkey_mgmt=NONE".to_string() } else if pw.len() == 64 && pw.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("\tpsk={pw}")
    } else {
        if !(8..=63).contains(&pw.len()) || !pw.chars().all(|c| (' '..='~').contains(&c)) { die("la contraseña de la WiFi debe tener entre 8 y 63 caracteres"); }
        let name = String::from_utf8(ssid.clone()).unwrap_or_else(|_| die("el nombre de la red no es texto válido"));
        let mut ch = Command::new("/usr/sbin/wpa_passphrase").arg(&name).env_clear().env("PATH", "/usr/sbin:/usr/bin")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap_or_else(|e| die(&e.to_string()));
        ch.stdin.take().unwrap().write_all(format!("{pw}\n").as_bytes()).unwrap_or_else(|e| die(&e.to_string()));
        let o = ch.wait_with_output().unwrap_or_else(|e| die(&e.to_string()));
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let psk = out.lines().map(str::trim).find_map(|l| l.strip_prefix("psk=")).filter(|p| p.len() == 64).unwrap_or_else(|| die("no se pudo calcular la clave"));
        format!("\tpsk={psk}")
    };
    let _ = fs::create_dir_all("/etc/wpa_supplicant");
    let country = wifi_country().map(|c| format!("country={c}\n")).unwrap_or_default();
    let conf = format!("# BuzzOS: red WiFi de {iface} (lo escribe Configuración)\nctrl_interface=DIR=/run/wpa_supplicant GROUP=wheel\nupdate_config=1\n{country}\nnetwork={{\n\tssid={}\n{auth}\n\tscan_ssid=1\n}}\n", hex(&ssid));
    let path = format!("/etc/wpa_supplicant/wpa_supplicant-{iface}.conf");
    let tmp = format!("{path}.badmin");
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).unwrap_or_else(|e| die(&e.to_string()));
        f.write_all(conf.as_bytes()).unwrap_or_else(|e| die(&e.to_string()));
    }
    fs::rename(&tmp, &path).unwrap_or_else(|e| die(&e.to_string()));
    wpa_stop(iface);
    run("/usr/sbin/ip", &["link", "set", "dev", iface, "up"]);
    run("/usr/sbin/wpa_supplicant", &["-B", "-q", "-i", iface, "-c", &path, "-P", &format!("/run/wpa_supplicant-{iface}.pid")]);
    // la WiFi vuelve sola al arrancar
    run("/usr/bin/bsvc", &["enable", "wpa"]);
    dhcpcd_rebind(iface);
}

fn wifi_forget(iface: &str) {
    if !valid_iface(iface) { die("interfaz no válida"); }
    wpa_stop(iface);
    let _ = fs::remove_file(format!("/etc/wpa_supplicant/wpa_supplicant-{iface}.conf"));
    run("/usr/sbin/ip", &["addr", "flush", "dev", iface]);
}

// ------------------------------------------------------------------ pantalla y energía

fn brightness(v: &str) {
    let pct: u32 = v.parse().ok().filter(|p| (1..=100).contains(p)).unwrap_or_else(|| die("brillo no válido (1-100)"));
    let dev = fs::read_dir("/sys/class/backlight").ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).map(|e| e.path())
        .unwrap_or_else(|| die("esta pantalla no permite cambiar el brillo"));
    let max: u32 = fs::read_to_string(dev.join("max_brightness")).ok().and_then(|m| m.trim().parse().ok()).unwrap_or(100);
    fs::write(dev.join("brightness"), format!("{}", (max * pct / 100).max(1))).unwrap_or_else(|e| die(&e.to_string()));
    let _ = fs::write("/etc/sysconfig/brightness", format!("{pct}\n"));
}

fn power_profile(p: &str) {
    let (gov, plat): (&[&str], &str) = match p {
        "saver" => (&["powersave"], "low-power"),
        "balanced" => (&["schedutil", "ondemand", "powersave"], "balanced"),
        "performance" => (&["performance"], "performance"),
        _ => die("perfil no válido (saver, balanced o performance)"),
    };
    let mut done = false;
    for e in fs::read_dir("/sys/devices/system/cpu").into_iter().flatten().flatten() {
        let d = e.path().join("cpufreq");
        let avail = fs::read_to_string(d.join("scaling_available_governors")).unwrap_or_default();
        if let Some(g) = gov.iter().find(|g| avail.split_whitespace().any(|a| a == **g)) {
            if fs::write(d.join("scaling_governor"), g).is_ok() { done = true; }
        }
    }
    let choices = fs::read_to_string("/sys/firmware/acpi/platform_profile_choices").unwrap_or_default();
    if choices.split_whitespace().any(|c| c == plat) && fs::write("/sys/firmware/acpi/platform_profile", plat).is_ok() { done = true; }
    let _ = fs::write("/etc/sysconfig/power-profile", format!("{p}\n"));
    if !done { println!("guardado (este equipo no permite cambiar el perfil de la CPU)"); }
}

// ------------------------------------------------------------------ paquetes

fn pkg(sub: &str, names: &[String]) {
    let ok = |n: &String| n.len() <= 64 && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+._-".contains(c));
    let mut args: Vec<String> = match (sub, names) {
        ("install", n) if !n.is_empty() && n.len() <= 32 && n.iter().all(ok) => [vec!["install".into(), "-y".into()], n.to_vec()].concat(),
        ("remove", n) if !n.is_empty() && n.len() <= 32 && n.iter().all(ok) => [vec!["remove".into()], n.to_vec()].concat(),
        ("update", []) => vec!["update".into()],
        ("upgrade", []) => vec!["upgrade".into(), "-y".into()],
        ("rollback", []) => vec!["rollback".into(), "--upgrade".into(), "-y".into()],
        ("clean", []) => {
            let mut n = 0;
            for e in fs::read_dir("/var/cache/bpm").into_iter().flatten().flatten() {
                if e.path().extension().is_some_and(|x| x == "bpk") && fs::remove_file(e.path()).is_ok() { n += 1; }
            }
            println!("{n} paquetes descargados eliminados de la caché");
            return;
        }
        _ => die("uso: badmin pkg install|remove PAQUETE… | pkg update|upgrade|rollback|clean"),
    };
    if sub == "remove" { args.push("--cascade".into()); }
    let st = Command::new("/usr/bin/bpm").args(&args).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null()).status().unwrap_or_else(|e| die(&e.to_string()));
    if !st.success() { exit(st.code().unwrap_or(1)); }
}

fn main() {
    if unsafe { geteuid() } != 0 { die("debe instalarse como setuid root"); }
    if !caller_is_admin() { die("solo los administradores (grupo wheel) pueden cambiar ajustes del sistema"); }
    let (uid, gid) = unsafe { (getuid(), getgid()) };
    // a partir de aquí actuamos como root del todo (también el uid real, para los programas que se ejecuten)
    if unsafe { setuid(0) } != 0 { die("setuid"); }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [c, name, admin] if c == "useradd" => { useradd(name, admin == "1"); println!("ok"); return; }
        [c, iface, mode, rest @ ..] if c == "net-ip" => { net_ip(iface, mode, rest); println!("ok"); return; }
        [c, v] if c == "autotime" && (v == "on" || v == "off") => {
            if v == "on" { run("/usr/bin/bsvc", &["enable", "btime"]); run("/usr/bin/bsvc", &["start", "btime"]); }
            else { run("/usr/bin/bsvc", &["stop", "btime"]); run("/usr/bin/bsvc", &["disable", "btime"]); }
            println!("ok"); return;
        }
        // bfw comprueba él mismo la regla
        [c, rest @ ..] if c == "firewall" && matches!((rest.len(), rest.first().map(String::as_str)), (1, Some("on" | "off")) | (2, Some("allow" | "deny" | "nuevos" | "bloquear" | "desbloquear" | "rastreadores" | "pausa")) | (3, Some("app" | "recibir"))) => {
            let st = Command::new("/usr/bin/bfw").args(rest).env_clear().env("PATH", "/usr/sbin:/usr/bin").stdin(Stdio::null()).status().unwrap_or_else(|e| die(&e.to_string()));
            exit(st.code().unwrap_or(1));
        }
        [c, iface] if c == "wifi-scan" => { wifi_scan(iface); return; }
        [c, iface, ssid] if c == "wifi-connect" => { wifi_connect(iface, ssid); println!("ok"); return; }
        [c, iface] if c == "wifi-forget" => { wifi_forget(iface); println!("ok"); return; }
        [c, iface, st] if c == "link" => {
            if !valid_iface(iface) || !["up", "down"].contains(&st.as_str()) { die("uso: badmin link IF up|down"); }
            if st == "down" { wpa_stop(iface); }
            run("/usr/sbin/ip", &["link", "set", "dev", iface, st]);
            if st == "up" && Path::new(&format!("/etc/wpa_supplicant/wpa_supplicant-{iface}.conf")).exists() {
                run("/usr/sbin/wpa_supplicant", &["-B", "-q", "-i", iface, "-c", &format!("/etc/wpa_supplicant/wpa_supplicant-{iface}.conf"), "-P", &format!("/run/wpa_supplicant-{iface}.pid")]);
            }
            println!("ok"); return;
        }
        [c, d] if c == "mount" => { media::mount(d, uid, gid); return; }
        [c, d] if c == "umount" => { media::umount(d); return; }
        [c, d, n] if c == "write-image" => { image::write(d, n); return; }
        [c, ip, sh, u, dom, n] if c == "smb-mount" => { net::smb_mount(ip, sh, u, dom, n, uid, gid); return; }
        [c, d] if c == "smb-umount" => { net::smb_umount(d, uid); return; }
        [c, rest @ ..] if c == "printer" => { net::printer(rest); return; }
        [c, v] if c == "brightness" => { brightness(v); println!("ok"); return; }
        [c, v] if c == "power-profile" => { power_profile(v); println!("ok"); return; }
        // servidor SSH: apagado de fábrica; el puerto del cortafuegos se abre y se cierra con él
        [c, v] if c == "ssh" && (v == "on" || v == "off") => {
            if v == "on" {
                run("/usr/bin/bfw", &["allow", "ssh"]); run("/usr/bin/bsvc", &["enable", "sshd"]); run("/usr/bin/bsvc", &["start", "sshd"]);
                // la primera vez crea las claves del equipo, y puede tardar
                if !(0..50).any(|_| { std::thread::sleep(std::time::Duration::from_millis(200)); alive("/run/sshd.pid") }) { die("el servidor SSH no ha arrancado"); }
            } else { run("/usr/bin/bsvc", &["stop", "sshd"]); run("/usr/bin/bsvc", &["disable", "sshd"]); run("/usr/bin/bfw", &["deny", "ssh"]); }
            println!("ok"); return;
        }
        // HDMI-CEC del modo TV (servicio bcec)
        [c, k, v] if c == "cec" && (k == "activo" || k == "energia") && (v == "on" || v == "off") => {
            let f = "/etc/bcec/bcec.conf"; let old = fs::read_to_string(f).unwrap_or_else(|_| die("falta el paquete bcec"));
            let mut out: String = old.lines().filter(|l| l.split('=').next().map(str::trim) != Some(k.as_str())).map(|l| format!("{l}\n")).collect();
            out += &format!("{k}={}\n", if v == "on" { "si" } else { "no" }); write_atomic(f, &out);
            run("/usr/bin/bsvc", &["restart", "bcec"]);
            println!("ok"); return;
        }
        [c, sub, names @ ..] if c == "pkg" => { pkg(sub, names); return; }
        _ => {}
    }
    let (cmd, val) = match args.as_slice() { [c, v] => (c.as_str(), v.as_str()), _ => die("uso: badmin timezone|keymap|hostname|autologin VALOR") };
    match cmd {
        "timezone" => {
            if !valid(val, 64, &['/', '_', '-', '+']) || val.contains("..") { die("zona horaria no válida"); }
            let target = format!("/usr/share/zoneinfo/{val}");
            if !Path::new(&target).is_file() { die("esa zona horaria no existe"); }
            let _ = fs::remove_file("/etc/localtime");
            std::os::unix::fs::symlink(&target, "/etc/localtime").unwrap_or_else(|e| die(&e.to_string()));
        }
        "keymap" => {
            if !valid(val, 32, &['-', '_']) { die("mapa de teclado no válido"); }
            let old = fs::read_to_string("/etc/sysconfig/console").unwrap_or_default();
            let mut out: String = old.lines().filter(|l| !l.starts_with("KEYMAP=")).map(|l| format!("{l}\n")).collect();
            out += &format!("KEYMAP=\"{val}\"\n");
            write_atomic("/etc/sysconfig/console", &out);
            run("/usr/bin/loadkeys", &[val]);
        }
        "hostname" => {
            if !valid(val, 63, &['-']) { die("nombre de equipo no válido (letras, números y guiones)"); }
            write_atomic("/etc/hostname", &format!("{val}\n"));
            let hosts = fs::read_to_string("/etc/hosts").unwrap_or_default();
            let mut out: String = hosts.lines().filter(|l| !l.starts_with("127.0.1.1")).map(|l| format!("{l}\n")).collect();
            out += &format!("127.0.1.1 {val}.localdomain {val}\n");
            write_atomic("/etc/hosts", &out);
            run("/usr/bin/hostname", &[val]);
        }
        "autologin" => {
            if val != "off" {
                if !valid(val, 32, &['-', '_']) { die("usuario no válido"); }
                let ok = fs::read_to_string("/etc/passwd").unwrap_or_default().lines().any(|l| {
                    let f: Vec<_> = l.split(':').collect();
                    f.first() == Some(&val) && f.get(2).and_then(|u| u.parse::<u32>().ok()).is_some_and(|u| u >= 1000)
                });
                if !ok { die("ese usuario no existe o no es un usuario normal"); }
            }
            let it = fs::read_to_string("/etc/inittab").unwrap_or_else(|e| die(&e.to_string()));
            // con la pantalla de inicio buzz-dm en tty1, el inicio automático va en /etc/buzz-dm.conf
            if it.lines().any(|l| l.starts_with("1:2345:respawn:/usr/sbin/buzz-dm")) {
                let user = if val == "off" { "" } else { val };
                write_atomic("/etc/buzz-dm.conf", &format!("# buzz-dm: inicio de sesión de BuzzOS\n# autologin=USUARIO entra solo al arrancar (al cerrar sesión se pide contraseña)\nautologin={user}\n"));
                println!("ok");
                return;
            }
            let line = if val == "off" { "1:2345:respawn:/sbin/agetty --noclear tty1 9600".to_string() }
                       else { format!("1:2345:respawn:/sbin/agetty --noclear --autologin {val} tty1 9600") };
            let out: String = it.lines().map(|l| if l.starts_with("1:2345:respawn:") { format!("{line}\n") } else { format!("{l}\n") }).collect();
            write_atomic("/etc/inittab", &out);
            run("/sbin/telinit", &["q"]);
        }
        _ => die("acción desconocida"),
    }
    println!("ok");
}

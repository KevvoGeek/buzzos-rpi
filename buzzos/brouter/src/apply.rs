//! Pone la configuración en marcha: interfaces, cortafuegos y los programas que hacen el trabajo.
//! Los programas (dnsmasq, hostapd, dhcpcd, pppd, unbound) son hijos de brouter: si uno se cae, se vuelve a lanzar, y solo
//! se reinician cuando cambia lo suyo.
use crate::{conf::*, gen};
use std::{collections::BTreeMap, io::Write, path::{Path, PathBuf}, process::{Child, Command, Stdio}, sync::Mutex, time::{Duration, Instant}};

pub const RUN: &str = "/run/brouter";
pub const VAR: &str = "/var/lib/brouter";

/// Un programa: su orden y el texto de sus archivos (si cambia cualquiera de los dos, se reinicia)
#[derive(Clone, PartialEq, Debug)]
pub struct Prog { pub cmd: Vec<String>, pub files: Vec<(String, String)> }
/// El punto de acceso se ha cerrado varias veces seguidas
pub static AP_FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct Proc { prog: Prog, child: Option<Child>, since: Instant, wait: u64, fails: u32 }
#[derive(Default)]
pub struct Super { all: Mutex<BTreeMap<String, Proc>> }

pub fn log(m: impl AsRef<str>) { eprintln!("brouter: {}", m.as_ref()); }
pub fn sh(a: &[&str]) -> Result<String, String> {
    let o = Command::new(a[0]).args(&a[1..]).stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", a[0]))?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(format!("{}: {}", a.join(" "), String::from_utf8_lossy(&o.stderr).trim())) }
}
pub fn has(i: &str) -> bool { Path::new("/sys/class/net").join(i).exists() }
fn sysctl(k: &str, v: &str) { let p = format!("/proc/sys/{k}"); if let Err(e) = std::fs::write(&p, v) { log(format!("{p}: {e}")); } }

fn spawn(p: &Prog) -> Option<Child> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(&p.cmd[0]); c.args(&p.cmd[1..]).stdin(Stdio::null());
    // si brouter muere, sus programas también: al volver los lanza él
    unsafe { c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM); Ok(()) }); }
    // lo que cuenta el DNS alimenta el bloqueador; el resto va al registro
    let dns = p.cmd[0] == "unbound"; if dns { c.stderr(Stdio::piped()); }
    // hostapd guarda sus mensajes hasta juntar muchos si no cree estar en una consola: se le da una
    let mut tty = None;
    if p.cmd[0] == "hostapd" { use std::os::fd::{FromRawFd, OwnedFd}; let (mut a, mut b) = (0, 0); if unsafe { libc::openpty(&mut a, &mut b, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } == 0 { unsafe { libc::fcntl(a, libc::F_SETFD, libc::FD_CLOEXEC); c.stdout(Stdio::from(OwnedFd::from_raw_fd(b))); tty = Some(std::fs::File::from_raw_fd(a)); } } }
    let mut k = c.spawn().map_err(|e| log(format!("{}: {e}", p.cmd[0]))).ok()?;
    if let Some(e) = k.stderr.take() { std::thread::spawn(move || for l in std::io::BufRead::lines(std::io::BufReader::new(e)) { let Ok(l) = l else { break }; if !crate::anuncios::line(&l) { eprintln!("{l}"); } }); }
    drop(c); if let Some(t) = tty { std::thread::spawn(move || for l in std::io::BufRead::lines(std::io::BufReader::new(t)) { let Ok(l) = l else { break }; crate::vigila::antenna_line(l.trim_end()); }); }
    Some(k)
}
fn stop(p: &mut Proc) {
    let Some(mut c) = p.child.take() else { return };
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    for _ in 0..40 { if let Ok(Some(_)) = c.try_wait() { return; } std::thread::sleep(Duration::from_millis(100)); }
    let _ = c.kill(); let _ = c.wait();
}
impl Super {
    fn set(&self, want: BTreeMap<String, Prog>) -> Result<(), String> {
        let mut all = self.all.lock().unwrap();
        for (k, p) in all.iter_mut() { if want.get(k) != Some(&p.prog) { stop(p); } }
        all.retain(|k, p| want.get(k) == Some(&p.prog));
        for (k, w) in want {
            if all.contains_key(&k) { continue; }
            for (f, t) in &w.files { crate::write(Path::new(f), t, 0o600)?; }
            all.insert(k, Proc { child: spawn(&w), prog: w, since: Instant::now(), wait: 1, fails: 0 });
        }
        Ok(())
    }
    /// Vuelve a lanzar lo que se haya caído, cada vez con más calma si no aguanta
    pub fn tend(&self) {
        for (k, p) in self.all.lock().unwrap().iter_mut() {
            if let Some(c) = &mut p.child { match c.try_wait() { Ok(None) => { if p.since.elapsed().as_secs() > 60 { p.wait = 1; p.fails = 0; } continue; } Ok(Some(s)) => { log(format!("{k} se ha cerrado ({s})")); if k == "unbound" && std::os::unix::process::ExitStatusExt::signal(&s) == Some(9) { crate::anuncios::menos(crate::anuncios::cargados()); } p.child = None; p.since = Instant::now(); p.fails += 1; if k == "hostapd" && p.fails == 3 { AP_FAIL.store(true, std::sync::atomic::Ordering::Relaxed); } } Err(_) => continue } }
            if p.since.elapsed().as_secs() >= p.wait { p.wait = (p.wait * 2).min(30); p.since = Instant::now(); p.child = spawn(&p.prog); }
        }
    }
    pub fn running(&self) -> Vec<(String, bool)> { self.all.lock().unwrap().iter_mut().map(|(k, p)| (k.clone(), p.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))))).collect() }
    pub fn end(&self) { self.all.lock().unwrap().iter_mut().for_each(|(_, p)| stop(p)); }
}

/// Los programas que hacen falta para esta configuración
pub fn progs(c: &Conf) -> BTreeMap<String, Prog> {
    let mut m = BTreeMap::new(); let f = |n: &str| format!("{RUN}/{n}"); let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    m.insert("dnsmasq".into(), Prog { cmd: v(&["dnsmasq", "-k", "--log-facility=-", "-C", &f("dnsmasq.conf")]), files: vec![(f("dnsmasq.conf"), gen::dnsmasq(c))] });
    m.insert("unbound".into(), Prog { cmd: v(&["unbound", "-d", "-c", &f("unbound.conf")]), files: vec![(f("unbound.conf"), gen::unbound(c))] });
    if c.wifi.activo { let mut p = Prog { cmd: v(&["hostapd", "-d", &f("hostapd.conf")]), files: vec![(f("hostapd.conf"), gen::hostapd(c))] };
        // la segunda antena solo si está: si falta, la primera funciona igual
        if let Some(t) = gen::hostapd2(c).filter(|_| has(&c.wifi.puerto2)) { p.cmd.push(f("hostapd2.conf")); p.files.push((f("hostapd2.conf"), t)); }
        m.insert("hostapd".into(), p); }
    match c.wan.modo {
        WanMode::Dhcp => { m.insert("dhcpcd".into(), Prog { cmd: v(&["dhcpcd", "-B", "-f", &f("dhcpcd.conf"), &c.wan_link()]), files: vec![(f("dhcpcd.conf"), gen::dhcpcd(c))] }); }
        WanMode::Pppoe => { m.insert("pppd".into(), Prog { cmd: v(&["pppd", "file", &f("ppp.conf")]), files: vec![(f("ppp.conf"), gen::ppp(c))] }); }
        WanMode::Fija => {}
    }
    // con IP fija o PPPoE, dhcpcd se ocupa solo de IPv6
    if c.wan.modo != WanMode::Dhcp && c.ipv6.modo == Modo6::Auto { m.insert("dhcpcd6".into(), Prog { cmd: v(&["dhcpcd", "-B", "-6", "-f", &f("dhcpcd.conf"), &c.wan_if()]), files: vec![(f("dhcpcd.conf"), gen::dhcpcd(c))] }); }
    if c.bgp.activo || c.dn42.activo { m.insert("bird".into(), Prog { cmd: v(&["bird", "-f", "-c", &f("bird/bird.conf"), "-s", crate::bgp::SOCK]), files: vec![] }); }
    m.extend(crate::tienda::progs(c)); m.extend(crate::vpn::progs(c));
    m
}
/// Los complementos cambian sus listas por su cuenta: se mira de vez en cuando
pub fn refresh(s: &Super, c: &Conf) { if !c.complementos.is_empty() { if let Err(e) = s.set(progs(c)) { log(e); } } }

/// ¿Hay IPv6 en casa que reenviar? La de la operadora, o la de mis prefijos de BGP o de DN42 aunque la operadora no dé
pub fn v6_casa(c: &Conf) -> bool { c.ipv6.modo != Modo6::No || crate::bgp::casa(c).1.is_some() || (c.dn42.activo && c.dn42.red_casa && !c.dn42.prefijo6.is_empty()) }
/// Crea o quita las interfaces virtuales y pone las direcciones. Se puede repetir: solo cambia lo que haga falta
fn links(c: &Conf) -> Result<(), String> {
    let (phy, link) = (&c.wan.puerto, c.wan_link());
    if !has("br0") { sh(&["ip", "link", "add", "br0", "type", "bridge", "stp_state", "0", "forward_delay", "0"])?; }
    // dirección fija del puente, sacada de la del puerto: si no, cambiaría al entrar y salir interfaces
    if let Ok(m) = std::fs::read_to_string(format!("/sys/class/net/{phy}/address")) { if let Some(x) = m.trim().get(2..) { let _ = sh(&["ip", "link", "set", "br0", "address", &format!("06{x}")]); } }
    let cable = c.lan.modo == LanMode::Cable;
    if cable != has("wan0") || (!cable && sh(&["ip", "-o", "link", "show", phy]).is_ok_and(|s| s.contains(" master br0 ") && !c.members().contains(phy))) {
        let _ = sh(&["ip", "link", "del", "wan0"]); let _ = sh(&["ip", "link", "set", phy, "nomaster"]);
    }
    if has(phy) { let _ = sh(&["ip", "link", "set", phy, "up"]); } else { log(format!("no está el puerto {phy}")); }
    // el cable forma parte de la casa en «un solo cable» y con VLAN (donde la casa va sin etiqueta)
    if c.members().contains(phy) && has(phy) { let _ = sh(&["ip", "addr", "flush", "dev", phy]); }
    if c.wan.vlan > 0 && !has(&link) && has(phy) { sh(&["ip", "link", "add", "link", phy, "name", &link, "type", "vlan", "id", &c.wan.vlan.to_string()])?; }
    for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with(&format!("{phy}.")) && n != link { let _ = sh(&["ip", "link", "del", &n]); } }
    let want = c.members();
    for e in std::fs::read_dir("/sys/class/net/br0/brif").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if !want.contains(&n) && n != c.wifi.puerto && n != c.wifi.puerto2 && Path::new(&format!("/sys/class/net/{n}/device")).exists() { let _ = sh(&["ip", "link", "set", &n, "nomaster"]); } }
    for p in &want { if has(p) { if p != phy { let _ = sh(&["ip", "addr", "flush", "dev", p]); } sh(&["ip", "link", "set", p, "master", "br0", "up"])?; } else { log(format!("no está el puerto {p}")); } }
    if cable && !has("wan0") { sh(&["ip", "link", "add", "link", "br0", "name", "wan0", "type", "macvlan", "mode", "private"])?; }
    sh(&["ip", "link", "set", "br0", "up"])?;
    // la red de invitados: su propio puente, donde hostapd mete su segunda red
    if crate::portal::activo(c) {
        if !has(crate::portal::IF) { sh(&["ip", "link", "add", crate::portal::IF, "type", "bridge", "stp_state", "0", "forward_delay", "0"])?; }
        sh(&["ip", "link", "set", crate::portal::IF, "up"])?; addr(crate::portal::IF, &format!("{}/24", c.invitados.ip))?;
    } else if has(crate::portal::IF) { let _ = sh(&["ip", "link", "del", crate::portal::IF]); }
    if has(&link) { sh(&["ip", "link", "set", &link, "up"])?; }
    addr("br0", &format!("{}/{}", c.lan.ip, c.lan_mask()))?;
    if c.wan.modo == WanMode::Fija && has(&link) { addr(&link, &c.wan.ip)?; }
    // las IPv6 puestas a mano llevan su propia marca (proto 77) para poder retirarlas
    for i in ["br0", &link] { if has(i) { let _ = sh(&["ip", "-6", "addr", "flush", "dev", i, "proto", "77"]); } }
    if c.ipv6.modo == Modo6::Fija {
        let p = c.ipv6.prefijo.split('/').next().unwrap_or("").parse::<std::net::Ipv6Addr>().map_err(|e| e.to_string())?;
        sh(&["ip", "-6", "addr", "replace", &format!("{}/64", std::net::Ipv6Addr::from(u128::from(p) | 1)), "dev", "br0", "proto", "77"])?;
        if !c.ipv6.ip.is_empty() && has(&link) { sh(&["ip", "-6", "addr", "replace", &c.ipv6.ip, "dev", &link, "proto", "77"])?; }
    }
    routes(c, true);
    Ok(())
}
/// Las rutas que tienen que estar: destino, salto y métrica
fn wanted(c: &Conf) -> Vec<(String, String, u32)> {
    let mut v: Vec<_> = c.rutas.iter().filter(|r| r.activo).map(|r| (r.destino.clone(), r.via.clone(), r.metrica)).collect();
    if c.wan.modo == WanMode::Fija { v.push(("default".into(), c.wan.puerta.clone(), 0)); }
    if c.ipv6.modo == Modo6::Fija && !c.ipv6.puerta.is_empty() { v.push(("::/0".into(), c.ipv6.puerta.clone(), 0)); }
    v
}
/// Se repasan cada poco: al caerse un cable, el kernel las quita, y hay saltos que tardan en existir
pub fn routes(c: &Conf, clean: bool) {
    if clean { for f in ["-4", "-6"] { let _ = sh(&["ip", f, "route", "flush", "proto", "77"]); } }
    for (d, via, m) in wanted(c) {
        let f = if via.contains(':') { "-6" } else { "-4" }; let m = m.to_string();
        let mut a = vec!["ip", f, "route", "replace", &d, "via", &via, "proto", "77"]; if m != "0" { a.extend(["metric", &m]); }
        let link = c.wan_link(); if via.starts_with("fe80:") { a.extend(["dev", &link]); }
        if let Err(e) = sh(&a) { if clean { log(e); } }
    }
}
/// Deja `ip` como única dirección IPv4 de la interfaz
fn addr(i: &str, ip: &str) -> Result<(), String> {
    let now = sh(&["ip", "-4", "-o", "addr", "show", "dev", i])?; let have: Vec<&str> = now.lines().filter_map(|l| l.split_whitespace().skip_while(|w| *w != "inet").nth(1)).collect();
    if !have.contains(&ip) { sh(&["ip", "addr", "add", ip, "brd", "+", "dev", i])?; }
    for h in have { if h != ip { let _ = sh(&["ip", "addr", "del", h, "dev", i]); } } Ok(())
}

pub fn nft(t: &str) -> Result<(), String> {
    let mut p = Command::new("nft").args(["-f", "-"]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("nft: {e}"))?;
    p.stdin.take().unwrap().write_all(t.as_bytes()).map_err(|e| e.to_string())?; let o = p.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(format!("nft: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("error"))) }
}

pub fn apply(s: &Super, c: &Conf) -> Result<(), String> {
    check(c)?;
    for d in [RUN, VAR, crate::tienda::DNS] { std::fs::create_dir_all(PathBuf::from(d)).map_err(|e| format!("{d}: {e}"))?; }
    // primero el cortafuegos: en ningún momento hay reenvío sin reglas
    nft(&gen::nft(c))?; if let Err(e) = nft(&gen::puente(c)) { log(format!("separar el Wi-Fi: {e}")); }
    for (k, v) in [("net/ipv4/conf/all/rp_filter", "2"), ("net/ipv4/conf/all/arp_ignore", "1"), ("net/ipv4/conf/all/arp_announce", "2"), ("net/ipv4/conf/all/accept_redirects", "0"), ("net/ipv4/conf/all/send_redirects", "0"), ("net/ipv4/conf/default/send_redirects", "0"), ("net/ipv6/conf/all/accept_redirects", "0"), ("net/ipv6/conf/all/forwarding", if v6_casa(c) { "1" } else { "0" })] { sysctl(k, v); }
    // al cambiar el modo de internet no pueden quedar direcciones ni rutas del anterior
    let want = progs(c); let old: Vec<String> = s.running().into_iter().map(|r| r.0).collect(); let was = |n: &str| old.iter().any(|o| o == n);
    if was("dhcpcd") && !want.contains_key("dhcpcd") || was("pppd") && !want.contains_key("pppd") { let keep: BTreeMap<_, _> = want.iter().filter(|(k, _)| was(k)).map(|(k, v)| (k.clone(), v.clone())).collect(); s.set(keep)?; }
    if c.wan.modo != WanMode::Fija { let l = c.wan_link(); if has(&l) && !was("dhcpcd") { let _ = sh(&["ip", "addr", "flush", "dev", &l]); } }
    links(c)?;
    // primero se comprueba BGP: si está mal, el cambio no entra
    crate::dn42::links(c, true)?;
    crate::bgp::links(c, true)?;
    crate::vpn::links(c)?;
    if c.bgp.activo || c.dn42.activo { crate::bgp::apply(c, s.running().iter().any(|r| r.0 == "bird" && r.1))?; }
    crate::anuncios::prepare(c)?;
    s.set(want)?;
    sysctl("net/ipv4/ip_forward", "1");
    crate::rendimiento::tune(c);
    // lo ya abierto obedece también a las reglas nuevas en el siguiente paquete: las de cortar van antes que «established»
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reenvio_v6() {
        let mut c = Conf::default(); assert!(v6_casa(&c) == (c.ipv6.modo != Modo6::No)); c.ipv6.modo = Modo6::No; assert!(!v6_casa(&c));
        c.bgp.activo = true; c.bgp.casa = true; c.bgp.prefijos = vec!["2a06:9801:7d5::/48".into()]; assert!(v6_casa(&c), "con el prefijo de BGP en casa hay que reenviar IPv6 aunque la operadora no dé");
    }
    #[test]
    fn solo_lo_necesario() {
        let mut c = Conf::default(); c.wifi.clave = "12345678".into(); let a = progs(&c);
        assert_eq!(a.keys().collect::<Vec<_>>(), ["dhcpcd", "dnsmasq", "hostapd", "unbound"]);
        c.wifi.canal = 40; let b = progs(&c); assert!(a["hostapd"] != b["hostapd"] && a["dnsmasq"] == b["dnsmasq"] && a["dhcpcd"] == b["dhcpcd"]);
        c.wan.modo = WanMode::Fija; c.wifi.activo = false; assert_eq!(progs(&c).keys().collect::<Vec<_>>(), ["dhcpcd6", "dnsmasq", "unbound"]);
    }
    #[test]
    fn vigilar() {
        let s = Super::default(); let p = |x: &str| BTreeMap::from([("a".to_string(), Prog { cmd: vec!["sleep".into(), x.into()], files: vec![] })]);
        s.set(p("50")).unwrap(); let id = s.all.lock().unwrap()["a"].child.as_ref().unwrap().id(); s.set(p("50")).unwrap(); assert_eq!(s.all.lock().unwrap()["a"].child.as_ref().unwrap().id(), id);
        unsafe { libc::kill(id as i32, libc::SIGKILL) }; std::thread::sleep(Duration::from_millis(100)); assert!(!s.running()[0].1); s.tend(); std::thread::sleep(Duration::from_millis(1100)); s.tend(); assert!(s.running()[0].1); s.end(); assert!(!s.running()[0].1);
    }
}

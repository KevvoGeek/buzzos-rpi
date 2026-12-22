//! Red Wi-Fi de invitados y su portal cautivo («aceptar condiciones»).
//! Los invitados van en su propio puente (brinv), sin llegar a casa ni a la web del router. Con el complemento rt-portal,
//! hasta que no aceptan las condiciones no salen a internet: lo que pidan por HTTP se lleva a la página del portal (puerto 2050).
//! Los equipos aceptados viven en la memoria (un conjunto de nftables con caducidad): al reiniciar se vuelve a pedir.
use crate::{apply::{log, sh}, conf::*};
use std::{collections::BTreeMap, io::{Read, Write}, net::{IpAddr, Ipv4Addr, TcpListener, TcpStream}, sync::Mutex, time::{Duration, SystemTime, UNIX_EPOCH}};

pub const IF: &str = "brinv";
pub const PUERTO: u16 = 2050;
/// lo trae el paquete rt-portal
const FICHA: &str = "/usr/share/brouter/complementos/portal.toml";
/// MAC → cuándo caduca (segundos Unix)
static OK: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
pub fn instalado() -> bool { cfg!(test) || std::path::Path::new(FICHA).exists() }
pub fn activo(c: &Conf) -> bool { c.invitados.activo && c.wifi.activo }
pub fn con_portal(c: &Conf) -> bool { activo(c) && c.invitados.portal && instalado() }
fn base(c: &Conf) -> Option<[u8; 3]> { let o = ip4(&c.invitados.ip)?.octets(); Some([o[0], o[1], o[2]]) }
pub fn net(c: &Conf) -> String { base(c).map(|b| format!("{}.{}.{}.0/24", b[0], b[1], b[2])).unwrap_or_default() }
fn host(c: &Conf, n: u8) -> String { base(c).map(|b| format!("{}.{}.{}.{n}", b[0], b[1], b[2])).unwrap_or_default() }

pub fn check(c: &Conf) -> Result<(), String> {
    let i = &c.invitados; if !i.activo { return Ok(()); }
    if i.ssid.is_empty() || i.ssid.len() > 32 || i.ssid.chars().any(char::is_control) { return Err("El nombre de la red de invitados tiene que tener entre 1 y 32 caracteres".into()); }
    if !i.clave.is_empty() && !(8..=63).contains(&i.clave.len()) || i.clave.chars().any(|ch| !(' '..='~').contains(&ch)) { return Err("La contraseña de invitados va vacía (red abierta) o con 8 a 63 letras, números o signos".into()); }
    // la antena integrada de la Pi no lleva bien dos redes a la vez: si hostapd no arranca, también se iría la de casa
    if crate::antena::of(&c.wifi.puerto).is_some_and(|a| a.driver == "brcmfmac") { return Err("La antena de la Raspberry Pi no puede emitir también la red de invitados: usa una antena USB".into()); }
    if i.ssid == c.wifi.ssid { return Err("La red de invitados tiene que llamarse distinto que la de casa".into()); }
    let Some(ip) = ip4(&i.ip) else { return Err("La IP de la red de invitados no es válida".into()) };
    let o = ip.octets(); if !ip.is_private() || o[3] == 0 || o[3] == 255 { return Err("La red de invitados tiene que ser privada (por ejemplo 192.168.78.1)".into()); }
    let l = ip4(&c.lan.ip).map(|x| x.octets()).unwrap_or_default(); if l[..3] == o[..3] { return Err("La red de invitados no puede ser la misma que la de casa".into()); }
    if !(1..=720).contains(&i.horas) { return Err("El acceso de invitados dura de 1 a 720 horas".into()); }
    if i.condiciones.chars().count() > 4000 { return Err("Las condiciones son demasiado largas".into()); }
    Ok(())
}

/// MAC de la red de invitados: la de la antena con el bit de «dirección local» (como hace OpenWrt). Puesta a mano,
/// hostapd no exige que la de la antena acabe en un bloque alineado (si no, no arranca y se lleva también la red de casa)
pub fn bssid(radio: &str) -> Option<String> {
    let mut o: Vec<u8> = radio.split(':').map(|x| u8::from_str_radix(x, 16)).collect::<Result<_, _>>().ok()?; if o.len() != 6 { return None; }
    if o[0] & 2 == 0 { o[0] |= 2; } else { o[5] ^= 0x80; }
    Some(o.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}
/// Lo que va en hostapd tras la red de casa: una segunda red en la misma antena, en el puente de invitados
pub fn bss(c: &Conf, radio: &str) -> String {
    if !activo(c) { return String::new(); }
    let mac = if cfg!(test) { Some("00:11:22:33:44:55".to_string()) } else { std::fs::read_to_string(format!("/sys/class/net/{radio}/address")).ok() };
    let Some(b) = mac.as_deref().and_then(|m| bssid(m.trim())) else { return String::new() };
    let i = &c.invitados; let ssid: String = i.ssid.bytes().map(|b| format!("{b:02x}")).collect();
    let mut s = format!("bss={radio}i\nbssid={b}\nbridge={IF}\nssid2={ssid}\nutf8_ssid=1\nap_isolate=1\nwmm_enabled=1\n");
    if !i.clave.is_empty() { s += &format!("auth_algs=1\nwpa=2\nrsn_pairwise=CCMP\nwpa_key_mgmt=WPA-PSK\nwpa_passphrase={}\n", i.clave); }
    s
}
/// DHCP para invitados: con sus propias puerta y DNS (las de casa no les valen) y, con portal, dónde está (RFC 8910)
pub fn dnsmasq(c: &Conf) -> String {
    if !activo(c) { return String::new(); }
    let g = &c.invitados.ip; let mut s = format!("interface={IF}\ndhcp-range=set:inv,{},{},2h\ndhcp-option=tag:inv,option:router,{g}\ndhcp-option=tag:inv,option:dns-server,{g}\ndhcp-option=tag:inv,option:ntp-server,{g}\n", host(c, 10), host(c, 250));
    if con_portal(c) { s += &format!("dhcp-option=tag:inv,114,\"http://{g}:{PUERTO}/\"\n"); }
    s
}
/// Cortafuegos: [conjunto, entrada, reenvío, antes (nat)]. Los invitados solo ven internet y, del router, el DHCP, el DNS, la hora y el portal
pub fn nft(c: &Conf) -> [String; 4] {
    if !activo(c) { return Default::default(); }
    let (wan, g, p) = (c.wan_if(), &c.invitados.ip, con_portal(c));
    let mut e = format!("    iifname \"{IF}\" udp dport {{ 67, 123 }} accept\n    iifname \"{IF}\" meta l4proto {{ tcp, udp }} th dport 53 accept\n    iifname \"{IF}\" icmp type echo-request accept\n");
    if !p { return [String::new(), e, format!("    iifname \"{IF}\" oifname \"{wan}\" accept\n"), String::new()]; }
    e += &format!("    iifname \"{IF}\" tcp dport {PUERTO} accept comment \"el portal de invitados\"\n");
    let v = vigentes(); let el = if v.is_empty() { String::new() } else { format!(" elements = {{ {} }};", v.iter().map(|(m, s)| format!("{m} timeout {s}s")).collect::<Vec<_>>().join(", ")) };
    [format!("  set portal_ok {{ type ether_addr; flags timeout;{el} }}\n"), e, format!("    iifname \"{IF}\" oifname \"{wan}\" ether saddr @portal_ok accept\n"),
     format!("    iifname \"{IF}\" ether saddr != @portal_ok tcp dport 80 dnat ip to {g}:{PUERTO}\n")]
}
/// Los aceptados que siguen valiendo: MAC y segundos que les quedan
pub fn vigentes() -> Vec<(String, u64)> { let t = now(); let mut m = OK.lock().unwrap_or_else(|e| e.into_inner()); m.retain(|_, x| *x > t + 5); m.iter().map(|(k, x)| (k.clone(), x - t)).collect() }
/// Cuántos invitados han aceptado y siguen dentro
pub fn cuantos() -> usize { vigentes().len() }
fn alta(mac: &str, horas: u32) -> Result<(), String> {
    let s = horas as u64 * 3600; OK.lock().unwrap_or_else(|e| e.into_inner()).insert(mac.to_string(), now() + s);
    // si ya estaba, se le alarga: se quita y se vuelve a poner con la caducidad nueva
    let _ = sh(&["nft", "delete", "element", "inet", "brouter", "portal_ok", &format!("{{ {mac} }}")]);
    sh(&["nft", "add", "element", "inet", "brouter", "portal_ok", &format!("{{ {mac} timeout {s}s }}")]).map(|_| ())
}
/// La MAC de un invitado por su IP (solo en el puente de invitados)
fn mac_de(ip: Ipv4Addr) -> Option<String> {
    std::fs::read_to_string("/proc/net/arp").ok()?.lines().skip(1).find_map(|l| { let w: Vec<&str> = l.split_whitespace().collect();
        (w.len() >= 6 && w[0] == ip.to_string() && w[5] == IF && w[3] != "00:00:00:00:00:00").then(|| w[3].to_lowercase()) })
}
fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }
pub fn pagina(c: &Conf, hecho: Option<bool>) -> String {
    let i = &c.invitados; let horas = if i.horas % 24 == 0 { let d = i.horas / 24; if d == 1 { "1 día".to_string() } else { format!("{d} días") } } else if i.horas == 1 { "1 hora".into() } else { format!("{} horas", i.horas) };
    let cuerpo = match hecho {
        Some(true) => format!("<h1>Ya tienes internet</h1><p>Puedes cerrar esta página. El acceso dura {horas}.</p>"),
        Some(false) => "<h1>No te encuentro</h1><p>Vuelve a conectarte a la red y prueba otra vez.</p><p><a href=\"/\">Volver</a></p>".into(),
        None => format!("<h1>{}</h1><div class=\"c\">{}</div><form method=\"post\" action=\"/conectar\"><button>Acepto: conectar</button></form><p class=\"n\">El acceso dura {horas}.</p>",
            esc(&i.ssid), esc(&i.condiciones).split("\n\n").map(|p| format!("<p>{}</p>", p.replace('\n', "<br>"))).collect::<String>()),
    };
    format!("<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title>\
<style>body{{font:17px/1.5 system-ui,sans-serif;background:#f4f5f7;color:#1d2330;margin:0;display:flex;min-height:100vh;align-items:center;justify-content:center}}\
main{{background:#fff;max-width:30rem;margin:1rem;padding:1.6rem 1.8rem;border-radius:14px;box-shadow:0 4px 24px #0002}}h1{{font-size:1.4rem;margin:0 0 .8rem}}\
.c{{max-height:50vh;overflow:auto}}button{{font:inherit;width:100%;padding:.8rem;margin-top:1rem;border:0;border-radius:10px;background:#2563eb;color:#fff;cursor:pointer}}\
.n{{color:#667;font-size:.9rem;text-align:center}}</style><main>{cuerpo}</main></html>", esc(&i.ssid))
}
fn responde(mut t: TcpStream, conf: &Conf) {
    let _ = t.set_read_timeout(Some(Duration::from_secs(5))); let _ = t.set_write_timeout(Some(Duration::from_secs(5)));
    let mut b = vec![0u8; 8192]; let n = t.read(&mut b).unwrap_or(0); let r = String::from_utf8_lossy(&b[..n]);
    let mut l = r.lines().next().unwrap_or("").split_whitespace(); let (m, p) = (l.next().unwrap_or(""), l.next().unwrap_or("/"));
    let html = if !con_portal(conf) { "<!doctype html><p>El portal no está activo.</p>".to_string() } else if m == "POST" && p.starts_with("/conectar") {
        let ip = t.peer_addr().ok().and_then(|a| match a.ip() { IpAddr::V4(i) => Some(i), IpAddr::V6(i) => i.to_ipv4_mapped() });
        let ok = ip.and_then(mac_de).map(|mac| alta(&mac, conf.invitados.horas).map_err(|e| log(format!("portal: {e}"))).is_ok());
        if ok == Some(true) { log(format!("portal: un invitado ha aceptado las condiciones ({})", ip.map(|i| i.to_string()).unwrap_or_default())); }
        pagina(conf, Some(ok == Some(true)))
    } else { pagina(conf, None) };
    let _ = write!(t, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{html}", html.len());
}
/// El servidor del portal: siempre escuchando, pero el cortafuegos solo deja llegar desde la red de invitados
pub fn serve(conf: impl Fn() -> Conf + Send + Sync + 'static) {
    let s = loop { match TcpListener::bind(("0.0.0.0", PUERTO)) { Ok(s) => break s, Err(e) => { log(format!("portal: {e}")); std::thread::sleep(Duration::from_secs(30)); } } };
    let conf = std::sync::Arc::new(conf);
    for t in s.incoming().flatten() { let c = conf.clone(); std::thread::spawn(move || responde(t, &c())); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Conf { let mut c = crate::anuncios::tests::sample(); c.invitados.activo = true; c.invitados.clave = "clave de invitados".into(); c }
    #[test]
    fn invitados() {
        let mut c = sample(); check(&c).unwrap(); assert_eq!(net(&c), "192.168.78.0/24");
        assert_eq!(bssid("00:11:22:33:44:55").as_deref(), Some("02:11:22:33:44:55")); assert_eq!(bssid("06:11:22:33:44:55").as_deref(), Some("06:11:22:33:44:d5")); assert!(bssid("x").is_none());
        let b = bss(&c, "wlan0"); assert!(b.starts_with("bss=wlan0i\nbssid=02:11:22:33:44:55\nbridge=brinv\n") && b.contains("ap_isolate=1") && b.contains("wpa_passphrase=clave de invitados"));
        c.invitados.clave.clear(); assert!(!bss(&c, "wlan0").contains("wpa=")); check(&c).unwrap();
        let d = dnsmasq(&c); assert!(d.contains("interface=brinv") && d.contains("dhcp-range=set:inv,192.168.78.10,192.168.78.250,2h") && d.contains("tag:inv,option:router,192.168.78.1"));
        // sin portal salen directamente
        c.invitados.portal = false; assert!(!dnsmasq(&c).contains("114")); let [s, e, f, a] = nft(&c); assert!(s.is_empty() && a.is_empty() && e.contains("iifname \"brinv\" udp dport { 67, 123 } accept") && !e.contains("2050") && f.contains("oifname \"eth0\" accept"));
        c.invitados.portal = true; let [s, e, f, a] = nft(&c); assert!(s.contains("set portal_ok { type ether_addr; flags timeout; }") && e.contains("tcp dport 2050 accept") && f.contains("ether saddr @portal_ok accept") && a.contains("ether saddr != @portal_ok tcp dport 80 dnat ip to 192.168.78.1:2050"));
        assert!(dnsmasq(&c).contains("dhcp-option=tag:inv,114,\"http://192.168.78.1:2050/\""));
        c.invitados.ip = c.lan.ip.clone(); assert!(check(&c).is_err()); c.invitados.ip = "8.8.8.1".into(); assert!(check(&c).is_err());
        c.invitados.ip = "192.168.78.1".into(); c.invitados.ssid = c.wifi.ssid.clone(); assert!(check(&c).is_err());
        c.invitados.ssid = "Invitados".into(); c.invitados.horas = 0; assert!(check(&c).is_err());
        c.invitados.activo = false; assert!(bss(&c, "wlan0").is_empty() && dnsmasq(&c).is_empty() && nft(&c)[1].is_empty());
    }
    #[test]
    fn pagina_portal() {
        let mut c = sample(); c.invitados.condiciones = "Primera <b>línea</b>\n\nSegunda".into(); c.invitados.horas = 48;
        let p = pagina(&c, None); assert!(p.contains("<p>Primera &lt;b&gt;línea&lt;/b&gt;</p><p>Segunda</p>") && p.contains("action=\"/conectar\"") && p.contains("2 días"));
        assert!(pagina(&c, Some(true)).contains("Ya tienes internet"));
    }
}

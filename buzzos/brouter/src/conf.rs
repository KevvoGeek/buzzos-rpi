//! Configuración del router (/etc/brouter/router.toml) y su validación.
//! Todo lo que se escribe en los archivos de nft, dnsmasq, hostapd… sale de aquí y pasa antes por `check`: ningún texto
//! del navegador llega a otro programa sin comprobar.
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WanMode { #[default] Dhcp, Fija, Pppoe }

/// Por dónde llega la red de casa
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LanMode {
    /// el cable solo trae internet; la casa va por el Wi-Fi de la Pi (aislada)
    #[default] Wifi,
    /// internet y la casa por el mismo cable y un switch normal: cómodo, pero no aísla a los equipos por cable
    Cable,
    /// el mismo cable con un switch gestionable: internet llega etiquetado en `wan.vlan`
    Vlan,
    /// un puerto para internet y otros para la casa: BPI-R64, o la Pi con un adaptador de red USB
    Puertos,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wan { pub puerto: String, pub modo: WanMode, pub vlan: u16, pub ip: String, pub puerta: String, pub dns: Vec<Ipv4Addr>, pub usuario: String, pub clave: String }
impl Default for Wan { fn default() -> Self { Wan { puerto: "eth0".into(), modo: WanMode::Dhcp, vlan: 0, ip: String::new(), puerta: String::new(), dns: vec![], usuario: String::new(), clave: String::new() } } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
/// `mascara`: 24 de fábrica; más pequeña (hasta /29) cuando la casa usa la red de DN42. `desde` y `hasta` son el último número
pub struct Lan { pub modo: LanMode, pub puertos: Vec<String>, pub ip: String, pub mascara: u8, pub desde: u8, pub hasta: u8, pub horas: u16, pub dominio: String }
impl Default for Lan { fn default() -> Self { Lan { modo: LanMode::Wifi, puertos: vec![], ip: "192.168.77.1".into(), mascara: 24, desde: 100, hasta: 249, horas: 12, dominio: "casa".into() } } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wifi { pub activo: bool, pub puerto: String, /** la antena elegida; vacía: la de la placa */ pub mac: String, pub ssid: String, pub clave: String, pub banda: u8, pub canal: u8, pub pais: String, pub wpa3: bool,
    /** segunda antena (routers de doble banda): la misma red en 2,4 GHz; vacía: no hay */ pub puerto2: String, pub canal2: u8 }
impl Default for Wifi { fn default() -> Self { Wifi { activo: true, puerto: "wlan0".into(), mac: String::new(), ssid: "BuzzOS".into(), clave: String::new(), banda: 5, canal: 36, pais: "ES".into(), wpa3: false, puerto2: String::new(), canal2: 6 } } }

/// Equipo conocido: nombre, dirección reservada y si puede salir a internet
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Equipo { pub mac: String, pub nombre: String, pub ip: String, pub bloqueado: bool }

/// Puerto abierto desde internet hacia un equipo de casa
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Abrir { pub activo: bool, pub nombre: String, pub proto: Proto, pub puertos: String, pub destino: String, pub puerto: u16 }

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Proto { #[default] Tcp, Udp, Ambos, Todo }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Accion { Permitir, #[default] Bloquear }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Zona { #[default] Casa, Internet, Router }

/// Regla del cortafuegos; se miran en orden y gana la primera que coincide
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Regla { pub activo: bool, pub nombre: String, pub accion: Accion, pub de: Zona, pub origen: String, pub a: Zona, pub destino: String, pub proto: Proto, pub puertos: String, pub registrar: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Cortafuegos { pub ping: bool, pub registrar: bool }

/// IPv6: del prefijo que da la operadora (DHCPv6-PD) o con uno propio
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Modo6 { No, #[default] Auto, Fija }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Ipv6 { pub modo: Modo6, pub ip: String, pub puerta: String, pub prefijo: String }

/// Ruta estática, IPv4 o IPv6
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Ruta { pub activo: bool, pub nombre: String, pub destino: String, pub via: String, pub metrica: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tipo {
    /// me da internet: le anuncio lo mío y lo de mis downstream, y me puede dar todo
    #[default] Upstream,
    /// intercambio: cada uno da lo suyo y lo de sus downstream
    Peer,
    /// le doy internet: recibe todo, y solo se le acepta lo que es suyo según el registro
    Downstream,
    /// el servidor de rutas de un punto de intercambio: no aparece en el camino ni es el siguiente salto
    Routeserver,
    /// al revés: el servidor de rutas soy yo y este es uno de los que se conectan
    Rsclient,
    /// otro router mío, con mi mismo AS
    Ibgp,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ModoAct { /// ni buscar
    No, /// buscar y avisar
    #[default] Avisar, /// instalar a la hora elegida y reiniciar si hace falta
    Sola }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Actualizar { pub modo: ModoAct, pub hora: u8 }
impl Default for Actualizar { fn default() -> Self { Actualizar { modo: ModoAct::Avisar, hora: 4 } } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClienteWg { pub activo: bool, pub nombre: String, pub numero: u8, pub publica: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClienteOv { pub activo: bool, pub nombre: String }
/// «todo»: el cliente manda por aquí también su internet, no solo lo de casa
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wg { pub activo: bool, pub puerto: u16, pub red: String, pub red6: String, pub todo: bool, #[serde(rename = "cliente")] pub clientes: Vec<ClienteWg> }
impl Default for Wg { fn default() -> Self { Wg { activo: false, puerto: 51820, red: "10.77.0.0/24".into(), red6: "fdb2:5e1f:7a00:77::/64".into(), todo: true, clientes: vec![] } } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ovpn { pub activo: bool, pub puerto: u16, pub tcp: bool, pub red: String, pub todo: bool, #[serde(rename = "cliente")] pub clientes: Vec<ClienteOv> }
impl Default for Ovpn { fn default() -> Self { Ovpn { activo: false, puerto: 1194, tcp: false, red: "10.78.0.0/24".into(), todo: true, clientes: vec![] } } }
/// `servidor`: nombre o IP pública por la que se llega desde fuera (vacío: la de internet del router)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Vpn { pub servidor: String, pub wg: Wg, pub ovpn: Ovpn }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TipoTun { #[default] Gre, Gretap, Vxlan }
/// Túnel entre dos redes, sin cifrar. `clave`: la de GRE (0: sin ella) o el VNI. `puente`: se une a la red de casa.
/// `casa`: desde el otro lado se puede entrar en la red de casa
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tunel { pub activo: bool, pub nombre: String, pub tipo: TipoTun, pub remoto: String, pub local: String, pub clave: u32, pub puerto: u16, pub mtu: u16, pub puente: bool, pub casa: bool, pub ip: String, pub redes: Vec<String> }
impl Default for Tunel { fn default() -> Self { Tunel { activo: false, nombre: String::new(), tipo: TipoTun::Gre, remoto: String::new(), local: String::new(), clave: 0, puerto: 4789, mtu: 0, puente: false, casa: false, ip: String::new(), redes: vec![] } } }

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Servicio { #[default] Duckdns, Noip, Dynu, Desec, Cloudflare, Propio }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Ddns { pub activo: bool, pub servicio: Servicio, pub nombre: String, pub usuario: String, pub clave: String, pub url: String }
/// Qué hacer con un equipo que se ve por primera vez. «Aprobar»: no sale a internet hasta que se le da permiso
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Nuevos { Nada, #[default] Avisar, Aprobar }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Envio { #[default] No, Telegram }
/// `aprobados`: MAC con permiso. `cortes`: avisar de los cortes de internet
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vigilar { pub nuevos: Nuevos, pub aprobados: Vec<String>, pub cortes: bool, pub envio: Envio, pub destino: String, pub clave: String, pub ingles: bool }
impl Default for Vigilar { fn default() -> Self { Vigilar { nuevos: Nuevos::Avisar, aprobados: vec![], cortes: true, envio: Envio::No, destino: String::new(), clave: String::new(), ingles: false } } }
/// Lista pública de dominios que se bloquean
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Lista { pub activo: bool, pub nombre: String, pub url: String }
/// Rendimiento (src/rendimiento.rs). `acelerar`: flowtable; `cpu`: siempre a la máxima frecuencia; `pcie3`: PCIe Gen3 en la Pi 5
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rendimiento { pub acelerar: bool, pub cpu: bool, pub pcie3: bool }
/// Bloqueador de anuncios. `libres`: MAC de los equipos a los que no se les bloquea nada. `forzar`: nadie usa otro DNS
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Anuncios { pub activo: bool, pub forzar: bool, pub registro: bool, pub pagina: bool, pub permitir: Vec<String>, pub bloquear: Vec<String>, pub libres: Vec<String>, #[serde(rename = "lista")] pub listas: Vec<Lista> }
impl Default for Anuncios { fn default() -> Self {
    let h = "https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/wildcard/"; let l = |on: bool, n: &str, u: String| Lista { activo: on, nombre: n.into(), url: u };
    Anuncios { activo: true, forzar: true, registro: true, pagina: true, permitir: vec![], bloquear: vec![], libres: vec![], listas: vec![
        l(true, "Anuncios y rastreadores (StevenBlack)", "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts".into()), l(true, "Virus y estafas (HaGeZi)", format!("{h}tif.mini-onlydomains.txt")), l(true, "Espionaje de teles LG (HaGeZi)", format!("{h}native.lgwebos-onlydomains.txt")), l(true, "Espionaje de teles Samsung (HaGeZi)", format!("{h}native.samsung-onlydomains.txt")),
        l(false, "Más estricta (HaGeZi Pro)", format!("{h}pro-onlydomains.txt")), l(false, "Prudente, rara vez falla (OISD)", "https://small.oisd.nl/domainswild2".into()), l(false, "AdGuard DNS", "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt".into()), l(false, "Apuestas (HaGeZi)", format!("{h}gambling.mini-onlydomains.txt")), l(false, "Contenido adulto (HaGeZi)", format!("{h}nsfw-onlydomains.txt")) ] }
} }

/// Control parental: perfiles con sus equipos, qué se les filtra y cuándo se quedan sin internet
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Parental { #[serde(rename = "perfil")] pub perfiles: Vec<Perfil> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Perfil {
    pub activo: bool, pub nombre: String,
    /// MAC de sus equipos (con IP fija: el DNS los reconoce por ella)
    pub equipos: Vec<String>,
    pub adultos: bool, pub apuestas: bool, pub redes: bool,
    /// búsqueda segura en Google, YouTube, Bing y DuckDuckGo
    pub seguro: bool,
    pub bloquear: Vec<String>, pub permitir: Vec<String>,
    /// ratos sin internet
    #[serde(rename = "franja")] pub franjas: Vec<Franja>,
}
impl Default for Perfil { fn default() -> Self { Perfil { activo: true, nombre: String::new(), equipos: vec![], adultos: true, apuestas: true, redes: false, seguro: true, bloquear: vec![], permitir: vec![], franjas: vec![] } } }
/// Días: 0 es lunes. «desde» y «hasta» como 22:00; si «hasta» es antes, acaba al día siguiente
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Franja { pub dias: Vec<u8>, pub desde: String, pub hasta: String }

/// Complemento de la tienda: si está encendido y sus ajustes
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Complemento { pub activo: bool, pub ajustes: std::collections::BTreeMap<String, String> }
/// En DN42 lo habitual es dárselo todo a todos («completo»)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tipo42 { #[default] Completo, Upstream, Peer, Downstream, Routeserver }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Vecino { pub activo: bool, pub nombre: String, pub asn: u32, pub ip: String, pub clave: String, pub tipo: Tipo, pub multihop: bool, pub privado: bool, pub as_set: String, pub limite: u32, pub prepend: u8,
    /// Túnel hasta el vecino («bgp-NOMBRE»), como en DN42. `ip`/`ip6`: las suyas dentro del túnel; `mia`/`mia6`: las mías, con su máscara.
    /// GRE: `remoto`, su IP pública, y `local`, la mía (vacía: la de internet). WireGuard: `remoto` es servidor:puerto y `publica`, su clave
    pub tunel: TunBgp, pub remoto: String, pub local: String, pub publica: String, pub ip6: String, pub mia: String, pub mia6: String, pub mtu: u16,
    /// GRE con IP de casa dinámica: el router le dice al proveedor la nueva cuando cambia. `aviso_id`: el túnel en su panel; `aviso_token`: no sale del router
    pub aviso: AvisoIp, pub aviso_id: String, pub aviso_token: String }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AvisoIp { #[default] Ninguno, Lagrange }
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TunBgp { #[default] Ninguno, Gre, Wireguard }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
/// `casa`: la red de casa usa mis prefijos (la primera /64 del primer IPv6 y, si hay, el primer IPv4), con salida por mis vecinos BGP
pub struct Bgp { pub activo: bool, pub asn: u32, pub id: String, pub prefijos: Vec<String>, pub sistema: bool, pub defecto: bool, pub rpki: bool, pub casa: bool, #[serde(rename = "vecino")] pub vecinos: Vec<Vecino> }
impl Default for Bgp { fn default() -> Self { Bgp { activo: false, asn: 0, id: String::new(), prefijos: vec![], sistema: true, defecto: true, rpki: true, casa: false, vecinos: vec![] } } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Par42 { pub activo: bool, pub nombre: String, pub asn: u32, pub punto: String, pub tipo: Tipo42, pub puerto: u16, pub publica: String, pub ip: String, pub mia: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
/// `red_casa`: la red de casa es la de DN42: cada equipo con su IPv4 de la red y su IPv6 de la primera /64, sin NAT hacia DN42
pub struct Dn42 { pub activo: bool, pub asn: u32, pub ip: String, pub prefijo4: String, pub prefijo6: String, pub casa: bool, pub red_casa: bool, pub dns: bool, #[serde(rename = "vecino")] pub vecinos: Vec<Par42> }
impl Default for Dn42 { fn default() -> Self { Dn42 { activo: false, asn: 0, ip: String::new(), prefijo4: String::new(), prefijo6: String::new(), casa: true, red_casa: false, dns: true, vecinos: vec![] } } }

/// Red Wi-Fi de invitados: aparte de la casa, con portal de «aceptar condiciones» si está el complemento rt-portal
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Invitados { pub activo: bool, pub ssid: String, /** vacía: red abierta */ pub clave: String, /** la del router en esa red (siempre /24) */ pub ip: String, pub portal: bool, pub condiciones: String, /** horas que dura el acceso */ pub horas: u32 }
impl Default for Invitados { fn default() -> Self { Invitados { activo: false, ssid: "BuzzOS-Invitados".into(), clave: String::new(), ip: "192.168.78.1".into(), portal: true, condiciones: "Esta red es para invitados. Úsala con respeto: nada ilegal y nada que moleste a los demás.".into(), horas: 24 } } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Conf {
    /// el asistente del primer día ya se ha terminado
    pub listo: bool,
    pub wan: Wan, pub lan: Lan, pub wifi: Wifi, pub cortafuegos: Cortafuegos, pub ipv6: Ipv6, pub bgp: Bgp, pub dn42: Dn42, pub actualizar: Actualizar, pub vpn: Vpn, pub anuncios: Anuncios, pub parental: Parental, pub rendimiento: Rendimiento, pub ddns: Ddns, pub vigilar: Vigilar, pub invitados: Invitados,
    #[serde(rename = "tunel")] pub tuneles: Vec<Tunel>,
    pub complementos: std::collections::BTreeMap<String, Complemento>,
    #[serde(rename = "ruta")] pub rutas: Vec<Ruta>,
    #[serde(rename = "equipo")] pub equipos: Vec<Equipo>,
    #[serde(rename = "abrir")] pub abrir: Vec<Abrir>,
    #[serde(rename = "regla")] pub reglas: Vec<Regla>,
}

impl Conf {
    /// Interfaz por la que se sale a internet
    pub fn wan_if(&self) -> String {
        if self.wan.modo == WanMode::Pppoe { return "ppp0".into(); }
        self.wan_link()
    }
    /// La interfaz física o virtual que lleva internet (debajo de PPPoE, si lo hay)
    pub fn wan_link(&self) -> String {
        match (self.lan.modo, self.wan.vlan) { (LanMode::Cable, _) => "wan0".into(), (_, 0) => self.wan.puerto.clone(), (_, v) => format!("{}.{v}", self.wan.puerto) }
    }
    /// Puertos de cable que forman parte de la red de casa
    /// Las antenas Wi-Fi que emiten: la principal y, si la hay, la de 2,4 GHz
    pub fn radios(&self) -> Vec<String> { if !self.wifi.activo { return vec![]; } let mut v = vec![self.wifi.puerto.clone()]; if !self.wifi.puerto2.is_empty() { v.push(self.wifi.puerto2.clone()); } v }
    pub fn members(&self) -> Vec<String> { match self.lan.modo { LanMode::Wifi => vec![], LanMode::Cable | LanMode::Vlan => vec![self.wan.puerto.clone()], LanMode::Puertos => self.lan.puertos.clone() } }
    pub fn lan_mask(&self) -> u8 { self.lan.mascara.clamp(24, 30) }
    /// Primer y último número de la red de casa (la red y la difusión)
    pub fn lan_span(&self) -> (u8, u8) { let o = ip4(&self.lan.ip).unwrap_or(Ipv4Addr::UNSPECIFIED).octets()[3]; let n = 1u16 << (32 - self.lan_mask()); let b = (o as u16 / n * n) as u8; (b, (b as u16 + n - 1) as u8) }
    pub fn lan_net(&self) -> String { let o = ip4(&self.lan.ip).unwrap_or(Ipv4Addr::UNSPECIFIED).octets(); format!("{}.{}.{}.{}/{}", o[0], o[1], o[2], self.lan_span().0, self.lan_mask()) }
    pub fn lan_netmask(&self) -> String { Ipv4Addr::from(u32::MAX << (32 - self.lan_mask())).to_string() }
    pub fn lan_host(&self, n: u8) -> String { let o = ip4(&self.lan.ip).unwrap_or(Ipv4Addr::UNSPECIFIED).octets(); format!("{}.{}.{}.{n}", o[0], o[1], o[2]) }
}

pub fn ip4(s: &str) -> Option<Ipv4Addr> { s.parse().ok() }
/// Al cambiar la red de casa (a mano, con DN42 o con mis prefijos de BGP), las IP fijas y los puertos abiertos que eran de la red de
/// antes pasan a la nueva con el mismo número de equipo (192.168.77.29 → 172.23.38.29). Las que no caben se quedan sin IP fija (DHCP)
pub fn renumber(old: &Lan, c: &mut Conf) {
    let net = |ip: &str, m: u8| -> Option<(u32, u32)> { let m = m.clamp(24, 30) as u32; let i = u32::from(ip4(ip)?); let base = i & (u32::MAX << (32 - m)); Some((base, 1 << (32 - m))) };
    let (Some((ob, on)), Some((nb, nn)), Some(router)) = (net(&old.ip, old.mascara), net(&c.lan.ip, c.lan.mascara), ip4(&c.lan.ip)) else { return };
    if ob == nb && on == nn { return; }
    let map = |s: &str| -> Option<Option<String>> { let a = u32::from(ip4(s)?); if a & !(on - 1) != ob { return None; } let k = a - ob; let x = nb + k;
        Some((k > 0 && k < nn - 1 && x != u32::from(router)).then(|| Ipv4Addr::from(x).to_string())) };
    for e in &mut c.equipos { if let Some(m) = map(&e.ip) { e.ip = m.unwrap_or_default(); } else if ip4(&e.ip).is_some_and(|a| u32::from(a) & !(nn - 1) != nb || a == router) { e.ip.clear(); } }
    for a in &mut c.abrir { if let Some(Some(m)) = map(&a.destino) { a.destino = m; } }
}
/// «10.0.0.5» o «10.0.0.0/8»
pub fn net4(s: &str) -> bool { match s.split_once('/') { None => ip4(s).is_some(), Some((a, b)) => ip4(a).is_some() && b.parse::<u8>().is_ok_and(|n| n <= 32 && b == n.to_string()) } }
/// Red IPv4 o IPv6 escrita con su dirección base: «10.0.0.0/8», «2001:db8::/48»
pub fn cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (a, b) = s.split_once('/')?; let n: u8 = b.parse().ok().filter(|n: &u8| n.to_string() == b)?;
    match a.parse().ok()? { IpAddr::V4(i) if n <= 32 && u32::from(i) & !(u32::MAX.checked_shl(32 - n as u32).unwrap_or(0)) == 0 => Some((IpAddr::V4(i), n)), IpAddr::V6(i) if n <= 128 && u128::from(i) & !(u128::MAX.checked_shl(128 - n as u32).unwrap_or(0)) == 0 => Some((IpAddr::V6(i), n)), _ => None }
}
/// Dirección o red, de cualquiera de las dos familias
pub fn addr(s: &str) -> bool { net4(s) || s.parse::<Ipv6Addr>().is_ok() || cidr(s).is_some() }
/// «80», «8000-8010» o varios separados por comas; en la forma que entiende nft
pub fn ports(s: &str) -> Option<Vec<(u16, u16)>> {
    let v: Option<Vec<_>> = s.split(',').map(|p| { let p = p.trim(); let (a, b) = p.split_once('-').unwrap_or((p, p)); let n = |x: &str| x.trim().parse::<u16>().ok().filter(|n| *n > 0); let (a, b) = (n(a)?, n(b)?); (a <= b).then_some((a, b)) }).collect();
    v.filter(|v| v.len() <= 15)
}
pub fn mac(s: &str) -> bool { s.len() == 17 && s.bytes().enumerate().all(|(i, c)| if i % 3 == 2 { c == b':' } else { c.is_ascii_digit() || (b'a'..=b'f').contains(&c) }) }
/// Nombre de red (sin espacios ni nada raro)
pub fn host(s: &str) -> bool { !s.is_empty() && s.len() <= 63 && !s.starts_with('-') && !s.ends_with('-') && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') }
fn iface(s: &str) -> bool { !s.is_empty() && s.len() <= 10 && s.bytes().all(|c| c.is_ascii_alphanumeric()) && !["br0", "wan0", "ppp0", "lo"].contains(&s) }
fn label(s: &str) -> bool { s.chars().count() <= 60 && !s.chars().any(char::is_control) }
fn secret(s: &str) -> bool { s.len() <= 63 && s.bytes().all(|c| (32..127).contains(&c)) }

/// Primer problema de la configuración, en palabras que se puedan enseñar
pub fn check(c: &Conf) -> Result<(), String> {
    let no = |b: bool, m: String| if b { Ok(()) } else { Err(m) };
    let (w, l) = (&c.wan, &c.lan);
    no(iface(&w.puerto), "El puerto de internet no es válido".into())?;
    no(w.vlan <= 4094, "La VLAN va de 1 a 4094 (0: sin VLAN)".into())?;
    if w.modo == WanMode::Fija {
        no(w.ip.contains('/') && net4(&w.ip), "La IP fija va con su máscara, por ejemplo 192.168.1.2/24".into())?;
        no(ip4(&w.puerta).is_some(), "Falta la puerta de enlace de internet".into())?;
    }
    if w.modo == WanMode::Pppoe { no(!w.usuario.is_empty() && secret(&w.usuario) && !w.clave.is_empty() && secret(&w.clave) && !(w.usuario.clone() + &w.clave).contains(['"', '\\']), "PPPoE necesita el usuario y la contraseña de tu operadora".into())?; }
    if l.modo == LanMode::Vlan { no(w.vlan > 0, "Con un switch gestionable hay que indicar la VLAN de internet".into())?; }
    if l.modo == LanMode::Puertos { no(!l.puertos.is_empty() && l.puertos.len() <= 16 && l.puertos.iter().all(|p| iface(p) && *p != w.puerto && *p != c.wifi.puerto && *p != c.wifi.puerto2), "Elige qué puertos son de casa: tienen que ser distintos del de internet".into())?; }
    if l.modo == LanMode::Cable {
        no(w.vlan == 0, "Con un switch normal no se pueden usar VLAN".into())?;
        no(w.modo != WanMode::Dhcp, "Con internet y la casa por el mismo cable, internet tiene que llevar una IP fija (o PPPoE), y el DHCP del otro router tiene que estar apagado".into())?;
    }
    // o la primera de mi prefijo IPv4 de BGP, si la casa lo usa
    let mine = crate::bgp::casa(c).0.map(|(n, _)| { let o = n.octets(); std::net::Ipv4Addr::new(o[0], o[1], o[2], o[3] + 1) });
    let ip = ip4(&l.ip).filter(|i| i.is_private() || Some(*i) == mine).ok_or("La IP del router tiene que ser privada, por ejemplo 192.168.77.1")?;
    no((24..=29).contains(&l.mascara), "La máscara de la red de casa va de /24 a /29".into())?; let (b0, b1) = c.lan_span();
    no(!matches!(ip.octets()[3], x if x == b0 || x == b1), "La IP del router no puede ser la primera ni la última de la red".into())?;
    no(l.desde > b0 && l.desde <= l.hasta && l.hasta < b1, "El rango de direcciones no es válido".into())?;
    no(!(l.desde..=l.hasta).contains(&ip.octets()[3]), "La IP del router no puede estar dentro del rango que se reparte".into())?;
    no((1..=720).contains(&l.horas), "Las direcciones se prestan entre 1 y 720 horas".into())?;
    no(host(&l.dominio), "El nombre de la red solo puede llevar letras, números y guiones".into())?;
    if let (WanMode::Fija, Some(g)) = (w.modo, ip4(&w.puerta)) { no(g.octets()[..3] != ip.octets()[..3], "La red de casa y la de internet no pueden ser la misma: cambia la IP del router".into())?; }
    let f = &c.wifi; no(f.mac.is_empty() || mac(&f.mac), "Esa antena no es válida".into())?;
    no(iface(&f.puerto) && f.puerto != w.puerto, "La tarjeta Wi-Fi no es válida".into())?;
    no(f.puerto2.is_empty() || (iface(&f.puerto2) && f.puerto2 != f.puerto && f.puerto2 != w.puerto && (1..=13).contains(&f.canal2)), "La segunda antena Wi-Fi no es válida".into())?;
    no(l.modo != LanMode::Wifi || f.activo, "Si la red de casa va solo por Wi-Fi, el Wi-Fi no se puede apagar: te quedarías fuera".into())?;
    if f.activo {
        no(!f.ssid.is_empty() && f.ssid.len() <= 32 && label(&f.ssid), "El nombre del Wi-Fi tiene entre 1 y 32 letras".into())?;
        no(f.clave.len() >= 8 && secret(&f.clave), "La contraseña del Wi-Fi tiene entre 8 y 63 letras, números o signos (sin acentos)".into())?;
        no(f.pais.len() == 2 && f.pais.bytes().all(|c| c.is_ascii_uppercase()), "El país va con dos letras, por ejemplo ES".into())?;
        no(match f.banda { 2 => (1..=13).contains(&f.canal), 5 => [36, 40, 44, 48, 149, 153, 157, 161].contains(&f.canal), _ => false }, "Ese canal no vale para esa banda".into())?;
    }
    let v6 = &c.ipv6;
    if v6.modo == Modo6::Fija {
        no(cidr(&v6.prefijo).is_some_and(|(a, n)| a.is_ipv6() && n == 64), "El prefijo IPv6 de casa tiene que ser un /64, por ejemplo 2001:db8:1:1::/64".into())?;
        no(v6.ip.is_empty() == v6.puerta.is_empty(), "La IP y la puerta de enlace IPv6 van juntas".into())?;
        no(v6.ip.is_empty() || v6.ip.split_once('/').is_some_and(|(a, n)| a.parse::<Ipv6Addr>().is_ok() && n.parse::<u8>().is_ok_and(|n| n <= 128)), "La IP IPv6 de internet va con su longitud, por ejemplo 2001:db8::2/64".into())?;
        no(v6.puerta.is_empty() || v6.puerta.parse::<Ipv6Addr>().is_ok(), "La puerta de enlace IPv6 no es válida".into())?;
    }
    no(c.rutas.len() <= 200 && c.bgp.vecinos.len() <= 100 && c.bgp.prefijos.len() <= 200, "Hay demasiadas entradas".into())?;
    for (i, r) in c.rutas.iter().enumerate() {
        let (d, n) = cidr(&r.destino).ok_or(format!("El destino «{}» no es una red: por ejemplo 10.20.0.0/16", r.destino))?;
        no(label(&r.nombre), "El nombre de una ruta es demasiado largo".into())?;
        no(n > 0, "La ruta por defecto la pone Internet; aquí van las demás".into())?;
        no(r.via.parse::<IpAddr>().is_ok_and(|v| v.is_ipv4() == d.is_ipv4()), format!("«{}» no es un salto válido para {}", r.via, r.destino))?;
        no(!c.rutas[..i].iter().any(|o| o.destino == r.destino && o.metrica == r.metrica), format!("Hay dos rutas iguales a {}", r.destino))?;
        no(r.destino != c.lan_net(), "Esa red es la de casa".into())?;
    }
    no(c.dn42.vecinos.len() <= 100, "Hay demasiadas entradas".into())?; crate::dn42::check(c)?; crate::tienda::check(c)?; crate::vpn::check(c)?; crate::anuncios::check(c)?; crate::portal::check(c)?; crate::parental::check(c)?; crate::ddns::check(c)?; crate::vigila::check(c)?; no(c.actualizar.hora < 24, "La hora va de 0 a 23".into())?;
    let b = &c.bgp;
    if b.activo {
        no(b.asn > 0 && b.asn != 23456, "Falta tu número de AS".into())?;
        no(ip4(&b.id).is_some_and(|i| !i.is_unspecified()), "El identificador del router es una IPv4, por ejemplo la pública".into())?;
        for p in &b.prefijos { no(cidr(p).is_some_and(|c| c.1 > 0), format!("«{p}» no es un prefijo válido"))?; }
        if b.casa {
            let (v4, v6) = crate::bgp::casa(c);
            no(v4.is_some() || v6.is_some(), "Para usar tus prefijos en casa hace falta uno IPv6 de /64 o más grande, o uno IPv4 de /24 a /29".into())?;
            no(v4.is_none() || !(c.dn42.activo && c.dn42.red_casa), "La IPv4 de casa no puede ser a la vez la de DN42 y la de tu BGP".into())?;
            if let Some((n, l)) = v4 { no(c.lan_net() == format!("{n}/{l}"), "La red de casa tiene que ser tu prefijo IPv4".into())?; }
        }
        for (i, v) in b.vecinos.iter().enumerate() {
            no(host(&v.nombre) && v.nombre.starts_with(|c: char| c.is_ascii_alphabetic()), format!("El nombre del vecino «{}» empieza por letra y solo lleva letras, números y guiones", v.nombre))?;
            no(v.asn > 0, format!("Falta el AS de «{}»", v.nombre))?;
            no((v.tipo == Tipo::Ibgp) == (v.asn == b.asn), format!("«{}»: iBGP es para tus propios routers, con tu mismo AS; los demás llevan otro", v.nombre))?;
            no(v.ip.parse::<IpAddr>().is_ok() || (v.tunel != TunBgp::Ninguno && v.ip.is_empty() && !v.ip6.is_empty()), format!("La IP de «{}» no es válida", v.nombre))?;
            crate::bgp::check_tunel(v)?;
            no(secret(&v.clave) && !v.clave.contains(['"', '\\', '\'']), format!("La clave de «{}» lleva signos que no valen", v.nombre))?;
            if v.aviso == AvisoIp::Lagrange { no(v.tunel == TunBgp::Gre, format!("«{}»: avisar a Lagrange solo vale con túnel GRE", v.nombre))?; no(v.local.is_empty(), format!("«{}»: para avisar de la IP nueva, deja vacía «Mi IP pública»", v.nombre))?;
                no(!crate::bgp::aviso_id(&v.aviso_id).is_empty(), format!("«{}»: falta el identificador del túnel de Lagrange (o el enlace de su consola)", v.nombre))?;
                no(!v.aviso_token.is_empty() && v.aviso_token.len() <= 1024 && v.aviso_token.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\'), format!("«{}»: falta el token de Lagrange o lleva signos que no valen", v.nombre))?; }
            no(v.as_set.len() <= 60 && v.as_set.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_:".contains(&c)), format!("El AS-SET de «{}» no es válido", v.nombre))?;
            no(v.prepend <= 10, "Como mucho, 10 repeticiones del AS".into())?;
            no(!b.vecinos[..i].iter().any(|o| o.nombre.eq_ignore_ascii_case(&v.nombre) || (!v.ip.is_empty() && o.ip == v.ip)), format!("El vecino «{}» está repetido", v.nombre))?;
        }
    }
    no(c.equipos.len() <= 500 && c.abrir.len() <= 200 && c.reglas.len() <= 200, "Hay demasiadas entradas".into())?;
    let (b0, b1) = c.lan_span(); let inside = |s: &str| ip4(s).is_some_and(|a| a.octets()[..3] == ip.octets()[..3] && a != ip && a.octets()[3] > b0 && a.octets()[3] < b1);
    for (i, e) in c.equipos.iter().enumerate() {
        no(mac(&e.mac), format!("«{}» no es una dirección MAC", e.mac))?;
        no(e.nombre.is_empty() || host(&e.nombre), format!("El nombre «{}» solo puede llevar letras, números y guiones", e.nombre))?;
        no(e.ip.is_empty() || inside(&e.ip), format!("La IP {} no es de la red de casa", e.ip))?;
        no(!c.equipos[..i].iter().any(|o| o.mac == e.mac || (!e.ip.is_empty() && o.ip == e.ip)), format!("Dos equipos comparten la MAC {} o su IP", e.mac))?;
    }
    for a in &c.abrir {
        let p = ports(&a.puertos).ok_or(format!("Puertos no válidos en «{}»", a.nombre))?;
        no(label(&a.nombre) && a.proto != Proto::Todo, format!("Elige TCP o UDP en «{}»", a.nombre))?;
        no(inside(&a.destino), format!("El destino de «{}» tiene que ser un equipo de casa", a.nombre))?;
        no(a.puerto == 0 || (p.len() == 1 && p[0].0 == p[0].1), format!("En «{}» solo se puede cambiar de puerto si abres uno", a.nombre))?;
    }
    for r in &c.reglas {
        no(label(&r.nombre), "El nombre de una regla es demasiado largo".into())?;
        no(r.de != Zona::Router && r.de != r.a, format!("La regla «{}» no va de un sitio a otro distinto", r.nombre))?;
        no([&r.origen, &r.destino].iter().all(|s| s.is_empty() || addr(s)), format!("Dirección no válida en la regla «{}»", r.nombre))?;
        no(r.origen.is_empty() || r.destino.is_empty() || r.origen.contains(':') == r.destino.contains(':'), format!("La regla «{}» mezcla IPv4 con IPv6", r.nombre))?;
        no(r.puertos.is_empty() || (r.proto != Proto::Todo && ports(&r.puertos).is_some()), format!("Puertos no válidos en la regla «{}»", r.nombre))?;
    }
    Ok(())
}

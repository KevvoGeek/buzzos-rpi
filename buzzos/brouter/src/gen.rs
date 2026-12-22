//! De la configuración a los archivos de cada programa: nft, dnsmasq y hostapd
use crate::conf::*;
use std::fmt::Write;

fn set(p: &[(u16, u16)]) -> String { format!("{{ {} }}", p.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")) }
fn l4(p: Proto, puertos: &str) -> String {
    let t = match p { Proto::Tcp => "tcp", Proto::Udp => "udp", Proto::Ambos => "{ tcp, udp }", Proto::Todo => return String::new() };
    match ports(puertos) { Some(v) => format!("meta l4proto {t} th dport {} ", set(&v)), None => format!("meta l4proto {t} ") }
}

/// Tabla completa del router. Se carga de una vez: o entra entera o no cambia nada
pub fn nft(c: &Conf) -> String {
    let (wan, net, ip) = (c.wan_if(), c.lan_net(), &c.lan.ip);
    let mut s = String::from("table inet brouter\ndelete table inet brouter\ntable inet brouter {\n");
    let macs: Vec<_> = c.equipos.iter().filter(|e| e.bloqueado).map(|e| e.mac.as_str()).collect();
    let [pset, pfwd, pin, ppre] = crate::parental::nft(c); s += &pset; let [iset, iin, ifw, ipre] = crate::portal::nft(c); s += &iset;
    let [rft, rfw] = crate::rendimiento::nft(c, crate::rendimiento::can(), |d| std::path::Path::new(&format!("/sys/class/net/{d}")).exists()); s += &rft;
    if !macs.is_empty() { let _ = writeln!(s, "  set cortados {{ type ether_addr; elements = {{ {} }} }}", macs.join(", ")); }
    let rules = |hook: Zona| -> String { c.reglas.iter().filter(|r| r.activo && (r.a == Zona::Router) == (hook == Zona::Router)).map(|r| {
        let mut l = String::from("    ");
        l += &match r.de { Zona::Internet => format!("iifname \"{wan}\" "), _ => "iifname \"br0\" ".into() };
        match r.a { Zona::Internet => l += &format!("oifname \"{wan}\" "), Zona::Casa => l += "oifname \"br0\" ", Zona::Router => {} }
        let fam = |a: &str| if a.contains(':') { "ip6" } else { "ip" };
        if !r.origen.is_empty() { l += &format!("{} saddr {} ", fam(&r.origen), r.origen); }
        if !r.destino.is_empty() { l += &format!("{} daddr {} ", fam(&r.destino), r.destino); }
        l += &l4(r.proto, &r.puertos);
        if r.registrar { l += "log prefix \"brouter regla: \" "; }
        l + match r.accion { Accion::Permitir => "accept\n", Accion::Bloquear => "drop\n" }
    }).collect() };
    let log = if c.cortafuegos.registrar { "    limit rate 5/second log prefix \"brouter fuera: \"\n" } else { "" };
    let compl = crate::tienda::nft(c); let [ev, fv, nv] = crate::vpn::nft(c); let [ea, fa, pa] = crate::anuncios::nft(c); let [fg, tg] = crate::vigila::nft(c);
    let [e42, pre42, fwd42, nat42] = crate::dn42::nft(c);
    let [eb, fb] = crate::bgp::nft(c);
    let bgp: String = c.bgp.vecinos.iter().filter(|v| c.bgp.activo && v.activo).flat_map(|v| [&v.ip, &v.ip6]).filter(|ip| !ip.is_empty()).map(|ip| format!("    {} saddr {ip} tcp dport 179 accept\n", if ip.contains(':') { "ip6" } else { "ip" })).collect::<String>() + &eb;
    let ping = if c.cortafuegos.ping { format!("    iifname \"{wan}\" icmp type echo-request limit rate 10/second accept\n") } else { String::new() };
    let _ = write!(s, "  chain entrada {{
    type filter hook input priority filter; policy drop;
    ct state vmap {{ established : accept, related : accept, invalid : drop }}
    iif lo accept
    iifname \"{wan}\" udp sport 67 udp dport 68 accept
    iifname \"{wan}\" ip6 saddr fe80::/10 udp sport 547 udp dport 546 accept
    ip6 saddr fe80::/10 icmpv6 type {{ mld-listener-query, mld-listener-report, mld2-listener-report }} accept
{bgp}{e42}{compl}{ev}    icmpv6 type {{ nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit, nd-router-advert, packet-too-big, time-exceeded, parameter-problem, destination-unreachable }} accept
{ping}    iifname \"br0\" tcp dport {{ 80, 443 }} accept comment \"la web de administración, siempre desde casa\"
{ea}{pin}{}    iifname \"br0\" meta l4proto {{ tcp, udp }} th dport 53 accept
    iifname \"br0\" udp dport {{ 67, 123, 547 }} accept
    iifname \"br0\" icmp type echo-request accept
    iifname \"br0\" icmpv6 type echo-request accept
{iin}{log}  }}
", rules(Zona::Router));
    let _ = write!(s, "  chain reenvio {{
    type filter hook forward priority filter; policy drop;
    tcp flags syn tcp option maxseg size set rt mtu
{}    ct state vmap {{ established : accept, related : accept, invalid : drop }}
{}    iifname \"br0\" oifname \"{wan}\" accept
    iifname \"br0\" oifname \"br0\" accept
{ifw}    iifname \"{wan}\" ct status dnat accept
    icmpv6 type {{ packet-too-big, time-exceeded, parameter-problem, destination-unreachable }} accept
{log}  }}
", format!("{}{pfwd}{fg}{pre42}{rfw}", if macs.is_empty() { "" } else { "    ether saddr @cortados drop\n" }), format!("{}{fwd42}{fb}{fv}{fa}", rules(Zona::Internet)));
    // las redes privadas que hay detrás de otro equipo de casa también salen con la dirección del router
    let mut nets = vec![net.clone()]; if crate::portal::activo(c) { nets.push(crate::portal::net(c)); } for r in c.rutas.iter().filter(|r| r.activo && ip4(&r.via).is_some_and(|v| c.lan_host(v.octets()[3]) == r.via)) { if cidr(&r.destino).is_some_and(|(a, _)| matches!(a, std::net::IpAddr::V4(i) if i.is_private())) { nets.push(r.destino.clone()); } }
    let (mut pre, mut post) = (String::new(), String::new());
    for a in c.abrir.iter().filter(|a| a.activo) {
        let Some(p) = ports(&a.puertos) else { continue };
        let to = if a.puerto > 0 { format!("{}:{}", a.destino, a.puerto) } else { a.destino.clone() };
        let m = l4(a.proto, &a.puertos);
        let _ = writeln!(pre, "    iifname \"{wan}\" {m}dnat ip to {to}");
        // desde casa, usando la dirección pública: la misma puerta
        let _ = writeln!(pre, "    iifname \"br0\" ip daddr != {net} fib daddr type local {m}dnat ip to {to}");
        let _ = writeln!(post, "    iifname \"br0\" oifname \"br0\" ip daddr {} {}snat ip to {ip}", a.destino, l4(a.proto, &if a.puerto > 0 { a.puerto.to_string() } else { set(&p).trim_matches(['{', '}', ' ']).to_string() }));
    }
    let _ = write!(s, "  chain antes {{\n    type nat hook prerouting priority dstnat; policy accept;\n{pre}{ppre}{pa}{ipre}  }}\n  chain despues {{\n    type nat hook postrouting priority srcnat; policy accept;\n{post}{nat42}{nv}    ip saddr {{ {} }} oifname \"{wan}\" masquerade\n  }}\n}}\n", nets.join(", "));
    s + &tg
}

/// DHCP y nombres de casa. El DNS de verdad es unbound: dnsmasq solo reparte direcciones (port=0)
pub fn dnsmasq(c: &Conf) -> String {
    let l = &c.lan;
    // «constructor»: anuncia en casa el prefijo IPv6 que tenga br0 en cada momento, y retira el anterior si cambia
    let ra = if c.ipv6.modo == Modo6::No && !(c.dn42.activo && c.dn42.red_casa && !c.dn42.prefijo6.is_empty()) && crate::bgp::casa(c).1.is_none() { "" } else { "enable-ra\ndhcp-range=::,constructor:br0,ra-only,64,1h\ndhcp-option=option6:dns-server,[fe80::]\n" };
    let mut s = format!("# escrito por brouter: los cambios se hacen en la web\nport=0\ninterface=br0\nbind-dynamic\nexcept-interface=lo\ndhcp-authoritative\ndhcp-range={},{},{}h\ndhcp-option=option:router,{ip}\ndhcp-option=option:dns-server,{ip}\ndhcp-option=option:ntp-server,{ip}\ndomain={}\ndhcp-leasefile=/var/lib/brouter/prestadas\n{ra}", c.lan_host(l.desde), c.lan_host(l.hasta), l.horas, l.dominio, ip = l.ip);
    for e in c.equipos.iter().filter(|e| !e.ip.is_empty() || !e.nombre.is_empty()) {
        let _ = writeln!(s, "dhcp-host={}", [&e.mac, &e.ip, &e.nombre].iter().filter(|x| !x.is_empty()).map(|x| x.as_str()).collect::<Vec<_>>().join(","));
    }
    s + &crate::portal::dnsmasq(c)
}

/// la RAM del equipo en MiB (0 si no se sabe)
pub fn ram_mib() -> u64 {
    std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| t.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())).map_or(0, |k| k / 1024)
}

/// cachés de unbound a la medida de la RAM: en un router de 128 MiB (Redmi AC2100) los de siempre no caben
pub fn unbound_mem(ram: u64) -> String {
    if ram > 0 && ram < 384 {
        "    num-threads: 1\n    msg-cache-size: 4m\n    rrset-cache-size: 8m\n    key-cache-size: 2m\n    neg-cache-size: 1m\n    infra-cache-numhosts: 2000\n    outgoing-range: 256\n    num-queries-per-thread: 128\n    msg-cache-slabs: 1\n    rrset-cache-slabs: 1\n    infra-cache-slabs: 1\n    key-cache-slabs: 1\n    so-rcvbuf: 0\n    so-sndbuf: 0".into()
    } else {
        "    num-threads: 2\n    msg-cache-size: 32m\n    rrset-cache-size: 64m".into()
    }
}

/// DNS para la casa: pregunta directamente a los servidores raíz y comprueba las firmas; los nombres de casa los pone él
pub fn unbound(c: &Conf) -> String {
    let (l, d) = (&c.lan, &c.lan.dominio);
    let mem = unbound_mem(ram_mib()); let inv = if crate::portal::activo(c) { format!("    access-control: {} allow\n", crate::portal::net(c)) } else { String::new() };
    let mut s = format!("# escrito por brouter: los cambios se hacen en la web
server:
    interface: 0.0.0.0
    interface: ::0
    interface-automatic: yes
    access-control: fe80::/10 allow
    access-control: ::1 allow
    access-control: 127.0.0.0/8 allow
    access-control: {net} allow
{inv}    access-control: {wg} allow
    access-control: {ov} allow
    username: \"unbound\"
    chroot: \"\"
    directory: \"/var/lib/unbound\"
    pidfile: \"\"
    use-syslog: no
    logfile: \"\"
    verbosity: 0
    auto-trust-anchor-file: \"/var/lib/unbound/root.key\"
    hide-identity: yes
    hide-version: yes
    harden-glue: yes
    harden-dnssec-stripped: yes
    qname-minimisation: yes
    aggressive-nsec: yes
{mem}
    prefer-ip4: yes
    do-ip6: yes
    private-address: fd00::/8
    private-address: fe80::/10
    prefetch: yes
    serve-expired: yes
    serve-expired-ttl: 86400
    serve-expired-client-timeout: 1800
    # una web de fuera no puede hacer que su nombre apunte a un equipo de casa
    private-address: 10.0.0.0/8
    private-address: 172.16.0.0/12
    private-address: 192.168.0.0/16
    private-address: 169.254.0.0/16
    private-domain: \"{d}\"
    domain-insecure: \"{d}\"
    # para poner en hora un equipo sin pila: con la hora mal, ninguna firma parece buena
    domain-insecure: \"pool.ntp.org\"
    domain-insecure: \"time.cloudflare.com\"
    local-zone: \"{d}.\" static
    local-data: \"router.{d}. 60 IN A {ip}\"
    local-data: \"router. 60 IN A {ip}\"
    local-data-ptr: \"{ip} router.{d}\"
", wg = c.vpn.wg.red, ov = c.vpn.ovpn.red, ip = l.ip, net = c.lan_net());
    for e in c.equipos.iter().filter(|e| !e.nombre.is_empty() && !e.ip.is_empty()) { let n = e.nombre.to_lowercase(); if n != "router" { let _ = write!(s, "    local-data: \"{n}.{d}. 60 IN A {i}\"\n    local-data-ptr: \"{i} {n}.{d}\"\n", i = e.ip); } }
    let [a42, z42] = crate::dn42::unbound(c); s += &a42; let [aa, za] = crate::anuncios::unbound(c); s += &aa; s += &crate::tienda::unbound(c);
    s += "remote-control:\n    control-enable: yes\n    control-interface: /run/brouter/unbound.ctl\n    control-use-cert: no\n"; s += &z42; s += &za;
    if c.wan.modo == WanMode::Fija && !c.wan.dns.is_empty() { s += "forward-zone:\n    name: \".\"\n    forward-first: yes\n"; for i in &c.wan.dns { let _ = writeln!(s, "    forward-addr: {i}"); } }
    s
}

/// Pedir la dirección a la operadora, sin tocar el DNS ni el nombre del equipo
pub fn dhcpcd(c: &Conf) -> String {
    let v4 = c.wan.modo == WanMode::Dhcp; let mut s = DHCPCD.to_string(); if !v4 { s += "noipv4\n"; }
    if c.ipv6.modo == Modo6::Auto { let _ = write!(s, "noipv6rs\ninterface {}\nipv6rs\niaid 1\nia_na 1\nia_pd 2 br0/0/64\ninterface br0\nnoipv4\nnoipv6rs\n", c.wan_if()); } else { s += "noipv6\n"; }
    s
}
const DHCPCD: &str = "# escrito por brouter\nhostname\nduid\npersistent\nvendorclassid\noption classless_static_routes, interface_mtu\nrequire dhcp_server_identifier\nslaac private\nnohook resolv.conf, wpa_supplicant, hostname, lookup-hostname, ntp.conf, timesyncd.conf\nnoipv4ll\n";

pub fn ppp(c: &Conf) -> String {
    format!("# escrito por brouter: los cambios se hacen en la web\nplugin pppoe.so\nnic-{}\nuser \"{}\"\npassword \"{}\"\nhide-password\nunit 0\nnodetach\nnoauth\nnoipdefault\ndefaultroute\nreplacedefaultroute\npersist\nmaxfail 0\nholdoff 5\nmtu 1492\nmru 1492\nlcp-echo-interval 15\nlcp-echo-failure 4\nnoccp\n{}\n", c.wan_link(), c.wan.usuario, c.wan.clave, if c.ipv6.modo == Modo6::No { "noipv6" } else { "+ipv6\nipv6cp-accept-local" })
}

/// Con la casa y la operadora en el mismo cable, lo que piden los equipos del Wi-Fi también saldría hacia ella, y su servidor
/// podría contestar antes que el router (o negarles la dirección que ya tenían). Direcciones, solo las del router
pub fn puente(c: &Conf) -> String {
    let t = "table bridge brouter\ndelete table bridge brouter\n"; if !c.wifi.activo || !c.members().contains(&c.wan.puerto) { return t.into(); }
    let e = &c.wan.puerto; let mut s = format!("{t}table bridge brouter {{\n  chain paso {{\n    type filter hook forward priority filter; policy accept;\n");
    for w in &c.radios() { for (a, b) in [(w, e), (e, w)] { let _ = write!(s, "    iifname \"{a}\" oifname \"{b}\" ether type ip udp dport {{ 67, 68 }} drop\n    iifname \"{a}\" oifname \"{b}\" ether type ip6 udp dport {{ 546, 547 }} drop\n    iifname \"{a}\" oifname \"{b}\" icmpv6 type {{ nd-router-solicit, nd-router-advert }} drop\n"); } }
    s + "  }\n}\n"
}
pub fn hostapd(c: &Conf) -> String { hostapd_for(c, &c.wifi) }
/// La segunda antena: la misma red y la misma clave en 2,4 GHz, para lo que no llega a 5
pub fn hostapd2(c: &Conf) -> Option<String> { if c.wifi.puerto2.is_empty() { return None; } let mut w = c.wifi.clone(); (w.puerto, w.banda, w.canal) = (c.wifi.puerto2.clone(), 2, c.wifi.canal2); Some(hostapd_for(c, &w)) }
fn hostapd_for(_c: &Conf, w: &Wifi) -> String {
    // en hexadecimal: así da igual qué signos lleve el nombre
    let ssid: String = w.ssid.bytes().map(|b| format!("{b:02x}")).collect();
    let mut s = format!("# escrito por brouter: los cambios se hacen en la web\ninterface={}\nbridge=br0\ndriver=nl80211\nctrl_interface=/run/hostapd\nlogger_stdout=-1\nlogger_stdout_level=1\nssid2={ssid}\nutf8_ssid=1\ncountry_code={}\nieee80211d=1\nhw_mode={}\nchannel={}\nieee80211n=1\nwmm_enabled=1\nauth_algs=1\nwpa=2\nrsn_pairwise=CCMP\nwpa_passphrase={}\n", w.puerto, w.pais, if w.banda == 5 { "a" } else { "g" }, w.canal, w.clave);
    // lo que la antena no sepa hacer, hostapd lo da por error y no arranca
    let a = crate::antena::of(&w.puerto).unwrap_or(crate::antena::Antena { ht40: [true; 2], sgi: [[true; 2]; 2], vht: true, ..Default::default() }); let sgi = a.sgi[(w.banda == 5) as usize]; let mut ht = String::new();
    if w.banda == 5 && a.ht40[1] { ht += if [36, 44, 149, 157].contains(&w.canal) { "[HT40+]" } else { "[HT40-]" }; } if sgi[0] { ht += "[SHORT-GI-20]"; } if sgi[1] && ht.contains("HT40") { ht += "[SHORT-GI-40]"; }
    if !ht.is_empty() { let _ = writeln!(s, "ht_capab={ht}"); }
    // 80 MHz: el canal del centro depende del grupo de cuatro
    if w.banda == 5 && a.vht && a.ht40[1] { let _ = write!(s, "ieee80211ac=1\nvht_oper_chwidth=1\nvht_oper_centr_freq_seg0_idx={}\n", if w.canal < 100 { 42 } else { 155 }); }
    // la antena de la Pi no lleva bien WPA3 como punto de acceso
    s + if w.wpa3 && a.driver != "brcmfmac" { "wpa_key_mgmt=WPA-PSK SAE\nieee80211w=1\nsae_require_mfp=1\n" } else { "wpa_key_mgmt=WPA-PSK\n" } + &crate::portal::bss(_c, &w.puerto)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn sample() -> Conf {
        let mut c = Conf::default(); c.wifi.clave = "una clave larga".into();
        c.equipos = vec![Equipo { mac: "aa:bb:cc:00:11:22".into(), nombre: "nas".into(), ip: "192.168.77.10".into(), bloqueado: false }, Equipo { mac: "aa:bb:cc:00:11:33".into(), bloqueado: true, ..Default::default() }];
        c.abrir = vec![Abrir { activo: true, nombre: "Web".into(), proto: Proto::Tcp, puertos: "8443".into(), destino: "192.168.77.10".into(), puerto: 443 }, Abrir { activo: true, nombre: "Juego".into(), proto: Proto::Ambos, puertos: "3000-3010, 4000".into(), destino: "192.168.77.10".into(), puerto: 0 }];
        c.reglas = vec![Regla { activo: true, nombre: "sin telnet".into(), accion: Accion::Bloquear, de: Zona::Casa, a: Zona::Internet, proto: Proto::Tcp, puertos: "23".into(), registrar: true, ..Default::default() },
            Regla { activo: true, nombre: "ssh".into(), accion: Accion::Permitir, de: Zona::Casa, a: Zona::Router, origen: "192.168.77.0/28".into(), proto: Proto::Tcp, puertos: "22".into(), ..Default::default() }];
        c
    }
    /// nft comprueba la tabla entera en una red aparte (no toca la del equipo)
    fn valid(s: &str) {
        use std::{io::Write, process::{Command, Stdio}};
        let Ok(mut p) = Command::new("unshare").args(["-n", "nft", "-c", "-f", "-"]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn() else { return };
        p.stdin.take().unwrap().write_all(s.as_bytes()).unwrap(); let o = p.wait_with_output().unwrap();
        assert!(o.status.success(), "{}\n{s}", String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    fn invitados_nft() {
        let mut c = crate::anuncios::tests::sample(); c.invitados.activo = true; let x = nft(&c); valid(&x);
        assert!(x.contains("ip saddr { 192.168.77.0/24, 192.168.78.0/24 } oifname"), "{x}"); assert!(x.contains("@portal_ok accept"));
        assert!(unbound(&c).contains("access-control: 192.168.78.0/24 allow") && hostapd(&c).contains("bss=wlan0i") && dnsmasq(&c).contains("interface=brinv"));
        c.invitados.portal = false; valid(&nft(&c));
    }
    #[test]
    fn reglas_validas() {
        let mut c = sample(); assert!(!puente(&c).contains("drop")); valid(&puente(&c)); c.lan.modo = LanMode::Cable; valid(&puente(&c)); assert!(puente(&c).contains("iifname \"wlan0\" oifname \"eth0\" ether type ip udp dport"));
        let mut c = sample(); check(&c).unwrap(); valid(&nft(&c));
        c.cortafuegos = Cortafuegos { ping: true, registrar: true }; c.wan.modo = WanMode::Pppoe; c.wan.usuario = "a@isp".into(); c.wan.clave = "x".into(); c.lan.modo = LanMode::Cable;
        check(&c).unwrap(); let n = nft(&c); valid(&n); assert!(n.contains("oifname \"ppp0\" masquerade"));
        valid(&nft(&Conf::default()));
    }
    #[test]
    fn orden_y_puertas() {
        let n = nft(&sample());
        // lo cortado, antes que las conexiones ya abiertas; las reglas propias, antes de dejar salir
        let at = |t: &str| n.find(t).unwrap_or_else(|| panic!("falta {t}\n{n}"));
        assert!(at("@cortados drop") < n.rfind("established : accept").unwrap());
        assert!(at("th dport { 23 }") < at("iifname \"br0\" oifname \"eth0\" accept"));
        assert!(at("tcp dport { 80, 443 } accept") < at("th dport { 22 }"));
        assert!(n.contains("dnat ip to 192.168.77.10:443") && n.contains("th dport { 3000-3010, 4000 } dnat ip to 192.168.77.10\n"));
        let mut c = sample(); c.reglas[0].destino = "2001:db8::/32".into(); c.ipv6 = Ipv6 { modo: Modo6::Fija, prefijo: "2001:db8:1:2::/64".into(), ..Default::default() };
        c.rutas = vec![Ruta { activo: true, destino: "10.20.0.0/16".into(), via: "192.168.77.9".into(), ..Default::default() }];
        c.bgp = Bgp { activo: true, asn: 65530, id: "192.0.2.1".into(), prefijos: vec!["2001:db8::/32".into()], vecinos: vec![Vecino { activo: true, nombre: "Uno".into(), asn: 65510, ip: "2001:db8:ff::1".into(), ..Default::default() }], ..Default::default() };
        check(&c).unwrap(); let x = nft(&c); valid(&x); assert!(x.contains("ip6 daddr 2001:db8::/32") && x.contains("ip6 saddr 2001:db8:ff::1 tcp dport 179 accept") && x.contains("ip saddr { 192.168.77.0/24, 10.20.0.0/16 }"));
        assert_eq!(toml::from_str::<Conf>(&toml::to_string(&c).unwrap()).unwrap(), c);
        let d = crate::dn42::tests::sample(); let x = nft(&d); valid(&x); assert!(x.find("oifname \"d42-*\" accept").unwrap() < x.rfind("invalid : drop").unwrap()); assert!(unbound(&d).contains("forward-addr: 172.20.0.53"));
        let v = crate::vpn::tests::sample(); let x = nft(&v); valid(&x); assert!(x.contains("ip saddr 203.0.113.9 meta l4proto gre accept") && x.contains("oifname \"tun-t2\" accept"));
        let x = nft(&crate::vigila::tests::sample()); valid(&x); assert!(x.contains("ether saddr != { aa:bb:cc:00:11:22 } drop"));
        let x = nft(&crate::anuncios::tests::sample()); valid(&x); assert!(x.contains("ether saddr != { aa:bb:cc:00:11:22 } fib daddr"));
        // desde internet no se llega a la web de administración
        assert!(!n.lines().any(|l| l.contains("iifname \"eth0\"") && l.contains("accept") && l.contains("443")));
    }
    #[test]
    fn lo_que_no_vale() {
        let bad = |f: &dyn Fn(&mut Conf)| { let mut c = sample(); f(&mut c); assert!(check(&c).is_err(), "{c:?}"); };
        bad(&|c| c.wan.puerto = "eth0\" accept".into()); bad(&|c| c.wifi.ssid = "a\nb".into()); bad(&|c| c.wifi.clave = "corta".into()); bad(&|c| c.wifi.clave = "con\nsalto de línea".into());
        bad(&|c| c.wifi.activo = false); bad(&|c| c.lan.ip = "8.8.8.8".into()); bad(&|c| c.lan.ip = "192.168.77.120".into()); bad(&|c| c.equipos[0].mac = "aa:bb".into());
        bad(&|c| c.equipos[0].nombre = "x,y".into()); bad(&|c| c.equipos[1].ip = "192.168.77.10".into()); bad(&|c| c.abrir[0].destino = "10.0.0.1".into()); bad(&|c| c.abrir[0].puertos = "80 drop".into());
        bad(&|c| c.abrir[1].puerto = 5); bad(&|c| c.reglas[0].origen = "0.0.0.0/33".into()); bad(&|c| c.reglas[0].puertos = "70000".into()); bad(&|c| c.lan.modo = LanMode::Cable);
        bad(&|c| c.rutas = vec![Ruta { destino: "10.0.0.1/8".into(), via: "192.168.77.9".into(), ..Default::default() }]); bad(&|c| c.rutas = vec![Ruta { destino: "2001:db8::/32".into(), via: "192.168.77.9".into(), ..Default::default() }]);
        bad(&|c| { c.reglas[0].origen = "10.0.0.1".into(); c.reglas[0].destino = "2001:db8::1".into(); }); bad(&|c| c.bgp.activo = true); bad(&|c| c.ipv6 = Ipv6 { modo: Modo6::Fija, prefijo: "2001:db8::/48".into(), ..Default::default() });
        bad(&|c| c.lan.dominio = "ca sa".into()); bad(&|c| c.wifi.canal = 6);
    }
    #[test]
    fn bgp_por_tunel() {
        // el túnel GRE de un proveedor de tránsito, como lo da: su lado .1 y el mío .2
        let mut c = sample(); c.abrir.clear(); let gre = Vecino { activo: true, nombre: "transito".into(), asn: 209735, tunel: TunBgp::Gre, remoto: "62.164.141.10".into(), local: "198.51.100.97".into(),
            ip: "10.183.186.1".into(), mia: "10.183.186.2".into(), ip6: "fd:29dd::1".into(), mia6: "fd:29dd::2".into(), ..Default::default() };
        c.bgp = Bgp { activo: true, asn: 219315, id: "198.51.100.97".into(), prefijos: vec!["2a0e:97c0:5f0::/48".into(), "45.83.120.0/24".into()], casa: true, vecinos: vec![gre.clone()], ..Default::default() };
        assert!(check(&c).is_err(), "la casa tiene que pasar a la red IPv4"); let old = c.lan.clone(); crate::bgp::tidy(&mut c); renumber(&old, &mut c); check(&c).unwrap();
        assert_eq!((c.lan.ip.as_str(), c.lan.mascara, c.lan.desde, c.lan.hasta), ("45.83.120.1", 24, 2, 254)); assert_eq!(crate::bgp::casa(&c).1.as_deref(), Some("2a0e:97c0:5f0::1/64"));
        let x = nft(&c); valid(&x);
        for w in ["    ip saddr 62.164.141.10 meta l4proto gre accept", "ip saddr 10.183.186.1 tcp dport 179 accept", "ip6 saddr fd:29dd::1 tcp dport 179 accept",
            "iifname \"br0\" oifname \"bgp-transito\" ip6 saddr { 2a0e:97c0:5f0::/48 } accept", "iifname \"br0\" oifname \"bgp-transito\" ip saddr { 45.83.120.0/24 } accept"] { assert!(x.contains(w), "{w}"); }
        let y = crate::bgp::yml(&c); assert!(y.contains("neighbors: [\"10.183.186.1\", \"fd:29dd::1\"]") && y.contains("  table: 179\n"), "{y}");
        assert!(dnsmasq(&c).contains("constructor:br0"));
        // lo que se escribe mal
        for (f, m) in [(|v: &mut Vecino| v.mia = "10.183.187.2".into()) as fn(&mut Vecino), |v| v.remoto.clear(), |v| v.nombre = "nombredemasiadolargo".into(), |v| { v.tunel = TunBgp::Wireguard; v.remoto = "62.164.141.10".into(); }, |v| v.mia6.clear()].into_iter().zip(0..) {
            let mut d = c.clone(); f(&mut d.bgp.vecinos[0]); assert!(check(&d).is_err(), "caso {m}"); }
        let mut d = c.clone(); d.bgp.vecinos[0].tunel = TunBgp::Wireguard; d.bgp.vecinos[0].remoto = "tunel.ejemplo.net:51820".into(); d.bgp.vecinos[0].publica = "x".repeat(43) + "="; check(&d).unwrap(); valid(&nft(&d));
        // sin la casa en mis prefijos, la red vuelve a la de fábrica
        let mut d = c.clone(); d.bgp.casa = false; crate::bgp::tidy(&mut d); renumber(&c.lan, &mut d); assert_eq!(d.lan.ip, "192.168.77.1"); check(&d).unwrap(); assert_eq!(d.equipos[0].ip, "192.168.77.10");
        assert_eq!(toml::from_str::<Conf>(&toml::to_string(&c).unwrap()).unwrap(), c);
    }
    #[test]
    fn archivos() {
        let c = sample();
        assert_eq!(toml::from_str::<Conf>(&toml::to_string(&c).unwrap()).unwrap(), c);
        assert!(dnsmasq(&c).contains("dhcp-range=192.168.77.100,192.168.77.249,12h") && dnsmasq(&c).contains("dhcp-host=aa:bb:cc:00:11:22,192.168.77.10,nas\n"));
        assert!(hostapd(&c).contains("ssid2=42757a7a4f53\n") && hostapd(&c).contains("seg0_idx=42"));
    }
}

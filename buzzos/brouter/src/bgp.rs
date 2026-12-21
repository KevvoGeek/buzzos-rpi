//! BGP: de la configuración a Pathvector, que escribe y comprueba la de BIRD. Los cambios se cargan sin cortar las sesiones
use crate::{apply::{RUN, VAR}, conf::*};
use serde::Serialize;
use std::{fmt::Write, path::Path, process::Command};

pub const SOCK: &str = "/run/bird/bird.ctl";
fn q(s: &str) -> String { serde_json::to_string(s).unwrap() }

/// Configuración de Pathvector. Las opciones peligrosas de fábrica (ruta por defecto «inalcanzable») van siempre apagadas
pub fn yml(c: &Conf) -> String {
    let b = &c.bgp;
    let extra = if c.dn42.activo { format!("global-config: |\n  include \"{RUN}/dn42.conf\";\n") } else { String::new() };
    let mut s = format!("# escrito por brouter: los cambios se hacen en la web\nasn: {}\nrouter-id: {}\nbird-directory: {RUN}/bird/\nbird-binary: bird\nbird-socket: {SOCK}\ncache-directory: {VAR}/pathvector/\ndefault-route: false\naccept-default: {}\nkernel:\n  export: {}\n{extra}", b.asn, b.id, b.defecto, b.sistema);
    if !b.rpki { s += "rpki-enable: false\n"; }
    if !b.prefijos.is_empty() { s += "prefixes:\n"; for p in &b.prefijos { let _ = writeln!(s, "  - {}", q(p)); } }
    // lo aprendido se marca con quién lo dio: así solo se reenvía a quien toca y nunca se hace de paso entre dos operadoras
    let small = b.asn; let m = |n: u8| format!("{small}:0:{n}"); let (own, cli) = (m(15), m(13));
    let _ = write!(s, "origin-communities: [\"{own}\"]\nlocal-communities: [\"{own}\"]\ntemplates:\n", );
    // (nombre, qué se le anuncia, marca, preferencia, extras): gana lo de mis downstream, luego los intercambios y al final lo de pago
    let some = format!("    announce: [\"{own}\", \"{cli}\"]\n"); let all = "    announce-all: true\n".to_string();
    for (n, out, mark, pref, extra) in [
        ("upstream", &some, m(12), 80, "    allow-local-as: true\n"),
        ("routeserver", &some, m(16), 90, "    enforce-first-as: false\n    enforce-peer-nexthop: false\n    filter-transit-asns: true\n"),
        ("peer", &some, m(14), 100, "    filter-transit-asns: true\n"),
        ("downstream", &all, cli.clone(), 200, "    filter-irr: true\n    allow-blackhole-community: true\n    filter-transit-asns: true\n"),
        ("rsclient", &all, cli.clone(), 100, "    rs-client: true\n    filter-irr: true\n    filter-transit-asns: true\n"),
    ] { let _ = write!(s, "  {n}:\n{out}    add-on-import: [\"{mark}\"]\n    remove-all-communities: {small}\n    local-pref: {pref}\n{extra}"); }
    // entre routers míos las marcas y preferencias viajan tal cual
    let _ = write!(s, "  ibgp:\n    announce-all: true\n    allow-local-as: true\n    set-local-pref: false\n    next-hop-self: true\n    enforce-first-as: false\n    enforce-peer-nexthop: false\n    filter-rpki: false\n    remove-private-asns: false\n");
    let v: Vec<_> = b.vecinos.iter().filter(|v| v.activo).collect();
    if !v.is_empty() { s += "peers:\n"; }
    for v in v {
        let _ = write!(s, "  {}:\n    asn: {}\n    template: {}\n    neighbors: [{}]\n", q(&v.nombre), v.asn, match v.tipo { Tipo::Upstream => "upstream", Tipo::Peer => "peer", Tipo::Downstream => "downstream", Tipo::Routeserver => "routeserver", Tipo::Rsclient => "rsclient", Tipo::Ibgp => "ibgp" }, q(&v.ip));
        // redes privadas (DN42, laboratorio): sin los filtros que descartan números y direcciones que no son de internet
        if v.privado { s += "    filter-bogon-asns: false\n    filter-bogon-routes: false\n    filter-prefix-length: false\n    filter-rpki: false\n    filter-irr: false\n    remove-private-asns: false\n"; }
        if v.multihop { s += "    multihop: true\n"; }
        if !v.clave.is_empty() { let _ = writeln!(s, "    password: {}", q(&v.clave)); }
        if matches!(v.tipo, Tipo::Downstream | Tipo::Rsclient) { let _ = writeln!(s, "    as-set: {}", q(&if v.as_set.is_empty() { format!("AS{}", v.asn) } else { v.as_set.clone() })); }
        if v.limite > 0 { let _ = writeln!(s, "    import-limit4: {0}\n    import-limit6: {0}", v.limite); }
        if v.prepend > 0 { let _ = writeln!(s, "    prepends: {}", v.prepend); }
    }
    s
}

/// Genera y comprueba. Si BIRD ya está en marcha, Pathvector le manda recargar
pub fn apply(c: &Conf, running: bool) -> Result<(), String> {
    for d in [format!("{RUN}/bird"), format!("{VAR}/pathvector"), "/run/bird".into()] { std::fs::create_dir_all(&d).map_err(|e| format!("{d}: {e}"))?; }
    let d = format!("{RUN}/dn42.conf"); let t42 = if c.dn42.activo { crate::dn42::files()?; crate::dn42::bird(c) } else { String::new() };
    let same = std::fs::read_to_string(&d).unwrap_or_default() == t42; if !same { crate::write(Path::new(&d), &t42, 0o600)?; }
    let (f, t) = (format!("{RUN}/pathvector.yml"), yml(c));
    if !c.bgp.activo {
        // solo DN42: no hace falta Pathvector
        let _ = std::fs::remove_file(&f); let main = format!("{RUN}/bird/bird.conf"); let t = format!("# escrito por brouter\nlog stderr {{ warning, error, fatal, bug }};\nrouter id {};\nprotocol device {{}}\ninclude \"{d}\";\n", c.dn42.ip);
        if running && same && std::fs::read_to_string(&main).ok().as_deref() == Some(&t) { return Ok(()); }
        crate::write(Path::new(&main), &t, 0o600)?; let o = Command::new("bird").args(["-p", "-c", &main]).output().map_err(|e| format!("bird: {e}"))?;
        if !o.status.success() { return Err(format!("DN42: {}", String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect::<String>())); }
        if running { reload(); } return Ok(());
    }
    if running && same && std::fs::read_to_string(&f).ok().as_deref() == Some(&t) { return Ok(()); }
    let new = format!("{f}.prueba"); crate::write(Path::new(&new), &t, 0o600)?;
    let mut a = vec!["-c", &new, "generate"]; if !running { a.push("-n"); }
    let o = Command::new("pathvector").args(a).stdin(std::process::Stdio::null()).output().map_err(|e| format!("pathvector: {e}"))?;
    if !o.status.success() { let e = String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout); eprintln!("brouter: pathvector: {e}"); return Err(format!("BGP: {}", e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Pathvector ha fallado").chars().take(300).collect::<String>())); }
    std::fs::rename(&new, &f).map_err(|e| e.to_string())
}

pub fn reload() { let _ = Command::new("birdc").args(["-s", SOCK, "configure"]).output(); }

#[derive(Serialize, Default, Debug, PartialEq)]
pub struct Sesion { pub proto: String, pub nombre: String, pub arriba: bool, pub estado: String, pub desde: String, pub recibidas: u64, pub anunciadas: u64, pub asn: String, pub ip: String }
pub fn sesiones() -> Vec<Sesion> { parse(&Command::new("birdc").args(["-s", SOCK, "show", "protocols", "all"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()) }
fn parse(t: &str) -> Vec<Sesion> {
    let mut v: Vec<Sesion> = vec![]; let mut on = false;
    for l in t.lines() {
        if !l.starts_with(char::is_whitespace) { let f: Vec<_> = l.split_whitespace().collect(); on = f.len() >= 5 && f[1] == "BGP"; if on { v.push(Sesion { proto: f[0].into(), nombre: f[0].into(), arriba: f[3] == "up" && l.contains("Established"), desde: f[4].into(), estado: f.last().unwrap().to_string(), ..Default::default() }); } continue; }
        let (true, Some(s), l) = (on, v.last_mut(), l.trim()) else { continue };
        if let Some(d) = l.strip_prefix("Description:") { s.nombre = d.trim().into(); } else if let Some(d) = l.strip_prefix("Neighbor AS:") { s.asn = d.trim().into(); } else if let Some(d) = l.strip_prefix("Neighbor address:") { s.ip = d.trim().into(); }
        else if let Some(d) = l.strip_prefix("Routes:") { for p in d.split(',') { let mut w = p.split_whitespace(); if let (Some(n), Some(k)) = (w.next().and_then(|n| n.parse::<u64>().ok()), w.next()) { match k { "imported" => s.recibidas += n, "exported" => s.anunciadas += n, _ => {} } } } }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Con BUZZ_BIRD y BUZZ_PATHVECTOR (rutas a los programas), los de verdad revisan cada modo
    #[test]
    fn modos() {
        let (Ok(bird), Ok(pv)) = (std::env::var("BUZZ_BIRD"), std::env::var("BUZZ_PATHVECTOR")) else { return }; let d = std::env::temp_dir().join(format!("brouter-bgp-{}", std::process::id())); std::fs::create_dir_all(d.join("bird")).unwrap(); let p = d.display();
        let mut c = crate::dn42::tests::sample(); let base = c.dn42.vecinos[0].clone(); c.dn42.vecinos.clear();
        for (i, t) in [Tipo42::Completo, Tipo42::Upstream, Tipo42::Peer, Tipo42::Downstream, Tipo42::Routeserver].into_iter().enumerate() { for (j, ip) in ["fe80::2", "fd99::2", "172.20.9.1"].iter().enumerate() { let mut v = base.clone(); v.nombre = format!("v{i}{j}"); v.puerto += (i * 3 + j) as u16; v.tipo = t; v.ip = ip.to_string(); if v.ip.starts_with('f') { v.ip += &format!("{i}"); } else { v.ip = format!("172.20.9.{}", i + 1); } c.dn42.vecinos.push(v); } }
        c.bgp = Bgp { activo: true, asn: 3333, id: "203.0.113.9".into(), prefijos: vec!["45.99.0.0/24".into(), "2a0c::/32".into()], ..Default::default() };
        for (i, t) in [Tipo::Upstream, Tipo::Peer, Tipo::Downstream, Tipo::Routeserver, Tipo::Rsclient, Tipo::Ibgp].into_iter().enumerate() { let reg = matches!(t, Tipo::Downstream | Tipo::Rsclient); c.bgp.vecinos.push(Vecino { activo: true, nombre: format!("n{i}"), asn: if t == Tipo::Ibgp { 3333 } else { 3340 + i as u32 }, ip: format!("203.0.113.{}", i + 10), tipo: t, privado: reg, ..Default::default() }); }
        check(&c).unwrap(); for v in ["4", "6"] { std::fs::write(d.join(format!("roa{v}.conf")), "").unwrap(); }
        std::fs::write(d.join("dn42.conf"), crate::dn42::bird(&c).replace(&format!("{VAR}/dn42/"), &format!("{p}/"))).unwrap();
        std::fs::write(d.join("a.yml"), yml(&c).replace("bird-binary: bird", &format!("bird-binary: {bird}")).replace(&format!("{VAR}/pathvector/"), &format!("{p}/")).replace(RUN, &p.to_string())).unwrap();
        let o = Command::new(pv).args(["-c", &format!("{p}/a.yml"), "generate", "-n"]).output().unwrap(); assert!(o.status.success(), "{}\n{}", String::from_utf8_lossy(&o.stderr), String::from_utf8_lossy(&o.stdout)); std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn sesiones() {
        let v = parse("BIRD 2.20 ready.\nName       Proto      Table      State  Since         Info\nkernel4    Kernel     master4    up     10:00:00.000\n  Routes:         3 imported, 9 exported, 0 preferred\nOPERADOR_AS65510_v4 BGP ---      up     10:01:02.000  Established\n  Description:    Operador\n  BGP state:          Established\n    Neighbor address: 203.0.113.1\n    Neighbor AS:      65510\n  Channel ipv4\n    Routes:         12 imported, 1 exported, 11 preferred\nOTRO BGP --- start 10:00:00 Connect\n");
        assert_eq!(v.len(), 2); assert_eq!((v[0].nombre.as_str(), v[0].arriba, v[0].recibidas, v[0].anunciadas, v[0].ip.as_str()), ("Operador", true, 12, 1, "203.0.113.1")); assert!(!v[1].arriba);
    }
}

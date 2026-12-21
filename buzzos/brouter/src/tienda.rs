//! Tienda de complementos: paquetes «rt-NOMBRE» de los repositorios firmados de bpm.
//! Cada uno trae /usr/share/brouter/complementos/NOMBRE.toml, que dice qué lanzar, qué ajustes enseñar y qué abrir en casa. Es
//! solo una descripción: un complemento no mete código en la web ni reglas propias en el cortafuegos.
use crate::{apply::{log, Prog, RUN}, conf::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, process::{Command, Stdio}, sync::Mutex};

const DIR: &str = "/usr/share/brouter/complementos";
/// Listas de DNS que escriben los complementos
pub const DNS: &str = "/var/lib/brouter/dns";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ajuste { pub clave: String, pub titulo: String, pub ayuda: String, pub tipo: String, pub defecto: String, pub opciones: Vec<[String; 2]> }
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ficha {
    pub titulo: String, pub resumen: String, pub icono: String,
    /// Programa y argumentos; «{clave}» se cambia por el valor del ajuste, siempre como un solo argumento
    pub orden: Vec<String>,
    /// «tcp/5201» o «udp/{puerto}»: solo se abre desde casa
    pub casa: Vec<String>,
    /// el complemento escribe /var/lib/brouter/dns/NOMBRE.conf para el DNS
    pub dns: bool,
    pub ajuste: Vec<Ajuste>,
}
pub fn name(n: &str) -> bool { !n.is_empty() && n.len() <= 30 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') }
fn read(n: &str) -> Option<Ficha> { if !name(n) { return None; } toml::from_str(&std::fs::read_to_string(format!("{DIR}/{n}.toml")).ok()?).map_err(|e| log(format!("complemento {n}: {e}"))).ok() }

fn fits(a: &Ajuste, v: &str) -> bool {
    match a.tipo.as_str() { "si" => ["si", "no"].contains(&v), "numero" => v.parse::<u32>().is_ok(), "puerto" => v.parse::<u16>().is_ok_and(|p| p >= 1024), "opcion" => a.opciones.iter().any(|o| o[0] == v), _ => v.len() <= 500 && !v.chars().any(char::is_control) }
}
fn value(f: &Ficha, c: &Complemento, k: &str) -> String { let Some(a) = f.ajuste.iter().find(|a| a.clave == k) else { return String::new() }; c.ajustes.get(k).filter(|v| fits(a, v)).unwrap_or(&a.defecto).clone() }
fn fill(f: &Ficha, c: &Complemento, s: &str) -> String { f.ajuste.iter().fold(s.to_string(), |s, a| if s.contains(&format!("{{{}}}", a.clave)) { s.replace(&format!("{{{}}}", a.clave), &value(f, c, &a.clave)) } else { s }) }

pub fn check(c: &Conf) -> Result<(), String> {
    for (n, x) in &c.complementos {
        if !name(n) || x.ajustes.len() > 100 { return Err("Complemento no válido".into()); }
        let Some(f) = read(n) else { continue };
        for (k, v) in &x.ajustes { if let Some(a) = f.ajuste.iter().find(|a| a.clave == *k) { if !fits(a, v) { return Err(format!("{}: «{}» no es válido", f.titulo, a.titulo)); } } }
    }
    Ok(())
}
fn active(c: &Conf) -> impl Iterator<Item = (&String, &Complemento, Ficha)> { c.complementos.iter().filter(|(_, x)| x.activo).filter_map(|(n, x)| Some((n, x, read(n)?))) }

pub fn progs(c: &Conf) -> BTreeMap<String, Prog> {
    active(c).filter(|(_, _, f)| !f.orden.is_empty()).map(|(n, x, f)| {
        // los ajustes, también en un archivo CLAVE=valor para los programas que lo prefieran
        let env: String = f.ajuste.iter().map(|a| format!("{}={}\n", a.clave, value(&f, x, &a.clave))).collect(); let p = format!("{RUN}/rt-{n}.conf");
        (format!("rt-{n}"), Prog { cmd: f.orden.iter().map(|o| fill(&f, x, o).replace("{conf}", &p)).collect(), files: vec![(p, env)] })
    }).collect()
}
pub fn nft(c: &Conf) -> String {
    active(c).flat_map(|(_, x, f)| f.casa.iter().filter_map(|p| { let p = fill(&f, x, p); let (t, n) = p.split_once('/')?; let n: u16 = n.parse().ok()?; ["tcp", "udp"].contains(&t).then(|| format!("    iifname \"br0\" {t} dport {n} accept\n")) }).collect::<Vec<_>>()).collect()
}
/// La fecha va dentro: al cambiar una lista cambia el texto, y el DNS se reinicia con ella
pub fn unbound(c: &Conf) -> String {
    active(c).filter(|(_, _, f)| f.dns).filter_map(|(n, _, _)| { let p = format!("{DNS}/{n}.conf"); let t = std::fs::metadata(&p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs(); Some(format!("# lista del {t}\ninclude: \"{p}\"\n")) }).collect()
}

/// Lo que se está instalando o quitando: (nombre, qué, error)
static JOB: Mutex<Option<(String, &'static str, Option<String>)>> = Mutex::new(None);
pub fn bpm(a: &[&str]) -> Result<(), String> {
    let o = Command::new("bpm").arg("--root").arg(crate::actualiza::root()).args(a).stdin(Stdio::null()).output().map_err(|e| format!("bpm: {e}"))?; if o.status.success() { return Ok(()); }
    let e = String::from_utf8_lossy(&o.stderr).into_owned(); let e = e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no se ha podido"); let mut out = String::new(); let mut it = e.chars(); while let Some(ch) = it.next() { if ch == '\x1b' { for x in it.by_ref() { if x == 'm' { break; } } } else { out.push(ch); } } Err(out.trim().chars().take(300).collect())
}
pub fn list(c: &Conf, demo: bool) -> Value {
    let mut v: BTreeMap<String, Value> = BTreeMap::new();
    let mut add = |n: &str, desc: &str, ver: &str, have: Option<String>, f: Option<Ficha>| { let (t, r) = desc.split_once(": ").unwrap_or((n, desc)); let x = c.complementos.get(n);
        v.insert(n.into(), json!({ "nombre": n, "titulo": f.as_ref().map_or(t, |f| &f.titulo), "resumen": f.as_ref().map_or(r, |f| &f.resumen), "icono": f.as_ref().map_or("package", |f| &f.icono), "version": ver, "instalada": have, "activo": x.is_some_and(|x| x.activo), "ajustes": f.as_ref().map(|f| f.ajuste.iter().map(|a| { let mut j = serde_json::to_value(a).unwrap(); j["valor"] = json!(value(f, x.unwrap_or(&Complemento::default()), &a.clave)); j }).collect::<Vec<_>>()) })); };
    if demo {
        add("velocidad", "Medidor de velocidad: Mide la velocidad real entre tus equipos y el router", "1.0-1", None, None);
    } else {
        let db = bpm::pkg::Db::new(&crate::actualiza::root()); let have: BTreeMap<String, String> = db.installed().unwrap_or_default().into_iter().map(|p| (p.name, p.version)).collect();
        for p in db.sync_indexes().unwrap_or_default().into_iter().flat_map(|i| i.packages) { if let Some(n) = p.info.name.strip_prefix("rt-").filter(|n| name(n)) { add(n, &p.info.description, &p.info.version, have.get(&p.info.name).cloned(), read(n)); } }
        for (k, ver) in &have { if let Some(n) = k.strip_prefix("rt-").filter(|n| name(n)) { if let Some(f) = read(n) { add(n, "", ver, Some(ver.clone()), Some(f)); } } }
    }
    json!({ "lista": v.into_values().collect::<Vec<_>>(), "tarea": task() })
}
pub fn task() -> Value { JOB.lock().unwrap().as_ref().map_or(Value::Null, |(n, q, e)| json!({ "nombre": n, "que": q, "error": e })) }
/// Una sola tarea de paquetes a la vez, venga de la tienda o de las actualizaciones. El primer error: había otra en marcha
fn begin(what: &'static str, n: &str) -> Result<(), String> { let mut j = JOB.lock().unwrap(); if j.as_ref().is_some_and(|j| j.2.is_none()) { return Err("Espera a que termine lo que está en marcha".into()); } *j = Some((n.into(), what, None)); Ok(()) }
fn end(r: &Result<(), String>) { let mut j = JOB.lock().unwrap(); match r { Ok(()) => *j = None, Err(e) => { log(e); if let Some(j) = j.as_mut() { j.2 = Some(e.clone()) } } } }
pub fn run(what: &'static str, n: &str, f: impl FnOnce() -> Result<(), String>) -> Result<Result<(), String>, String> { begin(what, n)?; let r = f(); end(&r); Ok(r) }
pub fn spawn(what: &'static str, n: &str, f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> { begin(what, n)?; std::thread::spawn(move || end(&f())); Ok(()) }
/// Instala o quita un complemento, en segundo plano
pub fn job(what: &'static str, n: &str) -> Result<(), String> {
    if !name(n) { return Err("Complemento no válido".into()); } let p = format!("rt-{n}");
    spawn(what, n, move || if what == "instalar" { bpm(&["update"])?; bpm(&["install", "-y", &p]) } else { bpm(&["remove", &p]) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn ajustes() {
        let f: Ficha = toml::from_str("titulo = \"X\"\norden = [\"x\", \"-p\", \"{puerto}\"]\n[[ajuste]]\nclave = \"puerto\"\ntitulo = \"Puerto\"\ntipo = \"puerto\"\ndefecto = \"5201\"\n").unwrap(); let mut c = Complemento::default();
        assert_eq!(fill(&f, &c, "{puerto}"), "5201"); c.ajustes.insert("puerto".into(), "6000".into()); assert_eq!(fill(&f, &c, "a{puerto}"), "a6000"); c.ajustes.insert("puerto".into(), "1; rm".into()); assert_eq!(fill(&f, &c, "{puerto}"), "5201");
        assert!(name("bloqueo-2") && !name("../x") && !name("X"));
    }
    #[test]
    fn fichas_del_repo() {
        for e in std::fs::read_dir("../recipes").unwrap().flatten() { let n = e.file_name().to_string_lossy().into_owned(); let Some(s) = n.strip_prefix("rt-") else { continue }; let f: Ficha = toml::from_str(&std::fs::read_to_string(e.path().join(format!("{s}.toml"))).unwrap()).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert!(!f.titulo.is_empty() && !f.resumen.is_empty() && Path::new(&format!("../../buzzos-gui/assets/glyphs/{}.svg", f.icono)).exists(), "{n}"); for a in &f.ajuste { assert!(fits(a, &a.defecto), "{n}: {}", a.clave); } }
    }
}

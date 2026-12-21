//! Actualizaciones del router: con los repositorios firmados de bpm. Antes de instalar, bpm guarda lo que había, así que se
//! puede volver atrás. Nunca se reinicia por su cuenta salvo que se elija la opción automática, y entonces solo a la hora fijada.
use crate::{apply::{log, RUN, VAR}, conf::*, tienda};
use bpm::{pkg::Db, undo, version};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf, process::Command, time::{SystemTime, UNIX_EPOCH}};

/// BROUTER_RAIZ: otra raíz para bpm, en las pruebas
pub fn root() -> PathBuf { std::env::var_os("BROUTER_RAIZ").map_or_else(|| "/".into(), PathBuf::from) }
fn stamp() -> String { std::env::var("BROUTER_RAIZ").map_or_else(|_| format!("{VAR}/novedades"), |r| format!("{r}/novedades")) }
fn flag() -> String { std::env::var("BROUTER_RAIZ").map_or_else(|_| format!("{RUN}/reiniciar"), |r| format!("{r}/reiniciar")) }
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

/// (paquete, versión puesta, versión nueva)
pub fn pending() -> Vec<(String, String, String)> {
    let db = Db::new(&root()); let mut best: BTreeMap<String, String> = BTreeMap::new();
    for p in db.sync_indexes().unwrap_or_default().into_iter().flat_map(|i| i.packages) { let v = best.entry(p.info.name).or_insert_with(|| p.info.version.clone()); if version::cmp(&p.info.version, v).is_gt() { *v = p.info.version; } }
    db.installed().unwrap_or_default().into_iter().filter_map(|p| { let n = best.get(&p.name)?; version::cmp(n, &p.version).is_gt().then(|| (p.name, p.version, n.clone())) }).collect()
}
/// La última actualización que se puede deshacer
fn back() -> Option<String> { undo::list(&Db::new(&root())).into_iter().rev().find(|p| p.kind == undo::Kind::Upgrade).map(|p| p.when) }

pub fn status(demo: bool) -> Value {
    if demo { return json!({ "lista": [["brouter", "0.1.0-1", "0.1.0-2"], ["openssl", "4.0.1-1", "4.0.2-1"]], "vista": now() - 5400, "reiniciar": false, "volver": "20/12/2026 04:00", "tarea": null }); }
    let seen: u64 = std::fs::read_to_string(stamp()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    json!({ "lista": pending(), "vista": seen, "reiniciar": std::path::Path::new(&flag()).exists(), "volver": back(), "tarea": tienda::task() })
}
pub fn needs_restart() -> bool { std::path::Path::new(&flag()).exists() }
pub fn search() -> Result<(), String> { tienda::bpm(&["update"])?; let _ = std::fs::write(stamp(), now().to_string()); Ok(()) }
pub fn upgrade() -> Result<(), String> {
    search()?; if pending().is_empty() { return Ok(()); }
    let r = tienda::bpm(&["upgrade", "-y"]); let left = pending();
    // aunque se quede a medias puede haber cambiado algo
    if r.is_ok() && !left.is_empty() { return Err("No se han podido poner todas las actualizaciones".into()); } r?; let _ = std::fs::write(flag(), ""); Ok(())
}
pub fn rollback() -> Result<(), String> { tienda::bpm(&["rollback", "--upgrade", "-y"])?; let _ = std::fs::write(flag(), ""); Ok(()) }
pub fn reboot(off: bool) { log(if off { "apagando" } else { "reiniciando" }); unsafe { libc::sync() }; let _ = Command::new("shutdown").args([if off { "-h" } else { "-r" }, "now"]).status(); }

/// Hora local: (días desde 1970, hora)
fn local() -> (i64, u8) { unsafe { let t = now() as _; let mut m: libc::tm = std::mem::zeroed(); libc::localtime_r(&t, &mut m); ((now() as i64 + m.tm_gmtoff as i64) / 86400, m.tm_hour as u8) } }
/// ¿Toca instalar solo? Una vez al día, en la hora elegida y nunca con un cambio de la web sin confirmar
fn due(a: &Actualizar, t: (i64, u8), last: i64, busy: bool) -> bool { a.modo == ModoAct::Sola && !busy && t.1 == a.hora && t.0 != last }

/// Busca novedades dos veces al día (si no hay red, lo reintenta cada cuarto de hora) y, si se ha pedido, las instala de madrugada
pub fn watch(get: impl Fn() -> (Actualizar, bool)) {
    let (mut next, mut last) = (now() + 60, -1);
    loop {
        std::thread::sleep(std::time::Duration::from_secs(20)); let (a, busy) = get(); if a.modo == ModoAct::No { continue; }
        if due(&a, local(), last, busy) {
            last = local().0;
            if tienda::run("actualizar", "", upgrade).is_ok_and(|r| r.is_ok()) && needs_restart() { reboot(false); }
        } else if now() >= next { let ok = tienda::run("buscar", "", search).is_ok_and(|r| r.is_ok()); next = now() + if ok { 43200 } else { 900 }; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cuando_toca() {
        let a = Actualizar { modo: ModoAct::Sola, hora: 4 };
        assert!(due(&a, (10, 4), 9, false) && !due(&a, (10, 4), 10, false) && !due(&a, (10, 5), 9, false) && !due(&a, (10, 4), 9, true)); assert!(!due(&Actualizar::default(), (10, 4), 9, false));
    }
    /// Con el bpm de verdad (BUZZ_BPM) en una raíz aparte: hay novedad, se instala y queda pendiente de reiniciar; si falla, se dice
    #[test]
    fn con_bpm() {
        let Ok(b) = std::env::var("BUZZ_BPM") else { return }; let r = std::env::temp_dir().join(format!("brouter-act-{}", std::process::id())); let p = |s: &str| r.join(s).display().to_string();
        for d in ["etc", "repo", "p/usr/share/x", "bin"] { std::fs::create_dir_all(r.join(d)).unwrap(); } std::os::unix::fs::symlink(&b, r.join("bin/bpm")).unwrap();
        std::fs::write(r.join("etc/bpm.conf"), "[[repo]]\nname = \"core\"\nurl = \"file:///repo\"\n").unwrap();
        let run = |a: &[&str]| { let o = Command::new(&b).args(a).output().unwrap(); assert!(o.status.success(), "{a:?} {}", String::from_utf8_lossy(&o.stderr)); };
        let make = |v: &str| { std::fs::write(r.join("p/usr/share/x/v"), v).unwrap(); run(&["pack", &p("p"), "--name", "x", "--version", v, "-o", &p("repo")]); run(&["repo-index", &p("repo"), "--name", "core"]); };
        unsafe { std::env::set_var("BROUTER_RAIZ", &r); std::env::set_var("PATH", format!("{}:{}", p("bin"), std::env::var("PATH").unwrap())); }
        make("1.0-1"); run(&["--root", &p(""), "update"]); run(&["--root", &p(""), "install", "-y", "x"]); search().unwrap(); assert!(pending().is_empty()); upgrade().unwrap(); assert!(!needs_restart());
        make("1.1-1"); search().unwrap(); assert_eq!(pending(), [("x".to_string(), "1.0-1".to_string(), "1.1-1".to_string())]); upgrade().unwrap(); assert!(pending().is_empty() && needs_restart()); assert_eq!(std::fs::read_to_string(r.join("usr/share/x/v")).unwrap(), "1.1-1");
        // un paquete estropeado no se instala
        make("1.2-1"); let f = std::fs::read_dir(r.join("repo")).unwrap().flatten().map(|e| e.path()).find(|f| f.to_string_lossy().contains("1.2-1")).unwrap(); std::fs::write(&f, "roto").unwrap(); assert!(upgrade().is_err()); assert_eq!(std::fs::read_to_string(r.join("usr/share/x/v")).unwrap(), "1.1-1");
        std::fs::rename(r.join("repo"), r.join("repo2")).unwrap(); assert!(search().is_err()); std::fs::remove_dir_all(r).unwrap();
    }
}

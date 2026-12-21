//! Informes de fallos: al fallar, la app deja un archivo en este equipo. No sale nada de aquí si el usuario no pulsa «Enviar» viendo lo que va
use crate::{account, home, stats, Result};
use std::{path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

pub fn dir() -> PathBuf { home().join(".local/state/buzzos/fallos") }
/// Sin la carpeta personal, el usuario ni el nombre del equipo
pub fn scrub(t: &str) -> String {
    let mut t = t.replace(&*home().to_string_lossy(), "~"); let user = std::env::var("USER").unwrap_or_default(); let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    for (a, b) in [(user.as_str(), "USUARIO"), (host.trim(), "EQUIPO")] { if a.len() > 2 { t = t.split_inclusive(|c: char| !c.is_alphanumeric() && c != '-' && c != '_').map(|w| { let e = w.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_'); if e == a { w.replacen(a, b, 1) } else { w.into() } }).collect(); } } t
}
pub fn install(app: &str) {
    let app = app.to_string(); let old = std::panic::take_hook(); std::panic::set_hook(Box::new(move |i| {
        // los textos de error pueden llevar un trozo de lo que se estaba tratando: en Buzz Pass, ni al registro
        let quiet = app == "buzz-pass"; if !quiet { old(i); } let n = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()); let msg = i.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| i.payload().downcast_ref::<String>().cloned()).filter(|_| !quiet).unwrap_or_default();
        let t = format!("{app}\n{}\n{}\nen {}\nhilo {}\n\n{}\n", stats::version(), msg.chars().take(2000).collect::<String>(), i.location().map(|l| l.to_string()).unwrap_or_default(), std::thread::current().name().unwrap_or("?"), std::backtrace::Backtrace::force_capture().to_string().chars().take(20000).collect::<String>());
        let _ = crate::write_private(&dir().join(format!("{app}-{n}-{}.txt", std::process::id())), scrub(&t).as_bytes());
    }));
}
/// El informe más reciente de una app que ya no está en marcha; los de más de 30 días se borran
pub fn pending() -> Option<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir()).ok()?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "txt")).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect(); v.sort();
    v.retain(|(t, p)| { let old = t.elapsed().is_ok_and(|d| d.as_secs() > 30 * 86400); if old { let _ = std::fs::remove_file(p); } !old });
    v.into_iter().rev().map(|x| x.1).find(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit('-').next()).is_some_and(|pid| !Path::new("/proc").join(pid).exists()))
}
pub fn send(text: &str) -> Result<()> { let app = text.lines().next().unwrap_or("?"); account::call(&account::server(), None, "POST", "/v1/reports", Some(serde_json::json!({ "app": app, "version": stats::version(), "body": text }))).map(|_| ()) }
/// Borra este informe y los demás de la misma app: ya se ha contestado
pub fn done(p: &Path) { let app = |p: &Path| p.file_name().and_then(|s| s.to_str()).and_then(|s| s.rsplitn(3, '-').nth(2)).map(String::from); let a = app(p); for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() { if app(&e.path()) == a { let _ = std::fs::remove_file(e.path()); } } }
#[cfg(test)]
mod tests { use super::*; #[test] fn limpiar() { let h = home(); std::env::set_var("USER", "anabel"); let t = scrub(&format!("no existe {}/Cartas/x.txt (anabel) anabelita", h.display())); assert_eq!(t, "no existe ~/Cartas/x.txt (USUARIO) anabelita"); } }

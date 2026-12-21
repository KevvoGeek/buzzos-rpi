//! Carpetas personales (Escritorio, Documentos, Imágenes…) en el formato estándar XDG
//! (~/.config/user-dirs.dirs). Al entrar al escritorio se crean las que falten, así también las tienen
//! los usuarios creados antes de que existieran en /etc/skel (y root).
use std::{fs, path::PathBuf};

const DEFAULTS: [(&str, &str); 8] = [
    ("DESKTOP", "Escritorio"), ("DOWNLOAD", "Descargas"), ("DOCUMENTS", "Documentos"), ("PICTURES", "Imágenes"),
    ("MUSIC", "Música"), ("VIDEOS", "Vídeos"), ("TEMPLATES", "Plantillas"), ("PUBLICSHARE", "Público"),
];

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".into())) }
fn conf() -> PathBuf { home().join(".config/user-dirs.dirs") }

/// Ruta de una carpeta XDG («PICTURES», «DOWNLOAD»…) según user-dirs.dirs, o la predeterminada
pub fn dir(kind: &str) -> PathBuf {
    let h = home();
    let key = format!("XDG_{kind}_DIR=");
    fs::read_to_string(conf()).ok()
        .and_then(|c| c.lines().find_map(|l| l.trim().strip_prefix(&key).map(|v| v.trim().trim_matches('"').to_string())))
        .map(|v| match v.strip_prefix("$HOME") { Some(rest) => h.join(rest.trim_start_matches('/')), None => PathBuf::from(v) })
        .unwrap_or_else(|| h.join(DEFAULTS.iter().find(|d| d.0 == kind).map(|d| d.1).unwrap_or("")))
}

/// Crea user-dirs.dirs si no existe y las carpetas que falten (sin tocar las que el usuario borró a propósito
/// de su user-dirs.dirs: en ese caso apuntan a $HOME y no se crea nada)
pub fn ensure() {
    let h = home();
    if !conf().exists() {
        let mut s = String::from("# Carpetas personales (formato XDG): las usan el Explorador, Recortes, los navegadores, mpv…\n");
        for (k, d) in DEFAULTS { s += &format!("XDG_{k}_DIR=\"$HOME/{d}\"\n"); }
        let _ = fs::create_dir_all(h.join(".config"));
        let _ = fs::write(conf(), s);
        let _ = fs::write(h.join(".config/user-dirs.locale"), "es_ES\n");
    }
    for (k, _) in DEFAULTS {
        let d = dir(k);
        if d != h && d.starts_with(&h) && !d.exists() { let _ = fs::create_dir_all(&d); }
    }
}

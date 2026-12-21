//! Iconos del tema del sistema (Papirus-Dark por defecto) para las apps GPUI
use gpui::{div, img, prelude::*, px, AnyElement};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Mutex, OnceLock}};

const SUBDIRS: [&str; 8] = ["apps", "places", "devices", "mimetypes", "actions", "status", "categories", "panel"];

fn chain() -> &'static Vec<PathBuf> {
    static C: OnceLock<Vec<PathBuf>> = OnceLock::new();
    C.get_or_init(|| {
        let mut bases: Vec<PathBuf> = vec![];
        if let Ok(x) = std::env::var("BUZZ_ICON_DIRS") { bases.extend(x.split(':').map(PathBuf::from)); }
        if let Ok(h) = std::env::var("HOME") { bases.push(PathBuf::from(h).join(".local/share/icons")); }
        bases.push("/usr/share/icons".into());
        let theme = std::env::var("BUZZ_ICON_THEME").ok()
            .or_else(|| std::env::var("HOME").ok().and_then(|h| std::fs::read_to_string(format!("{h}/.config/buzz-shell/icon-theme")).ok()).map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .or_else(|| std::fs::read_to_string("/etc/buzz-shell/icon-theme").ok().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty()).unwrap_or_else(|| "Papirus-Dark".into());
        let mut out: Vec<PathBuf> = vec![];
        let mut todo = vec![theme];
        while let Some(t) = todo.pop() {
            if out.iter().any(|p| p.file_name().is_some_and(|n| n == t.as_str())) { continue; }
            if let Some(d) = bases.iter().map(|b| b.join(&t)).find(|d| d.is_dir()) {
                if let Ok(idx) = std::fs::read_to_string(d.join("index.theme")) {
                    if let Some(l) = idx.lines().find(|l| l.starts_with("Inherits=")) {
                        let mut v: Vec<String> = l[9..].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                        v.reverse(); todo.extend(v);
                    }
                }
                out.push(d);
            }
        }
        for b in &bases { let h = b.join("hicolor"); if h.is_dir() && !out.contains(&h) { out.push(h); } }
        out
    })
}

fn find(name: &str, size: u32) -> Option<PathBuf> {
    let mut sizes = vec![size, 64, 48, 32, 24, 22, 16, 96, 128];
    sizes.dedup();
    // los tamaños de menos de 32 px van al final (Fluent los dibuja monocromos), después de scalable
    sizes.sort_by_key(|&s| if s < 32 { 2000 + 64 - s } else if s >= size { s - size } else { 1000 + size - s });
    let small_from = sizes.iter().position(|&s| s < 32).unwrap_or(sizes.len());
    for dir in chain() {
        for (i, s) in sizes.iter().enumerate() {
            if i == small_from {
                for sub in SUBDIRS { let p = dir.join("scalable").join(sub).join(format!("{name}.svg")); if p.exists() { return Some(p); } }
            }
            for sub in SUBDIRS {
                for d in [format!("{s}x{s}"), format!("{s}")] {
                    for ext in ["svg", "png"] {
                        let p = dir.join(&d).join(sub).join(format!("{name}.{ext}"));
                        if p.exists() { return Some(p); }
                    }
                }
            }
        }
        for sub in SUBDIRS { let p = dir.join("scalable").join(sub).join(format!("{name}.svg")); if p.exists() { return Some(p); } }
    }
    ["/usr/share/pixmaps", "/usr/share/buzzos/icons"].iter().flat_map(|d| ["svg", "png"].map(|e| Path::new(d).join(format!("{name}.{e}")))).find(|p| p.exists())
}

/// Ruta del primer icono que exista de la lista
pub fn icon_path(names: &[&str], size: u32) -> Option<PathBuf> {
    static CACHE: OnceLock<Mutex<HashMap<(String, u32), Option<PathBuf>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    for n in names {
        if n.is_empty() { continue; }
        let key = (n.to_string(), size);
        let hit = cache.lock().unwrap().get(&key).cloned();
        let p = match hit { Some(p) => p, None => { let p = find(n, size); cache.lock().unwrap().insert(key, p.clone()); p } };
        if p.is_some() { return p; }
    }
    None
}

/// Icono del tema como elemento; si no hay tema instalado, un glifo de reserva
pub fn icon(names: &[&str], size: f32, fallback: &'static str) -> AnyElement {
    match icon_path(names, size as u32) {
        Some(p) => img(p).size(px(size)).flex_none().into_any_element(),
        None => div().w(px(size)).flex_none().text_center().child(fallback).into_any_element(),
    }
}

/// Iconos para un archivo según su tipo
pub fn file_icon_names(name: &str, dir: bool, exec: bool) -> Vec<String> {
    if dir {
        let special = match name.to_lowercase().as_str() {
            "documentos" | "documents" => "folder-documents", "descargas" | "downloads" => "folder-download",
            "música" | "music" => "folder-music", "imágenes" | "pictures" => "folder-pictures", "vídeos" | "videos" => "folder-videos",
            "escritorio" | "desktop" => "folder-desktop", "plantillas" | "templates" => "folder-templates", "público" | "public" => "folder-publicshare",
            ".git" => "folder-git", ".config" => "folder-tools", _ => "folder",
        };
        return vec![special.into(), "folder".into()];
    }
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
    let v: &[&str] = match ext.as_str() {
        "png" => &["image-png", "image-x-generic"], "jpg" | "jpeg" => &["image-jpeg", "image-x-generic"], "svg" => &["image-svg+xml", "image-x-generic"],
        "gif" | "webp" | "bmp" => &["image-x-generic"],
        "mp3" | "ogg" | "flac" | "wav" | "opus" => &["audio-x-generic"], "mp4" | "mkv" | "webm" | "avi" => &["video-x-generic"],
        "pdf" => &["application-pdf"], "html" | "htm" => &["text-html"], "json" => &["application-json", "text-x-generic"],
        "rs" => &["text-rust", "text-x-rust", "text-x-script"], "py" => &["text-x-python", "text-x-script"], "c" => &["text-x-csrc", "text-x-script"],
        "h" => &["text-x-chdr", "text-x-script"], "sh" | "bash" => &["application-x-shellscript", "text-x-script"],
        "md" => &["text-markdown", "text-x-generic"], "toml" | "conf" | "cfg" | "ini" | "yaml" | "yml" => &["text-x-makefile", "text-x-generic"],
        "log" => &["text-x-log", "text-x-generic"], "txt" => &["text-plain", "text-x-generic"],
        "tar" | "gz" | "xz" | "zst" | "bz2" | "zip" | "7z" | "rar" | "tgz" | "txz" => &["application-x-compressed-tar", "package-x-generic"],
        "bpk" | "deb" | "rpm" => &["package-x-generic"], "iso" | "img" => &["application-x-cd-image", "media-optical"],
        "exe" | "bat" | "lnk" => &["application-x-ms-dos-executable", "application-x-executable"], "msi" => &["application-x-msi", "application-x-ms-dos-executable", "package-x-generic"],
        "ttf" | "otf" => &["font-x-generic"], "desktop" => &["application-x-desktop"],
        _ if exec => &["application-x-executable"],
        _ => &["text-x-generic", "unknown"],
    };
    v.iter().map(|s| s.to_string()).collect()
}

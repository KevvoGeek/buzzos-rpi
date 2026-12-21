//! Paleta oscura de estilo Fluent (Windows 11) de BuzzOS. El color de énfasis lo elige el usuario
//! en Ajustes → Personalización y se comparte con buzz-shell (~/.config/buzz-shell/accent).
use gpui::{rgb, Rgba};
use std::sync::OnceLock;

pub const FONT: &str = "Inter";
pub const MONO: &str = "DejaVu Sans Mono";
pub const DEFAULT_ACCENT: u32 = 0x4cc2ff;

/// Colores de énfasis que ofrece Ajustes: (nombre, color)
pub const ACCENTS: [(&str, u32); 8] = [("Azul", 0x4cc2ff), ("Miel", 0xf5b700), ("Verde", 0x6ccb5f), ("Turquesa", 0x2ec4b6),
    ("Morado", 0xb69cff), ("Rosa", 0xff8fc7), ("Rojo", 0xff6b6b), ("Naranja", 0xff9f43)];

fn read_accent() -> u32 {
    let user = std::env::var("HOME").ok().map(|h| std::path::PathBuf::from(h).join(".config/buzz-shell/accent"));
    [user, Some("/etc/buzz-shell/accent".into())].into_iter().flatten()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok())
        .unwrap_or(DEFAULT_ACCENT)
}
static INIT: OnceLock<()> = OnceLock::new();
static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(DEFAULT_ACCENT);
pub fn accent_hex() -> u32 {
    INIT.get_or_init(|| ACCENT.store(read_accent(), std::sync::atomic::Ordering::Relaxed));
    ACCENT.load(std::sync::atomic::Ordering::Relaxed)
}
/// Cambia el color de énfasis de esta app al momento (Ajustes lo usa al elegir uno nuevo)
pub fn set_accent(c: u32) { INIT.get_or_init(|| ()); ACCENT.store(c, std::sync::atomic::Ordering::Relaxed); }

/// Mezcla dos colores (t = 0 → a, 1 → b)
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| -> u32 { let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32); ((x + (y - x) * t).round() as u32) << s };
    ch(16) | ch(8) | ch(0)
}

pub fn bg() -> Rgba { rgb(0x202020) }
pub fn panel() -> Rgba { rgb(0x2b2b2b) }
pub fn panel_hi() -> Rgba { rgb(0x333333) }
pub fn border() -> Rgba { rgb(0x3b3b3b) }
pub fn text() -> Rgba { rgb(0xffffff) }
pub fn muted() -> Rgba { rgb(0xb4b4b4) }
pub fn accent() -> Rgba { rgb(accent_hex()) }
pub fn accent_hover() -> Rgba { rgb(mix(accent_hex(), 0xffffff, 0.15)) }
pub fn accent_dim() -> Rgba { rgb(mix(accent_hex(), 0x202020, 0.78)) }
/// Texto sobre el color de énfasis
pub fn on_accent() -> Rgba { rgb(0x000000) }
pub fn ok() -> Rgba { rgb(0x6ccb5f) }
pub fn info() -> Rgba { rgb(0x60cdff) }
pub fn danger() -> Rgba { rgb(0xff99a4) }
pub fn danger_dim() -> Rgba { rgb(0x442726) }

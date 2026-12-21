//! Recuerda cómo estaba la ventana de cada aplicación (maximizada, tamaño y posición) para abrirla igual la próxima vez.
//! ~/.config/buzz-shell/ventanas: una línea por aplicación, «max|normal x y ancho alto app_id»
use crate::{shell::TITLE_H, state::{parent_of, title_of, wdata, Buzz}};
use smithay::{desktop::Window, reexports::wayland_protocols::xdg::shell::server::xdg_toplevel, utils::{Logical, Rectangle}, wayland::{compositor::with_states, shell::xdg::SurfaceCachedState}};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mem { pub max: bool, pub rect: Rectangle<i32, Logical> }

#[derive(Default)]
pub struct WinMem { map: BTreeMap<String, Mem>, dirty: bool, at: Option<std::time::Instant> }

fn file() -> Option<PathBuf> { std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/buzz-shell/ventanas")) }

fn parse(s: &str) -> BTreeMap<String, Mem> {
    s.lines().filter_map(|l| {
        let mut p = l.splitn(6, ' '); let max = match p.next()? { "max" => true, "normal" => false, _ => return None };
        let mut n = || p.next()?.parse::<i32>().ok().filter(|v| v.abs() < 32768);
        let (x, y, w, h) = (n()?, n()?, n()?, n()?); if w < 1 || h < 1 { return None; }
        Some((p.next().filter(|a| !a.is_empty())?.to_string(), Mem { max, rect: Rectangle::new((x, y).into(), (w, h).into()) }))
    }).collect()
}
fn text(m: &BTreeMap<String, Mem>) -> String { m.iter().map(|(a, m)| format!("{} {} {} {} {} {a}\n", if m.max { "max" } else { "normal" }, m.rect.loc.x, m.rect.loc.y, m.rect.size.w, m.rect.size.h)).collect() }

fn middle(r: Rectangle<i32, Logical>) -> smithay::utils::Point<i32, Logical> { (r.loc.x + r.size.w / 2, r.loc.y + r.size.h / 2).into() }
/// Posición y tamaño que caben en la pantalla de ahora (puede haber cambiado la resolución)
fn fit(r: Rectangle<i32, Logical>, area: Rectangle<i32, Logical>, deco: i32) -> Rectangle<i32, Logical> {
    let (w, h) = (r.size.w.min(area.size.w), r.size.h.min(area.size.h - deco));
    let x = r.loc.x.clamp(area.loc.x, area.loc.x + area.size.w - w);
    let y = r.loc.y.clamp(area.loc.y + deco, area.loc.y + area.size.h - h);
    Rectangle::new((x, y).into(), (w, h).into())
}

impl WinMem {
    pub fn load() -> Self { WinMem { map: file().and_then(|f| std::fs::read_to_string(f).ok()).map(|s| parse(&s)).unwrap_or_default(), dirty: false, at: None } }
    /// Cada dos segundos y al cerrar una ventana
    pub fn flush(&mut self) {
        if !std::mem::take(&mut self.dirty) { return; }
        let Some(f) = file() else { return };
        let tmp = f.with_extension("nuevo");
        if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
        if std::fs::write(&tmp, text(&self.map)).is_ok() { let _ = std::fs::rename(tmp, f); }
    }
}

/// Los diálogos y las ventanas de tamaño fijo (pantallas de carga…) no cuentan
fn counts(w: &Window) -> bool {
    let Some(t) = w.toplevel() else { return false };
    parent_of(w).is_none() && with_states(t.wl_surface(), |s| { let mut c = s.cached_state.get::<SurfaceCachedState>(); let c = c.current(); c.max_size.w == 0 || c.min_size != c.max_size })
}

impl Buzz {
    pub fn win_remember(&mut self, w: &Window) {
        if self.shell.tablet() || self.shell.greeter.is_some() || Self::is_full(w) || !wdata(w, |d| d.placed && d.snapped.is_none()) || !counts(w) { return; }
        let Some(loc) = self.space.element_location(w) else { return };
        let app = title_of(w).1; let size = w.geometry().size;
        if app.is_empty() || app.contains('\n') || size.w < 1 || size.h < 1 { return; }
        let max = Self::is_maximized(w);
        let rect = if max { wdata(w, |d| d.restore).or(self.winmem.map.get(&app).map(|m| m.rect)).unwrap_or(Rectangle::new(loc, size)) } else { Rectangle::new(loc, size) };
        // recién restaurada, la aplicación aún no ha cambiado de tamaño: no es su tamaño normal
        let area = self.area_of(w);
        if !max && size.w >= area.size.w && size.h >= area.size.h - TITLE_H { return; }
        let m = Mem { max, rect };
        if self.winmem.map.get(&app) != Some(&m) { self.winmem.map.insert(app, m); self.winmem.dirty = true; }
    }
    pub fn win_tick(&mut self) {
        if self.winmem.at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2)) { return; }
        self.winmem.at = Some(std::time::Instant::now());
        let v: Vec<Window> = self.space.elements().cloned().collect();
        for w in &v { self.win_remember(w); }
        self.winmem.flush();
    }

    /// Cómo abrir esta ventana, si se sabe. Las demás ventanas de un programa ajeno ya abierto se quedan como él pida
    /// (pueden ser emergentes); las apps de BuzzOS, siempre igual que la última
    pub fn win_recall(&self, w: &Window) -> Option<Mem> {
        if self.shell.tablet() || !counts(w) { return None; }
        let app = title_of(w).1; let m = *self.winmem.map.get(&app)?;
        let others = self.space.elements().chain(&self.shell.minimized).any(|o| o != w && wdata(o, |d| d.placed) && title_of(o).1 == app && counts(o));
        (!others || app.starts_with("buzz-")).then_some(m)
    }
    /// Antes de que se dibuje por primera vez: así ya nace maximizada o con su tamaño
    pub fn win_prepare(&mut self, w: &Window) {
        let (Some(m), Some(t)) = (self.win_recall(w), w.toplevel()) else { return };
        if t.with_pending_state(|s| s.size.is_some() || s.states.contains(xdg_toplevel::State::Fullscreen)) { return; }
        let (area, deco) = (self.area_at(middle(m.rect)), if self.has_deco(w) { TITLE_H } else { 0 });
        t.with_pending_state(|s| if m.max { s.states.set(xdg_toplevel::State::Maximized); s.size = Some((area.size.w, area.size.h - deco).into()); } else { s.size = Some(fit(m.rect, area, deco).size); });
    }
    /// Coloca la ventana como estaba. `false`: no se sabe, que se centre
    pub fn win_place(&mut self, w: &Window) -> bool {
        let Some(m) = self.win_recall(w) else { return false };
        let (area, deco) = (self.area_at(middle(m.rect)), if self.has_deco(w) { TITLE_H } else { 0 });
        let mut r = fit(m.rect, area, deco);
        if m.max { wdata(w, |d| d.restore = Some(r)); self.maximize_in(w, area); return true; }
        // no justo encima de otra
        for _ in 0..20 { if self.space.elements().any(|o| o != w && self.space.element_location(o) == Some(r.loc)) { r.loc.x += 24; r.loc.y += 24; } else { break; } }
        let r = fit(r, area, deco);
        if let Some(t) = w.toplevel() { if w.geometry().size != r.size { t.with_pending_state(|s| s.size = Some(r.size)); t.send_pending_configure(); } }
        self.space.map_element(w.clone(), (r.loc.x, r.loc.y), true);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ida_y_vuelta_y_encaje() {
        let s = "max 10 60 800 600 buzz-files\nnormal -5 40 300 200 Mi App\n"; let m = parse(s);
        assert!(m["buzz-files"].max && !m["Mi App"].max); assert_eq!(parse(&text(&m)), m);
        assert!(parse("max 1 2 3 buzz\nx 1 2 3 4 a\nmax 1 2 0 4 a\nnormal 1 2 99999999 4 a\nmax 1 2 3 4 ").is_empty());
        let a = Rectangle::new((0, 0).into(), (1280, 752).into());
        assert_eq!(fit(Rectangle::new((1800, 900).into(), (900, 600).into()), a, 32), Rectangle::new((380, 152).into(), (900, 600).into()));
        assert_eq!(fit(Rectangle::new((-50, 0).into(), (2000, 2000).into()), a, 32), Rectangle::new((0, 32).into(), (1280, 720).into()));
    }
}

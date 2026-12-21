//! Varias pantallas: cuál es la principal, dónde está cada una y qué ventana va en cuál.
//! La principal siempre empieza en (0, 0): ahí están la barra de tareas, los menús y los iconos del escritorio.
//! ~/.config/buzz-shell/display: «layout=extend|mirror|first|second», «primary=NOMBRE», «side.NOMBRE=right|left|above|below», «mode.NOMBRE=1920x1080@60»
use crate::state::Buzz;
use smithay::{desktop::Window, output::Output, utils::{Logical, Point, Rectangle}};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Layout { #[default] Extend, Mirror, First, Second }
impl Layout {
    pub fn name(self) -> &'static str { match self { Layout::Extend => "extend", Layout::Mirror => "mirror", Layout::First => "first", Layout::Second => "second" } }
    pub fn parse(s: &str) -> Option<Self> { [Layout::Extend, Layout::Mirror, Layout::First, Layout::Second].into_iter().find(|l| l.name() == s) }
}
pub const SIDES: [&str; 4] = ["right", "left", "above", "below"];

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Conf { pub layout: Layout, pub primary: Option<String>, pub sides: BTreeMap<String, String>, pub modes: BTreeMap<String, String>, /// la resolución guardada antes de que hubiera varias pantallas
    pub any_mode: Option<String> }
impl Conf {
    pub fn parse(t: &str) -> Conf {
        let mut c = Conf::default();
        for l in t.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            if v.is_empty() { continue; }
            match k {
                "layout" => c.layout = Layout::parse(v).unwrap_or_default(),
                "primary" => c.primary = Some(v.into()),
                "mode" => c.any_mode = Some(v.into()),
                _ => if let Some(n) = k.strip_prefix("side.") { if SIDES.contains(&v) { c.sides.insert(n.into(), v.into()); } }
                    else if let Some(n) = k.strip_prefix("mode.") { c.modes.insert(n.into(), v.into()); }
            }
        }
        c
    }
    pub fn text(&self) -> String {
        let mut s = format!("layout={}\n", self.layout.name());
        if let Some(p) = &self.primary { s += &format!("primary={p}\n"); }
        if let Some(m) = &self.any_mode { s += &format!("mode={m}\n"); }
        for (n, v) in &self.sides { s += &format!("side.{n}={v}\n"); }
        for (n, v) in &self.modes { s += &format!("mode.{n}={v}\n"); }
        s
    }
    pub fn load() -> Conf { Conf::parse(&crate::shell::config("display").unwrap_or_default()) }
    pub fn save(&self) { crate::shell::set_config("display", Some(&self.text())); }
    pub fn side(&self, n: &str) -> &str { self.sides.get(n).map(String::as_str).unwrap_or("right") }
}

/// De las conectadas, cuáles se encienden; la principal, primero. Nunca se queda sin ninguna si hay alguna conectada
pub fn choose(names: &[String], c: &Conf) -> Vec<usize> {
    let mut v: Vec<usize> = (0..names.len()).collect();
    if let Some(i) = c.primary.as_ref().and_then(|p| names.iter().position(|n| n == p)) { v.retain(|x| *x != i); v.insert(0, i); }
    if v.len() > 1 { match c.layout { Layout::First => v.truncate(1), Layout::Second => { v.remove(0); } _ => {} } }
    v
}
/// Esquina de cada pantalla (la primera es la principal)
pub fn arrange(v: &[(String, (i32, i32))], c: &Conf) -> Vec<(i32, i32)> {
    let Some((_, p)) = v.first() else { return vec![] };
    let (mut r, mut l, mut a, mut b) = (p.0, 0, 0, p.1);
    let mut out = vec![(0, 0)];
    for (n, (w, h)) in &v[1..] {
        if c.layout == Layout::Mirror { out.push((0, 0)); continue; }
        out.push(match c.side(n) {
            "left" => { l -= w; (l, 0) } "above" => { a -= h; (0, a) } "below" => { b += h; (0, b - h) }
            _ => { r += w; (r - w, 0) }
        });
    }
    out
}
/// Mueve el puntero sin salirse: pasa de una pantalla a otra por donde se tocan
pub fn clamp(rects: &[Rectangle<i32, Logical>], from: Point<f64, Logical>, to: Point<f64, Logical>) -> Point<f64, Logical> {
    let inside = |r: &&Rectangle<i32, Logical>, p: Point<f64, Logical>| r.to_f64().contains(p);
    if rects.iter().any(|r| inside(&r, to)) { return to; }
    let Some(r) = rects.iter().find(|r| inside(r, from)).or(rects.first()) else { return to };
    (to.x.clamp(r.loc.x as f64, (r.loc.x + r.size.w) as f64 - 1.0), to.y.clamp(r.loc.y as f64, (r.loc.y + r.size.h) as f64 - 1.0)).into()
}

impl Buzz {
    /// La principal (o la única)
    pub fn primary(&self) -> Option<Output> { self.primary.clone().filter(|p| self.space.outputs().any(|o| o == p)).or_else(|| self.space.outputs().next().cloned()) }
    pub fn is_primary(&self, o: &Output) -> bool { self.primary().is_none_or(|p| p == *o) }
    pub fn rects(&self) -> Vec<Rectangle<i32, Logical>> {
        let p = self.primary();
        let mut v: Vec<_> = p.iter().filter_map(|o| self.space.output_geometry(o)).collect();
        v.extend(self.space.outputs().filter(|o| Some(*o) != p.as_ref()).filter_map(|o| self.space.output_geometry(o)));
        v
    }
    /// La pantalla donde está un punto; fuera de todas, la principal
    pub fn rect_at(&self, p: Point<i32, Logical>) -> Rectangle<i32, Logical> {
        let v = self.rects();
        v.iter().find(|r| r.contains(p)).or(v.first()).copied().unwrap_or(Rectangle::from_size(self.output_size().into()))
    }
    /// Zona útil de esa pantalla: solo la principal tiene barra de tareas
    pub fn area_at(&self, p: Point<i32, Logical>) -> Rectangle<i32, Logical> {
        let r = self.rect_at(p);
        if r.loc == Point::from((0, 0)) { self.shell.work_area() } else { r }
    }
    fn center(&self, w: &Window) -> Point<i32, Logical> {
        let l = self.space.element_location(w).unwrap_or_default(); let s = w.geometry().size;
        let c: Point<i32, Logical> = (l.x + s.w / 2, l.y + s.h / 2).into();
        // a medio sacar por abajo o por un lado: cuenta la pantalla de su barra de título
        if self.rects().iter().any(|r| r.contains(c)) { c } else { (l.x + s.w / 2, l.y).into() }
    }
    pub fn rect_of(&self, w: &Window) -> Rectangle<i32, Logical> { self.rect_at(self.center(w)) }
    pub fn area_of(&self, w: &Window) -> Rectangle<i32, Logical> { self.area_at(self.center(w)) }
    /// ¿Es esta la pantalla que marca el ritmo de dibujo de la ventana?
    pub fn drives(&self, o: &Output, w: &Window) -> bool {
        let r = self.rect_of(w);
        self.space.output_geometry(o).is_some_and(|g| g.loc == r.loc) && (r.loc != Point::from((0, 0)) || self.is_primary(o))
    }
    /// Win+Mayús+flecha: a la pantalla siguiente, en el mismo sitio relativo
    pub fn to_next_screen(&mut self, w: &Window, d: i32) {
        let mut v = self.rects(); v.sort_by_key(|r| (r.loc.x, r.loc.y)); v.dedup();
        if v.len() < 2 { return; }
        let r = self.rect_of(w);
        let Some(i) = v.iter().position(|x| *x == r) else { return };
        self.to_rect(w, r, v[(i as i32 + d).rem_euclid(v.len() as i32) as usize]);
    }
    fn to_rect(&mut self, w: &Window, from: Rectangle<i32, Logical>, to: Rectangle<i32, Logical>) {
        let Some(l) = self.space.element_location(w) else { return };
        let mut s = w.geometry().size;
        let room = self.area_at(to.loc).size;
        let fit = (s.w.min(room.w), s.h.min(room.h - crate::shell::TITLE_H));
        if (s.w, s.h) != fit && !Self::is_full(w) && !Self::is_maximized(w) { s = fit.into(); if let Some(t) = w.toplevel() { t.with_pending_state(|p| p.size = Some(s)); } }
        let x = to.loc.x + (l.x - from.loc.x).clamp(0, (to.size.w - s.w).max(0));
        let y = to.loc.y + (l.y - from.loc.y).clamp(crate::shell::TITLE_H, (room.h - s.h).max(crate::shell::TITLE_H));
        let before = crate::state::wdata(w, |d| d.restore.map(|r| (r.loc.x - from.loc.x + to.loc.x, r.loc.y - from.loc.y + to.loc.y)));
        crate::state::wdata(w, |d| if let (Some(r), Some(b)) = (d.restore.as_mut(), before) { r.loc = b.into(); });
        self.space.map_element(w.clone(), (x, y), true);
        self.refit(w);
        self.shell.dirty = true;
    }
    /// Han cambiado las pantallas: ninguna ventana ni el puntero se quedan fuera
    pub fn screens_changed(&mut self) {
        let v = self.rects();
        if v.is_empty() { return; }
        self.shell.rects = v.clone();
        let s = self.output_size(); self.shell.size_hint(s);
        // cada ventana sigue a su pantalla, aunque esta cambie de sitio
        let now: Vec<_> = self.space.outputs().filter_map(|o| Some((o.name(), self.space.output_geometry(o)?))).collect();
        let was = std::mem::replace(&mut self.shell.placed, now.clone());
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            let l = self.space.element_location(&w).unwrap_or_default(); let s = w.geometry().size;
            let old = [s.h / 2, 0].iter().find_map(|y| was.iter().find(|(_, r)| r.contains(Point::from((l.x + s.w / 2, l.y + y)))));
            if let Some((from, to)) = old.and_then(|(n, r)| now.iter().find(|x| x.0 == *n).map(|x| (*r, x.1))) { if from != to { self.to_rect(&w, from, to); } continue; }
            let c = self.center(&w);
            if !v.iter().any(|r| r.contains(c)) { self.to_rect(&w, Rectangle::new((0, 0).into(), v[0].size), v[0]); }
        }
        self.pointer_location = clamp(&v, (1.0, 1.0).into(), self.pointer_location);
        self.relayout();
        self.shell.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn n(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    #[test]
    fn eleccion_y_posicion() {
        let t = "layout=second\nprimary=DP-1\nmode=1280x720@60\nside.HDMI-A-1=left\nmode.DP-1=1920x1080@60\nside.X=cerca\n";
        let mut c = Conf::parse(t); assert_eq!(c.sides.len(), 1); assert_eq!(Conf::parse(&c.text()), c);
        assert_eq!(choose(&n(&["HDMI-A-1", "DP-1"]), &c), [0]); assert_eq!(choose(&n(&["DP-1"]), &c), [0]); assert!(choose(&[], &c).is_empty());
        c.layout = Layout::First; assert_eq!(choose(&n(&["HDMI-A-1", "DP-1"]), &c), [1]); assert_eq!(choose(&n(&["HDMI-A-1"]), &c), [0]);
        c.layout = Layout::Extend; assert_eq!(choose(&n(&["HDMI-A-1", "DP-1", "VGA-1"]), &c), [1, 0, 2]);
        let v = vec![("DP-1".into(), (1920, 1080)), ("HDMI-A-1".into(), (1280, 720)), ("VGA-1".into(), (800, 600)), ("VGA-2".into(), (640, 480))];
        assert_eq!(arrange(&v, &c), [(0, 0), (-1280, 0), (1920, 0), (2720, 0)]);
        c.sides.insert("VGA-1".into(), "above".into()); c.sides.insert("VGA-2".into(), "below".into()); assert_eq!(arrange(&v, &c)[2..], [(0, -600), (0, 1080)]);
        c.layout = Layout::Mirror; assert!(arrange(&v, &c).iter().all(|p| *p == (0, 0)));
    }
    #[test]
    fn puntero() {
        let r = [Rectangle::new((0, 0).into(), (1920, 1080).into()), Rectangle::new((1920, 0).into(), (1280, 720).into())];
        let go = |a: (f64, f64), b: (f64, f64)| { let p = clamp(&r, a.into(), b.into()); (p.x, p.y) };
        assert_eq!(go((1919.0, 500.0), (1930.0, 500.0)), (1930.0, 500.0)); assert_eq!(go((1919.0, 900.0), (1930.0, 900.0)), (1919.0, 900.0));
        assert_eq!(go((2000.0, 700.0), (2000.0, 800.0)), (2000.0, 719.0)); assert_eq!(go((5.0, 5.0), (-9.0, -9.0)), (0.0, 0.0));
    }
}

//! Historial del portapapeles (Win+V): textos e imágenes copiados en esta sesión. Solo vive en memoria; lo fijado se guarda en
//! ~/.local/share/buzz-shell/portapapeles (solo lo lee su dueño). Lo que un gestor de contraseñas marca como secreto no entra
use crate::{draw::*, shell::{hover_bg, Action, Shell}, state::Buzz};
use smithay::{reexports::calloop, utils::{Logical, Rectangle}};
use std::{io::{Read, Write}, os::{fd::OwnedFd, unix::{fs::OpenOptionsExt, net::UnixStream}}, path::PathBuf, sync::Arc, time::Duration};
use tiny_skia::Pixmap;

const MAX: usize = 25;
const MAX_TEXT: usize = 1 << 20;
const MAX_PNG: usize = 24 << 20;
const W: i32 = 360;
const H: i32 = 460;

#[derive(Clone)]
pub enum Data { Text(Arc<String>), Png(Arc<Vec<u8>>, Arc<Pixmap>) }
#[derive(Clone)]
pub struct Clip { pub id: u32, pub data: Data, pub pinned: bool }
#[derive(Default)]
pub struct Clips {
    pub list: Vec<Clip>, next: u32, pub open: bool, pub at: (i32, i32), pub sel: usize, pub scroll: usize,
    /// cambia con cada copia: lo que llegue tarde de una copia anterior se tira
    pub seq: u64,
}

fn file() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/buzz-shell/portapapeles") }
fn enc(s: &str) -> String { s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r") }
fn dec(s: &str) -> String {
    let mut o = String::new(); let mut it = s.chars();
    while let Some(c) = it.next() { if c != '\\' { o.push(c); continue; } match it.next() { Some('n') => o.push('\n'), Some('r') => o.push('\r'), Some(x) => o.push(x), None => {} } }
    o
}
/// La primera línea con algo, sin sangría ni caracteres de control
fn lines(t: &str) -> Vec<String> {
    t.lines().map(|l| l.trim().chars().take(400).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()).filter(|l| !l.is_empty()).take(3).collect()
}

impl Clips {
    pub fn load() -> Self {
        let mut c = Clips::default();
        for l in std::fs::read_to_string(file()).unwrap_or_default().lines() { c.next += 1; c.list.push(Clip { id: c.next, data: Data::Text(Arc::new(dec(l))), pinned: true }); }
        c
    }
    fn save(&self) {
        let s: String = self.list.iter().filter(|c| c.pinned).filter_map(|c| match &c.data { Data::Text(t) => Some(enc(t) + "\n"), _ => None }).collect();
        let p = file(); if s.is_empty() { let _ = std::fs::remove_file(&p); return; }
        let Some(d) = p.parent() else { return }; let _ = std::fs::create_dir_all(d); let t = p.with_extension("nuevo"); let _ = std::fs::remove_file(&t);
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&t) { if f.write_all(s.as_bytes()).is_ok() { let _ = std::fs::rename(&t, &p); } }
    }
    pub fn add(&mut self, d: Data) {
        let same = |a: &Data| match (a, &d) { (Data::Text(a), Data::Text(b)) => a == b, (Data::Png(a, _), Data::Png(b, _)) => a == b, _ => false };
        if let Data::Text(t) = &d { if t.trim().is_empty() { return; } }
        // copiar otra vez lo mismo solo lo sube al principio
        let c = match self.list.iter().position(|c| same(&c.data)) { Some(i) => self.list.remove(i), None => { self.next += 1; Clip { id: self.next, data: d, pinned: false } } };
        self.list.insert(0, c);
        while self.list.iter().filter(|c| !c.pinned).count() > MAX { if let Some(i) = self.list.iter().rposition(|c| !c.pinned) { self.list.remove(i); } }
        // las imágenes ocupan: entre todas, 64 MB como mucho
        let mut n = 0; self.list.retain(|c| match &c.data { Data::Png(p, _) if !c.pinned => { n += p.len(); n <= 64 << 20 } _ => true });
    }
    pub fn remove(&mut self, id: u32) { self.list.retain(|c| c.id != id); self.sel = self.sel.min(self.list.len().saturating_sub(1)); self.scroll = self.scroll.min(self.sel); self.save(); }
    pub fn pin(&mut self, id: u32) { if let Some(c) = self.list.iter_mut().find(|c| c.id == id) { c.pinned = !c.pinned; } self.save(); }
    pub fn clear(&mut self) { self.list.retain(|c| c.pinned); self.sel = 0; self.scroll = 0; }
    pub fn sig(&self) -> String { if self.open { format!("{}/{}/{}/{}/{:?}", self.seq, self.list.len(), self.sel, self.scroll, self.list.iter().map(|c| (c.id, c.pinned)).collect::<Vec<_>>()) } else { String::new() } }
    pub fn step(&mut self, d: i32) { if !self.list.is_empty() { self.sel = (self.sel as i32 + d).clamp(0, self.list.len() as i32 - 1) as usize; if self.sel < self.scroll { self.scroll = self.sel; } if self.sel > self.scroll + 3 { self.scroll = self.sel - 3; } } }
}

/// Miniatura de una imagen, para no guardar a la vista la original entera
fn thumb(png: &[u8]) -> Option<Pixmap> {
    // «IHDR»: antes de descomprimir, que no sea una imagen gigante
    let dim = |o: usize| png.get(o..o + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap())); let (w, h) = (dim(16)?, dim(20)?);
    if !png.starts_with(b"\x89PNG") || w == 0 || h == 0 || w as u64 * h as u64 > 80_000_000 { return None; }
    let p = Pixmap::decode_png(png).ok()?; let k = (320.0 / w as f32).min(84.0 / h as f32).min(1.0);
    let mut o = Pixmap::new(((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1))?;
    let q = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    o.draw_pixmap(0, 0, p.as_ref(), &q, tiny_skia::Transform::from_scale(k, k), None); Some(o)
}

impl Buzz {
    /// Una aplicación ha copiado algo: se le pide y se guarda
    pub fn clip_capture(&mut self, mimes: Vec<String>) {
        self.shell.clips.seq += 1; let seq = self.shell.clips.seq;
        // KeePassXC, Bitwarden y otros avisan así de que es una contraseña
        if mimes.iter().any(|m| m == "x-kde-passwordManagerHint") { return; }
        // Buzz Pass: no se guarda, y a los 30 segundos se borra si nadie ha copiado otra cosa
        if self.focused().is_some_and(|w| crate::state::title_of(&w).1 == "buzz-pass") {
            let _ = self.handle.insert_source(calloop::timer::Timer::from_duration(Duration::from_secs(30)), move |_, _, st| { if st.shell.clips.seq == seq { smithay::wayland::selection::data_device::clear_data_device_selection(&st.dh, &st.seat); } calloop::timer::TimeoutAction::Drop });
            return;
        }
        let Some(m) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "image/png"].iter().find(|m| mimes.iter().any(|x| x == *m)) else { return };
        let png = *m == "image/png"; let Ok((rd, wr)) = UnixStream::pair() else { return }; let _ = rd.set_read_timeout(Some(Duration::from_secs(5)));
        if smithay::wayland::selection::data_device::request_data_device_client_selection(&self.seat, m.to_string(), OwnedFd::from(wr)).is_err() { return; }
        self.clip_wait(seq, move || {
            let max = if png { MAX_PNG } else { MAX_TEXT }; let mut d = vec![]; rd.take(max as u64 + 1).read_to_end(&mut d).ok()?;
            if d.is_empty() || d.len() > max { return None; }
            if png { let t = thumb(&d)?; Some(Data::Png(Arc::new(d), Arc::new(t))) } else { Some(Data::Text(Arc::new(String::from_utf8(d).ok()?))) }
        });
    }
    /// Una captura hecha por el propio escritorio
    pub fn clip_png_added(&mut self, d: Arc<Vec<u8>>) { self.shell.clips.seq += 1; let seq = self.shell.clips.seq; self.clip_wait(seq, move || thumb(&d).map(|t| Data::Png(d, Arc::new(t)))); }
    fn clip_wait(&mut self, seq: u64, f: impl FnOnce() -> Option<Data> + Send + 'static) {
        let (tx, ch) = calloop::channel::channel::<Data>();
        let _ = self.handle.insert_source(ch, move |e, _, st| if let calloop::channel::Event::Msg(d) = e { if st.shell.clips.seq == seq { st.shell.clips.add(d); st.shell.dirty = true; } });
        std::thread::spawn(move || if let Some(d) = f() { let _ = tx.send(d); });
    }
    pub fn clip_toggle(&mut self) {
        let o = !self.shell.clips.open; self.shell.close_popups(); let p = self.pointer_location.to_i32_round::<i32>();
        let c = &mut self.shell.clips; c.open = o; c.at = (p.x, p.y); c.sel = 0; c.scroll = 0; self.shell.dirty = true;
    }
    /// Lo elige: pasa a ser el portapapeles y se pega en la ventana que tiene el teclado
    pub fn clip_use(&mut self, id: u32) {
        let Some(c) = self.shell.clips.list.iter().find(|c| c.id == id).cloned() else { return };
        self.shell.close_popups(); self.shell.clips.seq += 1; self.shell.clips.add(c.data.clone());
        match c.data { Data::Text(t) => self.set_clipboard_text(t.to_string()), Data::Png(p, _) => self.set_clipboard_png(p.to_vec()) }
        let Some(w) = self.focused() else { return };
        // en las terminales, Ctrl+V es otra cosa
        let term = ["buzz-terminal", "foot"].contains(&crate::state::title_of(&w).1.as_str());
        // cuando el usuario suelte la tecla con la que ha elegido
        let t = calloop::timer::Timer::from_duration(Duration::from_millis(120));
        let _ = self.handle.insert_source(t, move |_, _, st| {
            use smithay::backend::input::KeyState::{Pressed, Released};
            let mut k = vec![29u32]; if term { k.push(42); } k.push(47);
            for c in &k { let t = st.now_ms(); st.on_key((c + 8).into(), Pressed, t); } for c in k.iter().rev() { let t = st.now_ms(); st.on_key((c + 8).into(), Released, t); }
            calloop::timer::TimeoutAction::Drop
        });
    }
}

impl Shell {
    pub fn clip_rect(&self) -> Rectangle<i32, Logical> {
        let (x, y) = self.clips.at; let s = self.rects.iter().find(|r| r.contains((x, y))).copied().unwrap_or(Rectangle::from_size(self.size.into()));
        let h = H.min(s.size.h - crate::shell::TB_H - 16); let cl = |v: i32, a: i32, b: i32| v.max(a).min(b.max(a));
        Rectangle::new((cl(x - W / 2, s.loc.x + 8, s.loc.x + s.size.w - W - 8), cl(y - h / 2, s.loc.y + 8, s.loc.y + s.size.h - crate::shell::TB_H - 8 - h)).into(), (W, h).into())
    }
    pub(crate) fn draw_clips(&mut self) {
        let r = self.clip_rect(); let (w, h) = (r.size.w as f32, r.size.h as f32); let mut pm = self.panel(r);
        self.fonts.draw(&mut pm, "Portapapeles", 18.0, 33.0, 14.0, true, TEXT);
        if self.clips.list.iter().any(|c| !c.pinned) {
            let a = Action::ClipClear; round_rect(&mut pm, w - 102.0, 14.0, 86.0, 28.0, 4.0, rgba(0xffffff, if self.hov(&a) { 0.14 } else { 0.08 }));
            self.fonts.draw_centered(&mut pm, "Borrar todo", w - 59.0, 32.5, 12.0, false, TEXT); self.hit_at(r.loc.x + (w - 102.0) as i32, r.loc.y + 14, 86, 28, a);
        }
        let list = self.clips.list.clone();
        if list.is_empty() {
            self.fonts.draw_centered(&mut pm, "Aún no hay nada", w / 2.0, h / 2.0 - 8.0, 14.0, true, TEXT);
            self.fonts.draw_centered(&mut pm, "Lo que copies en esta sesión aparecerá aquí", w / 2.0, h / 2.0 + 16.0, 12.0, false, MUTED);
        }
        let mut y = 54.0;
        for (i, c) in list.iter().enumerate().skip(self.clips.scroll) {
            let txt = if let Data::Text(t) = &c.data { lines(t) } else { vec![] };
            let ch = match &c.data { Data::Text(_) => 32.0 + 19.0 * txt.len().max(1) as f32, Data::Png(_, t) => t.height() as f32 + 24.0 }.max(64.0);
            if y + ch > h - 12.0 { break; }
            let a = Action::Clip(c.id); let hot = self.hov(&a) || self.hov(&Action::ClipDel(c.id)) || self.hov(&Action::ClipPin(c.id));
            round_rect(&mut pm, 12.0, y, w - 24.0, ch, 6.0, rgba(0xffffff, if hot { 0.11 } else { 0.06 }));
            if i == self.clips.sel { round_rect_stroke(&mut pm, 12.5, y + 0.5, w - 25.0, ch - 1.0, 6.0, rgb(accent()), 1.5); }
            match &c.data {
                Data::Text(_) => for (k, l) in txt.iter().enumerate() { let l = self.fonts.ellipsize(l, 13.0, false, w - 24.0 - 24.0 - 34.0); self.fonts.draw(&mut pm, &l, 24.0, y + 28.0 + 19.0 * k as f32, 13.0, false, TEXT); },
                Data::Png(_, t) => { let k = ((w - 24.0 - 24.0 - 34.0) / t.width() as f32).min(1.0); let q = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() }; pm.draw_pixmap(0, 0, (**t).as_ref(), &q, tiny_skia::Transform::from_scale(k, k).post_translate(24.0, y + 12.0), None); }
            }
            let bx = w - 12.0 - 34.0;
            for (by, a, pin) in [(y + 4.0, Action::ClipDel(c.id), false), (y + 32.0, Action::ClipPin(c.id), true)] {
                hover_bg(&mut pm, bx, by, 28.0, 28.0, 4.0, self.hov(&a), false); let (cx, cy) = (bx + 14.0, by + 14.0);
                if pin {
                    let k = rgb(if c.pinned { accent() } else { MUTED });
                    round_rect_stroke(&mut pm, cx - 3.5, cy - 7.0, 7.0, 7.0, 1.5, k, 1.4); line(&mut pm, cx - 6.0, cy + 0.5, cx + 6.0, cy + 0.5, k, 1.4); line(&mut pm, cx, cy + 1.0, cx, cy + 7.0, k, 1.4);
                } else { line(&mut pm, cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, rgb(MUTED), 1.4); line(&mut pm, cx - 4.5, cy + 4.5, cx + 4.5, cy - 4.5, rgb(MUTED), 1.4); }
                self.hit_at(r.loc.x + bx as i32, r.loc.y + by as i32, 28, 28, a);
            }
            self.hit_at(r.loc.x + 12, r.loc.y + y as i32, (w - 24.0) as i32, ch as i32, a);
            y += ch + 6.0;
        }
        self.push(&pm, r.loc.x, r.loc.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str) -> Data { Data::Text(Arc::new(s.into())) }
    #[test]
    fn historial() {
        let mut c = Clips::default(); for i in 0..40 { c.add(t(&format!("n{i}"))); } assert_eq!(c.list.len(), MAX);
        c.add(t("n30")); assert_eq!(c.list.len(), MAX); assert!(matches!(&c.list[0].data, Data::Text(x) if **x == "n30"));
        c.add(t("  \n")); assert_eq!(c.list.len(), MAX); c.list[5].pinned = true; let id = c.list[5].id; c.clear(); assert_eq!(c.list.iter().map(|c| c.id).collect::<Vec<_>>(), [id]);
        c.step(5); assert_eq!(c.sel, 0);
    }
    #[test]
    fn textos() { for s in ["a\\nb\nc\r\n\\", "", "ñ€\t"] { assert_eq!(dec(&enc(s)), s); assert!(!enc(s).contains('\n')); } assert_eq!(lines("\n\n  uno\n\ndos \ntres\ncuatro"), ["uno", "dos", "tres"]); }
    #[test]
    fn imagen_falsa() { assert!(thumb(b"\x89PNG").is_none()); let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(); b.extend([0x7f, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff, 8, 6, 0, 0, 0]); assert!(thumb(&b).is_none()); }
}

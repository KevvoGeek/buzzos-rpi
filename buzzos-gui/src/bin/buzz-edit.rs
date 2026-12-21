//! buzz-edit — editor de texto gráfico de BuzzOS, con pestañas (al estilo del Bloc de notas de Windows 11)
//!
//!   buzz-edit [ARCHIVO[:LÍNEA]…]
use buzz_apps::{button, edit::{self, at_col, col_of, pos, row_of, wrap, Buf, Pos}, fluent::{self, entry, glyph}, theme, user_dir, Kind, SearchField};
use gpui::{canvas, div, fill, prelude::*, px, rgb, rgba, App, Bounds, ClipboardItem, Context, Decorations, FocusHandle, KeyDownEvent, MouseButton, Pixels,
    Point, ResizeEdge, SharedString, TextRun, Window, WindowBounds, WindowControlArea, WindowDecorations, WindowOptions};
use std::{cell::Cell, path::{Path, PathBuf}, rc::Rc, time::{Duration, SystemTime}};

const TAB_H: f32 = 40.;
const EDGE: f32 = 6.;
const FONT: f32 = 14.;
const BG: u32 = 0x272727;

struct Doc {
    id: u64, path: Option<PathBuf>, b: Buf, time: Option<SystemTime>, changed: bool,
    /// primera fila visible: línea y fila dentro de ella; y desplazamiento horizontal en columnas
    top: (usize, usize), left: usize,
}
impl Doc {
    fn name(&self) -> String { self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Sin título".into()) }
    fn blank(&self) -> bool { self.path.is_none() && !self.b.dirty() && self.b.lines.len() == 1 && self.b.lines[0].is_empty() }
}

#[derive(Clone, Copy, PartialEq)]
enum Menu { File, Edit, View, Text, Tab(u64) }
#[derive(Clone, PartialEq)]
enum Ask { Close(u64), Window, Over(PathBuf), Changed }
#[derive(Clone, Copy, PartialEq)]
enum Bar { Find, Replace, Line }
/// Abrir o guardar como
struct Pick { save: bool, dir: PathBuf, items: Vec<(String, bool)>, name: SearchField, sel: Option<usize>, scroll: gpui::UniformListScrollHandle }

/// Medidas de la última vez que se dibujó, para traducir ratón ↔ texto
#[derive(Clone, Copy, Default)]
struct Geo { x: f32, y: f32, w: f32, h: f32, cw: f32, lh: f32, gutter: f32, cols: usize, rows: usize }

struct Editor {
    docs: Vec<Doc>, cur: usize, next: u64,
    font: f32, wrap: bool, numbers: bool,
    focus: FocusHandle,
    geo: Rc<Cell<Geo>>,
    menu: Option<(Point<Pixels>, Menu)>,
    ask: Option<Ask>,
    /// tras guardar, seguir cerrando
    after: Option<Ask>,
    bar: Option<Bar>, find: SearchField, with: SearchField, case: bool, found: Option<SharedString>,
    pick: Option<Pick>,
    blink: bool, dragging: bool, sliding: bool,
    /// mostrar el cursor en cuanto se conozcan las medidas de la ventana
    late: bool,
    alert: Option<SharedString>,
}

impl Editor {
    fn new(files: Vec<String>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let mut find = SearchField::new("Buscar", cx); find.width = 260.;
        let mut with = SearchField::new("Reemplazar por", cx); with.width = 260.;
        let mut e = Editor { docs: vec![], cur: 0, next: 0, font: FONT, wrap: true, numbers: true, focus, geo: Default::default(), menu: None, ask: None, after: None, bar: None, find, with,
            case: false, found: None, pick: None, blink: true, dragging: false, sliding: false, late: false, alert: None };
        for f in files {
            let p = PathBuf::from(&f);
            // «archivo:120» abre por esa línea, salvo que exista un archivo con ese nombre
            match f.rsplit_once(':').and_then(|(a, n)| Some((a, n.parse::<usize>().ok()?))) {
                Some((a, n)) if !p.exists() => { e.open(PathBuf::from(a)); e.goto(n); }
                _ => e.open(p),
            }
        }
        if e.docs.is_empty() { e.blank(); }
        let me = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| me.update(cx, |t, cx| t.may_close(cx)).unwrap_or(true));
        cx.observe_window_activation(w, |t, w, cx| { if w.is_window_active() { t.check_disk(cx); } cx.notify(); }).detach();
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(530)).await;
            let r = this.update_in(cx, |t, w, cx| if w.is_window_active() { t.blink = !t.blink; cx.notify(); });
            if r.is_err() { break; }
        }).detach();
        e.title(w);
        e
    }

    fn doc(&mut self) -> &mut Doc { let i = self.cur; &mut self.docs[i] }
    fn title(&self, w: &mut Window) { let d = &self.docs[self.cur]; w.set_window_title(&format!("{}{} - Editor de texto", if d.b.dirty() { "*" } else { "" }, d.name())); }
    fn blank(&mut self) { self.push(None, Buf::default()); }
    fn push(&mut self, path: Option<PathBuf>, b: Buf) {
        let time = path.as_deref().and_then(edit::mtime);
        self.docs.push(Doc { id: self.next, path, b, time, changed: false, top: (0, 0), left: 0 });
        self.next += 1;
        self.cur = self.docs.len() - 1;
    }

    fn open(&mut self, p: PathBuf) {
        let p = p.canonicalize().unwrap_or_else(|_| std::path::absolute(&p).unwrap_or(p));
        if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(&p)) { self.cur = i; return; }
        let b = match edit::load(&p) {
            Ok(b) => b,
            // un nombre que aún no existe: documento nuevo que se guardará ahí
            Err(_) if !p.exists() && p.parent().is_some_and(Path::is_dir) => Buf::default(),
            Err(e) => { self.alert = Some(format!("No se puede abrir «{}»: {e}", p.display()).into()); return; }
        };
        // la pestaña vacía del principio deja sitio al archivo
        if self.docs.len() == 1 && self.docs[0].blank() { self.docs.clear(); }
        self.push(Some(p), b);
    }

    /// ¿Ha cambiado otro programa el archivo? Sin cambios propios se recarga; si los hay, se pregunta
    fn check_disk(&mut self, cx: &mut Context<Self>) {
        for d in &mut self.docs {
            let Some(p) = &d.path else { continue };
            let t = edit::mtime(p);
            if t.is_none() || t == d.time { continue; }
            if d.b.dirty() { d.changed = true; continue; }
            d.time = t;
            if let Ok(mut b) = edit::load(p) {
                let l = d.b.cur.l.min(b.lines.len() - 1);
                b.go(pos(l, at_col(&b.lines[l], &[(0, b.lines[l].len())], 0, 0)), false);
                d.b = b;
                d.top = (d.top.0.min(l), 0);
            }
        }
        cx.notify();
    }

    fn write(&mut self, i: usize, p: PathBuf) -> bool {
        let d = &mut self.docs[i];
        let data = d.b.encode();
        match edit::save(&p, &data) {
            Ok(()) => {
                let p = p.canonicalize().unwrap_or(p);
                d.b.mark_saved(); d.time = edit::mtime(&p); d.changed = false; d.path = Some(p);
                self.alert = None;
                true
            }
            Err(e) => { self.alert = Some(format!("No se pudo guardar «{}»: {e}", p.display()).into()); self.after = None; false }
        }
    }
    /// Guarda la pestaña actual; false si no se guardó (o falta elegir nombre)
    fn save(&mut self, force: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let d = &self.docs[self.cur];
        match d.path.clone() {
            None => { self.picker(true, w, cx); false }
            Some(p) if !force && edit::mtime(&p).is_some() && edit::mtime(&p) != d.time && d.time.is_some() => { self.ask = Some(Ask::Changed); cx.notify(); false }
            Some(p) => { let ok = self.write(self.cur, p); cx.notify(); ok }
        }
    }

    fn picker(&mut self, save: bool, w: &mut Window, cx: &mut Context<Self>) {
        let d = &self.docs[self.cur];
        let dir = d.path.as_ref().and_then(|p| p.parent().map(PathBuf::from)).or_else(|| Some(user_dir("DOCUMENTS")).filter(|p| p.is_dir())).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_else(|| "/".into());
        let mut name = SearchField::new(if save { "Nombre del archivo" } else { "Nombre o ruta" }, cx);
        name.width = 400.;
        if save { name.text = if d.path.is_some() { d.name() } else { "Sin título.txt".into() }; }
        name.focus.focus(w, cx);
        self.menu = None;
        self.pick = Some(Pick { save, dir: dir.clone(), items: vec![], name, sel: None, scroll: gpui::UniformListScrollHandle::new() });
        self.list(dir);
        cx.notify();
    }
    fn list(&mut self, dir: PathBuf) {
        let Some(p) = &mut self.pick else { return };
        match std::fs::read_dir(&dir) {
            Ok(r) => {
                let mut v: Vec<(String, bool)> = r.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).filter(|e| !e.0.starts_with('.')).collect();
                v.sort_by_key(|e| (!e.1, e.0.to_lowercase()));
                p.items = v; p.dir = dir; p.sel = None;
                p.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
            }
            Err(e) => self.alert = Some(format!("No se puede abrir «{}»: {}", dir.display(), edit::why(&e)).into()),
        }
    }
    fn pick_done(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.pick else { return };
        let t = p.name.text.trim().to_string();
        if t.is_empty() { return; }
        let path = match t.strip_prefix("~/") { Some(r) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(r), None => p.dir.join(&t) };
        let save = p.save;
        if path.is_dir() { if let Some(p) = &mut self.pick { if !save { p.name.text.clear(); } } self.list(path); cx.notify(); return; }
        if !save {
            if !path.exists() { self.alert = Some(format!("No existe «{}»", path.display()).into()); cx.notify(); return; }
            self.pick = None; self.alert = None;
            self.open(path);
        } else {
            let same = self.docs[self.cur].path.as_ref() == Some(&path);
            if path.exists() && !same { self.ask = Some(Ask::Over(path)); cx.notify(); return; }
            return self.save_as(path, w, cx);
        }
        self.settle(w, cx);
    }
    fn save_as(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        // si ese archivo estaba en otra pestaña, esa copia ya no vale
        if self.write(self.cur, path) {
            self.pick = None;
            let (id, p) = (self.docs[self.cur].id, self.docs[self.cur].path.clone());
            if let Some(i) = self.docs.iter().position(|d| d.id != id && d.path == p) { self.docs[i].path = None; }
            self.go_on(w, cx);
        }
        self.settle(w, cx);
    }
    /// Continúa con el cierre que esperaba a que se guardara
    fn go_on(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.after.take() {
            Some(Ask::Close(id)) => self.remove(id, w, cx),
            Some(Ask::Window) => if self.may_close(cx) { w.remove_window(); },
            _ => {}
        }
    }
    fn settle(&mut self, w: &mut Window, cx: &mut Context<Self>) { if self.pick.is_none() && self.ask.is_none() { self.focus.focus(w, cx); } self.title(w); cx.notify(); }

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.docs.iter().position(|d| d.b.dirty()) else { return true };
        self.cur = i; self.pick = None;
        self.ask = Some(Ask::Window);
        cx.notify();
        false
    }
    fn close(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return };
        if self.docs[i].b.dirty() { self.cur = i; self.ask = Some(Ask::Close(id)); self.title(w); cx.notify(); } else { self.remove(id, w, cx); }
    }
    fn remove(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return };
        self.docs.remove(i);
        if self.docs.is_empty() { self.blank(); w.remove_window(); return; }
        if i < self.cur || self.cur >= self.docs.len() { self.cur -= 1; }
        self.settle(w, cx);
    }
    fn answer(&mut self, yes: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.ask.take() else { return };
        match (a, yes) {
            (Ask::Over(p), true) => return self.save_as(p, w, cx),
            (Ask::Changed, true) => { if self.save(true, w, cx) { self.go_on(w, cx); } }
            // «No»: volver a lo que hay en el disco
            (Ask::Changed, false) => {
                self.after = None;
                let d = self.doc();
                if let Some(Ok(b)) = d.path.as_deref().map(edit::load) { d.time = d.path.as_deref().and_then(edit::mtime); d.b = b; d.top = (0, 0); d.changed = false; }
            }
            (a @ (Ask::Close(_) | Ask::Window), true) => { self.after = Some(a); if self.save(false, w, cx) { self.go_on(w, cx); } }
            (Ask::Close(id), false) => self.remove(id, w, cx),
            (Ask::Window, false) => {
                // se descarta esta y se sigue con las demás
                if self.docs.len() == 1 { w.remove_window(); return; }
                let id = self.docs[self.cur].id;
                self.remove(id, w, cx);
                if self.may_close(cx) { w.remove_window(); }
            }
            _ => {}
        }
        self.settle(w, cx);
    }

    // ---------------------------------------------------------------- vista
    fn cols(&self) -> usize { if self.wrap { self.geo.get().cols } else { 0 } }
    /// Mueve la vista `n` filas
    fn scroll(&mut self, n: isize) {
        let cols = self.cols();
        let d = self.doc();
        let (mut l, mut r) = d.top;
        for _ in 0..n.unsigned_abs() {
            if n > 0 { if r + 1 < wrap(&d.b.lines[l], cols).len() { r += 1; } else if l + 1 < d.b.lines.len() { l += 1; r = 0; } else { break; } }
            else if r > 0 { r -= 1; } else if l > 0 { l -= 1; r = wrap(&d.b.lines[l], cols).len() - 1; } else { break; }
        }
        d.top = (l, r);
    }
    /// Deja el cursor a la vista
    fn reveal(&mut self) {
        let (g, cols) = (self.geo.get(), self.cols());
        if g.rows == 0 { self.late = true; return; }
        let keep = g.rows.saturating_sub(1).max(1);
        let d = self.doc();
        let c = d.b.cur;
        let at = (c.l, row_of(&wrap(&d.b.lines[c.l], cols), c.c));
        if at < d.top { d.top = at; }
        else {
            // filas entre la primera visible y el cursor; si no caben, el cursor queda abajo
            let (mut n, mut l, mut r) = (0, at.0, at.1);
            while (l, r) > d.top && n < keep {
                if r > 0 { r -= 1; } else { l -= 1; r = wrap(&d.b.lines[l], cols).len() - 1; }
                n += 1;
            }
            if (l, r) > d.top { if r + 1 < wrap(&d.b.lines[l], cols).len() { r += 1; } else { l += 1; r = 0; } d.top = (l, r); }
        }
        if cols > 0 { d.left = 0; } else {
            let col = col_of(&d.b.lines[c.l], c.c);
            if col < d.left { d.left = col.saturating_sub(8); } else if col + 2 > d.left + g.cols { d.left = col + 10 - g.cols.min(col + 10); }
        }
    }
    fn at(&self, p: Point<Pixels>) -> Pos {
        let (g, d, cols) = (self.geo.get(), &self.docs[self.cur], self.cols());
        let row = ((f32::from(p.y) - g.y) / g.lh).floor();
        let col = (((f32::from(p.x) - g.x - g.gutter) / g.cw).max(0.) + if cols > 0 { 0. } else { d.left as f32 }).round() as usize;
        let (mut l, mut r) = d.top;
        if row < 0. { return if r > 0 { pos(l, wrap(&d.b.lines[l], cols)[r].0) } else { pos(l.saturating_sub(1), 0) }; }
        for _ in 0..row as usize {
            if r + 1 < wrap(&d.b.lines[l], cols).len() { r += 1; } else if l + 1 < d.b.lines.len() { l += 1; r = 0; } else { return d.b.end(); }
        }
        let rows = wrap(&d.b.lines[l], cols);
        pos(l, at_col(&d.b.lines[l], &rows, r.min(rows.len() - 1), col))
    }
    fn slide(&mut self, y: Pixels) {
        let g = self.geo.get();
        let n = self.docs[self.cur].b.lines.len();
        let f = ((f32::from(y) - g.y) / g.h.max(1.)).clamp(0., 1.);
        self.doc().top = (((f * n as f32) as usize).saturating_sub(g.rows / 2).min(n - 1), 0);
    }
    fn goto(&mut self, line: usize) { let d = self.doc(); let l = line.clamp(1, d.b.lines.len()) - 1; d.b.go(pos(l, 0), false); self.reveal(); }

    // ---------------------------------------------------------------- acciones
    fn open_bar(&mut self, b: Bar, w: &mut Window, cx: &mut Context<Self>) {
        if b == Bar::Line { self.find.text.clear(); }
        else if let Some(s) = self.docs[self.cur].b.selected().filter(|s| !s.contains('\n')) { self.find.text = s; }
        else if self.bar == Some(Bar::Line) { self.find.text.clear(); }
        self.find.placeholder = if b == Bar::Line { "Número de línea" } else { "Buscar" };
        self.bar = Some(b); self.found = None;
        self.find.focus.focus(w, cx);
        cx.notify();
    }
    fn seek(&mut self, fwd: bool) {
        if self.bar == Some(Bar::Line) { if let Ok(n) = self.find.text.trim().parse() { self.goto(n); } return; }
        let (q, case) = (self.find.text.clone(), self.case);
        let ok = self.doc().b.find(&q, case, fwd);
        self.found = (!ok && !q.is_empty()).then(|| "Sin resultados".into());
        self.reveal();
    }
    fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let b = &mut self.doc().b;
        // sin selección, la línea entera
        if b.sel().is_none() {
            let l = b.cur.l;
            let t = format!("{}\n", b.lines[l]);
            if cut { let e = if l + 1 < b.lines.len() { pos(l + 1, 0) } else { pos(l, b.lines[l].len()) }; b.go(pos(l, 0), false); b.go(e, true); b.insert("", false); }
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        } else if let Some(t) = b.selected() { cx.write_to_clipboard(ClipboardItem::new_string(t)); if cut { b.insert("", false); } }
    }
    fn act(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let target = match self.menu.take() { Some((_, Menu::Tab(id))) => id, _ => self.docs[self.cur].id };
        self.blink = true;
        let mut show = true;
        match k {
            "new" => self.blank(),
            "window" => match std::env::current_exe().and_then(|e| std::process::Command::new(e).spawn()) {
                Ok(mut c) => { std::thread::spawn(move || c.wait()); }
                Err(e) => self.alert = Some(format!("No se pudo abrir otra ventana: {e}").into()),
            },
            "open" => return self.picker(false, w, cx),
            "save" => { self.save(false, w, cx); show = false; }
            "save-as" => return self.picker(true, w, cx),
            "close" => return self.close(target, w, cx),
            "others" => { let ids: Vec<u64> = self.docs.iter().filter(|d| d.id != target && !d.b.dirty()).map(|d| d.id).collect(); for id in ids { self.remove(id, w, cx); } }
            "exit" => { if self.may_close(cx) { w.remove_window(); } return; }
            "undo" => { self.doc().b.undo(); } "redo" => { self.doc().b.redo(); }
            "cut" => self.copy(true, cx), "copy" => { self.copy(false, cx); show = false; }
            "paste" => if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.doc().b.insert(&t, false); },
            "all" => { let b = &mut self.doc().b; let e = b.end(); b.go(pos(0, 0), false); b.go(e, true); show = false; }
            "find" => return self.open_bar(Bar::Find, w, cx), "replace" => return self.open_bar(Bar::Replace, w, cx), "line" => return self.open_bar(Bar::Line, w, cx),
            "date" => { let t = chrono_now(); self.doc().b.insert(&t, false); }
            "wrap" => { self.wrap = !self.wrap; self.doc().top.1 = 0; }
            "numbers" => self.numbers = !self.numbers,
            "zoom-in" => self.font = (self.font + 1.).min(40.), "zoom-out" => self.font = (self.font - 1.).max(7.), "zoom-0" => self.font = FONT,
            "crlf" => { let b = &mut self.doc().b; b.crlf = !b.crlf; let c = b.cur; b.insert(" ", false); b.undo(); b.go(c, false); show = false; }
            _ => {}
        }
        if show { self.reveal(); }
        self.settle(w, cx);
    }

    fn key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (k, m) = (&ev.keystroke, ev.keystroke.modifiers);
        let key = k.key.to_lowercase();
        let (ctrl, shift, alt) = (m.control, m.shift, m.alt);
        if self.ask.is_some() {
            match key.as_str() { "enter" => self.answer(true, w, cx), "escape" => { self.ask = None; self.after = None; self.settle(w, cx); } _ => {} }
            return;
        }
        if self.menu.take().is_some() { cx.notify(); if key == "escape" { return; } }
        if let Some(p) = &mut self.pick {
            match key.as_str() {
                "escape" => { self.pick = None; self.after = None; self.settle(w, cx); }
                "enter" => self.pick_done(w, cx),
                "up" | "down" if !p.items.is_empty() => {
                    let n = p.items.len();
                    let i = match p.sel { None => 0, Some(i) if key == "down" => (i + 1).min(n - 1), Some(i) => i.saturating_sub(1) };
                    p.sel = Some(i); p.name.text = p.items[i].0.clone();
                    p.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
                }
                _ => { p.name.key(ev); }
            }
            cx.notify();
            return;
        }
        self.blink = true;
        let act = match key.as_str() {
            "s" if ctrl && shift => "save-as", "s" if ctrl => "save", "n" if ctrl && shift => "window", "n" | "t" if ctrl => "new", "o" if ctrl => "open", "w" if ctrl => "close",
            "f" if ctrl => "find", "h" if ctrl => "replace", "g" if ctrl => "line", "f5" => "date",
            "+" | "=" | "plus" if ctrl => "zoom-in", "-" | "minus" if ctrl => "zoom-out", "0" if ctrl => "zoom-0", "z" if alt => "wrap",
            _ => "",
        };
        if !act.is_empty() { return self.act(act, w, cx); }
        if key == "tab" && ctrl { let n = self.docs.len(); self.cur = (self.cur + if shift { n - 1 } else { 1 }) % n; return self.settle(w, cx); }
        if key == "f3" { self.seek(!shift); self.settle(w, cx); return; }
        // barra de buscar
        let (in_find, in_with) = (self.find.focus.is_focused(w), self.with.focus.is_focused(w));
        if self.bar.is_some() && key == "escape" { self.bar = None; self.settle(w, cx); return; }
        if in_find || in_with {
            match key.as_str() {
                "enter" if in_with => self.replace(false),
                "enter" => { self.seek(!shift); if self.bar == Some(Bar::Line) { self.bar = None; return self.settle(w, cx); } }
                "tab" if self.bar == Some(Bar::Replace) => if in_find { self.with.focus.focus(w, cx) } else { self.find.focus.focus(w, cx) },
                "v" if ctrl => if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { let f = if in_find { &mut self.find } else { &mut self.with }; f.text.push_str(t.lines().next().unwrap_or("")); },
                // buscar mientras se escribe, desde donde empezaba lo encontrado
                _ if in_find => if self.find.key(ev) && self.bar != Some(Bar::Line) { let b = &mut self.doc().b; let a = b.sel().map_or(b.cur, |s| s.0); b.go(a, false); self.seek(true); },
                _ => { self.with.key(ev); }
            }
            self.title(w); cx.notify();
            return;
        }
        let (cols, page) = (self.cols(), self.geo.get().rows.saturating_sub(2).max(1) as isize);
        let b = &mut self.doc().b;
        match key.as_str() {
            "z" if ctrl && shift => return self.act("redo", w, cx), "z" if ctrl => return self.act("undo", w, cx), "y" if ctrl => return self.act("redo", w, cx),
            "x" if ctrl => return self.act("cut", w, cx), "c" if ctrl => return self.act("copy", w, cx), "v" if ctrl => return self.act("paste", w, cx), "a" if ctrl => return self.act("all", w, cx),
            "insert" if shift => return self.act("paste", w, cx), "insert" if ctrl => return self.act("copy", w, cx), "delete" if shift => return self.act("cut", w, cx),
            "up" if ctrl => { self.scroll(-1); cx.notify(); return; } "down" if ctrl => { self.scroll(1); cx.notify(); return; }
            "left" | "right" => {
                let fwd = key == "right";
                let p = match b.sel() { Some((s, e)) if !shift && !ctrl => if fwd { e } else { s }, _ if ctrl => b.word(b.cur, fwd), _ if fwd => b.next(b.cur), _ => b.prev(b.cur) };
                b.go(p, shift);
            }
            "up" => b.vertical(-1, cols, shift), "down" => b.vertical(1, cols, shift), "pageup" => b.vertical(-page, cols, shift), "pagedown" => b.vertical(page, cols, shift),
            "home" if ctrl => b.go(pos(0, 0), shift), "end" if ctrl => { let e = b.end(); b.go(e, shift); }
            "home" | "end" => {
                let s = &b.lines[b.cur.l];
                let rows = wrap(s, cols);
                let r = row_of(&rows, b.cur.c);
                let c = if key == "end" { at_col(s, &rows, r, usize::MAX) } else if r > 0 { rows[r].0 } else {
                    // Inicio: al principio del texto y, si ya está ahí, al de la línea
                    let t = s.len() - s.trim_start().len();
                    if b.cur.c == t { 0 } else { t }
                };
                let l = b.cur.l;
                b.go(pos(l, c), shift);
            }
            "enter" => b.newline(), "backspace" => b.erase(false, ctrl), "delete" => b.erase(true, ctrl),
            "tab" => if shift { b.indent(true) } else if b.sel().is_some_and(|(x, y)| x.l != y.l) { b.indent(false) } else { b.insert("\t", false) },
            "escape" => { let c = b.cur; b.go(c, false); }
            _ => match &k.key_char {
                // AltGr llega como Ctrl+Alt en algunos teclados: si hay carácter, se escribe
                Some(c) if (!ctrl || alt) && !m.platform && !c.is_empty() && !c.chars().any(char::is_control) => b.insert(c, true),
                _ => return,
            },
        }
        self.reveal();
        self.title(w);
        cx.notify();
    }
    fn replace(&mut self, all: bool) {
        let (q, with, case) = (self.find.text.clone(), self.with.text.clone(), self.case);
        if q.is_empty() { return; }
        if all { let n = self.doc().b.replace_all(&q, &with, case); self.found = Some(match n { 0 => "Sin resultados".into(), 1 => "1 reemplazo".into(), n => format!("{n} reemplazos").into() }); }
        else { let ok = self.doc().b.replace_one(&q, &with, case); self.found = (!ok).then(|| "Sin resultados".into()); }
        self.reveal();
    }

    fn mouse_down(&mut self, e: &gpui::MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(w, cx);
        self.blink = true;
        let g = self.geo.get();
        if e.button == MouseButton::Left && f32::from(e.position.x) > g.x + g.w - 12. { self.sliding = true; self.slide(e.position.y); cx.notify(); return; }
        let p = self.at(e.position);
        let b = &mut self.doc().b;
        match e.button {
            MouseButton::Left => {
                match e.click_count {
                    1 => b.go(p, e.modifiers.shift),
                    2 => { let (x, y) = b.word_at(p); b.go(x, false); b.go(y, true); }
                    _ => { let end = if p.l + 1 < b.lines.len() { pos(p.l + 1, 0) } else { b.end() }; b.go(pos(p.l, 0), false); b.go(end, true); }
                }
                self.dragging = e.click_count == 1;
            }
            MouseButton::Right => { if !b.sel().is_some_and(|(x, y)| x <= p && p <= y) { b.go(p, false); } self.menu = Some((e.position, Menu::Text)); }
            MouseButton::Middle => if let Some(t) = cx.read_from_primary().and_then(|c| c.text()) { b.go(p, false); b.insert(&t, false); },
            _ => {}
        }
        self.title(w);
        cx.notify();
    }
    fn mouse_move(&mut self, e: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) { self.dragging = false; self.sliding = false; return; }
        if self.sliding { self.slide(e.position.y); cx.notify(); }
        if self.dragging { let p = self.at(e.position); self.doc().b.go(p, true); self.reveal(); cx.notify(); }
    }

    // ---------------------------------------------------------------- dibujo
    fn paint(&self, focused: bool) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        // en la pintura no se puede tocar el estado: se le pasa solo lo que puede verse (más filas de las que caben)
        let d = &self.docs[self.cur];
        let first = d.top.0;
        let lines: Vec<String> = d.b.lines[first..(first + 400).min(d.b.lines.len())].to_vec();
        let (total, top_row, left, cur, sel) = (d.b.lines.len(), d.top.1, d.left, d.b.cur, d.b.sel());
        let (font, wrapped, numbers, geo, caret) = (self.font, self.wrap, self.numbers, self.geo.clone(), focused && self.blink);
        let hits = matches!(self.bar, Some(Bar::Find | Bar::Replace)).then(|| (self.find.text.clone(), self.case));
        move |b, w, cx| {
            let mono = gpui::font(theme::MONO);
            let ts = w.text_system().clone();
            let id = ts.resolve_font(&mono);
            let cw = ts.advance(id, px(font), 'm').map(|s| f32::from(s.width)).unwrap_or(font * 0.6);
            let lh = (font * 1.45).round();
            let digits = total.to_string().len().max(3);
            let gutter = if numbers { (digits as f32 + 2.5) * cw } else { 10. };
            let (x, y, ww, hh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
            let cols = (((ww - gutter - 16.) / cw) as usize).max(8);
            let new = Geo { x, y, w: ww, h: hh, cw, lh, gutter, cols, rows: (hh / lh) as usize };
            // el ancho cambió: lo dibujado con las medidas viejas se repite con las nuevas
            let old = geo.replace(new);
            if old.cols != cols || old.rows != new.rows { w.refresh(); }
            let quad = |c0: f32, c1: f32, row: usize, color: gpui::Rgba, w: &mut Window| {
                let (a, z) = ((x + gutter + c0 * cw).max(x + gutter - 2.), x + gutter + c1 * cw);
                if z > a { w.paint_quad(fill(Bounds::new(gpui::point(px(a), px(y + row as f32 * lh)), gpui::size(px(z - a), px(lh))), color)); }
            };
            let off = if wrapped { 0. } else { left as f32 };
            let mut row = 0;
            'all: for (i, s) in lines.iter().enumerate() {
                let l = first + i;
                let rows = wrap(s, if wrapped { cols } else { 0 });
                let found = hits.as_ref().map(|(q, c)| Buf::matches(s, q, *c)).unwrap_or_default();
                for (r, &(a, z)) in rows.iter().enumerate().skip(if i == 0 { top_row.min(rows.len() - 1) } else { 0 }) {
                    if row as f32 * lh > hh { break 'all; }
                    let part = &s[a..z];
                    let col = |byte: usize| col_of(part, byte.clamp(a, z) - a) as f32 - off;
                    if l == cur.l && sel.is_none() { w.paint_quad(fill(Bounds::new(gpui::point(px(x), px(y + row as f32 * lh)), gpui::size(px(ww), px(lh))), rgba(0xffffff0a))); }
                    for &(fa, fz) in found.iter().filter(|f| f.0 < z && f.1 > a) { quad(col(fa), col(fz), row, rgba(0xd9a40066), w); }
                    if let Some((sa, sz)) = sel.filter(|s| s.0.l <= l && l <= s.1.l) {
                        let (from, to) = (if sa.l < l { 0 } else { sa.c }, if sz.l > l { usize::MAX } else { sz.c });
                        // el salto de línea seleccionado se ve como un espacio más
                        let eol = if sz.l > l && r + 1 == rows.len() { 1. } else { 0. };
                        if from <= z && to >= a { quad(col(from), col(to) + eol, row, rgba(0x2f7fd0a0), w); }
                    }
                    let draw = |t: String, px0: f32, color: u32, w: &mut Window, cx: &mut App| {
                        let run = TextRun { len: t.len(), font: mono.clone(), color: rgb(color).into(), background_color: None, underline: None, strikethrough: None };
                        let force = t.is_ascii().then_some(px(cw));
                        let line = w.text_system().shape_line(SharedString::from(t), px(font), &[run], force);
                        let _ = line.paint(gpui::point(px(px0), px(y + row as f32 * lh)), px(lh), gpui::TextAlign::Left, None, w, cx);
                    };
                    if numbers && r == 0 { let n = (l + 1).to_string(); let nx = x + gutter - (n.len() as f32 + 1.2) * cw; draw(n, nx, if l == cur.l { 0xe0e0e0 } else { 0x808080 }, w, cx); }
                    // trozos: cada tabulador o carácter ancho empieza en su columna, para que cursor y texto coincidan
                    let (mut c, mut run, mut at) = (0usize, String::new(), 0usize);
                    let mut parts: Vec<(usize, String)> = vec![];
                    for ch in part.chars() {
                        let n = edit::cw(ch, c);
                        let visible = wrapped || (c + n > left && c < left + cols + 2);
                        let plain = ch != '\t' && visible;
                        if !plain || (!ch.is_ascii() && n != 0) || run.is_empty() { if !run.is_empty() { parts.push((at, std::mem::take(&mut run))); } at = c; }
                        if plain { run.push(if ch.is_control() { '·' } else { ch }); }
                        c += n;
                        if !ch.is_ascii() && n != 0 && plain { /* el siguiente empieza trozo aparte salvo que sea un acento combinado */ if n > 1 { parts.push((at, std::mem::take(&mut run))); } }
                    }
                    if !run.is_empty() { parts.push((at, run)); }
                    for (at, t) in parts { draw(t, x + gutter + (at as f32 - off) * cw, 0xf0f0f0, w, cx); }
                    if caret && l == cur.l && row_of(&rows, cur.c) == r {
                        let cx0 = x + gutter + col(cur.c) * cw;
                        if cx0 >= x + gutter - 1. { w.paint_quad(fill(Bounds::new(gpui::point(px(cx0.round()), px(y + row as f32 * lh + 1.)), gpui::size(px(1.5), px(lh - 2.))), rgb(0xffffff))); }
                    }
                    row += 1;
                }
            }
            // barra de desplazamiento
            let shown = new.rows.max(1) as f32;
            if total as f32 > shown || first > 0 {
                let t = total as f32 + shown / 2.;
                let h = (shown / t * hh).max(28.);
                w.paint_quad(fill(Bounds::new(gpui::point(px(x + ww - 8.), px(y + (first as f32 / total as f32) * (hh - h))), gpui::size(px(5.), px(h))), rgba(0xffffff48)).corner_radii(px(3.)));
            }
        }
    }

    fn title_bar(&self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = f32::from(w.viewport_size().width) - 8. - 46. - 60. - 46. * 3.;
        let width = (room / self.docs.len() as f32).clamp(64., 220.);
        let ctl = |id: &'static str, icon: &'static str| div().id(id).w(px(46.)).h(px(TAB_H)).flex_none().flex().items_center().justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(glyph(icon, 14.));
        let tabs: Vec<_> = self.docs.iter().enumerate().map(|(i, d)| {
            let (on, id, dirty) = (i == self.cur, d.id, d.b.dirty());
            div().id(("tab", id as usize)).group("tab").w(px(width)).h(px(TAB_H - 8.)).flex_none().flex().items_center().gap(px(8.)).pl(px(12.)).pr(px(4.))
                .rounded_t(px(8.)).text_size(px(12.5)).overflow_hidden().window_control_area(WindowControlArea::Drag).occlude()
                .map(|e| if on { e.bg(rgb(0x2d2d2d)).text_color(rgb(0xffffff)) } else { e.text_color(rgb(0xc5c5c5)).hover(|s| s.bg(rgba(0xffffff12))) })
                .on_mouse_down(MouseButton::Left, cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.cur = i; t.settle(w, cx); }))
                .on_mouse_down(MouseButton::Middle, cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.close(id, w, cx); }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |t, e: &gpui::MouseDownEvent, _, cx| { cx.stop_propagation(); t.menu = Some((e.position, Menu::Tab(id))); cx.notify(); }))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(d.name()))
                .child(div().id(("tab-x", id as usize)).group("x").size(px(22.)).flex_none().rounded(px(4.)).flex().items_center().justify_center().hover(|s| s.bg(rgba(0xffffff1c)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.close(id, w, cx); }))
                    // sin guardar: un punto en vez del aspa, como en Windows
                    .child(if dirty { div().size(px(8.)).rounded_full().bg(rgb(0xd0d0d0)).into_any_element() } else { glyph("close", 11.).into_any_element() }))
                .into_any_element()
        }).collect();
        div().id("title").h(px(TAB_H)).w_full().flex_none().flex().items_end().pl(px(8.)).bg(rgb(if w.is_window_active() { 0x202020 } else { 0x272727 }))
            .on_mouse_down(MouseButton::Left, |ev: &gpui::MouseDownEvent, w, _| if ev.click_count >= 2 { w.zoom_window() } else { w.start_window_move() })
            .child(div().flex().flex_shrink(1.).min_w_0().overflow_hidden().items_end().gap(px(1.)).children(tabs))
            .child(div().h_full().flex().items_center().pl(px(6.)).pt(px(4.)).flex_none().child(div().id("new-tab").w(px(32.)).h(px(28.)).rounded(px(4.)).flex().items_center().justify_center()
                .hover(|s| s.bg(rgba(0xffffff14))).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(glyph("plus", 14.)).on_click(cx.listener(|t, _, w, cx| t.act("new", w, cx)))))
            .child(div().flex_1().h_full())
            .child(div().flex().h_full()
                .child(ctl("w-min", "win-min").hover(|s| s.bg(rgba(0xffffff14))).on_click(|_, w, _| w.minimize_window()))
                .child(ctl("w-max", if w.is_maximized() { "win-restore" } else { "win-max" }).hover(|s| s.bg(rgba(0xffffff14))).on_click(|_, w, _| w.zoom_window()))
                .child(ctl("w-close", "close").hover(|s| s.bg(rgb(0xc42b1c))).on_click(cx.listener(|t, _, w, cx| if t.may_close(cx) { w.remove_window(); }))))
    }

    fn menu_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = [("m-file", "Archivo", Menu::File, 6.), ("m-edit", "Editar", Menu::Edit, 78.), ("m-view", "Ver", Menu::View, 140.)];
        div().h(px(36.)).flex_none().w_full().px(px(6.)).flex().items_center().gap(px(2.)).bg(rgb(0x2d2d2d)).border_b_1().border_color(rgba(0x00000040)).text_size(px(13.))
            .children(items.map(|(id, t, m, x)| div().id(id).px(px(11.)).h(px(28.)).rounded(px(4.)).flex().items_center().child(t)
                .when(self.menu.is_some_and(|o| o.1 == m), |d| d.bg(rgba(0xffffff17))).hover(|s| s.bg(rgba(0xffffff14)))
                .on_click(cx.listener(move |t, _, _, cx| { t.menu = Some((gpui::point(px(x), px(TAB_H + 36.)), m)); cx.notify(); }))))
            .child(div().flex_1())
            .child(fluent::command("b-save", "save", None).on_click(cx.listener(|t, _, w, cx| t.act("save", w, cx))))
            .child(fluent::command("b-find", "search", None).on_click(cx.listener(|t, _, w, cx| t.act("find", w, cx))))
    }

    fn menu_view(&self, p: Point<Pixels>, m: Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let b = &self.docs[self.cur].b;
        let tick = |on: bool| if on { "check" } else { "" };
        let items = match m {
            Menu::File => vec![entry("new", "plus", "Pestaña nueva").shortcut("Ctrl+N"), entry("window", "snip-window", "Ventana nueva").shortcut("Ctrl+Mayús+N"), entry("open", "folder", "Abrir…").shortcut("Ctrl+O"),
                entry("save", "save", "Guardar").sep().shortcut("Ctrl+S"), entry("save-as", "", "Guardar como…").shortcut("Ctrl+Mayús+S"), entry("close", "close", "Cerrar pestaña").sep().shortcut("Ctrl+W"), entry("exit", "", "Salir")],
            Menu::Edit => vec![entry("undo", "back", "Deshacer").shortcut("Ctrl+Z").enabled(b.can_undo()), entry("redo", "forward", "Rehacer").shortcut("Ctrl+Y").enabled(b.can_redo()),
                entry("cut", "cut", "Cortar").sep().shortcut("Ctrl+X"), entry("copy", "copy", "Copiar").shortcut("Ctrl+C"), entry("paste", "paste", "Pegar").shortcut("Ctrl+V"),
                entry("find", "search", "Buscar").sep().shortcut("Ctrl+F"), entry("replace", "rename", "Reemplazar").shortcut("Ctrl+H"), entry("line", "", "Ir a la línea").shortcut("Ctrl+G"),
                entry("all", "select-all", "Seleccionar todo").sep().shortcut("Ctrl+A"), entry("date", "clock", "Hora y fecha").shortcut("F5")],
            Menu::View => vec![entry("zoom-in", "plus", "Acercar").shortcut("Ctrl++"), entry("zoom-out", "win-min", "Alejar").shortcut("Ctrl+-"), entry("zoom-0", "", "Tamaño normal").shortcut("Ctrl+0"),
                entry("wrap", tick(self.wrap), "Ajuste de línea").sep().shortcut("Alt+Z"), entry("numbers", tick(self.numbers), "Números de línea"), entry("crlf", tick(b.crlf), "Saltos de línea de Windows (CRLF)").sep()],
            Menu::Text => { let s = b.sel().is_some(); vec![entry("cut", "cut", "Cortar").shortcut("Ctrl+X").enabled(s), entry("copy", "copy", "Copiar").shortcut("Ctrl+C").enabled(s), entry("paste", "paste", "Pegar").shortcut("Ctrl+V"),
                entry("all", "select-all", "Seleccionar todo").sep().shortcut("Ctrl+A"), entry("undo", "back", "Deshacer").sep().shortcut("Ctrl+Z").enabled(b.can_undo())] }
            Menu::Tab(_) => vec![entry("close", "close", "Cerrar pestaña").shortcut("Ctrl+W"), entry("others", "", "Cerrar las demás").enabled(self.docs.len() > 1)],
        };
        let (a, z) = (cx.weak_entity(), cx.weak_entity());
        fluent::context_menu(p, items, move |k, w, cx| { let _ = a.update(cx, |t, cx| { t.menu = Some((p, m)); t.act(k, w, cx); }); }, move |_, cx| { let _ = z.update(cx, |t, cx| { t.menu = None; cx.notify(); }); })
    }

    fn find_bar(&self, b: Bar, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = b == Bar::Line;
        div().absolute().top(px(TAB_H + 44.)).right(px(22.)).occlude().p(px(8.)).rounded(px(8.)).bg(rgb(0x2c2c2c)).border_1().border_color(rgba(0xffffff1f)).shadow_lg().flex().flex_col().gap(px(8.))
            .child(div().flex().items_center().gap(px(4.)).child(self.find.render(w))
                .when(!line, |d| d
                    .child(fluent::command("f-prev", "up", None).on_click(cx.listener(|t, _, _, cx| { t.seek(false); cx.notify(); })))
                    .child(fluent::command("f-next", "chevron-down", None).on_click(cx.listener(|t, _, _, cx| { t.seek(true); cx.notify(); })))
                    .child(div().id("f-case").px(px(8.)).h(px(30.)).rounded(px(4.)).flex().items_center().text_sm().child("Aa").when(self.case, |d| d.bg(theme::accent()).text_color(rgb(0x000000)))
                        .when(!self.case, |d| d.hover(|s| s.bg(rgba(0xffffff14)))).on_click(cx.listener(|t, _, _, cx| { t.case = !t.case; cx.notify(); }))))
                .child(fluent::command("f-x", "close", None).on_click(cx.listener(|t, _, w, cx| { t.bar = None; t.settle(w, cx); }))))
            .when(b == Bar::Replace, |d| d.child(div().flex().items_center().gap(px(8.)).child(self.with.render(w))
                .child(button("r-one", "Reemplazar", Kind::Normal).on_click(cx.listener(|t, _, w, cx| { t.replace(false); t.title(w); cx.notify(); })))
                .child(button("r-all", "Todo", Kind::Normal).on_click(cx.listener(|t, _, w, cx| { t.replace(true); t.title(w); cx.notify(); })))))
            .when_some(self.found.clone(), |d, s| d.child(div().px(px(4.)).text_xs().text_color(fluent::text2()).child(s)))
    }

    fn picker_view(&self, p: &Pick, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Rc<Vec<(String, bool)>> = Rc::new(p.items.clone());
        let (n, sel, me) = (rows.len(), p.sel, cx.weak_entity());
        let place = |id: &'static str, icon: &'static str, t: &'static str, dir: PathBuf, cx: &mut Context<Self>| fluent::nav_item(id, glyph(icon, 16.), t, p.dir == dir)
            .on_click(cx.listener(move |t, _, _, cx| { t.list(dir.clone()); cx.notify(); }));
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
        div().absolute().inset_0().occlude().bg(rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().w(px(640.)).h(px(440.)).max_w_full().max_h_full().rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(rgba(0xffffff1f)).shadow_lg().overflow_hidden().flex().flex_col()
                .child(div().px(px(20.)).pt(px(16.)).pb(px(10.)).text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(if p.save { "Guardar como" } else { "Abrir" }))
                .child(div().px(px(16.)).pb(px(8.)).flex().items_center().gap(px(8.))
                    .child(fluent::command("p-up", "up", None).on_click(cx.listener(|t, _, _, cx| { if let Some(d) = t.pick.as_ref().and_then(|p| p.dir.parent().map(PathBuf::from)) { t.list(d); } cx.notify(); })))
                    .child(div().flex_1().min_w_0().px(px(10.)).py(px(5.)).rounded(px(4.)).bg(rgb(0x1f1f1f)).text_sm().overflow_hidden().whitespace_nowrap().text_ellipsis().child(p.dir.display().to_string())))
                .child(div().flex_1().min_h_0().flex().border_t_1().border_color(rgba(0xffffff14))
                    .child(div().w(px(160.)).flex_none().p(px(6.)).flex().flex_col().gap(px(2.)).text_sm()
                        .child(place("p-home", "home", "Inicio", home, cx)).child(place("p-desk", "desktop", "Escritorio", user_dir("DESKTOP"), cx))
                        .child(place("p-docs", "document", "Documentos", user_dir("DOCUMENTS"), cx)).child(place("p-down", "download", "Descargas", user_dir("DOWNLOAD"), cx)))
                    .child(gpui::uniform_list("p-list", n, move |range, _, _| range.map(|i| {
                        let (name, dir) = rows[i].clone();
                        let (me, n2) = (me.clone(), name.clone());
                        div().id(("p-item", i)).h(px(30.)).px(px(10.)).rounded(px(4.)).flex().items_center().gap(px(10.)).text_sm().when(sel == Some(i), |d| d.bg(rgba(0xffffff1c))).hover(|s| s.bg(rgba(0xffffff10)))
                            .child(glyph(if dir { "folder" } else { "document" }, 16.).text_color(rgb(if dir { 0xffcf5c } else { 0xd0d0d0 })))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                            .on_click(move |ev, w, cx| { let _ = me.update(cx, |t, cx| {
                                let Some(p) = &mut t.pick else { return };
                                p.sel = Some(i);
                                if dir { if ev.click_count() >= 2 { let d = p.dir.join(&n2); t.list(d); } }
                                else { p.name.text = n2.clone(); if ev.click_count() >= 2 { t.pick_done(w, cx); } }
                                cx.notify();
                            }); })
                    }).collect::<Vec<_>>()).track_scroll(&p.scroll).flex_1().h_full().p(px(6.))))
                .child(div().p(px(14.)).bg(rgb(0x202020)).flex().items_center().gap(px(8.)).child(p.name.render(w)).child(div().flex_1())
                    .child(button("p-ok", if p.save { "Guardar" } else { "Abrir" }, Kind::Primary).on_click(cx.listener(|t, _, w, cx| t.pick_done(w, cx))))
                    .child(button("p-no", "Cancelar", Kind::Normal).on_click(cx.listener(|t, _, w, cx| { t.pick = None; t.after = None; t.settle(w, cx); })))))
    }

    fn ask_view(&self, a: &Ask, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.docs[self.cur].name();
        let (title, text, yes, no) = match a {
            Ask::Close(_) | Ask::Window => ("¿Quieres guardar los cambios?".to_string(), format!("«{name}» tiene cambios sin guardar."), "Guardar", Some("No guardar")),
            Ask::Over(p) => ("¿Reemplazar el archivo?".into(), format!("«{}» ya existe. Su contenido se perderá.", p.file_name().unwrap_or_default().to_string_lossy()), "Reemplazar", None),
            Ask::Changed => ("El archivo ha cambiado en el disco".into(), format!("Otro programa ha modificado «{name}» después de que lo abrieras."), "Guardar lo mío", Some("Volver a cargarlo")),
        };
        div().absolute().inset_0().occlude().bg(rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().w(px(440.)).rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(rgba(0xffffff1f)).shadow_lg().overflow_hidden()
                .child(div().p(px(24.)).flex().flex_col().gap(px(10.)).child(div().text_size(px(19.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)).child(div().text_sm().child(text)))
                .child(div().p(px(20.)).bg(rgb(0x202020)).flex().justify_end().gap(px(8.))
                    .child(button("ask-yes", yes, Kind::Primary).on_click(cx.listener(|t, _, w, cx| t.answer(true, w, cx))))
                    .when_some(no, |d, no| d.child(button("ask-no", no, Kind::Normal).on_click(cx.listener(|t, _, w, cx| t.answer(false, w, cx)))))
                    .child(button("ask-cancel", "Cancelar", Kind::Normal).on_click(cx.listener(|t, _, w, cx| { t.ask = None; t.after = None; t.settle(w, cx); })))))
    }
}

/// Fecha y hora locales, como la tecla F5 del Bloc de notas
fn chrono_now() -> String {
    std::process::Command::new("date").arg("+%H:%M %d/%m/%Y").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn edge_at(p: Point<Pixels>, w: &Window) -> Option<ResizeEdge> {
    let (s, e) = (w.viewport_size(), px(EDGE));
    Some(match (p.x < e, p.x > s.width - e, p.y < e, p.y > s.height - e) {
        (true, _, true, _) => ResizeEdge::TopLeft, (_, true, true, _) => ResizeEdge::TopRight, (true, _, _, true) => ResizeEdge::BottomLeft, (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Left, (_, true, ..) => ResizeEdge::Right, (_, _, true, _) => ResizeEdge::Top, (_, _, _, true) => ResizeEdge::Bottom,
        _ => return None,
    })
}

impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let free = !w.is_maximized() && !w.is_fullscreen() && matches!(w.window_decorations(), Decorations::Client { .. });
        let focused = self.focus.is_focused(w) && w.is_window_active();
        if self.late && self.geo.get().rows > 0 { self.late = false; self.reveal(); }
        let paint = self.paint(focused);
        let d = &self.docs[self.cur];
        let (cur, sel) = (d.b.cur, d.b.selected().map(|s| s.chars().count()));
        let status = |t: String| div().px(px(12.)).border_l_1().border_color(rgba(0xffffff14)).child(t);
        div().id("root").size_full().relative().flex().flex_col().font_family(theme::FONT).text_color(theme::text()).bg(rgb(BG)).overflow_hidden()
            .when(free, |d| d.rounded(px(8.)).border_1().border_color(rgb(0x3a3a3a)))
            .on_key_down(cx.listener(Self::key))
            .child(self.title_bar(w, cx)).child(self.menu_bar(cx))
            .when_some(self.alert.clone(), |d, a| d.child(div().id("alert").p_2().child(fluent::info_bar(fluent::Severity::Error, a)).on_click(cx.listener(|t, _, _, cx| { t.alert = None; cx.notify(); }))))
            .child(div().id("text").track_focus(&self.focus).flex_1().min_h_0().relative().cursor_text()
                .on_drop(cx.listener(|t, d: &gpui::ExternalPaths, w, cx| { for p in d.paths() { t.open(p.clone()); } t.settle(w, cx); }))
                .on_mouse_down(MouseButton::Left, cx.listener(|t, e, w, cx| t.mouse_down(e, w, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|t, e, w, cx| t.mouse_down(e, w, cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener(|t, e, w, cx| t.mouse_down(e, w, cx)))
                .on_scroll(cx.listener(|t, e: &gpui::ScrollEvent, _, cx| {
                    let up = match e.delta { gpui::ScrollDelta::Lines(p) => p.y * 3., gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / t.geo.get().lh.max(1.) };
                    if e.modifiers.control { if up != 0. { t.font = (t.font + up.signum()).clamp(7., 40.); } }
                    else if up != 0. { let n = up.abs().max(1.).round() as isize; t.scroll(if up > 0. { -n } else { n }); }
                    cx.notify();
                }))
                .child(canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, w, cx| w.with_content_mask(Some(gpui::ContentMask { bounds: b }), |w| paint(b, w, cx))).size_full()))
            .child(div().h(px(28.)).flex_none().flex().items_center().bg(rgb(0x2d2d2d)).text_xs().text_color(fluent::text2())
                .child(div().px(px(12.)).child(format!("Lín. {}, Col. {}", cur.l + 1, col_of(&d.b.lines[cur.l], cur.c) + 1)))
                .child(status(match sel { Some(n) => format!("{n} seleccionados"), None if d.b.lines.len() == 1 => "1 línea".into(), None => format!("{} líneas", d.b.lines.len()) }))
                .when(d.changed, |e| e.child(status("Modificado por otro programa".into())))
                .child(div().flex_1())
                .child(status(format!("{} %", (self.font / FONT * 100.).round()))).child(status(if d.b.crlf { "Windows (CRLF)" } else { "Unix (LF)" }.into())).child(status(d.b.enc.name().into())))
            .on_mouse_move(cx.listener(|t, e, _, cx| t.mouse_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, cx| {
                t.sliding = false;
                if std::mem::take(&mut t.dragging) { if let Some(s) = t.docs[t.cur].b.selected() { cx.write_to_primary(ClipboardItem::new_string(s)); } }
            }))
            .when(free, |d| {
                use gpui::CursorStyle as C;
                let z = |id: &'static str, c: C| div().id(id).absolute().cursor(c).occlude()
                    .on_mouse_down(MouseButton::Left, |e: &gpui::MouseDownEvent, w, cx| { cx.stop_propagation(); if let Some(edge) = edge_at(e.position, w) { w.start_window_resize(edge); } });
                let (e, c) = (px(EDGE), px(EDGE * 2.));
                d.child(z("rs-t", C::ResizeUpDown).top_0().left_0().right_0().h(px(4.))).child(z("rs-b", C::ResizeUpDown).bottom_0().left_0().right_0().h(e))
                    .child(z("rs-l", C::ResizeLeftRight).left_0().top_0().bottom_0().w(px(4.))).child(z("rs-r", C::ResizeLeftRight).right_0().top_0().bottom_0().w(px(4.)))
                    .child(z("rs-br", C::ResizeUpLeftDownRight).right_0().bottom_0().size(c)).child(z("rs-bl", C::ResizeUpRightDownLeft).left_0().bottom_0().size(c))
            })
            .when_some(self.bar, |d, b| d.child(self.find_bar(b, w, cx)))
            .when_some(self.menu, |d, (p, m)| d.child(self.menu_view(p, m, cx)))
            .when_some(self.pick.as_ref(), |d, p| d.child(self.picker_view(p, w, cx)))
            .when_some(self.ask.as_ref(), |d, a| d.child(self.ask_view(a, cx)))
    }
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.iter().any(|a| a == "-h" || a == "--help") { println!("uso: buzz-edit [ARCHIVO[:LÍNEA]…]"); return; }
    let files = files.into_iter().filter(|a| a != "--").collect();
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).try_init();
    gpui_platform::application().with_assets(fluent::Glyphs).run(move |cx: &mut App| {
        buzz_apps::load_fonts(cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, gpui::size(px(940.), px(620.)), cx))),
            window_min_size: Some(gpui::size(px(420.), px(260.))),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Editor de texto".into()), appears_transparent: true, ..Default::default() }),
            window_decorations: Some(WindowDecorations::Client),
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            app_id: Some("buzz-edit".into()), ..Default::default()
        };
        cx.open_window(opts, |w, cx| cx.new(|cx| Editor::new(files, w, cx))).detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        cx.activate(true);
    });
}

//! Una sesión de terminal (pty + pantalla) sobre el núcleo de Alacritty, con su dibujo y su teclado.
//! La ventana con pestañas está en bin/buzz-terminal.rs.
use crate::theme;
use alacritty_terminal::{
    event::{Event, EventListener, Notify, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg, Notifier},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point as Cell, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{cell::Flags, Config, TermMode},
    tty, Term,
    vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Rgb},
};
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use gpui::{fill, point, px, rgb, size, App, Bounds, Hsla, Pixels, Point, SharedString, TextRun, Window};
use std::{cell::Cell as StdCell, path::PathBuf, sync::Arc};

/// Esquema de color: fondo, texto y los 16 colores ANSI (los valores clásicos de consola «Campbell»)
pub const BG: u32 = 0x0c0c0c;
pub const FG: u32 = 0xcccccc;
const ANSI: [u32; 16] = [0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc,
    0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2];
pub const PAD: f32 = 8.;

#[derive(Clone)]
pub struct Proxy(UnboundedSender<Event>);
impl EventListener for Proxy { fn send_event(&self, e: Event) { let _ = self.0.unbounded_send(e); } }

struct Dim(usize, usize); // columnas, líneas
impl Dimensions for Dim {
    fn total_lines(&self) -> usize { self.1 }
    fn screen_lines(&self) -> usize { self.1 }
    fn columns(&self) -> usize { self.0 }
}

/// Medidas de una celda a un tamaño de letra
#[derive(Clone, Copy)]
pub struct Metrics { pub font: f32, pub w: f32, pub h: f32 }

pub struct Session {
    pub term: Arc<FairMutex<Term<Proxy>>>,
    tx: EventLoopSender,
    pub pid: u32,
    /// la pestaña ejecuta un programa suelto en vez de una shell
    program: bool,
    size: StdCell<(u16, u16)>,
    /// zona de texto en la ventana, la guarda el dibujo para traducir el ratón a celdas
    pub area: StdCell<Option<Bounds<Pixels>>>,
    pub metrics: StdCell<Metrics>,
    /// último botón notificado a la app (modo ratón)
    pub reported: StdCell<Option<(u8, Cell)>>,
    pub scroll_rest: StdCell<f32>,
}

impl Drop for Session { fn drop(&mut self) { let _ = self.tx.send(Msg::Shutdown); } }

impl Session {
    pub fn new(cmd: Option<Vec<String>>, cwd: Option<PathBuf>) -> std::io::Result<(Self, UnboundedReceiver<Event>)> {
        let (ev, rx) = unbounded();
        let proxy = Proxy(ev);
        let (cols, lines) = (100u16, 30u16);
        let cfg = Config { scrolling_history: 10_000, default_cursor_style: CursorStyle { shape: CursorShape::Beam, blinking: true }, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(cfg, &Dim(cols as usize, lines as usize), proxy.clone())));
        let mut env = std::collections::HashMap::new();
        for (k, v) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "buzz-terminal")] { env.insert(k.to_string(), v.to_string()); }
        let program = cmd.as_ref().and_then(|c| c.first()).is_some_and(|c| !["bash", "bsh", "sh"].contains(&c.rsplit('/').next().unwrap_or(c)));
        let opts = tty::Options {
            shell: cmd.filter(|c| !c.is_empty()).map(|mut c| { let p = c.remove(0); tty::Shell::new(p, c) }),
            working_directory: cwd.filter(|d| d.is_dir()), drain_on_exit: true, env,
        };
        let pty = tty::new(&opts, WindowSize { num_lines: lines, num_cols: cols, cell_width: 8, cell_height: 17 }, 0)?;
        let pid = pty.child().id();
        let el = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let tx = el.channel();
        el.spawn();
        Ok((Session { term, tx, pid, program, size: StdCell::new((cols, lines)), area: StdCell::new(None),
            metrics: StdCell::new(Metrics { font: 14., w: 8.4, h: 17. }), reported: StdCell::new(None), scroll_rest: StdCell::new(0.) }, rx))
    }

    pub fn write(&self, b: impl Into<Vec<u8>>) { Notifier(self.tx.clone()).notify(b.into()); }

    /// Lo que teclea el usuario: vuelve abajo y quita la selección
    pub fn input(&self, b: impl Into<Vec<u8>>) {
        { let mut t = self.term.lock(); t.scroll_display(Scroll::Bottom); t.selection = None; }
        self.write(b);
    }

    pub fn paste(&self, s: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        // sin ESC dentro: un texto copiado no puede cerrar el pegado y colar órdenes
        if bracketed { self.input(format!("\x1b[200~{}\x1b[201~", s.replace('\x1b', "").replace("\r\n", "\n"))); }
        else { self.input(s.replace("\r\n", "\r").replace('\n', "\r")); }
    }

    pub fn selected(&self) -> Option<String> { self.term.lock().selection_to_string().filter(|s| !s.is_empty()) }
    pub fn mode(&self) -> TermMode { *self.term.lock().mode() }
    pub fn window_size(&self) -> WindowSize {
        let ((c, l), m) = (self.size.get(), self.metrics.get());
        WindowSize { num_lines: l, num_cols: c, cell_width: m.w as u16, cell_height: m.h as u16 }
    }
    /// Carpeta en la que está la shell (para abrir otra pestaña en el mismo sitio)
    pub fn cwd(&self) -> Option<PathBuf> { std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok() }

    /// ¿Hay algo ejecutándose además de la propia shell?
    pub fn busy(&self) -> bool {
        // con una orden propia (-e) la pestaña es ese programa. /proc/PID/children no existe en el kernel de BuzzOS: se miran los padres
        self.program || std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
            e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
                && std::fs::read_to_string(e.path().join("stat")).ok().and_then(|s| parent(&s)) == Some(self.pid)
        })
    }

    fn fit(&self, area: Bounds<Pixels>, m: Metrics) {
        self.metrics.set(m);
        self.area.set(Some(area));
        let cols = ((f32::from(area.size.width) / m.w) as u16).max(4);
        let lines = ((f32::from(area.size.height) / m.h) as u16).max(2);
        if self.size.replace((cols, lines)) != (cols, lines) {
            self.term.lock().resize(Dim(cols as usize, lines as usize));
            let _ = self.tx.send(Msg::Resize(self.window_size()));
        }
    }

    /// Celda de la pantalla visible bajo el ratón (columna, fila desde arriba) y mitad de la celda
    pub fn cell_at(&self, p: Point<Pixels>) -> Option<(usize, usize, Side)> {
        let (a, m, (cols, lines)) = (self.area.get()?, self.metrics.get(), self.size.get());
        let x = (f32::from(p.x - a.origin.x) / m.w).max(0.);
        let y = (f32::from(p.y - a.origin.y) / m.h).max(0.);
        let side = if x.fract() > 0.5 || x >= cols as f32 { Side::Right } else { Side::Left };
        Some(((x as usize).min(cols as usize - 1), (y as usize).min(lines as usize - 1), side))
    }

    pub fn select_start(&self, p: Point<Pixels>, clicks: usize) {
        let Some((c, r, side)) = self.cell_at(p) else { return };
        let ty = match clicks { 2 => SelectionType::Semantic, 3.. => SelectionType::Lines, _ => SelectionType::Simple };
        let mut t = self.term.lock();
        let at = Cell::new(Line(r as i32 - t.grid().display_offset() as i32), Column(c));
        t.selection = Some(Selection::new(ty, at, side));
    }

    pub fn select_to(&self, p: Point<Pixels>) {
        let (Some((c, r, side)), Some(a)) = (self.cell_at(p), self.area.get()) else { return };
        let mut t = self.term.lock();
        // arrastrar por fuera desplaza el historial
        if p.y < a.origin.y { t.scroll_display(Scroll::Delta(1)); } else if p.y > a.origin.y + a.size.height { t.scroll_display(Scroll::Delta(-1)); }
        let at = Cell::new(Line(r as i32 - t.grid().display_offset() as i32), Column(c));
        if let Some(s) = t.selection.as_mut() { s.update(at, side); }
    }

    pub fn select_all(&self) {
        let mut t = self.term.lock();
        let (top, bottom, last) = (t.grid().topmost_line(), t.grid().bottommost_line(), t.grid().last_column());
        let mut s = Selection::new(SelectionType::Simple, Cell::new(top, Column(0)), Side::Left);
        s.update(Cell::new(bottom, last), Side::Right);
        t.selection = Some(s);
    }

    /// Avisa del ratón a la app (formato SGR o el clásico). `code`: 0–2 botones, 32+ movimiento, 64/65 rueda
    pub fn report_mouse(&self, code: u8, p: Point<Pixels>, pressed: bool, m: &gpui::Modifiers) {
        let Some((c, r, _)) = self.cell_at(p) else { return };
        let code = code + if m.shift { 4 } else { 0 } + if m.alt { 8 } else { 0 } + if m.control { 16 } else { 0 };
        if self.mode().contains(TermMode::SGR_MOUSE) {
            self.write(format!("\x1b[<{code};{};{}{}", c + 1, r + 1, if pressed { 'M' } else { 'm' }));
        } else if c < 223 && r < 223 {
            self.write(vec![0x1b, b'[', b'M', 32 + if pressed { code } else { 3 }, 33 + c as u8, 33 + r as u8]);
        }
    }

    /// Rueda: a la app si usa el ratón, flechas en pantalla alternativa (less, man) o historial
    pub fn wheel(&self, lines: f32, p: Point<Pixels>, m: &gpui::Modifiers) {
        let total = self.scroll_rest.get() + lines;
        let n = total.trunc() as i32;
        self.scroll_rest.set(total - n as f32);
        if n == 0 { return; }
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !m.shift {
            for _ in 0..n.abs() { self.report_mouse(if n > 0 { 64 } else { 65 }, p, true, m); }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !m.shift {
            let k: &[u8] = match (n > 0, mode.contains(TermMode::APP_CURSOR)) { (true, true) => b"\x1bOA", (true, false) => b"\x1b[A", (false, true) => b"\x1bOB", (false, false) => b"\x1b[B" };
            self.write(k.repeat(n.unsigned_abs() as usize));
        } else { self.term.lock().scroll_display(Scroll::Delta(n)); }
    }

    /// (historial, desplazamiento actual, líneas visibles)
    pub fn scroll_state(&self) -> (usize, usize, usize) {
        let t = self.term.lock();
        (t.grid().history_size(), t.grid().display_offset(), t.grid().screen_lines())
    }
    pub fn scroll(&self, s: Scroll) { self.term.lock().scroll_display(s); }

    pub fn color(&self, i: usize) -> Rgb {
        let v = self.term.lock().colors()[i].unwrap_or_else(|| { let h = indexed(i); Rgb { r: (h >> 16) as u8, g: (h >> 8) as u8, b: h as u8 } });
        v
    }

    /// Dibuja la pantalla en `area`. `cursor`: 0 oculto, 1 normal, 2 hueco (ventana sin foco)
    pub fn paint(&self, area: Bounds<Pixels>, cursor: u8, window: &mut Window, cx: &mut App) {
        let m = measure(self.metrics.get().font, window);
        self.fit(area, m);
        struct Run { row: usize, col: usize, cells: usize, text: String, fg: u32, flags: Flags }
        let (mut runs, mut backs): (Vec<Run>, Vec<(usize, usize, usize, Hsla)>) = (vec![], vec![]);
        let (cur, cur_color, cur_wide);
        {
            let t = self.term.lock();
            let c = t.renderable_content();
            let off = c.display_offset as i32;
            let pal = |col: Color| -> u32 {
                let i = match col {
                    Color::Spec(r) => return (r.r as u32) << 16 | (r.g as u32) << 8 | r.b as u32,
                    Color::Indexed(i) => i as usize, Color::Named(n) => n as usize,
                };
                c.colors[i].map(|r| (r.r as u32) << 16 | (r.g as u32) << 8 | r.b as u32).unwrap_or_else(|| indexed(i))
            };
            let row = c.cursor.point.line.0 + off;
            cur = (row >= 0 && c.cursor.shape != CursorShape::Hidden).then_some((row as usize, c.cursor.point.column.0, c.cursor.shape));
            cur_color = pal(Color::Named(NamedColor::Cursor));
            cur_wide = t.grid()[c.cursor.point].flags.contains(Flags::WIDE_CHAR);
            let sel = c.selection;
            for ic in c.display_iter {
                let (row, col, cell) = ((ic.point.line.0 + off) as usize, ic.point.column.0, ic.cell);
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
                let w = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let mut fgc = cell.fg;
                // negrita con color normal → versión brillante, como las consolas clásicas
                if cell.flags.contains(Flags::BOLD) { if let Color::Named(n) = fgc { if (n as usize) < 8 { fgc = Color::Indexed(n as u8 + 8); } } }
                let (mut fg, mut bg) = (pal(fgc), pal(cell.bg));
                if cell.flags.contains(Flags::INVERSE) { std::mem::swap(&mut fg, &mut bg); }
                if cell.flags.contains(Flags::DIM) { fg = theme::mix(fg, bg, 0.4); }
                if cell.flags.contains(Flags::HIDDEN) { fg = bg; }
                if sel.is_some_and(|s| s.contains(ic.point)) { bg = theme::mix(bg, 0xffffff, 0.32); }
                if bg != BG {
                    let h: Hsla = rgb(bg).into();
                    match backs.last_mut() { Some(b) if b.0 == row && b.1 + b.2 == col && b.3 == h => b.2 += w, _ => backs.push((row, col, w, h)) }
                }
                let deco = cell.flags & (Flags::BOLD_ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
                if cell.c == ' ' && deco.is_empty() { continue; }
                let extra = cell.zerowidth();
                // los caracteres que no son latinos pueden venir de otra fuente con otro ancho: van solos en su celda
                let alone = w == 2 || extra.is_some() || cell.c as u32 > 0x24f;
                match runs.last_mut() {
                    Some(r) if !alone && r.row == row && r.col + r.cells == col && r.fg == fg && r.flags == deco && r.text.chars().count() == r.cells
                        && r.text.chars().next_back().is_some_and(|c| c as u32 <= 0x24f) => { r.text.push(cell.c); r.cells += 1; }
                    _ => {
                        let mut s = String::from(cell.c);
                        if let Some(z) = extra { s.extend(z); }
                        runs.push(Run { row, col, cells: w, text: s, fg, flags: deco });
                    }
                }
            }
        }
        // bordes en píxeles enteros para que no queden líneas entre fondos contiguos
        let sc = window.scale_factor();
        let snap = |v: f32| px((v * sc).round() / sc);
        let (ox, oy) = (f32::from(area.origin.x), f32::from(area.origin.y));
        let rect = |row: usize, col: usize, n: usize| {
            let (x0, x1) = (snap(ox + col as f32 * m.w), snap(ox + (col + n) as f32 * m.w));
            let (y0, y1) = (snap(oy + row as f32 * m.h), snap(oy + (row + 1) as f32 * m.h));
            Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0))
        };
        for (row, col, n, color) in backs { window.paint_quad(fill(rect(row, col, n), color)); }
        let paint_run = |row: usize, col: usize, text: String, fg: u32, flags: Flags, window: &mut Window, cx: &mut App| {
            let mut font = gpui::font(theme::MONO);
            if flags.contains(Flags::BOLD) { font.weight = gpui::FontWeight::BOLD; }
            if flags.contains(Flags::ITALIC) { font.style = gpui::FontStyle::Italic; }
            let color: Hsla = rgb(fg).into();
            let run = TextRun { len: text.len(), font, color, background_color: None,
                underline: flags.intersects(Flags::ALL_UNDERLINES).then(|| gpui::UnderlineStyle { thickness: px(1.), color: Some(color), wavy: flags.contains(Flags::UNDERCURL) }),
                strikethrough: flags.contains(Flags::STRIKEOUT).then(|| gpui::StrikethroughStyle { thickness: px(1.), color: Some(color) }) };
            let force = (text.chars().count() > 1).then_some(px(m.w));
            let line = window.text_system().shape_line(SharedString::from(text), px(m.font), &[run], force);
            let _ = line.paint(point(px(ox + col as f32 * m.w), snap(oy + row as f32 * m.h)), px(m.h), gpui::TextAlign::Left, None, window, cx);
        };
        let mut under = None;
        for r in runs {
            // el carácter bajo un cursor de bloque se repinta en negro encima
            if let Some((cr, cc, CursorShape::Block)) = cur {
                if r.row == cr && (r.col..r.col + r.cells).contains(&cc) {
                    under = if r.cells == r.text.chars().count() { r.text.chars().nth(cc - r.col).map(String::from) } else { Some(r.text.clone()) };
                }
            }
            paint_run(r.row, r.col, r.text, r.fg, r.flags, window, cx);
        }
        if let (Some((row, col, shape)), 1..) = (cur, cursor) {
            let b = rect(row, col, if cur_wide { 2 } else { 1 });
            let color: Hsla = rgb(cur_color).into();
            if cursor == 2 { window.paint_quad(gpui::outline(b, color, gpui::BorderStyle::Solid)); }
            else {
                match shape {
                    CursorShape::Beam => window.paint_quad(fill(Bounds::new(b.origin, size(px(1.5), b.size.height)), color)),
                    CursorShape::Underline => window.paint_quad(fill(Bounds::new(point(b.origin.x, b.origin.y + b.size.height - px(2.)), size(b.size.width, px(2.))), color)),
                    CursorShape::HollowBlock => window.paint_quad(gpui::outline(b, color, gpui::BorderStyle::Solid)),
                    _ => {
                        window.paint_quad(fill(b, color));
                        if let Some(u) = under { paint_run(row, col, u, BG, Flags::empty(), window, cx); }
                    }
                }
            }
        }
    }
}

/// Proceso padre en una línea de /proc/PID/stat (el nombre va entre paréntesis y puede llevar espacios); None si ya terminó
fn parent(stat: &str) -> Option<u32> {
    let mut f = stat.rsplit_once(')')?.1.split_whitespace();
    if f.next()? == "Z" { return None; }
    f.next()?.parse().ok()
}

pub fn measure(font: f32, window: &Window) -> Metrics {
    let ts = window.text_system();
    let id = ts.resolve_font(&gpui::font(theme::MONO));
    let w = ts.advance(id, px(font), 'm').map(|s| f32::from(s.width)).unwrap_or(font * 0.6);
    Metrics { font, w, h: (font * 1.2).round() }
}

/// Paleta de 256 colores más los nombrados (texto, fondo, cursor…)
fn indexed(i: usize) -> u32 {
    match i {
        0..=15 => ANSI[i],
        16..=231 => {
            let n = i as u32 - 16;
            let l = |v: u32| if v == 0 { 0 } else { 55 + 40 * v };
            l(n / 36) << 16 | l(n / 6 % 6) << 8 | l(n % 6)
        }
        232..=255 => { let v = 8 + 10 * (i as u32 - 232); v << 16 | v << 8 | v }
        257 => BG,
        258 => 0xffffff,
        259..=266 => theme::mix(ANSI[i - 259], BG, 0.35),
        267 => 0xffffff,
        268 => theme::mix(FG, BG, 0.35),
        _ => FG,
    }
}

/// Secuencia que espera un programa para una tecla (xterm); None si no produce nada
pub fn key_bytes(k: &gpui::Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    if m.platform { return None; }
    let n = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let app = mode.contains(TermMode::APP_CURSOR);
    let csi = |c: char| if n > 1 { format!("\x1b[1;{n}{c}") } else if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
    let tilde = |c: u8| if n > 1 { format!("\x1b[{c};{n}~") } else { format!("\x1b[{c}~") };
    let esc = |s: &str| if m.alt { format!("\x1b{s}") } else { s.to_string() };
    let s = match k.key.as_str() {
        "up" => csi('A'), "down" => csi('B'), "right" => csi('C'), "left" => csi('D'), "home" => csi('H'), "end" => csi('F'),
        "insert" => tilde(2), "delete" => tilde(3), "pageup" => tilde(5), "pagedown" => tilde(6),
        "f1" | "f2" | "f3" | "f4" => {
            let c = [b'P', b'Q', b'R', b'S'][(k.key.as_bytes()[1] - b'1') as usize] as char;
            if n > 1 { format!("\x1b[1;{n}{c}") } else { format!("\x1bO{c}") }
        }
        "f5" => tilde(15), "f6" => tilde(17), "f7" => tilde(18), "f8" => tilde(19), "f9" => tilde(20), "f10" => tilde(21), "f11" => tilde(23), "f12" => tilde(24),
        "enter" => esc("\r"), "escape" => esc("\x1b"),
        "backspace" => esc(if m.control { "\x08" } else { "\x7f" }),
        "tab" => if m.shift { "\x1b[Z".into() } else { esc("\t") },
        key if m.control => {
            // AltGr no llega como Ctrl: aquí solo hay combinaciones de control de verdad
            let c = match key {
                "space" => 0u8,
                _ if key.chars().count() == 1 => match key.chars().next()?.to_ascii_lowercase() {
                    c @ 'a'..='z' => c as u8 - b'a' + 1,
                    '@' | '2' => 0, '[' | '3' => 27, '\\' | '4' => 28, ']' | '5' => 29, '^' | '6' => 30, '_' | '-' | '/' | '7' => 31, '8' => 127,
                    _ => return None,
                },
                _ => return None,
            };
            let mut v = if m.alt { vec![27] } else { vec![] };
            v.push(c);
            return Some(v);
        }
        key => {
            let t = k.key_char.clone().filter(|c| !c.is_empty() && !c.chars().any(char::is_control))
                .or_else(|| (m.alt && key.chars().count() == 1).then(|| if m.shift { key.to_uppercase() } else { key.to_string() }))
                .or_else(|| (key == "space").then(|| " ".into()))?;
            esc(&t)
        }
    };
    Some(s.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn k(s: &str, ch: Option<&str>) -> gpui::Keystroke {
        let mut m = gpui::Modifiers::default();
        let mut key = s;
        while let Some((a, b)) = key.split_once('+').filter(|(_, b)| !b.is_empty()) {
            match a { "ctrl" => m.control = true, "alt" => m.alt = true, "shift" => m.shift = true, _ => {} }
            key = b;
        }
        gpui::Keystroke { modifiers: m, key: key.into(), key_char: ch.map(String::from) }
    }

    #[test]
    fn padre() {
        assert_eq!(parent("12 (mi (raro) prog) S 7 12 12 0"), Some(7));
        assert_eq!(parent("12 (x) Z 7 12"), None);
    }

    #[test]
    fn teclas() {
        let b = |s: &str, ch, mode| key_bytes(&k(s, ch), mode).map(|v| String::from_utf8(v).unwrap());
        let n = TermMode::NONE;
        assert_eq!(b("ctrl+c", None, n).as_deref(), Some("\x03"));
        assert_eq!(b("ñ", Some("ñ"), n).as_deref(), Some("ñ"));
        assert_eq!(b("2", Some("@"), n).as_deref(), Some("@")); // AltGr+2 en teclado español
        assert_eq!(b("up", None, n).as_deref(), Some("\x1b[A"));
        assert_eq!(b("up", None, TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
        assert_eq!(b("ctrl+right", None, n).as_deref(), Some("\x1b[1;5C"));
        assert_eq!(b("shift+tab", None, n).as_deref(), Some("\x1b[Z"));
        assert_eq!(b("alt+b", None, n).as_deref(), Some("\x1bb"));
        assert_eq!(b("enter", Some("\n"), n).as_deref(), Some("\r"));
        assert_eq!(b("backspace", None, n).as_deref(), Some("\x7f"));
        assert_eq!(b("dead_acute", None, n), None); // tecla muerta a medias: aún no escribe nada
        assert_eq!(indexed(16), 0); assert_eq!(indexed(231), 0xffffff); assert_eq!(indexed(196), 0xff0000);
    }
}

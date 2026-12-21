//! bedit — editor de texto de terminal de BuzzOS
use crossterm::{
    cursor, event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, queue, style::{self, Color, Stylize}, terminal::{self, ClearType},
};
use std::io::{self, Write};

const TAB: usize = 4;
const HELP: &str = "^S guardar  ^Q salir  ^F buscar  ^G ir a línea  ^K cortar  ^U pegar  ^Z deshacer";

#[derive(Clone, Copy, PartialEq)]
enum Hl { Normal, Number, Str, Comment, Keyword, Match }

struct Editor {
    lines: Vec<Vec<char>>,
    path: Option<String>,
    cx: usize, cy: usize,        // cursor en el texto
    rowoff: usize, coloff: usize,
    rows: usize, cols: usize,
    dirty: bool,
    status: String,
    clipboard: Vec<Vec<char>>,
    undo: Vec<(Vec<Vec<char>>, usize, usize)>,
    last_was_insert: bool,
    search: Option<String>,
    quit_confirm: bool,
    last_cut: bool,
    syntax: Syntax,
}

struct Syntax { keywords: &'static [&'static str], comment: &'static str }

fn syntax_for(path: &Option<String>) -> Syntax {
    let ext = path.as_deref().and_then(|p| p.rsplit_once('.')).map(|(_, e)| e).unwrap_or("");
    match ext {
        "rs" => Syntax { comment: "//", keywords: &["fn", "let", "mut", "if", "else", "match", "for", "while", "loop", "return", "struct", "enum", "impl", "use", "mod", "pub", "const", "static", "trait", "where", "self", "Self", "true", "false", "as", "in", "break", "continue", "unsafe", "move", "ref", "type", "crate", "super", "dyn", "async", "await"] },
        "c" | "h" | "cpp" | "hpp" => Syntax { comment: "//", keywords: &["int", "char", "void", "if", "else", "for", "while", "return", "struct", "typedef", "static", "const", "unsigned", "long", "switch", "case", "break", "continue", "include", "define", "sizeof", "enum", "union", "double", "float"] },
        "py" => Syntax { comment: "#", keywords: &["def", "class", "if", "elif", "else", "for", "while", "return", "import", "from", "as", "with", "try", "except", "finally", "None", "True", "False", "and", "or", "not", "in", "is", "lambda", "yield", "pass", "break", "continue"] },
        "sh" | "bash" | "conf" | "toml" | "" => Syntax { comment: "#", keywords: &["if", "then", "else", "elif", "fi", "for", "do", "done", "while", "case", "esac", "function", "return", "export", "local", "in", "true", "false"] },
        _ => Syntax { comment: "", keywords: &[] },
    }
}

impl Editor {
    fn open(path: Option<String>) -> io::Result<Self> {
        let lines = match &path {
            Some(p) if std::path::Path::new(p).exists() => {
                let s = std::fs::read_to_string(p)?;
                let mut v: Vec<Vec<char>> = s.split('\n').map(|l| l.trim_end_matches('\r').chars().collect()).collect();
                if v.len() > 1 && v.last().map(|l| l.is_empty()).unwrap_or(false) { v.pop(); }
                v
            }
            _ => vec![vec![]],
        };
        let (c, r) = term_size();
        let syntax = syntax_for(&path);
        Ok(Editor { lines, path, cx: 0, cy: 0, rowoff: 0, coloff: 0, rows: r - 2, cols: c,
            dirty: false, status: HELP.into(), clipboard: vec![], undo: vec![], last_was_insert: false,
            search: None, quit_confirm: false, last_cut: false, syntax })
    }

    fn gutter(&self) -> usize { self.lines.len().to_string().len().max(3) + 1 }

    fn render_x(&self) -> usize {
        self.lines[self.cy][..self.cx].iter().fold(0, |rx, &c| if c == '\t' { rx + TAB - rx % TAB } else { rx + 1 })
    }

    fn scroll(&mut self) {
        let rx = self.render_x();
        let width = self.cols - self.gutter();
        if self.cy < self.rowoff { self.rowoff = self.cy; }
        if self.cy >= self.rowoff + self.rows { self.rowoff = self.cy + 1 - self.rows; }
        if rx < self.coloff { self.coloff = rx; }
        if rx >= self.coloff + width { self.coloff = rx + 1 - width; }
    }

    fn highlight(&self, line: &[char]) -> Vec<Hl> {
        let mut hl = vec![Hl::Normal; line.len()];
        let cm: Vec<char> = self.syntax.comment.chars().collect();
        let mut i = 0;
        let mut in_str: Option<char> = None;
        let is_sep = |c: char| c.is_whitespace() || ",.()+-/*=~%<>[]{};:&|!".contains(c);
        let mut prev_sep = true;
        while i < line.len() {
            let c = line[i];
            if let Some(q) = in_str {
                hl[i] = Hl::Str;
                if c == '\\' && i + 1 < line.len() { hl[i + 1] = Hl::Str; i += 2; continue; }
                if c == q { in_str = None; }
                i += 1; prev_sep = true; continue;
            }
            if !cm.is_empty() && line[i..].starts_with(&cm) { for h in &mut hl[i..] { *h = Hl::Comment; } break; }
            if c == '"' || c == '\'' && self.syntax.comment != "//" || c == '\'' && i + 2 < line.len() && line[i + 2] == '\'' {
                in_str = Some(c); hl[i] = Hl::Str; i += 1; continue;
            }
            if c.is_ascii_digit() && (prev_sep || (i > 0 && hl[i - 1] == Hl::Number)) { hl[i] = Hl::Number; i += 1; prev_sep = false; continue; }
            if prev_sep {
                for kw in self.syntax.keywords {
                    let k: Vec<char> = kw.chars().collect();
                    if line[i..].starts_with(&k) && line.get(i + k.len()).map(|&c| is_sep(c)).unwrap_or(true) {
                        for h in &mut hl[i..i + k.len()] { *h = Hl::Keyword; }
                        i += k.len();
                        break;
                    }
                }
                if i < line.len() && hl[i] == Hl::Keyword { prev_sep = false; continue; }
            }
            prev_sep = is_sep(line.get(i).copied().unwrap_or(' '));
            i += 1;
        }
        if let Some(q) = &self.search {
            let q: Vec<char> = q.chars().collect();
            if !q.is_empty() {
                let mut j = 0;
                while j + q.len() <= line.len() {
                    if line[j..j + q.len()] == q[..] { for h in &mut hl[j..j + q.len()] { *h = Hl::Match; } j += q.len(); } else { j += 1; }
                }
            }
        }
        hl
    }

    fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.scroll();
        queue!(out, cursor::Hide, cursor::MoveTo(0, 0))?;
        let g = self.gutter();
        let width = self.cols - g;
        for y in 0..self.rows {
            let fy = y + self.rowoff;
            queue!(out, terminal::Clear(ClearType::CurrentLine))?;
            if fy < self.lines.len() {
                let num = format!("{:>w$} ", fy + 1, w = g - 1);
                queue!(out, style::PrintStyledContent(if fy == self.cy { num.yellow() } else { num.dark_grey() }))?;
                let line = &self.lines[fy];
                let hl = self.highlight(line);
                let mut rx = 0;
                let mut cur = Hl::Normal;
                for (c, h) in line.iter().zip(hl) {
                    let (s, w) = if *c == '\t' { (" ".repeat(TAB - rx % TAB), TAB - rx % TAB) } else { (c.to_string(), 1) };
                    if rx + w > self.coloff && rx < self.coloff + width {
                        if h != cur {
                            cur = h;
                            let color = match h { Hl::Normal => Color::Reset, Hl::Number => Color::Magenta, Hl::Str => Color::Green,
                                Hl::Comment => Color::DarkGrey, Hl::Keyword => Color::Yellow, Hl::Match => Color::Black };
                            queue!(out, style::SetForegroundColor(color),
                                style::SetBackgroundColor(if h == Hl::Match { Color::Yellow } else { Color::Reset }))?;
                        }
                        queue!(out, style::Print(s))?;
                    }
                    rx += w;
                }
                queue!(out, style::ResetColor)?;
            } else if self.lines.len() == 1 && self.lines[0].is_empty() && y == self.rows / 3 {
                let w = "bedit — editor de BuzzOS";
                queue!(out, style::Print(format!("{:^width$}", w, width = self.cols).yellow()))?;
            } else {
                queue!(out, style::Print("~".dark_blue()))?;
            }
            queue!(out, style::Print("\r\n"))?;
        }
        // barra de estado
        let name = self.path.clone().unwrap_or("[sin nombre]".into());
        let left = format!(" {name}{} — {} líneas", if self.dirty { " [modificado]" } else { "" }, self.lines.len());
        let right = format!("{}:{} ", self.cy + 1, self.cx + 1);
        let pad = self.cols.saturating_sub(left.chars().count() + right.len());
        queue!(out, style::PrintStyledContent(format!("{left}{}{right}", " ".repeat(pad)).black().on_yellow()), style::Print("\r\n"),
            terminal::Clear(ClearType::CurrentLine), style::Print(self.status.chars().take(self.cols).collect::<String>()))?;
        let cx = self.render_x() - self.coloff + g;
        queue!(out, cursor::MoveTo(cx as u16, (self.cy - self.rowoff) as u16), cursor::Show)?;
        out.flush()
    }

    fn snapshot(&mut self, insert: bool) {
        if insert && self.last_was_insert { return; }
        self.last_was_insert = insert;
        self.undo.push((self.lines.clone(), self.cx, self.cy));
        if self.undo.len() > 200 { self.undo.remove(0); }
    }

    fn insert(&mut self, c: char) {
        self.snapshot(c != '\n' && !c.is_whitespace());
        if c == '\n' {
            let rest = self.lines[self.cy].split_off(self.cx);
            // autoindentación
            let indent: Vec<char> = self.lines[self.cy].iter().take_while(|c| c.is_whitespace()).copied().collect();
            let n = indent.len();
            let mut nl = indent;
            nl.extend(rest);
            self.lines.insert(self.cy + 1, nl);
            self.cy += 1;
            self.cx = n;
        } else {
            self.lines[self.cy].insert(self.cx, c);
            self.cx += 1;
        }
        self.dirty = true;
    }

    fn backspace(&mut self) {
        if self.cx == 0 && self.cy == 0 { return; }
        self.snapshot(false);
        if self.cx > 0 { self.cx -= 1; self.lines[self.cy].remove(self.cx); }
        else {
            let line = self.lines.remove(self.cy);
            self.cy -= 1;
            self.cx = self.lines[self.cy].len();
            self.lines[self.cy].extend(line);
        }
        self.dirty = true;
    }

    fn delete(&mut self) {
        if self.cx < self.lines[self.cy].len() || self.cy + 1 < self.lines.len() {
            if self.cx < self.lines[self.cy].len() { self.snapshot(false); self.lines[self.cy].remove(self.cx); self.dirty = true; }
            else { self.cy += 1; self.cx = 0; self.backspace(); }
        }
    }

    fn save(&mut self) -> io::Result<()> {
        if self.path.is_none() {
            match self.prompt("Guardar como: ")? { Some(p) if !p.is_empty() => { self.path = Some(p); self.syntax = syntax_for(&self.path); } _ => { self.status = "guardado cancelado".into(); return Ok(()); } }
        }
        let p = self.path.clone().unwrap();
        let mut s: String = self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n");
        s.push('\n');
        // escritura atómica: archivo temporal + rename
        let tmp = format!("{p}.bedit~");
        match std::fs::write(&tmp, &s).and_then(|_| {
            if let Ok(m) = std::fs::metadata(&p) { std::fs::set_permissions(&tmp, m.permissions())?; }
            std::fs::rename(&tmp, &p)
        }) {
            Ok(()) => { self.dirty = false; self.status = format!("{} bytes escritos en {p}", s.len()); }
            Err(e) => { let _ = std::fs::remove_file(&tmp); self.status = format!("error al guardar: {e}"); }
        }
        Ok(())
    }

    fn prompt(&mut self, label: &str) -> io::Result<Option<String>> {
        let mut input = String::new();
        let mut out = io::stdout();
        loop {
            self.status = format!("{label}{input}");
            self.draw(&mut out)?;
            execute!(out, cursor::MoveTo((label.chars().count() + input.chars().count()) as u16, self.rows as u16 + 1))?;
            if let Event::Key(KeyEvent { code, kind: KeyEventKind::Press, .. }) = event::read()? {
                match code {
                    KeyCode::Enter => { self.status = HELP.into(); return Ok(Some(input)); }
                    KeyCode::Esc => { self.status = HELP.into(); return Ok(None); }
                    KeyCode::Backspace => { input.pop(); }
                    KeyCode::Char(c) => input.push(c),
                    _ => {}
                }
            }
        }
    }

    fn find(&mut self) -> io::Result<()> {
        let Some(q) = self.prompt("Buscar (Enter = siguiente): ")? else { self.search = None; return Ok(()); };
        let q = if q.is_empty() { self.search.clone().unwrap_or_default() } else { q };
        if q.is_empty() { return Ok(()); }
        self.search = Some(q.clone());
        let qc: Vec<char> = q.chars().collect();
        let n = self.lines.len();
        for off in 0..=n {
            let y = (self.cy + off) % n;
            let start = if off == 0 { self.cx + 1 } else { 0 };
            let line = &self.lines[y];
            if let Some(x) = (start..line.len().saturating_sub(qc.len() - 1)).find(|&x| line[x..].starts_with(&qc)) {
                self.cy = y; self.cx = x;
                self.status = format!("encontrado en {}:{}", y + 1, x + 1);
                return Ok(());
            }
        }
        self.status = format!("'{q}' no encontrado");
        Ok(())
    }

    fn handle(&mut self, k: KeyEvent) -> io::Result<bool> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if !(ctrl && k.code == KeyCode::Char('q')) { self.quit_confirm = false; }
        match k.code {
            KeyCode::Char('q') if ctrl => {
                if self.dirty && !self.quit_confirm { self.quit_confirm = true; self.status = "¡Cambios sin guardar! ^Q otra vez para salir sin guardar".into(); }
                else { return Ok(false); }
            }
            KeyCode::Char('s') if ctrl => self.save()?,
            KeyCode::Char('f') if ctrl => self.find()?,
            KeyCode::Char('g') if ctrl => {
                if let Some(n) = self.prompt("Ir a línea: ")?.and_then(|s| s.trim().parse::<usize>().ok()) {
                    self.cy = n.clamp(1, self.lines.len()) - 1; self.cx = 0;
                }
            }
            KeyCode::Char('k') if ctrl => {
                self.snapshot(false);
                let l = if self.lines.len() > 1 { self.lines.remove(self.cy) } else { std::mem::take(&mut self.lines[0]) };
                if !self.last_cut { self.clipboard.clear(); }
                self.clipboard.push(l);
                self.cy = self.cy.min(self.lines.len() - 1); self.cx = 0; self.dirty = true;
                self.status = format!("{} línea(s) en el portapapeles", self.clipboard.len());
            }
            KeyCode::Char('u') if ctrl => {
                self.snapshot(false);
                for (i, l) in self.clipboard.clone().into_iter().enumerate() { self.lines.insert(self.cy + i, l); }
                self.dirty = true;
            }
            KeyCode::Char('z') if ctrl => match self.undo.pop() {
                Some((l, x, y)) => { self.lines = l; self.cx = x; self.cy = y; self.dirty = true; self.last_was_insert = false; }
                None => self.status = "nada que deshacer".into(),
            },
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Tab => self.insert('\t'),
            KeyCode::Enter => self.insert('\n'),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => if self.cx > 0 { self.cx -= 1 } else if self.cy > 0 { self.cy -= 1; self.cx = self.lines[self.cy].len() },
            KeyCode::Right => if self.cx < self.lines[self.cy].len() { self.cx += 1 } else if self.cy + 1 < self.lines.len() { self.cy += 1; self.cx = 0 },
            KeyCode::Up => self.cy = self.cy.saturating_sub(1),
            KeyCode::Down => if self.cy + 1 < self.lines.len() { self.cy += 1 },
            KeyCode::Home => self.cx = 0,
            KeyCode::End => self.cx = self.lines[self.cy].len(),
            KeyCode::PageUp => self.cy = self.cy.saturating_sub(self.rows),
            KeyCode::PageDown => self.cy = (self.cy + self.rows).min(self.lines.len() - 1),
            KeyCode::Esc => self.search = None,
            _ => {}
        }
        if !matches!(k.code, KeyCode::Char(_)) || ctrl { self.last_was_insert = false; }
        self.last_cut = ctrl && k.code == KeyCode::Char('k');
        self.cx = self.cx.min(self.lines[self.cy].len());
        Ok(true)
    }
}

/// Si el terminal informa 0x0 (consola serie, pty recién creado) fija 80x24 como haría `stty`
fn fix_zero_size() {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && (ws.ws_row == 0 || ws.ws_col == 0) {
            ws.ws_row = 24;
            ws.ws_col = 80;
            libc::ioctl(1, libc::TIOCSWINSZ, &ws);
        }
    }
}

/// Tamaño del terminal; consolas serie y ptys nuevos pueden informar 0x0
fn term_size() -> (usize, usize) {
    let (c, r) = terminal::size().unwrap_or((80, 24));
    let c = if c < 20 { 80 } else { c as usize };
    let r = if r < 5 { 24 } else { r as usize };
    (c, r)
}

fn main() -> io::Result<()> {
    let path = std::env::args().nth(1);
    if matches!(path.as_deref(), Some("-h" | "--help")) {
        println!("uso: bedit [archivo]\n{HELP}");
        return Ok(());
    }
    fix_zero_size();
    let mut ed = Editor::open(path)?;
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen)?;
    let res = (|| -> io::Result<()> {
        loop {
            ed.draw(&mut out)?;
            let ev = event::read()?;
            match ev {
                Event::Key(k) if k.kind == KeyEventKind::Press => if !ed.handle(k)? { return Ok(()); },
                Event::Resize(..) => { let (c, r) = term_size(); ed.cols = c; ed.rows = r - 2; }
                _ => {}
            }
        }
    })();
    execute!(out, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    res
}

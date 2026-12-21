//! Núcleo del editor de texto: líneas, cursor, selección, deshacer, buscar y lectura/escritura de archivos. Sin interfaz, para poder probarlo.
use std::{fs, io::Write, path::Path, time::SystemTime};
use unicode_width::UnicodeWidthChar;

pub const TAB: usize = 4;
pub const MAX_FILE: u64 = 64 << 20;

/// Posición: línea y byte dentro de ella
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos { pub l: usize, pub c: usize }
pub fn pos(l: usize, c: usize) -> Pos { Pos { l, c } }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Enc { Utf8, Utf8Bom, Utf16Le, Utf16Be, Latin1 }
impl Enc { pub fn name(self) -> &'static str { match self { Enc::Utf8 => "UTF-8", Enc::Utf8Bom => "UTF-8 con BOM", Enc::Utf16Le => "UTF-16 LE", Enc::Utf16Be => "UTF-16 BE", Enc::Latin1 => "ISO-8859-1" } } }

#[derive(Clone)]
struct Edit { at: Pos, del: String, ins: String, cur: Pos, anchor: Pos, typing: bool }

pub struct Buf {
    pub lines: Vec<String>, pub cur: Pos, pub anchor: Pos, pub enc: Enc, pub crlf: bool,
    undo: Vec<Edit>, redo: Vec<Edit>, saved: Option<usize>, goal: Option<usize>,
}
impl Default for Buf { fn default() -> Self { Buf { lines: vec![String::new()], cur: Pos::default(), anchor: Pos::default(), enc: Enc::Utf8, crlf: false, undo: vec![], redo: vec![], saved: Some(0), goal: None } } }

/// Columnas que ocupa un carácter que empieza en la columna `col`
pub fn cw(ch: char, col: usize) -> usize { if ch == '\t' { TAB - col % TAB } else { ch.width().unwrap_or(1) } }
pub fn col_of(s: &str, byte: usize) -> usize { let mut col = 0; for (i, ch) in s.char_indices() { if i >= byte { break; } col += cw(ch, col); } col }
/// Byte del carácter más cercano a una columna
pub fn byte_at(s: &str, col: usize) -> usize {
    let mut c = 0;
    for (i, ch) in s.char_indices() { let w = cw(ch, c); if c + w > col { return if (col - c) * 2 > w { i + ch.len_utf8() } else { i }; } c += w; }
    s.len()
}
/// Filas en que se parte una línea al ajustarla al ancho (por palabras si se puede)
pub fn wrap(s: &str, cols: usize) -> Vec<(usize, usize)> {
    if cols == 0 || s.len() <= cols && !s.contains('\t') { return vec![(0, s.len())]; }
    let (mut out, mut start, mut col, mut brk) = (vec![], 0, 0, 0);
    for (i, ch) in s.char_indices() {
        let w = cw(ch, col);
        if col + w > cols && i > start && ch != ' ' {
            let cut = if brk > start { brk } else { i };
            out.push((start, cut)); start = cut; brk = cut;
            col = 0; for c in s[cut..i].chars() { col += cw(c, col); }
        }
        col += cw(ch, col);
        if ch == ' ' || ch == '\t' || ch == '-' { brk = i + ch.len_utf8(); }
    }
    out.push((start, s.len()));
    out
}
fn class(c: char) -> u8 { if c.is_whitespace() { 0 } else if c.is_alphanumeric() || c == '_' { 1 } else { 2 } }

impl Buf {
    pub fn dirty(&self) -> bool { self.saved != Some(self.undo.len()) }
    pub fn mark_saved(&mut self) { self.saved = Some(self.undo.len()); if let Some(e) = self.undo.last_mut() { e.typing = false; } }
    pub fn sel(&self) -> Option<(Pos, Pos)> { (self.cur != self.anchor).then(|| (self.cur.min(self.anchor), self.cur.max(self.anchor))) }
    pub fn end(&self) -> Pos { let l = self.lines.len() - 1; pos(l, self.lines[l].len()) }
    pub fn chars(&self) -> usize { self.lines.iter().map(|l| l.chars().count()).sum::<usize>() + self.lines.len() - 1 }

    pub fn text(&self, a: Pos, b: Pos) -> String {
        if a.l == b.l { return self.lines[a.l][a.c..b.c].to_string(); }
        let mut s = self.lines[a.l][a.c..].to_string();
        for l in &self.lines[a.l + 1..b.l] { s.push('\n'); s.push_str(l); }
        s.push('\n'); s.push_str(&self.lines[b.l][..b.c]);
        s
    }
    pub fn selected(&self) -> Option<String> { self.sel().map(|(a, b)| self.text(a, b)) }
    pub fn all(&self) -> String { self.lines.join("\n") }

    /// Cambia [a, b) por `t` sin anotarlo; devuelve dónde acaba lo puesto
    fn raw(&mut self, a: Pos, b: Pos, t: &str) -> Pos {
        let tail = self.lines[b.l][b.c..].to_string();
        let mut new: Vec<String> = t.split('\n').map(String::from).collect();
        let n = new.len();
        new[0].insert_str(0, &self.lines[a.l][..a.c]);
        let end = pos(a.l + n - 1, new[n - 1].len());
        new[n - 1].push_str(&tail);
        self.lines.splice(a.l..=b.l, new);
        end
    }
    fn edit(&mut self, a: Pos, b: Pos, t: &str, typing: bool) {
        let del = self.text(a, b);
        if del.is_empty() && t.is_empty() { return; }
        let (cur, anchor) = (self.cur, self.anchor);
        let end = self.raw(a, b, t);
        self.redo.clear();
        if self.saved.is_some_and(|s| s > self.undo.len()) { self.saved = None; }
        // lo que se escribe seguido se deshace por palabras, no letra a letra
        let len = self.undo.len();
        let joined = typing && del.is_empty() && self.saved != Some(len) && self.undo.last_mut().is_some_and(|e| {
            let ok = e.typing && e.del.is_empty() && !e.ins.contains('\n') && e.at.l == a.l && e.at.c + e.ins.len() == a.c && !(t.starts_with(' ') && !e.ins.ends_with(' '));
            if ok { e.ins.push_str(t); } ok
        });
        if !joined { self.undo.push(Edit { at: a, del, ins: t.to_string(), cur, anchor, typing }); }
        self.cur = end; self.anchor = end; self.goal = None;
    }
    pub fn insert(&mut self, t: &str, typing: bool) {
        let t = t.replace("\r\n", "\n").replace('\r', "\n");
        let (a, b) = self.sel().unwrap_or((self.cur, self.cur));
        self.edit(a, b, &t, typing);
    }
    /// Intro conservando la sangría
    pub fn newline(&mut self) {
        let a = self.sel().map_or(self.cur, |s| s.0);
        let ind: String = self.lines[a.l][..a.c].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        self.insert(&format!("\n{ind}"), false);
    }
    fn swap(&mut self, e: &Edit, back: bool) {
        let (out, inn) = if back { (&e.ins, &e.del) } else { (&e.del, &e.ins) };
        let n = out.matches('\n').count();
        let end = if n == 0 { pos(e.at.l, e.at.c + out.len()) } else { pos(e.at.l + n, out.len() - out.rfind('\n').unwrap() - 1) };
        let to = self.raw(e.at, end, inn);
        if back { self.cur = e.cur; self.anchor = e.anchor; } else { self.cur = to; self.anchor = to; }
        self.goal = None;
    }
    pub fn undo(&mut self) -> bool { let Some(e) = self.undo.pop() else { return false }; self.swap(&e, true); self.redo.push(e); true }
    pub fn redo(&mut self) -> bool { let Some(mut e) = self.redo.pop() else { return false }; self.swap(&e, false); e.typing = false; self.undo.push(e); true }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }

    pub fn prev(&self, p: Pos) -> Pos {
        if p.c == 0 { return if p.l == 0 { p } else { pos(p.l - 1, self.lines[p.l - 1].len()) }; }
        // los acentos combinados van con su letra
        let mut c = p.c;
        for (i, ch) in self.lines[p.l][..p.c].char_indices().rev() { c = i; if cw(ch, 0) > 0 { break; } }
        pos(p.l, c)
    }
    pub fn next(&self, p: Pos) -> Pos {
        let s = &self.lines[p.l];
        if p.c >= s.len() { return if p.l + 1 < self.lines.len() { pos(p.l + 1, 0) } else { p }; }
        let mut it = s[p.c..].char_indices(); it.next();
        pos(p.l, it.find(|(_, ch)| cw(*ch, 0) > 0).map_or(s.len(), |(i, _)| p.c + i))
    }
    pub fn word(&self, p: Pos, fwd: bool) -> Pos {
        let s = &self.lines[p.l];
        if fwd {
            if p.c >= s.len() { return self.next(p); }
            let k = class(s[p.c..].chars().next().unwrap());
            let mut it = s[p.c..].char_indices().skip_while(|(_, c)| class(*c) == k && k != 0).skip_while(|(_, c)| c.is_whitespace());
            pos(p.l, it.next().map_or(s.len(), |(i, _)| p.c + i))
        } else {
            if p.c == 0 { return self.prev(p); }
            let t = s[..p.c].trim_end();
            let Some(last) = t.chars().last() else { return pos(p.l, 0) };
            let k = class(last);
            pos(p.l, t.char_indices().rev().take_while(|(_, c)| class(*c) == k).last().map_or(0, |(i, _)| i))
        }
    }
    pub fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let s = &self.lines[p.l];
        let Some(k) = s[p.c..].chars().next().or_else(|| s[..p.c].chars().last()).map(class) else { return (p, p) };
        let a = s[..p.c].char_indices().rev().take_while(|(_, c)| class(*c) == k).last().map_or(p.c, |(i, _)| i);
        let b = s[p.c..].char_indices().find(|(_, c)| class(*c) != k).map_or(s.len(), |(i, _)| p.c + i);
        (pos(p.l, a), pos(p.l, b))
    }
    pub fn go(&mut self, p: Pos, keep: bool) { self.cur = p; if !keep { self.anchor = p; } self.goal = None; if let Some(e) = self.undo.last_mut() { e.typing = false; } }
    pub fn erase(&mut self, fwd: bool, word: bool) {
        let (a, b) = self.sel().unwrap_or_else(|| {
            let to = if word { self.word(self.cur, fwd) } else if fwd { self.next(self.cur) } else { self.prev(self.cur) };
            (to.min(self.cur), to.max(self.cur))
        });
        self.edit(a, b, "", false);
    }
    /// Sangra o quita sangría a las líneas seleccionadas
    pub fn indent(&mut self, out: bool) {
        let (a, b) = self.sel().unwrap_or((self.cur, self.cur));
        let last = if b.l > a.l && b.c == 0 { b.l - 1 } else { b.l };
        let new: Vec<String> = self.lines[a.l..=last].iter().map(|l| if out { l.strip_prefix('\t').map(String::from).unwrap_or_else(|| l[l.bytes().take(TAB).take_while(|c| *c == b' ').count()..].to_string()) } else if l.is_empty() { String::new() } else { format!("\t{l}") }).collect();
        let (s, e, t) = (pos(a.l, 0), pos(last, self.lines[last].len()), new.join("\n"));
        if t == self.text(s, e) { return; }
        self.edit(s, e, &t, false);
        self.anchor = s;
    }

    /// Sube o baja `n` filas de pantalla (con líneas ajustadas a `cols` columnas; 0: sin ajuste)
    pub fn vertical(&mut self, n: isize, cols: usize, keep: bool) {
        let rows = wrap(&self.lines[self.cur.l], cols);
        let mut r = row_of(&rows, self.cur.c);
        let goal = self.goal.unwrap_or_else(|| col_of(&self.lines[self.cur.l][rows[r].0..], self.cur.c - rows[r].0));
        let (mut l, mut rows) = (self.cur.l, rows);
        let mut out = None;
        for _ in 0..n.unsigned_abs() {
            if n > 0 { if r + 1 < rows.len() { r += 1; } else if l + 1 < self.lines.len() { l += 1; rows = wrap(&self.lines[l], cols); r = 0; } else { out = Some(self.end()); break; } }
            else if r > 0 { r -= 1; } else if l > 0 { l -= 1; rows = wrap(&self.lines[l], cols); r = rows.len() - 1; } else { out = Some(pos(0, 0)); break; }
        }
        let p = out.unwrap_or_else(|| pos(l, at_col(&self.lines[l], &rows, r, goal)));
        self.go(p, keep);
        self.goal = Some(goal);
    }

    fn match_at(line: &str, at: usize, q: &[char], case: bool) -> Option<usize> {
        let mut it = line[at..].char_indices();
        for c in q { let (_, x) = it.next()?; if x != *c && (case || !x.to_lowercase().eq(c.to_lowercase())) { return None; } }
        Some(it.next().map_or(line.len(), |(i, _)| at + i))
    }
    /// Coincidencias de una línea
    pub fn matches(line: &str, q: &str, case: bool) -> Vec<(usize, usize)> {
        let q: Vec<char> = q.chars().collect();
        let (mut v, mut from) = (vec![], 0);
        if q.is_empty() { return v; }
        for (i, _) in line.char_indices() { if i >= from { if let Some(e) = Self::match_at(line, i, &q, case) { v.push((i, e)); from = e; } } }
        v
    }
    /// Selecciona la siguiente (o anterior) coincidencia dando la vuelta al llegar al final
    pub fn find(&mut self, q: &str, case: bool, fwd: bool) -> bool {
        if q.is_empty() { return false; }
        let (a, b) = self.sel().unwrap_or((self.cur, self.cur));
        let n = self.lines.len();
        for k in 0..=n {
            let l = if fwd { (b.l + k) % n } else { (a.l + n - k % n) % n };
            let m = Self::matches(&self.lines[l], q, case);
            let hit = if fwd { m.into_iter().find(|x| k != 0 || x.0 >= b.c) } else { m.into_iter().rev().find(|x| k != 0 || x.1 <= a.c) };
            if let Some((s, e)) = hit { self.go(pos(l, e), false); self.anchor = pos(l, s); return true; }
        }
        false
    }
    /// Sustituye la selección si es una coincidencia y pasa a la siguiente
    pub fn replace_one(&mut self, q: &str, with: &str, case: bool) -> bool {
        let is = self.sel().is_some_and(|(a, b)| a.l == b.l && Self::matches(&self.lines[a.l][a.c..b.c], q, case) == [(0, b.c - a.c)]);
        if is { self.insert(with, false); }
        self.find(q, case, true) || is
    }
    /// Sustituye todas de una vez (se deshace de una vez)
    pub fn replace_all(&mut self, q: &str, with: &str, case: bool) -> usize {
        let mut n = 0;
        let new: Vec<String> = self.lines.iter().map(|l| {
            let m = Self::matches(l, q, case);
            if m.is_empty() { return l.clone(); }
            n += m.len();
            let (mut o, mut p) = (String::new(), 0);
            for (a, b) in m { o.push_str(&l[p..a]); o.push_str(with); p = b; }
            o + &l[p..]
        }).collect();
        if n > 0 { let keep = self.cur.l; let e = self.end(); self.edit(pos(0, 0), e, &new.join("\n"), false); let l = keep.min(self.lines.len() - 1); self.go(pos(l, 0), false); }
        n
    }

    pub fn decode(d: &[u8]) -> Result<Buf, String> {
        let u16s = |le: bool| String::from_utf16_lossy(&d[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect::<Vec<_>>());
        let (t, enc) = match d {
            [0xEF, 0xBB, 0xBF, r @ ..] => (String::from_utf8_lossy(r).into_owned(), Enc::Utf8Bom),
            [0xFF, 0xFE, ..] => (u16s(true), Enc::Utf16Le), [0xFE, 0xFF, ..] => (u16s(false), Enc::Utf16Be),
            _ if d.contains(&0) => return Err("no es un archivo de texto".into()),
            _ => match std::str::from_utf8(d) { Ok(s) => (s.to_string(), Enc::Utf8), Err(_) => (d.iter().map(|b| *b as char).collect(), Enc::Latin1) },
        };
        // solo se da por CRLF si lo son todas: si hay mezcla, los retornos se conservan tal cual
        let (lf, crlf) = (t.matches('\n').count(), t.matches("\r\n").count());
        let win = crlf > 0 && lf == crlf;
        let t = if win { t.replace("\r\n", "\n") } else { t };
        Ok(Buf { lines: t.split('\n').map(String::from).collect(), enc, crlf: win, ..Default::default() })
    }
    pub fn encode(&mut self) -> Vec<u8> {
        let t = self.lines.join(if self.crlf { "\r\n" } else { "\n" });
        // un carácter que no cabe en ISO-8859-1: se pasa a UTF-8 en vez de perderlo
        if self.enc == Enc::Latin1 && t.chars().any(|c| c as u32 > 255) { self.enc = Enc::Utf8; }
        match self.enc {
            Enc::Utf8 => t.into_bytes(),
            Enc::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], t.as_bytes()].concat(),
            Enc::Utf16Le => [0xFEFFu16].into_iter().chain(t.encode_utf16()).flat_map(|u| u.to_le_bytes()).collect(),
            Enc::Utf16Be => [0xFEFFu16].into_iter().chain(t.encode_utf16()).flat_map(|u| u.to_be_bytes()).collect(),
            Enc::Latin1 => t.chars().map(|c| c as u32 as u8).collect(),
        }
    }
}

/// Fila que contiene un byte; y byte de una fila para una columna (sin pasar a la fila siguiente)
pub fn row_of(rows: &[(usize, usize)], c: usize) -> usize { rows.iter().rposition(|r| c >= r.0).unwrap_or(0) }
pub fn at_col(line: &str, rows: &[(usize, usize)], r: usize, col: usize) -> usize {
    let (a, b) = rows[r];
    let c = a + byte_at(&line[a..b], col);
    if c == b && r + 1 < rows.len() && b > a { a + line[a..b].char_indices().last().map_or(0, |(i, _)| i) } else { c }
}

pub fn why(e: &std::io::Error) -> String {
    match e.kind() { std::io::ErrorKind::PermissionDenied => "no tienes permiso".into(), std::io::ErrorKind::NotFound => "no existe".into(), std::io::ErrorKind::StorageFull => "no queda espacio en el disco".into(), std::io::ErrorKind::ReadOnlyFilesystem => "el disco es de solo lectura".into(), _ => e.to_string() }
}
pub fn mtime(p: &Path) -> Option<SystemTime> { fs::metadata(p).ok()?.modified().ok() }

pub fn load(p: &Path) -> Result<Buf, String> {
    let m = fs::metadata(p).map_err(|e| why(&e))?;
    if m.is_dir() { return Err("es una carpeta".into()); }
    if !m.is_file() { return Err("no es un archivo normal".into()); }
    if m.len() > MAX_FILE { return Err(format!("es demasiado grande ({})", crate::human(m.len()))); }
    Buf::decode(&fs::read(p).map_err(|e| why(&e))?)
}

/// Guarda sin arriesgar el original: se escribe aparte y se cambia de golpe. Si eso cambiaría dueño o enlaces, se escribe encima
pub fn save(p: &Path, data: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let p = &p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let old = fs::metadata(p).ok();
    if old.as_ref().is_some_and(|m| !m.is_file()) { return Err("no es un archivo normal".into()); }
    // sin permiso para escribirlo no se sustituye, aunque la carpeta lo permita
    if old.is_some() { fs::OpenOptions::new().write(true).open(p).map_err(|e| why(&e))?; }
    let me = fs::metadata("/proc/self").map(|m| (m.uid(), m.gid())).ok();
    if old.as_ref().is_none_or(|m| m.nlink() == 1 && Some((m.uid(), m.gid())) == me) {
        let tmp = p.with_file_name(format!(".{}.buzz-{}", p.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
        let r = (|| {
            let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
            f.write_all(data)?;
            if let Some(m) = &old { f.set_permissions(m.permissions()).or_else(|e| if e.raw_os_error() == Some(1) { Ok(()) } else { Err(e) })?; }
            f.sync_all()?;
            fs::rename(&tmp, p)
        })();
        match r { Ok(()) => return Ok(()), Err(e) => { let _ = fs::remove_file(&tmp); if e.kind() == std::io::ErrorKind::StorageFull { return Err(why(&e)); } } }
    }
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).open(p).map_err(|e| why(&e))?;
    f.write_all(data).and_then(|_| f.sync_all()).map_err(|e| why(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(t: &str) -> Buf { Buf::decode(t.as_bytes()).unwrap() }
    #[test]
    fn escribir_y_deshacer() {
        let mut x = b("uno\ndos");
        x.go(pos(0, 3), false);
        for c in [" ", "á", "b"] { x.insert(c, true); }
        x.newline();
        assert_eq!(x.all(), "uno áb\n\ndos");
        assert!(x.dirty());
        while x.undo() {}
        assert_eq!(x.all(), "uno\ndos"); assert!(!x.dirty());
        while x.redo() {}
        assert_eq!(x.all(), "uno áb\n\ndos");
        // seleccionar varias líneas y escribir encima
        x.go(pos(0, 1), false); x.go(pos(2, 2), true); x.insert("X\r\nY", false);
        assert_eq!(x.all(), "uX\nYs"); x.undo(); assert_eq!(x.all(), "uno áb\n\ndos");
        // guardado a mitad: volver a ese punto es «sin cambios», y otra rama ya no
        x.mark_saved(); x.insert("z", true); x.undo(); assert!(!x.dirty());
        x.undo(); x.insert("q", true); assert!(x.dirty()); x.undo(); assert!(x.dirty());
    }
    #[test]
    fn moverse() {
        let mut x = b("hola, mundo cruel\n\té\u{301}x");
        assert_eq!(x.word(pos(0, 0), true), pos(0, 4)); assert_eq!(x.word(pos(0, 4), true), pos(0, 6)); assert_eq!(x.word(pos(0, 11), false), pos(0, 6));
        assert_eq!(x.next(pos(1, 1)), pos(1, 5)); assert_eq!(x.prev(pos(1, 5)), pos(1, 1)); // letra con acento combinado: un paso
        assert_eq!(x.word_at(pos(0, 8)), (pos(0, 6), pos(0, 11)));
        x.go(pos(0, 12), false); x.vertical(1, 0, false); assert_eq!(x.cur, pos(1, 6)); x.vertical(-1, 0, false); assert_eq!(x.cur, pos(0, 12)); // recuerda la columna
        x.erase(false, true); assert_eq!(x.lines[0], "hola, cruel");
        x.go(pos(0, 0), false); x.go(pos(1, 1), true); x.indent(false); assert_eq!(x.all(), "\thola, cruel\n\t\té\u{301}x"); x.indent(true); assert_eq!(x.all(), "hola, cruel\n\té\u{301}x");
    }
    #[test]
    fn ajuste() {
        let s = "una frase bastante larga";
        let r = wrap(s, 10);
        assert_eq!(r.iter().map(|r| &s[r.0..r.1]).collect::<Vec<_>>(), ["una frase ", "bastante ", "larga"]);
        assert_eq!(wrap("ññññññ", 4), [(0, 8), (8, 12)]);
        assert_eq!(wrap("", 4), [(0, 0)]);
        assert_eq!(col_of("\ta", 1), 4); assert_eq!(byte_at("\ta", 1), 0); assert_eq!(byte_at("\ta", 3), 1);
        for t in ["日本語テキスト abc", "a\tb\tc d e f", "aaaaaaaaaaaaaaaaaaaaa"] { let r = wrap(t, 5); assert_eq!(r[0].0, 0); assert_eq!(r.last().unwrap().1, t.len()); assert!(r.windows(2).all(|w| w[0].1 == w[1].0 && w[0].0 < w[0].1)); }
        let mut x = b(s); x.vertical(1, 10, false); assert_eq!(x.cur, pos(0, 10)); x.vertical(5, 10, false); assert_eq!(x.cur, x.end());
    }
    #[test]
    fn buscar() {
        let mut x = b("Año año\nAÑO x");
        assert!(x.find("año", false, true)); assert_eq!(x.sel(), Some((pos(0, 0), pos(0, 4))));
        assert!(x.find("año", true, true)); assert_eq!(x.cur, pos(0, 9));
        assert!(x.find("año", true, true)); assert_eq!(x.cur, pos(0, 9)); // da la vuelta y vuelve a la única
        assert!(x.find("año", false, false)); assert_eq!(x.cur, pos(0, 4));
        assert!(!x.find("nada", false, true));
        assert_eq!(x.replace_all("AÑO", "mes", false), 3); assert_eq!(x.all(), "mes mes\nmes x"); x.undo(); assert_eq!(x.all(), "Año año\nAÑO x");
        x.go(pos(0, 0), false); x.replace_one("año", "a", false); x.replace_one("año", "a", false); assert_eq!(x.all(), "a año\nAÑO x");
        assert_eq!(Buf::matches("aaaa", "aa", true), [(0, 2), (2, 4)]);
    }
    #[test]
    fn archivos() {
        let d = std::env::temp_dir().join(format!("buzz-edit-{}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
        for raw in [&b"a\r\nb\r\n"[..], b"a\nb", b"a\r\nb\nc", b"caf\xe9\n", b"\xEF\xBB\xBFhola", b"\xFF\xFEh\0\xF1\0\n\0", b"\xFE\xFF\0h\0\xF1", b""] {
            assert_eq!(Buf::decode(raw).unwrap().encode(), raw, "{raw:?}"); // abrir y guardar no cambia ni un byte
        }
        assert!(Buf::decode(b"\x7fELF\0\0").is_err());
        let mut x = Buf::decode(b"caf\xe9").unwrap(); x.insert("€", false); assert_eq!(x.encode(), "€café".as_bytes());
        let (p, l) = (d.join("f.txt"), d.join("enlace"));
        use std::os::unix::fs::PermissionsExt;
        fs::write(&p, "viejo").unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap(); std::os::unix::fs::symlink(&p, &l).unwrap();
        save(&l, b"nuevo").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"nuevo"); assert!(l.symlink_metadata().unwrap().is_symlink()); assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2); // sin restos
        assert!(load(&d).is_err()); fs::remove_dir_all(&d).unwrap();
    }
}

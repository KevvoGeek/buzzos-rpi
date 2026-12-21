//! Analizador léxico y sintáctico de bsh
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok { Word(Vec<Part>), Pipe, And, Or, Semi, Amp, Redir(RedirKind, Option<i32>) }

/// Fragmento de una palabra: el entrecomillado determina si se expande
#[derive(Debug, Clone, PartialEq)]
pub enum Part { Lit(String), Single(String), Double(String) }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedirKind { Out, Append, In, DupOut }

#[derive(Debug, Clone)]
pub struct Redir { pub fd: i32, pub kind: RedirKind, pub target: String }

#[derive(Debug, Clone, Default)]
pub struct Cmd { pub argv: Vec<String>, pub redirs: Vec<Redir>, pub assigns: Vec<(String, String)> }

#[derive(Debug, Clone)]
pub struct Pipeline { pub cmds: Vec<Cmd>, pub background: bool }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Link { Seq, And, Or }

pub fn tokenize(s: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut lit = String::new();
    macro_rules! flush_word { () => {
        if !lit.is_empty() { parts.push(Part::Lit(std::mem::take(&mut lit))); }
        if !parts.is_empty() { out.push(Tok::Word(std::mem::take(&mut parts))); }
    }}
    while i < c.len() {
        let ch = c[i];
        match ch {
            '#' if lit.is_empty() && parts.is_empty() => break,
            ' ' | '\t' | '\n' => { flush_word!(); }
            '\\' => { i += 1; if i < c.len() { parts.push(Part::Lit(std::mem::take(&mut lit))); parts.push(Part::Single(c[i].to_string())); } }
            '\'' => {
                if !lit.is_empty() { parts.push(Part::Lit(std::mem::take(&mut lit))); }
                let start = i + 1;
                i = start;
                while i < c.len() && c[i] != '\'' { i += 1; }
                if i >= c.len() { return Err("comilla simple sin cerrar".into()); }
                parts.push(Part::Single(c[start..i].iter().collect()));
            }
            '"' => {
                if !lit.is_empty() { parts.push(Part::Lit(std::mem::take(&mut lit))); }
                let mut s = String::new();
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' && i + 1 < c.len() && matches!(c[i + 1], '"' | '\\' | '$' | '`') { i += 1; s.push('\x00'); }
                    s.push(c[i]);
                    i += 1;
                }
                if i >= c.len() { return Err("comilla doble sin cerrar".into()); }
                parts.push(Part::Double(s));
            }
            '|' | '&' | ';' | '<' | '>' => {
                // "2>" / "2>&1": el número pegado antes de > es el fd
                let mut fd = None;
                if (ch == '>' || ch == '<') && parts.is_empty() && !lit.is_empty() && lit.chars().all(|x| x.is_ascii_digit()) {
                    fd = lit.parse().ok();
                    lit.clear();
                }
                flush_word!();
                let next = c.get(i + 1).copied();
                let tok = match (ch, next) {
                    ('|', Some('|')) => { i += 1; Tok::Or }
                    ('&', Some('&')) => { i += 1; Tok::And }
                    ('|', _) => Tok::Pipe,
                    ('&', _) => Tok::Amp,
                    (';', _) => Tok::Semi,
                    ('>', Some('>')) => { i += 1; Tok::Redir(RedirKind::Append, fd) }
                    ('>', Some('&')) => { i += 1; Tok::Redir(RedirKind::DupOut, fd) }
                    ('>', _) => Tok::Redir(RedirKind::Out, fd),
                    ('<', _) => Tok::Redir(RedirKind::In, fd),
                    _ => unreachable!(),
                };
                out.push(tok);
            }
            _ => lit.push(ch),
        }
        i += 1;
    }
    flush_word!();
    Ok(out)
}

/// Expande $VAR, ${VAR}, $?, $$ dentro de un texto
pub fn expand_vars(s: &str, vars: &HashMap<String, String>, status: i32) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\x00' { i += 1; if i < c.len() { out.push(c[i]); } i += 1; continue; }
        if c[i] == '$' && i + 1 < c.len() {
            let n = c[i + 1];
            if n == '?' { out += &status.to_string(); i += 2; continue; }
            if n == '$' { out += &std::process::id().to_string(); i += 2; continue; }
            let (name, end) = if n == '{' {
                let e = c[i + 2..].iter().position(|&x| x == '}').map(|p| p + i + 2).unwrap_or(c.len());
                (c[i + 2..e].iter().collect::<String>(), e + 1)
            } else {
                let mut e = i + 1;
                while e < c.len() && (c[e].is_alphanumeric() || c[e] == '_') { e += 1; }
                (c[i + 1..e].iter().collect(), e)
            };
            if name.is_empty() { out.push('$'); i += 1; continue; }
            let val = vars.get(&name).cloned().or_else(|| std::env::var(&name).ok()).unwrap_or_default();
            out += &val;
            i = end;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

pub struct Expander<'a> { pub vars: &'a HashMap<String, String>, pub status: i32 }

impl Expander<'_> {
    /// Expande una palabra: variables, ~ y globbing (solo en partes sin comillas)
    pub fn word(&self, parts: &[Part]) -> Vec<String> {
        let mut s = String::new();
        let mut pattern = String::new();
        let mut has_glob = false;
        for (idx, p) in parts.iter().enumerate() {
            match p {
                Part::Lit(t) => {
                    let mut t = t.clone();
                    if idx == 0 && (t == "~" || t.starts_with("~/")) {
                        t = std::env::var("HOME").unwrap_or_default() + &t[1..];
                    }
                    let e = expand_vars(&t, self.vars, self.status);
                    if e.contains(['*', '?', '[']) { has_glob = true; }
                    s += &e;
                    pattern += &e;
                }
                Part::Single(t) => { s += t; pattern += &glob::Pattern::escape(t); }
                Part::Double(t) => { let e = expand_vars(t, self.vars, self.status); pattern += &glob::Pattern::escape(&e); s += &e; }
            }
        }
        if has_glob {
            if let Ok(paths) = glob::glob(&pattern) {
                let m: Vec<String> = paths.flatten().map(|p| p.to_string_lossy().to_string()).collect();
                if !m.is_empty() { return m; }
            }
        }
        // una palabra que era solo una variable vacía sin comillas desaparece
        if s.is_empty() && parts.iter().all(|p| matches!(p, Part::Lit(_))) { return vec![]; }
        vec![s]
    }
}

/// Divide los tokens en pipelines sin expandir: (tokens, enlace con el siguiente, segundo plano)
pub fn split_list(toks: Vec<Tok>) -> Result<Vec<(Vec<Tok>, Link, bool)>, String> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for t in toks {
        match t {
            Tok::And | Tok::Or | Tok::Semi | Tok::Amp => {
                if cur.is_empty() {
                    if t == Tok::Semi { continue; }
                    return Err("error de sintaxis cerca de un operador".into());
                }
                let link = match t { Tok::And => Link::And, Tok::Or => Link::Or, _ => Link::Seq };
                out.push((std::mem::take(&mut cur), link, t == Tok::Amp));
            }
            t => cur.push(t),
        }
    }
    if !cur.is_empty() { out.push((cur, Link::Seq, false)); }
    if let Some((_, l, _)) = out.last() { if *l != Link::Seq { return Err("error de sintaxis: falta orden tras && o ||".into()); } }
    Ok(out)
}

/// Expande y construye un pipeline justo antes de ejecutarlo
pub fn parse_pipeline(toks: Vec<Tok>, background: bool, ex: &Expander) -> Result<Pipeline, String> {
    let mut cmds = Vec::new();
    let mut cur = Cmd::default();
    let mut it = toks.into_iter();
    let finish_cmd = |cur: &mut Cmd, cmds: &mut Vec<Cmd>| -> Result<(), String> {
        if cur.argv.is_empty() && cur.assigns.is_empty() && cur.redirs.is_empty() { return Err("error de sintaxis: orden vacía".into()); }
        cmds.push(std::mem::take(cur));
        Ok(())
    };
    while let Some(t) = it.next() {
        match t {
            Tok::Word(parts) => {
                if cur.argv.is_empty() {
                    if let Some(Part::Lit(first)) = parts.first() {
                        if let Some((k, v)) = first.split_once('=') {
                            if !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || c == '_') {
                                let mut rest = vec![Part::Lit(v.to_string())];
                                rest.extend(parts[1..].iter().cloned());
                                cur.assigns.push((k.to_string(), ex.word(&rest).join(" ")));
                                continue;
                            }
                        }
                    }
                }
                cur.argv.extend(ex.word(&parts));
            }
            Tok::Redir(kind, fd) => {
                let target = match it.next() {
                    Some(Tok::Word(p)) => ex.word(&p).join(" "),
                    _ => return Err("error de sintaxis: falta el destino de la redirección".into()),
                };
                let fd = fd.unwrap_or(if kind == RedirKind::In { 0 } else { 1 });
                cur.redirs.push(Redir { fd, kind, target });
            }
            Tok::Pipe => finish_cmd(&mut cur, &mut cmds)?,
            _ => unreachable!(),
        }
    }
    finish_cmd(&mut cur, &mut cmds)?;
    Ok(Pipeline { cmds, background })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(s: &str) -> Vec<(Pipeline, Link)> {
        let v = HashMap::from([("X".to_string(), "hola mundo".to_string())]);
        split_list(tokenize(s).unwrap()).unwrap().into_iter()
            .map(|(t, l, bg)| (parse_pipeline(t, bg, &Expander { vars: &v, status: 3 }).unwrap(), l)).collect()
    }
    #[test]
    fn basico() {
        let p = run("echo \"$X\" 'a b' c\\ d $? | wc -l > out.txt 2>&1 && ls; true");
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].0.cmds[0].argv, vec!["echo", "hola mundo", "a b", "c d", "3"]);
        assert_eq!(p[0].0.cmds[1].redirs.len(), 2);
        assert_eq!(p[0].1, Link::And);
        assert_eq!(p[1].1, Link::Seq);
    }
    #[test]
    fn asignacion() {
        let p = run("A=1 B=\"x y\" env");
        assert_eq!(p[0].0.cmds[0].assigns, vec![("A".into(), "1".into()), ("B".into(), "x y".into())]);
    }
}

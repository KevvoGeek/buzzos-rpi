//! bsh — la shell de BuzzOS
mod parse;

use parse::{Cmd, Expander, Link, Pipeline, RedirKind};

use rustyline::{error::ReadlineError, DefaultEditor};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};

struct Shell {
    vars: HashMap<String, String>,
    aliases: HashMap<String, String>,
    status: i32,
    jobs: Vec<(u32, String, Child)>,
    history_file: String,
    interactive: bool,
}

fn home() -> String { std::env::var("HOME").unwrap_or("/".into()) }

impl Shell {
    fn new(interactive: bool) -> Self {
        Shell {
            vars: HashMap::new(), aliases: HashMap::new(), status: 0, jobs: Vec::new(),
            history_file: format!("{}/.bsh_history", home()), interactive,
        }
    }

    fn prompt(&self) -> String {
        let cwd = std::env::current_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or("?".into());
        let cwd = if cwd.starts_with(&home()) && home() != "/" { cwd.replacen(&home(), "~", 1) } else { cwd };
        let user = std::env::var("USER").unwrap_or("?".into());
        let root = unsafe { libc::geteuid() } == 0;
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
        let st = if self.status == 0 { String::new() } else { format!("\x1b[1;31m[{}]\x1b[0m ", self.status) };
        format!("{st}\x1b[1;33m{user}@{host}\x1b[0m:\x1b[1;34m{cwd}\x1b[0m{} ", if root { "#" } else { "›" })
    }

    fn expand_alias(&self, line: &str) -> String {
        let trimmed = line.trim_start();
        let first = trimmed.split_whitespace().next().unwrap_or("");
        match self.aliases.get(first) {
            Some(a) => format!("{a}{}", &trimmed[first.len()..]),
            None => line.to_string(),
        }
    }

    fn run_line(&mut self, line: &str) {
        self.reap_jobs();
        let line = self.expand_alias(line);
        let toks = match parse::tokenize(&line) { Ok(t) => t, Err(e) => { eprintln!("bsh: {e}"); self.status = 2; return; } };
        let list = match parse::split_list(toks) { Ok(l) => l, Err(e) => { eprintln!("bsh: {e}"); self.status = 2; return; } };
        let mut skip_next = false;
        for (toks, link, bg) in list {
            if !skip_next {
                let parsed = parse::parse_pipeline(toks, bg, &Expander { vars: &self.vars, status: self.status });
                self.status = match parsed { Ok(p) => self.run_pipeline(p), Err(e) => { eprintln!("bsh: {e}"); 2 } };
            }
            skip_next = match link { Link::And => self.status != 0, Link::Or => self.status == 0, Link::Seq => false };
        }
    }

    fn reap_jobs(&mut self) {
        let mut i = 0;
        while i < self.jobs.len() {
            if let Ok(Some(st)) = self.jobs[i].2.try_wait() {
                let (n, cmd, _) = self.jobs.remove(i);
                if self.interactive { eprintln!("[{n}] terminado ({})  {cmd}", st.code().unwrap_or(-1)); }
            } else { i += 1; }
        }
    }

    fn builtin(&mut self, cmd: &Cmd) -> Option<i32> {
        let a = &cmd.argv;
        let arg = |i: usize| a.get(i).map(String::as_str);
        Some(match arg(0)? {
            "cd" => {
                let target = match arg(1) {
                    None => home(),
                    Some("-") => self.vars.get("OLDPWD").cloned().unwrap_or(home()),
                    Some(d) => d.to_string(),
                };
                let old = std::env::current_dir().ok();
                match std::env::set_current_dir(&target) {
                    Ok(()) => {
                        if let Some(o) = old { self.vars.insert("OLDPWD".into(), o.to_string_lossy().into()); }
                        if let Ok(p) = std::env::current_dir() { std::env::set_var("PWD", p); }
                        0
                    }
                    Err(e) => { eprintln!("cd: {target}: {e}"); 1 }
                }
            }
            "pwd" => { println!("{}", std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()); 0 }
            "exit" => { self.save(); std::process::exit(arg(1).and_then(|s| s.parse().ok()).unwrap_or(self.status)) }
            "export" => {
                if a.len() == 1 { for (k, v) in std::env::vars() { println!("export {k}=\"{v}\""); } }
                for kv in &a[1..] {
                    match kv.split_once('=') {
                        Some((k, v)) => std::env::set_var(k, v),
                        None => if let Some(v) = self.vars.remove(kv) { std::env::set_var(kv, v) },
                    }
                }
                0
            }
            "unset" => { for k in &a[1..] { self.vars.remove(k); std::env::remove_var(k); } 0 }
            "alias" => {
                if a.len() == 1 { for (k, v) in &self.aliases { println!("alias {k}='{v}'"); } }
                for kv in &a[1..] {
                    match kv.split_once('=') {
                        Some((k, v)) => { self.aliases.insert(k.into(), v.into()); }
                        None => match self.aliases.get(kv) { Some(v) => println!("alias {kv}='{v}'"), None => { eprintln!("alias: {kv}: no encontrado"); return Some(1); } },
                    }
                }
                0
            }
            "unalias" => { for k in &a[1..] { self.aliases.remove(k); } 0 }
            "source" | "." => match arg(1) {
                Some(f) => { self.source(f); self.status }
                None => { eprintln!("source: falta el archivo"); 2 }
            },
            "history" => {
                let h = std::fs::read_to_string(&self.history_file).unwrap_or_default();
                for (i, l) in h.lines().filter(|l| !l.starts_with('#')).enumerate() { println!("{:5}  {l}", i + 1); }
                0
            }
            "jobs" => { self.reap_jobs(); for (n, c, ch) in &self.jobs { println!("[{n}] {} ejecutando  {c}", ch.id()); } 0 }
            "wait" => { for (_, _, mut ch) in self.jobs.drain(..) { let _ = ch.wait(); } 0 }
            "type" | "which" => {
                let mut rc = 0;
                for n in &a[1..] {
                    if BUILTINS.contains(&n.as_str()) { println!("{n} es una orden interna de bsh"); }
                    else if let Some(v) = self.aliases.get(n) { println!("{n} es un alias de '{v}'"); }
                    else if let Some(p) = find_in_path(n) { println!("{p}"); }
                    else { eprintln!("{n}: no encontrado"); rc = 1; }
                }
                rc
            }
            "true" | ":" => 0,
            "false" => 1,
            "echo" if cmd.redirs.is_empty() => {
                let (nl, start) = if arg(1) == Some("-n") { (false, 2) } else { (true, 1) };
                print!("{}{}", a[start.min(a.len())..].join(" "), if nl { "\n" } else { "" });
                use std::io::Write;
                let _ = std::io::stdout().flush();
                0
            }
            "help" => { println!("bsh — shell de BuzzOS\nórdenes internas: {}\nsoporta: | && || ; & > >> < 2> 2>&1, comillas, $VAR, ~, globs, alias, ~/.bshrc", BUILTINS.join(" ")); 0 }
            _ => return None,
        })
    }

    fn run_pipeline(&mut self, p: Pipeline) -> i32 {
        // asignaciones sin orden: variables de shell
        if p.cmds.len() == 1 && p.cmds[0].argv.is_empty() {
            for (k, v) in &p.cmds[0].assigns {
                if std::env::var(k).is_ok() { std::env::set_var(k, v) } else { self.vars.insert(k.clone(), v.clone()); }
            }
            return 0;
        }
        if p.cmds.len() == 1 && !p.background {
            if let Some(rc) = self.builtin(&p.cmds[0]) { return rc; }
        }
        let n = p.cmds.len();
        let mut children: Vec<Child> = Vec::new();
        let mut prev_out: Option<Stdio> = None;
        let desc = p.cmds.iter().map(|c| c.argv.join(" ")).collect::<Vec<_>>().join(" | ");
        for (i, c) in p.cmds.iter().enumerate() {
            if c.argv.is_empty() { continue; }
            let mut cmd = Command::new(&c.argv[0]);
            cmd.args(&c.argv[1..]);
            for (k, v) in &c.assigns { cmd.env(k, v); }
            if let Some(s) = prev_out.take() { cmd.stdin(s); }
            else if p.background { cmd.stdin(Stdio::null()); }
            if i + 1 < n { cmd.stdout(Stdio::piped()); }
            let dups = match apply_redirs(&mut cmd, c) { Ok(d) => d, Err(e) => { eprintln!("bsh: {e}"); return 1; } };
            unsafe {
                cmd.pre_exec(move || {
                    for &(from, to) in &dups { if libc::dup2(from, to) < 0 { return Err(std::io::Error::last_os_error()); } }
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                    libc::signal(libc::SIGTSTP, libc::SIG_DFL);
                    Ok(())
                });
            }
            match cmd.spawn() {
                Ok(mut ch) => {
                    if i + 1 < n { prev_out = ch.stdout.take().map(Stdio::from); }
                    children.push(ch);
                }
                Err(e) => {
                    let msg = if e.kind() == std::io::ErrorKind::NotFound { "orden no encontrada".to_string() } else { e.to_string() };
                    eprintln!("bsh: {}: {msg}", c.argv[0]);
                    for mut ch in children { let _ = ch.wait(); }
                    return 127;
                }
            }
        }
        if p.background {
            let num = self.jobs.len() as u32 + 1;
            if let Some(last) = children.pop() {
                eprintln!("[{num}] {}", last.id());
                self.jobs.push((num, desc, last));
            }
            return 0;
        }
        let mut rc = 0;
        for mut ch in children {
            rc = match ch.wait() {
                Ok(st) => st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)),
                Err(_) => 1,
            };
        }
        if rc == 130 && self.interactive { println!(); }
        rc
    }

    fn source(&mut self, path: &str) {
        match std::fs::read_to_string(path) {
            Ok(s) => for l in s.lines() { if !l.trim().is_empty() { self.run_line(l); } },
            Err(e) => { eprintln!("bsh: {path}: {e}"); self.status = 1; }
        }
    }

    fn save(&self) {}
}

const BUILTINS: &[&str] = &["cd", "pwd", "exit", "export", "unset", "alias", "unalias", "source", ".", "history", "jobs", "wait", "type", "which", "true", "false", "echo", "help"];

fn find_in_path(n: &str) -> Option<String> {
    if n.contains('/') { return std::path::Path::new(n).exists().then(|| n.to_string()); }
    std::env::var("PATH").ok()?.split(':').map(|d| format!("{d}/{n}")).find(|p| std::path::Path::new(p).is_file())
}

/// Configura redirecciones a archivo; devuelve los dup2 (origen, destino) a aplicar en el hijo
fn apply_redirs(cmd: &mut Command, c: &Cmd) -> std::io::Result<Vec<(i32, i32)>> {
    let mut dups = Vec::new();
    for r in &c.redirs {
        let open = |append: bool| -> std::io::Result<File> {
            OpenOptions::new().write(true).create(true).append(append).truncate(!append).open(&r.target)
                .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", r.target)))
        };
        match (r.kind, r.fd) {
            (RedirKind::In, _) => { cmd.stdin(File::open(&r.target).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", r.target)))?); }
            (RedirKind::Out | RedirKind::Append, fd) => {
                let f = open(r.kind == RedirKind::Append)?;
                if fd == 2 { cmd.stderr(f); } else { cmd.stdout(f); }
            }
            (RedirKind::DupOut, fd) => match r.target.parse::<i32>() {
                Ok(to) if (0..=2).contains(&to) && (1..=2).contains(&fd) => dups.push((to, fd)),
                _ => return Err(std::io::Error::other(format!("redirección no soportada: {}>&{}", r.fd, r.target))),
            },
        }
    }
    Ok(dups)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        libc::signal(libc::SIGTSTP, libc::SIG_IGN);
    }
    // bsh -c "orden"  |  bsh script.sh
    if args.len() >= 3 && args[1] == "-c" {
        let mut sh = Shell::new(false);
        sh.run_line(&args[2]);
        std::process::exit(sh.status);
    }
    if args.len() >= 2 && !args[1].starts_with('-') {
        let mut sh = Shell::new(false);
        for (i, a) in args[1..].iter().enumerate() { sh.vars.insert(i.to_string(), a.clone()); }
        sh.source(&args[1]);
        std::process::exit(sh.status);
    }
    let mut sh = Shell::new(true);
    if std::env::var("PATH").is_err() { std::env::set_var("PATH", "/usr/local/bin:/usr/bin:/usr/sbin"); }
    std::env::set_var("SHELL", "/usr/bin/bsh");
    for rc in ["/etc/bshrc".to_string(), format!("{}/.bshrc", home())] {
        if std::path::Path::new(&rc).exists() { sh.source(&rc); }
    }
    let mut rl = DefaultEditor::new().expect("no se puede iniciar el editor de líneas");
    let _ = rl.load_history(&sh.history_file);
    println!("\x1b[1;33mbsh\x1b[0m {} — escribe 'help' para ayuda", env!("CARGO_PKG_VERSION"));
    let mut buf = String::new();
    loop {
        let p = if buf.is_empty() { sh.prompt() } else { "> ".into() };
        match rl.readline(&p) {
            Ok(line) => {
                // continuación con \ al final de línea
                if let Some(l) = line.strip_suffix('\\') { buf += l; buf.push(' '); continue; }
                buf += &line;
                let full = std::mem::take(&mut buf);
                if full.trim().is_empty() { continue; }
                let _ = rl.add_history_entry(full.as_str());
                sh.run_line(&full);
            }
            Err(ReadlineError::Interrupted) => { buf.clear(); sh.status = 130; }
            Err(ReadlineError::Eof) => break,
            Err(e) => { eprintln!("bsh: {e}"); break; }
        }
    }
    let _ = rl.save_history(&sh.history_file);
}

//! Lado del escritorio del cortafuegos: hablar con «bfw daemon» y saber qué aplicación es cada programa
use std::{collections::{BTreeMap, BTreeSet, HashMap}, io::{BufRead, BufReader, Write}, os::unix::net::UnixStream, path::Path, process::{Command, Stdio}, time::Duration};

pub const SOCK: &str = "/run/bfw.sock";
pub const CONF: &str = "/etc/bfw/bfw.conf";

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Conf { pub on: bool, pub new: String, pub lists: bool, pub allow: Vec<String>, pub apps: BTreeMap<String, String>, pub recv: BTreeSet<String>, pub dest: BTreeSet<String> }
impl Conf {
    pub fn load() -> Option<Conf> { std::fs::read_to_string(CONF).ok().map(|s| Conf::parse(&s)) }
    pub fn parse(s: &str) -> Conf {
        let mut c = Conf { on: true, new: "permitir".into(), ..Default::default() };
        for (k, v) in s.lines().filter_map(|l| l.trim().split_once('=')) { match k {
            "activo" => c.on = v != "no", "nuevos" => c.new = v.into(), "rastreadores" => c.lists = v == "bloquear", "permitir" => c.allow.push(v.into()),
            "app" => if let Some((r, p)) = v.split_once(' ') { c.apps.insert(p.into(), r.into()); }, "recibir" => { c.recv.insert(v.into()); } "bloquear" => { c.dest.insert(v.into()); } _ => {} } }
        c
    }
}
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Prog { pub exe: String, pub first: u64, pub last: u64, pub ok: u64, pub no: u64 }
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Conn { pub at: u64, pub exe: String, pub uid: u32, pub inc: bool, pub proto: String, pub ip: String, pub port: u16, pub domain: String, pub ok: bool, pub why: String, pub n: u64 }
impl Conn { pub fn dest(&self) -> &str { if self.domain.is_empty() { &self.ip } else { &self.domain } } }
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Snap { pub paused: u64, pub by_app: bool, pub trackers: usize, pub list_at: u64, pub list_msg: String, pub dns_blocked: u64, pub progs: Vec<Prog>, pub conns: Vec<Conn> }

pub fn snap() -> Result<Snap, String> {
    let mut s = UnixStream::connect(SOCK).map_err(|_| "El servicio del cortafuegos no está en marcha")?; let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
    s.write_all(b"todo\n").map_err(|e| e.to_string())?; let mut t = String::new();
    for l in BufReader::new(s).lines() { let l = l.map_err(|e| e.to_string())?; if l == "." { return parse(&t); } t.push_str(&l); t.push('\n'); }
    Err("El servicio del cortafuegos no contesta".into())
}
fn parse(t: &str) -> Result<Snap, String> {
    let mut s = Snap::default();
    for l in t.lines() {
        let f: Vec<&str> = l.split('\t').collect(); let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        match (f[0], f.len()) {
            ("N", _) => return Err("Solo los administradores pueden ver y cambiar el cortafuegos".into()),
            ("E", 9) => { s.paused = n(2); s.by_app = f[3] == "si"; s.trackers = n(5) as usize; s.list_at = n(6); s.list_msg = f[7].into(); s.dns_blocked = n(8); }
            ("P", 6) => s.progs.push(Prog { exe: f[1].into(), first: n(2), last: n(3), ok: n(4), no: n(5) }),
            ("C", 12) => s.conns.push(Conn { at: n(1), exe: f[2].into(), uid: n(3) as u32, inc: f[4] == "entra", proto: f[5].into(), ip: f[6].into(), port: n(7) as u16, domain: f[8].into(), ok: f[9] == "si", why: f[10].into(), n: n(11) }),
            _ => {}
        }
    }
    s.progs.sort_by(|a, b| b.last.cmp(&a.last)); Ok(s)
}
/// Cambia algo del cortafuegos (con permisos de administrador)
pub fn set(args: &[&str]) -> Result<(), String> {
    let o = Command::new("badmin").arg("firewall").args(args).stdin(Stdio::null()).output().map_err(|e| format!("no se pudo ejecutar badmin: {e}"))?;
    if o.status.success() { return Ok(()); }
    let e = crate::sys::strip_ansi(&String::from_utf8_lossy(&o.stderr)); let l = e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("error").trim().to_string();
    Err(if l.contains("administradores") || l.contains("ermis") { "Esto necesita una cuenta de administrador (grupo wheel)".into() } else { l.trim_start_matches("bfw: ").trim_start_matches("badmin: ").into() })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Known { pub name: String, pub icon: String }
/// Programa → nombre e icono, según los .desktop instalados
pub struct Names { by_path: HashMap<String, Known>, by_stem: HashMap<String, Known> }
impl Names {
    pub fn load() -> Names { Names::from(Path::new("/usr/share/applications")) }
    fn from(dir: &Path) -> Names {
        let mut n = Names { by_path: HashMap::new(), by_stem: HashMap::new() };
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(t) = std::fs::read_to_string(f.path()) else { continue };
            // solo el primer grupo: las acciones repiten claves
            let g: HashMap<&str, &str> = t.lines().skip_while(|l| l.trim() != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('[')).filter_map(|l| l.split_once('=')).collect();
            let (Some(name), Some(ex)) = (g.get("Name[es]").or(g.get("Name")), g.get("Exec")) else { continue };
            let Some(bin) = ex.split_whitespace().find(|w| *w != "env" && !w.contains('=')).map(|w| w.trim_matches('"')) else { continue };
            let p = if bin.starts_with('/') { bin.to_string() } else { format!("/usr/bin/{bin}") }; let real = std::fs::canonicalize(&p).ok().and_then(|p| p.to_str().map(String::from)).unwrap_or(p.clone());
            let k = Known { name: name.to_string(), icon: g.get("Icon").unwrap_or(&"").to_string() };
            // foot, python… abren otras cosas: un .desktop con argumentos no da nombre al programa si ya hay otro
            let plain = !ex.split_whitespace().skip(1).any(|a| !a.starts_with('%'));
            for (m, key) in [(&mut n.by_path, real), (&mut n.by_stem, p.rsplit('/').next().unwrap_or("").to_string())] { if plain { m.insert(key, k.clone()); } else { m.entry(key).or_insert(k.clone()); } }
        }
        n
    }
    pub fn get(&self, exe: &str) -> Known {
        if exe.is_empty() { return Known { name: "Programa desconocido".into(), icon: String::new() }; }
        if exe == "/usr/bin/wine" { return Known { name: "Programas de Windows".into(), icon: "wine".into() }; }
        let stem = exe.rsplit('/').next().unwrap_or(exe); let base = stem.split(['-', '.']).next().unwrap_or(stem);
        self.by_path.get(exe).or_else(|| self.by_stem.get(stem)).or_else(|| (exe.starts_with("/opt/")).then(|| self.by_stem.get(base).or_else(|| self.by_stem.iter().find(|(k, _)| k.starts_with(base)).map(|k| k.1))).flatten()).cloned().unwrap_or(Known { name: stem.into(), icon: stem.into() })
    }
}

/// Espera las preguntas del servicio y enseña una ventana por cada una (lo arranca la sesión)
pub fn agent() {
    loop {
        let _ = listen(); std::thread::sleep(Duration::from_secs(5));
    }
}
/// El escritorio arranca después que este programa: se busca al ir a preguntar
fn display() -> Option<String> {
    let d = std::env::var("XDG_RUNTIME_DIR").ok()?;
    std::env::var("WAYLAND_DISPLAY").ok().or_else(|| std::fs::read_dir(d).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock")).max())
}
fn listen() -> std::io::Result<()> {
    let mut s = UnixStream::connect(SOCK)?; s.write_all(b"escuchar\n")?;
    let me = std::env::current_exe()?; let open: std::sync::Arc<std::sync::Mutex<HashMap<String, u32>>> = Default::default();
    for l in BufReader::new(s.try_clone()?).lines() {
        let l = l?; let f: Vec<String> = l.split('\t').map(String::from).collect();
        match (f[0].as_str(), f.len()) {
            ("Q", 6) => {
                let Some(wl) = display() else { let _ = s.write_all(format!("respuesta\t{}\tno\n", f[1]).as_bytes()); continue };
                let Ok(mut ch) = Command::new(&me).env("WAYLAND_DISPLAY", wl).arg("--ask").args(&f[2..]).stdin(Stdio::null()).stdout(Stdio::null()).spawn() else { continue };
                open.lock().unwrap().insert(f[1].clone(), ch.id()); let (open, mut out) = (open.clone(), s.try_clone()?);
                std::thread::spawn(move || {
                    let code = ch.wait().ok().and_then(|s| s.code()); if open.lock().unwrap().remove(&f[1]).is_none() { return; } // ya no hacía falta
                    // una regla nueva contesta por sí sola; si no se pudo guardar, vale solo para esta vez
                    let yes = matches!(code, Some(10 | 11)); let saved = match code { Some(11) => set(&["app", "permitir", &f[2]]).is_ok(), Some(12) => set(&["app", "bloquear", &f[2]]).is_ok(), _ => false };
                    if !saved { let _ = out.write_all(format!("respuesta\t{}\t{}\n", f[1], if yes { "si" } else { "no" }).as_bytes()); }
                });
            }
            ("X", 2) => if let Some(pid) = open.lock().unwrap().remove(&f[1]) { unsafe { libc::kill(pid as i32, libc::SIGTERM); } },
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lee_lo_del_servicio() {
        let s = parse("E\tsi\t0\tsi\tpermitir\t12\t99\t\t3\nP\t/a\t1\t5\t2\t0\nP\t/b\t1\t9\t2\t1\nC\t9\t/b\t1000\tsale\ttcp\t1.2.3.4\t443\ta.com\tno\tapp\t4\nmal\n").unwrap();
        assert_eq!((s.by_app, s.trackers, s.progs[0].exe.as_str(), s.conns[0].dest(), s.conns[0].ok, s.conns[0].n), (true, 12, "/b", "a.com", false, 4)); assert!(parse("N\n").is_err());
        let c = Conf::parse("activo=si\npermitir=ssh\nnuevos=preguntar\nrastreadores=bloquear\napp=bloquear /opt/mi app/x\nrecibir=/y\nbloquear=a.com\n");
        assert!(c.on && c.lists && c.new == "preguntar" && c.apps["/opt/mi app/x"] == "bloquear" && c.recv.contains("/y") && c.dest.contains("a.com"));
    }
    #[test]
    fn nombres() {
        let d = std::env::temp_dir().join(format!("bfw-n-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.desktop"), "[Desktop Entry]\nName=Navegador\nExec=brave-browser %U\nIcon=brave\n[Desktop Action n]\nName=Otra\nExec=x\n").unwrap();
        let n = Names::from(&d); std::fs::remove_dir_all(&d).unwrap();
        for e in ["/usr/bin/brave-browser", "/opt/brave.com/brave/brave"] { assert_eq!(n.get(e).name, "Navegador", "{e}"); } assert_eq!(n.get("/usr/bin/curl").name, "curl"); assert_eq!(n.get("").name, "Programa desconocido");
    }
}

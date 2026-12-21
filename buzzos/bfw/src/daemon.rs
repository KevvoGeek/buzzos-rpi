//! El servicio: decide cada conexión nueva según el programa y el destino, lleva la cuenta y pregunta si hace falta.
//!
//! /run/bfw.sock, una orden por línea (los campos van separados por tabuladores):
//!   todo             estado, programas y conexiones; acaba en «.»         (administradores)
//!   escuchar         deja la conexión abierta: «Q id ruta destino puerto proto» al preguntar, «X id» cuando ya no hace falta
//!   respuesta ID si|no      «si»: hasta que se cierre el programa; «no»: durante un minuto
use crate::{net::{self, Flow, Owner, Procs}, queue::{Packet, Queue}, Conf, Rule, DNS, IN, OUT};
use std::{collections::{BTreeMap, HashMap, HashSet, VecDeque}, fs, io::{BufRead, BufReader, Read, Write}, net::IpAddr, os::{fd::AsRawFd, unix::{fs::PermissionsExt, net::{UnixListener, UnixStream}}}, process::{Command, Stdio}, sync::{Arc, Mutex}, time::{Duration, Instant}};

const SOCK: &str = "/run/bfw.sock";
const DIR: &str = "/var/lib/bfw";
const LIST: &str = "/var/lib/bfw/rastreadores";
const LIST_URL: &str = "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts";
const WAIT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Why { Default, App, Dest, Tracker, Answer, NoAnswer, New, Incoming, System }
impl Why { fn name(self) -> &'static str { match self { Why::Default => "", Why::App => "app", Why::Dest => "destino", Why::Tracker => "rastreador", Why::Answer => "respuesta", Why::NoAnswer => "sin-respuesta", Why::New => "nuevo", Why::Incoming => "entrada", Why::System => "sistema" } } }

struct Conn { at: u64, owner: Owner, inc: bool, tcp: bool, ip: IpAddr, port: u16, domain: String, ok: bool, why: Why, n: u64, local: Vec<u16> }
#[derive(Clone, Default, Debug, PartialEq)]
struct App { first: u64, last: u64, ok: u64, no: u64 }
struct Ask { id: u64, owner: Owner, dest: String, flow: Flow, at: Instant, packets: Vec<(Packet, Flow, String)> }
struct Listener { uid: u32, out: UnixStream }

pub struct State {
    q: Option<Queue>, conf: Conf, conf_sig: Option<(std::time::SystemTime, u64)>,
    nets: Vec<(IpAddr, u8)>, trackers: HashSet<Box<str>>, list_state: String, list_at: Option<std::time::SystemTime>, fetching: bool, tried: Option<Instant>,
    names: HashMap<IpAddr, String>, conns: VecDeque<Conn>, apps: BTreeMap<String, App>, dirty: bool,
    asks: Vec<Ask>, once: HashMap<String, (bool, Instant)>, next: u64, listeners: Vec<Listener>, dns_blocked: u64,
}

/// ¿El dominio, o alguno del que cuelga, está en la lista?
fn inside(d: &str, has: impl Fn(&str) -> bool) -> bool {
    let mut d = d; loop { if has(d) { return true; } match d.split_once('.') { Some((_, r)) if r.contains('.') => d = r, _ => return false } }
}

impl State {
    fn blocked_name(&self, d: &str) -> Option<Why> {
        if inside(d, |x| self.conf.dest.contains(x)) { return Some(Why::Dest); }
        (self.conf.lists && inside(d, |x| self.trackers.contains(x))).then_some(Why::Tracker)
    }
    /// None: hay que preguntar
    fn decide(&self, o: &Owner, f: &Flow, domain: &str) -> Option<(bool, Why)> {
        let ip = f.dst.to_canonical();
        if self.nets.iter().any(|(a, n)| a.is_ipv4() == ip.is_ipv4() && crate::masked(ip, *n) == *a) { return Some((false, Why::Dest)); }
        if let Some(w) = self.blocked_name(domain) { return Some((false, w)); }
        let rule = self.conf.apps.get(&o.exe).copied();
        let r = match rule { Some(r) => r, None if o.uid < 1000 || o.exe.is_empty() => return Some((true, Why::System)), None => self.conf.new };
        let why = if rule.is_some() { Why::App } else { Why::New };
        match r {
            Rule::Allow => Some((true, if rule.is_some() { Why::App } else { Why::Default })),
            Rule::Block => Some((false, why)),
            // buscar un nombre no es todavía conectarse: se preguntará después, ya con el nombre
            Rule::Ask if f.dport == 53 => Some((true, why)),
            Rule::Ask => self.once.get(&o.exe).filter(|(ok, t)| *ok || t.elapsed() < Duration::from_secs(60)).map(|(ok, _)| (*ok, Why::Answer)),
        }
    }
    fn record(&mut self, o: &Owner, f: &Flow, inc: bool, domain: &str, ok: bool, why: Why) {
        if f.dport == 53 && !inc && ok { return; }
        let t = crate::now(); let (ip, port, lp) = if inc { (f.src, f.dport, f.dport) } else { (f.dst, f.dport, f.sport) }; let ip = ip.to_canonical();
        if !o.exe.is_empty() {
            if self.apps.len() >= 600 && !self.apps.contains_key(&o.exe) { if let Some(k) = self.apps.iter().min_by_key(|a| a.1.last).map(|a| a.0.clone()) { self.apps.remove(&k); } }
            let a = self.apps.entry(o.exe.clone()).or_insert(App { first: t, ..Default::default() }); a.last = t; if ok { a.ok += 1 } else { a.no += 1 } self.dirty = true;
        }
        let same = |c: &Conn| c.owner == *o && c.inc == inc && c.tcp == f.tcp && c.port == port && c.ok == ok && (if domain.is_empty() { c.ip == ip } else { c.domain == domain });
        let mut c = match self.conns.iter().position(same) { Some(i) => self.conns.remove(i).unwrap(), None => Conn { at: t, owner: o.clone(), inc, tcp: f.tcp, ip, port, domain: domain.into(), ok, why, n: 0, local: vec![] } };
        c.at = t; c.n += 1; c.ip = ip; c.why = why; if ok { if c.local.len() > 200 { c.local.remove(0); } c.local.push(lp); }
        self.conns.push_front(c); self.conns.truncate(1000);
    }
    fn finish(&mut self, p: &Packet, o: &Owner, f: &Flow, domain: &str, ok: bool, why: Why) {
        if let Some(q) = &self.q { if ok { q.accept(p) } else { q.reject(p) } }
        self.record(o, f, false, domain, ok, why);
    }
    fn outgoing(&mut self, p: Packet, f: Flow, o: Owner) {
        let domain = self.names.get(&f.dst.to_canonical()).cloned().unwrap_or_default();
        if let Some((ok, why)) = self.decide(&o, &f, &domain) { return self.finish(&p, &o, &f, &domain, ok, why); }
        if let Some(a) = self.asks.iter_mut().find(|a| a.owner == o) { if a.packets.len() < 256 { a.packets.push((p, f, domain)); } else if let Some(q) = &self.q { q.drop(&p); } return; }
        let dest = if domain.is_empty() { f.dst.to_canonical().to_string() } else { domain.clone() };
        self.next += 1;
        let a = Ask { id: self.next, owner: o.clone(), dest, flow: f, at: Instant::now(), packets: vec![] };
        let line = ask_line(&a); let mut heard = false;
        self.listeners.retain_mut(|l| l.uid != o.uid || { let k = l.out.write_all(line.as_bytes()).is_ok(); heard |= k; k });
        if !heard { return self.finish(&p, &o, &f, &domain, false, Why::NoAnswer); }
        self.asks.push(a); self.asks.last_mut().unwrap().packets.push((p, f, domain));
    }
    fn answer(&mut self, i: usize, ok: Option<bool>) {
        let a = self.asks.remove(i); let why = if ok.is_some() { Why::Answer } else { Why::NoAnswer }; let ok = ok.unwrap_or(false);
        self.once.insert(a.owner.exe.clone(), (ok, Instant::now()));
        let line = format!("X\t{}\n", a.id); self.listeners.retain_mut(|l| l.uid != a.owner.uid || l.out.write_all(line.as_bytes()).is_ok());
        for (p, f, d) in a.packets { self.finish(&p, &a.owner, &f, &d, ok, why); }
    }
    fn dns(&mut self, p: Packet) {
        let Some(q) = self.q else { return };
        let Some((at, a)) = net::packet(&p.data).and_then(|(_, at)| Some((at, net::dns(p.data.get(at + 8..)?)?))) else { return q.accept(&p) };
        if self.blocked_name(&a.name).is_some() { self.dns_blocked += 1; return q.replace(&p, &net::nxdomain(&p.data, at, &a)); }
        if self.names.len() > 20_000 { self.names.clear(); }
        for ip in &a.ips { self.names.insert(ip.to_canonical(), a.name.clone()); }
        q.accept(&p)
    }
    fn incoming(&mut self, p: Packet, f: Flow, o: Option<Owner>) {
        let Some(q) = self.q else { return };
        let o = o.unwrap_or(Owner { exe: String::new(), uid: 0 }); let ok = !o.exe.is_empty() && self.conf.recv.contains(&o.exe) && self.conf.apps.get(&o.exe) != Some(&Rule::Block);
        if ok { q.accept(&p) } else { q.drop(&p) }
        self.record(&o, &f, true, "", ok, Why::Incoming);
    }

    /// Relee la configuración si ha cambiado y corta lo que acaba de quedar prohibido
    fn reload(&mut self) {
        let sig = fs::metadata(crate::CONF).ok().and_then(|m| Some((m.modified().ok()?, m.len()))); if sig == self.conf_sig { return; }
        self.conf_sig = sig; self.conf = crate::load();
        self.nets = self.conf.dest.iter().filter_map(|d| match d.split_once('/') { Some((a, n)) => Some((a.parse().ok()?, n.parse().ok()?)), None => d.parse::<IpAddr>().ok().map(|a| (a, if a.is_ipv4() { 32 } else { 128 })) }).collect();
        let c = &self.conf; self.once.retain(|e, _| !c.apps.contains_key(e) || c.apps[e] == Rule::Ask);
        // lo que se estaba preguntando puede tener ya respuesta
        let mut i = 0; while i < self.asks.len() { let a = &self.asks[i]; match self.decide(&a.owner, &a.flow, &a.packets.first().map(|p| p.2.clone()).unwrap_or_default()) { Some((ok, _)) => { self.answer(i, Some(ok)); self.once.remove(&self.conns.front().map(|c| c.owner.exe.clone()).unwrap_or_default()); } None => i += 1 } }
        let mut cut = vec![];
        for k in 0..self.conns.len() {
            let c = &self.conns[k]; if !c.ok { continue; }
            let bad = if c.inc { !self.conf.recv.contains(&c.owner.exe) && c.why == Why::Incoming || self.conf.apps.get(&c.owner.exe) == Some(&Rule::Block) }
                else { matches!(self.decide(&c.owner, &Flow { tcp: c.tcp, src: c.ip, sport: 0, dst: c.ip, dport: c.port }, &c.domain), Some((false, w)) if w != Why::Answer) };
            if bad { let c = &mut self.conns[k]; cut.push((c.inc, c.tcp, c.ip, c.port, std::mem::take(&mut c.local))); }
        }
        if !cut.is_empty() { std::thread::spawn(move || for (inc, tcp, ip, port, local) in cut { for l in local {
            let mut a = vec!["-K".to_string(), if tcp { "-t" } else { "-u" }.into(), "dst".into(), ip.to_string(), "and".into(), "sport".into(), "=".into(), format!(":{l}")]; if !inc { a.extend(["and", "dport", "="].map(String::from)); a.push(format!(":{port}")); }
            let _ = Command::new("/usr/sbin/ss").args(a).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        } }); }
    }
    fn load_list(&mut self) {
        let m = fs::metadata(LIST).ok().and_then(|m| m.modified().ok());
        if !self.conf.lists { if !self.trackers.is_empty() { self.trackers = HashSet::new(); } self.list_at = None; return; }
        if m.is_some() && m != self.list_at { self.trackers = hosts(&fs::read_to_string(LIST).unwrap_or_default()); self.list_at = m; self.list_state.clear(); }
    }
    fn status(&self) -> String {
        let p = crate::paused().unwrap_or(0);
        let mut s = format!("E\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", if self.conf.on { "si" } else { "no" }, p, if self.q.is_some() { "si" } else { "no" }, self.conf.new.name(), self.trackers.len(),
            self.list_at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()), if self.fetching { "descargando" } else { &self.list_state }, self.dns_blocked);
        for (e, a) in &self.apps { s += &format!("P\t{e}\t{}\t{}\t{}\t{}\n", a.first, a.last, a.ok, a.no); }
        for c in self.conns.iter().take(400) { s += &format!("C\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", c.at, c.owner.exe, c.owner.uid, if c.inc { "entra" } else { "sale" }, if c.tcp { "tcp" } else { "udp" }, c.ip, c.port, c.domain, if c.ok { "si" } else { "no" }, c.why.name(), c.n); }
        s + ".\n"
    }
    fn save(&mut self) {
        if !std::mem::take(&mut self.dirty) { return; }
        let t = self.apps.iter().map(|(e, a)| format!("{}\t{}\t{}\t{}\t{e}\n", a.first, a.last, a.ok, a.no)).collect::<String>();
        let f = format!("{DIR}/programas"); let _ = fs::write(format!("{f}.new"), t).and_then(|_| fs::rename(format!("{f}.new"), f));
    }
}

fn ask_line(a: &Ask) -> String { format!("Q\t{}\t{}\t{}\t{}\t{}\n", a.id, a.owner.exe, a.dest, a.flow.dport, if a.flow.tcp { "tcp" } else { "udp" }) }
fn apps(s: &str) -> BTreeMap<String, App> {
    s.lines().filter_map(|l| { let f: Vec<_> = l.splitn(5, '\t').collect(); let n = |i: usize| f.get(i)?.parse().ok(); Some((crate::path(f.get(4)?)?, App { first: n(0)?, last: n(1)?, ok: n(2)?, no: n(3)? })) }).collect()
}
/// Lista en formato «hosts»: «0.0.0.0 dominio»
fn hosts(s: &str) -> HashSet<Box<str>> {
    s.lines().filter_map(|l| { let mut f = l.split('#').next()?.split_ascii_whitespace(); if !matches!(f.next()?, "0.0.0.0" | "127.0.0.1") { return None; } crate::dest(f.next()?) }).filter(|d| d.parse::<IpAddr>().is_err()).map(Into::into).collect()
}

/// Descarga la lista si falta o tiene más de una semana
fn refresh(st: &Arc<Mutex<State>>) {
    let mut s = st.lock().unwrap(); let wait = if s.list_state.is_empty() { 3600 } else { 120 };
    if !s.conf.lists || s.fetching || s.tried.is_some_and(|t| t.elapsed().as_secs() < wait) { return; }
    if fs::metadata(LIST).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() < 7 * 86400) { return; }
    s.fetching = true; s.tried = Some(Instant::now()); drop(s); let st = st.clone();
    std::thread::spawn(move || {
        let tmp = format!("{LIST}.new");
        let ok = Command::new("/usr/bin/curl").args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "-m", "120", "--max-filesize", "30000000", "-A", "bfw", "-o", &tmp, LIST_URL]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        // una página de error o una descarga a medias no sustituye a la lista buena
        let good = ok && hosts(&fs::read_to_string(&tmp).unwrap_or_default()).len() > 5000 && fs::rename(&tmp, LIST).is_ok(); let _ = fs::remove_file(&tmp);
        let mut s = st.lock().unwrap(); s.fetching = false; s.list_state = if good { String::new() } else { "No se pudo descargar la lista. Se volverá a intentar.".into() };
    });
}

/// uid del otro lado y si es administrador (root o grupo wheel)
fn peer(s: &UnixStream) -> Option<(u32, bool)> {
    let mut c: libc::ucred = unsafe { std::mem::zeroed() }; let mut n = std::mem::size_of_val(&c) as libc::socklen_t;
    if unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut c as *mut _ as _, &mut n) } != 0 { return None; }
    let pw = fs::read_to_string("/etc/passwd").unwrap_or_default(); let gr = fs::read_to_string("/etc/group").unwrap_or_default();
    let user = pw.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.get(2).and_then(|u| u.parse().ok()) == Some(c.uid));
    let wheel = gr.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == "wheel" && f.len() > 3);
    Some((c.uid, c.uid == 0 || user.zip(wheel).is_some_and(|(u, w)| u.get(3) == w.get(2) || w[3].split(',').any(|m| m == u[0]))))
}
fn client(st: Arc<Mutex<State>>, s: UnixStream) {
    let Some((uid, admin)) = peer(&s) else { return }; let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    let Ok(mut out) = s.try_clone() else { return };
    // `take`: una línea sin fin no llena la memoria
    let mut r = BufReader::new(s); let mut l = String::new();
    loop {
        l.clear(); if !matches!(r.by_ref().take(200).read_line(&mut l), Ok(n) if n > 0) { return; }
        match l.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["todo"] if admin => { let t = st.lock().unwrap().status(); if out.write_all(t.as_bytes()).is_err() { return; } }
            ["todo"] => { if out.write_all(b"N\n.\n").is_err() { return; } }
            ["escuchar"] => {
                let mut g = st.lock().unwrap(); let Ok(o) = out.try_clone() else { return };
                for a in g.asks.iter().filter(|a| a.owner.uid == uid) { let _ = out.write_all(ask_line(a).as_bytes()); }
                if g.listeners.len() < 64 { g.listeners.push(Listener { uid, out: o }); }
            }
            ["respuesta", id, v @ ("si" | "no")] => { let mut g = st.lock().unwrap(); if let Some(i) = g.asks.iter().position(|a| a.id.to_string() == *id && (uid == 0 || a.owner.uid == uid)) { g.answer(i, Some(*v == "si")); } }
            _ => return,
        }
    }
}

pub fn run() -> Result<(), String> {
    if unsafe { libc::geteuid() } != 0 { return Err("necesita permisos de administrador".into()); }
    let _ = fs::create_dir_all(DIR); let _ = fs::set_permissions(DIR, fs::Permissions::from_mode(0o700));
    let q = Queue::open(&[(OUT, true), (IN, false), (DNS, true)]).map_err(|e| eprintln!("bfw: sin filtro por programa (¿kernel antiguo?): {e}")).ok();
    let st = Arc::new(Mutex::new(State { q, conf: Conf::default(), conf_sig: None, nets: vec![], trackers: HashSet::new(), list_state: String::new(), list_at: None, fetching: false, tried: None, names: HashMap::new(), conns: VecDeque::new(),
        apps: apps(&fs::read_to_string(format!("{DIR}/programas")).unwrap_or_default()), dirty: false, asks: vec![], once: HashMap::new(), next: 0, listeners: vec![], dns_blocked: 0 }));
    { let mut s = st.lock().unwrap(); s.reload(); s.load_list(); }
    let _ = fs::remove_file(SOCK); let l = UnixListener::bind(SOCK).map_err(|e| format!("{SOCK}: {e}"))?; let _ = fs::set_permissions(SOCK, fs::Permissions::from_mode(0o666));
    let s2 = st.clone(); std::thread::spawn(move || for c in l.incoming().flatten() { let st = s2.clone(); std::thread::spawn(move || client(st, c)); });
    let mut pr = Procs::default(); let mut buf = vec![0u8; 1 << 17]; let (mut fast, mut slow) = (Instant::now(), Instant::now()); let mut was = crate::paused().is_some();
    loop {
        match q { None => std::thread::sleep(Duration::from_millis(250)), Some(q) => for p in q.recv(&mut buf).map_err(|e| e.to_string())? {
            if p.queue == DNS { st.lock().unwrap().dns(p); continue; }
            let Some((f, _)) = net::packet(&p.data) else { if p.queue == IN { q.drop(&p) } else { q.accept(&p) } continue };
            if p.queue == IN { let o = pr.owner(f.tcp, (f.dst, f.dport), (f.src, f.sport), true); st.lock().unwrap().incoming(p, f, o); }
            else { let o = pr.owner(f.tcp, (f.src, f.sport), (f.dst, f.dport), false).unwrap_or(Owner { exe: String::new(), uid: 0 }); st.lock().unwrap().outgoing(p, f, o); }
        } }
        if fast.elapsed() > Duration::from_millis(250) {
            fast = Instant::now(); let mut s = st.lock().unwrap(); s.reload(); s.load_list();
            while let Some(i) = s.asks.iter().position(|a| a.at.elapsed() > WAIT) { s.answer(i, None); }
            // se acabó la pausa
            let p = crate::paused().is_some(); if was && !p { let c = s.conf.clone(); if let Err(e) = crate::apply(&c) { eprintln!("bfw: {e}"); } } was = p;
        }
        if slow.elapsed() > Duration::from_secs(10) {
            slow = Instant::now(); refresh(&st); let mut s = st.lock().unwrap(); s.save();
            if !s.once.is_empty() {
                let live: HashSet<String> = fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| net::exe(e.file_name().to_str()?.parse().ok()?)).collect();
                s.once.retain(|e, (ok, t)| if *ok { live.contains(e) } else { t.elapsed().as_secs() < 60 });
            }
        }
    }
}

/// bfw conexiones
pub fn show() -> Result<(), String> {
    let mut s = UnixStream::connect(SOCK).map_err(|_| "el servicio no está en marcha")?; s.write_all(b"todo\n").map_err(|e| e.to_string())?;
    for l in BufReader::new(s).lines().map_while(Result::ok) {
        let f: Vec<_> = l.split('\t').collect();
        match f[0] { "." => break, "N" => return Err("solo para administradores".into()),
            "C" => println!("{} {:5} {} {:<32} {}:{} {}{}", if f[9] == "si" { "✓" } else { "✗" }, f[4], f[5], if f[2].is_empty() { "(desconocido)" } else { f[2] }, if f[8].is_empty() { f[6] } else { f[8] }, f[7], if f[11] == "1" { String::new() } else { format!("×{} ", f[11]) }, f[10]), _ => {} }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn st(c: &str) -> State {
        let conf = crate::parse(c); let nets = conf.dest.iter().filter_map(|d| d.split_once('/').and_then(|(a, n)| Some((a.parse().ok()?, n.parse().ok()?)))).collect();
        State { q: None, conf, conf_sig: None, nets, trackers: hosts("# x\n0.0.0.0 ads.com\n127.0.0.1 localhost\n0.0.0.0 0.0.0.0\n0.0.0.0 t.b.org # y\n"), list_state: String::new(), list_at: None, fetching: false, tried: None, names: HashMap::new(), conns: VecDeque::new(), apps: BTreeMap::new(), dirty: false, asks: vec![], once: HashMap::new(), next: 0, listeners: vec![], dns_blocked: 0 }
    }
    fn o(e: &str, uid: u32) -> Owner { Owner { exe: e.into(), uid } }
    fn f(ip: &str, port: u16) -> Flow { Flow { tcp: true, src: "10.0.2.15".parse().unwrap(), sport: 5, dst: ip.parse().unwrap(), dport: port } }
    #[test]
    fn decisiones() {
        let s = st("nuevos=preguntar\nrastreadores=bloquear\napp=bloquear /b\napp=permitir /p\nbloquear=10.9.0.0/16\nbloquear=malo.net");
        assert_eq!(s.trackers.len(), 2);
        assert_eq!(s.decide(&o("/b", 0), &f("1.1.1.1", 443), ""), Some((false, Why::App)), "una regla manda también en lo del sistema");
        assert_eq!(s.decide(&o("/p", 1000), &f("1.1.1.1", 443), ""), Some((true, Why::App)));
        assert_eq!(s.decide(&o("/p", 1000), &f("10.9.3.4", 443), ""), Some((false, Why::Dest)));
        assert_eq!(s.decide(&o("/p", 1000), &f("1.1.1.1", 443), "a.malo.net"), Some((false, Why::Dest)));
        assert_eq!(s.decide(&o("/p", 1000), &f("1.1.1.1", 443), "x.ads.com"), Some((false, Why::Tracker)));
        for d in ["noads.com", "b.org", "com"] { assert!(s.blocked_name(d).is_none(), "{d}"); }
        assert_eq!(s.decide(&o("/n", 1000), &f("1.1.1.1", 443), ""), None);
        assert_eq!(s.decide(&o("/n", 1000), &f("1.1.1.1", 53), ""), Some((true, Why::New)));
        assert_eq!(s.decide(&o("/usr/sbin/dhcpcd", 0), &f("1.1.1.1", 443), ""), Some((true, Why::System)));
        assert_eq!(st("nuevos=bloquear").decide(&o("/n", 1000), &f("1.1.1.1", 443), ""), Some((false, Why::New)));
        assert_eq!(st("").decide(&o("/n", 1000), &f("1.1.1.1", 443), "ads.com"), Some((true, Why::Default)));
    }
    #[test]
    fn cuentas() {
        let mut s = st(""); for _ in 0..3 { s.record(&o("/x", 1000), &f("1.1.1.1", 443), false, "a.com", true, Why::Default); } s.record(&o("/x", 1000), &f("1.1.1.1", 443), false, "a.com", false, Why::App);
        assert_eq!((s.conns.len(), s.conns[1].n, s.apps["/x"].ok, s.apps["/x"].no), (2, 3, 3, 1)); assert!(s.status().ends_with("\n.\n"));
        for i in 0..1500u32 { s.record(&o(&format!("/{i}"), 1000), &f(&std::net::Ipv4Addr::from(i + 99999).to_string(), 443), false, "", true, Why::Default); } assert_eq!((s.conns.len(), s.apps.len()), (1000, 600));
        let t = s.apps.iter().map(|(e, a)| format!("{}\t{}\t{}\t{}\t{e}\n", a.first, a.last, a.ok, a.no)).collect::<String>(); assert_eq!(apps(&t), s.apps); assert!(apps("x\n1\t2\t3\n\t\t\t\t/a").is_empty());
    }
}

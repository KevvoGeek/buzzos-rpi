//! buzz-steam — Juegos de Steam con el aspecto de BuzzOS (Fluent / Windows 11).
//! La interfaz es nuestra; el trabajo lo hace Aurelia (cliente libre de Steam, GPL-3.0), que se usa con `--json`.
//! No es el cliente oficial de Valve ni lleva nada suyo: las carátulas se descargan de su CDN al verlas, como en cualquier cliente.
use buzz_apps::{button, fluent::{self, glyph}, human, root, run_app_as, theme, Kind, SearchField};
use gpui::{canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size, AnyElement, Bounds, Context, FontWeight, KeyDownEvent, SharedString, Window};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const AURELIA: &str = "/usr/bin/aurelia";
const CDN: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";
const STORE: &str = "https://store.steampowered.com/app";

/// Lo que se está haciendo con Aurelia (cada orden es un proceso)
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Op { List, Login, Install(u32), Uninstall(u32), Verify(u32), Play(u32), Search, Account, Proton, ProtonInstall(String), ProtonDefault(String), Logout, Stop(u32), Health, Reconnect }

enum Msg {
    /// línea JSON de eventos (stderr)
    Event(Op, Value),
    /// fin: código de salida y lo que escribió en stdout
    Done(Op, i32, String),
    /// carátula descargada
    Image(u32),
}

#[derive(Clone)]
struct Game { id: u32, name: String, installed: bool, minutes: u32, last: u32, header: String, hero: String, update: bool, path: Option<String> }
#[derive(Clone)]
struct StoreRow { id: u32, name: String, price: String, discount: u32, date: String, platforms: String }
#[derive(Clone, Default)]
struct Job { verb: &'static str, pct: f32, speed: u64, eta: Option<u64>, state: String }

#[derive(Clone, Copy, PartialEq)]
enum Tab { Library, Store, Settings }
#[derive(Clone, PartialEq)]
enum Stage { Form, Waiting(String), Code(String), Qr(Vec<Vec<bool>>) }
#[derive(Clone, Copy, PartialEq)]
enum Screen { Starting, Login, Main }

struct Steam {
    screen: Screen,
    tab: Tab,
    games: Vec<Game>,
    only_installed: bool,
    find: SearchField,
    selected: Option<u32>,
    msg: Option<(bool, SharedString)>,
    // inicio de sesión
    user: SearchField,
    pass: SearchField,
    code: SearchField,
    stage: Stage,
    stdin: Option<ChildStdin>,
    // trabajos en marcha
    running: HashSet<Op>,
    jobs: HashMap<u32, Job>,
    // tienda y ajustes
    shop: SearchField,
    results: Vec<StoreRow>,
    account: Vec<(String, String)>,
    proton: Option<(String, Vec<String>, Vec<String>)>,
    // carátulas
    asked: HashSet<u32>,
    have: HashSet<u32>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    focus: gpui::FocusHandle,
    /// --qr: empieza directamente con el código QR (para probar sin cuenta)
    auto_qr: bool,
}

fn cache() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"));
    base.join("buzz-steam")
}
fn header_file(id: u32) -> PathBuf { cache().join(format!("{id}.jpg")) }

/// Ejecuta `aurelia --json ARGS` en otro hilo: los eventos de stderr y el resultado llegan por el canal.
fn spawn(tx: &Sender<Msg>, op: Op, args: Vec<String>, env: Vec<(String, String)>, want_stdin: bool) -> Option<ChildStdin> {
    let mut c = Command::new(AURELIA);
    c.arg("--json").args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if want_stdin { Stdio::piped() } else { Stdio::null() });
    for (k, v) in env { c.env(k, v); }
    let mut ch = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => { let _ = tx.send(Msg::Done(op, -1, format!("{{\"error\":\"No se puede ejecutar Aurelia: {e}\"}}"))); return None; }
    };
    let stdin = ch.stdin.take();
    let (err, mut out) = (ch.stderr.take().unwrap(), ch.stdout.take().unwrap());
    let (t1, o1) = (tx.clone(), op.clone());
    std::thread::spawn(move || for l in BufReader::new(err).lines().map_while(Result::ok) {
        if let Ok(v) = serde_json::from_str::<Value>(l.trim()) { if v.is_object() { let _ = t1.send(Msg::Event(o1.clone(), v)); } }
    });
    let t2 = tx.clone();
    std::thread::spawn(move || {
        let mut s = String::new(); let _ = out.read_to_string(&mut s);
        let code = ch.wait().ok().and_then(|st| st.code()).unwrap_or(-1);
        let _ = t2.send(Msg::Done(op, code, s));
    });
    stdin
}

/// El mensaje de error de Aurelia, en castellano cuando lo conocemos
fn error_of(out: &str, code: i32) -> String {
    let v = out.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).find(|v| v.get("error").is_some());
    let kind = v.as_ref().and_then(|v| v["type"].as_str()).unwrap_or("");
    let es = match kind {
        "auth_required" => "Tienes que iniciar sesión otra vez.",
        "login_denied" => "Steam ha rechazado el inicio de sesión: revisa el usuario, la contraseña o el código.",
        "login_expired" => "El código ha caducado: vuelve a intentarlo.",
        "rate_limited" => "Steam pide esperar un poco antes de volver a intentarlo.",
        "network_timeout" | "offline" => "No hay conexión con Steam. Comprueba la red.",
        "disk_full" => "No queda espacio en el disco para este juego.",
        "access_denied" => "Esta cuenta no tiene permiso para jugar a ese juego.",
        "not_found" => "No se ha encontrado.",
        _ => "",
    };
    if !es.is_empty() { return es.into(); }
    // errores de Steam que llegan dentro del texto (steam-vent)
    let raw = v.as_ref().and_then(|v| v["error"].as_str()).unwrap_or("");
    for (k, t) in [("InvalidPassword", "El nombre de cuenta o la contraseña no son correctos."), ("RateLimitExceeded", "Demasiados intentos: espera unos minutos antes de volver a probar."),
        ("AccountLoginDeniedThrottle", "Demasiados intentos: espera unos minutos antes de volver a probar."), ("InvalidLoginAuthCode", "El código de Steam Guard no es correcto."),
        ("TwoFactorCodeMismatch", "El código de Steam Guard no es correcto."), ("ExpiredLoginAuthCode", "El código ha caducado: pide uno nuevo."), ("AccountDisabled", "Esta cuenta de Steam está desactivada."),
        ("ServiceUnavailable", "Los servidores de Steam no responden ahora mismo. Prueba más tarde."), ("Network error", "No se ha podido hablar con Steam. Comprueba la conexión.")] {
        if raw.contains(k) { return t.into(); }
    }
    if raw.chars().count() > 160 { return format!("{}…", raw.chars().take(160).collect::<String>()); }
    v.and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| format!("Aurelia terminó con el código {code}."))
}

fn horas(min: u32) -> String {
    match min { 0 => "Sin jugar".into(), m if m < 60 => format!("{m} min jugados"), m => format!("{:.1} h jugadas", m as f32 / 60.) }
}

impl Steam {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = channel();
        let mut find = SearchField::new("Buscar en la biblioteca", cx); find.width = 420.;
        let mut user = SearchField::new("Nombre de cuenta", cx); user.width = 320.;
        let mut pass = SearchField::new("Contraseña", cx); pass.width = 320.; pass.secret = true;
        let mut code = SearchField::new("Código de Steam Guard", cx); code.width = 320.;
        let mut shop = SearchField::new("Buscar juegos en la tienda de Steam", cx); shop.width = 420.;
        let have = std::fs::read_dir(cache()).into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".jpg")?.parse().ok()).collect();
        let mut s = Steam { screen: Screen::Starting, tab: Tab::Library, games: vec![], only_installed: false, find, selected: None, msg: None,
            user, pass, code, stage: Stage::Form, stdin: None, running: HashSet::new(), jobs: HashMap::new(), shop, results: vec![], account: vec![],
            proton: None, asked: HashSet::new(), have, tx, rx, focus: cx.focus_handle(), auto_qr: std::env::args().any(|a| a == "--qr") };
        s.run(Op::Health, &["login", "--health"]);
        // los mensajes de los hilos se recogen cinco veces por segundo
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            if this.update(cx, |s, cx| if s.poll() { cx.notify(); }).is_err() { break; }
        }).detach();
        s
    }

    fn run(&mut self, op: Op, args: &[&str]) {
        if self.running.contains(&op) { return; }
        self.running.insert(op.clone());
        spawn(&self.tx, op, args.iter().map(|a| a.to_string()).collect(), vec![], false);
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(m) = self.rx.try_recv() { changed = true; match m {
            Msg::Image(id) => { self.have.insert(id); }
            Msg::Event(op, v) => self.event(op, v),
            Msg::Done(op, code, out) => { self.running.remove(&op); self.done(op, code, out); }
        } }
        changed
    }

    fn event(&mut self, op: Op, v: Value) {
        match (op, v["event"].as_str().unwrap_or("")) {
            (Op::Login, "guard_required") => match v["type"].as_str().unwrap_or("") {
                "device_confirmation" => self.stage = Stage::Waiting("Abre la app de Steam en el móvil y aprueba el inicio de sesión.".into()),
                t => { self.stage = Stage::Code(if t == "email" { "Te hemos enviado un código por correo electrónico." } else { "Escribe el código de la app de Steam del móvil." }.into()); self.code.text.clear(); }
            },
            (Op::Login, "awaiting_confirmation") if self.stage == Stage::Form => self.stage = Stage::Waiting("Conectando con Steam…".into()),
            (Op::Login, "qr_challenge") => if let Some(u) = v["url"].as_str() { self.stage = Stage::Qr(buzz_apps::phone::qr(u)); },
            (Op::Login, "qr_scanned") => self.stage = Stage::Waiting("Código escaneado: aprueba el inicio de sesión en el móvil.".into()),
            (Op::Install(id) | Op::Verify(id), "progress") => {
                let j = self.jobs.entry(id).or_default();
                j.pct = v["percent"].as_f64().unwrap_or(0.) as f32; j.speed = v["speed_bps"].as_u64().unwrap_or(0);
                j.eta = v["eta_seconds"].as_u64(); j.state = v["state"].as_str().unwrap_or("").into();
            }
            _ => {}
        }
    }

    fn done(&mut self, op: Op, code: i32, out: String) {
        let ok = code == 0;
        match op {
            Op::List => {
                if code == 77 || (!ok && error_of(&out, code).contains("iniciar sesión")) { self.screen = Screen::Login; self.stage = Stage::Form; if std::mem::take(&mut self.auto_qr) { self.login(true); } return; }
                if !ok { self.screen = Screen::Main; self.msg = Some((false, error_of(&out, code).into())); return; }
                let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
                self.games = v.as_array().into_iter().flatten().filter(|g| matches!(g["type"].as_str(), None | Some("game") | Some("Game") | Some("demo") | Some("Demo")))
                    .filter_map(|g| Some(Game {
                        id: g["app_id"].as_u64()? as u32, name: g["name"].as_str().unwrap_or("?").into(), installed: g["is_installed"].as_bool().unwrap_or(false),
                        minutes: g["playtime_forever_minutes"].as_u64().unwrap_or(0) as u32, last: g["last_played"].as_u64().unwrap_or(0) as u32,
                        header: g["assets"]["header"].as_str().map(str::to_string).unwrap_or_else(|| format!("{CDN}/{}/header.jpg", g["app_id"])),
                        hero: g["assets"]["hero"].as_str().unwrap_or("").into(), update: g["update_available"].as_bool().unwrap_or(false),
                        path: g["install_path"].as_str().map(str::to_string),
                    })).collect();
                self.games.sort_by(|a, b| b.installed.cmp(&a.installed).then(b.last.cmp(&a.last)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                self.screen = Screen::Main;
            }
            Op::Login => {
                self.stdin = None; self.pass.text.clear(); self.code.text.clear();
                if ok { self.stage = Stage::Form; self.screen = Screen::Starting; self.msg = Some((true, "Sesión iniciada".into())); self.run(Op::Reconnect, &["login", "--reconnect"]); }
                else { self.stage = Stage::Form; self.msg = Some((false, error_of(&out, code).into())); }
            }
            Op::Install(id) | Op::Verify(id) | Op::Uninstall(id) => {
                self.jobs.remove(&id);
                let n = self.name(id);
                self.msg = Some(if ok { (true, match op { Op::Install(_) => format!("{n} está listo para jugar"), Op::Verify(_) => format!("Los archivos de {n} están bien"), _ => format!("{n} se ha desinstalado") }.into()) } else { (false, error_of(&out, code).into()) });
                self.run(Op::List, &["list"]);
            }
            Op::Play(id) => if !ok { self.msg = Some((false, format!("{}: {}", self.name(id), error_of(&out, code)).into())); },
            Op::Search => {
                let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
                if !ok { self.msg = Some((false, error_of(&out, code).into())); }
                self.results = v["results"].as_array().into_iter().flatten().filter_map(|r| Some(StoreRow {
                    id: r["app_id"].as_u64()? as u32, name: r["name"].as_str().unwrap_or("?").into(),
                    price: if r["is_free"].as_bool() == Some(true) { "Gratis".into() } else { r["price"].as_str().unwrap_or("—").into() },
                    discount: r["discount_pct"].as_u64().unwrap_or(0) as u32, date: r["release_date"].as_str().unwrap_or("").into(),
                    platforms: r["platforms"].as_array().map(|p| p.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| r["platforms"].to_string().replace(['{', '}', '"'], "")),
                })).collect();
            }
            Op::Account => {
                let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
                self.account = v.as_object().into_iter().flatten().filter_map(|(k, v)| match v { Value::String(s) => Some((k.clone(), s.clone())), Value::Number(n) => Some((k.clone(), n.to_string())), Value::Bool(b) => Some((k.clone(), if *b { "sí" } else { "no" }.into())), _ => None }).collect();
            }
            Op::Proton => {
                let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
                let names = |k: &str| -> Vec<String> { v[k].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str().or(x.as_str()).map(str::to_string)).collect() };
                self.proton = Some((v["default"].as_str().unwrap_or("").into(), names("installed"), names("available")));
            }
            Op::ProtonInstall(n) | Op::ProtonDefault(n) => { self.msg = Some(if ok { (true, format!("{n}: hecho").into()) } else { (false, error_of(&out, code).into()) }); self.run(Op::Proton, &["proton", "list"]); }
            Op::Stop(_) => {}
            // tanto si había proceso de sesión como si no, después se carga la biblioteca
            Op::Reconnect => self.run(Op::List, &["list"]),
            Op::Health => {
                let v: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
                // con una sesión guardada pero sin red, se ve la biblioteca igualmente
                if v["logged_in"].as_bool() == Some(true) || v["account"].is_string() { self.run(Op::List, &["list"]); }
                else { self.screen = Screen::Login; self.stage = Stage::Form; if std::mem::take(&mut self.auto_qr) { self.login(true); } }
            }
            Op::Logout => { self.games.clear(); self.account.clear(); self.screen = Screen::Login; self.stage = Stage::Form; }
        }
    }

    fn name(&self, id: u32) -> String { self.games.iter().find(|g| g.id == id).map(|g| g.name.clone()).or_else(|| self.results.iter().find(|r| r.id == id).map(|r| r.name.clone())).unwrap_or(format!("App {id}")) }

    fn login(&mut self, qr: bool) {
        if self.running.contains(&Op::Login) { return; }
        let u = self.user.text.trim().to_string();
        if !qr && (u.is_empty() || self.pass.text.is_empty()) { self.msg = Some((false, "Escribe el nombre de cuenta y la contraseña.".into())); return; }
        self.msg = None; self.running.insert(Op::Login);
        self.stage = Stage::Waiting(if qr { "Pidiendo el código a Steam…" } else { "Conectando con Steam…" }.into());
        // la contraseña va por el entorno, no en la línea de órdenes (que ve cualquiera con ps)
        // sin el proceso de sesión de Aurelia: a él no le llega el entorno (la contraseña) ni la entrada del código;
        // al terminar se le pide que recargue la sesión guardada
        let solo = ("AURELIA_NO_DAEMON".to_string(), "1".to_string());
        self.stdin = if qr { spawn(&self.tx, Op::Login, vec!["login".into(), "--qr".into()], vec![solo], true) }
            else { spawn(&self.tx, Op::Login, vec!["login".into(), "-u".into(), u], vec![solo, ("AURELIA_PASSWORD".into(), self.pass.text.clone())], true) };
    }
    fn send_code(&mut self) {
        let c = self.code.text.trim().to_uppercase();
        if c.is_empty() { return; }
        if let Some(s) = self.stdin.as_mut() { let _ = writeln!(s, "{c}"); let _ = s.flush(); }
        self.stage = Stage::Waiting("Comprobando el código…".into());
    }
    fn cancel_login(&mut self) {
        if let Some(mut s) = self.stdin.take() { let _ = writeln!(s, "cancel"); }
        self.stage = Stage::Form;
    }

    fn act(&mut self, op: Op) {
        let id = match &op { Op::Install(i) | Op::Uninstall(i) | Op::Verify(i) | Op::Play(i) => *i, _ => 0 };
        let s = id.to_string();
        match &op {
            Op::Install(_) => { self.jobs.insert(id, Job { verb: "Instalando", ..Default::default() }); self.run(op, &["install", &s]); }
            Op::Verify(_) => { self.jobs.insert(id, Job { verb: "Comprobando", ..Default::default() }); self.run(op, &["verify", &s]); }
            Op::Uninstall(_) => self.run(op, &["uninstall", &s]),
            Op::Play(_) => { self.msg = Some((true, format!("Abriendo {}…", self.name(id)).into())); self.run(op, &["play", &s]); }
            _ => {}
        }
    }

    /// Descarga las carátulas que se van a ver (como mucho 6 a la vez)
    fn want_image(&mut self, id: u32, url: &str) {
        if self.have.contains(&id) || self.asked.contains(&id) || self.asked.len() - self.have.len().min(self.asked.len()) > 6 { return; }
        self.asked.insert(id);
        let (tx, url) = (self.tx.clone(), url.to_string());
        std::thread::spawn(move || {
            let f = header_file(id); let _ = std::fs::create_dir_all(cache());
            let tmp = f.with_extension("part");
            let ok = Command::new("curl").args(["-fsSL", "--max-time", "30", "-o"]).arg(&tmp).arg(&url).status().is_ok_and(|s| s.success());
            if ok && std::fs::rename(&tmp, &f).is_ok() { let _ = tx.send(Msg::Image(id)); } else { let _ = std::fs::remove_file(&tmp); }
        });
    }

    fn art(&mut self, id: u32, url: &str, w: f32, h: f32) -> AnyElement {
        if self.have.contains(&id) { return gpui::img(header_file(id)).w(px(w)).h(px(h)).flex_none().into_any_element(); }
        self.want_image(id, url);
        let c = [0x1b4f72, 0x4a235a, 0x0e6251, 0x7e5109, 0x283747, 0x641e16][(id % 6) as usize];
        div().w(px(w)).h(px(h)).flex_none().bg(linear_gradient(135., linear_color_stop(rgb(c), 0.), linear_color_stop(rgb(theme::mix(c, 0x000000, 0.6)), 1.)))
            .flex().items_center().justify_center().child(glyph("play", 28.).text_color(rgba(0xffffff66))).into_any_element()
    }
}

fn rail(id: &'static str, icon: &str, label: &str, on: bool) -> gpui::Stateful<gpui::Div> {
    div().id(id).relative().w(px(64.)).h(px(56.)).flex().flex_col().items_center().justify_center().gap_1().rounded(px(6.)).cursor_pointer()
        .when(on, |d| d.bg(fluent::subtle())).hover(|s| s.bg(fluent::subtle()))
        .when(on, |d| d.child(div().absolute().left(px(0.)).top(px(18.)).w(px(3.)).h(px(20.)).rounded_full().bg(theme::accent())))
        .child(glyph(icon, 20.).when(on, |g| g.text_color(theme::accent())))
        .child(div().text_size(px(11.)).text_color(if on { theme::text() } else { fluent::text2() }).child(label.to_string()))
}

fn qr_view(q: Vec<Vec<bool>>) -> AnyElement {
    let n = q.len(); let m = 6.; let side = (n as f32 + 8.) * m;
    div().size(px(side)).flex_none().rounded(px(8.)).bg(rgb(0xffffff)).child(canvas(|_, _, _| (), move |b: Bounds<gpui::Pixels>, _, w, _| {
        for (y, r) in q.iter().enumerate() { for (x, on) in r.iter().enumerate() { if *on {
            w.paint_quad(fill(Bounds::new(point(b.origin.x + px((x as f32 + 4.) * m), b.origin.y + px((y as f32 + 4.) * m)), size(px(m), px(m))), rgb(0x000000)));
        } } }
    }).size_full()).into_any_element()
}

impl Steam {
    fn login_view(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.running.contains(&Op::Login);
        let body: AnyElement = match self.stage.clone() {
            Stage::Form => div().flex().flex_col().gap_3()
                .child(div().text_sm().text_color(fluent::text2()).child("Nombre de cuenta"))
                .child(self.user.render(window))
                .child(div().text_sm().text_color(fluent::text2()).child("Contraseña"))
                .child(self.pass.render(window))
                .child(div().flex().gap_2().mt_2()
                    .child(button("entrar", "Iniciar sesión", Kind::Primary).w(px(160.)).on_click(cx.listener(|s, _, _, cx| { s.login(false); cx.notify(); })))
                    .child(button("qr", "Con el móvil (QR)", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.login(true); cx.notify(); }))))
                .into_any_element(),
            Stage::Code(t) => div().flex().flex_col().gap_3()
                .child(div().text_sm().child(t)).child(self.code.render(window))
                .child(div().flex().gap_2().mt_2()
                    .child(button("enviar", "Continuar", Kind::Primary).w(px(160.)).on_click(cx.listener(|s, _, _, cx| { s.send_code(); cx.notify(); })))
                    .child(button("cancelar", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.cancel_login(); cx.notify(); }))))
                .into_any_element(),
            Stage::Qr(q) => div().flex().gap_6().items_center()
                .child(qr_view(q))
                .child(div().flex().flex_col().gap_3().w(px(280.))
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Escanea el código"))
                    .child(div().text_sm().text_color(fluent::text2()).child("Abre la app de Steam en el móvil, toca el escudo de Steam Guard y escanea este código."))
                    .child(button("cancelar", "Cancelar", Kind::Normal).w(px(120.)).on_click(cx.listener(|s, _, _, cx| { s.cancel_login(); cx.notify(); }))))
                .into_any_element(),
            Stage::Waiting(t) => div().flex().flex_col().gap_3()
                .child(div().text_sm().child(t))
                .child(div().h(px(4.)).w(px(320.)).rounded_full().bg(fluent::subtle()).child(div().h_full().w(px(110.)).rounded_full().bg(theme::accent())))
                .when(busy, |d| d.child(button("cancelar", "Cancelar", Kind::Normal).w(px(120.)).on_click(cx.listener(|s, _, _, cx| { s.cancel_login(); cx.notify(); }))))
                .into_any_element(),
        };
        div().flex_1().flex().items_center().justify_center()
            .bg(linear_gradient(150., linear_color_stop(rgb(theme::mix(theme::accent_hex(), 0x000000, 0.7)), 0.), linear_color_stop(rgb(0x1c1c1c), 1.)))
            .child(fluent::card().p_8().gap_4().w(px(560.))
                .child(div().flex().items_center().gap_3()
                    .child(gpui::img(PathBuf::from("/usr/share/icons/hicolor/scalable/apps/buzz-steam.svg")).size(px(40.)))
                    .child(div().flex().flex_col()
                        .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child("Inicia sesión en Steam"))
                        .child(div().text_xs().text_color(fluent::text2()).child("Cliente no oficial para BuzzOS · funciona con Aurelia"))))
                .when_some(self.msg.clone().filter(|m| !m.0), |d, (_, t)| d.child(fluent::info_bar(fluent::Severity::Error, t)))
                .child(body)
                .child(div().mt_2().text_xs().text_color(fluent::text3()).child("Tu contraseña va directa a los servidores de Steam; BuzzOS no la guarda. La sesión queda en ~/.config/Aurelia.")))
            .into_any_element()
    }

    fn card(&mut self, g: &Game, cx: &mut Context<Self>) -> AnyElement {
        let id = g.id;
        let job = self.jobs.get(&id).cloned();
        let art = self.art(id, &g.header.clone(), 230., 107.);
        div().id(("g", id as usize)).w(px(230.)).flex().flex_col().rounded(px(8.)).overflow_hidden().cursor_pointer()
            .bg(fluent::card_bg()).border_1().border_color(rgba(0x0000004d)).hover(|s| s.bg(rgb(0x323232)))
            .on_click(cx.listener(move |s, _, _, cx| { s.selected = Some(id); cx.notify(); }))
            .child(art)
            .child(div().p_3().flex().flex_col().gap_1()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().child(g.name.clone()))
                .child(match job {
                    Some(j) => div().flex().flex_col().gap_1().child(div().text_xs().text_color(theme::accent()).child(format!("{} · {:.0} %", j.verb, j.pct)))
                        .child(div().h(px(3.)).w_full().rounded_full().bg(fluent::subtle()).child(div().h_full().w(px(204. * j.pct / 100.)).rounded_full().bg(theme::accent()))),
                    None => div().text_xs().text_color(if g.update { theme::accent() } else { fluent::text2() })
                        .child(if g.update { "Actualización disponible".to_string() } else if g.installed { format!("Instalado · {}", horas(g.minutes)) } else { "No instalado".to_string() }),
                }))
            .into_any_element()
    }

    fn library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let q = self.find.text.trim().to_lowercase();
        let list: Vec<Game> = self.games.iter().filter(|g| !self.only_installed || g.installed).filter(|g| q.is_empty() || g.name.to_lowercase().contains(&q)).cloned().collect();
        let n_inst = self.games.iter().filter(|g| g.installed).count();
        let recent: Vec<Game> = if q.is_empty() && !self.only_installed { let mut r: Vec<Game> = self.games.iter().filter(|g| g.last > 0).cloned().collect(); r.sort_by(|a, b| b.last.cmp(&a.last)); r.truncate(4); r } else { vec![] };
        let only = self.only_installed;
        let cards: Vec<AnyElement> = list.iter().map(|g| self.card(g, cx)).collect();
        let recent_cards: Vec<AnyElement> = recent.iter().map(|g| self.card(g, cx)).collect();
        div().flex().flex_col().gap_3()
            .child(div().flex().items_center().gap_3()
                .child(div().flex_1().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Biblioteca"))
                .child(button("todos", format!("Todos ({})", self.games.len()), if only { Kind::Normal } else { Kind::Primary }).on_click(cx.listener(|s, _, _, cx| { s.only_installed = false; cx.notify(); })))
                .child(button("inst", format!("Instalados ({n_inst})"), if only { Kind::Primary } else { Kind::Normal }).on_click(cx.listener(|s, _, _, cx| { s.only_installed = true; cx.notify(); })))
                .child(fluent::command("refresh", "refresh", None).on_click(cx.listener(|s, _, _, cx| { s.run(Op::List, &["list"]); cx.notify(); }))))
            .when(self.running.contains(&Op::List) && self.games.is_empty(), |d| d.child(div().text_sm().text_color(fluent::text2()).child("Cargando tu biblioteca…")))
            .when(!recent_cards.is_empty(), |d| d.child(fluent::section("Jugado hace poco").mt_0()).child(div().flex().flex_wrap().gap_3().children(recent_cards)))
            .child(fluent::section(if q.is_empty() { "Todos los juegos".to_string() } else { format!("Resultados de «{}»", self.find.text.trim()) }))
            .when(list.is_empty() && !self.running.contains(&Op::List), |d| d.child(div().text_sm().text_color(fluent::text2()).child("No hay juegos que mostrar.")))
            .child(div().flex().flex_wrap().gap_3().children(cards))
            .into_any_element()
    }

    fn detail(&mut self, g: Game, cx: &mut Context<Self>) -> AnyElement {
        let id = g.id;
        let job = self.jobs.get(&id).cloned();
        let playing = self.running.contains(&Op::Play(id));
        let busy = job.is_some() || self.running.contains(&Op::Uninstall(id));
        let art = self.art(id, &g.header.clone(), 460., 215.);
        div().flex().flex_col().gap_4()
            .child(div().child(fluent::command("back", "back", Some("Biblioteca")).on_click(cx.listener(|s, _, _, cx| { s.selected = None; cx.notify(); }))))
            .child(div().flex().gap_6().items_start()
                .child(div().rounded(px(8.)).overflow_hidden().flex_none().child(art))
                .child(div().flex().flex_col().gap_3().flex_1().min_w_0()
                    .child(div().text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).child(g.name.clone()))
                    .child(div().text_sm().text_color(fluent::text2()).child(format!("{} · {}", horas(g.minutes), if g.installed { "instalado" } else { "no instalado" })))
                    .child(div().flex().gap_2().mt_2()
                        .when(g.installed && !busy, |d| d.child(button("jugar", if playing { "Jugando…" } else { "Jugar" }, Kind::Primary).w(px(170.))
                            .on_click(cx.listener(move |s, _, _, cx| { if !s.running.contains(&Op::Play(id)) { s.act(Op::Play(id)); } cx.notify(); }))))
                        .when(playing, |d| d.child(button("parar", "Cerrar el juego", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { let i = id.to_string(); s.run(Op::Stop(id), &["stop", &i]); cx.notify(); }))))
                        .when(!g.installed && !busy, |d| d.child(button("instalar", "Instalar", Kind::Primary).w(px(170.)).on_click(cx.listener(move |s, _, _, cx| { s.act(Op::Install(id)); cx.notify(); }))))
                        .when(g.update && !busy, |d| d.child(button("actualizar", "Actualizar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.act(Op::Install(id)); cx.notify(); }))))
                        .when(g.installed && !busy && !playing, |d| d
                            .child(button("verificar", "Comprobar archivos", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.act(Op::Verify(id)); cx.notify(); })))
                            .child(button("quitar", "Desinstalar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.act(Op::Uninstall(id)); cx.notify(); })))))
                    .when_some(job, |d, j| d.child(fluent::card().p_4().gap_2()
                        .child(div().flex().text_sm().child(div().flex_1().child(format!("{} · {}", j.verb, match j.state.as_str() { "queued" => "en cola", "verifying" => "comprobando", "moving" => "moviendo", _ => "descargando" })))
                            .child(format!("{:.1} %", j.pct)))
                        .child(div().h(px(4.)).w_full().rounded_full().bg(fluent::subtle()).child(div().h_full().w(gpui::relative(j.pct / 100.)).rounded_full().bg(theme::accent())))
                        .child(div().text_xs().text_color(fluent::text2()).child(format!("{}/s{}", human(j.speed), j.eta.map(|e| format!(" · quedan {} min", e.div_ceil(60))).unwrap_or_default())))))))
            .child(fluent::section("Información"))
            .child(fluent::card().p_4().flex_row().flex_wrap().gap_y_4()
                .child(info("Identificador", id.to_string()))
                .child(info("Tiempo de juego", horas(g.minutes)))
                .child(info("Carpeta", g.path.clone().unwrap_or("—".into())))
                .child(div().w(px(220.)).flex().flex_col().gap(px(2.)).child(div().text_xs().text_color(fluent::text2()).child("Página de la tienda"))
                    .child(div().id("web").text_sm().text_color(theme::accent()).cursor_pointer().child("Abrir en el navegador")
                        .on_click(move |_, _, _| { let _ = Command::new("xdg-open").arg(format!("{STORE}/{id}")).spawn(); }))))
            .into_any_element()
    }

    fn store(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.results.clone();
        let owned: HashSet<u32> = self.games.iter().map(|g| g.id).collect();
        let mut items = vec![];
        for (i, r) in rows.iter().enumerate() {
            let (id, mine) = (r.id, owned.contains(&r.id));
            let art = self.art(id, &format!("{CDN}/{id}/header.jpg"), 184., 69.);
            items.push(div().id(("s", i)).child(fluent::card().flex_row().items_center().gap_4().p_2().pr_4().hover(|s| s.bg(rgb(0x323232)))
                .child(div().rounded(px(4.)).overflow_hidden().child(art))
                .child(div().flex().flex_col().flex_1().min_w_0().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(r.name.clone()))
                    .child(div().text_xs().text_color(fluent::text2()).child(format!("{}{}", r.date, if r.platforms.is_empty() { String::new() } else { format!(" · {}", r.platforms) }))))
                .when(r.discount > 0, |d| d.child(div().px_2().py(px(2.)).rounded(px(4.)).bg(rgb(0x4c6b22)).text_xs().text_color(rgb(0xbeee11)).child(format!("-{} %", r.discount))))
                .child(div().w(px(90.)).text_sm().child(r.price.clone()))
                .child(if mine { button(format!("ver{i}"), "En tu biblioteca", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.tab = Tab::Library; s.selected = Some(id); cx.notify(); })) }
                    else { button(format!("web{i}"), "Ver en la tienda", Kind::Normal).on_click(move |_, _, _| { let _ = Command::new("xdg-open").arg(format!("{STORE}/{id}")).spawn(); }) })).into_any_element());
        }
        div().flex().flex_col().gap_3()
            .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Tienda"))
            .child(div().flex().gap_2().items_center().child(fluent::search_box(&self.shop, window))
                .child(button("buscar", "Buscar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.search(); cx.notify(); }))))
            .child(div().text_xs().text_color(fluent::text3()).child("Las compras se hacen en la web de Steam; al terminar, el juego aparece en tu biblioteca."))
            .when(self.running.contains(&Op::Search), |d| d.child(div().text_sm().text_color(fluent::text2()).child("Buscando…")))
            .children(items)
            .into_any_element()
    }
    fn search(&mut self) { let q = self.shop.text.trim().to_string(); if !q.is_empty() { self.run(Op::Search, &["search", &q, "--count", "25", "--lang", "spanish"]); } }

    fn settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.account.is_empty() { self.run(Op::Account, &["account"]); }
        if self.proton.is_none() { self.run(Op::Proton, &["proton", "list"]); }
        let (def, inst, avail) = self.proton.clone().unwrap_or_default();
        let ge: Vec<String> = avail.iter().filter(|a| !inst.contains(a)).take(4).cloned().collect();
        div().flex().flex_col().gap_2()
            .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).mb_2().child("Ajustes"))
            .child(fluent::section("Cuenta").mt_0())
            .child(fluent::card().p_4().gap_2()
                .children(self.account.iter().filter(|(k, _)| !k.contains("token")).take(8).map(|(k, v)| div().flex().text_sm().child(div().w(px(200.)).text_color(fluent::text2()).child(k.replace('_', " "))).child(v.clone())))
                .when(self.account.is_empty(), |d| d.child(div().text_sm().text_color(fluent::text2()).child("Cargando…")))
                .child(div().mt_2().child(button("salir", "Cerrar sesión", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.run(Op::Logout, &["logout"]); cx.notify(); })))))
            .child(fluent::section("Juegos de Windows (Proton)"))
            .child(fluent::card().p_4().gap_2()
                .child(div().text_sm().text_color(fluent::text2()).child("Los juegos que solo existen para Windows se abren con Proton. Instala uno y elígelo como predeterminado."))
                .child(div().text_sm().child(format!("Predeterminado: {}", if def.is_empty() { "ninguno" } else { &def })))
                .children(inst.iter().enumerate().map(|(i, n)| { let n2 = n.clone(); div().flex().items_center().gap_3().text_sm().child(div().flex_1().child(n.clone()))
                    .when(*n != def, |d| d.child(button(format!("def{i}"), "Usar por defecto", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.run(Op::ProtonDefault(n2.clone()), &["proton", "default", &n2]); cx.notify(); })))) }))
                .children(ge.iter().enumerate().map(|(i, n)| { let n2 = n.clone(); let busy = self.running.contains(&Op::ProtonInstall(n.clone()));
                    div().flex().items_center().gap_3().text_sm().child(div().flex_1().text_color(fluent::text2()).child(n.clone()))
                        .child(button(format!("pi{i}"), if busy { "Instalando…" } else { "Instalar" }, Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.run(Op::ProtonInstall(n2.clone()), &["proton", "install", &n2]); cx.notify(); }))) })))
            .child(fluent::section("Acerca de"))
            .child(fluent::card().p_4().text_sm().text_color(fluent::text2())
                .child("Cliente no oficial de Steam para BuzzOS. Usa Aurelia (GPL-3.0), un cliente libre que habla los protocolos de Steam. No tiene relación con Valve; «Steam» es una marca de Valve Corporation."))
            .into_any_element()
    }
}

fn info(k: &str, v: String) -> gpui::Div {
    div().w(px(220.)).flex().flex_col().gap(px(2.)).child(div().text_xs().text_color(fluent::text2()).child(k.to_string())).child(div().text_sm().overflow_hidden().child(v))
}

impl Render for Steam {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = root().track_focus(&self.focus).on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
            let k = ev.keystroke.key.as_str();
            if s.screen == Screen::Login {
                let (form, code) = (s.stage == Stage::Form, matches!(s.stage, Stage::Code(_)));
                if k == "enter" { if code { s.send_code(); } else if form { s.login(false); } cx.notify(); return; }
                if form {
                    if k == "tab" { if s.user.focus.is_focused(w) { s.pass.focus.focus(w, cx); } else { s.user.focus.focus(w, cx); } }
                    else if s.user.focus.is_focused(w) { s.user.key(ev); } else if s.pass.focus.is_focused(w) { s.pass.key(ev); }
                } else if code && s.code.focus.is_focused(w) { s.code.key(ev); }
                cx.notify(); return;
            }
            if k == "escape" && s.selected.is_some() { s.selected = None; cx.notify(); return; }
            if s.tab == Tab::Store { if k == "enter" { s.search(); } else if s.shop.key(ev) {} cx.notify(); return; }
            if s.find.key(ev) { s.selected = None; s.tab = Tab::Library; cx.notify(); }
        }));
        match self.screen {
            Screen::Starting => return base.child(div().flex_1().flex().items_center().justify_center().text_sm().text_color(fluent::text2()).child("Conectando con Steam…")),
            Screen::Login => {
                if !self.user.focus.is_focused(window) && !self.pass.focus.is_focused(window) && !self.code.focus.is_focused(window) {
                    match self.stage { Stage::Form => self.user.focus.focus(window, cx), Stage::Code(_) => self.code.focus.focus(window, cx), _ => {} }
                }
                let v = self.login_view(window, cx);
                return base.child(v);
            }
            Screen::Main => {}
        }
        let current = self.selected.and_then(|id| self.games.iter().find(|g| g.id == id).cloned());
        let tab = self.tab;
        let content = match (tab, current) {
            (Tab::Library, Some(g)) => self.detail(g, cx),
            (Tab::Library, None) => self.library(cx),
            (Tab::Store, _) => self.store(window, cx),
            (Tab::Settings, _) => self.settings(cx),
        };
        let n_jobs = self.jobs.len();
        base
            .child(div().flex().items_center().justify_center().h(px(52.)).relative()
                .child(div().absolute().left(px(16.)).top(px(14.)).flex().items_center().gap_2().text_xs().text_color(fluent::text2())
                    .child(gpui::img(PathBuf::from("/usr/share/icons/hicolor/scalable/apps/buzz-steam.svg")).size(px(20.))).child("Steam"))
                .when(tab == Tab::Library, |d| d.child(fluent::search_box(&self.find, window))))
            .child(div().flex().flex_1().min_h_0()
                .child(div().w(px(76.)).flex_none().flex().flex_col().items_center().gap_1().pt_1().pb_3()
                    .child(rail("r-lib", "library", "Biblioteca", tab == Tab::Library).on_click(cx.listener(|s, _, _, cx| { s.tab = Tab::Library; s.selected = None; cx.notify(); })))
                    .child(rail("r-shop", "globe", "Tienda", tab == Tab::Store).on_click(cx.listener(|s, _, w, cx| { s.tab = Tab::Store; s.shop.focus.focus(w, cx); cx.notify(); })))
                    .child(div().flex_1())
                    .child(div().relative().child(rail("r-set", "settings", "Ajustes", tab == Tab::Settings).on_click(cx.listener(|s, _, _, cx| { s.tab = Tab::Settings; cx.notify(); })))
                        .when(n_jobs > 0, |d| d.child(div().absolute().right(px(12.)).top(px(6.)).min_w(px(16.)).h(px(16.)).px_1().rounded_full().bg(theme::accent())
                            .text_size(px(10.)).text_color(rgb(0x000000)).flex().items_center().justify_center().child(n_jobs.to_string())))))
                .child(div().flex().flex_col().flex_1().min_w_0().bg(fluent::layer()).rounded_tl(px(8.)).border_t_1().border_l_1().border_color(fluent::stroke())
                    .when_some(self.msg.clone(), |d, (ok, t)| d.child(div().px_6().pt_4().child(div().id("msg").cursor_pointer().on_click(cx.listener(|s, _, _, cx| { s.msg = None; cx.notify(); }))
                        .child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, t)))))
                    .child(div().id("content").flex_1().overflow_y_scroll().px_6().py_5().child(content))))
    }
}

fn main() {
    run_app_as("Steam", 1240., 780., Some("buzz-steam".into()), |w, cx| {
        let s = Steam::new(cx);
        s.focus.focus(w, cx);
        s
    });
}

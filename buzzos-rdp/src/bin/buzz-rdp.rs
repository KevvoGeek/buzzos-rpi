//! buzz-rdp — «Conexión a Escritorio remoto» de BuzzOS.
//! uso: buzz-rdp [EQUIPO[:PUERTO] | ARCHIVO.rdp]
//! Guarda los equipos usados (nunca las contraseñas) y la huella de los certificados que aceptas.
use buzz_apps::{button, fluent::{self, glyph, Severity}, icons, root, run_app, theme, Kind, SearchField};
use buzz_rdp::{config_dir, parse_host, parse_user, write_private, Connect};
use gpui::{div, prelude::*, px, ClickEvent, Context, FontWeight, KeyDownEvent, SharedString, Window};
use std::{collections::HashMap, io::{BufRead, BufReader, Write}, process::{Command, Stdio}};

#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(default)]
struct Saved { host: String, user: String, size: usize, fullscreen: bool, clipboard: bool, sound: bool }
#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
#[serde(default)]
struct Store { recent: Vec<Saved>, trusted: HashMap<String, String> }

const SIZES: [(&str, u16, u16); 6] = [("Adaptada a la ventana", 0, 0), ("1280 × 720", 1280, 720), ("1366 × 768", 1366, 768), ("1600 × 900", 1600, 900), ("1920 × 1080", 1920, 1080), ("2560 × 1440", 2560, 1440)];

#[derive(Clone)]
struct Cert { fp: String, old: Option<String> }

struct Rdp {
    host: SearchField, user: SearchField, pass: SearchField,
    size: usize, fullscreen: bool, clipboard: bool, sound: bool,
    options: bool,
    size_menu: Option<gpui::Point<gpui::Pixels>>,
    store: Store,
    msg: Option<(Severity, SharedString)>,
    /// conexión en marcha: proceso de la sesión y si ya se ve la pantalla remota
    session: Option<(u32, bool)>,
    cert: Option<Cert>,
}

fn store_path() -> std::path::PathBuf { config_dir().join("client.json") }

impl Rdp {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let f = |p: &'static str, cx: &mut Context<Self>| { let mut f = SearchField::new(p, cx); f.width = 380.; f };
        let mut pass = f("Contraseña", cx); pass.secret = true;
        let store: Store = std::fs::read(store_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let mut a = Rdp { host: f("Nombre o dirección IP", cx), user: f("Usuario o EQUIPO\\usuario", cx), pass, size: 0, fullscreen: true, clipboard: true, sound: true, options: false,
            size_menu: None, store, msg: None, session: None, cert: None };
        if let Some(arg) = std::env::args().nth(1) { a.load_arg(&arg); } else if let Some(r) = a.store.recent.first().cloned() { a.fill(&r); }
        let next = if a.host.text.is_empty() { &a.host } else if a.user.text.is_empty() { &a.user } else { &a.pass };
        next.focus.focus(w, cx);
        a
    }

    fn fill(&mut self, r: &Saved) {
        self.host.text = r.host.clone(); self.user.text = r.user.clone(); self.pass.text.clear();
        self.size = r.size.min(SIZES.len() - 1); self.fullscreen = r.fullscreen; self.clipboard = r.clipboard; self.sound = r.sound;
        self.cert = None; self.msg = None;
    }

    /// Un equipo o un archivo .rdp de Windows (UTF-16 o UTF-8)
    fn load_arg(&mut self, arg: &str) {
        if !arg.to_lowercase().ends_with(".rdp") {
            let known = self.store.recent.iter().find(|r| r.host == arg).cloned();
            match known { Some(r) => self.fill(&r), None => self.host.text = arg.into() }
            return;
        }
        let Ok(d) = std::fs::read(arg) else { self.msg = Some((Severity::Error, "No se pudo leer el archivo .rdp".into())); return };
        let t = if d.starts_with(&[0xff, 0xfe]) { String::from_utf16_lossy(&d[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()) } else { String::from_utf8_lossy(&d).into_owned() };
        for l in t.lines() {
            let mut p = l.trim().trim_start_matches('\u{feff}').splitn(3, ':');
            let (k, _, v) = (p.next().unwrap_or("").to_lowercase(), p.next(), p.next().unwrap_or("").to_string());
            match k.as_str() {
                "full address" => self.host.text = v,
                "username" => self.user.text = v,
                "screen mode id" => self.fullscreen = v == "2",
                "redirectclipboard" => self.clipboard = v == "1",
                "audiomode" => self.sound = v == "0",
                _ => {}
            }
        }
    }

    fn save(&self) { let _ = write_private(&store_path(), &serde_json::to_vec_pretty(&self.store).unwrap()); }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some() { return; }
        let err = |s: &mut Self, t: &str| s.msg = Some((Severity::Error, t.to_string().into()));
        let (host, port) = match parse_host(&self.host.text) { Ok(h) => h, Err(e) => return err(self, &e) };
        let (domain, user) = parse_user(&self.user.text);
        if user.is_empty() { return err(self, "Escribe el nombre de usuario del otro equipo"); }
        if self.pass.text.is_empty() { return err(self, "Escribe la contraseña"); }
        let key = format!("{host}:{port}");
        let (_, width, height) = SIZES[self.size];
        let c = Connect { host, port, user, domain, password: self.pass.text.clone(), width, height, fullscreen: self.fullscreen, clipboard: self.clipboard, sound: self.sound, trusted: self.store.trusted.get(&key).cloned() };
        let child = Command::new("buzz-rdp-session").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match child { Ok(c) => c, Err(e) => return err(self, &format!("No se pudo abrir la sesión: {e}")) };
        let ok = child.stdin.take().map(|mut i| writeln!(i, "{}", serde_json::to_string(&c).unwrap()).is_ok()).unwrap_or(false);
        if !ok { let _ = child.kill(); return err(self, "No se pudo abrir la sesión"); }
        self.session = Some((child.id(), false)); self.msg = None; self.cert = None;
        let out = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<serde_json::Value>();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) { if let Ok(v) = serde_json::from_str(&l) { let _ = tx.send(v); } }
            let _ = child.wait();
            let _ = tx.send(serde_json::json!({"ev": "end"}));
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
            while let Ok(v) = rx.try_recv() {
                let end = v["ev"] == "end";
                if this.update(cx, |a, cx| { a.event(&v, &key); cx.notify(); }).is_err() || end { return; }
            }
        }).detach();
    }

    fn event(&mut self, v: &serde_json::Value, key: &str) {
        let m = v["msg"].as_str().unwrap_or("").to_string();
        match v["ev"].as_str().unwrap_or("") {
            "connected" => {
                if let Some(s) = &mut self.session { s.1 = true; }
                self.pass.text.clear();
                let r = Saved { host: self.host.text.trim().into(), user: self.user.text.trim().into(), size: self.size, fullscreen: self.fullscreen, clipboard: self.clipboard, sound: self.sound };
                self.store.recent.retain(|x| x.host != r.host); self.store.recent.insert(0, r); self.store.recent.truncate(12);
                self.save();
            }
            "cert" => self.cert = Some(Cert { fp: v["fp"].as_str().unwrap_or("").into(), old: self.store.trusted.get(key).cloned() }),
            "failed" => self.msg = Some((Severity::Error, m.into())),
            "closed" => if !m.is_empty() { self.msg = Some((Severity::Info, m.into())); },
            "end" => {
                if self.session.take().is_some_and(|s| !s.1) && self.msg.is_none() && self.cert.is_none() { self.msg = Some((Severity::Error, "La sesión se cerró antes de conectar".into())); }
            }
            _ => {}
        }
    }

    fn trust(&mut self, cx: &mut Context<Self>) {
        let (Some(c), Ok((h, p))) = (self.cert.take(), parse_host(&self.host.text)) else { return };
        self.store.trusted.insert(format!("{h}:{p}"), c.fp); self.save();
        self.connect(cx);
    }

    fn cancel(&mut self) { if let Some((pid, _)) = self.session { unsafe { libc::kill(pid as i32, libc::SIGTERM); } } }

    fn key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = ev.keystroke.key.as_str();
        if self.session.is_some() { return; }
        match k {
            "enter" => if self.cert.is_none() { self.connect(cx) },
            "tab" => {
                let order = [&self.host, &self.user, &self.pass];
                let i = order.iter().position(|f| f.focus.is_focused(w)).unwrap_or(2);
                let n = if ev.keystroke.modifiers.shift { (i + 2) % 3 } else { (i + 1) % 3 };
                order[n].focus.focus(w, cx);
            }
            "escape" if self.size_menu.is_some() => self.size_menu = None,
            "escape" if self.cert.is_some() => self.cert = None,
            _ => { for f in [&mut self.host, &mut self.user, &mut self.pass] { if f.focus.is_focused(w) { f.key(ev); break; } } }
        }
        cx.notify();
    }
}

impl Render for Rdp {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.session.is_some_and(|s| !s.1);
        let open = self.session.is_some_and(|s| s.1);
        let label = |t: &'static str| div().w(px(110.)).flex_none().text_sm().child(t);
        let field = |l, f: gpui::AnyElement| div().flex().items_center().child(label(l)).child(f);
        let opt = |id: &'static str, on: bool, t: &'static str| div().id(id).flex().items_center().gap_3().py_1().cursor_pointer().child(fluent::checkbox(on)).child(div().text_sm().child(t));
        let (h, u, p) = (self.host.render(w).into_any_element(), self.user.render(w).into_any_element(), self.pass.render(w).into_any_element());
        root().on_key_down(cx.listener(|a, ev: &KeyDownEvent, w, cx| a.key(ev, w, cx)))
            .child(div().flex().items_center().gap_4().px_6().py_5().bg(fluent::layer()).border_b_1().border_color(fluent::stroke())
                .child(icons::icon(&["preferences-desktop-remote-desktop", "org.remmina.Remmina"], 44., "▣"))
                .child(div().flex().flex_col()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Conexión a Escritorio remoto"))
                    .child(div().text_sm().text_color(fluent::text2()).child("Controla un equipo con Windows o con BuzzOS desde aquí"))))
            .child(div().id("cuerpo").flex_1().overflow_y_scroll().px_6().py_4().flex().flex_col().gap_3()
                .when_some(self.msg.clone(), |d, (s, t)| d.child(fluent::info_bar(s, t)))
                .when_some(self.cert.clone(), |d, c| d.child(fluent::card().p_4().gap_2()
                    .child(div().flex().items_center().gap_3().child(glyph("lock", 20.)).child(div().font_weight(FontWeight::SEMIBOLD)
                        .child(if c.old.is_some() { "¡La identidad de este equipo ha cambiado!" } else { "No se puede comprobar la identidad del equipo remoto" })))
                    .child(div().text_sm().text_color(if c.old.is_some() { theme::danger() } else { fluent::text2() }).child(if c.old.is_some() {
                        "El certificado no es el que aceptaste antes. Puede que hayan reinstalado el equipo, o que alguien intente hacerse pasar por él. Si no sabes por qué ha cambiado, no continúes."
                    } else { "Usa un certificado propio, algo normal en Windows y en BuzzOS. Compara esta huella con la que muestra el otro equipo (en BuzzOS: Configuración › Sistema › Escritorio remoto). Tu contraseña aún no se ha enviado." }))
                    .child(div().text_xs().font_family("DejaVu Sans Mono").child(c.fp.clone()))
                    .child(div().flex().gap_2().pt_1()
                        .child(button("trust", if c.old.is_some() { "Aceptar el nuevo y conectar" } else { "Confiar y conectar" }, if c.old.is_some() { Kind::Danger } else { Kind::Primary }).on_click(cx.listener(|a, _, _, cx| { a.trust(cx); cx.notify(); })))
                        .child(button("no-trust", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.cert = None; cx.notify(); }))))))
                .child(field("Equipo:", h)).child(field("Usuario:", u)).child(field("Contraseña:", p))
                .child(div().id("opts").flex().items_center().gap_2().cursor_pointer().text_sm().text_color(theme::accent()).child(if self.options { "Ocultar opciones" } else { "Mostrar opciones" })
                    .on_click(cx.listener(|a, _, _, cx| { a.options = !a.options; cx.notify(); })))
                .when(self.options, |d| d.child(fluent::card().p_4().gap_1()
                    .child(opt("o-full", self.fullscreen, "Pantalla completa").on_click(cx.listener(|a, _, _, cx| { a.fullscreen = !a.fullscreen; cx.notify(); })))
                    .child(opt("o-clip", self.clipboard, "Compartir el portapapeles (texto)").on_click(cx.listener(|a, _, _, cx| { a.clipboard = !a.clipboard; cx.notify(); })))
                    .child(opt("o-snd", self.sound, "Oír aquí el sonido del equipo remoto").on_click(cx.listener(|a, _, _, cx| { a.sound = !a.sound; cx.notify(); })))
                    .child(div().flex().items_center().gap_3().pt_2().child(div().text_sm().child("Resolución"))
                        .child(fluent::dropdown("o-size", SIZES[self.size].0, 240.).on_click(cx.listener(|a, e: &ClickEvent, _, cx| { a.size_menu = Some(e.position()); cx.notify(); }))))))
                .child(div().flex().items_center().gap_3().pt_1()
                    .child(if busy { button("stop", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.cancel(); cx.notify(); })) }
                        else { button("go", if open { "Conectado" } else { "Conectar" }, if open { Kind::Normal } else { Kind::Primary }).on_click(cx.listener(|a, _, _, cx| { if a.cert.is_none() { a.connect(cx); } cx.notify(); })) })
                    .when(busy, |d| d.child(div().text_sm().text_color(fluent::text2()).child(format!("Conectando con {}…", self.host.text.trim()))))
                    .when(!busy, |d| d.child(div().text_xs().text_color(fluent::text2()).child("A pantalla completa: Ctrl+Alt+Intro o la barra de arriba para salir"))))
                .when(!self.store.recent.is_empty(), |d| d.child(fluent::section("Equipos usados"))
                    .children(self.store.recent.iter().cloned().enumerate().map(|(i, r)| {
                        let h = r.host.clone();
                        fluent::card().flex_row().id(("rec", i)).items_center().gap_3().px_4().py_2().cursor_pointer().hover(|s| s.bg(fluent::subtle_strong()))
                            .child(icons::icon(&["computer"], 26., "▣"))
                            .child(div().flex_1().flex().flex_col().child(div().text_sm().child(r.host.clone())).child(div().text_xs().text_color(fluent::text2()).child(r.user.clone())))
                            .child(fluent::command(("del", i), "delete", None).on_click(cx.listener(move |a, _, _, cx| {
                                cx.stop_propagation(); a.store.recent.retain(|x| x.host != h);
                                if let Ok((h, p)) = parse_host(&h) { a.store.trusted.remove(&format!("{h}:{p}")); }
                                a.save(); cx.notify();
                            })))
                            .on_click(cx.listener(move |a, _, w, cx| { if a.session.is_none() { a.fill(&r); a.pass.focus.focus(w, cx); } cx.notify(); }))
                    }))))
            .when_some(self.size_menu, |d, pos| {
                let keys = ["0", "1", "2", "3", "4", "5"];
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(pos, SIZES.iter().enumerate().map(|(i, s)| fluent::entry(keys[i], if i == self.size { "check" } else { "desktop" }, s.0)).collect(),
                    move |k, _, cx| a.update(cx, |s, cx| { s.size = k.parse().unwrap_or(0); s.size_menu = None; cx.notify(); }),
                    move |_, cx| b.update(cx, |s, cx| { s.size_menu = None; cx.notify(); })))
            })
    }
}

fn main() { run_app("Conexión a Escritorio remoto", 620., 620., Rdp::new); }

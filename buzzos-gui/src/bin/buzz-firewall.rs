//! buzz-firewall — cortafuegos de BuzzOS: qué programas se conectan, adónde, y cuáles pueden (lo aplica «bfw daemon»)
//!   buzz-firewall [--page inicio|apps|conexiones|reglas|rastreadores]
//!   buzz-firewall --agent                          espera las preguntas del servicio (lo arranca la sesión)
//!   buzz-firewall --ask RUTA DESTINO PUERTO PROTO   la pregunta; contesta con el código de salida
use buzz_apps::{button, firewall::{self as fw, Conf, Conn, Known, Names, Snap}, fluent::{self, entry, glyph, MenuEntry}, human, icons, root, run_app, run_app_as, theme, Kind, SearchField};
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, KeyDownEvent, MouseButton, Pixels, Point, SharedString, Stateful, Window};
use std::{collections::VecDeque, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page { Home, Apps, Conns, Rules, Trackers }
const PAGES: [(Page, &str, &str, &str); 5] = [(Page::Home, "shield", "Inicio", "inicio"), (Page::Apps, "apps", "Aplicaciones", "apps"), (Page::Conns, "network", "Conexiones", "conexiones"), (Page::Rules, "lock", "Reglas", "reglas"), (Page::Trackers, "eye", "Rastreadores", "rastreadores")];
#[derive(Clone)]
enum Menu { App(String), Conn(Conn), New, Pause }

struct App {
    page: Page, conf: Option<Conf>, snap: Snap, err: Option<SharedString>, msg: Option<(bool, SharedString)>, names: Names, busy: bool,
    find: SearchField, port: SearchField, dest: SearchField, only_no: bool, menu: Option<(Point<Pixels>, Menu)>,
    net: Option<(u64, u64)>, rate: VecDeque<(u64, u64)>,
}

/// Bytes recibidos y enviados por las interfaces de verdad (no «lo»)
fn traffic() -> (u64, u64) {
    std::fs::read_to_string("/proc/net/dev").unwrap_or_default().lines().skip(2).filter_map(|l| { let (n, v) = l.split_once(':')?; if n.trim() == "lo" { return None; } let v: Vec<u64> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect(); Some((*v.first()?, *v.get(8)?)) }).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn ago(t: u64) -> String { match now().saturating_sub(t) { 0..=4 => "ahora".into(), s @ 5..=59 => format!("hace {s} s"), s @ 60..=3599 => format!("hace {} min", s / 60), s @ 3600..=86_399 => format!("hace {} h", s / 3600), s => format!("hace {} d", s / 86_400) } }
fn plural(n: u64, a: &str, b: &str) -> String { format!("{n} {}", if n == 1 { a } else { b }) }
fn rule_name(r: &str) -> &'static str { match r { "permitir" => "Permitir", "preguntar" => "Preguntar", "bloquear" => "Bloquear", _ => "Según lo general" } }
fn why(c: &Conn) -> &'static str { match c.why.as_str() { "app" if c.ok => "permitido por su regla", "app" => "programa bloqueado", "destino" => "destino bloqueado", "rastreador" => "rastreador", "respuesta" if c.ok => "lo permitiste", "respuesta" => "lo bloqueaste", "sin-respuesta" => "nadie respondió", "nuevo" if !c.ok => "programa sin regla", "entrada" if !c.ok => "conexión entrante no permitida", "entrada" => "conexión entrante", _ => "" } }
fn app_icon(k: &Known, size: f32) -> AnyElement { icons::icon(&[&k.icon, "application-x-executable"], size, "▣") }
fn big(icon: &str, col: gpui::Rgba) -> Div { div().size(px(60.)).flex_none().rounded_full().bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph(icon, 30.).text_color(col)) }

impl App {
    fn new(page: Page, cx: &mut Context<Self>) -> Self {
        let mut s = App { page, conf: Conf::load(), snap: Snap::default(), err: None, msg: None, names: Names::load(), busy: false, find: SearchField::new("Buscar programa, dominio o IP", cx), port: SearchField::new("Puerto: 8080, 5000-5010/udp", cx), dest: SearchField::new("Dominio, IP o red", cx), only_no: false, menu: None, net: None, rate: VecDeque::from(vec![(0, 0); 60]) };
        s.find.width = 300.;
        cx.spawn(async move |this, cx| loop {
            let (c, r, t) = cx.background_executor().spawn(async { (Conf::load(), fw::snap(), traffic()) }).await;
            let ok = this.update(cx, |s: &mut App, cx| {
                if !s.busy { s.conf = c; } match r { Ok(x) => { s.snap = x; s.err = None; } Err(e) => s.err = Some(e.into()) }
                if let Some(p) = s.net { s.rate.pop_front(); s.rate.push_back((t.0.saturating_sub(p.0), t.1.saturating_sub(p.1))); } s.net = Some(t); cx.notify();
            });
            if ok.is_err() { return; } cx.background_executor().timer(Duration::from_secs(1)).await;
        }).detach();
        s
    }
    fn set(&mut self, args: &[&str], cx: &mut Context<Self>) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect(); self.msg = None; self.busy = true;
        cx.spawn(async move |this, cx| {
            let (r, c) = cx.background_executor().spawn(async move { let r = fw::set(&a.iter().map(String::as_str).collect::<Vec<_>>()); (r, Conf::load()) }).await;
            let _ = this.update(cx, |s, cx| { s.busy = false; s.conf = c; if let Err(e) = r { s.msg = Some((false, e.into())); } cx.notify(); });
        }).detach(); cx.notify();
    }
    fn go(&mut self, p: Page, cx: &mut Context<Self>) { self.page = p; self.msg = None; self.menu = None; self.find.text.clear(); cx.notify(); }
    fn keys(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let enter = ev.keystroke.key == "enter";
        if self.find.focus.is_focused(w) { self.find.key(ev); }
        else if self.port.focus.is_focused(w) { if enter { self.add_port(cx) } else { self.port.key(ev); } }
        else if self.dest.focus.is_focused(w) { if enter { self.add_dest(cx) } else { self.dest.key(ev); } }
        cx.notify();
    }
    fn add_port(&mut self, cx: &mut Context<Self>) { let p = self.port.text.trim().to_string(); if !p.is_empty() { self.port.text.clear(); self.set(&["allow", &p], cx); } }
    fn add_dest(&mut self, cx: &mut Context<Self>) { let p = self.dest.text.trim().to_string(); if !p.is_empty() { self.dest.text.clear(); self.set(&["bloquear", &p], cx); } }
    fn open_menu(&self, m: Menu, cx: &mut Context<Self>) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static { let me = cx.entity(); move |ev, _, cx| { cx.stop_propagation(); me.update(cx, |s, cx| { s.menu = Some((ev.position, m.clone())); cx.notify(); }) } }

    fn render_menu(&self, pos: Point<Pixels>, m: Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let (me, me2) = (cx.entity(), cx.entity());
        let rules = |cur: &str, all: bool| -> Vec<MenuEntry> { [("", "Según lo general"), ("permitir", "Permitir"), ("preguntar", "Preguntar"), ("bloquear", "Bloquear")].into_iter().filter(|r| all || !r.0.is_empty()).map(|(k, n)| entry(k, if k == cur { "check" } else { "" }, n)).collect() };
        let c = self.conf.clone().unwrap_or_default();
        let items = match &m {
            Menu::App(e) => { let r = c.recv.contains(e); let mut v = rules(c.apps.get(e).map(String::as_str).unwrap_or(""), true); v.push(entry("recibir", if r { "check" } else { "" }, "Puede recibir conexiones").sep()); v.push(entry("ver", "network", "Ver sus conexiones").sep()); v }
            Menu::Conn(k) => { let dom = !k.domain.is_empty(); let b = c.dest.contains(k.dest());
                vec![entry("destino", if b { "check" } else { "close" }, format!("{} {}", if b { "Dejar de bloquear" } else { "Bloquear" }, k.dest())), entry("si", "check", "Permitir siempre el programa").sep().enabled(!k.exe.is_empty()), entry("no", "close", "Bloquear el programa").enabled(!k.exe.is_empty()).danger(), entry("copiar", "copy", if dom { "Copiar el dominio" } else { "Copiar la dirección" }).sep(), entry("ip", "copy", "Copiar la IP").enabled(dom)] }
            Menu::New => rules(&c.new, false),
            Menu::Pause => vec![entry("5", "pause", "Pausar 5 minutos"), entry("30", "pause", "Pausar 30 minutos"), entry("60", "pause", "Pausar una hora"), entry("off", "power", "Desactivar del todo").sep().danger()],
        };
        fluent::context_menu(pos, items, move |k, _, cx| me.update(cx, |s, cx| match &m {
            Menu::App(e) => match k { "" => { let r = c.recv.contains(e); let e = e.clone(); s.set(&["app", "olvidar", &e], cx); if r { s.set(&["recibir", "si", &e], cx); } } "recibir" => s.set(&["recibir", if c.recv.contains(e) { "no" } else { "si" }, e], cx), "ver" => { s.go(Page::Conns, cx); s.find.text = e.clone(); } r => s.set(&["app", r, e], cx) },
            Menu::Conn(x) => match k { "destino" => s.set(&[if c.dest.contains(x.dest()) { "desbloquear" } else { "bloquear" }, x.dest()], cx), "si" => s.set(&["app", "permitir", &x.exe], cx), "no" => s.set(&["app", "bloquear", &x.exe], cx), "ip" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(x.ip.clone())), _ => cx.write_to_clipboard(gpui::ClipboardItem::new_string(x.dest().into())) },
            Menu::New => s.set(&["nuevos", k], cx),
            Menu::Pause => if k == "off" { s.set(&["off"], cx) } else { s.set(&["pausa", k], cx) },
        }), move |_, cx| me2.update(cx, |s, cx| { s.menu = None; cx.notify(); }))
    }

    fn conn_row(&self, i: usize, c: &Conn, cx: &mut Context<Self>) -> Stateful<Div> {
        let k = self.names.get(&c.exe); let w = why(c);
        div().id(("conn", i)).flex().flex_none().items_center().gap_3().px_4().h(px(48.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
            .on_mouse_down(MouseButton::Left, self.open_menu(Menu::Conn(c.clone()), cx)).on_mouse_down(MouseButton::Right, self.open_menu(Menu::Conn(c.clone()), cx))
            .child(glyph(if c.ok { "check" } else { "close" }, 16.).text_color(if c.ok { theme::ok() } else { theme::danger() }))
            .child(app_icon(&k, 22.))
            .child(div().w(px(170.)).flex_none().text_sm().truncate().child(k.name))
            .child(div().flex().flex_col().flex_1().min_w_0().child(div().text_sm().truncate().child(c.dest().to_string()))
                .child(div().text_xs().truncate().text_color(fluent::text2()).child(format!("{}{} {}{}", if c.inc { "entrante · " } else { "" }, c.proto.to_uppercase(), c.port, if w.is_empty() { String::new() } else { format!(" · {w}") }))))
            .when(c.n > 1, |d| d.child(div().text_xs().text_color(fluent::text3()).child(format!("×{}", c.n))))
            .child(div().w(px(84.)).flex_none().text_xs().text_right().text_color(fluent::text2()).child(ago(c.at)))
    }
    fn conns(&self, v: &[Conn], cx: &mut Context<Self>) -> Div { let mut d = fluent::card().py_1(); for (i, c) in v.iter().enumerate() { d = d.child(self.conn_row(i, c, cx)); } d }
    fn empty(t: &str) -> Div { fluent::card().px_4().py_6().items_center().text_sm().text_color(fluent::text2()).child(t.to_string()) }

    fn home(&self, c: &Conf, cx: &mut Context<Self>) -> Div {
        let pause = self.snap.paused > now(); let on = c.on && !pause;
        let (icon, col, t, sub) = if on { ("shield", theme::ok(), "Estás protegido".to_string(), if self.snap.by_app { "Se vigila lo que entra y lo que hace cada programa" } else { "Protección básica: se bloquea lo que entra sin pedirlo" }.to_string()) }
            else if pause { ("pause", theme::danger(), "Cortafuegos en pausa".into(), format!("Vuelve a activarse solo en {} min", (self.snap.paused - now()).div_ceil(60))) }
            else { ("shield", theme::danger(), "Cortafuegos desactivado".into(), "Cualquiera en tu red puede conectarse a los servicios de este equipo".into()) };
        let act = if on { button("pause", "Pausar", Kind::Normal).on_mouse_down(MouseButton::Left, self.open_menu(Menu::Pause, cx)) } else { button("on", "Activar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| s.set(&["on"], cx))) };
        let (rx, tx) = *self.rate.back().unwrap(); let max = self.rate.iter().map(|r| r.0 + r.1).max().unwrap_or(0).max(20_000) as f32;
        let mut bars = div().flex().items_end().gap(px(2.)).h(px(64.)).w_full();
        for (a, b) in &self.rate { bars = bars.child(div().flex_1().h(px(2. + 62. * (a + b) as f32 / max)).rounded_t(px(1.)).bg(if a + b == 0 { fluent::stroke() } else { theme::accent() })); }
        let hour = now().saturating_sub(3600); let no: Vec<Conn> = self.snap.conns.iter().filter(|c| !c.ok).take(5).cloned().collect();
        let stat = |n: String, t: &str| fluent::card().flex_1().min_w_0().px_5().py_4().gap_1().child(div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child(n)).child(div().text_xs().text_color(fluent::text2()).child(t.to_string()));
        let progs = self.snap.progs.iter().filter(|p| p.last >= hour).count(); let blocked: u64 = self.snap.conns.iter().filter(|c| !c.ok && c.at >= hour).map(|c| c.n).sum();
        div().flex().flex_col().gap_1()
            .child(fluent::card().flex_row().items_center().gap_5().px_5().py_5().child(big(icon, col))
                .child(div().flex().flex_col().flex_1().min_w_0().gap_1().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t)).child(div().text_xs().text_color(fluent::text2()).child(sub))).child(act))
            .child(div().flex().gap_1().child(stat(progs.to_string(), "programas se han conectado en la última hora")).child(stat(blocked.to_string(), "conexiones bloqueadas en la última hora")).child(stat(self.snap.dns_blocked.to_string(), "dominios bloqueados desde que se encendió")))
            .child(fluent::card().px_5().py_4().gap_3().child(div().flex().items_center().child(div().flex_1().text_sm().child("Actividad de la red")).child(div().text_xs().text_color(fluent::text2()).child(format!("↓ {}/s    ↑ {}/s", human(rx), human(tx))))).child(bars))
            .child(fluent::section("Lo último que se ha bloqueado")).child(if no.is_empty() { Self::empty("Nada por ahora") } else { self.conns(&no, cx) })
    }
    fn apps(&self, c: &Conf, w: &Window, cx: &mut Context<Self>) -> Div {
        let q = self.find.text.to_lowercase(); let mut v: Vec<fw::Prog> = self.snap.progs.clone();
        // con regla pero sin haberse conectado todavía
        for e in c.apps.keys().chain(&c.recv) { if !v.iter().any(|p| p.exe == *e) { v.push(fw::Prog { exe: e.clone(), ..Default::default() }); } }
        let mut d = div().flex().flex_col().gap_1()
            .child(fluent::setting_row("globe", "Programas sin regla", Some("Qué hacer cuando un programa tuyo se conecta y no has elegido nada para él. Los del sistema siempre pueden".into()), fluent::dropdown("new", rule_name(&c.new), 150.).on_mouse_down(MouseButton::Left, self.open_menu(Menu::New, cx))))
            .child(div().pt_4().pb_2().child(fluent::search_box(&self.find, w)));
        let mut n = 0;
        for (i, p) in v.iter().enumerate() {
            let k = self.names.get(&p.exe); if !q.is_empty() && !p.exe.to_lowercase().contains(&q) && !k.name.to_lowercase().contains(&q) { continue; } n += 1;
            let mut t = if p.last == 0 { "Aún no se ha conectado".into() } else { format!("{} · {}", plural(p.ok, "conexión", "conexiones"), ago(p.last)) }; if p.no > 0 { t += &format!(" · {}", plural(p.no, "bloqueada", "bloqueadas")); } if c.recv.contains(&p.exe) { t += " · puede recibir conexiones"; }
            d = d.child(fluent::card().id(("app", i)).flex_row().flex_none().items_center().gap_4().px_4().py_3().child(app_icon(&k, 32.))
                .child(div().flex().flex_col().flex_1().min_w_0().child(div().text_sm().child(k.name)).child(div().text_xs().truncate().text_color(fluent::text3()).child(p.exe.clone())).child(div().text_xs().text_color(fluent::text2()).child(t)))
                .child(fluent::dropdown(("rule", i), rule_name(c.apps.get(&p.exe).map(String::as_str).unwrap_or("")), 165.).on_mouse_down(MouseButton::Left, self.open_menu(Menu::App(p.exe.clone()), cx)))
                .on_mouse_down(MouseButton::Right, self.open_menu(Menu::App(p.exe.clone()), cx)));
        }
        if n == 0 { d = d.child(Self::empty(if q.is_empty() { "Aquí aparecerán los programas según se conecten" } else { "Ningún programa coincide" })); } d
    }
    fn connections(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let q = self.find.text.to_lowercase(); let on = self.only_no;
        let v: Vec<Conn> = self.snap.conns.iter().filter(|c| (!on || !c.ok) && (q.is_empty() || [&c.exe, &c.domain, &c.ip, &self.names.get(&c.exe).name].iter().any(|s| s.to_lowercase().contains(&q)))).take(150).cloned().collect();
        div().flex().flex_col().gap_2().child(div().flex().items_center().gap_6().child(fluent::search_box(&self.find, w)).child(div().id("only").flex().items_center().gap_3().cursor_pointer().child(fluent::checkbox(on)).child(div().text_sm().child("Solo lo bloqueado")).on_click(cx.listener(|s, _, _, cx| { s.only_no = !s.only_no; cx.notify(); }))))
            .child(if v.is_empty() { Self::empty("No hay conexiones que mostrar") } else { self.conns(&v, cx) })
    }
    fn rules(&self, c: &Conf, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap_1().child(fluent::section("Puertos abiertos a otros equipos"));
        let known = [("ssh", "Servidor SSH", "Entrar a este equipo con ssh"), ("rdp", "Escritorio remoto", "Controlar este equipo a distancia"), ("enrutado", "Enrutamiento (BGP, OSPF, BFD)", "Sesiones con otros routers, para BIRD y pathvector")];
        for (i, (id, t, s)) in known.into_iter().enumerate() { let a = c.allow.iter().any(|x| x == id); d = d.child(fluent::setting_row("network", t, Some(s.into()), div().id(("known", i)).cursor_pointer().child(fluent::toggle(a)).on_click(cx.listener(move |s, _, _, cx| s.set(&[if a { "deny" } else { "allow" }, id], cx))))); }
        for (i, p) in c.allow.iter().filter(|a| !known.iter().any(|k| k.0 == *a)).enumerate() { let q = p.clone(); d = d.child(fluent::setting_row("network", format!("Puerto {p}"), None, button(format!("port{i}"), "Quitar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| s.set(&["deny", &q], cx))))); }
        d = d.child(div().flex().items_center().gap_2().pt_2().child(self.port.render(w)).child(button("port-add", "Abrir puerto", Kind::Primary).on_click(cx.listener(|s, _, _, cx| s.add_port(cx)))))
            .child(fluent::section("Destinos bloqueados"));
        if c.dest.is_empty() { d = d.child(Self::empty("Ninguno. Puedes añadirlos aquí o desde Conexiones")); }
        for (i, p) in c.dest.iter().enumerate() { let q = p.clone(); d = d.child(fluent::setting_row("globe", p.clone(), None, button(format!("dest{i}"), "Quitar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| s.set(&["desbloquear", &q], cx))))); }
        d.child(div().flex().items_center().gap_2().pt_2().child(self.dest.render(w)).child(button("dest-add", "Bloquear", Kind::Primary).on_click(cx.listener(|s, _, _, cx| s.add_dest(cx)))))
            .child(div().pt_1().text_xs().text_color(fluent::text2()).child("Un dominio incluye todo lo que cuelga de él: ejemplo.com bloquea también www.ejemplo.com"))
    }
    fn trackers(&self, c: &Conf, cx: &mut Context<Self>) -> Div {
        let on = c.lists; let s = &self.snap;
        let t = if !on { "Desactivado".into() } else if s.list_msg == "descargando" { "Descargando la lista…".into() } else if s.trackers > 0 { format!("{} dominios en la lista, actualizada {}", s.trackers, ago(s.list_at)) } else if s.list_msg.is_empty() { "Preparando la lista…".into() } else { s.list_msg.clone() };
        let v: Vec<Conn> = s.conns.iter().filter(|c| c.why == "rastreador").take(20).cloned().collect();
        div().flex().flex_col().gap_1().child(fluent::setting_row("eye", "Bloquear anuncios y rastreadores en todo el equipo", Some(t), div().id("lists").cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |s, _, _, cx| s.set(&["rastreadores", if on { "off" } else { "on" }], cx)))))
            .when(on, |d| d.child(fluent::setting_row("shield", "Bloqueados desde que se encendió el equipo", None, div().text_sm().child(s.dns_blocked.to_string()))))
            .child(div().pt_3().text_xs().text_color(fluent::text2()).child("Los programas reciben «ese dominio no existe» y no llegan a conectarse. La lista es la de StevenBlack (github.com/StevenBlack/hosts): se descarga al activarlo y se renueva cada semana."))
            .child(div().pt_1().text_xs().text_color(fluent::text2()).child("Si una web deja de funcionar, prueba a desactivarlo. No alcanza a los programas que usan DNS cifrado propio; en un navegador, desactiva «DNS seguro»."))
            .when(!v.is_empty(), |d| d.child(fluent::section("Conexiones cortadas")).child(self.conns(&v, cx)))
    }
}

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().w(px(230.)).flex_none().flex().flex_col().gap_1().p_3();
        for (i, (p, ic, n, _)) in PAGES.into_iter().enumerate() { nav = nav.child(fluent::nav_item(("nav", i), glyph(ic, 18.), n, self.page == p).on_click(cx.listener(move |s, _, _, cx| s.go(p, cx)))); }
        let title = PAGES.iter().find(|p| p.0 == self.page).unwrap().2; let c = self.conf.clone();
        let body = match &c { None => Self::empty("El cortafuegos no está instalado"), Some(c) => match self.page { Page::Home => self.home(c, cx), Page::Apps => self.apps(c, w, cx), Page::Conns => self.connections(w, cx), Page::Rules => self.rules(c, w, cx), Page::Trackers => self.trackers(c, cx) } };
        let warn: Option<SharedString> = self.err.clone().or_else(|| (c.is_some() && self.net.is_some() && !self.snap.by_app).then(|| "El filtro por programa necesita el núcleo nuevo: reinicia el equipo para activarlo".into()));
        root().flex_row().on_key_down(cx.listener(Self::keys)).child(nav)
            .child(div().id(SharedString::from(title)).flex().flex_col().flex_1().min_w_0().h_full().overflow_y_scroll().px_8().py_6().child(fluent::page_title(&[title]))
                .when_some(warn, |d, t| d.child(div().pb_3().child(fluent::info_bar(fluent::Severity::Info, t))))
                .when_some(self.msg.clone(), |d, (ok, t)| d.child(div().pb_3().child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, t))))
                .child(body))
            .when_some(self.menu.clone(), |d, (p, m)| d.child(self.render_menu(p, m, cx)))
    }
}

/// La pregunta: un programa sin regla quiere conectarse. 10: solo esta vez, 11: siempre, 12: bloquear siempre, otro: ahora no
struct Ask { known: Known, exe: String, dest: String, port: String, proto: String }
impl Render for Ask {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let b = |id: &'static str, t: &'static str, k: Kind, code: i32| button(id, t, k).flex_1().on_click(move |_, _, _| std::process::exit(code));
        root().px_6().py_5().gap_4()
            .child(div().flex().items_center().gap_4().child(app_icon(&self.known, 48.)).child(div().flex().flex_col().flex_1().min_w_0().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(format!("¿Dejar que {} se conecte?", self.known.name))).child(div().text_xs().truncate().text_color(fluent::text2()).child(self.exe.clone()))))
            .child(fluent::card().px_4().py_3().gap_1().child(div().text_xs().text_color(fluent::text2()).child("Quiere conectarse a")).child(div().text_sm().truncate().child(self.dest.clone())).child(div().text_xs().text_color(fluent::text2()).child(format!("Puerto {} ({})", self.port, self.proto.to_uppercase()))))
            .child(div().flex().gap_2().child(b("always", "Permitir siempre", Kind::Primary, 11)).child(b("once", "Solo esta vez", Kind::Normal, 10)).child(b("never", "Bloquear", Kind::Normal, 12)))
            .child(div().text_xs().text_color(fluent::text2()).child("Si cierras esta ventana o no contestas en 45 segundos, se bloquea por ahora."))
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("--agent") => fw::agent(),
        Some("--ask") if a.len() == 5 => { let k = Ask { known: Names::load().get(&a[1]), exe: a[1].clone(), dest: a[2].clone(), port: a[3].clone(), proto: a[4].clone() }; run_app_as("Cortafuegos", 520., 300., Some("buzz-firewall-ask".into()), |_, _| k) }
        _ => { let p = a.iter().position(|x| x == "--page").and_then(|i| a.get(i + 1)).and_then(|n| PAGES.iter().find(|p| p.3 == n)).map_or(Page::Home, |p| p.0); run_app("Cortafuegos", 1040., 720., move |_, cx| App::new(p, cx)) }
    }
}

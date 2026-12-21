//! buzz-tv-setup — primer arranque de BuzzOS TV, entero con el mando: primero lo empareja y después pregunta el idioma,
//! la zona horaria y el usuario. Lo aplica `binstall --firstboot` (el sistema ya está en la tarjeta: no se tocan discos).
use buzz_apps::{bt::{Bt, Dev}, fluent::glyph, run_app_as, theme, tv::{self, Osk, OskEv}};
use futures::{channel::mpsc::{unbounded, UnboundedSender}, StreamExt};
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, FontWeight, KeyDownEvent, SharedString, Window};
use std::{io::{BufRead, BufReader}, process::{Command, Stdio}, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::{Duration, Instant}};

/// idioma, configuración regional y teclado que le corresponde
const LANGS: [(&str, &str, &str); 4] = [("Español (España)", "es_ES.UTF-8", "es"), ("Español (México)", "es_MX.UTF-8", "la-latin1"), ("English (US)", "en_US.UTF-8", "us"), ("Français", "fr_FR.UTF-8", "fr")];
/// zonas a mano según el idioma; el resto, en «Otra zona»
const ZONES: [&[&str]; 4] = [&["Europe/Madrid", "Atlantic/Canary"], &["America/Mexico_City", "America/Tijuana", "America/Cancun", "America/Bogota", "America/Lima", "America/Santiago", "America/Argentina/Buenos_Aires"],
    &["America/New_York", "America/Chicago", "America/Denver", "America/Los_Angeles", "Europe/London"], &["Europe/Paris", "Europe/Brussels", "America/Montreal"]];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scr { Remote, Lang, Zone, User, Pass, Shop, Summary, Work, Done, Failed }
#[derive(Clone, PartialEq, Debug)]
enum Rem { Starting, Missing, Searching, Found(String), Pairing(String, String), Ready(String), Retry(String) }
#[derive(Clone, PartialEq)]
enum Zones { Common, Regions, Cities(String) }

struct Setup {
    focus: gpui::FocusHandle, ok: tv::OkKey, demo: bool, scr: Scr, sel: usize, back_to_summary: bool,
    rem: Rem, stop: Arc<AtomicBool>, blink: bool, ready: Option<Instant>,
    lang: usize, zones: Zones, tz_all: Vec<String>, tz: String, user: String, pass: String, osk: Option<Osk>,
    shop: String, shop_is: Option<Result<String, String>>, stats: bool,
    msg: Option<(SharedString, Instant)>, step: String, progress: f32, error: String, done: Option<Instant>, rebooting: bool,
}

/// ¿Es un mando a distancia, y está en modo emparejamiento? Los que recuerdan este equipo de otra instalación se anuncian al
/// pulsar cualquier botón, pero rechazan emparejarse, y los intentos no les dejan entrar en ese modo. Nunca se empareja
/// solo con auriculares, móviles o teclados de los vecinos
fn is_remote(d: &Dev) -> bool {
    let n = d.name.to_lowercase();
    if d.paired || d.open == Some(false) || d.rssi < -85 || ["audio", "phone", "computer"].iter().any(|k| d.icon.starts_with(k)) { return false; }
    n.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "rc" | "remote" | "mando" | "control" | "controle" | "remocon" | "télécommande"))
}
/// ¿Ha creado ya el núcleo el teclado del mando? Emparejado sin esto no serviría para nada
fn has_input(name: &str) -> bool { std::fs::read_to_string("/proc/bus/input/devices").is_ok_and(|t| t.lines().any(|l| l.starts_with("N: Name=") && l.contains(name))) }

/// Busca un mando, lo empareja y espera a que funcione. Corre en su propio hilo hasta que `stop` o hasta conseguirlo
fn pair_remote(tx: UnboundedSender<Rem>, stop: Arc<AtomicBool>) {
    let off = || stop.load(Ordering::Relaxed);
    let nap = |ms: u64| { let t = Instant::now(); while t.elapsed().as_millis() < ms as u128 && !off() { std::thread::sleep(Duration::from_millis(100)); } };
    let t0 = Instant::now();
    // el Bluetooth tarda unos segundos en estar listo al encender
    let bt = loop { if off() { return; } match Bt::open() { Ok(b) => break b, Err(_) => { if t0.elapsed().as_secs() > 25 { let _ = tx.unbounded_send(Rem::Missing); } nap(1500); } } };
    let mut last: Option<Rem> = None; let mut seen: Option<(String, Instant)> = None;
    let mut say = |r: Rem| if last.as_ref() != Some(&r) { last = Some(r.clone()); let _ = tx.unbounded_send(r); };
    loop {
        let st = bt.state().unwrap_or_default();
        if off() { if let (Some(a), true) = (&st.adapter, st.scanning) { let _ = bt.scan(a, false); } return; }
        let Some(a) = st.adapter.clone() else { if t0.elapsed().as_secs() > 25 { say(Rem::Missing); } nap(1500); continue };
        if !st.on { let _ = bt.power(&a, true); nap(700); continue; }
        // ya emparejado (se repitió el arranque): vale en cuanto se conecte
        if let Some(d) = st.devs.iter().find(|d| d.paired && d.connected && has_input(&d.name)) { if st.scanning { let _ = bt.scan(&a, false); } say(Rem::Ready(d.name.clone())); return; }
        if let Some(d) = st.devs.iter().filter(|d| is_remote(d)).max_by_key(|d| d.rssi).cloned() {
            // que lleve un momento anunciándose: si se le conecta mientras se mantienen los botones, no llega a entrar en el modo
            match &seen { Some((p, t)) if *p == d.path => if t.elapsed().as_millis() < 2500 { nap(300); continue; }, _ => { seen = Some((d.path.clone(), Instant::now())); say(Rem::Found(d.name.clone())); continue; } }
            seen = None;
            say(Rem::Pairing(d.name.clone(), String::new()));
            let _ = bt.scan(&a, false);
            let (b2, p) = (bt.clone(), d.path.clone()); let job = std::thread::spawn(move || b2.pair(&p));
            while !job.is_finished() {
                // solo se acepta lo que pida este mando; si enseña un código, se muestra en pantalla
                { let mut q = bt.ask.lock().unwrap();
                  if let Some(x) = q.as_mut() { let mine = x.dev == d.path; if !x.code.is_empty() && mine { say(Rem::Pairing(d.name.clone(), x.code.clone())); }
                    if x.confirm { if let Some(r) = x.reply.take() { let _ = r.send(mine); } *q = None; } } }
                std::thread::sleep(Duration::from_millis(150));
            }
            let r = job.join().unwrap_or_else(|_| Err("No se ha podido emparejar.".into()));
            let t = Instant::now(); while r.is_ok() && t.elapsed().as_secs() < 10 && !has_input(&d.name) && !off() { std::thread::sleep(Duration::from_millis(250)); }
            if r.is_ok() && has_input(&d.name) { say(Rem::Ready(d.name)); return; }
            // no se borra: BlueZ recuerda ya sus servicios, y el siguiente intento es mucho más corto
            say(Rem::Retry(r.err().unwrap_or_else(|| "El mando no responde.".into()))); nap(2500); continue;
        }
        if !st.scanning { let _ = bt.scan(&a, true); }
        say(Rem::Searching); nap(800);
    }
}
fn demo_remote(tx: UnboundedSender<Rem>, stop: Arc<AtomicBool>) {
    for (r, s) in [(Rem::Searching, 7), (Rem::Pairing("Xiaomi RC".into(), String::new()), 3), (Rem::Ready("Xiaomi RC".into()), 0)] { if stop.load(Ordering::Relaxed) { return; } let _ = tx.unbounded_send(r); std::thread::sleep(Duration::from_secs(s)); }
}

/// «Ana García» → «anagarcia»: lo que admite Linux como nombre de usuario
fn user_name(t: &str) -> String {
    let t: String = t.to_lowercase().chars().map(|c| match c { 'á' | 'à' | 'â' => 'a', 'é' | 'è' | 'ê' => 'e', 'í' | 'î' => 'i', 'ó' | 'ô' => 'o', 'ú' | 'ü' | 'û' => 'u', 'ñ' => 'n', 'ç' => 'c', c => c }).filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')).take(31).collect();
    t.trim_start_matches(|c: char| !c.is_ascii_lowercase()).to_string()
}
fn city(z: &str) -> String { z.split_once('/').map_or(z, |x| x.1).replace('_', " ").replace('/', " · ") }

impl Setup {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let demo = std::env::var_os("BUZZ_DEMO").is_some();
        let mut tz_all: Vec<String> = Command::new("binstall").arg("--list-timezones").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().map(String::from).collect()).unwrap_or_default();
        if tz_all.is_empty() { tz_all = ZONES.iter().flat_map(|z| z.iter().map(|x| x.to_string())).chain(["UTC".to_string()]).collect(); }
        let mut s = Setup { focus: cx.focus_handle(), ok: Default::default(), demo, scr: Scr::Remote, sel: 0, back_to_summary: false, rem: Rem::Starting, stop: Default::default(), blink: true, ready: None,
            lang: 0, zones: Zones::Common, tz_all, tz: "Europe/Madrid".into(), user: String::new(), pass: String::new(), osk: None, shop: String::new(), shop_is: None, stats: false,
            msg: None, step: String::new(), progress: 0., error: String::new(), done: None, rebooting: false };
        s.focus.focus(w, cx);
        s.look(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            if this.update(cx, |s, cx| { s.tick(cx); cx.notify(); }).is_err() { break; }
        }).detach();
        // capturas de pantalla: abrir directamente una página
        if demo { if let Ok(p) = std::env::var("BUZZ_DEMO_PAGE") {
            if p != "0" { s.stop.store(true, Ordering::Relaxed); }
            if matches!(p.as_str(), "5" | "6" | "e") { s.user = "ana".into(); s.pass = "secreta".into(); }
            match p.as_str() { "1" => s.go(Scr::Lang, cx), "2" => s.go(Scr::Zone, cx), "3" => s.go(Scr::User, cx), "4" => s.go(Scr::Pass, cx), "t" => s.go(Scr::Shop, cx), "5" => s.go(Scr::Summary, cx), "6" => s.go(Scr::Work, cx), "e" => { s.error = "error de prueba".into(); s.go(Scr::Failed, cx) } _ => {} }
        } }
        s
    }
    fn say(&mut self, t: impl Into<SharedString>) { self.msg = Some((t.into(), Instant::now())); }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed); self.stop = Default::default(); self.rem = Rem::Starting; self.ready = None;
        let (tx, mut rx) = unbounded(); let (stop, demo) = (self.stop.clone(), self.demo);
        std::thread::spawn(move || if demo { demo_remote(tx, stop) } else { pair_remote(tx, stop) });
        cx.spawn(async move |this, cx| while let Some(r) = rx.next().await {
            if this.update(cx, |s, cx| { if matches!(r, Rem::Ready(_)) { s.ready = Some(Instant::now()); } s.rem = r; cx.notify(); }).is_err() { break; }
        }).detach();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.blink = !self.blink;
        if self.msg.as_ref().is_some_and(|m| m.1.elapsed().as_secs() >= 5) { self.msg = None; }
        // con el mando conectado se pasa solo al asistente
        if self.scr == Scr::Remote && self.ready.is_some_and(|t| t.elapsed().as_millis() > 2500) { self.go(Scr::Lang, cx); }
        if self.scr == Scr::Done && self.done.is_some_and(|t| t.elapsed().as_secs() >= 8) { self.reboot(); }
    }
    fn reboot(&mut self) { if !self.rebooting { self.rebooting = true; if !self.demo { let _ = Command::new("reboot").spawn(); } } }

    fn go(&mut self, s: Scr, cx: &mut Context<Self>) {
        if self.scr == Scr::Remote && s != Scr::Remote { self.stop.store(true, Ordering::Relaxed); }
        self.scr = s; self.osk = None; self.sel = 0;
        match s {
            Scr::Lang => self.sel = self.lang,
            Scr::Zone => { self.zones = Zones::Common; self.sel = self.zone_rows().iter().position(|z| *z == self.tz).unwrap_or(0); }
            Scr::User => self.osk = Some(Osk::new(&self.user, false)),
            Scr::Pass => self.osk = Some(Osk::new(&self.pass, false)),
            Scr::Shop => self.sel = 2,
            Scr::Summary => { self.back_to_summary = true; self.sel = 5; }
            Scr::Work => self.start(cx),
            Scr::Done => self.done = Some(Instant::now()),
            _ => {}
        }
    }
    /// Paso siguiente; si se vino del resumen a cambiar algo, se vuelve al resumen
    fn next(&mut self, cx: &mut Context<Self>) {
        let n = if self.back_to_summary { Scr::Summary } else { match self.scr { Scr::Remote => Scr::Lang, Scr::Lang => Scr::Zone, Scr::Zone => Scr::User, Scr::User => Scr::Pass, Scr::Pass => Scr::Shop, _ => Scr::Summary } };
        self.go(n, cx);
    }
    fn prev(&mut self, cx: &mut Context<Self>) {
        if self.back_to_summary && self.scr != Scr::Summary { return self.go(Scr::Summary, cx); }
        self.back_to_summary = false;
        match self.scr { Scr::Lang => { self.go(Scr::Remote, cx); self.look(cx); } Scr::Zone => self.go(Scr::Lang, cx), Scr::User => self.go(Scr::Zone, cx), Scr::Pass => self.go(Scr::User, cx), Scr::Shop => self.go(Scr::Pass, cx), Scr::Summary => self.go(Scr::Shop, cx), _ => {} }
    }

    fn zone_rows(&self) -> Vec<String> {
        match &self.zones {
            Zones::Common => { let mut v: Vec<String> = ZONES[self.lang].iter().map(|z| z.to_string()).filter(|z| self.tz_all.contains(z)).collect(); if !v.contains(&self.tz) && self.tz_all.contains(&self.tz) { v.insert(0, self.tz.clone()); } v.push("Otra zona".into()); v }
            Zones::Regions => { let mut v: Vec<String> = self.tz_all.iter().map(|z| z.split('/').next().unwrap_or(z).to_string()).collect(); v.sort(); v.dedup(); v }
            Zones::Cities(r) => self.tz_all.iter().filter(|z| z.split('/').next() == Some(r)).cloned().collect(),
        }
    }

    fn key(&mut self, k: &str, ch: Option<&str>, cx: &mut Context<Self>) {
        let k = if k == "hold" { "enter" } else { k };
        // teclado en pantalla: usuario, contraseña y código de tienda
        if let Some(mut o) = self.osk.take() {
            match o.key(k, ch) {
                OskEv::None => self.osk = Some(o),
                OskEv::Cancel => if self.scr == Scr::Shop { } else { self.prev(cx) },
                OskEv::Done => match self.scr {
                    Scr::User => { let u = user_name(&o.text);
                        if u.is_empty() || u == "root" { self.say("Escribe un nombre que empiece por una letra"); self.osk = Some(o); } else { self.user = u; self.next(cx); } }
                    Scr::Pass => if o.text.chars().count() < 4 { self.say("La contraseña tiene que tener al menos 4 caracteres"); self.osk = Some(o); } else { self.pass = o.text; self.next(cx); },
                    _ => self.set_shop(o.text.trim().to_string(), cx),
                },
            }
            return;
        }
        let back = matches!(k, "escape" | "backspace");
        let n = match self.scr { Scr::Lang => LANGS.len(), Scr::Zone => self.zone_rows().len(), Scr::Shop => 3, Scr::Summary => 6, _ => 0 };
        if n > 0 { match k { "up" => { self.sel = self.sel.saturating_sub(1); return; } "down" => { self.sel = (self.sel + 1).min(n - 1); return; } _ => {} } }
        match self.scr {
            // sin mando Bluetooth también se puede seguir, con un teclado o un mando USB
            Scr::Remote => if k == "enter" { self.next(cx); },
            Scr::Zone if back => match self.zones.clone() { Zones::Common => self.prev(cx), Zones::Regions => { self.zones = Zones::Common; self.sel = 0; } Zones::Cities(_) => { self.zones = Zones::Regions; self.sel = 0; } },
            Scr::Lang | Scr::Shop | Scr::Summary if back => self.prev(cx),
            Scr::Failed => if k == "enter" || back { self.go(Scr::Summary, cx); },
            Scr::Done => if k == "enter" { self.reboot(); },
            _ if k != "enter" => {}
            Scr::Lang => { if self.lang != self.sel { self.lang = self.sel; self.tz = ZONES[self.lang][0].into(); } self.next(cx); }
            Scr::Zone => { let v = self.zone_rows(); let Some(z) = v.get(self.sel).cloned() else { return };
                match &self.zones {
                    Zones::Common if self.sel == v.len() - 1 => { self.zones = Zones::Regions; self.sel = 0; }
                    Zones::Regions if !self.tz_all.contains(&z) => { self.zones = Zones::Cities(z); self.sel = 0; }
                    _ => { self.tz = z; self.next(cx); }
                } }
            Scr::Shop => match self.sel { 0 => self.osk = Some(Osk::new(&self.shop, false)), 1 => if self.shop.is_empty() { self.stats = !self.stats; } else { self.say("Con un código de tienda es necesario"); }, _ => self.shop_next(cx) },
            Scr::Summary => match self.sel { 0 => self.go(Scr::Lang, cx), 1 => self.go(Scr::Zone, cx), 2 => self.go(Scr::User, cx), 3 => self.go(Scr::Pass, cx), 4 => self.go(Scr::Shop, cx),
                _ => if self.user.is_empty() { self.go(Scr::User, cx) } else if self.pass.is_empty() { self.go(Scr::Pass, cx) } else { self.go(Scr::Work, cx) } },
            _ => {}
        }
    }

    fn shop_next(&mut self, cx: &mut Context<Self>) {
        match &self.shop_is { _ if self.shop.is_empty() => self.next(cx), Some(Ok(_)) => self.next(cx), Some(Err(e)) => { let m = format!("{e}. Corrígelo o bórralo"); self.say(m); } None => self.say("Comprobando el código…") }
    }
    /// Pregunta al servidor por la tienda. Sin internet se acepta igual: se comprobará al usar el equipo
    fn set_shop(&mut self, t: String, cx: &mut Context<Self>) {
        self.shop = t; self.shop_is = None; self.sel = 2;
        if self.shop.is_empty() { return; }
        let Some(code) = buzzster::stats::shop_code(&self.shop) else { self.shop_is = Some(Err("El código tiene 8 letras y números".into())); return };
        self.shop = code.clone(); let c = code.clone(); let job = cx.background_executor().spawn(async move { buzzster::stats::shop(&c) });
        cx.spawn(async move |this, cx| { let r = job.await; let _ = this.update(cx, |s, cx| if s.shop == code { s.shop_is = Some(match r { Ok(n) => Ok(n), Err(buzzster::Error::Offline(_)) => Ok(String::new()), Err(e) => Err(e.to_string()) }); cx.notify(); }); }).detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.progress = 0.05; self.step = "Preparando BuzzOS TV…".into(); self.error.clear();
        let (_, locale, keymap) = LANGS[self.lang];
        let mut args: Vec<String> = ["--auto", "--machine", "--firstboot", "1", "--hostname", "buzztv", "--user", &self.user, "--password", &self.pass, "--root-password", &self.pass, "--timezone", &self.tz,
            "--keymap", keymap, "--locale", locale, "--swap", "0", "--autologin", "1", "--profile", "tv", "--stats", if self.stats || !self.shop.is_empty() { "1" } else { "0" }].iter().map(|s| s.to_string()).collect();
        if !self.shop.is_empty() { let name = match &self.shop_is { Some(Ok(n)) if !n.is_empty() => n.clone(), _ => "la tienda".into() }; args.extend(["--shop".into(), self.shop.clone(), "--shop-name".into(), name]); }
        let demo = self.demo; let (tx, mut rx) = unbounded::<String>();
        std::thread::spawn(move || {
            if demo { for l in ["@OK usuario creado", "@OK zona horaria", "@OK servicios", "@DONE"] { std::thread::sleep(Duration::from_millis(1500)); let _ = tx.unbounded_send(l.into()); } return; }
            // la salida de errores se deja en el registro de la sesión
            let mut c = match Command::new("binstall").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).spawn() { Ok(c) => c, Err(e) => { let _ = tx.unbounded_send(format!("@ERROR no se pudo ejecutar binstall: {e}")); return; } };
            for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) { let _ = tx.unbounded_send(l); }
            let _ = tx.unbounded_send(format!("@EXIT {}", c.wait().ok().and_then(|s| s.code()).unwrap_or(1)));
        });
        cx.spawn(async move |this, cx| while let Some(l) = rx.next().await {
            if this.update(cx, |s, cx| {
                let (tag, rest) = l.split_once(' ').unwrap_or((&l, ""));
                match tag { "@OK" | "@INFO" => { s.step = rest.to_string(); s.progress = (s.progress + 0.08).min(0.95); } "@DONE" => { s.progress = 1.; s.go(Scr::Done, cx); }
                    "@ERROR" => { s.error = rest.to_string(); s.go(Scr::Failed, cx); }
                    "@EXIT" if s.scr == Scr::Work => { s.error = format!("La configuración terminó con el código {rest}"); s.go(Scr::Failed, cx); } _ => {} }
                cx.notify();
            }).is_err() { break; }
        }).detach();
    }

    // ------------------------------------------------------------ pantallas

    /// Dibujo de un mando con los dos botones que hay que mantener pulsados
    fn drawing(&self, k: f32) -> AnyElement {
        let lit = self.blink || matches!(self.rem, Rem::Pairing(..) | Rem::Ready(_));
        let round = |g: &'static str, s: f32| div().size(px(s * k)).rounded_full().bg(rgba(0xffffff14)).flex().items_center().justify_center().child(glyph(g, s * 0.45 * k).text_color(rgba(0xffffff66)));
        let hot = |inner: AnyElement| div().size(px(62. * k)).rounded_full().flex().items_center().justify_center().border_2().border_color(theme::accent()).bg(if lit { theme::accent() } else { rgba(0xffffff14) })
            .text_color(if lit { theme::on_accent() } else { theme::text() }).child(inner);
        let label = |t: &'static str| div().h(px(62. * k)).flex().items_center().gap_3().text_size(px(24. * k)).font_weight(FontWeight::SEMIBOLD).child(t);
        let bar = || div().w(px(34. * k)).h(px(3. * k)).bg(theme::accent());
        div().flex().items_end().gap_5()
            .child(div().pb(px(141. * k)).flex().flex_col().items_end().child(label("Inicio").child(bar())))
            .child(div().w(px(200. * k)).h(px(560. * k)).rounded(px(46. * k)).bg(rgb(0x1a1a20)).border_1().border_color(rgba(0xffffff2e)).shadow_lg().py(px(28. * k)).flex().flex_col().items_center().gap(px(22. * k))
                .child(round("power", 44.))
                .child(div().size(px(152. * k)).rounded_full().bg(rgba(0xffffff0f)).flex().items_center().justify_center().child(div().size(px(62. * k)).rounded_full().bg(rgba(0xffffff1c)).flex().items_center().justify_center().text_size(px(18. * k)).text_color(rgba(0xffffff88)).child("OK")))
                .child(div().flex().gap(px(28. * k)).child(round("back", 50.)).child(round("mic", 50.)))
                .child(div().flex_1())
                .child(div().flex().gap(px(26. * k)).child(hot(glyph("home", 28. * k).text_color(if lit { theme::on_accent() } else { theme::text() }).into_any_element()))
                    .child(hot(div().text_size(px(18. * k)).font_weight(FontWeight::SEMIBOLD).child("TV").into_any_element())))
                .child(div().h(px(84. * k)).flex().gap(px(28. * k)).items_center().child(round("volume", 50.)).child(round("apps", 50.))))
            .child(div().pb(px(141. * k)).child(div().flex().items_center().gap_3().child(bar()).child(label("Xiaomi TV"))))
            .into_any_element()
    }

    fn remote_view(&self, k: f32) -> AnyElement {
        let (icon, title, sub, col) = match &self.rem {
            Rem::Starting => ("bluetooth", "Preparando el Bluetooth…".to_string(), String::new(), theme::accent()),
            Rem::Missing => ("info", "No se encuentra el Bluetooth".into(), "Conecta un teclado o un mando USB y pulsa Intro para seguir.".into(), rgb(0xffb454)),
            Rem::Found(n) => ("bluetooth", format!("{n} encontrado"), "Sigue manteniendo los dos botones.".into(), theme::accent()),
            Rem::Searching => ("search", "Buscando el mando…".into(), "Acércalo a la Raspberry Pi.".into(), theme::accent()),
            Rem::Pairing(n, c) if c.is_empty() => ("bluetooth", format!("Conectando {n}…"), "Ya puedes soltar los botones.".into(), theme::accent()),
            Rem::Pairing(n, c) => ("bluetooth", format!("Conectando {n}…"), format!("Escribe este código en el aparato: {c}"), theme::accent()),
            Rem::Ready(n) => ("check", "¡Mando conectado!".into(), format!("{n} · empezamos…"), rgb(0x6ccb5f)),
            Rem::Retry(e) => ("info", "No se ha podido conectar".into(), format!("{e} Suelta los botones, espera un momento y mantenlos otra vez hasta que parpadee la luz del mando."), rgb(0xffb454)),
        };
        let n = |i: &'static str, t: &'static str| div().flex().items_center().gap_4().child(div().size(px(40. * k)).flex_none().rounded_full().bg(rgba(0xffffff1a)).flex().items_center().justify_center().text_size(px(20. * k)).font_weight(FontWeight::SEMIBOLD).child(i)).child(div().text_size(px(24. * k)).child(t));
        div().flex_1().min_h_0().px(px(tv::PAD)).flex().items_center().gap(px(60. * k))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(28. * k))
                .child(div().text_size(px(48. * k)).font_weight(FontWeight::SEMIBOLD).child("Conecta el mando"))
                .child(n("1", "Ponle las pilas y acércalo a la Raspberry Pi"))
                .child(n("2", "Mantén pulsados a la vez Inicio y Xiaomi TV"))
                .child(n("3", "Suéltalos cuando ponga «Conectando»"))
                .child(div().mt_4().p_6().rounded(px(16. * k)).bg(rgba(0xffffff0f)).border_1().border_color(rgba(0xffffff1f)).flex().items_center().gap_5()
                    .child(glyph(icon, 44. * k).text_color(col))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_size(px(28. * k)).font_weight(FontWeight::SEMIBOLD).child(title)).when(!sub.is_empty(), |d| d.child(div().text_size(px(19. * k)).text_color(rgba(0xffffffaa)).child(sub)))))
                .child(div().text_size(px(17. * k)).text_color(rgba(0xffffff88)).child("¿Es de otra marca? Ponlo en modo emparejamiento como indique su manual.")))
            .child(div().w(px(760. * k)).flex().justify_center().child(self.drawing(k)))
            .into_any_element()
    }

    fn big(&self, icon: &'static str, col: gpui::Rgba, title: &str, sub: String, bar: bool) -> AnyElement {
        div().flex_1().flex().flex_col().items_center().justify_center().gap_6().px(px(tv::PAD))
            .child(glyph(icon, 96.).text_color(col)).child(div().text_size(px(42.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
            .child(div().text_size(px(22.)).text_color(rgba(0xffffffaa)).child(sub))
            .when(bar, |d| d.child(div().w(px(700.)).h(px(8.)).rounded_full().bg(rgba(0xffffff22)).child(div().h_full().rounded_full().bg(theme::accent()).w(gpui::relative(self.progress)))))
            .into_any_element()
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) { self.focus.focus(window, cx); }
        let vh = (f32::from(window.viewport_size().height) - 260.).max(200.);
        let sel = self.sel;
        let click = |i: usize| cx.listener(move |s: &mut Self, _: &gpui::ClickEvent, _, cx| { s.sel = i; s.key("enter", None, cx); cx.notify(); });
        const NAV: [(&str, &str); 3] = [("↑ ↓", "elegir"), ("OK", "seguir"), ("Atrás", "volver")];
        const OSK: [(&str, &str); 3] = [("← → ↑ ↓", "moverse"), ("OK", "escribir"), ("Atrás", "volver")];
        let (head, body, keys): (Option<(&'static str, String, String)>, AnyElement, Vec<(&str, &str)>) = match self.scr {
            Scr::Remote => (None, self.remote_view((f32::from(window.viewport_size().height) / 1080.).clamp(0.55, 1.4)), vec![("OK", "seguir con el mando de la tele (HDMI-CEC), un teclado o un mando USB")]),
            Scr::Lang => (Some(("globe", "Idioma".into(), "¿En qué idioma quieres BuzzOS TV?".into())), tv::list(LANGS.iter().enumerate().map(|(i, l)| tv::row(("l", i), "globe", l.0, "", if self.lang == i { "✓" } else { "" }, sel == i).on_click(click(i)).into_any_element()).collect(), sel, vh).into_any_element(), NAV.to_vec()),
            Scr::Zone => { let v = self.zone_rows(); let last = v.len() - 1; let common = self.zones == Zones::Common;
                (Some(("clock", "Zona horaria".into(), match &self.zones { Zones::Cities(r) => r.clone(), _ => "Para que la hora sea la tuya".into() })), tv::list(v.into_iter().enumerate().map(|(i, z)| {
                    let more = common && i == last || self.zones == Zones::Regions && !self.tz_all.contains(&z);
                    tv::row(("z", i), if more { "globe" } else { "clock" }, if more { z.clone() } else { city(&z) }, if common && !more { z.split('/').next().unwrap_or("").to_string() } else { String::new() }, if z == self.tz { "✓" } else if more { "›" } else { "" }, sel == i).on_click(click(i)).into_any_element() }).collect(), sel, vh).into_any_element(), NAV.to_vec()) }
            Scr::User | Scr::Pass => (Some(if self.scr == Scr::User { ("person", "Tu nombre".into(), "Será el usuario de esta tele".into()) } else { ("lock", "Contraseña".into(), "Se pide al instalar apps o cambiar el sistema. Apúntala".into()) }),
                div().flex_1().flex().justify_center().items_center().children(self.osk.as_ref().map(|o| o.view(if self.scr == Scr::User { "¿Cómo te llamas?" } else { "Al menos 4 letras o números" }))).into_any_element(), OSK.to_vec()),
            Scr::Shop => { let code = !self.shop.is_empty();
                let st = match &self.shop_is { _ if !code => "Opcional. Solo si te lo ha preparado una tienda".to_string(), None => "Comprobando…".into(), Some(Ok(n)) if n.is_empty() => "Sin internet: se comprobará al usar la tele".into(), Some(Ok(n)) => n.clone(), Some(Err(e)) => e.clone() };
                let rows = vec![tv::row("s0", "package", "Código de tienda", st, self.shop.clone(), sel == 0).on_click(click(0)).into_any_element(),
                    tv::row("s1", "performance", "Contar que este equipo usa BuzzOS", if code { "Necesario para pagar a la tienda: un identificador del equipo, la versión y la tienda, una vez al día" } else { "Opcional. Una vez al día se envían un identificador del equipo y la versión. Nada personal" }, if self.stats || code { "Sí" } else { "No" }, sel == 1).on_click(click(1)).into_any_element(),
                    tv::row("s2", "check", "Seguir", "", "", sel == 2).on_click(click(2)).into_any_element()];
                (Some(("package", "Tienda y estadísticas".into(), "Todo es opcional".into())), tv::list(rows, sel, vh).into_any_element(), NAV.to_vec()) }
            Scr::Summary => { let r = |i: usize, g: &'static str, t: &'static str, v: String| tv::row(("r", i), g, t, "", v, sel == i).on_click(click(i)).into_any_element();
                let rows = vec![r(0, "globe", "Idioma", LANGS[self.lang].0.into()), r(1, "clock", "Zona horaria", city(&self.tz)), r(2, "person", "Usuario", self.user.clone()), r(3, "lock", "Contraseña", "•".repeat(self.pass.chars().count())),
                    r(4, "package", "Tienda y estadísticas", if !self.shop.is_empty() { self.shop.clone() } else if self.stats { "Estadísticas".into() } else { "Nada".into() }), r(5, "check", "Empezar", String::new())];
                (Some(("check", "Todo listo".into(), "Pulsa Empezar, o elige algo para cambiarlo".into())), tv::list(rows, sel, vh).into_any_element(), NAV.to_vec()) }
            Scr::Work => (None, self.big("settings", theme::accent(), "Preparando BuzzOS TV", self.step.clone(), true), vec![]),
            Scr::Done => (None, self.big("check", rgb(0x6ccb5f), "BuzzOS TV está listo", if self.rebooting { "Reiniciando…".into() } else { "Se reiniciará sola en unos segundos.".into() }, false), vec![("OK", "reiniciar ya")]),
            Scr::Failed => (None, self.big("info", rgb(0xff6b6b), "No se ha podido terminar", self.error.clone(), false), vec![("OK", "volver a intentarlo")]),
        };
        tv::backdrop().track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| { if let Some(k) = s.ok.down(ev.keystroke.key.as_str(), ev.is_held) { s.key(k, ev.keystroke.key_char.as_deref(), cx); cx.notify(); } }))
            .on_key_up(cx.listener(|s, ev: &gpui::KeyUpEvent, _, cx| if s.ok.up(ev.keystroke.key.as_str()) { s.key("enter", None, cx); cx.notify(); }))
            .when_some(head, |d, (i, t, s)| d.child(tv::header(i, t, s)))
            .child(body)
            .child(tv::hints(&keys))
            .when(self.scr == Scr::Shop, |d| d.when_some(self.osk.as_ref(), |d, o| d.child(tv::dialog(o.view("Código de tienda")))))
            .when_some(self.msg.clone(), |d, (t, _)| d.child(tv::toast(t)))
    }
}

fn main() {
    // diagnóstico del emparejamiento, sin ventana: enseña cada paso y los errores de BlueZ
    if std::env::args().nth(1).as_deref() == Some("--emparejar") {
        let (tx, mut rx) = futures::channel::mpsc::unbounded(); let t = Instant::now(); let h = std::thread::spawn(move || pair_remote(tx, Default::default()));
        futures::executor::block_on(async { use futures::StreamExt; while let Some(r) = rx.next().await { println!("{:6.1} s  {r:?}", t.elapsed().as_secs_f32()); } }); let _ = h.join(); return;
    }
 run_app_as("BuzzOS TV", 1920., 1080., Some("buzz-tv-setup".into()), |w, cx| Setup::new(w, cx)); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mandos() {
        let d = |name: &str, icon: &str, rssi| Dev { name: name.into(), icon: icon.into(), rssi, ..Default::default() };
        assert!(is_remote(&d("Xiaomi RC", "input-gaming", -50)) && is_remote(&d("Amazon Fire TV Remote", "input-keyboard", -60)) && is_remote(&d("MI RC", "", -60)));
        assert!(!is_remote(&d("Teclado K380", "input-keyboard", -50)) && !is_remote(&d("Xiaomi Buds", "audio-headset", -50)) && !is_remote(&d("Galaxy de Ana", "phone", -40)));
        assert!(!is_remote(&d("Xiaomi RC", "input-gaming", -200)), "recordado de antes, ya no se anuncia");
        assert!(!is_remote(&Dev { open: Some(false), ..d("Xiaomi RC", "", -50) })); assert!(is_remote(&Dev { open: Some(true), ..d("Xiaomi RC", "", -50) }));
        assert!(!is_remote(&Dev { paired: true, ..d("Xiaomi RC", "", -50) }));
    }
    #[test]
    fn usuarios() { assert_eq!(user_name("Ana García"), "anagarcia"); assert_eq!(user_name("2Pepe-1"), "pepe-1"); assert_eq!(user_name("123"), ""); }
}

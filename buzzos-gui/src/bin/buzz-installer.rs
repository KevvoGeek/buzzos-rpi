//! buzz-installer — instalador gráfico de BuzzOS («Probar» o «Instalar»), motor: binstall --machine
use buzz_apps::{account_ui::{AccountForm, Mode}, button, fluent::{self, glyph}, human, root, run_app, theme, Kind, SearchField};
use gpui::{div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, uniform_list, AnyElement, Context, Entity, FontWeight, KeyDownEvent, SharedString, Window};
use std::{io::{BufRead, BufReader}, path::PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Page { Welcome, Keyboard, Software, Timezone, Disk, User, Account, Shop, Summary, Installing, Done, Failed }

const STEPS: [(Page, &str); 9] = [(Page::Keyboard, "Teclado"), (Page::Software, "Tipo"), (Page::Timezone, "Zona horaria"), (Page::Disk, "Disco"),
    (Page::User, "Usuario"), (Page::Account, "Cuenta de Buzzster"), (Page::Shop, "Tienda y estadísticas"), (Page::Summary, "Resumen"), (Page::Installing, "Instalación")];
const LANGS: [(&str, &str); 4] = [("Español (España)", "es_ES.UTF-8"), ("Español (México)", "es_MX.UTF-8"), ("English (US)", "en_US.UTF-8"), ("Français", "fr_FR.UTF-8")];
const KEYMAPS: [(&str, &str); 8] = [("es", "Español"), ("la-latin1", "Latinoamericano"), ("us", "Inglés (EE. UU.)"), ("uk", "Inglés (Reino Unido)"),
    ("fr", "Francés"), ("de", "Alemán"), ("it", "Italiano"), ("pt-latin1", "Portugués")];
const TIPS: [&str; 5] = [
    "bpm es el gestor de paquetes de BuzzOS: bpm search, bpm install, bpm upgrade.",
    "La Tienda te permite instalar programas con un clic.",
    "bsvc gestiona los servicios: bsvc list, bsvc enable dhcpcd.",
    "bsh y bedit son la shell y el editor propios de BuzzOS, escritos en Rust.",
    "BuzzOS está construido desde cero siguiendo Linux From Scratch.",
];

#[derive(Clone)]
struct Disk { dev: String, size: u64, model: String, removable: bool }

struct Installer {
    page: Page,
    /// instalación mínima (solo consola) en lugar del escritorio
    minimal: bool,
    /// modo TV (pantalla de inicio buzz-tv a pantalla completa, para usar con mando desde el sofá)
    tv: bool,
    /// primer arranque de la Raspberry Pi: el sistema ya está en la tarjeta; no se elige disco ni se copia nada
    firstboot: bool,
    /// tamaño aproximado (escritorio, mínima)
    sizes: Option<(u64, u64)>,
    demo: bool,
    lang: usize,
    keymap: usize,
    tz_all: Vec<String>,
    tz: SearchField,
    timezone: String,
    disks: Vec<Disk>,
    disk: Option<usize>,
    swap: u64,
    erase_ok: bool,
    autologin: bool,
    user: SearchField,
    host: SearchField,
    pw1: SearchField,
    pw2: SearchField,
    error: Option<SharedString>,
    progress: f32,
    step: SharedString,
    log: Vec<String>,
    rx: Option<Receiver<String>>,
    tip: usize,
    firmware: String,
    /// cuenta de Buzzster (opcional)
    account: Entity<AccountForm>,
    /// código de tienda, lo que se sabe de él (nombre o motivo) y si se envían estadísticas
    shop: SearchField, shop_is: Option<Result<String, String>>, shop_asked: String, stats: bool,
}

fn binstall(args: &[&str]) -> String {
    Command::new("binstall").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

impl Installer {
    fn new(cx: &mut Context<Self>) -> Self {
        let demo = std::env::var("BUZZ_DEMO").is_ok();
        let mut tz_all: Vec<String> = binstall(&["--list-timezones"]).lines().map(String::from).collect();
        if tz_all.is_empty() { tz_all = ["UTC", "Europe/Madrid", "America/Mexico_City", "America/Bogota", "America/Argentina/Buenos_Aires"].map(String::from).to_vec(); }
        let mut disks: Vec<Disk> = binstall(&["--list-disks"]).lines().filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Some(Disk { dev: f.first()?.to_string(), size: f.get(1)?.parse().ok()?, model: f.get(2).unwrap_or(&"").to_string(), removable: f.get(3) == Some(&"1") })
        }).collect();
        if demo && disks.is_empty() {
            disks = vec![Disk { dev: "/dev/vda".into(), size: 64 << 30, model: "Disco virtual (demo)".into(), removable: false },
                         Disk { dev: "/dev/sdb".into(), size: 32 << 30, model: "Memoria USB (demo)".into(), removable: true }];
        }
        let firmware = binstall(&["--firmware"]).trim().to_string();
        let mut pw1 = SearchField::new("contraseña", cx); pw1.secret = true; pw1.width = 320.;
        let mut pw2 = SearchField::new("repite la contraseña", cx); pw2.secret = true; pw2.width = 320.;
        let mut user = SearchField::new("p. ej. ana", cx); user.width = 320.;
        let mut host = SearchField::new("buzzos", cx); host.width = 320.;
        let mut tz = SearchField::new("buscar ciudad o región…", cx); tz.width = 420.;
        // tamaño de cada tipo de instalación (recorre el sistema: en segundo plano)
        cx.spawn(async move |this, cx| {
            let out = cx.background_executor().spawn(async move { binstall(&["--profile-sizes"]) }).await;
            let get = |k: &str| out.lines().find_map(|l| l.strip_prefix(&format!("{k}\t"))).and_then(|v| v.trim().parse::<u64>().ok());
            if let (Some(d), Some(m)) = (get("desktop"), get("minimal")) {
                let _ = this.update(cx, |s, cx| { s.sizes = Some((d, m)); cx.notify(); });
            }
        }).detach();
        let account = cx.new(|cx| AccountForm::new(Mode::Login, cx));
        cx.observe(&account, |_, _, cx| cx.notify()).detach();
        let mut shop = SearchField::new("XXXX-XXXX", cx); shop.width = 150.;
        Installer { shop, shop_is: None, shop_asked: String::new(), stats: false, account, page: Page::Welcome, demo, lang: 0, keymap: 0, timezone: "Europe/Madrid".into(), tz_all, tz, disk: if disks.len() == 1 { Some(0) } else { None },
            disks, swap: 2, erase_ok: false, autologin: true, minimal: false, tv: std::path::Path::new("/etc/buzzos-firstboot").exists() || std::env::var("BUZZ_FIRSTBOOT").is_ok(),
            firstboot: std::path::Path::new("/etc/buzzos-firstboot").exists() || std::env::var("BUZZ_FIRSTBOOT").is_ok(), sizes: None, user, host, pw1, pw2, error: None, progress: 0.0, step: "".into(), log: vec![], rx: None, tip: 0,
            firmware: if firmware.is_empty() { "BIOS".into() } else { firmware } }
    }

    fn fields(&mut self) -> Vec<&mut SearchField> {
        match self.page {
            Page::Timezone => vec![&mut self.tz],
            Page::User => vec![&mut self.user, &mut self.host, &mut self.pw1, &mut self.pw2],
            Page::Shop => vec![&mut self.shop],
            _ => vec![],
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self.page {
            Page::Timezone if !self.tz_all.contains(&self.timezone) => Err("elige una zona horaria de la lista".into()),
            Page::Disk if self.disk.is_none() => Err("elige el disco donde instalar".into()),
            Page::Disk if !self.erase_ok => Err("confirma que se puede borrar el disco".into()),
            Page::User => {
                let u = &self.user.text;
                if u.is_empty() || !u.chars().next().unwrap().is_ascii_lowercase() || !u.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') || u == "root" {
                    return Err("nombre de usuario: minúsculas y números, empezando por letra".into());
                }
                let h = if self.host.text.is_empty() { "buzzos" } else { &self.host.text };
                if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') { return Err("nombre del equipo: solo letras, números y guiones".into()); }
                if self.pw1.text.len() < 4 { return Err("la contraseña debe tener al menos 4 caracteres".into()); }
                if self.pw1.text != self.pw2.text { return Err("las contraseñas no coinciden".into()); }
                Ok(())
            }
            Page::Shop if !self.shop.text.trim().is_empty() => match &self.shop_is { Some(Ok(_)) => Ok(()), Some(Err(e)) => Err(format!("{e}. Corrígelo o bórralo")), None => Err("espera a que se compruebe el código de tienda".into()) },
            _ => Ok(()),
        }
    }

    fn go(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if p > self.page { if let Err(e) = self.validate() { self.error = Some(e.into()); return; } }
        self.error = None;
        self.page = p;
        if let Some(f) = self.fields().into_iter().next() { let h = f.focus.clone(); h.focus(w, cx); }
        if p == Page::Account { let h = if self.host.text.is_empty() { "buzzos".to_string() } else { self.host.text.clone() }; self.account.update(cx, |a, cx| { a.device = h; a.focus(w, cx); }); }
        if p == Page::Installing { self.start(cx); }
    }

    fn next(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let n = match self.page {
            Page::Welcome => Page::Keyboard, Page::Keyboard if self.firstboot => Page::Timezone, Page::Keyboard => Page::Software, Page::Software => Page::Timezone, Page::Timezone if self.firstboot => Page::User, Page::Timezone => Page::Disk,
            Page::Disk => Page::User, Page::User if self.minimal => Page::Summary, Page::User if self.firstboot => Page::Shop, Page::User => Page::Account, Page::Account => Page::Shop, Page::Shop => Page::Summary, Page::Summary => Page::Installing, p => p,
        };
        self.go(n, w, cx);
    }

    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let p = match self.page {
            Page::Keyboard => Page::Welcome, Page::Software => Page::Keyboard, Page::Timezone if self.firstboot => Page::Keyboard, Page::Timezone => Page::Software, Page::Disk => Page::Timezone,
            Page::User if self.firstboot => Page::Timezone, Page::User => Page::Disk, Page::Account => Page::User, Page::Summary if self.minimal => Page::User, Page::Summary => Page::Shop, Page::Shop if self.firstboot => Page::User, Page::Shop => Page::Account, Page::Failed => Page::Summary, p => p,
        };
        self.go(p, w, cx);
    }

    /// Pregunta al servidor por la tienda cuando el código está completo. Sin internet se acepta igual: se comprobará al usar el equipo
    fn check_shop(&mut self, cx: &mut Context<Self>) {
        let Some(code) = buzzster::stats::shop_code(&self.shop.text) else { self.shop_asked.clear(); self.shop_is = Some(Err("El código tiene 8 letras y números".into())); return };
        if self.shop_asked == code { return; } self.shop_asked = code.clone(); self.shop_is = None; let c = code.clone(); let job = cx.background_executor().spawn(async move { buzzster::stats::shop(&c) });
        cx.spawn(async move |this, cx| { let r = job.await; let _ = this.update(cx, |s, cx| { if s.shop_asked == code { s.shop_is = Some(match r { Ok(n) => Ok(n), Err(buzzster::Error::Offline(_)) => Ok(String::new()), Err(e) => Err(e.to_string()) }); cx.notify(); } }); }).detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = channel::<String>();
        self.rx = Some(rx);
        self.progress = 0.0;
        self.log.clear();
        let dev = if self.firstboot { String::new() } else { self.disks[self.disk.unwrap()].dev.clone() };
        let host = if self.host.text.is_empty() { "buzzos".to_string() } else { self.host.text.clone() };
        // la sesión va en un archivo solo legible por root (en memoria: /run es tmpfs), no en los argumentos, que los ve cualquiera
        let ses = PathBuf::from("/run/buzzster-sesion"); let _ = std::fs::remove_file(&ses);
        let has = !self.minimal && self.account.read(cx).session.as_ref().is_some_and(|s| !self.demo && s.save_to(&ses).is_ok());
        let mut args: Vec<String> = ["--auto", "--machine", if self.firstboot { "--firstboot" } else { "--disk" }, if self.firstboot { "1" } else { &dev }, "--hostname", &host, "--user", &self.user.text,
            "--password", &self.pw1.text, "--root-password", &self.pw1.text, "--timezone", &self.timezone,
            "--keymap", KEYMAPS[self.keymap].0, "--locale", LANGS[self.lang].1, "--swap", &self.swap.to_string(), "--autologin", if self.autologin { "1" } else { "0" },
            "--profile", if self.minimal { "minimal" } else if self.tv { "tv" } else { "desktop" }]
            .iter().map(|s| s.to_string()).collect();
        if !self.minimal { let code = buzzster::stats::shop_code(&self.shop.text).unwrap_or_default(); let name = match &self.shop_is { Some(Ok(n)) if !code.is_empty() => n.clone(), _ => String::new() };
            args.extend(["--stats".into(), if self.stats || !code.is_empty() { "1" } else { "0" }.into()]); if !code.is_empty() { args.extend(["--shop".into(), code, "--shop-name".into(), if name.is_empty() { "la tienda".into() } else { name }]); } }
        if has { args.extend(["--buzzster-session".into(), ses.display().to_string()]); }
        let demo = self.demo;
        std::thread::spawn(move || {
            if demo {
                // simulación para probar la interfaz sin tocar discos
                for (i, l) in ["@STEP 6 7 Instalando", "@INFO particionando", "@OK tabla GPT creada", "@OK ext4, FAT32 y swap listos"].iter().enumerate() {
                    let _ = tx.send(l.to_string()); std::thread::sleep(Duration::from_millis(400 + i as u64 * 100));
                }
                for p in (0..=100).step_by(4) { let _ = tx.send(format!("@PROGRESS {p} {} / 2.1 GiB", p * 21 / 1000)); std::thread::sleep(Duration::from_millis(120)); }
                for l in ["@STEP 7 7 Configuración final", "@OK usuario creado", "@OK GRUB instalado", "@DONE"] { let _ = tx.send(l.into()); std::thread::sleep(Duration::from_millis(500)); }
                return;
            }
            let child = Command::new("binstall").args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
            let mut child = match child { Ok(c) => c, Err(e) => { let _ = tx.send(format!("@ERROR no se pudo ejecutar binstall: {e}")); return; } };
            let err = child.stderr.take().unwrap();
            let tx2 = tx.clone();
            std::thread::spawn(move || for l in BufReader::new(err).lines().map_while(Result::ok) { let _ = tx2.send(format!("@LOG {l}")); });
            for l in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) { let _ = tx.send(l); }
            let st = child.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
            let _ = std::fs::remove_file("/run/buzzster-sesion");
            let _ = tx.send(format!("@EXIT {st}"));
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let alive = this.update(cx, |s, cx| { s.poll(); cx.notify(); s.page == Page::Installing }).unwrap_or(false);
            if !alive { break; }
        }).detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            if !this.update(cx, |s, cx| { s.tip = (s.tip + 1) % TIPS.len(); cx.notify(); s.page == Page::Installing }).unwrap_or(false) { break; }
        }).detach();
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        while let Ok(l) = rx.try_recv() {
            let (tag, rest) = l.split_once(' ').unwrap_or((l.as_str(), ""));
            match tag {
                "@STEP" => {
                    let mut it = rest.splitn(3, ' ');
                    let (n, t, title) = (it.next().unwrap_or("0"), it.next().unwrap_or("7"), it.next().unwrap_or(""));
                    self.step = title.to_string().into();
                    // pasos 6-7 de binstall: particionar/copiar (0-85 %) y configurar (85-100 %)
                    if n == "7" && t == "7" { self.progress = self.progress.max(0.86); }
                }
                "@PROGRESS" => {
                    let (pct, label) = rest.split_once(' ').unwrap_or((rest, ""));
                    let p: f32 = pct.parse().unwrap_or(0.0);
                    self.progress = 0.08 + p / 100.0 * 0.77;
                    self.step = format!("Copiando BuzzOS… {label}").into();
                }
                "@OK" | "@INFO" => { self.log.push(rest.to_string()); if self.progress < 0.08 { self.progress += 0.02; } else if self.progress >= 0.86 { self.progress = (self.progress + 0.04).min(0.99); } }
                "@DONE" => { self.progress = 1.0; self.page = Page::Done; }
                "@ERROR" => { self.error = Some(rest.to_string().into()); self.page = Page::Failed; }
                "@EXIT" if rest != "0" && self.page == Page::Installing => {
                    self.error.get_or_insert_with(|| format!("binstall terminó con código {rest}").into()); self.page = Page::Failed;
                }
                "@LOG" => self.log.push(rest.to_string()),
                _ => {}
            }
            if self.log.len() > 200 { self.log.remove(0); }
        }
    }
}

/// Fila de lista al estilo de la configuración inicial de Windows 11
fn list_row(id: (&'static str, usize), label: String, sub: String, active: bool) -> gpui::Stateful<gpui::Div> {
    div().id(id).relative().w_full().flex().flex_none().items_center().gap_3().px_4().min_h(px(44.)).py_1().rounded(px(4.)).cursor_pointer()
        .when(active, |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
        .when(active, |d| d.child(div().absolute().left(px(0.)).top(px(14.)).w(px(3.)).h(px(16.)).rounded_full().bg(theme::accent())))
        .child(div().flex().flex_col().flex_1().child(div().text_sm().child(label))
            .when(!sub.is_empty(), |d| d.child(div().text_xs().text_color(fluent::text2()).child(sub))))
}

fn labeled(label: &str, field: gpui::Div) -> gpui::Div {
    div().flex().flex_col().gap_1().child(div().text_sm().child(label.to_string())).child(field)
}

fn list_box() -> gpui::Div {
    div().flex().flex_col().gap(px(2.)).p_1().rounded(px(6.)).bg(rgba(0x0000001f)).border_1().border_color(fluent::stroke())
}

/// Lado izquierdo de la tarjeta: ilustración, título y explicación
fn hero(icon: &str, title: &str, sub: &str, step: Option<(usize, usize, &str)>) -> gpui::Div {
    div().w(px(360.)).flex_none().flex().flex_col().justify_center().gap_4().pl(px(56.)).pr_6()
        .when_some(step.map(|(n, of, t)| format!("Paso {n} de {of} · {t}")), |d, t| d.child(div().text_xs().text_color(fluent::text2()).child(t)))
        .child(div().size(px(120.)).rounded_full().flex().items_center().justify_center()
            .bg(linear_gradient(135., linear_color_stop(rgb(theme::mix(theme::accent_hex(), 0x000000, 0.35)), 0.), linear_color_stop(rgb(theme::mix(theme::accent_hex(), 0x1a1a1a, 0.85)), 1.)))
            .border_1().border_color(rgba(0xffffff1f))
            .child(glyph(icon, 56.).text_color(rgb(theme::mix(theme::accent_hex(), 0xffffff, 0.35)))))
        .child(div().text_size(px(28.)).line_height(px(36.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .child(div().text_sm().text_color(fluent::text2()).child(sub.to_string()))
}

impl Render for Installer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page;
        let step_no = { let v: Vec<_> = STEPS.iter().filter(|(p, _)| !self.firstboot || !matches!(p, Page::Software | Page::Disk | Page::Account)).collect(); v.iter().position(|(p, _)| *p == page).map(|i| (i + 1, v.len(), v[i].1)) };
        // (lado izquierdo, lado derecho)
        let (left, right): (gpui::Div, AnyElement) = match page {
            Page::Welcome => (div(), div().into_any_element()),

            Page::Keyboard => (hero("keyboard", "¿Es esta la distribución del teclado correcta?", "Elige la que coincide con las teclas de tu equipo. Podrás cambiarla después en Configuración.", step_no),
                list_box().children(KEYMAPS.iter().enumerate().map(|(i, (code, name))| {
                    list_row(("km", i), name.to_string(), code.to_string(), self.keymap == i)
                        .on_click(cx.listener(move |s, _, _, cx| { s.keymap = i; cx.notify(); }))
                })).into_any_element()),

            Page::Software => {
                let minimal = self.minimal;
                let tv = self.tv;
                let tv_option = self.firstboot || cfg!(target_arch = "aarch64");
                let size = |b: Option<u64>| b.map(|b| format!("Ocupa unos {}", human(b))).unwrap_or_else(|| "calculando tamaño…".into());
                let card = |id: &'static str, on: bool, icon: &'static str, title: &'static str, text: &'static str, sz: String| {
                    div().id(id).flex().items_start().gap_4().p_4().rounded(px(6.)).cursor_pointer()
                        .bg(if on { fluent::subtle_strong() } else { fluent::subtle() }).border_1().border_color(if on { theme::accent() } else { fluent::stroke() })
                        .hover(|s| s.bg(fluent::subtle_strong()))
                        .child(div().pt_1().child(fluent::radio(on)))
                        .child(div().flex().flex_col().gap_1().flex_1()
                            .child(div().flex().items_center().gap_2().child(glyph(icon, 18.)).child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title)))
                            .child(div().text_sm().text_color(fluent::text2()).child(text))
                            .child(div().text_xs().text_color(fluent::text3()).child(sz)))
                };
                (hero("apps", if self.firstboot { "¿Cómo vas a usar BuzzOS?" } else { "¿Qué quieres instalar?" }, if self.firstboot { "Podrás cambiarlo después instalando o quitando paquetes con bpm." } else { "El instalador no se copia al sistema instalado en ningún caso." }, step_no),
                 div().flex().flex_col().gap_3()
                    .child(card("sw-desktop", !minimal && !tv, "desktop", "Escritorio BuzzOS (recomendado)",
                        "Escritorio de estilo Fluent con menú Inicio, Explorador de archivos, Tienda, Administrador de tareas, Configuración y terminal.",
                        size(self.sizes.map(|s| s.0)))
                        .on_click(cx.listener(|s, _, _, cx| { s.minimal = false; s.tv = false; cx.notify(); })))
                    .when(tv_option, |d| d.child(card("sw-tv", tv, "video", "Modo TV",
                        "Para la tele: pantalla de inicio con mosaicos grandes, todo a pantalla completa y manejo con el mando, el teclado o un ratón. Entra solo al encender.",
                        size(self.sizes.map(|s| s.0)))
                        .on_click(cx.listener(|s, _, _, cx| { s.minimal = false; s.tv = true; s.autologin = true; cx.notify(); }))))
                    .child(card("sw-minimal", minimal, "run", "Mínima (solo consola)",
                        "Sistema base con bpm, bsh, bedit, bsvc y red. Sin entorno gráfico: ideal para servidores o equipos modestos.",
                        size(self.sizes.map(|s| s.1)))
                        .on_click(cx.listener(|s, _, _, cx| { s.minimal = true; s.tv = false; cx.notify(); })))
                    .child(div().text_xs().text_color(fluent::text2()).child("Desde una instalación mínima puedes añadir el escritorio más tarde con «bpm install buzz-desktop»."))
                    .into_any_element())
            }

            Page::Timezone => {
                let q = self.tz.text.to_lowercase();
                let list: Vec<String> = self.tz_all.iter().filter(|t| q.is_empty() || t.to_lowercase().contains(&q)).cloned().collect();
                let cur = self.timezone.clone();
                (hero("globe", "¿En qué zona horaria estás?", &format!("Seleccionada: {}", cur.replace('_', " ")), step_no),
                 div().flex().flex_col().gap_3().size_full()
                    .child(fluent::search_box(&self.tz, window))
                    .child(list_box().flex_1().min_h_0().child(uniform_list("tz", list.len(), cx.processor(move |_s, r: std::ops::Range<usize>, _w, cx| {
                        r.map(|i| {
                            let t = list[i].clone();
                            let t2 = t.clone();
                            let (region, city) = t.split_once('/').map(|(a, b)| (a.to_string(), b.replace('_', " "))).unwrap_or((t.clone(), String::new()));
                            list_row(("tzr", i), if city.is_empty() { region.clone() } else { city }, region, t == cur)
                                .on_click(cx.listener(move |s, _, _, cx| { s.timezone = t2.clone(); cx.notify(); }))
                        }).collect()
                    })).flex_1()))
                    .into_any_element())
            }

            Page::Disk => (hero("storage", "¿Dónde quieres instalar BuzzOS?", "Se usará el disco completo con una tabla GPT que arranca tanto con BIOS como con UEFI.", step_no),
                div().flex().flex_col().gap_3()
                .when(self.disks.is_empty(), |d| d.child(fluent::info_bar(fluent::Severity::Error, "No se encontró ningún disco libre de al menos 4 GiB.")))
                .child(list_box().children(self.disks.iter().enumerate().map(|(i, d)| {
                    list_row(("disk", i), format!("{}  ·  {}", d.dev, human(d.size)), format!("{}{}", d.model, if d.removable { " · extraíble" } else { "" }), self.disk == Some(i))
                        .child(buzz_apps::icons::icon(if d.removable { &["drive-removable-media-usb", "drive-removable-media"] } else { &["drive-harddisk", "drive-harddisk-system"] }, 28., ""))
                        .on_click(cx.listener(move |s, _, _, cx| { s.disk = Some(i); s.erase_ok = false; cx.notify(); }))
                })))
                .child(div().flex().items_center().gap_3().mt_1()
                    .child(div().flex_1().text_sm().child("Memoria de intercambio (swap)"))
                    .child(button("swap-", "−", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.swap = s.swap.saturating_sub(1); cx.notify(); })))
                    .child(div().w(px(70.)).text_center().text_sm().child(if self.swap == 0 { "ninguna".to_string() } else { format!("{} GiB", self.swap) }))
                    .child(button("swap+", "+", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.swap = (s.swap + 1).min(16); cx.notify(); }))))
                .when_some(self.disk.map(|i| self.disks[i].clone()), |el, d| {
                    let layout = div().flex().h(px(30.)).w_full().rounded(px(4.)).overflow_hidden().text_xs().text_color(rgb(0x000000))
                        .child(div().w(px(56.)).bg(theme::info()).flex().items_center().justify_center().child("EFI"))
                        .when(self.swap > 0, |l| l.child(div().w(px(84.)).bg(theme::muted()).flex().items_center().justify_center().child(format!("swap {}G", self.swap))))
                        .child(div().flex_1().bg(theme::accent()).flex().items_center().justify_center().child(format!("BuzzOS (ext4) · {}", human(d.size.saturating_sub((self.swap << 30) + (513 << 20))))));
                    el.child(layout).child(div().id("erase").flex().items_center().gap_3().p_3().rounded(px(4.)).cursor_pointer()
                        .bg(theme::danger_dim()).border_1().border_color(if self.erase_ok { theme::danger() } else { rgba(0x00000000) })
                        .on_click(cx.listener(|s, _, _, cx| { s.erase_ok = !s.erase_ok; cx.notify(); }))
                        .child(fluent::checkbox(self.erase_ok))
                        .child(div().flex_1().min_w_0().text_sm().child(format!("Entiendo que se borrarán todos los datos de {} ({})", d.dev, d.model))))
                })
                .into_any_element()),

            Page::User => (hero("person", "¿Quién va a usar este equipo?", "Se creará tu cuenta de administrador (grupo wheel). La contraseña también será la de root.", step_no),
                div().flex().flex_col().gap_4()
                .child(labeled("Nombre de usuario", self.user.render(window)))
                .child(labeled("Nombre del equipo", self.host.render(window)))
                .child(labeled("Contraseña", self.pw1.render(window)))
                .child(labeled("Confirmar contraseña", self.pw2.render(window)))
                .child(div().id("autologin").flex().items_center().gap_4().p_3().rounded(px(6.)).cursor_pointer()
                    .bg(fluent::subtle()).border_1().border_color(fluent::stroke())
                    .on_click(cx.listener(|s, _, _, cx| { s.autologin = !s.autologin; cx.notify(); }))
                    .child(div().flex().flex_col().flex_1()
                        .child(div().text_sm().child("Iniciar sesión automáticamente"))
                        .child(div().text_xs().text_color(fluent::text2()).child(if self.minimal {
                            "Al encender entra directamente en la consola con tu usuario."
                        } else { "El escritorio se abre al encender sin pedir la contraseña." })))
                    .child(fluent::toggle(self.autologin)))
                .child(div().text_xs().text_color(fluent::text2()).child("Tab cambia de campo · Intro continúa"))
                .into_any_element()),

            Page::Account => {
                let (mode, ses) = { let a = self.account.read(cx); (a.mode, a.session.as_ref().map(|s| s.name.clone())) };
                let (t, d) = match mode {
                    Mode::Done => (format!("Hola, {}", ses.unwrap_or_default()), "Al terminar la instalación tendrás la sesión iniciada."),
                    Mode::Register => ("Crea tu cuenta de Buzzster".into(), "Para guardar archivos, copias, contraseñas, notas y calendario, cifrados antes de salir de tu equipo."),
                    _ => ("Tu cuenta de Buzzster".into(), "Es opcional. Puedes seguir sin ella y entrar cuando quieras desde Configuración > Cuentas."),
                };
                (hero("person", &t, d, step_no), div().child(self.account.clone()).into_any_element())
            }

            Page::Shop => {
                let code = !self.shop.text.trim().is_empty();
                (hero("performance", "Tienda y estadísticas", "Los dos apartados son opcionales.", step_no),
                 div().flex().flex_col().gap_5()
                    .child(labeled("Código de la tienda que te lo instala", self.shop.render(window)))
                    .child(div().text_sm().map(|x| match &self.shop_is { _ if !code => x.text_color(fluent::text2()).child("Si lo instalas tú, déjalo vacío."), Some(Ok(n)) if n.is_empty() => x.child("No hay internet: el código se comprobará al usar el equipo."), Some(Ok(n)) => x.child(format!("Instalado por {n}")), Some(Err(e)) => x.text_color(theme::danger()).child(e.clone()), None => x.text_color(fluent::text2()).child("Comprobando…") }))
                    .child(div().id("stats").flex().items_start().gap_3().p_4().rounded(px(6.)).bg(rgba(0x0000001f)).border_1().border_color(fluent::stroke()).child(fluent::checkbox(self.stats || code)).child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_sm().child("Contar que este equipo usa BuzzOS"))
                        .child(div().text_xs().text_color(fluent::text2()).child(if code { "Es necesario para pagar a la tienda. Una vez al día se envían un identificador del equipo, la versión y la tienda. Nada personal. Se puede apagar después en Configuración > Cuentas." } else { "Una vez al día se envían un identificador del equipo y la versión. Nada personal. Se puede cambiar después en Configuración > Cuentas." })))
                        .when(!code, |d| d.cursor_pointer().on_click(cx.listener(|s, _, _, cx| { s.stats = !s.stats; cx.notify(); }))))
                    .into_any_element())
            }

            Page::Summary => {
                let d = self.disk.map(|i| self.disks[i].clone());
                (hero("check", if self.firstboot { "Todo listo" } else { "Todo listo para instalar" }, if self.firstboot { "Revisa la configuración. Al pulsar «Instalar» se prepara BuzzOS en esta tarjeta." } else { "Revisa la configuración. Al pulsar «Instalar» se escribirá en el disco." }, step_no),
                 div().flex().flex_col().p_4().rounded(px(6.)).bg(rgba(0x0000001f)).border_1().border_color(fluent::stroke())
                    .child(sum("Idioma", LANGS[self.lang].0.to_string()))
                    .child(sum("Teclado", format!("{} ({})", KEYMAPS[self.keymap].1, KEYMAPS[self.keymap].0)))
                    .child(sum("Zona horaria", self.timezone.replace('_', " ")))
                    .when(!self.firstboot, |e| e.child(sum("Disco", d.map(|d| format!("{} · {} · {}", d.dev, human(d.size), d.model)).unwrap_or_default()))
                        .child(sum("Swap", if self.swap == 0 { "ninguna".into() } else { format!("{} GiB", self.swap) })))
                    .child(sum("Tipo", if self.minimal { "Mínima (solo consola)".into() } else if self.tv { "Modo TV".into() } else { "Escritorio BuzzOS".to_string() }))
                    .child(sum("Usuario", format!("{}{}", self.user.text, if self.autologin { " · inicio de sesión automático" } else { "" })))
                    .child(sum("Equipo", if self.host.text.is_empty() { "buzzos".into() } else { self.host.text.clone() }))
                    .when(!self.minimal && !self.firstboot, |d| d.child(sum("Cuenta de Buzzster", self.account.read(cx).session.as_ref().map_or("Sin cuenta".into(), |s| s.email.clone()))))
                    .child(sum("Arranque", if self.firstboot { "Raspberry Pi (firmware de la placa)".to_string() } else { format!("GRUB para BIOS y UEFI (detectado: {})", self.firmware) }))
                    .into_any_element())
            }

            Page::Installing | Page::Done | Page::Failed => {
                let done = page == Page::Done;
                let failed = page == Page::Failed;
                (hero(if done { "check" } else if failed { "close" } else { "update" },
                      if done { "BuzzOS se ha instalado" } else if failed { "La instalación no se pudo completar" } else { "Instalando BuzzOS" },
                      if done && self.firstboot { "Reinicia para empezar a usar BuzzOS." } else if done { "Retira el medio de instalación y reinicia para empezar a usar BuzzOS." } else if failed { "Revisa el mensaje y el registro. No se ha reiniciado nada." } else { "Esto tardará unos minutos. No apagues el equipo." },
                      if done || failed { None } else { step_no }),
                 div().flex().flex_col().gap_3().size_full().justify_center()
                    .child(div().flex().justify_between().text_sm()
                        .child(div().text_color(if failed { theme::danger() } else { theme::text() }).child(if failed { self.error.clone().unwrap_or_default().to_string() } else { self.step.to_string() }))
                        .child(div().text_color(fluent::text2()).child(format!("{:.0} %", self.progress * 100.0))))
                    .child(div().h(px(4.)).w_full().rounded_full().bg(fluent::subtle_strong())
                        .child(div().h_full().rounded_full().w(gpui::relative(self.progress.clamp(0.0, 1.0))).bg(if failed { theme::danger() } else { theme::accent() })))
                    .when(!done && !failed, |d| d.child(div().mt_4().child(fluent::info_bar(fluent::Severity::Info, format!("¿Sabías que…? {}", TIPS[self.tip])))))
                    .child(div().id("log").mt_2().h(px(150.)).overflow_y_scroll().p_3().rounded(px(6.)).bg(rgba(0x0000002e)).border_1().border_color(fluent::stroke())
                        .font_family(theme::MONO).text_xs().text_color(fluent::text2()).children(self.log.iter().rev().take(40).map(|l| div().child(l.clone()))))
                    .into_any_element())
            }
        };

        let welcome = page == Page::Welcome;
        root()
            .bg(linear_gradient(160., linear_color_stop(rgb(theme::mix(theme::accent_hex(), 0x101010, 0.82)), 0.), linear_color_stop(rgb(0x141414), 1.)))
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                let key = ev.keystroke.key.as_str();
                if key == "enter" && s.page != Page::Installing && s.page != Page::Welcome && s.page != Page::Done { s.next(w, cx); cx.notify(); return; }
                let focused: Option<usize> = s.fields().iter().position(|f| f.focus.is_focused(w));
                if key == "tab" {
                    let fs = s.fields();
                    if !fs.is_empty() {
                        let n = focused.map(|i| (i + if ev.keystroke.modifiers.shift { fs.len() - 1 } else { 1 }) % fs.len()).unwrap_or(0);
                        let h = fs[n].focus.clone();
                        drop(fs);
                        h.focus(w, cx);
                    }
                } else if let Some(i) = focused {
                    s.fields()[i].key(ev);
                    if s.page == Page::Shop { s.check_shop(cx); }
                    if s.page == Page::Timezone {
                        let q = s.tz.text.to_lowercase();
                        if let Some(first) = s.tz_all.iter().find(|t| t.to_lowercase().contains(&q)) { s.timezone = first.clone(); }
                    }
                    s.error = None;
                }
                cx.notify();
            }))
            .child(div().flex_1().min_h_0().flex().items_center().justify_center().p(px(36.))
                // tarjeta central
                .child(div().size_full().max_w(px(1100.)).max_h(px(700.)).flex().rounded(px(8.)).bg(rgb(0x272727)).border_1().border_color(rgba(0xffffff14))
                    .shadow_lg()
                    .when(welcome, |c| c.child(self.welcome(cx)))
                    .when(!welcome, |c| c
                        .child(left)
                        .child(div().flex().flex_col().flex_1().min_w_0().pr(px(48.)).pl_4().pt(px(48.)).pb_6()
                            .child(div().id("right").flex_1().min_h_0().flex().flex_col().overflow_y_scroll().child(right))
                            .child(div().flex().items_center().gap_3().pt_4()
                                .child(div().flex_1().min_w_0().text_sm().text_color(theme::danger()).child(if page == Page::Failed { String::new() } else { self.error.clone().map(|e| e.to_string()).unwrap_or_default() }))
                                .when(page == Page::Done, |b| b
                                    .when(!self.firstboot, |b| b.child(button("keep", "Seguir probando", Kind::Normal).on_click(cx.listener(|_, _, _, cx| cx.quit()))))
                                    .child(button("reboot", "Reiniciar ahora", Kind::Primary).on_click(cx.listener(|s, _, _, _| { if !s.demo { let _ = Command::new("reboot").spawn(); } }))))
                                .when(page == Page::Failed, |b| b.child(button("retry", "Atrás", Kind::Normal).on_click(cx.listener(|s, _, w, cx| { s.back(w, cx); cx.notify(); }))))
                                .when(page < Page::Installing, |b| b
                                    .child(button("back", "Atrás", Kind::Normal).flex_none().w(px(120.)).on_click(cx.listener(|s, _, w, cx| { s.back(w, cx); cx.notify(); })))
                                    .child(button("next", if page == Page::Summary { "Instalar" } else if page == Page::Account && self.account.read(cx).session.is_none() { "Ahora no" } else { "Siguiente" }, Kind::Primary).flex_none().w(px(120.))
                                        .on_click(cx.listener(|s, _, w, cx| { s.next(w, cx); cx.notify(); })))))))))
            .child(div().flex().items_center().gap_4().px_6().pb_3().text_xs().text_color(fluent::text2())
                .child(glyph("globe", 14.).text_color(fluent::text2())).child(LANGS[self.lang].0)
                .child(glyph("keyboard", 14.).text_color(fluent::text2())).child(KEYMAPS[self.keymap].1)
                .child(div().flex_1())
                .child(format!("Firmware {} · {} disco(s)", self.firmware, self.disks.len()))
                .child(div().id("quit").flex().items_center().gap_1().px_2().py_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
                    .when(!self.firstboot && (page < Page::Installing || page == Page::Failed), |d| d.child(glyph("close", 12.).text_color(fluent::text2())).child("Salir"))
                    .on_click(cx.listener(|s, _, _, cx| { if !s.firstboot && s.page != Page::Installing { cx.quit(); } }))))
    }
}

impl Installer {
    fn welcome(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        div().flex().flex_col().items_center().justify_center().gap_5().size_full().px_8()
            .child(logo(88.))
            .child(div().text_size(px(32.)).font_weight(FontWeight::SEMIBOLD).child("Te damos la bienvenida a BuzzOS"))
            .child(div().text_sm().text_color(fluent::text2()).child(if self.firstboot { "Vamos a preparar BuzzOS TV en tu Raspberry Pi: idioma, zona horaria y tu usuario." } else { "Puedes probar BuzzOS sin cambiar nada en tu equipo, o instalarlo en un disco." }))
            .child(div().flex().gap_1().p_1().rounded(px(6.)).bg(rgba(0x0000002e)).children(LANGS.iter().enumerate().map(|(i, (l, _))| {
                let on = self.lang == i;
                div().id(("lang", i)).px_3().py(px(5.)).rounded(px(4.)).cursor_pointer().text_sm()
                    .when(on, |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                    .text_color(if on { theme::text() } else { fluent::text2() })
                    .child(*l).on_click(cx.listener(move |s, _, _, cx| { s.lang = i; cx.notify(); }))
            })))
            .when(self.firstboot, |d| d.child(div().flex().gap_4().mt_4()
                .child(big_card("setup", "settings", "Configurar BuzzOS", "Elige el teclado y la zona horaria, y crea tu usuario. Tarda un minuto.", true)
                    .on_click(cx.listener(|s, _, w, cx| s.next(w, cx))))))
            .when(!self.firstboot, |d| d.child(div().flex().gap_4().mt_4()
                .child(big_card("try", "play", "Probar BuzzOS", "Usa el sistema desde el medio de arranque. No se modifica ningún disco.", false)
                    .on_click(cx.listener(|_, _, _, cx| cx.quit())))
                .child(big_card("install", "download", "Instalar BuzzOS", "Instala BuzzOS en un disco de este equipo. Tarda unos minutos.", true)
                    .on_click(cx.listener(|s, _, w, cx| s.next(w, cx))))))
    }
}

/// Logotipo de BuzzOS
fn logo(size: f32) -> gpui::Img {
    static L: std::sync::LazyLock<std::sync::Arc<gpui::Image>> = std::sync::LazyLock::new(|| std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, include_bytes!("../../assets/logo.svg").to_vec())));
    gpui::img(L.clone()).size(px(size))
}

fn big_card(id: &'static str, icon: &str, title: &'static str, text: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div().id(id).w(px(300.)).flex().flex_col().gap_2().p_5().rounded(px(8.)).cursor_pointer()
        .bg(if primary { theme::accent_dim() } else { fluent::subtle() }).border_1().border_color(if primary { theme::accent() } else { fluent::stroke() })
        .hover(|s| s.bg(fluent::subtle_strong()))
        .child(div().size(px(44.)).rounded(px(6.)).flex().items_center().justify_center().bg(if primary { theme::accent() } else { fluent::subtle_strong() })
            .child(glyph(icon, 22.).text_color(if primary { rgb(0x000000) } else { theme::text() })))
        .child(div().mt_2().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().text_sm().text_color(fluent::text2()).child(text))
}

fn sum(k: &str, v: String) -> gpui::Div {
    div().flex().gap_4().py_2().border_b_1().border_color(fluent::stroke()).text_sm()
        .child(div().w(px(130.)).flex_none().text_color(fluent::text2()).child(k.to_string())).child(div().flex_1().child(v))
}

fn main() {
    run_app("Instalar BuzzOS", 1024., 720., |w, cx| {
        let mut s = Installer::new(cx);
        // solo en modo demo: abrir directamente una página (capturas de pantalla)
        if s.demo {
            if let Ok(p) = std::env::var("BUZZ_DEMO_PAGE") {
                s.disk = Some(0); s.erase_ok = true; s.user.text = "ana".into(); s.pw1.text = "secreta".into(); s.pw2.text = "secreta".into();
                let target = match p.as_str() { "1" => Page::Keyboard, "s" => Page::Software, "2" => Page::Timezone, "3" => Page::Disk, "4" => Page::User, "5" => Page::Summary, "a" => Page::Account, "t" => Page::Shop, "6" => Page::Installing, _ => Page::Welcome };
                if target == Page::Disk { s.erase_ok = false; }
                s.page = target;
                if target == Page::Installing { s.start(cx); }
                if let Some(f) = s.fields().into_iter().next() { let h = f.focus.clone(); h.focus(w, cx); }
            }
        }
        s
    });
}

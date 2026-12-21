//! buzz-backup — copias de seguridad de BuzzOS (la copia la hace buzz_apps::backup)
//!   buzz-backup             ventana
//!   buzz-backup --daemon    copias programadas (lo arranca la sesión)
//!   buzz-backup --run       copia ahora, sin ventana
use buzz_apps::{backup::{self, Conf, Every, Report}, button, drives::{self, Drive}, fluent::{self, glyph}, human, meter, root, run_app, theme, Kind};
use gpui::{div, prelude::*, px, Context, FontWeight, SharedString, Window};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc}, time::Duration};

#[derive(Default)]
struct Job { cancel: AtomicBool, done: AtomicU64, total: AtomicU64 }

struct App {
    conf: Conf,
    state: backup::State,
    disks: Vec<(String, Drive)>,
    copies: Vec<(String, PathBuf)>,
    job: Option<(Arc<Job>, bool)>, // true: recuperando
    msg: Option<(bool, SharedString)>,
}

const PLACES: [(&str, &str, &str); 6] = [("DOCUMENTS", "Documentos", "document"), ("PICTURES", "Imágenes", "picture"), ("DESKTOP", "Escritorio", "desktop"),
    ("DOWNLOAD", "Descargas", "download"), ("MUSIC", "Música", "music"), ("VIDEOS", "Vídeos", "video")];

impl App {
    fn new(cx: &mut Context<Self>) -> Self {
        let s = App { conf: Conf::load(), state: backup::state(), disks: vec![], copies: vec![], job: None, msg: None };
        // discos que se conectan y copias programadas que terminan
        cx.spawn(async move |this, cx| loop {
            let d = cx.background_executor().spawn(async { backup::disks() }).await;
            if this.update(cx, |s: &mut App, cx| { let st = backup::state(); if s.disks != d || st.text != s.state.text || st.last_ok != s.state.last_ok { s.disks = d; s.state = st; s.find_copies(); cx.notify(); } }).is_err() { return; }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        }).detach();
        s
    }
    fn disk(&self) -> Option<&Drive> { self.disks.iter().find(|d| d.0 == self.conf.uuid).map(|d| &d.1) }
    fn find_copies(&mut self) { self.copies = self.disk().and_then(|d| d.at.clone()).map(|a| backup::copies(&a)).unwrap_or_default(); }
    fn save(&mut self) { if let Err(e) = self.conf.save() { self.msg = Some((false, format!("No se pudo guardar la configuración: {e}").into())); } }

    fn pick(&mut self, uuid: String, d: Drive, cx: &mut Context<Self>) {
        self.msg = None; self.conf.uuid = uuid; self.conf.disk = d.name.clone(); self.save(); self.find_copies();
        // se abre para ver si ya tiene copias (p. ej. tras reinstalar)
        if d.at.is_none() {
            cx.spawn(async move |this, cx| {
                let r = cx.background_executor().spawn(async move { drives::open(&d).map(|_| backup::disks()) }).await;
                let _ = this.update(cx, |s, cx| { match r { Ok(v) => { s.disks = v; s.find_copies(); } Err(e) => s.msg = Some((false, e.into())) } cx.notify(); });
            }).detach();
        }
    }

    fn work(&mut self, restoring: bool, f: impl FnOnce(&Job) -> Result<Report, String> + Send + 'static, cx: &mut Context<Self>) {
        if self.job.is_some() { return; }
        let j = Arc::new(Job::default()); self.job = Some((j.clone(), restoring)); self.msg = None;
        cx.spawn(async move |this, cx| {
            let t = cx.background_executor().spawn(async move { f(&j) });
            let tick = this.clone();
            let mut acx = cx.clone();
            let ticker = cx.spawn(async move |_| loop { acx.background_executor().timer(Duration::from_millis(200)).await; if tick.update(&mut acx, |_, cx| cx.notify()).is_err() { return; } });
            let r = t.await; drop(ticker);
            let _ = this.update(cx, |s, cx| {
                s.job = None; s.state = backup::state(); s.disks = backup::disks(); s.find_copies();
                s.msg = Some(match r {
                    Ok(r) if restoring => (r.errors.is_empty(), format!("{} archivos recuperados ({}). {} ya estaban y no se han tocado.{}", r.copied, human(r.bytes), r.same, r.errors.first().map(|e| format!(" No se pudieron recuperar {}: {e}", r.errors.len())).unwrap_or_default()).into()),
                    Ok(r) => (r.errors.is_empty(), r.text().into()), Err(e) => (false, e.into()) });
                cx.notify();
            });
        }).detach();
    }
    fn backup(&mut self, cx: &mut Context<Self>) {
        let c = self.conf.clone();
        self.work(false, move |j| backup::go(&c, &j.cancel, &|a, b| { j.done.store(a, Relaxed); j.total.store(b, Relaxed); }), cx);
    }
    fn restore(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        self.work(true, move |j| { let _l = backup::lock().ok_or("Hay una copia en marcha: espera a que termine")?; backup::restore(&p, &backup::home(), &j.cancel, &|a, b| { j.done.store(a, Relaxed); j.total.store(b, Relaxed); }) }, cx);
    }
}

fn ago(t: u64) -> String {
    let d = backup::now().saturating_sub(t);
    match d { 0..=119 => "hace un momento".into(), 120..=7199 => format!("hace {} minutos", d / 60), 7200..=172_799 => format!("hace {} horas", d / 3600), _ => format!("hace {} días", d / 86400) }
}

impl Render for App {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.conf.uuid.is_empty() && !self.conf.folders.is_empty();
        let here = self.disk().is_some(); let busy = self.job.is_some();
        let (icon, col, title) = match (&self.job, ready, self.state.last_ok) {
            (Some((_, true)), ..) => ("download", theme::accent(), "Recuperando archivos…".to_string()),
            (Some(_), ..) => ("save", theme::accent(), "Copiando…".into()),
            (_, false, _) => ("save", fluent::text2(), "Elige un disco y qué quieres guardar".into()),
            (_, _, None) => ("save", theme::accent(), "Todo listo para la primera copia".into()),
            (_, _, Some(_)) if !self.state.ok => ("info", theme::danger(), "La última copia tuvo problemas".into()),
            _ => ("check", theme::ok(), "Tus archivos tienen copia".into()),
        };
        let sub = if let Some((j, _)) = &self.job { let (a, b) = (j.done.load(Relaxed), j.total.load(Relaxed)); if b == 0 { "Buscando cambios…".into() } else { format!("{} de {}", human(a), human(b)) } }
            else { let last = self.state.last_ok.map(|t| format!("Última copia: {} ({})", ago(t), backup::date(t, "+%d/%m/%Y %H:%M"))).unwrap_or_else(|| "Todavía no hay ninguna copia".into());
                if self.state.text.is_empty() { last } else { format!("{last} · {}", self.state.text) } };
        let frac = self.job.as_ref().map(|(j, _)| j.done.load(Relaxed) as f32 / j.total.load(Relaxed).max(1) as f32);
        let status = fluent::card().flex_row().items_center().gap_5().px_5().py_5()
            .child(div().size(px(60.)).flex_none().rounded_full().bg(theme::accent_dim()).flex().items_center().justify_center().child(glyph(icon, 28.).text_color(col)))
            .child(div().flex().flex_col().flex_1().min_w_0().gap_1()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_xs().text_color(fluent::text2()).child(sub))
                .when_some(frac, |d, f| d.child(div().pt_1().child(meter(f, theme::accent())))))
            .child(if busy { button("stop", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { if let Some((j, _)) = &s.job { j.cancel.store(true, Relaxed); } cx.notify(); })).into_any_element() }
                else if ready && here { button("go", "Copiar ahora", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.backup(cx); cx.notify(); })).into_any_element() } else { div().into_any_element() });

        let mut disks = div().flex().flex_col().gap_1();
        if !here && !self.conf.uuid.is_empty() { disks = disks.child(fluent::info_bar(fluent::Severity::Info, format!("«{}» no está conectado. Conéctalo para copiar, o elige otro.", self.conf.disk))); }
        if self.disks.is_empty() { disks = disks.child(fluent::setting_row("storage", "No hay ningún disco externo", Some("Conecta un USB o un disco: aparecerá aquí solo".into()), div())); }
        for (i, (u, d)) in self.disks.iter().enumerate() {
            let (u2, d2) = (u.clone(), d.clone());
            disks = disks.child(fluent::setting_row("storage", d.name.clone(), Some(format!("{} · {}", human(d.size), d.id)), fluent::radio(*u == self.conf.uuid)).id(("disk", i)).cursor_pointer()
                .on_click(cx.listener(move |s, _, _, cx| { if s.job.is_none() { s.pick(u2.clone(), d2.clone(), cx); } cx.notify(); })));
        }
        let mut what = div().flex().flex_wrap().gap_1();
        let mut place = |i: usize, dir: PathBuf, name: &str, icon: &str| {
            let on = self.conf.folders.contains(&dir); let d2 = dir.clone();
            what = std::mem::replace(&mut what, div()).child(fluent::card().id(("place", i)).flex_row().items_center().gap_3().w(px(272.)).px_4().h(px(52.)).cursor_pointer()
                .child(glyph(icon, 18.)).child(div().flex_1().text_sm().child(name.to_string())).child(fluent::checkbox(on))
                .on_click(cx.listener(move |s, _, _, cx| { if on { s.conf.folders.retain(|f| *f != d2) } else { s.conf.folders.push(d2.clone()) } s.save(); cx.notify(); })));
        };
        for (i, (k, n, ic)) in PLACES.into_iter().enumerate() { let d = buzz_apps::user_dir(k); if d != backup::home() && d.is_dir() { place(i, d, n, ic); } }
        place(6, backup::home().join(".config"), "Ajustes de programas", "settings");
        place(7, backup::home(), "Toda mi carpeta personal", "home");
        let mut when = div().flex().gap_1();
        for (i, (e, n)) in [(Every::Day, "Cada día"), (Every::Week, "Cada semana"), (Every::Manual, "Solo a mano")].into_iter().enumerate() {
            when = when.child(fluent::card().id(("every", i)).flex_row().items_center().gap_3().w(px(180.)).px_4().h(px(48.)).cursor_pointer().child(fluent::radio(self.conf.every == e)).child(div().text_sm().child(n))
                .on_click(cx.listener(move |s, _, _, cx| { s.conf.every = e; s.save(); cx.notify(); })));
        }
        let mut back = div().flex().flex_col().gap_1();
        for (i, (n, p)) in self.copies.iter().enumerate() {
            let (a, b) = (p.clone(), p.clone());
            back = back.child(fluent::setting_row("folder", if *n == backup::me() { "Copia de este equipo".to_string() } else { format!("Copia de {n}") }, Some("En «Actual» está lo último, y en «Anteriores», lo cambiado o borrado en los últimos 90 días".into()),
                div().flex().gap_2().child(button(format!("open{i}"), "Abrir", Kind::Normal).on_click(move |_, _, _| { let _ = std::process::Command::new("buzz-files").arg(&a).spawn(); }))
                    .child(button(format!("back{i}"), "Recuperar lo que falte", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { s.restore(b.clone(), cx); cx.notify(); })))));
        }
        root().child(div().id("page").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_8().py_6().gap_1()
            .child(fluent::page_title(&["Copias de seguridad"]))
            .child(status)
            .when_some(self.msg.clone(), |d, (ok, m)| d.child(div().pt_2().child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, m))))
            .child(fluent::section("Dónde se guarda")).child(disks)
            .child(fluent::section("Qué se guarda")).child(what)
            .child(fluent::section("Cada cuánto")).child(when)
            .child(div().pt_1().text_xs().text_color(fluent::text2()).child("Con el disco conectado se hace sola. Si llevas tiempo sin conectarlo, te avisa."))
            .when(!self.copies.is_empty(), |d| d.child(fluent::section("Recuperar")).child(back)))
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--daemon") => backup::daemon(),
        Some("--run") => match backup::go(&Conf::load(), &AtomicBool::new(false), &|_, _| {}) {
            Ok(r) => { println!("{}", r.text()); for e in &r.errors { eprintln!("{e}"); } std::process::exit(!r.errors.is_empty() as i32) }
            Err(e) => { eprintln!("buzz-backup: {e}"); std::process::exit(1) }
        },
        _ => run_app("Copias de seguridad", 920., 760., |_, cx| App::new(cx)),
    }
}

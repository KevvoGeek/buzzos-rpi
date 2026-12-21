//! buzz-drop — Buzz Drop (enviar archivos a otro equipo de la cuenta o a un móvil) y Buzz Connect (`--connect`: ver y usar otro equipo)
use buzz_apps::{button, fluent::{self, glyph}, human, phone::{self, Got, Phone}, root, run_app_as, theme, user_dir, Kind, SearchField};
use buzzster::{cloud, Device, Session};
use gpui::{canvas, div, fill, point, prelude::*, px, rgb, size, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, SharedString, Window};
use std::{path::PathBuf, process::Command, sync::mpsc::{channel, Receiver}, time::Duration};

struct App { connect: bool, files: Vec<PathBuf>, ses: Option<Session>, devs: Option<Result<Vec<Device>, String>>, phone: Option<(Phone, Receiver<Got>, Vec<Vec<bool>>)>, busy: Option<String>, msg: Option<(bool, SharedString)>, log: Vec<SharedString>, path: SearchField, focus: FocusHandle }

fn firewall(open: bool) { let _ = Command::new("badmin").args(["firewall", if open { "allow" } else { "deny" }, &format!("{}/tcp", phone::PORT)]).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status(); }
impl Drop for App { fn drop(&mut self) { if self.phone.take().is_some() { firewall(false); } } }

impl App {
    fn new(connect: bool, files: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut path = SearchField::new("Arrastra archivos aquí o escribe una ruta", cx); path.width = 420.; let focus = cx.focus_handle(); focus.focus(w, cx);
        let ses = Session::load().filter(|s| s.verified); let mut a = App { connect, files, ses, devs: None, phone: None, busy: None, msg: None, log: vec![], path, focus }; a.load(cx);
        w.on_window_should_close(cx, { let me = cx.weak_entity(); move |_, cx| { let _ = me.update(cx, |a, _| if a.phone.take().is_some() { firewall(false); }); true } });
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_secs(10)).await; if this.update(cx, |a, cx| if a.busy.is_none() { a.load(cx) }).is_err() { break; } }).detach(); a
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.ses = Session::load().filter(|s| s.verified); let Some(s) = self.ses.clone() else { return }; let j = cx.background_executor().spawn(async move { s.devices().map(|v| v.into_iter().filter(|d| !d.this).collect()).map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| { let r = j.await; let _ = this.update(cx, |a, cx| { a.devs = Some(r); cx.notify(); }); }).detach();
    }
    fn send(&mut self, d: Device, cx: &mut Context<Self>) {
        let Some(s) = self.ses.clone() else { return }; if self.busy.is_some() { return; } if self.files.is_empty() { self.msg = Some((false, "Primero elige qué quieres enviar".into())); return; }
        self.busy = Some(format!("Enviando a {}…", d.name)); self.msg = None; let (files, id) = (self.files.clone(), d.id.clone());
        let j = cx.background_executor().spawn(async move { for f in &files { cloud::send(&s, &id, f).map_err(|e| format!("{}: {e}", f.file_name().unwrap_or_default().to_string_lossy()))?; } Ok::<_, String>(files.len()) });
        cx.spawn(async move |this, cx| { let r = j.await; let _ = this.update(cx, |a, cx| { a.busy = None; a.msg = Some(match r { Ok(n) => { a.files.clear(); (true, format!("{} {}{}", if n == 1 { "Enviado a".into() } else { format!("{n} archivos enviados a") }, d.name, if d.online { "" } else { ". Los recibirá cuando se conecte" }).into()) } Err(e) => (false, e.into()) }); cx.notify(); }); }).detach();
    }
    fn phone(&mut self, cx: &mut Context<Self>) {
        if self.phone.take().is_some() { cx.background_executor().spawn(async { firewall(false) }).detach(); return; }
        let Some(ip) = phone::address() else { self.msg = Some((false, "Este equipo no está conectado a ninguna red".into())); return };
        let (tx, rx) = channel(); match Phone::start(ip, phone::PORT, self.files.clone(), user_dir("DOWNLOAD"), tx) { Ok(p) => { let q = phone::qr(&p.url); self.phone = Some((p, rx, q)); self.msg = None; } Err(e) => { self.msg = Some((false, format!("No se ha podido empezar: {e}").into())); return; } }
        cx.background_executor().spawn(async { firewall(true) }).detach();
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_millis(300)).await; let on = this.update(cx, |a, cx| { let Some((_, rx, _)) = &a.phone else { return false }; let v: Vec<Got> = rx.try_iter().collect(); for g in v { a.log.push(match g { Got::File(p) => format!("Recibido: {}", p.file_name().unwrap_or_default().to_string_lossy()), Got::Sent(n) => format!("El móvil ha descargado {n}"), Got::Error(e) => e }.into()); cx.notify(); } true }).unwrap_or(false); if !on { break; } }).detach();
    }
    fn add(&mut self, v: impl IntoIterator<Item = PathBuf>) { for p in v { if p.is_dir() { self.msg = Some((false, "Las carpetas hay que comprimirlas antes".into())); } else if p.is_file() && !self.files.contains(&p) { self.files.push(p); self.msg = None; } else if !p.exists() { self.msg = Some((false, "Ese archivo no existe".into())); } } if self.phone.is_some() { self.phone = None; self.log.push("Vuelve a mostrar el código: la lista ha cambiado".into()); } }
}

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let con = self.connect; let busy = self.busy.is_some();
        let devs = div().flex().flex_col().gap_1().child(fluent::section("Tus equipos").mt_0()).map(|d| match (&self.ses, &self.devs) {
            (None, _) => d.child(fluent::card().flex_row().items_center().gap_4().p_4().child(div().flex_1().min_w_0().text_sm().child("Inicia sesión con tu cuenta de Buzzster para ver tus otros equipos.")).child(button("in", "Iniciar sesión", Kind::Primary).on_click(|_, _, _| { let _ = Command::new("buzz-settings").args(["--page", "accounts"]).spawn(); }))),
            (_, None) => d.child(fluent::card().p_4().text_sm().child("Buscando…")), (_, Some(Err(e))) => d.child(fluent::card().p_4().text_sm().child(e.clone())),
            (_, Some(Ok(v))) if v.is_empty() => d.child(fluent::card().p_4().text_sm().text_color(fluent::text2()).child("No hay más equipos con tu cuenta. Inicia sesión en otro BuzzOS y aparecerá aquí.")),
            (_, Some(Ok(v))) => d.children(v.iter().cloned().enumerate().map(|(i, v)| { let can = !busy && (!con || v.online); let x = v.clone();
                fluent::card().flex_row().items_center().gap_4().px_4().py_3().child(glyph("computer", 20.).text_color(if v.online { theme::accent() } else { fluent::text3() })).child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child(v.name.clone())).child(div().text_xs().text_color(fluent::text2()).child(if v.online { "Conectado" } else if con { "Apagado o sin conexión" } else { "Sin conexión: lo recibirá al conectarse" })))
                    .child(button(SharedString::from(format!("go{i}")), if con { "Conectar" } else { "Enviar" }, Kind::Primary).when(!can, |b| b.opacity(0.5)).on_click(cx.listener(move |a, _, _, cx| if can { if con { a.msg = Some(match Command::new("buzz-cloud").args(["connect", &x.id]).spawn() { Ok(_) => (true, format!("Abriendo el escritorio de {}…", x.name).into()), Err(e) => (false, e.to_string().into()) }); } else { a.send(x.clone(), cx); } cx.notify(); }))) })),
        });
        let mut body = div().id("body").flex_1().min_h_0().overflow_y_scroll().p_6().flex().flex_col().gap_4().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(if con { "Buzz Connect" } else { "Buzz Drop" }))
            .child(div().text_sm().text_color(fluent::text2()).child(if con { "Usa otro de tus equipos desde aquí, aunque esté en otra red. En el otro equipo hay que activar «Buzz Connect» en Configuración › Cuentas y el escritorio remoto." } else { "Envía archivos a otro de tus equipos o a un móvil que esté en la misma red." }));
        if !con {
            body = body.child(fluent::card().p_4().gap_2()
                .children(self.files.iter().enumerate().map(|(i, f)| div().flex().items_center().gap_3().text_sm().child(glyph("document", 16.)).child(div().flex_1().min_w_0().truncate().child(f.file_name().unwrap_or_default().to_string_lossy().into_owned())).child(div().text_xs().text_color(fluent::text2()).child(human(f.metadata().map_or(0, |m| m.len()))))
                    .child(div().id(("x", i)).p_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle_strong())).child(glyph("close", 12.)).on_click(cx.listener(move |a, _, _, cx| { if !a.busy.is_some() && i < a.files.len() { a.files.remove(i); a.phone = None; } cx.notify(); })))))
                .child(div().flex().gap_2().child(self.path.render(w)).child(button("add", "Añadir", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { let t = std::mem::take(&mut a.path.text); if !t.trim().is_empty() { let p = t.trim(); let p = p.strip_prefix("~/").map(|r| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(r)).unwrap_or_else(|| p.into()); a.add([p]); } cx.notify(); })))));
        }
        body = body.child(devs);
        if !con {
            let on = self.phone.is_some();
            body = body.child(div().flex().flex_col().gap_1().child(fluent::section("Móvil o tableta")).child(fluent::card().p_4().gap_3()
                .child(div().flex().items_center().gap_4().child(div().flex_1().min_w_0().text_sm().child("Escanea el código con la cámara del móvil. Tiene que estar en la misma red; no hace falta instalar nada.")).child(button("ph", if on { "Terminar" } else { "Mostrar el código" }, if on { Kind::Normal } else { Kind::Primary }).on_click(cx.listener(|a, _, _, cx| { a.phone(cx); cx.notify(); }))))
                .when_some(self.phone.as_ref(), |d, (p, _, q)| { let (q, n) = (q.clone(), q.len()); let side = (n as f32 + 8.) * 5.;
                    d.child(div().flex().items_center().gap_5().child(div().size(px(side)).flex_none().rounded(px(6.)).bg(rgb(0xffffff)).child(canvas(|_, _, _| (), move |b: Bounds<gpui::Pixels>, _, w, _| for (y, r) in q.iter().enumerate() { for (x, on) in r.iter().enumerate() { if *on { w.paint_quad(fill(Bounds::new(point(b.origin.x + px((x as f32 + 4.) * 5.), b.origin.y + px((y as f32 + 4.) * 5.)), size(px(5.), px(5.))), rgb(0x000000))); } } }).size_full()))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap_2().text_xs().text_color(fluent::text2()).child(div().font_family(theme::MONO).child(p.url.clone())).child("Lo que pase por aquí no va cifrado: úsalo en redes de confianza. Al cerrar esta ventana deja de funcionar.").children(self.log.iter().rev().take(6).map(|l| div().text_color(theme::text()).child(l.clone()))))) })));
        }
        root().track_focus(&self.focus).on_key_down(cx.listener(|a, ev: &KeyDownEvent, w, cx| { if a.path.focus.is_focused(w) { if ev.keystroke.key == "enter" { let t = std::mem::take(&mut a.path.text); a.add([PathBuf::from(t.trim())]); } else { a.path.key(ev); } } cx.notify(); }))
            .on_drop(cx.listener(|a, p: &gpui::ExternalPaths, _, cx| { if !a.connect { a.add(p.paths().to_vec()); } cx.notify(); }))
            .child(body).when_some(self.busy.clone().map(|b| (true, SharedString::from(b))).or(self.msg.clone()), |d, (ok, t)| d.child(div().px_6().py_3().border_t_1().border_color(fluent::stroke()).text_sm().text_color(if ok { theme::text() } else { theme::danger() }).child(t)))
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let con = a.first().is_some_and(|x| x == "--connect"); let files: Vec<PathBuf> = a.iter().filter(|x| !x.starts_with("--")).filter_map(|p| PathBuf::from(p).canonicalize().ok()).filter(|p| p.is_file()).collect();
    run_app_as(if con { "Buzz Connect" } else { "Buzz Drop" }, 680., if con { 460. } else { 660. }, Some(if con { "buzz-connect" } else { "buzz-drop" }.into()), move |w, cx| App::new(con, files, w, cx));
}

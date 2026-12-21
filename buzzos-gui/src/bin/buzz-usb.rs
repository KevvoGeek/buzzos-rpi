//! buzz-usb [IMAGEN] — graba la imagen de un sistema (.iso, .img) en un disco USB para arrancar desde él
use buzz_apps::{button, drives::{self, UsbDisk}, fluent::{self, glyph}, human, root, run_app_as, theme, Kind, SearchField};
use gpui::{div, prelude::*, px, relative, Context, FocusHandle, FontWeight, KeyDownEvent, SharedString, Window};
use std::{fs::File, io::{BufRead, BufReader, Read}, path::{Path, PathBuf}, process::{Child, Command, Stdio}, sync::{Arc, Mutex}, time::Duration};

#[derive(Default)]
struct Run { done: u64, check: bool, end: Option<Result<(), String>>, child: Option<Child>, stop: bool }
struct App { file: Option<(PathBuf, u64)>, path: SearchField, disks: Vec<UsbDisk>, pick: Option<UsbDisk>, sure: bool, run: Option<Arc<Mutex<Run>>>, msg: Option<(bool, SharedString)>, focus: FocusHandle }

/// Si grabándola tal cual arrancaría: tabla de particiones (las .iso «híbridas» la llevan)
fn check(p: &Path) -> Result<u64, String> {
    let e = |e: std::io::Error| buzz_apps::edit::why(&e); let mut f = File::open(p).map_err(e)?; let n = f.metadata().map_err(e)?; if !n.is_file() { return Err("Eso no es un archivo de imagen.".into()); } let mut b = [0u8; 512]; f.read_exact(&mut b).map_err(|_| "El archivo está vacío o incompleto.".to_string())?;
    if b[..3] == [0x1f, 0x8b, 8] || b[..6] == [0xfd, b'7', b'z', b'X', b'Z', 0] || b[..4] == [0x28, 0xb5, 0x2f, 0xfd] || b[..4] == *b"PK\x03\x04" { return Err("La imagen está comprimida: descomprímela antes.".into()); }
    if b[510..] != [0x55, 0xaa] || (0..4).all(|i| b[446 + i * 16 + 4] == 0) { return Err("Esta imagen no arranca desde un USB grabándola tal cual. Les pasa a las de Windows: para esas usa la herramienta de Microsoft.".into()); } Ok(n.len())
}
impl App {
    fn new(f: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut path = SearchField::new("Arrastra la imagen aquí o escribe su ruta", cx); path.width = 430.; let focus = cx.focus_handle(); focus.focus(w, cx); let mut a = App { file: None, path, disks: drives::usb_disks(), pick: None, sure: false, run: None, msg: None, focus }; if let Some(f) = f { a.set(f); }
        // cerrar a medias dejaría el disco inservible sin avisar
        w.on_window_should_close(cx, { let me = cx.weak_entity(); move |_, cx| me.update(cx, |a, cx| { let on = a.busy(); if on { a.msg = Some((false, "Se está grabando. Pulsa Cancelar si quieres dejarlo.".into())); cx.notify(); } !on }).unwrap_or(true) });
        cx.spawn(async move |this, cx| loop { cx.background_executor().timer(Duration::from_millis(700)).await; let d = cx.background_executor().spawn(async { drives::usb_disks() }).await; if this.update(cx, |a, cx| { if d != a.disks { if a.pick.as_ref().is_some_and(|p| !d.contains(p)) { a.pick = None; a.sure = false; } a.disks = d; cx.notify(); } if a.run.is_some() { cx.notify(); } a.finish(); }).is_err() { break; } }).detach(); a
    }
    fn busy(&self) -> bool { self.run.is_some() }
    fn set(&mut self, p: PathBuf) { if self.busy() { return; } self.sure = false; match check(&p) { Ok(n) => { self.file = Some((p, n)); self.msg = None; } Err(e) => { self.file = None; self.msg = Some((false, e.into())); } } }
    fn typed(&mut self) { let t = self.path.text.trim().to_string(); if t.is_empty() { return; } let p = t.strip_prefix("~/").map(|r| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(r)).unwrap_or_else(|| t.into()); self.path.text.clear(); self.set(p); }
    fn finish(&mut self) {
        let Some(r) = self.run.clone() else { return }; let (e, stop) = { let mut r = r.lock().unwrap(); (r.end.take(), r.stop) }; let Some(e) = e else { return }; self.run = None; self.sure = false;
        self.msg = Some(match e { _ if stop => (false, "Cancelado. El disco ha quedado a medias: hay que volver a grabarlo o darle formato.".into()), Ok(()) => { let _ = Command::new("notify-send").args(["-a", "Grabar en USB", "El USB está listo", "Se ha grabado y comprobado. Ya puedes quitarlo."]).spawn(); (true, "Listo: grabado y comprobado. Ya puedes quitar el USB.".into()) } Err(e) => (false, e.into()) });
    }
    fn start(&mut self) {
        let (Some((p, n)), Some(d)) = (self.file.clone(), self.pick.clone()) else { return }; if n > d.size { self.msg = Some((false, "La imagen no cabe en ese disco.".into())); self.sure = false; return; } self.msg = None;
        let f = match File::open(&p) { Ok(f) => f, Err(e) => { self.msg = Some((false, buzz_apps::edit::why(&e).into())); return; } };
        let mut c = match Command::new("badmin").args(["write-image", &d.dev, &n.to_string()]).stdin(f).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() { Ok(c) => c, Err(e) => { self.msg = Some((false, if e.kind() == std::io::ErrorKind::PermissionDenied { "Hace falta una cuenta de administrador.".into() } else { e.to_string().into() })); self.sure = false; return; } };
        let (out, err) = (c.stdout.take().unwrap(), c.stderr.take().unwrap()); let r = Arc::new(Mutex::new(Run { child: Some(c), ..Default::default() })); self.run = Some(r.clone());
        std::thread::spawn(move || { let mut ok = false; let mut out = BufReader::new(out).lines(); for l in out.by_ref().map_while(Result::ok) { if l == "ok" { ok = true; continue; } if let Some((k, n)) = l.split_once(' ') { let mut r = r.lock().unwrap(); if r.stop { break; } r.check = k == "v"; r.done = n.parse().unwrap_or(0); } }
            drop(out); let mut t = String::new(); let _ = err.take(4096).read_to_string(&mut t); let c = r.lock().unwrap().child.take(); if let Some(mut c) = c { let _ = c.wait(); } r.lock().unwrap().end = Some(if ok { Ok(()) } else { Err(t.lines().last().unwrap_or("Se ha interrumpido la grabación.").trim_start_matches("badmin: ").to_string()) }); });
    }
    /// badmin corre como root y no se le puede matar desde aquí: al cerrarle la salida acaba solo en la siguiente escritura
    fn cancel(&mut self) { if let Some(r) = &self.run { let mut r = r.lock().unwrap(); r.stop = true; } }
}
impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy(); let ready = self.file.is_some() && self.pick.is_some() && !busy;
        let body = div().id("body").flex_1().min_h_0().overflow_y_scroll().p_6().flex().flex_col().gap_4().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Grabar en USB")).child(div().text_sm().text_color(fluent::text2()).child("Prepara un USB para instalar o probar un sistema a partir de su imagen (.iso o .img)."))
            .child(div().flex().flex_col().gap_1().child(fluent::section("Imagen").mt_0()).child(fluent::card().p_4().gap_3().when_some(self.file.clone(), |d, (p, n)| d.child(div().flex().items_center().gap_3().text_sm().child(glyph("document", 18.)).child(div().flex_1().min_w_0().truncate().child(p.file_name().unwrap_or_default().to_string_lossy().into_owned())).child(div().text_xs().text_color(fluent::text2()).child(human(n)))))
                .when(!busy, |d| d.child(div().flex().gap_2().child(self.path.render(w)).child(button("open", "Elegir", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.typed(); cx.notify(); })))))))
            .child(div().flex().flex_col().gap_1().child(fluent::section("Disco USB")).when(self.disks.is_empty(), |d| d.child(fluent::card().p_4().text_sm().text_color(fluent::text2()).child("Conecta un disco USB y aparecerá aquí.")))
                .children(self.disks.iter().cloned().enumerate().map(|(i, x)| { let on = self.pick.as_ref() == Some(&x); fluent::card().id(("d", i)).flex_row().items_center().gap_4().px_4().py_3().when(!busy, |d| d.cursor_pointer().hover(|s| s.bg(fluent::subtle_strong()))).child(fluent::radio(on)).child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child(x.name.clone())).child(div().text_xs().text_color(fluent::text2()).child(format!("{} · {}", human(x.size), x.dev)))).on_click(cx.listener(move |a, _, _, cx| { if !a.busy() { a.pick = Some(x.clone()); a.sure = false; a.msg = None; } cx.notify(); })) })))
            .when_some(self.run.clone(), |d, r| { let r = r.lock().unwrap(); let n = self.file.as_ref().map_or(1, |f| f.1).max(1); let k = (r.done as f32 / n as f32).min(1.); d.child(fluent::card().p_4().gap_3().child(div().flex().justify_between().text_sm().child(if r.stop { "Cancelando…" } else if r.check { "Comprobando lo grabado…" } else { "Grabando… No quites el USB." }).child(format!("{} %", (k * 100.) as u32))).child(div().h(px(4.)).w_full().rounded_full().bg(fluent::subtle_strong()).child(div().h_full().w(relative(k)).rounded_full().bg(theme::accent())))) })
            .when(self.sure && !busy, |d| d.child(fluent::info_bar(fluent::Severity::Error, format!("Se borrará todo lo que hay en «{}». No se puede deshacer.", self.pick.as_ref().map_or("", |p| &p.name)))));
        root().track_focus(&self.focus).on_key_down(cx.listener(|a, ev: &KeyDownEvent, w, cx| { if a.path.focus.is_focused(w) { if ev.keystroke.key == "enter" { a.typed(); } else { a.path.key(ev); } } cx.notify(); })).on_drop(cx.listener(|a, p: &gpui::ExternalPaths, _, cx| { if let Some(p) = p.paths().first() { a.set(p.clone()); } cx.notify(); }))
            .child(body).child(div().px_6().py_3().border_t_1().border_color(fluent::stroke()).flex().items_center().gap_3().child(div().flex_1().min_w_0().text_sm().when_some(self.msg.clone(), |d, (ok, t)| d.text_color(if ok { theme::text() } else { theme::danger() }).child(t)))
                .when(busy, |d| d.child(button("stop", "Cancelar", Kind::Normal).flex_none().on_click(cx.listener(|a, _, _, cx| { a.cancel(); cx.notify(); }))))
                .when(!busy && self.sure, |d| d.child(button("no", "Volver", Kind::Normal).flex_none().on_click(cx.listener(|a, _, _, cx| { a.sure = false; cx.notify(); }))))
                .when(!busy, |d| d.child(button("go", if self.sure { "Borrar y grabar" } else { "Grabar" }, if self.sure { Kind::Danger } else { Kind::Primary }).flex_none().when(!ready, |b| b.opacity(0.5)).on_click(cx.listener(move |a, _, _, cx| { if a.file.is_some() && a.pick.is_some() && !a.busy() { if a.sure { a.start(); } else { a.sure = true; a.msg = None; } } cx.notify(); })))))
    }
}
fn main() { let f = std::env::args().nth(1).map(PathBuf::from); run_app_as("Grabar en USB", 680., 560., Some("buzz-usb".into()), move |w, cx| App::new(f, w, cx)); }

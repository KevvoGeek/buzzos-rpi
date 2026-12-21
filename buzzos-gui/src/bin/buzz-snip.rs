//! buzz-snip — Recortes de BuzzOS (al estilo de la Herramienta Recortes de Windows 11)
//!
//! La captura la hace buzz-shell (solo el compositor puede leer la pantalla): la app se lo pide por
//! $XDG_RUNTIME_DIR/buzz-shell.sock con «snip rect|window|full RETRASO_MS» y recibe «ok RUTA».
//! Atajos del escritorio: Impr Pant o Win+Mayús+S (recorte), Win+Impr Pant (pantalla), Alt+Impr Pant (ventana).
use buzz_apps::{button, fluent::{self, glyph}, human, root, run_app, theme, Kind, SearchField};
use gpui::{div, img, prelude::*, px, Context, KeyDownEvent, ObjectFit, SharedString, Window};
use std::{io::{BufRead, BufReader, Write}, os::unix::net::UnixStream, path::{Path, PathBuf}, time::Duration};

#[derive(Clone, Copy, PartialEq)]
enum Mode { Rect, Window, Full }

const DELAYS: [(u64, &str); 4] = [(0, "Sin retraso"), (3, "3 segundos"), (5, "5 segundos"), (10, "10 segundos")];

struct Snip {
    mode: Mode,
    delay: u64,
    current: Option<PathBuf>,
    size: Option<(u32, u32)>,
    busy: bool,
    rec: bool,
    mic: bool,
    msg: Option<(bool, SharedString)>,
    save_as: Option<SearchField>,
    menu: Option<(gpui::Point<gpui::Pixels>, &'static str)>,
    recent: Vec<PathBuf>,
    focus: gpui::FocusHandle,
}

fn captures_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()));
    let pics = buzz_apps::user_dir("PICTURES");
    let pics = if pics == home { home.join("Imágenes") } else { pics };
    pics.join("Capturas de pantalla")
}

fn recent() -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(captures_dir()).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(12).map(|x| x.1).collect()
}

/// Ancho y alto de un PNG (cabecera IHDR)
fn png_size(p: &Path) -> Option<(u32, u32)> {
    let d = std::fs::read(p).ok()?;
    (d.len() > 24 && &d[1..4] == b"PNG").then(|| (u32::from_be_bytes(d[16..20].try_into().unwrap()), u32::from_be_bytes(d[20..24].try_into().unwrap())))
}

/// Una orden al shell; la respuesta llega cuando termina (un recorte puede tardar lo que tarde el usuario)
fn shell_cmd(cmd: &str, timeout: Option<Duration>) -> Result<String, String> {
    let dir = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "no hay XDG_RUNTIME_DIR".to_string())?;
    let mut s = UnixStream::connect(Path::new(&dir).join("buzz-shell.sock")).map_err(|_| "no se encuentra el escritorio de BuzzOS (buzz-shell)".to_string())?;
    s.set_read_timeout(timeout).ok();
    writeln!(s, "{cmd}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line.trim().to_string())
}

impl Snip {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut s = Snip { focus: cx.focus_handle(), mode: Mode::Rect, delay: 0, current: None, size: None, busy: false, rec: false, mic: false, msg: None, save_as: None, menu: None, recent: recent() };
        if let Some(p) = std::env::args().nth(1).map(PathBuf::from).filter(|p| p.is_file()) { s.open(p); }
        s
    }

    fn open(&mut self, p: PathBuf) {
        self.size = png_size(&p);
        self.current = Some(p);
        self.save_as = None;
    }

    fn new_snip(&mut self, cx: &mut Context<Self>) {
        if self.busy { return; }
        self.busy = true;
        self.msg = None;
        let mode = match self.mode { Mode::Rect => "rect", Mode::Window => "window", Mode::Full => "full" };
        let rec = self.rec; let cmd = format!("{} {mode} {}{}", if rec { "record" } else { "snip" }, self.delay * 1000, if self.mic { " mic" } else { "" });
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { shell_cmd(&cmd, None) }).await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match r {
                    Ok(l) if rec && l == "ok" => s.msg = Some((true, "Grabando. Para parar, pulsa el punto rojo de la barra de tareas o Windows + Alt + R".into())),
                    Ok(l) if l.starts_with("ok ") => { s.open(PathBuf::from(&l[3..])); s.msg = Some((true, "Recorte copiado al portapapeles y guardado en Capturas de pantalla".into())); }
                    Ok(l) if l == "cancel" => {}
                    Ok(l) => s.msg = Some((false, l.trim_start_matches("error ").to_string().into())),
                    Err(e) => s.msg = Some((false, e.into())),
                }
                s.recent = recent();
                cx.notify();
            });
        }).detach();
    }

    fn copy(&mut self) {
        let Some(p) = self.current.clone() else { return };
        self.msg = Some(match shell_cmd(&format!("clip {}", p.display()), Some(Duration::from_secs(5))) {
            Ok(l) if l == "ok" => (true, "Imagen copiada al portapapeles".into()),
            Ok(l) => (false, l.trim_start_matches("error ").to_string().into()),
            Err(e) => (false, e.into()),
        });
    }

    fn start_save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.current.clone() else { return };
        let home = std::env::var("HOME").unwrap_or_default();
        let docs = Some(buzz_apps::user_dir("PICTURES")).filter(|d| d.is_dir()).unwrap_or_else(|| PathBuf::from(&home));
        let mut f = SearchField::new("ruta completa del archivo .png", cx);
        f.width = 460.;
        f.text = docs.join(p.file_name().map(|n| n.to_string_lossy().replace("Captura de pantalla", "Recorte")).unwrap_or_else(|| "Recorte.png".into())).display().to_string();
        f.focus.focus(w, cx);
        self.save_as = Some(f);
    }

    fn finish_save(&mut self) {
        let (Some(f), Some(src)) = (self.save_as.take(), self.current.clone()) else { return };
        let mut to = PathBuf::from(f.text.trim());
        if !to.is_absolute() { self.msg = Some((false, "Escribe la ruta completa (empieza por /)".into())); self.save_as = Some(f); return; }
        if to.extension().is_none() { to.set_extension("png"); }
        self.msg = Some(match std::fs::copy(&src, &to) {
            Ok(_) => (true, format!("Guardado en {}", to.display()).into()),
            Err(e) => (false, format!("No se pudo guardar: {e}").into()),
        });
    }

    fn delete(&mut self) {
        let Some(p) = self.current.take() else { return };
        self.msg = Some(match buzz_apps::trash::put(&p) { Ok(_) => (true, "Captura enviada a la Papelera".into()), Err(buzz_apps::trash::Why::Err(e)) => (false, format!("No se pudo eliminar: {e}").into()), Err(_) => (false, "No se pudo enviar a la Papelera".into()) });
        self.recent = recent();
    }

    fn menu_entries(&self, which: &str) -> Vec<fluent::MenuEntry> {
        use fluent::entry;
        match which {
            "mode" => vec![
                entry("rect", "snip-rect", "Rectángulo"),
                entry("window", "snip-window", "Ventana"),
                entry("full", "snip-full", "Pantalla completa"),
            ],
            "delay" => DELAYS.iter().map(|(d, l)| entry(match d { 0 => "d0", 3 => "d3", 5 => "d5", _ => "d10" }, "clock", *l)).collect(),
            _ => vec![
                entry("copy", "copy", "Copiar").shortcut("Ctrl+C"),
                entry("save", "save", "Guardar como").shortcut("Ctrl+S"),
                entry("folder", "folder", "Abrir carpeta"),
                entry("delete", "delete", "Eliminar").sep().danger(),
            ],
        }
    }

    fn menu_action(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match key {
            "rect" => self.mode = Mode::Rect,
            "window" => self.mode = Mode::Window,
            "full" => self.mode = Mode::Full,
            "d0" => self.delay = 0, "d3" => self.delay = 3, "d5" => self.delay = 5, "d10" => self.delay = 10,
            "copy" => self.copy(),
            "save" => self.start_save(w, cx),
            "folder" => { let _ = std::process::Command::new("buzz-files").arg(captures_dir()).spawn(); }
            "delete" => self.delete(),
            _ => {}
        }
    }
}

impl Render for Snip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (mode_icon, mode_label) = match self.mode { Mode::Rect => ("snip-rect", "Rectángulo"), Mode::Window => ("snip-window", "Ventana"), Mode::Full => ("snip-full", "Pantalla completa") };
        let delay_label = DELAYS.iter().find(|d| d.0 == self.delay).map(|d| d.1).unwrap_or("Sin retraso");
        let has = self.current.is_some();
        let open_menu = |which: &'static str| cx.listener(move |s: &mut Snip, ev: &gpui::ClickEvent, _, cx| {
            let pos = ev.position();
            s.menu = Some((gpui::point(pos.x, pos.y + px(14.)), which)); cx.notify();
        });
        root()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                let k = ev.keystroke.key.as_str();
                let ctrl = ev.keystroke.modifiers.control;
                if s.menu.is_some() && k == "escape" { s.menu = None; }
                else if let Some(f) = s.save_as.as_mut() {
                    match k { "enter" => s.finish_save(), "escape" => s.save_as = None, _ => { f.key(ev); } }
                }
                else if ctrl && k == "n" { s.new_snip(cx); }
                else if ctrl && k == "c" { s.copy(); }
                else if ctrl && k == "s" { s.start_save(w, cx); }
                cx.notify();
            }))
            // barra de herramientas
            .child(div().flex().items_center().gap_1().px_3().py_2().border_b_1().border_color(fluent::stroke())
                .child(button("new", if self.busy { "Esperando…" } else if self.rec { "●  Grabar" } else { "+  Nuevo" }, Kind::Primary).w(px(170.))
                    .on_click(cx.listener(|s, _, _, cx| { s.new_snip(cx); cx.notify(); })))
                .child(div().w(px(6.)))
                .child(fluent::command("mode", mode_icon, Some(mode_label)).child(glyph("chevron-down", 12.)).on_click(open_menu("mode")))
                .child(fluent::command("delay", "clock", Some(delay_label)).child(glyph("chevron-down", 12.)).on_click(open_menu("delay")))
                .child(fluent::vsep()).child(fluent::command("m-shot", "picture", None).when(!self.rec, |d| d.bg(fluent::subtle_strong())).on_click(cx.listener(|s, _, _, cx| { s.rec = false; cx.notify(); })))
                .child(fluent::command("m-rec", "video", None).when(self.rec, |d| d.bg(fluent::subtle_strong())).on_click(cx.listener(|s, _, _, cx| { s.rec = true; cx.notify(); })))
                .when(self.rec, |d| d.child(fluent::command("mic", if self.mic { "mic" } else { "mute" }, Some(if self.mic { "Con micrófono" } else { "Sin micrófono" })).on_click(cx.listener(|s, _, _, cx| { s.mic = !s.mic; cx.notify(); }))))
                .child(div().flex_1())
                .when(has, |d| d
                    .child(fluent::command("copy", "copy", None).on_click(cx.listener(|s, _, _, cx| { s.copy(); cx.notify(); })))
                    .child(fluent::command("save", "save", None).on_click(cx.listener(|s, _, w, cx| { s.start_save(w, cx); cx.notify(); })))
                    .child(fluent::command("more", "more", None).on_click(open_menu("more")))))
            .when_some(self.save_as.as_ref(), |d, f| d.child(div().flex().items_center().gap_3().px_4().py_2().border_b_1().border_color(fluent::stroke()).text_sm()
                .child(glyph("save", 16.)).child("Guardar como:").child(f.render(window))
                .child(button("do-save", "Guardar", Kind::Primary).on_click(cx.listener(|s, _, _, cx| { s.finish_save(); cx.notify(); })))
                .child(div().text_xs().text_color(fluent::text2()).child("Intro para guardar · Esc para cancelar"))))
            .when_some(self.msg.clone(), |d, (ok, m)| d.child(div().px_4().pt_3().child(fluent::info_bar(if ok { fluent::Severity::Success } else { fluent::Severity::Error }, m))))
            // contenido
            .child(match self.current.clone() {
                Some(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let size = std::fs::metadata(&p).map(|m| human(m.len())).unwrap_or_default();
                    div().flex().flex_col().flex_1().min_h_0().p_4().gap_2()
                        .child(div().flex_1().min_h_0().rounded(px(6.)).bg(fluent::layer()).border_1().border_color(fluent::stroke()).p_3().flex().items_center().justify_center()
                            .child(img(p.clone()).size_full().object_fit(ObjectFit::Contain)))
                        .child(div().flex().items_center().gap_3().text_xs().text_color(fluent::text2())
                            .child(name)
                            .when_some(self.size, |d, (w, h)| d.child(fluent::vsep()).child(format!("{w} × {h} píxeles")))
                            .child(fluent::vsep()).child(size))
                        .into_any_element()
                }
                None => {
                    let recent = self.recent.clone();
                    div().id("empty").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().p_6().gap_4()
                        .child(div().flex().flex_col().items_center().gap_2().py_8()
                            .child(glyph("snip-rect", 48.).text_color(theme::accent()))
                            .child(div().text_base().font_weight(gpui::FontWeight::SEMIBOLD).child(if self.rec { "Presiona Grabar para grabar la pantalla" } else { "Presiona Nuevo para iniciar un recorte" }))
                            .child(div().text_sm().text_color(fluent::text2()).child(if self.rec { "O usa el teclado: Windows + Alt + R para toda la pantalla y para parar, Windows + Mayús + R para elegir una zona. Se guarda en Vídeos" } else { "O usa el teclado: Impr Pant o Windows + Mayús + S para recortar, Windows + Impr Pant para la pantalla completa" })))
                        .when(!recent.is_empty(), |d| d
                            .child(fluent::section("Recortes recientes").mt_0())
                            .child(div().flex().flex_wrap().gap_3().children(recent.into_iter().enumerate().map(|(i, p)| {
                                let q = p.clone();
                                div().id(("rec", i)).w(px(196.)).flex().flex_col().gap_1().p_2().rounded(px(6.)).cursor_pointer()
                                    .bg(fluent::card_bg()).hover(|s| s.bg(fluent::subtle_strong()))
                                    .on_click(cx.listener(move |s, _, _, cx| { s.open(q.clone()); s.msg = None; cx.notify(); }))
                                    .child(div().h(px(110.)).w_full().rounded(px(4.)).overflow_hidden().child(img(p.clone()).size_full().object_fit(ObjectFit::Cover)))
                                    .child(div().text_xs().text_color(fluent::text2()).overflow_hidden().child(p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                            }))))
                        .into_any_element()
                }
            })
            .when_some(self.menu, |d, (pos, which)| {
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(pos, self.menu_entries(which),
                    move |k, w, cx| a.update(cx, |s, cx| { s.menu_action(k, w, cx); cx.notify(); }),
                    move |_, cx| b.update(cx, |s, cx| { s.menu = None; cx.notify(); })))
            })
    }
}

fn main() {
    run_app("Recortes", 960., 640., |w, cx| { let s = Snip::new(cx); s.focus.focus(w, cx); s });
}

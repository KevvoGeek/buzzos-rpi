//! buzz-terminal — terminal de BuzzOS con pestañas en la barra de título (al estilo de Windows Terminal)
//!
//!   buzz-terminal [-d CARPETA] [-T TÍTULO] [--app-id ID] [[-e] ORDEN ARGUMENTOS…]
use alacritty_terminal::{event::Event, grid::Scroll, term::{ClipboardType, TermMode}};
use buzz_apps::{button, fluent::{self, entry, glyph}, term::{self, Session}, theme, Kind};
use futures::StreamExt;
use gpui::{canvas, div, prelude::*, px, rgb, rgba, App, Bounds, ClipboardItem, Context, Decorations, FocusHandle, KeyDownEvent, MouseButton, Pixels,
    Point, ResizeEdge, SharedString, Window, WindowBounds, WindowControlArea, WindowDecorations, WindowOptions};
use std::{path::{Path, PathBuf}, rc::Rc, time::Duration};

const TAB_H: f32 = 40.;
const EDGE: f32 = 6.;
const FONT: f32 = 14.;

struct Tab { id: u64, name: SharedString, title: Option<SharedString>, s: Rc<Session>, bell: bool }
impl Tab { fn label(&self) -> SharedString { self.title.clone().unwrap_or_else(|| self.name.clone()) } }

/// Lo que se puede abrir desde el «v»: (clave, nombre, orden)
fn profiles() -> Vec<(&'static str, &'static str, Vec<String>)> {
    let has = |p: &str| Path::new(p).exists();
    let mut v = vec![("bash", "Bash", vec![])];
    if has("/usr/bin/bsh") { v.push(("bsh", "BuzzOS Shell", vec!["/usr/bin/bsh".into()])); }
    if has("/usr/bin/sudo") && !is_root() { v.push(("root", "Administrador", vec!["/usr/bin/sudo".into(), "-i".into()])); }
    v
}
fn is_root() -> bool { std::fs::metadata("/proc/self").is_ok_and(|m| { use std::os::unix::fs::MetadataExt; m.uid() == 0 }) }

#[derive(Clone, Copy, PartialEq)]
enum Menu { New, Text, Tab(u64) }
#[derive(Clone, Copy, PartialEq)]
enum Ask { Window, Tab(u64) }

struct Terminal {
    tabs: Vec<Tab>,
    cur: usize,
    next: u64,
    font: f32,
    focus: FocusHandle,
    menu: Option<(Point<Pixels>, Menu)>,
    ask: Option<Ask>,
    blink: bool,
    selecting: bool,
    /// arrastre de la barra de desplazamiento
    bar: bool,
    error: Option<SharedString>,
}

impl Terminal {
    fn new(cmd: Vec<String>, cwd: Option<PathBuf>, title: Option<String>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let mut t = Terminal { tabs: vec![], cur: 0, next: 0, font: FONT, focus, menu: None, ask: None, blink: true, selecting: false, bar: false, error: None };
        let name = title.or_else(|| cmd.first().map(|c| c.rsplit('/').next().unwrap_or(c).to_string())).unwrap_or_else(|| "Bash".into());
        t.open(name, cmd, cwd, w, cx);
        cx.observe_window_activation(w, |t, w, cx| {
            let on = w.is_window_active();
            if let Some(tab) = t.tabs.get(t.cur) { if tab.s.mode().contains(TermMode::FOCUS_IN_OUT) { tab.s.write(if on { "\x1b[I" } else { "\x1b[O" }); } }
            t.blink = true;
            cx.notify();
        }).detach();
        let me = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| me.update(cx, |t, cx| t.may_close(cx)).unwrap_or(true));
        // parpadeo del cursor: solo con la ventana activa
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(530)).await;
            let r = this.update_in(cx, |t, w, cx| if w.is_window_active() { t.blink = !t.blink; cx.notify(); });
            if r.is_err() { break; }
        }).detach();
        t
    }

    fn open(&mut self, name: impl Into<SharedString>, cmd: Vec<String>, cwd: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let (s, mut rx) = match Session::new(Some(cmd), cwd) {
            Ok(x) => x,
            Err(e) => { self.error = Some(format!("No se pudo abrir la terminal: {e}").into()); cx.notify(); return; }
        };
        s.metrics.set(term::Metrics { font: self.font, ..s.metrics.get() });
        let id = self.next;
        self.next += 1;
        let at = if self.tabs.is_empty() { 0 } else { self.tabs.len() };
        self.tabs.push(Tab { id, name: name.into(), title: None, s: Rc::new(s), bell: false });
        self.select(at, cx);
        cx.spawn_in(w, async move |this, cx| {
            while let Some(first) = rx.next().await {
                // muchos avisos seguidos (una salida larga) se atienden de una vez
                let mut evs = vec![first];
                while evs.len() < 512 { match rx.try_recv() { Ok(e) => evs.push(e), _ => break } }
                if this.update_in(cx, |t, w, cx| { for e in evs { t.event(id, e, w, cx); } cx.notify(); }).is_err() { break; }
            }
        }).detach();
    }

    fn event(&mut self, id: u64, e: Event, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let active = i == self.cur;
        let tab = &mut self.tabs[i];
        match e {
            Event::Title(t) => tab.title = Some(t.chars().filter(|c| !c.is_control()).take(120).collect::<String>()).filter(|t| !t.trim().is_empty()).map(Into::into),
            Event::ResetTitle => tab.title = None,
            Event::PtyWrite(s) => tab.s.write(s),
            Event::ColorRequest(n, f) => { let c = tab.s.color(n); tab.s.write(f(c)); }
            Event::TextAreaSizeRequest(f) => tab.s.write(f(tab.s.window_size())),
            Event::ClipboardStore(ty, s) => match ty {
                ClipboardType::Clipboard => cx.write_to_clipboard(ClipboardItem::new_string(s)),
                ClipboardType::Selection => cx.write_to_primary(ClipboardItem::new_string(s)),
            },
            Event::Bell => tab.bell = !active,
            Event::Exit | Event::ChildExit(_) => self.remove(id, w, cx),
            _ => {}
        }
        if active { self.sync_title(w); }
    }

    fn sync_title(&self, w: &mut Window) { if let Some(t) = self.tabs.get(self.cur) { w.set_window_title(&t.label()); } }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.tabs.len() { self.cur = i; self.tabs[i].bell = false; self.blink = true; cx.notify(); }
    }

    fn remove(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        self.tabs.remove(i);
        if self.ask == Some(Ask::Tab(id)) { self.ask = None; }
        if self.tabs.is_empty() { w.remove_window(); return; }
        if i < self.cur || self.cur >= self.tabs.len() { self.cur -= 1; }
        self.sync_title(w);
        cx.notify();
    }

    /// Cierra una pestaña; si hay un programa en marcha, pregunta antes
    fn close_tab(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else { return };
        if t.s.busy() { self.ask = Some(Ask::Tab(id)); cx.notify(); } else { self.remove(id, w, cx); }
    }

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tabs.len() > 1 || self.tabs.iter().any(|t| t.s.busy()) { self.ask = Some(Ask::Window); cx.notify(); false } else { true }
    }

    fn cwd(&self) -> Option<PathBuf> { self.tabs.get(self.cur).and_then(|t| t.s.cwd()).or_else(|| std::env::var_os("HOME").map(PathBuf::from)) }

    fn new_tab(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let p = profiles();
        let Some((_, name, cmd)) = p.into_iter().find(|p| p.0 == key) else { return };
        let cwd = self.cwd();
        self.open(name, cmd, cwd, w, cx);
        self.sync_title(w);
    }

    fn new_window(&mut self) {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "buzz-terminal".into()));
        if let Some(d) = self.cwd() { c.arg("-d").arg(d); }
        match c.spawn() {
            Ok(mut ch) => { std::thread::spawn(move || ch.wait()); }
            Err(e) => self.error = Some(format!("No se pudo abrir otra ventana: {e}").into()),
        }
    }

    fn zoom(&mut self, f: f32) {
        self.font = f.clamp(7., 40.);
        for t in &self.tabs { t.s.metrics.set(term::Metrics { font: self.font, ..t.s.metrics.get() }); }
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.tabs.get(self.cur).map(|t| t.s.clone()) else { return false };
        let Some(text) = s.selected() else { return false };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        s.term.lock().selection = None;
        cx.notify();
        true
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let (Some(t), Some(text)) = (self.tabs.get(self.cur), cx.read_from_clipboard().and_then(|c| c.text())) { t.s.paste(&text); }
    }

    fn action(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let target = match self.menu.take() { Some((_, Menu::Tab(id))) => Some(id), _ => self.tabs.get(self.cur).map(|t| t.id) };
        match key {
            "bash" | "bsh" | "root" => self.new_tab(key, w, cx),
            "window" => self.new_window(),
            "copy" => { self.copy(cx); }
            "paste" => self.paste(cx),
            "all" => if let Some(t) = self.tabs.get(self.cur) { t.s.select_all(); },
            "clear" => if let Some(t) = self.tabs.get(self.cur) { t.s.term.lock().grid_mut().clear_history(); t.s.write("\x0c"); },
            "zoom-in" => self.zoom(self.font + 1.),
            "zoom-out" => self.zoom(self.font - 1.),
            "zoom-0" => self.zoom(FONT),
            "close" => if let Some(id) = target { self.close_tab(id, w, cx); },
            "dup" => if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == target) { self.cur = i; self.new_tab("bash", w, cx); },
            "others" => {
                // las que tienen algo en marcha se quedan
                let ids: Vec<u64> = self.tabs.iter().filter(|t| Some(t.id) != target && !t.s.busy()).map(|t| t.id).collect();
                for id in ids { self.remove(id, w, cx); }
            }
            _ => {}
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (k, m) = (&ev.keystroke, &ev.keystroke.modifiers);
        let key = k.key.to_lowercase();
        if self.ask.is_some() {
            match key.as_str() { "enter" => self.confirm(w, cx), "escape" => { self.ask = None; cx.notify(); } _ => {} }
            return;
        }
        if self.menu.take().is_some() { cx.notify(); if key == "escape" { return; } }
        self.blink = true;
        let n = self.tabs.len().max(1);
        let (ctrl, shift, alt) = (m.control, m.shift, m.alt);
        let Some(s) = self.tabs.get(self.cur).map(|t| t.s.clone()) else { return };
        let page = s.scroll_state().2 as i32 - 1;
        match key.as_str() {
            "t" if ctrl && shift => return self.new_tab("bash", w, cx),
            "n" if ctrl && shift => return self.new_window(),
            "w" if ctrl && shift => { let id = self.tabs[self.cur].id; return self.close_tab(id, w, cx); }
            "c" if ctrl && shift => { self.copy(cx); return; }
            // como en Windows Terminal: Ctrl+C copia si hay texto seleccionado; si no, interrumpe el programa
            "c" if ctrl && !alt && self.copy(cx) => return,
            "v" if ctrl && shift => return self.paste(cx),
            "a" if ctrl && shift => { s.select_all(); cx.notify(); return; }
            "insert" if ctrl && !shift => { self.copy(cx); return; }
            "insert" if shift && !ctrl => return self.paste(cx),
            "tab" if ctrl => return self.select((self.cur + if shift { n - 1 } else { 1 }) % n, cx),
            "+" | "=" | "plus" | "kp_add" if ctrl => { self.zoom(self.font + 1.); cx.notify(); return; }
            "-" | "minus" | "kp_subtract" if ctrl && !shift => { self.zoom(self.font - 1.); cx.notify(); return; }
            "0" if ctrl => { self.zoom(FONT); cx.notify(); return; }
            d if ctrl && alt && d.len() == 1 && ("1"..="9").contains(&d) => { let i = d.parse::<usize>().unwrap_or(1) - 1; return self.select(if d == "9" { n - 1 } else { i }, cx); }
            "up" if ctrl && shift => { s.scroll(Scroll::Delta(1)); cx.notify(); return; }
            "down" if ctrl && shift => { s.scroll(Scroll::Delta(-1)); cx.notify(); return; }
            "pageup" if shift => { s.scroll(Scroll::Delta(page)); cx.notify(); return; }
            "pagedown" if shift => { s.scroll(Scroll::Delta(-page)); cx.notify(); return; }
            "home" if ctrl && shift => { s.scroll(Scroll::Top); cx.notify(); return; }
            "end" if ctrl && shift => { s.scroll(Scroll::Bottom); cx.notify(); return; }
            "f11" => { w.toggle_fullscreen(); return; }
            _ => {}
        }
        if let Some(b) = term::key_bytes(k, s.mode()) { s.input(b); cx.notify(); }
    }

    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.ask.take() { Some(Ask::Window) => w.remove_window(), Some(Ask::Tab(id)) => self.remove(id, w, cx), None => {} }
        cx.notify();
    }

    fn mouse_down(&mut self, b: MouseButton, p: Point<Pixels>, clicks: usize, m: gpui::Modifiers, w: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(w, cx);
        let Some(s) = self.tabs.get(self.cur).map(|t| t.s.clone()) else { return };
        if b == MouseButton::Left && self.bar_hit(&s, p) { self.bar = true; self.bar_to(&s, p); cx.notify(); return; }
        let code = match b { MouseButton::Left => 0, MouseButton::Middle => 1, MouseButton::Right => 2, _ => return };
        if s.mode().intersects(TermMode::MOUSE_MODE) && !m.shift {
            s.report_mouse(code, p, true, &m);
            s.reported.set(Some((code, Default::default())));
            return;
        }
        match b {
            MouseButton::Left => { s.select_start(p, clicks); self.selecting = true; }
            MouseButton::Middle => if let Some(t) = cx.read_from_primary().and_then(|c| c.text()) { s.paste(&t); },
            _ => self.menu = Some((p, Menu::Text)),
        }
        cx.notify();
    }

    fn mouse_move(&mut self, p: Point<Pixels>, held: Option<MouseButton>, m: gpui::Modifiers, cx: &mut Context<Self>) {
        let Some(s) = self.tabs.get(self.cur).map(|t| t.s.clone()) else { return };
        if held.is_none() { self.selecting = false; self.bar = false; }
        if self.bar { self.bar_to(&s, p); cx.notify(); return; }
        if self.selecting { s.select_to(p); cx.notify(); return; }
        let mode = s.mode();
        if let Some((code, last)) = s.reported.get() {
            let Some((c, r, _)) = s.cell_at(p) else { return };
            let here = alacritty_terminal::index::Point::new(alacritty_terminal::index::Line(r as i32), alacritty_terminal::index::Column(c));
            if here != last && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) { s.report_mouse(code + 32, p, true, &m); s.reported.set(Some((code, here))); }
        }
    }

    fn mouse_up(&mut self, p: Point<Pixels>, m: gpui::Modifiers, cx: &mut Context<Self>) {
        self.bar = false;
        let Some(s) = self.tabs.get(self.cur).map(|t| t.s.clone()) else { return };
        if let Some((code, _)) = s.reported.take() { s.report_mouse(code, p, false, &m); return; }
        if std::mem::take(&mut self.selecting) {
            match s.selected() { Some(t) => cx.write_to_primary(ClipboardItem::new_string(t)), None => s.term.lock().selection = None }
            cx.notify();
        }
    }

    fn bar_hit(&self, s: &Session, p: Point<Pixels>) -> bool { s.scroll_state().0 > 0 && s.area.get().is_some_and(|a| p.x > a.origin.x + a.size.width - px(6.)) }
    fn bar_to(&self, s: &Session, p: Point<Pixels>) {
        let (Some(a), (hist, off, lines)) = (s.area.get(), s.scroll_state()) else { return };
        let thumb = lines as f32 / (hist + lines) as f32;
        let f = ((f32::from(p.y - a.origin.y) / f32::from(a.size.height) - thumb / 2.) / (1. - thumb)).clamp(0., 1.);
        s.scroll(Scroll::Delta(((1. - f) * hist as f32).round() as i32 - off as i32));
    }

    fn tab_view(&self, i: usize, tab: &Tab, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let (on, id) = (i == self.cur, tab.id);
        div().id(("tab", id as usize)).group("tab").relative().w(px(width)).h(px(TAB_H - 8.)).flex_none().flex().items_center().gap(px(8.)).pl(px(12.)).pr(px(4.))
            .rounded_t(px(8.)).text_size(px(12.5)).overflow_hidden().window_control_area(WindowControlArea::Drag).occlude()
            .map(|d| if on { d.bg(rgb(term::BG)).text_color(rgb(0xffffff)) } else { d.text_color(rgb(0xc5c5c5)).hover(|s| s.bg(rgba(0xffffff12))) })
            .on_mouse_down(MouseButton::Left, cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.select(i, cx); t.sync_title(w); t.focus.focus(w, cx); }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.close_tab(id, w, cx); }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |t, ev: &gpui::MouseDownEvent, _, cx| { cx.stop_propagation(); t.menu = Some((ev.position, Menu::Tab(id))); cx.notify(); }))
            .child(glyph("terminal", 15.).text_color(if tab.bell { theme::accent() } else if on { rgb(0xffffff) } else { rgb(0xc5c5c5) }))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(tab.label()))
            .child(div().id(("tab-x", id as usize)).size(px(22.)).flex_none().rounded(px(4.)).flex().items_center().justify_center().cursor_pointer()
                .when(!on, |d| d.invisible().group_hover("tab", |s| s.visible()))
                .hover(|s| s.bg(rgba(0xffffff1c)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |t, _, w, cx| { cx.stop_propagation(); t.close_tab(id, w, cx); }))
                .child(glyph("close", 11.)))
    }

    fn title_bar(&self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.tabs.len().max(1) as f32;
        let room = f32::from(w.viewport_size().width) - 8. - 78. - 60. - 46. * 3.;
        let width = (room / n).clamp(56., 220.);
        let plain = |id: &'static str, icon: &'static str, wd: f32| div().id(id).w(px(wd)).h(px(28.)).flex_none().rounded(px(4.)).flex().items_center().justify_center()
            .hover(|s| s.bg(rgba(0xffffff14))).active(|s| s.bg(rgba(0xffffff0c))).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(glyph(icon, if icon == "plus" { 14. } else { 11. }));
        let ctl = |id: &'static str, icon: &'static str| div().id(id).w(px(46.)).h(px(TAB_H)).flex_none().flex().items_center().justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(glyph(icon, 14.));
        let tabs: Vec<_> = self.tabs.iter().enumerate().map(|(i, t)| self.tab_view(i, t, width, cx).into_any_element()).collect();
        div().id("title").h(px(TAB_H)).w_full().flex_none().flex().items_end().pl(px(8.)).bg(rgb(if w.is_window_active() { 0x202020 } else { 0x2b2b2b }))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, ev: &gpui::MouseDownEvent, w, _| if ev.click_count >= 2 { w.zoom_window() } else { w.start_window_move() }))
            .child(div().flex().flex_shrink(1.).min_w_0().overflow_hidden().items_end().gap(px(1.)).children(tabs))
            .child(div().h_full().flex().items_center().pl(px(6.)).pt(px(4.)).flex_none()
                .child(plain("new-tab", "plus", 32.).on_click(cx.listener(|t, _, w, cx| { t.new_tab("bash", w, cx); t.focus.focus(w, cx); })))
                .child(div().w(px(1.)).h(px(16.)).bg(rgba(0xffffff20)))
                .child(plain("new-menu", "chevron-down", 26.).on_click(cx.listener(|t, ev: &gpui::ClickEvent, _, cx| {
                    t.menu = if t.menu.is_some_and(|m| m.1 == Menu::New) { None } else { Some((gpui::point(ev.position().x - px(40.), px(TAB_H + 2.)), Menu::New)) }; cx.notify(); }))))
            .child(div().flex_1().h_full())
            .child(div().flex().h_full()
                .child(ctl("w-min", "win-min").hover(|s| s.bg(rgba(0xffffff14))).on_click(|_, w, _| w.minimize_window()))
                .child(ctl("w-max", if w.is_maximized() { "win-restore" } else { "win-max" }).hover(|s| s.bg(rgba(0xffffff14))).on_click(|_, w, _| w.zoom_window()))
                .child(ctl("w-close", "close").hover(|s| s.bg(rgb(0xc42b1c))).on_click(cx.listener(|t, _, w, cx| if t.may_close(cx) { w.remove_window(); }))))
    }

    fn menu_view(&self, pos: Point<Pixels>, m: Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let items = match m {
            Menu::New => {
                let mut v: Vec<_> = profiles().into_iter().map(|(k, n, _)| entry(k, if k == "root" { "lock" } else { "terminal" }, n)).collect();
                v[0] = v[0].clone().shortcut("Ctrl+Mayús+T");
                v.push(entry("window", "snip-window", "Ventana nueva").sep().shortcut("Ctrl+Mayús+N"));
                v.push(entry("zoom-in", "plus", "Aumentar la letra").sep().shortcut("Ctrl++"));
                v.push(entry("zoom-out", "win-min", "Reducir la letra").shortcut("Ctrl+-"));
                v.push(entry("zoom-0", "", "Tamaño normal").shortcut("Ctrl+0"));
                v
            }
            Menu::Text => {
                let sel = self.tabs.get(self.cur).is_some_and(|t| t.s.selected().is_some());
                vec![entry("copy", "copy", "Copiar").shortcut("Ctrl+Mayús+C").enabled(sel), entry("paste", "paste", "Pegar").shortcut("Ctrl+Mayús+V"),
                     entry("all", "select-all", "Seleccionar todo").shortcut("Ctrl+Mayús+A"), entry("clear", "broom", "Limpiar").sep(),
                     entry("bash", "plus", "Pestaña nueva").sep().shortcut("Ctrl+Mayús+T"), entry("close", "close", "Cerrar pestaña").shortcut("Ctrl+Mayús+W")]
            }
            Menu::Tab(_) => vec![entry("dup", "copy", "Duplicar pestaña"), entry("close", "close", "Cerrar pestaña").sep().shortcut("Ctrl+Mayús+W"),
                                 entry("others", "", "Cerrar las demás").enabled(self.tabs.len() > 1)],
        };
        let (a, b) = (cx.weak_entity(), cx.weak_entity());
        // el menú se cierra al elegir: `menu` se conserva hasta la acción para saber sobre qué pestaña era
        fluent::context_menu(pos, items, move |k, w, cx| { let _ = a.update(cx, |t, cx| { t.menu = Some((pos, m)); t.action(k, w, cx); }); },
            move |_, cx| { let _ = b.update(cx, |t, cx| { t.menu = None; cx.notify(); }); })
    }

    fn ask_view(&self, a: Ask, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, text, yes) = match a {
            Ask::Window if self.tabs.len() > 1 => ("¿Quieres cerrar todas las pestañas?", format!("Hay {} pestañas abiertas. Los programas en marcha se cerrarán.", self.tabs.len()), "Cerrar todo"),
            _ => ("¿Quieres cerrar la pestaña?", "Hay un programa en marcha y se cerrará.".to_string(), "Cerrar"),
        };
        div().absolute().inset_0().occlude().bg(rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().w(px(400.)).rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(rgba(0xffffff1f)).shadow_lg().overflow_hidden()
                .child(div().p(px(24.)).flex().flex_col().gap(px(10.)).child(div().text_size(px(19.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)).child(div().text_sm().child(text)))
                .child(div().p(px(20.)).bg(rgb(0x202020)).flex().justify_end().gap(px(8.))
                    .child(button("ask-yes", yes, Kind::Primary).on_click(cx.listener(|t, _, w, cx| t.confirm(w, cx))))
                    .child(button("ask-no", "Cancelar", Kind::Normal).on_click(cx.listener(|t, _, w, cx| { t.ask = None; t.focus.focus(w, cx); cx.notify(); })))))
    }
}

fn edge_at(p: Point<Pixels>, w: &Window) -> Option<ResizeEdge> {
    let (s, e) = (w.viewport_size(), px(EDGE));
    let (l, r, t, b) = (p.x < e, p.x > s.width - e, p.y < e, p.y > s.height - e);
    Some(match (l, r, t, b) {
        (true, _, true, _) => ResizeEdge::TopLeft, (_, true, true, _) => ResizeEdge::TopRight, (true, _, _, true) => ResizeEdge::BottomLeft, (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Left, (_, true, ..) => ResizeEdge::Right, (_, _, true, _) => ResizeEdge::Top, (_, _, _, true) => ResizeEdge::Bottom,
        _ => return None,
    })
}

impl Render for Terminal {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let free = !w.is_maximized() && !w.is_fullscreen() && matches!(w.window_decorations(), Decorations::Client { .. });
        let cursor = if !w.is_window_active() { 2 } else if self.blink || self.ask.is_some() { 1 } else { 0 };
        let session = self.tabs.get(self.cur).map(|t| t.s.clone());
        let scroll = session.as_ref().map(|s| s.scroll_state()).filter(|s| s.0 > 0);
        let mouse_app = session.as_ref().is_some_and(|s| s.mode().intersects(TermMode::MOUSE_MODE));
        let full = w.is_fullscreen();
        div().id("root").track_focus(&self.focus).size_full().relative().flex().flex_col().font_family(theme::FONT).text_color(theme::text()).bg(rgb(term::BG)).overflow_hidden()
            .when(free, |d| d.rounded(px(8.)).border_1().border_color(rgb(0x3a3a3a)))
            .on_key_down(cx.listener(Self::key))
            .when(!full, |d| d.child(self.title_bar(w, cx)))
            .when_some(self.error.clone(), |d, e| d.child(div().id("err").p_2().child(fluent::info_bar(fluent::Severity::Error, e)).on_click(cx.listener(|t, _, _, cx| { t.error = None; cx.notify(); }))))
            .child(div().id("screen").flex_1().min_h_0().relative().p(px(term::PAD)).when(!mouse_app, |d| d.cursor_text())
                // archivos soltados desde el Explorador: se escribe su ruta, entre comillas si hace falta
                .on_drop(cx.listener(|t, d: &gpui::ExternalPaths, w, cx| {
                    let v: Vec<String> = d.paths().iter().map(|p| p.display().to_string()).filter(|p| !p.chars().any(|c| c.is_control()))
                        .map(|p| if p.chars().all(|c| c.is_alphanumeric() || "/._-+:@%".contains(c)) { p } else { format!("'{}'", p.replace('\'', "'\\''")) }).collect();
                    if let (Some(x), false) = (t.tabs.get(t.cur), v.is_empty()) { x.s.paste(&format!("{} ", v.join(" "))); }
                    t.focus.focus(w, cx);
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(|t, e: &gpui::MouseDownEvent, w, cx| t.mouse_down(e.button, e.position, e.click_count, e.modifiers, w, cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener(|t, e: &gpui::MouseDownEvent, w, cx| t.mouse_down(e.button, e.position, e.click_count, e.modifiers, w, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|t, e: &gpui::MouseDownEvent, w, cx| t.mouse_down(e.button, e.position, e.click_count, e.modifiers, w, cx)))
                .on_scroll(cx.listener(|t, e: &gpui::ScrollEvent, _, cx| {
                    let up = match e.delta { gpui::ScrollDelta::Lines(p) => p.y * 3., gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / t.font / 1.2 };
                    if e.modifiers.control { if up != 0. { t.zoom(t.font + up.signum()); } } else if let Some(tab) = t.tabs.get(t.cur) { tab.s.wheel(up, e.position, &e.modifiers); }
                    cx.notify();
                }))
                .when_some(session, |d, s| d.child(canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, w, cx| s.paint(b, cursor, w, cx)).size_full()))
                .when_some(scroll, |d, (hist, off, lines)| {
                    let total = (hist + lines) as f32;
                    d.child(div().absolute().right(px(2.)).top(px(4.)).bottom(px(4.)).w(px(6.))
                        .child(div().absolute().w_full().rounded_full().bg(rgba(if off > 0 { 0xffffff80 } else { 0xffffff38 }))
                            .top(gpui::relative((hist - off) as f32 / total)).h(gpui::relative((lines as f32 / total).max(0.04)))))
                }))
            // soltar y arrastrar valen también fuera de la zona de texto
            .on_mouse_move(cx.listener(|t, e: &gpui::MouseMoveEvent, _, cx| t.mouse_move(e.position, e.pressed_button, e.modifiers, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, e: &gpui::MouseUpEvent, _, cx| t.mouse_up(e.position, e.modifiers, cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|t, e: &gpui::MouseUpEvent, _, cx| t.mouse_up(e.position, e.modifiers, cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|t, e: &gpui::MouseUpEvent, _, cx| t.mouse_up(e.position, e.modifiers, cx)))
            // bordes para cambiar el tamaño (la barra de título es nuestra, no del escritorio)
            .when(free, |d| {
                use gpui::CursorStyle as C;
                let z = |id: &'static str, c: C| div().id(id).absolute().cursor(c).occlude()
                    .on_mouse_down(MouseButton::Left, |e: &gpui::MouseDownEvent, w, cx| { cx.stop_propagation(); if let Some(edge) = edge_at(e.position, w) { w.start_window_resize(edge); } });
                let (e, c) = (px(EDGE), px(EDGE * 2.));
                d.child(z("rs-t", C::ResizeUpDown).top_0().left_0().right_0().h(px(4.))).child(z("rs-b", C::ResizeUpDown).bottom_0().left_0().right_0().h(e))
                    .child(z("rs-l", C::ResizeLeftRight).left_0().top_0().bottom_0().w(px(4.))).child(z("rs-r", C::ResizeLeftRight).right_0().top_0().bottom_0().w(px(4.)))
                    .child(z("rs-br", C::ResizeUpLeftDownRight).right_0().bottom_0().size(c)).child(z("rs-bl", C::ResizeUpRightDownLeft).left_0().bottom_0().size(c))
            })
            .when_some(self.menu, |d, (p, m)| d.child(self.menu_view(p, m, cx)))
            .when_some(self.ask, |d, a| d.child(self.ask_view(a, cx)))
    }
}

fn main() {
    let (mut cwd, mut title, mut app_id, mut cmd) = (None, None, "buzz-terminal".to_string(), vec![]);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        // admite las opciones habituales de foot para poder sustituirla
        match a.as_str() {
            "-d" | "-D" | "--working-directory" => cwd = it.next().map(PathBuf::from),
            "-T" | "--title" => title = it.next(),
            "-a" | "--app-id" => app_id = it.next().unwrap_or(app_id),
            "-h" | "--help" => { println!("uso: buzz-terminal [-d CARPETA] [-T TÍTULO] [--app-id ID] [[-e] ORDEN ARGUMENTOS…]"); return; }
            "-e" | "--" => { cmd.extend(it.by_ref()); }
            o if o.starts_with("--working-directory=") => cwd = Some(PathBuf::from(&o[20..])),
            o if o.starts_with("--title=") => title = Some(o[8..].into()),
            o if o.starts_with("--app-id=") => app_id = o[9..].into(),
            o if o.starts_with('-') => { eprintln!("buzz-terminal: opción desconocida: {o}"); std::process::exit(2); }
            _ => { cmd.push(a); cmd.extend(it.by_ref()); }
        }
    }
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).try_init();
    let cwd = cwd.or_else(|| std::env::current_dir().ok());
    gpui_platform::application().with_assets(fluent::Glyphs).run(move |cx: &mut App| {
        buzz_apps::load_fonts(cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, gpui::size(px(900.), px(560.)), cx))),
            window_min_size: Some(gpui::size(px(360.), px(160.))),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Terminal".into()), appears_transparent: true, ..Default::default() }),
            window_decorations: Some(WindowDecorations::Client),
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            app_id: Some(app_id), ..Default::default()
        };
        cx.open_window(opts, |w, cx| cx.new(|cx| Terminal::new(cmd, cwd, title, w, cx))).detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| if cx.windows().is_empty() { cx.quit() }).detach();
        cx.activate(true);
    });
}

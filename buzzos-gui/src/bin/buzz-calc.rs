//! buzz-calc — calculadora de BuzzOS: estándar, científica, de programador y conversor de unidades
use buzz_apps::{calc::{self, Calc, Mode, UNITS}, fluent::{self, glyph}, root, run_app, theme};
use gpui::{div, prelude::*, px, rgb, AnyElement, ClipboardItem, Context, Div, FocusHandle, FontWeight, KeyDownEvent, Stateful, Window};

const MODES: [(Mode, &str, &str); 4] = [(Mode::Standard, "Estándar", "view-grid"), (Mode::Scientific, "Científica", "performance"), (Mode::Programmer, "Programador", "terminal"), (Mode::Converter, "Conversor", "refresh")];

struct App {
    c: Calc, focus: FocusHandle, nav: bool, hist: bool, second: bool,
    /// conversor: categoría, unidades de arriba y de abajo, y qué desplegable está abierto
    cat: usize, from: usize, to: usize, drop: Option<u8>, fitted: bool,
}

fn cfg() -> std::path::PathBuf { std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-calc") }

impl App {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle(); window.focus(&focus, cx);
        let mut c = Calc::new();
        if let Some(m) = std::fs::read_to_string(cfg()).ok().and_then(|s| MODES.iter().find(|m| m.1 == s.trim()).map(|m| m.0)) { c.set_mode(m); }
        App { c, focus, nav: false, hist: false, second: false, cat: 0, from: 2, to: 3, drop: None, fitted: false }
    }
    fn mode(&mut self, m: Mode) {
        self.c.set_mode(m); self.nav = false; self.drop = None;
        let _ = std::fs::create_dir_all(cfg().parent().unwrap()); let _ = std::fs::write(cfg(), MODES.iter().find(|x| x.0 == m).unwrap().1);
    }
    fn press(&mut self, k: &str) {
        self.drop = None; let c = &mut self.c; let one = k.chars().next().unwrap_or(' ');
        match k {
            "C" => c.clear(), "CE" => c.clear_entry(), "⌫" => c.back(), "," => c.point(), "±" => c.negate(), "=" => c.equals(), "%" => c.percent(), "(" => c.paren(true), ")" => c.paren(false), "exp" => c.exp(),
            "π" => c.constant(std::f64::consts::PI, "π"), "e" => c.constant(std::f64::consts::E, "e"), "2nd" => self.second = !self.second, "deg" => c.deg = !c.deg,
            "√x" => c.unary("√"), "∛x" => c.unary("∛"), "x²" => c.unary("sqr"), "x³" => c.unary("cube"), "1/x" => c.unary("1/"), "|x|" => c.unary("abs"), "n!" => c.unary("fact"), "10ˣ" => c.unary("10^"), "2ˣ" => c.unary("2^"), "eˣ" => c.unary("e^"),
            "sin⁻¹" => c.unary("asin"), "cos⁻¹" => c.unary("acos"), "tan⁻¹" => c.unary("atan"), "⌊x⌋" => c.unary("floor"), "⌈x⌉" => c.unary("ceil"), "sin" | "cos" | "tan" | "ln" | "log" | "NOT" => c.unary(k),
            "xʸ" => c.op('^'), "ʸ√x" => c.op('√'), "mod" => c.op('%'), "AND" => c.op('&'), "OR" => c.op('|'), "XOR" => c.op('⊕'), "<<" => c.op('«'), ">>" => c.op('»'), "+" | "−" | "×" | "÷" => c.op(one),
            "MC" => c.mem = None, "MR" => c.mem_recall(), "M+" => c.mem_add(1.0), "M−" => c.mem_add(-1.0), "MS" => c.mem_store(),
            _ => c.digit(one),
        }
    }
    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke; let m = k.modifiers; if m.alt || m.platform { return; }
        if m.control {
            match k.key.as_str() {
                "c" => { let t = self.c.display(); if self.c.err.is_none() { cx.write_to_clipboard(ClipboardItem::new_string(if self.c.mode == Mode::Programmer { t } else { t.replace('.', "") })); } }
                "v" => if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.c.paste(&t); }, "h" => self.hist = !self.hist,
                "1" => self.mode(Mode::Standard), "2" => self.mode(Mode::Scientific), "3" => self.mode(Mode::Programmer), "4" => self.mode(Mode::Converter), "m" => self.press("MS"), "r" => self.press("MR"), "p" => self.press("M+"), "q" => self.press("M−"), "l" => self.press("MC"), _ => return }
            return cx.notify();
        }
        let conv = self.c.mode == Mode::Converter; let prog = self.c.mode == Mode::Programmer;
        let t = match k.key.as_str() { "enter" | "kp_enter" => "=", "backspace" => "⌫", "delete" => "CE", "f9" => "±",
            "escape" => { if self.nav || self.drop.is_some() { self.nav = false; self.drop = None; } else { self.c.clear(); } return cx.notify(); }
            _ => match k.key_char.as_deref().unwrap_or(&k.key) { "*" | "x" => "×", "/" => "÷", "-" => "−", "." | "," => ",", "^" if prog => "XOR", "^" => "xʸ", "!" => "n!", "&" => "AND", "|" => "OR", "~" => "NOT", "%" if prog => "mod", "<" => "<<", ">" => ">>", "p" if !prog => "π", "@" => "√x", "r" => "1/x",
                x @ ("=" | "+" | "%" | "(" | ")") => x, x if x.len() == 1 && (x.as_bytes()[0].is_ascii_digit() || prog && x.as_bytes()[0].is_ascii_hexdigit()) => { let x = if x.eq_ignore_ascii_case("c") { "C ".into() } else { x.to_ascii_uppercase() }; self.press(&x); return cx.notify(); } _ => return } };
        if conv && !matches!(t, "⌫" | "CE" | "±" | ",") { return; }
        self.press(t); cx.notify();
    }
    /// Una tecla; `kind`: 0 cifra, 1 operación, 2 igual
    fn key(&self, k: &'static str, kind: u8, on: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (bg, hi, fg) = match kind { 0 => (rgb(0x3b3b3b), rgb(0x323232), theme::text()), 2 => (theme::accent(), theme::accent_hover(), theme::on_accent()), _ => (rgb(0x323232), rgb(0x3b3b3b), theme::text()) };
        div().id(k).flex_1().min_w_0().h_full().flex().items_center().justify_center().rounded(px(4.)).bg(bg).border_1().border_color(fluent::stroke()).text_color(fg)
            .text_size(px(if k.chars().count() > 3 { 13. } else if kind == 0 || "+−×÷=".contains(k) { 18. } else { 15. })).when(kind == 0, |d| d.font_weight(FontWeight::SEMIBOLD))
            .map(|d| if on { d.cursor_pointer().hover(move |s| s.bg(hi)).on_click(cx.listener(move |s, _, w, cx| { s.press(k); w.focus(&s.focus, cx); cx.notify(); })) } else { d.opacity(0.35) })
            .child(match k { "2nd" => "2ⁿᵈ", "π" => "π", k => k })
    }
    fn pad(&self, rows: &[&[&'static str]], cx: &mut Context<Self>) -> Div {
        let c = &self.c;
        div().flex_1().min_h_0().flex().flex_col().gap(px(3.)).children(rows.iter().map(|r| div().flex_1().min_h_0().flex().gap(px(3.)).children(r.iter().map(|k| {
            let hex = *k == "C " || k.len() == 1 && !matches!(*k, "e" | "C") && k.as_bytes()[0].is_ascii_hexdigit();
            let digit = hex || matches!(*k, "," | "±"); let on = match *k { "" => false, "," => c.mode != Mode::Programmer, k if hex => c.mode != Mode::Programmer || k.chars().next().unwrap().is_digit(c.base), _ => true };
            if k.is_empty() { return div().flex_1().into_any_element(); }
            self.key(k, if *k == "=" { 2 } else if digit { 0 } else { 1 }, on, cx).when(*k == "2nd" && self.second, |d| d.bg(theme::accent()).text_color(theme::on_accent())).into_any_element()
        }).collect::<Vec<_>>())))
    }
    fn history(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_col().min_h_0().child(div().flex().items_center().justify_between().h(px(40.)).px_3().child(div().font_weight(FontWeight::SEMIBOLD).child("Historial"))
            .when(!self.c.hist.is_empty(), |d| d.child(fluent::command("limpiar", "delete", None).on_click(cx.listener(|s, _, _, cx| { s.c.hist.clear(); cx.notify(); })))))
            .child(div().id("hist").flex_1().min_h_0().overflow_y_scroll().px_2().when(self.c.hist.is_empty(), |d| d.child(div().p_2().text_sm().text_color(fluent::text2()).child("Todavía no hay historial")))
                .children(self.c.hist.iter().enumerate().map(|(i, (e, v))| { let v = *v; div().id(("h", i)).flex().flex_col().items_end().px_2().py_2().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle()))
                    .child(div().text_sm().text_color(fluent::text2()).child(e.clone())).child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(self.c.text(v)))
                    .on_click(cx.listener(move |s, _, _, cx| { s.c.recall(v); if s.hist { s.hist = false; } cx.notify(); })) })))
    }
    /// Número grande que encoge si no cabe
    fn big(t: String, w: f32, max: f32) -> Div { let n = t.chars().count().max(1) as f32; let s = (w / (n * 0.6)).clamp(14., max); div().w_full().flex().justify_end().items_center().h(px(max * 1.25)).whitespace_nowrap().overflow_hidden().text_size(px(s)).font_weight(FontWeight::SEMIBOLD).child(t) }

    fn converter(&self, w: f32, cx: &mut Context<Self>) -> Div {
        let (n, units) = UNITS[self.cat]; let v = self.c.value().f;
        let neg = n == "Temperatura";
        let pick = |id: &'static str, k: u8, label: &'static str, cx: &mut Context<Self>| fluent::dropdown(id, label, (w - 24.).min(300.)).on_click(cx.listener(move |s, _, _, cx| { s.drop = if s.drop == Some(k) { None } else { Some(k) }; cx.stop_propagation(); cx.notify(); }));
        let list = |k: u8, cx: &mut Context<Self>| -> Option<AnyElement> {
            if self.drop != Some(k) { return None; }
            let items: Vec<&'static str> = if k == 0 { UNITS.iter().map(|u| u.0).collect() } else { units.iter().map(|u| u.0).collect() }; let sel = [self.cat, self.from, self.to][k as usize];
            Some(div().id(("lista", k as usize)).absolute().left_0().top(px(34.)).w(px((w - 24.).min(300.))).max_h(px(230.)).overflow_y_scroll().occlude().p_1().rounded(px(8.)).bg(rgb(0x2c2c2c)).border_1().border_color(fluent::stroke()).shadow_lg()
                .children(items.into_iter().enumerate().map(|(i, l)| fluent::nav_item(("u", i), div(), l, i == sel).on_click(cx.listener(move |s, _, w, cx| {
                    match k { 0 => { s.cat = i; let n = UNITS[i].1.len(); s.from = if i == 2 { 0 } else { 2.min(n - 1) }; s.to = if i == 2 { 1 } else { 3.min(n - 1) }; if i == 6 { (s.from, s.to) = (3, 2); } if i == 10 { (s.from, s.to) = (0, 1); } if s.c.value().f < 0.0 && i != 2 { s.c.negate(); } } 1 => s.from = i, _ => s.to = i }
                    s.drop = None; w.focus(&s.focus, cx); cx.notify(); })))).into_any_element())
        };
        let lists = [list(0, cx), list(1, cx), list(2, cx)]; let [l0, l1, l2] = lists;
        let left = |t: String, accent: bool| div().h(px(46.)).flex().items_center().whitespace_nowrap().overflow_hidden().text_size(px((w / (t.chars().count().max(1) as f32 * 0.62)).clamp(14., 34.))).when(accent, |d| d.font_weight(FontWeight::SEMIBOLD)).child(t);
        div().flex_1().min_h_0().flex().flex_col().px_3().pb_2().gap_1()
            .child(div().relative().child(pick("cat", 0, n, cx)).children(l0.map(|l| gpui::deferred(l).with_priority(2))))
            .child(left(self.c.display(), true)).child(div().relative().child(pick("de", 1, units[self.from].0, cx)).children(l1.map(|l| gpui::deferred(l).with_priority(2))))
            .child(left(calc::show(calc::convert(self.cat, self.from, self.to, v)), false))
            .child(div().flex().items_center().gap_2().child(div().relative().child(pick("a", 2, units[self.to].0, cx)).children(l2.map(|l| gpui::deferred(l).with_priority(2)))))
            .child(div().flex().items_center().justify_between().h(px(36.)).text_sm().text_color(fluent::text2())
                .child(format!("1 = {}", calc::show(calc::convert(self.cat, self.from, self.to, 1.0))))
                .child(fluent::command("cambiar", "sort", Some("Intercambiar")).on_click(cx.listener(|s, _, _, cx| { std::mem::swap(&mut s.from, &mut s.to); cx.notify(); }))))
            .child(self.pad(&[&["7", "8", "9", "CE"], &["4", "5", "6", "⌫"], if neg { &["1", "2", "3", "±"] } else { &["1", "2", "3", ""] }, &["", "0", ",", ""]], cx))
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.fitted { self.fitted = true; window.set_window_title("Calculadora"); }
        let w = f32::from(window.viewport_size().width); let side = w >= 620. && self.c.mode != Mode::Converter; let w = if side { w - 280. } else { w };
        let (mode, has_mem) = (self.c.mode, self.c.mem.is_some()); let sel = MODES.iter().find(|m| m.0 == mode).unwrap();
        let body: Div = match mode {
            Mode::Converter => self.converter(w, cx),
            _ => {
                let mem = div().flex().h(px(30.)).text_xs().children([("MC", has_mem), ("MR", has_mem), ("M+", true), ("M−", true), ("MS", true)].map(|(k, on)| div().id(k).flex_1().flex().items_center().justify_center().rounded(px(4.)).map(|d| if on { d.cursor_pointer().hover(|s| s.bg(fluent::subtle())) } else { d.opacity(0.35) }).child(k)
                    .when(on, |d| d.on_click(cx.listener(move |s, _, _, cx| { s.press(k); cx.notify(); })))));
                let pad = match mode {
                    Mode::Standard => self.pad(&[&["%", "CE", "C", "⌫"], &["1/x", "x²", "√x", "÷"], &["7", "8", "9", "×"], &["4", "5", "6", "−"], &["1", "2", "3", "+"], &["±", "0", ",", "="]], cx),
                    Mode::Scientific if self.second => self.pad(&[&["2nd", "π", "e", "C", "⌫"], &["x³", "1/x", "|x|", "exp", "mod"], &["∛x", "(", ")", "n!", "÷"], &["ʸ√x", "7", "8", "9", "×"], &["2ˣ", "4", "5", "6", "−"], &["eˣ", "1", "2", "3", "+"], &["⌊x⌋", "±", "0", ",", "="]], cx),
                    Mode::Scientific => self.pad(&[&["2nd", "π", "e", "C", "⌫"], &["x²", "1/x", "|x|", "exp", "mod"], &["√x", "(", ")", "n!", "÷"], &["xʸ", "7", "8", "9", "×"], &["10ˣ", "4", "5", "6", "−"], &["log", "1", "2", "3", "+"], &["ln", "±", "0", ",", "="]], cx),
                    _ => self.pad(&[&["A", "<<", ">>", "C", "⌫"], &["B", "(", ")", "mod", "÷"], &["C ", "7", "8", "9", "×"], &["D", "4", "5", "6", "−"], &["E", "1", "2", "3", "+"], &["F", "±", "0", ",", "="]], cx),
                };
                div().flex_1().min_h_0().flex().flex_col().px_1().pb_1().gap_1()
                    .child(div().px_2().h(px(20.)).w_full().flex().justify_end().overflow_hidden().whitespace_nowrap().text_sm().text_color(fluent::text2()).child({ let e = self.c.expr(); let n = e.chars().count(); let m = (w / 7.5) as usize; if n > m { format!("…{}", e.chars().skip(n - m).collect::<String>()) } else { e } }))
                    .child(div().px_2().child(Self::big(self.c.display(), w - 24., if mode == Mode::Programmer { 34. } else { 46. })))
                    .when(mode == Mode::Programmer, |d| {
                        let v = self.c.value();
                        d.child(div().flex().flex_col().children([("HEX", 16u32), ("DEC", 10), ("OCT", 8), ("BIN", 2)].map(|(l, b)| div().id(l).relative().h(px(24.)).px_3().flex().items_center().gap_4().rounded(px(4.)).cursor_pointer().text_xs().hover(|s| s.bg(fluent::subtle()))
                            .when(self.c.base == b, |d| d.bg(fluent::subtle()).child(div().absolute().left_0().top(px(5.)).w(px(3.)).h(px(14.)).rounded_full().bg(theme::accent())))
                            .child(div().w(px(28.)).flex_none().child(l)).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(fluent::text2()).child(calc::show_int(v.i, b, self.c.bits)))
                            .on_click(cx.listener(move |s, _, _, cx| { s.c.set_base(b); cx.notify(); })))))
                        .child(div().flex().gap_1().h(px(28.)).children([("QWORD", 64u32), ("DWORD", 32), ("WORD", 16), ("BYTE", 8)].map(|(l, b)| div().id(l).flex_1().flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().text_xs().hover(|s| s.bg(fluent::subtle())).when(self.c.bits == b, |d| d.bg(fluent::subtle_strong()).text_color(theme::accent())).child(l)
                            .on_click(cx.listener(move |s, _, _, cx| { s.c.set_bits(b); cx.notify(); })))))
                        .child(div().flex().gap_1().h(px(28.)).text_xs().children(["AND", "OR", "XOR", "NOT"].map(|k| div().id(k).flex_1().flex().items_center().justify_center().rounded(px(4.)).bg(rgb(0x323232)).cursor_pointer().hover(|s| s.bg(rgb(0x3b3b3b))).child(k).on_click(cx.listener(move |s, _, _, cx| { s.press(k); cx.notify(); })))))
                    })
                    .when(mode == Mode::Scientific, |d| { let (deg, open) = (self.c.deg, self.c.open()); d.child(div().flex().items_center().justify_between().px_2().h(px(26.)).text_xs()
                        .child(div().id("deg").px_2().py_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle())).child(if deg { "DEG" } else { "RAD" }).on_click(cx.listener(|s, _, _, cx| { s.press("deg"); cx.notify(); })))
                        .child(div().flex().gap_1().children(["sin", "cos", "tan", "sin⁻¹", "cos⁻¹", "tan⁻¹"].map(|k| div().id(k).px_2().py_1().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::subtle())).child(k).on_click(cx.listener(move |s, _, _, cx| { s.press(k); cx.notify(); })))))
                        .child(div().text_color(fluent::text2()).child(if open > 0 { format!("( {open}") } else { String::new() }))) })
                    .child(mem).child(pad)
            }
        };
        let main = div().flex_1().min_w_0().flex().flex_col()
            .child(div().flex_none().flex().items_center().h(px(44.)).px_1().gap_1()
                .child(fluent::command("menu", "menu", None).on_click(cx.listener(|s, _, _, cx| { s.nav = !s.nav; s.drop = None; cx.notify(); })))
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(sel.1)).child(div().flex_1())
                .when(!side && mode != Mode::Converter, |d| d.child(fluent::command("ver-hist", "clock", None).on_click(cx.listener(|s, _, _, cx| { s.hist = !s.hist; cx.notify(); })))))
            .child(body);
        root().track_focus(&self.focus).on_key_down(cx.listener(Self::on_key)).relative()
            .child(div().size_full().min_h_0().flex().child(main).when(side, |d| d.child(self.history(cx).w(px(280.)).flex_none().border_l_1().border_color(fluent::stroke()))))
            .when(self.hist && !side && mode != Mode::Converter, |d| d.child(div().absolute().top(px(44.)).left_0().size_full().occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, _, _, cx| { s.hist = false; cx.notify(); })))
                .child(self.history(cx).absolute().bottom_0().left_0().w_full().h(gpui::relative(0.62)).occlude().bg(rgb(0x2b2b2b)).border_t_1().border_color(fluent::stroke()).rounded_t(px(8.))))
            // un clic fuera cierra los desplegables del conversor
            .when(self.drop.is_some(), |d| d.child(div().absolute().top_0().left_0().size_full().occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, _, _, cx| { s.drop = None; cx.notify(); }))))
            .when(self.nav, |d| d.child(div().absolute().top(px(44.)).left_0().size_full().occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, _, _, cx| { s.nav = false; cx.notify(); })))
                .child(div().absolute().top(px(44.)).left_0().w(px(220.)).occlude().p_1().rounded(px(8.)).bg(rgb(0x2c2c2c)).border_1().border_color(fluent::stroke()).shadow_lg()
                    .children(MODES.iter().enumerate().map(|(i, (m, l, g))| { let m = *m; fluent::nav_item(("modo", i), glyph(g, 16.), *l, m == mode).on_click(cx.listener(move |s, _, w, cx| { s.mode(m); w.focus(&s.focus, cx); cx.notify(); })) }))))
    }
}

fn main() { run_app("Calculadora", 340., 560., App::new); }

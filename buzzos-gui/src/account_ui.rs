//! Iniciar sesión o crear la cuenta de Buzzster: el mismo formulario en el instalador y en Configuración
use crate::{button, fluent::{self, glyph}, theme, Kind, SearchField};
use buzzster::{account, Error, Session};
use gpui::{div, prelude::*, px, rgb, AnyElement, Context, KeyDownEvent, SharedString, Window};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Login, Register, Recover,
    /// cuenta creada: enseñar el código de recuperación
    Code,
    /// el servidor pide confirmar el correo
    Verify,
    Done,
}

pub struct AccountForm {
    pub mode: Mode,
    /// sesión iniciada. La guarda quien usa el formulario
    pub session: Option<Session>,
    /// nombre de este equipo en la cuenta
    pub device: String,
    name: SearchField, email: SearchField, pw: SearchField, pw2: SearchField, code: SearchField,
    recovery: String, noted: bool, busy: bool,
    msg: Option<(bool, SharedString)>,
}

impl AccountForm {
    pub fn new(mode: Mode, cx: &mut Context<Self>) -> Self {
        let mut f = |p, secret| { let mut f = SearchField::new(p, cx); f.width = 340.; f.secret = secret; f };
        AccountForm { mode, session: None, device: account::device_name(), name: f("Tu nombre", false), email: f("correo@ejemplo.org", false), pw: f("Contraseña", true), pw2: f("Repite la contraseña", true),
            code: f("Código", false), recovery: String::new(), noted: false, busy: false, msg: None }
    }
    /// Cuenta que ya tiene sesión pero a falta de confirmar el correo
    pub fn verify(s: Session, cx: &mut Context<Self>) -> Self { let mut f = Self::new(Mode::Verify, cx); f.session = Some(s); f }
    fn fields(&mut self) -> Vec<&mut SearchField> {
        match self.mode {
            Mode::Login => vec![&mut self.email, &mut self.pw], Mode::Register => vec![&mut self.name, &mut self.email, &mut self.pw, &mut self.pw2],
            Mode::Recover => vec![&mut self.email, &mut self.code, &mut self.pw, &mut self.pw2], Mode::Verify => vec![&mut self.code], Mode::Code | Mode::Done => vec![],
        }
    }
    pub fn focus(&mut self, w: &mut Window, cx: &mut Context<Self>) { if let Some(h) = self.fields().into_iter().find(|f| f.text.is_empty()).map(|f| f.focus.clone()) { h.focus(w, cx); } }
    pub fn set(&mut self, m: Mode, w: &mut Window, cx: &mut Context<Self>) {
        self.mode = m; self.msg = None; self.code.text.clear(); if matches!(m, Mode::Code | Mode::Verify | Mode::Done) { self.pw.text.clear(); self.pw2.text.clear(); }
        self.code.placeholder = if m == Mode::Verify { "Código de 6 cifras" } else { "Código de recuperación" }; self.focus(w, cx); cx.notify();
    }
    fn after(&mut self, w: &mut Window, cx: &mut Context<Self>) { let v = self.session.as_ref().is_some_and(|s| s.verified); self.set(if v { Mode::Done } else { Mode::Verify }, w, cx); }

    pub fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return; }
        let fail = |s: &mut Self, t: &str, cx: &mut Context<Self>| { s.msg = Some((false, t.to_string().into())); cx.notify(); };
        let (mode, name, email, pw, code, dev, srv) = (self.mode, self.name.text.trim().to_string(), self.email.text.trim().to_string(), self.pw.text.clone(), self.code.text.trim().to_string(), self.device.clone(), account::server());
        match mode {
            Mode::Code => { if self.noted { self.after(w, cx); } return; }
            Mode::Done => return,
            Mode::Verify => if code.is_empty() { return fail(self, "Escribe el código que te hemos enviado por correo", cx); },
            _ => {
                if !email.contains('@') { return fail(self, "Escribe tu correo", cx); }
                if mode == Mode::Register && name.is_empty() { return fail(self, "Escribe tu nombre", cx); }
                if mode == Mode::Login && pw.is_empty() { return fail(self, "Escribe tu contraseña", cx); }
                if mode != Mode::Login { if pw != self.pw2.text { return fail(self, "Las contraseñas no coinciden", cx); } if let Err(e) = account::check_password(&pw) { return fail(self, e, cx); } }
            }
        }
        self.busy = true; self.msg = None; cx.notify(); let ses = self.session.clone();
        // la derivación de la clave y la red, fuera de la interfaz
        let job = cx.background_executor().spawn(async move {
            match mode {
                Mode::Login => Session::login(&srv, &email, &pw, &dev).map(|s| (s, String::new())),
                Mode::Register => Session::register(&srv, &email, &name, &pw, &dev),
                Mode::Recover => Session::recover(&srv, &email, &code, &pw, &dev).map(|s| (s, String::new())),
                _ => { let mut s = ses.ok_or(Error::Local("No hay sesión".into()))?; s.verify(&code)?; Ok((s, String::new())) }
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let r = job.await;
            let _ = this.update_in(cx, |t, w, cx| {
                t.busy = false;
                match r {
                    Ok((s, code)) => { t.session = Some(s); t.recovery = code; if mode == Mode::Register { t.set(Mode::Code, w, cx); } else { t.after(w, cx); } }
                    Err(e) => t.msg = Some((false, e.to_string().into())),
                }
                cx.notify();
            });
        }).detach();
    }
    fn resend(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.session.clone() else { return }; let job = cx.background_executor().spawn(async move { s.resend() });
        cx.spawn_in(w, async move |this, cx| { let r = job.await; let _ = this.update(cx, |t, cx| { t.msg = Some(match r { Ok(()) => (true, "Te lo hemos enviado otra vez".into()), Err(e) => (false, e.to_string().into()) }); cx.notify(); }); }).detach();
    }
    fn link(&self, id: &'static str, t: &'static str, m: Mode, cx: &mut Context<Self>) -> AnyElement {
        div().id(id).text_sm().text_color(theme::accent()).cursor_pointer().hover(|s| s.underline()).child(t).on_click(cx.listener(move |s, _, w, cx| if !s.busy { s.set(m, w, cx) })).into_any_element()
    }
}

impl Render for AccountForm {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |l: &'static str, f: &SearchField| div().flex().flex_col().gap_1().child(div().text_xs().text_color(fluent::text2()).child(l)).child(f.render(w));
        let busy = self.busy;
        let go = |t: &'static str, on: bool, cx: &mut Context<Self>| button("acc-go", if busy { "Un momento…" } else { t }, Kind::Primary).when(busy || !on, |d| d.opacity(0.5)).on_click(cx.listener(|s, _, w, cx| s.submit(w, cx)));
        let body = div().flex().flex_col().gap_3();
        let body = match self.mode {
            Mode::Login => body.child(row("Correo", &self.email)).child(row("Contraseña", &self.pw))
                .child(div().flex().items_center().gap_4().child(go("Iniciar sesión", true, cx)).child(self.link("acc-new", "Crear una cuenta", Mode::Register, cx)).child(self.link("acc-lost", "He olvidado la contraseña", Mode::Recover, cx))),
            Mode::Register => body.child(row("Nombre", &self.name)).child(row("Correo", &self.email)).child(row("Contraseña (10 caracteres o más)", &self.pw)).child(row("Repite la contraseña", &self.pw2))
                .child(div().flex().items_center().gap_4().child(go("Crear cuenta", true, cx)).child(self.link("acc-have", "Ya tengo una cuenta", Mode::Login, cx))),
            Mode::Recover => body.child(div().max_w(px(460.)).text_sm().text_color(fluent::text2()).child("Con el código de recuperación que guardaste al crear la cuenta puedes poner otra contraseña sin perder nada."))
                .child(row("Correo", &self.email)).child(row("Código de recuperación", &self.code)).child(row("Contraseña nueva", &self.pw)).child(row("Repite la contraseña", &self.pw2))
                .child(div().flex().items_center().gap_4().child(go("Cambiar la contraseña", true, cx)).child(self.link("acc-back", "Volver", Mode::Login, cx))),
            Mode::Code => {
                let c = self.recovery.clone(); let noted = self.noted;
                body.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Guarda tu código de recuperación"))
                    .child(div().max_w(px(460.)).text_sm().text_color(fluent::text2()).child("Es la única forma de entrar si olvidas la contraseña: tus datos van cifrados y ni siquiera Buzzster puede abrirlos. Apúntalo en papel; no se volverá a mostrar."))
                    .child(div().p_3().rounded(px(4.)).bg(rgb(0x1c1c1c)).border_1().border_color(fluent::stroke()).font_family(theme::MONO).text_sm()
                        .children([&c[..c.len() / 2], &c[c.len() / 2..]].map(|l| div().child(l.trim_matches('-').to_string()))))
                    .child(div().flex().gap_3()
                        .child(button("acc-copy", "Copiar", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { cx.write_to_clipboard(gpui::ClipboardItem::new_string(c.clone())); s.msg = Some((true, "Copiado".into())); cx.notify(); }))))
                    .child(div().id("acc-noted").flex().items_center().gap_3().text_sm().cursor_pointer().child(fluent::checkbox(noted)).child("Lo he guardado en un lugar seguro")
                        .on_click(cx.listener(|s, _, _, cx| { s.noted = !s.noted; cx.notify(); })))
                    .child(div().flex().child(go("Continuar", noted, cx)))
            }
            Mode::Verify => {
                let e = self.session.as_ref().map(|s| s.email.clone()).unwrap_or_default();
                body.child(div().max_w(px(460.)).text_sm().child(format!("Hemos enviado un código de 6 cifras a {e}. Escríbelo para terminar."))).child(row("Código", &self.code))
                    .child(div().flex().items_center().gap_4().child(go("Confirmar", true, cx))
                        .child(div().id("acc-again").text_sm().text_color(theme::accent()).cursor_pointer().hover(|s| s.underline()).child("Enviarlo otra vez").on_click(cx.listener(|s, _, w, cx| s.resend(w, cx)))))
            }
            Mode::Done => {
                let s = self.session.as_ref(); let (n, e) = s.map(|s| (s.name.clone(), s.email.clone())).unwrap_or_default();
                body.child(div().flex().items_center().gap_4().child(fluent::avatar(48.)).child(div().flex().flex_col().child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(n)).child(div().text_sm().text_color(fluent::text2()).child(e)))
                    .child(glyph("check", 18.).text_color(theme::accent())))
            }
        };
        body.on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
            let k = &ev.keystroke; let Some(i) = s.fields().iter().position(|f| f.focus.is_focused(w)) else { return };
            match k.key.as_str() {
                "enter" => s.submit(w, cx),
                "tab" => { let f = s.fields(); let n = f.len(); let h = f[(i + if k.modifiers.shift { n - 1 } else { 1 }) % n].focus.clone(); drop(f); h.focus(w, cx); }
                _ => if !s.busy && s.fields()[i].key(ev) { s.msg = None; },
            }
            // que la ventana no lo tome también por suyo
            cx.stop_propagation(); cx.notify();
        })).when_some(self.msg.clone(), |d, (ok, t)| d.child(div().max_w(px(460.)).text_sm().text_color(if ok { theme::accent() } else { theme::danger() }).child(t)))
    }
}

//! Cuenta de Buzzster dentro de «Cuentas»
use super::*;
use buzz_apps::{account_ui::{AccountForm, Mode}, human};
use buzzster::{Device, Me, Session};
use gpui::Entity;

pub struct Account {
    pub session: Option<Session>, form: Option<Entity<AccountForm>>, me: Option<Me>, devices: Vec<Device>, asked: bool, ticks: u32,
    pub old: SearchField, pub new: SearchField, pub new2: SearchField, pub del: SearchField, busy: bool,
}
impl Account {
    pub fn new(cx: &mut Context<Settings>) -> Self {
        let mut f = |p| { let mut f = SearchField::new(p, cx); f.width = 260.; f.secret = true; f };
        Account { session: Session::load(), form: None, me: None, devices: vec![], asked: false, ticks: 0, old: f("contraseña actual"), new: f("contraseña nueva"), new2: f("repite la nueva"), del: f("contraseña"), busy: false }
    }
    pub fn fields(&mut self, open: &HashSet<&'static str>) -> Vec<&mut SearchField> {
        let mut v = vec![]; if self.session.is_none() { return v; }
        if open.contains("bz-pw") { v.push(&mut self.old); v.push(&mut self.new); v.push(&mut self.new2); } if open.contains("bz-del") { v.push(&mut self.del); } v
    }
}

impl Settings {
    fn bz_form(&mut self, f: Entity<AccountForm>, w: &mut Window, cx: &mut Context<Self>) {
        cx.observe(&f, |s, f, cx| {
            if f.read(cx).mode == Mode::Done { if let Some(ses) = f.read(cx).session.clone() {
                s.msg = Some(match ses.save() { Ok(()) => (true, "Has iniciado sesión en Buzzster".into()), Err(e) => (false, format!("No se ha podido guardar la sesión: {e}").into()) });
                s.bz.session = Some(ses); s.bz.form = None; s.bz.asked = false;
            } }
            cx.notify();
        }).detach();
        f.update(cx, |f, cx| f.focus(w, cx)); self.bz.form = Some(f); self.msg = None;
    }
    /// Hace algo con la cuenta en segundo plano y después lo aplica
    fn bz_do<T: Send + 'static>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(Session) -> buzzster::Result<T> + Send + 'static, done: impl FnOnce(&mut Self, T) + 'static) {
        let Some(s) = self.bz.session.clone() else { return }; if self.bz.busy { return; } self.bz.busy = true;
        let job = cx.background_executor().spawn(async move { f(s) });
        cx.spawn(async move |this, cx| { let r = job.await; let _ = this.update(cx, |s, cx| {
            s.bz.busy = false;
            match r {
                Ok(v) => done(s, v),
                // la sesión se cerró desde otro equipo
                Err(e) if e.expired() => { let _ = std::fs::remove_file(Session::path()); s.bz.session = None; s.bz.me = None; s.msg = Some((false, e.to_string().into())); }
                Err(e) => s.msg = Some((false, e.to_string().into())),
            }
            cx.notify();
        }); }).detach();
    }
    /// Espacio y equipos se piden otra vez cada 15 s mientras se mira la página
    pub fn bz_tick(&mut self) { self.bz.ticks += 1; if self.bz.ticks % 15 == 0 && !self.bz.busy { self.bz.asked = false; } }
    pub fn bz_enter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bz.del.focus.is_focused(w) { let p = std::mem::take(&mut self.bz.del.text); self.bz_do(cx, move |s| s.delete_account(&p), |s, _| { s.bz.session = None; s.bz.me = None; s.msg = Some((true, "La cuenta y todo lo que guardaba en el servidor se han borrado".into())); }); return; }
        if self.bz.new.text != self.bz.new2.text { self.msg = Some((false, "Las contraseñas no coinciden".into())); return; }
        let (o, n) = (self.bz.old.text.clone(), self.bz.new.text.clone());
        self.bz_do(cx, move |s| s.change_password(&o, &n), |s, _| { s.bz.old.text.clear(); s.bz.new.text.clear(); s.bz.new2.text.clear(); s.open.remove("bz-pw"); s.bz.asked = false; s.msg = Some((true, "Contraseña cambiada. Los demás equipos tendrán que iniciar sesión otra vez".into())); });
    }

    pub fn stats_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use buzzster::stats; let (i, on) = (stats::install(), stats::on());
        let t = if i.shop.is_empty() { "Una vez al día: un identificador del equipo y la versión de BuzzOS. Nada personal".to_string() } else { format!("Este equipo lo instaló {}, que cobra por él. Una vez al día se envían un identificador del equipo, la versión y la tienda. Nada personal", i.name) };
        div().flex().flex_col().gap_1().child(fluent::section("Estadísticas")).child(fluent::setting_row("performance", "Contar que este equipo usa BuzzOS", Some(t), div().id("bz-stats").cursor_pointer().child(fluent::toggle(on)).on_click(cx.listener(move |s, _, _, cx| { if let Err(e) = stats::set(!on) { s.msg = Some((false, e.to_string().into())); } cx.notify(); }))))
    }

    pub fn account_card(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let col = div().flex().flex_col().gap_1().child(fluent::section("Cuenta de Buzzster").mt_0());
        let Some(ses) = self.bz.session.clone() else {
            let code = self.bz.form.as_ref().is_some_and(|f| f.read(cx).mode == Mode::Code);
            return col.child(match &self.bz.form {
                Some(f) if code => fluent::card().p_4().child(f.clone()),
                Some(f) => fluent::card().p_4().gap_3().child(f.clone()).child(div().flex().child(button("bz-no", "Cancelar", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { s.bz.form = None; cx.notify(); })))),
                None => fluent::card().flex_row().items_center().gap_4().px_4().py_3().child(glyph("person", 20.).text_color(theme::accent()))
                    .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().child("Usa tu cuenta en todos tus equipos")).child(div().text_xs().text_color(fluent::text2()).child("Archivos, copias, contraseñas, notas y calendario, cifrados antes de salir de aquí. Es opcional.")))
                    .child(button("bz-in", "Iniciar sesión", Kind::Primary).on_click(cx.listener(|s, _, w, cx| { let f = cx.new(|cx| AccountForm::new(Mode::Login, cx)); s.bz_form(f, w, cx); cx.notify(); })))
                    .child(button("bz-new", "Crear cuenta", Kind::Normal).on_click(cx.listener(|s, _, w, cx| { let f = cx.new(|cx| AccountForm::new(Mode::Register, cx)); s.bz_form(f, w, cx); cx.notify(); }))),
            }).into_any_element();
        };
        if !self.bz.asked { self.bz.asked = true; self.bz_do(cx, |s| Ok((s.me()?, s.devices()?)), |s, (m, d)| { s.bz.me = Some(m); s.bz.devices = d; }); }
        let open = self.open.clone(); let me = self.bz.me.clone();
        let col = col.child(fluent::card().flex_row().items_center().gap_4().px_4().py_3().child(fluent::avatar(40.))
            .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(ses.name.clone())).child(div().text_xs().text_color(fluent::text2()).child(ses.email.clone())))
            .child(button("bz-out", "Cerrar sesión", Kind::Normal).on_click(cx.listener(|s, _, _, cx| {
                if let Some(x) = s.bz.session.take() { let _ = std::fs::remove_file(Session::path()); cx.background_executor().spawn(async move { x.logout() }).detach(); }
                s.bz.me = None; s.bz.devices.clear(); s.msg = Some((true, "Sesión cerrada. Tus archivos siguen en este equipo".into())); cx.notify();
            }))));
        if !ses.verified && me.as_ref().is_none_or(|m| !m.verified) {
            if self.bz.form.is_none() { let f = cx.new(|cx| AccountForm::verify(ses.clone(), cx)); self.bz_form(f, w, cx); }
            return col.child(fluent::card().p_4().children(self.bz.form.clone())).into_any_element();
        }
        let devs = self.bz.devices.clone(); let now = buzzster::store::now_ms() as i64 / 1000;
        col.when_some(me, |d, m| { let f = (m.used as f32 / m.quota.max(1) as f32).clamp(0., 1.);
                d.child(fluent::setting_row("storage", "Espacio en TwoDrive", Some(format!("{} de {} usados", human(m.used), human(m.quota))), div().w(px(180.)).h(px(6.)).rounded_full().bg(fluent::subtle_strong()).child(div().h_full().rounded_full().w(gpui::relative(f)).bg(if f > 0.9 { theme::danger() } else { theme::accent() })))) })
            .child({
                let st = buzzster::cloud::status(); let c = buzzster::conf(); let on = |k: &str, d: bool| c.get(k).map_or(d, |v| v == "1"); let (nube, copias, con) = (on("nube", true), on("copias", false), on("connect", false));
                let say = match st.state.as_str() { "al dia" => "Todo al día".to_string(), "trabajando" => format!("{} · quedan {}", st.detail, st.left), "sin conexion" => "Sin conexión. Se sincronizará cuando vuelva".into(), "error" | "aviso" => st.detail.clone(), _ => "Empezando…".into() };
                let sw = |k: &'static str, v: bool, cx: &mut Context<Self>| div().id(k).cursor_pointer().child(fluent::toggle(v)).on_click(cx.listener(move |s, _, _, cx| { if let Err(e) = buzzster::set_conf(k, if v { "0" } else { "1" }) { s.msg = Some((false, e.to_string().into())); } let _ = fs::write(buzzster::data_dir().join("ahora"), ""); cx.notify(); }));
                div().flex().flex_col().gap_1()
                    .child(fluent::setting_row("folder", "Carpeta «TwoDrive»", Some(format!("La misma en todos tus equipos. {say}")), sw("nube", nube, cx)))
                    .child(fluent::setting_row("update", "Copia de seguridad en la nube", Some(format!("Cada día: {}. Conserva un mes lo que borres", c.get("copias_carpetas").cloned().unwrap_or_else(|| "Documentos:Imágenes:Escritorio".into()).replace(':', ", "))), div().flex().items_center().gap_3()
                        .when(copias, |d| d.child(button("bz-rest", "Recuperar…", Kind::Normal).on_click(cx.listener(|s, _, _, cx| { let to = home().join("Recuperado de la nube"); let t2 = to.clone();
                            s.bz_do(cx, move |x| buzzster::cloud::Folder::backup(&x, home())?.restore("", false, &to), move |s, n| s.msg = Some((true, format!("{n} archivos recuperados en {}", t2.display()).into()))); s.msg = Some((true, "Recuperando la copia…".into())); cx.notify(); }))))
                        .child(sw("copias", copias, cx))))
                    .child(fluent::setting_row("link", "Permitir Buzz Connect", Some("Usar este equipo desde otro de tu cuenta, aunque esté en otra red. Necesita el escritorio remoto activado".into()), sw("connect", con, cx)))
                    .child(link(("bz-l", 0usize), "forward", "Enviar archivos a otro equipo o a un móvil", Some("Buzz Drop".into()), |_, _, _| { let _ = std::process::Command::new("buzz-drop").spawn(); }))
                    .child(link(("bz-l", 1usize), "computer", "Usar otro de tus equipos", Some("Buzz Connect".into()), |_, _, _| { let _ = std::process::Command::new("buzz-drop").arg("--connect").spawn(); }))
            })
            .child(expander(("bz", 1), "computer", "Equipos con tu sesión", Some(format!("{} equipos", devs.len())), open.contains("bz-dev"), cx.listener(|s, _, _, cx| { s.toggle("bz-dev"); s.bz.asked = false; cx.notify(); }),
                div().flex().flex_col().gap_2().children(devs.into_iter().enumerate().map(|(i, d)| { let (id, ago) = (d.id.clone(), (now - d.seen).max(0));
                    let when = if d.this { "Este equipo".to_string() } else if d.online { "Conectado ahora".into() } else if ago < 3600 { "Usado hace menos de una hora".into() } else if ago < 86400 { format!("Usado hace {} h", ago / 3600) } else { format!("Usado hace {} días", ago / 86400) };
                    div().flex().items_center().gap_3().child(glyph("computer", 16.)).child(div().flex_1().flex().flex_col().child(div().text_sm().child(d.name.clone())).child(div().text_xs().text_color(fluent::text2()).child(when)))
                        .when(!d.this, |r| r.child(button(SharedString::from(format!("bz-rm{i}")), "Cerrar su sesión", Kind::Normal).on_click(cx.listener(move |s, _, _, cx| { let id = id.clone(); s.bz_do(cx, move |x| x.remove_device(&id), |s, _| s.bz.asked = false); cx.notify(); }))))
                }))))
            .child(expander(("bz", 2), "lock", "Cambiar la contraseña", Some("Cierra la sesión en los demás equipos".into()), open.contains("bz-pw"), cx.listener(|s, _, w, cx| { s.toggle("bz-pw"); s.bz.old.focus.focus(w, cx); cx.notify(); }),
                div().flex().flex_col().gap_3().child(form_row("Contraseña actual", self.bz.old.render(w))).child(form_row("Contraseña nueva", self.bz.new.render(w))).child(form_row("Repite la nueva", self.bz.new2.render(w)))
                    .child(div().flex().justify_end().child(button("bz-pwgo", "Cambiar", Kind::Primary).on_click(cx.listener(|s, _, w, cx| { s.bz.old.focus.focus(w, cx); s.bz_enter(w, cx); cx.notify(); }))))))
            .child(expander(("bz", 3), "delete", "Borrar la cuenta", Some("Elimina del servidor la cuenta y todo lo que guarda".into()), open.contains("bz-del"), cx.listener(|s, _, w, cx| { s.toggle("bz-del"); s.bz.del.focus.focus(w, cx); cx.notify(); }),
                div().flex().flex_col().gap_3().child(div().text_sm().child("No se puede deshacer. Lo que tengas en este equipo no se toca.")).child(form_row("Contraseña", self.bz.del.render(w)))
                    .child(div().flex().justify_end().child(button("bz-delgo", "Borrar mi cuenta", Kind::Danger).on_click(cx.listener(|s, _, w, cx| { if s.bz.del.text.is_empty() { s.bz.del.focus.focus(w, cx); } else { s.bz.del.focus.focus(w, cx); s.bz_enter(w, cx); } cx.notify(); }))))))
            .into_any_element()
    }
}

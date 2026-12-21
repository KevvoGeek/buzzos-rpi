//! buzz-pass — Buzz Pass: contraseñas y códigos de 6 cifras, cifrados con una contraseña maestra que no sale de aquí.
//! El escritorio no guarda en Win+V lo que se copia en esta ventana y lo borra del portapapeles a los 30 segundos
use buzz_apps::{area::TextArea, button, fluent::{self, command, entry, glyph}, root, run_app, theme, user_dir, Kind, SearchField};
use buzzster::{store::now_ms, vault::{self, Entry, Vault}, Store};
use gpui::{div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, Pixels, Point, SharedString, Window};
use std::{path::PathBuf, time::{Duration, Instant, SystemTime}};

/// Sin tocarla, se cierra sola
const IDLE: u64 = 5 * 60;
const F: [&str; 5] = ["Nombre", "Usuario o correo", "Contraseña", "Página web", "Clave de los códigos de 6 cifras (opcional)"];
enum Kindof { Open, Create, Join, Change }
struct Edit { id: Option<String>, f: Vec<SearchField>, notes: Entity<TextArea>, show: bool, len: usize, signs: bool }
struct App {
    st: Store, vault: Option<Vault>, gate: Kindof, pw: Vec<SearchField>, busy: bool, err: Option<SharedString>, ok: Option<SharedString>, all: Vec<(String, Entry)>, other: usize, stamp: Option<SystemTime>,
    cur: Option<String>, show: bool, edit: Option<Edit>, find: SearchField, menu: Option<Point<Pixels>>, copied: Option<(&'static str, Instant)>, last: Instant, ask_del: bool, csv: Option<Vec<PathBuf>>, focus: FocusHandle,
}
impl Edit { fn set_show(&mut self, on: bool) { self.show = on; self.f[2].secret = !on; } }
type Cx<'a> = Context<'a, App>;

impl App {
    fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let mut find = SearchField::new("Buscar", cx); find.width = 256.;
        let mut a = App { st: Store::open("boveda"), vault: None, gate: Kindof::Open, pw: vec![], busy: false, err: None, ok: None, all: vec![], other: 0, stamp: None, cur: None, show: false, edit: None, find, menu: None, copied: None, last: Instant::now(), ask_del: false, csv: None, focus: cx.focus_handle() };
        a.lock(w, cx); let h = w.window_handle();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let Ok(Ok(())) = h.update(cx, |_, w, cx| this.update(cx, |a, cx| {
                if a.vault.is_some() && a.last.elapsed().as_secs() > IDLE { a.lock(w, cx); }
                // puede llegar la bóveda de otro equipo mientras se está creando esta
                if a.vault.is_none() && !a.busy && matches!(a.gate, Kindof::Create) && Vault::exists(&a.st).unwrap_or(false) { a.lock(w, cx); }
                if a.vault.as_ref().is_some_and(|v| v.stamp() != a.stamp) { a.load(); }
                if a.vault.is_some() { cx.notify(); }
            })) else { break };
        }).detach(); a
    }
    fn gate(&mut self, g: Kindof, w: &mut Window, cx: &mut Cx) {
        let l: &[&'static str] = match g { Kindof::Open | Kindof::Join => &["Contraseña maestra"], Kindof::Create => &["Contraseña maestra", "Repítela"], Kindof::Change => &["Contraseña maestra de ahora", "La nueva", "Repite la nueva"] };
        self.pw = l.iter().map(|p| { let mut f = SearchField::new(p, cx); f.secret = true; f.width = 320.; f }).collect(); self.gate = g; self.err = None; self.pw[0].focus.focus(w, cx); cx.notify();
    }
    fn lock(&mut self, w: &mut Window, cx: &mut Cx) {
        self.vault = None; self.all.clear(); self.cur = None; self.edit = None; self.menu = None; self.csv = None; self.ok = None; self.ask_del = false; self.show = false; self.find.text.clear();
        match Vault::exists(&self.st) { Ok(e) => self.gate(if e { Kindof::Open } else { Kindof::Create }, w, cx), Err(e) => { self.gate(Kindof::Open, w, cx); self.err = Some(e.to_string().into()); } }
    }
    fn load(&mut self) {
        let Some(v) = &self.vault else { return }; self.stamp = v.stamp();
        match v.list() { Ok((l, n)) => { self.all = l; self.other = n; } Err(e) => self.err = Some(e.to_string().into()) } if !self.all.iter().any(|x| Some(&x.0) == self.cur.as_ref()) { self.cur = None; }
    }
    /// Comprobar la contraseña tarda a propósito: fuera del hilo de la ventana
    fn enter(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy { return; } let p: Vec<String> = self.pw.iter().map(|f| f.text.clone()).collect(); self.err = None; cx.notify();
        let bad = match self.gate { Kindof::Create => vault::weak(&p[0]).or((p[0] != p[1]).then_some("Las dos contraseñas no son iguales")), Kindof::Change => vault::weak(&p[1]).or((p[1] != p[2]).then_some("Las dos contraseñas nuevas no son iguales")), _ => p[0].is_empty().then_some("Escribe la contraseña") };
        if let Some(e) = bad { self.err = Some(e.into()); return; }
        self.busy = true; let st = self.st.clone(); let v = self.vault.take(); let g = std::mem::replace(&mut self.gate, Kindof::Open); let h = w.window_handle();
        let j = cx.background_executor().spawn(async move { match (&g, v) {
            (Kindof::Create, _) => (Vault::create(st, &p[0]).map(|v| (v, None)), None, g),
            (Kindof::Join, Some(mut v)) => match v.add(&p[0]) { Ok(0) => (Err(buzzster::Error::Local("Esa contraseña no abre la otra bóveda".into())), Some(v), g), Ok(_) => (Ok((v, Some("Las dos bóvedas ya son una. Se abre con tu contraseña de siempre"))), None, g), Err(e) => (Err(e), Some(v), g) },
            (Kindof::Change, Some(v)) => match v.change(&p[0], &p[1]) { Ok(()) => (Ok((v, Some("Contraseña maestra cambiada"))), None, g), Err(e) => (Err(e), Some(v), g) },
            _ => (Vault::open(st, &p[0]).map(|v| (v, None)), None, g),
        } });
        cx.spawn(async move |this, cx| { let (r, back, g) = j.await; let _ = h.update(cx, |_, w, cx| this.update(cx, |a, cx| { a.busy = false; a.last = Instant::now(); match r {
            Ok((v, m)) => { a.vault = Some(v); a.pw.clear(); a.gate = Kindof::Open; a.ok = m.map(Into::into); a.load(); a.find.focus.focus(w, cx); }
            Err(e) => { a.vault = back; a.gate(g, w, cx); a.err = Some(e.to_string().into()); }
        } cx.notify(); })); }).detach();
    }
    fn start(&mut self, id: Option<String>, w: &mut Window, cx: &mut Cx) {
        let e = id.as_ref().and_then(|i| self.all.iter().find(|x| x.0 == *i)).map(|x| x.1.clone()).unwrap_or_else(|| Entry { clave: vault::generate(20, true), ..Default::default() });
        let f: Vec<_> = F.iter().zip([&e.nombre, &e.usuario, &e.clave, &e.web, &e.totp]).map(|(p, t)| { let mut f = SearchField::new(p, cx); f.text = t.clone(); f.width = 330.; f.secret = id.is_some() && *p == F[2]; f }).collect();
        f[0].focus.focus(w, cx); let notes = cx.new(|cx| TextArea::new(&e.notas, "Notas", cx)); self.edit = Some(Edit { show: id.is_none(), id, f, notes, len: 20, signs: true }); self.err = None; self.ok = None; cx.notify();
    }
    fn save(&mut self, cx: &mut Cx) {
        let (Some(v), Some(e)) = (&self.vault, &self.edit) else { return }; let t = |i: usize| e.f[i].text.trim().to_string();
        let n = Entry { nombre: t(0), usuario: t(1), clave: e.f[2].text.clone(), web: t(3), totp: t(4), notas: e.notes.read(cx).text() };
        if n.nombre.is_empty() { self.err = Some("Ponle un nombre".into()); } else if !n.totp.is_empty() && vault::totp(&n.totp, 0).is_none() { self.err = Some("La clave de los códigos de 6 cifras no es válida".into()); }
        else { let id = e.id.clone().unwrap_or_else(buzzster::crypto::new_id); match v.put(&id, &n) { Ok(()) => { self.edit = None; self.err = None; self.show = false; self.load(); self.cur = Some(id); } Err(e) => self.err = Some(e.to_string().into()) } }
        cx.notify();
    }
    fn copy(&mut self, what: &'static str, t: String, cx: &mut Cx) { cx.write_to_clipboard(ClipboardItem::new_string(t)); self.copied = Some((what, Instant::now())); cx.notify(); }
    fn act(&mut self, k: &str, w: &mut Window, cx: &mut Cx) {
        match k { "lock" => self.lock(w, cx), "change" => self.gate(Kindof::Change, w, cx), "import" => {
            let mut v: Vec<PathBuf> = ["DOWNLOAD", "DOCUMENTS", "DESKTOP"].iter().flat_map(|d| std::fs::read_dir(user_dir(d)).into_iter().flatten().flatten().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) && p.metadata().is_ok_and(|m| m.len() < 32 << 20)).collect(); v.sort(); v.dedup(); self.csv = Some(v); self.edit = None; } _ => {} } cx.notify();
    }
    fn import(&mut self, p: PathBuf, cx: &mut Cx) {
        let r = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| vault::import(&t).map_err(String::from)); let Some(v) = &self.vault else { return };
        match r { Ok(l) => { let (mut n, mut same) = (0, 0); for e in l { if self.all.iter().any(|x| x.1 == e) { same += 1; continue; } if let Err(e) = v.put(&buzzster::crypto::new_id(), &e) { self.err = Some(e.to_string().into()); break; } n += 1; }
            self.csv = None; self.ok = Some(format!("{n} contraseñas importadas{}. Elimina ahora {}: las tiene a la vista, sin cifrar", if same > 0 { format!(" ({same} ya estaban)") } else { String::new() }, p.display()).into()); self.load(); } Err(e) => self.err = Some(format!("{}: {e}", p.display()).into()) }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        self.last = Instant::now(); let k = &e.keystroke; let gate = self.vault.is_none() || !self.pw.is_empty();
        if k.modifiers.control { match k.key.as_str() { "n" if !gate => self.start(None, w, cx), "f" if !gate => { self.find.focus.focus(w, cx); self.find.select_all(); } "l" if !gate => self.lock(w, cx), "s" if self.edit.is_some() => self.save(cx), _ => {} } return; }
        let f = if gate { &mut self.pw } else if let Some(e) = &mut self.edit { &mut e.f } else { if k.key == "escape" && self.csv.take().is_some() { return; } if self.find.focus.is_focused(w) { self.find.key(e); } return };
        let i = f.iter().position(|f| f.focus.is_focused(w));
        match (k.key.as_str(), i) { ("tab", i) => { let n = f.len(); let i = i.map_or(0, |i| if k.modifiers.shift { (i + n - 1) % n } else { (i + 1) % n }); f[i].focus.focus(w, cx); f[i].select_all(); }
            ("enter", Some(i)) if gate && i + 1 < f.len() => f[i + 1].focus.focus(w, cx), ("enter", Some(_)) if gate => self.enter(w, cx), ("enter", Some(_)) => self.save(cx),
            ("escape", _) if gate && self.vault.is_some() => { self.pw.clear(); self.err = None; } ("escape", _) if !gate => { self.edit = None; self.err = None; } (_, Some(i)) => { f[i].key(e); } _ => {} }
    }
    fn gate_view(&self, w: &Window, cx: &mut Cx) -> AnyElement {
        let (t, d, b) = match self.gate { Kindof::Open => ("Buzz Pass está bloqueado", "Escribe tu contraseña maestra.", "Abrir"), Kindof::Create => ("Crea tu contraseña maestra", "Con ella se abren todas las demás. No la sabe nadie más y no se puede recuperar: si la olvidas, se pierde lo guardado. Que no sea la de tu cuenta de Buzzster.", "Crear"),
            Kindof::Join => ("Unir la otra bóveda", "La creó otro de tus equipos. Escribe la contraseña maestra que le pusiste allí.", "Unir"), Kindof::Change => ("Cambiar la contraseña maestra", "Sirve para todos tus equipos en cuanto se sincronicen.", "Cambiar") };
        div().flex_1().flex().flex_col().items_center().justify_center().child(div().w(px(320.)).flex().flex_col().gap_3().child(glyph("key", 40.).text_color(theme::accent())).child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t)).child(div().text_sm().text_color(fluent::text2()).child(d))
            .children(self.pw.iter().map(|f| f.render(w))).when_some(self.err.clone(), |d, e| d.child(div().text_sm().text_color(theme::danger()).child(e)))
            .child(div().flex().gap_2().child(button("go", if self.busy { "Un momento…" } else { b }, Kind::Primary).on_click(cx.listener(|a, _, w, cx| a.enter(w, cx)))).when(self.vault.is_some(), |d| d.child(button("no", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.pw.clear(); a.err = None; cx.notify(); })))))).into_any_element()
    }
    fn edit_view(&self, e: &Edit, w: &Window, cx: &mut Cx) -> AnyElement {
        let label = |t: &'static str| div().text_xs().text_color(fluent::text2()).child(t);
        div().flex().flex_col().gap_3().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(if e.id.is_some() { "Editar" } else { "Contraseña nueva" }))
            .children(e.f.iter().enumerate().map(|(i, f)| div().flex().flex_col().gap_1().child(label(F[i])).child(if i != 2 { f.render(w) } else {
                div().flex().flex_col().gap_2().child(div().flex().items_center().gap_1().child(f.render(w)).child(command("see", "eye", None).on_click(cx.listener(|a, _, _, cx| { if let Some(e) = &mut a.edit { e.set_show(!e.show); } cx.notify(); }))))
                    .child(div().flex().items_center().gap_2().text_sm().child(command("gen", "shuffle", Some("Generar")).on_click(cx.listener(|a, _, _, cx| { if let Some(e) = &mut a.edit { e.f[2].text = vault::generate(e.len, e.signs); e.set_show(true); } cx.notify(); })))
                        .children([12usize, 16, 20, 32].map(|n| div().id(("len", n)).px_2().py_1().rounded(px(4.)).cursor_pointer().when(e.len == n, |d| d.bg(fluent::subtle_strong())).child(n.to_string()).on_click(cx.listener(move |a, _, _, cx| { if let Some(e) = &mut a.edit { e.len = n; e.f[2].text = vault::generate(n, e.signs); e.set_show(true); } cx.notify(); }))))
                        .child(div().id("signs").flex().items_center().gap_2().cursor_pointer().child(fluent::checkbox(e.signs)).child("Signos").on_click(cx.listener(|a, _, _, cx| { if let Some(e) = &mut a.edit { e.signs = !e.signs; e.f[2].text = vault::generate(e.len, e.signs); e.set_show(true); } cx.notify(); }))))
            })))
            .child(label("Notas")).child(buzz_apps::area::framed(&e.notes, 90., w, cx)).when_some(self.err.clone(), |d, e| d.child(div().text_sm().text_color(theme::danger()).child(e)))
            .child(div().flex().gap_2().child(button("save", "Guardar", Kind::Primary).on_click(cx.listener(|a, _, _, cx| a.save(cx)))).child(button("cancel", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.edit = None; a.err = None; cx.notify(); }))))
            .into_any_element()
    }
    fn detail(&self, id: &str, e: &Entry, cx: &mut Cx) -> AnyElement {
        let was = |k: &str| self.copied.is_some_and(|c| c.0 == k && c.1.elapsed().as_secs() < 2);
        let row = |k: &'static str, shown: String, val: String, mono: bool, extra: Option<AnyElement>, cx: &mut Cx| div().flex().items_center().gap_2().px_4().py_2().rounded(px(6.)).bg(fluent::card_bg()).child(div().flex_1().min_w_0().child(div().text_xs().text_color(fluent::text2()).child(k)).child(div().truncate().when(mono, |d| d.font_family(theme::MONO)).child(shown))).children(extra)
            .child(command(SharedString::from(format!("c-{k}")), if was(k) { "check" } else { "copy" }, None).on_click(cx.listener(move |a, _, _, cx| a.copy(k, val.clone(), cx))));
        let eye = command("show", "eye", None).on_click(cx.listener(|a, _, _, cx| { a.show = !a.show; cx.notify(); })).into_any_element(); let (i1, web) = (id.to_string(), e.web.clone()); let url = web.starts_with("https://") || web.starts_with("http://");
        div().flex().flex_col().gap_2().child(div().flex().items_center().gap_1().pb_2().child(div().flex_1().min_w_0().truncate().text_xl().font_weight(FontWeight::SEMIBOLD).child(e.nombre.clone())).child(command("ed", "rename", Some("Editar")).on_click(cx.listener(move |a, _, w, cx| a.start(Some(i1.clone()), w, cx)))).child(command("rm", "delete", None).on_click(cx.listener(|a, _, _, cx| { a.ask_del = true; cx.notify(); }))))
            .when(self.ask_del, |d| d.child(div().flex().items_center().gap_2().p_3().rounded(px(6.)).bg(fluent::card_bg()).child(div().flex_1().text_sm().child("¿Eliminar esta contraseña? No va a la papelera.")).child(button("del", "Eliminar", Kind::Primary).on_click(cx.listener(|a, _, _, cx| { if let (Some(v), Some(i)) = (&a.vault, a.cur.clone()) { if let Err(e) = v.remove(&i) { a.err = Some(e.to_string().into()); } } a.ask_del = false; a.load(); cx.notify(); }))).child(button("keep", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, _, cx| { a.ask_del = false; cx.notify(); })))))
            .when(!e.usuario.is_empty(), |d| d.child(row("Usuario", e.usuario.clone(), e.usuario.clone(), false, None, cx)))
            .child(row("Contraseña", if self.show { e.clave.clone() } else { "••••••••••••".into() }, e.clave.clone(), true, Some(eye), cx))
            .when_some(vault::totp(&e.totp, now_ms() / 1000), |d, (c, left)| d.child(row("Código", format!("{} {}", &c[..3], &c[3..]), c.clone(), true, Some(div().text_sm().text_color(fluent::text2()).child(format!("{left} s")).into_any_element()), cx)))
            .when(!web.is_empty(), |d| { let open = url.then(|| { let w = web.clone(); command("open", "globe", None).on_click(move |_, _, _| { let _ = std::process::Command::new("xdg-open").arg(&w).spawn(); }).into_any_element() }); d.child(row("Página web", web.clone(), web, false, open, cx)) })
            .when(!e.notas.is_empty(), |d| d.child(div().px_4().py_2().rounded(px(6.)).bg(fluent::card_bg()).child(div().text_xs().text_color(fluent::text2()).child("Notas")).children(e.notas.lines().map(|l| div().text_sm().min_h(px(18.)).child(l.to_string())))))
            .when(self.copied.is_some_and(|c| c.1.elapsed().as_secs() < 4), |d| d.child(div().text_xs().text_color(fluent::text2()).child("Copiado. Se borrará del portapapeles en 30 segundos."))).into_any_element()
    }
}

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        // al quitar un campo que tenía el teclado, los atajos dejarían de llegar
        if !self.pw.iter().chain(self.edit.iter().flat_map(|e| e.f.iter())).chain([&self.find]).any(|f| f.focus.is_focused(w)) && !self.edit.as_ref().is_some_and(|e| e.notes.read(cx).focus.is_focused(w)) {
            if !self.pw.is_empty() { self.pw[0].focus.focus(w, cx); } else if let Some(e) = &self.edit { e.f[0].focus.focus(w, cx); } else { self.find.focus.focus(w, cx); }
        }
        let base = root().relative().track_focus(&self.focus).on_key_down(cx.listener(|a, e: &KeyDownEvent, w, cx| { a.key(e, w, cx); cx.notify(); })).on_mouse_move(cx.listener(|a, _, _, _| a.last = Instant::now()));
        if self.vault.is_none() || !self.pw.is_empty() { return base.child(self.gate_view(w, cx)); }
        let q = self.find.text.to_lowercase(); let l: Vec<_> = self.all.iter().filter(|x| q.is_empty() || [&x.1.nombre, &x.1.usuario, &x.1.web].iter().any(|t| t.to_lowercase().contains(&q))).map(|(id, e)| { let i = id.clone();
            div().id(SharedString::from(id.clone())).flex_none().px_3().py_2().rounded(px(6.)).cursor_pointer().bg(if self.cur.as_ref() == Some(id) { fluent::subtle_strong() } else { gpui::rgba(0) }).hover(|s| s.bg(fluent::subtle())).child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(e.nombre.clone())).child(div().truncate().text_xs().text_color(fluent::text2()).child(e.usuario.clone()))
                .on_click(cx.listener(move |a, _, _, cx| { a.cur = Some(i.clone()); a.edit = None; a.show = false; a.ask_del = false; a.csv = None; a.err = None; cx.notify(); })) }).collect();
        let none = l.is_empty();
        let right = if let Some(e) = &self.edit { self.edit_view(e, w, cx) } else if let Some(v) = self.csv.clone() {
            div().flex().flex_col().gap_3().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Importar contraseñas")).child(div().text_sm().text_color(fluent::text2()).child("En tu navegador o en tu gestor de contraseñas, expórtalas en un archivo CSV y guárdalo en Descargas. Sirve el de Chrome, Brave, Edge, Firefox, Bitwarden y KeePassXC."))
                .when(v.is_empty(), |d| d.child(div().text_sm().child("No hay ningún archivo CSV en Descargas, Documentos ni Escritorio."))).children(v.into_iter().enumerate().map(|(i, p)| { let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned(); fluent::nav_item(("csv", i), glyph("document", 16.), n, false).on_click(cx.listener(move |a, _, _, cx| a.import(p.clone(), cx))) })).child(div().flex().child(button("again", "Buscar otra vez", Kind::Normal).on_click(cx.listener(|a, _, w, cx| a.act("import", w, cx))))).into_any_element()
        } else if let Some((id, e)) = self.cur.as_ref().and_then(|c| self.all.iter().find(|x| x.0 == *c)) { self.detail(id, e, cx) } else { div().text_sm().text_color(fluent::text2()).child(if self.all.is_empty() { "Aún no hay nada guardado. Añade una contraseña o importa las del navegador." } else { "Elige una contraseña de la lista." }).into_any_element() };
        base.child(div().flex().items_center().gap_2().px_4().py_3().child(fluent::search_box(&self.find, w)).child(div().flex_1()).child(command("add", "plus", Some("Nueva")).on_click(cx.listener(|a, _, w, cx| a.start(None, w, cx)))).child(command("lock", "lock", Some("Bloquear")).on_click(cx.listener(|a, _, w, cx| a.lock(w, cx)))).child(command("more", "more", None).on_click(cx.listener(|a, e: &gpui::ClickEvent, _, cx| { a.menu = Some(e.position()); cx.notify(); }))))
            .when_some(self.ok.clone(), |d, t| d.child(div().px_4().pb_2().child(fluent::info_bar(fluent::Severity::Success, t)))).when_some(self.err.clone().filter(|_| self.edit.is_none()), |d, t| d.child(div().px_4().pb_2().child(fluent::info_bar(fluent::Severity::Error, t))))
            .when(self.other > 0, |d| d.child(div().px_4().pb_2().flex().items_center().gap_2().child(div().flex_1().child(fluent::info_bar(fluent::Severity::Info, format!("Hay {} contraseñas de una bóveda que creó otro equipo", self.other)))).child(button("join", "Unir", Kind::Normal).on_click(cx.listener(|a, _, w, cx| a.gate(Kindof::Join, w, cx))))))
            .child(div().flex_1().min_h_0().flex().child(div().id("l").w(px(288.)).flex_none().h_full().overflow_y_scroll().px_4().pb_3().flex().flex_col().gap_1().children(l).when(none && !self.all.is_empty(), |d| d.child(div().p_3().text_sm().text_color(fluent::text2()).child("Nada coincide"))))
                .child(div().id("r").flex_1().min_w_0().h_full().overflow_y_scroll().px_5().pb_5().border_l_1().border_color(fluent::stroke()).child(right)))
            .when_some(self.menu, |d, p| { let (a, b) = (cx.weak_entity(), cx.weak_entity()); d.child(fluent::context_menu(p, vec![entry("import", "download", "Importar de un CSV…"), entry("change", "key", "Cambiar la contraseña maestra…"), entry("lock", "lock", "Bloquear").shortcut("Ctrl+L").sep()], move |k, w, cx| { let _ = a.update(cx, |a, cx| a.act(k, w, cx)); }, move |_, cx| { let _ = b.update(cx, |a, cx| { a.menu = None; cx.notify(); }); })) })
    }
}
fn main() {
    // ni volcados de memoria ni otro programa del mismo usuario mirando dentro
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0); }
    run_app("Buzz Pass", 860., 690., App::new);
}

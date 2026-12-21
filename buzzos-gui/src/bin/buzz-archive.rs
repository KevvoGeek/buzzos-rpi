//! buzz-archive — gestor de archivos comprimidos de BuzzOS
//! uso: buzz-archive [ARCHIVO] · --extract ARCHIVO (panel «Extraer todo») · --create ARCHIVO… (comprimir)
use buzz_apps::{archive::{self, Error, Format, Item, Progress, Summary}, button, fluent::{self, glyph}, human, icons, meter, root, run_app, theme, Kind, SearchField};
use gpui::{div, prelude::*, px, uniform_list, Context, KeyDownEvent, SharedString, Window};
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Duration;

#[derive(Clone, PartialEq)]
enum Job { List, Extract { only: Vec<String>, open: bool }, Test, Create }
#[derive(Clone, Copy, PartialEq)]
enum Panel { None, Extract, Create, Password }
/// Fila de la carpeta actual del archivo
#[derive(Clone)]
struct Row { name: String, path: String, dir: bool, size: u64, mtime: i64, encrypted: bool }

struct Archiver {
    file: Option<PathBuf>,
    items: Vec<Item>,
    /// carpeta que se está viendo dentro del archivo («» = raíz)
    dir: String,
    selected: Option<String>,
    filter: SearchField,
    dest: SearchField,
    name: SearchField,
    pass: SearchField,
    /// contraseña aceptada para el archivo abierto
    password: Option<String>,
    panel: Panel,
    /// lo que se repite tras escribir la contraseña
    retry: Option<Job>,
    /// el campo de contraseña tiene que recibir el foco en el próximo dibujo
    focus_pass: bool,
    only: Vec<String>,
    inputs: Vec<PathBuf>,
    format: Format,
    format_menu: bool,
    job: Option<(Job, Arc<Progress>)>,
    msg: Option<(fluent::Severity, SharedString)>,
    /// carpeta recién extraída o archivo recién creado (para abrirlo)
    result: Option<PathBuf>,
    recent: Vec<PathBuf>,
    menu: Option<(gpui::Point<gpui::Pixels>, String)>,
}

fn find_recent() -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = ["DOWNLOAD", "DESKTOP", "DOCUMENTS"].iter().map(|k| buzz_apps::user_dir(k))
        .filter_map(|d| std::fs::read_dir(d).ok()).flat_map(|r| r.flatten())
        .filter(|e| archive::is_archive(&e.file_name().to_string_lossy()) && e.path().is_file())
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0)); v.truncate(30);
    v.into_iter().map(|x| x.1).collect()
}

fn date(t: i64) -> String {
    if t <= 0 { return String::new(); }
    let z = t / 86400 + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:02}/{m:02}/{} {:02}:{:02}", doy - (153 * mp + 2) / 5 + 1, yoe + era * 400 + (m <= 2) as i64, t % 86400 / 3600, t % 3600 / 60)
}

fn file_name(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }
/// ~/ al principio de una ruta escrita a mano
fn expand(s: &str) -> PathBuf {
    match s.trim().strip_prefix("~/") { Some(r) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(r), None => PathBuf::from(s.trim()) }
}

impl Archiver {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |p: &'static str, width: f32, cx: &mut Context<Self>| { let mut f = SearchField::new(p, cx); f.width = width; f };
        let mut pass = field("Contraseña", 320., cx); pass.secret = true;
        let mut a = Archiver { file: None, items: vec![], dir: String::new(), selected: None, filter: field("Buscar en el archivo", 240., cx), dest: field("Carpeta de destino", 560., cx),
            name: field("Nombre", 360., cx), pass, password: None, panel: Panel::None, retry: None, focus_pass: false, only: vec![], inputs: vec![], format: Format::Zip, format_menu: false,
            job: None, msg: None, result: None, recent: find_recent(), menu: None };
        a.filter.focus.focus(w, cx);
        let args: Vec<String> = std::env::args().skip(1).collect();
        let abs = |s: &String| std::path::absolute(s).unwrap_or_else(|_| s.into());
        match args.first().map(String::as_str) {
            Some("--create") if args.len() > 1 => { a.inputs = args[1..].iter().map(abs).collect(); a.show_create(w, cx); }
            Some("--extract") if args.len() > 1 => { a.open(abs(&args[1]), cx); a.show_extract(vec![], w, cx); }
            Some(f) if !f.starts_with("--") => a.open(abs(&args[0]), cx),
            _ => {}
        }
        a
    }

    fn open(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        self.file = Some(p); self.items.clear(); self.dir.clear(); self.selected = None; self.password = None; self.msg = None; self.result = None; self.panel = Panel::None;
        self.run(Job::List, cx);
    }

    fn show_extract(&mut self, only: Vec<String>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.file else { return };
        // una carpeta con el nombre del archivo, al lado (como «Extraer todo» de Windows)
        self.dest.text = archive::free_path(&f.with_file_name(archive::stem(&file_name(f)))).display().to_string();
        self.only = only; self.panel = Panel::Extract; self.result = None; self.msg = None; self.dest.focus.focus(w, cx);
    }

    fn show_create(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let n = match &self.inputs[..] { [one] => { let n = file_name(one); if one.is_dir() { n } else { n.rsplit_once('.').filter(|(a, _)| !a.is_empty()).map(|(a, _)| a.to_string()).unwrap_or(n) } }, _ => "Archivo".into() };
        self.name.text = n; self.pass.text.clear(); self.panel = Panel::Create; self.msg = None; self.result = None; self.name.focus.focus(w, cx);
    }

    fn out_path(&self) -> PathBuf {
        let dir = self.inputs.first().and_then(|p| p.parent()).unwrap_or(Path::new("/")).to_path_buf();
        archive::free_path(&dir.join(format!("{}.{}", self.name.text.trim(), self.format.ext())))
    }

    fn run(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.job.is_some() { return; }
        let pr = Arc::new(Progress::default());
        self.job = Some((job.clone(), pr.clone()));
        if job != Job::List { self.msg = None; }
        let (file, pass, only_dest) = (self.file.clone().unwrap_or_default(), self.password.clone(), expand(&self.dest.text));
        let (inputs, fmt, out) = (self.inputs.clone(), self.format, self.out_path());
        let new_pass = (!self.pass.text.is_empty() && fmt == Format::Zip).then(|| self.pass.text.clone());
        // abrir un elemento suelto: se extrae en una carpeta temporal privada
        let dest = if let Job::Extract { open: true, .. } = &job {
            let base = std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            base.join(format!("buzz-archive-{}", std::process::id()))
        } else { only_dest };
        enum Done { Items(Vec<Item>), Sum(Summary) }
        // refresco de la barra de progreso
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            match this.update(cx, |a, cx| { cx.notify(); a.job.is_some() }) { Ok(true) => {}, _ => break }
        }).detach();
        cx.spawn(async move |this, cx| {
            let (j, d, o) = (job.clone(), dest.clone(), out.clone());
            let res = cx.background_executor().spawn(async move {
                let p = pass.as_deref();
                match &j {
                    Job::List => archive::list(&file, p).map(Done::Items),
                    Job::Extract { only, .. } => archive::extract(&file, &d, only, p, &pr).map(Done::Sum),
                    Job::Test => archive::test(&file, p, &pr).map(Done::Sum),
                    Job::Create => archive::create(&o, &inputs, fmt, new_pass.as_deref(), &pr).map(Done::Sum),
                }
            }).await;
            let _ = this.update(cx, |a, cx| { a.job = None;
                let res = res.map(|d| match d { Done::Items(i) => { a.items = i; Summary::default() }, Done::Sum(s) => s });
                a.finished(job, res, dest, out); cx.notify(); });
        }).detach();
    }

    fn finished(&mut self, job: Job, res: Result<Summary, Error>, dest: PathBuf, out: PathBuf) {
        use fluent::Severity as S;
        let new_dir = matches!(job, Job::Extract { open: false, .. });
        match res {
            Err(e @ (Error::Password | Error::WrongPassword)) => {
                if e == Error::WrongPassword { self.msg = Some((S::Error, e.to_string().into())); }
                self.password = None; self.pass.text.clear(); self.retry = Some(job); self.panel = Panel::Password; self.focus_pass = true;
                // la carpeta que se creó para nada no se deja atrás (remove_dir solo borra carpetas vacías)
                if new_dir { let _ = std::fs::remove_dir(&dest); }
            }
            Err(Error::Cancelled) => self.msg = Some((S::Info, "Operación cancelada".into())),
            Err(e) => self.msg = Some((S::Error, e.to_string().into())),
            Ok(s) => match job {
                Job::List => {}
                Job::Test => self.msg = Some((S::Success, format!("Sin errores: {} elementos, {}", s.files, human(s.bytes)).into())),
                Job::Create => {
                    let ob = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                    self.msg = Some((S::Success, format!("Creado «{}»: {} archivos, de {} a {}", file_name(&out), s.files, human(s.bytes), human(ob)).into()));
                    self.panel = Panel::None; self.pass.text.clear(); self.result = Some(out);
                }
                Job::Extract { only, open: true } => {
                    if let Some(p) = only.first() { let _ = std::process::Command::new("xdg-open").arg(dest.join(p)).spawn(); }
                }
                Job::Extract { .. } => {
                    let mut t = format!("{} archivos extraídos ({})", s.files, human(s.bytes));
                    if s.renamed > 0 { t += &format!(" · {} con otro nombre porque ya existían", s.renamed); }
                    if s.skipped > 0 { t += &format!(" · {} omitidos por seguridad (apuntaban fuera de la carpeta o no son archivos normales)", s.skipped); }
                    self.msg = Some((S::Success, t.into())); self.panel = Panel::None; self.result = Some(dest);
                }
            },
        }
    }

    fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.panel {
            Panel::Extract => {
                let d = expand(&self.dest.text);
                if !d.is_absolute() { self.msg = Some((fluent::Severity::Error, "Escribe la ruta completa de la carpeta (por ejemplo ~/Documentos/fotos)".into())); return; }
                self.run(Job::Extract { only: self.only.clone(), open: false }, cx);
            }
            Panel::Create => {
                let n = self.name.text.trim();
                if n.is_empty() || n.contains('/') { self.msg = Some((fluent::Severity::Error, "Escribe un nombre sin «/»".into())); return; }
                self.run(Job::Create, cx);
            }
            Panel::Password => {
                if self.pass.text.is_empty() { return; }
                self.password = Some(std::mem::take(&mut self.pass.text)); self.msg = None;
                let job = self.retry.take().unwrap_or(Job::Test);
                self.panel = if matches!(job, Job::Extract { open: false, .. }) { Panel::Extract } else { Panel::None };
                self.filter.focus.focus(w, cx);
                self.run(job, cx);
            }
            Panel::None => {}
        }
    }

    /// Contenido de la carpeta actual (o resultados de la búsqueda en todo el archivo)
    fn rows(&self) -> Vec<Row> {
        let q = self.filter.text.to_lowercase();
        let mut map: std::collections::BTreeMap<(bool, String), Row> = Default::default();
        let pre = if self.dir.is_empty() { String::new() } else { format!("{}/", self.dir) };
        for i in &self.items {
            if !q.is_empty() {
                let n = i.path.rsplit('/').next().unwrap_or(&i.path);
                if n.to_lowercase().contains(&q) { map.insert((!i.dir, i.path.to_lowercase()), Row { name: i.path.clone(), path: i.path.clone(), dir: i.dir, size: i.size, mtime: i.mtime, encrypted: i.encrypted }); }
                continue;
            }
            let Some(rest) = i.path.strip_prefix(&pre) else { continue };
            if rest.is_empty() { continue; }
            let (first, deeper) = match rest.split_once('/') { Some((a, _)) => (a, true), None => (rest, false) };
            let dir = deeper || i.dir;
            let r = map.entry((!dir, first.to_lowercase())).or_insert_with(|| Row { name: first.into(), path: format!("{pre}{first}"), dir, size: 0, mtime: 0, encrypted: false });
            // una carpeta suma lo que contiene
            r.size += i.size; r.mtime = r.mtime.max(i.mtime); r.encrypted |= i.encrypted;
        }
        map.into_values().collect()
    }

    fn enter(&mut self, r: &Row, cx: &mut Context<Self>) {
        if r.dir { self.dir = r.path.clone(); self.selected = None; self.filter.text.clear(); }
        else { self.run(Job::Extract { only: vec![r.path.clone()], open: true }, cx); }
    }
    fn up(&mut self) { self.dir = self.dir.rsplit_once('/').map(|x| x.0.to_string()).unwrap_or_default(); self.selected = None; }

    fn menu_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some((_, p)) = self.menu.take() else { return };
        match k {
            "open" => if let Some(r) = self.rows().into_iter().find(|r| r.path == p) { self.enter(&r, cx) },
            "extract" => self.show_extract(vec![p], w, cx),
            "all" => self.show_extract(vec![], w, cx),
            "copy" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(p)),
            _ => {}
        }
    }

    fn panel_view(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let label = |t: &str| div().w(px(120.)).flex_none().text_sm().text_color(fluent::text2()).child(t.to_string());
        let row = || div().flex().items_center().gap_3();
        let cancel = button("cancel", "Cancelar", Kind::Normal).on_click(cx.listener(|a, _, w, cx| { a.panel = Panel::None; a.retry = None; a.pass.text.clear(); a.filter.focus.focus(w, cx); cx.notify(); }));
        let ok = |t: &'static str, cx: &mut Context<Self>| button("ok", t, Kind::Primary).on_click(cx.listener(|a, _, w, cx| { a.accept(w, cx); cx.notify(); }));
        let d = fluent::card().mx_4().mt_3().flex().flex_col().gap_3().p_4();
        match self.panel {
            Panel::Extract => d.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(match self.only.len() { 0 => "Extraer todo".to_string(), _ => format!("Extraer «{}»", self.only[0].rsplit('/').next().unwrap_or("")) }))
                .child(row().child(label("Carpeta")).child(self.dest.render(window)))
                .child(div().text_xs().text_color(fluent::text2()).child("Si la carpeta no existe, se crea. Lo que ya exista en ella no se sobrescribe."))
                .child(row().child(ok("Extraer", cx)).child(cancel)),
            Panel::Password => d.child(row().child(glyph("lock", 18.)).child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Este archivo está protegido con contraseña")))
                .child(row().child(self.pass.render(window)).child(ok("Aceptar", cx)).child(cancel)),
            Panel::Create => {
                let names: Vec<String> = self.inputs.iter().map(|p| file_name(p)).collect();
                d.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(if names.len() == 1 { format!("Comprimir «{}»", names[0]) } else { format!("Comprimir {} elementos", names.len()) }))
                    .child(row().child(label("Nombre")).child(self.name.render(window)).child(div().text_sm().text_color(fluent::text2()).child(format!(".{}", self.format.ext()))))
                    .child(row().items_start().child(label("Formato")).child(div().flex().flex_col().gap_1()
                        .child(fluent::dropdown("fmt", self.format.label(), 360.).on_click(cx.listener(|a, _, _, cx| { a.format_menu = !a.format_menu; cx.notify(); })))
                        .when(self.format_menu, |d| d.child(div().w(px(360.)).rounded(px(6.)).bg(gpui::rgb(0x2c2c2c)).border_1().border_color(fluent::stroke()).p_1().children(Format::ALL.into_iter().enumerate().map(|(i, f)| {
                            div().id(("fmt-op", i)).px_3().py(px(6.)).rounded(px(4.)).text_sm().cursor_pointer().hover(|s| s.bg(fluent::subtle())).when(f == self.format, |d| d.bg(fluent::subtle_strong())).child(f.label())
                                .on_click(cx.listener(move |a, _, _, cx| { a.format = f; a.format_menu = false; cx.notify(); }))
                        }))))))
                    .child(row().child(label("Contraseña")).child(if self.format == Format::Zip { self.pass.render(window) } else { div().text_sm().text_color(fluent::text3()).child("Solo disponible en ZIP") }))
                    .when(self.format == Format::Zip && !self.pass.text.is_empty(), |d| d.child(div().text_xs().text_color(fluent::text2()).child("Cifrado AES-256. Los nombres de los archivos siguen siendo visibles; sin la contraseña no se puede recuperar el contenido.")))
                    .child(row().child(ok("Comprimir", cx)).child(cancel))
            }
            Panel::None => div(),
        }
    }
}

impl Render for Archiver {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pass) { self.pass.focus.focus(window, cx); }
        let rows = self.rows();
        let busy = self.job.is_some();
        let has = self.file.is_some() && !self.items.is_empty();
        let dim = |on: bool| if on { theme::text() } else { fluent::text3() };
        let title = self.file.as_ref().map(|f| file_name(f)).unwrap_or_else(|| "Archivos comprimidos".into());
        let total: u64 = self.items.iter().map(|i| i.size).sum();
        let nfiles = self.items.iter().filter(|i| !i.dir).count();
        let mut crumbs = vec![(title.clone(), String::new())];
        let mut acc = String::new();
        for c in self.dir.split('/').filter(|c| !c.is_empty()) { if !acc.is_empty() { acc.push('/'); } acc += c; crumbs.push((c.to_string(), acc.clone())); }
        let selected = self.selected.clone();

        root().track_focus(&self.filter.focus)
            .on_key_down(cx.listener(|a, ev: &KeyDownEvent, w, cx| {
                let k = ev.keystroke.key.as_str();
                if a.menu.is_some() && k == "escape" { a.menu = None; }
                else if a.panel != Panel::None {
                    match k {
                        "enter" => a.accept(w, cx),
                        "escape" => { a.panel = Panel::None; a.retry = None; a.filter.focus.focus(w, cx); }
                        "tab" if a.panel == Panel::Create => { if a.name.focus.is_focused(w) { a.pass.focus.focus(w, cx) } else { a.name.focus.focus(w, cx) } }
                        _ => {
                            let f = match a.panel { Panel::Extract => &mut a.dest, Panel::Password => &mut a.pass, _ => if a.pass.focus.is_focused(w) { &mut a.pass } else { &mut a.name } };
                            f.key(ev);
                        }
                    }
                } else {
                    match k {
                        "enter" => if let Some(r) = a.selected.clone().and_then(|s| a.rows().into_iter().find(|r| r.path == s)) { a.enter(&r, cx) },
                        "backspace" if a.filter.text.is_empty() => a.up(),
                        _ => { if a.filter.key(ev) { a.selected = None; } }
                    }
                }
                cx.notify();
            }))
            // barra de comandos
            .child(div().flex().items_center().gap_1().px_3().pt_2().pb_2().border_b_1().border_color(fluent::stroke())
                .child(fluent::command("home", "library", None).on_click(cx.listener(|a, _, _, cx| { if a.job.is_none() { a.file = None; a.items.clear(); a.panel = Panel::None; a.msg = None; a.result = None; a.recent = find_recent(); } cx.notify(); })))
                .child(fluent::command("up", "up", None).text_color(dim(!self.dir.is_empty())).on_click(cx.listener(|a, _, _, cx| { a.up(); cx.notify(); })))
                .child(fluent::vsep())
                .child(fluent::command("x-all", "package", Some("Extraer todo")).text_color(dim(has && !busy)).when(has && !busy, |d| d.on_click(cx.listener(|a, _, w, cx| { a.show_extract(vec![], w, cx); cx.notify(); }))))
                .child(fluent::command("x-sel", "download", Some("Extraer selección")).text_color(dim(selected.is_some() && !busy)).when(selected.is_some() && !busy, |d| d.on_click(cx.listener(|a, _, w, cx| { if let Some(s) = a.selected.clone() { a.show_extract(vec![s], w, cx); } cx.notify(); }))))
                .child(fluent::command("test", "check", Some("Comprobar")).text_color(dim(has && !busy)).when(has && !busy, |d| d.on_click(cx.listener(|a, _, _, cx| { a.run(Job::Test, cx); cx.notify(); }))))
                .child(div().flex_1())
                .when(self.file.is_some(), |d| d.child(fluent::search_box(&self.filter, window))))
            .when(self.panel != Panel::None && !busy, |d| d.child(self.panel_view(window, cx)))
            .when_some(self.job.as_ref(), |d, (job, pr)| {
                let cur = pr.current.lock().unwrap().clone(); let p2 = pr.clone();
                d.child(fluent::card().mx_4().mt_3().p_4().flex().flex_col().gap_2()
                    .child(div().flex().items_center().justify_between()
                        .child(div().text_sm().child(match job { Job::List => "Abriendo…", Job::Extract { .. } => "Extrayendo…", Job::Test => "Comprobando…", Job::Create => "Comprimiendo…" }.to_string() + &if *job == Job::List { String::new() } else { format!(" {:.0} %", pr.frac() * 100.) }))
                        .when(*job != Job::List, |d| d.child(button("stop", "Cancelar", Kind::Normal).on_click(move |_, _, _| p2.cancel.store(true, Relaxed)))))
                    .child(meter(pr.frac(), theme::accent()))
                    .child(div().text_xs().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().child(cur)))
            })
            .when_some(self.msg.clone(), |d, (k, t)| d.child(div().mx_4().mt_3().child(fluent::info_bar(k, t)
                .when_some(self.result.clone(), |d, p| d.child(button("show", if p.is_dir() { "Abrir carpeta" } else { "Ver en la carpeta" }, Kind::Normal).on_click(move |_, _, _| {
                    let dir = if p.is_dir() { p.clone() } else { p.parent().unwrap_or(Path::new("/")).to_path_buf() };
                    let _ = std::process::Command::new("buzz-files").arg(dir).spawn();
                }))))))
            // inicio: archivos recientes
            .when(self.file.is_none() && self.panel != Panel::Create, |d| d.child(div().id("home").flex_1().overflow_y_scroll().px_6().pt_4()
                .child(fluent::page_title(&["Archivos comprimidos"]))
                .child(div().text_sm().text_color(fluent::text2()).mt_1().child("Abre ZIP, 7z, RAR, TAR, ISO, CAB, DEB, RPM y BPK. Para crear uno, usa «Comprimir…» en el menú contextual del Explorador de archivos."))
                .child(fluent::section("En tus carpetas"))
                .when(self.recent.is_empty(), |d| d.child(div().text_sm().text_color(fluent::text3()).child("No hay archivos comprimidos en Descargas, Escritorio ni Documentos.")))
                .children(self.recent.iter().cloned().enumerate().map(|(i, p)| {
                    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    fluent::card().flex_row().id(("rec", i)).mb_1().px_4().py_3().flex().items_center().gap_3().cursor_pointer().hover(|s| s.bg(fluent::subtle_strong()))
                        .child(icons::icon(&["application-x-compressed-tar", "package-x-generic"], 28., "▣"))
                        .child(div().flex_1().flex().flex_col().child(div().text_sm().child(file_name(&p))).child(div().text_xs().text_color(fluent::text2()).child(p.parent().map(|d| d.display().to_string()).unwrap_or_default())))
                        .child(div().text_xs().text_color(fluent::text2()).child(human(size)))
                        .on_click(cx.listener(move |a, _, _, cx| { a.open(p.clone(), cx); cx.notify(); }))
                }))))
            // contenido
            .when(self.file.is_some(), |d| d
                .child(div().flex().items_center().gap_1().px_4().pt_3().pb_2().text_sm().children(crumbs.into_iter().enumerate().map(|(i, (l, p))| div().flex().items_center().gap_1()
                    .when(i > 0, |d| d.child(glyph("chevron-right", 12.).text_color(fluent::text2())))
                    .child(div().id(("crumb", i)).px_1().rounded(px(3.)).cursor_pointer().hover(|s| s.bg(fluent::subtle())).child(l)
                        .on_click(cx.listener(move |a, _, _, cx| { a.dir = p.clone(); a.selected = None; a.filter.text.clear(); cx.notify(); }))))))
                .child(div().flex().h(px(30.)).items_center().px_5().text_xs().text_color(fluent::text2()).border_b_1().border_color(fluent::stroke())
                    .child(div().flex_1().child("Nombre")).child(div().w(px(150.)).child("Fecha de modificación")).child(div().w(px(100.)).child("Tamaño")))
                .when(rows.is_empty() && !busy, |d| d.child(div().flex_1().flex().items_center().justify_center().text_sm().text_color(fluent::text2()).child(if self.filter.text.is_empty() { "No hay nada que mostrar." } else { "Ningún elemento coincide con la búsqueda." })))
                .when(!rows.is_empty(), |d| d.child(uniform_list("items", rows.len(), cx.processor(move |_a, range: std::ops::Range<usize>, _w, cx| range.map(|n| {
                    let r = rows[n].clone(); let (r1, r2) = (r.clone(), r.path.clone());
                    let names = icons::file_icon_names(&r.name, r.dir, false); let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                    div().id(("it", n)).w_full().h(px(32.)).flex().items_center().mx_1().px_4().rounded(px(4.)).text_sm().cursor_pointer()
                        .when(selected.as_deref() == Some(&r.path), |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                        .on_click(cx.listener(move |a, ev: &gpui::ClickEvent, _, cx| { if ev.click_count() >= 2 { a.enter(&r1, cx); } else { a.selected = Some(r1.path.clone()); } cx.notify(); }))
                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |a, ev: &gpui::MouseDownEvent, _, cx| { a.selected = Some(r2.clone()); a.menu = Some((ev.position, r2.clone())); cx.stop_propagation(); cx.notify(); }))
                        .child(div().flex().flex_1().items_center().gap_2().overflow_hidden().child(icons::icon(&refs, 18., "▭")).child(r.name.clone()).when(r.encrypted, |d| d.child(glyph("lock", 12.).text_color(fluent::text2()))))
                        .child(div().w(px(150.)).text_color(fluent::text2()).child(date(r.mtime)))
                        .child(div().w(px(100.)).text_color(fluent::text2()).child(human(r.size)))
                }).collect())).flex_1())))
            .when(self.file.is_none() && self.panel == Panel::Create, |d| d.child(div().flex_1()))
            .child(div().flex().items_center().gap_3().h(px(30.)).px_4().text_xs().text_color(fluent::text2())
                .when(has, |d| d.child(format!("{nfiles} archivos · {} sin comprimir", human(total)))
                    .when_some(self.file.as_ref().and_then(|f| std::fs::metadata(f).ok()), |d, m| d.child(fluent::vsep()).child(format!("{} en disco", human(m.len()))))))
            .when_some(self.menu.clone(), |d, (pos, _)| {
                use fluent::entry;
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(pos, vec![entry("open", "folder", "Abrir").shortcut("Intro"), entry("extract", "download", "Extraer…").sep(), entry("all", "package", "Extraer todo…"), entry("copy", "link", "Copiar nombre").sep()],
                    move |k, w, cx| a.update(cx, |f, cx| { f.menu_action(k, w, cx); cx.notify(); }), move |_, cx| b.update(cx, |f, cx| { f.menu = None; cx.notify(); })))
            })
    }
}

impl Drop for Archiver {
    /// Los elementos abiertos sueltos se borran al cerrar
    fn drop(&mut self) {
        let base = std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let _ = std::fs::remove_dir_all(base.join(format!("buzz-archive-{}", std::process::id())));
    }
}

fn main() { run_app("Archivos comprimidos", 940., 620., Archiver::new); }

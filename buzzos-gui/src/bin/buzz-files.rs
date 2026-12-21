//! buzz-files — gestor de archivos de BuzzOS
use buzz_apps::{button, copy_rec, free_name, trash, drives::{self, Drive}, Kind, fluent::{self, glyph}, human, root, run_app, theme, SearchField};
use gpui::{div, prelude::*, px, rgb, uniform_list, Context, KeyDownEvent, SharedString, Window};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone)]
struct Entry { name: String, path: PathBuf, dir: bool, link: bool, size: u64, mtime: u64, mode: u32 }

/// La carpeta de la nube, si el usuario no la cambió
fn cloud_dir() -> PathBuf { buzzster::conf().get("carpeta").filter(|c| c.starts_with('/')).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("TwoDrive")) }

impl Entry {
    fn at(path: PathBuf) -> Option<Entry> {
        use std::os::unix::fs::PermissionsExt;
        let lmeta = path.symlink_metadata().ok(); let m = fs::metadata(&path).ok().or(lmeta.clone())?;
        Some(Entry { name: path.file_name()?.to_string_lossy().into_owned(), dir: m.is_dir(), link: lmeta.is_some_and(|l| l.file_type().is_symlink()), size: m.len(), mtime: m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()), mode: m.permissions().mode(), path })
    }
}

/// búsqueda en subcarpetas y dentro de los archivos: sus resultados ocupan el sitio de la carpeta
struct Deep { stop: std::sync::Arc<std::sync::atomic::AtomicBool>, done: bool }
impl Drop for Deep { fn drop(&mut self) { self.stop.store(true, std::sync::atomic::Ordering::Relaxed); } }

struct Files {
    cwd: PathBuf,
    entries: Vec<Entry>,
    history: Vec<PathBuf>,
    /// elemento activo (el último pulsado); `sel` es todo lo seleccionado
    selected: Option<usize>,
    sel: std::collections::BTreeSet<usize>,
    /// desde dónde se extiende la selección con Mayús
    anchor: Option<usize>,
    show_hidden: bool,
    filter: SearchField,
    sure: Option<Sure>,
    /// lo que hay en la Papelera (para verla) y lo último que se mandó a ella (Ctrl+Z)
    trash: Vec<trash::Item>,
    undo: Vec<trash::Item>,
    trash_empty: bool,
    deep: Option<Deep>,
    status: SharedString,
    /// cortar/copiar: (rutas, es cortar)
    clip: Option<(Vec<PathBuf>, bool)>,
    renaming: Option<SearchField>,
    sort: Sort,
    view: View,
    scroll: gpui::UniformListScrollHandle,
    forward: Vec<PathBuf>,
    /// menú contextual abierto: (posición, elemento bajo el cursor o None = fondo de la carpeta)
    menu: Option<(gpui::Point<gpui::Pixels>, Option<usize>)>,
    drives: Vec<Drive>,
    /// disco que se está abriendo o expulsando
    busy: Option<String>,
    /// error al abrir un dispositivo, bien visible
    alert: Option<SharedString>,
    props: Option<Props>,
    /// barra de dirección en edición; `true`: la ruta está seleccionada y lo que se escriba la sustituye
    addr: Option<SearchField>,
    net: Option<Net>,
}

/// Conectar a una carpeta de Windows: equipo, carpeta, usuario y contraseña
struct Net { f: [SearchField; 4], sub: String, busy: bool, err: Option<SharedString> }

/// Ventana de propiedades
struct Props { many: usize, e: Entry, owner: String, size: Option<(u64, u64)>, free: Option<(u64, u64)>, err: Option<SharedString> }

/// Nombre de un usuario o grupo por su número
fn id_name(file: &str, id: u32) -> String {
    fs::read_to_string(file).unwrap_or_default().lines().find_map(|l| { let f: Vec<_> = l.split(':').collect(); (f.get(2)?.parse() == Ok(id)).then(|| f[0].to_string()) }).unwrap_or_else(|| id.to_string())
}

/// Espacio total y libre del disco que contiene una carpeta
fn disk_space(p: &Path) -> Option<(u64, u64)> {
    let o = std::process::Command::new("df").args(["-B1", "--output=size,avail"]).arg(p).output().ok()?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut n = t.lines().nth(1)?.split_whitespace().map(|x| x.parse().unwrap_or(0));
    Some((n.next()?, n.next()?))
}

#[derive(Clone, Copy, PartialEq)]
enum Sort { Name, Date, Kind, Size }
#[derive(Clone, Copy, PartialEq)]
enum View { Details, Icons }

/// Tipo como lo muestra el Explorador
fn kind(e: &Entry) -> String {
    if e.dir { return "Carpeta de archivos".into(); }
    let ext = e.name.rsplit_once('.').map(|(_, x)| x.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "" => if e.mode & 0o111 != 0 { "Programa".into() } else { "Archivo".into() },
        "txt" | "md" | "log" => "Documento de texto".into(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => format!("Imagen {}", ext.to_uppercase()),
        "sh" => "Script de shell".into(), "rs" => "Código fuente Rust".into(), "toml" | "conf" | "ini" | "cfg" => "Archivo de configuración".into(),
        "bpk" => "Paquete de BuzzOS".into(), "zst" | "gz" | "xz" | "tar" | "zip" | "7z" | "rar" | "tgz" | "txz" | "bz2" => "Archivo comprimido".into(),
        "pdf" => "Documento PDF".into(), "mp3" | "ogg" | "flac" | "wav" => "Audio".into(), "mp4" | "mkv" | "webm" => "Vídeo".into(),
        o => format!("Archivo {}", o.to_uppercase()),
    }
}

use trash::wipe as remove;

/// La Papelera se recorre como si fuera una carpeta con esta ruta
const BIN: &str = "papelera:";

/// Pregunta antes de algo que no tiene vuelta atrás
struct Sure { text: String, files: Vec<PathBuf>, trash: Vec<trash::Item> }

/// Qué hacer al soltar: None decide como Windows (mover en el mismo disco, copiar a otro)
fn transfer(p: &Path, dir: &Path, mv: Option<bool>) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;
    let name = p.file_name().ok_or("no se puede mover")?.to_string_lossy().into_owned();
    let real = |x: &Path| x.canonicalize().unwrap_or_else(|_| x.to_path_buf());
    let is_dir = p.symlink_metadata().map_err(|e| e.to_string())?.is_dir();
    if is_dir && real(dir).starts_with(real(p)) { return Err(format!("«{name}» no se puede meter dentro de sí misma")); }
    let dev = |x: &Path| x.metadata().map(|m| m.dev()).ok();
    let mv = mv.unwrap_or_else(|| p.parent().and_then(dev) == dev(dir));
    if mv && p.parent().map(real) == Some(real(dir)) { return Ok(false); }
    let dest = free_name(dir, &name);
    let err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("«{name}»: no tienes permiso"),
        std::io::ErrorKind::StorageFull => format!("«{name}»: no queda espacio en el disco"),
        _ => format!("«{name}»: {e}"),
    };
    if mv && fs::rename(p, &dest).is_ok() { return Ok(true); }
    if let Err(e) = copy_rec(p, &dest) { let _ = remove(&dest); return Err(err(e)); }
    // el original solo se borra cuando la copia está entera
    if mv { remove(p).map_err(err)?; }
    Ok(true)
}

/// Lo que se está arrastrando, y su dibujo junto al puntero
#[derive(Clone)]
struct Dragged(Vec<Entry>);
struct Ghost(Vec<Entry>);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().items_center().gap_2().px_3().py_1().rounded(px(6.)).bg(gpui::rgba(0x2b2b2be6)).border_1().border_color(fluent::stroke()).text_sm().text_color(theme::text())
            .children(self.0.first().map(|e| icon(e, 20.))).child(if self.0.len() > 1 { format!("{} elementos", self.0.len()) } else { self.0.first().map(|e| e.name.clone()).unwrap_or_default() })
    }
}

/// Zona donde se puede soltar: una carpeta de la lista, del panel o de la barra de dirección
fn drop_zone<E: InteractiveElement + gpui::StatefulInteractiveElement>(el: E, dir: PathBuf, cx: &mut Context<Files>) -> E {
    let (a, b) = (dir.clone(), dir);
    el.drag_over::<Dragged>(|s, _, _, _| s.bg(rgb(0x264f78))).drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(rgb(0x264f78)))
        .on_drop(cx.listener(move |f, d: &Dragged, w, cx| { cx.stop_propagation(); let m = w.modifiers(); f.transfer(d.0.iter().map(|e| e.path.clone()).collect(), a.clone(), if m.control { Some(false) } else if m.shift { Some(true) } else { None }, cx); }))
        .on_drop(cx.listener(move |f, d: &gpui::ExternalPaths, _, cx| { cx.stop_propagation(); f.transfer(d.paths().to_vec(), b.clone(), Some(false), cx); }))
}

/// Ruta escrita a mano: «~», relativa a la carpeta actual, con comillas o «file://»
fn expand(t: &str, cwd: &Path) -> PathBuf {
    let t = t.trim().trim_matches('"').trim_start_matches("file://");
    if t.eq_ignore_ascii_case(BIN) || t.eq_ignore_ascii_case("papelera") && !cwd.join(t).exists() { return BIN.into(); }
    let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    if t == "~" { return home(); }
    let p = match t.strip_prefix("~/") { Some(r) => home().join(r), None => cwd.join(t) };
    // resuelve «..» y barras repetidas sin cambiar los enlaces
    let mut o = PathBuf::new();
    for c in p.components() { match c { std::path::Component::ParentDir => { o.pop(); } std::path::Component::CurDir => {} c => o.push(c) } }
    o
}

/// Tabulador: completa hasta donde coinciden las carpetas que empiezan así
fn complete(t: &str, cwd: &Path) -> Option<String> {
    let cut = t.rfind('/').map_or(0, |i| i + 1);
    let (dir, stem) = t.split_at(cut);
    let mut v: Vec<(String, bool)> = fs::read_dir(expand(dir, cwd)).ok()?.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).filter(|e| e.0.starts_with(stem)).collect();
    if v.iter().any(|e| e.1) { v.retain(|e| e.1); }
    let first = v.first()?.clone();
    let n = v.iter().map(|e| e.0.chars().zip(first.0.chars()).take_while(|(a, b)| a == b).count()).min()?;
    let common: String = first.0.chars().take(n).collect();
    Some(format!("{dir}{common}{}", if v.len() == 1 && first.1 { "/" } else { "" }))
}

/// «AAAA-MM-DDThh:mm:ss» a segundos, sin zona: solo para enseñarla con fmt_date y ordenar
fn parse_when(t: &str) -> u64 {
    let n: Vec<i64> = t.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
    let &[y, mo, d, h, m, s] = n.as_slice() else { return 0 };
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    ((era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468) * 86400 + h * 3600 + m * 60 + s).max(0) as u64
}

fn fmt_time(secs: u64) -> String {
    // fecha civil UTC sin dependencias (algoritmo de Howard Hinnant)
    let days = (secs / 86400) as i64;
    let (h, m) = ((secs % 86400) / 3600, (secs % 3600) / 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if mo <= 2 { 1 } else { 0 };
    format!("{y}-{mo:02}-{d:02} {h:02}:{m:02}")
}


fn icon(e: &Entry, size: f32) -> gpui::AnyElement {
    let names = buzz_apps::icons::file_icon_names(&e.name, e.dir, e.mode & 0o111 != 0);
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    buzz_apps::icons::icon(&refs, size, if e.dir { "▰" } else if e.link { "↪" } else { "▭" })
}

/// Fecha como la muestra el Explorador: 18/12/2026 14:24
fn fmt_date(secs: u64) -> String {
    let t = fmt_time(secs); // AAAA-MM-DD hh:mm
    format!("{}/{}/{} {}", &t[8..10], &t[5..7], &t[0..4], &t[11..])
}

impl Files {
    fn new(cx: &mut Context<Self>) -> Self {
        let want = std::env::args().nth(1).filter(|a| a == "--drive").and_then(|_| std::env::args().nth(2));
        let start = std::env::args().nth(1).filter(|_| want.is_none()).map(|a| if a == "--trash" || a == "--empty-trash" { BIN.into() } else { PathBuf::from(a) })
            .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or("/".into())));
        let mut filter = SearchField::new("Buscar", cx); filter.width = 240.; filter.shared = true;
        let mut f = Files { cwd: start, entries: vec![], history: vec![], selected: None, sel: Default::default(), anchor: None, show_hidden: false,
            filter, sure: None, trash: vec![], undo: vec![], deep: None, trash_empty: trash::is_empty(), status: "".into(), clip: None, renaming: None, sort: Sort::Name, view: View::Details, scroll: gpui::UniformListScrollHandle::new(), forward: vec![], menu: None,
            drives: drives::list(), busy: None, alert: None, props: None, addr: None, net: None };
        f.load();
        if std::env::args().nth(1).as_deref() == Some("--empty-trash") { f.ask_empty(); }
        // desde el aviso de «Disco conectado»
        if let Some(d) = want.and_then(|id| f.drives.iter().find(|d| d.id == id).cloned()) { f.drive(d, false, cx); }
        // lo que se conecta o se quita aparece solo
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            let (v, empty) = cx.background_executor().spawn(async { (drives::list(), trash::is_empty()) }).await;
            let r = this.update(cx, |f: &mut Files, cx| {
                if f.trash_empty != empty { f.trash_empty = empty; if f.in_trash() { f.load(); } cx.notify(); }
                if f.drives == v { return; }
                // si estábamos dentro de uno que ya no está, a la carpeta personal
                let lost = f.drives.iter().filter_map(|d| d.at.clone()).any(|a| f.cwd.starts_with(&a) && !v.iter().any(|d| d.at.as_ref() == Some(&a)));
                f.drives = v;
                if lost { f.go(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())); }
                cx.notify();
            });
            if r.is_err() { break; }
        }).detach();
        f
    }

    fn in_trash(&self) -> bool { self.cwd == Path::new(BIN) }

    fn load(&mut self) {
        // con resultados a la vista, solo se quitan los que ya no están
        if self.deep.is_some() { self.entries.retain(|e| e.path.symlink_metadata().is_ok()); self.unselect(); return; }
        use std::os::unix::fs::PermissionsExt;
        let mut v = Vec::new();
        if self.in_trash() {
            self.trash = trash::list();
            for t in &self.trash {
                let Ok(m) = t.path.symlink_metadata() else { continue };
                // la fecha que se enseña (y por la que se ordena) es la de eliminación
                v.push(Entry { name: t.name(), dir: m.is_dir(), link: m.file_type().is_symlink(), size: m.len(), mtime: parse_when(&t.when), mode: m.permissions().mode(), path: t.path.clone() });
            }
        } else { match fs::read_dir(&self.cwd) {
            Ok(rd) => for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with('.') && !self.show_hidden { continue; }
                v.extend(Entry::at(e.path()));
            },
            Err(e) => self.status = format!("no se puede abrir {}: {e}", self.cwd.display()).into(),
        } }
        match self.sort {
            Sort::Name => v.sort_by(|a, b| b.dir.cmp(&a.dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
            Sort::Date => v.sort_by(|a, b| b.dir.cmp(&a.dir).then(b.mtime.cmp(&a.mtime))),
            Sort::Kind => v.sort_by(|a, b| b.dir.cmp(&a.dir).then(kind(a).cmp(&kind(b))).then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
            Sort::Size => v.sort_by(|a, b| b.dir.cmp(&a.dir).then(b.size.cmp(&a.size))),
        }
        self.entries = v;
        self.unselect();
       
    }

    fn deep_find(&mut self, cx: &mut Context<Self>) {
        let q = self.filter.text.trim().to_string(); if q.is_empty() || self.in_trash() { return; } let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)); self.unselect(); self.entries.clear(); self.status = "".into(); self.deep = Some(Deep { stop: stop.clone(), done: false });
        let (tx, mut rx) = futures::channel::mpsc::unbounded(); let (dir, hid, st) = (self.cwd.clone(), self.show_hidden, stop.clone()); std::thread::spawn(move || buzz_apps::find::search(&dir, &q, hid, &st, |p| tx.unbounded_send(p).is_ok()));
        cx.spawn(async move |this, cx| { use futures::StreamExt; let mine = |f: &mut Files| f.deep.as_mut().filter(|d| std::sync::Arc::ptr_eq(&d.stop, &stop)).is_some();
            while let Some(p) = rx.next().await { let mut v: Vec<PathBuf> = vec![p]; while let Ok(p) = rx.try_recv() { v.push(p); } let v: Vec<Entry> = v.into_iter().filter_map(Entry::at).collect(); if !this.update(cx, |f, cx| { let ok = mine(f); if ok { f.entries.extend(v); cx.notify(); } ok }).unwrap_or(false) { return; } cx.background_executor().timer(std::time::Duration::from_millis(60)).await; }
            let _ = this.update(cx, |f, cx| if mine(f) { f.deep.as_mut().unwrap().done = true; cx.notify(); }); }).detach();
    }
    fn deep_end(&mut self) { if self.deep.take().is_some() { self.load(); } }

    fn visible(&self) -> Vec<(usize, Entry)> {
        if self.deep.is_some() { return self.entries.iter().cloned().enumerate().collect(); }
        let q = self.filter.text.to_lowercase();
        self.entries.iter().cloned().enumerate().filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q)).collect()
    }

    fn go(&mut self, p: PathBuf) {
        if p.is_dir() || p == Path::new(BIN) {
            self.forward.clear(); self.deep = None;
            self.renaming = None;
            self.history.push(std::mem::replace(&mut self.cwd, p));
            self.filter.text.clear();
            self.status = "".into();
            self.load();
        }
    }

    fn open(&mut self, i: usize) {
        let Some(e) = self.entries.get(i).cloned() else { return };
        // en la Papelera no se abre nada: primero hay que restaurarlo
        if self.in_trash() { self.status = "Para abrirlo, restáuralo antes".into(); return; }
        if e.dir { self.go(e.path); return; }
        if buzz_apps::archive::is_archive(&e.name) && which("buzz-archive") { self.archive("", &e); return; }
        for (app, yes) in [("buzz-photos", buzz_apps::pic::is_image(&e.path)), ("buzz-music", buzz_apps::audio::is_audio(&e.path)), ("buzz-video", buzz_apps::video::is_video(&e.path)), ("mpv", buzz_apps::video::is_video(&e.path))] {
            if yes && which(app) { let _ = std::process::Command::new(app).arg(&e.path).spawn(); self.status = format!("abriendo {}", e.name).into(); return; }
        }
        if buzz_apps::wine::is_program(&e.path) && which("buzz-wine") { let _ = std::process::Command::new("buzz-wine").arg(&e.path).spawn(); self.status = format!("abriendo {}", e.name).into(); return; }
        if e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) && which("buzz-pdf") { let _ = std::process::Command::new("buzz-pdf").arg(&e.path).spawn(); self.status = format!("abriendo {}", e.name).into(); return; }
        // páginas, PDF y, sin mpv, los vídeos → navegador, si está instalado
        const BROWSER: &str = "/usr/bin/brave-browser";
        let ext = e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ["html", "htm", "xhtml", "pdf", "png", "jpg", "jpeg", "svg", "gif", "webp", "mp4", "webm", "mkv", "mov", "m4v"].contains(&ext.as_str()) && std::path::Path::new(BROWSER).exists() {
            let _ = std::process::Command::new(BROWSER).arg(&e.path).spawn();
            self.status = format!("abriendo {} en Brave", e.name).into();
            return;
        }
        if let Some(app) = office(&ext).filter(|a| which(a)) {
            let _ = std::process::Command::new(app).arg(&e.path).spawn();
            self.status = format!("abriendo {}", e.name).into();
            return;
        }
        // lo demás, en el editor de texto (que avisa si no es texto)
        if which("buzz-edit") {
            let _ = std::process::Command::new("buzz-edit").arg(&e.path).spawn();
            self.status = format!("abriendo {}", e.name).into();
            return;
        }
        let term = ["buzz-terminal", "foot", "weston-terminal", "xterm"].into_iter().find(|t| which(t));
        match term {
            Some(t) => {
                let _ = std::process::Command::new(t).args(["-e", "bedit"]).arg(&e.path).spawn();
                self.status = format!("abriendo {} en bedit", e.name).into();
            }
            None => self.status = "no hay terminal gráfico para abrir bedit".into(),
        }
    }

    /// Abre el gestor de comprimidos: ver (""), «--extract» o «--create»
    fn archive(&mut self, opt: &str, e: &Entry) {
        let mut c = std::process::Command::new("buzz-archive");
        if !opt.is_empty() { c.arg(opt); }
        if let Err(err) = c.arg(&e.path).spawn() { self.status = format!("no se pudo abrir el gestor de comprimidos: {err}").into(); }
    }

    fn back(&mut self) { if self.deep.is_some() { self.filter.text.clear(); return self.deep_end(); } if let Some(p) = self.history.pop() { self.forward.push(std::mem::replace(&mut self.cwd, p)); self.load(); } }
    fn fwd(&mut self) { self.deep = None; if let Some(p) = self.forward.pop() { self.history.push(std::mem::replace(&mut self.cwd, p)); self.load(); } }

    fn unselect(&mut self) { self.selected = None; self.anchor = None; self.sel.clear(); }

    /// Selecciona como en Windows: solo ese, Ctrl lo añade o lo quita, Mayús todo lo que hay en medio
    fn pick(&mut self, i: usize, toggle: bool, range: bool) {
        self.renaming = None;
        let order: Vec<usize> = self.visible().iter().map(|v| v.0).collect();
        let at = |x: Option<usize>| x.and_then(|x| order.iter().position(|o| *o == x));
        if let (true, Some(a), Some(b)) = (range, at(self.anchor), at(Some(i))) {
            if !toggle { self.sel.clear(); }
            self.sel.extend(&order[a.min(b)..=a.max(b)]);
        } else {
            if !toggle { self.sel.clear(); }
            if toggle && self.sel.contains(&i) { self.sel.remove(&i); } else { self.sel.insert(i); }
            self.anchor = Some(i);
        }
        self.selected = if self.sel.contains(&i) { Some(i) } else { self.sel.last().copied() };
    }

    fn click(&mut self, i: usize, ev: &gpui::ClickEvent) {
        let m = ev.modifiers();
        if ev.click_count() >= 2 && !m.control && !m.shift { self.open(i); } else { self.pick(i, m.control, m.shift); }
    }

    /// Flechas, Inicio y Fin
    fn step(&mut self, key: &str, range: bool) {
        let order: Vec<usize> = self.visible().iter().map(|v| v.0).collect();
        let Some(last) = order.len().checked_sub(1) else { return };
        let now = self.selected.and_then(|x| order.iter().position(|o| *o == x));
        let to = match (key, now) { ("home", _) => 0, ("end", _) => last, (_, None) => 0, ("up", Some(n)) => n.saturating_sub(1), (_, Some(n)) => (n + 1).min(last) };
        self.pick(order[to], false, range);
        self.scroll.scroll_to_item(to, gpui::ScrollStrategy::Top);
    }

    fn chosen(&self) -> Vec<Entry> { self.sel.iter().filter_map(|i| self.entries.get(*i)).cloned().collect() }

    /// «foto.jpg» o «3 elementos»
    fn chosen_name(&self) -> String { let v = self.chosen(); if v.len() == 1 { format!("«{}»", v[0].name) } else { format!("{} elementos", v.len()) } }

    fn clip(&mut self, cut: bool) {
        let v = self.chosen();
        if v.is_empty() || self.in_trash() { return; }
        self.status = format!("{}: {}", if cut { "Cortado" } else { "Copiado" }, self.chosen_name()).into();
        self.clip = Some((v.into_iter().map(|e| e.path).collect(), cut));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if self.in_trash() { return; }
        let Some((paths, cut)) = self.clip.clone() else { return };
        if cut { self.clip = None; }
        self.transfer(paths, self.cwd.clone(), Some(cut), cx);
    }

    /// Copia o mueve a una carpeta sin parar la ventana (None: mover en el mismo disco, copiar a otro)
    fn transfer(&mut self, paths: Vec<PathBuf>, dir: PathBuf, mv: Option<bool>, cx: &mut Context<Self>) {
        if dir == Path::new(BIN) { return self.to_trash(paths, cx); }
        self.status = format!("{} a «{}»…", if mv == Some(false) { "Copiando" } else { "Pasando" }, dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())).into();
        self.alert = None;
        cx.spawn(async move |this, cx| {
            let (n, errs) = cx.background_executor().spawn(async move {
                let (mut n, mut errs) = (0, vec![]);
                for p in &paths { match match trash::find(p) { Some(i) => trash::restore(&i, Some(&dir)).map(|_| true), None => transfer(p, &dir, mv) } { Ok(true) => n += 1, Ok(false) => {} Err(e) => errs.push(e) } }
                (n, errs)
            }).await;
            let _ = this.update(cx, |f, cx| {
                f.status = match n { 0 => "".into(), 1 => "1 elemento listo".into(), n => format!("{n} elementos listos").into() };
                if !errs.is_empty() { f.alert = Some(format!("No se pudo: {}", errs.join(" · ")).into()); }
                f.load();
                cx.notify();
            });
        }).detach();
    }

    fn net_open(&mut self, what: Option<(String, String, String)>, w: &mut Window, cx: &mut Context<Self>) {
        let (host, share, sub) = what.unwrap_or_default();
        // ya está abierta: se entra directamente
        if let Some((_, d)) = drives::shares().into_iter().find(|(n, _)| !share.is_empty() && n.eq_ignore_ascii_case(&format!("{share} en {host}"))) { self.addr = None; self.go(d.join(sub)); return; }
        let mut f = [SearchField::new("PC-SALON o 192.168.1.20", cx), SearchField::new("Nombre con el que se comparte", cx), SearchField::new("Vacío para entrar como invitado", cx), SearchField::new("", cx)]; for x in &mut f { x.width = 300.; } f[3].secret = true; f[0].text = host; f[1].text = share;
        let i = if f[0].text.is_empty() { 0 } else if f[1].text.is_empty() { 1 } else { 2 }; f[i].focus.focus(w, cx); self.addr = None; self.net = Some(Net { f, sub, busy: false, err: None });
    }
    fn net_go(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.net.as_mut().filter(|n| !n.busy) else { return }; if n.f[0].text.contains(['\\', '/']) { if let Some((h, s, r)) = drives::unc(&n.f[0].text).or_else(|| drives::unc(&format!("//{}", n.f[0].text))) { n.f[0].text = h; if !s.is_empty() { n.f[1].text = s; } n.sub = r; } }
        let v: Vec<String> = n.f.iter().map(|f| f.text.clone()).collect(); if v[0].trim().is_empty() || v[1].trim().is_empty() { n.err = Some("Escribe el equipo y la carpeta.".into()); return; } n.busy = true; n.err = None;
        let j = cx.background_executor().spawn(async move { (buzz_apps::lan::connect(v[0].trim(), v[1].trim(), v[2].trim(), &v[3]), drives::list()) });
        cx.spawn(async move |this, cx| { let (r, _) = j.await; let l = cx.background_executor().spawn(async { drives::list() }).await; let _ = this.update(cx, |f, cx| { f.drives = l; match r { Ok(d) => { let sub = f.net.take().map(|n| n.sub).unwrap_or_default(); let t = d.join(&sub); f.go(if t.is_dir() { t } else { d }); } Err(e) => if let Some(n) = f.net.as_mut() { n.busy = false; n.err = Some(e.into()); } } cx.notify(); }); }).detach();
    }
    fn net_view(&self, n: &Net, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().id("net-bg").absolute().inset_0().occlude().bg(gpui::rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().id("net").w(px(480.)).rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(gpui::rgba(0xffffff1f)).shadow_lg().overflow_hidden()
                .child(div().px(px(24.)).py(px(20.)).flex().flex_col().gap_3().child(div().text_lg().child("Conectar a una carpeta de red"))
                    .children(["Equipo", "Carpeta", "Usuario", "Contraseña"].into_iter().zip(&n.f).map(|(l, f)| div().flex().items_center().gap_3().text_sm().child(div().w(px(100.)).flex_none().child(l)).child(f.render(w))))
                    .when_some(n.err.clone(), |d, e| d.child(div().text_sm().text_color(theme::danger()).child(e))))
                .child(div().px(px(24.)).py(px(14.)).bg(rgb(0x202020)).flex().gap_2().justify_end()
                    .child(button("net-yes", if n.busy { "Conectando…" } else { "Conectar" }, Kind::Primary).on_click(cx.listener(|f, _, _, cx| { f.net_go(cx); cx.notify(); })))
                    .child(button("net-no", "Cancelar", Kind::Normal).on_click(cx.listener(|f, _, w, cx| { f.net = None; f.filter.focus.focus(w, cx); cx.notify(); })))))
    }
    fn edit_addr(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut f = SearchField::new("Ruta", cx);
        f.text = self.cwd.display().to_string();
        f.focus.focus(w, cx);
        self.renaming = None;
        f.select_all();
        self.addr = Some(f);
    }

    /// Teclas de la barra de dirección
    fn addr_key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let Some(f) = self.addr.as_mut() else { return };
        match ev.keystroke.key.as_str() {
            "escape" => { self.addr = None; self.filter.focus.focus(w, cx); }
            "enter" => {
                if let Some(u) = drives::unc(&f.text) { self.net_open(Some(u), w, cx); return; }
                let p = expand(&f.text, &cwd);
                if p.is_dir() {
                    if let Err(e) = fs::read_dir(&p) { self.alert = Some(format!("No se puede abrir {}: {}", p.display(), if e.kind() == std::io::ErrorKind::PermissionDenied { "no tienes permiso".into() } else { e.to_string() }).into()); return; }
                    self.alert = None; self.addr = None; self.go(p); self.filter.focus.focus(w, cx);
                } else if p.is_file() {
                    // un archivo: su carpeta, con él seleccionado, y se abre
                    if let Some(d) = p.parent() { self.go(d.to_path_buf()); }
                    self.alert = None; self.addr = None; self.filter.focus.focus(w, cx);
                    if let Some(i) = self.entries.iter().position(|e| e.path == p) { self.pick(i, false, false); self.open(i); }
                } else { self.alert = Some(format!("No se encuentra «{}». Comprueba la ruta e inténtalo de nuevo.", f.text.trim()).into()); }
            }
            "tab" => { if let Some(t) = complete(&f.text, &cwd) { f.text = t; } }
            _ => { f.key(ev); }
        }
    }

    fn start_rename(&mut self, cx: &mut Context<Self>, w: &mut Window) {
        if self.in_trash() { return; }
        let Some(e) = self.selected.and_then(|i| self.entries.get(i)).cloned() else { return };
        let mut f = SearchField::new("nuevo nombre", cx); f.width = 260.; f.text = e.name.clone();
        // como en Windows: se selecciona el nombre y no la extensión
        let n = if e.dir { None } else { e.name.rfind('.').filter(|i| *i > 0) }; f.select(0..n.unwrap_or(e.name.len()));
        f.focus.focus(w, cx);
        self.renaming = Some(f);
    }

    fn finish_rename(&mut self) {
        let Some(f) = self.renaming.take() else { return };
        let Some(e) = self.selected.and_then(|i| self.entries.get(i)).cloned() else { return };
        let n = f.text.trim().to_string();
        if n.is_empty() || n == e.name { return; }
        if n.contains('/') { self.status = "El nombre no puede contener «/»".into(); return; }
        let to = e.path.with_file_name(&n);
        if to.exists() { self.status = format!("Ya existe «{n}»").into(); return; }
        self.status = match fs::rename(&e.path, &to) { Ok(_) => format!("«{}» ahora se llama «{n}»", e.name), Err(err) => format!("no se pudo cambiar el nombre: {err}") }.into();
        self.load();
    }

    /// Supr: a la Papelera. Con Mayús, o si ya está en ella, del todo y preguntando antes
    fn delete(&mut self, forever: bool, cx: &mut Context<Self>) {
        let v = self.chosen();
        if v.is_empty() { return; }
        if self.in_trash() {
            let items = self.chosen_trash();
            self.sure = Some(Sure { text: format!("¿Eliminar {} definitivamente? No se podrá recuperar.", self.chosen_name()), files: vec![], trash: items });
        } else if forever {
            self.sure = Some(Sure { text: format!("¿Eliminar {} definitivamente? No pasará por la Papelera y no se podrá recuperar.", self.chosen_name()), files: v.into_iter().map(|e| e.path).collect(), trash: vec![] });
        } else { self.to_trash(v.into_iter().map(|e| e.path).collect(), cx); }
    }

    fn chosen_trash(&self) -> Vec<trash::Item> { let v = self.chosen(); self.trash.iter().filter(|t| v.iter().any(|e| e.path == t.path)).cloned().collect() }

    fn to_trash(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.alert = None;
        cx.spawn(async move |this, cx| {
            let (done, never, errs) = cx.background_executor().spawn(async move {
                let (mut done, mut never, mut errs) = (vec![], vec![], vec![]);
                for p in paths { match trash::put(&p) { Ok(i) => done.push(i), Err(trash::Why::NoTrash) => never.push(p), Err(trash::Why::Err(e)) => errs.push(e) } }
                (done, never, errs)
            }).await;
            let _ = this.update(cx, |f, cx| {
                f.load();
                match done.len() { 0 => {} 1 => f.status = format!("«{}» está en la Papelera · Ctrl+Z para deshacer", done[0].name()).into(), n => f.status = format!("{n} elementos en la Papelera · Ctrl+Z para deshacer").into() }
                if !done.is_empty() { f.undo = done; f.trash_empty = false; }
                if !errs.is_empty() { f.alert = Some(format!("No se pudo eliminar: {}", errs.join(" · ")).into()); }
                if !never.is_empty() {
                    let name = if never.len() == 1 { format!("«{}»", never[0].file_name().unwrap_or_default().to_string_lossy()) } else { format!("{} elementos", never.len()) };
                    f.sure = Some(Sure { text: format!("Este disco no tiene Papelera. ¿Eliminar {name} definitivamente? No se podrá recuperar."), files: never, trash: vec![] });
                }
                cx.notify();
            });
        }).detach();
    }

    /// Devuelve elementos de la Papelera a su sitio
    fn restore(&mut self, items: Vec<trash::Item>, cx: &mut Context<Self>) {
        if items.is_empty() { return; }
        self.alert = None;
        cx.spawn(async move |this, cx| {
            let r: Vec<_> = cx.background_executor().spawn(async move { items.iter().map(|i| trash::restore(i, None)).collect() }).await;
            let _ = this.update(cx, |f, cx| {
                f.load();
                let (ok, errs): (Vec<_>, Vec<_>) = r.into_iter().partition(|x| x.is_ok());
                match ok.len() { 0 => {} 1 => f.status = format!("Restaurado en {}", ok[0].as_ref().unwrap().display()).into(), n => f.status = format!("{n} elementos restaurados").into() }
                if !errs.is_empty() { f.alert = Some(format!("No se pudo restaurar: {}", errs.into_iter().filter_map(|e| e.err()).collect::<Vec<_>>().join(" · ")).into()); }
                f.trash_empty = trash::is_empty();
                cx.notify();
            });
        }).detach();
    }

    fn ask_empty(&mut self) {
        self.trash = trash::list();
        let n = self.trash.len();
        if n == 0 { self.status = "La Papelera ya está vacía".into(); return; }
        self.sure = Some(Sure { text: format!("¿Vaciar la Papelera? {} definitivamente y no se podrá{} recuperar.", if n == 1 { "Se eliminará 1 elemento".into() } else { format!("Se eliminarán {n} elementos") }, if n == 1 { "" } else { "n" }), files: vec![], trash: self.trash.clone() });
    }

    /// «Sí» a eliminar del todo
    fn sure_yes(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.sure.take() else { return };
        self.alert = None; self.status = "Eliminando…".into();
        cx.spawn(async move |this, cx| {
            let errs: Vec<String> = cx.background_executor().spawn(async move {
                s.files.iter().filter_map(|p| remove(p).err().map(|e| format!("«{}»: {}", p.file_name().unwrap_or_default().to_string_lossy(), if e.kind() == std::io::ErrorKind::PermissionDenied { "no tienes permiso".into() } else { e.to_string() })))
                    .chain(s.trash.iter().filter_map(|i| trash::purge(i).err())).collect()
            }).await;
            let _ = this.update(cx, |f, cx| {
                f.load(); f.trash_empty = trash::is_empty();
                f.status = if errs.is_empty() { "Eliminado" } else { "" }.into();
                if !errs.is_empty() { f.alert = Some(format!("No se pudo eliminar: {}", errs.join(" · ")).into()); }
                cx.notify();
            });
        }).detach();
    }

    fn sure_view(&self, s: &Sure, cx: &mut Context<Self>) -> impl IntoElement {
        div().id("sure-bg").absolute().inset_0().occlude().bg(gpui::rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().id("sure").w(px(440.)).rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(gpui::rgba(0xffffff1f)).shadow_lg().overflow_hidden()
                .child(div().px(px(24.)).pt(px(20.)).pb(px(22.)).flex().items_start().gap_4()
                    .child(buzz_apps::icons::icon(&["user-trash-full", "user-trash", "edit-delete"], 40., "▭"))
                    .child(div().flex_1().min_w_0().text_sm().child(s.text.clone())))
                .child(div().px(px(24.)).py(px(14.)).bg(rgb(0x202020)).flex().gap_2().justify_end()
                    .child(button("sure-yes", "Sí", Kind::Primary).on_click(cx.listener(|f, _, _, cx| { f.sure_yes(cx); cx.notify(); })))
                    .child(button("sure-no", "No", Kind::Normal).on_click(cx.listener(|f, _, _, cx| { f.sure = None; cx.notify(); })))))
    }

    /// Entradas del menú contextual de un elemento (`Some`) o del fondo de la carpeta (`None`)
    fn menu_entries(&self, item: Option<usize>) -> Vec<fluent::MenuEntry> {
        use fluent::entry;
        if self.in_trash() {
            return match item {
                Some(_) => vec![entry("restore", "undo", "Restaurar"), entry("delete", "delete", "Eliminar definitivamente").shortcut("Supr").danger(), entry("props", "info", "Propiedades").sep()],
                None => vec![entry("empty", "delete", "Vaciar Papelera de reciclaje").enabled(!self.entries.is_empty()).danger(), entry("refresh", "refresh", "Actualizar").sep()],
            };
        }
        let paste = entry("paste", "paste", "Pegar").shortcut("Ctrl+V").enabled(self.clip.is_some());
        match item.and_then(|i| self.entries.get(i)) {
            Some(_) if self.sel.len() > 1 => vec![
                entry("compress", "package", "Comprimir…"), entry("send", "forward", "Enviar a otro equipo…").sep(),
                entry("cut", "cut", "Cortar").shortcut("Ctrl+X"),
                entry("copy", "copy", "Copiar").shortcut("Ctrl+C").sep(),
                entry("delete", "delete", "Eliminar").shortcut("Supr").danger(),
                entry("props", "info", "Propiedades").sep(),
            ],
            Some(e) => {
                let arch = !e.dir && buzz_apps::archive::is_archive(&e.name);
                let mut v = vec![entry("open", "folder", "Abrir").shortcut("Intro")];
                if arch { v.push(entry("extract", "package", "Extraer todo…")); }
                v.push(entry("compress", "package", "Comprimir…"));
                if !e.dir { v.push(entry("send", "forward", "Enviar a otro equipo…")); }
                v.extend([
                entry("cut", "cut", "Cortar").shortcut("Ctrl+X").sep(),
                entry("copy", "copy", "Copiar").shortcut("Ctrl+C"),
                entry("path", "link", "Copiar como ruta de acceso"),
                entry("rename", "rename", "Cambiar nombre").shortcut("F2").sep(),
                entry("delete", "delete", "Eliminar").shortcut("Supr").danger(),
                entry("props", "info", "Propiedades").sep(),
                ]);
                v
            }
            None => vec![
                entry("view", if self.view == View::Details { "view-grid" } else { "view-list" }, if self.view == View::Details { "Ver: iconos" } else { "Ver: detalles" }),
                entry("sort", "sort", match self.sort { Sort::Name => "Ordenar por fecha", Sort::Date => "Ordenar por tipo", Sort::Kind => "Ordenar por tamaño", Sort::Size => "Ordenar por nombre" }),
                entry("refresh", "refresh", "Actualizar").sep(),
                paste.sep(),
                entry("new", "plus", "Nueva carpeta").sep(),
                entry("terminal", "run", "Abrir en Terminal"),
                entry("hidden", "eye", if self.show_hidden { "Ocultar elementos ocultos" } else { "Mostrar elementos ocultos" }),
                entry("path", "link", "Copiar ruta de esta carpeta").sep(),
            ],
        }
    }

    fn menu_action(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let item = self.menu.take().and_then(|m| m.1);
        let many = item.is_some() && self.sel.len() > 1;
        let e = item.and_then(|i| self.entries.get(i)).cloned();
        match key {
            "open" => if let Some(i) = item { self.open(i) },
            "extract" => if let Some(e) = &e { self.archive("--extract", e) },
            "compress" => { let v = self.chosen(); if let Err(err) = std::process::Command::new("buzz-archive").arg("--create").args(v.iter().map(|e| &e.path)).spawn() { self.alert = Some(format!("No se pudo abrir el gestor de comprimidos: {err}").into()); } }
            "send" => { let v = self.chosen(); if let Err(e) = std::process::Command::new("buzz-drop").args(v.iter().filter(|e| !e.dir).map(|e| &e.path)).spawn() { self.alert = Some(format!("buzz-drop: {e}").into()); } }
            "cut" => self.clip(true),
            "copy" => self.clip(false),
            "paste" => self.paste(cx),
            "rename" => self.start_rename(cx, w),
            "delete" => self.delete(false, cx),
            "restore" => { let v = self.chosen_trash(); self.restore(v, cx); }
            "empty" => self.ask_empty(),
            "path" => {
                let p = e.as_ref().map(|e| e.path.clone()).unwrap_or_else(|| self.cwd.clone());
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(p.display().to_string()));
                self.status = format!("ruta copiada: {}", p.display()).into();
            }
            "props" if many => self.open_props_many(cx),
            "props" => if let Some(e) = e {
                self.open_props(e, cx);
            },
            "view" => self.view = if self.view == View::Details { View::Icons } else { View::Details },
            "sort" => { self.sort = match self.sort { Sort::Name => Sort::Date, Sort::Date => Sort::Kind, Sort::Kind => Sort::Size, Sort::Size => Sort::Name }; self.load(); }
            "refresh" => self.load(),
            "new" => self.mkdir(),
            "hidden" => { self.show_hidden = !self.show_hidden; self.load(); }
            "terminal" => match ["buzz-terminal", "foot", "weston-terminal", "xterm"].into_iter().find(|t| which(t)) {
                Some(t) => { let _ = std::process::Command::new(t).current_dir(&self.cwd).spawn(); }
                None => self.status = "no hay terminal gráfico instalado".into(),
            },
            _ => {}
        }
    }

    /// Abre (montándolo si hace falta) o expulsa un dispositivo
    fn drive(&mut self, d: Drive, eject: bool, cx: &mut Context<Self>) {
        if self.busy.is_some() { return; }
        self.busy = Some(d.id.clone());
        self.alert = None;
        // salir de la carpeta para no ocupar nosotros mismos el disco
        if eject && d.at.as_ref().is_some_and(|a| self.cwd.starts_with(a)) { self.go(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())); }
        cx.spawn(async move |this, cx| {
            let dd = d.clone();
            let (r, v) = cx.background_executor().spawn(async move { (if eject { drives::eject(&dd).map(|_| None) } else { drives::open(&dd).map(Some) }, drives::list()) }).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = None;
                f.drives = v;
                match r {
                    Ok(Some(p)) => f.go(p),
                    Ok(None) => f.status = format!("Ya puedes desconectar {}", d.name).into(),
                    Err(e) => f.alert = Some(format!("{}: {e}", d.name).into()),
                }
                cx.notify();
            });
        }).detach();
    }

    fn open_props(&mut self, e: Entry, cx: &mut Context<Self>) {
        use std::os::unix::fs::MetadataExt;
        let owner = e.path.symlink_metadata().map(|m| format!("{} ({})", id_name("/etc/passwd", m.uid()), id_name("/etc/group", m.gid()))).unwrap_or_default();
        let p = e.path.clone();
        self.props = Some(Props { many: 0, size: (!e.dir).then_some((e.size, 1)), owner, free: None, err: None, e });
        cx.spawn(async move |this, cx| {
            let q = p.clone();
            let (size, free) = cx.background_executor().spawn(async move { (q.is_dir().then(|| dir_size(&q)), disk_space(&q)) }).await;
            let _ = this.update(cx, |f, cx| if let Some(x) = f.props.as_mut().filter(|x| x.e.path == p) { if size.is_some() { x.size = size; } x.free = free; cx.notify(); });
        }).detach();
    }

    /// Propiedades de varios a la vez: cuántos son y lo que ocupan entre todos
    fn open_props_many(&mut self, cx: &mut Context<Self>) {
        let v = self.chosen();
        let Some(first) = v.first() else { return };
        let (files, dirs) = (v.iter().filter(|e| !e.dir).count(), v.iter().filter(|e| e.dir).count());
        let e = Entry { name: format!("{files} archivos, {dirs} carpetas"), ..first.clone() };
        let p = e.path.clone();
        self.props = Some(Props { many: v.len(), e, owner: String::new(), size: None, free: None, err: None });
        cx.spawn(async move |this, cx| {
            let t = cx.background_executor().spawn(async move { v.iter().map(|e| if e.dir && !e.link { let (b, n) = dir_size(&e.path); (b, n + 1) } else { (e.size, 1) }).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)) }).await;
            let _ = this.update(cx, |f, cx| if let Some(x) = f.props.as_mut().filter(|x| x.many > 0 && x.e.path == p) { x.size = Some(t); cx.notify(); });
        }).detach();
    }

    /// Cambia permisos desde Propiedades (bits a poner o quitar)
    fn chmod(&mut self, bits: u32, on: bool) {
        use std::os::unix::fs::PermissionsExt;
        let Some(x) = self.props.as_mut() else { return };
        let mode = if on { x.e.mode | bits } else { x.e.mode & !bits } & 0o7777;
        match fs::set_permissions(&x.e.path, fs::Permissions::from_mode(mode)) {
            Ok(_) => { x.e.mode = x.e.mode & !0o7777 | mode; x.err = None; }
            Err(e) => x.err = Some(if e.kind() == std::io::ErrorKind::PermissionDenied { "Solo su propietario puede cambiar los permisos".into() } else { format!("No se pudo cambiar: {e}").into() }),
        }
        self.load();
    }

    fn props_view(&self, x: &Props, cx: &mut Context<Self>) -> impl IntoElement {
        let e = &x.e;
        let row = |k: &str, v: String| div().flex().gap_3().text_sm().child(div().w(px(130.)).flex_none().text_color(fluent::text2()).child(k.to_string())).child(div().flex_1().min_w_0().child(v));
        let size = match x.size { None => "Calculando…".to_string(), Some((b, n)) => {
            let s = format!("{} ({} bytes)", human(b), b);
            if e.dir || x.many > 0 { format!("{s} en {n}{} elementos", if n >= DIR_MAX { " o más" } else { "" }) } else { s }
        } };
        let who = |s: u32| { let m = e.mode >> s & 7; [(4, "leer"), (2, "escribir"), (1, if e.dir { "entrar" } else { "ejecutar" })].iter().filter(|b| m & b.0 != 0).map(|b| b.1).collect::<Vec<_>>().join(", ") };
        let who = |s| Some(who(s)).filter(|t| !t.is_empty()).unwrap_or_else(|| "nada".into());
        let check = |id: &'static str, label: &str, on: bool, f: Box<dyn Fn(&mut Files) + 'static>| div().id(id).flex().items_center().gap_2().text_sm().cursor_pointer().child(fluent::checkbox(on)).child(label.to_string())
            .on_click(cx.listener(move |s, _, _, cx| { f(s); cx.notify(); }));
        let (ro, ex) = (e.mode & 0o200 == 0, e.mode & 0o111 != 0);
        div().id("props-bg").absolute().inset_0().occlude().bg(gpui::rgba(0x00000080)).flex().items_center().justify_center()
            .child(div().id("props").w(px(470.)).rounded(px(8.)).bg(rgb(0x2b2b2b)).border_1().border_color(gpui::rgba(0xffffff1f)).shadow_lg().overflow_hidden()
                .on_mouse_down_out(cx.listener(|f, _, _, cx| { f.props = None; cx.notify(); }))
                .child(div().px(px(24.)).pt(px(20.)).pb(px(18.)).flex().flex_col().gap(px(9.))
                    .child(div().flex().items_center().gap_3().child(icon(e, 40.)).child(div().flex_1().min_w_0().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(e.name.clone())))
                    .child(fluent::hsep())
                    .when(x.many == 0, |d| d.child(row("Tipo", if e.link { format!("Enlace a {}", fs::read_link(&e.path).map(|p| p.display().to_string()).unwrap_or_default()) } else { kind(e) })))
                    .child(row("Ubicación", self.trash.iter().find(|t| t.path == e.path).map(|t| t.from.as_path()).unwrap_or(&e.path).parent().map(|p| p.display().to_string()).unwrap_or_else(|| "/".into())))
                    .child(row("Tamaño", size))
                    .when_some(x.free, |d, (t, f)| d.child(row("Espacio libre", format!("{} de {}", human(f), human(t)))))
                    .when(x.many == 0, |d| d.child(row("Modificado", fmt_date(e.mtime)))
                        .child(fluent::hsep())
                        .child(row("Propietario", x.owner.clone()))
                        .child(row("Puede", who(6))).child(row("Su grupo puede", who(3))).child(row("Los demás pueden", who(0))))
                    .when(!e.link && x.many == 0, |d| d.child(div().flex().gap_5().pt_1()
                        .child(check("p-ro", "Solo lectura", ro, Box::new(move |f| f.chmod(if ro { 0o200 } else { 0o222 }, ro))))
                        .when(!e.dir, |d| d.child(check("p-ex", "Se puede ejecutar", ex, Box::new(move |f| f.chmod(if ex { 0o111 } else { 0o100 }, !ex)))))))
                    .when_some(x.err.clone(), |d, t| d.child(fluent::info_bar(fluent::Severity::Error, t))))
                .child(div().px(px(24.)).py(px(14.)).bg(rgb(0x202020)).flex().justify_end().child(button("props-ok", "Aceptar", Kind::Primary).on_click(cx.listener(|f, _, _, cx| { f.props = None; cx.notify(); })))))
    }

    fn mkdir(&mut self) {
        if self.in_trash() { return; }
        let mut n = 1;
        let mut p = self.cwd.join("Nueva carpeta");
        while p.exists() { n += 1; p = self.cwd.join(format!("Nueva carpeta ({n})")); }
        self.status = match fs::create_dir(&p) { Ok(_) => format!("creada {}", p.display()), Err(e) => format!("error: {e}") }.into();
        self.load();
    }
}

/// Tamaño total de una carpeta (sin seguir enlaces; se detiene a los DIR_MAX elementos) y cuántos elementos hay
const DIR_MAX: u64 = 200_000;
fn dir_size(p: &Path) -> (u64, u64) {
    let (mut total, mut n, mut stack) = (0u64, 0u64, vec![p.to_path_buf()]);
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            n += 1; if n >= DIR_MAX { return (total, n); }
            let Ok(m) = e.path().symlink_metadata() else { continue };
            if m.is_dir() { stack.push(e.path()); } else { total += m.len(); }
        }
    }
    (total, n)
}


/// App de ArtCraft para cada tipo de documento
fn office(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "docx" | "doc" | "docm" | "dotx" | "odt" | "rtf" => "wordcraft",
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "csv" | "tsv" => "gridcraft",
        "pptx" | "ppt" | "pptm" | "ppsx" | "potx" | "odp" => "deckcraft",
        "pdf" => "pdfcraft", "psd" => "photocraft", "ai" => "vectorcraft", "dwg" | "dxf" => "cadcraft", "indd" | "idml" => "designcraft",
        _ => return None,
    })
}

fn which(b: &str) -> bool {
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| Path::new(d).join(b).is_file())
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vis = self.visible();
        let selected = self.selected;
        // en ventanas estrechas el nombre es lo primero: se quitan columnas
        let w = f32::from(window.viewport_size().width);
        let (c_date, c_kind, c_size) = (w >= 600., w >= 860., w >= 480.);
        let (chosen, drag_all) = (self.sel.clone(), self.chosen());
        let home = PathBuf::from(std::env::var("HOME").unwrap_or("/root".into()));
        // migas: desde la carpeta personal si estamos dentro, si no desde «Este equipo»
        let mut crumbs: Vec<(String, PathBuf)> = vec![];
        let bin = self.in_trash();
        if bin { crumbs.push(("Papelera de reciclaje".into(), BIN.into())); }
        else if let Ok(rel) = self.cwd.strip_prefix(&home) {
            crumbs.push(("Inicio".into(), home.clone()));
            let mut acc = home.clone();
            for c in rel.components() { acc.push(c); crumbs.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone())); }
        } else {
            crumbs.push(("Este equipo".into(), PathBuf::from("/")));
            let mut acc = PathBuf::from("/");
            for c in self.cwd.components().skip(1) { acc.push(c); crumbs.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone())); }
        }
        let folder_name = crumbs.last().map(|c| c.0.clone()).unwrap_or_default();
        let total: u64 = self.entries.iter().filter(|e| !e.dir).map(|e| e.size).sum();
        let sel_entry = selected.and_then(|i| self.entries.get(i)).cloned();
        let quick: Vec<(&str, &[&str], PathBuf)> = <Vec<(&str, &[&str], PathBuf)>>::from([
            ("Escritorio", &["user-desktop", "folder"][..], buzz_apps::user_dir("DESKTOP")),
            ("Descargas", &["folder-download", "folder"], buzz_apps::user_dir("DOWNLOAD")),
            ("Documentos", &["folder-documents", "folder"], buzz_apps::user_dir("DOCUMENTS")),
            ("Imágenes", &["folder-pictures", "folder"], buzz_apps::user_dir("PICTURES")),
            ("Música", &["folder-music", "folder"], buzz_apps::user_dir("MUSIC")),
            ("Vídeos", &["folder-videos", "folder"], buzz_apps::user_dir("VIDEOS")),
            ("TwoDrive", &["folder-cloud", "folder-remote", "folder"], cloud_dir()),
        ]).into_iter().filter(|q| q.2.is_dir() && q.2 != home).collect();
        let system: Vec<(&str, &[&str], PathBuf)> = vec![
            ("Este equipo", &["computer", "drive-harddisk-system"], "/".into()),
            ("Paquetes", &["package-x-generic"], "/var/lib/bpm".into()),
            ("Configuración (/etc)", &["folder-system", "folder"], "/etc".into()),
        ];
        let cwd = self.cwd.clone();
        let sort = self.sort;
        let view = self.view;
        let has_clip = self.clip.is_some();
        let has_sel = sel_entry.is_some();
        let cmd_dim = |on: bool| if on { theme::text() } else { fluent::text3() };

        let nav = |id: (&'static str, usize), label: &str, names: &[&str], p: PathBuf, cx: &mut Context<Self>| {
            let on = cwd == p;
            drop_zone(fluent::nav_item(id, buzz_apps::icons::icon(names, 18., "▰"), label.to_string(), on), p.clone(), cx)
                .on_click(cx.listener(move |f, _, _, cx| { f.go(p.clone()); cx.notify(); }))
        };

        root()
            .track_focus(&self.filter.focus)
            .on_key_down(cx.listener(|f, ev: &KeyDownEvent, w, cx| {
                let k = ev.keystroke.key.as_str();
                let ctrl = ev.keystroke.modifiers.control;
                if let Some(n) = f.net.as_mut() { match k {
                    "escape" => { f.net = None; f.filter.focus.focus(w, cx); } "enter" => f.net_go(cx),
                    "tab" => { let i = n.f.iter().position(|x| x.focus.is_focused(w)).unwrap_or(0); n.f[(i + if ev.keystroke.modifiers.shift { 3 } else { 1 }) % 4].focus.focus(w, cx); }
                    _ => if let Some(x) = n.f.iter_mut().find(|x| x.focus.is_focused(w)) { x.key(ev); } } }
                else if f.addr.is_some() { f.addr_key(ev, w, cx); }
                else if ctrl && k == "l" { f.edit_addr(w, cx); }
                else if f.sure.is_some() { match k { "enter" => f.sure_yes(cx), "escape" | "n" => f.sure = None, "s" => f.sure_yes(cx), _ => {} } }
                else if f.props.is_some() { if k == "escape" || k == "enter" { f.props = None; } }
                else if f.menu.is_some() && k == "escape" { f.menu = None; }
                else if f.renaming.is_some() {
                    match k { "enter" => { f.finish_rename(); f.filter.focus.focus(w, cx); } "escape" => { f.renaming = None; f.filter.focus.focus(w, cx); } _ => { if let Some(r) = f.renaming.as_mut() { r.key(ev); } } }
                } else if ctrl && k == "c" { f.clip(false); }
                else if ctrl && k == "x" { f.clip(true); }
                else if ctrl && k == "v" { f.paste(cx); }
                else if ctrl && k == "z" { let v = std::mem::take(&mut f.undo); f.restore(v, cx); }
                else {
                    match k {
                        "a" if ctrl => { f.sel = f.visible().iter().map(|v| v.0).collect(); f.selected = f.sel.first().copied(); f.anchor = f.selected; }
                        "left" | "right" if f.view == View::Icons => f.step(if k == "left" { "up" } else { "down" }, ev.keystroke.modifiers.shift),
                        "up" | "down" | "home" | "end" => f.step(k, ev.keystroke.modifiers.shift),
                        "escape" if f.filter.text.is_empty() => f.unselect(),
                        "enter" => if let Some(i) = f.selected { f.open(i) } else { f.deep_find(cx) },
                        "delete" => f.delete(ev.keystroke.modifiers.shift, cx),
                        "f2" => f.start_rename(cx, w),
                        "backspace" if f.filter.text.is_empty() => f.back(),
                        _ => { if f.filter.key(ev) { f.unselect(); f.deep_end(); } }
                    }
                }
                cx.notify();
            }))
            // barra de dirección
            .child(div().flex().items_center().gap_1().px_3().pt_2().pb_2()
                .child(fluent::command("back", "back", None).text_color(cmd_dim(!self.history.is_empty())).on_click(cx.listener(|f, _, _, cx| { f.back(); cx.notify(); })))
                .child(fluent::command("fwd", "forward", None).text_color(cmd_dim(!self.forward.is_empty())).on_click(cx.listener(|f, _, _, cx| { f.fwd(); cx.notify(); })))
                .child(fluent::command("up", "up", None).on_click(cx.listener(|f, _, _, cx| { if let Some(p) = f.cwd.parent().filter(|_| !f.in_trash()).map(Path::to_path_buf) { f.go(p); cx.notify(); } })))
                .child(fluent::command("reload", "refresh", None).on_click(cx.listener(|f, _, _, cx| { f.load(); cx.notify(); })))
                .child(div().flex_1().h(px(32.)).ml_1().flex().items_center().gap_1().px_2().rounded(px(4.)).bg(rgb(if self.addr.is_some() { 0x1c1c1c } else { 0x2d2d2d })).border_1().border_color(fluent::stroke()).overflow_hidden()
                    .id("addr").cursor_text()
                    .when(self.addr.is_none(), |d| d.on_click(cx.listener(|f, _, w, cx| { f.edit_addr(w, cx); cx.notify(); })))
                    .child(buzz_apps::icons::icon(&["folder"], 16., "▰"))
                    .when_some(self.addr.as_ref(), |d, f| d.border_b_2().border_color(theme::accent())
                        .on_mouse_down_out(cx.listener(|f, _, w, cx| { f.addr = None; f.filter.focus.focus(w, cx); cx.notify(); }))
                        .child(f.inline(window).flex_1()))
                    .when(self.addr.is_none(), |d| d.children(crumbs.into_iter().enumerate().map(|(i, (label, p))| {
                        div().flex().items_center().gap_1()
                            .child(glyph("chevron-right", 12.).text_color(fluent::text2()))
                            .child(drop_zone(div().id(("crumb", i)).px_1().rounded(px(3.)), p.clone(), cx).cursor_pointer().text_sm().hover(|s| s.bg(fluent::subtle())).child(label)
                                .on_click(cx.listener(move |f, _, _, cx| { cx.stop_propagation(); f.go(p.clone()); cx.notify(); })))
                    }))))
                .child(div().ml_1().child(fluent::search_box(&self.filter, window))))
            // barra de comandos
            .child(div().flex().items_center().gap_1().px_3().pb_2().border_b_1().border_color(fluent::stroke())
                .when(bin, |d| d
                    .child(fluent::command("empty", "delete", Some("Vaciar Papelera de reciclaje")).text_color(cmd_dim(!self.entries.is_empty())).on_click(cx.listener(|f, _, _, cx| { f.ask_empty(); cx.notify(); })))
                    .child(fluent::command("restore", "undo", Some(if has_sel { "Restaurar lo seleccionado" } else { "Restaurar todo" })).text_color(cmd_dim(!self.entries.is_empty())).on_click(cx.listener(|f, _, _, cx| { let v = if f.sel.is_empty() { f.trash.clone() } else { f.chosen_trash() }; f.restore(v, cx); cx.notify(); })))
                    .child(fluent::vsep()))
                .when(!bin, |d| d
                    .child(fluent::command("new", "plus", Some("Nueva carpeta")).on_click(cx.listener(|f, _, _, cx| { f.mkdir(); cx.notify(); })))
                    .child(fluent::vsep())
                    .child(fluent::command("cut", "cut", None).text_color(cmd_dim(has_sel)).on_click(cx.listener(|f, _, _, cx| { f.clip(true); cx.notify(); })))
                    .child(fluent::command("copy", "copy", None).text_color(cmd_dim(has_sel)).on_click(cx.listener(|f, _, _, cx| { f.clip(false); cx.notify(); })))
                    .child(fluent::command("paste", "paste", None).text_color(cmd_dim(has_clip)).on_click(cx.listener(|f, _, _, cx| { f.paste(cx); cx.notify(); })))
                    .child(fluent::command("rename", "rename", None).text_color(cmd_dim(has_sel)).on_click(cx.listener(|f, _, w, cx| { f.start_rename(cx, w); cx.notify(); })))
                    .child(fluent::command("del", "delete", None).text_color(cmd_dim(has_sel)).on_click(cx.listener(|f, _, _, cx| { f.delete(false, cx); cx.notify(); })))
                    .child(fluent::vsep()))
                .child(fluent::command("sort", "sort", Some(match sort { Sort::Name => "Ordenar: nombre", Sort::Date => "Ordenar: fecha", Sort::Kind => "Ordenar: tipo", Sort::Size => "Ordenar: tamaño" }))
                    .on_click(cx.listener(|f, _, _, cx| { f.sort = match f.sort { Sort::Name => Sort::Date, Sort::Date => Sort::Kind, Sort::Kind => Sort::Size, Sort::Size => Sort::Name }; f.load(); cx.notify(); })))
                .child(fluent::command("view", if view == View::Details { "view-list" } else { "view-grid" }, Some(if view == View::Details { "Ver: detalles" } else { "Ver: iconos" }))
                    .on_click(cx.listener(|f, _, _, cx| { f.view = if f.view == View::Details { View::Icons } else { View::Details }; cx.notify(); })))
                .child(div().flex_1())
                .child(fluent::command("hidden", "eye", Some(if self.show_hidden { "Ocultar ocultos" } else { "Mostrar ocultos" }))
                    .on_click(cx.listener(|f, _, _, cx| { f.show_hidden = !f.show_hidden; f.load(); cx.notify(); }))))
            .when_some(self.renaming.as_ref(), |d, r| d.child(div().flex().items_center().gap_3().px_4().py_2().border_b_1().border_color(fluent::stroke()).text_sm()
                .child(glyph("rename", 16.)).child("Nuevo nombre:").child(r.render(window))
                .child(div().text_xs().text_color(fluent::text2()).child("Intro para aceptar · Esc para cancelar"))))
            .when_some(self.alert.clone(), |d, t| d.child(div().id("alert").px_3().py_2().cursor_pointer().child(fluent::info_bar(fluent::Severity::Error, t)).on_click(cx.listener(|f, _, _, cx| { f.alert = None; cx.notify(); }))))
            .when_some(self.props.as_ref(), |d, x| d.child(gpui::deferred(self.props_view(x, cx)).with_priority(5)))
            .when_some(self.net.as_ref(), |d, x| d.child(gpui::deferred(self.net_view(x, window, cx)).with_priority(6)))
            .when_some(self.sure.as_ref(), |d, x| d.child(gpui::deferred(self.sure_view(x, cx)).with_priority(6)))
            .child(div().flex().flex_1().min_h_0()
                // panel de navegación
                .child(div().id("nav").w(px(230.)).flex_none().flex().flex_col().gap(px(2.)).px_2().py_2().overflow_y_scroll()
                    .child(nav(("nav", 0), "Inicio", &["user-home", "folder-home"], home.clone(), cx))
                    .child(fluent::hsep())
                    .children(quick.into_iter().enumerate().map(|(i, (l, n, p))| nav(("quick", i), l, n, p, cx)))
                    .child(fluent::hsep())
                    .children(system.into_iter().enumerate().map(|(i, (l, n, p))| nav(("sys", i), l, n, p, cx)))
                    .child(nav(("trash", 0), "Papelera de reciclaje", if self.trash_empty { &["user-trash", "edit-delete"] } else { &["user-trash-full", "user-trash"] }, BIN.into(), cx))
                    .child(fluent::nav_item("net-add", buzz_apps::icons::icon(&["network-workgroup", "folder-remote", "folder"], 18., "▰"), "Carpeta de red…", false).on_click(cx.listener(|f, _, w, cx| { f.net_open(None, w, cx); cx.notify(); })))
                    .when(!self.drives.is_empty(), |d| d.child(fluent::hsep()))
                    .children(self.drives.iter().enumerate().map(|(i, dr)| {
                        let on = dr.at.as_ref().is_some_and(|a| cwd.starts_with(a));
                        let (d1, d2, busy) = (dr.clone(), dr.clone(), self.busy.as_ref() == Some(&dr.id));
                        let names: &[&str] = if dr.id.starts_with("smb:") { &["folder-remote", "network-workgroup", "folder"] } else if dr.phone { &["phone", "smartphone", "multimedia-player"] } else { &["drive-removable-media-usb-pendrive", "drive-removable-media-usb", "drive-removable-media", "drive-harddisk"] };
                        let item = fluent::nav_item(("drive", i), buzz_apps::icons::icon(names, 18., "▰"), "", on);
                        (match &dr.at { Some(a) => drop_zone(item, a.clone(), cx), None => item })
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(if busy { "Un momento…".to_string() } else { dr.name.clone() }))
                            .when(dr.at.is_some(), |d| d.child(div().id(("eject", i)).size(px(24.)).flex_none().rounded(px(4.)).flex().items_center().justify_center().hover(|s| s.bg(fluent::subtle_strong()))
                                .child(glyph("eject", 14.)).on_click(cx.listener(move |f, _, _, cx| { cx.stop_propagation(); f.drive(d2.clone(), true, cx); }))))
                            .on_click(cx.listener(move |f, _, _, cx| f.drive(d1.clone(), false, cx)))
                    })))
                // contenido
                .child(div().id("content").flex().flex_col().flex_1().min_w_0().bg(fluent::layer()).rounded_tl(px(8.)).border_t_1().border_l_1().border_color(fluent::stroke())
                    .on_drop(cx.listener(|f, d: &gpui::ExternalPaths, _, cx| { let c = f.cwd.clone(); f.transfer(d.paths().to_vec(), c, Some(false), cx); }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(|f, ev: &gpui::MouseDownEvent, _, cx| {
                        f.unselect(); f.menu = Some((ev.position, None)); cx.notify();
                    }))
                    .when(!self.filter.text.trim().is_empty() && !bin, |d| d.child(div().id("deep").flex().items_center().gap_2().h(px(34.)).px_4().text_sm().border_b_1().border_color(fluent::stroke()).child(glyph("search", 14.)).map(|d| match &self.deep {
                        None => d.cursor_pointer().text_color(theme::accent()).child("Buscar también en las subcarpetas y dentro de los archivos (Intro)").on_click(cx.listener(|f, _, _, cx| { f.deep_find(cx); cx.notify(); })),
                        Some(p) => d.text_color(fluent::text2()).child(if p.done { if self.entries.len() >= buzz_apps::find::LIMIT { format!("Los primeros {} resultados", self.entries.len()) } else { let n = self.entries.len(); format!("{n} resultado{} en nombres y contenido", if n == 1 { "" } else { "s" }) } } else { format!("Buscando… {} resultados", self.entries.len()) }) })))
                    .when(vis.is_empty(), |d| d.child(div().flex_1().flex().items_center().justify_center().text_sm().text_color(fluent::text2())
                        .child(if self.filter.text.is_empty() { if bin { "La Papelera está vacía.".to_string() } else { "Esta carpeta está vacía.".to_string() } } else { if self.deep.as_ref().is_some_and(|d| !d.done) { "Buscando…" } else { "Ningún elemento coincide con la búsqueda." }.to_string() })))
                    .when(!vis.is_empty() && view == View::Details, |d| {
                        let (vis, chosen, drag_all) = (vis.clone(), chosen.clone(), drag_all.clone());
                        d.child(div().flex().h(px(32.)).items_center().px_4().text_xs().text_color(fluent::text2()).border_b_1().border_color(fluent::stroke())
                            .child(div().flex_1().child("Nombre")).when(c_date, |d| d.child(col_sep()).child(div().w(px(150.)).pl_2().child(if bin { "Fecha de eliminación" } else { "Fecha de modificación" })))
                            .when(c_kind, |d| d.child(col_sep()).child(div().w(px(170.)).pl_2().child(if bin { "Ubicación original" } else if self.deep.is_some() { "Carpeta" } else { "Tipo" }))).when(c_size, |d| d.child(col_sep()).child(div().w(px(90.)).pl_2().child("Tamaño"))))
                        .child(uniform_list("files", vis.len(), cx.processor(move |_f, range: std::ops::Range<usize>, _w, cx| {
                            range.map(|row| {
                                let (i, e) = vis[row].clone();
                                let sel = chosen.contains(&i);
                                div().id(("f", i)).w_full().h(px(32.)).flex().items_center().mx_1().px_3().rounded(px(4.)).text_sm().cursor_pointer()
                                    .when(sel, |d| d.bg(fluent::subtle_strong()))
                                    .hover(|s| s.bg(fluent::subtle()))
                                    .on_click(cx.listener(move |f, ev: &gpui::ClickEvent, _, cx| {
                                        f.click(i, ev);
                                        cx.notify();
                                    }))
                                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |f, ev: &gpui::MouseDownEvent, _, cx| {
                                        if !f.sel.contains(&i) { f.pick(i, false, false); } f.selected = Some(i); f.menu = Some((ev.position, Some(i))); cx.stop_propagation(); cx.notify();
                                    }))
                                    .on_drag(Dragged(if sel { drag_all.clone() } else { vec![e.clone()] }), |d, _, _, cx| { let e = d.0.clone(); cx.new(|_| Ghost(e)) })
                                    // al salir de la ventana pasa a ser un arrastre del sistema: lo reciben las demás apps
                                    .external_drag_payload(|d: &Dragged, _, _| Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(d.0.iter().map(|e| (e.path.clone(), e.dir))))))
                                    .map(|d| if e.dir { drop_zone(d, e.path.clone(), cx) } else { d })
                                    .child(div().flex().flex_1().items_center().gap_2().overflow_hidden().child(icon(&e, 18.)).child(e.name.clone()))
                                    .when(c_date, |d| d.child(div().w(px(150.)).pl_3().text_color(fluent::text2()).child(fmt_date(e.mtime))))
                                    .when(c_kind, |d| d.child(div().w(px(170.)).pl_3().text_color(fluent::text2()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(_f.trash.iter().filter(|_| bin).find(|t| t.path == e.path).and_then(|t| t.from.parent()).map(|p| p.display().to_string()).or_else(|| _f.deep.as_ref().and_then(|_| e.path.parent()).map(|p| { let r = p.strip_prefix(&_f.cwd).unwrap_or(p); if r.as_os_str().is_empty() { "Esta carpeta".into() } else { r.display().to_string() } })).unwrap_or_else(|| kind(&e)))))
                                    .when(c_size, |d| d.child(div().w(px(90.)).pl_3().text_color(fluent::text2()).child(if e.dir { String::new() } else { human(e.size) })))
                            }).collect()
                        })).track_scroll(&self.scroll).flex_1())
                    })
                    .when(!vis.is_empty() && view == View::Icons, |d| d.child(div().id("grid").flex_1().overflow_y_scroll().p_3()
                        .child(div().flex().flex_wrap().gap_1().children(vis.iter().cloned().map(|(i, e)| {
                            let sel = chosen.contains(&i);
                            div().id(("g", i)).w(px(108.)).h(px(116.)).flex().flex_col().items_center().gap_2().pt_3().px_1().rounded(px(4.)).cursor_pointer()
                                .when(sel, |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                                .on_click(cx.listener(move |f, ev: &gpui::ClickEvent, _, cx| {
                                    f.click(i, ev);
                                    cx.notify();
                                }))
                                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |f, ev: &gpui::MouseDownEvent, _, cx| {
                                    if !f.sel.contains(&i) { f.pick(i, false, false); } f.selected = Some(i); f.menu = Some((ev.position, Some(i))); cx.stop_propagation(); cx.notify();
                                }))
                                .on_drag(Dragged(if sel { drag_all.clone() } else { vec![e.clone()] }), |d, _, _, cx| { let e = d.0.clone(); cx.new(|_| Ghost(e)) })
                                    // al salir de la ventana pasa a ser un arrastre del sistema: lo reciben las demás apps
                                    .external_drag_payload(|d: &Dragged, _, _| Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(d.0.iter().map(|e| (e.path.clone(), e.dir))))))
                                .map(|d| if e.dir { drop_zone(d, e.path.clone(), cx) } else { d })
                                .child(icon(&e, 56.))
                                .child(div().text_xs().text_center().w_full().overflow_hidden().child(e.name.clone()))
                        })))))))
            // barra de estado
            .child(div().flex().items_center().gap_3().h(px(30.)).px_4().text_xs().text_color(fluent::text2())
                .child(format!("{} elementos", self.entries.len()))
                .when_some(sel_entry.clone(), |d, e| d.child(fluent::vsep()).child(if chosen.len() > 1 { format!("{} elementos seleccionados  {}", chosen.len(), human(chosen.iter().filter_map(|i| self.entries.get(*i)).filter(|e| !e.dir).map(|e| e.size).sum())) }
                    else { format!("1 elemento seleccionado{}", if e.dir { String::new() } else { format!("  {}", human(e.size)) }) }))
                .when(!self.status.is_empty(), |d| d.child(fluent::vsep()).child(self.status.to_string()))
                .child(div().flex_1())
                .child(format!("{} en archivos · {}", human(total), folder_name))
                .child(fluent::command("v-det", "view-list", None).when(view == View::Details, |d| d.bg(fluent::subtle()))
                    .on_click(cx.listener(|f, _, _, cx| { f.view = View::Details; cx.notify(); })))
                .child(fluent::command("v-ico", "view-grid", None).when(view == View::Icons, |d| d.bg(fluent::subtle()))
                    .on_click(cx.listener(|f, _, _, cx| { f.view = View::Icons; cx.notify(); }))))
            .when_some(self.menu, |d, (pos, item)| {
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(pos, self.menu_entries(item),
                    move |k, w, cx| a.update(cx, |f, cx| { f.menu_action(k, w, cx); cx.notify(); }),
                    move |_, cx| b.update(cx, |f, cx| { f.menu = None; cx.notify(); })))
            })
    }
}

fn col_sep() -> gpui::Div { div().w(px(1.)).h(px(16.)).bg(fluent::stroke()) }

fn main() {
    // desde el escritorio: a la Papelera sin abrir ventana; si no se puede, se avisa
    let a: Vec<_> = std::env::args_os().skip(1).collect();
    if a.first().is_some_and(|x| x == "--to-trash") {
        for p in &a[1..] {
            let e = match trash::put(Path::new(p)) { Ok(_) => continue, Err(trash::Why::NoTrash) => "este disco no tiene Papelera. Elimínalo desde el Explorador de archivos".to_string(), Err(trash::Why::Err(e)) => e.to_string() };
            let n = Path::new(p).file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _ = std::process::Command::new("notify-send").args(["-a", "Papelera de reciclaje", &format!("No se pudo eliminar «{n}»"), &e]).status();
        }
        return;
    }
    run_app("Explorador de archivos", 1100., 680., |w, cx| {
        let f = Files::new(cx);
        f.filter.focus.focus(w, cx);
        f
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rutas_escritas() {
        let c = Path::new("/usr/share");
        assert_eq!(expand("/etc", c), Path::new("/etc"));
        assert_eq!(expand("../lib", c), Path::new("/usr/lib"));
        assert_eq!(expand(" \"/usr//bin/\" ", c), Path::new("/usr/bin"));
        assert_eq!(expand("~/x", c), PathBuf::from(std::env::var_os("HOME").unwrap()).join("x"));
        let t = std::env::temp_dir().join(format!("buzz-addr-{}", std::process::id()));
        for d in ["musica", "muestras", "único"] { fs::create_dir_all(t.join(d)).unwrap(); }
        assert_eq!(complete("m", &t).as_deref(), Some("mu"));
        assert_eq!(complete("mus", &t).as_deref(), Some("musica/"));
        assert_eq!(complete("ún", &t).as_deref(), Some("único/"));
        assert_eq!(complete("zz", &t), None);
        assert_eq!(fmt_date(parse_when("2026-12-19T09:05:07")), "19/12/2026 09:05");
        assert_eq!(fmt_date(parse_when("2028-02-29T23:59:00")), "29/02/2028 23:59");
        fs::remove_dir_all(&t).unwrap();
    }
    #[test]
    fn pasar_archivos() {
        let t = std::env::temp_dir().join(format!("buzz-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("a/b")).unwrap(); fs::create_dir(t.join("c")).unwrap();
        fs::write(t.join("x.txt"), "uno").unwrap(); fs::write(t.join("c/x.txt"), "dos").unwrap();
        // ni dentro de sí misma ni de una hija: se quedaría copiando sin fin
        assert!(transfer(&t.join("a"), &t.join("a/b"), Some(false)).is_err());
        assert!(transfer(&t.join("a"), &t.join("a"), Some(true)).is_err());
        // soltar donde ya está no hace nada
        assert_eq!(transfer(&t.join("x.txt"), &t, None), Ok(false));
        // no pisa al que ya existe
        assert_eq!(transfer(&t.join("x.txt"), &t.join("c"), None), Ok(true));
        assert!(!t.join("x.txt").exists());
        assert_eq!((fs::read_to_string(t.join("c/x.txt")).unwrap(), fs::read_to_string(t.join("c/x (2).txt")).unwrap()), ("dos".into(), "uno".into()));
        assert_eq!(transfer(&t.join("c"), &t.join("a"), Some(false)), Ok(true));
        assert!(t.join("c/x.txt").exists() && t.join("a/c/x (2).txt").exists());
        fs::remove_dir_all(&t).unwrap();
    }
}

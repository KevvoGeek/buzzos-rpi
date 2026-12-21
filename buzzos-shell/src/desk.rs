//! Iconos del escritorio: la Papelera y lo que haya en la carpeta Escritorio. Se arrastran a una cuadrícula y se
//! recuerda dónde está cada uno (~/.config/buzz-shell/escritorio, «columna fila nombre»)
use super::*;
use std::{collections::{BTreeMap, HashSet}, path::PathBuf};

/// La Papelera no puede llamarse como ningún archivo
const TRASH: &str = "/";
const W: i32 = 92;
const H: i32 = 96;
const MARGIN: i32 = 12;
const STEP: (i32, i32) = (100, 104);

pub struct Icon { key: String, dir: bool, cell: (i32, i32), sig: String, pub buf: MemoryRenderBuffer }
struct Drag { key: String, off: (i32, i32), start: (i32, i32), at: (i32, i32), moved: bool }
#[derive(Default)]
pub struct Desk { icons: Vec<Icon>, files: Vec<(String, bool)>, pos: Option<BTreeMap<String, (i32, i32)>>, pub sel: Option<String>, drag: Option<Drag>, sig: String, stamp: String, click: Option<(String, Instant)> }

fn file() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/buzz-shell/escritorio") }
/// La carpeta Escritorio; nada si el usuario la ha apuntado a su carpeta personal
pub fn folder() -> Option<PathBuf> { let d = crate::userdirs::dir("DESKTOP"); (Some(d.as_os_str()) != std::env::var_os("HOME").as_deref()).then_some(d) }
fn load() -> BTreeMap<String, (i32, i32)> {
    std::fs::read_to_string(file()).unwrap_or_default().lines().filter_map(|l| { let mut f = l.splitn(3, ' '); Some(((f.next()?.parse().ok()?, f.next()?.parse().ok()?), f.next()?.to_string())) }).map(|(c, n)| (n, c)).collect()
}
fn save(p: &BTreeMap<String, (i32, i32)>) {
    let t: String = p.iter().filter(|(n, _)| !n.contains('\n')).map(|(n, c)| format!("{} {} {n}\n", c.0, c.1)).collect();
    let f = file(); let tmp = f.with_extension("tmp");
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    if std::fs::write(&tmp, t).is_ok() { let _ = std::fs::rename(tmp, f); }
}
fn origin(c: (i32, i32)) -> (i32, i32) { (MARGIN + c.0 * STEP.0, MARGIN + c.1 * STEP.1) }

/// Columnas y filas que caben encima de la barra de tareas
fn grid(size: (i32, i32)) -> (i32, i32) { (((size.0 - MARGIN) / STEP.0).max(1), ((size.1 - TB_H - MARGIN) / STEP.1).max(1)) }

/// Reparte los iconos: cada uno en su sitio guardado y, los demás, en el primer hueco (de arriba abajo, como en Windows).
/// Si la pantalla es más pequeña y un sitio no cabe, se coloca en otro pero se conserva el guardado
fn arrange(keys: &[&str], pos: &mut BTreeMap<String, (i32, i32)>, (cols, rows): (i32, i32)) -> Vec<(i32, i32)> {
    let mut used = HashSet::new();
    let mut out: Vec<Option<(i32, i32)>> = keys.iter().map(|k| pos.get(*k).copied().filter(|c| (0..cols).contains(&c.0) && (0..rows).contains(&c.1) && used.insert(*c))).collect();
    let mut free = (0..cols).flat_map(|x| (0..rows).map(move |y| (x, y)));
    for (k, o) in keys.iter().zip(out.iter_mut()).filter(|x| x.1.is_none()) {
        let c = free.find(|c| !used.contains(c)).unwrap_or((cols - 1, rows - 1));
        used.insert(c); *o = Some(c);
        pos.entry(k.to_string()).or_insert(c);
    }
    out.into_iter().flatten().collect()
}
/// El hueco libre más cercano a donde se ha soltado
fn nearest(x: i32, y: i32, used: &HashSet<(i32, i32)>, (cols, rows): (i32, i32)) -> Option<(i32, i32)> {
    (0..cols).flat_map(|c| (0..rows).map(move |r| (c, r))).filter(|c| !used.contains(c)).min_by_key(|c| { let o = origin(*c); (o.0 - x).pow(2) + (o.1 - y).pow(2) })
}

fn icon_names(name: &str, dir: bool) -> &'static [&'static str] {
    if dir { return &["folder", "inode-directory"]; }
    let e = name.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
    match e.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "ico" | "heic" | "avif" => &["image-x-generic", "image-png"],
        "mp3" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "wav" | "aiff" => &["audio-x-generic"],
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "m4v" | "mpg" | "flv" => &["video-x-generic"],
        "pdf" => &["application-pdf"],
        "exe" | "msi" | "bat" | "lnk" => &["application-x-ms-dos-executable", "application-x-executable"],
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "zst" | "bz2" | "tgz" | "txz" | "bpk" | "iso" => &["package-x-generic", "application-zip"],
        "doc" | "docx" | "odt" | "rtf" => &["x-office-document", "application-msword"],
        "xls" | "xlsx" | "ods" | "csv" => &["x-office-spreadsheet"],
        "ppt" | "pptx" | "odp" => &["x-office-presentation"],
        "html" | "htm" => &["text-html", "text-x-generic"],
        _ => &["text-x-generic", "text-plain"],
    }
}

impl Shell {
    /// ¿Ha cambiado la carpeta Escritorio? (cada 2 s)
    pub(super) fn desk_scan(&mut self) {
        let Some(d) = folder() else { self.desk.files.clear(); return };
        let st = format!("{d:?}{:?}", std::fs::metadata(&d).and_then(|m| m.modified()).ok());
        if st == self.desk.stamp { return; }
        self.desk.stamp = st;
        let mut v: Vec<(String, bool)> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir()))).filter(|e| !e.0.starts_with('.')).take(300).collect();
        v.sort_by_key(|e| (!e.1, e.0.to_lowercase()));
        self.desk.files = v; self.dirty = true;
    }

    /// Coloca y dibuja los iconos; solo se rehace lo que haya cambiado
    pub(super) fn draw_desk(&mut self) {
        // recién arrancado: primero hay que saber qué archivos hay y cuánto mide la pantalla
        if self.size.0 <= 0 { return; }
        if self.desk.stamp.is_empty() { self.desk_scan(); }
        let sig = format!("{:?}{:?}{}{}{:?}", self.desk.files, self.desk.sel, self.trash_full, self.cfg_sig, self.size);
        if sig == self.desk.sig { return; }
        self.desk.sig = sig;
        let mut pos = self.desk.pos.take().unwrap_or_else(load);
        let before = pos.clone();
        let mut items = vec![(TRASH.to_string(), false)]; items.extend(self.desk.files.iter().cloned());
        // el sitio de lo que ya no está se conserva (puede volver de la Papelera), salvo que se acumulen demasiados
        if pos.len() > 1000 { pos.retain(|k, _| items.iter().any(|i| &i.0 == k)); }
        let cells = arrange(&items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), &mut pos, grid(self.size));
        if pos != before { save(&pos); }
        self.desk.pos = Some(pos);
        let mut old = std::mem::take(&mut self.desk.icons);
        for ((key, dir), cell) in items.into_iter().zip(cells) {
            let sel = self.desk.sel.as_ref() == Some(&key);
            let sig = format!("{sel}{dir}{}{}", key == TRASH && self.trash_full, self.cfg_sig);
            let buf = match old.iter().position(|i| i.key == key && i.sig == sig) { Some(i) => old.swap_remove(i).buf, None => self.draw_icon(&key, dir, sel) };
            self.desk.icons.push(Icon { key, dir, cell, sig, buf });
        }
    }
    fn draw_icon(&mut self, key: &str, dir: bool, sel: bool) -> MemoryRenderBuffer {
        let (w, h) = (W as f32, H as f32);
        let mut pm = Pixmap::new(W as u32, H as u32).unwrap();
        if sel { round_rect(&mut pm, 0.0, 0.0, w, h, 4.0, rgba(0xffffff, 0.16)); round_rect_stroke(&mut pm, 0.5, 0.5, w - 1.0, h - 1.0, 4.0, rgba(0xffffff, 0.22), 1.0); }
        let names: &[&str] = if key != TRASH { icon_names(key, dir) } else if self.trash_full { &["user-trash-full", "user-trash"] } else { &["user-trash", "edit-delete"] };
        // acceso directo de un programa de Windows: su icono y su nombre, sin «.desktop»
        let link = key.strip_suffix(".desktop").filter(|_| folder().is_some_and(|f| crate::winapps::shortcut(&f.join(key)).is_some()));
        let app = link.and_then(|n| self.apps.iter().position(|a| a.id.starts_with("win:") && a.name == n));
        if let Some(n) = link { self.icon(&mut pm, app, n, w / 2.0 - 24.0, 8.0, 48.0); } else { self.themed(&mut pm, names, w / 2.0 - 24.0, 8.0, 48.0); }
        let key = link.unwrap_or(key);
        let lines = if key == TRASH { vec!["Papelera de".to_string(), "reciclaje".into()] } else { self.two_lines(key, w - 6.0) };
        for (i, t) in lines.iter().enumerate() {
            let y = 72.0 + i as f32 * 15.0;
            // sombra, para que se lea sobre cualquier fondo
            for (dx, dy) in [(0.0, 1.0), (1.0, 1.0), (-1.0, 1.0), (0.0, 2.0)] { self.fonts.draw_centered(&mut pm, t, w / 2.0 + dx, y + dy, 12.0, false, 0x000000); }
            self.fonts.draw_centered(&mut pm, t, w / 2.0, y, 12.0, false, 0xffffff);
        }
        to_buffer(&pm)
    }
    /// El nombre en dos líneas como mucho: corta por un espacio si puede
    fn two_lines(&mut self, name: &str, max: f32) -> Vec<String> {
        if self.fonts.width(name, 12.0, false) <= max { return vec![name.to_string()]; }
        let mut cut = 0; let mut space = 0;
        for (i, c) in name.char_indices() {
            let end = i + c.len_utf8();
            if self.fonts.width(&name[..end], 12.0, false) > max { break; }
            cut = end; if c == ' ' || c == '-' || c == '_' { space = end; }
        }
        let at = if space > 0 { space } else { cut.max(name.chars().next().map_or(0, |c| c.len_utf8())) };
        let rest = name[at..].trim_start().to_string();
        vec![name[..at].trim_end().to_string(), self.fonts.ellipsize(&rest, 12.0, false, max)]
    }

    /// Lo que hay que pintar, de delante hacia atrás: el que se arrastra va encima
    pub fn desk_layers(&self) -> impl Iterator<Item = (&MemoryRenderBuffer, i32, i32)> {
        let held = self.desk.drag.as_ref().filter(|d| d.moved);
        let first = held.and_then(|d| self.desk.icons.iter().find(|i| i.key == d.key).map(|i| (&i.buf, d.at.0 - d.off.0, d.at.1 - d.off.1)));
        first.into_iter().chain(self.desk.icons.iter().filter(move |i| held.is_none_or(|d| d.key != i.key)).map(|i| { let o = origin(i.cell); (&i.buf, o.0, o.1) }))
    }
    fn desk_at(&self, p: (i32, i32)) -> Option<&Icon> { self.desk.icons.iter().find(|i| { let o = origin(i.cell); (o.0..o.0 + W).contains(&p.0) && (o.1..o.1 + H).contains(&p.1) }) }

    /// Botón izquierdo en el escritorio: selecciona, empieza a arrastrar y, con doble clic, abre
    pub fn desk_press(&mut self, p: (i32, i32)) -> Option<Action> {
        let i = self.desk_at(p)?; let (key, o) = (i.key.clone(), origin(i.cell));
        self.desk.sel = Some(key.clone()); self.dirty = true;
        if self.desk.click.take().is_some_and(|c| c.0 == key && c.1.elapsed().as_millis() < 400) { return self.desk_open(&key); }
        self.desk.click = Some((key.clone(), Instant::now()));
        self.desk.drag = Some(Drag { key, off: (p.0 - o.0, p.1 - o.1), start: p, at: p, moved: false });
        None
    }
    fn desk_open(&self, key: &str) -> Option<Action> { if key == TRASH { Some(Action::Trash) } else { Some(Action::OpenFile(folder()?.join(key).display().to_string())) } }
    /// Botón derecho sobre un icono: su menú
    pub fn desk_menu(&mut self, p: (i32, i32)) -> Option<Vec<CtxItem>> {
        let key = self.desk_at(p)?.key.clone();
        self.desk.sel = Some(key.clone()); self.dirty = true;
        if key == TRASH { return Some(self.trash_menu()); }
        let d = folder()?; let f = sh_quote(&d.join(&key).display().to_string());
        Some(vec![item("Abrir", &["document-open", "folder-open"], self.desk_open(&key)?), item("Ver en el Explorador", &["system-file-manager", "folder"], Action::Run(format!("buzz-files {}", sh_quote(&d.display().to_string())))),
            sep(item("Eliminar", &["edit-delete", "user-trash"], Action::Run(format!("buzz-files --to-trash {f}"))))])
    }
    pub fn desk_clear(&mut self) { if self.desk.sel.take().is_some() { self.dirty = true; } }
    pub fn desk_dragging(&self) -> bool { self.desk.drag.is_some() }
    pub fn desk_cancel(&mut self) { self.desk.drag = None; }
    pub fn desk_motion(&mut self, p: (i32, i32)) {
        let Some(d) = self.desk.drag.as_mut() else { return };
        // un temblor al hacer clic no es arrastrar
        if (p.0 - d.start.0).abs() + (p.1 - d.start.1).abs() > 6 { d.moved = true; }
        d.at = p; if d.moved { self.dirty = true; }
    }
    pub fn desk_release(&mut self) {
        let Some(d) = self.desk.drag.take().filter(|d| d.moved) else { return };
        self.dirty = true; self.desk.click = None;
        if d.key != TRASH && self.desk_at(d.at).is_some_and(|i| i.key == TRASH) {
            if let Some(f) = folder() { spawn(&format!("buzz-files --to-trash {}", sh_quote(&f.join(&d.key).display().to_string()))); }
            return;
        }
        let used = self.desk.icons.iter().filter(|i| i.key != d.key).map(|i| i.cell).collect();
        let Some(c) = nearest(d.at.0 - d.off.0, d.at.1 - d.off.1, &used, grid(self.size)) else { return };
        if let Some(i) = self.desk.icons.iter_mut().find(|i| i.key == d.key) { i.cell = c; }
        // y los que no cabían en esta pantalla, también: si no, al soltar este se moverían ellos
        if let Some(p) = &mut self.desk.pos { p.insert(d.key, c); save(p); }
    }
    /// Todos en fila desde arriba a la izquierda
    pub fn desk_sort(&mut self) { self.desk.pos = Some(BTreeMap::new()); let _ = std::fs::remove_file(file()); self.desk.sig.clear(); self.dirty = true; }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cuadricula() {
        let mut p = BTreeMap::from([("b".to_string(), (0, 0)), ("lejos".to_string(), (15, 2))]);
        // «b» en su sitio, «a» en el primer hueco, «lejos» no cabe: se recoloca sin olvidar su sitio
        assert_eq!(arrange(&["a", "b", "lejos"], &mut p, (3, 2)), [(0, 1), (0, 0), (1, 0)]);
        assert_eq!((p["a"], p["lejos"]), ((0, 1), (15, 2)));
        assert_eq!(arrange(&["a", "b", "lejos"], &mut p, (20, 5)), [(0, 1), (0, 0), (15, 2)]);
        let used = HashSet::from([(1, 1)]);
        assert_eq!(nearest(origin((2, 0)).0 + 30, origin((2, 0)).1 - 20, &used, (4, 4)), Some((2, 0)));
        assert_ne!(nearest(origin((1, 1)).0, origin((1, 1)).1, &used, (4, 4)), Some((1, 1)));
        assert_eq!(nearest(5000, 5000, &used, (4, 4)), Some((3, 3)));
        // más iconos que huecos: ninguno se pierde
        assert_eq!(arrange(&["1", "2", "3"], &mut BTreeMap::new(), (1, 2)).len(), 3);
    }
}

//! Programas de Windows: los accesos directos que crea Wine y los iconos que dan sus ventanas
use smithay::{reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm::Format}, wayland::shm::with_buffer_contents};
use std::path::{Path, PathBuf};
use tiny_skia::Pixmap;

fn menu() -> Option<PathBuf> { Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/applications/wine")) }

fn walk(d: &Path, depth: u8, f: &mut impl FnMut(&Path, bool)) {
    f(d, true);
    for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.is_dir() && !p.is_symlink() { if depth > 0 { walk(&p, depth - 1, f); } } else { f(&p, false); }
    }
}

/// Accesos directos del menú de Wine y los que deja en el escritorio
pub fn files() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Some(m) = menu() { walk(&m, 8, &mut |p, dir| if !dir && p.extension().is_some_and(|e| e == "desktop") { v.push(p.into()); }); }
    if let Some(d) = crate::shell::desk::folder() { v.extend(std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| trusted(p))); }
    v
}
/// Cambia al instalar o quitar un programa de Windows
pub fn stamp() -> String {
    let mut s = String::new();
    if let Some(m) = menu() { walk(&m, 8, &mut |p, dir| if dir { s += &format!("{:?};", std::fs::metadata(p).and_then(|m| m.modified()).ok()); }); }
    s
}

/// Un .desktop del escritorio solo cuenta si se puede ejecutar: lo que se descarga de internet no trae ese permiso
fn trusted(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.extension().is_some_and(|e| e == "desktop") && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
}
fn exec_line(txt: &str) -> Option<&str> { txt.lines().find_map(|l| l.strip_prefix("Exec=")) }
/// ¿Lo ha escrito Wine? («wine "C:\\…"», quizá con su carpeta delante)
pub fn is_wine(txt: &str) -> bool {
    let Some(mut e) = exec_line(txt) else { return false };
    if let Some(r) = e.strip_prefix("env \"WINEPREFIX=") { let Some((dir, r)) = r.split_once("\" ") else { return false }; if dir.contains(['`', '$', '\\']) { return false; } e = r; }
    e.starts_with("wine ") && !outside(e)
}
/// ¿Hay algo que el intérprete ejecutaría fuera de las comillas?
fn outside(e: &str) -> bool {
    let (mut q, mut esc) = (false, false);
    for c in unescape(e).chars() {
        if esc { esc = false; continue; }
        match c { '\\' => esc = true, '"' => q = !q, '`' | '$' => return true, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n' | '\'' if !q => return true, _ => {} }
    }
    q
}
/// Las cadenas de un .desktop van con las barras dobladas
fn unescape(v: &str) -> String { v.replace("\\\\", "\\") }
pub fn command(txt: &str) -> String {
    let e = unescape(exec_line(txt).unwrap_or_default().trim());
    // muchos programas buscan sus archivos en la carpeta de trabajo
    match txt.lines().find_map(|l| l.strip_prefix("Path=")).filter(|p| Path::new(p).is_dir()) { Some(p) => format!("env -C '{}' {e}", p.replace('\'', "'\\''")), None => e }
}
pub fn shortcut(p: &Path) -> Option<String> {
    if !trusted(p) { return None; }
    let t = std::fs::read_to_string(p).ok()?;
    is_wine(&t).then(|| command(&t))
}
/// «…\\Notepad++\\notepad++.exe" …» → «notepad++.exe»
pub fn exe_of(exec: &str) -> String {
    let l = exec.to_lowercase();
    l.find(".exe").map(|i| l[..i + 4].rsplit(['\\', '/', '"']).next().unwrap_or("").to_string()).unwrap_or_default()
}

/// El icono más parecido a 64 px que haya dado la ventana
pub fn best_icon(b: &[(WlBuffer, i32)]) -> Option<Pixmap> {
    let mut v: Vec<(i32, Pixmap)> = b.iter().filter_map(|(b, _)| {
        with_buffer_contents(b, |ptr, len, d| {
            let (w, h, st) = (d.width, d.height, d.stride);
            if w <= 0 || w != h || w > 1024 || st < w * 4 || d.offset < 0 || d.offset as usize + st as usize * h as usize > len || !matches!(d.format, Format::Argb8888 | Format::Xrgb8888) { return None; }
            let mut pm = Pixmap::new(w as u32, h as u32)?;
            let x = d.format == Format::Xrgb8888;
            for y in 0..h as usize { for i in 0..w as usize {
                // la memoria la comparte el programa: se copia byte a byte, sin crear una referencia
                let mut p = [0u8; 4]; unsafe { std::ptr::copy_nonoverlapping(ptr.add(d.offset as usize + y * st as usize + i * 4), p.as_mut_ptr(), 4); }
                let a = if x { 255 } else { p[3] };
                pm.data_mut()[(y * w as usize + i) * 4..][..4].copy_from_slice(&[p[2].min(a), p[1].min(a), p[0].min(a), a]);
            } }
            Some((w, pm))
        }).ok().flatten()
    }).collect();
    v.sort_by_key(|(w, _)| if *w >= 64 { w - 64 } else { 1000 + 64 - w });
    v.into_iter().next().map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    const D: &str = "[Desktop Entry]\nName=Bloc\nExec=env \"WINEPREFIX=/home/ana/.wine\" wine \"C:\\\\\\\\Program Files (x86)\\\\\\\\Bloc\\\\\\\\Bloc.exe\" \"/a & b\"\nType=Application\n";
    #[test]
    fn accesos_de_wine() {
        assert!(is_wine(D));
        let c = command(D);
        assert_eq!(exe_of(&c), "bloc.exe");
        // tal como lo recibe el programa tras pasar por sh
        let o = std::process::Command::new("sh").arg("-c").arg(c.replacen("wine ", "printf '%s|' ", 1)).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "C:\\Program Files (x86)\\Bloc\\Bloc.exe|/a & b|");
        for malo in ["Exec=wine \"a\"; rm -rf ~", "Exec=wine \"$(id)\"", "Exec=env \"WINEPREFIX=$(id)\" wine \"a\"", "Exec=sh -c wine", "Exec=wine \"a\" & id", "Exec=wine \"`id`\""] { assert!(!is_wine(malo), "{malo}"); }
    }
}

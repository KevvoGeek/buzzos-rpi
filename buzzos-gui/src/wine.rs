//! Programas de Windows: dónde vive Wine, qué hay instalado y cómo se abre cada archivo
use std::{fs, io, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{Duration, Instant}};

pub fn installed() -> bool { Path::new("/usr/bin/wine").exists() }
fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
/// La carpeta donde están «C:» y el registro
pub fn prefix() -> PathBuf { std::env::var_os("WINEPREFIX").map(PathBuf::from).unwrap_or_else(|| home().join(".wine")) }
pub fn ready() -> bool { prefix().join("system.reg").exists() && prefix().join("drive_c/windows/system32").is_dir() }
pub fn menu() -> PathBuf { home().join(".local/share/applications/wine") }
fn state() -> PathBuf { home().join(".local/share/buzz-wine") }
pub fn log() -> PathBuf { state().join("ultimo.log") }
pub fn is_program(p: &Path) -> bool { p.extension().is_some_and(|e| ["exe", "msi", "bat", "lnk"].contains(&e.to_string_lossy().to_lowercase().as_str())) }

/// Wine con lo necesario para BuzzOS; los errores quedan en el registro
pub fn wine() -> Command {
    let mut c = Command::new("/usr/bin/wine");
    // sin DISPLAY: que no busque un servidor X que no existe
    c.env("WINEDEBUG", "fixme-all").env_remove("DISPLAY").stdin(Stdio::null());
    c
}
fn logged(c: &mut Command) -> io::Result<()> {
    fs::create_dir_all(state())?;
    let f = fs::File::create(log())?;
    c.stdout(f.try_clone()?).stderr(f);
    Ok(())
}
/// En su propia sesión: sigue abierto al cerrar la ventana desde la que se abrió
fn detached(c: &mut Command) -> io::Result<Child> {
    unsafe { std::os::unix::process::CommandExt::pre_exec(c, || { libc::setsid(); Ok(()) }); }
    c.spawn()
}

/// Crea «C:» la primera vez
pub fn prepare() -> Result<(), String> {
    if ready() { return Ok(()); }
    let free = free_space(&home());
    if free < 2 << 30 { return Err(format!("Hace falta más espacio libre: quedan {} y se necesitan al menos 2 GB.", crate::human(free))); }
    let mut c = wine(); c.args(["wineboot", "--init"]);
    logged(&mut c).map_err(|e| e.to_string())?;
    let s = c.status().map_err(|e| e.to_string())?;
    // el registro se escribe al terminar wineserver
    let t = Instant::now();
    while !ready() && t.elapsed() < Duration::from_secs(60) { std::thread::sleep(Duration::from_millis(200)); }
    if ready() { Ok(()) } else { Err(format!("Windows no se pudo preparar ({s}). {}", tail())) }
}
fn free_space(p: &Path) -> u64 {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return u64::MAX };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 { return u64::MAX; }
    s.f_bavail * s.f_frsize
}
/// Lo último que contó Wine que parezca un error
pub fn tail() -> String {
    let t = fs::read(log()).unwrap_or_default(); let t = String::from_utf8_lossy(&t);
    t.lines().rev().find(|l| l.contains("err:") || l.starts_with("wine:")).map(|l| l.chars().take(240).collect()).unwrap_or_default()
}

/// La orden para cada tipo de archivo
pub fn args_for(p: &Path) -> Vec<std::ffi::OsString> {
    let p = p.as_os_str().to_owned();
    match Path::new(&p).extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("msi") => vec!["msiexec".into(), "/i".into(), p],
        Some("bat") => vec!["cmd".into(), "/c".into(), p],
        Some("lnk") => vec!["start".into(), "/unix".into(), p],
        _ => vec![p],
    }
}
/// Abre un programa y espera un momento por si falla nada más empezar
pub fn run(p: &Path) -> Result<(), String> {
    let mut c = wine(); c.args(args_for(p));
    if let Some(d) = p.parent().filter(|d| d.is_dir()) { c.current_dir(d); }
    logged(&mut c).map_err(|e| e.to_string())?;
    let mut ch = detached(&mut c).map_err(|e| e.to_string())?;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        if let Ok(Some(s)) = ch.try_wait() {
            let e = tail();
            // muchos programas terminan con un código propio: solo es un fallo si Wine se queja
            return if s.success() || !fs::read(log()).is_ok_and(|b| String::from_utf8_lossy(&b).lines().any(|l| l.starts_with("wine:") || l.contains("err:module"))) { Ok(()) } else { Err(e) };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
pub fn tool(args: &[&str]) -> Result<(), String> {
    let mut c = wine(); c.args(args); logged(&mut c).map_err(|e| e.to_string())?;
    let mut ch = detached(&mut c).map_err(|e| e.to_string())?; std::thread::spawn(move || { let _ = ch.wait(); }); Ok(())
}
pub fn close_all() { let _ = Command::new("/usr/bin/wineserver").arg("-k").status(); let _ = Command::new("/usr/bin/wineserver").arg("-w").status(); }
/// ¿Hay algún programa de Windows abierto? (wineserver de este usuario)
pub fn running() -> bool {
    let me = unsafe { libc::getuid() };
    fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        use std::os::unix::fs::MetadataExt;
        e.metadata().is_ok_and(|m| m.uid() == me) && fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "wineserver")
    })
}

/// La primera vez que se abre un archivo se pregunta; si el archivo cambia, se vuelve a preguntar
fn mark(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let p = p.canonicalize().ok()?; let m = p.metadata().ok()?;
    let s = p.to_str()?; if s.contains('\n') { return None; }
    Some(format!("{} {} {} {s}", m.len(), m.mtime(), m.ino()))
}
pub fn known(p: &Path) -> bool { mark(p).is_some_and(|m| fs::read_to_string(state().join("permitidos")).unwrap_or_default().lines().any(|l| l == m)) }
pub fn allow(p: &Path) {
    let Some(m) = mark(p) else { return };
    let f = state().join("permitidos"); let _ = fs::create_dir_all(state());
    let old = fs::read_to_string(&f).unwrap_or_default();
    // solo el último permiso de cada archivo
    let path = m.splitn(4, ' ').nth(3).unwrap_or("").to_string();
    let mut v: Vec<&str> = old.lines().filter(|l| l.splitn(4, ' ').nth(3) != Some(&path)).collect(); v.push(&m);
    let _ = fs::write(f, v[v.len().saturating_sub(500)..].join("\n") + "\n");
}

#[derive(Clone, PartialEq, Debug)]
pub struct Program { pub name: String, pub icon: String, pub exec: String, pub group: String }
/// Lo instalado, según los accesos directos que crea Wine
pub fn programs() -> Vec<Program> { let mut v = vec![]; scan(&menu(), &menu(), 8, &mut v); v.sort_by_key(|p| p.name.to_lowercase()); v.dedup(); v }
fn scan(root: &Path, d: &Path, depth: u8, v: &mut Vec<Program>) {
    for p in fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.is_dir() && !p.is_symlink() { if depth > 0 { scan(root, &p, depth - 1, v); } continue; }
        if p.extension().is_none_or(|e| e != "desktop") { continue; }
        let Ok(t) = fs::read_to_string(&p) else { continue };
        let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").to_string();
        let exec = get("Exec=").replace("\\\\", "\\");
        if exec.is_empty() || !exec.contains("wine ") { continue; }
        let exec = match Some(get("Path=")).filter(|d| !d.is_empty() && Path::new(d).is_dir()) { Some(d) => format!("env -C '{}' {exec}", d.replace('\'', "'\\''")), None => exec };
        let group = p.parent().and_then(|d| d.strip_prefix(root).ok()).map(|g| g.to_string_lossy().trim_start_matches("Programs").trim_matches('/').replace('/', " › ")).unwrap_or_default();
        v.push(Program { name: get("Name="), icon: get("Icon="), exec, group });
    }
}
pub fn open(p: &Program) {
    let mut c = Command::new("/bin/sh"); c.arg("-c").arg(format!("exec {}", p.exec)).env("WINEDEBUG", "fixme-all").env_remove("DISPLAY").stdin(Stdio::null());
    let _ = logged(&mut c);
    if let Ok(mut ch) = detached(&mut c) { std::thread::spawn(move || { let _ = ch.wait(); }); }
}
/// A la Papelera: la carpeta de Windows entera. Los accesos directos se quitan
pub fn reset() -> Result<(), String> {
    close_all();
    if prefix().exists() { crate::trash::put(&prefix()).map(|_| ()).map_err(|_| "No se pudo llevar la carpeta de Windows a la Papelera".to_string())?; }
    if menu().exists() { fs::remove_dir_all(menu()).map_err(|e| e.to_string())?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordenes_y_permisos() {
        let a = |s: &str| args_for(Path::new(s)).iter().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(a("/x/Mi Programa.EXE"), ["/x/Mi Programa.EXE"]); assert_eq!(a("/x/a.MSI"), ["msiexec", "/i", "/x/a.MSI"]); assert_eq!(a("/x/a.bat"), ["cmd", "/c", "/x/a.bat"]);
        assert!(is_program(Path::new("a.Exe")) && !is_program(Path::new("a.txt")));
        let d = std::env::temp_dir().join(format!("buzz-wine-{}", std::process::id())); fs::create_dir_all(d.join("menu/Programs/Bloc")).unwrap();
        fs::write(d.join("menu/Programs/Bloc/Bloc.desktop"), "[Desktop Entry]\nName=Bloc\nExec=wine \"C:\\\\\\\\Bloc\\\\\\\\b.exe\"\nIcon=AB_b.0\n").unwrap();
        let mut v = vec![]; scan(&d.join("menu"), &d.join("menu"), 8, &mut v);
        assert_eq!(v, [Program { name: "Bloc".into(), icon: "AB_b.0".into(), exec: "wine \"C:\\\\Bloc\\\\b.exe\"".into(), group: "Bloc".into() }]);
        unsafe { std::env::set_var("HOME", &d); }
        let f = d.join("a b.exe"); fs::write(&f, "1").unwrap();
        assert!(!known(&f)); allow(&f); assert!(known(&f)); fs::write(&f, "22").unwrap(); assert!(!known(&f)); allow(&f); allow(&f);
        assert_eq!(fs::read_to_string(state().join("permitidos")).unwrap().lines().count(), 1); fs::remove_dir_all(&d).unwrap();
    }
}

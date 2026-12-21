//! Buscar en una carpeta y sus subcarpetas, por nombre y por lo que hay dentro: texto, PDF y documentos de oficina
use std::{fs, io::Read, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}, mpsc::channel, Arc, Mutex}};

const MAX: u64 = 64 << 20;
pub const LIMIT: usize = 5000;
/// Sin mayúsculas ni acentos y con los espacios seguidos como uno
pub fn fold(s: &str) -> String {
    let mut o = String::with_capacity(s.len()); for c in s.chars().flat_map(char::to_lowercase) { let c = match c { 'á' | 'à' | 'ä' | 'â' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' | 'î' => 'i', 'ó' | 'ò' | 'ö' | 'ô' => 'o', 'ú' | 'ù' | 'ü' | 'û' => 'u', '\u{300}'..='\u{302}' | '\u{308}' => continue, c if c.is_whitespace() => ' ', c => c }; if c != ' ' || !o.ends_with(' ') { o.push(c); } } o
}
/// docx, xlsx, pptx, odt… son un zip con XML: se juntan sus textos
fn office(p: &Path) -> Option<String> {
    let mut z = zip::ZipArchive::new(fs::File::open(p).ok()?).ok()?; let mut s = String::new();
    for i in 0..z.len() { let Ok(f) = z.by_index(i) else { continue }; let n = f.name().to_string(); if !(n == "content.xml" || n == "xl/sharedStrings.xml" || n.starts_with("word/") && n.ends_with(".xml") || n.starts_with("ppt/slides/slide")) { continue; }
        // el tamaño lo decide el archivo: se lee con tope
        let mut x = vec![]; let _ = f.take(MAX).read_to_end(&mut x); let x = String::from_utf8_lossy(&x); let (mut tag, mut name) = (false, String::new());
        for c in x.chars() { match c { '<' => { tag = true; name.clear(); } '>' => { tag = false; let e = name.trim_start_matches('/'); if ["w:p", "a:p", "text:p", "text:h", "si", "w:tab/", "text:s/", "text:tab/", "w:br/"].iter().any(|t| e.split(' ').next() == Some(t.trim_end_matches('/')) || e == *t) { s.push(' '); } } _ if tag => if name.len() < 40 { name.push(c); } c => s.push(c) } } s.push(' '); if s.len() as u64 > MAX { break; } }
    Some(s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}
fn inside(p: &Path) -> Option<String> {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() { "pdf" => return crate::pdf::text(p, 16 << 20), "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" => return office(p), _ => {} }
    let mut f = fs::File::open(p).ok()?; let mut h = [0; 4096]; let n = f.read(&mut h).ok()?; let utf16 = n > 1 && (h[..2] == [0xff, 0xfe] || h[..2] == [0xfe, 0xff]); if !utf16 && h[..n].contains(&0) { return None; }
    let mut d = h[..n].to_vec(); f.take(MAX).read_to_end(&mut d).ok()?; if utf16 { return crate::edit::Buf::decode(&d).ok().map(|b| b.all()); } Some(match String::from_utf8(d) { Ok(s) => s, Err(e) => e.into_bytes().iter().map(|b| *b as char).collect() })
}
/// Va dando rutas por `hit` (false: ya no interesa). Vuelve cuando ha terminado
pub fn search(root: &Path, q: &str, hidden: bool, stop: &Arc<AtomicBool>, hit: impl Fn(PathBuf) -> bool + Send + Sync) {
    let q = fold(q.trim()); if q.is_empty() { return; } let (tx, rx) = channel::<PathBuf>(); let rx = Mutex::new(rx); let n = AtomicUsize::new(0); let found = |p: PathBuf| if n.fetch_add(1, Relaxed) >= LIMIT || !hit(p) { stop.store(true, Relaxed); };
    std::thread::scope(|s| {
        for _ in 0..3 { s.spawn(|| loop { let p = rx.lock().unwrap().recv(); let Ok(p) = p else { return }; if stop.load(Relaxed) { return; } if inside(&p).is_some_and(|t| fold(&t).contains(&q)) { found(p); } }); }
        let mut dirs = std::collections::VecDeque::from([root.to_path_buf()]);
        while let Some(d) = dirs.pop_front() { for e in fs::read_dir(&d).into_iter().flatten().flatten() { if stop.load(Relaxed) { return drop(tx); } let name = e.file_name().to_string_lossy().into_owned(); if name.starts_with('.') && !hidden { continue; }
            // sin seguir enlaces (podrían dar vueltas) ni entrar en /proc, /sys y /dev
            let Ok(t) = e.file_type() else { continue }; let p = e.path(); if t.is_dir() && !["/proc", "/sys", "/dev"].iter().any(|x| p == Path::new(x)) { dirs.push_back(p.clone()); }
            if fold(&name).contains(&q) { found(p); } else if t.is_file() && e.metadata().is_ok_and(|m| m.len() > 0 && m.len() <= MAX) { let _ = tx.send(p); } } } drop(tx);
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dentro() {
        let d = std::env::temp_dir().join(format!("bzfind-{}", std::process::id())); let _ = fs::create_dir_all(d.join("a/b")); fs::create_dir_all(d.join(".oculta")).unwrap(); std::os::unix::fs::symlink(&d, d.join("a/vuelta")).unwrap();
        fs::write(d.join("a/b/carta.txt"), "Hola,\n  la Canción   secreta").unwrap(); fs::write(d.join("a/cancion secreta.bin"), [0, 1]).unwrap(); fs::write(d.join(".oculta/x.txt"), "cancion secreta").unwrap(); fs::write(d.join("binario"), b"cancion secreta\0").unwrap(); fs::write(d.join("viejo.txt"), b"canci\xf3n secreta").unwrap();
        { use std::io::Write; let mut z = zip::ZipWriter::new(fs::File::create(d.join("doc.docx")).unwrap()); z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap(); z.write_all("<w:p><w:r><w:t>Can</w:t></w:r><w:r><w:t>ción</w:t></w:r></w:p><w:p><w:t>secreta</w:t></w:p>".as_bytes()).unwrap(); z.finish().unwrap(); }
        let pdf = std::env::var("BUZZ_PDF").ok(); if let Some(p) = &pdf { fs::copy(p, d.join("a/hoja.pdf")).unwrap(); }
        let run = |q: &str| { let v = Mutex::new(vec![]); search(&d, q, false, &Default::default(), |p| { v.lock().unwrap().push(p.strip_prefix(&d).unwrap().display().to_string()); true }); let mut v = v.into_inner().unwrap(); v.sort(); v };
        assert_eq!(run("CANCION secreta"), ["a/b/carta.txt", "a/cancion secreta.bin", "doc.docx", "viejo.txt"]); if let (Some(_), Ok(q)) = (&pdf, std::env::var("BUZZ_PDF_Q")) { assert_eq!(run(&q), ["a/hoja.pdf"]); }
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn con_cifrado() {
        let Ok(src) = std::env::var("BUZZ_PDF_DIR") else { return }; let d = std::env::temp_dir().join(format!("buzz-find2-{}", std::process::id())); fs::create_dir_all(d.join("t")).unwrap();
        for f in ["doc.pdf", "cifrado.pdf"] { fs::copy(Path::new(&src).join(f), d.join("t").join(f)).unwrap(); } fs::write(d.join("t/apuntes.txt"), "la clausula escondida esta aqui").unwrap();
        for _ in 0..5 { let v = Mutex::new(vec![]); search(&d, "clausula escondida", false, &Arc::new(AtomicBool::new(false)), |p| { v.lock().unwrap().push(p.file_name().unwrap().to_string_lossy().into_owned()); true }); let mut v = v.into_inner().unwrap(); v.sort(); assert_eq!(v, ["apuntes.txt", "doc.pdf"]); }
        fs::remove_dir_all(&d).unwrap();
    }
}

//! Pasar archivos con un móvil de la misma red: una página con una dirección secreta que se abre con un código QR. No necesita cuenta ni app
use std::{io::Read, net::{IpAddr, UdpSocket}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering::SeqCst}, mpsc::Sender, Arc}, time::Duration};

pub const PORT: u16 = 8787;
pub enum Got { File(PathBuf), Sent(String), Error(String) }
pub struct Phone { pub url: String, stop: Arc<AtomicBool> }
impl Drop for Phone { fn drop(&mut self) { self.stop.store(true, SeqCst); } }

/// La dirección de este equipo en su red (no manda nada: solo pregunta por dónde saldría)
pub fn address() -> Option<IpAddr> { let s = UdpSocket::bind("0.0.0.0:0").ok()?; s.connect("192.0.2.1:9").ok()?; s.local_addr().ok().map(|a| a.ip()).filter(|a| !a.is_loopback() && !a.is_unspecified()) }

fn esc(s: &str) -> String { s.chars().map(|c| match c { '&' => "&amp;".into(), '<' => "&lt;".into(), '>' => "&gt;".into(), '"' => "&quot;".into(), '\'' => "&#39;".into(), c => c.to_string() }).collect() }
fn pct(s: &str) -> Option<String> { let b = s.as_bytes(); let mut o = vec![]; let mut i = 0; while i < b.len() { if b[i] == b'%' { o.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?, 16).ok()?); i += 3; } else { o.push(b[i]); i += 1; } } String::from_utf8(o).ok() }
fn enc(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }
/// Solo el nombre, sin rutas ni archivos ocultos
fn name(n: &str) -> String { let n: String = n.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control()).take(150).collect(); let n = n.trim().trim_start_matches('.').to_string(); if n.is_empty() { "archivo".into() } else { n } }

const PAGE: &str = r#"<!doctype html><html lang="es"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Buzz Drop</title>
<style>body{font:16px system-ui,sans-serif;background:#202020;color:#fff;margin:0 auto;padding:24px;max-width:520px}h1{font-size:22px}h2{font-size:15px;color:#c5c5c5;margin-top:28px}a,label{display:block;background:#2d2d2d;border:1px solid #3d3d3d;border-radius:8px;padding:16px;margin:8px 0;color:#fff;text-decoration:none;overflow-wrap:anywhere}label{background:#4cc2ff;color:#000;text-align:center;font-weight:600}input{display:none}small{color:#9e9e9e}progress{width:100%}</style>
<h1>@EQUIPO@</h1><label>Enviar archivos a este equipo<input type="file" multiple id="f"></label><div id="o"></div>@LISTA@
<script>f.onchange=async()=>{for(const x of f.files){const d=document.createElement('p');d.textContent=x.name+' ';const p=document.createElement('progress');p.max=1;d.append(p);o.append(d);await new Promise(r=>{const q=new XMLHttpRequest();q.open('PUT','subir?'+encodeURIComponent(x.name));q.upload.onprogress=e=>p.value=e.loaded/e.total;q.onloadend=()=>{p.remove();d.append(q.status==200?'✓':'✗ no se ha podido enviar');r()};q.send(x)})}f.value=''}</script>"#;

fn serve(mut r: tiny_http::Request, base: &str, files: &[PathBuf], dir: &Path, tx: &Sender<Got>) {
    use tiny_http::{Header, Response}; let h = |a: &str, b: &str| Header::from_bytes(a, b).unwrap(); let url = r.url().to_string();
    let no = |r: tiny_http::Request, c: u16| { let _ = r.respond(Response::from_string("").with_status_code(c)); };
    let Some(p) = url.strip_prefix(base) else { return no(r, 404) };
    match (r.method().to_string().as_str(), p) {
        ("GET", "") => {
            let l: String = files.iter().enumerate().map(|(i, f)| { let n = f.file_name().unwrap_or_default().to_string_lossy().into_owned(); format!("<a href=\"bajar/{i}/{}\" download>{}<br><small>{}</small></a>", enc(&n), esc(&n), crate::human(f.metadata().map_or(0, |m| m.len()))) }).collect();
            let l = if l.is_empty() { l } else { format!("<h2>Archivos para ti</h2>{l}") }; let t = PAGE.replace("@EQUIPO@", &esc(&buzzster::account::device_name())).replace("@LISTA@", &l);
            let _ = r.respond(Response::from_string(t).with_header(h("Content-Type", "text/html; charset=utf-8")).with_header(h("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'")).with_header(h("Referrer-Policy", "no-referrer")).with_header(h("Cache-Control", "no-store")));
        }
        ("GET", p) if p.starts_with("bajar/") => {
            let Some(f) = p[6..].split('/').next().and_then(|i| i.parse::<usize>().ok()).and_then(|i| files.get(i)) else { return no(r, 404) }; let Ok(o) = std::fs::File::open(f) else { return no(r, 404) };
            if r.respond(Response::from_file(o).with_header(h("Content-Type", "application/octet-stream"))).is_ok() { let _ = tx.send(Got::Sent(f.file_name().unwrap_or_default().to_string_lossy().into_owned())); }
        }
        ("PUT", p) if p.starts_with("subir?") => {
            let n = name(&pct(&p[6..]).unwrap_or_default()); let len = r.body_length().map(|l| l as u64); let _ = std::fs::create_dir_all(dir); let t = dir.join(format!(".buzz-{}", buzzster::crypto::new_id()));
            let res = (|| -> std::io::Result<PathBuf> {
                use std::os::unix::fs::OpenOptionsExt; let len = len.ok_or(std::io::ErrorKind::InvalidInput)?; let mut o = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&t)?;
                if std::io::copy(&mut r.as_reader().take(len), &mut o)? != len { return Err(std::io::ErrorKind::UnexpectedEof.into()); } o.sync_all()?;
                let (a, b) = match n.rsplit_once('.') { Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")), _ => (n.clone(), String::new()) };
                // «crear si no existe»: dos envíos a la vez con el mismo nombre no se pisan
                for i in 1.. { let d = dir.join(if i == 1 { n.clone() } else { format!("{a} ({i}){b}") }); match std::fs::hard_link(&t, &d) { Ok(()) => { let _ = std::fs::remove_file(&t); return Ok(d); } Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {} Err(_) if d.symlink_metadata().is_err() => { std::fs::rename(&t, &d)?; return Ok(d); } Err(_) => {} } } unreachable!()
            })();
            match res { Ok(d) => { let _ = tx.send(Got::File(d)); let _ = r.respond(Response::from_string("ok")); } Err(e) => { let _ = std::fs::remove_file(&t); let _ = tx.send(Got::Error(format!("No se ha podido recibir «{n}»: {e}"))); no(r, 500); } }
        }
        _ => no(r, 404),
    }
}
impl Phone {
    /// Empieza a ofrecer `files` y a guardar en `dir` lo que llegue, hasta que se suelte
    pub fn start(ip: IpAddr, port: u16, files: Vec<PathBuf>, dir: PathBuf, tx: Sender<Got>) -> Result<Phone, String> {
        let s = Arc::new(tiny_http::Server::http((ip, port)).map_err(|e| e.to_string())?); let port = s.server_addr().to_ip().map_or(port, |a| a.port()); let base = format!("/{}/", &buzzster::crypto::new_id()); let stop = Arc::new(AtomicBool::new(false));
        let url = format!("http://{}{base}", std::net::SocketAddr::new(ip, port)); let files = Arc::new(files);
        for _ in 0..4 { let (s, b, f, d, t, x) = (s.clone(), base.clone(), files.clone(), dir.clone(), tx.clone(), stop.clone()); std::thread::spawn(move || while !x.load(SeqCst) { if let Ok(Some(r)) = s.recv_timeout(Duration::from_millis(500)) { serve(r, &b, &f, &d, &t); } }); }
        Ok(Phone { url, stop })
    }
}
/// Cuadros del código QR, por filas
pub fn qr(t: &str) -> Vec<Vec<bool>> { let Ok(c) = qrcode::QrCode::with_error_correction_level(t, qrcode::EcLevel::M) else { return vec![] }; c.to_colors().chunks(c.width()).map(|r| r.iter().map(|x| *x == qrcode::Color::Dark).collect()).collect() }

#[cfg(test)]
mod tests {
    use super::*; use std::io::Write;
    fn ask(port: u16, q: &[u8]) -> Vec<u8> { let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap(); c.write_all(q).unwrap(); let mut o = vec![]; c.read_to_end(&mut o).unwrap(); o }
    #[test]
    fn movil() {
        let d = std::env::temp_dir().join(format!("bzp-{}", buzzster::crypto::new_id())); std::fs::create_dir_all(&d).unwrap(); let f = d.join("<b>ñ.txt"); std::fs::write(&f, "hola").unwrap(); let (tx, rx) = std::sync::mpsc::channel();
        let p = Phone::start("127.0.0.1".parse().unwrap(), 0, vec![f], d.join("in"), tx).unwrap(); let (hp, base) = p.url[7..].split_once('/').unwrap(); let port: u16 = hp.rsplit(':').next().unwrap().parse().unwrap();
        let get = |u: &str| ask(port, format!("GET /{u} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()); let s = |v: Vec<u8>| String::from_utf8_lossy(&v).into_owned();
        assert!(s(get("")).starts_with("HTTP/1.1 404")); assert!(s(get("bajar/0/x")).starts_with("HTTP/1.1 404")); let h = s(get(base)); assert!(h.contains("&lt;b&gt;ñ.txt") && !h.contains("<b>ñ")); assert!(s(get(&format!("{base}bajar/0/x"))).ends_with("hola")); assert!(s(get(&format!("{base}bajar/9/x"))).starts_with("HTTP/1.1 404"));
        let put = |n: &str, b: &str| s(ask(port, format!("PUT /{base}subir?{n} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{b}", b.len()).as_bytes())); for (n, b) in [("foto%20%C3%B1.jpg", "uno"), ("foto%20%C3%B1.jpg", "dos"), ("..%2F..%2F.bashrc", "x"), ("", "y")] { assert!(put(n, b).starts_with("HTTP/1.1 200")); }
        let mut v: Vec<_> = std::fs::read_dir(d.join("in")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); v.sort(); assert_eq!(v, ["archivo", "bashrc", "foto ñ (2).jpg", "foto ñ.jpg"]); assert_eq!(std::fs::read(d.join("in/foto ñ (2).jpg")).unwrap(), b"dos"); assert!(rx.try_iter().count() >= 4); assert!(qr(&p.url).len() > 20); std::fs::remove_dir_all(&d).unwrap();
    }
}

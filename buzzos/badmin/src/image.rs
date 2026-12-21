//! `badmin write-image /dev/sdX BYTES`: graba en un disco USB la imagen que llega por la entrada estándar (la abre quien llama, con sus permisos).
//! Solo discos enteros conectados por USB y que no use el sistema. Va escribiendo «w N» y «v N» (bytes grabados y comprobados) y al final «ok»
use crate::{die, media};
use std::{fs, io::{Read, Write}, os::{fd::AsRawFd, unix::fs::OpenOptionsExt}, path::Path};
extern "C" { fn ioctl(fd: i32, req: u64, ...) -> i32; }
const BLKFLSBUF: u64 = 0x1261;
const BLKRRPART: u64 = 0x125f;
const O_EXCL: i32 = 0o200;

/// Tamaño del disco si se puede grabar en él
pub fn target(dev: &str) -> Result<u64, String> {
    let n = dev.strip_prefix("/dev/").filter(|n| !n.is_empty() && n.len() < 16 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())).ok_or("disco no válido")?; let sys = Path::new("/sys/block").join(n);
    if !sys.join("size").exists() { return Err("ese disco no existe".into()); }
    if !fs::canonicalize(&sys).is_ok_and(|p| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with("usb"))) { return Err("solo se puede grabar en discos USB".into()); }
    if fs::read_to_string(sys.join("ro")).unwrap_or_default().trim() == "1" { return Err("el disco está protegido contra escritura".into()); }
    let mut nums = vec![fs::read_to_string(sys.join("dev")).unwrap_or_default().trim().to_string()]; let mut names = vec![n.to_string()];
    for e in fs::read_dir(&sys).into_iter().flatten().flatten() { if e.path().join("partition").exists() { nums.push(fs::read_to_string(e.path().join("dev")).unwrap_or_default().trim().to_string()); names.push(e.file_name().to_string_lossy().into_owned()); if fs::read_dir(e.path().join("holders")).is_ok_and(|mut d| d.next().is_some()) { return Err("ese disco lo usa el sistema".into()); } } }
    if fs::read_dir(sys.join("holders")).is_ok_and(|mut d| d.next().is_some()) { return Err("ese disco lo usa el sistema".into()); }
    let m = fs::read_to_string("/proc/self/mountinfo").map_err(|e| e.to_string())?;
    for l in m.lines() { let f: Vec<_> = l.split(' ').collect(); if f.len() > 4 && nums.iter().any(|x| x == f[2]) && !media::unescape(f[4]).starts_with("/run/media/") { return Err("ese disco lo usa el sistema".into()); } }
    if fs::read_to_string("/proc/swaps").unwrap_or_default().lines().any(|l| names.iter().any(|n| l.starts_with(&format!("/dev/{n} ")))) { return Err("ese disco lo usa el sistema".into()); }
    let size = fs::read_to_string(sys.join("size")).unwrap_or_default().trim().parse::<u64>().unwrap_or(0) * 512; if size == 0 { Err("no hay ningún disco en el lector".into()) } else { Ok(size) }
}
pub fn write(dev: &str, len: &str) {
    let len: u64 = len.parse().unwrap_or_else(|_| die("tamaño no válido")); let size = target(dev).unwrap_or_else(|e| die(&e)); if len == 0 || len > size { die("la imagen no cabe en el disco"); }
    let n = dev.trim_start_matches("/dev/"); for e in fs::read_dir(format!("/sys/block/{n}")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|e| e.starts_with(n)).chain([n.to_string()]) { media::release(&format!("/dev/{e}")); }
    // O_EXCL: el núcleo se niega si algo lo tiene montado
    let mut d = fs::OpenOptions::new().read(true).write(true).custom_flags(O_EXCL).open(dev).unwrap_or_else(|e| die(&if e.raw_os_error() == Some(16) { "el disco está en uso: cierra los programas que lo usan".into() } else { e.to_string() }));
    let say = |k: &str, n: u64| { println!("{k} {n}"); let _ = std::io::stdout().flush(); }; let mut src = std::io::stdin().lock(); let mut b = vec![0u8; 4 << 20]; let (mut done, mut h) = (0u64, Sum::new()); let mut first = vec![];
    while done < len {
        let want = b.len().min((len - done) as usize); let mut k = 0; while k < want { match src.read(&mut b[k..want]) { Ok(0) => break, Ok(x) => k += x, Err(e) => die(&format!("no se puede leer la imagen: {e}")) } } if k < want { die("la imagen se ha cortado"); }
        h.add(&b[..k]);
        // el principio se graba al final: si se corta a medias, el disco no parece arrancable
        if done == 0 { first = b[..k].to_vec(); b[..k].fill(0); }
        d.write_all(&b[..k]).and_then(|_| if done % (64 << 20) == 0 { d.sync_data() } else { Ok(()) }).unwrap_or_else(|e| die(&format!("fallo al grabar: {e}"))); done += k as u64; say("w", done);
    }
    use std::io::{Seek, SeekFrom}; let r = (|| { d.seek(SeekFrom::Start(0))?; d.write_all(&first)?; d.sync_all() })(); r.unwrap_or_else(|e| die(&format!("fallo al grabar: {e}")));
    // se vuelve a leer del disco de verdad, no de la memoria
    unsafe { ioctl(d.as_raw_fd(), BLKFLSBUF, 0); } let _ = d.seek(SeekFrom::Start(0)); let (mut done, mut g) = (0u64, Sum::new());
    while done < len { let want = b.len().min((len - done) as usize); d.read_exact(&mut b[..want]).unwrap_or_else(|e| die(&format!("fallo al comprobar: {e}"))); g.add(&b[..want]); done += want as u64; say("v", done); }
    if g.0 != h.0 { die("lo grabado no coincide con la imagen: el disco está estropeado o miente sobre su tamaño"); }
    unsafe { ioctl(d.as_raw_fd(), BLKRRPART, 0); } println!("ok");
}
/// FNV-1a de 64 bits por palabras: detecta errores de grabación (no hace falta resistir a un atacante)
struct Sum(u64);
impl Sum { fn new() -> Self { Sum(0xcbf29ce484222325) } fn add(&mut self, d: &[u8]) { for c in d.chunks(8) { let mut w = [0; 8]; w[..c.len()].copy_from_slice(c); self.0 = (self.0 ^ u64::from_le_bytes(w)).wrapping_mul(0x100000001b3).rotate_left(23); } } }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn destino() { for d in ["/dev/sda1x/..", "sda", "/dev/", "/dev/../etc/passwd", "/dev/noexiste"] { assert!(target(d).is_err(), "{d}"); } for e in fs::read_dir("/sys/block").into_iter().flatten().flatten() { let p = fs::canonicalize(e.path()).unwrap(); if !p.to_string_lossy().contains("/usb") { assert!(target(&format!("/dev/{}", e.file_name().to_string_lossy())).is_err()); } } }
    #[test]
    fn suma() { let (mut a, mut b) = (Sum::new(), Sum::new()); a.add(&[1; 16]); b.add(&[1; 15]); assert_ne!(a.0, b.0); }
}

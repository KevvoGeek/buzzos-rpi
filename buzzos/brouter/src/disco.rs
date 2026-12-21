//! Ensancha la última partición de un disco GPT hasta el final. No toca el sector 0: en la BPI-R64 lleva lo que necesita la placa
//! para encontrar el cargador, y sfdisk lo volvería a escribir a su manera
use std::{fs::File, os::unix::{fs::FileExt, io::AsRawFd}};

fn crc(b: &[u8]) -> u32 { !b.iter().fold(!0u32, |c, x| (0..8).fold(c ^ *x as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })) }
fn g(b: &[u8], i: usize) -> u64 { u64::from_le_bytes(b[i..i + 8].try_into().unwrap()) }
fn g4(b: &[u8], i: usize) -> u32 { u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) }
fn p(b: &mut [u8], i: usize, v: u64) { b[i..i + 8].copy_from_slice(&v.to_le_bytes()); }

/// Devuelve (inicio, tamaño) en bytes de la partición, o None si ya llegaba al final
pub fn grow(f: &File, total: u64, n: usize) -> Result<Option<(u64, u64)>, String> {
    let io = |e: std::io::Error| e.to_string(); let mut h = [0u8; 512]; f.read_exact_at(&mut h, 512).map_err(io)?;
    let sum = |h: &[u8; 512]| { let mut x = *h; x[16..20].fill(0); crc(&x[..92]) };
    if &h[..8] != b"EFI PART" || g4(&h, 12) != 92 || g4(&h, 16) != sum(&h) || g4(&h, 80) != 128 || g4(&h, 84) != 128 || g(&h, 72) != 2 { return Err("la tabla de particiones no es la esperada".into()); }
    let mut e = vec![0u8; 128 * 128]; f.read_exact_at(&mut e, 1024).map_err(io)?; if crc(&e) != g4(&h, 88) || n == 0 || n > 128 { return Err("la tabla de particiones está dañada".into()); }
    let o = (n - 1) * 128; let (start, end) = (g(&e, o + 32), g(&e, o + 40)); if start == 0 { return Err("no existe esa partición".into()); }
    if (0..128).any(|i| g(&e, i * 128 + 32) > start) { return Err("no es la última partición".into()); }
    let usable = total - 34; let new = (usable + 1) / 2048 * 2048 - 1; if new <= end { return Ok(None); }
    p(&mut e, o + 40, new); p(&mut h, 24, 1); p(&mut h, 32, total - 1); p(&mut h, 48, usable); let c = crc(&e); h[88..92].copy_from_slice(&c.to_le_bytes());
    let mut b = h; p(&mut b, 24, total - 1); p(&mut b, 32, 1); p(&mut b, 72, total - 33);
    for x in [&mut h, &mut b] { let c = sum(x); x[16..20].copy_from_slice(&c.to_le_bytes()); }
    // primero la copia del final: si se va la luz a mitad, siempre queda una tabla buena
    f.write_all_at(&e, (total - 33) * 512).map_err(io)?; f.write_all_at(&b, (total - 1) * 512).map_err(io)?; f.sync_all().map_err(io)?;
    let mut m = h.to_vec(); m.extend(&e); f.write_all_at(&m, 512).map_err(io)?; f.sync_all().map_err(io)?; Ok(Some((start * 512, (new - start + 1) * 512)))
}
#[repr(C)] struct Part { start: i64, len: i64, n: i32, dev: [u8; 64], vol: [u8; 64] }
#[repr(C)] struct Arg { op: i32, flags: i32, len: i32, data: *mut Part }
pub fn run(disk: &str, n: usize) -> Result<(), String> {
    use std::io::{Seek, SeekFrom}; let mut f = File::options().read(true).write(true).open(disk).map_err(|e| format!("{disk}: {e}"))?; let total = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())? / 512;
    let Some((start, len)) = grow(&f, total, n)? else { return Ok(()) };
    // el núcleo se entera del tamaño nuevo sin releer la tabla (la raíz está en uso)
    let mut x = Part { start: start as i64, len: len as i64, n: n as i32, dev: [0; 64], vol: [0; 64] }; let mut a = Arg { op: 3, flags: 0, len: std::mem::size_of::<Part>() as i32, data: &mut x };
    if unsafe { libc::ioctl(f.as_raw_fd(), 0x1269 as _, &mut a) } != 0 { return Err(format!("se verá al reiniciar: {}", std::io::Error::last_os_error())); } Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn suma() { assert_eq!(super::crc(b"123456789"), 0xCBF4_3926); }
}

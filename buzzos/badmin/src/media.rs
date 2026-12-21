//! Montar y expulsar discos externos: `badmin mount /dev/sdb1` (escribe la carpeta) y `badmin umount /dev/sdb1`.
//! Siempre sin setuid ni dispositivos, en /run/media/USUARIO/ETIQUETA, y nunca algo que ya use el sistema.
use crate::die;
use std::{fs, path::Path, process::{Command, Stdio}};

fn name_of(dev: &str) -> &str {
    let n = dev.strip_prefix("/dev/").unwrap_or_else(|| die("dispositivo no válido"));
    if n.is_empty() || n.len() > 32 || !n.chars().all(|c| c.is_ascii_alphanumeric()) || !Path::new("/sys/class/block").join(n).exists() { die("ese disco no existe"); }
    n
}

/// Nombre de carpeta seguro a partir de la etiqueta del disco (la escribe cualquiera: ni barras ni controles ni «.» delante)
pub fn safe_label(l: &str) -> Option<String> {
    let s: String = l.trim().chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).take(60).collect();
    let s = s.trim_start_matches('.').trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn blkid(dev: &str, tag: &str) -> String {
    Command::new("/usr/sbin/blkid").args(["-p", "-o", "value", "-s", tag, dev]).env_clear().stderr(Stdio::null()).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// En /proc/self/mounts los espacios y similares van en octal (\040)
pub fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let oct = b.get(i + 1..i + 4).filter(|o| b[i] == b'\\' && o.iter().all(|c| (b'0'..=b'7').contains(c))).and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok());
        match oct { Some(v) => { out.push(v); i += 4; } None => { out.push(b[i]); i += 1; } }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Dónde está montado. Se compara el número de dispositivo: la raíz figura como «/dev/root» y no por su nombre
fn mounted(dev: &str) -> Option<String> {
    let num = fs::read_to_string(format!("/sys/class/block/{}/dev", dev.trim_start_matches("/dev/"))).unwrap_or_default().trim().to_string();
    let all = fs::read_to_string("/proc/self/mountinfo").unwrap_or_else(|_| die("no se puede saber qué discos están en uso"));
    let v: Vec<String> = all.lines().filter_map(|l| { let f: Vec<_> = l.split(' ').collect(); (f.get(2) == Some(&num.as_str())).then(|| unescape(f[4])) }).collect();
    // si el sistema lo usa en algún sitio, manda ese
    v.iter().find(|m| !m.starts_with("/run/media/")).or(v.first()).cloned()
}

pub fn user_of(uid: u32) -> String {
    fs::read_to_string("/etc/passwd").unwrap_or_default().lines().find_map(|l| { let f: Vec<_> = l.split(':').collect(); (f.get(2).and_then(|u| u.parse().ok()) == Some(uid)).then(|| f[0].to_string()) }).unwrap_or_else(|| die("usuario desconocido"))
}
/// Lo suelta si lo había abierto un usuario, antes de grabar encima
pub fn release(dev: &str) { if let Some(m) = mounted(dev) { if !m.starts_with("/run/media/") { die("ese disco lo usa el sistema"); } let o = Command::new("/usr/bin/umount").arg(&m).env_clear().stderr(Stdio::null()).status(); if !o.is_ok_and(|s| s.success()) { die("hay archivos abiertos en el disco: cierra los programas que los usan"); } let _ = fs::remove_dir(&m); } }

pub fn mount(dev: &str, uid: u32, gid: u32) {
    let n = name_of(dev);
    if let Some(m) = mounted(dev) { if m.starts_with("/run/media/") { println!("{m}"); return; } die("ese disco ya lo usa el sistema"); }
    if fs::read_to_string("/proc/swaps").unwrap_or_default().lines().any(|l| l.split_whitespace().next() == Some(dev)) { die("ese disco es la memoria de intercambio"); }
    let user = user_of(uid);
    let (id, grp) = (format!("uid={uid}"), format!("gid={gid}"));
    let own = format!("{id},{grp},umask=022");
    let (fs_, opts) = match blkid(dev, "TYPE").as_str() {
        "vfat" => ("vfat", format!("{own},utf8=1")),
        "exfat" => ("exfat", own),
        "ntfs" => ("ntfs3", format!("{own},windows_names")),
        t @ ("ext2" | "ext3" | "ext4") => (if t == "ext4" { "ext4" } else if t == "ext3" { "ext3" } else { "ext2" }, String::new()),
        "iso9660" => ("iso9660", format!("{id},{grp}")),
        "BitLocker" => die("el disco está cifrado con BitLocker"), "crypto_LUKS" => die("el disco está cifrado"),
        "" => die("el disco no tiene un formato reconocible"), t => die(&format!("formato no compatible: {t}")),
    };
    let base = format!("/run/media/{user}");
    fs::create_dir_all(&base).unwrap_or_else(|e| die(&e.to_string()));
    let label = safe_label(&blkid(dev, "LABEL")).unwrap_or_else(|| format!("Disco {n}"));
    // create_dir falla si ya existe: nunca se monta encima de otra cosa
    let dir = (1..100).map(|i| if i == 1 { format!("{base}/{label}") } else { format!("{base}/{label} ({i})") })
        .find(|d| fs::create_dir(d).is_ok()).unwrap_or_else(|| die("no se pudo crear la carpeta"));
    let try_ = |ro: bool| {
        let o = format!("{},nosuid,nodev,noatime{}{}", if ro { "ro" } else { "rw" }, if opts.is_empty() { "" } else { "," }, opts);
        Command::new("/usr/bin/mount").args(["-t", fs_, "-o", &o, dev, &dir]).env_clear().env("PATH", "/usr/sbin:/usr/bin").stderr(Stdio::piped()).output()
    };
    // un NTFS que Windows dejó a medias (inicio rápido, hibernación) solo se deja leer
    let r = match try_(fs_ == "iso9660") { Ok(o) if o.status.success() => Ok(o), _ => try_(true) };
    match r {
        Ok(o) if o.status.success() => println!("{dir}"),
        Ok(o) => { let _ = fs::remove_dir(&dir); die(&format!("no se pudo abrir: {}", String::from_utf8_lossy(&o.stderr).trim())); }
        Err(e) => { let _ = fs::remove_dir(&dir); die(&e.to_string()); }
    }
}

pub fn umount(dev: &str) {
    name_of(dev);
    let Some(m) = mounted(dev) else { println!("ok"); return };
    if !m.starts_with("/run/media/") { die("ese disco lo usa el sistema"); }
    let o = Command::new("/usr/bin/umount").arg(&m).env_clear().env("PATH", "/usr/sbin:/usr/bin").output().unwrap_or_else(|e| die(&e.to_string()));
    if !o.status.success() {
        die(if String::from_utf8_lossy(&o.stderr).contains("busy") || String::from_utf8_lossy(&o.stderr).contains("ocupado") { "hay archivos abiertos: cierra los programas que lo usan" } else { "no se pudo expulsar" });
    }
    let _ = fs::remove_dir(&m);
    println!("ok");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn etiquetas() {
        assert_eq!(safe_label("Fotos 2026").as_deref(), Some("Fotos 2026"));
        assert_eq!(safe_label("../../etc").as_deref(), Some("_.._etc"));
        assert_eq!(safe_label(".."), None);
        assert_eq!(safe_label("a\n/b").as_deref(), Some("a__b"));
        assert_eq!(unescape("/run/media/yo/Mis\\040fotos"), "/run/media/yo/Mis fotos");
        assert_eq!(unescape("a\\b"), "a\\b");
    }
}

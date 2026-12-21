//! Salida de sonido predeterminada (~/.asoundrc). ALSA usa la tarjeta 0 aunque sea una cámara sin altavoces, y el número
//! de cada tarjeta cambia entre arranques: aquí se guarda el identificador de una que reproduzca de verdad.
//! El «!» hace falta porque alsa.conf define card como número y aquí es un texto.
//! Mismo formato que escribe Configuración → Sonido; un ~/.asoundrc del usuario no se toca nunca.
use std::{fs, path::Path, time::Duration};

#[derive(Clone, Debug, PartialEq)]
struct Out { index: u32, id: String, device: u32, rank: u8 }

/// Tarjetas con salida, la mejor primero: analógica integrada, USB y por último HDMI
fn outputs(root: &Path) -> Vec<Out> {
    let mut v: Vec<Out> = fs::read_dir(root).into_iter().flatten().flatten().filter_map(|e| {
        let index: u32 = e.file_name().to_str()?.strip_prefix("card")?.parse().ok()?;
        let id = fs::read_to_string(e.path().join("id")).ok()?.trim().to_string();
        let usb = e.path().join("usbid").exists();
        let mut devs: Vec<(u8, u32)> = fs::read_dir(e.path()).ok()?.flatten().filter_map(|d| {
            let n = d.file_name().into_string().ok()?;
            let dev = n.strip_prefix("pcm")?.strip_suffix('p')?.parse().ok()?;
            let info = fs::read_to_string(d.path().join("info")).unwrap_or_default();
            Some((if info.contains("HDMI") { 2 } else if usb { 1 } else { 0 }, dev))
        }).collect();
        devs.sort();
        let (rank, device) = *devs.first()?;
        Some(Out { index, id, device, rank })
    }).collect();
    v.sort_by_key(|o| (o.rank, o.index));
    v
}

/// Auriculares o altavoz Bluetooth conectados (dirección). Sin conexiones en /sys ni se pregunta
fn bluetooth() -> Option<String> {
    if !fs::read_dir("/sys/class/bluetooth").into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().contains(':')) { return None; }
    let o = std::process::Command::new("bluealsactl").arg("list-pcms").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?; bt_sink(&String::from_utf8_lossy(&o.stdout))
}
fn bt_sink(t: &str) -> Option<String> { let l = t.lines().find(|l| l.trim().ends_with("/a2dpsrc/sink"))?; let a = l.split("/dev_").nth(1)?.split('/').next()?.replace('_', ":"); (a.len() == 17 && a.chars().all(|c| c.is_ascii_hexdigit() || c == ':')).then_some(a) }
/// Con Bluetooth conectado el sonido va allí; se conserva la tarjeta elegida para cuando se desconecte
fn plan_bt(cur: &str, a: &str) -> Option<String> {
    if !cur.trim().is_empty() && !cur.starts_with("# BuzzOS") { return None; } let mut s = String::from("# BuzzOS: salida de sonido por Bluetooth (al desconectarlo vuelve la de antes)\n");
    if let Some(l) = cur.lines().find(|l| l.starts_with("# elegida: ")) { s += l; s += "\n"; }
    s += &format!("pcm.!default {{ type plug slave.pcm {{ type bluealsa device \"{a}\" profile \"a2dp\" }} }}\nctl.!default {{ type bluealsa device \"{a}\" }}\n"); (s != cur).then_some(s)
}

/// Contenido nuevo de ~/.asoundrc, o None si no hay que tocarlo
fn plan(cur: &str, outs: &[Out]) -> Option<String> {
    if !cur.trim().is_empty() && !cur.starts_with("# BuzzOS") { return None; }
    let chosen = cur.lines().find_map(|l| l.strip_prefix("# elegida: ")).map(|s| s.trim().to_string()).or_else(|| {
        // formato antiguo: solo el número
        let n: u32 = cur.lines().find_map(|l| l.strip_prefix("defaults.pcm.card "))?.trim().parse().ok()?;
        outs.iter().find(|o| o.index == n).map(|o| o.id.clone())
    });
    // si la elegida no está conectada se usa otra, pero se recuerda para cuando vuelva
    let o = chosen.as_ref().and_then(|c| outs.iter().find(|o| &o.id == c)).or(outs.first())?;
    let mut s = String::from("# BuzzOS: salida de sonido predeterminada (la escribe Configuración)\n");
    if let Some(c) = chosen { s += &format!("# elegida: {c}\n"); }
    s += &format!("defaults.pcm.!card \"{0}\"\ndefaults.pcm.device {1}\ndefaults.ctl.!card \"{0}\"\n", o.id, o.device);
    (s != cur).then_some(s)
}

pub fn ensure() {
    let Some(home) = std::env::var_os("HOME") else { return };
    let p = Path::new(&home).join(".asoundrc");
    let run = move || {
        let cur = match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return,
        };
        let new = match bluetooth() { Some(a) => plan_bt(&cur, &a), None => plan(&cur, &outputs(Path::new("/proc/asound"))) };
        if let Some(s) = new {
            if let Err(e) = fs::write(&p, s) { tracing::warn!("{}: {e}", p.display()); }
        }
    };
    run();
    // las tarjetas USB pueden aparecer un poco después de iniciar sesión
    // y los auriculares Bluetooth, en cualquier momento
    std::thread::spawn(move || { for s in [4, 10] { std::thread::sleep(Duration::from_secs(s)); run(); } let mut was = bluetooth(); loop { std::thread::sleep(Duration::from_secs(3)); let b = bluetooth(); if b != was { was = b; run(); } } });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o(index: u32, id: &str, device: u32, rank: u8) -> Out { Out { index, id: id.into(), device, rank } }

    #[test]
    fn tarjetas_con_salida() {
        let d = std::env::temp_dir().join(format!("buzz-snd-{}", std::process::id()));
        for (c, id, usb, pcms) in [(0, "U2K", true, &[("pcm0c", "USB Audio")][..]), (1, "USBMIC1", true, &[("pcm0p", "USB Audio"), ("pcm0c", "USB Audio")]),
                                   (2, "PCH", false, &[("pcm0p", "ALC221 Analog"), ("pcm0c", "ALC221 Analog")]), (3, "HDMI", false, &[("pcm7p", "HDMI 1"), ("pcm3p", "HDMI 0")])] {
            let c = d.join(format!("card{c}"));
            fs::create_dir_all(&c).unwrap();
            fs::write(c.join("id"), format!("{id}\n")).unwrap();
            if usb { fs::write(c.join("usbid"), "x").unwrap(); }
            for (p, i) in pcms { fs::create_dir_all(c.join(p)).unwrap(); fs::write(c.join(p).join("info"), format!("id: {i}\n")).unwrap(); }
        }
        let v = outputs(&d);
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(v, [o(2, "PCH", 0, 0), o(1, "USBMIC1", 0, 1), o(3, "HDMI", 3, 2)]);
    }

    #[test]
    fn por_bluetooth() {
        let a = bt_sink("/org/bluealsa/hci0/dev_00_1B_66_AA_0C_12/a2dpsrc/sink\n").unwrap(); assert_eq!(a, "00:1B:66:AA:0C:12"); assert_eq!(bt_sink("/org/bluealsa/hci0/dev_00/a2dpsnk/source\n"), None); assert_eq!(bt_sink("/x/dev_\"};evil/a2dpsrc/sink"), None);
        let c = plan_bt("# BuzzOS: x\n# elegida: HDMI\n", &a).unwrap(); assert!(c.contains("# elegida: HDMI\n") && c.contains("type bluealsa device \"00:1B:66:AA:0C:12\"")); assert_eq!(plan_bt(&c, &a), None); assert_eq!(plan_bt("pcm.mio x", &a), None);
        // al desconectar vuelve la elegida
        assert!(plan(&c, &[o(2, "PCH", 0, 0), o(3, "HDMI", 3, 2)]).unwrap().contains("defaults.pcm.!card \"HDMI\""));
    }

    #[test]
    fn eleccion() {
        let outs = [o(2, "PCH", 0, 0), o(1, "USBMIC1", 0, 1), o(3, "HDMI", 3, 2)];
        let auto = plan("", &outs).unwrap();
        assert!(auto.contains("defaults.pcm.!card \"PCH\"") && !auto.contains("elegida"));
        assert_eq!(plan(&auto, &outs), None);
        // formato antiguo con número: se convierte en identificador
        let old = plan("# BuzzOS: x\ndefaults.pcm.card 3\ndefaults.ctl.card 3\n", &outs).unwrap();
        assert!(old.contains("# elegida: HDMI\ndefaults.pcm.!card \"HDMI\"\ndefaults.pcm.device 3\n"));
        // desconectada: otra de momento, y vuelve a la elegida después
        let usb = plan("# BuzzOS: x\n# elegida: USBMIC1\n", &outs[..1]).unwrap();
        assert!(usb.contains("# elegida: USBMIC1\ndefaults.pcm.!card \"PCH\""));
        assert!(plan(&usb, &outs).unwrap().contains("defaults.pcm.!card \"USBMIC1\""));
        // archivo propio del usuario o ninguna salida: no se toca
        assert_eq!(plan("pcm.!default pulse\n", &outs), None);
        assert_eq!(plan("", &[]), None);
    }
}

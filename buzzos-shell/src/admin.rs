//! Permiso de administrador: oscurece la pantalla y pregunta «Sí» o «No» antes de abrir un programa como root.
//! Lo pide `buzz-admin ORDEN…` por el socket del shell («admin» y los argumentos en hexadecimal).
//!
//! La contraseña la escribe el usuario en el compositor y de aquí solo pasa a buzz-unlock y a sudo: quien
//! pide el permiso nunca la ve, y lo que se ejecuta es justo la orden que se enseñó.
use crate::{
    draw::*,
    shell::{to_buffer, Action, Greeter, Layer, Shell},
    state::Buzz,
};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use std::{
    io::Write,
    os::unix::{fs::MetadataExt, net::UnixStream, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
};
use tiny_skia::Pixmap;

pub struct Ask {
    cmd: Vec<String>,
    app: Option<usize>,
    name: String,
    /// el programa es del sistema (de root y nadie más puede cambiarlo)
    system: bool,
    reply: Option<UnixStream>,
    bg: MemoryRenderBuffer,
}

impl Ask {
    pub fn answer(&mut self, msg: &str) { if let Some(mut s) = self.reply.take() { let _ = writeln!(s, "{msg}"); } }

    /// Contraseña ya comprobada: lanza la orden con sudo
    pub fn launch(mut self, pw: String) {
        let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") else { return self.answer("error sin sesión") };
        let wl = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let mut c = Command::new("/usr/bin/sudo");
        c.args(["-k", "-S", "-p", "", "--", "/usr/bin/env"]).arg(format!("WAYLAND_DISPLAY={}", if wl.starts_with('/') { wl } else { format!("{rt}/{wl}") }));
        if let Ok(l) = std::env::var("LANG") { c.arg(format!("LANG={l}")); }
        c.args(&self.cmd).stdin(Stdio::piped()).env_remove("RUST_LOG");
        unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); }
        match c.spawn() {
            Ok(mut p) => {
                tracing::info!("como administrador: {:?}", self.cmd);
                self.answer("ok");
                std::thread::spawn(move || {
                    if let Some(mut i) = p.stdin.take() { let _ = i.write_all(format!("{pw}\n").as_bytes()); }
                    let _ = p.wait();
                });
            }
            Err(e) => self.answer(&format!("error {e}")),
        }
    }
}

/// ¿Está este usuario en el grupo de administradores?
fn is_admin() -> bool {
    let gid = std::fs::read_to_string("/etc/group").unwrap_or_default().lines()
        .find_map(|l| { let f: Vec<&str> = l.split(':').collect(); if f[0] == "wheel" { f.get(2)?.parse::<u32>().ok() } else { None } });
    let mut g = [0u32; 256];
    let n = unsafe { libc::getgroups(256, g.as_mut_ptr()) }.max(0) as usize;
    gid.is_some_and(|w| g[..n].contains(&w) || unsafe { libc::getgid() } == w)
}

/// Programa, y todas las carpetas hasta él, de root y sin permiso de escritura para otros
fn is_system(p: &Path) -> bool {
    p.ancestors().all(|d| std::fs::metadata(d).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0))
}

fn unhex(s: &str) -> Option<String> {
    if s.len() % 2 != 0 || !s.is_ascii() { return None; }
    String::from_utf8((0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect::<Option<Vec<_>>>()?).ok()
}

impl Buzz {
    pub fn admin_start<'a>(&mut self, args: impl Iterator<Item = &'a str>, s: UnixStream) {
        let say = |m: &str| { let _ = writeln!(&s, "{m}"); };
        let Some(mut cmd) = args.map(unhex).collect::<Option<Vec<_>>>().filter(|c| !c.is_empty()) else { return say("error orden no válida") };
        // ruta real: lo que se enseña es lo que se ejecuta
        let Some(path) = std::fs::canonicalize(&cmd[0]).ok().filter(|p| cmd[0].starts_with('/') && p.is_file()) else { return say("error ese programa no existe") };
        cmd[0] = path.display().to_string();
        if self.shell.greeter.is_some() { return say("busy"); }
        let no = |m: &str| crate::notify::post("Seguridad", "dialog-password", "No se puede abrir como administrador", m, crate::notify::Click::App, true);
        if !is_admin() { no("Tu usuario no es administrador de este equipo."); return say("error no es administrador"); }
        let Some(mut g) = Greeter::locked() else { no("Tu usuario no tiene contraseña. Ponle una para poder dar permiso."); return say("error sin contraseña") };
        if self.shell.snip.is_some() { self.snip_cancel(); }
        self.shell.close_popups();
        self.shell.blank = false;
        let mut bg = self.grab_screen().or_else(|| Pixmap::new(self.shell.size.0.max(1) as u32, self.shell.size.1.max(1) as u32)).unwrap();
        let (w, h) = (bg.width() as f32, bg.height() as f32);
        rect(&mut bg, 0.0, 0.0, w, h, rgba(0x000000, 0.62));
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let system = is_system(&path);
        // el nombre y el icono de una app solo para el programa instalado, no para otro que se llame igual
        let app = if system { self.shell.app_for_ids(&file, "") } else { None };
        let name = app.map(|a| self.shell.apps[a].name.clone()).unwrap_or(file);
        g.unlocked = true;
        g.ask = Some(Ask { cmd, app, name, system, reply: Some(s), bg: to_buffer(&bg) });
        self.cover(g);
    }

    pub fn admin_cancel(&mut self) {
        if let Some(mut a) = self.shell.greeter.take_if(|g| g.ask.is_some()).and_then(|g| g.ask) {
            a.answer("cancel");
            self.shell.just_unlocked = true; self.shell.dirty = true;
        }
    }
}

impl Shell {
    pub fn draw_admin(&mut self) {
        let (sw, sh) = self.size;
        let Some(mut g) = self.greeter.take() else { return };
        let Some(a) = g.ask.as_mut() else { self.greeter = Some(g); return };
        let (w, pad) = (456.0f32, 24.0f32);
        let shown = a.cmd.iter().map(|c| if c.is_empty() || c.contains(char::is_whitespace) { format!("{c:?}") } else { c.clone() }).collect::<Vec<_>>().join(" ")
            .chars().map(|c| if c.is_control() { '·' } else { c }).collect::<String>();
        let lines = self.wrap_any(&shown, 12.0, w - 2.0 * pad, 4);
        let extra = (lines.len() as f32 - 1.0) * 17.0;
        let h = 372.0 + extra;
        let (x, y) = (((sw as f32 - w) / 2.0).round(), ((sh as f32 - h) / 2.0).round());
        let mut pm = Pixmap::new(w as u32, h as u32).unwrap();
        round_rect(&mut pm, 0.0, 0.0, w, h, 8.0, rgb(0x2b2b2b));
        // cabecera: del color del sistema, o ámbar si el programa no es del sistema
        let head = if a.system { accent() } else { 0xf7b731 };
        round_rect(&mut pm, 0.0, 0.0, w, 40.0, 8.0, rgb(head));
        rect(&mut pm, 0.0, 20.0, w, 64.0, rgb(head));
        self.fonts.draw(&mut pm, "Permiso de administrador", pad, 25.0, 12.0, false, 0x101010);
        self.fonts.draw(&mut pm, "¿Permitir que este programa haga", pad, 50.0, 17.0, true, 0x101010);
        self.fonts.draw(&mut pm, "cambios en el equipo?", pad, 72.0, 17.0, true, 0x101010);
        self.icon(&mut pm, a.app, &a.name.clone(), pad, 102.0, 44.0);
        let n = self.fonts.ellipsize(&a.name, 17.0, true, w - pad * 2.0 - 60.0);
        self.fonts.draw(&mut pm, &n, pad + 60.0, 121.0, 17.0, true, TEXT);
        self.fonts.draw(&mut pm, if a.system { "Origen: instalado en el sistema" } else { "Origen desconocido: ábrelo solo si te fías" }, pad + 60.0, 141.0, 12.5, false, if a.system { MUTED } else { 0xf7b731 });
        for (i, l) in lines.iter().enumerate() { self.fonts.draw(&mut pm, l, pad, 172.0 + i as f32 * 17.0, 12.0, false, DIM); }
        let t = 200.0 + extra;
        let who = self.fonts.ellipsize(&format!("Contraseña de {}", g.users[0].1), 13.0, false, w - 2.0 * pad);
        self.fonts.draw(&mut pm, &who, pad, t + 4.0, 13.0, false, TEXT);
        let (fy, fw) = (t + 14.0, w - 2.0 * pad);
        round_rect(&mut pm, pad, fy, fw, 36.0, 4.0, rgb(0x1c1c1c));
        round_rect_stroke(&mut pm, pad + 0.5, fy + 0.5, fw - 1.0, 35.0, 4.0, rgba(0xffffff, 0.16), 1.0);
        rect(&mut pm, pad + 1.0, fy + 34.0, fw - 2.0, 2.0, rgb(accent()));
        let n = g.pw.chars().count().min(34);
        for i in 0..n { circle(&mut pm, pad + 16.0 + i as f32 * 11.0, fy + 18.0, 3.4, rgb(TEXT)); }
        if !g.busy { rect(&mut pm, pad + 11.0 + n as f32 * 11.0, fy + 9.0, 1.0, 18.0, rgb(TEXT)); }
        if g.busy { self.fonts.draw(&mut pm, "Comprobando…", pad, fy + 58.0, 12.5, false, MUTED); }
        else if let Some(e) = &g.error { self.fonts.draw(&mut pm, &format!("{e}. Vuelve a intentarlo."), pad, fy + 58.0, 12.5, false, 0xff99a4); }
        let (by, bw) = (h - 24.0 - 36.0, (w - 2.0 * pad - 8.0) / 2.0);
        for (i, (act, label)) in [(Action::GSubmit, "Sí"), (Action::AskNo, "No")].into_iter().enumerate() {
            let bx = pad + i as f32 * (bw + 8.0);
            let hov = self.hov(&act);
            let main = i == 0 && !g.pw.is_empty() && !g.busy;
            round_rect(&mut pm, bx, by, bw, 36.0, 4.0, if main { rgb(if hov { mix(accent(), 0xffffff, 0.15) } else { accent() }) } else { rgba(0xffffff, if hov { 0.12 } else { 0.07 }) });
            self.fonts.draw_centered(&mut pm, label, bx + bw / 2.0, by + 23.0, 13.5, false, if main { 0x101010 } else if i == 0 { DIM } else { TEXT });
            self.hit_at((x + bx) as i32, (y + by) as i32, bw as i32, 36, act);
        }
        round_rect_stroke(&mut pm, 0.5, 0.5, w - 1.0, h - 1.0, 8.0, rgba(0xffffff, 0.14), 1.0);
        self.push(&pm, x as i32, y as i32);
        self.layers.push(Layer { buf: a.bg.clone(), x: 0, y: 0 });
        self.greeter = Some(g);
    }

    /// Parte en líneas por donde haga falta; si no cabe todo, se nota
    fn wrap_any(&mut self, t: &str, px: f32, w: f32, max: usize) -> Vec<String> {
        let (mut out, mut cur) = (vec![], String::new());
        for c in t.chars() {
            cur.push(c);
            if self.fonts.width(&cur, px, false) > w { cur.pop(); out.push(std::mem::take(&mut cur)); cur.push(c); }
        }
        out.push(cur);
        if out.len() > max { out.truncate(max); let l = out.last_mut().unwrap(); l.pop(); l.pop(); l.push('…'); }
        out
    }
}

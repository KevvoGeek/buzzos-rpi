//! buzz-splash — pantalla de arranque y apagado de BuzzOS (el «plymouth» de BuzzOS)
//!
//! Dibuja en el framebuffer (/dev/fb0) un fondo negro con el logo de BuzzOS —en el mismo sitio en que
//! lo deja buzzboot— y el anillo de progreso giratorio de Windows 11. Pone la consola en modo gráfico
//! (KD_GRAPHICS), así los mensajes de los servicios no se ven; con Esc se vuelve al modo texto para
//! verlos. Termina con SIGTERM (lo envía /etc/rc.d/init.d/splash al acabar el arranque).
//!
//!   buzz-splash [--boot | --shutdown | --reboot]
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

static SANS: &[u8] = include_bytes!("../../../buzzos-gui/assets/fonts/Inter-Regular.ttf");
const ACCENT: u32 = 0x4cc2ff; // el mismo que buzzboot
static STOP: AtomicBool = AtomicBool::new(false);

const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;
const FBIOGET_FSCREENINFO: libc::c_ulong = 0x4602;
const KDSETMODE: libc::c_ulong = 0x4B3A;
const KD_TEXT: libc::c_int = 0;
const KD_GRAPHICS: libc::c_int = 1;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Bitfield { offset: u32, length: u32, msb_right: u32 }

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct VarInfo {
    xres: u32, yres: u32, xres_virtual: u32, yres_virtual: u32, xoffset: u32, yoffset: u32,
    bits_per_pixel: u32, grayscale: u32, red: Bitfield, green: Bitfield, blue: Bitfield, transp: Bitfield,
    nonstd: u32, activate: u32, height: u32, width: u32, accel_flags: u32, pixclock: u32,
    left_margin: u32, right_margin: u32, upper_margin: u32, lower_margin: u32, hsync_len: u32, vsync_len: u32,
    sync: u32, vmode: u32, rotate: u32, colorspace: u32, reserved: [u32; 4],
}

#[repr(C)]
struct FixInfo {
    id: [u8; 16], smem_start: libc::c_ulong, smem_len: u32, type_: u32, type_aux: u32, visual: u32,
    xpanstep: u16, ypanstep: u16, ywrapstep: u16, line_length: u32, mmio_start: libc::c_ulong, mmio_len: u32,
    accel: u32, capabilities: u16, reserved: [u16; 2],
}

struct Fb { _file: File, map: *mut u8, len: usize, w: u32, h: u32, stride: usize, bpp: u32, var: VarInfo, name: String }

impl Fb {
    fn open() -> Option<Fb> {
        let file = OpenOptions::new().read(true).write(true).open("/dev/fb0").ok()?;
        let fd = file.as_raw_fd();
        let mut var = VarInfo::default();
        let mut fix: FixInfo = unsafe { std::mem::zeroed() };
        unsafe {
            if libc::ioctl(fd, FBIOGET_VSCREENINFO, &mut var) < 0 || libc::ioctl(fd, FBIOGET_FSCREENINFO, &mut fix) < 0 { return None; }
        }
        if var.bits_per_pixel != 32 && var.bits_per_pixel != 16 { return None; }
        let len = fix.smem_len as usize;
        let map = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
        if map == libc::MAP_FAILED { return None; }
        Some(Fb { _file: file, map: map as *mut u8, len, w: var.xres, h: var.yres, stride: fix.line_length as usize, bpp: var.bits_per_pixel, var, name: fb_name() })
    }

    /// Copia un Pixmap (opaco) a la posición (x, y)
    fn blit(&self, pm: &Pixmap, x: i32, y: i32) {
        let data = pm.data();
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let bypp = (self.bpp / 8) as usize;
        for row in 0..ph {
            let fy = y + row;
            if fy < 0 || fy >= self.h as i32 { continue; }
            for col in 0..pw {
                let fx = x + col;
                if fx < 0 || fx >= self.w as i32 { continue; }
                let i = ((row * pw + col) * 4) as usize;
                let (r, g, b) = (data[i] as u32, data[i + 1] as u32, data[i + 2] as u32);
                let off = fy as usize * self.stride + fx as usize * bypp;
                if off + bypp > self.len { continue; }
                unsafe {
                    if self.bpp == 32 {
                        let v = (r << self.var.red.offset) | (g << self.var.green.offset) | (b << self.var.blue.offset);
                        (self.map.add(off) as *mut u32).write_volatile(v);
                    } else {
                        let v = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
                        (self.map.add(off) as *mut u16).write_volatile(v as u16);
                    }
                }
            }
        }
    }
}

impl Drop for Fb {
    fn drop(&mut self) { unsafe { libc::munmap(self.map as *mut libc::c_void, self.len); } }
}

fn fb_name() -> String { fs::read_to_string("/sys/class/graphics/fb0/name").unwrap_or_default().trim().to_string() }

fn rgb(c: u32) -> Color { Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255) }
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| { let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32); ((x + (y - x) * t) as u32) << s };
    ch(16) | ch(8) | ch(0)
}

fn hexagon(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c0: u32, c1: u32) {
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = std::f32::consts::PI / 3.0 * i as f32 + std::f32::consts::PI / 6.0;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.close();
    let Some(path) = pb.finish() else { return };
    let w = r * 3f32.sqrt() / 2.0;
    let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(cx - w, cy - r), tiny_skia::Point::from_xy(cx + w, cy + r),
        vec![tiny_skia::GradientStop::new(0.0, rgb(c0)), tiny_skia::GradientStop::new(1.0, rgb(c1))],
        tiny_skia::SpreadMode::Pad, Transform::identity()) else { return };
    let mut paint = Paint::default();
    paint.shader = shader;
    paint.anti_alias = true;
    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// El mismo logo (y en el mismo sitio) que dibuja buzzboot antes de cargar el kernel
fn logo(pm: &mut Pixmap, cx: f32, cy: f32, size: f32) {
    let r = size * 0.27;
    let (dx, dy) = (r * 3f32.sqrt() / 2.0 + 0.6, r * 1.5 / 2.0 + 0.4);
    let g = |c: u32| (mix(c, 0xffffff, 0.25), mix(c, 0x0a4fa8, 0.35));   // igual que el logo del escritorio
    let (l0, l1) = g(mix(ACCENT, 0xffffff, 0.35));
    let (m0, m1) = g(ACCENT);
    let (d0, d1) = g(mix(ACCENT, 0x000000, 0.25));
    hexagon(pm, cx - dx, cy - dy + r * 0.05, r - 0.8, l0, l1);
    hexagon(pm, cx + dx, cy - dy + r * 0.05, r - 0.8, m0, m1);
    hexagon(pm, cx, cy + dy + r * 0.05, r - 0.8, d0, d1);
}

fn text(pm: &mut Pixmap, font: &fontdue::Font, s: &str, cx: f32, top: f32, px: f32) {
    let width: f32 = s.chars().map(|c| font.metrics(c, px).advance_width).sum();
    let base = top + font.horizontal_line_metrics(px).map(|m| m.ascent).unwrap_or(px * 0.8);
    let mut pen = cx - width / 2.0;
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    for c in s.chars() {
        let (m, bmp) = font.rasterize(c, px);
        let gx = (pen + m.xmin as f32) as i32;
        let gy = (base - m.height as f32 - m.ymin as f32) as i32;
        for r in 0..m.height as i32 {
            for col in 0..m.width as i32 {
                let (x, y) = (gx + col, gy + r);
                if x < 0 || y < 0 || x >= w || y >= h { continue; }
                let a = bmp[(r * m.width as i32 + col) as usize] as u32;
                let i = ((y * w + x) * 4) as usize;
                for k in 0..3 { data[i + k] = ((data[i + k] as u32 * (255 - a) + 235 * a) / 255) as u8; }
            }
        }
        pen += m.advance_width;
    }
}

/// Anillo de progreso de Windows 11 (ProgressRing indeterminado de Fluent): un arco cuya cabeza y
/// cola se persiguen —se alarga hasta casi tres cuartos de vuelta y vuelve a encogerse— mientras todo
/// el anillo gira. `width` es el grosor del trazo.
fn spinner(pm: &mut Pixmap, cx: f32, cy: f32, radius: f32, width: f32, t: f32) {
    use std::f32::consts::PI;
    const PERIOD: f32 = 1.6;             // un ciclo alargar + encoger
    const MAX: f32 = 1.5 * PI;           // 270°
    let ease = |x: f32| { let x = x.clamp(0.0, 1.0); if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 } };
    let cycle = (t / PERIOD).floor();
    let q = t / PERIOD - cycle;
    let head = MAX * ease(q * 2.0);          // primera mitad: la cabeza se adelanta
    let tail = MAX * ease(q * 2.0 - 1.0);    // segunda mitad: la cola la alcanza
    let base = -PI / 2.0 + cycle * MAX + t * 2.0 * PI / 2.4;
    let (a0, a1) = (base + tail, base + head + 0.12);
    let steps = (((a1 - a0) * radius / 2.0).ceil() as usize).max(4);
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        let (x, y) = (cx + radius * a.cos(), cy + radius * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 255, 255, 255));
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

extern "C" fn on_term(_: libc::c_int) { STOP.store(true, Ordering::SeqCst); }

fn console_mode(mode: libc::c_int) {
    if let Ok(t) = OpenOptions::new().write(true).open("/dev/tty0") {
        unsafe { libc::ioctl(t.as_raw_fd(), KDSETMODE, mode); }
    }
}

fn console_write(s: &str) {
    if let Ok(mut t) = OpenOptions::new().write(true).open("/dev/tty0") { let _ = t.write_all(s.as_bytes()); }
}

/// Esc en la consola: lectura sin bloqueo del teclado de tty1 en modo crudo
struct Keys { fd: i32, old: Option<libc::termios> }
impl Keys {
    fn open() -> Keys {
        let fd = unsafe { libc::open(c"/dev/tty1".as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY) };
        let mut old = None;
        if fd >= 0 {
            let mut t: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut t) } == 0 {
                old = Some(t);
                t.c_lflag &= !(libc::ICANON | libc::ECHO);
                unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t); }
            }
        }
        Keys { fd, old }
    }
    fn escape(&self) -> bool {
        if self.fd < 0 { return false; }
        let mut b = [0u8; 16];
        let n = unsafe { libc::read(self.fd, b.as_mut_ptr() as *mut libc::c_void, b.len()) };
        n > 0 && b[..n as usize].contains(&27)
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        if self.fd >= 0 {
            if let Some(t) = self.old { unsafe { libc::tcflush(self.fd, libc::TCIFLUSH); libc::tcsetattr(self.fd, libc::TCSANOW, &t); } }
            unsafe { libc::close(self.fd); }
        }
    }
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "--boot".into());
    // vista previa para desarrollo: buzz-splash --png SALIDA [ancho alto segundos texto]
    // logo suelto con fondo transparente (icono del tema de GRUB): buzz-splash --logo SALIDA TAMAÑO
    if mode == "--logo" {
        let a: Vec<String> = std::env::args().collect();
        let n: u32 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(64);
        let mut pm = Pixmap::new(n, n).unwrap();
        logo(&mut pm, n as f32 / 2.0, n as f32 / 2.0, n as f32);
        pm.save_png(&a[2]).unwrap();
        return;
    }
    if mode == "--png" {
        let a: Vec<String> = std::env::args().collect();
        let (w, h) = (a.get(3).and_then(|v| v.parse().ok()).unwrap_or(1280u32), a.get(4).and_then(|v| v.parse().ok()).unwrap_or(800u32));
        let t: f32 = a.get(5).and_then(|v| v.parse().ok()).unwrap_or(0.9);
        let font = fontdue::Font::from_bytes(SANS, fontdue::FontSettings::default()).unwrap();
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(Color::BLACK);
        let (wf, hf) = (w as f32, h as f32);
        logo(&mut pm, wf / 2.0, hf * 0.42, hf * 0.16);
        let radius = (hf * 0.022).max(12.0);
        spinner(&mut pm, wf / 2.0, hf * 0.72, radius, (hf * 0.0045).max(2.5), t);
        if let Some(l) = a.get(6) { text(&mut pm, &font, l, wf / 2.0, hf * 0.72 + radius * 2.2, (hf * 0.026).max(16.0)); }
        pm.save_png(&a[2]).unwrap();
        return;
    }
    let label = match mode.as_str() { "--shutdown" => Some("Apagando"), "--reboot" => Some("Reiniciando"), _ => None };
    let shutdown = label.is_some();
    unsafe {
        libc::signal(libc::SIGTERM, on_term as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_term as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    let _ = fs::write("/run/buzz-splash.pid", format!("{}\n", std::process::id()));
    let font = fontdue::Font::from_bytes(SANS, fontdue::FontSettings::default()).ok();

    // el framebuffer puede tardar un poco en aparecer
    let t0 = Instant::now();
    let mut fb = loop {
        if let Some(f) = Fb::open() { break f; }
        if STOP.load(Ordering::SeqCst) || t0.elapsed() > Duration::from_secs(10) { let _ = fs::remove_file("/run/buzz-splash.pid"); return; }
        std::thread::sleep(Duration::from_millis(100));
    };
    // sin cursor ni texto encima: la consola sigue guardando los mensajes (se ven al pulsar Esc)
    console_write("\x1b[?25l");
    console_mode(KD_GRAPHICS);
    let keys = Keys::open();

    let start = Instant::now();
    let mut last_full = Instant::now() - Duration::from_secs(10);
    let mut escaped = false;
    while !STOP.load(Ordering::SeqCst) {
        // ¿cambió el framebuffer (simpledrm → driver de la GPU)? se vuelve a abrir
        if fb_name() != fb.name {
            std::thread::sleep(Duration::from_millis(200));
            if let Some(f) = Fb::open() { fb = f; last_full = Instant::now() - Duration::from_secs(10); }
        }
        let (w, h) = (fb.w as f32, fb.h as f32);
        let (scx, scy) = (w / 2.0, h * 0.72);
        let radius = (h * 0.022).max(12.0);
        let dot = (h * 0.0045).max(2.5);   // grosor del anillo
        // pantalla completa al principio y, al apagar, cada medio segundo (hasta que el escritorio suelta la pantalla)
        if last_full.elapsed() > Duration::from_millis(if shutdown { 500 } else { 3000 }) {
            if let Some(mut pm) = Pixmap::new(fb.w, fb.h) {
                pm.fill(Color::BLACK);
                logo(&mut pm, w / 2.0, h * 0.42, h * 0.16);
                if let (Some(l), Some(f)) = (label, font.as_ref()) { text(&mut pm, f, l, scx, scy + radius * 2.2, (h * 0.026).max(16.0)); }
                fb.blit(&pm, 0, 0);
                console_mode(KD_GRAPHICS);
            }
            last_full = Instant::now();
        }
        let box_ = (radius * 2.0 + dot * 4.0).ceil() as u32;
        if let Some(mut pm) = Pixmap::new(box_, box_) {
            pm.fill(Color::BLACK);
            let half = box_ as f32 / 2.0;
            spinner(&mut pm, half, half, radius, dot, start.elapsed().as_secs_f32());
            fb.blit(&pm, (scx - half) as i32, (scy - half) as i32);
        }
        if !shutdown && keys.escape() { escaped = true; break; }
        std::thread::sleep(Duration::from_millis(16));
    }
    drop(keys);
    if !escaped {
        // borrar los mensajes acumulados para que al volver al modo texto no aparezcan de golpe
        console_write("\x1b[2J\x1b[H");
    }
    console_write("\x1b[?25h");
    console_mode(KD_TEXT);
    let _ = fs::remove_file("/run/buzz-splash.pid");
}

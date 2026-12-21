//! Dibujo 2D de la interfaz del shell: tiny-skia para formas, fontdue para texto
use std::collections::HashMap;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};

static SANS: &[u8] = include_bytes!("../../buzzos-gui/assets/fonts/Inter-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../../buzzos-gui/assets/fonts/Inter-SemiBold.ttf");
/// Respaldo para símbolos que Inter no tiene
static FALLBACK: &[u8] = include_bytes!("../../buzzos-gui/assets/fonts/DejaVuSans.ttf");

pub fn rgb(hex: u32) -> Color { rgba(hex, 1.0) }
pub fn rgba(hex: u32, a: f32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, (a * 255.0) as u8)
}

// paleta oscura de estilo Fluent (la misma que las apps GPUI)
pub const BG: u32 = 0x202020;
pub const PANEL: u32 = 0x2c2c2c;
pub const PANEL_HI: u32 = 0x3a3a3a;
pub const BORDER: u32 = 0x3d3d3d;
pub const TEXT: u32 = 0xffffff;
pub const MUTED: u32 = 0xc5c5c5;
pub const DIM: u32 = 0x9d9d9d;
pub const DANGER: u32 = 0xc42b1c;
/// Color de énfasis por defecto (azul claro); se cambia en Ajustes → Personalización
pub const DEFAULT_ACCENT: u32 = 0x4cc2ff;

static ACCENT_NOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(DEFAULT_ACCENT);
pub fn accent() -> u32 { ACCENT_NOW.load(std::sync::atomic::Ordering::Relaxed) }
pub fn set_accent(c: u32) { ACCENT_NOW.store(c, std::sync::atomic::Ordering::Relaxed) }
/// "4cc2ff" o "#4cc2ff" → color
pub fn parse_hex(s: &str) -> Option<u32> {
    let t = s.trim().trim_start_matches('#');
    if t.len() == 6 { u32::from_str_radix(t, 16).ok() } else { None }
}
/// Mezcla lineal de dos colores (t = 0 → a, 1 → b)
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| -> u32 {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        ((x + (y - x) * t).round().clamp(0.0, 255.0) as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

pub struct Fonts {
    sans: fontdue::Font,
    bold: fontdue::Font,
    fallback: fontdue::Font,
    cache: HashMap<(char, u32, bool), (fontdue::Metrics, Vec<u8>)>,
}

impl Fonts {
    pub fn new() -> Self {
        let o = fontdue::FontSettings::default();
        Fonts { sans: fontdue::Font::from_bytes(SANS, o).unwrap(), bold: fontdue::Font::from_bytes(BOLD, fontdue::FontSettings::default()).unwrap(),
            fallback: fontdue::Font::from_bytes(FALLBACK, fontdue::FontSettings::default()).unwrap(), cache: HashMap::new() }
    }
    fn glyph(&mut self, c: char, px: f32, bold: bool) -> &(fontdue::Metrics, Vec<u8>) {
        let key = (c, (px * 10.0) as u32, bold);
        if !self.cache.contains_key(&key) {
            let f = if bold { &self.bold } else { &self.sans };
            let f = if f.lookup_glyph_index(c) == 0 && self.fallback.lookup_glyph_index(c) != 0 { &self.fallback } else { f };
            let g = f.rasterize(c, px);
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }
    pub fn width(&mut self, text: &str, px: f32, bold: bool) -> f32 {
        text.chars().map(|c| self.glyph(c, px, bold).0.advance_width).sum()
    }
    /// Recorta el texto con «…» para que quepa en max_w
    pub fn ellipsize(&mut self, text: &str, px: f32, bold: bool, max_w: f32) -> String {
        if self.width(text, px, bold) <= max_w { return text.to_string(); }
        let mut s = String::new();
        let ell = self.width("…", px, bold);
        let mut w = 0.0;
        for c in text.chars() {
            let a = self.glyph(c, px, bold).0.advance_width;
            if w + a + ell > max_w { break; }
            w += a; s.push(c);
        }
        s + "…"
    }
    /// Dibuja texto con la línea base en y; devuelve el ancho
    pub fn draw(&mut self, pm: &mut Pixmap, text: &str, x: f32, y: f32, px: f32, bold: bool, color: u32) -> f32 {
        let (cr, cg, cb) = ((color >> 16) as u8 as f32, (color >> 8) as u8 as f32, color as u8 as f32);
        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let mut pen = x;
        for c in text.chars() {
            let (m, bmp) = { let g = self.glyph(c, px, bold); (g.0, g.1.clone()) };
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (y - m.height as f32 - m.ymin as f32).round() as i32;
            let data = pm.data_mut();
            for row in 0..m.height as i32 {
                for col in 0..m.width as i32 {
                    let (px_, py_) = (gx + col, gy + row);
                    if px_ < 0 || py_ < 0 || px_ >= pw || py_ >= ph { continue; }
                    let a = bmp[(row * m.width as i32 + col) as usize] as f32 / 255.0;
                    if a <= 0.0 { continue; }
                    let i = ((py_ * pw + px_) * 4) as usize;
                    // mezcla "source over" sobre píxeles premultiplicados
                    let inv = 1.0 - a;
                    data[i] = (cr * a + data[i] as f32 * inv) as u8;
                    data[i + 1] = (cg * a + data[i + 1] as f32 * inv) as u8;
                    data[i + 2] = (cb * a + data[i + 2] as f32 * inv) as u8;
                    data[i + 3] = (255.0 * a + data[i + 3] as f32 * inv) as u8;
                }
            }
            pen += m.advance_width;
        }
        pen - x
    }
    pub fn draw_centered(&mut self, pm: &mut Pixmap, text: &str, cx: f32, y: f32, px: f32, bold: bool, color: u32) {
        let w = self.width(text, px, bold);
        self.draw(pm, text, cx - w / 2.0, y, px, bold, color);
    }
}

pub fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(c);
    p.anti_alias = true;
    p
}

pub fn round_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    if let Some(path) = rr_path(x, y, w, h, r) { pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None); }
}

pub fn round_rect_stroke(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color, width: f32) {
    if let Some(path) = rr_path(x, y, w, h, r) {
        let s = tiny_skia::Stroke { width, ..Default::default() };
        pm.stroke_path(&path, &paint(c), &s, Transform::identity(), None);
    }
}

pub fn rr_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y); pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r); pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h); pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r); pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Color) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) { pm.fill_rect(r, &paint(c), Transform::identity(), None); }
}

pub fn circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Color) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) { pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None); }
}

/// Hexágono (logo de BuzzOS) centrado en (cx, cy)
pub fn hexagon(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Color, stroke: Option<f32>) {
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = std::f32::consts::PI / 3.0 * i as f32 + std::f32::consts::PI / 6.0;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.close();
    let Some(p) = pb.finish() else { return };
    match stroke {
        Some(w) => pm.stroke_path(&p, &paint(c), &tiny_skia::Stroke { width: w, ..Default::default() }, Transform::identity(), None),
        None => pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None),
    }
}

/// Copia `src` escalada a un cuadrado de lado `size` en (x, y)
pub fn blit_scaled(pm: &mut Pixmap, src: &Pixmap, x: f32, y: f32, size: f32) {
    let s = size / src.width().max(src.height()) as f32;
    let mut pp = PixmapPaint::default();
    pp.quality = tiny_skia::FilterQuality::Bicubic;
    pm.draw_pixmap(0, 0, src.as_ref(), &pp, Transform::from_row(s, 0.0, 0.0, s, x, y), None);
}

/// Color estable para un nombre (fondo de iconos sin imagen)
pub fn name_color(name: &str) -> u32 {
    const C: [u32; 6] = [0x5aa9e6, 0x4cc38a, 0xe5484d, 0xf5b700, 0xa78bfa, 0xf97316];
    C[name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) as usize % C.len()]
}

/// Línea recta (para glifos de botones dibujados a mano)
pub fn line(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, w: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0); pb.line_to(x1, y1);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &paint(c), &tiny_skia::Stroke { width: w, line_cap: tiny_skia::LineCap::Round, ..Default::default() }, Transform::identity(), None);
    }
}

/// Logo de BuzzOS: panal de tres hexágonos con degradado del color de énfasis
pub fn logo(pm: &mut Pixmap, cx: f32, cy: f32, size: f32) {
    let r = size * 0.27;
    let (dx, dy) = (r * 3f32.sqrt() / 2.0 + 0.6, r * 1.5 / 2.0 + 0.4);
    let a = accent();
    // cada hexágono: su tono, más claro arriba a la izquierda y más profundo abajo a la derecha
    let g = |c: u32| (mix(c, 0xffffff, 0.25), mix(c, LOGO_DEEP, 0.35));
    let (l0, l1) = g(mix(a, 0xffffff, 0.35));
    let (m0, m1) = g(a);
    let (d0, d1) = g(mix(a, 0x000000, 0.25));
    hexagon_grad(pm, cx - dx, cy - dy + r * 0.05, r - 0.8, l0, l1);
    hexagon_grad(pm, cx + dx, cy - dy + r * 0.05, r - 0.8, m0, m1);
    hexagon_grad(pm, cx, cy + dy + r * 0.05, r - 0.8, d0, d1);
}
/// Azul profundo hacia el que oscurece el degradado del logo
const LOGO_DEEP: u32 = 0x0a4fa8;

/// Hexágono con degradado diagonal (arriba-izquierda → abajo-derecha), como los iconos Fluent
pub fn hexagon_grad(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c0: u32, c1: u32) {
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = std::f32::consts::PI / 3.0 * i as f32 + std::f32::consts::PI / 6.0;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.close();
    let Some(p) = pb.finish() else { return };
    let w = r * 3f32.sqrt() / 2.0;
    let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(cx - w, cy - r), tiny_skia::Point::from_xy(cx + w, cy + r),
        vec![tiny_skia::GradientStop::new(0.0, rgb(c0)), tiny_skia::GradientStop::new(1.0, rgb(c1))],
        tiny_skia::SpreadMode::Pad, Transform::identity()) else { return };
    let mut paint = Paint::default();
    paint.shader = shader;
    paint.anti_alias = true;
    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
}


/// Estilos de fondo integrados (Ajustes → Personalización → Fondo)
pub const WALLPAPERS: [(&str, &str); 5] = [("haz", "Haz"), ("ondas", "Ondas"), ("aurora", "Aurora"), ("flor", "Flor"), ("panal", "Panal")];

/// Fondo de pantalla. `style` es un estilo integrado o la ruta de una imagen PNG
pub fn wallpaper(w: u32, h: u32, style: &str) -> Pixmap {
    let (w, h) = (w.max(1), h.max(1));
    if style.starts_with('/') {
        if let Some(img) = std::fs::read(style).ok().and_then(|d| Pixmap::decode_png(&d).ok().or_else(|| decode_jpeg(&d))) { return cover(&img, w, h); }
        tracing::warn!("no se pudo leer el fondo {style} (PNG o JPEG): uso el integrado");
    }
    match style { "aurora" => wp_aurora(w, h), "flor" => wp_flower(w, h), "panal" => wp_honeycomb(w, h), "ondas" => wp_waves(w, h), _ => wp_beam(w, h) }
}

/// JPEG → Pixmap (fondos de pantalla propios)
fn decode_jpeg(data: &[u8]) -> Option<Pixmap> {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
    dec.decode_headers().ok()?;
    if dec.output_colorspace()? != ColorSpace::RGBA { return None; }
    let px = dec.decode().ok()?;
    let info = dec.info()?;
    Pixmap::from_vec(px, tiny_skia::IntSize::from_wh(info.width as u32, info.height as u32)?)
}

/// Escala una imagen para cubrir w×h (recortando lo que sobre)
fn cover(img: &Pixmap, w: u32, h: u32) -> Pixmap {
    let mut pm = Pixmap::new(w, h).unwrap();
    let s = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let (ox, oy) = ((w as f32 - img.width() as f32 * s) / 2.0, (h as f32 - img.height() as f32 * s) / 2.0);
    let mut pp = PixmapPaint::default(); pp.quality = tiny_skia::FilterQuality::Bicubic;
    pm.draw_pixmap(0, 0, img.as_ref(), &pp, Transform::from_row(s, 0.0, 0.0, s, ox, oy), None);
    pm
}

fn grad_fill(pm: &mut Pixmap, path: &tiny_skia::Path, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, u32, f32)]) {
    let st = stops.iter().map(|&(t, c, a)| tiny_skia::GradientStop::new(t, rgba(c, a))).collect();
    if let Some(sh) = tiny_skia::LinearGradient::new(tiny_skia::Point::from_xy(p0.0, p0.1), tiny_skia::Point::from_xy(p1.0, p1.1), st, tiny_skia::SpreadMode::Pad, Transform::identity()) {
        let mut p = Paint::default(); p.shader = sh; p.anti_alias = true;
        pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

fn glow(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: u32, a: f32) {
    let st = vec![tiny_skia::GradientStop::new(0.0, rgba(c, a)), tiny_skia::GradientStop::new(1.0, rgba(c, 0.0))];
    if let Some(sh) = tiny_skia::RadialGradient::new(tiny_skia::Point::from_xy(cx, cy), 0.0, tiny_skia::Point::from_xy(cx, cy), r, st, tiny_skia::SpreadMode::Pad, Transform::identity()) {
        let mut p = Paint::default(); p.shader = sh;
        if let Some(rc) = Rect::from_xywh(cx - r, cy - r, r * 2.0, r * 2.0) { pm.fill_rect(rc, &p, Transform::identity(), None); }
    }
}

fn base(w: u32, h: u32, top: u32, bottom: u32) -> Pixmap {
    let mut pm = Pixmap::new(w, h).unwrap();
    let full = PathBuilder::from_rect(Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap());
    grad_fill(&mut pm, &full, (0.0, 0.0), (w as f32 * 0.3, h as f32), &[(0.0, top, 1.0), (1.0, bottom, 1.0)]);
    pm
}

/// «Ondas»: cintas de seda que cruzan la pantalla, en el tono del color de énfasis
fn wp_waves(w: u32, h: u32) -> Pixmap {
    let a = accent();
    let mut pm = base(w, h, mix(a, 0x03040a, 0.90), mix(a, 0x020306, 0.80));
    let (wf, hf) = (w as f32, h as f32);
    glow(&mut pm, wf * 0.70, hf * 0.62, hf * 0.85, a, 0.30);
    glow(&mut pm, wf * 0.15, hf * 0.15, hf * 0.6, mix(a, 0x8a5cff, 0.5), 0.12);
    let n = 9;
    for k in 0..n {
        let t = k as f32 / (n - 1) as f32;
        let y0 = hf * (0.95 - 0.55 * t);
        let thick = hf * (0.035 + 0.05 * (1.0 - (t - 0.5).abs() * 2.0));
        let (c1, c2) = ((wf * 0.30, y0 - hf * (0.55 - 0.2 * t)), (wf * 0.62, y0 + hf * (0.35 - 0.15 * t)));
        let end = (wf * 1.05, y0 - hf * (0.62 - 0.1 * t));
        let mut pb = PathBuilder::new();
        pb.move_to(-wf * 0.05, y0);
        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1);
        pb.line_to(end.0, end.1 + thick * 0.6);
        pb.cubic_to(c2.0, c2.1 + thick * 1.6, c1.0, c1.1 + thick, -wf * 0.05, y0 + thick);
        pb.close();
        let light = mix(a, 0xffffff, 0.15 + 0.45 * t);
        if let Some(path) = pb.finish() {
            grad_fill(&mut pm, &path, (0.0, hf), (wf, 0.0), &[(0.0, a, 0.02), (0.4, light, 0.42 - 0.02 * k as f32), (0.75, a, 0.30), (1.0, mix(a, 0x000000, 0.3), 0.08)]);
        }
        // filo de luz
        let mut pb = PathBuilder::new();
        pb.move_to(-wf * 0.05, y0);
        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1);
        if let Some(edge) = pb.finish() {
            let st = vec![tiny_skia::GradientStop::new(0.0, rgba(light, 0.0)), tiny_skia::GradientStop::new(0.45, rgba(mix(light, 0xffffff, 0.4), 0.55)), tiny_skia::GradientStop::new(1.0, rgba(light, 0.05))];
            if let Some(sh) = tiny_skia::LinearGradient::new(tiny_skia::Point::from_xy(0.0, hf), tiny_skia::Point::from_xy(wf, 0.0), st, tiny_skia::SpreadMode::Pad, Transform::identity()) {
                let mut p = Paint::default(); p.shader = sh; p.anti_alias = true;
                pm.stroke_path(&edge, &p, &tiny_skia::Stroke { width: (hf / 900.0).max(1.0), ..Default::default() }, Transform::identity(), None);
            }
        }
    }
    pm
}

/// «Haz»: haces de luz que convergen en el logo de BuzzOS (fondo por defecto)
fn wp_beam(w: u32, h: u32) -> Pixmap {
    let a = accent();
    let mut pm = base(w, h, mix(a, 0x041452, 0.82), mix(a, 0x010422, 0.93));
    let (wf, hf) = (w as f32, h as f32);
    let size = hf * 0.40;
    let (lx, ly) = (wf * 0.70, hf * 0.42);              // centro del logo
    glow(&mut pm, lx, ly, hf * 1.05, mix(a, 0x1f5cff, 0.45), 0.38);
    glow(&mut pm, wf * 0.10, hf * 0.85, hf * 0.7, mix(a, 0x3050ff, 0.4), 0.16);
    // haces: nacen a la izquierda y se afilan hasta el borde izquierdo del logo
    let tip0 = (lx - size * 0.46, ly);
    let beams: [(f32, f32, f32); 9] = [  // (y inicial, grosor relativo, brillo)
        (0.08, 0.6, 0.30), (0.22, 1.0, 0.55), (0.33, 0.5, 0.35), (0.42, 1.4, 0.75), (0.50, 0.7, 0.45),
        (0.58, 1.1, 0.60), (0.70, 0.6, 0.35), (0.82, 1.3, 0.50), (0.95, 0.8, 0.30),
    ];
    for (k, &(y, th, br)) in beams.iter().enumerate() {
        let y0 = hf * y;
        let tip = (tip0.0 + (y - 0.5).abs() * size * 0.25, tip0.1 + (y - 0.5) * size * 0.55);
        let thick = hf * 0.085 * th;
        let bend = (k as f32 - 4.0) * hf * 0.025;
        let (c1, c2) = ((wf * 0.25, y0 + bend), (wf * 0.45, tip.1 + (y0 - tip.1) * 0.25));
        let mut pb = PathBuilder::new();
        pb.move_to(-wf * 0.05, y0 - thick / 2.0);
        pb.cubic_to(c1.0, c1.1 - thick * 0.4, c2.0, c2.1 - thick * 0.15, tip.0, tip.1);
        pb.cubic_to(c2.0, c2.1 + thick * 0.15, c1.0, c1.1 + thick * 0.4, -wf * 0.05, y0 + thick / 2.0);
        pb.close();
        let light = mix(a, 0xffffff, 0.2 + 0.4 * br);
        if let Some(path) = pb.finish() {
            grad_fill(&mut pm, &path, (0.0, 0.0), (tip.0, 0.0), &[(0.0, a, 0.0), (0.4, mix(a, 0x1f5cff, 0.3), 0.08 * br), (0.85, light, 0.30 * br), (1.0, 0xffffff, 0.55 * br)]);
        }
        // filo de luz en el centro del haz
        let mut pb = PathBuilder::new();
        pb.move_to(-wf * 0.05, y0);
        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, tip.0, tip.1);
        if let Some(edge) = pb.finish() {
            let st = vec![tiny_skia::GradientStop::new(0.0, rgba(light, 0.0)), tiny_skia::GradientStop::new(0.7, rgba(light, 0.35 * br)), tiny_skia::GradientStop::new(1.0, rgba(0xffffff, 0.8 * br))];
            if let Some(sh) = tiny_skia::LinearGradient::new(tiny_skia::Point::from_xy(0.0, 0.0), tiny_skia::Point::from_xy(tip.0, 0.0), st, tiny_skia::SpreadMode::Pad, Transform::identity()) {
                let mut p = Paint::default(); p.shader = sh; p.anti_alias = true;
                pm.stroke_path(&edge, &p, &tiny_skia::Stroke { width: (hf / 700.0).max(1.0), ..Default::default() }, Transform::identity(), None);
            }
        }
    }
    // velo ondulado por debajo (con su resplandor)
    glow(&mut pm, wf * 0.30, hf * 0.80, hf * 0.35, mix(a, 0x1f5cff, 0.3), 0.22);
    let mut pb = PathBuilder::new();
    pb.move_to(-wf * 0.05, hf * 0.78);
    pb.cubic_to(wf * 0.25, hf * 1.02, wf * 0.50, hf * 0.62, wf * 1.08, hf * 0.66);
    pb.line_to(wf * 1.08, hf * 0.685);
    pb.cubic_to(wf * 0.50, hf * 0.68, wf * 0.25, hf * 1.08, -wf * 0.05, hf * 0.86);
    pb.close();
    if let Some(path) = pb.finish() {
        grad_fill(&mut pm, &path, (0.0, 0.0), (wf, 0.0), &[(0.0, a, 0.10), (0.35, mix(a, 0xffffff, 0.45), 0.45), (0.75, a, 0.18), (1.0, a, 0.0)]);
    }
    // destellos
    let mut seed = 0x9e3779b9u32;
    let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed % 10000) as f32 / 10000.0 };
    for _ in 0..90 {
        let (x, y, r, al) = (rnd() * wf, rnd() * hf, 0.4 + rnd() * (hf / 900.0) * 1.4, 0.15 + rnd() * 0.5);
        let mut pb = PathBuilder::new(); pb.push_circle(x, y, r);
        if let Some(c) = pb.finish() { pm.fill_path(&c, &paint(rgba(mix(a, 0xffffff, 0.7), al)), FillRule::Winding, Transform::identity(), None); }
    }
    // el logo, con resplandor y bordes de luz
    glow(&mut pm, lx, ly, size * 0.95, mix(a, 0xffffff, 0.2), 0.55);
    let r = size * 0.27;
    let (dx, dy) = (r * 3f32.sqrt() / 2.0 + size * 0.012, r * 1.5 / 2.0 + size * 0.008);
    let g = |c: u32| (mix(c, 0xffffff, 0.30), mix(c, LOGO_DEEP, 0.30));
    let hexes = [(lx - dx, ly - dy, mix(a, 0xffffff, 0.35)), (lx + dx, ly - dy, a), (lx, ly + dy, mix(a, 0x000000, 0.25))];
    for &(x, y, c) in &hexes {
        let (c0, c1) = g(c);
        hexagon_grad(&mut pm, x, y, r - size * 0.015, c0, c1);
        hexagon(&mut pm, x, y, r - size * 0.015, rgba(mix(a, 0xffffff, 0.75), 0.75), Some((hf / 500.0).max(1.0)));
    }
    pm
}

/// «Aurora»: velos de luz verticales
fn wp_aurora(w: u32, h: u32) -> Pixmap {
    let a = accent();
    let mut pm = base(w, h, 0x05060a, mix(a, 0x05060a, 0.85));
    let (wf, hf) = (w as f32, h as f32);
    let cols = [mix(a, 0x3ddc97, 0.5), a, mix(a, 0xb388ff, 0.55)];
    for (k, c) in cols.iter().enumerate() {
        let x = wf * (0.25 + 0.25 * k as f32);
        let mut pb = PathBuilder::new();
        pb.move_to(x - wf * 0.25, hf * 1.05);
        pb.cubic_to(x - wf * 0.05, hf * 0.6, x + wf * 0.15, hf * 0.5, x - wf * 0.02, -hf * 0.05);
        pb.line_to(x + wf * 0.12, -hf * 0.05);
        pb.cubic_to(x + wf * 0.3, hf * 0.45, x + wf * 0.05, hf * 0.7, x + wf * 0.1, hf * 1.05);
        pb.close();
        if let Some(path) = pb.finish() {
            grad_fill(&mut pm, &path, (0.0, hf), (0.0, 0.0), &[(0.0, *c, 0.0), (0.45, *c, 0.32), (1.0, *c, 0.0)]);
        }
        glow(&mut pm, x, hf * 0.55, hf * 0.45, *c, 0.12);
    }
    pm
}

/// «Flor»: pétalos translúcidos superpuestos en el centro
fn wp_flower(w: u32, h: u32) -> Pixmap {
    let a = accent();
    let mut pm = base(w, h, mix(a, 0x0a0a12, 0.9), 0x07080c);
    let (wf, hf) = (w as f32, h as f32);
    let (cx, cy, r) = (wf * 0.5, hf * 0.56, hf * 0.42);
    glow(&mut pm, cx, cy, r * 1.4, a, 0.25);
    for k in 0..10 {
        let ang = std::f32::consts::PI * 2.0 * k as f32 / 10.0 + 0.3;
        let (ux, uy) = (ang.cos(), ang.sin());
        let (px, py) = (-uy, ux);
        let tip = (cx + ux * r, cy + uy * r);
        let wd = r * 0.32;
        let mut pb = PathBuilder::new();
        pb.move_to(cx, cy);
        pb.cubic_to(cx + ux * r * 0.3 + px * wd, cy + uy * r * 0.3 + py * wd, tip.0 + px * wd * 0.6, tip.1 + py * wd * 0.6, tip.0, tip.1);
        pb.cubic_to(tip.0 - px * wd * 0.6, tip.1 - py * wd * 0.6, cx + ux * r * 0.3 - px * wd, cy + uy * r * 0.3 - py * wd, cx, cy);
        pb.close();
        if let Some(path) = pb.finish() {
            let c = if k % 2 == 0 { mix(a, 0xffffff, 0.35) } else { mix(a, 0x000000, 0.15) };
            grad_fill(&mut pm, &path, (cx, cy), tip, &[(0.0, c, 0.05), (0.6, c, 0.38), (1.0, mix(c, 0xffffff, 0.4), 0.55)]);
        }
    }
    pm
}

/// «Panal»: el fondo clásico de BuzzOS
fn wp_honeycomb(w: u32, h: u32) -> Pixmap {
    let a = accent();
    let mut pm = base(w, h, mix(a, 0x16161a, 0.9), 0x101014);
    let r = 46.0f32;
    let (dx, dy) = (r * 3f32.sqrt(), r * 1.5);
    let mut row = 0;
    let mut y = -r;
    while y < h as f32 + r {
        let mut x = if row % 2 == 0 { 0.0 } else { dx / 2.0 } - dx;
        while x < w as f32 + dx {
            let t = ((x / w as f32) * 0.5 + (y / h as f32) * 0.5).clamp(0.0, 1.0);
            hexagon(&mut pm, x, y, r - 3.0, rgba(a, 0.015 + 0.06 * t * t), Some(1.5));
            x += dx;
        }
        y += dy; row += 1;
    }
    let (cx, cy) = (w as f32 * 0.78, h as f32 * 0.62);
    hexagon(&mut pm, cx, cy, 120.0, rgba(a, 0.10), None);
    hexagon(&mut pm, cx, cy, 120.0, rgba(a, 0.35), Some(3.0));
    pm
}

/// Versión muy desenfocada del fondo: base del material «Mica» de los paneles
pub fn blurred(src: &Pixmap) -> Pixmap {
    let (w, h) = (src.width(), src.height());
    let f = 32.0f32;
    let (sw, sh) = (((w as f32) / f).ceil().max(1.0) as u32, ((h as f32) / f).ceil().max(1.0) as u32);
    let mut small = Pixmap::new(sw, sh).unwrap();
    let mut pp = PixmapPaint::default(); pp.quality = tiny_skia::FilterQuality::Bilinear;
    // reducir por pasos (promedia más píxeles que un único salto)
    let mut cur = src.clone();
    while cur.width() / 2 >= sw.max(1) && cur.width() > sw * 2 {
        let (nw, nh) = ((cur.width() / 2).max(1), (cur.height() / 2).max(1));
        let mut n = Pixmap::new(nw, nh).unwrap();
        n.draw_pixmap(0, 0, cur.as_ref(), &pp, Transform::from_scale(nw as f32 / cur.width() as f32, nh as f32 / cur.height() as f32), None);
        cur = n;
    }
    small.draw_pixmap(0, 0, cur.as_ref(), &pp, Transform::from_scale(sw as f32 / cur.width() as f32, sh as f32 / cur.height() as f32), None);
    let mut out = Pixmap::new(w, h).unwrap();
    let mut pb = PixmapPaint::default(); pb.quality = tiny_skia::FilterQuality::Bicubic;
    out.draw_pixmap(0, 0, small.as_ref(), &pb, Transform::from_scale(w as f32 / sw as f32, h as f32 / sh as f32), None);
    out
}

/// Panel con material «Mica»: el fondo desenfocado de debajo, tintado, con esquinas redondeadas y borde fino.
/// (ox, oy) es la posición del panel en pantalla.
pub fn mica(pm: &mut Pixmap, blur: Option<&Pixmap>, ox: f32, oy: f32, x: f32, y: f32, w: f32, h: f32, r: f32, tint: f32) {
    let Some(path) = rr_path(x, y, w, h, r) else { return };
    if let Some(b) = blur {
        let pat = tiny_skia::Pattern::new(b.as_ref(), tiny_skia::SpreadMode::Pad, tiny_skia::FilterQuality::Nearest, 1.0, Transform::from_translate(-ox, -oy));
        let mut p = Paint::default(); p.shader = pat; p.anti_alias = true;
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        pm.fill_path(&path, &paint(rgba(BG, tint)), FillRule::Winding, Transform::identity(), None);
    } else {
        pm.fill_path(&path, &paint(rgba(BG, 0.97)), FillRule::Winding, Transform::identity(), None);
    }
    round_rect_stroke(pm, x + 0.5, y + 0.5, w - 1.0, h - 1.0, r, rgba(0xffffff, 0.09), 1.0);
}

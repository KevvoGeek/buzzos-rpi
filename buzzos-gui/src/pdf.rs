//! PDF: dibujar páginas y sacar su texto con hayro (Rust, sin código inseguro). Un hilo tiene el documento abierto y atiende por turnos
use hayro::{hayro_interpret::{font::{Glyph, GlyphRun}, hayro_cmap::BfString, interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterSettings, SoftMask}, hayro_syntax::{DecryptionError, LoadPdfError, Pdf}, kurbo::{BezPath, Point, Rect}, render, PixmapSettings, RenderCache, RenderSettings};
use std::{panic::{catch_unwind, AssertUnwindSafe}, path::Path, sync::{mpsc::{channel, Sender}, Arc}};

#[derive(Debug, PartialEq)]
pub enum Fail { Password, Other(String) }
/// Una letra y su caja, en puntos desde arriba a la izquierda de la página
#[derive(Clone)]
pub struct Ch { pub c: String, pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub enum Out { Page { n: usize, scale: f32, img: Option<(u32, u32, Vec<u8>)> }, Text { n: usize, t: Arc<Vec<Ch>> } }
pub enum Ask { Page(usize, f32), Text(usize) }
pub struct Doc { pub sizes: Vec<(f32, f32)>, pub title: Option<String>, pub ask: Sender<Ask> }

struct Text(Vec<Ch>);
impl<'a> Device<'a> for Text {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {} fn push_clip_path(&mut self, _: &ClipPath) {} fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {} fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {} fn pop_clip(&mut self) {} fn pop_transparency_group(&mut self) {}
    fn draw_glyph_run(&mut self, r: &GlyphRun<'_, 'a>, p: DrawProps<'a>, _: &DrawMode) {
        for g in r.glyphs() {
            let Some(u) = g.as_unicode() else { continue }; let c = match u { BfString::Char(c) => c.to_string(), BfString::String(s) => s }; if c.chars().all(char::is_control) || self.0.len() > 2_000_000 { continue; }
            let t = p.transform * g.transform(); let o = t * Point::ZERO; let up = t * Point::new(0., 1000.); let h = (up - o).hypot() as f32; let adv = match &**g { Glyph::Type3(t) => t.advance_width(), Glyph::Outline(g) => g.advance_width() }.unwrap_or(500.); let e = t * Point::new(adv as f64, 0.);
            if !(o.x.is_finite() && o.y.is_finite() && e.x.is_finite() && h.is_finite()) { continue; } self.0.push(Ch { c, x: o.x.min(e.x) as f32, y: o.y as f32 - h * 0.8, w: (e.x - o.x).abs() as f32, h });
        }
    }
}
/// Pone los espacios y saltos de línea que en un PDF no existen: solo hay letras sueltas
fn join(v: Vec<Ch>) -> Vec<Ch> {
    let mut o: Vec<Ch> = Vec::with_capacity(v.len() * 6 / 5);
    for c in v {
        if let Some(p) = o.last().cloned() { let (pe, b) = (p.x + p.w, |c: &Ch| c.y + c.h * 0.8); let line = (b(&c) - b(&p)).abs() > p.h.max(c.h) * 0.5 || c.x < p.x - p.h * 2.;
            if line { o.push(Ch { c: "\n".into(), x: pe, w: 0., ..p }); } else if c.x - pe > p.h.min(c.h) * 0.18 && p.c != " " && c.c != " " { o.push(Ch { c: " ".into(), x: pe, w: c.x - pe, ..p }); } }
        o.push(c);
    }
    o
}
fn page_text(pdf: &Pdf, n: usize) -> Vec<Ch> {
    let Some(p) = pdf.pages().get(n) else { return vec![] }; let (w, h) = p.render_dimensions(); let cache = hayro::hayro_interpret::InterpreterCache::new(); let t = p.initial_transform(true); let t = hayro::hayro_interpret::util::TransformExt::to_kurbo(&t);
    let mut cx = Context::new(t, Rect::new(0., 0., w as f64, h as f64), &cache, p.xref(), InterpreterSettings::default()); let mut d = Text(vec![]); interpret_page(p, &mut cx, &mut d); join(d.0)
}
fn load(p: &Path, pw: &str) -> Result<Pdf, Fail> {
    let d = std::fs::read(p).map_err(|e| Fail::Other(crate::edit::why(&e)))?;
    // un archivo retorcido puede hacer fallar al lector: no se lleva la ventana por delante
    match catch_unwind(AssertUnwindSafe(|| Pdf::new_with_password(d, pw))) { Ok(Ok(p)) if p.len() > 0 => Ok(p), Ok(Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected))) => Err(Fail::Password), Ok(Err(LoadPdfError::Decryption(_))) => Err(Fail::Other("Está cifrado de una forma que no se sabe leer".into())), _ => Err(Fail::Other("No es un PDF o está dañado".into())) }
}
/// Todo el texto, para buscar
pub fn text(p: &Path, max: usize) -> Option<String> {
    let d = load(p, "").ok()?; let mut s = String::new(); for n in 0..d.len() { if s.len() > max { break; } let t = catch_unwind(AssertUnwindSafe(|| page_text(&d, n))).unwrap_or_default(); t.iter().for_each(|c| s.push_str(&c.c)); s.push('\n'); } Some(s)
}
pub fn open(p: &Path, pw: &str, out: impl Fn(Out) -> bool + Send + 'static) -> Result<Doc, Fail> {
    let pdf = load(p, pw)?; let sizes = pdf.pages().iter().map(|p| { let (w, h) = p.render_dimensions(); (w.clamp(1., 20000.), h.clamp(1., 20000.)) }).collect(); let title = pdf.metadata().title.as_ref().map(|t| String::from_utf8_lossy(t).trim().to_string()).filter(|t| !t.is_empty() && !t.contains('\u{fffd}')); let (ask, rx) = channel::<Ask>();
    // las páginas con muchos dibujos anidados gastan pila
    std::thread::Builder::new().stack_size(64 << 20).spawn(move || {
        let mut cache = RenderCache::new(); let set = InterpreterSettings::default(); let mut q: Vec<Ask> = vec![];
        loop {
            if q.is_empty() { match rx.recv() { Ok(a) => q.push(a), Err(_) => return } } q.extend(rx.try_iter());
            // primero lo último que se ha pedido ver; el texto, cuando no haya nada que dibujar
            let i = q.iter().rposition(|a| matches!(a, Ask::Page(..))).unwrap_or(0); let o = match q.remove(i) {
                Ask::Page(n, scale) => { q.retain(|a| !matches!(a, Ask::Page(m, _) if *m == n)); let Some(p) = pdf.pages().get(n) else { continue }; let (w, h) = p.render_dimensions(); let s = scale.min(8000. / w.max(h).max(1.));
                    let r = catch_unwind(AssertUnwindSafe(|| { let m = render(p, &cache, &set, &RenderSettings::default(), &PixmapSettings { x_scale: s, y_scale: s, bg_color: hayro::vello_cpu::color::palette::css::WHITE }); let (w, h) = (m.width() as u32, m.height() as u32); let mut d = m.data_as_u8_slice().to_vec(); for p in d.chunks_exact_mut(4) { p.swap(0, 2); } (w, h, d) }));
                    if r.is_err() { cache = RenderCache::new(); } Out::Page { n, scale, img: r.ok().filter(|i| i.0 > 0 && i.1 > 0) } }
                Ask::Text(n) => Out::Text { n, t: Arc::new(catch_unwind(AssertUnwindSafe(|| page_text(&pdf, n))).unwrap_or_default()) },
            }; if !out(o) { return; }
        }
    }).map_err(|e| Fail::Other(e.to_string()))?; Ok(Doc { sizes, title, ask })
}

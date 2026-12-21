//! Imágenes: cargar (con la orientación de la cámara), reducir bien, animaciones y miniaturas guardadas en la caché
use gpui::RenderImage;
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageReader, RgbaImage};
use std::{io::{BufReader, Cursor}, path::{Path, PathBuf}, sync::Arc, time::UNIX_EPOCH};

pub const EXTS: [&str; 18] = ["png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "tif", "tiff", "ico", "svg", "ppm", "pgm", "tga", "qoi", "hdr"];
pub fn is_image(p: &Path) -> bool { p.extension().is_some_and(|e| EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())) }
fn ext(p: &Path) -> String { p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }

/// Las tarjetas gráficas antiguas no pasan de aquí en una textura
const MAX: u32 = 8192;

pub struct Pic {
    /// tamaño real
    pub w: u32, pub h: u32,
    /// la imagen y sus mitades sucesivas: se pinta la más pequeña que cubra lo que se ve, y así no hace dientes
    pub levels: Vec<Arc<RenderImage>>,
    /// milisegundos de cada fotograma (vacío: no es una animación)
    pub delays: Vec<u32>,
    pub bytes: usize,
}

fn texture(mut m: RgbaImage) -> Arc<RenderImage> {
    // GPUI las quiere en BGRA
    for p in m.chunks_exact_mut(4) { p.swap(0, 2); }
    Arc::new(RenderImage::new(vec![Frame::new(m)]))
}

/// La mitad de cada lado, promediando de cuatro en cuatro (sin que lo transparente manche los bordes)
fn half(m: &RgbaImage) -> RgbaImage {
    let (w, h) = m.dimensions();
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let (s, row) = (m.as_raw(), w as usize * 4);
    let mut o = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh as usize {
        for x in 0..nw as usize {
            let (mut c, mut a) = ([0u32; 3], 0u32);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = (y * 2 + dy).min(h as usize - 1) * row + (x * 2 + dx).min(w as usize - 1) * 4;
                let al = s[i + 3] as u32;
                a += al; for k in 0..3 { c[k] += s[i + k] as u32 * al; }
            }
            if a == 0 { o.extend([0; 4]); } else { o.extend([((c[0] + a / 2) / a) as u8, ((c[1] + a / 2) / a) as u8, ((c[2] + a / 2) / a) as u8, ((a + 2) / 4) as u8]); }
        }
    }
    RgbaImage::from_raw(nw, nh, o).unwrap()
}

impl Pic {
    pub fn new(m: RgbaImage) -> Self {
        let (w, h) = m.dimensions();
        let mut m = if w.max(h) > MAX { DynamicImage::ImageRgba8(m).resize(MAX, MAX, image::imageops::FilterType::Triangle).to_rgba8() } else { m };
        let (mut levels, mut bytes) = (vec![], 0);
        loop {
            let next = (m.width().max(m.height()) > 512).then(|| half(&m));
            bytes += m.as_raw().len();
            levels.push(texture(m));
            match next { Some(n) => m = n, None => break }
        }
        Pic { w, h, levels, delays: vec![], bytes }
    }
    /// Nivel adecuado para verla con ese ancho en píxeles de pantalla
    pub fn level(&self, shown: f32) -> &Arc<RenderImage> {
        self.levels.iter().rev().find(|l| l.size(0).width.0 as f32 >= shown).unwrap_or(&self.levels[0])
    }
    fn animated(frames: Vec<Frame>) -> Option<Self> {
        let (w, h) = frames.first()?.buffer().dimensions();
        let delays = frames.iter().map(|f| { let (n, d) = f.delay().numer_denom_ms(); let ms = n / d.max(1); if ms < 20 { 100 } else { ms } }).collect();
        let frames: Vec<Frame> = frames.into_iter().map(|f| { let mut b = f.into_buffer(); for p in b.chunks_exact_mut(4) { p.swap(0, 2); } Frame::new(b) }).collect();
        let bytes = frames.len() * w as usize * h as usize * 4;
        Some(Pic { w, h, levels: vec![Arc::new(RenderImage::new(frames))], delays, bytes })
    }
}

fn why(e: image::ImageError) -> String {
    match e {
        image::ImageError::Unsupported(_) => "este formato de imagen no se admite".into(),
        image::ImageError::Limits(_) => "la imagen es demasiado grande".into(),
        image::ImageError::IoError(e) if e.kind() == std::io::ErrorKind::NotFound => "el archivo ya no está".into(),
        image::ImageError::IoError(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "no tienes permiso para leerla".into(),
        _ => "el archivo está dañado o no es una imagen".into(),
    }
}

/// Píxeles ya orientados. `side`: tamaño del lado mayor para los dibujos vectoriales
pub fn pixels(p: &Path, side: u32) -> Result<RgbaImage, String> {
    if ext(p) == "svg" { return svg(&std::fs::read(p).map_err(|e| why(image::ImageError::IoError(e)))?, side); }
    decode(ImageReader::open(p).map_err(|e| why(image::ImageError::IoError(e)))?)
}
/// Igual, con los datos en memoria (carátulas)
pub fn from_bytes(d: &[u8]) -> Result<RgbaImage, String> { decode(ImageReader::new(Cursor::new(d))) }

fn decode<R: std::io::BufRead + std::io::Seek>(r: ImageReader<R>) -> Result<RgbaImage, String> {
    // por el contenido y no por la extensión: hay muchos .jpg que son otra cosa
    let mut r = r.with_guessed_format().map_err(|e| why(image::ImageError::IoError(e)))?;
    let mut l = image::Limits::default(); l.max_alloc = Some(1 << 30); l.max_image_width = Some(40_000); l.max_image_height = Some(40_000);
    r.limits(l);
    let mut d = r.into_decoder().map_err(why)?;
    let o = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut m = DynamicImage::from_decoder(d).map_err(why)?;
    m.apply_orientation(o);
    Ok(m.into_rgba8())
}

fn svg(d: &[u8], side: u32) -> Result<RgbaImage, String> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::OnceLock<Arc<usvg::fontdb::Database>> = std::sync::OnceLock::new();
    let fonts = FONTS.get_or_init(|| { let mut f = usvg::fontdb::Database::new(); f.load_system_fonts(); Arc::new(f) }).clone();
    // un dibujo no tiene por qué leer otros archivos del equipo
    let mut o = usvg::Options { fontdb: fonts, ..Default::default() };
    o.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let t = usvg::Tree::from_data(d, &o).map_err(|_| "el dibujo SVG está dañado".to_string())?;
    let s = t.size();
    let k = side as f32 / s.width().max(s.height());
    let mut pm = tiny_skia::Pixmap::new((s.width() * k).ceil().max(1.0) as u32, (s.height() * k).ceil().max(1.0) as u32).ok_or("el dibujo no tiene tamaño")?;
    resvg::render(&t, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let (w, h) = (pm.width(), pm.height());
    let px = pm.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    Ok(RgbaImage::from_raw(w, h, px).unwrap())
}

/// Carga para verla. Las animaciones, enteras hasta un límite de memoria
pub fn load(p: &Path) -> Result<Pic, String> {
    let open = || std::fs::File::open(p).ok().map(BufReader::new);
    let take = |f: image::Frames| { let (mut v, mut n) = (vec![], 0usize); for x in f { let Ok(x) = x else { break }; n += x.buffer().as_raw().len(); if n > 400 << 20 { break; } v.push(x); } v };
    let frames = match ext(p).as_str() {
        "gif" => open().and_then(|f| image::codecs::gif::GifDecoder::new(f).ok()).map(|d| take(d.into_frames())),
        "webp" => open().and_then(|f| image::codecs::webp::WebPDecoder::new(f).ok()).filter(|d| d.has_animation()).map(|d| take(d.into_frames())),
        "png" | "apng" => open().and_then(|f| image::codecs::png::PngDecoder::new(f).ok()).filter(|d| d.is_apng().unwrap_or(false)).and_then(|d| d.apng().ok()).map(|d| take(d.into_frames())),
        _ => None,
    };
    if let Some(v) = frames.filter(|v| v.len() > 1 && v[0].buffer().width().max(v[0].buffer().height()) <= MAX) { if let Some(a) = Pic::animated(v) { return Ok(a); } }
    pixels(p, 2048).map(Pic::new)
}

fn shrink(mut m: RgbaImage, side: u32) -> RgbaImage {
    while m.width().min(m.height()) >= side * 4 { m = half(&m); }
    if m.width().max(m.height()) <= side { return m; }
    DynamicImage::ImageRgba8(m).resize(side, side, image::imageops::FilterType::Triangle).to_rgba8()
}

pub fn small(d: &[u8], side: u32) -> Option<Arc<RenderImage>> { Some(texture(shrink(from_bytes(d).ok()?, side))) }

pub const THUMB: u32 = 320;
/// Miniatura; se guarda en ~/.cache/buzz-photos y se rehace si el archivo cambia
pub fn thumb(p: &Path) -> Option<Arc<RenderImage>> {
    use std::hash::{Hash, Hasher};
    let m = std::fs::metadata(p).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (p, m.len(), m.modified().ok()?.duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)).hash(&mut h);
    let dir = PathBuf::from(std::env::var_os("HOME")?).join(".cache/buzz-photos");
    let f = dir.join(format!("{:016x}.png", h.finish()));
    if let Some(t) = std::fs::read(&f).ok().and_then(|d| from_bytes(&d).ok()) { return Some(texture(t)); }
    let t = shrink(pixels(p, THUMB).ok()?, THUMB);
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
    if t.save_with_format(&tmp, image::ImageFormat::Png).is_ok() { let _ = std::fs::rename(&tmp, &f); } else { let _ = std::fs::remove_file(&tmp); }
    Some(texture(t))
}

/// Guarda en el formato de la extensión
pub fn save(m: &RgbaImage, to: &Path) -> Result<(), String> {
    let r = match ext(to).as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => std::fs::File::create_new(to).map_err(image::ImageError::IoError).and_then(|f| image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), 95).encode_image(&DynamicImage::ImageRgba8(m.clone()).to_rgb8())),
        _ => m.save_with_format(to, image::ImageFormat::Png),
    };
    r.map_err(|e| { let _ = std::fs::remove_file(to); match e { image::ImageError::IoError(e) => e.to_string(), e => e.to_string() } })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imagenes() {
        let d = std::env::temp_dir().join(format!("buzz-pic-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        // izquierda roja, derecha azul
        let m = RgbaImage::from_fn(3000, 1000, |x, _| if x < 1500 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        for n in ["a.png", "b.jpg"] { save(&m, &d.join(n)).unwrap(); }
        for f in ["c.webp", "d.bmp", "e.tiff", "f.qoi", "g.tga"] { if f.ends_with("tga") { DynamicImage::ImageRgba8(m.clone()).save(d.join(f)).unwrap(); } else { m.save(d.join(f)).unwrap(); } }
        for n in ["a.png", "b.jpg", "c.webp", "d.bmp", "e.tiff", "f.qoi"] {
            let p = load(&d.join(n)).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert_eq!((p.w, p.h, p.levels.len()), (3000, 1000, 4), "{n}");
            assert_eq!(p.level(700.0).size(0).width.0, 750); assert_eq!(p.level(9000.0).size(0).width.0, 3000);
            let px = &p.levels[3].as_bytes(0).unwrap()[..4]; assert!(px[0] < 10 && px[2] > 245, "{n} {px:?}");
        }
        // foto de móvil girada: JPEG con orientación 6 (90° a la derecha) en su EXIF
        let j = std::fs::read(d.join("b.jpg")).unwrap();
        let exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let mut r = j[..2].to_vec(); r.extend([0xff, 0xe1]); r.extend(((exif.len() + 2) as u16).to_be_bytes()); r.extend(exif); r.extend(&j[2..]);
        std::fs::write(d.join("r.jpg"), r).unwrap();
        let p = pixels(&d.join("r.jpg"), 0).unwrap();
        assert_eq!(p.dimensions(), (1000, 3000)); assert!(p.get_pixel(500, 100).0[0] > 245 && p.get_pixel(500, 2900).0[2] > 245);
        // extensión equivocada, archivo roto, vacío e inexistente
        std::fs::copy(d.join("a.png"), d.join("mal.jpg")).unwrap(); assert!(load(&d.join("mal.jpg")).is_ok());
        std::fs::write(d.join("roto.png"), &std::fs::read(d.join("a.png")).unwrap()[..200]).unwrap(); std::fs::write(d.join("vacio.gif"), "").unwrap();
        for n in ["roto.png", "vacio.gif", "no.png"] { assert!(load(&d.join(n)).is_err(), "{n}"); }
        std::fs::write(d.join("s.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="lime"/></svg>"#).unwrap();
        let s = load(&d.join("s.svg")).unwrap(); assert_eq!((s.w, s.h), (2048, 1024)); assert_eq!(&s.levels[0].as_bytes(0).unwrap()[..4], [0, 255, 0, 255]);
        // animación
        { let mut g = image::codecs::gif::GifEncoder::new(std::fs::File::create(d.join("an.gif")).unwrap());
          g.encode_frames((0..3).map(|i| Frame::from_parts(RgbaImage::from_pixel(40, 30, image::Rgba([i * 100, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(150, 1)))).unwrap(); }
        let a = load(&d.join("an.gif")).unwrap(); assert_eq!((a.w, a.delays.clone()), (40, vec![150, 150, 150]));
        // lo transparente no oscurece el borde al reducir
        let t = half(&RgbaImage::from_fn(2, 2, |x, _| if x == 0 { image::Rgba([255, 255, 255, 255]) } else { image::Rgba([0, 0, 0, 0]) }));
        assert_eq!(t.get_pixel(0, 0).0, [255, 255, 255, 128]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

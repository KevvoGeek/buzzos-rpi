//! Temas de iconos freedesktop (Papirus, Tela…): búsqueda con herencia y renderizado SVG/PNG
use std::{collections::HashMap, path::{Path, PathBuf}};
use tiny_skia::{Pixmap, Transform};

pub struct Icons {
    chain: Vec<PathBuf>,
    cache: HashMap<(String, u32), Option<Pixmap>>,
}

const SUBDIRS: [&str; 9] = ["apps", "places", "devices", "mimetypes", "actions", "panel", "status", "categories", "emblems"];

fn bases() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(x) = std::env::var("BUZZ_ICON_DIRS") { v.extend(x.split(':').map(PathBuf::from)); }
    if let Ok(h) = std::env::var("HOME") { v.push(PathBuf::from(h).join(".local/share/icons")); }
    v.push("/usr/share/icons".into());
    v
}

impl Icons {
    pub fn new() -> Self {
        let theme = std::env::var("BUZZ_ICON_THEME").ok()
            .or_else(|| crate::shell::config("icon-theme").map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Papirus-Dark".into());
        let mut chain = vec![];
        let mut todo = vec![theme];
        while let Some(t) = todo.pop() {
            if chain.iter().any(|p: &PathBuf| p.file_name().is_some_and(|n| n == t.as_str())) { continue; }
            for b in bases() {
                let d = b.join(&t);
                if d.join("index.theme").exists() || d.is_dir() {
                    if let Ok(idx) = std::fs::read_to_string(d.join("index.theme")) {
                        if let Some(l) = idx.lines().find(|l| l.starts_with("Inherits=")) {
                            // en orden: el primero heredado se mira antes
                            let mut inh: Vec<String> = l[9..].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                            inh.reverse();
                            todo.extend(inh);
                        }
                    }
                    chain.push(d);
                    break;
                }
            }
        }
        for b in bases() { let h = b.join("hicolor"); if h.is_dir() && !chain.contains(&h) { chain.push(h); } }
        tracing::info!("iconos: {:?}", chain.iter().map(|p| p.display().to_string()).collect::<Vec<_>>());
        Icons { chain, cache: HashMap::new() }
    }

    fn find(&self, name: &str, size: u32) -> Option<PathBuf> {
        let mut sizes = vec![size];
        for s in [64, 48, 96, 128, 256, 32, 24, 22, 16] { if !sizes.contains(&s) { sizes.push(s); } }
        // preferimos un tamaño >= al pedido; los de menos de 32 px se dejan para el final porque
        // temas como Fluent los dibujan monocromos (pensados para paneles)
        sizes.sort_by_key(|&s| if s < 32 { 2000 + 64 - s } else if s >= size { s - size } else { 1000 + size - s });
        let small_from = sizes.iter().position(|&s| s < 32).unwrap_or(sizes.len());
        for dir in &self.chain {
            if name.ends_with("-symbolic") {
                for sub in SUBDIRS {
                    let p = dir.join("symbolic").join(sub).join(format!("{name}.svg"));
                    if p.exists() { return Some(p); }
                }
            }
            for (i, s) in sizes.iter().enumerate() {
                if i == small_from {
                    for sub in SUBDIRS {
                        let p = dir.join("scalable").join(sub).join(format!("{name}.svg"));
                        if p.exists() { return Some(p); }
                    }
                }
                for sub in SUBDIRS {
                    for (d1, d2) in [(format!("{s}x{s}"), sub.to_string()), (format!("{s}"), sub.to_string()), (sub.to_string(), format!("{s}"))] {
                        for ext in ["svg", "png"] {
                            let p = dir.join(&d1).join(&d2).join(format!("{name}.{ext}"));
                            if p.exists() { return Some(p); }
                        }
                    }
                }
            }
            for sub in SUBDIRS {
                let p = dir.join("scalable").join(sub).join(format!("{name}.svg"));
                if p.exists() { return Some(p); }
            }
        }
        for d in ["/usr/share/pixmaps", "/usr/share/buzzos/icons"] {
            for ext in ["svg", "png"] { let p = Path::new(d).join(format!("{name}.{ext}")); if p.exists() { return Some(p); } }
        }
        None
    }

    /// Icono `name` (nombre de tema o ruta) a `size` píxeles; prueba los nombres en orden
    pub fn get(&mut self, names: &[&str], size: u32) -> Option<Pixmap> {
        for n in names {
            if n.is_empty() { continue; }
            let key = (n.to_string(), size);
            if let Some(c) = self.cache.get(&key) { if c.is_some() { return c.clone(); } continue; }
            let path = if n.starts_with('/') { Some(PathBuf::from(n)) } else { self.find(n, size) };
            let pm = path.and_then(|p| load(&p, size));
            self.cache.insert(key, pm.clone());
            if pm.is_some() { return pm; }
        }
        None
    }
}

pub fn load(p: &Path, size: u32) -> Option<Pixmap> {
    let data = std::fs::read(p).ok()?;
    if p.extension().is_some_and(|e| e == "svg") {
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default()).ok()?;
        let ts = tree.size();
        let mut pm = Pixmap::new(size, size)?;
        let s = size as f32 / ts.width().max(ts.height());
        let (dx, dy) = ((size as f32 - ts.width() * s) / 2.0, (size as f32 - ts.height() * s) / 2.0);
        resvg::render(&tree, Transform::from_row(s, 0.0, 0.0, s, dx, dy), &mut pm.as_mut());
        Some(pm)
    } else {
        Pixmap::decode_png(&data).ok()
    }
}

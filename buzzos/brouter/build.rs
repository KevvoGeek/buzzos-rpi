//! Mete en el binario los iconos de línea y las letras de las apps de BuzzOS: la web no pide nada a internet
use std::{env, fs, path::Path};
fn main() {
    let g = Path::new("../../buzzos-gui/assets"); let mut o = String::from("pub static FILES: &[(&str, &str, &[u8])] = &[\n");
    let mut add = |url: String, ty: &str, p: &Path| { let p = fs::canonicalize(p).unwrap(); println!("cargo:rerun-if-changed={}", p.display()); o += &format!("({url:?}, {ty:?}, include_bytes!({:?})),\n", p.display().to_string()); };
    let mut v: Vec<_> = fs::read_dir(g.join("glyphs")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "svg")).collect(); v.sort();
    for p in v { add(format!("/g/{}", p.file_name().unwrap().to_str().unwrap()), "image/svg+xml", &p); }
    for (u, t, p) in [("/logo.svg", "image/svg+xml", "logo.svg"), ("/inter.ttf", "font/ttf", "fonts/Inter-Regular.ttf"), ("/inter-sb.ttf", "font/ttf", "fonts/Inter-SemiBold.ttf")] { add(u.into(), t, &g.join(p)); }
    for (u, t, p) in [("/", "text/html; charset=utf-8", "web/index.html"), ("/app.js", "text/javascript; charset=utf-8", "web/app.js"), ("/en.txt", "text/plain; charset=utf-8", "web/en.txt"), ("/estilo.css", "text/css; charset=utf-8", "web/estilo.css"), ("/iconos.svg", "image/svg+xml", "web/iconos.svg")] { add(u.into(), t, Path::new(p)); }
    o += "];\n"; fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("files.rs"), o).unwrap();
}

//! bpm-server — servidor de repositorios de paquetes de BuzzOS
//!
//! Estructura en disco (un directorio por repositorio):
//!   DIR/core/{index.toml, index.toml.sig, *.bpk}
//!   DIR/extra/…
//!
//!   GET  /                              página con los repositorios y sus paquetes
//!   GET  /<repo>/index.toml[.sig]       índice (firmado) que usa `bpm update`
//!   GET  /<repo>/<paquete>.bpk          descargas
//!   GET  /api/<repo>/packages           lista en TOML (para apps)
//!   POST /api/<repo>/upload/<archivo>   publicar un .bpk (Authorization: Bearer <token>)
//!   POST /api/<repo>/index              publicar un index.toml ya firmado (cabecera X-Signature)
//!
//! Dos formas de firmar:
//!   --key FICHERO          el servidor guarda la clave privada: regenera y firma index.toml al arrancar y tras cada subida
//!   --trusted-keys DIR     firma externa (producción): el servidor NO tiene clave privada. Solo acepta un índice
//!                          si su firma corresponde a una clave pública de DIR y todos sus paquetes están subidos
//!                          con el SHA-256 que dice; así ni con el token se puede publicar algo sin firmar.
use anyhow::{anyhow, bail, Context, Result};
use bpm::{ops, pkg, sign};
use clap::Parser;
use std::{fs, io::Read, path::{Path, PathBuf}, sync::Mutex};
use tiny_http::{Header, Method, Request, Response, Server};

#[derive(Parser)]
#[command(name = "bpm-server", version, about = "Servidor de repositorios de bpm")]
struct Args {
    /// Directorio raíz con un subdirectorio por repositorio
    #[arg(long, default_value = "/srv/bpm")]
    dir: PathBuf,
    /// Dirección de escucha
    #[arg(long, default_value = "0.0.0.0:8080")]
    listen: String,
    /// Clave privada de firma (bpm key gen)
    #[arg(long, default_value = "/etc/bpm-server/signing.key")]
    key: PathBuf,
    /// Firma externa: directorio con las claves públicas (*.pub) que pueden firmar índices. Con esta opción
    /// no se usa --key y los índices se publican ya firmados (bpm publish --repo-dir)
    #[arg(long)]
    trusted_keys: Option<PathBuf>,
    /// Archivo con el token de publicación (sin él, la subida queda desactivada)
    #[arg(long)]
    token_file: Option<PathBuf>,
    /// Repositorios a crear si no existen
    #[arg(long, value_delimiter = ',', default_value = "core")]
    repos: Vec<String>,
    /// Tamaño máximo de un paquete subido, en MiB
    #[arg(long, default_value_t = 2048)]
    max_upload_mib: u64,
}

struct Ctx {
    dir: PathBuf,
    key: Option<sign::SigningKey>,
    trusted: Option<PathBuf>,
    token: Option<String>,
    max_upload: u64,
    /// serializa las escrituras de índices
    lock: Mutex<()>,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

fn reindex(ctx: &Ctx, repo: &str) -> Result<usize> {
    let _g = ctx.lock.lock().unwrap();
    let d = ctx.dir.join(repo);
    let Some(key) = &ctx.key else {
        // firma externa: el índice solo cambia cuando llega uno firmado
        let idx: Option<pkg::RepoIndex> = fs::read_to_string(d.join("index.toml")).ok().and_then(|s| toml::from_str(&s).ok());
        return Ok(idx.map(|i| i.packages.len()).unwrap_or(0));
    };
    let n = ops::repo_index(&d, repo)?;
    sign::sign_file(key, &d.join("index.toml"))?;
    Ok(n)
}

/// Claves públicas que se anuncian en la portada
fn public_keys(ctx: &Ctx) -> String {
    if let Some(k) = &ctx.key { return sign::public_of(k); }
    let mut v: Vec<String> = ctx.trusted.iter().flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "pub"))
        .map(|e| format!("{}  ({})", fs::read_to_string(e.path()).unwrap_or_default().trim(), e.file_name().to_string_lossy())).collect();
    v.sort();
    v.join("\n")
}

/// ¿La firma del índice actual es válida? (firma externa)
fn index_ok(ctx: &Ctx, repo: &str) -> Result<String> {
    let d = ctx.dir.join(repo);
    let data = fs::read(d.join("index.toml")).context("sin index.toml")?;
    let sig = fs::read_to_string(d.join("index.toml.sig")).context("sin index.toml.sig")?;
    sign::verify(&data, &sig, ctx.trusted.as_deref().unwrap())
}

fn repos(ctx: &Ctx) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(&ctx.dir).into_iter().flatten().flatten()
        .filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| valid_name(n)).collect();
    v.sort();
    v
}

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

fn human(n: u64) -> String {
    let u = ["B", "KiB", "MiB", "GiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 3 { v /= 1024.0; i += 1; }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", u[i]) }
}

/// Dirección con la que el visitante ha llegado: cabecera Host y, detrás de nginx, X-Forwarded-Proto
fn base_url(req: &Request) -> String {
    let h = |k: &'static str| req.headers().iter().find(|h| h.field.equiv(k)).map(|h| h.value.as_str().trim().to_string());
    let host = h("Host").filter(|h| !h.is_empty() && h.len() <= 255 && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)));
    let proto = if h("X-Forwarded-Proto").as_deref() == Some("https") { "https" } else { "http" };
    format!("{proto}://{}", host.unwrap_or_else(|| "ESTE-SERVIDOR".into()))
}

fn index_page(ctx: &Ctx, base: &str) -> String {
    let conf: String = repos(ctx).iter().map(|r| format!("[[repo]]\nname = \"{r}\"\nurl = \"{base}/{r}\"\n", r = esc(r), base = esc(base))).collect::<Vec<_>>().join("\n");
    let mut body = String::new();
    // solo el hexadecimal, sin el nombre del archivo: es lo que se copia a buzzos.pub
    let pubkey = esc(&public_keys(ctx).lines().filter_map(|l| l.split_whitespace().next()).collect::<Vec<_>>().join("\n"));
    for r in repos(ctx) {
        let idx: Option<pkg::RepoIndex> = fs::read_to_string(ctx.dir.join(&r).join("index.toml")).ok().and_then(|s| toml::from_str(&s).ok());
        let pk = idx.map(|i| i.packages).unwrap_or_default();
        body += &format!("<h2>{} <small>{} paquetes</small></h2><table><tr><th>Paquete</th><th>Versión</th><th>Descripción</th><th>Tamaño</th></tr>", esc(&r), pk.len());
        for p in pk {
            body += &format!("<tr><td><a href=\"/{r}/{f}\">{n}</a></td><td>{v}</td><td>{d}</td><td>{s}</td></tr>",
                r = esc(&r), f = esc(&p.file), n = esc(&p.info.name), v = esc(&p.info.version), d = esc(&p.info.description), s = human(p.size));
        }
        body += "</table>";
    }
    format!(r#"<!doctype html><html lang="es"><head><meta charset="utf-8"><title>Repositorios de BuzzOS</title>
<style>
body{{background:#16161a;color:#e8e6e3;font:15px/1.5 "DejaVu Sans",sans-serif;max-width:1000px;margin:40px auto;padding:0 20px}}
h1{{color:#f5b700}} h2{{margin-top:36px}} small{{color:#9a98a0;font-size:14px;font-weight:normal}}
table{{width:100%;border-collapse:collapse}} th{{text-align:left;color:#9a98a0;font-weight:normal;border-bottom:1px solid #3a3a46;padding:6px}}
td{{padding:6px;border-bottom:1px solid #202026}} a{{color:#ffcc33;text-decoration:none}} tr:hover td{{background:#202026}}
pre{{background:#202026;padding:14px;border-radius:8px;overflow:auto}}
</style></head><body>
<h1>⬢ Repositorios de BuzzOS</h1>
<p>Para usarlos, pon en <code>/etc/bpm.conf</code> (en lugar del repositorio local <code>file://</code> que traían las primeras versiones):</p>
<pre>{conf}</pre>
<p>y ejecuta <code>sudo bpm update</code>.</p>
<p>Clave pública de firma, en <code>/etc/bpm/keys/buzzos.pub</code> (BuzzOS ya trae la oficial):</p>
<pre>{pubkey}</pre>
{body}
</body></html>"#)
}

fn content_type(path: &str) -> &'static str {
    if path.ends_with(".toml") { "text/plain; charset=utf-8" } else if path.ends_with(".sig") { "text/plain" } else { "application/octet-stream" }
}

fn header(k: &str, v: &str) -> Header { Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap() }

fn text(code: u16, msg: impl Into<String>) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(msg.into() + "\n").with_status_code(code).with_header(header("Content-Type", "text/plain; charset=utf-8"))
}

/// Comparación en tiempo constante (no revela cuántos caracteres del token acertó un atacante)
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn authorize(ctx: &Ctx, req: &Request) -> Result<()> {
    let Some(token) = &ctx.token else { bail!("403 la publicación está desactivada en este servidor") };
    let auth = req.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str().to_string()).unwrap_or_default();
    if !same(auth.strip_prefix("Bearer ").unwrap_or(""), token) { bail!("401 token no válido"); }
    Ok(())
}

/// Firma externa: recibe index.toml (cuerpo) y su firma (cabecera X-Signature), comprueba la firma con las
/// claves de confianza y que cada paquete del índice esté subido y coincida su SHA-256; luego lo publica
fn publish_index(ctx: &Ctx, req: &mut Request, repo: &str) -> Result<String> {
    authorize(ctx, req)?;
    let Some(trusted) = &ctx.trusted else { bail!("409 este servidor firma sus propios índices (--key): sube solo los .bpk") };
    if !valid_name(repo) || !ctx.dir.join(repo).is_dir() { bail!("404 no existe el repositorio «{repo}»"); }
    let sig = req.headers().iter().find(|h| h.field.equiv("X-Signature")).map(|h| h.value.as_str().trim().to_string()).unwrap_or_default();
    if sig.is_empty() { bail!("400 falta la cabecera X-Signature"); }
    let mut data = vec![];
    let n = req.as_reader().take(16 << 20).read_to_end(&mut data)?;
    if n >= 16 << 20 { bail!("413 índice demasiado grande"); }
    let signer = sign::verify(&data, &sig, trusted).map_err(|e| anyhow!("403 firma rechazada: {e:#}"))?;
    let idx: pkg::RepoIndex = toml::from_str(std::str::from_utf8(&data)?).map_err(|e| anyhow!("400 índice no válido: {e}"))?;
    if idx.repo != repo { bail!("400 el índice es del repositorio «{}», no de «{repo}»", idx.repo); }
    let d = ctx.dir.join(repo);
    let mut missing = vec![];
    for p in &idx.packages {
        if !valid_name(&p.file) { bail!("400 nombre de archivo no válido en el índice: {}", p.file); }
        let f = d.join(&p.file);
        let ok = f.metadata().is_ok_and(|m| m.len() == p.size) && pkg::sha256_file(&f).is_ok_and(|h| h == p.sha256);
        if !ok { missing.push(p.file.clone()); }
    }
    if !missing.is_empty() { bail!("409 faltan paquetes o no coinciden con el índice: {}", missing.join(", ")); }
    let _g = ctx.lock.lock().unwrap();
    let (tmp, tmps) = (d.join(".index.toml.nuevo"), d.join(".index.toml.sig.nuevo"));
    fs::write(&tmp, &data)?;
    fs::write(&tmps, format!("{sig}\n"))?;
    // primero la firma y luego el índice: un cliente puede ver un instante firma nueva + índice viejo (falla
    // la verificación y reintenta), pero nunca un índice nuevo aceptado con una firma que no es la suya
    fs::rename(&tmps, d.join("index.toml.sig"))?;
    fs::rename(&tmp, d.join("index.toml"))?;
    Ok(format!("índice de {repo} publicado: {} paquetes, firmado con «{signer}»", idx.packages.len()))
}

fn upload(ctx: &Ctx, req: &mut Request, repo: &str, file: &str) -> Result<String> {
    authorize(ctx, req)?;
    if !valid_name(repo) || !ctx.dir.join(repo).is_dir() { bail!("404 no existe el repositorio «{repo}»"); }
    if !valid_name(file) || !file.ends_with(".bpk") { bail!("400 nombre de archivo no válido"); }
    if req.body_length().is_some_and(|n| n as u64 > ctx.max_upload) { bail!("413 paquete demasiado grande"); }
    // a un archivo temporal, comprobando el tamaño mientras llega
    let tmp = ctx.dir.join(repo).join(format!(".subida-{}-{file}", std::process::id()));
    let res = (|| -> Result<String> {
        let mut out = fs::File::create(&tmp)?;
        let n = std::io::copy(&mut req.as_reader().take(ctx.max_upload + 1), &mut out)?;
        if n > ctx.max_upload { bail!("413 paquete demasiado grande"); }
        drop(out);
        let (info, _) = pkg::read_bpk_meta(&tmp).map_err(|e| anyhow!("400 no es un paquete .bpk válido: {e:#}"))?;
        let expect = format!("{}-{}-{}.bpk", info.name, info.version, info.arch);
        if file != expect { bail!("400 el archivo debería llamarse {expect}"); }
        fs::rename(&tmp, ctx.dir.join(repo).join(file))?;
        if ctx.key.is_none() { return Ok(format!("subido {} {} a {repo} (entrará al publicar el índice firmado)", info.name, info.version)); }
        let n = reindex(ctx, repo)?;
        Ok(format!("publicado {} {} en {repo} ({n} paquetes en el índice)", info.name, info.version))
    })();
    let _ = fs::remove_file(&tmp);
    res
}

/// «CÓDIGO mensaje» de los errores → respuesta HTTP con ese código
fn result(r: Result<String>) -> Response<std::io::Cursor<Vec<u8>>> {
    match r {
        Ok(m) => { eprintln!("[publicación] {m}"); text(200, m) }
        Err(e) => {
            let s = format!("{e:#}");
            let (code, msg) = s.split_once(' ').and_then(|(c, m)| c.parse::<u16>().ok().map(|c| (c, m.to_string()))).unwrap_or((500, s));
            eprintln!("[publicación rechazada] {code} {msg}");
            text(code, msg)
        }
    }
}

fn handle(ctx: &Ctx, mut req: Request) {
    let url = req.url().split('?').next().unwrap_or("/").to_string();
    let parts: Vec<&str> = url.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    let method = req.method().clone();
    let resp = match (&method, parts.as_slice()) {
        (Method::Get, []) | (Method::Get, ["index.html"]) =>
            Response::from_string(index_page(ctx, &base_url(&req))).with_header(header("Content-Type", "text/html; charset=utf-8")),
        (Method::Get, ["api", repo, "packages"]) if valid_name(repo) => match fs::read_to_string(ctx.dir.join(repo).join("index.toml")) {
            Ok(s) => Response::from_string(s).with_header(header("Content-Type", "text/plain; charset=utf-8")),
            Err(_) => text(404, "no existe"),
        },
        (Method::Post, ["api", repo, "upload", file]) => result(upload(ctx, &mut req, repo, file)),
        (Method::Post, ["api", repo, "index"]) => result(publish_index(ctx, &mut req, repo)),
        (Method::Get | Method::Head, [repo, file]) if valid_name(repo) && valid_name(file) => {
            let p = ctx.dir.join(repo).join(file);
            match fs::File::open(&p) {
                Ok(f) if p.is_file() => {
                    let resp = Response::from_file(f).with_header(header("Content-Type", content_type(file))).with_chunked_threshold(usize::MAX);
                    let _ = req.respond(resp);
                    return;
                }
                _ => text(404, "no existe"),
            }
        }
        _ => text(404, "no existe"),
    };
    let _ = req.respond(resp);
}

fn main() -> Result<()> {
    let a = Args::parse();
    let key = match &a.trusted_keys {
        Some(d) => {
            if !d.is_dir() { bail!("--trusted-keys {}: no existe el directorio", d.display()); }
            None
        }
        None => Some(sign::load_secret(&a.key).with_context(|| format!("sin clave de firma: créala con «bpm key gen buzzos -o {}» o usa firma externa (--trusted-keys)", a.key.parent().unwrap_or(Path::new(".")).display()))?),
    };
    let token = match &a.token_file { Some(p) => Some(fs::read_to_string(p)?.trim().to_string()).filter(|t| t.len() >= 16), None => None };
    if a.token_file.is_some() && token.is_none() { bail!("el token de publicación debe tener al menos 16 caracteres"); }
    let ctx = Ctx { dir: a.dir.clone(), key, trusted: a.trusted_keys.clone(), token, max_upload: a.max_upload_mib << 20, lock: Mutex::new(()) };
    for r in &a.repos {
        if !valid_name(r) { bail!("nombre de repositorio no válido: {r}"); }
        fs::create_dir_all(ctx.dir.join(r))?;
    }
    for r in repos(&ctx) {
        let n = reindex(&ctx, &r)?;
        if ctx.key.is_some() { eprintln!("repositorio {r}: {n} paquetes (índice firmado)"); continue; }
        match index_ok(&ctx, &r) {
            Ok(k) => eprintln!("repositorio {r}: {n} paquetes (índice firmado con «{k}»)"),
            Err(e) => eprintln!("repositorio {r}: sin índice firmado válido todavía ({e:#}); publícalo con «bpm publish --repo-dir»"),
        }
    }
    eprintln!("firma: {}", if ctx.key.is_some() { "en este servidor (--key)" } else { "externa (--trusted-keys): este servidor no guarda claves privadas" });
    eprintln!("claves públicas: {}", public_keys(&ctx).replace('\n', " | "));
    eprintln!("publicación: {}", if ctx.token.is_some() { "activada (con token)" } else { "desactivada" });
    let server = Server::http(&a.listen).map_err(|e| anyhow!("{}: {e}", a.listen))?;
    eprintln!("bpm-server escuchando en http://{}", a.listen);
    let ctx = std::sync::Arc::new(ctx);
    // unos cuantos hilos: las descargas grandes no bloquean al resto
    let server = std::sync::Arc::new(server);
    let workers: Vec<_> = (0..8).map(|_| {
        let (s, c) = (server.clone(), ctx.clone());
        std::thread::spawn(move || for req in s.incoming_requests() { handle(&c, req) })
    }).collect();
    for w in workers { let _ = w.join(); }
    Ok(())
}

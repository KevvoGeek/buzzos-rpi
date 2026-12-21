//! Operaciones: instalar, desinstalar, resolver dependencias, descargar, construir
use crate::pkg::{self, Db, PkgInfo, RepoEntry, RepoIndex, META_DIR};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const C_OK: &str = "\x1b[1;32m";
pub const C_HI: &str = "\x1b[1;33m";
pub const C_ERR: &str = "\x1b[1;31m";
pub const C_0: &str = "\x1b[0m";

pub fn msg(s: impl AsRef<str>) { println!("{C_OK}::{C_0} {}", s.as_ref()); }
pub fn warn(s: impl AsRef<str>) { eprintln!("{C_HI}aviso:{C_0} {}", s.as_ref()); }

#[derive(Debug, Deserialize, Default)]
pub struct Config {
    #[serde(default, rename = "repo")]
    pub repos: Vec<RepoConf>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct RepoConf {
    pub name: String,
    pub url: String,
    /// Exigir índice firmado (por defecto: sí en http/https, no en repos locales)
    #[serde(default)]
    pub signed: Option<bool>,
}

pub fn load_config(root: &Path) -> Result<Config> {
    let p = root.join("etc/bpm.conf");
    match fs::read_to_string(&p) {
        Ok(s) => toml::from_str(&s).with_context(|| format!("error en {}", p.display())),
        Err(_) => Ok(Config::default()),
    }
}

/// URL de un repositorio: las rutas locales (file://) son relativas a la raíz gestionada (--root)
pub fn repo_url(root: &Path, url: &str) -> String {
    match url.strip_prefix("file://") {
        Some(p) if root != Path::new("/") => format!("file://{}", root.join(p.trim_start_matches('/')).display()),
        _ => url.to_string(),
    }
}

/// Descarga url (http/https/file o ruta) a dest
pub fn fetch(url: &str, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() { fs::create_dir_all(parent)?; }
    let tmp = dest.with_extension("part");
    if let Some(p) = url.strip_prefix("file://").or(if url.starts_with('/') { Some(url) } else { None }) {
        fs::copy(p, &tmp).with_context(|| format!("no se puede copiar {p}"))?;
    } else {
        let resp = ureq::get(url).call().with_context(|| format!("descargando {url}"))?;
        let mut body = resp.into_body();
        let mut f = fs::File::create(&tmp)?;
        std::io::copy(&mut body.as_reader(), &mut f)?;
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}

pub fn update(db: &Db) -> Result<()> {
    let cfg = load_config(&db.root)?;
    if cfg.repos.is_empty() { warn("no hay repositorios en /etc/bpm.conf"); }
    fs::create_dir_all(db.sync())?;
    // los índices de repositorios que ya no están en la configuración no cuentan
    for e in fs::read_dir(db.sync())?.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "toml") && !cfg.repos.iter().any(|r| p.file_stem().is_some_and(|s| s == r.name.as_str())) { let _ = fs::remove_file(p); }
    }
    let (total, mut bad) = (cfg.repos.len(), 0);
    for r in cfg.repos {
        let base = repo_url(&db.root, &r.url);
        let url = format!("{}/index.toml", base.trim_end_matches('/'));
        let dest = db.sync().join(format!("{}.toml", r.name));
        let tmp = db.sync().join(format!(".{}.toml.new", r.name));
        let remote = r.url.starts_with("http://") || r.url.starts_with("https://");
        let res = (|| -> Result<String> {
            fetch(&url, &tmp)?;
            let mut how = String::new();
            if r.signed.unwrap_or(remote) {
                let sig_tmp = db.sync().join(format!(".{}.toml.sig", r.name));
                fetch(&format!("{url}.sig"), &sig_tmp).context("el repositorio no publica index.toml.sig")?;
                let key = crate::sign::verify(&fs::read(&tmp)?, &fs::read_to_string(&sig_tmp)?, &db.root.join("etc/bpm/keys"))?;
                let _ = fs::remove_file(&sig_tmp);
                how = format!(", firmado por «{key}»");
            }
            toml::from_str::<RepoIndex>(&fs::read_to_string(&tmp)?).context("índice con formato incorrecto")?;
            fs::rename(&tmp, &dest)?;
            Ok(how)
        })();
        match res {
            Ok(how) => {
                let n = toml::from_str::<RepoIndex>(&fs::read_to_string(&dest)?).map(|i| i.packages.len()).unwrap_or(0);
                msg(format!("{} actualizado ({n} paquetes{how})", r.name));
            }
            Err(e) => { bad += 1; let _ = fs::remove_file(&tmp); warn(format!("{}: {e:#} — se mantiene el índice anterior", r.name)); }
        }
    }
    if total > 0 && bad == total { bail!("no se ha podido consultar ningún repositorio"); }
    Ok(())
}

/// Busca un paquete (por nombre o provides) en los repos sincronizados. Si está en varios gana la versión
/// más alta; a igualdad, el primer repo (así un repo local puesto primero evita descargas)
pub fn find_in_repos(db: &Db, name: &str) -> Result<Option<(String, RepoEntry)>> {
    let idxs = db.sync_indexes()?;
    if let Some(r) = newest(&idxs, name) { return Ok(Some(r)); }
    for idx in &idxs {
        if let Some(e) = idx.packages.iter().find(|p| p.info.provides.iter().any(|x| x == name)) {
            return Ok(Some((idx.repo.clone(), e.clone())));
        }
    }
    Ok(None)
}

fn newest(idxs: &[RepoIndex], name: &str) -> Option<(String, RepoEntry)> {
    let mut best: Option<(&str, &RepoEntry)> = None;
    for idx in idxs {
        for e in idx.packages.iter().filter(|p| p.info.name == name) {
            if best.is_none_or(|(_, b)| crate::version::cmp(&e.info.version, &b.info.version).is_gt()) { best = Some((&idx.repo, e)); }
        }
    }
    best.map(|(r, e)| (r.to_string(), e.clone()))
}

/// Orden topológico de lo que hay que instalar (dependencias primero)
pub fn resolve(db: &Db, targets: &[String]) -> Result<Vec<(String, RepoEntry)>> {
    let mut order = Vec::new();
    let mut done = HashSet::new();
    let mut visiting = HashSet::new();
    // «targets» se incluyen siempre, aunque ya haya una versión instalada que sirva como dependencia de otro
    fn visit(db: &Db, name: &str, targets: &[String], order: &mut Vec<(String, RepoEntry)>,
             done: &mut HashSet<String>, visiting: &mut HashSet<String>) -> Result<()> {
        if done.contains(name) { return Ok(()); }
        if !targets.iter().any(|t| t == name) && db.satisfier(name).is_some() { done.insert(name.into()); return Ok(()); }
        if !visiting.insert(name.to_string()) { bail!("dependencia circular en '{name}'"); }
        let (repo, e) = find_in_repos(db, name)?
            .ok_or_else(|| anyhow!("'{name}' no encontrado en los repositorios (¿bpm update?)"))?;
        for d in &e.info.depends { visit(db, d, targets, order, done, visiting)?; }
        visiting.remove(name);
        done.insert(name.into());
        done.insert(e.info.name.clone());
        if !order.iter().any(|(_, x): &(String, RepoEntry)| x.info.name == e.info.name) {
            order.push((repo, e));
        }
        Ok(())
    }
    for t in targets { visit(db, t, targets, &mut order, &mut done, &mut visiting)?; }
    Ok(order)
}

/// Descarga (o usa caché) y verifica un paquete de repo
pub fn download(db: &Db, repo: &str, e: &RepoEntry) -> Result<PathBuf> {
    let cfg = load_config(&db.root)?;
    let rc = cfg.repos.iter().find(|r| r.name == repo).ok_or_else(|| anyhow!("repo {repo} no configurado"))?;
    let dest = db.cache().join(&e.file);
    if !(dest.exists() && pkg::sha256_file(&dest)? == e.sha256) {
        msg(format!("descargando {} ({} KiB)", e.file, e.size / 1024));
        fetch(&format!("{}/{}", repo_url(&db.root, &rc.url).trim_end_matches('/'), e.file), &dest)?;
        let sum = pkg::sha256_file(&dest)?;
        if sum != e.sha256 {
            let _ = fs::remove_file(&dest);
            bail!("{}: checksum SHA-256 incorrecto (esperado {}, obtenido {sum})", e.file, e.sha256);
        }
    }
    Ok(dest)
}

fn safe_rel(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

pub(crate) fn run_script(root: &Path, script: &str, func: &str, args: &[&str]) -> Result<()> {
    let body = format!("{script}\nif type {func} >/dev/null 2>&1; then {func} {}; fi\n", args.join(" "));
    let status = if root == Path::new("/") {
        Command::new("/bin/sh").arg("-c").arg(&body).status()?
    } else {
        let tmp = root.join("tmp/.bpm-script");
        fs::create_dir_all(root.join("tmp"))?;
        fs::write(&tmp, &body)?;
        let st = Command::new("chroot").arg(root).args(["/bin/sh", "/tmp/.bpm-script"]).status();
        let _ = fs::remove_file(&tmp);
        st?
    };
    if !status.success() { warn(format!("el script {func} terminó con {status}")); }
    Ok(())
}

pub struct InstallOpts { pub force: bool, pub no_scripts: bool, pub no_deps: bool }

/// Extrae `e` en `to` (que no existe). /boot puede ser FAT (Raspberry Pi), que no admite dueños ni permisos: ahí se
/// copia el contenido y los permisos se ponen si se puede
fn put<R: std::io::Read>(e: &mut tar::Entry<R>, to: &Path, rel: &str) -> Result<()> {
    if rel.starts_with("boot/") && e.header().entry_type() == tar::EntryType::Regular {
        let mode = e.header().mode()?;
        let mut f = fs::File::create(to).with_context(|| to.display().to_string())?;
        std::io::copy(e, &mut f)?;
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(fs::Permissions::from_mode(mode & 0o7777));
        f.sync_data()?;
    } else if let tar::Unpacked::File(f) = e.unpack(to)? { f.sync_data()?; }
    Ok(())
}

/// ¿Sigue la configuración `rel` tal como la dejó el paquete? Sin ficha de su suma (paquetes viejos), se da por cambiada
pub fn conf_untouched(db: &Db, name: &str, rel: &str) -> bool {
    let Some(sum) = db.conf_sums(name).remove(rel) else { return false };
    pkg::sha256_file(&db.root.join(rel)).is_ok_and(|s| s == sum)
}

/// Instala (o actualiza) un .bpk en db.root
pub fn install_file(db: &Db, path: &Path, o: &InstallOpts) -> Result<()> {
    let (info, script) = pkg::read_bpk_meta(path)?;
    if !pkg::arch_ok(&info.arch) && !o.force { bail!("{} es para {} y este sistema es {}", info.name, info.arch, pkg::host_arch()); }
    let old = db.get(&info.name).ok();
    let old_files: HashSet<String> = if old.is_some() { db.files(&info.name)?.into_iter().collect() } else { HashSet::new() };

    // conflictos declarados
    for c in &info.conflicts {
        if db.is_installed(c) && !o.force { bail!("{} entra en conflicto con '{c}' (instalado)", info.name); }
    }
    if !o.no_deps {
        let missing: Vec<_> = info.depends.iter().filter(|d| db.satisfier(d).is_none()).cloned().collect();
        if !missing.is_empty() { bail!("{}: faltan dependencias: {}", info.name, missing.join(", ")); }
    }

    // mapa archivo -> propietario, para detectar conflictos de archivos
    let mut owners: HashMap<String, String> = HashMap::new();
    for p in db.installed()? {
        if p.name == info.name { continue; }
        for f in db.files(&p.name)? { owners.insert(f.trim_end_matches('/').to_string(), p.name.clone()); }
    }

    // primera pasada: lista de archivos y conflictos
    let mut entries = Vec::new();
    let mut taken: HashMap<String, HashSet<String>> = HashMap::new(); // dueño anterior -> archivos que pasan a este paquete
    {
        let mut ar = tar::Archive::new(zstd::Decoder::new(fs::File::open(path)?)?);
        for e in ar.entries()? {
            let e = e?;
            let rel = safe_rel(&e.path()?).ok_or_else(|| anyhow!("ruta insegura en el paquete"))?;
            let s = rel.to_string_lossy().to_string();
            if s.starts_with(META_DIR) { continue; }
            let is_dir = e.header().entry_type().is_dir();
            if !is_dir {
                if let Some(owner) = owners.get(&s) {
                    if info.replaces.contains(owner) { taken.entry(owner.clone()).or_default().insert(s.clone()); }
                    else if !o.force { bail!("conflicto: /{s} pertenece a '{owner}' (usa --force)"); }
                } else if !old_files.contains(&s) && db.root.join(&s).symlink_metadata().is_ok() && !o.force {
                    bail!("conflicto: /{s} ya existe en el sistema (usa --force)");
                }
            }
            entries.push(if is_dir { format!("{s}/") } else { s });
        }
    }

    let verb = if old.is_some() { "actualizando" } else { "instalando" };
    msg(format!("{verb} {} {}", info.name, info.version));
    if let (Some(sc), false) = (&script, o.no_scripts) {
        if old.is_some() { run_script(&db.root, sc, "pre_upgrade", &[&info.version]) } else { run_script(&db.root, sc, "pre_install", &[&info.version]) }?;
    }

    // segunda pasada: extracción
    let mut ar = tar::Archive::new(zstd::Decoder::new(fs::File::open(path)?)?);
    ar.set_preserve_permissions(true);
    ar.set_overwrite(true);
    ar.set_unpack_xattrs(true);
    let mut sums = std::collections::BTreeMap::new(); // suma de cada configuración tal como viene en el paquete
    for e in ar.entries()? {
        let mut e = e?;
        let rel = safe_rel(&e.path()?).unwrap();
        let s = rel.to_string_lossy().to_string();
        if s.starts_with(META_DIR) { continue; }
        let target = db.root.join(&rel);
        if info.backup.iter().any(|b| b.trim_start_matches('/') == s) && target.exists() {
            let mut tmp = target.clone().into_os_string();
            tmp.push(".bpknew");
            let _ = fs::remove_file(&tmp);
            put(&mut e, Path::new(&tmp), &s)?;
            sums.insert(s.clone(), pkg::sha256_file(Path::new(&tmp))?);
            if fs::read(&tmp)? == fs::read(&target)? { fs::remove_file(&tmp)?; }
            else if conf_untouched(db, &info.name, &s) { fs::rename(&tmp, &target)?; } // nadie la ha tocado: vale la nueva
            else { warn(format!("/{s} modificado localmente: nueva versión en /{s}.bpknew")); }
            continue;
        }
        if e.header().entry_type().is_dir() && target.is_dir() { continue; }
        if !e.header().entry_type().is_dir() {
            let boot = s.starts_with("boot/") && e.header().entry_type() == tar::EntryType::Regular;
            if boot { if let Some(d) = target.parent() { fs::create_dir_all(d)?; } }
            if let (true, Err(_)) = (boot, target.symlink_metadata()) { put(&mut e, &target, &s)?; if info.backup.iter().any(|b| b.trim_start_matches('/') == s) { sums.insert(s.clone(), pkg::sha256_file(&target)?); } continue; }
            if let Ok(m) = target.symlink_metadata() {
                if m.is_dir() && !m.file_type().is_symlink() { bail!("/{s} es un directorio en el sistema"); }
                // se escribe al lado y se renombra: libc.so.6 o un binario en uso nunca falta, ni con un corte de luz
                if matches!(e.header().entry_type(), tar::EntryType::Regular | tar::EntryType::Symlink) {
                    let mut tmp = target.clone().into_os_string();
                    tmp.push(".bpktmp");
                    let _ = fs::remove_file(&tmp);
                    put(&mut e, Path::new(&tmp), &s)?;
                    fs::rename(&tmp, &target)?;
                    continue;
                }
                fs::remove_file(&target)?;
            }
        }
        e.unpack_in(&db.root)?;
        if info.backup.iter().any(|b| b.trim_start_matches('/') == s) && target.is_file() { sums.insert(s.clone(), pkg::sha256_file(&target)?); }
    }

    // eliminar archivos que ya no existen en la nueva versión
    let new_set: HashSet<_> = entries.iter().map(|s| s.trim_end_matches('/').to_string()).collect();
    let mut stale: Vec<_> = old_files.iter().filter(|f| !new_set.contains(f.trim_end_matches('/'))).cloned().collect();
    stale.sort_by(|a, b| b.cmp(a));
    for f in stale { remove_path(&db.root, &f, &owners); }

    db.record(&info, &entries, script.as_deref())?;
    db.set_conf_sums(&info.name, &sums)?;
    for (owner, files) in &taken { db.disown(owner, files)?; }
    if let (Some(sc), false) = (&script, o.no_scripts) {
        match &old {
            Some(ov) => run_script(&db.root, sc, "post_upgrade", &[&info.version, &ov.version])?,
            None => run_script(&db.root, sc, "post_install", &[&info.version])?,
        }
    }
    if db.root == Path::new("/") && entries.iter().any(|f| f.starts_with("usr/lib/") && f.contains(".so")) {
        let _ = Command::new("ldconfig").status();
    }
    Ok(())
}

fn remove_path(root: &Path, f: &str, owners: &HashMap<String, String>) {
    let p = root.join(f.trim_end_matches('/'));
    if f.ends_with('/') {
        if !owners.contains_key(f.trim_end_matches('/')) { let _ = fs::remove_dir(&p); } // solo si vacío
    } else {
        let _ = fs::remove_file(&p);
    }
}

/// Elimina `names` y, después, las dependencias suyas que ya no necesite ningún otro paquete instalado.
/// Un paquete pedido que siga siendo necesario para otro que se queda es un error.
pub fn remove_cascade(db: &Db, names: &[String], no_scripts: bool) -> Result<usize> {
    let installed: HashMap<String, PkgInfo> = db.installed()?.into_iter().map(|p| (p.name.clone(), p)).collect();
    let gone = cascade_set(db, names)?;
    let needs = |p: &PkgInfo, n: &str| -> bool {
        let prov = installed.get(n).map(|i| i.provides.clone()).unwrap_or_default();
        p.depends.iter().any(|d| d == n || prov.contains(d))
    };
    // eliminar en orden: primero los que nadie del conjunto necesita
    let mut left = gone;
    let mut count = 0;
    while !left.is_empty() {
        let next = left.iter().position(|n| !left.iter().any(|o| o != n && installed.get(o).is_some_and(|p| needs(p, n))))
            .unwrap_or(0); // ciclo de dependencias: cualquiera
        let n = left.remove(next);
        remove(db, &n, true, no_scripts)?;
        count += 1;
    }
    Ok(count)
}

/// Protegen el equipo aunque entraran como dependencia del escritorio: solo se quitan si se piden por su nombre
const KEEP: [&str; 2] = ["bfw", "btime"];

/// Paquetes que eliminaría `remove --cascade`
pub fn cascade_set(db: &Db, names: &[String]) -> Result<Vec<String>> {
    use std::collections::BTreeSet;
    let installed: HashMap<String, PkgInfo> = db.installed()?.into_iter().map(|p| (p.name.clone(), p)).collect();
    for n in names {
        let Some(p) = installed.get(n) else { bail!("{n} no está instalado") };
        if is_core(p) { bail!("{n} forma parte del sistema base y no se puede eliminar"); }
    }
    // conjunto a eliminar: los pedidos + dependencias que solo usan paquetes que también se van
    let mut gone: BTreeSet<String> = names.iter().cloned().collect();
    let needs = |p: &PkgInfo, n: &str| -> bool {
        let prov = installed.get(n).map(|i| i.provides.clone()).unwrap_or_default();
        p.depends.iter().any(|d| d == n || prov.contains(d))
    };
    loop {
        let mut added = false;
        let cands: Vec<String> = gone.iter().filter_map(|g| installed.get(g)).flat_map(|p| p.depends.clone())
            .filter_map(|d| if installed.contains_key(&d) { Some(d) } else { installed.values().find(|p| p.provides.contains(&d)).map(|p| p.name.clone()) })
            .filter(|d| !installed.get(d).is_some_and(is_core) && !KEEP.contains(&d.as_str()) && !gone.contains(d)).collect();
        for c in cands {
            if gone.contains(&c) { continue; }
            if installed.values().any(|p| !gone.contains(&p.name) && p.name != c && needs(p, &c)) { continue; }
            gone.insert(c); added = true;
        }
        if !added { break; }
    }
    // ningún paquete que se queda puede depender de uno que se va
    for p in installed.values().filter(|p| !gone.contains(&p.name)) {
        if let Some(g) = gone.iter().find(|g| needs(p, g)) { bail!("{g} es requerido por {} (que no se elimina)", p.name); }
    }
    Ok(gone.into_iter().collect())
}

/// El sistema base y los paquetes que han relevado alguna de sus piezas (glibc, openssl, linux…)
fn is_core(p: &PkgInfo) -> bool { p.name == "buzzos-base" || p.replaces.iter().any(|r| r == "buzzos-base") }

/// Paquetes del repositorio que relevan a alguno de los instalados y todavía no están («bpm upgrade» los añade)
pub fn new_replacements(db: &Db) -> Result<Vec<RepoEntry>> {
    let idxs = db.sync_indexes()?;
    let mut v: Vec<RepoEntry> = Vec::new();
    // lo que un instalado declara incompatible no entra solo: en una BPI-R64 no hace falta el núcleo de la Raspberry Pi
    let vetoed: HashSet<String> = db.installed()?.into_iter().flat_map(|p| p.conflicts).collect();
    for e in idxs.iter().flat_map(|i| &i.packages) {
        if db.is_installed(&e.info.name) || vetoed.contains(&e.info.name) || v.iter().any(|x| x.info.name == e.info.name) || !e.info.replaces.iter().any(|r| db.is_installed(r)) { continue; }
        if let Some((_, b)) = newest(&idxs, &e.info.name) { v.push(b); }
    }
    Ok(v)
}

/// Comprueba antes de tocar nada que se pueden quitar todos (en el orden dado)
pub fn can_remove(db: &Db, names: &[String]) -> Result<()> {
    for n in names {
        let info = db.get(n)?;
        if is_core(&info) { bail!("{n} forma parte del sistema base y no se puede eliminar"); }
        let r: Vec<_> = db.installed()?.into_iter().filter(|p| !names.contains(&p.name) && p.depends.iter().any(|d| d == n || info.provides.contains(d))).map(|p| p.name).collect();
        if !r.is_empty() { bail!("{n} es requerido por: {}", r.join(", ")); }
    }
    Ok(())
}

pub fn remove(db: &Db, name: &str, force: bool, no_scripts: bool) -> Result<()> {
    let info = db.get(name)?;
    if is_core(&info) && !force { bail!("{name} forma parte del sistema base y no se puede eliminar"); }
    let rdeps: Vec<_> = db.installed()?.into_iter()
        .filter(|p| p.depends.iter().any(|d| d == name || info.provides.contains(d)))
        .map(|p| p.name).collect();
    if !rdeps.is_empty() && !force { bail!("{name} es requerido por: {}", rdeps.join(", ")); }
    let script = fs::read_to_string(db.local().join(name).join("install")).ok();
    if let (Some(sc), false) = (&script, no_scripts) { run_script(&db.root, sc, "pre_remove", &[&info.version])?; }
    msg(format!("eliminando {name} {}", info.version));
    let mut owners: HashMap<String, String> = HashMap::new();
    for p in db.installed()? {
        if p.name == name { continue; }
        for f in db.files(&p.name)? { owners.insert(f.trim_end_matches('/').to_string(), p.name.clone()); }
    }
    let mut files = db.files(name)?;
    files.sort_by(|a, b| b.cmp(a)); // archivos antes que sus directorios
    for f in &files {
        if owners.contains_key(f.trim_end_matches('/')) { continue; }
        if info.backup.iter().any(|b| b.trim_start_matches('/') == f) {
            let p = db.root.join(f);
            if p.exists() { let _ = fs::rename(&p, format!("{}.bpksave", p.display())); continue; }
        }
        remove_path(&db.root, f, &owners);
    }
    db.forget(name)?;
    if let (Some(sc), false) = (&script, no_scripts) { run_script(&db.root, sc, "post_remove", &[&info.version])?; }
    Ok(())
}

// ---------------------------------------------------------------- construcción

#[derive(Debug, Deserialize)]
pub struct Recipe {
    pub name: String,
    pub version: String,
    #[serde(default = "one")]
    pub release: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub makedepends: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub replaces: Vec<String>,
    #[serde(default)]
    pub backup: Vec<String>,
    #[serde(default)]
    pub source: Vec<String>,
    #[serde(default)]
    pub sha256: Vec<String>,
    /// script bash; variables: $SRC (fuentes extraídas), $PKG (DESTDIR), $RECIPE
    pub build: String,
    /// script con funciones post_install / pre_remove ... (archivo dentro de la receta)
    #[serde(default)]
    pub install: Option<String>,
    #[serde(default = "yes")]
    pub strip: bool,
}
fn one() -> u32 { 1 }
fn yes() -> bool { true }

pub fn build(db: &Db, recipe_dir: &Path, outdir: &Path, keep: bool) -> Result<PathBuf> {
    let recipe_dir = recipe_dir.canonicalize()?;
    let rfile = recipe_dir.join("BUILD.toml");
    let mut s = fs::read_to_string(&rfile).with_context(|| format!("no existe {}", rfile.display()))?;
    let r: Recipe = toml::from_str(&s).context("BUILD.toml inválido")?;
    s.clear();
    let missing: Vec<_> = r.makedepends.iter().chain(&r.depends).filter(|d| db.satisfier(d).is_none()).cloned().collect();
    if !missing.is_empty() { warn(format!("dependencias de construcción no instaladas: {}", missing.join(", "))); }

    let work = PathBuf::from("/var/tmp/bpm-build").join(&r.name);
    let _ = fs::remove_dir_all(&work);
    let (src, pkgd) = (work.join("src"), work.join("pkg"));
    fs::create_dir_all(&src)?;
    fs::create_dir_all(&pkgd)?;

    for (i, url) in r.source.iter().enumerate() {
        // «nombre::url» guarda la descarga con otro nombre (tarballs de GitHub por etiqueta)
        let (fname, url) = match url.split_once("::") {
            Some((f, u)) if !f.contains('/') => (f.to_string(), u),
            _ => (url.rsplit('/').next().unwrap().to_string(), url.as_str()),
        };
        let local = recipe_dir.join(&fname);
        let file = if local.exists() && !url.contains("://") { local } else {
            let c = db.cache().join("sources").join(&fname);
            if !c.exists() { msg(format!("descargando {url}")); fetch(url, &c)?; }
            c
        };
        if let Some(want) = r.sha256.get(i) {
            if want != "SKIP" {
                let got = pkg::sha256_file(&file)?;
                if &got != want { bail!("{fname}: SHA-256 incorrecto\n  esperado {want}\n  obtenido {got}"); }
            }
        }
        let is_archive = [".tar", ".tgz", ".tbz2", ".txz", ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"]
            .iter().any(|e| fname.contains(e));
        if is_archive {
            let st = Command::new("tar").arg("-xf").arg(&file).arg("-C").arg(&src).status()?;
            if !st.success() { bail!("no se pudo extraer {fname}"); }
        } else {
            fs::copy(&file, src.join(&fname))?;
        }
    }

    msg(format!("construyendo {} {}-{}", r.name, r.version, r.release));
    let st = Command::new("bash").arg("-e").arg("-c").arg(&r.build)
        .current_dir(&src)
        .env("SRC", &src).env("PKG", &pkgd).env("RECIPE", &recipe_dir)
        .env("pkgname", &r.name).env("pkgver", &r.version)
        .env("MAKEFLAGS", format!("-j{}", std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)))
        .status()?;
    if !st.success() { bail!("la construcción falló ({st}); directorio: {}", work.display()); }

    if r.strip {
        let _ = Command::new("sh").arg("-c")
            .arg("find \"$1\" -type f \\( -perm -u+x -o -name '*.so*' \\) -exec strip --strip-unneeded {} + 2>/dev/null; true")
            .arg("sh").arg(&pkgd).status();
    }
    // documentación info: dir global no debe ir en el paquete
    let _ = fs::remove_file(pkgd.join("usr/share/info/dir"));

    let size = dir_size(&pkgd);
    let info = PkgInfo {
        name: r.name.clone(), version: format!("{}-{}", r.version, r.release), description: r.description,
        arch: pkg::host_arch(), license: r.license, depends: r.depends, conflicts: r.conflicts,
        provides: r.provides, replaces: r.replaces, backup: r.backup, installed_size: Some(size),
    };
    let script = match &r.install { Some(f) => Some(fs::read_to_string(recipe_dir.join(f))?), None => None };
    fs::create_dir_all(outdir)?;
    let out = outdir.join(format!("{}-{}-{}.bpk", info.name, info.version, info.arch));
    pack(&pkgd, &info, script.as_deref(), &out)?;
    if !keep { let _ = fs::remove_dir_all(&work); }
    msg(format!("paquete creado: {}", out.display()));
    Ok(out)
}

fn dir_size(p: &Path) -> u64 {
    let mut t = 0;
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            if let Ok(m) = e.path().symlink_metadata() {
                if m.is_dir() { t += dir_size(&e.path()) } else { t += m.len() }
            }
        }
    }
    t
}

/// Empaqueta un DESTDIR en un .bpk
pub fn pack(dir: &Path, info: &PkgInfo, script: Option<&str>, out: &Path) -> Result<()> {
    let f = fs::File::create(out)?;
    let enc = zstd::Encoder::new(f, 19)?.auto_finish();
    let mut b = tar::Builder::new(enc);
    b.follow_symlinks(false);
    let add_meta = |b: &mut tar::Builder<_>, name: &str, data: &[u8]| -> Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(0);
        h.set_cksum();
        b.append_data(&mut h, format!("{META_DIR}/{name}"), data)?;
        Ok(())
    };
    add_meta(&mut b, "info.toml", toml::to_string(info)?.as_bytes())?;
    if let Some(s) = script { add_meta(&mut b, "install", s.as_bytes())?; }
    let mut paths = Vec::new();
    walk(dir, dir, &mut paths)?;
    paths.sort();
    for rel in paths { b.append_path_with_name(dir.join(&rel), &rel)?; }
    b.into_inner()?.flush()?;
    Ok(())
}

fn walk(base: &Path, p: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in fs::read_dir(p)? {
        let e = e?;
        let path = e.path();
        out.push(path.strip_prefix(base)?.to_path_buf());
        if e.file_type()?.is_dir() { walk(base, &path, out)?; }
    }
    Ok(())
}

/// Sube un .bpk a un bpm-server (POST /api/<repo>/upload/<archivo>, con token)
pub fn publish(file: &Path, server: &str, repo: &str, token: &str) -> Result<String> {
    let name = file.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("nombre de archivo no válido"))?;
    let url = format!("{}/api/{repo}/upload/{name}", server.trim_end_matches('/'));
    let data = fs::read(file)?;
    let resp = ureq::post(&url).header("Authorization", &format!("Bearer {token}"))
        .config().http_status_as_error(false).build()
        .send(&data[..]).with_context(|| format!("enviando a {url}"))?;
    let status = resp.status();
    let body = resp.into_body().read_to_string().unwrap_or_default();
    if !status.is_success() { bail!("el servidor respondió {status}: {}", body.trim()); }
    Ok(body.trim().to_string())
}

pub fn repo_index(dir: &Path, name: &str) -> Result<usize> {
    let mut best: HashMap<String, RepoEntry> = HashMap::new();
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        if p.extension().and_then(|x| x.to_str()) != Some("bpk") { continue; }
        let (info, _) = pkg::read_bpk_meta(&p)?;
        let entry = RepoEntry {
            file: p.file_name().unwrap().to_string_lossy().into(),
            sha256: pkg::sha256_file(&p)?, size: fs::metadata(&p)?.len(), info,
        };
        match best.get(&entry.info.name) {
            Some(cur) if crate::version::cmp(&cur.info.version, &entry.info.version).is_ge() => {}
            _ => { best.insert(entry.info.name.clone(), entry); }
        }
    }
    let mut packages: Vec<_> = best.into_values().collect();
    packages.sort_by(|a, b| a.info.name.cmp(&b.info.name));
    let n = packages.len();
    let idx = RepoIndex { repo: name.into(), packages };
    fs::write(dir.join("index.toml"), toml::to_string(&idx)?)?;
    Ok(n)
}

/// Publica un repositorio local ya firmado en un bpm-server con firma externa: sube los paquetes de
/// index.toml que el servidor no tenga (o tenga con otro tamaño) y luego index.toml + firma.
/// Devuelve (subidos, ya presentes, respuesta del servidor al índice)
pub fn publish_repo(dir: &Path, server: &str, repo: &str, token: &str, progress: impl Fn(&str)) -> Result<(usize, usize, String)> {
    let data = fs::read(dir.join("index.toml")).with_context(|| format!("{}: falta index.toml (bpm repo-index --sign)", dir.display()))?;
    let sig = fs::read_to_string(dir.join("index.toml.sig")).with_context(|| format!("{}: falta index.toml.sig: firma el índice con «bpm repo-index {} --name {repo} --sign CLAVE»", dir.display(), dir.display()))?;
    let idx: RepoIndex = toml::from_str(std::str::from_utf8(&data)?)?;
    if idx.repo != repo { bail!("el índice local es del repositorio «{}», no de «{repo}»", idx.repo); }
    let base = server.trim_end_matches('/');
    let (mut up, mut skip) = (0, 0);
    for p in &idx.packages {
        let local = dir.join(&p.file);
        if pkg::sha256_file(&local).ok().as_deref() != Some(p.sha256.as_str()) { bail!("{}: no coincide con el índice local (¿falta volver a generarlo?)", local.display()); }
        // ¿ya está en el servidor con el mismo tamaño?
        let head = ureq::head(&format!("{base}/{repo}/{}", p.file)).config().http_status_as_error(false).build().call();
        let present = head.is_ok_and(|r| r.status().is_success()
            && r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()) == Some(p.size));
        if present { skip += 1; continue; }
        progress(&p.file);
        publish(&local, server, repo, token)?;
        up += 1;
    }
    let url = format!("{base}/api/{repo}/index");
    let resp = ureq::post(&url).header("Authorization", &format!("Bearer {token}")).header("X-Signature", sig.trim())
        .config().http_status_as_error(false).build()
        .send(&data[..]).with_context(|| format!("enviando a {url}"))?;
    let status = resp.status();
    let body = resp.into_body().read_to_string().unwrap_or_default();
    if !status.is_success() { bail!("el servidor rechazó el índice ({status}): {}", body.trim()); }
    Ok((up, skip, body.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn idx(repo: &str, v: &str) -> RepoIndex {
        let mut i: RepoIndex = toml::from_str(&format!("repo = \"{repo}\"\n[[package]]\nname = \"tree\"\nversion = \"{v}\"\narch = \"x86_64\"\nfile = \"f\"\nsha256 = \"\"\nsize = 1\n")).unwrap();
        i.repo = repo.into(); i
    }
    #[test]
    fn gana_la_version_mas_alta_y_a_igualdad_el_repo_local() {
        let repo = |a: &str, b: &str| newest(&[idx("core", a), idx("core-online", b)], "tree").unwrap().0;
        assert_eq!(repo("2.3.2-1", "2.3.2-2"), "core-online");
        assert_eq!(repo("2.3.2-1", "2.3.2-1"), "core");
        assert_eq!(repo("2.4-1", "2.3.2-9"), "core");
        assert!(newest(&[idx("core", "1-1")], "otro").is_none());
    }

    #[test]
    fn la_configuracion_sin_tocar_se_actualiza() {
        let t = std::env::temp_dir().join(format!("bpm-conf-{}", std::process::id())); let _ = fs::remove_dir_all(&t);
        let db = Db::new(&t.join("root")); fs::create_dir_all(&db.root).unwrap();
        let o = InstallOpts { force: false, no_scripts: true, no_deps: true };
        let mk = |v: &str, a: &str, b: &str| {
            let d = t.join("pkg"); let _ = fs::remove_dir_all(&d);
            for (p, x) in [("etc/a.conf", a), ("boot/b.txt", b), ("boot/k.img", v)] { let p = d.join(p); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, x).unwrap(); }
            let i = PkgInfo { name: "c".into(), version: v.into(), backup: vec!["etc/a.conf".into(), "/boot/b.txt".into()], ..Default::default() };
            let out = t.join(format!("c-{v}.bpk")); pack(&d, &i, None, &out).unwrap(); out
        };
        let rd = |p: &str| fs::read_to_string(db.root.join(p)).unwrap();
        install_file(&db, &mk("1", "uno", "uno"), &o).unwrap();
        fs::write(db.root.join("boot/b.txt"), "mío").unwrap();
        let two = mk("2", "dos", "dos");
        crate::undo::save(&db, crate::undo::Plan::Install(crate::undo::Kind::Upgrade, &[two.clone()])).unwrap();
        install_file(&db, &two, &o).unwrap();
        assert_eq!((rd("etc/a.conf").as_str(), rd("boot/b.txt").as_str(), rd("boot/b.txt.bpknew").as_str(), rd("boot/k.img").as_str()), ("dos", "mío", "dos", "2"));
        assert!(!db.root.join("etc/a.conf.bpknew").exists());
        // la configuración relevada se guarda para poder volver atrás; la del usuario no se toca
        let f = db.base().join("undo/1/files"); assert_eq!(fs::read_to_string(f.join("etc/a.conf")).unwrap(), "uno"); assert!(!f.join("boot/b.txt").exists());
        // y una segunda actualización sigue distinguiendo las dos
        install_file(&db, &mk("3", "tres", "tres"), &o).unwrap();
        assert_eq!((rd("etc/a.conf").as_str(), rd("boot/b.txt").as_str()), ("tres", "mío"));
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn relevar_archivos_de_la_base() {
        let t = std::env::temp_dir().join(format!("bpm-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let db = Db::new(&t.join("root"));
        let o = InstallOpts { force: false, no_scripts: true, no_deps: true };
        let mk = |name: &str, v: &str, rep: &[&str], data: &str| {
            let d = t.join("pkg"); let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("usr/lib")).unwrap();
            fs::write(d.join("usr/lib/libx.so"), data).unwrap();
            let i = PkgInfo { name: name.into(), version: v.into(), replaces: rep.iter().map(|s| s.to_string()).collect(), ..Default::default() };
            let out = t.join(format!("{name}-{v}.bpk")); pack(&d, &i, None, &out).unwrap(); out
        };
        fs::create_dir_all(db.root.join("usr/lib")).unwrap();
        for f in ["usr/lib/libx.so", "usr/lib/otra.so"] { fs::write(db.root.join(f), "viejo").unwrap(); }
        let base = PkgInfo { name: "buzzos-base".into(), version: "1".into(), provides: vec!["x".into()], ..Default::default() };
        db.record(&base, &["usr/lib/".into(), "usr/lib/libx.so".into(), "usr/lib/otra.so".into()], None).unwrap();
        // sin «replaces» sigue siendo un conflicto
        assert!(install_file(&db, &mk("y", "1-1", &[], "y"), &o).is_err());
        install_file(&db, &mk("x", "1-2", &["buzzos-base"], "nuevo"), &o).unwrap();
        assert_eq!(fs::read_to_string(db.root.join("usr/lib/libx.so")).unwrap(), "nuevo");
        assert_eq!(db.owner_of("usr/lib/libx.so").unwrap().as_deref(), Some("x"));
        assert_eq!(db.files("buzzos-base").unwrap(), ["usr/lib/", "usr/lib/otra.so"]);
        install_file(&db, &mk("x", "1-3", &["buzzos-base"], "más nuevo"), &o).unwrap();
        assert_eq!(fs::read_to_string(db.root.join("usr/lib/libx.so")).unwrap(), "más nuevo");
        assert!(!db.root.join("usr/lib/libx.so.bpktmp").exists());
        // una pieza de la base no se puede quitar
        assert!(remove(&db, "x", false, true).is_err());
        assert!(remove_cascade(&db, &["x".into()], true).is_err());
        // el cortafuegos (y lo que necesita) no se va con el escritorio, salvo que se pida
        let t2 = std::env::temp_dir().join(format!("bpm-keep-{}", std::process::id())); let _ = fs::remove_dir_all(&t2); let db = Db { root: t2.clone() };
        for (n, deps) in [("nft", vec![]), ("bfw", vec!["nft"]), ("lib", vec![]), ("escritorio", vec!["bfw", "lib"])] {
            let d = db.local().join(n); fs::create_dir_all(&d).unwrap(); fs::write(d.join("files"), "").unwrap();
            fs::write(d.join("info.toml"), toml::to_string(&PkgInfo { name: n.into(), version: "1".into(), depends: deps.iter().map(|s| s.to_string()).collect(), ..Default::default() }).unwrap()).unwrap();
        }
        assert_eq!(cascade_set(&db, &["escritorio".into()]).unwrap(), ["escritorio", "lib"]);
        assert_eq!(cascade_set(&db, &["escritorio".into(), "bfw".into()]).unwrap(), ["bfw", "escritorio", "lib", "nft"]); fs::remove_dir_all(&t2).unwrap();
        let _ = fs::remove_dir_all(&t);
    }
}

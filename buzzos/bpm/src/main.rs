//! bpm — BuzzOS Package Manager
use bpm::{ops, pkg, sign, undo, version};

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use ops::{msg, C_0, C_ERR, C_HI, C_OK};
use pkg::Db;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "bpm", version, about = "BuzzOS Package Manager")]
struct Cli {
    /// Raíz del sistema sobre el que operar
    #[arg(long, global = true, default_value = "/")]
    root: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Instala paquetes desde los repositorios o archivos .bpk
    #[command(alias = "i")]
    Install {
        targets: Vec<String>,
        /// Ignora conflictos de archivos
        #[arg(long)] force: bool,
        /// No ejecuta scripts de instalación
        #[arg(long)] no_scripts: bool,
        /// No comprueba dependencias
        #[arg(long)] no_deps: bool,
        /// No pide confirmación
        #[arg(short = 'y', long)] yes: bool,
    },
    /// Elimina paquetes
    #[command(alias = "rm")]
    Remove {
        names: Vec<String>, #[arg(long)] force: bool, #[arg(long)] no_scripts: bool,
        /// Elimina también las dependencias que dejen de usarse (nunca el sistema base)
        #[arg(long)] cascade: bool,
        /// Solo muestra qué se eliminaría
        #[arg(long)] dry_run: bool,
    },
    /// Descarga los índices de los repositorios
    Update,
    /// Actualiza todos los paquetes instalados
    Upgrade { #[arg(short = 'y', long)] yes: bool },
    /// Deshace el último cambio de paquetes, o todos hasta el punto indicado (ver «bpm history»)
    Rollback {
        point: Option<u32>, #[arg(short = 'y', long)] yes: bool,
        /// Vuelve a antes de la última actualización, deshaciendo también lo instalado después
        #[arg(long, conflicts_with = "point")] upgrade: bool,
    },
    /// Lista los cambios que se pueden deshacer con «bpm rollback»
    History,
    /// Busca paquetes en los repositorios
    #[command(alias = "s")]
    Search { term: String },
    /// Lista los paquetes instalados
    #[command(alias = "ls")]
    List,
    /// Muestra información de un paquete
    Info { name: String },
    /// Lista los archivos de un paquete instalado
    Files { name: String },
    /// Indica qué paquete posee un archivo
    Owns { path: String },
    /// Construye un paquete .bpk a partir de un directorio con BUILD.toml
    Build {
        #[arg(default_value = ".")] recipe: PathBuf,
        #[arg(short, long, default_value = ".")] outdir: PathBuf,
        /// Instala el paquete al terminar
        #[arg(short, long)] install: bool,
        /// Conserva el directorio de construcción
        #[arg(long)] keep: bool,
    },
    /// Empaqueta un directorio ya instalado (DESTDIR) como .bpk
    Pack {
        dir: PathBuf, #[arg(long)] name: String, #[arg(long)] version: String,
        #[arg(long, default_value = "")] description: String,
        #[arg(long, value_delimiter = ',')] depends: Vec<String>,
        /// Paquetes cuyos archivos pasan a ser de este
        #[arg(long, value_delimiter = ',')] replaces: Vec<String>,
        /// Paquetes con los que no puede convivir (el núcleo de otra placa, por ejemplo)
        #[arg(long, value_delimiter = ',')] conflicts: Vec<String>,
        /// Archivos de configuración que una actualización no debe pisar
        #[arg(long, value_delimiter = ',')] backup: Vec<String>,
        #[arg(short, long, default_value = ".")] outdir: PathBuf,
        /// Script de shell con funciones post_install / post_upgrade / pre_remove
        #[arg(long)] script: Option<PathBuf>,
    },
    /// Genera index.toml para un directorio de paquetes
    RepoIndex {
        dir: PathBuf, #[arg(long, default_value = "local")] name: String,
        /// Firma index.toml con esta clave privada (crea index.toml.sig)
        #[arg(long)] sign: Option<PathBuf>,
    },
    /// Claves de firma de repositorios
    Key { #[command(subcommand)] cmd: KeyCmd },
    /// Sube paquetes a un bpm-server
    Publish {
        files: Vec<PathBuf>,
        /// URL del servidor, p. ej. https://paquetes.ejemplo.org
        #[arg(long)] server: String,
        #[arg(long, default_value = "core")] repo: String,
        /// Archivo con el token de publicación (o variable BPM_TOKEN)
        #[arg(long)] token_file: Option<PathBuf>,
        /// Publica un repositorio entero ya firmado (servidor con firma externa): sube los .bpk de su
        /// index.toml que falten en el servidor y después el índice con su firma (index.toml.sig)
        #[arg(long)] repo_dir: Option<PathBuf>,
    },
    /// Registra archivos ya presentes en el sistema como un paquete (p. ej. el sistema base)
    Adopt {
        name: String, version: String,
        /// Archivo con la lista de rutas (una por línea)
        #[arg(long)] files_from: PathBuf,
        #[arg(long, default_value = "")] description: String,
        #[arg(long, value_delimiter = ',')] provides: Vec<String>,
    },
    /// Comprueba que existen todos los archivos de los paquetes instalados
    Check,
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Crea un par de claves: NOMBRE.key (privada, para el servidor) y NOMBRE.pub (para /etc/bpm/keys de los clientes)
    Gen { name: String, #[arg(short, long, default_value = ".")] outdir: PathBuf },
    /// Lista las claves de confianza (/etc/bpm/keys)
    List,
}

fn confirm(q: &str) -> bool {
    use std::io::Write;
    print!("{C_HI}??{C_0} {q} [S/n] ");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s).is_err() { return false; }
    let s = s.trim().to_lowercase();
    s.is_empty() || s == "s" || s == "y" || s == "si" || s == "sí"
}

fn need_root() -> Result<()> {
    if unsafe { libc_geteuid() } != 0 { bail!("esta operación requiere privilegios de root"); }
    Ok(())
}
extern "C" { #[link_name = "geteuid"] fn libc_geteuid() -> u32; }

fn human(n: u64) -> String {
    let u = ["B", "KiB", "MiB", "GiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 3 { v /= 1024.0; i += 1; }
    format!("{v:.1} {}", u[i])
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let db = Db::new(&cli.root);
    match cli.cmd {
        Cmd::Install { targets, force, no_scripts, no_deps, yes } => {
            need_root()?;
            if targets.is_empty() { bail!("indica al menos un paquete"); }
            let _l = db.lock()?;
            let o = ops::InstallOpts { force, no_scripts, no_deps };
            let (files, names): (Vec<_>, Vec<_>) = targets.into_iter().partition(|t| t.ends_with(".bpk"));
            let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
            if !files.is_empty() { undo::begin(&db, undo::Plan::Install(undo::Kind::Install, &files))?; }
            for f in files { ops::install_file(&db, &f, &o)?; }
            if !names.is_empty() {
                let plan = if no_deps {
                    names.iter().map(|n| ops::find_in_repos(&db, n)?.ok_or_else(|| anyhow::anyhow!("'{n}' no encontrado"))).collect::<Result<Vec<_>>>()?
                } else { ops::resolve(&db, &names)? };
                println!("Paquetes ({}):", plan.len());
                let mut total = 0;
                for (repo, e) in &plan {
                    total += e.size;
                    let st = match db.get(&e.info.name) { Ok(i) => format!(" (instalado {})", i.version), Err(_) => String::new() };
                    println!("  {repo}/{}{C_OK} {}{C_0}{st}", e.info.name, e.info.version);
                }
                println!("Descarga total: {}", human(total));
                if !yes && !confirm("¿Continuar con la instalación?") { bail!("cancelado"); }
                let paths = plan.iter().map(|(r, e)| ops::download(&db, r, e)).collect::<Result<Vec<_>>>()?;
                undo::begin(&db, undo::Plan::Install(undo::Kind::Install, &paths))?;
                for p in paths { ops::install_file(&db, &p, &o)?; }
            }
        }
        Cmd::Remove { names, force, no_scripts, cascade, dry_run } => {
            if dry_run {
                for n in ops::cascade_set(&db, &names)? { println!("{n}"); }
                return Ok(());
            }
            need_root()?;
            let _l = db.lock()?;
            let all = if cascade { ops::cascade_set(&db, &names)? } else { names.clone() };
            if !force { ops::can_remove(&db, &all)?; }
            undo::begin(&db, undo::Plan::Remove(&all))?;
            if cascade {
                let n = ops::remove_cascade(&db, &names, no_scripts)?;
                msg(format!("{n} paquetes eliminados"));
                return Ok(());
            }
            for n in names { ops::remove(&db, &n, force, no_scripts)?; }
        }
        Cmd::Update => { need_root()?; let _l = db.lock()?; ops::update(&db)?; }
        Cmd::Upgrade { yes } => {
            need_root()?;
            let _l = db.lock()?;
            let mut todo = Vec::new();
            for p in db.installed()? {
                if let Some((_, e)) = ops::find_in_repos(&db, &p.name)? {
                    if e.info.name == p.name && version::cmp(&e.info.version, &p.version).is_gt() {
                        println!("  {} {} -> {C_OK}{}{C_0}", p.name, p.version, e.info.version);
                        todo.push(p.name.clone());
                    }
                }
            }
            for e in ops::new_replacements(&db)? {
                println!("  {} {C_OK}{}{C_0} (releva a {})", e.info.name, e.info.version, e.info.replaces.join(", "));
                todo.push(e.info.name);
            }
            if todo.is_empty() { msg("el sistema está al día"); return Ok(()); }
            if !yes && !confirm("¿Actualizar estos paquetes?") { bail!("cancelado"); }
            let o = ops::InstallOpts { force: false, no_scripts: false, no_deps: false };
            // dependencias primero (también las nuevas que aún no estén instaladas) y todo descargado antes de tocar nada
            let plan = ops::resolve(&db, &todo)?;
            let files = plan.iter().map(|(r, e)| ops::download(&db, r, e)).collect::<Result<Vec<_>>>()?;
            undo::begin(&db, undo::Plan::Install(undo::Kind::Upgrade, &files))?;
            for f in files { ops::install_file(&db, &f, &o)?; }
            undo::settle(&db);
            if undo::enabled(&db) { msg(if undo::pi() { "si algo va mal: «sudo bpm rollback»" } else { "si algo va mal: «sudo bpm rollback», o «Deshacer la última actualización» en el menú de arranque" }); }
        }
        Cmd::Rollback { point, yes, upgrade } => {
            need_root()?;
            let _l = db.lock()?;
            let v = undo::list(&db);
            let id = match (point, upgrade) {
                (Some(n), _) => n,
                (_, true) => match undo::boot_target(&v) { Some(p) if p.kind == undo::Kind::Upgrade => p.id, _ => bail!("no hay ninguna actualización que deshacer") },
                _ => match v.last() { Some(p) => p.id, None => bail!("no hay nada que deshacer") },
            };
            if !v.iter().any(|p| p.id == id) { bail!("no existe el punto {id}: mira «bpm history»"); }
            println!("Se va a deshacer:");
            for p in v.iter().rev().take_while(|p| p.id >= id) {
                println!("  {}", p.title());
                for c in &p.changes { println!("    {} {} -> {C_OK}{}{C_0}", c.name, c.new.as_deref().unwrap_or("(desinstalado)"), c.old.as_deref().unwrap_or("se quita")); }
            }
            if !yes && !confirm("¿Continuar?") { bail!("cancelado"); }
            undo::rollback(&db, id, false)?;
            undo::settle(&db);
            msg("hecho: reinicia para usar las versiones anteriores. «bpm upgrade» volvería a instalar las nuevas");
        }
        Cmd::History => {
            let v = undo::list(&db);
            // la carpeta solo la lee root: que no parezca que no hay nada
            if v.is_empty() && std::fs::read_dir(db.base().join("undo")).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) { bail!("el historial solo lo puede ver el administrador: usa «sudo bpm history»"); }
            if v.is_empty() { msg("todavía no hay cambios que se puedan deshacer"); }
            for p in v.iter().rev() { println!("{C_OK}{:>3}{C_0}  {}", p.id, p.title()); }
        }
        Cmd::Search { term } => {
            let t = term.to_lowercase();
            for idx in db.sync_indexes()? {
                for e in idx.packages.iter().filter(|e| e.info.name.to_lowercase().contains(&t) || e.info.description.to_lowercase().contains(&t)) {
                    let inst = if db.is_installed(&e.info.name) { format!(" {C_HI}[instalado]{C_0}") } else { String::new() };
                    println!("{}/{C_OK}{}{C_0} {}{inst}\n    {}", idx.repo, e.info.name, e.info.version, e.info.description);
                }
            }
        }
        Cmd::List => { for p in db.installed()? { println!("{} {C_OK}{}{C_0}", p.name, p.version); } }
        Cmd::Info { name } => {
            let (info, src) = match db.get(&name) {
                Ok(i) => (i, "instalado".to_string()),
                Err(_) => match ops::find_in_repos(&db, &name)? {
                    Some((r, e)) => (e.info, format!("repositorio {r}")),
                    None => bail!("'{name}' no está instalado ni en los repositorios"),
                },
            };
            println!("Nombre       : {}\nVersión      : {}\nDescripción  : {}\nLicencia     : {}\nDepende de   : {}\nProvee       : {}\nTamaño       : {}\nOrigen       : {src}",
                info.name, info.version, info.description, info.license,
                if info.depends.is_empty() { "-".into() } else { info.depends.join(" ") },
                if info.provides.is_empty() { "-".into() } else { info.provides.join(" ") },
                info.installed_size.map(human).unwrap_or("-".into()));
        }
        Cmd::Files { name } => { for f in db.files(&name)? { println!("/{f}"); } }
        Cmd::Owns { path } => {
            let p = std::fs::canonicalize(&path).map(|p| p.to_string_lossy().to_string()).unwrap_or(path.clone());
            match db.owner_of(&p)? {
                Some(o) => println!("{p} pertenece a {C_OK}{o}{C_0} {}", db.get(&o)?.version),
                None => bail!("ningún paquete posee {p}"),
            }
        }
        Cmd::Build { recipe, outdir, install, keep } => {
            let out = ops::build(&db, &recipe, &outdir, keep)?;
            if install {
                need_root()?;
                let _l = db.lock()?;
                undo::begin(&db, undo::Plan::Install(undo::Kind::Install, std::slice::from_ref(&out)))?;
                ops::install_file(&db, &out, &ops::InstallOpts { force: false, no_scripts: false, no_deps: false })?;
            }
        }
        Cmd::Pack { dir, name, version, description, depends, conflicts, replaces, backup, outdir, script } => {
            // «--depends ""» es ninguna, no una dependencia sin nombre
            let [depends, conflicts, replaces, backup] = [depends, conflicts, replaces, backup].map(|v| v.into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>());
            let script = match script { Some(p) => Some(std::fs::read_to_string(p)?), None => None };
            let info = pkg::PkgInfo { name: name.clone(), version: version.clone(), description, depends, conflicts, replaces, backup, ..Default::default() };
            let info = pkg::PkgInfo { arch: pkg::host_arch(), ..info };
            std::fs::create_dir_all(&outdir)?;
            let out = outdir.join(format!("{name}-{version}-{}.bpk", info.arch));
            ops::pack(&dir, &info, script.as_deref(), &out)?;
            msg(format!("paquete creado: {}", out.display()));
        }
        Cmd::RepoIndex { dir, name, sign: key } => {
            let n = ops::repo_index(&dir, &name)?;
            if let Some(k) = key { sign::sign_file(&sign::load_secret(&k)?, &dir.join("index.toml"))?; }
            msg(format!("index.toml generado ({n} paquetes)"));
        }
        Cmd::Key { cmd: KeyCmd::Gen { name, outdir } } => {
            let (sk, pk) = sign::keygen()?;
            std::fs::create_dir_all(&outdir)?;
            let kp = outdir.join(format!("{name}.key"));
            {
                use std::os::unix::fs::OpenOptionsExt;
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&kp)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", kp.display()))?;
                writeln!(f, "{sk}")?;
            }
            std::fs::write(outdir.join(format!("{name}.pub")), format!("{pk}\n"))?;
            msg(format!("clave privada: {} (guárdala en el servidor, no la compartas)", kp.display()));
            msg(format!("clave pública: {} → cópiala a /etc/bpm/keys/ en cada equipo", outdir.join(format!("{name}.pub")).display()));
        }
        Cmd::Key { cmd: KeyCmd::List } => {
            for e in std::fs::read_dir(db.root.join("etc/bpm/keys")).into_iter().flatten().flatten() {
                if e.path().extension().is_some_and(|x| x == "pub") {
                    println!("{C_OK}{}{C_0}  {}", e.path().file_stem().unwrap().to_string_lossy(), std::fs::read_to_string(e.path()).unwrap_or_default().trim());
                }
            }
        }
        Cmd::Publish { files, server, repo, token_file, repo_dir } => {
            let token = match token_file { Some(p) => std::fs::read_to_string(p)?.trim().to_string(), None => std::env::var("BPM_TOKEN").unwrap_or_default() };
            if token.is_empty() { bail!("falta el token: --token-file o BPM_TOKEN"); }
            for f in files { let r = ops::publish(&f, &server, &repo, &token)?; msg(format!("{}: {r}", f.display())); }
            if let Some(d) = repo_dir {
                let (up, skip, r) = ops::publish_repo(&d, &server, &repo, &token, |f| msg(format!("subiendo {f}")))?;
                msg(format!("{up} paquetes subidos, {skip} ya estaban; {r}"));
            }
        }
        Cmd::Adopt { name, version, files_from, description, provides } => {
            need_root()?;
            let _l = db.lock()?;
            let files: Vec<String> = std::fs::read_to_string(files_from)?.lines()
                .map(|l| l.trim().trim_start_matches('/').to_string()).filter(|l| !l.is_empty()).collect();
            let info = pkg::PkgInfo { name, version, description, provides, arch: pkg::host_arch(), ..Default::default() };
            db.record(&info, &files, None)?;
            msg(format!("{} registrado con {} rutas", info.name, files.len()));
        }
        Cmd::Check => {
            let (mut bad, mut hidden) = (0, 0);
            for p in db.installed()? {
                for f in db.files(&p.name)? {
                    if f.starts_with("run/") { continue; } // /run se vacía en cada arranque
                    match db.root.join(f.trim_end_matches('/')).symlink_metadata() {
                        Ok(_) => {}
                        // sin permiso para mirar no es lo mismo que ausente
                        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => hidden += 1,
                        Err(_) => { println!("{C_ERR}falta{C_0} {}: /{f}", p.name); bad += 1; }
                    }
                }
            }
            if hidden > 0 { msg(format!("{hidden} archivos no se pueden comprobar sin ser administrador: usa «sudo bpm check»")); }
            if bad == 0 { msg("todos los archivos están presentes"); } else { bail!("{bad} archivos ausentes"); }
        }
    }
    Ok(())
}

fn main() {
    // el menú de arranque lo lanza como init para deshacer una actualización
    if std::process::id() == 1 && std::env::args().next().is_some_and(|a| a.ends_with("/rescue")) { undo::rescue(); }
    if let Err(e) = run() {
        eprintln!("{C_ERR}error:{C_0} {e:#}");
        std::process::exit(1);
    }
}

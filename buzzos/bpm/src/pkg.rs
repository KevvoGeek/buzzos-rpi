//! Metadatos de paquetes, formato .bpk y base de datos local
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const META_DIR: &str = ".BPKG";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PkgInfo {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_arch")]
    pub arch: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    /// Paquetes instalados cuyos archivos pasan a ser de este (p. ej. openssl releva a buzzos-base). «bpm upgrade» lo
    /// instala solo en los sistemas que tengan alguno de ellos
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    /// Archivos de configuración: no se sobrescriben si el usuario los modificó
    #[serde(default)]
    pub backup: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_size: Option<u64>,
}

fn default_arch() -> String { "x86_64".into() }

/// Arquitectura de los paquetes que se crean y que se aceptan: la del sistema (BPM_ARCH la cambia al empaquetar para
/// otra, p. ej. en el PC que prepara la imagen de la Raspberry Pi). «any»: datos sin binarios, valen en todas
pub fn host_arch() -> String {
    std::env::var("BPM_ARCH").ok().filter(|a| !a.is_empty()).unwrap_or_else(|| match std::env::consts::ARCH { "mips" if cfg!(target_endian = "little") => "mipsel".into(), a => a.to_string() })
}
pub fn arch_ok(a: &str) -> bool { a.is_empty() || a == "any" || a == host_arch() }

/// Entrada del índice de un repositorio
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoEntry {
    #[serde(flatten)]
    pub info: PkgInfo,
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RepoIndex {
    #[serde(default)]
    pub repo: String,
    #[serde(default, rename = "package")]
    pub packages: Vec<RepoEntry>,
}

/// Base de datos local en <root>/var/lib/bpm
pub struct Db {
    pub root: PathBuf,
}

impl Db {
    pub fn new(root: &Path) -> Self { Db { root: root.to_path_buf() } }
    pub fn base(&self) -> PathBuf { self.root.join("var/lib/bpm") }
    pub fn local(&self) -> PathBuf { self.base().join("local") }
    pub fn sync(&self) -> PathBuf { self.base().join("sync") }
    pub fn cache(&self) -> PathBuf { self.root.join("var/cache/bpm") }

    pub fn installed(&self) -> Result<Vec<PkgInfo>> {
        let mut v = Vec::new();
        if let Ok(rd) = fs::read_dir(self.local()) {
            for e in rd.flatten() {
                if let Ok(i) = self.get(&e.file_name().to_string_lossy()) { v.push(i); }
            }
        }
        v.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(v)
    }

    pub fn get(&self, name: &str) -> Result<PkgInfo> {
        let p = self.local().join(name).join("info.toml");
        let s = fs::read_to_string(&p).with_context(|| format!("paquete '{name}' no instalado"))?;
        Ok(toml::from_str(&s)?)
    }

    pub fn is_installed(&self, name: &str) -> bool { self.local().join(name).join("info.toml").exists() }

    /// Paquete instalado que satisface `dep` (por nombre o provides)
    pub fn satisfier(&self, dep: &str) -> Option<String> {
        if self.is_installed(dep) { return Some(dep.into()); }
        self.installed().ok()?.into_iter().find(|p| p.provides.iter().any(|x| x == dep)).map(|p| p.name)
    }

    pub fn files(&self, name: &str) -> Result<Vec<String>> {
        let s = fs::read_to_string(self.local().join(name).join("files"))
            .with_context(|| format!("paquete '{name}' no instalado"))?;
        Ok(s.lines().map(String::from).collect())
    }

    pub fn record(&self, info: &PkgInfo, files: &[String], script: Option<&str>) -> Result<()> {
        let d = self.local().join(&info.name);
        fs::create_dir_all(&d)?;
        fs::write(d.join("info.toml"), toml::to_string(info)?)?;
        fs::write(d.join("files"), files.join("\n") + "\n")?;
        match script {
            Some(s) => fs::write(d.join("install"), s)?,
            None => { let _ = fs::remove_file(d.join("install")); }
        }
        Ok(())
    }

    /// Sumas de la configuración de un paquete tal como venía en él: «sha256  ruta»
    pub fn conf_sums(&self, name: &str) -> std::collections::BTreeMap<String, String> {
        fs::read_to_string(self.local().join(name).join("conf")).unwrap_or_default().lines()
            .filter_map(|l| l.split_once("  ").map(|(s, p)| (p.to_string(), s.to_string()))).collect()
    }
    pub fn set_conf_sums(&self, name: &str, m: &std::collections::BTreeMap<String, String>) -> Result<()> {
        let p = self.local().join(name).join("conf");
        if m.is_empty() { let _ = fs::remove_file(p); return Ok(()); }
        Ok(fs::write(p, m.iter().map(|(p, s)| format!("{s}  {p}\n")).collect::<String>())?)
    }

    /// Quita rutas de la lista de archivos de un paquete (ahora son de otro)
    pub fn disown(&self, name: &str, gone: &std::collections::HashSet<String>) -> Result<()> {
        let left: Vec<String> = self.files(name)?.into_iter().filter(|f| !gone.contains(f)).collect();
        let (p, tmp) = (self.local().join(name).join("files"), self.local().join(name).join("files.new"));
        fs::write(&tmp, left.join("\n") + "\n")?;
        Ok(fs::rename(tmp, p)?)
    }

    pub fn forget(&self, name: &str) -> Result<()> {
        fs::remove_dir_all(self.local().join(name))?;
        Ok(())
    }

    pub fn owner_of(&self, path: &str) -> Result<Option<String>> {
        let path = path.trim_start_matches('/').trim_end_matches('/');
        for p in self.installed()? {
            if self.files(&p.name)?.iter().any(|f| f.trim_end_matches('/') == path) {
                return Ok(Some(p.name));
            }
        }
        Ok(None)
    }

    pub fn sync_indexes(&self) -> Result<Vec<RepoIndex>> {
        let mut v = Vec::new();
        if let Ok(rd) = fs::read_dir(self.sync()) {
            let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            names.sort();
            for p in names {
                let mut idx: RepoIndex = toml::from_str(&fs::read_to_string(&p)?)
                    .with_context(|| format!("índice corrupto: {}", p.display()))?;
                idx.repo = p.file_stem().unwrap().to_string_lossy().into();
                // solo lo que sirve en esta máquina: un repositorio con varias arquitecturas no ofrece las demás
                idx.packages.retain(|e| arch_ok(&e.info.arch));
                v.push(idx);
            }
        }
        Ok(v)
    }

    /// Lock exclusivo para evitar dos bpm a la vez
    pub fn lock(&self) -> Result<Lock> {
        fs::create_dir_all(self.base())?;
        let p = self.base().join("db.lck");
        // el de un bpm que ya no existe (corte de luz, proceso matado) no cuenta
        if let Ok(s) = fs::read_to_string(&p) {
            let comm = |pid: &str| fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "bpm");
            let me = std::process::id().to_string();
            let alive = match s.trim() {
                "" => fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| { let n = e.file_name(); let n = n.to_string_lossy(); n != me && n.parse::<u32>().is_ok() && comm(&n) }),
                pid => pid != me && comm(pid),
            };
            if !alive { let _ = fs::remove_file(&p); }
        }
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => { use std::io::Write; let _ = write!(f, "{}", std::process::id()); Ok(Lock(p)) }
            Err(_) => bail!("base de datos bloqueada ({}); ¿otro bpm en ejecución? Si no, borra el archivo", p.display()),
        }
    }
}

pub struct Lock(PathBuf);
impl Drop for Lock {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

/// Lee info.toml y script de instalación de un .bpk sin descomprimirlo entero
pub fn read_bpk_meta(path: &Path) -> Result<(PkgInfo, Option<String>)> {
    let f = fs::File::open(path).with_context(|| format!("no se puede abrir {}", path.display()))?;
    let mut ar = tar::Archive::new(zstd::Decoder::new(f)?);
    let (mut info, mut script) = (None, None);
    for e in ar.entries()? {
        let mut e = e?;
        let p = e.path()?.to_string_lossy().trim_start_matches("./").to_string();
        if p == format!("{META_DIR}/info.toml") {
            let mut s = String::new();
            e.read_to_string(&mut s)?;
            info = Some(toml::from_str::<PkgInfo>(&s).context("info.toml inválido")?);
        } else if p == format!("{META_DIR}/install") {
            let mut s = String::new();
            e.read_to_string(&mut s)?;
            script = Some(s);
        }
        if info.is_some() && !p.starts_with(META_DIR) { break; }
    }
    match info {
        Some(i) => Ok((i, script)),
        None => bail!("{} no es un paquete bpk válido (falta {META_DIR}/info.toml)", path.display()),
    }
}

/// Ficha y rutas de un .bpk (los directorios acaban en /)
pub fn read_bpk_list(path: &Path) -> Result<(PkgInfo, Vec<String>)> {
    let (info, _) = read_bpk_meta(path)?;
    let mut ar = tar::Archive::new(zstd::Decoder::new(fs::File::open(path)?)?);
    let mut v = Vec::new();
    for e in ar.entries()? {
        let e = e?;
        let p = e.path()?.to_string_lossy().trim_start_matches("./").trim_end_matches('/').to_string();
        if p.is_empty() || p.starts_with(META_DIR) { continue; }
        if Path::new(&p).components().any(|c| !matches!(c, std::path::Component::Normal(_))) { bail!("ruta insegura en el paquete"); }
        v.push(if e.header().entry_type().is_dir() { p + "/" } else { p });
    }
    Ok((info, v))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

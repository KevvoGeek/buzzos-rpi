//! Rendimiento de la red: lo que hace falta para mover 2,5 Gb/s con una CPU pequeña (Pi 5 con un HAT de red, mini PC con Celeron).
//! Siempre: las interrupciones de cada tarjeta en un núcleo distinto (de fábrica van todas al 0, que se satura), RPS para repartir lo
//! que llega por una tarjeta de una sola cola, colas del núcleo más grandes y más conexiones en conntrack. A elegir en la web:
//! aceleración por flowtable (las conexiones ya abiertas se saltan el cortafuegos), CPU siempre al máximo y PCIe Gen3 en la Pi 5.
use crate::conf::Conf;
use std::fmt::Write;
use std::path::Path;

/// Marca de las conexiones que no se aceleran: las de los equipos con control parental, que tienen que poder cortarse al momento
const SIN_ACELERAR: &str = "0x5a";

/// Interfaces físicas por las que pasa el tráfico: la de internet y las de la red de casa (puertos y Wi-Fi)
fn devices(c: &Conf) -> Vec<String> {
    let mut v = vec![c.wan_link()]; v.extend(c.members()); if c.wifi.activo { v.push(c.wifi.puerto.clone()); }
    let mut seen = std::collections::HashSet::new(); v.retain(|d| !d.is_empty() && seen.insert(d.clone())); v
}

/// [declaración de la flowtable, reglas del principio de la cadena de reenvío]. Sin aceleración, nada
/// ¿Trae el núcleo la flowtable? Sin ella, nft rechazaría la tabla entera y el router se quedaría sin cortafuegos
pub fn can() -> bool {
    let r = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default(); let m = format!("/usr/lib/modules/{}", r.trim());
    Path::new("/sys/module/nft_flow_offload").exists() || ["modules.dep", "modules.builtin"].iter().any(|f| std::fs::read_to_string(format!("{m}/{f}")).is_ok_and(|t| t.contains("/nft_flow_offload.ko")))
}
pub fn nft(c: &Conf, ok: bool, exists: impl Fn(&str) -> bool) -> [String; 2] {
    if !c.rendimiento.acelerar || !ok { return Default::default(); }
    let d: Vec<String> = devices(c).into_iter().filter(|d| exists(d)).map(|d| format!("\"{d}\"")).collect();
    if d.is_empty() { return Default::default(); }
    let ninos: Vec<&String> = c.parental.perfiles.iter().filter(|p| p.activo).flat_map(|p| &p.equipos).collect();
    let mut r = String::new();
    if !ninos.is_empty() { let _ = writeln!(r, "    ether saddr {{ {} }} ct mark set {SIN_ACELERAR}", ninos.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", ")); }
    let _ = writeln!(r, "    meta l4proto {{ tcp, udp }} ct mark != {SIN_ACELERAR} flow add @rapido");
    [format!("  flowtable rapido {{ hook ingress priority filter; devices = {{ {} }}; counter; }}\n", d.join(", ")), r]
}

fn put(p: &str, v: &str) { if std::fs::read_to_string(p).is_ok_and(|o| o.trim() != v) { let _ = std::fs::write(p, v); } }
fn ncpu() -> usize { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) }

/// Interrupciones de una tarjeta: las MSI de las PCIe (RTL8125, I210…) o, en las de la placa, las que llevan su nombre
fn irqs(dev: &str, interrupts: &str) -> Vec<u32> {
    let mut v: Vec<u32> = std::fs::read_dir(format!("/sys/class/net/{dev}/device/msi_irqs")).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    if v.is_empty() {
        let base = std::fs::read_link(format!("/sys/class/net/{dev}/device")).ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
        v = by_name(dev, &base, interrupts);
    }
    v.sort_unstable(); v
}
fn by_name(dev: &str, base: &str, interrupts: &str) -> Vec<u32> {
    interrupts.lines().filter_map(|l| {
        let n: u32 = l.trim_start().split(':').next()?.parse().ok()?; let name = l.split_whitespace().last()?;
        (name == dev || name.starts_with(&format!("{dev}-")) || (!base.is_empty() && name == base)).then_some(n)
    }).collect()
}

/// A qué núcleo va cada interrupción: la tarjeta k empieza en el núcleo k, y sus colas siguen en los siguientes
fn plan(devs: &[(String, Vec<u32>)], n: usize) -> Vec<(u32, usize)> {
    devs.iter().enumerate().flat_map(|(k, (_, v))| v.iter().enumerate().map(move |(j, i)| (*i, (k + j) % n.max(1)))).collect()
}

/// Lo que se ajusta siempre. Se puede llamar a menudo: solo escribe lo que ha cambiado (una tarjeta que se reconecta pide sus
/// interrupciones de nuevo)
pub fn tune(c: &Conf) {
    let n = ncpu(); let ints = std::fs::read_to_string("/proc/interrupts").unwrap_or_default();
    let devs: Vec<(String, Vec<u32>)> = devices(c).into_iter().filter(|d| Path::new(&format!("/sys/class/net/{d}/device")).exists()).map(|d| { let v = irqs(&d, &ints); (d, v) }).collect();
    for (i, cpu) in plan(&devs, n) { put(&format!("/proc/irq/{i}/smp_affinity_list"), &cpu.to_string()); }
    // RPS: lo que entra por una tarjeta de una sola cola se reparte entre todos los núcleos
    let all = format!("{:x}", (1u64 << n.min(63)) - 1);
    for (d, _) in &devs {
        let q: Vec<_> = std::fs::read_dir(format!("/sys/class/net/{d}/queues")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|q| q.starts_with("rx-")).collect();
        let m = if q.len() == 1 && n > 1 { all.as_str() } else { "0" };
        for q in q { put(&format!("/sys/class/net/{d}/queues/{q}/rps_cpus"), m); }
    }
    let mem: u64 = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse().ok())).unwrap_or(0);
    for (k, v) in [("net/core/netdev_max_backlog", "4096"), ("net/core/netdev_budget", "600"), ("net/core/netdev_budget_usecs", "8000"),
        ("net/netfilter/nf_conntrack_max", if mem >= 1_800_000 { "131072" } else { "65536" }), ("net/netfilter/nf_conntrack_tcp_timeout_established", "7440")] { put(&format!("/proc/sys/{k}"), v); }
    // sin «CPU al máximo», el regulador que sube y baja solo (ondemand en la Pi; schedutil o powersave en un PC)
    let want: &[&str] = if c.rendimiento.cpu { &["performance"] } else { &["ondemand", "schedutil", "powersave"] };
    for d in std::fs::read_dir("/sys/devices/system/cpu/cpufreq").into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy().starts_with("policy"))) {
        let av = std::fs::read_to_string(d.join("scaling_available_governors")).unwrap_or_default(); let now = std::fs::read_to_string(d.join("scaling_governor")).unwrap_or_default();
        if let Some(g) = want.iter().find(|g| av.split_whitespace().any(|x| x == **g)) { if now.trim() != *g && (c.rendimiento.cpu || now.trim() == "performance") { let _ = std::fs::write(d.join("scaling_governor"), g); } }
    }
    crate::setup::gen3(c.rendimiento.pcie3);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reparto() {
        let t = "           CPU0       CPU1\n 38:   1   0   GICv2 189 Level     eth0\n 39:  0 0 GICv2 190 Level eth0\n 51: 0 0 ITS-MSI 1 Edge  eth1\n 60: 0 0 x 1f00100000.ethernet\n 61: 0 0 PCI-MSI eth10-rx-0\n";
        assert_eq!(by_name("eth0", "1f00100000.ethernet", t), vec![38, 39, 60]); assert_eq!(by_name("eth1", "", t), vec![51]);
        let p = plan(&[("eth0".into(), vec![38]), ("eth1".into(), vec![51]), ("eth2".into(), vec![52, 53])], 4);
        assert_eq!(p, vec![(38, 0), (51, 1), (52, 2), (53, 3)]);
        assert_eq!(plan(&[("a".into(), vec![1, 2, 3])], 2), vec![(1, 0), (2, 1), (3, 0)]);
    }
    #[test]
    fn aceleracion() {
        let mut c = Conf::default(); c.lan.modo = crate::conf::LanMode::Puertos; c.lan.puertos = vec!["eth1".into(), "eth2".into()];
        assert!(nft(&c, true, |_| true)[0].is_empty());
        c.rendimiento.acelerar = true; assert!(nft(&c, false, |_| true)[0].is_empty()); let [f, r] = nft(&c, true, |d| d != "wlan0");
        assert!(f.contains("devices = { \"eth0\", \"eth1\", \"eth2\" }") && r.contains("flow add @rapido") && !r.contains("ct mark set"));
        c.parental.perfiles.push(crate::conf::Perfil { equipos: vec!["02:00:00:00:00:01".into()], ..Default::default() });
        let [_, r] = nft(&c, true, |_| true); assert!(r.find("ct mark set").unwrap() < r.find("flow add").unwrap());
    }
}

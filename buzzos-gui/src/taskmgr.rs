//! Administrador de tareas de BuzzOS (diseño del Administrador de tareas de Windows 11):
//! Procesos (con columnas de calor), Rendimiento (gráficas), Usuarios y Servicios.
//! Lo usan buzz-monitor (abre en Procesos) y buzz-services (abre en Servicios).
use crate::{fluent::{self, glyph}, human, root, run_app, sys, theme, SearchField};
use gpui::{div, prelude::*, px, rgb, rgba, uniform_list, AnyElement, Context, FontWeight, KeyDownEvent, Rgba, SharedString, Window};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub enum Page { Processes, Performance, Users, Services }

#[derive(Clone, Copy, PartialEq)]
enum Sort { Name, Cpu, Mem }

#[derive(Clone, Copy, PartialEq)]
enum Device { Cpu, Mem }

const CPU_COL: u32 = 0x4cc2ff;
const MEM_COL: u32 = 0xc19bff;
const HIST: usize = 60;

#[derive(Clone)]
enum Line { Group(String, usize), P(sys::Proc) }

struct TaskMgr {
    page: Page,
    device: Device,
    prev_cpu: Vec<sys::CpuTimes>,
    usage: Vec<f32>,
    cpu_hist: Vec<f32>,
    mem_hist: Vec<f32>,
    prev_ticks: HashMap<u32, u64>,
    procs: Vec<sys::Proc>,
    sort: Sort,
    selected: Option<u32>,
    search: SearchField,
    apps: HashMap<String, String>,
    services: Vec<sys::Service>,
    svc_sel: Option<String>,
    svc_busy: bool,
    msg: Option<(bool, SharedString)>,
    cpu_model: String,
    /// menú contextual: posición y sobre qué (proceso o servicio)
    menu: Option<(gpui::Point<gpui::Pixels>, Target)>,
}

#[derive(Clone)]
enum Target { Proc(u32), Svc(String) }

/// Binarios con lanzador (.desktop) y su icono: sus procesos se agrupan como «Aplicaciones»
fn app_bins() -> HashMap<String, String> {
    let mut s: HashMap<String, String> = [("foot", "foot"), ("weston-terminal", "utilities-terminal"), ("buzz-monitor", "utilities-system-monitor"),
        ("buzz-services", "preferences-system-services"), ("buzz-files", "system-file-manager"), ("buzz-store", "system-software-install"),
        ("buzz-settings", "preferences-system"), ("buzz-installer", "system-os-installer")]
        .into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    for e in std::fs::read_dir("/usr/share/applications").into_iter().flatten().flatten() {
        if let Ok(t) = std::fs::read_to_string(e.path()) {
            let icon = t.lines().find_map(|l| l.strip_prefix("Icon=")).unwrap_or("").trim().to_string();
            if let Some(x) = t.lines().find_map(|l| l.strip_prefix("Exec=")) {
                // /proc/PID/stat recorta el nombre a 15 caracteres
                if let Some(b) = x.split_whitespace().next() { s.insert(b.rsplit('/').next().unwrap_or(b).chars().take(15).collect(), icon); }
            }
        }
    }
    s
}

impl TaskMgr {
    fn new(page: Page, cx: &mut Context<Self>) -> Self {
        let mut search = SearchField::new("Escribe un nombre, usuario o PID para buscar", cx);
        search.width = 440.;
        let cpu_model = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines()
            .find_map(|l| l.strip_prefix("model name").map(|s| s.trim_start_matches([' ', '\t', ':']).to_string())).unwrap_or_default();
        let mut m = TaskMgr { page, device: Device::Cpu, prev_cpu: sys::cpu_times(), usage: vec![], cpu_hist: vec![0.0; HIST], mem_hist: vec![0.0; HIST],
            prev_ticks: HashMap::new(), procs: vec![], sort: Sort::Cpu, selected: None, search, apps: app_bins(),
            services: vec![], svc_sel: None, svc_busy: true, msg: None, cpu_model, menu: None };
        m.refresh();
        m.reload_services(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1000)).await;
            if this.update(cx, |m, cx| { m.refresh(); cx.notify(); }).is_err() { break; }
        }).detach();
        m
    }

    fn refresh(&mut self) {
        let now = sys::cpu_times();
        self.usage = sys::cpu_usage(&self.prev_cpu, &now);
        let dt = now.first().map(|n| n.total).unwrap_or(0).saturating_sub(self.prev_cpu.first().map(|p| p.total).unwrap_or(0));
        let ncpu = now.len().saturating_sub(1).max(1) as u64;
        self.prev_cpu = now;
        self.cpu_hist.remove(0);
        self.cpu_hist.push(self.usage.first().copied().unwrap_or(0.0));
        let m = sys::mem();
        self.mem_hist.remove(0);
        self.mem_hist.push(m.used as f32 / m.total.max(1) as f32);
        let mut procs = sys::processes(&self.prev_ticks, dt / ncpu);
        self.prev_ticks = procs.iter().map(|p| (p.pid, p.ticks)).collect();
        // la CPU se muestra como % del total de la máquina, como en Windows
        for p in &mut procs { p.cpu /= ncpu as f32; }
        match self.sort {
            Sort::Cpu => procs.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap().then(b.rss.cmp(&a.rss))),
            Sort::Mem => procs.sort_by(|a, b| b.rss.cmp(&a.rss)),
            Sort::Name => procs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        }
        self.procs = procs;
    }

    fn reload_services(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async move { sys::services() }).await;
            let _ = this.update(cx, |s, cx| { s.services = list; s.svc_busy = false; cx.notify(); });
        }).detach();
    }

    fn svc(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(name) = self.svc_sel.clone() else { self.msg = Some((false, "Selecciona un servicio".into())); return };
        if !sys::is_root() { self.msg = Some((false, "Gestionar servicios necesita privilegios de root (su -c buzz-services).".into())); return; }
        self.svc_busy = true;
        self.msg = Some((true, format!("bsvc {action} {name}…").into()));
        cx.spawn(async move |this, cx| {
            let out = cx.background_executor().spawn(async move { sys::run("bsvc", &[action, &name]) }).await;
            let _ = this.update(cx, |s, cx| {
                s.msg = Some(match out {
                    Ok(o) => (true, sys::strip_ansi(o.trim()).lines().last().unwrap_or("hecho").to_string().into()),
                    Err(e) => (false, sys::strip_ansi(e.trim()).into()),
                });
                s.reload_services(cx);
                cx.notify();
            });
        }).detach();
    }

    fn menu_entries(&self, t: &Target) -> Vec<fluent::MenuEntry> {
        use fluent::entry;
        match t {
            Target::Proc(_) => vec![
                entry("end", "end-task", "Finalizar tarea").shortcut("Supr"),
                entry("kill", "close", "Forzar cierre").danger(),
                entry("loc", "folder", "Abrir ubicación del archivo").sep(),
                entry("copy", "copy", "Copiar nombre y PID"),
            ],
            Target::Svc(_) => vec![
                entry("start", "play", "Iniciar"),
                entry("stop", "stop", "Detener"),
                entry("restart", "restart", "Reiniciar"),
                entry("enable", "check", "Inicio automático").sep(),
                entry("disable", "close", "Inicio manual"),
            ],
        }
    }

    fn menu_action(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some((_, t)) = self.menu.take() else { return };
        match t {
            Target::Proc(pid) => {
                self.selected = Some(pid);
                match key {
                    "end" => self.end_task(),
                    "kill" => self.signal(pid, "KILL"),
                    "loc" => match std::fs::read_link(format!("/proc/{pid}/exe")) {
                        Ok(exe) => { let _ = std::process::Command::new("buzz-files").arg(exe.parent().unwrap_or(std::path::Path::new("/"))).spawn(); }
                        Err(_) => self.msg = Some((false, "No se puede ver el ejecutable de ese proceso (¿de otro usuario?)".into())),
                    },
                    "copy" => {
                        let name = self.procs.iter().find(|p| p.pid == pid).map(|p| p.name.clone()).unwrap_or_default();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("{name} {pid}")));
                    }
                    _ => {}
                }
            }
            Target::Svc(name) => { self.svc_sel = Some(name); self.svc(key, cx); }
        }
    }

    fn end_task(&mut self) {
        let Some(pid) = self.selected else { return };
        self.signal(pid, "TERM");
    }

    fn signal(&mut self, pid: u32, sig: &str) {
        let name = self.procs.iter().find(|p| p.pid == pid).map(|p| p.name.clone()).unwrap_or_default();
        self.msg = Some(match sys::kill(pid, sig) {
            Ok(_) => (true, format!("Se ha pedido a «{name}» ({pid}) que termine").into()),
            Err(e) => (false, format!("No se pudo finalizar «{name}»: {}", e.trim()).into()),
        });
    }

    fn matches(&self, p: &sys::Proc) -> bool {
        let q = self.search.text.trim().to_lowercase();
        q.is_empty() || p.name.to_lowercase().contains(&q) || p.user.to_lowercase().contains(&q) || p.pid.to_string() == q
    }
}

// ------------------------------------------------------------------ piezas

fn pct(f: f32) -> String { format!("{:.0}%", (f * 100.0).clamp(0.0, 100.0)) }

/// Cabecera de columna al estilo del Administrador de tareas: total grande arriba y nombre debajo
fn col_head(id: &'static str, w: f32, total: Option<String>, label: &str, on: bool) -> gpui::Stateful<gpui::Div> {
    div().id(id).w(px(w)).flex_none().h_full().flex().flex_col().justify_end().items_end().px_3().pb_1().cursor_pointer()
        .border_l_1().border_color(fluent::stroke()).hover(|s| s.bg(fluent::subtle()))
        .when_some(total, |d, t| d.child(div().text_base().text_color(theme::text()).child(t)))
        .child(div().text_xs().text_color(if on { theme::text() } else { fluent::text2() }).child(label.to_string()))
}

/// Gráfica de área de los últimos 60 s sobre una cuadrícula
fn graph(hist: &[f32], col: u32, h: f32) -> gpui::Div {
    let c = Rgba { r: ((col >> 16) & 0xff) as f32 / 255., g: ((col >> 8) & 0xff) as f32 / 255., b: (col & 0xff) as f32 / 255., a: 1.0 };
    let fill = Rgba { a: 0.22, ..c };
    div().relative().w_full().h(px(h)).border_1().border_color(Rgba { a: 0.55, ..c }).overflow_hidden()
        // cuadrícula
        .children((1..10).map(move |i| div().absolute().top(px(h * i as f32 / 10.)).left(px(0.)).w_full().h(px(1.)).bg(Rgba { a: 0.10, ..c })))
        .child(div().absolute().inset_0().flex().children((0..20).map(move |_| div().flex_1().h_full().border_r_1().border_color(Rgba { a: 0.10, ..c }))))
        // área
        .child(div().absolute().inset_0().flex().items_end().children(hist.iter().map(move |v| {
            let vh = (v.clamp(0.0, 1.0) * (h - 2.)).max(1.0);
            div().flex_1().h(px(vh)).bg(fill).border_t_2().border_color(c)
        })))
}

/// Mini gráfica para la lista de dispositivos
fn spark(hist: &[f32], col: u32) -> gpui::Div {
    let c = rgb(col);
    div().w(px(64.)).h(px(40.)).flex_none().flex().items_end().border_1().border_color(c).overflow_hidden()
        .children(hist.iter().skip(HIST - 30).map(move |v| div().flex_1().h(px((v.clamp(0.0, 1.0) * 38.).max(1.0))).bg(Rgba { a: 0.35, ..c.into() }).border_t_1().border_color(c)))
}

fn stat(label: &str, value: String) -> gpui::Div {
    div().flex().flex_col().min_w(px(120.)).child(div().text_xs().text_color(fluent::text2()).child(label.to_string()))
        .child(div().text_size(px(22.)).child(value))
}

impl TaskMgr {
    fn processes_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let total_cpu = self.usage.first().copied().unwrap_or(0.0);
        let m = sys::mem();
        let mem_total = m.total.max(1);
        let selected = self.selected;
        let sort = self.sort;
        let vis: Vec<sys::Proc> = self.procs.iter().filter(|p| self.matches(p)).cloned().collect();
        // el compositor y el resto del escritorio no son «aplicaciones»
        let (apps, bg): (Vec<_>, Vec<_>) = vis.into_iter().partition(|p| self.apps.contains_key(&p.name));
        let icons = self.apps.clone();
        let mut lines = vec![Line::Group("Aplicaciones".into(), apps.len())];
        lines.extend(apps.into_iter().map(Line::P));
        lines.push(Line::Group("Procesos en segundo plano".into(), bg.len()));
        lines.extend(bg.into_iter().map(Line::P));
        let n = lines.len();
        div().flex().flex_col().flex_1().min_h_0()
            .child(div().flex().h(px(52.)).flex_none().border_b_1().border_color(fluent::stroke())
                .child(div().id("h-name").flex_1().h_full().flex().items_end().px_4().pb_1().text_xs().cursor_pointer()
                    .text_color(if sort == Sort::Name { theme::text() } else { fluent::text2() }).hover(|s| s.bg(fluent::subtle())).child("Nombre")
                    .on_click(cx.listener(|m, _, _, cx| { m.sort = Sort::Name; m.refresh(); cx.notify(); })))
                .child(col_head("h-pid", 80., None, "PID", false))
                .child(col_head("h-user", 120., None, "Usuario", false))
                .child(col_head("h-cpu", 96., Some(pct(total_cpu)), "CPU", sort == Sort::Cpu).on_click(cx.listener(|m, _, _, cx| { m.sort = Sort::Cpu; m.refresh(); cx.notify(); })))
                .child(col_head("h-mem", 120., Some(pct(m.used as f32 / mem_total as f32)), "Memoria", sort == Sort::Mem).on_click(cx.listener(|m, _, _, cx| { m.sort = Sort::Mem; m.refresh(); cx.notify(); }))))
            .child(uniform_list("procs", n, cx.processor(move |_m, range: std::ops::Range<usize>, _w, cx| {
                range.map(|i| match &lines[i] {
                    Line::Group(t, c) => div().id(("g", i)).w_full().h(px(36.)).flex().items_end().px_4().pb_1().text_sm().font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{t} ({c})")),
                    Line::P(p) => {
                        let pid = p.pid;
                        let sel = selected == Some(pid);
                        let memf = p.rss as f32 / mem_total as f32;
                        div().id(("p", i)).w_full().h(px(32.)).flex().items_center().text_sm().cursor_pointer()
                            .when(sel, |d| d.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                            .on_click(cx.listener(move |m, _, _, cx| { m.selected = Some(pid); cx.notify(); }))
                            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |m, ev: &gpui::MouseDownEvent, _, cx| {
                                m.selected = Some(pid); m.menu = Some((ev.position, Target::Proc(pid))); cx.notify();
                            }))
                            .child(div().flex_1().min_w_0().flex().items_center().gap_3().pl_4().overflow_hidden()
                                .child(crate::icons::icon(&[icons.get(&p.name).map(|s| s.as_str()).unwrap_or(""), p.name.as_str(), "application-x-executable", "system-run"], 18., "▫"))
                                .child(p.name.clone()))
                            .child(div().w(px(80.)).h_full().flex().items_center().justify_end().px_3().text_color(fluent::text2()).child(pid.to_string()))
                            .child(div().w(px(120.)).h_full().flex().items_center().px_3().text_color(fluent::text2()).overflow_hidden().child(p.user.clone()))
                            .child(div().w(px(96.)).h_full().flex().items_center().justify_end().px_3().bg(fluent::heat(p.cpu * 4.0)).child(format!("{:.1}%", p.cpu * 100.0)))
                            .child(div().w(px(120.)).h_full().flex().items_center().justify_end().px_3().bg(fluent::heat(memf * 8.0)).child(human(p.rss)))
                    }
                }).collect()
            })).flex_1())
            .into_any_element()
    }

    fn performance_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let m = sys::mem();
        let cpu = self.usage.first().copied().unwrap_or(0.0);
        let cores = self.usage.len().saturating_sub(1);
        let memf = m.used as f32 / m.total.max(1) as f32;
        let dev = self.device;
        let item = |id: &'static str, d: Device, title: &str, sub: String, hist: &[f32], col: u32, cx: &mut Context<Self>| {
            div().id(id).flex().items_center().gap_3().p_2().rounded(px(4.)).cursor_pointer()
                .when(dev == d, |x| x.bg(fluent::subtle_strong())).hover(|s| s.bg(fluent::subtle()))
                .on_click(cx.listener(move |m, _, _, cx| { m.device = d; cx.notify(); }))
                .child(spark(hist, col))
                .child(div().flex().flex_col().child(div().text_sm().child(title.to_string())).child(div().text_xs().text_color(fluent::text2()).child(sub)))
        };
        let (title, model, hist, col, label) = match dev {
            Device::Cpu => ("CPU", self.cpu_model.clone(), self.cpu_hist.clone(), CPU_COL, "% de uso"),
            Device::Mem => ("Memoria", human(m.total), self.mem_hist.clone(), MEM_COL, "Uso de memoria"),
        };
        let stats = match dev {
            Device::Cpu => div().flex().flex_wrap().gap_x_8().gap_y_4()
                .child(stat("Uso", pct(cpu)))
                .child(stat("Procesos", self.procs.len().to_string()))
                .child(stat("Procesadores lógicos", cores.to_string()))
                .child(stat("Tiempo activo", sys::uptime()))
                .child(stat("Carga media", sys::loadavg())),
            Device::Mem => div().flex().flex_wrap().gap_x_8().gap_y_4()
                .child(stat("En uso", human(m.used)))
                .child(stat("Disponible", human(m.total.saturating_sub(m.used))))
                .child(stat("Total", human(m.total)))
                .child(stat("Swap", if m.swap_total > 0 { format!("{} / {}", human(m.swap_used), human(m.swap_total)) } else { "sin swap".into() })),
        };
        div().flex().flex_1().min_h_0().gap_4().p_4()
            .child(div().w(px(220.)).flex_none().flex().flex_col().gap_1()
                .child(item("d-cpu", Device::Cpu, "CPU", format!("{} ({cores} núcleos)", pct(cpu)), &self.cpu_hist, CPU_COL, cx))
                .child(item("d-mem", Device::Mem, "Memoria", format!("{}/{} ({})", human(m.used), human(m.total), pct(memf)), &self.mem_hist, MEM_COL, cx)))
            .child(div().id("perf").flex().flex_col().flex_1().min_w_0().gap_2().overflow_y_scroll()
                .child(div().flex().items_end().justify_between()
                    .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_sm().text_color(fluent::text2()).child(model)))
                .child(div().flex().justify_between().text_xs().text_color(fluent::text2()).child(label).child("100%"))
                .child(graph(&hist, col, 280.))
                .child(div().flex().justify_between().text_xs().text_color(fluent::text2()).child("60 segundos").child("0"))
                .when(dev == Device::Cpu && cores > 1, |d| d.child(div().flex().flex_wrap().gap_2().mt_2().children(self.usage.iter().skip(1).enumerate().map(|(i, u)| {
                    div().w(px(86.)).flex().flex_col().gap(px(2.)).child(div().text_xs().text_color(fluent::text2()).child(format!("CPU {i} · {}", pct(*u))))
                        .child(div().h(px(4.)).w_full().rounded_full().bg(fluent::subtle()).child(div().h_full().rounded_full().w(px(86. * u.clamp(0.0, 1.0))).bg(rgb(CPU_COL))))
                }))))
                .child(div().mt_4().child(stats)))
            .into_any_element()
    }

    fn users_page(&mut self) -> AnyElement {
        let m = sys::mem();
        let mut per: Vec<(String, usize, f32, u64)> = vec![];
        for p in &self.procs {
            match per.iter_mut().find(|u| u.0 == p.user) {
                Some(u) => { u.1 += 1; u.2 += p.cpu; u.3 += p.rss; }
                None => per.push((p.user.clone(), 1, p.cpu, p.rss)),
            }
        }
        per.sort_by(|a, b| b.3.cmp(&a.3));
        div().flex().flex_col().flex_1()
            .child(div().flex().h(px(36.)).items_end().pb_1().text_xs().text_color(fluent::text2()).border_b_1().border_color(fluent::stroke())
                .child(div().flex_1().px_4().child("Usuario")).child(div().w(px(110.)).px_3().child("Procesos"))
                .child(div().w(px(96.)).px_3().child("CPU")).child(div().w(px(120.)).px_3().child("Memoria")))
            .children(per.into_iter().map(|(u, n, c, r)| {
                div().flex().h(px(44.)).items_center().text_sm()
                    .child(div().flex_1().flex().items_center().gap_3().px_4().child(fluent::avatar(28.)).child(u))
                    .child(div().w(px(110.)).px_3().text_color(fluent::text2()).child(n.to_string()))
                    .child(div().w(px(96.)).h_full().flex().items_center().px_3().bg(fluent::heat(c * 4.0)).child(format!("{:.1}%", c * 100.0)))
                    .child(div().w(px(120.)).h_full().flex().items_center().px_3().bg(fluent::heat(r as f32 / m.total.max(1) as f32 * 4.0)).child(human(r)))
            }))
            .into_any_element()
    }

    fn services_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let q = self.search.text.trim().to_lowercase();
        let sel = self.svc_sel.clone();
        let list: Vec<sys::Service> = self.services.iter().filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q) || s.desc.to_lowercase().contains(&q)).cloned().collect();
        div().flex().flex_col().flex_1().min_h_0()
            .child(div().flex().h(px(36.)).flex_none().items_end().pb_1().text_xs().text_color(fluent::text2()).border_b_1().border_color(fluent::stroke())
                .child(div().w(px(180.)).px_4().child("Nombre")).child(div().flex_1().px_3().child("Descripción"))
                .child(div().w(px(130.)).px_3().child("Estado")).child(div().w(px(150.)).px_3().child("Inicio")))
            .when(self.services.is_empty(), |d| d.child(div().p_4().text_sm().text_color(fluent::text2())
                .child(if self.svc_busy { "Cargando servicios…" } else { "No se encontraron servicios en /etc/rc.d/init.d." })))
            .child(div().id("svcs").flex().flex_col().flex_1().overflow_y_scroll().children(list.into_iter().enumerate().map(|(i, s)| {
                let name = s.name.clone();
                let on = sel.as_deref() == Some(s.name.as_str());
                let (st, col) = match s.running { Some(true) => ("En ejecución", theme::text()), Some(false) => ("Detenido", fluent::text2()), None => ("—", fluent::text3()) };
                div().id(("svc", i)).flex().h(px(32.)).flex_none().items_center().text_sm().cursor_pointer()
                    .when(on, |d| d.bg(fluent::subtle_strong())).hover(|x| x.bg(fluent::subtle()))
                    .on_click({ let name = name.clone(); cx.listener(move |m, _, _, cx| { m.svc_sel = Some(name.clone()); cx.notify(); }) })
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |m, ev: &gpui::MouseDownEvent, _, cx| {
                        m.svc_sel = Some(name.clone()); m.menu = Some((ev.position, Target::Svc(name.clone()))); cx.notify();
                    }))
                    .child(div().w(px(180.)).flex().items_center().gap_2().px_4().child(glyph("services", 14.).text_color(fluent::text2())).child(s.name.clone()))
                    .child(div().flex_1().min_w_0().px_3().text_color(fluent::text2()).overflow_hidden().child(s.desc.clone()))
                    .child(div().w(px(130.)).px_3().flex().items_center().gap_2()
                        .child(div().size(px(8.)).rounded_full().bg(match s.running { Some(true) => theme::ok(), Some(false) => rgb(0x6e6e6e), None => rgba(0x00000000) }))
                        .child(div().text_color(col).child(st)))
                    .child(div().w(px(150.)).px_3().text_color(fluent::text2()).child(if s.levels.is_empty() { "Manual".to_string() } else { format!("Automático ({})", s.levels.join(",")) }))
            })))
            .into_any_element()
    }
}

impl Render for TaskMgr {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page;
        let (title, cmds): (&str, AnyElement) = match page {
            Page::Processes => ("Procesos", div().flex().gap_1()
                .child(fluent::command("run", "run", Some("Ejecutar nueva tarea")).on_click(cx.listener(|_m, _, _, _cx| {
                    let _ = std::process::Command::new("buzz-terminal").spawn().or_else(|_| std::process::Command::new("foot").spawn());
                })))
                .child(fluent::command("end", "end-task", Some("Finalizar tarea")).text_color(if self.selected.is_some() { theme::text() } else { fluent::text3() })
                    .on_click(cx.listener(|m, _, _, cx| { m.end_task(); cx.notify(); })))
                .into_any_element()),
            Page::Performance => ("Rendimiento", div().into_any_element()),
            Page::Users => ("Usuarios", div().into_any_element()),
            Page::Services => ("Servicios", div().flex().gap_1()
                .child(fluent::command("s-start", "play", Some("Iniciar")).on_click(cx.listener(|m, _, _, cx| { m.svc("start", cx); cx.notify(); })))
                .child(fluent::command("s-stop", "stop", Some("Detener")).on_click(cx.listener(|m, _, _, cx| { m.svc("stop", cx); cx.notify(); })))
                .child(fluent::command("s-restart", "restart", Some("Reiniciar")).on_click(cx.listener(|m, _, _, cx| { m.svc("restart", cx); cx.notify(); })))
                .child(fluent::vsep())
                .child(fluent::command("s-en", "check", Some("Automático")).on_click(cx.listener(|m, _, _, cx| { m.svc("enable", cx); cx.notify(); })))
                .child(fluent::command("s-dis", "close", Some("Manual")).on_click(cx.listener(|m, _, _, cx| { m.svc("disable", cx); cx.notify(); })))
                .into_any_element()),
        };
        let body = match page {
            Page::Processes => self.processes_page(cx),
            Page::Performance => self.performance_page(cx),
            Page::Users => self.users_page(),
            Page::Services => self.services_page(cx),
        };
        let msg = self.msg.clone();
        let nav = |id: &'static str, icon: &str, label: &str, p: Page, cx: &mut Context<Self>| {
            fluent::nav_item(id, glyph(icon, 16.), label.to_string(), page == p)
                .on_click(cx.listener(move |m, _, _, cx| { m.page = p; m.msg = None; cx.notify(); }))
        };
        root()
            .track_focus(&self.search.focus)
            .on_key_down(cx.listener(|m, ev: &KeyDownEvent, _w, cx| {
                if m.menu.is_some() && ev.keystroke.key == "escape" { m.menu = None; }
                else if ev.keystroke.key == "delete" && m.page == Page::Processes { m.end_task(); } else { m.search.key(ev); }
                cx.notify();
            }))
            // barra superior con el buscador centrado
            .child(div().flex().items_center().justify_center().h(px(48.)).relative()
                .child(div().absolute().left(px(16.)).top(px(15.)).flex().items_center().gap_2().text_xs().text_color(fluent::text2())
                    .child(glyph("performance", 16.).text_color(theme::accent())).child("Administrador de tareas"))
                .child(fluent::search_box(&self.search, window)))
            .child(div().flex().flex_1().min_h_0()
                .child(div().w(px(200.)).flex_none().flex().flex_col().gap(px(2.)).px_1()
                    .child(nav("n-proc", "processes", "Procesos", Page::Processes, cx))
                    .child(nav("n-perf", "performance", "Rendimiento", Page::Performance, cx))
                    .child(nav("n-users", "person", "Usuarios", Page::Users, cx))
                    .child(nav("n-svc", "services", "Servicios", Page::Services, cx)))
                .child(div().flex().flex_col().flex_1().min_w_0().bg(fluent::layer()).rounded_tl(px(8.)).border_t_1().border_l_1().border_color(fluent::stroke())
                    .child(div().flex().items_center().h(px(56.)).flex_none().px_4()
                        .child(div().flex_1().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(cmds))
                    .when_some(msg, |d, (ok, m)| d.child(div().px_4().pb_2().child(fluent::info_bar(if ok { fluent::Severity::Info } else { fluent::Severity::Error }, m))))
                    .child(body)))
            .when_some(self.menu.clone(), |d, (pos, t)| {
                let (a, b) = (cx.entity(), cx.entity());
                d.child(fluent::context_menu(pos, self.menu_entries(&t),
                    move |k, _, cx| a.update(cx, |m, cx| { m.menu_action(k, cx); cx.notify(); }),
                    move |_, cx| b.update(cx, |m, cx| { m.menu = None; cx.notify(); })))
            })
    }
}

/// Abre el Administrador de tareas en la página indicada
pub fn run(page: Page) {
    run_app("Administrador de tareas", 1080., 700., move |w, cx| {
        let m = TaskMgr::new(page, cx);
        m.search.focus.focus(w, cx);
        m
    });
}

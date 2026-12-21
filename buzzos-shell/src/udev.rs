//! Backend real: sesión libseat (seatd), DRM/KMS + GBM/EGL para las pantallas y libinput para la entrada.
//! Una tarjeta compone la imagen de todas las pantallas. Las pantallas de las demás tarjetas reciben la suya ya compuesta
//! a través de la memoria: así no importa si los formatos de una tarjeta no los entiende la otra.
use crate::{render::Element, screens::{self, Conf, Layout}, state::{Backend, Buzz}};
use smithay::{
    backend::{
        allocator::{gbm::{GbmAllocator, GbmBufferFlags, GbmDevice}, Fourcc},
        drm::{
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType,
        },
        egl::{EGLContext, EGLDevice, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{damage::OutputDamageTracker, element::memory::MemoryRenderBuffer, gles::{GlesRenderer, GlesTexture}, Bind, ExportMem, ImportDma, Offscreen, TextureMapping},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    output::{Mode as WlMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{timer::{TimeoutAction, Timer}, EventLoop},
        drm::{control::{connector, crtc, Device as ControlDevice, Mode, ModeTypeFlags}, Device as BasicDevice},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::{Buffer, DeviceFd, Physical, Rectangle, Size, Transform},
    wayland::dmabuf::DmabufFeedbackBuilder,
};
use std::{path::{Path, PathBuf}, time::Duration};

type Alloc = GbmAllocator<DrmDeviceFd>;
type Exp = GbmFramebufferExporter<DrmDeviceFd>;

struct Gpu {
    id: u64,
    path: PathBuf,
    renderer: GlesRenderer,
    manager: DrmOutputManager<Alloc, Exp, (), DrmDeviceFd>,
    /// GPU virtual (virtio/bochs/qxl…): repintar el búfer entero cuando hay cambios, porque estos
    /// controladores solo copian al anfitrión las zonas marcadas y quedan restos de fotogramas viejos
    full_damage: bool,
}
/// Imagen compuesta en la tarjeta principal, de camino a una pantalla de otra
struct Copy { tex: GlesTexture, dt: OutputDamageTracker, buf: MemoryRenderBuffer, size: Size<i32, Physical> }
struct Screen {
    gpu: u64,
    conn: connector::Handle,
    crtc: crtc::Handle,
    output: Output,
    global: GlobalId,
    drm: DrmOutput<Alloc, Exp, (), DrmDeviceFd>,
    pending: bool,
    /// modos que admite (Configuración › Pantalla › Resolución)
    modes: Vec<Mode>,
    copy: Option<Copy>,
}
/// Un conector con pantalla
struct Plugged { gpu: u64, info: connector::Info, name: String }

pub struct UdevData {
    pub session: LibSeatSession,
    gpus: Vec<Gpu>,
    main: u64,
    screens: Vec<Screen>,
    timer: bool,
    pub conf: Conf,
    /// nombre y resoluciones de las conectadas, también las apagadas
    plugged: Vec<(String, String)>,
}

impl UdevData {
    pub fn change_vt(&mut self, n: i32) {
        if let Err(e) = self.session.change_vt(n) { tracing::warn!("no se pudo cambiar a la consola {n}: {e}"); }
    }
    /// La tarjeta que compone
    pub fn renderer(&mut self) -> Option<&mut GlesRenderer> { let m = self.main; self.gpus.iter_mut().find(|g| g.id == m).map(|g| &mut g.renderer) }
}

/// Abre una tarjeta. `None` si no tiene conectores (las de solo cálculo, como las Tesla) o no se puede usar
fn open_gpu(st: &mut Buzz, session: &mut LibSeatSession, path: &Path) -> Option<Gpu> {
    let r = (|| -> Result<Option<Gpu>, Box<dyn std::error::Error>> {
        let node = DrmNode::from_path(path)?;
        let id = node.dev_id();
        let fd = session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        if fd.resource_handles().map(|r| r.connectors().is_empty()).unwrap_or(true) { tracing::info!("{}: sin salidas de imagen, no se usa", path.display()); return Ok(None); }
        let (drm, notifier) = DrmDevice::new(fd.clone(), true)?;
        let gbm = GbmDevice::new(fd)?;
        let egl = unsafe { EGLDisplay::new(gbm.clone())? };
        let renderer = unsafe { GlesRenderer::new(EGLContext::new(&egl)?)? };
        let formats = renderer.egl_context().dmabuf_render_formats().clone();
        let driver = drm.get_driver().map(|d| d.name().to_string_lossy().into_owned()).unwrap_or_default();
        let full_damage = std::env::var("BUZZ_FULL_DAMAGE").map(|v| v == "1")
            .unwrap_or_else(|_| ["virtio_gpu", "bochs-drm", "bochs", "qxl", "vmwgfx", "cirrus", "simpledrm", "vboxvideo"].contains(&driver.as_str()));
        tracing::info!("tarjeta {} con {driver}{}", path.display(), if full_damage { " (repintado completo)" } else { "" });
        let manager = DrmOutputManager::new(drm, GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT), GbmFramebufferExporter::new(gbm.clone(), Some(node)),
            Some(gbm), [Fourcc::Argb8888, Fourcc::Xrgb8888], formats.iter().copied());
        st.handle.insert_source(notifier, move |ev, _, st| match ev {
            DrmEvent::VBlank(c) => vblank(st, id, c),
            DrmEvent::Error(e) => tracing::warn!("drm: {e:?}"),
        }).map_err(|e| e.to_string())?;
        Ok(Some(Gpu { id, path: path.into(), renderer, manager, full_damage }))
    })();
    r.unwrap_or_else(|e| { tracing::warn!("no se puede usar la tarjeta {}: {e}", path.display()); None })
}

/// El primer dispositivo de dibujo del sistema: para tarjetas que solo sacan la imagen, como la vc4 de la Raspberry Pi
fn render_node() -> Option<DrmNode> {
    let mut v: Vec<PathBuf> = std::fs::read_dir("/dev/dri").ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD")).map(|e| e.path()).collect();
    v.sort();
    v.into_iter().find_map(|p| DrmNode::from_path(p).ok())
}

pub fn init(event_loop: &mut EventLoop<'static, Buzz>, st: &mut Buzz) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| format!("sin sesión libseat (¿está seatd en marcha y eres del grupo video?): {e}"))?;
    let seat = session.seat();
    let boot = primary_gpu(&seat).ok().flatten();
    let paths: Vec<PathBuf> = match std::env::var("BUZZ_DRM_DEVICE") { Ok(p) => vec![p.into()], _ => { let mut v = all_gpus(&seat).unwrap_or_default(); v.sort(); v } };
    let gpus: Vec<Gpu> = paths.iter().filter_map(|p| open_gpu(st, &mut session, p)).collect();
    // compone la tarjeta de arranque si tiene una pantalla; si no, cualquiera que la tenga
    let lit = |g: &&Gpu| !connected(g).is_empty();
    let is_boot = |g: &&Gpu| Some(&g.path) == boot.as_ref();
    let main = gpus.iter().find(|g| is_boot(g) && lit(g)).or_else(|| gpus.iter().find(lit)).or_else(|| gpus.iter().find(is_boot)).or(gpus.first()).ok_or("no hay ninguna tarjeta gráfica con salidas de imagen")?;
    tracing::info!("compone {}", main.path.display());
    let main = main.id;

    // entrada
    let mut li = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    li.udev_assign_seat(&seat).map_err(|_| "libinput: no se pudo asignar el seat")?;
    let li_backend = LibinputInputBackend::new(li.clone());
    let h = event_loop.handle();
    h.insert_source(li_backend, |ev, _, st| st.process_input(ev))?;
    h.insert_source(notifier, move |ev, _, st| {
        let Backend::Udev(u) = &mut st.backend else { return };
        match ev {
            SessionEvent::PauseSession => { li.suspend(); for g in &mut u.gpus { g.manager.pause(); } for s in &mut u.screens { s.pending = false; } }
            SessionEvent::ActivateSession => {
                let _ = li.resume();
                for g in &mut u.gpus { let _ = g.manager.activate(false); }
                st.shell.dirty = true;
                // mientras tanto han podido enchufar o quitar una pantalla
                st.handle.insert_idle(|st| { sync(st); render(st); });
            }
        }
    })?;
    if let Ok(w) = UdevBackend::new(&seat) {
        h.insert_source(w, |ev, _, st| match ev {
            UdevEvent::Changed { device_id } => { tracing::info!("cambios en las pantallas ({device_id})"); sync(st); render(st); }
            UdevEvent::Added { device_id, path } => {
                let Backend::Udev(mut u) = std::mem::replace(&mut st.backend, Backend::None) else { return };
                if !u.gpus.iter().any(|g| g.id == device_id) && std::env::var_os("BUZZ_DRM_DEVICE").is_none() { if let Some(g) = open_gpu(st, &mut u.session, &path) { u.gpus.push(g); } }
                st.backend = Backend::Udev(u); sync(st); render(st);
            }
            UdevEvent::Removed { device_id } => {
                if let Backend::Udev(u) = &mut st.backend { if device_id != u.main { let gone: Vec<Screen> = u.screens.extract_if(.., |s| s.gpu == device_id).collect(); for s in gone { drop_screen(&mut st.space, &st.dh, s); } u.gpus.retain(|g| g.id != device_id); } }
                sync(st);
            }
        })?;
    }
    st.backend = Backend::Udev(UdevData { session, gpus, main, screens: vec![], timer: false, conf: Conf::load(), plugged: vec![] });
    if let Backend::Udev(u) = &mut st.backend {
        let main = u.main;
        if let Some(r) = u.renderer() {
            // las apps necesitan saber qué tarjeta dibuja; en la Raspberry Pi (v3d) no es la que saca la imagen (vc4)
            let dev = EGLDevice::device_for_display(r.egl_context().display()).ok().and_then(|d| d.try_get_render_node().ok().flatten())
                .filter(|n| n.ty() == NodeType::Render).or_else(render_node).map_or(main, |n| n.dev_id());
            st.dmabuf_global = Some(match DmabufFeedbackBuilder::new(dev, r.dmabuf_formats()).build() {
                Ok(f) => { tracing::info!("las apps dibujan con {:?}", DrmNode::from_dev_id(dev).ok().and_then(|n| n.dev_path())); st.dmabuf_state.create_global_with_default_feedback::<Buzz>(&st.dh, &f) }
                Err(e) => { tracing::warn!("sin información de tarjeta para las apps: {e}"); st.dmabuf_state.create_global::<Buzz>(&st.dh, r.dmabuf_formats()) }
            });
        }
    }
    sync(st);
    if st.primary.is_none() { tracing::warn!("no hay ninguna pantalla conectada: espero a que se conecte una"); }
    let (w, h) = st.output_size();
    st.pointer_location = ((w / 2) as f64, (h / 2) as f64).into();
    st.handle.insert_idle(render);
    Ok(())
}

fn connected(g: &Gpu) -> Vec<connector::Info> {
    let d = g.manager.device();
    let Ok(r) = d.resource_handles() else { return vec![] };
    r.connectors().iter().filter_map(|c| d.get_connector(*c, true).ok()).filter(|i| i.state() == connector::State::Connected && !i.modes().is_empty()).collect()
}

fn drop_screen(space: &mut smithay::desktop::Space<smithay::desktop::Window>, dh: &smithay::reexports::wayland_server::DisplayHandle, s: Screen) {
    tracing::info!("pantalla {} apagada", s.output.name());
    space.unmap_output(&s.output);
    dh.remove_global::<Buzz>(s.global);
}

/// La guardada, la preferida de la pantalla o la primera
fn pick_mode(i: &connector::Info, want: Option<&str>) -> Mode {
    let m = i.modes();
    want.and_then(|w| m.iter().find(|x| mode_name(x) == w).or_else(|| m.iter().find(|x| { let (a, b) = x.size(); format!("{a}x{b}") == w })))
        .or_else(|| m.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))).copied().unwrap_or(m[0])
}

/// Deja encendidas las pantallas que tocan, cada una en su sitio
pub fn sync(st: &mut Buzz) {
    let Backend::Udev(mut u) = std::mem::replace(&mut st.backend, Backend::None) else { return };
    if !u.session.is_active() { st.backend = Backend::Udev(u); return; }
    // primero las de la tarjeta que compone: es la principal si no se ha elegido otra
    u.gpus.sort_by_key(|g| g.id != u.main);
    let mut found: Vec<Plugged> = vec![];
    for g in &u.gpus { for info in connected(g) {
        let mut name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        while found.iter().any(|f| f.name == name) { name += "b"; }
        found.push(Plugged { gpu: g.id, info, name });
    } }
    u.plugged = found.iter().map(|f| { let mut v: Vec<String> = vec![]; for m in f.info.modes() { let n = mode_name(m); if !v.contains(&n) { v.push(n); } } (f.name.clone(), v.join(",")) }).collect();
    let names: Vec<String> = found.iter().map(|f| f.name.clone()).collect();
    let on = screens::choose(&names, &u.conf);
    // duplicar necesita una resolución que tengan todas
    let common = (u.conf.layout == Layout::Mirror && on.len() > 1).then(|| {
        let mut v: Vec<(u16, u16)> = found[on[0]].info.modes().iter().map(|m| m.size()).filter(|s| on.iter().all(|i| found[*i].info.modes().iter().any(|m| m.size() == *s))).collect();
        // mejor la propia de alguna de ellas; si no, la mayor
        let own = |s: &(u16, u16)| on.iter().any(|i| found[*i].info.modes().iter().any(|m| m.size() == *s && m.mode_type().contains(smithay::reexports::drm::control::ModeTypeFlags::PREFERRED)));
        v.sort_by_key(|s| (own(s), s.0 as u32 * s.1 as u32)); v.pop()
    });
    if common == Some(None) { tracing::warn!("no hay una resolución común para duplicar: amplío el escritorio"); u.conf.layout = Layout::Extend; }
    let env = std::env::var("BUZZ_SHELL_MODE").ok();
    let want: Vec<(usize, Mode)> = on.iter().enumerate().map(|(k, &i)| {
        let f = &found[i];
        let w = match common { Some(Some((a, b))) => Some(format!("{a}x{b}")), _ => env.clone().or_else(|| u.conf.modes.get(&f.name).cloned()).or_else(|| u.conf.any_mode.clone().filter(|_| k == 0)) };
        (i, pick_mode(&f.info, w.as_deref()))
    }).collect();
    // fuera las que ya no están (también si el mismo conector tiene ahora otro monitor sin ese modo)
    let gone: Vec<Screen> = u.screens.extract_if(.., |s| !want.iter().any(|(i, _)| found[*i].gpu == s.gpu && found[*i].info.handle() == s.conn)).collect();
    let mut changed = !gone.is_empty();
    for s in gone { drop_screen(&mut st.space, &st.dh, s); }
    for (i, mode) in &want {
        let f = &found[*i];
        if let Some(k) = u.screens.iter().position(|s| s.gpu == f.gpu && s.conn == f.info.handle()) {
            u.screens[k].modes = f.info.modes().to_vec();
            if u.screens[k].output.current_mode() != Some(WlMode::from(*mode)) { changed = true; if let Err(e) = use_mode(&mut u, k, *mode) { tracing::warn!("{}: {e}", f.name); } }
            continue;
        }
        changed = true;
        match add_screen(st, &mut u, f, *mode) { Ok(s) => { tracing::info!("pantalla {}: {}", f.name, mode_name(mode)); u.screens.push(s); } Err(e) => tracing::warn!("no se pudo encender {}: {e}", f.name) }
    }
    // orden: la principal delante
    u.screens.sort_by_key(|s| want.iter().position(|(i, _)| found[*i].name == s.output.name()).unwrap_or(usize::MAX));
    let sizes: Vec<(String, (i32, i32))> = u.screens.iter().map(|s| (s.output.name(), s.output.current_mode().map(|m| (m.size.w, m.size.h)).unwrap_or((1280, 800)))).collect();
    for (s, p) in u.screens.iter().zip(screens::arrange(&sizes, &u.conf)) {
        if st.space.output_geometry(&s.output).map(|g| (g.loc.x, g.loc.y)) != Some(p) { changed = true; s.output.change_current_state(None, None, None, Some(p.into())); st.space.map_output(&s.output, p); }
    }
    let first = u.screens.first().map(|s| s.output.clone());
    if first.is_some() && first != st.primary { changed = true; st.primary = first; }
    st.backend = Backend::Udev(u);
    if changed { st.screens_changed(); }
}

fn add_screen(st: &mut Buzz, u: &mut UdevData, f: &Plugged, mode: Mode) -> Result<Screen, String> {
    let used: Vec<crtc::Handle> = u.screens.iter().filter(|s| s.gpu == f.gpu).map(|s| s.crtc).collect();
    let g = u.gpus.iter_mut().find(|g| g.id == f.gpu).ok_or("sin tarjeta")?;
    let res = g.manager.device().resource_handles().map_err(|e| e.to_string())?;
    let free: Vec<crtc::Handle> = f.info.encoders().iter().filter_map(|e| g.manager.device().get_encoder(*e).ok()).flat_map(|e| res.filter_crtcs(e.possible_crtcs())).filter(|c| !used.contains(c)).collect();
    if free.is_empty() { return Err("la tarjeta no admite más pantallas a la vez".into()); }
    let (pw, ph) = f.info.size().unwrap_or((0, 0));
    let output = Output::new(f.name.clone(), PhysicalProperties { size: (pw as i32, ph as i32).into(), subpixel: Subpixel::Unknown, make: "BuzzOS".into(), model: "DRM".into() });
    // si la tarjeta no puede con esa resolución (ancho de banda), una menor antes que quedarse a oscuras
    let area = |m: &Mode| m.size().0 as u32 * m.size().1 as u32;
    let mut tries = vec![mode]; let mut rest: Vec<Mode> = f.info.modes().iter().filter(|m| area(m) < area(&mode)).copied().collect(); rest.sort_by_key(|m| std::cmp::Reverse(area(m))); rest.dedup_by_key(|m| m.size()); tries.extend(rest.into_iter().take(6));
    let mut err = String::new();
    for m in tries { for c in &free {
        let wl = WlMode::from(m);
        output.set_preferred(wl);
        output.change_current_state(Some(wl), None, None, None);
        match g.manager.initialize_output::<_, Element<GlesRenderer>>(*c, m, &[f.info.handle()], &output, None, &mut g.renderer, &DrmOutputRenderElements::default()) {
            Ok(drm) => { let global = output.create_global::<Buzz>(&st.dh); return Ok(Screen { gpu: f.gpu, conn: f.info.handle(), crtc: *c, output, global, drm, pending: false, modes: f.info.modes().to_vec(), copy: None }); }
            Err(e) => err = format!("{}: {e:?}", mode_name(&m)),
        }
    } }
    Err(err)
}

fn use_mode(u: &mut UdevData, k: usize, m: Mode) -> Result<(), String> {
    let s = &mut u.screens[k];
    let g = u.gpus.iter_mut().find(|g| g.id == s.gpu).ok_or("sin tarjeta")?;
    s.drm.use_mode::<GlesRenderer, Element<GlesRenderer>>(m, &mut g.renderer, &DrmOutputRenderElements::default()).map_err(|e| format!("{e:?}"))?;
    let wl = WlMode::from(m);
    s.output.set_preferred(wl);
    s.output.change_current_state(Some(wl), None, None, None);
    s.copy = None;
    Ok(())
}

fn vblank(st: &mut Buzz, gpu: u64, c: crtc::Handle) {
    let Backend::Udev(u) = &mut st.backend else { return };
    let Some(s) = u.screens.iter_mut().find(|s| s.gpu == gpu && s.crtc == c) else { return };
    s.pending = false;
    let _ = s.drm.frame_submitted();
    let o = s.output.clone();
    st.frame_done(&o);
    render(st);
}

pub fn render(st: &mut Buzz) {
    let Backend::Udev(mut u) = std::mem::replace(&mut st.backend, Backend::None) else { return };
    let mut done = vec![];
    if u.session.is_active() {
        let main = u.main;
        for s in &mut u.screens {
            if s.pending { continue; }
            match draw(st, &mut u.gpus, main, s) { Ok(true) => s.pending = true, Ok(false) => {} Err(e) => tracing::warn!("{}: {e}", s.output.name()) }
            if !s.pending { done.push(s.output.clone()); }
        }
    }
    // sin cambios en alguna pantalla: volver a mirar en un fotograma
    let arm = !u.timer && (u.screens.is_empty() || u.screens.iter().any(|s| !s.pending));
    if arm { u.timer = true; }
    st.backend = Backend::Udev(u);
    for o in done { st.frame_done(&o); }
    if arm {
        let _ = st.handle.insert_source(Timer::from_duration(Duration::from_millis(16)), |_, _, st| {
            if let Backend::Udev(u) = &mut st.backend { u.timer = false; }
            render(st);
            TimeoutAction::Drop
        });
    }
}

/// Dibuja una pantalla. `true` si había algo nuevo que enseñar
fn draw(st: &mut Buzz, gpus: &mut [Gpu], main: u64, s: &mut Screen) -> Result<bool, String> {
    let back = if st.shell.blank { [0.0, 0.0, 0.0, 1.0] } else { [0.08, 0.08, 0.1, 1.0] };
    let m = gpus.iter_mut().find(|g| g.id == main).ok_or("sin tarjeta")?;
    let els = st.elements(&mut m.renderer, &s.output, true);
    let els = if s.gpu == main { els } else { if !compose(&mut m.renderer, s, &els, back)? { return Ok(false); } vec![] };
    let g = gpus.iter_mut().find(|g| g.id == s.gpu).ok_or("sin tarjeta")?;
    let els = match (&s.copy, s.gpu == main) { (Some(c), false) => crate::render::whole(&mut g.renderer, &c.buf).into_iter().collect(), _ => els };
    // GPU virtual + llvmpipe: sin planos de superposición y esperar a que el dibujo termine
    // antes de mostrar el búfer (si no, se ven fotogramas a medio dibujar)
    let flags = if g.full_damage { FrameFlags::empty() } else { FrameFlags::DEFAULT };
    let new = !s.drm.render_frame(&mut g.renderer, &els, back, flags).map_err(|e| format!("render_frame: {e:?}"))?.is_empty;
    if !new { return Ok(false); }
    if g.full_damage { let _ = g.renderer.with_context(|gl| unsafe { gl.Finish() }); }
    s.drm.queue_frame(()).map_err(|e| format!("queue_frame: {e:?}"))?;
    Ok(true)
}

/// Compone en la tarjeta principal y deja la imagen en memoria. `false` si no ha cambiado nada
fn compose(r: &mut GlesRenderer, s: &mut Screen, els: &[Element<GlesRenderer>], back: [f32; 4]) -> Result<bool, String> {
    let size = s.output.current_mode().ok_or("sin modo")?.size;
    let bsize: Size<i32, Buffer> = (size.w, size.h).into();
    let fresh = s.copy.as_ref().is_none_or(|c| c.size != size);
    if fresh {
        let tex = r.create_buffer(Fourcc::Abgr8888, bsize).map_err(|e| e.to_string())?;
        let buf = MemoryRenderBuffer::new(Fourcc::Abgr8888, bsize, 1, Transform::Normal, Some(vec![Rectangle::from_size(bsize)]));
        s.copy = Some(Copy { tex, dt: OutputDamageTracker::new(size, s.output.current_scale().fractional_scale(), Transform::Normal), buf, size });
    }
    let c = s.copy.as_mut().unwrap();
    let mut fb = r.bind(&mut c.tex).map_err(|e| e.to_string())?;
    let dmg = c.dt.render_output(r, &mut fb, if fresh { 0 } else { 1 }, els, back).map_err(|e| format!("{e:?}"))?.damage.cloned().unwrap_or_default();
    if dmg.is_empty() && !fresh { return Ok(false); }
    // filas que han cambiado
    let (y0, y1) = if fresh { (0, size.h) } else { (dmg.iter().map(|d| d.loc.y).min().unwrap_or(0).max(0), dmg.iter().map(|d| d.loc.y + d.size.h).max().unwrap_or(size.h).min(size.h)) };
    if y1 <= y0 { return Ok(false); }
    let map = r.copy_framebuffer(&fb, Rectangle::from_size(bsize), Fourcc::Abgr8888).map_err(|e| e.to_string())?;
    let flipped = map.flipped();
    let data = r.map_texture(&map).map_err(|e| e.to_string())?;
    let row = size.w as usize * 4;
    c.buf.render().draw(|mem| -> Result<_, String> {
        for y in y0 as usize..y1 as usize { let from = if flipped { y } else { size.h as usize - 1 - y }; mem[y * row..(y + 1) * row].copy_from_slice(&data[from * row..(from + 1) * row]); }
        Ok(vec![Rectangle::new((0, y0).into(), (size.w, y1 - y0).into())])
    })?;
    Ok(true)
}

/// «1920x1080@60»
pub fn mode_name(m: &Mode) -> String {
    let (w, h) = m.size();
    format!("{w}x{h}@{}", m.vrefresh())
}

/// Captura de pantalla (ver snip.rs)
pub fn capture(st: &mut Buzz) -> Option<tiny_skia::Pixmap> {
    let Backend::Udev(mut u) = std::mem::replace(&mut st.backend, Backend::None) else { return None };
    let res = match (st.primary(), u.renderer()) { (Some(o), Some(r)) => crate::snip::capture_frame(st, r, &o), _ => None };
    st.backend = Backend::Udev(u);
    st.shell.dirty = true;
    res
}

fn cur_mode(o: &Output) -> String { o.current_mode().map(|m| format!("{}x{}@{}", m.size.w, m.size.h, (m.refresh as f64 / 1000.0).round() as i32)).unwrap_or_default() }

impl Buzz {
    /// «name=… current=… modes=a,b,c» de la principal y, tras cada «|», las demás conectadas («current=off» si está apagada)
    pub fn outputs_info(&self) -> String {
        match &self.backend {
            Backend::Udev(u) => {
                if u.plugged.is_empty() { return "error sin pantalla".into(); }
                let mut v: Vec<(usize, String)> = u.plugged.iter().map(|(n, modes)| {
                    let k = u.screens.iter().position(|s| s.output.name() == *n);
                    let cur = k.map(|k| cur_mode(&u.screens[k].output)).unwrap_or("off".into());
                    (k.unwrap_or(99), format!("name={n} current={cur} modes={modes} side={} layout={}", u.conf.side(n), u.conf.layout.name()))
                }).collect();
                v.sort_by_key(|x| x.0);
                v.into_iter().map(|x| x.1).collect::<Vec<_>>().join("|")
            }
            Backend::Winit(w) => {
                let m = w.output.current_mode().map(|m| format!("{}x{}@60", m.size.w, m.size.h)).unwrap_or_default();
                format!("name=ventana current={m} modes={m} fixed=1")
            }
            Backend::None => "error".into(),
        }
    }

    /// «screen mode [PANTALLA] MODO», «screen layout extend|mirror|first|second», «screen primary PANTALLA», «screen side PANTALLA right|left|above|below»,
    /// «screen save» (hasta entonces no se guarda) y «screen reload» (vuelve a lo guardado)
    pub fn screen_cmd(&mut self, a: &[&str]) -> String {
        let Backend::Udev(u) = &mut self.backend else { return "error en una ventana la resolución la decide el escritorio anfitrión".into() };
        let known = |n: &str| u.plugged.iter().any(|p| p.0 == n);
        match a {
            ["mode", m] => { let Some(n) = u.screens.first().map(|s| s.output.name()) else { return "error sin pantalla".into() }; return self.screen_cmd(&["mode", &n, m]); }
            ["mode", n, m] => {
                if !u.plugged.iter().any(|p| p.0 == *n && p.1.split(',').any(|x| x == *m)) { return "error esa resolución no está disponible".into(); }
                u.conf.modes.insert(n.to_string(), m.to_string());
            }
            ["layout", l] => { let Some(l) = Layout::parse(l) else { return "error disposición desconocida".into() }; if u.plugged.len() < 2 { return "error solo hay una pantalla conectada".into(); } u.conf.layout = l; }
            ["primary", n] if known(n) => { u.conf.primary = Some(n.to_string()); if matches!(u.conf.layout, Layout::First | Layout::Second) { u.conf.layout = Layout::First; } }
            ["side", n, s] if known(n) && screens::SIDES.contains(s) => { u.conf.sides.insert(n.to_string(), s.to_string()); }
            ["save"] => { u.conf.save(); return "ok".into(); }
            ["reload"] => u.conf = Conf::load(),
            _ => return "error orden o pantalla desconocida".into(),
        }
        let want = u.conf.layout;
        sync(self);
        self.shell.dirty = true;
        self.handle.insert_idle(render);
        let Backend::Udev(u) = &self.backend else { return "error".into() };
        if want != u.conf.layout { return "error estas pantallas no tienen ninguna resolución en común".into(); }
        if let ["mode", n, m] = a { if u.conf.layout != Layout::Mirror && !u.screens.iter().any(|s| s.output.name() == *n && cur_mode(&s.output) == **m) && u.screens.iter().any(|s| s.output.name() == *n) { return "error la tarjeta no puede con esa resolución".into(); } }
        "ok".into()
    }
    pub fn screen_count(&self) -> usize { match &self.backend { Backend::Udev(u) => u.plugged.len(), _ => 1 } }
}

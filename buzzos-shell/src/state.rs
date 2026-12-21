use crate::shell::{Shell, WinInfo, BAR_H, TITLE_H};
use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{pointer::CursorImageStatus, Seat, SeatState},
    reexports::{
        calloop::{generic::Generic, Interest, LoopHandle, LoopSignal, Mode, PostAction},
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode, shell::server::xdg_toplevel},
        wayland_server::{backend::{ClientData, ClientId, DisconnectReason}, protocol::wl_surface::WlSurface, Display, DisplayHandle},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::{with_states, CompositorClientState, CompositorState},
        cursor_shape::CursorShapeManagerState,
        dmabuf::{DmabufGlobal, DmabufState},
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::xdg::{decoration::XdgDecorationState, XdgShellState, XdgToplevelSurfaceData},
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};
use std::{cell::RefCell, ffi::OsString, sync::Arc, time::Instant};

pub enum Backend { None, Winit(crate::winit::WinitData), Udev(crate::udev::UdevData) }

pub struct Buzz {
    pub start: Instant,
    pub dh: DisplayHandle,
    pub handle: LoopHandle<'static, Buzz>,
    pub signal: LoopSignal,
    pub socket_name: OsString,
    pub space: Space<Window>,
    pub popups: PopupManager,
    pub xdg_foreign_state: smithay::wayland::xdg_foreign::XdgForeignState,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Buzz>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    /// superficies que piden no apagar la pantalla (p. ej. mpv reproduciendo)
    pub inhibitors: Vec<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    pub last_input: Instant,
    /// última vez que el reproductor de música avisó de que está sonando
    pub playing: Option<Instant>,
    pub slept: bool,
    pub viewporter_state: ViewporterState,
    pub cursor_shape_state: CursorShapeManagerState,
    #[allow(dead_code)]
    pub relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState,
    #[allow(dead_code)]
    pub constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub seat: Seat<Buzz>,
    pub cursor_status: CursorImageStatus,
    pub pointer_location: Point<f64, Logical>,
    pub shell: Shell,
    pub backend: Backend,
    pub super_alone: bool,
    /// Alt+Tab en curso: ventanas en el orden en que se usaron y por cuál vamos
    pub tabbing: Option<(Vec<Window>, usize)>,
    /// tecla Windows física pulsada (por si la distribución no la marca como «logo»)
    pub win_down: bool,
    /// imagen PNG que el compositor ofrece en el portapapeles (capturas)
    pub clip_png: Option<std::sync::Arc<Vec<u8>>>,
    /// texto que el compositor ofrece en el portapapeles (copiado en un equipo remoto)
    pub clip_text: Option<std::sync::Arc<String>>,
    /// tipo de texto que ofrece la aplicación dueña del portapapeles
    pub clip_mime: Option<String>,
    /// sesión de escritorio remoto abierta (buzz-rdpd)
    pub rec: Option<crate::rec::Rec>,
    pub remote: Option<crate::remote::Remote>,
    pub remote_seq: u64,
    /// ventanas de Recortes ocultadas mientras se captura
    pub snip_hidden: Vec<Window>,
    pub last_click: Option<(Instant, Window)>,
    pub winmem: crate::winmem::WinMem,
    /// pantalla principal
    pub primary: Option<smithay::output::Output>,
}

/// Estado por ventana que guarda el shell
#[derive(Default)]
pub struct WinData {
    /// ajustada a media pantalla (true: izquierda)
    pub snapped: Option<bool>,
    pub placed: bool,
    pub restore: Option<Rectangle<i32, Logical>>,
    pub deco: Option<((String, i32, bool, Option<u8>), smithay::backend::renderer::element::memory::MemoryRenderBuffer)>,
    pub deco_hover: Option<u8>,
    /// en pantalla completa: geometría anterior y si estaba maximizada
    pub full: Option<(Rectangle<i32, Logical>, bool)>,
}

const TILED: [xdg_toplevel::State; 4] = [xdg_toplevel::State::TiledLeft, xdg_toplevel::State::TiledRight, xdg_toplevel::State::TiledTop, xdg_toplevel::State::TiledBottom];

pub fn wdata<T>(w: &Window, f: impl FnOnce(&mut WinData) -> T) -> T {
    w.user_data().insert_if_missing(|| RefCell::new(WinData::default()));
    f(&mut w.user_data().get::<RefCell<WinData>>().unwrap().borrow_mut())
}

/// Ventana de la que es diálogo (xdg_toplevel.set_parent o xdg-foreign)
pub fn parent_of(w: &Window) -> Option<WlSurface> { w.toplevel().and_then(|t| t.parent()) }

/// El reproductor de vídeo del modo TV: el único que puede quedarse en una esquina
pub fn is_player(w: &Window) -> bool { title_of(w).1 == "buzz-tv-player" }
pub fn title_of(w: &Window) -> (String, String) {
    let Some(t) = w.toplevel() else { return Default::default() };
    with_states(t.wl_surface(), |s| {
        s.data_map.get::<XdgToplevelSurfaceData>().map(|d| { let d = d.lock().unwrap(); (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default()) }).unwrap_or_default()
    })
}

impl Buzz {
    pub fn new(display: Display<Buzz>, handle: LoopHandle<'static, Buzz>, signal: LoopSignal) -> Self {
        let dh = display.handle();
        crate::icon_proto::init(&dh);
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        let layout = std::env::var("XKB_DEFAULT_LAYOUT").unwrap_or_default();
        let variant = std::env::var("XKB_DEFAULT_VARIANT").unwrap_or_default();
        let xkb = smithay::input::keyboard::XkbConfig { layout: &layout, variant: &variant, ..Default::default() };
        if seat.add_keyboard(xkb, 400, 30).is_err() {
            tracing::warn!("distribución «{layout}» no válida; uso la predeterminada");
            seat.add_keyboard(Default::default(), 400, 30).expect("sin teclado xkb");
        }
        seat.add_pointer();

        let listening = ListeningSocketSource::new_auto().expect("no se pudo crear el socket wayland");
        let socket_name = listening.socket_name().to_os_string();
        handle.insert_source(listening, |stream, _, st| {
            if let Err(e) = st.dh.insert_client(stream, Arc::new(ClientState::default())) { tracing::warn!("cliente rechazado: {e}"); }
        }).unwrap();
        handle.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, d, st| {
            unsafe { d.get_mut().dispatch_clients(st).unwrap(); }
            Ok(PostAction::Continue)
        }).unwrap();

        Buzz {
            start: Instant::now(),
            compositor_state: CompositorState::new::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            xdg_decoration_state: XdgDecorationState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            output_manager_state: OutputManagerState::new_with_xdg_output::<Self>(&dh),
            data_device_state: DataDeviceState::new::<Self>(&dh),
            primary_selection_state: PrimarySelectionState::new::<Self>(&dh),
            idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<Self>(&dh),
            inhibitors: vec![], last_input: Instant::now(), playing: None, slept: false,
            viewporter_state: ViewporterState::new::<Self>(&dh),
            cursor_shape_state: CursorShapeManagerState::new::<Self>(&dh),
            relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(&dh), constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(&dh),
            dmabuf_state: DmabufState::new(),
            dmabuf_global: None,
            seat_state, seat, dh: dh.clone(), handle, signal, socket_name,
            space: Space::default(),
            popups: PopupManager::default(),
            xdg_foreign_state: smithay::wayland::xdg_foreign::XdgForeignState::new::<Buzz>(&dh),
            cursor_status: CursorImageStatus::default_named(),
            pointer_location: (100.0, 100.0).into(),
            shell: Shell::new(),
            backend: Backend::None,
            super_alone: false, tabbing: None, win_down: false, clip_png: None, clip_text: None, clip_mime: None, rec: None, remote: None, remote_seq: 0, snip_hidden: vec![],
            last_click: None, primary: None, winmem: crate::winmem::WinMem::load(),
        }
    }

    pub fn output_size(&self) -> (i32, i32) {
        // la principal: donde están la barra y los menús
        self.primary().and_then(|o| self.space.output_geometry(&o)).map(|g| (g.size.w, g.size.h)).unwrap_or((1280, 800))
    }

    pub fn has_deco(&self, w: &Window) -> bool {
        if self.shell.tablet() || Self::is_full(w) { return false; }
        w.toplevel().map(|t| t.with_pending_state(|s| s.decoration_mode) == Some(DecoMode::ServerSide)).unwrap_or(false)
    }

    pub fn window_of(&self, f: impl Fn(&Window) -> bool) -> Option<Window> {
        self.space.elements().find(|w| f(w)).cloned()
    }

    pub fn focused(&self) -> Option<Window> {
        let kb = self.seat.get_keyboard()?;
        let f = kb.current_focus()?;
        self.space.elements().find(|w| w.toplevel().map(|t| t.wl_surface() == &f).unwrap_or(false)).cloned()
    }

    pub fn window_infos(&self) -> Vec<WinInfo> {
        let f = self.focused();
        // los diálogos no tienen botón propio en la barra
        let mut v: Vec<WinInfo> = self.space.elements().filter(|w| parent_of(w).is_none()).map(|w| {
            let (title, app_id) = title_of(w);
            WinInfo { window: w.clone(), title, app_id, focused: Some(w) == f.as_ref(), minimized: false }
        }).collect();
        v.extend(self.shell.minimized.iter().map(|w| { let (title, app_id) = title_of(w); WinInfo { window: w.clone(), title, app_id, focused: false, minimized: true } }));
        // orden estable para el dock: por id del objeto
        v.sort_by_key(|i| i.window.toplevel().map(|t| format!("{:?}", t.wl_surface())).unwrap_or_default());
        v
    }

    /// Superficie de cliente bajo el puntero (nada si la tapa la interfaz del shell)
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.shell.covers(pos) { return None; }
        self.space.element_under(pos).and_then(|(w, loc)| {
            w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
        })
    }

    pub fn focus(&mut self, w: Option<Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(w) = &w {
            self.space.raise_element(w, true);
            // sus diálogos (abrir, guardar…) se quedan siempre por encima
            let ws = w.toplevel().map(|t| t.wl_surface().clone());
            let kids: Vec<Window> = self.space.elements().filter(|e| *e != w && parent_of(e).is_some() && parent_of(e) == ws).cloned().collect();
            for k in &kids { self.space.raise_element(k, false); }
            if self.shell.pip { let p = self.space.elements().find(|e| *e != w && is_player(e)).cloned(); if let Some(p) = p { self.space.raise_element(&p, false); } }
            for e in self.space.elements() { if e != w { e.set_activated(false); } }
        } else {
            for e in self.space.elements() { e.set_activated(false); }
        }
        for e in self.space.elements() { if let Some(t) = e.toplevel() { t.send_pending_configure(); } }
        // otra ventana pasa a tener el foco: la anterior suelta el puntero
        let ptr = self.seat.get_pointer().unwrap();
        if let Some(s) = ptr.current_focus() { smithay::wayland::pointer_constraints::with_pointer_constraint(&s, &ptr, |c| if let Some(c) = c { if c.is_active() { c.deactivate(); } }); }
        let kb = self.seat.get_keyboard().unwrap();
        kb.set_focus(self, w.and_then(|w| w.toplevel().map(|t| t.wl_surface().clone())), serial);
    }

    pub fn focus_top(&mut self) {
        // el vídeo de la esquina nunca se queda con el teclado
        let top = self.space.elements().rev().find(|w| !(self.shell.pip && is_player(w))).cloned();
        self.focus(top);
    }

    /// Coloca una ventana nueva: centrada en la zona útil, o maximizada si no cabe / en modo tableta
    pub fn place(&mut self, w: &Window) {
        if Self::is_full(w) { return; }
        // un diálogo, donde esté su ventana; lo demás, donde esté el puntero
        let owner = parent_of(w).and_then(|p| self.space.elements().find(|e| e.toplevel().is_some_and(|t| *t.wl_surface() == p)).cloned());
        let area = match owner { Some(o) => self.area_of(&o), None => self.area_at(self.pointer_location.to_i32_round()) };
        let geo = w.geometry();
        let deco = if self.has_deco(w) { TITLE_H } else { 0 };
        if !self.shell.tablet() && parent_of(w).is_some() {
            // diálogo: centrado y sin pasar del 85 % de la pantalla
            let size = (geo.size.w.min(area.size.w * 85 / 100), geo.size.h.min(area.size.h * 85 / 100));
            if size != (geo.size.w, geo.size.h) {
                if let Some(t) = w.toplevel() { t.with_pending_state(|s| s.size = Some(size.into())); t.send_pending_configure(); }
            }
            self.space.map_element(w.clone(), (area.loc.x + (area.size.w - size.0) / 2, area.loc.y + deco + (area.size.h - size.1 - deco) / 2), true);
            return;
        }
        if self.shell.tablet() || (self.win_recall(w).is_none() && (geo.size.w > area.size.w || geo.size.h + deco > area.size.h)) {
            self.maximize_in(w, area);
            return;
        }
        if Self::is_maximized(w) && self.win_recall(w).is_none() { self.maximize_in(w, area); return; } // lo ha pedido la aplicación
        if self.win_place(w) { return; }
        // en cascada respecto a la última ventana
        let n = self.space.elements().count() as i32 - 1;
        let x = area.loc.x + (area.size.w - geo.size.w) / 2 + (n % 6) * 24;
        let y = area.loc.y + deco + ((area.size.h - geo.size.h - deco) / 2 + (n % 6) * 24).max(0);
        self.space.map_element(w.clone(), (x, y), true);
    }

    /// Maximiza en una pantalla concreta
    pub fn maximize_in(&mut self, w: &Window, area: Rectangle<i32, Logical>) {
        if self.area_of(w) != area { self.space.map_element(w.clone(), (area.loc.x + 60, area.loc.y + 60), false); }
        self.maximize(w, true);
    }
    pub fn maximize(&mut self, w: &Window, on: bool) {
        let Some(t) = w.toplevel() else { return };
        let area = self.area_of(w);
        if wdata(w, |d| d.snapped.take()).is_some() { t.with_pending_state(|s| for x in TILED { s.states.unset(x); }); }
        if on {
            if let Some(loc) = self.space.element_location(w) {
                wdata(w, |d| { if d.restore.is_none() { d.restore = Some(Rectangle::new(loc, w.geometry().size)); } });
            }
            let deco = if self.has_deco(w) { TITLE_H } else { 0 };
            t.with_pending_state(|s| { s.states.set(xdg_toplevel::State::Maximized); s.size = Some((area.size.w, area.size.h - deco).into()); });
            self.space.map_element(w.clone(), (area.loc.x, area.loc.y + deco), true);
        } else {
            let (r, was) = (wdata(w, |d| d.restore.take()), Self::is_maximized(w));
            t.with_pending_state(|s| { s.states.unset(xdg_toplevel::State::Maximized); s.size = r.map(|r| r.size); });
            if let Some(r) = r { let top = self.rect_at((r.loc.x + r.size.w / 2, r.loc.y + r.size.h / 2).into()).loc.y; self.space.map_element(w.clone(), (r.loc.x, r.loc.y.max(top + BAR_H + TITLE_H)), true); }
            // GPUI, al dejar de estar maximizada, usa el último tamaño que recuerda y no el que se le pide: se le repite
            if was && t.is_initial_configure_sent() { t.send_configure(); t.send_configure(); }
        }
        if t.is_initial_configure_sent() { t.send_pending_configure(); }
        self.shell.dirty = true;
    }

    /// Ajusta la ventana a media pantalla (Win+← / Win+→)
    pub fn snap(&mut self, w: &Window, left: bool) {
        if self.shell.tablet() { return; }
        let Some(t) = w.toplevel() else { return };
        let area = self.area_of(w);
        if let Some(loc) = self.space.element_location(w) { wdata(w, |d| { if d.restore.is_none() { d.restore = Some(Rectangle::new(loc, w.geometry().size)); } d.snapped = Some(left); }); }
        let deco = if self.has_deco(w) { TITLE_H } else { 0 };
        let half = area.size.w / 2;
        t.with_pending_state(|s| {
            s.states.unset(xdg_toplevel::State::Maximized);
            for x in TILED { s.states.unset(x); }
            for x in [xdg_toplevel::State::TiledTop, xdg_toplevel::State::TiledBottom, if left { xdg_toplevel::State::TiledLeft } else { xdg_toplevel::State::TiledRight }] { s.states.set(x); }
            s.size = Some((if left { half } else { area.size.w - half }, area.size.h - deco).into());
        });
        self.space.map_element(w.clone(), (area.loc.x + if left { 0 } else { half }, area.loc.y + deco), true);
        if t.is_initial_configure_sent() { t.send_pending_configure(); }
        self.shell.dirty = true;
    }

    /// Bloquea la sesión: pide la contraseña para volver (Win+L, menú de encendido y antes de suspender)
    pub fn lock(&mut self) {
        self.admin_cancel();
        if self.shell.greeter.is_some() { return; }
        self.shell.close_popups();
        if self.shell.snip.is_some() { self.snip_cancel(); }
        let Some(g) = crate::shell::Greeter::locked() else {
            crate::notify::post("Seguridad", "system-lock-screen", "No se puede bloquear", "Tu usuario no tiene contraseña para volver a entrar.", crate::notify::Click::App, true);
            return;
        };
        self.cover(g);
    }

    /// Tapa la sesión con la pantalla de bloqueo o la del permiso de administrador
    pub fn cover(&mut self, g: crate::shell::Greeter) {
        // nada de lo que hay debajo sigue recibiendo teclado ni ratón
        let (serial, t) = (SERIAL_COUNTER.next_serial(), self.start.elapsed().as_millis() as u32);
        self.seat.get_pointer().unwrap().unset_grab(self, serial, t);
        self.focus(None);
        self.cursor_status = CursorImageStatus::default_named();
        self.shell.edge_cursor = None; self.shell.vol_drag = false; self.shell.task_drag = None; self.shell.desk_cancel();
        self.shell.greeter = Some(g);
        self.shell.dirty = true;
        let p = self.pointer_location;
        self.on_motion(p, t);
    }

    /// Pantalla completa (vídeos, escritorio remoto…): tapa también la barra de tareas
    pub fn fullscreen(&mut self, w: &Window, on: bool) {
        let Some(t) = w.toplevel() else { return };
        if on {
            if !Self::is_full(w) {
                let loc = self.space.element_location(w).unwrap_or_default();
                let was = (Rectangle::new(loc, w.geometry().size), Self::is_maximized(w));
                wdata(w, |d| d.full = Some(was));
            }
            let r = self.rect_of(w);
            t.with_pending_state(|s| { s.states.set(xdg_toplevel::State::Fullscreen); s.size = Some(r.size); });
            self.space.map_element(w.clone(), r.loc, true);
            self.shell.close_popups();
            self.focus(Some(w.clone()));
        } else if let Some((r, max)) = wdata(w, |d| d.full.take()) {
            // si se abrió ya en pantalla completa no hay tamaño anterior: que elija la aplicación
            t.with_pending_state(|s| { s.states.unset(xdg_toplevel::State::Fullscreen); s.size = (r.size.w > 0).then_some(r.size); });
            if max { self.maximize(w, true); }
            else if r.size.w > 0 { self.space.map_element(w.clone(), (r.loc.x, r.loc.y), true); }
            else { wdata(w, |d| d.placed = false); }
        }
        if t.is_initial_configure_sent() { t.send_pending_configure(); }
        self.refresh_full();
        self.shell.dirty = true;
    }

    pub fn is_full(w: &Window) -> bool { wdata(w, |d| d.full.is_some()) }

    /// ¿La ventana de arriba está en pantalla completa? (la barra se esconde y no recibe clics)
    pub fn refresh_full(&mut self) {
        let f = self.shell.greeter.is_none() && self.space.elements().rfind(|w| self.rect_of(w).loc == (0, 0).into()).is_some_and(|w| Self::is_full(w) || parent_of(w).is_some_and(|p| self.space.elements().any(|e| Self::is_full(e) && e.toplevel().is_some_and(|t| *t.wl_surface() == p))));
        if f != self.shell.full { self.shell.full = f; self.shell.dirty = true; }
    }

    pub fn is_maximized(w: &Window) -> bool {
        w.toplevel().map(|t| t.with_pending_state(|s| s.states.contains(xdg_toplevel::State::Maximized))).unwrap_or(false)
    }

    /// Modo TV: tecla Inicio → se esconden las apps abiertas y vuelve la pantalla de inicio (buzz-tv); si no está, se abre
    pub fn tv_home(&mut self) {
        // en el primer arranque solo está el asistente
        if std::path::Path::new("/etc/buzzos-firstboot").exists() { return; }
        self.shell.close_popups();
        let wins: Vec<_> = self.space.elements().cloned().collect();
        let mut home = None;
        for w in wins { if title_of(&w).1 == "buzz-tv" { home = Some(w); } else if is_player(&w) { if !self.shell.pip { self.tv_pip(true); } } else { self.minimize(&w); } }
        if home.is_none() { home = self.shell.minimized.iter().find(|w| title_of(w).1 == "buzz-tv").cloned(); }
        match home { Some(h) => self.restore(&h), None => crate::shell::spawn("buzz-tv") }
    }

    /// Vídeo en una esquina (PiP), por encima de todo y sin teclado, o de vuelta a pantalla completa
    pub fn tv_pip(&mut self, on: bool) {
        let Some(w) = self.space.elements().find(|w| is_player(w)).cloned() else { self.shell.pip = false; return };
        self.shell.pip = on;
        if on {
            let a = self.shell.work_area();
            // sigue «maximizada»: así la app obedece el tamaño que se le da, por pequeño que sea
            let size: smithay::utils::Size<i32, Logical> = (a.size.w * 3 / 10, a.size.w * 3 / 10 * 9 / 16).into(); let m = a.size.w / 40;
            if let Some(t) = w.toplevel() { t.with_pending_state(|s| { s.states.set(xdg_toplevel::State::Maximized); s.size = Some(size); }); t.send_pending_configure(); }
            self.space.map_element(w.clone(), (a.loc.x + a.size.w - size.w - m, a.loc.y + m), false);
            self.focus_top();
        } else { self.maximize(&w, true); self.focus(Some(w)); }
        self.shell.dirty = true;
    }

    /// Abre una app de la tele; si ya está abierta, vuelve a ella en vez de lanzar otra copia
    pub fn tv_app(&mut self, name: &str) {
        let open = self.space.elements().find(|w| title_of(w).1 == name).cloned();
        if let Some(w) = open { if is_player(&w) { self.tv_pip(false); } else { self.focus(Some(w)); } return; }
        if let Some(w) = self.shell.minimized.iter().find(|w| title_of(w).1 == name).cloned() { self.restore(&w); return; }
        crate::shell::spawn(name);
    }

    pub fn minimize(&mut self, w: &Window) {
        self.space.unmap_elem(w);
        if !self.shell.minimized.contains(w) { self.shell.minimized.push(w.clone()); }
        self.focus_top();
    }

    pub fn restore(&mut self, w: &Window) {
        if let Some(i) = self.shell.minimized.iter().position(|m| m == w) {
            self.shell.minimized.remove(i);
            let loc = wdata(w, |d| d.restore.map(|r| r.loc));
            let area = self.shell.work_area();
            self.space.map_element(w.clone(), loc.unwrap_or((area.loc.x + 40, area.loc.y + TITLE_H + 40).into()), true);
            if Self::is_full(w) { self.fullscreen(w, true); } else if let Some(l) = wdata(w, |d| d.snapped) { self.snap(w, l); } else if Self::is_maximized(w) { self.maximize(w, true); }
        }
        self.focus(Some(w.clone()));
    }

    /// Al cambiar el modo tableta o el tamaño de la pantalla: ajusta todas las ventanas
    pub fn relayout(&mut self) {
        let tablet = self.shell.tablet();
        let ws: Vec<Window> = self.space.elements().cloned().collect();
        for w in ws { if self.shell.pip && is_player(&w) { self.tv_pip(true); } else if tablet && !Self::is_full(&w) { self.maximize(&w, true); } else { self.refit(&w); } }
    }
    /// Vuelve a ajustar una ventana a la pantalla en la que está
    pub fn refit(&mut self, w: &Window) {
        if Self::is_full(w) { self.fullscreen(w, true); }
        else if Self::is_maximized(w) { self.maximize(w, true); }
        else if let Some(l) = wdata(w, |d| d.snapped) { self.snap(w, l); }
        else if let Some(t) = w.toplevel() { t.send_pending_configure(); }
    }

    pub fn close_focused(&mut self) {
        if let Some(t) = self.focused().and_then(|w| w.toplevel().cloned()) { t.send_close(); }
    }

    /// Alt+Tab: la anterior que se usó; sin soltar Alt, las siguientes
    pub fn cycle(&mut self, d: i32) {
        use smithay::utils::IsAlive;
        let (mut ws, i) = self.tabbing.take().unwrap_or_else(|| (self.space.elements().rev().cloned().collect(), 0));
        ws.retain(|w| w.alive() && !self.shell.minimized.contains(w));
        if ws.len() < 2 { return; }
        let i = (i as i32 + d).rem_euclid(ws.len() as i32) as usize;
        // las que solo se han visto de paso vuelven a su sitio
        for w in ws.iter().rev() { self.space.raise_element(w, false); }
        self.focus(Some(ws[i].clone()));
        self.tabbing = Some((ws, i));
    }
}

#[derive(Default)]
pub struct ClientState { pub compositor_state: CompositorClientState }
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

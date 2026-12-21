//! Protocolos Wayland que ofrece el compositor
use crate::{
    grab_move::MoveSurfaceGrab,
    grab_resize::{self, ResizeSurfaceGrab},
    shell::{BAR_H, TITLE_H},
    state::{wdata, Backend, Buzz, ClientState},
};
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::{utils::on_commit_buffer_handler, ImportDma}},
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_dmabuf, delegate_output, delegate_primary_selection,
    delegate_seat, delegate_shm, delegate_viewporter, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{find_popup_root_surface, get_popup_toplevel_coords, PopupKind, Window},
    input::{pointer::{CursorImageStatus, Focus, GrabStartData}, Seat, SeatHandler, SeatState},
    reexports::{
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode, shell::server::xdg_toplevel},
        wayland_server::{protocol::{wl_buffer, wl_seat, wl_surface::WlSurface}, Client, Resource},
    },
    utils::{Rectangle, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        selection::{
            data_device::{set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler},
            primary_selection::{set_primary_focus, PrimarySelectionHandler, PrimarySelectionState},
            SelectionHandler,
        },
        shell::xdg::{decoration::XdgDecorationHandler, PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData},
        shm::{ShmHandler, ShmState},
        tablet_manager::TabletSeatHandler,
    },
};

impl CompositorHandler for Buzz {
    fn compositor_state(&mut self) -> &mut CompositorState { &mut self.compositor_state }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(p) = get_parent(&root) { root = p; }
            let found = self.window_of(|w| w.toplevel().unwrap().wl_surface() == &root);
            if let Some(w) = found {
                w.on_commit();
                // primera vez que tiene contenido: colocarla y darle el foco
                if !wdata(&w, |d| d.placed) && w.geometry().size.w > 0 {
                    wdata(&w, |d| d.placed = true);
                    self.place(&w);
                    self.focus(Some(w));
                } else { self.win_remember(&w); }
            }
        }
        // configure inicial de toplevels y popups
        let found = self.space.elements().find(|w| w.toplevel().unwrap().wl_surface() == surface).cloned();
        if let Some(w) = found {
            let sent = with_states(surface, |s| s.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap().initial_configure_sent);
            if !sent { self.win_prepare(&w); w.toplevel().unwrap().send_configure(); }
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(p)) = self.popups.find_popup(surface) {
            if !p.is_initial_configure_sent() { let _ = p.send_configure(); }
        }
        grab_resize::handle_commit(&mut self.space, surface);
    }
}

impl BufferHandler for Buzz { fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {} }
impl ShmHandler for Buzz { fn shm_state(&self) -> &ShmState { &self.shm_state } }

impl XdgShellHandler for Buzz {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState { &mut self.xdg_shell_state }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // la barra del shell solo se dibuja si la app negocia xdg-decoration (new_decoration);
        // las que no lo hacen (weston-terminal…) traen su propia barra y no se duplica
        let tablet = self.shell.tablet();
        let area = self.area_at(self.pointer_location.to_i32_round());
        if tablet {
            surface.with_pending_state(|s| { s.states.set(xdg_toplevel::State::Maximized); s.size = Some(area.size); });
        }
        let w = Window::new_wayland_window(surface);
        self.space.map_element(w, (area.loc.x + 60, area.loc.y + TITLE_H + 40), false);
        self.shell.dirty = true;
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let gone: Vec<Window> = self.space.elements().filter(|w| w.toplevel() == Some(&surface)).cloned().collect();
        for w in gone { self.win_remember(&w); self.space.unmap_elem(&w); }
        self.winmem.flush();
        self.shell.minimized.retain(|w| w.toplevel() != Some(&surface));
        if self.shell.pip && !self.space.elements().any(crate::state::is_player) { self.shell.pip = false; }
        self.focus_top();
        self.shell.dirty = true;
    }

    fn new_popup(&mut self, surface: PopupSurface, _p: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| { s.geometry = positioner.get_geometry(); s.positioner = positioner; });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat = Seat::from_resource(&seat).unwrap();
        if let Some(start) = check_grab(&seat, surface.wl_surface(), serial) {
            let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found {
                self.start_move(w, start, serial);
            }
        }
    }

    fn resize_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        let seat = Seat::from_resource(&seat).unwrap();
        if let Some(start) = check_grab(&seat, surface.wl_surface(), serial) {
            let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found {
                self.start_resize(w, start, edges.into(), serial);
            }
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found { self.maximize(&w, true); }
        else { surface.send_configure(); }
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if self.shell.tablet() { return; }
        let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found { self.maximize(&w, false); }
    }
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _o: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>) {
        let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found { self.fullscreen(&w, true); } else { surface.send_configure(); }
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found { self.fullscreen(&w, false); }
    }
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        let found = self.window_of(|w| w.toplevel() == Some(&surface));
        if let Some(w) = found { self.minimize(&w); }
    }
    /// un diálogo puede decir de quién es después de aparecer: se recoloca como diálogo
    fn parent_changed(&mut self, s: ToplevelSurface) {
        let found = self.window_of(|w| w.toplevel() == Some(&s));
        if let Some(w) = found { if s.parent().is_some() && wdata(&w, |d| d.placed) { self.place(&w); self.focus(Some(w)); } }
        self.shell.dirty = true;
    }
    fn title_changed(&mut self, _s: ToplevelSurface) { self.shell.dirty = true; }
    fn app_id_changed(&mut self, _s: ToplevelSurface) { self.shell.dirty = true; }
    // el cierre al hacer clic fuera lo hace input.rs (dismiss_app_popups)
    fn grab(&mut self, _s: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}
}

impl Buzz {
    pub fn start_move(&mut self, window: Window, start_data: GrabStartData<Buzz>, serial: Serial) {
        if self.shell.tablet() { return; }
        if Self::is_full(&window) { return; }
        if Self::is_maximized(&window) || crate::state::wdata(&window, |d| d.snapped.is_some()) {
            // al arrastrar una ventana maximizada se restaura bajo el puntero
            self.maximize(&window, false);
            let w = window.geometry().size.w;
            let p = start_data.location.to_i32_round::<i32>();
            self.space.map_element(window.clone(), (p.x - w / 2, p.y + TITLE_H / 2), true);
        }
        let Some(loc) = self.space.element_location(&window) else { return };
        let pointer = self.seat.get_pointer().unwrap();
        pointer.set_grab(self, MoveSurfaceGrab { start_data, window, initial_window_location: loc }, serial, Focus::Clear);
    }

    pub fn start_resize(&mut self, window: Window, start_data: GrabStartData<Buzz>, edges: grab_resize::ResizeEdge, serial: Serial) {
        if self.shell.tablet() { return; }
        let Some(loc) = self.space.element_location(&window) else { return };
        let size = window.geometry().size;
        crate::state::wdata(&window, |d| if d.snapped.take().is_some() { d.restore = None; });
        self.shell.edge_cursor = Some(crate::input::edge_cursor(edges));
        let t = window.toplevel().unwrap();
        t.with_pending_state(|s| { s.states.set(xdg_toplevel::State::Resizing); });
        t.send_pending_configure();
        let grab = ResizeSurfaceGrab::start(start_data, window, edges, Rectangle::new(loc, size));
        let pointer = self.seat.get_pointer().unwrap();
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else { return };
        let Some(w) = self.space.elements().find(|w| w.toplevel().unwrap().wl_surface() == &root) else { return };
        let wg = self.space.element_geometry(w).unwrap();
        // dentro de la zona útil: un menú no debe quedar tapado por la barra de tareas
        let mut target = self.area_of(w);
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= wg.loc;
        popup.with_pending_state(|s| s.geometry = s.positioner.get_unconstrained_geometry(target));
    }
}

fn check_grab(seat: &Seat<Buzz>, surface: &WlSurface, serial: Serial) -> Option<GrabStartData<Buzz>> {
    let pointer = seat.get_pointer()?;
    if !pointer.has_grab(serial) { return None; }
    let start = pointer.grab_start_data()?;
    let (focus, _) = start.focus.as_ref()?;
    if !focus.id().same_client_as(&surface.id()) { return None; }
    Some(start)
}

impl XdgDecorationHandler for Buzz {
    fn new_decoration(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
    }
    fn request_mode(&mut self, t: ToplevelSurface, mode: DecoMode) {
        t.with_pending_state(|s| s.decoration_mode = Some(mode));
        if t.is_initial_configure_sent() { t.send_pending_configure(); }
        self.shell.dirty = true;
    }
    fn unset_mode(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        if t.is_initial_configure_sent() { t.send_pending_configure(); }
    }
}

impl SeatHandler for Buzz {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Buzz> { &mut self.seat_state }
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) { self.cursor_status = image; }
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client.clone());
        set_primary_focus(&self.dh, seat, client);
        self.shell.dirty = true;
    }
}
impl TabletSeatHandler for Buzz {}

impl SelectionHandler for Buzz {
    type SelectionUserData = ();
    /// Una aplicación pasa a ser la dueña del portapapeles
    fn new_selection(&mut self, ty: smithay::wayland::selection::SelectionTarget, source: Option<smithay::wayland::selection::SelectionSource>, _seat: smithay::input::Seat<Self>) {
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard { return; }
        self.clip_text = None; self.clip_png = None;
        let m = source.map(|s| s.mime_types()).unwrap_or_default();
        self.remote_clip_changed(&m);
        // la selección aún no está puesta: se pide en la siguiente vuelta
        if !m.is_empty() { self.handle.insert_idle(move |s| s.clip_capture(m)); }
    }
    /// El portapapeles que ofrece el propio compositor (capturas de pantalla en PNG)
    fn send_selection(&mut self, _ty: smithay::wayland::selection::SelectionTarget, mime_type: String, fd: std::os::fd::OwnedFd, _seat: smithay::input::Seat<Self>, _ud: &()) {
        if let Some(t) = self.clip_text.clone().filter(|_| mime_type != "image/png") {
            std::thread::spawn(move || { use std::io::Write; let _ = std::fs::File::from(fd).write_all(t.as_bytes()); });
            return;
        }
        if mime_type != "image/png" { return; }
        if let Some(d) = self.clip_png.clone() {
            std::thread::spawn(move || { use std::io::Write; let _ = std::fs::File::from(fd).write_all(&d); });
        }
    }
}
impl DataDeviceHandler for Buzz { fn data_device_state(&self) -> &DataDeviceState { &self.data_device_state } }
impl ClientDndGrabHandler for Buzz {
    /// La ventana donde se suelta algo pasa a ser la activa, como en Windows
    fn dropped(&mut self, target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        let Some(mut root) = target.filter(|_| validated) else { return };
        while let Some(p) = get_parent(&root) { root = p; }
        // al terminar el arrastre: ahora el ratón todavía lo tiene cogido
        self.handle.insert_idle(move |s| if let Some(w) = s.window_of(|w| w.toplevel().unwrap().wl_surface() == &root) { s.focus(Some(w)); });
    }
}
impl ServerDndGrabHandler for Buzz {}
impl PrimarySelectionHandler for Buzz { fn primary_selection_state(&self) -> &PrimarySelectionState { &self.primary_selection_state } }
impl OutputHandler for Buzz {}

impl DmabufHandler for Buzz {
    fn dmabuf_state(&mut self) -> &mut DmabufState { &mut self.dmabuf_state }
    fn dmabuf_imported(&mut self, _g: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        let ok = match &mut self.backend {
            Backend::Winit(w) => w.backend.renderer().import_dmabuf(&dmabuf, None).is_ok(),
            Backend::Udev(u) => u.renderer().map(|r| r.import_dmabuf(&dmabuf, None).is_ok()).unwrap_or(false),
            Backend::None => false,
        };
        if ok { let _ = notifier.successful::<Buzz>(); } else { notifier.failed(); }
    }
}

delegate_compositor!(Buzz);
delegate_shm!(Buzz);
delegate_xdg_shell!(Buzz);
delegate_xdg_decoration!(Buzz);
delegate_seat!(Buzz);
delegate_data_device!(Buzz);

impl smithay::wayland::idle_inhibit::IdleInhibitHandler for Buzz {
    fn inhibit(&mut self, surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) { if !self.inhibitors.contains(&surface) { self.inhibitors.push(surface); } }
    fn uninhibit(&mut self, surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface) { self.inhibitors.retain(|s| s != &surface); }
}
smithay::delegate_idle_inhibit!(Buzz);
impl smithay::wayland::xdg_foreign::XdgForeignHandler for Buzz {
    fn xdg_foreign_state(&mut self) -> &mut smithay::wayland::xdg_foreign::XdgForeignState { &mut self.xdg_foreign_state }
}
smithay::delegate_xdg_foreign!(Buzz);
delegate_primary_selection!(Buzz);
delegate_output!(Buzz);
delegate_viewporter!(Buzz);
delegate_cursor_shape!(Buzz);
delegate_dmabuf!(Buzz);
smithay::delegate_relative_pointer!(Buzz);
impl smithay::wayland::pointer_constraints::PointerConstraintsHandler for Buzz {
    fn new_constraint(&mut self, s: &WlSurface, p: &smithay::input::pointer::PointerHandle<Self>) {
        if p.current_focus().as_ref() == Some(s) { let u = self.surface_under(self.pointer_location); self.hold_pointer(u); }
    }
    fn cursor_position_hint(&mut self, _s: &WlSurface, _p: &smithay::input::pointer::PointerHandle<Self>, _at: smithay::utils::Point<f64, smithay::utils::Logical>) {}
}
smithay::delegate_pointer_constraints!(Buzz);

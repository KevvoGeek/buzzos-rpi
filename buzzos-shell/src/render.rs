//! Composición de una salida: cursor, interfaz del shell, ventanas con su barra de título y fondo
use crate::{shell::{titlebar, TITLE_H}, state::{wdata, Buzz}};
use smithay::{
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
            AsRenderElements, Kind,
        },
        ImportAll, ImportMem, Renderer,
    },
    input::pointer::{CursorIcon, CursorImageStatus},
    output::Output,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
    wayland::compositor::with_states,
    input::pointer::CursorImageSurfaceData,
    utils::IsAlive,
};

smithay::backend::renderer::element::render_elements! {
    pub Element<R> where R: ImportAll + ImportMem;
    Surface=WaylandSurfaceRenderElement<R>,
    Memory=MemoryRenderBufferRenderElement<R>,
}

fn mem<R>(r: &mut R, buf: &MemoryRenderBuffer, x: i32, y: i32, scale: f64) -> Option<Element<R>>
where R: Renderer + ImportAll + ImportMem, R::TextureId: Send + Clone + 'static {
    let loc: Point<f64, Physical> = (x as f64 * scale, y as f64 * scale).into();
    MemoryRenderBufferRenderElement::from_buffer(r, loc, buf, None, None, None, Kind::Unspecified).ok().map(Element::Memory)
}

/// Una imagen que ocupa la pantalla entera (ver udev::compose)
pub fn whole<R>(r: &mut R, buf: &MemoryRenderBuffer) -> Option<Element<R>>
where R: Renderer + ImportAll + ImportMem, R::TextureId: Send + Clone + 'static { mem(r, buf, 0, 0, 1.0) }

/// `buf` estirado hasta `size`; si no tiene su forma, recortado por los lados que sobren
fn cover<R>(r: &mut R, buf: &MemoryRenderBuffer, from: (i32, i32), size: Size<i32, Logical>, scale: f64) -> Option<Element<R>>
where R: Renderer + ImportAll + ImportMem, R::TextureId: Send + Clone + 'static {
    let (fw, fh, w, h) = (from.0 as f64, from.1 as f64, size.w.max(1) as f64, size.h.max(1) as f64);
    let k = (fw / w).min(fh / h);
    let src = Rectangle::new(((fw - w * k) / 2.0, (fh - h * k) / 2.0).into(), (w * k, h * k).into());
    let at: Point<f64, Physical> = (0.0, 0.0).into();
    let _ = scale;
    MemoryRenderBufferRenderElement::from_buffer(r, at, buf, None, Some(src), Some(size), Kind::Unspecified).ok().map(Element::Memory)
}

impl Buzz {
    /// Elementos de delante hacia atrás
    pub fn elements<R>(&mut self, r: &mut R, output: &Output, draw_cursor: bool) -> Vec<Element<R>>
    where R: Renderer + ImportAll + ImportMem, R::TextureId: Send + Clone + 'static {
        let scale = output.current_scale().fractional_scale();
        let geo = self.space.output_geometry(output).unwrap_or(Rectangle::from_size(self.output_size().into()));
        let o = geo.loc;
        let first = self.is_primary(output);
        // la interfaz se actualiza una vez por fotograma: al dibujar la principal
        if first { self.tick(); }
        if !first && self.shell.blank { return vec![]; }
        let mut out: Vec<Element<R>> = vec![];
        // en la tele se maneja todo con el mando: el puntero solo se dibuja si hay un ratón conectado
        if draw_cursor && (!self.shell.tv || !self.shell.mice.is_empty()) { self.cursor_elements(r, o, scale, &mut out); }
        if self.shell.night {
            if let Some(l) = &self.shell.night_layer { if let Some(e) = cover(r, &l.buf, self.shell.size, geo.size, scale) { out.push(e); } }
        }
        // con una ventana en pantalla completa la barra queda detrás, salvo que haya un menú abierto
        let hidden = self.shell.bar_hidden() && self.shell.snip.is_none() && self.shell.pops.is_empty();
        if !hidden {
            for l in &self.shell.layers {
                if let Some(e) = mem(r, &l.buf, l.x - o.x, l.y - o.y, scale) { out.push(e); }
            }
        }
        // ventanas de arriba a abajo
        let focused = self.focused();
        let tablet = self.shell.tablet();
        // bloqueado: no se pinta ninguna ventana
        let ws: Vec<_> = if self.shell.greeter.is_some() { vec![] } else { self.space.elements().rev().cloned().collect() };
        for w in ws {
            let Some(loc) = self.space.element_location(&w) else { continue };
            let loc = loc - o;
            let render_loc = (loc - w.geometry().loc).to_physical_precise_round(Scale::from(scale));
            out.extend(w.render_elements::<WaylandSurfaceRenderElement<R>>(r, render_loc, Scale::from(scale), 1.0).into_iter().map(Element::Surface));
            if !tablet && self.has_deco(&w) {
                let geo = w.geometry();
                let (title, app_id) = crate::state::title_of(&w);
                let key = (title.clone(), geo.size.w, Some(&w) == focused.as_ref(), wdata(&w, |d| d.deco_hover));
                let cached = wdata(&w, |d| d.deco.as_ref().filter(|(k, _)| *k == key).map(|(_, b)| b.clone()));
                let buf = cached.unwrap_or_else(|| {
                    let icon = self.shell.title_icon(&app_id, &title);
                    let b = titlebar(&mut self.shell.fonts, icon.as_ref(), &title, geo.size.w, key.2, key.3);
                    wdata(&w, |d| d.deco = Some((key.clone(), b.clone())));
                    b
                });
                if let Some(e) = mem(r, &buf, loc.x, loc.y - TITLE_H, scale) { out.push(e); }
            }
        }
        if self.shell.greeter.is_none() && !self.shell.blank {
            for (b, x, y) in self.shell.desk_layers() { if let Some(e) = mem(r, b, x - o.x, y - o.y, scale) { out.push(e); } }
        }
        if let Some(wp) = &self.shell.wallpaper {
            if let Some(e) = cover(r, &wp.buf, self.shell.size, geo.size, scale) { out.push(e); }
        }
        out
    }

    fn cursor_elements<R>(&mut self, r: &mut R, o: Point<i32, Logical>, scale: f64, out: &mut Vec<Element<R>>)
    where R: Renderer + ImportAll + ImportMem, R::TextureId: Send + Clone + 'static {
        let p = self.pointer_location - o.to_f64();
        match &self.cursor_status {
            CursorImageStatus::Hidden if self.shell.edge_cursor.is_none() => {}
            CursorImageStatus::Surface(s) if s.alive() && self.shell.edge_cursor.is_none() => {
                let hot = with_states(s, |st| st.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot)).unwrap_or_default();
                let loc = (p - hot.to_f64()).to_physical(scale).to_i32_round();
                out.extend(render_elements_from_surface_tree(r, s, loc, scale, 1.0, Kind::Cursor));
            }
            st => {
                let name = self.shell.edge_cursor.unwrap_or(match st {
                    CursorImageStatus::Named(i) => match i {
                        CursorIcon::Text | CursorIcon::VerticalText => "text",
                        CursorIcon::Pointer | CursorIcon::Grab | CursorIcon::Grabbing => "pointer",
                        CursorIcon::EwResize | CursorIcon::EResize | CursorIcon::WResize | CursorIcon::ColResize => "ew",
                        CursorIcon::NsResize | CursorIcon::NResize | CursorIcon::SResize | CursorIcon::RowResize => "ns",
                        CursorIcon::NwseResize | CursorIcon::NwResize | CursorIcon::SeResize => "nwse",
                        CursorIcon::NeswResize | CursorIcon::NeResize | CursorIcon::SwResize => "nesw",
                        _ => "default",
                    },
                    _ => "default",
                });
                let (buf, hot) = self.shell.cursors[name].clone();
                if let Some(e) = mem(r, &buf, p.x as i32 - hot.0, p.y as i32 - hot.1, scale) { out.push(e); }
            }
        }
    }

    /// Inactividad, barra, menús y memoria de ventanas
    fn tick(&mut self) {
        let size = self.output_size();
        // inactividad: apagar la pantalla y suspender (salvo que algo lo impida, p. ej. un vídeo)
        {
            use smithay::utils::IsAlive;
            self.inhibitors.retain(|s| s.alive());
            if !self.inhibitors.is_empty() { self.last_input = std::time::Instant::now(); }
            let idle = self.last_input.elapsed().as_secs();
            if self.shell.screen_off > 0 && idle >= self.shell.screen_off && !self.shell.blank && self.shell.snip.is_none() {
                self.shell.blank = true; self.shell.close_popups(); self.shell.dirty = true;
            }
            if self.shell.sleep_after > 0 && idle >= self.shell.sleep_after && !self.slept && self.playing.is_none_or(|t| t.elapsed().as_secs() > 60) && self.shell.greeter.as_ref().is_none_or(|g| g.ask.is_some()) {
                self.slept = true;
                self.lock();
                crate::shell::spawn("bpower suspend");
            }
        }
        self.refresh_full();
        let wins = self.window_infos();
        self.win_tick();
        self.shell.update(wins, size);
        if std::mem::take(&mut self.shell.just_unlocked) { self.focus_top(); }
    }

    /// Avisa a los clientes de que se pintó un fotograma
    pub fn frame_done(&mut self, output: &Output) {
        let t = self.start.elapsed();
        // cada ventana, al ritmo de una sola pantalla
        for w in self.space.elements().filter(|w| self.drives(output, w)) {
            w.send_frame(output, t, Some(std::time::Duration::ZERO), |_, _| Some(output.clone()));
        }
        self.space.refresh();
        self.popups.cleanup();
        let _ = self.dh.flush_clients();
    }
}

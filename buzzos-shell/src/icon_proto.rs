//! xdg-toplevel-icon: los programas (Wine, Brave) mandan el icono de su ventana.
//! Propio en vez del de Smithay 0.7.1: aquel desconecta al programa si destruye el icono y su imagen seguidos, como hace Brave.
//! Aquí la imagen se copia al asignarla y después da igual lo que haga el programa con ella.
use crate::state::{wdata, Buzz};
use smithay::{
    reexports::{
        wayland_protocols::xdg::toplevel_icon::v1::server::{xdg_toplevel_icon_manager_v1::{self, XdgToplevelIconManagerV1 as Manager}, xdg_toplevel_icon_v1::{self, XdgToplevelIconV1 as Icon}},
        wayland_server::{protocol::wl_buffer::WlBuffer, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource},
    },
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::sync::Mutex;

/// Imágenes que ha mandado el programa para un icono, con su escala
#[derive(Default)]
pub struct Images(Mutex<Vec<(WlBuffer, i32)>>);

pub fn init(dh: &DisplayHandle) { dh.create_global::<Buzz, Manager, _>(1, ()); }

impl GlobalDispatch<Manager, ()> for Buzz {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<Manager>, _: &(), init: &mut DataInit<'_, Self>) {
        let m = init.init(r, ());
        for s in [32, 48, 64] { m.icon_size(s); }
        m.done();
    }
}
impl Dispatch<Manager, ()> for Buzz {
    fn request(st: &mut Self, _: &Client, _: &Manager, r: xdg_toplevel_icon_manager_v1::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match r {
            xdg_toplevel_icon_manager_v1::Request::CreateIcon { id } => { init.init(id, Images::default()); }
            xdg_toplevel_icon_manager_v1::Request::SetIcon { toplevel, icon: Some(icon) } => {
                let Some(t) = st.xdg_shell_state.get_toplevel(&toplevel) else { return };
                let id = with_states(t.wl_surface(), |s| s.data_map.get::<XdgToplevelSurfaceData>().and_then(|d| d.lock().unwrap().app_id.clone()));
                let Some(id) = id.filter(|i| !i.is_empty()) else { return };
                let Some(pm) = icon.data::<Images>().and_then(|d| crate::winapps::best_icon(&d.0.lock().unwrap())) else { return };
                if st.shell.win_icons.len() > 200 { st.shell.win_icons.clear(); }
                st.shell.win_icons.insert(id, pm);
                for w in st.space.elements() { wdata(w, |d| d.deco = None); }
                st.shell.dirty = true;
            }
            _ => {}
        }
    }
}
impl Dispatch<Icon, Images> for Buzz {
    fn request(_: &mut Self, _: &Client, _: &Icon, r: xdg_toplevel_icon_v1::Request, d: &Images, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        if let xdg_toplevel_icon_v1::Request::AddBuffer { buffer, scale } = r {
            let mut v = d.0.lock().unwrap();
            if v.len() < 32 { v.push((buffer, scale)); }
        }
    }
}

//! Backend en ventana (para probar dentro de otro escritorio Wayland/X11)
use crate::state::{Backend, Buzz};
use std::time::Duration;
use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer, ImportDma},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::{timer::{TimeoutAction, Timer}, EventLoop},
    utils::Transform,
};

pub struct WinitData { pub backend: WinitGraphicsBackend<GlesRenderer>, pub damage: OutputDamageTracker, probe: OutputDamageTracker, pub output: Output, timer: bool }

pub fn init(event_loop: &mut EventLoop<'static, Buzz>, st: &mut Buzz) -> Result<(), Box<dyn std::error::Error>> {
    let (w, h) = std::env::var("BUZZ_SHELL_SIZE").ok().and_then(|s| { let (a, b) = s.split_once('x')?; Some((a.parse().ok()?, b.parse().ok()?)) }).unwrap_or((1280.0, 800.0));
    let attrs = smithay::reexports::winit::window::Window::default_attributes()
        .with_title("BuzzOS").with_inner_size(smithay::reexports::winit::dpi::LogicalSize::new(w, h))
        .with_fullscreen(std::env::var("BUZZ_SHELL_SIZE").is_ok_and(|s| s == "full").then_some(smithay::reexports::winit::window::Fullscreen::Borderless(None)));
    let (mut backend, winit) = winit::init_from_attributes::<GlesRenderer>(attrs)?;
    let mode = Mode { size: backend.window_size(), refresh: 60_000 };
    let output = Output::new("winit".into(), PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "BuzzOS".into(), model: "Ventana".into() });
    let _g = output.create_global::<Buzz>(&st.dh);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);
    st.space.map_output(&output, (0, 0));
    let formats = backend.renderer().dmabuf_formats();
    st.dmabuf_global = Some(st.dmabuf_state.create_global::<Buzz>(&st.dh, formats));
    let damage = OutputDamageTracker::from_output(&output);
    let probe = OutputDamageTracker::from_output(&output);
    st.backend = Backend::Winit(WinitData { backend, damage, probe, output, timer: false });

    event_loop.handle().insert_source(winit, |event, _, st| match event {
        WinitEvent::Resized { size, .. } => {
            if let Backend::Winit(w) = &mut st.backend {
                w.output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
            }
            st.shell.dirty = true;
            st.relayout();
        }
        WinitEvent::Input(ev) => st.process_input(ev),
        WinitEvent::Redraw => redraw(st),
        WinitEvent::CloseRequested => st.signal.stop(),
        _ => {}
    })?;
    Ok(())
}

fn redraw(st: &mut Buzz) {
    let Backend::Winit(mut w) = std::mem::replace(&mut st.backend, Backend::None) else { return };
    let output = w.output.clone();
    {
        let age = w.backend.buffer_age().unwrap_or(0);
        let damage = {
            let (renderer, mut fb) = w.backend.bind().unwrap();
            let elements = st.elements(renderer, &output, false);
            // si nada cambió desde el último fotograma no se pinta (el búfer de la ventana
            // suele tener edad 0 y obligaría a repintar todo con cada fotograma)
            let dmg = w.probe.damage_output(1, &elements).ok().and_then(|(d, _)| d.cloned());
            let changed = dmg.is_some_and(|d| !d.is_empty());
            if !changed { None } else {
            w.damage.render_output(renderer, &mut fb, age, &elements, [0.08, 0.08, 0.1, 1.0]).ok().and_then(|r| r.damage.cloned())
            }
        };
        // sin daño no hace falta intercambiar búferes
        if let Some(d) = damage.filter(|d| !d.is_empty()) { let _ = w.backend.submit(Some(&d)); }
    }
    st.frame_done(&output);
    // siguiente fotograma a ~60 Hz (sin esto el bucle gira sin pausa cuando no hay daño)
    let arm = !w.timer;
    w.timer = true;
    st.backend = Backend::Winit(w);
    if arm {
        let _ = st.handle.insert_source(Timer::from_duration(Duration::from_millis(16)), |_, _, st| {
            if let Backend::Winit(w) = &mut st.backend { w.timer = false; w.backend.window().request_redraw(); }
            TimeoutAction::Drop
        });
    }
}

/// Captura de pantalla (ver snip.rs)
pub fn capture(st: &mut Buzz) -> Option<tiny_skia::Pixmap> {
    let Backend::Winit(mut w) = std::mem::replace(&mut st.backend, Backend::None) else { return None };
    let o = w.output.clone();
    let res = crate::snip::capture_frame(st, w.backend.renderer(), &o);
    st.backend = Backend::Winit(w);
    st.shell.dirty = true;
    res
}

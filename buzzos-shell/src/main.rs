//! buzz-shell — escritorio de BuzzOS: compositor Wayland con barra superior, dock, lanzador y
//! ajustes rápidos, al estilo de Maui Shell, escrito en Rust sobre Smithay.
mod clip;
mod admin;
mod draw;
mod grab_move;
mod grab_resize;
mod handlers;
mod icons;
mod notify;
mod input;
mod rec;
mod remote;
mod render;
mod shell;
mod snip;
mod sound;
mod userdirs;
#[path = "../../buzzos-gui/src/drives.rs"]
mod drives;
mod tray;
mod volume;
mod state;
mod icon_proto;
mod screens;
mod udev;
mod winit;
mod winapps;
mod winmem;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

const HELP: &str = "uso: buzz-shell [--winit | --drm] [-c ORDEN]...
  --winit     en una ventana dentro de otro escritorio (para pruebas)
  --drm       directamente sobre la tarjeta gráfica (por defecto en una consola)
  -c ORDEN    lanza ORDEN al arrancar (se puede repetir)
  --greeter   pantalla de bienvenida e inicio de sesión (la lanza buzz-dm)
Atajos: Super lanzador · Super+Intro terminal · Super+Q / Alt+F4 cerrar · Alt+Tab cambiar
        Super+↑/↓ maximizar/minimizar · Super+arrastrar mover · Ctrl+Alt+Retroceso salir";

fn main() {
    if std::env::var("RUST_LOG").is_err() { std::env::set_var("RUST_LOG", "info,smithay=warn"); }
    // los registros van a stderr: en modo --greeter la salida estándar es el canal con buzz-dm
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    // buzz-shell --render-wallpaper ESTILO SALIDA.png [ANCHO ALTO] [COLOR]: vista previa del fondo (la usa Ajustes)
    let av: Vec<String> = std::env::args().collect();
    if av.get(1).map(String::as_str) == Some("--render-wallpaper") && av.len() >= 4 {
        let w = av.get(4).and_then(|v| v.parse().ok()).unwrap_or(1920);
        let h = av.get(5).and_then(|v| v.parse().ok()).unwrap_or(1080);
        if let Some(c) = av.get(6).and_then(|c| draw::parse_hex(c)) { draw::set_accent(c); }
        let pm = draw::wallpaper(w, h, &av[2]);
        if let Err(e) = pm.save_png(&av[3]) { eprintln!("{e}"); std::process::exit(1); }
        return;
    }
    let mut args = std::env::args().skip(1);
    let mut backend = if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() { "winit" } else { "drm" };
    let mut autostart = vec![];
    let mut greeter = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--winit" => backend = "winit",
            "--drm" => backend = "drm",
            "--greeter" => greeter = true,
            "-c" | "--command" => autostart.extend(args.next()),
            "-h" | "--help" => { println!("{HELP}"); return; }
            o => { eprintln!("opción desconocida: {o}\n{HELP}"); std::process::exit(2); }
        }
    }
    let mut event_loop: EventLoop<state::Buzz> = EventLoop::try_new().expect("event loop");
    let display: Display<state::Buzz> = Display::new().expect("display");
    let mut st = state::Buzz::new(display, event_loop.handle(), event_loop.get_signal());
    if greeter { st.shell.greeter = Some(shell::Greeter::new()); }
    let r = if backend == "winit" { winit::init(&mut event_loop, &mut st) } else { udev::init(&mut event_loop, &mut st) };
    if let Err(e) = r { eprintln!("buzz-shell: {e}"); std::process::exit(1); }
    // los programas lanzados desde el shell se conectan a él
    std::env::set_var("WAYLAND_DISPLAY", &st.socket_name);
    std::env::remove_var("DISPLAY");
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    std::env::set_var("XDG_CURRENT_DESKTOP", "BuzzOS");
    // las apps con wgpu (ArtCraft…) siguen con OpenGL aunque haya Vulkan: en Intel Haswell y Broadwell está incompleto
    if std::env::var_os("WGPU_BACKEND").is_none() { std::env::set_var("WGPU_BACKEND", "gl"); }
    tracing::info!("escuchando en {:?} ({backend})", st.socket_name);
    if !greeter { userdirs::ensure(); sound::ensure(); volume::start(); tray::start(); notify::start(); snip::listen(&event_loop.handle()); }
    for c in autostart { shell::spawn(&c); }
    event_loop.run(None, &mut st, |_| {}).expect("event loop");
}

/// Tamaño legible (lo usa drives.rs, compartido con el Explorador)
pub fn human(n: u64) -> String {
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 4 { v /= 1024.0; i += 1; }
    format!("{v:.1} {}", ["B", "KiB", "MiB", "GiB", "TiB"][i])
}

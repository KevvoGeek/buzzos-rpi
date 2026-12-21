//! Discos y móviles abiertos, para el icono de expulsar de la barra. Se miran en un hilo propio: el compositor nunca espera.
use crate::{drives::{self, Drive}, notify::{post, Click}};
use std::{sync::Mutex, time::Duration};

static NOW: Mutex<Vec<Drive>> = Mutex::new(vec![]);
/// todo lo conectado, para avisar de lo nuevo (None: primera pasada)
static SEEN: Mutex<Option<Vec<String>>> = Mutex::new(None);

pub fn get() -> Vec<Drive> { NOW.lock().unwrap().clone() }
fn refresh() {
    let v = drives::list();
    let mut seen = SEEN.lock().unwrap();
    if let Some(old) = seen.as_ref() {
        for d in v.iter().filter(|d| !old.contains(&d.id)) {
            let (t, b) = if d.phone { ("Móvil conectado", "En el móvil elige «Transferencia de archivos» y haz clic aquí para abrirlo.") } else { ("Disco conectado", "Haz clic para ver lo que contiene.") };
            post("Dispositivos", if d.phone { "phone" } else { "drive-removable-media-usb" }, format!("{t}: {}", d.name), b, Click::Run(format!("buzz-files --drive '{}'", d.id)), false);
        }
    }
    *seen = Some(v.iter().map(|d| d.id.clone()).collect());
    drop(seen);
    *NOW.lock().unwrap() = v.into_iter().filter(|d| d.at.is_some()).collect();
}

pub fn start() { std::thread::spawn(|| loop { refresh(); std::thread::sleep(Duration::from_secs(2)); }); }

pub fn eject(id: String) {
    let Some(d) = get().into_iter().find(|d| d.id == id) else { return };
    std::thread::spawn(move || {
        let r = drives::eject(&d);
        refresh();
        match r {
            Ok(()) => post("Dispositivos", "media-eject", "Es seguro quitarlo", format!("Ya puedes desconectar «{}».", d.name), Click::App, false),
            Err(e) => post("Dispositivos", "dialog-warning", format!("No se pudo expulsar «{}»", d.name), e, Click::App, true),
        }
    });
}

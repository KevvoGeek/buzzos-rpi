//! notify-send — envía una notificación desde la terminal o un script (mismas opciones básicas que el de libnotify).
use std::collections::HashMap;
use zbus::zvariant::Value;

fn main() {
    let (mut app, mut icon, mut urg, mut ms, mut rep, mut text, mut show) = ("Terminal".to_string(), String::new(), 1u8, -1i32, 0u32, vec![], false);
    let mut it = std::env::args().skip(1);
    let bad = |m: &str| -> ! { eprintln!("notify-send: {m}"); std::process::exit(2) };
    while let Some(a) = it.next() {
        let (k, inline) = match a.split_once('=') { Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())), _ => (a.clone(), None) };
        let mut val = || inline.clone().or_else(|| it.next()).unwrap_or_else(|| bad("falta un valor"));
        match k.as_str() {
            "-h" | "--help" => { println!("uso: notify-send [-a APP] [-i ICONO] [-u low|normal|critical] [-t MILISEGUNDOS] [-r ID] [-p] TÍTULO [TEXTO]"); return; }
            "-a" | "--app-name" => app = val(),
            "-i" | "--icon" => icon = val(),
            "-u" | "--urgency" => urg = match val().as_str() { "low" => 0, "normal" => 1, "critical" => 2, _ => bad("urgencia: low, normal o critical") },
            "-t" | "--expire-time" => ms = val().parse().unwrap_or_else(|_| bad("tiempo no válido")),
            "-r" | "--replace-id" => rep = val().parse().unwrap_or_else(|_| bad("id no válido")),
            "-p" | "--print-id" => show = true,
            "--" => { text.extend(it.by_ref()); }
            o if o.starts_with('-') && o.len() > 1 => bad(&format!("opción desconocida: {o}")),
            _ => text.push(a),
        }
    }
    if text.is_empty() || text.len() > 2 { bad("uso: notify-send [opciones] TÍTULO [TEXTO]"); }
    let hints: HashMap<&str, Value> = HashMap::from([("urgency", Value::U8(urg))]);
    let body = text.get(1).cloned().unwrap_or_default();
    let r = zbus::blocking::Connection::session().and_then(|c| c.call_method(Some("org.freedesktop.Notifications"), "/org/freedesktop/Notifications", Some("org.freedesktop.Notifications"), "Notify",
        &(app, rep, icon, &text[0], body, Vec::<&str>::new(), hints, ms))).and_then(|m| m.body().deserialize::<u32>());
    match r { Ok(id) => if show { println!("{id}") }, Err(e) => { eprintln!("notify-send: {e}"); std::process::exit(1) } }
}

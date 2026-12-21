//! Solo para pruebas: crea una cuenta en un servidor de pruebas y guarda la sesión como la deja el instalador.
//! cargo run --example sesion-prueba -- URL CORREO CONTRASEÑA EQUIPO ARCHIVO
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [url, mail, pw, dev, out] = &a[..] else { eprintln!("uso: URL CORREO CONTRASEÑA EQUIPO ARCHIVO"); std::process::exit(2) };
    let (s, _) = buzzster::account::Session::register(url, mail, "Prueba", pw, dev).expect("registro");
    s.save_to(std::path::Path::new(out)).expect("guardar");
    println!("sesión de {} guardada", s.email);
}

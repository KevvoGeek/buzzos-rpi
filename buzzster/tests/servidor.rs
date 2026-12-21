//! Contra el servidor de verdad (BUZZSTER_BIN = su ejecutable)
use buzzster::{Error, Session, Store};
use serde::{Deserialize, Serialize};
use std::{process::{Child, Command}, time::Duration};

struct Srv(Child, String, std::path::PathBuf, String);
impl Drop for Srv { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); let _ = std::fs::remove_dir_all(&self.2); } }
fn start() -> Option<Srv> {
    let b = std::env::var("BUZZSTER_BIN").ok()?; let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let d = std::env::temp_dir().join(format!("bzt-{port}")); std::fs::create_dir_all(&d).unwrap();
    let name = format!("c{}", buzzster::crypto::new_id()); let c = Command::new(b).env("BUZZSTER_TEST_NAME", &name).args(["-listen", &format!("127.0.0.1:{port}")]).spawn().unwrap();
    for _ in 0..200 { if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() { break; } std::thread::sleep(Duration::from_millis(50)); }
    Some(Srv(c, format!("http://127.0.0.1:{port}"), d, name))
}
#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
struct Nota { t: String }
fn n(t: &str) -> Nota { Nota { t: t.into() } }
fn all(s: &Store) -> Vec<String> { let mut v: Vec<String> = s.list::<Nota>().unwrap().into_iter().map(|n| n.1.t).collect(); v.sort(); v }

#[test]
fn todo() {
    let Some(srv) = start() else { eprintln!("sin BUZZSTER_BIN: se salta"); return }; let u = &srv.1;
    let (a, code) = Session::register(u, " Ana@Ejemplo.org ", "Ana", "caballo correcto", "pc").unwrap();
    assert!(matches!(Session::register(u, "ana@ejemplo.org", "Ana", "caballo correcto", "pc"), Err(Error::Server(c, _)) if c == "taken"));
    assert!(matches!(Session::login(u, "ana@ejemplo.org", "otra cosa larga", "x"), Err(Error::Server(c, _)) if c == "login"));
    let b = Session::login(u, "ANA@ejemplo.org", "caballo correcto", "portátil").unwrap(); assert_eq!(a.key("x").0, b.key("x").0); assert_eq!(b.devices().unwrap().len(), 2);

    // dos equipos con las mismas notas
    let (sa, sb) = (Store::at("notas", srv.2.join("a")), Store::at("notas", srv.2.join("b")));
    let id = sa.add(&n("antes de tener cuenta")).unwrap(); sa.sync(&a).unwrap(); assert!(sb.sync(&b).unwrap()); assert_eq!(all(&sb), ["antes de tener cuenta"]);
    // los dos cambian lo mismo sin conexión: queda lo último en ambos
    sa.put(&id, &n("de a")).unwrap(); std::thread::sleep(Duration::from_millis(5)); sb.put(&id, &n("de b")).unwrap(); sb.sync(&b).unwrap(); sa.sync(&a).unwrap(); sb.sync(&b).unwrap(); assert_eq!(all(&sa), ["de b"]); assert_eq!(all(&sb), ["de b"]);
    sb.put(&id, &n("viejo")).unwrap(); std::thread::sleep(Duration::from_millis(5)); sa.put(&id, &n("nuevo")).unwrap(); sb.sync(&b).unwrap(); sa.sync(&a).unwrap(); sb.sync(&b).unwrap(); assert_eq!(all(&sa), ["nuevo"]); assert_eq!(all(&sb), ["nuevo"]);
    // borrar en uno y editar después en el otro: lo editado se conserva
    sa.remove(&id).unwrap(); std::thread::sleep(Duration::from_millis(5)); sb.put(&id, &n("sigue")).unwrap(); sa.sync(&a).unwrap(); sb.sync(&b).unwrap(); sa.sync(&a).unwrap(); assert_eq!(all(&sa), ["sigue"]); assert_eq!(all(&sb), ["sigue"]);
    sa.remove(&id).unwrap(); sa.sync(&a).unwrap(); sb.sync(&b).unwrap(); assert!(all(&sa).is_empty() && all(&sb).is_empty());
    for i in 0..520 { sa.put(&format!("{i:032x}"), &n(&format!("{i:04}"))).unwrap(); } sa.sync(&a).unwrap(); sb.sync(&b).unwrap(); assert_eq!(all(&sa), all(&sb)); assert_eq!(all(&sb).len(), 520);
    assert!(!sb.sync(&b).unwrap());
    // en el servidor no hay nada legible
    let db = String::from_utf8(Command::new("bash").args(["/root/lfs/logs/backend.sh", "dump", &srv.3]).output().unwrap().stdout).unwrap(); let has = |t: &[u8]| db.contains(std::str::from_utf8(t).unwrap()) || db.contains(&t.iter().map(|b| format!("{b:02x}")).collect::<String>());
    assert!(has(b"ana@ejemplo.org")); for t in ["antes de tener", "caballo", &code[..9], "sigue"] { assert!(!has(t.as_bytes()), "legible: {t}"); }

    // archivos
    let k = a.key("blob"); let (bid, data) = ("ab".repeat(16), vec![7u8; 3 << 20]); a.blob_put(&bid, &k.seal(&bid, &data)).unwrap(); a.blob_put(&bid, &k.seal(&bid, &data)).unwrap(); assert_eq!(b.key("blob").open(&bid, &b.blob_get(&bid).unwrap()).unwrap(), data);
    assert!(b.me().unwrap().used > 3 << 20); a.blob_del(&bid).unwrap(); assert!(matches!(a.blob_get(&bid), Err(Error::Server(c, _)) if c == "none"));

    // cambiar la contraseña conserva los datos y cierra las demás sesiones
    assert!(a.change_password("mal mal mal mal", "nueva clave larga").is_err()); a.change_password("caballo correcto", "nueva clave larga").unwrap(); assert!(b.me().unwrap_err().expired());
    let c = Session::login(u, "ana@ejemplo.org", "nueva clave larga", "c").unwrap(); assert_eq!(c.key("x").0, a.key("x").0);
    // y el código de recuperación sigue valiendo
    assert!(Session::recover(u, "ana@ejemplo.org", &buzzster::crypto::recovery_code(), "tercera clave larga", "d").is_err()); let d = Session::recover(u, "ana@ejemplo.org", &code.to_lowercase(), "tercera clave larga", "d").unwrap(); assert_eq!(d.key("x").0, a.key("x").0); assert!(c.me().unwrap_err().expired());
    // otra cuenta en el mismo equipo no se mezcla con la anterior
    let (z, _) = Session::register(u, "zoe@ejemplo.org", "Zoe", "caballo correcto", "pc").unwrap(); sa.sync(&z).unwrap(); assert!(all(&sa).is_empty());
    d.delete_account("tercera clave larga").unwrap(); assert!(matches!(Session::login(u, "ana@ejemplo.org", "tercera clave larga", "c"), Err(Error::Server(..))));
    assert!(matches!(Session::login("http://127.0.0.1:1", "a@a.org", "x", "y"), Err(Error::Offline(_)))); assert!(Session::login("http://ejemplo.org", "a@a.org", "x", "y").is_err());
}

#[test]
fn carpeta() {
    use buzzster::cloud::{self, Done, Folder}; use std::{fs, path::Path};
    let Some(srv) = start() else { return }; let u = &srv.1; let h = srv.2.join("casa"); std::env::set_var("HOME", &h);
    let (a, _) = Session::register(u, "ana@ejemplo.org", "Ana", "caballo correcto", "pc").unwrap(); let b = Session::login(u, "ana@ejemplo.org", "caballo correcto", "portátil").unwrap();
    let (ra, rb) = (srv.2.join("ra"), srv.2.join("rb")); let (ia, ib) = (srv.2.join("ia"), srv.2.join("ib"));
    let go = |s: &Session, r: &Path, i: &Path| -> Done { Folder::open(s, "archivos", r.into(), i.into(), false).unwrap().sync().unwrap() };
    // «hace tiempo»: lo recién escrito se deja reposar
    let put = |p: &Path, t: &[u8], ago: u64| { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, t).unwrap(); fs::File::open(p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(ago)).unwrap(); };
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    put(&ra.join("uno.txt"), b"uno", 50); put(&ra.join("fotos/año 1/ñ.bin"), &big, 50); put(&ra.join("vacio"), b"", 50);
    assert_eq!(go(&a, &ra, &ia).up, 3); assert_eq!(go(&b, &rb, &ib).down, 3); assert!(fs::read(rb.join("fotos/año 1/ñ.bin")).unwrap() == big); assert_eq!(go(&a, &ra, &ia), Done::default()); assert_eq!(go(&b, &rb, &ib), Done::default());
    // cambio en uno
    put(&rb.join("uno.txt"), b"dos", 40); assert_eq!(go(&b, &rb, &ib).up, 1); assert_eq!(go(&a, &ra, &ia).down, 1); assert_eq!(fs::read(ra.join("uno.txt")).unwrap(), b"dos");
    // cambio en los dos: no se pierde ninguno
    put(&ra.join("uno.txt"), b"de a", 30); put(&rb.join("uno.txt"), b"de b", 30); go(&a, &ra, &ia); let d = go(&b, &rb, &ib); assert_eq!(d.clash.len(), 1); assert_eq!(fs::read(rb.join("uno.txt")).unwrap(), b"de a"); assert_eq!(fs::read(rb.join(&d.clash[0])).unwrap(), b"de b");
    go(&b, &rb, &ib); go(&a, &ra, &ia); assert_eq!(fs::read(ra.join(&d.clash[0])).unwrap(), b"de b");
    // los dos crean el mismo nombre sin haberse visto
    put(&ra.join("nuevo"), b"aa", 30); put(&rb.join("nuevo"), b"bb", 30); go(&a, &ra, &ia); assert_eq!(go(&b, &rb, &ib).clash.len(), 1); assert_eq!(fs::read(rb.join("nuevo")).unwrap(), b"aa");
    // borrar: en el otro va a la papelera, y volver a crearlo funciona
    fs::remove_dir_all(ra.join("fotos")).unwrap(); assert_eq!(go(&a, &ra, &ia).gone, 1); assert_eq!(go(&b, &rb, &ib).gone, 1); assert!(!rb.join("fotos").exists()); assert!(h.join(".local/share/Trash/files/ñ.bin").exists());
    assert_eq!(Folder::open(&a, "archivos", ra.clone(), ia.clone(), false).unwrap().restore("fotos", true, &srv.2.join("rec")).unwrap(), 1); assert!(fs::read(srv.2.join("rec/fotos/año 1/ñ.bin")).unwrap() == big);
    put(&ra.join("fotos/año 1/ñ.bin"), b"otra", 20); go(&a, &ra, &ia); go(&b, &rb, &ib); assert_eq!(fs::read(rb.join("fotos/año 1/ñ.bin")).unwrap(), b"otra");
    // borrado en uno y editado en el otro: se conserva lo editado
    fs::remove_file(ra.join("vacio")).unwrap(); put(&rb.join("vacio"), b"ya no", 10); go(&a, &ra, &ia); go(&b, &rb, &ib); go(&a, &ra, &ia); assert_eq!(fs::read(ra.join("vacio")).unwrap(), b"ya no");
    // desaparece la carpeta entera (disco sin montar): no se borra nada
    fs::rename(&ra, srv.2.join("fuera")).unwrap(); assert!(Folder::open(&a, "archivos", ra.clone(), ia.clone(), false).unwrap().sync().is_err()); fs::create_dir(&ra).unwrap(); assert!(Folder::open(&a, "archivos", ra.clone(), ia.clone(), false).unwrap().sync().is_err()); assert_eq!(go(&b, &rb, &ib), Done::default());
    // copias: versión anterior, borrado y recuperación
    put(&h.join("Documentos/t.txt"), b"v1", 60); let cp = |d: &[&str]| Folder::backup(&a, h.clone()).unwrap().back_up(&d.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    assert_eq!(cp(&["Documentos"]).up, 1); assert_eq!(cp(&["Documentos"]), Done::default()); put(&h.join("Documentos/t.txt"), b"v2", 50); assert_eq!(cp(&["Documentos"]).up, 1); assert_eq!(cp(&["NoEsta"]).failed.len(), 1);
    { let f = Folder::backup(&a, h.clone()).unwrap(); let f = f.files().next().unwrap(); assert_eq!(f.old.as_ref().unwrap().size, 2); assert!(f.trash.is_none()); }
    fs::remove_file(h.join("Documentos/t.txt")).unwrap(); assert_eq!(cp(&["Documentos"]).gone, 1); let r = srv.2.join("rec2"); fs::create_dir(&r).unwrap(); assert_eq!(Folder::backup(&b, h.clone()).unwrap().restore("", true, &r).unwrap(), 1); assert_eq!(fs::read(r.join("Documentos/t.txt")).unwrap(), b"v2");
    // envíos
    put(&srv.2.join("regalo.bin"), &big[..9_000_000], 5); cloud::send(&a, &b.device, &srv.2.join("regalo.bin")).unwrap(); assert!(cloud::receive(&a, &r).unwrap().is_empty()); let g = cloud::receive(&b, &r).unwrap(); assert_eq!(g.len(), 1); assert!(fs::read(&g[0].1).unwrap() == big[..9_000_000]); assert!(cloud::receive(&b, &r).unwrap().is_empty());
    // no quedan trozos sueltos
    let mut c = Folder::open(&a, "archivos", srv.2.join("fuera"), srv.2.join("ix3"), false).unwrap(); c.pull().unwrap(); let mut k = Folder::backup(&a, h.clone()).unwrap(); k.pull().unwrap();
    let used: usize = c.files().chain(k.files()).map(|f| f.chunks.len() + f.old.as_ref().map_or(0, |o| o.chunks.len())).sum(); let there = a.call("GET", "/v1/blobs", None).unwrap()["blobs"].as_object().unwrap().len(); assert_eq!(used, there); assert_eq!(cloud::sweep(&a, &[&c, &k], &[]).unwrap(), 0);
}

#[test]
fn puente() {
    use buzzster::connect; use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, sync::mpsc};
    let Some(srv) = start() else { return }; let u = &srv.1;
    let (a, _) = Session::register(u, "ana@ejemplo.org", "Ana", "caballo correcto", "pc").unwrap(); let b = Session::login(u, "ana@ejemplo.org", "caballo correcto", "b").unwrap();
    // un servicio en «b» que devuelve lo que recibe
    let eco = TcpListener::bind("127.0.0.1:0").unwrap(); let port = eco.local_addr().unwrap().port();
    std::thread::spawn(move || for c in eco.incoming().flatten() { std::thread::spawn(move || { let mut r = c.try_clone().unwrap(); let mut w = c; let _ = std::io::copy(&mut r, &mut w); let _ = w.shutdown(std::net::Shutdown::Both); }); });
    let (tx, rx) = mpsc::channel(); let b2 = b.clone(); std::thread::spawn(move || { let _ = connect::events(&b2, |e| { if e.kind == "hello" { tx.send(()).unwrap(); } if let Some(g) = connect::read_signal(&b2, &e) { let b = b2.clone(); std::thread::spawn(move || connect::answer(&b, &g.room, port)); } true }); }); rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap(); let (a2, dev) = (a.clone(), b.device.clone()); std::thread::spawn(move || { for t in l.incoming().flatten() { let (a, d) = (a2.clone(), dev.clone()); std::thread::spawn(move || connect::call(&a, &d, "x", t)); } });
    for _ in 0..2 {
        let mut c = TcpStream::connect(addr).unwrap(); c.set_read_timeout(Some(Duration::from_secs(10))).unwrap(); let data: Vec<u8> = (0..5_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
        let mut w = c.try_clone().unwrap(); let d2 = data.clone(); let t = std::thread::spawn(move || w.write_all(&d2).unwrap()); let mut got = vec![0; data.len()]; c.read_exact(&mut got).unwrap(); t.join().unwrap(); assert!(got == data);
    }
    // quien no está conectado, no contesta
    let x = TcpListener::bind("127.0.0.1:0").unwrap(); let t = TcpStream::connect(x.local_addr().unwrap()).unwrap(); assert!(matches!(connect::call(&b, &a.device, "x", t), Err(Error::Server(c, _)) if c == "offline"));
}

//! Bluetooth: habla con BlueZ por D-Bus. Mientras exista `Bt` somos el agente de emparejamiento (las preguntas salen por `ask`)
use futures::channel::oneshot;
use std::{collections::HashMap, sync::{Arc, Mutex}};
use zbus::{blocking::{fdo::ObjectManagerProxy, Connection, Proxy}, zvariant::{ObjectPath, OwnedValue, Value}};
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Dev { pub path: String, pub addr: String, pub name: String, pub icon: String, pub paired: bool, pub connected: bool, pub battery: Option<u8>, pub rssi: i16,
    /// Se anuncia para emparejarse. `None`: no lo dice. Un mando que recuerda este equipo también se anuncia, pero solo para reconectar
    pub open: Option<bool> }
#[derive(Clone, Debug, PartialEq, Default)]
pub struct State { pub adapter: Option<String>, pub name: String, pub on: bool, pub scanning: bool, pub devs: Vec<Dev> }
/// Pregunta al emparejar. `confirm`: hay que decir sí o no; si no, solo se enseña el código que hay que escribir en el otro aparato
pub struct Ask { pub dev: String, pub text: String, pub code: String, pub confirm: bool, pub reply: Option<oneshot::Sender<bool>> }
type Shared = Arc<Mutex<Option<Ask>>>;
struct Agent(Shared);
impl Agent { async fn yes(&self, d: ObjectPath<'_>, text: &str, code: String) -> zbus::fdo::Result<()> { let (tx, rx) = oneshot::channel(); *self.0.lock().unwrap() = Some(Ask { dev: d.to_string(), text: text.into(), code, confirm: true, reply: Some(tx) }); let ok = rx.await.unwrap_or(false); *self.0.lock().unwrap() = None; if ok { Ok(()) } else { Err(zbus::fdo::Error::AuthFailed("rechazado".into())) } }
    fn show(&self, d: ObjectPath<'_>, code: String) { *self.0.lock().unwrap() = Some(Ask { dev: d.to_string(), text: "Escribe este código en el aparato y pulsa Intro:".into(), code, confirm: false, reply: None }); } }
#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}
    fn cancel(&self) { *self.0.lock().unwrap() = None; }
    /// Aparatos anteriores a 2007: casi todos usan 0000
    fn request_pin_code(&self, _d: ObjectPath<'_>) -> String { "0000".into() }
    fn request_passkey(&self, _d: ObjectPath<'_>) -> u32 { 0 }
    fn display_pin_code(&self, d: ObjectPath<'_>, code: String) { self.show(d, code); }
    fn display_passkey(&self, d: ObjectPath<'_>, code: u32, _entered: u16) { self.show(d, format!("{code:06}")); }
    async fn request_confirmation(&self, d: ObjectPath<'_>, code: u32) -> zbus::fdo::Result<()> { self.yes(d, "¿Aparece este mismo código en el aparato?", format!("{code:06}")).await }
    async fn request_authorization(&self, d: ObjectPath<'_>) -> zbus::fdo::Result<()> { self.yes(d, "Quiere emparejarse con este equipo. ¿Lo permites?", String::new()).await }
    async fn authorize_service(&self, d: ObjectPath<'_>, _uuid: String) -> zbus::fdo::Result<()> { self.yes(d, "Quiere usar este equipo. ¿Lo permites?", String::new()).await }
}
#[derive(Clone)]
pub struct Bt { c: Connection, pub ask: Shared }
const AGENT: &str = "/xyz/buzzos/agente";
fn why(e: zbus::Error) -> String { let t = e.to_string(); eprintln!("bluetooth: {t}"); let has = |x: &str| t.contains(x); if has("AuthenticationFailed") || has("AuthenticationRejected") { "El aparato ha rechazado el emparejamiento.".into() } else if has("AuthenticationCanceled") { "Emparejamiento cancelado.".into() } else if has("ConnectionAttemptFailed") || has("Timeout") || has("page-timeout") || has("NoReply") { "El aparato no responde. Comprueba que está encendido, cerca y en modo de emparejamiento.".into() } else if has("rofile") { "Conectado, pero no ofrece nada que BuzzOS pueda usar.".into() } else { t.rsplit(": ").next().unwrap_or("error").to_string() } }
impl Bt {
    pub fn open() -> Result<Bt, String> {
        let c = Connection::system().map_err(|_| "El servicio D-Bus no está en marcha.".to_string())?; let ask = Shared::default(); c.object_server().at(AGENT, Agent(ask.clone())).map_err(|e| e.to_string())?; let b = Bt { c, ask };
        let m = b.proxy("/org/bluez", "org.bluez.AgentManager1")?; let p = ObjectPath::try_from(AGENT).unwrap(); m.call_method("RegisterAgent", &(&p, "KeyboardDisplay")).map_err(|_| "El servicio Bluetooth no está en marcha.".to_string())?; let _ = m.call_method("RequestDefaultAgent", &(&p,)); Ok(b)
    }
    fn proxy<'a>(&self, path: &'a str, i: &'a str) -> Result<Proxy<'a>, String> { Proxy::new(&self.c, "org.bluez", path, i).map_err(|e| e.to_string()) }
    pub fn state(&self) -> Result<State, String> { let o = ObjectManagerProxy::new(&self.c, "org.bluez", "/").and_then(|p| Ok(p.get_managed_objects()?)).map_err(|_| "El servicio Bluetooth no está en marcha.".to_string())?; Ok(read(o.into_iter().map(|(p, i)| (p.to_string(), i.into_iter().map(|(n, v)| (n.to_string(), v)).collect())).collect())) }
    fn set(&self, path: &str, i: &str, k: &str, v: Value<'_>) -> Result<(), String> { self.proxy(path, i)?.set_property(k, v).map_err(|e| why(e.into())) }
    pub fn power(&self, a: &str, on: bool) -> Result<(), String> { self.set(a, "org.bluez.Adapter1", "Powered", on.into()) }
    /// Buscar aparatos y, a la vez, dejar que otros nos vean
    pub fn scan(&self, a: &str, on: bool) -> Result<(), String> { let _ = self.set(a, "org.bluez.Adapter1", "Discoverable", on.into()); self.proxy(a, "org.bluez.Adapter1")?.call_method(if on { "StartDiscovery" } else { "StopDiscovery" }, &()).map(|_| ()).map_err(why) }
    pub fn pair(&self, d: &str) -> Result<(), String> { let r = self.proxy(d, "org.bluez.Device1")?.call_method("Pair", &()).map(|_| ()); *self.ask.lock().unwrap() = None; match r { Err(e) if !e.to_string().contains("AlreadyExists") => return Err(why(e)), _ => {} } self.set(d, "org.bluez.Device1", "Trusted", true.into())?; self.connect(d, true) }
    pub fn connect(&self, d: &str, on: bool) -> Result<(), String> { self.proxy(d, "org.bluez.Device1")?.call_method(if on { "Connect" } else { "Disconnect" }, &()).map(|_| ()).map_err(why) }
    pub fn remove(&self, a: &str, d: &str) -> Result<(), String> { let p = ObjectPath::try_from(d).map_err(|e| e.to_string())?; self.proxy(a, "org.bluez.Adapter1")?.call_method("RemoveDevice", &(p,)).map(|_| ()).map_err(why) }
}
type Objects = HashMap<String, HashMap<String, HashMap<String, OwnedValue>>>;
fn read(o: Objects) -> State {
    let s = |m: &HashMap<String, OwnedValue>, k: &str| m.get(k).and_then(|v| <&str>::try_from(v).ok()).map(|s| s.chars().filter(|c| !c.is_control()).take(80).collect::<String>()).unwrap_or_default(); let b = |m: &HashMap<String, OwnedValue>, k: &str| m.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
    let Some((a, am)) = o.iter().filter_map(|(p, i)| Some((p.clone(), i.get("org.bluez.Adapter1")?))).min_by(|a, b| a.0.cmp(&b.0)) else { return State::default() };
    let mut devs: Vec<Dev> = o.iter().filter(|(p, _)| p.starts_with(&format!("{a}/"))).filter_map(|(p, i)| { let d = i.get("org.bluez.Device1")?; let name = s(d, "Name"); let paired = b(d, "Paired"); if name.is_empty() && !paired { return None; } let addr = s(d, "Address");
        Some(Dev { path: p.clone(), name: if name.is_empty() { addr.clone() } else { name }, addr, icon: s(d, "Icon"), paired, connected: b(d, "Connected"), battery: i.get("org.bluez.Battery1").and_then(|m| u8::try_from(m.get("Percentage")?).ok()), open: d.get("AdvertisingFlags").and_then(|v| Vec::<u8>::try_from(v.try_clone().ok()?).ok()).and_then(|f| f.first().map(|f| f & 3 != 0)), rssi: d.get("RSSI").and_then(|v| i16::try_from(v).ok()).unwrap_or(-200) }) }).collect();
    devs.sort_by(|a, b| (b.connected, b.paired, &a.name, &a.addr).cmp(&(a.connected, a.paired, &b.name, &b.addr))); State { name: s(am, "Alias"), on: b(am, "Powered"), scanning: b(am, "Discovering"), adapter: Some(a), devs }
}
/// Icono y nombre de la clase de aparato
pub fn kind(icon: &str) -> (&'static str, &'static str) { match icon { i if i.starts_with("audio") => ("volume", "Audio"), "input-keyboard" => ("keyboard", "Teclado"), "input-mouse" => ("bluetooth", "Ratón"), "input-gaming" => ("bluetooth", "Mando"), "phone" => ("bluetooth", "Móvil"), "computer" => ("computer", "Ordenador"), "printer" => ("printer", "Impresora"), _ => ("bluetooth", "Dispositivo") } }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn estado() { let v = |x: Value<'static>| OwnedValue::try_from(x).unwrap(); let m = |l: Vec<(&str, OwnedValue)>| l.into_iter().map(|(a, b)| (a.to_string(), b)).collect::<HashMap<_, _>>(); let i = |n: &str, p| HashMap::from([(n.to_string(), p)]);
        let o = HashMap::from([("/org/bluez/hci0".to_string(), i("org.bluez.Adapter1", m(vec![("Alias", v("hp".into())), ("Powered", v(true.into()))]))), ("/org/bluez/hci0/dev_1".into(), i("org.bluez.Device1", m(vec![("Name", v("Cascos\n".into())), ("Address", v("00:11".into())), ("Paired", v(true.into())), ("Connected", v(true.into()))]))), ("/org/bluez/hci0/dev_2".into(), i("org.bluez.Device1", m(vec![("Address", v("00:22".into()))])))]);
        let s = read(o); assert!(s.on && s.devs.len() == 1 && s.devs[0].name == "Cascos" && s.devs[0].connected); assert_eq!(read(HashMap::new()), State::default()); }
}

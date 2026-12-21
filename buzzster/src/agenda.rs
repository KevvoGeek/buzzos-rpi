//! Notas, calendario y alarmas: los datos y cuándo avisar. Notas y calendario van con la cuenta; las alarmas son de cada equipo
use crate::{Result, Store};
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::PathBuf, process::{Command, Stdio}, time::Duration};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note { pub texto: String, pub color: u8, pub fijada: bool, pub editada: i64 }

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Every { #[default] Nunca, Dia, Semana, Mes, Anio }
pub const EVERY: [(Every, &str); 5] = [(Every::Nunca, "No se repite"), (Every::Dia, "Cada día"), (Every::Semana, "Cada semana"), (Every::Mes, "Cada mes"), (Every::Anio, "Cada año")];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub titulo: String, pub fecha: NaiveDate,
    /// sin hora: todo el día
    pub hora: Option<NaiveTime>, pub fin: Option<NaiveTime>,
    pub lugar: String, pub notas: String, pub color: u8, pub repite: Every, pub hasta: Option<NaiveDate>,
    /// días borrados de una serie
    pub salvo: Vec<NaiveDate>,
    /// minutos antes
    pub aviso: Option<u32>,
}
impl Default for Event { fn default() -> Self { Event { titulo: String::new(), fecha: Local::now().date_naive(), hora: None, fin: None, lugar: String::new(), notas: String::new(), color: 0, repite: Every::Nunca, hasta: None, salvo: vec![], aviso: None } } }
impl Event {
    /// Días en los que cae entre `a` y `b`, los dos incluidos
    pub fn days(&self, a: NaiveDate, b: NaiveDate) -> Vec<NaiveDate> {
        let f = self.fecha; let b = self.hasta.map_or(b, |h| h.min(b)); if b < f || b < a { return vec![]; }
        let nth = |i: u32| match self.repite { Every::Nunca => (i == 0).then_some(f), Every::Dia => f.checked_add_days(Days::new(i as u64)), Every::Semana => f.checked_add_days(Days::new(i as u64 * 7)), Every::Mes => f.checked_add_months(Months::new(i)), Every::Anio => f.checked_add_months(Months::new(i * 12)) };
        // se salta directamente a la zona pedida, con margen
        let gone = (a - f).num_days().max(0); let mut i = match self.repite { Every::Nunca => 0, Every::Dia => gone, Every::Semana => gone / 7, Every::Mes => (gone / 31 - 1).max(0), Every::Anio => (gone / 366 - 1).max(0) } as u32; let mut v = vec![];
        while let Some(d) = nth(i) { if d > b { break; }
            // el 31 de cada mes y el 29 de febrero solo existen a veces: esos meses no toca
            if d >= a && !self.salvo.contains(&d) && (!matches!(self.repite, Every::Mes | Every::Anio) || d.day() == f.day()) { v.push(d); } i += 1; }
        v
    }
    pub fn when(&self, d: NaiveDate) -> NaiveDateTime { d.and_time(self.hora.unwrap_or(NaiveTime::from_hms_opt(9, 0, 0).unwrap())) }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alarm { pub id: String, pub hora: NaiveTime, /// lunes a domingo; ninguno: una sola vez
    pub dias: [bool; 7], pub nombre: String, pub activa: bool, /// cuándo se puso; una alarma no suena por una hora anterior
    pub desde: i64, /// aplazada hasta (segundos)
    pub luego: Option<i64> }
impl Alarm {
    pub fn next(&self, now: DateTime<Local>) -> Option<DateTime<Local>> {
        if !self.activa { return None; } if let Some(l) = self.luego { return Local.timestamp_opt(l, 0).single(); }
        (0..8).filter_map(|i| { let d = now.date_naive().checked_add_days(Days::new(i))?; (self.dias == [false; 7] || self.dias[d.weekday().num_days_from_monday() as usize]).then(|| local_at(d.and_time(self.hora))) }).find(|t| *t > now)
    }
}
/// Una hora que no existe (cambio de hora) pasa a la siguiente que sí
fn local_at(t: NaiveDateTime) -> DateTime<Local> { (0..4).find_map(|h| Local.from_local_datetime(&(t + chrono::Duration::hours(h))).earliest()).unwrap_or_else(|| Local.from_utc_datetime(&t)) }
fn alarms_path() -> PathBuf { crate::home().join(".config/buzz-clock.json") }
pub fn alarms() -> Vec<Alarm> { std::fs::read(alarms_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default() }
pub fn set_alarms(v: &[Alarm]) -> Result<()> { crate::write_private(&alarms_path(), &serde_json::to_vec_pretty(v).map_err(crate::local)?).map_err(crate::local) }
fn change(id: &str, f: impl FnOnce(&mut Alarm)) { let mut v = alarms(); if let Some(a) = v.iter_mut().find(|a| a.id == id) { f(a); let _ = set_alarms(&v); } }
pub fn snooze(id: &str, min: i64) { change(id, |a| { a.activa = true; a.luego = Some(Local::now().timestamp() + min * 60); }) }

/// Lo que hay que avisar en (desde, hasta]
pub fn due(from: DateTime<Local>, to: DateTime<Local>, alarms: &[Alarm], events: &[(String, Event)]) -> (Vec<String>, Vec<(String, NaiveDate)>) {
    let al = alarms.iter().filter(|a| a.next(from.max(Local.timestamp_opt(a.desde, 0).single().unwrap_or(from))).is_some_and(|t| t <= to)).map(|a| a.id.clone()).collect();
    let mut ev = vec![]; for (id, e) in events { let Some(m) = e.aviso else { continue }; let m = chrono::Duration::minutes(m as i64); for d in e.days((from + m).date_naive().pred_opt().unwrap_or_default(), (to + m).date_naive()) { let t = local_at(e.when(d)) - m; if t > from && t <= to { ev.push((id.clone(), d)); } } }
    (al, ev)
}
/// «14:30» o «mañana a las 14:30»
pub fn say(e: &Event, d: NaiveDate, today: NaiveDate) -> String { let n = (d - today).num_days(); let day = match n { 0 => "Hoy".into(), 1 => "Mañana".into(), _ => d.format("%d/%m/%Y").to_string() }; match e.hora { Some(h) => format!("{day} a las {}", h.format("%H:%M")), None => day } }

/// El vigilante arranca antes que el escritorio: la pantalla se busca al ir a abrir una ventana
fn display() -> Option<(&'static str, String)> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() { return None; }
    let v = std::fs::read_dir(std::env::var_os("XDG_RUNTIME_DIR")?).ok()?.flatten().filter_map(|e| { let n = e.file_name().into_string().ok()?; n.strip_prefix("wayland-")?.parse::<u32>().ok()?; Some((e.metadata().ok()?.modified().ok()?, n)) }).max()?; Some(("WAYLAND_DISPLAY", v.1))
}

/// Vigila alarmas y avisos del calendario mientras dure la sesión
pub fn watch() {
    let mut asked = None;
    let run = |p: &str, a: &[&str]| { if let Ok(mut c) = Command::new(p).args(a).envs(display()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() { std::thread::spawn(move || c.wait()); } };
    let cal = Store::open("calendario"); let mut last = Local::now(); let mut seen: HashSet<(String, NaiveDate)> = HashSet::new(); let (mut stamp, mut evs) = (None, vec![]);
    loop {
        std::thread::sleep(Duration::from_secs(2)); if let Some(p) = crate::crash::pending().filter(|p| asked.as_ref() != Some(p)) { run("buzz-report", &[&p.to_string_lossy()]); asked = Some(p); } let now = Local::now();
        // reloj atrasado a mano: se empieza de nuevo. Equipo suspendido: se avisa de lo de la última hora, no de todo
        if now < last { last = now; continue; } let from = last.max(now - chrono::Duration::hours(1)); last = now;
        let s = cal.stamp(); if s != stamp || s.is_none() { stamp = s; evs = cal.list().unwrap_or_default(); }
        let al = alarms(); let (a, e) = due(from, now, &al, &evs);
        for id in a { change(&id, |x| { x.luego = None; if x.dias == [false; 7] { x.activa = false; } }); run("buzz-clock", &["--alarm", &id]); }
        for (id, d) in e { if !seen.insert((id.clone(), d)) { continue; } if let Some((_, v)) = evs.iter().find(|x| x.0 == id) { let mut b = say(v, d, now.date_naive()); if !v.lugar.is_empty() { b += &format!(" · {}", v.lugar); } run("notify-send", &["-a", "Calendario", "-i", "buzz-calendar", "--", &v.titulo, &b]); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*; fn d(s: &str) -> NaiveDate { s.parse().unwrap() } fn t(s: &str) -> DateTime<Local> { local_at(s.parse().unwrap()) }
    #[test]
    fn repeticiones() {
        let e = |f: &str, r| Event { fecha: d(f), repite: r, ..Default::default() };
        assert_eq!(e("2026-12-20", Every::Nunca).days(d("2026-12-01"), d("2026-12-31")), [d("2026-12-20")]); assert!(e("2026-12-20", Every::Nunca).days(d("2027-01-01"), d("2027-12-31")).is_empty());
        assert_eq!(e("2026-01-31", Every::Mes).days(d("2026-02-01"), d("2026-05-31")), [d("2026-03-31"), d("2026-05-31")]); assert_eq!(e("2024-02-29", Every::Anio).days(d("2025-01-01"), d("2032-12-31")), [d("2028-02-29"), d("2032-02-29")]);
        let mut s = e("2020-01-06", Every::Semana); s.salvo.push(d("2026-12-14")); assert_eq!(s.days(d("2026-12-01"), d("2026-12-31")), [d("2026-12-07"), d("2026-12-21"), d("2026-12-28")]); s.hasta = Some(d("2026-12-21")); assert_eq!(s.days(d("2026-12-01"), d("2026-12-31")).len(), 2);
        assert_eq!(e("2000-01-01", Every::Dia).days(d("2026-12-01"), d("2026-12-31")).len(), 31); assert_eq!(e("1990-05-15", Every::Mes).days(d("2026-12-01"), d("2026-12-31")), [d("2026-12-15")]);
    }
    #[test]
    fn avisos() {
        let mut a = Alarm { id: "a".into(), hora: "07:30:00".parse().unwrap(), activa: true, ..Default::default() }; assert_eq!(a.next(t("2026-12-20T08:00:00")), Some(t("2026-12-21T07:30:00"))); assert_eq!(a.next(t("2026-12-20T07:00:00")), Some(t("2026-12-20T07:30:00")));
        a.dias[4] = true; assert_eq!(a.next(t("2026-12-20T08:00:00")), Some(t("2026-12-25T07:30:00"))); a.luego = Some(t("2026-12-20T08:05:00").timestamp()); assert_eq!(due(t("2026-12-20T08:04:59"), t("2026-12-20T08:05:01"), &[a.clone()], &[]).0, ["a"]); a.luego = None; a.activa = false; assert_eq!(a.next(t("2026-12-20T08:00:00")), None);
        let mut e = Event { fecha: d("2026-12-21"), hora: Some("00:10:00".parse().unwrap()), aviso: Some(30), ..Default::default() }; let ev = |e: &Event| [("x".to_string(), e.clone())];
        assert_eq!(due(t("2026-12-20T23:39:59"), t("2026-12-20T23:40:01"), &[], &ev(&e)).1, [("x".to_string(), d("2026-12-21"))]); assert!(due(t("2026-12-20T23:40:01"), t("2026-12-20T23:40:03"), &[], &ev(&e)).1.is_empty());
        e.hora = None; e.aviso = Some(1440); assert_eq!(due(t("2026-12-20T08:59:59"), t("2026-12-20T09:00:01"), &[], &ev(&e)).1.len(), 1);
    }
}

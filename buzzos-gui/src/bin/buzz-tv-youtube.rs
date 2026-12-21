//! buzz-tv-youtube — cliente no oficial de YouTube para el modo TV: buscar, temas, canales guardados y seguir viendo. Sin cuenta.
//! Habla con la misma interfaz interna que usan las apps de YouTube (como NewPipe): si la cambian, dejará de funcionar hasta adaptarla.
//! Las novedades de los canales salen de sus canales RSS públicos. No quita anuncios de la web ni entra en vídeos privados o de pago.
use buzz_apps::{nettv::{self, agent, rank, why, Chan, Item, Kind, Service}, tv::Clip};
use serde_json::{json, Value};

const WEB: &str = "Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36";
const ANDROID: &str = "com.google.android.youtube/20.10.38 (Linux; U; Android 11) gzip";
const IOS: &str = "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";

fn call(what: &str, ua: &str, client: Value, mut body: Value) -> Result<Value, String> {
    let mut c = client; c["hl"] = json!("es"); c["gl"] = json!("ES"); body["context"] = json!({ "client": c });
    agent(ua).post(format!("https://www.youtube.com/youtubei/v1/{what}?prettyPrint=false")).send_json(body).map_err(why)?.body_mut().with_config().limit(16 << 20).read_json().map_err(|_| "YouTube ha contestado algo que no se entiende".into())
}
fn text(v: &Value) -> String { v["simpleText"].as_str().map(String::from).unwrap_or_else(|| v["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect()).unwrap_or_default()) }
/// Recorre la respuesta buscando los elementos de un tipo, estén donde estén (cambian de sitio a menudo)
fn find<'a>(v: &'a Value, k: &str, out: &mut Vec<&'a Value>) {
    match v { Value::Object(m) => for (n, x) in m { if n == k { out.push(x) } else { find(x, k, out) } }, Value::Array(a) => a.iter().for_each(|x| find(x, k, out)), _ => {} }
}
fn videos(v: &Value) -> Vec<Item> {
    let mut o = vec![]; find(v, "videoRenderer", &mut o);
    o.into_iter().filter_map(|r| {
        let id = r["videoId"].as_str()?.to_string(); let len = text(&r["lengthText"]); let live = len.is_empty();
        let who = text(&r["ownerText"]); let cid = r["ownerText"]["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str().unwrap_or("").to_string();
        // un estreno sin empezar todavía no se puede ver
        if r["upcomingEventData"].is_object() { return None; }
        let when = text(&r["publishedTimeText"]);
        Some(Item { thumb: format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"), title: text(&r["title"]), sub: if when.is_empty() { who.clone() } else { format!("{who} · {when}") }, badge: if live { "EN DIRECTO".into() } else { len }, kind: if live { Kind::Live } else { Kind::Video }, chan: (!cid.is_empty()).then(|| Chan { id: cid, name: who }), id })
    }).collect()
}
fn channels(v: &Value) -> Vec<Item> {
    let mut o = vec![]; find(v, "channelRenderer", &mut o);
    o.into_iter().filter_map(|r| { let id = r["channelId"].as_str()?.to_string(); let name = text(&r["title"]); let t = r["thumbnail"]["thumbnails"].as_array().and_then(|a| a.last()).and_then(|t| t["url"].as_str()).unwrap_or("");
        Some(Item { id: format!("chan:{id}"), title: name.clone(), sub: text(&r["videoCountText"]), thumb: if t.starts_with("//") { format!("https:{t}") } else { t.into() }, kind: Kind::Page, chan: Some(Chan { id, name }), ..Default::default() }) }).collect()
}
fn unxml(t: &str) -> String { t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&") }
fn tag<'a>(t: &'a str, n: &str) -> &'a str { t.split_once(&format!("<{n}>")).and_then(|x| x.1.split_once(&format!("</{n}>"))).map_or("", |x| x.0) }
/// El RSS público de un canal: sus últimos 15 vídeos, con la fecha para ordenarlos
fn parse_feed(t: &str, c: &Chan) -> Vec<(String, Item)> {
    t.split("<entry>").skip(1).filter_map(|e| { let id = tag(e, "yt:videoId"); if id.is_empty() { return None; } let when = tag(e, "published");
        Some((when.to_string(), Item { id: id.into(), title: unxml(tag(e, "title")), sub: format!("{} · {}", c.name, when.get(..10).map(|d| d.split('-').rev().collect::<Vec<_>>().join("/")).unwrap_or_default()), thumb: format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"), chan: Some(c.clone()), ..Default::default() })) }).collect()
}
fn feed(c: &Chan) -> Result<Vec<(String, Item)>, String> { Ok(parse_feed(&agent("BuzzOS-TV/0.1").get(format!("https://www.youtube.com/feeds/videos.xml?channel_id={}", c.id)).call().map_err(why)?.body_mut().read_to_string().map_err(why)?, c)) }

/// La pista de vídeo que mejor le va a la tele (H.264) y el sonido original
fn pick(p: &Value, ua: &str) -> Result<Clip, String> {
    let st = &p["playabilityStatus"];
    if st["status"] != "OK" { return Err(st["reason"].as_str().unwrap_or("YouTube no deja ver este vídeo").into()); }
    let mut c = Clip { title: p["videoDetails"]["title"].as_str().unwrap_or("").into(), sub: p["videoDetails"]["author"].as_str().unwrap_or("").into(), agent: Some(ua.into()), ..Default::default() };
    c.subs = p["captions"]["playerCaptionsTracklistRenderer"]["captionTracks"].as_array().and_then(|a| a.iter().find(|t| t["languageCode"].as_str().is_some_and(|l| l.starts_with("es"))).or(a.first())).and_then(|t| t["baseUrl"].as_str()).map(|u| format!("{u}&fmt=vtt"));
    let sd = &p["streamingData"];
    if let Some(h) = sd["hlsManifestUrl"].as_str() { c.url = h.into(); c.live = p["videoDetails"]["isLive"].as_bool().unwrap_or(false); return Ok(c); }
    let list: Vec<&Value> = sd["adaptiveFormats"].as_array().into_iter().flatten().filter(|f| f["url"].is_string()).collect(); let mime = |f: &Value, m: &str| f["mimeType"].as_str().is_some_and(|t| t.contains(m));
    let v = list.iter().filter(|f| mime(f, "avc1")).filter_map(|f| Some((rank(f["height"].as_u64()?, f["fps"].as_u64().unwrap_or(30))?, *f))).max_by_key(|x| x.0).map(|x| x.1);
    let a = list.iter().filter(|f| mime(f, "audio/mp4")).max_by_key(|f| (f["audioTrack"].is_null() || f["audioTrack"]["audioIsDefault"] == true, f["bitrate"].as_u64().unwrap_or(0)));
    if let (Some(v), Some(a)) = (v, a) { c.url = v["url"].as_str().unwrap().into(); c.audio = a["url"].as_str().map(String::from); return Ok(c); }
    // vídeos antiguos: imagen y sonido juntos
    if let Some(u) = sd["formats"].as_array().into_iter().flatten().filter_map(|f| f["url"].as_str()).last() { c.url = u.into(); return Ok(c); }
    Err("YouTube no ha dado ningún formato que se pueda ver".into())
}

struct Yt;
impl Service for Yt {
    const APP: &'static str = "buzz-tv-youtube"; const NAME: &'static str = "YouTube"; const ICON: &'static str = "play"; const COLOR: u32 = 0x7a2430; const ASK: &'static str = "¿Qué quieres ver?"; const REFRESH: u64 = 1800;
    fn home() -> Vec<(&'static str, &'static str)> { vec![("Seguir viendo", "seguir"), ("Novedades de tus canales", "saved"), ("Noticias de hoy", "t:noticias españa"), ("Música", "s:música videoclip oficial"), ("Videojuegos", "s:gameplay español"), ("Documentales", "s:documental completo español"), ("Ciencia y tecnología", "s:ciencia tecnología divulgación"), ("Cocina", "s:recetas fáciles")] }
    fn search(q: &str) -> Vec<(String, String)> { vec![("Vídeos".into(), format!("s:{q}")), ("Canales".into(), format!("c:{q}"))] }
    fn load(q: &str, saved: &[Chan]) -> Result<Vec<Item>, String> {
        let web = json!({"clientName": "WEB", "clientVersion": "2.20261201.00.00"});
        if q == "saved" {
            let v: Vec<_> = std::thread::scope(|s| saved.iter().take(16).map(|c| s.spawn(|| feed(c))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap_or(Ok(vec![]))).collect());
            if !v.is_empty() && v.iter().all(|r| r.is_err()) { return Err(v.into_iter().find_map(|r| r.err()).unwrap()); }
            let mut v: Vec<_> = v.into_iter().flatten().flatten().collect(); v.sort_by(|a, b| b.0.cmp(&a.0)); return Ok(v.into_iter().map(|x| x.1).take(40).collect());
        }
        let (k, t) = q.split_once(':').unwrap_or(("s", q));
        match k { "chan" => { let c = saved.iter().find(|c| c.id == t).cloned().unwrap_or(Chan { id: t.into(), name: String::new() }); Ok(feed(&c)?.into_iter().map(|mut x| { if c.name.is_empty() { x.1.chan = None; x.1.sub = x.1.sub.trim_start_matches(" · ").into(); } x.1 }).collect()) }
            "c" => Ok(channels(&call("search", WEB, web, json!({"query": t, "params": "EgIQAg=="}))?)),
            _ => Ok(videos(&call("search", WEB, web, json!({"query": t, "params": if k == "t" { "EgQIAhAB" } else { "EgIQAQ==" }}))?)) }
    }
    fn open(i: &Item) -> Result<Clip, String> {
        let get = |ua: &str, c: Value| call("player", ua, c, json!({"videoId": i.id, "contentCheckOk": true, "racyCheckOk": true})).and_then(|p| pick(&p, ua));
        get(ANDROID, json!({"clientName": "ANDROID", "clientVersion": "20.10.38", "androidSdkVersion": 30, "osName": "Android", "osVersion": "11"}))
            .or_else(|e| get(IOS, json!({"clientName": "IOS", "clientVersion": "20.10.4", "deviceMake": "Apple", "deviceModel": "iPhone16,2", "osName": "iPhone", "osVersion": "18.3.2.22D82"})).map_err(|_| e))
    }
}
fn main() { nettv::run::<Yt>(); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatos() {
        let f = |m: &str, h: u64, fps: u64, u: &str| json!({"mimeType": m, "height": h, "fps": fps, "url": u, "bitrate": 1});
        let a = |u: &str, d: bool, b: u64| json!({"mimeType": "audio/mp4; codecs=\"mp4a\"", "url": u, "bitrate": b, "audioTrack": {"audioIsDefault": d}});
        let p = |v: Vec<Value>| json!({"playabilityStatus": {"status": "OK"}, "videoDetails": {"title": "t"}, "streamingData": {"adaptiveFormats": v}});
        let v = "video/mp4; codecs=\"avc1\"";
        let c = pick(&p(vec![f(v, 1080, 60, "a"), f(v, 720, 60, "b"), f("video/webm; codecs=\"vp9\"", 1080, 30, "x"), f(v, 480, 30, "c"), a("doblado", false, 9), a("original", true, 5)]), "").unwrap();
        assert_eq!((c.url.as_str(), c.audio.as_deref()), ("b", Some("original")));
        assert_eq!(pick(&p(vec![f(v, 1080, 25, "a"), f(v, 720, 25, "b"), a("s", true, 1)]), "").unwrap().url, "a");
        assert_eq!(pick(&json!({"playabilityStatus": {"status": "ERROR", "reason": "privado"}}), "").unwrap_err(), "privado");
    }
    #[test]
    fn rss() { let v = parse_feed("<feed><title>x</title><entry><yt:videoId>abc</yt:videoId><title>Uno &amp; dos</title><published>2026-12-20T10:00:00+00:00</published></entry></feed>", &Chan { id: "UC".into(), name: "Canal".into() });
        assert_eq!((v.len(), v[0].1.title.as_str(), v[0].1.sub.as_str()), (1, "Uno & dos", "Canal · 20/12/2026")); }
    /// Contra el servicio de verdad: cargo test -- --ignored
    #[test] #[ignore]
    fn real() { let v = Yt::load("s:big buck bunny", &[]).unwrap(); assert!(v.len() > 5); println!("{:?}", v[0]); let c = Yt::open(&Item { id: "aqz-KE-bpKQ".into(), ..Default::default() }).unwrap(); println!("{} | {} | audio {} subs {}", c.title, &c.url[..60], c.audio.is_some(), c.subs.is_some());
        println!("canales {} · hoy {} · rss {}", Yt::load("c:blender", &[]).unwrap().len(), Yt::load("t:noticias españa", &[]).unwrap().len(), Yt::load("chan:UCSMOQeBJ2RAnuFungnQOxLg", &[]).unwrap().len()); }
}

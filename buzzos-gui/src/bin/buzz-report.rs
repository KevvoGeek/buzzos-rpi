//! buzz-report ARCHIVO — una app se ha cerrado por un fallo: enseña el informe y pregunta si se envía
use buzz_apps::{button, fluent, root, run_app_as, theme, Kind};
use gpui::{div, prelude::*, px, rgba, Context, SharedString, Window};
use std::path::PathBuf;
struct App { file: PathBuf, text: String, busy: bool, msg: Option<(bool, SharedString)>, more: bool }
impl Render for App {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.text.lines().next().unwrap_or("Una aplicación").to_string(); let app = std::fs::read_to_string(format!("/usr/share/applications/{}.desktop", app.replace('/', ""))).ok().and_then(|d| d.lines().find_map(|l| l.strip_prefix("Name=").map(String::from))).unwrap_or(app); let done = self.msg.as_ref().is_some_and(|m| m.0);
        root().p_6().gap_3().child(div().text_lg().child(format!("{app} se ha cerrado por un fallo"))).child(div().text_sm().text_color(fluent::text2()).child("¿Quieres enviar este informe para que se pueda arreglar? Es lo único que se envía. Sin tu nombre de usuario, el nombre del equipo ni tu carpeta personal."))
            .child(div().id("m").text_sm().text_color(theme::accent()).cursor_pointer().child(if self.more { "Ocultar lo que se envía" } else { "Ver lo que se envía" }).on_click(cx.listener(|a, _, _, cx| { a.more = !a.more; cx.notify(); })))
            .child(div().flex_1().min_h_0().when(self.more, |d| d.child(div().id("t").size_full().overflow_y_scroll().p_3().rounded(px(4.)).bg(rgba(0x0000002e)).font_family(theme::MONO).text_xs().child(self.text.clone()))))
            .when_some(self.msg.clone(), |d, (ok, t)| d.child(div().text_sm().text_color(if ok { theme::text() } else { theme::danger() }).child(t)))
            .child(div().flex().gap_2().when(!done, |d| d.child(button("y", if self.busy { "Enviando…" } else { "Enviar" }, Kind::Primary).on_click(cx.listener(|a, _, _, cx| {
                if a.busy { return; } a.busy = true; let t = a.text.clone(); let j = cx.background_executor().spawn(async move { buzzster::crash::send(&t) });
                cx.spawn(async move |this, cx| { let r = j.await; let _ = this.update(cx, |a, cx| { a.busy = false; a.msg = Some(match r { Ok(()) => { buzzster::crash::done(&a.file); (true, "Enviado. Gracias".into()) } Err(e) => (false, e.to_string().into()) }); cx.notify(); }); }).detach(); cx.notify(); }))))
                .child(button("n", if done { "Cerrar" } else { "No enviar" }, Kind::Normal).on_click(cx.listener(|a, _, _, cx| { buzzster::crash::done(&a.file); cx.quit(); }))))
    }
}
fn main() { let file = PathBuf::from(std::env::args().nth(1).unwrap_or_default()); let Ok(text) = std::fs::read_to_string(&file) else { eprintln!("uso: buzz-report INFORME"); std::process::exit(2) }; run_app_as("Informe de fallo", 560., 360., Some("buzz-report".into()), move |_, _| App { file, text, busy: false, msg: None, more: false }); }

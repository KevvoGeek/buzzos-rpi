//! Portapapeles de texto por RDP (canal CLIPRDR), igual para el cliente y el servidor.
use ironrdp::cliprdr::{backend::{ClipboardMessage, CliprdrBackend}, pdu::*};
use std::sync::Arc;

pub const MAX: usize = 2 << 20;
/// El portapapeles de este equipo
pub trait Local: Send + Sync + 'static {
    /// ¿hay texto que ofrecer?
    fn has_text(&self) -> bool;
    /// pide el texto actual; `done` puede llamarse más tarde y desde otro hilo
    fn text(&self, done: Box<dyn FnOnce(String) + Send>);
    fn store(&self, text: String);
}
pub type Send_ = Arc<dyn Fn(ClipboardMessage) + Send + Sync>;

pub struct Backend { pub local: Arc<dyn Local>, pub send: Send_ }
impl std::fmt::Debug for Backend { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Backend") } }
ironrdp::core::impl_as_any!(Backend);

/// Anuncia al otro equipo que aquí hay texto nuevo
pub fn announce(send: &Send_) { send(ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)])); }

impl CliprdrBackend for Backend {
    fn temporary_directory(&self) -> &str { ".cliprdr" }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags { ClipboardGeneralCapabilityFlags::empty() }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) { if self.local.has_text() { announce(&self.send); } else { (self.send)(ClipboardMessage::SendInitiateCopy(vec![])); } }
    fn on_process_negotiated_capabilities(&mut self, _c: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if formats.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT) { (self.send)(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT)); }
    }
    fn on_format_data_request(&mut self, r: FormatDataRequest) {
        let send = self.send.clone();
        if r.format != ClipboardFormatId::CF_UNICODETEXT { send(ClipboardMessage::SendFormatData(OwnedFormatDataResponse::new_error())); return; }
        // Windows espera saltos de línea CR LF
        self.local.text(Box::new(move |t| send(ClipboardMessage::SendFormatData(FormatDataResponse::new_unicode_string(&t.replace("\r\n", "\n").replace('\n', "\r\n"))))));
    }
    fn on_format_data_response(&mut self, r: FormatDataResponse<'_>) {
        if r.is_error() || r.data().len() > MAX * 2 { return; }
        if let Ok(t) = r.to_unicode_string() { if !t.is_empty() { self.local.store(t.replace("\r\n", "\n")); } }
    }
    fn on_file_contents_request(&mut self, _r: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _r: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _d: LockDataId) {}
    fn on_unlock(&mut self, _d: LockDataId) {}
}

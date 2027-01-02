use super::Desktop;
use gpui::{Context, Div};
use workspace_core::platform_support::Workflow;

pub(super) struct Screen;

impl Screen {
    pub(super) fn new(_cx: &mut Context<Desktop>) -> Self {
        Self
    }
    pub(super) fn set_host_id(&mut self, _id: &str, _address: &str, _port: u16) {}
    pub(super) fn set_pending_host_identity(
        &mut self,
        _name: &str,
        _address: &str,
        _port: u16,
        _environment: super::home::Environment,
    ) {
    }
    pub(super) fn prefill_host(
        &mut self,
        _address: &str,
        _port: u16,
        _username: Option<&str>,
        _cx: &mut Context<Desktop>,
    ) {
    }
    pub(super) fn has_marked_text(&self, _cx: &Context<Desktop>) -> bool {
        false
    }
    pub(super) fn has_safety_dialog(&self) -> bool {
        false
    }
    pub(super) fn dismiss_safety_dialog(&mut self, _cx: &mut Context<Desktop>) -> bool {
        false
    }
    pub(super) fn view(&self, _hosts: &[super::home::Host], _cx: &mut Context<Desktop>) -> Div {
        super::platform_ui::unavailable_page(super::theme::t("Files", "Tệp"), &[Workflow::Sftp])
    }
}

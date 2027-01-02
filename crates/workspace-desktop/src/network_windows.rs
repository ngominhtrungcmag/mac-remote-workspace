use super::Desktop;
use gpui::{Context, Div};
use workspace_core::platform_support::Workflow;

pub(super) struct Screen;

impl Screen {
    pub(super) fn new(_cx: &mut Context<Desktop>) -> Self {
        Self
    }
    pub(super) fn set_tunnel_host(&mut self, _id: &str) {}
    pub(super) fn prefill_tunnel(
        &mut self,
        _address: &str,
        _port: u16,
        _cx: &mut Context<Desktop>,
    ) {
    }
    pub(super) fn reset_ai(&mut self) {}
    pub(super) fn view(&self, _cx: &mut Context<Desktop>) -> Div {
        super::platform_ui::unavailable_page(
            super::theme::t("Network", "Mạng"),
            &[
                Workflow::Tunnel,
                Workflow::ProxyJump,
                Workflow::EmbeddedRdp,
                Workflow::Serial,
                Workflow::Diagnostics,
            ],
        )
    }
}

use super::Desktop;
use gpui::{Context, Div, div, prelude::*};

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
        div().child("SSH tunnels and serial connections are unavailable on Windows.")
    }
}

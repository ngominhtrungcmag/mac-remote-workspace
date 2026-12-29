use super::Desktop;
use gpui::{Context, Div, div, prelude::*};

pub(super) struct Screen;

impl Screen {
    pub(super) fn new(_cx: &mut Context<Desktop>) -> Self {
        Self
    }
    pub(super) fn prefill_host(
        &mut self,
        _address: &str,
        _port: u16,
        _username: Option<&str>,
        _cx: &mut Context<Desktop>,
    ) {
    }
    pub(super) fn view(&self, _cx: &mut Context<Desktop>) -> Div {
        div().child("File transfers are unavailable on Windows.")
    }
}

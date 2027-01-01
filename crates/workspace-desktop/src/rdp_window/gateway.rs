//! Window-local RD Gateway setup, certificate review, and sign-in.
use gpui::{App, Context, Div, Entity, Stateful, Window, div, prelude::*, px, rgb};
use zeroize::Zeroize;

use super::{
    Credentials, Desktop, Input, RemoteInput, Stage, button, check_certificate, heading, t, theme,
    windows_account,
};
use crate::rdp_launch::{endpoint, rdp_target};

pub(super) struct Gateway {
    route: Option<(String, u16)>,
    fingerprint: Option<String>,
    address: Entity<Input>,
    username: Entity<Input>,
    domain: Entity<Input>,
    password: Entity<Input>,
    invalid: bool,
}

impl Gateway {
    pub(super) fn composing(&self, window: &Window, cx: &App) -> bool {
        self.fields()
            .into_iter()
            .chain([&self.address])
            .any(|field| {
                let input = field.read(cx);
                input.focus.is_focused(window) && input.has_marked_text()
            })
    }

    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            route: None,
            fingerprint: None,
            address: cx.new(|cx| {
                Input::new("Gateway address:port", String::new(), 259, cx)
                    .with_placeholder_vi("Địa chỉ:cổng của RD Gateway")
            }),
            username: cx.new(|cx| {
                Input::new("Gateway username", String::new(), 128, cx)
                    .with_placeholder_vi("Tên đăng nhập cổng kết nối")
            }),
            domain: cx.new(|cx| {
                Input::new("Gateway domain (optional)", String::new(), 128, cx)
                    .with_placeholder_vi("Miền của cổng kết nối (không bắt buộc)")
            }),
            password: cx.new(|cx| {
                Input::new_secret("Gateway password", String::new(), 1024, cx)
                    .with_placeholder_vi("Mật khẩu cổng kết nối")
            }),
            invalid: false,
        }
    }

    pub(super) fn route(&self) -> Option<(String, u16)> {
        self.route.clone()
    }

    pub(super) fn set_route(&mut self, route: Option<(String, u16)>) {
        if route != self.route {
            self.route = route;
            self.fingerprint = None;
        }
    }

    fn label(&self) -> String {
        self.route
            .as_ref()
            .and_then(|(host, port)| endpoint(host, *port).ok())
            .unwrap_or_default()
    }

    fn fields(&self) -> [&Entity<Input>; 3] {
        [&self.username, &self.domain, &self.password]
    }

    pub(super) fn clear_credentials(&mut self, cx: &mut App) {
        for field in self.fields() {
            field.update(cx, |field, cx| {
                field.value.zeroize();
                field.prefill(String::new());
                cx.notify();
            });
        }
        self.invalid = false;
    }

    pub(super) fn clear_draft(&self, cx: &mut App) {
        self.address.update(cx, |field, cx| {
            field.value.zeroize();
            field.prefill(String::new());
            cx.notify();
        });
    }
}

impl Stage {
    pub(super) fn can_configure_gateway(self) -> bool {
        matches!(
            self,
            Self::Connecting
                | Self::Verify
                | Self::Login
                | Self::Stopped(_)
                | Self::GatewayConnecting
                | Self::GatewayVerify
                | Self::GatewayLogin
        )
    }

    pub(super) fn accepts_target_certificate(self) -> bool {
        matches!(self, Self::Connecting | Self::GatewaySigningIn)
    }

    fn after_gateway_certificate(
        self,
        previous: Option<&str>,
        hash: &str,
        known: bool,
    ) -> Option<Self> {
        (self == Self::GatewayConnecting && check_certificate(previous, hash)).then_some(if known {
            Self::GatewayLogin
        } else {
            Self::GatewayVerify
        })
    }

    pub(super) fn gateway_status(self) -> Option<&'static str> {
        Some(match self {
            Self::GatewaySetup => t("PC settings", "Cài đặt PC"),
            Self::GatewayConnecting => t("Connecting to gateway…", "Đang kết nối đến cổng…"),
            Self::GatewayVerify => t("Verify gateway", "Xác minh cổng kết nối"),
            Self::GatewayLogin => t("Gateway sign-in", "Đăng nhập cổng kết nối"),
            Self::GatewaySigningIn => t("Signing in to gateway…", "Đang đăng nhập cổng kết nối…"),
            _ => return None,
        })
    }
}

impl Desktop {
    pub(super) fn gateway_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.stage.can_configure_gateway().then(|| {
            button("rdp-gateway", t("PC settings…", "Cài đặt PC…"), false)
                .on_click(cx.listener(|this, _, window, cx| this.configure_gateway(window, cx)))
        })
    }

    fn configure_gateway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.stage.can_configure_gateway() {
            return;
        }
        let address = self.gateway.label();
        self.stop(
            t("Configuring this PC.", "Đang cấu hình PC này."),
            window,
            cx,
        );
        self.preferences.begin_edit(self.options.flags);
        self.stage = Stage::GatewaySetup;
        self.gateway.address.update(cx, |field, cx| {
            field.prefill(address);
            cx.notify();
        });
        window.focus(&self.gateway.address.read(cx).focus);
        cx.notify();
    }

    pub(super) fn apply_gateway(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stage != Stage::GatewaySetup
            || self.preferences.writing()
            || self.gateway.address.read(cx).has_marked_text()
        {
            return;
        }
        let Ok(route) = parse_route(&self.gateway.address.read(cx).value) else {
            self.gateway.invalid = true;
            window.focus(&self.gateway.address.read(cx).focus);
            cx.notify();
            return;
        };
        self.gateway.invalid = false;
        self.apply_preferences(route, save, window, cx);
    }

    pub(super) fn gateway_certificate(
        &mut self,
        hash: String,
        known: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(next) =
            self.stage
                .after_gateway_certificate(self.gateway.fingerprint.as_deref(), &hash, known)
        else {
            self.stop(
                t(
                    "Unexpected, invalid or changed gateway certificate. Connection blocked.",
                    "Chứng chỉ cổng kết nối không đúng trình tự, không hợp lệ hoặc đã thay đổi. Đã chặn kết nối.",
                ),
                window,
                cx,
            );
            return;
        };
        self.gateway.fingerprint = Some(hash);
        self.stage = next;
        if self.selected && next == Stage::GatewayLogin {
            window.focus(&self.gateway.username.read(cx).focus);
        }
    }

    fn gateway_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::GatewayLogin
            || self
                .gateway
                .fields()
                .iter()
                .any(|field| field.read(cx).has_marked_text())
        {
            return;
        }
        let account = windows_account(
            &self.gateway.username.read(cx).value,
            &self.gateway.domain.read(cx).value,
        );
        let password = &self.gateway.password.read(cx).value;
        if account.is_none() || !(1..=1024).contains(&password.len()) || password.contains('\0') {
            self.gateway.invalid = true;
            window.focus(if account.is_none() {
                &self.gateway.username.read(cx).focus
            } else {
                &self.gateway.password.read(cx).focus
            });
            cx.notify();
            return;
        }
        let Some((username, domain)) = account else {
            return;
        };
        let (username, domain) = (username.to_owned(), domain.to_owned());
        let password = self.gateway.password.update(cx, |field, cx| {
            let password = std::mem::take(&mut field.value);
            field.prefill(String::new());
            cx.notify();
            password
        });
        self.gateway.clear_credentials(cx);
        self.stage = Stage::GatewaySigningIn;
        window.focus(&self.focus);
        self.send(
            RemoteInput::Gateway(Credentials {
                username,
                domain,
                password,
                width: 1280,
                height: 800,
            }),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn gateway_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.stage {
            Stage::GatewaySetup if self.gateway.address.read(cx).focus.is_focused(window) => {
                self.apply_gateway(false, window, cx);
            }
            Stage::GatewayLogin
                if self
                    .gateway
                    .fields()
                    .iter()
                    .any(|field| field.read(cx).focus.is_focused(window)) =>
            {
                self.gateway_login(window, cx);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn gateway_card(
        &self,
        card: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let header = |title: &'static str, subtitle: Option<String>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading(title))
                .when_some(subtitle, |el, sub| {
                    el.child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(theme::muted()))
                            .child(sub),
                    )
                })
        };
        match self.stage {
            Stage::GatewayConnecting | Stage::GatewaySigningIn => card
                .child(header(
                    self.stage.gateway_status().unwrap_or_default(),
                    Some(self.gateway.label()),
                )),
            Stage::GatewaySetup => card
                .child(header(
                    t("PC settings", "Cài đặt PC"),
                    Some(
                        t(
                            "Configure RD Gateway, audio playback, and display quality for this PC.",
                            "Cấu hình RD Gateway, phát âm thanh và chất lượng hiển thị cho PC này.",
                        )
                        .to_owned(),
                    ),
                ))
                .when(!self.preferences.writing(), |card| {
                    card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(t("RD Gateway", "Cổng RD Gateway")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t(
                                        "Enter an address and port (e.g. gateway.example.com:443), or leave empty for a direct connection.",
                                        "Nhập địa chỉ và cổng (ví dụ gateway.example.com:443), hoặc để trống để kết nối trực tiếp.",
                                    )),
                            )
                            .child(self.gateway.address.clone()),
                    )
                })
                .when(self.gateway.invalid, |card| {
                    card.child(
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(rgb(theme::bg()))
                            .border_1()
                            .border_color(rgb(theme::status_danger()))
                            .text_size(px(12.))
                            .text_color(rgb(theme::status_danger()))
                            .child(t(
                                "Enter a valid address and port (1–65535). Put IPv6 addresses in brackets.",
                                "Nhập địa chỉ hợp lệ và cổng (1–65535). Đặt địa chỉ IPv6 trong ngoặc vuông.",
                            )),
                    )
                })
                .child(self.preference_controls(cx)),
            Stage::GatewayVerify => {
                let hash = self.gateway.fingerprint.as_deref().unwrap_or_default();
                let (first, second) = hash.split_at_checked(47).unwrap_or_default();
                card.child(heading(t(
                        "Verify the RD Gateway certificate",
                        "Xác minh chứng chỉ cổng RD Gateway",
                    )))
                    .child(self.gateway.label())
                    .child(t(
                        "Compare this SHA-256 fingerprint with the gateway fingerprint from your administrator before entering gateway credentials.",
                        "Đối chiếu dấu vân tay SHA-256 này với dấu vân tay cổng do quản trị viên cung cấp trước khi nhập thông tin đăng nhập cổng.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .bg(rgb(theme::bg()))
                            .rounded_md()
                            .font_family("Menlo")
                            .text_size(px(14.))
                            .child(first.to_owned())
                            .child(second.trim_start_matches(':').to_owned()),
                    )
                    .child(
                        button(
                            "rdp-gateway-verify",
                            t("Fingerprint matches · Continue", "Dấu vân tay khớp · Tiếp tục"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.stage == Stage::GatewayVerify {
                                this.stage = Stage::GatewayLogin;
                                window.focus(&this.gateway.username.read(cx).focus);
                                cx.notify();
                            }
                        })),
                    )
            }
            Stage::GatewayLogin => card
                .child(heading(t("Sign in to RD Gateway", "Đăng nhập cổng RD Gateway")))
                .child(self.gateway.label())
                .child(t(
                    "Enter the gateway account. You’ll sign in to the Windows PC separately.",
                    "Nhập tài khoản của cổng kết nối. Bạn sẽ đăng nhập vào máy Windows ở bước riêng.",
                ))
                .child(self.gateway.username.clone())
                .child(self.gateway.domain.clone())
                .child(self.gateway.password.clone())
                .when(self.gateway.invalid, |card| {
                    card.child(div().text_color(rgb(theme::status_danger())).child(t(
                        "Check your gateway username and password. Specify the domain only once.",
                        "Kiểm tra tên đăng nhập và mật khẩu của cổng. Chỉ nhập miền ở một nơi.",
                    )))
                })
                .child(
                    button(
                        "rdp-gateway-login",
                        t("Sign in to gateway", "Đăng nhập cổng kết nối"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.gateway_login(window, cx))),
                ),
            _ => card,
        }
    }
}

pub(super) fn parse_route(
    input: &str,
) -> Result<Option<(String, u16)>, crate::rdp_launch::LaunchError> {
    if input.trim_matches(' ').is_empty() {
        return Ok(None);
    }
    let target = rdp_target(input, "")?;
    let host = target
        .host
        .parse::<std::net::IpAddr>()
        .map_or_else(|_| target.host.to_ascii_lowercase(), |ip| ip.to_string());
    Ok(Some((host, target.port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_accepts_empty_or_valid_explicit_endpoint() {
        assert_eq!(parse_route("  "), Ok(None));
        for (input, host, port) in [
            (" Gateway.Example:443 ", "gateway.example", 443),
            ("192.0.2.10:4443", "192.0.2.10", 4443),
            ("[2001:0db8::1]:443", "2001:db8::1", 443),
        ] {
            assert_eq!(parse_route(input), Ok(Some((host.to_owned(), port))));
        }
    }

    #[test]
    fn gateway_rejects_non_endpoints_and_invalid_ports() {
        for input in [
            "https://gw.example:443",
            "user:secret@gw.example:443",
            "gw.example:443/path",
            "gw.example",
            "gw.example:0",
            "gw.example:65536",
            "gw.example:+443",
            "gw.example:443\n",
            "2001:db8::1:443",
            "999.0.0.1:443",
        ] {
            assert!(parse_route(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn gateway_setup_verification_and_login_cannot_accept_a_target_certificate() {
        for stage in [
            Stage::GatewaySetup,
            Stage::GatewayConnecting,
            Stage::GatewayVerify,
            Stage::GatewayLogin,
        ] {
            assert!(!stage.accepts_target_certificate());
        }
        assert!(Stage::GatewaySigningIn.accepts_target_certificate());
        assert!(Stage::Connecting.accepts_target_certificate());
    }

    #[test]
    fn gateway_certificate_requires_the_gateway_stage_and_a_matching_well_formed_pin() {
        let hash = ["ab"; 32].join(":");
        let changed = ["cd"; 32].join(":");
        assert!(
            Stage::Connecting
                .after_gateway_certificate(None, &hash, true)
                .is_none()
        );
        assert!(
            Stage::GatewayConnecting
                .after_gateway_certificate(None, "invalid", true)
                .is_none()
        );
        assert!(
            Stage::GatewayConnecting
                .after_gateway_certificate(Some(&hash), &changed, true)
                .is_none()
        );
        assert!(
            Stage::GatewayConnecting.after_gateway_certificate(None, &hash, false)
                == Some(Stage::GatewayVerify)
        );
        assert!(
            Stage::GatewayConnecting.after_gateway_certificate(
                Some(&hash),
                &hash.to_ascii_uppercase(),
                true
            ) == Some(Stage::GatewayLogin)
        );
        assert!(
            Stage::GatewayVerify
                .after_gateway_certificate(None, &hash, true)
                .is_none()
        );
    }
}

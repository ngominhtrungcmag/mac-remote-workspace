//! Honest platform workflow states. No runtime service probe or automatic fallback.

use gpui::{Div, div, prelude::*, rgb};
use workspace_core::platform_support::{Platform, Tier, Workflow};

use super::{
    components::{ShellIcon, section_card, state_badge},
    theme::{self, StatusTone, t},
};

pub(super) const fn includes(workflow: Workflow) -> bool {
    Platform::current().includes(workflow)
}

#[derive(Clone, Copy, Debug)]
struct Label(&'static str, &'static str);

impl Label {
    fn localized(self, vi: bool) -> &'static str {
        if vi { self.1 } else { self.0 }
    }

    fn text(self) -> &'static str {
        self.localized(theme::is_vi())
    }
}

impl From<(&'static str, &'static str)> for Label {
    fn from((en, vi): (&'static str, &'static str)) -> Self {
        Self(en, vi)
    }
}

fn title(workflow: Workflow) -> Label {
    use Workflow::*;
    match workflow {
        Inventory => ("Host inventory", "Danh sách máy chủ"),
        LocalShell => ("Local terminal", "Terminal cục bộ"),
        Ssh => ("SSH terminal", "Terminal SSH"),
        Sftp => ("SFTP files", "Tệp SFTP"),
        Tunnel => ("SSH tunnels", "Đường hầm SSH"),
        ProxyJump => ("ProxyJump routes", "Tuyến ProxyJump"),
        SshTrust => ("SSH host-key trust", "Tin cậy khóa máy chủ SSH"),
        SshAgentInspector => ("SSH agent inspector", "Kiểm tra SSH agent"),
        CredentialVault => (
            "System credential store",
            "Kho thông tin đăng nhập hệ thống",
        ),
        EmbeddedRdp => ("Embedded RDP", "RDP tích hợp"),
        Serial => ("Serial console", "Cổng nối tiếp"),
        Diagnostics => ("Connection diagnostics", "Chẩn đoán kết nối"),
        OfflineReplay => ("Offline decoder replay", "Phát lại bộ giải mã ngoại tuyến"),
    }
    .into()
}

fn guidance(platform: Platform, workflow: Workflow) -> Label {
    use Workflow::*;
    if !platform.includes(workflow) {
        return match workflow {
            Ssh => (
                "Keep hosts in your inventory. Connect manually in a trusted SSH client; verify its host keys there.",
                "Vẫn có thể lưu máy chủ. Kết nối thủ công bằng ứng dụng SSH tin cậy; xác minh khóa máy chủ trong ứng dụng đó.",
            ),
            Sftp => (
                "Use a trusted SFTP client manually. Review the host, account, route and destination before transferring.",
                "Dùng ứng dụng SFTP tin cậy thủ công. Kiểm tra máy chủ, tài khoản, tuyến đường và đích trước khi truyền tệp.",
            ),
            Tunnel | ProxyJump => (
                "Use a trusted SSH client for routes and loopback forwarding. This app does not open a listener.",
                "Dùng ứng dụng SSH tin cậy để cấu hình tuyến đường và chuyển tiếp loopback. Ứng dụng này không mở cổng lắng nghe.",
            ),
            SshTrust | SshAgentInspector => (
                "Manage keys and verify host fingerprints in your trusted SSH client. Trust is not shared with this app.",
                "Quản lý khóa và xác minh dấu vân tay máy chủ trong ứng dụng SSH tin cậy. Không chia sẻ quyết định tin cậy với ứng dụng này.",
            ),
            CredentialVault if platform == Platform::Linux => (
                "No system vault adapter: use an SSH agent, selected key or one-time SSH password. No plaintext saving.",
                "Chưa có tích hợp kho bí mật hệ thống: dùng SSH agent, khóa đã chọn hoặc mật khẩu SSH một lần. Không lưu dạng văn bản thuần.",
            ),
            CredentialVault => (
                "No system vault adapter: manage secrets in your trusted external client. No plaintext saving.",
                "Chưa có tích hợp kho bí mật hệ thống: quản lý bí mật trong ứng dụng khách tin cậy bên ngoài. Không lưu dạng văn bản thuần.",
            ),
            EmbeddedRdp => (
                "Copy the endpoint in Remote desktops and enter it in your trusted RDP client. Verify its certificate there.",
                "Sao chép địa chỉ trong Máy tính từ xa và nhập vào ứng dụng RDP tin cậy. Xác minh chứng chỉ tại đó.",
            ),
            Serial => (
                "Use a serial console for this operating system. This app does not access serial devices here.",
                "Dùng ứng dụng cổng nối tiếp dành cho hệ điều hành này. Ứng dụng này không truy cập thiết bị nối tiếp tại đây.",
            ),
            Diagnostics => (
                "Use your OS network diagnostics manually. This app does not run the network checks here.",
                "Dùng công cụ chẩn đoán mạng của hệ điều hành thủ công. Ứng dụng này không chạy kiểm tra mạng tại đây.",
            ),
            _ => (
                "This build does not include the workflow.",
                "Bản dựng này không có chức năng này.",
            ),
        }.into();
    }

    match workflow {
        Inventory => (
            "Local metadata; no automatic login.",
            "Siêu dữ liệu cục bộ; không tự động đăng nhập.",
        ),
        LocalShell if platform == Platform::Windows => (
            "Local cmd.exe via ConPTY; not SSH.",
            "cmd.exe cục bộ qua ConPTY; không phải SSH.",
        ),
        LocalShell => ("Local /bin/sh through a PTY.", "/bin/sh cục bộ qua PTY."),
        Ssh | Sftp | Tunnel | ProxyJump | SshAgentInspector | Diagnostics => (
            "Requires the system OpenSSH tools; availability is checked by the actual operation.",
            "Cần bộ công cụ OpenSSH hệ thống; khả dụng được kiểm tra khi thực hiện thao tác.",
        ),
        SshTrust => (
            "Explicit trust, independent per endpoint; changed keys block sign-in.",
            "Xác nhận tin cậy theo từng địa chỉ; khóa thay đổi sẽ chặn đăng nhập.",
        ),
        CredentialVault => (
            "macOS Keychain; access can be locked or denied.",
            "Keychain macOS; có thể bị khóa hoặc từ chối truy cập.",
        ),
        EmbeddedRdp => (
            "Experimental native helper; live and distribution checks remain open.",
            "Trình hỗ trợ tích hợp thử nghiệm; còn thiếu kiểm tra phiên thật và phân phối.",
        ),
        Serial => (
            "macOS /dev/cu.* devices; permission and adapter required.",
            "Thiết bị /dev/cu.* trên macOS; cần quyền truy cập và bộ chuyển đổi.",
        ),
        OfflineReplay => (
            "Synthetic frames only; no live RDP or remote connection.",
            "Chỉ khung hình mẫu; không phải RDP trực tiếp hoặc kết nối từ xa.",
        ),
    }
    .into()
}

pub(super) fn workflow_guidance(workflow: Workflow) -> &'static str {
    guidance(Platform::current(), workflow).text()
}

fn availability(platform: Platform, workflow: Workflow) -> Label {
    if platform.includes(workflow) {
        ("In this build", "Có trong bản dựng").into()
    } else {
        ("Unavailable", "Không khả dụng").into()
    }
}

fn row(platform: Platform, workflow: Workflow) -> Div {
    let included = platform.includes(workflow);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::border_subtle()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(title(workflow).text()),
                )
                .child(state_badge(
                    ShellIcon::Info,
                    availability(platform, workflow).text(),
                    if included {
                        StatusTone::Info
                    } else {
                        StatusTone::Neutral
                    },
                )),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(theme::muted()))
                .child(guidance(platform, workflow).text()),
        )
}

pub(super) fn matrix() -> Div {
    let platform = Platform::current();
    let tier = match platform.tier(std::env::consts::ARCH) {
        Tier::PrimaryPreview => t("Primary preview", "Bản xem trước chính"),
        Tier::Experimental => t("Experimental platform", "Nền tảng thử nghiệm"),
        Tier::Unsupported => t(
            "Unverified release target",
            "Đích phát hành chưa được xác minh",
        ),
    };
    section_card(
        t("Platform support", "Hỗ trợ nền tảng"),
        Some(format!("{} · {} · {tier}", platform.name(), std::env::consts::ARCH)),
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_sm().text_color(rgb(theme::muted())).child(t(
                "Compiled workflows, not a service check or a stable release guarantee. See the release notes and platform support contract.",
                "Chức năng có trong bản dựng, không phải kiểm tra dịch vụ hay cam kết phát hành ổn định. Xem ghi chú phát hành và tài liệu hỗ trợ nền tảng.",
            )))
            .children(Workflow::ALL.map(|workflow| row(platform, workflow))),
    )
}

pub(super) fn unavailable_card(workflow: Workflow) -> Div {
    let platform = Platform::current();
    section_card(
        title(workflow).text(),
        Some(availability(platform, workflow).text()),
        div()
            .text_sm()
            .text_color(rgb(theme::muted()))
            .child(guidance(platform, workflow).text()),
    )
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn unavailable_page(heading: &'static str, workflows: &[Workflow]) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(theme::bg()))
        .text_sm()
        .text_color(rgb(theme::text()))
        .child(div().px_5().pt_5().child(super::components::page_header(
            heading,
            t(
                "Windows portable preview · Connections not included",
                "Bản xem trước Windows chạy trực tiếp · Chưa hỗ trợ kết nối",
            ),
            div(),
        )))
        .child(
            div()
                .id("platform-workflow-unavailable")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .p_5()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(workflows.iter().map(|&workflow| unavailable_card(workflow))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_workflow_and_state_has_explanatory_english_and_vietnamese() {
        for platform in [
            Platform::MacOs,
            Platform::Linux,
            Platform::Windows,
            Platform::Other,
        ] {
            for workflow in Workflow::ALL {
                for label in [
                    title(workflow),
                    availability(platform, workflow),
                    guidance(platform, workflow),
                ] {
                    for vi in [false, true] {
                        assert!(!label.localized(vi).trim().is_empty());
                    }
                }
                assert_ne!(
                    guidance(platform, workflow).0,
                    guidance(platform, workflow).1
                );
                assert_eq!(
                    availability(platform, workflow).0,
                    if platform.includes(workflow) {
                        "In this build"
                    } else {
                        "Unavailable"
                    }
                );
                assert_eq!(
                    availability(platform, workflow).1,
                    if platform.includes(workflow) {
                        "Có trong bản dựng"
                    } else {
                        "Không khả dụng"
                    }
                );
            }
        }
    }

    #[test]
    fn platform_page_builder_uses_real_native_components() {
        // Element construction only; no display, window, network or OS services.
        let _page = unavailable_page("Platform test", &[Workflow::EmbeddedRdp, Workflow::Serial]);
    }

    #[test]
    fn unsupported_secret_and_rdp_states_offer_no_implicit_fallback() {
        for platform in [Platform::Linux, Platform::Windows] {
            let vault = guidance(platform, Workflow::CredentialVault);
            assert!(vault.0.contains("No plaintext saving"));
            assert!(vault.1.contains("Không lưu dạng văn bản thuần"));
            let rdp = guidance(platform, Workflow::EmbeddedRdp);
            assert!(rdp.0.contains("Copy the endpoint"));
            assert!(rdp.0.contains("Verify its certificate"));
        }
        assert!(
            guidance(Platform::Windows, Workflow::Ssh)
                .0
                .contains("manually")
        );
        assert!(
            guidance(Platform::Windows, Workflow::LocalShell)
                .0
                .contains("not SSH")
        );
        assert!(
            guidance(Platform::Linux, Workflow::CredentialVault)
                .0
                .contains("one-time SSH password")
        );
    }
}

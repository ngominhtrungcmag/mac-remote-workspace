//! Transient, user-selected support report preview. Never reads any session state.

use gpui::{
    ClipboardItem, Context, Div, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
};
use workspace_core::support_report::{BundleVersion, Category, render};

use crate::{
    Desktop, MONO,
    components::{button, disabled_button, section_card},
    theme::{self, t},
};

#[derive(Default)]
pub(super) struct Screen {
    selected: Option<Category>,
    preview: Option<String>,
    copy_requested: bool,
}

const CATEGORIES: &[(Category, &str, &str, &str)] = &[
    (Category::Dns, "support-dns", "DNS", "DNS"),
    (
        Category::Tcp,
        "support-tcp",
        "TCP reachability",
        "Kết nối TCP",
    ),
    (
        Category::SshHandshake,
        "support-handshake",
        "SSH handshake",
        "Bắt tay SSH",
    ),
    (
        Category::HostTrust,
        "support-trust",
        "Host-key trust",
        "Tin cậy khóa máy chủ",
    ),
    (
        Category::Authentication,
        "support-auth",
        "Authentication",
        "Xác thực",
    ),
    (
        Category::Terminal,
        "support-terminal",
        "Terminal",
        "Terminal",
    ),
    (
        Category::Files,
        "support-files",
        "SFTP / files",
        "SFTP / tệp",
    ),
    (
        Category::Tunnel,
        "support-tunnel",
        "SSH tunnels",
        "Đường hầm SSH",
    ),
    (
        Category::RemoteDesktop,
        "support-rdp",
        "Remote desktop",
        "Máy tính từ xa",
    ),
    (
        Category::Inventory,
        "support-inventory",
        "Inventory / settings",
        "Danh bạ / cài đặt",
    ),
    (
        Category::Other,
        "support-other",
        "Other / unsure",
        "Khác / chưa rõ",
    ),
];

fn bundle_version() -> BundleVersion {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSBundle, NSString, ns_string};
        let bundle = NSBundle::mainBundle();
        let version = bundle
            .objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString"))
            .and_then(|value| value.downcast::<NSString>().ok())
            .map(|value| value.to_string());
        let build = bundle
            .objectForInfoDictionaryKey(ns_string!("CFBundleVersion"))
            .and_then(|value| value.downcast::<NSString>().ok())
            .map(|value| value.to_string());
        BundleVersion::parse(version.as_deref(), build.as_deref())
    }
    #[cfg(not(target_os = "macos"))]
    BundleVersion::default()
}

impl Screen {
    fn choose(&mut self, category: Category) {
        if self.selected != Some(category) {
            self.selected = Some(category);
            self.preview = None;
            self.copy_requested = false;
        }
    }

    fn prepare(&mut self, bundle: BundleVersion) {
        self.preview = self.selected.map(|category| render(category, bundle));
        self.copy_requested = false;
    }

    // Hand the platform only the exact reviewed text, never regenerate it on copy.
    fn request_copy(&mut self, write: impl FnOnce(String)) {
        if let Some(text) = self.preview.clone() {
            write(text);
            self.copy_requested = true;
        }
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let categories = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(CATEGORIES.iter().map(|&(category, id, en, vi)| {
                button(id, t(en, vi), self.selected == Some(category)).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.settings.support.choose(category);
                        cx.notify();
                    },
                ))
            }));

        let preview_button = if self.selected.is_some() {
            button(
                "support-preview",
                t("Preview report", "Xem trước báo cáo"),
                true,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.support.prepare(bundle_version());
                cx.notify();
            }))
        } else {
            disabled_button("support-preview", t("Preview report", "Xem trước báo cáo"))
        };

        let preview = self
            .preview
            .as_deref()
            .map(|text| {
                div()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg()))
                    .font_family(MONO)
                    .text_color(rgb(theme::text()))
                    .text_size(px(12.))
                    .line_height(px(19.))
                    .flex()
                    .flex_col()
                    .children(text.lines().map(|line| div().child(line.to_owned())))
            })
            .unwrap_or_else(|| {
                div().text_color(rgb(theme::muted())).p_3().child(t(
                    "Choose the problem above, then preview the exact text that can be copied. No report has been prepared.",
                    "Chọn loại sự cố ở trên, sau đó xem trước nội dung có thể sao chép. Chưa có báo cáo nào được tạo.",
                ))
            });
        let copy = if self.preview.is_some() {
            button("support-copy", t("Copy report", "Sao chép báo cáo"), true).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.settings.support.request_copy(|text| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    });
                    cx.notify();
                }),
            )
        } else {
            disabled_button("support-copy", t("Copy report", "Sao chép báo cáo"))
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(820.))
            .child(section_card(
                t("1. Choose the problem", "1. Chọn loại sự cố"),
                Some(t(
                    "Your selection is only a label. No network or connection checks will run.",
                    "Lựa chọn của bạn chỉ là nhãn. Ứng dụng sẽ không kiểm tra mạng hoặc kết nối.",
                )),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(categories)
                    .child(div().flex().child(preview_button)),
            ))
            .child(section_card(
                t("2. Review and copy", "2. Kiểm tra và sao chép"),
                Some(t(
                    "Only app build metadata and the selected category are included. A standalone build may not have a bundle version or build number. The report uses English field names for support.",
                    "Chỉ bao gồm thông tin bản dựng và loại sự cố đã chọn. Bản chạy độc lập có thể không có số phiên bản hoặc số bản dựng của gói. Các trường trong báo cáo dùng tiếng Anh để tiện hỗ trợ.",
                )),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(preview)
                    .child(div().flex().child(copy))
                    .when(self.copy_requested, |body| body.child(div().text_color(rgb(theme::muted())).child(t(
                        "Copy requested. Paste the report into a support message after reviewing it.",
                        "Đã yêu cầu sao chép. Sau khi kiểm tra, bạn có thể dán báo cáo vào tin nhắn hỗ trợ.",
                    )))),
            ))
            .child(section_card(
                t("Privacy", "Quyền riêng tư"),
                None::<&str>,
                div().text_color(rgb(theme::muted())).child(t(
                    "No host addresses, endpoint hashes, usernames, paths, logs, terminal output, screenshots or credentials are included. Nothing is sent automatically. Use a synthetic example for reproduction steps; report suspected security vulnerabilities privately.",
                    "Không bao gồm địa chỉ máy chủ, mã băm điểm kết nối, tên người dùng, đường dẫn, nhật ký, nội dung terminal, ảnh chụp màn hình hay thông tin đăng nhập. Ứng dụng không tự gửi bất kỳ dữ liệu nào. Dùng ví dụ giả lập cho các bước tái hiện; báo cáo riêng tư nếu nghi ngờ có lỗ hổng bảo mật.",
                )),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_and_copy_require_intent_and_copy_exact_reviewed_text() {
        let mut screen = Screen::default();
        let mut written = Vec::new();
        screen.prepare(BundleVersion::default());
        screen.request_copy(|text| written.push(text));
        assert!(screen.preview.is_none());
        assert!(written.is_empty());
        assert!(!screen.copy_requested);

        screen.choose(Category::Dns);
        screen.request_copy(|text| written.push(text));
        assert!(written.is_empty());
        screen.prepare(BundleVersion::parse(Some("1.2.0"), Some("123")));
        assert!(!screen.copy_requested);
        screen.request_copy(|text| written.push(text));
        assert_eq!(written.as_slice(), &[screen.preview.clone().unwrap()]);
        assert!(screen.copy_requested);

        screen.choose(Category::Other);
        assert!(screen.preview.is_none());
        assert!(!screen.copy_requested);
        screen.request_copy(|text| written.push(text));
        assert_eq!(written.len(), 1);
    }
}

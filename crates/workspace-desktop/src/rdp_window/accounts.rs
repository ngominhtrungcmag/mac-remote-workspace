//! Opt-in Keychain credentials for the native RDP login only.

use gpui::{Context, Window, div, prelude::*, px, rgb};
use workspace_core::{
    rdp::CertificateFingerprint,
    vault::{CredentialStore, Error},
};
use zeroize::{Zeroize, Zeroizing};

use super::{Desktop, Stage, check_certificate, windows_account};
use crate::{
    components::button,
    rdp_launch,
    theme::{self, t},
};

const SERVICE: &str = "com.mac-remote-workspace.rdp-account.v1";
const MAX_RECORD: usize = 1 + 128 + 128 + 1024 + 2;

#[derive(PartialEq, Eq)]
struct AccountKey(String);

impl AccountKey {
    fn new(host: &str, port: u16, fingerprint: &str) -> Option<Self> {
        if !check_certificate(None, fingerprint) {
            return None;
        }
        let endpoint = rdp_launch::endpoint(host, port).ok()?;
        let target = CertificateFingerprint::sha256(endpoint.as_bytes()).hex();
        let certificate = fingerprint.replace(':', "").to_ascii_lowercase();
        Some(Self(format!("{target}:{certificate}")))
    }

    fn load(&self) -> Result<Account, Error> {
        let data = CredentialStore::new(SERVICE)?.read(&self.0)?;
        Account::decode(data.as_bytes())
    }

    fn save(&self, account: &Account) -> Result<(), Error> {
        let data = account.encode()?;
        CredentialStore::new(SERVICE)?.upsert(&self.0, data.as_slice())
    }

    fn delete(&self) -> Result<(), Error> {
        CredentialStore::new(SERVICE)?.delete(&self.0)
    }
}

struct Account {
    username: Zeroizing<String>,
    domain: Zeroizing<String>,
    password: Zeroizing<String>,
}

fn valid_password(password: &str) -> bool {
    (1..=1024).contains(&password.len()) && !password.chars().any(char::is_control)
}

impl Account {
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        if windows_account(&self.username, &self.domain)
            != Some((self.username.as_str(), self.domain.as_str()))
            || !valid_password(&self.password)
        {
            return Err(Error::InvalidSecret);
        }
        let mut data = Zeroizing::new(Vec::with_capacity(MAX_RECORD));
        data.push(1);
        data.extend_from_slice(self.username.as_bytes());
        data.push(0);
        data.extend_from_slice(self.domain.as_bytes());
        data.push(0);
        data.extend_from_slice(self.password.as_bytes());
        Ok(data)
    }

    fn decode(data: &[u8]) -> Result<Self, Error> {
        let Some((&1, fields)) = data.split_first().filter(|_| data.len() <= MAX_RECORD) else {
            return Err(Error::InvalidSecret);
        };
        let fields = std::str::from_utf8(fields).map_err(|_| Error::InvalidSecret)?;
        let (username, fields) = fields.split_once('\0').ok_or(Error::InvalidSecret)?;
        let (domain, password) = fields.split_once('\0').ok_or(Error::InvalidSecret)?;
        if windows_account(username, domain) != Some((username, domain))
            || !valid_password(password)
        {
            return Err(Error::InvalidSecret);
        }
        Ok(Self {
            username: Zeroizing::new(username.to_owned()),
            domain: Zeroizing::new(domain.to_owned()),
            password: Zeroizing::new(password.to_owned()),
        })
    }
}

#[derive(Default)]
pub(super) struct LoginAccounts {
    pinned: bool,
    saved: bool,
    remember: bool,
    generation: u64,
    operation: Option<u64>,
    saving: bool,
    pending_save: Option<(AccountKey, Account)>,
    notice: Option<(&'static str, bool)>,
}

impl LoginAccounts {
    pub(super) fn reset(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            operation: self.operation,
            saving: self.saving,
            ..Self::default()
        };
    }

    pub(super) fn verified(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    fn begin(&mut self) -> Option<u64> {
        if !self.pinned || !self.saved || self.operation.is_some() || self.saving {
            return None;
        }
        self.operation = Some(self.generation);
        self.notice = None;
        Some(self.generation)
    }

    fn finish(&mut self, generation: u64) -> bool {
        if self.operation != Some(generation) {
            return false;
        }
        self.operation = None;
        self.generation == generation
    }

    pub(super) fn busy(&self) -> bool {
        self.operation == Some(self.generation)
    }

    fn can_sign_in(&self, selected: bool, active: bool) -> bool {
        self.pinned && self.saved && !self.busy() && selected && active
    }

    fn capture(&mut self, key: AccountKey, username: &str, domain: &str, password: &str) {
        if self.remember && !self.saving {
            self.pending_save = Some((
                key,
                Account {
                    username: Zeroizing::new(username.to_owned()),
                    domain: Zeroizing::new(domain.to_owned()),
                    password: Zeroizing::new(password.to_owned()),
                },
            ));
        }
    }
}

enum Action {
    Load,
    Delete,
}

fn error_message(error: Error) -> &'static str {
    match error {
        Error::NotFound => t(
            "No saved account for this PC.",
            "Chưa có tài khoản lưu cho máy này.",
        ),
        Error::Locked => t(
            "Unlock Keychain and try again.",
            "Mở khóa Keychain và thử lại.",
        ),
        Error::AccessDenied => t(
            "Keychain access denied.",
            "Quyền truy cập Keychain bị từ chối.",
        ),
        Error::Cancelled => t("Keychain access canceled.", "Đã hủy truy cập Keychain."),
        Error::InvalidSecret => t(
            "Saved account is invalid. Delete it and sign in again.",
            "Tài khoản đã lưu không hợp lệ. Hãy xóa rồi đăng nhập lại.",
        ),
        _ => t("Could not access Keychain.", "Không thể truy cập Keychain."),
    }
}

impl Desktop {
    pub(super) fn check_saved_account(&self, cx: &mut Context<Self>) {
        let Some(key) = self.account_key() else {
            return;
        };
        let generation = self.accounts.generation;
        let query = cx
            .background_executor()
            .spawn(async move { CredentialStore::new(SERVICE)?.contains(&key.0) });
        cx.spawn(async move |view, cx| {
            let result = query.await;
            let _ = view.update(cx, |this, cx| {
                if this.stage == Stage::Login
                    && this.accounts.generation == generation
                    && this.accounts.pinned
                {
                    match result {
                        Ok(saved) => this.accounts.saved = saved,
                        Err(error) => this.accounts.notice = Some((error_message(error), true)),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_account_delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.accounts.generation;
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            t(
                "Delete saved Windows account from Keychain?",
                "Xóa tài khoản Windows đã lưu khỏi Keychain?",
            ),
            Some(&self.endpoint),
            &[
                gpui::PromptButton::cancel(t("Cancel", "Hủy")),
                gpui::PromptButton::ok(t("Delete saved", "Xóa tài khoản đã lưu")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(1) {
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.selected && this.accounts.generation == generation {
                        this.saved_account_action(Action::Delete, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn account_key(&self) -> Option<AccountKey> {
        AccountKey::new(&self.host, self.port, self.fingerprint.as_deref()?)
    }

    pub(super) fn capture_account(&mut self, username: &str, domain: &str, password: &str) {
        if self.accounts.remember
            && let Some(key) = self.account_key()
        {
            self.accounts.capture(key, username, domain, password);
        }
    }

    // The session reports Connected only after pinning the certificate and authenticating.
    pub(super) fn save_connected_account(&mut self, cx: &mut Context<Self>) {
        let Some((key, account)) = self.accounts.pending_save.take() else {
            return;
        };
        self.accounts.saving = true;
        let generation = self.accounts.generation;
        let task = cx
            .background_executor()
            .spawn(async move { key.save(&account) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                this.accounts.saving = false;
                if result.is_err()
                    && this.accounts.generation == generation
                    && this.stage == Stage::Live
                {
                    this.accounts.notice = Some((
                        t(
                            "Connected, but the account could not be saved in Keychain.",
                            "Đã kết nối nhưng không thể lưu tài khoản trong Keychain.",
                        ),
                        true,
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn saved_account_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selected || self.stage != Stage::Login || !self.accounts.saved {
            return;
        }
        let Some(key) = self.account_key() else {
            return;
        };
        let Some(generation) = self.accounts.begin() else {
            return;
        };
        window.focus(&self.focus);
        let task = cx.background_executor().spawn(async move {
            match action {
                Action::Load => key.load().map(Some),
                Action::Delete => match key.delete() {
                    Ok(()) | Err(Error::NotFound) => Ok(None),
                    Err(error) => Err(error),
                },
            }
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let current = this.accounts.finish(generation);
                if !current || this.stage != Stage::Login {
                    cx.notify();
                    return;
                }
                this.accounts.notice = Some(match result {
                    Ok(Some(mut account)) => {
                        if !this
                            .accounts
                            .can_sign_in(this.selected, window.is_window_active())
                            || this.owner.get() != window.window_handle()
                            || !this.focus.is_focused(window)
                        {
                            this.accounts.notice = Some((
                                t(
                                    "Sign-in paused. Select the saved account again.",
                                    "Đã tạm dừng đăng nhập. Hãy chọn lại tài khoản đã lưu.",
                                ),
                                false,
                            ));
                            cx.notify();
                            return;
                        }
                        // The saved password never reaches an editable text input or IME.
                        this.take_password(cx).zeroize();
                        this.invalid = false;
                        this.accounts.remember = false;
                        this.submit_login(
                            std::mem::take(&mut *account.username),
                            std::mem::take(&mut *account.domain),
                            std::mem::take(&mut *account.password),
                            window,
                            cx,
                        );
                        return;
                    }
                    Ok(None) => {
                        this.accounts.saved = false;
                        this.accounts.remember = false;
                        if this.selected {
                            window.focus(&this.username.read(cx).focus);
                        }
                        (
                            t(
                                "No account remains saved.",
                                "Không còn tài khoản nào được lưu.",
                            ),
                            false,
                        )
                    }
                    Err(error) => {
                        if error == Error::NotFound {
                            this.accounts.saved = false;
                        }
                        if this.selected {
                            window.focus(&this.username.read(cx).focus);
                        }
                        (error_message(error), true)
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn account_fields(&self) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.username.clone())
            .child(self.domain.clone())
            .child(self.password.clone())
    }

    pub(super) fn account_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        if self.accounts.operation.is_some() || self.accounts.saving {
            return div().child(t("Accessing Keychain…", "Đang truy cập Keychain…"));
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(13.))
            .child(
                div().flex().items_center().justify_between().child(
                    button("rdp-remember-account", "", false)
                        .border_0()
                        .p_0()
                        .gap_2()
                        .min_h(px(26.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(15.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(rgb(if self.accounts.remember {
                                    theme::accent()
                                } else {
                                    theme::muted()
                                }))
                                .when(self.accounts.remember, |box_| {
                                    box_.bg(rgb(theme::accent()))
                                        .text_color(rgb(theme::button_selected_fg()))
                                        .child("✓")
                                }),
                        )
                        .child(t(
                            "Save in Keychain after sign-in",
                            "Lưu vào Keychain sau khi đăng nhập",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.stage == Stage::Login
                                && this.accounts.operation.is_none()
                                && !this.accounts.saving
                            {
                                this.accounts.remember = !this.accounts.remember;
                                cx.notify();
                            }
                        })),
                ),
            )
            .when(self.accounts.saved, |controls| {
                controls.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            button(
                                "rdp-load-account",
                                t(
                                    "Connect with saved account",
                                    "Kết nối bằng tài khoản đã lưu",
                                ),
                                false,
                            )
                            .border_0()
                            .p_0()
                            .min_h(px(26.))
                            .text_color(rgb(theme::accent()))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.saved_account_action(Action::Load, window, cx)
                                },
                            )),
                        )
                        .child(
                            button(
                                "rdp-delete-account",
                                t("Delete saved", "Xóa tài khoản đã lưu"),
                                false,
                            )
                            .border_0()
                            .p_0()
                            .min_h(px(26.))
                            .text_color(rgb(theme::status_danger()))
                            .on_click(cx.listener(
                                |this, _, window, cx| this.confirm_account_delete(window, cx),
                            )),
                        ),
                )
            })
            .when_some(self.account_notice(), |row, notice| row.child(notice))
    }

    pub(super) fn account_notice(&self) -> Option<gpui::Div> {
        self.accounts.notice.map(|(message, error)| {
            div()
                .text_size(px(13.))
                .text_color(rgb(if error {
                    theme::status_danger()
                } else {
                    theme::muted()
                }))
                .child(message)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_bind_the_canonical_endpoint_port_and_certificate() {
        let pin = ["AB"; 32].join(":");
        let key = |host: &str, port, pin: &str| AccountKey::new(host, port, pin).unwrap().0;
        let original = key("PC.example.test", 3389, &pin);
        assert_eq!(
            original,
            key("pc.example.test", 3389, &pin.to_ascii_lowercase())
        );
        assert_ne!(original, key("other.example.test", 3389, &pin));
        assert_ne!(original, key("pc.example.test", 3390, &pin));
        assert_ne!(
            original,
            key("pc.example.test", 3389, &["AC"; 32].join(":"))
        );
        assert_eq!(key("::1", 3389, &pin), key("0:0:0:0:0:0:0:1", 3389, &pin));
        assert!(AccountKey::new("pc.example.test", 3389, "invalid").is_none());
    }

    #[test]
    fn credential_codec_rejects_corrupt_or_unusable_records() {
        let password = " câu mật khẩu ";
        let account = Account {
            username: Zeroizing::new("operator".into()),
            domain: Zeroizing::new("LAB".into()),
            password: Zeroizing::new(password.into()),
        };
        let encoded = account.encode().unwrap();
        let decoded = Account::decode(&encoded).unwrap();
        assert_eq!(decoded.username.as_str(), "operator");
        assert_eq!(decoded.domain.as_str(), "LAB");
        assert_eq!(decoded.password.as_str(), password);
        for bad in [
            &b"\x02user\0domain\0password"[..],
            b"\x01user\0password",
            b"\x01user\0domain\0",
            b"\x01user\0domain\0p\0w",
            b"\x01user\0domain\0\xFF",
            b"\x01user@a\0domain\0password",
        ] {
            assert!(matches!(Account::decode(bad), Err(Error::InvalidSecret)));
        }
        assert!(matches!(
            Account::decode(&[1; MAX_RECORD + 1]),
            Err(Error::InvalidSecret)
        ));
    }

    #[test]
    fn opt_in_pending_save_and_stale_operations_do_not_cross_attempts() {
        let mut login = LoginAccounts::default();
        let key = || AccountKey::new("pc.example.test", 3389, &["AB"; 32].join(":")).unwrap();
        assert!(login.begin().is_none());
        login.capture(key(), "operator", "", "dummy");
        assert!(login.pending_save.is_none());
        login.remember = true;
        login.capture(key(), "operator", "", "dummy");
        assert!(login.pending_save.is_some());
        login.reset(); // Failed authentication clears the unsaved account.
        assert!(login.pending_save.is_none() && !login.remember);
        login.verified(true);
        assert!(
            login.begin().is_none(),
            "certificate trust is not a saved credential"
        );
        login.saved = true;
        let previous = login.begin().unwrap();
        assert!(login.begin().is_none());
        login.reset();
        assert!(!login.saved);
        login.verified(true);
        login.saved = true;
        assert!(!login.busy());
        assert!(login.begin().is_none());
        assert!(!login.finish(previous));
        let current = login.begin().unwrap();
        assert!(!login.can_sign_in(true, true));
        assert!(!login.finish(previous));
        assert!(login.busy());
        assert!(login.finish(current));
        assert!(!login.can_sign_in(false, true));
        assert!(!login.can_sign_in(true, false));
        assert!(login.can_sign_in(true, true));
        login.verified(false);
        assert!(!login.can_sign_in(true, true));
        assert!(!login.busy());
    }
}

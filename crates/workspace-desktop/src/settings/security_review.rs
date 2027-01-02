use super::{CredentialReference, KnownHostRow};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Trust(KnownHostRow),
    Credential(CredentialReference),
}

impl Target {
    pub(super) fn is_current(
        &self,
        known_hosts: &[KnownHostRow],
        credentials: &[CredentialReference],
    ) -> bool {
        match self {
            Self::Trust(row) => known_hosts.contains(row),
            Self::Credential(item) => credentials.contains(item),
        }
    }

    pub(super) fn action_label(&self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Trust(_), false) => "Revoke key",
            (Self::Trust(_), true) => "Thu hồi khóa",
            (Self::Credential(_), false) => "Delete credential",
            (Self::Credential(_), true) => "Xóa thông tin đăng nhập",
        }
    }

    pub(super) fn consequence(&self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Trust(_), false) => {
                "The next SSH or SFTP connection to this endpoint must verify the host key again."
            }
            (Self::Trust(_), true) => {
                "Lần kết nối SSH hoặc SFTP tiếp theo tới địa chỉ này phải xác minh lại khóa máy chủ."
            }
            (Self::Credential(_), false) => {
                "This removes the saved secret from the system credential store and its reference from this workspace."
            }
            (Self::Credential(_), true) => {
                "Thao tác này xóa bí mật khỏi kho thông tin đăng nhập hệ thống và xóa tham chiếu khỏi không gian làm việc."
            }
        }
    }
}

pub(super) fn production_match<'a>(
    row: &KnownHostRow,
    mut hosts: impl Iterator<Item = &'a crate::home::Host>,
) -> bool {
    use crate::home::{Environment, Protocol};
    hosts.any(|host| {
        host.profile.protocol == Protocol::Ssh
            && host.profile.environment == Environment::Production
            && host.profile.address.eq_ignore_ascii_case(&row.address)
            && host.profile.port == row.port
    })
}

pub(super) fn production_label(vi: bool) -> &'static str {
    if vi {
        "Địa chỉ Production"
    } else {
        "Production endpoint"
    }
}

#[derive(Clone)]
pub(super) struct Pending {
    pub(super) generation: u64,
    pub(super) target: Target,
}

#[derive(Default)]
pub(super) struct State {
    generation: u64,
    pending: Option<Pending>,
}

impl State {
    pub(super) fn current(&self) -> Option<&Pending> {
        self.pending.as_ref()
    }

    pub(super) fn open(&mut self, target: Target) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("security review generation exhausted");
        self.pending = Some(Pending {
            generation: self.generation,
            target,
        });
    }

    pub(super) fn cancel(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub(super) fn confirm(&mut self, generation: u64) -> Option<Target> {
        if self.pending.as_ref()?.generation != generation {
            return None;
        }
        self.pending.take().map(|pending| pending.target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReviewFocus {
    Cancel,
    Confirm,
}

/// Two-button review: both Tab directions cycle within the review. Focus lost
/// to anything else starts back at the safe Cancel action.
pub(super) fn next_focus(current: Option<ReviewFocus>) -> ReviewFocus {
    if current == Some(ReviewFocus::Cancel) {
        ReviewFocus::Confirm
    } else {
        ReviewFocus::Cancel
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyIntent {
    Pass,
    Cancel,
    Cycle,
    SuppressRepeat,
}

pub(super) fn key_intent(
    key: &str,
    modifiers: gpui::Modifiers,
    held: bool,
    marked: bool,
) -> KeyIntent {
    if marked {
        return KeyIntent::Pass;
    }
    match key {
        "escape" if !modifiers.modified() => KeyIntent::Cancel,
        "tab"
            if !modifiers.control
                && !modifiers.alt
                && !modifiers.platform
                && !modifiers.function =>
        {
            KeyIntent::Cycle
        }
        "enter" | "space" if held && !modifiers.modified() => KeyIntent::SuppressRepeat,
        _ => KeyIntent::Pass,
    }
}

pub(super) const MAX_REVIEW_WIDTH: f32 = 640.;

#[cfg(test)]
mod tests {
    use super::*;

    fn trust(fingerprint: &str) -> Target {
        Target::Trust(KnownHostRow {
            endpoint_id: "22/lab.example.test".into(),
            host: "lab.example.test".into(),
            address: "lab.example.test".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            key_preview: fingerprint.into(),
        })
    }

    fn credential() -> Target {
        Target::Credential(CredentialReference {
            reference: "fixture-reference".into(),
            label: "Synthetic account".into(),
            service: "fixture".into(),
        })
    }

    #[test]
    fn stale_and_repeated_reviews_cannot_confirm_a_replacement() {
        let mut state = State::default();
        state.open(trust("fingerprint-a"));
        let stale = state.current().unwrap().generation;
        assert!(state.cancel());
        state.open(trust("fingerprint-a"));
        assert!(state.confirm(stale).is_none());
        let current = state.current().unwrap().generation;
        assert_eq!(state.confirm(current), Some(trust("fingerprint-a")));
        assert!(state.confirm(current).is_none());

        state.open(credential());
        let previous = state.current().unwrap().generation;
        state.open(trust("fingerprint-b"));
        assert!(state.confirm(previous).is_none());
        assert!(state.cancel());
        state.open(credential());
        assert!(state.cancel());
    }

    #[test]
    fn changed_fingerprint_or_credential_label_invalidates_exact_review() {
        let initial = trust("fingerprint-a");
        let Target::Trust(replaced) = trust("fingerprint-b") else {
            unreachable!()
        };
        assert!(!initial.is_current(&[replaced], &[]));
        let initial = credential();
        let Target::Credential(mut changed) = credential() else {
            unreachable!()
        };
        changed.label = "Another account".into();
        assert!(!initial.is_current(&[], &[changed]));
    }

    #[test]
    fn production_is_explicit_and_matches_exact_ssh_endpoint() {
        use crate::home::{Environment, Host, Profile, Protocol};
        let Target::Trust(row) = trust("fixture") else {
            unreachable!()
        };
        let host = Host {
            id: "one".into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "unrelated label".into(),
                address: "LAB.EXAMPLE.TEST".into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment: Environment::Production,
                tags: String::new(),
            },
            options: Default::default(),
        };
        assert!(production_match(&row, [&host].into_iter()));
        let mut other = host.clone();
        other.profile.port = 2222;
        assert!(!production_match(&row, [&other].into_iter()));
        other.profile.port = 22;
        other.profile.protocol = Protocol::Rdp;
        assert!(!production_match(&row, [&other].into_iter()));
        assert!(production_label(false).contains("Production"));
        assert!(production_label(true).contains("Production"));
    }

    #[test]
    fn ime_escape_and_modified_shortcuts_are_not_captured() {
        let plain = gpui::Modifiers::default();
        assert_eq!(key_intent("escape", plain, false, true), KeyIntent::Pass);
        assert_eq!(key_intent("escape", plain, false, false), KeyIntent::Cancel);
        assert_eq!(
            key_intent("enter", plain, true, false),
            KeyIntent::SuppressRepeat
        );
        assert_eq!(key_intent("enter", plain, false, false), KeyIntent::Pass);
        let shift = gpui::Modifiers {
            shift: true,
            ..plain
        };
        assert_eq!(key_intent("tab", shift, false, false), KeyIntent::Cycle);
        let control = gpui::Modifiers {
            control: true,
            ..plain
        };
        assert_eq!(key_intent("tab", control, false, false), KeyIntent::Pass);
    }

    #[test]
    fn vertical_details_leave_room_for_fingerprint_at_small_widths() {
        // Logical budget, not a measured renderer or VoiceOver test. The
        // centered card caps at 640, with 20 + 16 px padding on both sides.
        for width in [720., 960., 1280., 1440.] {
            let available =
                f32::min(width - crate::theme::SIDEBAR_WIDTH - 40., MAX_REVIEW_WIDTH) - 32.;
            assert!(
                available >= 400.,
                "full fingerprint line has space even in expanded sidebar"
            );
        }
    }

    #[test]
    fn keyboard_focus_cycle_and_bilingual_consequences_are_explicit() {
        assert_eq!(next_focus(None), ReviewFocus::Cancel);
        assert_eq!(next_focus(Some(ReviewFocus::Cancel)), ReviewFocus::Confirm);
        assert_eq!(next_focus(Some(ReviewFocus::Confirm)), ReviewFocus::Cancel);
        assert_eq!(trust("fixture").action_label(false), "Revoke key");
        assert_eq!(trust("fixture").action_label(true), "Thu hồi khóa");
        assert!(credential().consequence(false).contains("saved secret"));
        assert!(credential().consequence(true).contains("xóa bí mật"));
    }
}

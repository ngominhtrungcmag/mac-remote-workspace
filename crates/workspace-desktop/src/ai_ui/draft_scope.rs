//! Pure review identity shared by the AI draft insertion check and its tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DraftScope<'a> {
    pub(super) session: Option<u64>,
    pub(super) target: (&'a str, &'a str),
    pub(super) revision: u64,
}

pub(super) fn draft_scope_matches(
    reviewed: DraftScope<'_>,
    current: Option<DraftScope<'_>>,
) -> bool {
    // A host label is not identity: two tabs can show the same host/environment.
    // A reviewed draft is bound to a connected session and observed terminal revision.
    reviewed.session.is_some() && current == Some(reviewed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_scope_rejects_cross_tab_stale_and_changed_identity() {
        let reviewed = DraftScope {
            session: Some(7),
            target: ("same-label", "Production"),
            revision: 42,
        };
        assert!(draft_scope_matches(reviewed, Some(reviewed)));
        for current in [
            DraftScope {
                session: Some(8),
                ..reviewed
            },
            DraftScope {
                session: None,
                ..reviewed
            },
            DraftScope {
                target: ("changed-host", "Production"),
                ..reviewed
            },
            DraftScope {
                target: ("same-label", "Staging"),
                ..reviewed
            },
            DraftScope {
                revision: 43,
                ..reviewed
            },
        ] {
            assert!(!draft_scope_matches(reviewed, Some(current)));
        }
        assert!(!draft_scope_matches(reviewed, None));
        let unbound = DraftScope {
            session: None,
            ..reviewed
        };
        assert!(!draft_scope_matches(unbound, Some(unbound)));
    }
}

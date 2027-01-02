//! One-shot metadata review for a possible future terminal-to-Files CWD source.
//! No PTY, OSC, command, filesystem, or network API. The shipped app has no
//! qualified live source; its preview is synthetic and cannot authorize I/O.
use super::{Endpoint, metadata::literal_absolute_path};
use std::time::{Duration, Instant};

const MAX_CWD_BYTES: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Environment {
    Development,
    Staging,
    Production,
}

/// Non-secret identity metadata, not host trust or an access grant. The future
/// adapter must derive the same route stamp independently from exact actual
/// endpoint/account/hops/credential binding and saved configuration revision;
/// it cannot use a display name, hostname alone, or shell marker claim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub host_id: String,
    pub host_revision: u64,
    pub endpoint: Endpoint,
    pub username: String,
    pub environment: Environment,
    pub route_stamp: [u8; 32],
}
impl Target {
    fn valid(&self) -> bool {
        !self.host_id.is_empty()
            && self.host_id.len() <= 128
            && super::metadata::display_text(&self.host_id) == self.host_id
            && self.host_revision > 0
            && Endpoint::new(&self.endpoint.address, self.endpoint.port).as_ref()
                == Ok(&self.endpoint)
            && crate::ssh::validate_user(&self.username).is_ok()
            && self.route_stamp != [0; 32]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalKey {
    pub session: u64,
    pub generation: u64,
    /// Rotate when the selected/visible terminal pane changes, even if the
    /// same session is later reselected.
    pub selection_epoch: u64,
    /// Rotate on source reattachment/requalification; stale records cannot
    /// be replayed as current observations.
    pub source_epoch: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilesKey {
    pub generation: u64,
    pub listing_revision: u64,
    /// Rotate on hidden/visible pane or active selection changes.
    pub visibility_epoch: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attachment {
    pub terminal: TerminalKey,
    pub files: FilesKey,
}

/// Deliberately has no public constructor. A future reviewed adapter must
/// establish isolation and qualify current *remote* CWD before exposing one.
/// ```compile_fail
/// use workspace_core::sftp::cwd_sync::{QualifiedRemoteSource, Source};
/// let _unverified = Source::IsolatedRemote(QualifiedRemoteSource(()));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QualifiedRemoteSource(());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Disabled,
    Unqualified,
    /// Explicitly synthetic; never produces a live navigation permission.
    Fixture,
    /// Reserved for a future independently isolated and verified *remote*
    /// current-directory source. Merely having a token/marker is insufficient.
    /// No production adapter currently creates this value.
    IsolatedRemote(QualifiedRemoteSource),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalState {
    TopLevelReady,
    Inactive,
    Disconnected,
    Busy,
    Nested,
    Multiplexer,
    PendingPaste,
    AmbiguousPane,
    Unsupported,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilesState {
    VisibleReady,
    Hidden,
    Disconnected,
    Loading,
    Transfers,
    ReviewOpen,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Context {
    pub terminal: TerminalKey,
    pub files: FilesKey,
    pub attachment: Option<Attachment>,
    pub terminal_target: Target,
    pub files_target: Target,
    pub source: Source,
    pub terminal_state: TerminalState,
    pub files_state: FilesState,
    pub current_directory: String,
}
impl Context {
    fn validate(&self) -> Result<(), Refusal> {
        if !matches!(self.source, Source::Fixture | Source::IsolatedRemote(_)) {
            return Err(Refusal::SourceUnavailable);
        }
        if self.terminal_state != TerminalState::TopLevelReady {
            return Err(Refusal::TerminalNotReady);
        }
        if self.files_state != FilesState::VisibleReady {
            return Err(Refusal::FilesNotReady);
        }
        if self.terminal.session == 0
            || self.terminal.generation == 0
            || self.terminal.source_epoch == 0
            || self.files.generation == 0
        {
            return Err(Refusal::StaleContext);
        }
        if self.attachment
            != Some(Attachment {
                terminal: self.terminal,
                files: self.files,
            })
        {
            return Err(Refusal::AttachmentChanged);
        }
        if !self.terminal_target.valid()
            || !self.files_target.valid()
            || self.terminal_target != self.files_target
        {
            return Err(Refusal::TargetMismatch);
        }
        if literal_absolute_path(&self.current_directory).as_deref()
            != Some(self.current_directory.as_str())
        {
            return Err(Refusal::InvalidPath);
        }
        Ok(())
    }
}

/// Typed observation from a separately qualified source, not a parser for
/// terminal bytes, prompt text, OSC sequences, SSH output or command history.
#[derive(Clone)]
pub struct Observation {
    pub terminal: TerminalKey,
    pub attachment: Attachment,
    pub target: Target,
    pub source: Source,
    pub sequence: u64,
    pub observed_at: Instant,
    pub directory: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    SourceUnavailable,
    TerminalNotReady,
    FilesNotReady,
    AttachmentChanged,
    TargetMismatch,
    StaleContext,
    Expired,
    Replay,
    InvalidPath,
    NoChange,
    NoReview,
}

/// Review data is immutable. The caller may display it but may not re-target
/// or execute it without consuming it through `Gate::confirm`.
pub struct Review {
    context: Context,
    directory: String,
    observed_at: Instant,
    sequence: u64,
}
impl Review {
    pub fn context(&self) -> &Context {
        &self.context
    }
    pub fn directory(&self) -> &str {
        &self.directory
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
}

/// This is a scoped literal path, NEVER a shell command. Even a future live
/// adapter still has to revalidate its saved route and active client in the
/// existing Files navigation boundary before network I/O.
pub struct ScopedPath {
    target: Target,
    attachment: Attachment,
    directory: String,
}
impl ScopedPath {
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn attachment(&self) -> Attachment {
        self.attachment
    }
    pub fn directory(&self) -> &str {
        &self.directory
    }
}
pub enum Confirmation {
    /// Explicit type separation: a preview is not a network navigation permit.
    Fixture {
        directory: String,
    },
    Navigation(ScopedPath),
}

/// At most one pending review; replay tracking is scoped to one exact source.
/// The owner must discard this gate when the terminal-to-Files attachment is
/// destroyed, and issue fresh generation/selection/source epochs on reuse.
#[derive(Default)]
pub struct Gate {
    pending: Option<Review>,
    last: Option<(Attachment, Source, Target, u64)>,
}
impl Gate {
    pub fn pending(&self) -> Option<&Review> {
        self.pending.as_ref()
    }
    pub fn cancel(&mut self) {
        self.pending = None;
    }
    pub fn offer(
        &mut self,
        observation: Observation,
        current: &Context,
        now: Instant,
    ) -> Result<(), Refusal> {
        // An invalid/new event must not leave an earlier proposal confirmable.
        self.cancel();
        current.validate()?;
        if observation.terminal != current.terminal
            || observation.source != current.source
            || current.attachment != Some(observation.attachment)
        {
            return Err(Refusal::StaleContext);
        }
        if observation.target != current.terminal_target {
            return Err(Refusal::TargetMismatch);
        }
        if now
            .checked_duration_since(observation.observed_at)
            .is_none_or(|age| age > MAX_AGE)
        {
            return Err(Refusal::Expired);
        }
        if let Some((previous, source, target, _)) = &self.last
            && (*previous != observation.attachment
                || *source != observation.source
                || target != &observation.target)
        {
            return Err(Refusal::StaleContext);
        }
        if observation.sequence == 0
            || self
                .last
                .as_ref()
                .is_some_and(|(_, _, _, sequence)| observation.sequence <= *sequence)
        {
            return Err(Refusal::Replay);
        }
        // Consume the observation even when the directory is invalid/unchanged;
        // it cannot be retried under a different interpretation.
        self.last = Some((
            observation.attachment,
            observation.source,
            observation.target.clone(),
            observation.sequence,
        ));
        if observation.directory.len() > MAX_CWD_BYTES
            || literal_absolute_path(&observation.directory).as_deref()
                != Some(observation.directory.as_str())
        {
            return Err(Refusal::InvalidPath);
        }
        if observation.directory == current.current_directory {
            return Err(Refusal::NoChange);
        }
        self.pending = Some(Review {
            context: current.clone(),
            directory: observation.directory,
            observed_at: observation.observed_at,
            sequence: observation.sequence,
        });
        Ok(())
    }
    pub fn confirm(&mut self, current: &Context, now: Instant) -> Result<Confirmation, Refusal> {
        let review = self.pending.take().ok_or(Refusal::NoReview)?;
        current.validate()?;
        if current != &review.context {
            return Err(Refusal::StaleContext);
        }
        if now
            .checked_duration_since(review.observed_at)
            .is_none_or(|age| age > MAX_AGE)
        {
            return Err(Refusal::Expired);
        }
        match current.source {
            Source::Fixture => Ok(Confirmation::Fixture {
                directory: review.directory,
            }),
            Source::IsolatedRemote(_) => Ok(Confirmation::Navigation(ScopedPath {
                target: current.files_target.clone(),
                attachment: current.attachment.ok_or(Refusal::AttachmentChanged)?,
                directory: review.directory,
            })),
            _ => Err(Refusal::SourceUnavailable),
        }
    }
}

/// Fixed synthetic fixture. No actual stored host, terminal, route, local path,
/// shell command, key or credentials are consulted.
pub fn preview_context(sequence: u64) -> (Context, String) {
    let target = Target {
        host_id: "fixture-dev".into(),
        host_revision: 1,
        endpoint: Endpoint::new("cwd-demo.invalid", 22).expect("fixed fixture endpoint"),
        username: "demo".into(),
        environment: Environment::Development,
        route_stamp: [17; 32],
    };
    let terminal = TerminalKey {
        session: 17,
        generation: 2,
        selection_epoch: 3,
        source_epoch: 1,
    };
    let files = FilesKey {
        generation: 5,
        listing_revision: 8,
        visibility_epoch: 3,
    };
    (
        Context {
            terminal,
            files,
            attachment: Some(Attachment { terminal, files }),
            terminal_target: target.clone(),
            files_target: target,
            source: Source::Fixture,
            terminal_state: TerminalState::TopLevelReady,
            files_state: FilesState::VisibleReady,
            current_directory: "/srv/fixture".into(),
        },
        format!("/srv/Dữ liệu \"team\"/{sequence}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn obs(ctx: &Context, path: &str, sequence: u64, now: Instant) -> Observation {
        Observation {
            terminal: ctx.terminal,
            attachment: ctx.attachment.unwrap(),
            target: ctx.terminal_target.clone(),
            source: ctx.source,
            sequence,
            observed_at: now,
            directory: path.into(),
        }
    }
    #[test]
    fn fixture_confirmation_never_yields_a_navigation_permit_and_is_one_shot() {
        let now = Instant::now();
        let (ctx, path) = preview_context(1);
        let mut gate = Gate::default();
        gate.offer(obs(&ctx, &path, 1, now), &ctx, now).unwrap();
        let review = gate.pending().unwrap();
        assert_eq!(review.directory(), path);
        assert_eq!(review.sequence(), 1);
        assert!(
            matches!(gate.confirm(&ctx,now),Ok(Confirmation::Fixture{directory}) if directory==path)
        );
        assert!(matches!(gate.confirm(&ctx, now), Err(Refusal::NoReview)));
        assert_eq!(
            gate.offer(obs(&ctx, &path, 1, now), &ctx, now),
            Err(Refusal::Replay)
        );
    }
    #[test]
    fn hypothetical_qualified_source_produces_only_an_exact_scoped_literal_path() {
        // Entirely synthetic test of the future boundary, not a qualified adapter.
        let now = Instant::now();
        let (mut ctx, _) = preview_context(1);
        ctx.source = Source::IsolatedRemote(QualifiedRemoteSource(()));
        let path = "/srv/Dữ liệu /đề xuất \"quoted\"  ";
        let mut gate = Gate::default();
        gate.offer(obs(&ctx, path, 1, now), &ctx, now).unwrap();
        let Ok(Confirmation::Navigation(path_review)) = gate.confirm(&ctx, now) else {
            panic!("expected scoped synthetic path")
        };
        assert_eq!(path_review.directory(), path);
        assert_eq!(path_review.target(), &ctx.files_target);
        assert_eq!(path_review.attachment(), ctx.attachment.unwrap());
    }
    #[test]
    fn unknown_and_nested_busy_ambiguous_or_hidden_states_are_never_accepted() {
        let now = Instant::now();
        let (ctx, path) = preview_context(1);
        for source in [Source::Disabled, Source::Unqualified] {
            let mut x = ctx.clone();
            x.source = source;
            assert_eq!(
                Gate::default().offer(obs(&x, &path, 1, now), &x, now),
                Err(Refusal::SourceUnavailable)
            );
        }
        for state in [
            TerminalState::Inactive,
            TerminalState::Disconnected,
            TerminalState::Busy,
            TerminalState::Nested,
            TerminalState::Multiplexer,
            TerminalState::PendingPaste,
            TerminalState::AmbiguousPane,
            TerminalState::Unsupported,
        ] {
            let mut x = ctx.clone();
            x.terminal_state = state;
            assert_eq!(
                Gate::default().offer(obs(&x, &path, 1, now), &x, now),
                Err(Refusal::TerminalNotReady)
            );
        }
        for state in [
            FilesState::Hidden,
            FilesState::Disconnected,
            FilesState::Loading,
            FilesState::Transfers,
            FilesState::ReviewOpen,
        ] {
            let mut x = ctx.clone();
            x.files_state = state;
            assert_eq!(
                Gate::default().offer(obs(&x, &path, 1, now), &x, now),
                Err(Refusal::FilesNotReady)
            );
        }
    }
    #[test]
    fn exact_host_profile_endpoint_account_environment_and_route_mismatch_fail_closed() {
        let now = Instant::now();
        let (ctx, path) = preview_context(1);
        let original = ctx.files_target.clone();
        for target in [
            Target {
                host_id: "same-ip-other-profile".into(),
                ..original.clone()
            },
            Target {
                host_revision: 2,
                ..original.clone()
            },
            Target {
                endpoint: Endpoint::new("other.invalid", 22).unwrap(),
                ..original.clone()
            },
            Target {
                username: "root".into(),
                ..original.clone()
            },
            Target {
                environment: Environment::Production,
                ..original.clone()
            },
            Target {
                route_stamp: [18; 32],
                ..original.clone()
            },
        ] {
            let mut x = ctx.clone();
            x.files_target = target;
            assert_eq!(
                Gate::default().offer(obs(&ctx, &path, 1, now), &x, now),
                Err(Refusal::TargetMismatch)
            );
        }
    }
    #[test]
    fn stale_session_switch_split_listing_navigation_and_nested_after_offer_revoke() {
        let now = Instant::now();
        let (ctx, path) = preview_context(1);
        for mut x in [
            Context {
                terminal: TerminalKey {
                    session: 18,
                    ..ctx.terminal
                },
                ..ctx.clone()
            },
            Context {
                terminal: TerminalKey {
                    generation: 3,
                    ..ctx.terminal
                },
                ..ctx.clone()
            },
            Context {
                terminal: TerminalKey {
                    selection_epoch: 4,
                    ..ctx.terminal
                },
                ..ctx.clone()
            },
            Context {
                terminal: TerminalKey {
                    source_epoch: 2,
                    ..ctx.terminal
                },
                ..ctx.clone()
            },
            Context {
                files: FilesKey {
                    generation: 6,
                    ..ctx.files
                },
                ..ctx.clone()
            },
            Context {
                files: FilesKey {
                    listing_revision: 9,
                    ..ctx.files
                },
                ..ctx.clone()
            },
            Context {
                files: FilesKey {
                    visibility_epoch: 4,
                    ..ctx.files
                },
                ..ctx.clone()
            },
            Context {
                current_directory: "/other".into(),
                ..ctx.clone()
            },
        ] {
            let mut gate = Gate::default();
            gate.offer(obs(&ctx, &path, 1, now), &ctx, now).unwrap();
            x.attachment = Some(Attachment {
                terminal: x.terminal,
                files: x.files,
            });
            assert!(matches!(gate.confirm(&x, now), Err(Refusal::StaleContext)));
            assert!(gate.pending().is_none());
        }
        for x in [
            Context {
                terminal_state: TerminalState::Nested,
                ..ctx.clone()
            },
            Context {
                files_state: FilesState::Transfers,
                ..ctx.clone()
            },
            Context {
                attachment: None,
                ..ctx.clone()
            },
        ] {
            let mut gate = Gate::default();
            gate.offer(obs(&ctx, &path, 1, now), &ctx, now).unwrap();
            assert!(gate.confirm(&x, now).is_err());
            assert!(gate.pending().is_none());
        }
    }
    #[test]
    fn rejects_ambiguous_paths_time_and_replayed_or_cancelled_observations() {
        let now = Instant::now();
        let (ctx, path) = preview_context(1);
        for bad in [
            "relative",
            "/a/../x",
            "/a/./x",
            "/a//b",
            "/a/*",
            "/a/line\n",
            "/a/\u{202e}x",
            "/a/",
            &format!("/{}", "x".repeat(MAX_CWD_BYTES)),
        ] {
            assert_eq!(
                Gate::default().offer(obs(&ctx, bad, 1, now), &ctx, now),
                Err(Refusal::InvalidPath),
                "{bad:?}"
            );
        }
        let mut gate = Gate::default();
        assert_eq!(
            gate.offer(obs(&ctx, &ctx.current_directory, 1, now), &ctx, now),
            Err(Refusal::NoChange)
        );
        assert_eq!(
            gate.offer(obs(&ctx, &path, 1, now), &ctx, now),
            Err(Refusal::Replay)
        );
        assert_eq!(
            gate.offer(obs(&ctx, &path, 2, now + Duration::from_secs(1)), &ctx, now),
            Err(Refusal::Expired)
        );
        gate.offer(obs(&ctx, &path, 2, now), &ctx, now).unwrap();
        assert!(matches!(
            gate.confirm(&ctx, now + MAX_AGE + Duration::from_millis(1)),
            Err(Refusal::Expired)
        ));
        gate.offer(obs(&ctx, &path, 3, now), &ctx, now).unwrap();
        gate.cancel();
        assert!(matches!(gate.confirm(&ctx, now), Err(Refusal::NoReview)));
        assert_eq!(
            gate.offer(obs(&ctx, &path, 3, now), &ctx, now),
            Err(Refusal::Replay)
        );
    }
    #[test]
    fn terminal_marker_history_never_qualifies_as_current_remote_directory() {
        use crate::shell_history::{SessionToken, Shell, ShellHistory, State};
        let mut history = ShellHistory::default();
        assert_eq!(history.state(), State::Disabled);
        // Enabling a LOCAL experimental metadata parser cannot grant a remote source.
        history.enable_local(
            Shell::Bash,
            SessionToken::parse("0123456789abcdef0123456789abcdef").unwrap(),
        );
        assert_eq!(history.state(), State::AwaitingHello);
        let now = Instant::now();
        let (mut ctx, path) = preview_context(1);
        ctx.source = Source::Unqualified;
        assert_eq!(
            Gate::default().offer(obs(&ctx, &path, 1, now), &ctx, now),
            Err(Refusal::SourceUnavailable)
        );
    }
}

#[cfg(test)]
#[test]
fn an_observation_and_gate_cannot_move_to_a_reconnected_files_pane() {
    let now = Instant::now();
    let (ctx, path) = preview_context(1);
    let observation = Observation {
        terminal: ctx.terminal,
        attachment: ctx.attachment.unwrap(),
        target: ctx.terminal_target.clone(),
        source: ctx.source,
        sequence: 1,
        observed_at: now,
        directory: path.clone(),
    };
    let mut gate = Gate::default();
    gate.offer(observation.clone(), &ctx, now).unwrap();
    let mut replacement = ctx.clone();
    replacement.files.generation += 1;
    replacement.attachment = Some(Attachment {
        terminal: replacement.terminal,
        files: replacement.files,
    });
    assert_eq!(
        Gate::default().offer(observation.clone(), &replacement, now),
        Err(Refusal::StaleContext)
    );
    let fresh = Observation {
        attachment: replacement.attachment.unwrap(),
        sequence: 2,
        ..observation
    };
    assert_eq!(
        gate.offer(fresh, &replacement, now),
        Err(Refusal::StaleContext)
    );
    assert!(gate.pending().is_none());
}

#[cfg(test)]
#[test]
fn gate_refuses_retargeting_even_if_caller_fails_to_rotate_epochs() {
    let now = Instant::now();
    let (ctx, path) = preview_context(1);
    let mut gate = Gate::default();
    let mut observation = Observation {
        terminal: ctx.terminal,
        attachment: ctx.attachment.unwrap(),
        target: ctx.terminal_target.clone(),
        source: ctx.source,
        sequence: 1,
        observed_at: now,
        directory: path,
    };
    gate.offer(observation.clone(), &ctx, now).unwrap();
    let mut changed = ctx.clone();
    changed.terminal_target.route_stamp = [2; 32];
    changed.files_target = changed.terminal_target.clone();
    observation.target = changed.terminal_target.clone();
    observation.sequence = 2;
    assert_eq!(
        gate.offer(observation, &changed, now),
        Err(Refusal::StaleContext)
    );
    assert!(gate.pending().is_none());
}

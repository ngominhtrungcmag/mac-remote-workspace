//! Pure admission policy for a future application-owned agent broker.
//!
//! There is deliberately no provider, transport, credential resolver, process
//! launch, serialization, or remote executor here. A successful admission is
//! not an executed operation. See docs/adr/delegated-agent-operations.md.

use std::collections::VecDeque;
use std::fmt;
use std::num::{NonZeroU16, NonZeroU64};
use std::time::{Duration, Instant};

const MAX_GRANT_DURATION: Duration = Duration::from_secs(30 * 60);
const APPROVAL_LIFETIME: Duration = Duration::from_secs(60);
const MAX_STEPS: u16 = 256;
const MAX_RULES: usize = 32;
const MAX_OUTPUT: u64 = 1024 * 1024;
const MAX_STEP_OUTPUT: u32 = 64 * 1024;
const MAX_FILE_BYTES: u32 = 1024 * 1024;
const MAX_AUDIT_EVENTS: usize = 2048;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Observe,
    Supervised,
    ScopedAutomation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Environment {
    Development,
    Test,
    Staging,
    Production,
    Unknown,
}

impl Environment {
    fn allows_scoped_automation(self) -> bool {
        matches!(self, Self::Development | Self::Test)
    }
}

/// IDs are allocated and resolved by the trusted application, not model text.
/// The session/route generations must change on reconnect, identity or pin
/// changes. No account secrets, display names, endpoints or socket handles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetBinding {
    pub workspace: NonZeroU64,
    pub host: NonZeroU64,
    pub profile: NonZeroU64,
    pub account: NonZeroU64,
    pub route_generation: NonZeroU64,
    pub session: NonZeroU64,
    pub connection_generation: NonZeroU64,
    /// Increment even if IDs are reused after an inventory/account/policy edit.
    pub binding_generation: NonZeroU64,
    pub environment: Environment,
}

/// Future providers must not be able to invoke the typed policy directly.
/// This flag is a trusted *application* admission precondition, never a
/// provider capability assertion. External process confinement is not
/// implemented by this module or enabled by the application today.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Boundary {
    ApplicationMediated,
    UnqualifiedExternal,
}

/// Conservative POSIX path grammar for the first version of the broker.
/// This is a lexical bound, not a claim that symlinks/aliases are resolved.
/// The actual transport must bind and reverify remote identity before use.
#[derive(Clone, Eq, PartialEq)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn new(value: &str) -> Result<Self, Denial> {
        if value.len() > 1024
            || !value.starts_with('/')
            || !value[1..].split('/').all(|part| {
                !part.is_empty()
                    && part.len() <= 255
                    && !part.starts_with('.')
                    && part.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                    })
            })
        {
            return Err(Denial::InvalidArgument);
        }
        Ok(Self(value.to_owned()))
    }

    /// Only a reviewed UI or the application-owned transport may consume
    /// this value. Never interpret it as a shell command.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn within(&self, root: &Self) -> bool {
        self == root
            || self
                .0
                .strip_prefix(&root.0)
                .is_some_and(|suffix| suffix.starts_with('/'))
    }
}

impl fmt::Debug for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemotePath([redacted])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct ServiceName(String);

impl ServiceName {
    pub fn new(value: &str) -> Result<Self, Denial> {
        if value.is_empty()
            || value.len() > 64
            || !value.as_bytes()[0].is_ascii_alphanumeric()
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(Denial::InvalidArgument);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ServiceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServiceName([redacted])")
    }
}

/// App-selected log source and exact bounded time window. Opaque source IDs
/// are scoped to the grant's host/account, never provider-supplied paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogWindow {
    source: NonZeroU64,
    start: u64,
    end: u64,
    max_lines: u16,
}

impl LogWindow {
    pub fn new(source: NonZeroU64, start: u64, end: u64, max_lines: u16) -> Result<Self, Denial> {
        if end <= start || end - start > 3600 || !(1..=200).contains(&max_lines) {
            return Err(Denial::InvalidArgument);
        }
        Ok(Self {
            source,
            start,
            end,
            max_lines,
        })
    }

    pub fn source(self) -> NonZeroU64 {
        self.source
    }
    pub fn start(self) -> u64 {
        self.start
    }
    pub fn end(self) -> u64 {
        self.end
    }
    pub fn max_lines(self) -> u16 {
        self.max_lines
    }

    fn allows(self, requested: Self) -> bool {
        self.source == requested.source
            && self.start == requested.start
            && self.end == requested.end
            && requested.max_lines <= self.max_lines
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationClass {
    ObserveSession,
    ObserveDns,
    ObserveTcp,
    ObserveDisk,
    ObserveMemory,
    ObserveService,
    ObserveLogWindow,
    ObserveFileMetadata,
    ListDirectory,
    ReadFile,
    EnsureScratchDirectory,
    ReplaceReviewedFile,
    RestartService,
}

impl OperationClass {
    fn is_mutation(self) -> bool {
        matches!(
            self,
            Self::EnsureScratchDirectory | Self::ReplaceReviewedFile | Self::RestartService
        )
    }
}

/// Closed typed descriptors, not shell commands. Mutation descriptors define
/// future review/dispatch policy only; no implementation of these operations
/// is supplied here. The application must bind verified revision/digest facts
/// and staged bytes, not trust provider assertions.
///
/// There is no unrestricted command operation:
/// ```compile_fail
/// use workspace_core::ai::delegation::Action;
/// let _ = Action::Shell("untrusted command".into());
/// ```
#[derive(Clone, Eq, PartialEq)]
pub enum Action {
    ObserveSession,
    ObserveDns,
    ObserveTcp {
        port: NonZeroU16,
    },
    ObserveDisk {
        mount: NonZeroU64,
    },
    ObserveMemory,
    ObserveService {
        service: ServiceName,
    },
    ObserveLogWindow {
        window: LogWindow,
    },
    ObserveFileMetadata {
        path: RemotePath,
    },
    ListDirectory {
        path: RemotePath,
    },
    ReadFile {
        path: RemotePath,
        max_bytes: u32,
    },
    EnsureScratchDirectory {
        path: RemotePath,
    },
    ReplaceReviewedFile {
        path: RemotePath,
        expected_revision: [u8; 32],
        staged_digest: [u8; 32],
        staged_bytes: u32,
    },
    RestartService {
        service: ServiceName,
        expected_revision: [u8; 32],
    },
}

impl Action {
    pub fn class(&self) -> OperationClass {
        match self {
            Self::ObserveSession => OperationClass::ObserveSession,
            Self::ObserveDns => OperationClass::ObserveDns,
            Self::ObserveTcp { .. } => OperationClass::ObserveTcp,
            Self::ObserveDisk { .. } => OperationClass::ObserveDisk,
            Self::ObserveMemory => OperationClass::ObserveMemory,
            Self::ObserveService { .. } => OperationClass::ObserveService,
            Self::ObserveLogWindow { .. } => OperationClass::ObserveLogWindow,
            Self::ObserveFileMetadata { .. } => OperationClass::ObserveFileMetadata,
            Self::ListDirectory { .. } => OperationClass::ListDirectory,
            Self::ReadFile { .. } => OperationClass::ReadFile,
            Self::EnsureScratchDirectory { .. } => OperationClass::EnsureScratchDirectory,
            Self::ReplaceReviewedFile { .. } => OperationClass::ReplaceReviewedFile,
            Self::RestartService { .. } => OperationClass::RestartService,
        }
    }
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Action").field(&self.class()).finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Rule {
    ObserveSession,
    ObserveDns,
    ObserveTcpExact(NonZeroU16),
    ObserveDiskExact(NonZeroU64),
    ObserveMemory,
    ObserveServiceExact(ServiceName),
    ObserveLogExact(LogWindow),
    ObserveFileMetadataExact(RemotePath),
    ListUnder(RemotePath),
    ReadUnder { root: RemotePath, max_bytes: u32 },
    ScratchUnder(RemotePath),
    ReplaceExact { path: RemotePath, max_bytes: u32 },
    RestartExact(ServiceName),
}

impl Rule {
    fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::ScratchUnder(_) | Self::ReplaceExact { .. } | Self::RestartExact(_)
        )
    }

    fn valid(&self) -> bool {
        match self {
            Self::ReadUnder { max_bytes, .. } | Self::ReplaceExact { max_bytes, .. } => {
                *max_bytes > 0 && *max_bytes <= MAX_FILE_BYTES
            }
            _ => true,
        }
    }

    fn allows(&self, action: &Action) -> bool {
        match (self, action) {
            (Self::ObserveSession, Action::ObserveSession) => true,
            (Self::ObserveDns, Action::ObserveDns) => true,
            (Self::ObserveTcpExact(port), Action::ObserveTcp { port: requested }) => {
                port == requested
            }
            (Self::ObserveDiskExact(mount), Action::ObserveDisk { mount: requested }) => {
                mount == requested
            }
            (Self::ObserveMemory, Action::ObserveMemory) => true,
            (Self::ObserveServiceExact(service), Action::ObserveService { service: requested }) => {
                service == requested
            }
            (Self::ObserveLogExact(window), Action::ObserveLogWindow { window: requested }) => {
                window.allows(*requested)
            }
            (
                Self::ObserveFileMetadataExact(path),
                Action::ObserveFileMetadata { path: requested },
            ) => path == requested,
            (Self::ListUnder(root), Action::ListDirectory { path }) => path.within(root),
            (
                Self::ReadUnder { root, max_bytes },
                Action::ReadFile {
                    path,
                    max_bytes: size,
                },
            ) => path.within(root) && *size > 0 && size <= max_bytes,
            (Self::ScratchUnder(root), Action::EnsureScratchDirectory { path }) => {
                path != root && path.within(root)
            }
            (
                Self::ReplaceExact { path, max_bytes },
                Action::ReplaceReviewedFile {
                    path: requested,
                    staged_bytes,
                    ..
                },
            ) => path == requested && staged_bytes <= max_bytes,
            (
                Self::RestartExact(service),
                Action::RestartService {
                    service: requested, ..
                },
            ) => service == requested,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    pub duration: Duration,
    pub steps: u16,
    pub output_bytes: u64,
}

impl Budget {
    fn valid(self) -> bool {
        !self.duration.is_zero()
            && self.duration <= MAX_GRANT_DURATION
            && self.steps > 0
            && self.steps <= MAX_STEPS
            && self.output_bytes > 0
            && self.output_bytes <= MAX_OUTPUT
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    /// App-assigned strictly increasing request sequence, never reused in run.
    pub id: NonZeroU64,
    pub target: TargetBinding,
    pub action: Action,
    pub output_limit: u32,
}

/// An immutable snapshot for the approval UI. It is not a bearer token.
/// Dispatch compares the complete snapshot with live pending state.
///
/// Models cannot fabricate a challenge by setting its private fields:
/// ```compile_fail
/// use workspace_core::ai::delegation::{Challenge, Request};
/// use std::num::{NonZeroU16, NonZeroU64};
/// fn forge(request: Request) -> Challenge {
///     Challenge { run: NonZeroU64::new(1).unwrap(), request, approval_required: false }
/// }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Challenge {
    run: NonZeroU64,
    request: Request,
    approval_required: bool,
}

impl Challenge {
    pub fn request(&self) -> &Request {
        &self.request
    }

    pub fn approval_required(&self) -> bool {
        self.approval_required
    }
}

/// Consumed pending entry; not cloneable, not a remote capability. The future
/// executor must use it only under the broker's live cancellation/trust check.
#[derive(Debug)]
pub struct DispatchTicket(Challenge);

impl DispatchTicket {
    pub fn request(&self) -> &Request {
        self.0.request()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Active,
    Paused,
    Cancelled,
    Revoked,
    TakenOver,
    Expired,
    Uncertain,
    Completed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    UnqualifiedBoundary,
    InvalidGrant,
    InvalidArgument,
    Inactive,
    TargetChanged,
    ForeignTarget,
    Expired,
    ClockInvalid,
    StepLimit,
    OutputLimit,
    NotGranted,
    Busy,
    Replay,
    StaleChallenge,
    ApprovalRequired,
    ApprovalExpired,
    OutputExceeded,
    UserDenied,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Trusted transport verified the intended effect, not model text.
    VerifiedSuccess,
    KnownFailure,
    /// May already have changed remote state. Never auto-retry.
    Uncertain,
}

/// Metadata-only, RAM-bounded audit; intentionally excludes target names,
/// paths, arguments, media, credentials, model text and raw tool results.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuditEvent {
    Proposed(OperationClass),
    Denied(Denial),
    Approved(OperationClass),
    Withdrawn(OperationClass),
    Dispatched(OperationClass),
    Settled(OperationClass, Outcome),
    Interrupted(Status),
    Status(Status),
}

struct Pending {
    challenge: Challenge,
    approved_at: Option<Instant>,
}

pub struct RunPolicy {
    run: NonZeroU64,
    target: TargetBinding,
    mode: Mode,
    rules: Vec<Rule>,
    expires: Instant,
    last_clock: Instant,
    last_request: u64,
    steps_left: u16,
    output_left: u64,
    status: Status,
    pending: Option<Pending>,
    in_flight: Option<Challenge>,
    audit: VecDeque<AuditEvent>,
}

impl RunPolicy {
    /// Construct only from a trusted, explicit user-defined grant. In-process
    /// models and external processes do not hold this object. No default grant.
    pub fn new(
        run: NonZeroU64,
        target: TargetBinding,
        mode: Mode,
        rules: Vec<Rule>,
        budget: Budget,
        boundary: Boundary,
        now: Instant,
    ) -> Result<Self, Denial> {
        if boundary != Boundary::ApplicationMediated {
            return Err(Denial::UnqualifiedBoundary);
        }
        if !budget.valid()
            || rules.len() > MAX_RULES
            || !rules.iter().all(Rule::valid)
            || (mode == Mode::ScopedAutomation && !target.environment.allows_scoped_automation())
            || ((mode == Mode::Observe || target.environment == Environment::Unknown)
                && rules.iter().any(Rule::is_mutation))
        {
            return Err(Denial::InvalidGrant);
        }
        let expires = now
            .checked_add(budget.duration)
            .ok_or(Denial::InvalidGrant)?;
        Ok(Self {
            run,
            target,
            mode,
            rules,
            expires,
            last_clock: now,
            last_request: 0,
            steps_left: budget.steps,
            output_left: budget.output_bytes,
            status: Status::Active,
            pending: None,
            in_flight: None,
            audit: VecDeque::from([AuditEvent::Status(Status::Active)]),
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn audit(&self) -> impl Iterator<Item = &AuditEvent> {
        self.audit.iter()
    }

    pub fn remaining(&self) -> (u16, u64) {
        (self.steps_left, self.output_left)
    }

    fn log(&mut self, event: AuditEvent) {
        if self.audit.len() == MAX_AUDIT_EVENTS {
            self.audit.pop_front();
        }
        self.audit.push_back(event);
    }

    fn reject<T>(&mut self, reason: Denial) -> Result<T, Denial> {
        self.log(AuditEvent::Denied(reason));
        Err(reason)
    }

    fn stop(&mut self, status: Status) {
        if !matches!(self.status, Status::Active | Status::Paused) {
            return;
        }
        self.pending = None;
        self.status = if self.in_flight.take().is_some() {
            self.log(AuditEvent::Interrupted(status));
            Status::Uncertain
        } else {
            status
        };
        self.log(AuditEvent::Status(self.status));
    }

    fn revalidate(&mut self, current: TargetBinding, now: Instant) -> Result<(), Denial> {
        if !matches!(self.status, Status::Active | Status::Paused) {
            return self.reject(Denial::Inactive);
        }
        if self.target != current {
            self.stop(Status::Revoked);
            return self.reject(Denial::TargetChanged);
        }
        if now < self.last_clock {
            self.stop(Status::Revoked);
            return self.reject(Denial::ClockInvalid);
        }
        self.last_clock = now;
        if now >= self.expires {
            self.stop(Status::Expired);
            return self.reject(Denial::Expired);
        }
        Ok(())
    }

    fn active(&mut self, current: TargetBinding, now: Instant) -> Result<(), Denial> {
        self.revalidate(current, now)?;
        if self.status != Status::Active {
            return self.reject(Denial::Inactive);
        }
        Ok(())
    }

    pub(super) fn run_id(&self) -> NonZeroU64 {
        self.run
    }

    /// A new task owns a fresh grant, never an approval or partially used
    /// session inherited from another task.
    pub(super) fn check_new_runtime(
        &mut self,
        current: TargetBinding,
        now: Instant,
    ) -> Result<(), Denial> {
        self.active(current, now)?;
        if self.last_request != 0 || self.pending.is_some() || self.in_flight.is_some() {
            return self.reject(Denial::InvalidGrant);
        }
        Ok(())
    }

    /// App-owned runtime heartbeat while no tool call is being dispatched.
    /// Rechecks the existing grant; cannot create or extend authority.
    pub(super) fn check_live(
        &mut self,
        current: TargetBinding,
        now: Instant,
    ) -> Result<(), Denial> {
        self.active(current, now)
    }

    /// Creates at most one pending request. All proposals, including rejected
    /// ones, consume a step; repeated requests cannot replenish the budget.
    pub fn propose(
        &mut self,
        current: TargetBinding,
        request: Request,
        now: Instant,
    ) -> Result<Challenge, Denial> {
        self.active(current, now)?;
        if self.steps_left == 0 {
            return self.reject(Denial::StepLimit);
        }
        self.steps_left -= 1;
        self.log(AuditEvent::Proposed(request.action.class()));
        if request.id.get() <= self.last_request {
            return self.reject(Denial::Replay);
        }
        self.last_request = request.id.get();
        if self.pending.is_some() || self.in_flight.is_some() {
            return self.reject(Denial::Busy);
        }
        if request.target != self.target {
            return self.reject(Denial::ForeignTarget);
        }
        if request.output_limit == 0
            || request.output_limit > MAX_STEP_OUTPUT
            || u64::from(request.output_limit) > self.output_left
        {
            return self.reject(Denial::OutputLimit);
        }
        if matches!(&request.action, Action::ReadFile { max_bytes, .. } if *max_bytes > request.output_limit)
        {
            return self.reject(Denial::OutputLimit);
        }
        if !self.rules.iter().any(|rule| rule.allows(&request.action))
            || (request.action.class().is_mutation()
                && (self.mode == Mode::Observe || self.target.environment == Environment::Unknown))
        {
            return self.reject(Denial::NotGranted);
        }
        // Only one narrow, idempotent, non-overwriting class may be
        // preapproved, and only on explicitly authorized development/test.
        let approval_required = request.action.class().is_mutation()
            && !(self.mode == Mode::ScopedAutomation
                && self.target.environment.allows_scoped_automation()
                && request.action.class() == OperationClass::EnsureScratchDirectory);
        let challenge = Challenge {
            run: self.run,
            request,
            approval_required,
        };
        self.pending = Some(Pending {
            challenge: challenge.clone(),
            approved_at: None,
        });
        Ok(challenge)
    }

    /// Trusted UI approval/denial. Provider results cannot call this method.
    /// A denial consumes the proposal and never becomes authorization.
    pub fn review(
        &mut self,
        current: TargetBinding,
        challenge: &Challenge,
        approve: bool,
        now: Instant,
    ) -> Result<(), Denial> {
        self.active(current, now)?;
        let Some(pending) = self.pending.as_mut().filter(|p| &p.challenge == challenge) else {
            return self.reject(Denial::StaleChallenge);
        };
        if !approve {
            self.pending = None;
            return self.reject(Denial::UserDenied);
        }
        if !challenge.approval_required || pending.approved_at.is_some() {
            return self.reject(Denial::Replay);
        }
        pending.approved_at = Some(now);
        self.log(AuditEvent::Approved(challenge.request.action.class()));
        Ok(())
    }

    /// A change to the reviewed draft (even on the same target) discards its
    /// pending approvals before the trusted UI presents a replacement.
    pub fn withdraw(&mut self, current: TargetBinding, now: Instant) -> Result<(), Denial> {
        self.active(current, now)?;
        if self.in_flight.is_some() {
            return self.reject(Denial::Busy);
        }
        if let Some(pending) = self.pending.take() {
            self.log(AuditEvent::Withdrawn(
                pending.challenge.request.action.class(),
            ));
        }
        Ok(())
    }

    /// The application performs a final target/clock check immediately before
    /// consuming the exact reviewed arguments. Reserve the requested maximum
    /// output without refund; actual execution remains out of scope.
    pub fn begin(
        &mut self,
        current: TargetBinding,
        challenge: &Challenge,
        now: Instant,
    ) -> Result<DispatchTicket, Denial> {
        self.active(current, now)?;
        let Some(pending) = self.pending.as_ref().filter(|p| &p.challenge == challenge) else {
            return self.reject(Denial::StaleChallenge);
        };
        if challenge.approval_required {
            let Some(approved) = pending.approved_at else {
                return self.reject(Denial::ApprovalRequired);
            };
            if now.duration_since(approved) >= APPROVAL_LIFETIME {
                self.pending = None;
                return self.reject(Denial::ApprovalExpired);
            }
        }
        let reserved = u64::from(challenge.request.output_limit);
        if reserved > self.output_left {
            self.pending = None;
            return self.reject(Denial::OutputLimit);
        }
        self.output_left -= reserved;
        self.pending = None;
        self.in_flight = Some(challenge.clone());
        self.log(AuditEvent::Dispatched(challenge.request.action.class()));
        Ok(DispatchTicket(challenge.clone()))
    }

    /// Check a ticket under the owning broker's lifecycle boundary before
    /// transport use or any commit point. Cancellation, expiry, reconnect or
    /// takeover can invalidate a previously admitted ticket. This function is
    /// not a transport lock; actual dispatch must serialize with revocation.
    pub fn check_dispatch(
        &mut self,
        current: TargetBinding,
        ticket: &DispatchTicket,
        now: Instant,
    ) -> Result<(), Denial> {
        self.active(current, now)?;
        if self.in_flight.as_ref() != Some(&ticket.0) {
            return self.reject(Denial::StaleChallenge);
        }
        Ok(())
    }

    /// Report only application-verified terminal outcomes. Oversized output
    /// is a boundary violation, not a successful result.
    pub fn settle(
        &mut self,
        current: TargetBinding,
        ticket: DispatchTicket,
        outcome: Outcome,
        output_bytes: u32,
        now: Instant,
    ) -> Result<(), Denial> {
        self.check_dispatch(current, &ticket, now)?;
        if output_bytes > ticket.0.request.output_limit {
            self.stop(Status::Uncertain);
            return self.reject(Denial::OutputExceeded);
        }
        self.in_flight = None;
        self.log(AuditEvent::Settled(
            ticket.0.request.action.class(),
            outcome,
        ));
        if outcome == Outcome::Uncertain {
            self.stop(Status::Uncertain);
        }
        Ok(())
    }

    pub fn pause(&mut self) {
        if self.status == Status::Active {
            self.stop(Status::Paused);
        }
    }

    /// Resume only the existing paused target and remaining budget. No
    /// pending approval survives pausing, and no in-flight pause can resume.
    pub fn resume(&mut self, current: TargetBinding, now: Instant) -> Result<(), Denial> {
        self.revalidate(current, now)?;
        if self.status != Status::Paused {
            return self.reject(Denial::Inactive);
        }
        self.status = Status::Active;
        self.log(AuditEvent::Status(Status::Active));
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.stop(Status::Cancelled);
    }

    pub fn revoke(&mut self) {
        self.stop(Status::Revoked);
    }

    pub fn manual_takeover(&mut self) {
        self.stop(Status::TakenOver);
    }

    /// Ends a quiescent run; not a claim that its goal was achieved.
    pub fn complete(&mut self, current: TargetBinding, now: Instant) -> Result<(), Denial> {
        self.active(current, now)?;
        if self.pending.is_some() || self.in_flight.is_some() {
            return self.reject(Denial::Busy);
        }
        self.stop(Status::Completed);
        Ok(())
    }
}

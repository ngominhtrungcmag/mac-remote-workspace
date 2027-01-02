//! Provider-neutral task coordinator, exercised only by synthetic typed events.
//! No process/network I/O, provider parser, remote tool executor or credentials.
//! See docs/adr/agent-task-runtime.md. Existing draft providers remain separate.

use super::delegation::{
    Action, Challenge, Denial, DispatchTicket, OperationClass, Outcome, Request, RunPolicy, Status,
    TargetBinding,
};
use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

pub const TASK_PROTOCOL_VERSION: u8 = 1;
const MAX_PLAN_STEPS: usize = 32;
const MAX_OFFERED_CLASSES: usize = 16;
const MAX_FRAMES_PER_TURN: u16 = 64;
const MAX_EVENTS: usize = 1024;
const MAX_PROVIDER_TURNS: u16 = 128;
const MAX_DURATION: Duration = Duration::from_secs(30 * 60);
const MAX_INPUT_TOKENS: u64 = 128_000;
const MAX_OUTPUT_TOKENS: u64 = 32_000;

/// Trusted app selection, not a self-declared provider capability. Only
/// synthetic fixtures are implemented; no real provider can be activated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderChoice {
    Fixture,
    OnDevice,
    LocalModel,
    ExternalAcp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offer {
    pub protocol_version: u8,
    pub operations: Vec<OperationClass>,
    pub cancellation: bool,
    pub usage_reports: bool,
}

impl Offer {
    fn compatible(&self) -> bool {
        self.protocol_version == TASK_PROTOCOL_VERSION
            && self.cancellation
            && self.usage_reports
            && !self.operations.is_empty()
            && self.operations.len() <= MAX_OFFERED_CLASSES
            && self
                .operations
                .iter()
                .enumerate()
                .all(|(i, class)| !self.operations[..i].contains(class))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

impl Tokens {
    fn nonzero(self) -> bool {
        self.input > 0 && self.output > 0
    }

    fn fits(self, limit: Self) -> bool {
        self.input <= limit.input && self.output <= limit.output
    }

    fn add(self, other: Self) -> Self {
        // All values are capped by the validated per-run ceilings.
        Self {
            input: self.input + other.input,
            output: self.output + other.output,
        }
    }

    fn subtract(self, other: Self) -> Self {
        Self {
            input: self.input - other.input,
            output: self.output - other.output,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub duration: Duration,
    pub provider_turns: u16,
    pub tokens: Tokens,
}

impl Limits {
    fn valid(self) -> bool {
        !self.duration.is_zero()
            && self.duration <= MAX_DURATION
            && self.provider_turns > 0
            && self.provider_turns <= MAX_PROVIDER_TURNS
            && self.tokens.nonzero()
            && self.tokens.fits(Tokens {
                input: MAX_INPUT_TOKENS,
                output: MAX_OUTPUT_TOKENS,
            })
    }
}

/// Reservation is a local budget, not a token count estimate or provider bill.
/// No refund based on an untrusted/absent usage report. Partial reports are
/// explicitly labelled; unknown reports remain None, never invented zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Usage {
    pub reserved: Tokens,
    pub reported: Option<Tokens>,
    pub partial: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderFailure {
    Unavailable,
    AuthenticationRequired,
    Failed,
    Restarted,
}

/// One typed record at a time from an adapter. Wire framing, strict JSON
/// decoding, string/byte quotas and provider authentication are future work,
/// not inferred from a typed value. No method accepts an arbitrary tool name,
/// shell command, path to a local executable, or permission/approval event.
///
/// Provider frames cannot grant/approve a mutation or verify its outcome:
/// ```compile_fail
/// use workspace_core::ai::task_runtime::ProviderEvent;
/// let _ = ProviderEvent::Approve;
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderEvent {
    Usage(Tokens), // cumulative within this turn
    Plan(Vec<OperationClass>),
    Tool {
        target: TargetBinding,
        action: Action,
        output_limit: u32,
    },
    Complete,
    Failure(ProviderFailure),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub run: NonZeroU64,
    pub instance: NonZeroU64,
    pub turn: NonZeroU64,
    pub sequence: u16,
    pub event: ProviderEvent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Planning,
    Ready,
    AwaitingApproval,
    ReadyToDispatch,
    Acting,
    Verifying,
    Completing,
    Completed,
    Cancelled,
    TakenOver,
    Failed,
    Uncertain,
}

impl Phase {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Cancelled | Self::TakenOver | Self::Failed | Self::Uncertain
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    UnsupportedProvider,
    IncompatibleOffer,
    InvalidBudget,
    InvalidState,
    Deadline,
    ProviderRestarted,
    MalformedStream,
    TokenBudget,
    TurnBudget,
    ProviderUnavailable,
    AuthenticationRequired,
    ProviderFailed,
    DispatchRejected,
    Policy(Denial),
}

/// Metadata-only UI stream. Detailed action review is read separately from
/// the immutable pending challenge by the trusted UI; never log it or raw
/// observations. These events cannot grant any authority themselves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    ProviderSelected(ProviderChoice),
    TurnReserved {
        turn: NonZeroU64,
        tokens: Tokens,
    },
    UsageReported(Usage),
    Plan(Vec<OperationClass>),
    ToolProposed {
        class: OperationClass,
        approval_required: bool,
    },
    ToolRejected(Denial),
    Approved(OperationClass),
    ActionReserved(OperationClass),
    Observed {
        bytes: u32,
    },
    Verified(Outcome),
    CompletionProposed,
    Terminal {
        phase: Phase,
        error: Option<Error>,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub struct EventBatch {
    /// UI must refresh its state snapshot if older events were evicted.
    pub dropped: u64,
    pub events: Vec<Event>,
}

struct ActiveTurn {
    id: NonZeroU64,
    reserved: Tokens,
    reported: Option<Tokens>,
    sequence: u16,
}

pub struct TaskRuntime {
    grant: RunPolicy,
    run: NonZeroU64,
    instance: NonZeroU64,
    operations: Vec<OperationClass>,
    phase: Phase,
    deadline: Instant,
    turns_left: u16,
    tokens_left: Tokens,
    reserved: Tokens,
    reported: Option<Tokens>,
    partial_usage: bool,
    next_turn: u64,
    next_request: u64,
    turn: Option<ActiveTurn>,
    pending: Option<Challenge>,
    action: Option<DispatchTicket>,
    observed_bytes: Option<u32>,
    events: VecDeque<Event>,
    dropped: u64,
}

impl TaskRuntime {
    /// The runtime owns a pre-existing grant; never synthesizes one from a
    /// provider offer. Only the fake/test selection can negotiate a stream.
    /// No desktop call-site starts delegated runs today.
    pub fn new(
        mut grant: RunPolicy,
        current: TargetBinding,
        choice: ProviderChoice,
        instance: NonZeroU64,
        offer: Offer,
        limits: Limits,
        now: Instant,
    ) -> Result<Self, Error> {
        if choice != ProviderChoice::Fixture {
            return Err(Error::UnsupportedProvider);
        }
        if !offer.compatible() {
            return Err(Error::IncompatibleOffer);
        }
        if !limits.valid() {
            return Err(Error::InvalidBudget);
        }
        let deadline = now
            .checked_add(limits.duration)
            .ok_or(Error::InvalidBudget)?;
        grant
            .check_new_runtime(current, now)
            .map_err(Error::Policy)?;
        let run = grant.run_id();
        Ok(Self {
            grant,
            run,
            instance,
            operations: offer.operations,
            phase: Phase::Planning,
            deadline,
            turns_left: limits.provider_turns,
            tokens_left: limits.tokens,
            reserved: Tokens::default(),
            reported: None,
            partial_usage: false,
            next_turn: 0,
            next_request: 0,
            turn: None,
            pending: None,
            action: None,
            observed_bytes: None,
            events: VecDeque::from([Event::ProviderSelected(choice)]),
            dropped: 0,
        })
    }

    pub fn run_id(&self) -> NonZeroU64 {
        self.run
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn pending(&self) -> Option<&Challenge> {
        self.pending.as_ref()
    }

    /// Trusted application review/transport view, not provider-facing data.
    pub fn action_request(&self) -> Option<&Request> {
        self.action.as_ref().map(DispatchTicket::request)
    }

    pub fn usage(&self) -> Usage {
        Usage {
            reserved: self.reserved,
            reported: self.reported,
            partial: self.partial_usage || self.turn.is_some(),
        }
    }

    pub fn drain_events(&mut self) -> EventBatch {
        EventBatch {
            dropped: std::mem::take(&mut self.dropped),
            events: self.events.drain(..).collect(),
        }
    }

    fn emit(&mut self, event: Event) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back(event);
    }

    fn finish_turn(&mut self, interrupted: bool) {
        if let Some(turn) = self.turn.take() {
            self.partial_usage |= interrupted || turn.reported.is_none();
            self.emit(Event::UsageReported(self.usage()));
        }
    }

    fn terminate(&mut self, phase: Phase, error: Option<Error>) {
        if self.phase.terminal() {
            return;
        }
        self.finish_turn(true);
        self.pending = None;
        self.action = None;
        self.observed_bytes = None;
        self.phase = if self.grant.status() == Status::Uncertain {
            Phase::Uncertain
        } else {
            phase
        };
        self.emit(Event::Terminal {
            phase: self.phase,
            error,
        });
    }

    fn fail<T>(&mut self, error: Error) -> Result<T, Error> {
        self.grant.revoke();
        self.terminate(Phase::Failed, Some(error));
        Err(error)
    }

    /// App-owned heartbeat also runs during model/approval waits; no automatic
    /// resume after expiry, target change, provider restart or cancellation.
    pub fn check_live(&mut self, current: TargetBinding, now: Instant) -> Result<(), Error> {
        if self.phase.terminal() {
            return Err(Error::InvalidState);
        }
        if now >= self.deadline {
            return self.fail(Error::Deadline);
        }
        if let Err(error) = self.grant.check_live(current, now) {
            return self.fail(Error::Policy(error));
        }
        Ok(())
    }

    /// Reserve budget before admitting any model turn. A real provider must
    /// enforce these ceilings at its actual request/stream boundary; this
    /// coordinator does not perform a provider request.
    pub fn reserve_turn(
        &mut self,
        current: TargetBinding,
        max_tokens: Tokens,
        now: Instant,
    ) -> Result<NonZeroU64, Error> {
        self.check_live(current, now)?;
        if self.turn.is_some() || !matches!(self.phase, Phase::Planning | Phase::Ready) {
            return Err(Error::InvalidState);
        }
        if self.turns_left == 0 {
            return self.fail(Error::TurnBudget);
        }
        if !max_tokens.nonzero() || !max_tokens.fits(self.tokens_left) {
            return self.fail(Error::TokenBudget);
        }
        self.turns_left -= 1;
        self.tokens_left = self.tokens_left.subtract(max_tokens);
        self.reserved = self.reserved.add(max_tokens);
        self.next_turn += 1;
        let id = NonZeroU64::new(self.next_turn).expect("bounded positive turn");
        self.turn = Some(ActiveTurn {
            id,
            reserved: max_tokens,
            reported: None,
            sequence: 0,
        });
        self.emit(Event::TurnReserved {
            turn: id,
            tokens: max_tokens,
        });
        Ok(id)
    }

    /// Typed stream ingress. Each turn consists of ordered optional cumulative
    /// usage updates, then exactly one terminal plan/tool/complete/failure
    /// record. Out-of-order, duplicate, foreign or over-budget records stop the
    /// run. Adapters must normalize their own wire ordering before this API.
    pub fn receive(
        &mut self,
        current: TargetBinding,
        frame: Frame,
        now: Instant,
    ) -> Result<(), Error> {
        self.check_live(current, now)?;
        if frame.run != self.run {
            return self.fail(Error::MalformedStream);
        }
        if frame.instance != self.instance {
            return self.fail(Error::ProviderRestarted);
        }
        let Some(turn) = self.turn.as_mut() else {
            return self.fail(Error::MalformedStream);
        };
        if frame.turn != turn.id
            || frame.sequence != turn.sequence + 1
            || frame.sequence > MAX_FRAMES_PER_TURN
        {
            return self.fail(Error::MalformedStream);
        }
        turn.sequence = frame.sequence;
        match frame.event {
            ProviderEvent::Usage(usage) => {
                let previous = turn.reported.unwrap_or_default();
                if !previous.fits(usage) {
                    return self.fail(Error::MalformedStream);
                }
                if !usage.fits(turn.reserved) {
                    return self.fail(Error::TokenBudget);
                }
                self.reported = Some(
                    self.reported
                        .unwrap_or_default()
                        .add(usage.subtract(previous)),
                );
                turn.reported = Some(usage);
                self.emit(Event::UsageReported(self.usage()));
            }
            ProviderEvent::Plan(plan) => {
                if self.phase != Phase::Planning
                    || plan.is_empty()
                    || plan.len() > MAX_PLAN_STEPS
                    || !plan.iter().all(|class| self.operations.contains(class))
                {
                    return self.fail(Error::MalformedStream);
                }
                self.finish_turn(false);
                self.phase = Phase::Ready;
                self.emit(Event::Plan(plan));
            }
            ProviderEvent::Tool {
                target,
                action,
                output_limit,
            } => {
                if self.phase != Phase::Ready || !self.operations.contains(&action.class()) {
                    return self.fail(Error::MalformedStream);
                }
                self.finish_turn(false);
                let class = action.class();
                self.next_request += 1;
                let id = NonZeroU64::new(self.next_request).expect("bounded positive request");
                match self.grant.propose(
                    current,
                    Request {
                        id,
                        target,
                        action,
                        output_limit,
                    },
                    now,
                ) {
                    Ok(challenge) => {
                        let approval_required = challenge.approval_required();
                        self.pending = Some(challenge);
                        self.phase = if approval_required {
                            Phase::AwaitingApproval
                        } else {
                            Phase::ReadyToDispatch
                        };
                        self.emit(Event::ToolProposed {
                            class,
                            approval_required,
                        });
                    }
                    Err(
                        reason @ (Denial::NotGranted | Denial::ForeignTarget | Denial::OutputLimit),
                    ) => {
                        // No action happened; the next explicit budgeted turn
                        // may consider a safe alternative, never raise scope.
                        self.emit(Event::ToolRejected(reason));
                    }
                    Err(reason) => return self.fail(Error::Policy(reason)),
                }
            }
            ProviderEvent::Complete => {
                if self.phase != Phase::Ready {
                    return self.fail(Error::MalformedStream);
                }
                self.finish_turn(false);
                self.phase = Phase::Completing;
                self.emit(Event::CompletionProposed);
            }
            ProviderEvent::Failure(failure) => {
                let error = match failure {
                    ProviderFailure::Unavailable => Error::ProviderUnavailable,
                    ProviderFailure::AuthenticationRequired => Error::AuthenticationRequired,
                    ProviderFailure::Failed => Error::ProviderFailed,
                    ProviderFailure::Restarted => Error::ProviderRestarted,
                };
                return self.fail(error);
            }
        }
        Ok(())
    }

    /// A separate trusted UI action, never a provider frame.
    pub fn human_review(
        &mut self,
        current: TargetBinding,
        challenge: &Challenge,
        approve: bool,
        now: Instant,
    ) -> Result<(), Error> {
        self.check_live(current, now)?;
        if self.phase != Phase::AwaitingApproval || self.pending.as_ref() != Some(challenge) {
            return Err(Error::InvalidState);
        }
        match self.grant.review(current, challenge, approve, now) {
            Ok(()) => {
                self.phase = Phase::ReadyToDispatch;
                self.emit(Event::Approved(challenge.request().action.class()));
                Ok(())
            }
            Err(Denial::UserDenied) => {
                self.pending = None;
                self.phase = Phase::Ready;
                self.emit(Event::ToolRejected(Denial::UserDenied));
                Ok(())
            }
            Err(error) => self.fail(Error::Policy(error)),
        }
    }

    /// Editing arguments never changes an already reviewed challenge.
    pub fn discard_proposal(&mut self, current: TargetBinding, now: Instant) -> Result<(), Error> {
        self.check_live(current, now)?;
        if !matches!(self.phase, Phase::AwaitingApproval | Phase::ReadyToDispatch) {
            return Err(Error::InvalidState);
        }
        self.grant.withdraw(current, now).map_err(Error::Policy)?;
        self.pending = None;
        self.phase = Phase::Ready;
        self.emit(Event::ToolRejected(Denial::UserDenied));
        Ok(())
    }

    /// Pure reservation only: this does not execute a remote operation.
    pub fn reserve_action(
        &mut self,
        current: TargetBinding,
        challenge: &Challenge,
        now: Instant,
    ) -> Result<(), Error> {
        self.check_live(current, now)?;
        if self.phase != Phase::ReadyToDispatch || self.pending.as_ref() != Some(challenge) {
            return Err(Error::InvalidState);
        }
        match self.grant.begin(current, challenge, now) {
            Ok(ticket) => {
                self.action = Some(ticket);
                self.pending = None;
                self.phase = Phase::Acting;
                self.emit(Event::ActionReserved(challenge.request().action.class()));
                Ok(())
            }
            Err(error) => self.fail(Error::Policy(error)),
        }
    }

    /// Trusted transport coordinator must use this at real dispatch/commit
    /// points under its cancellation lock. No live executor exists here.
    pub fn check_action(&mut self, current: TargetBinding, now: Instant) -> Result<(), Error> {
        self.check_live(current, now)?;
        let Some(ticket) = self.action.as_ref() else {
            return Err(Error::InvalidState);
        };
        if let Err(error) = self.grant.check_dispatch(current, ticket, now) {
            return self.fail(Error::Policy(error));
        }
        Ok(())
    }

    /// Trusted application observes bounded output metadata. Observation is
    /// not verified success; no text/result bytes are accepted into this
    /// event stream. The real decoder must bound bytes *before* allocation.
    pub fn observe(
        &mut self,
        current: TargetBinding,
        bytes: u32,
        now: Instant,
    ) -> Result<(), Error> {
        if self.phase != Phase::Acting {
            return Err(Error::InvalidState);
        }
        self.check_action(current, now)?;
        if bytes
            > self
                .action
                .as_ref()
                .expect("checked ticket")
                .request()
                .output_limit
        {
            return self.fail(Error::Policy(Denial::OutputExceeded));
        }
        self.observed_bytes = Some(bytes);
        self.phase = Phase::Verifying;
        self.emit(Event::Observed { bytes });
        Ok(())
    }

    /// Effect/result verification is an application-owned event, never a
    /// provider claim. An uncertain result is terminal, not an automatic retry.
    pub fn verify(
        &mut self,
        current: TargetBinding,
        outcome: Outcome,
        now: Instant,
    ) -> Result<(), Error> {
        if self.phase != Phase::Verifying {
            return Err(Error::InvalidState);
        }
        self.check_action(current, now)?;
        let ticket = self.action.take().expect("checked ticket");
        let bytes = self
            .observed_bytes
            .take()
            .expect("observed before verification");
        if let Err(error) = self.grant.settle(current, ticket, outcome, bytes, now) {
            return self.fail(Error::Policy(error));
        }
        self.emit(Event::Verified(outcome));
        if outcome == Outcome::Uncertain {
            self.terminate(Phase::Uncertain, None);
        } else {
            self.phase = Phase::Ready;
        }
        Ok(())
    }

    /// Separate trusted application completion review. A provider's
    /// Complete message alone never completes the run. The future controller
    /// must verify goal evidence before accepting success.
    pub fn confirm_completion(
        &mut self,
        current: TargetBinding,
        goal_verified: bool,
        now: Instant,
    ) -> Result<(), Error> {
        self.check_live(current, now)?;
        if self.phase != Phase::Completing {
            return Err(Error::InvalidState);
        }
        if !goal_verified {
            self.phase = Phase::Ready;
            return Ok(());
        }
        if let Err(error) = self.grant.complete(current, now) {
            return self.fail(Error::Policy(error));
        }
        self.terminate(Phase::Completed, None);
        Ok(())
    }

    /// Cancellation of the pure lifecycle. The real controller must cancel
    /// and reap an actual worker separately before claiming teardown.
    pub fn cancel(&mut self) {
        self.grant.cancel();
        self.terminate(Phase::Cancelled, None);
    }

    pub fn manual_takeover(&mut self) {
        self.grant.manual_takeover();
        self.terminate(Phase::TakenOver, None);
    }

    /// Reject invalid application dispatch admission; no new permissions.
    pub(super) fn reject_dispatch(&mut self) {
        if !self.phase.terminal() {
            let _: Result<(), Error> = self.fail(Error::DispatchRejected);
        }
    }

    /// Application-owned worker loss/restart notification. Never reconnect or
    /// switch to another provider under this grant.
    pub fn provider_lost(&mut self) {
        if !self.phase.terminal() {
            let _: Result<(), Error> = self.fail(Error::ProviderRestarted);
        }
    }
}

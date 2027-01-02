//! In-process synthetic read-only observation broker and reviewed runbook plans.
//!
//! No network, SSH/RDP/PTY, process, credential, filesystem or provider access.
//! Existing RunPolicy and TaskRuntime decide all authority. No actual write,
//! command execution or production dispatch is implemented here.

use super::{
    delegation::{
        Action, Environment, LogWindow, OperationClass, Outcome, RemotePath, Request, ServiceName,
        TargetBinding,
    },
    task_runtime::{Error as RuntimeError, Phase, TaskRuntime},
};
use std::{
    collections::VecDeque,
    num::{NonZeroU16, NonZeroU64},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const RUNBOOK_VERSION: u8 = 1;
const MAX_FIXTURE_STEPS: usize = 256;
const MAX_SAMPLE_BYTES: usize = 64 * 1024;
const MAX_FIXTURE_BYTES: usize = 1024 * 1024;
/// Conservative fixed reservation for the small scalar observation envelope.
/// Synthetic sample bytes are counted independently, not as model tokens.
pub(super) const OBSERVATION_METADATA_BYTES: u32 = 128;
const MAX_OBSERVATION_DURATION: Duration = Duration::from_secs(5);
const RUNBOOK_OUTPUT_LIMIT: u32 = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionState {
    Connected,
    Disconnected,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceState {
    Running,
    Inactive,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Regular,
    Directory,
    Symlink, // metadata only: never follow the target
    Other,
}

/// Read-only scalar metadata. No arbitrary strings, usernames, endpoint
/// addresses, command text, log lines, file contents or credential bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Evidence {
    Session(SessionState),
    Dns {
        resolved_addresses: u8,
    },
    Tcp {
        reachable: bool,
        elapsed_ms: u32,
    },
    Disk {
        total_bytes: u64,
        available_bytes: u64,
    },
    Memory {
        total_bytes: u64,
        available_bytes: u64,
    },
    Service(ServiceState),
    Logs {
        observed_lines: u16,
        warnings: u16,
        errors: u16,
        truncated: bool,
    },
    FileMetadata {
        kind: FileKind,
        size_bytes: u64,
        revision: [u8; 32],
    },
}

impl Evidence {
    fn matches(&self, action: &Action, elapsed: Duration) -> bool {
        match (self, action) {
            (Self::Session(_), Action::ObserveSession) => true,
            (Self::Dns { resolved_addresses }, Action::ObserveDns) => *resolved_addresses <= 32,
            (Self::Tcp { elapsed_ms, .. }, Action::ObserveTcp { .. }) => {
                *elapsed_ms <= 5000 && u128::from(*elapsed_ms) <= elapsed.as_millis()
            }
            (
                Self::Disk {
                    total_bytes,
                    available_bytes,
                },
                Action::ObserveDisk { .. },
            )
            | (
                Self::Memory {
                    total_bytes,
                    available_bytes,
                },
                Action::ObserveMemory,
            ) => *total_bytes > 0 && available_bytes <= total_bytes,
            (Self::Service(_), Action::ObserveService { .. }) => true,
            (
                Self::Logs {
                    observed_lines,
                    warnings,
                    errors,
                    ..
                },
                Action::ObserveLogWindow { window },
            ) => {
                *observed_lines <= window.max_lines()
                    && u32::from(*warnings) + u32::from(*errors) <= u32::from(*observed_lines)
            }
            (Self::FileMetadata { .. }, Action::ObserveFileMetadata { .. }) => true,
            _ => false,
        }
    }
}

fn observation(action: &Action) -> bool {
    matches!(
        action,
        Action::ObserveSession
            | Action::ObserveDns
            | Action::ObserveTcp { .. }
            | Action::ObserveDisk { .. }
            | Action::ObserveMemory
            | Action::ObserveService { .. }
            | Action::ObserveLogWindow { .. }
            | Action::ObserveFileMetadata { .. }
    )
}

fn fixture_environment(target: TargetBinding) -> bool {
    matches!(
        target.environment,
        Environment::Development | Environment::Test
    )
}

/// Observed fixture status is distinct from verification. A successful exit
/// with mismatched/invalid evidence is uncertain; observing a failed service
/// accurately is not the same thing as observing successful recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedStatus {
    Exit(i32),
    ConnectionLost,
    TimedOut,
}

/// Synthetic bytes test output caps and the untrusted-data boundary. No
/// Debug implementation or raw-output getter; the broker discards them.
pub struct FixtureReply {
    pub status: ObservedStatus,
    pub elapsed: Duration,
    pub evidence: Option<Evidence>,
    pub synthetic_output: Vec<u8>,
    pub cancel_after_admission: bool,
}

pub struct FixtureStep {
    pub run: NonZeroU64,
    pub request: Request,
    pub reply: FixtureReply,
}

/// Only the closed fixture dispatcher exists. There is no pluggable callback,
/// subprocess, shell string, provider client or live remote adapter.
pub struct FixtureBroker {
    steps: VecDeque<FixtureStep>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Receipt {
    run: NonZeroU64,
    request: Request,
    status: ObservedStatus,
    verification: Outcome,
    elapsed: Duration,
    charged_bytes: u32,
    evidence: Option<Evidence>,
}

impl Receipt {
    pub fn run(&self) -> NonZeroU64 {
        self.run
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn status(&self) -> ObservedStatus {
        self.status
    }
    pub fn verification(&self) -> Outcome {
        self.verification
    }
    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }
    pub fn charged_bytes(&self) -> u32 {
        self.charged_bytes
    }
    pub fn evidence(&self) -> Option<&Evidence> {
        self.evidence.as_ref()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrokerError {
    InvalidFixture,
    UnsupportedAction,
    UnsupportedEnvironment,
    NoPending,
    Mismatch,
    Cancelled,
    Runtime(RuntimeError),
}

impl From<RuntimeError> for BrokerError {
    fn from(error: RuntimeError) -> Self {
        Self::Runtime(error)
    }
}

impl FixtureBroker {
    pub fn new(steps: Vec<FixtureStep>) -> Result<Self, BrokerError> {
        if steps.is_empty() || steps.len() > MAX_FIXTURE_STEPS {
            return Err(BrokerError::InvalidFixture);
        }
        let mut total = 0_usize;
        let first = &steps[0];
        for (index, step) in steps.iter().enumerate() {
            if step.run != first.run
                || step.request.target != first.request.target
                || step.request.id.get() != index as u64 + 1
            {
                return Err(BrokerError::InvalidFixture);
            }
            let bytes = step.reply.synthetic_output.len();
            if bytes > MAX_SAMPLE_BYTES {
                return Err(BrokerError::InvalidFixture);
            }
            total += bytes + OBSERVATION_METADATA_BYTES as usize;
            if total > MAX_FIXTURE_BYTES {
                return Err(BrokerError::InvalidFixture);
            }
        }
        Ok(Self {
            steps: steps.into(),
        })
    }

    /// The trusted application owns the live current target and cancellation
    /// token. The provider only proposed a typed action through TaskRuntime.
    /// A script step is consumed exactly once, after policy admission.
    pub fn dispatch_next(
        &mut self,
        runtime: &mut TaskRuntime,
        current: TargetBinding,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Receipt, BrokerError> {
        let result = self.dispatch_one(runtime, current, now, cancelled);
        if matches!(
            runtime.phase(),
            Phase::Cancelled
                | Phase::TakenOver
                | Phase::Failed
                | Phase::Uncertain
                | Phase::Completed
        ) {
            // No leftover scripted data or authority may be reused after stop.
            self.steps.clear();
        }
        result
    }

    fn dispatch_one(
        &mut self,
        runtime: &mut TaskRuntime,
        current: TargetBinding,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Receipt, BrokerError> {
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(BrokerError::Cancelled);
        }
        runtime.check_live(current, now)?;
        if !fixture_environment(current) {
            runtime.reject_dispatch();
            return Err(BrokerError::UnsupportedEnvironment);
        }
        if runtime.phase() != Phase::ReadyToDispatch {
            return Err(BrokerError::NoPending);
        }
        let challenge = runtime.pending().ok_or(BrokerError::NoPending)?.clone();
        let request = challenge.request();
        if !observation(&request.action) {
            runtime.reject_dispatch();
            return Err(BrokerError::UnsupportedAction);
        }
        let run = runtime.run_id();
        if !self
            .steps
            .front()
            .is_some_and(|step| step.run == run && step.request == *request)
        {
            runtime.reject_dispatch();
            return Err(BrokerError::Mismatch);
        }

        runtime.reserve_action(current, &challenge, now)?;
        runtime.check_action(current, now)?;
        let step = self.steps.pop_front().expect("verified script step");
        if step.reply.cancel_after_admission {
            // Deterministic fixture-only cancellation race; no remote worker.
            cancelled.store(true, Ordering::Release);
        }
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(BrokerError::Cancelled);
        }
        let Some(finish) = now.checked_add(step.reply.elapsed) else {
            runtime.reject_dispatch();
            return Err(BrokerError::InvalidFixture);
        };
        runtime.check_action(current, finish)?;

        // Only scalar metadata and the length of the actual synthetic bytes
        // enter the coordinator; never inspect or execute output instructions.
        let charged_bytes = OBSERVATION_METADATA_BYTES + step.reply.synthetic_output.len() as u32;
        runtime.observe(current, charged_bytes, finish)?;
        let outcome = if step.reply.elapsed > MAX_OBSERVATION_DURATION {
            Outcome::Uncertain
        } else {
            match (&step.reply.status, &step.reply.evidence) {
                (ObservedStatus::Exit(0), Some(evidence))
                    if evidence.matches(&request.action, step.reply.elapsed) =>
                {
                    Outcome::VerifiedSuccess
                }
                (ObservedStatus::Exit(code), None) if (1..=255).contains(code) => {
                    Outcome::KnownFailure
                }
                _ => Outcome::Uncertain,
            }
        };
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(BrokerError::Cancelled);
        }
        runtime.verify(current, outcome, finish)?;
        Ok(Receipt {
            run,
            request: step.request,
            status: step.reply.status,
            verification: outcome,
            elapsed: step.reply.elapsed,
            charged_bytes,
            evidence: if outcome == Outcome::VerifiedSuccess {
                step.reply.evidence
            } else {
                None
            },
        })
    }
}

/// Versioned local *plans*, not reusable authority. The trusted app previews
/// parameters and creates a separate task grant; the plan never adds rules
/// or executes anything by itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunbookParameters {
    ServiceInvestigation {
        service: ServiceName,
        port: NonZeroU16,
        window: LogWindow,
    },
    DiskUsageDiagnosis {
        mount: NonZeroU64,
    },
    ConfigurationValidation {
        path: RemotePath,
        service: ServiceName,
        expected_revision: [u8; 32],
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunbookStep {
    action: Action,
    output_limit: u32,
}

impl RunbookStep {
    pub fn action(&self) -> &Action {
        &self.action
    }
    pub fn output_limit(&self) -> u32 {
        self.output_limit
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunbookPlan {
    target: TargetBinding,
    steps: Vec<RunbookStep>,
    expected_revision: Option<[u8; 32]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunbookError {
    UnsupportedVersion,
    UnsupportedEnvironment,
    InvalidReceipt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coverage {
    Complete,
    Partial,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevisionCheck {
    Matched,
    Different,
    NotObserved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunbookSummary {
    /// Completeness of evidence collection, not a claim a service recovered.
    pub coverage: Coverage,
    pub verified_observations: usize,
    pub expected_observations: usize,
    /// Metadata revision comparison only; no content/syntax validation.
    pub revision: Option<RevisionCheck>,
}

impl RunbookPlan {
    pub fn new(
        version: u8,
        target: TargetBinding,
        parameters: RunbookParameters,
    ) -> Result<Self, RunbookError> {
        if version != RUNBOOK_VERSION {
            return Err(RunbookError::UnsupportedVersion);
        }
        if !fixture_environment(target) {
            return Err(RunbookError::UnsupportedEnvironment);
        }
        let mut actions = vec![Action::ObserveSession];
        let mut expected_revision = None;
        match parameters {
            RunbookParameters::ServiceInvestigation {
                service,
                port,
                window,
            } => {
                actions.extend([
                    Action::ObserveDns,
                    Action::ObserveTcp { port },
                    Action::ObserveService {
                        service: service.clone(),
                    },
                    Action::ObserveLogWindow { window },
                    Action::ObserveService { service },
                ]);
            }
            RunbookParameters::DiskUsageDiagnosis { mount } => {
                actions.extend([Action::ObserveDisk { mount }, Action::ObserveMemory]);
            }
            RunbookParameters::ConfigurationValidation {
                path,
                service,
                expected_revision: revision,
            } => {
                actions.extend([
                    Action::ObserveFileMetadata { path },
                    Action::ObserveService { service },
                ]);
                expected_revision = Some(revision);
            }
        }
        Ok(Self {
            target,
            steps: actions
                .into_iter()
                .map(|action| RunbookStep {
                    action,
                    output_limit: RUNBOOK_OUTPUT_LIMIT,
                })
                .collect(),
            expected_revision,
        })
    }

    pub fn version(&self) -> u8 {
        RUNBOOK_VERSION
    }
    pub fn target(&self) -> TargetBinding {
        self.target
    }
    pub fn steps(&self) -> &[RunbookStep] {
        &self.steps
    }
    pub fn operation_classes(&self) -> Vec<OperationClass> {
        self.steps.iter().map(|step| step.action.class()).collect()
    }

    /// Receipts must correlate to the reviewed plan, same run, precise
    /// target and increasing request sequence. Do not treat partial evidence
    /// or a provider's success claim as a verified goal.
    pub fn summarize(
        &self,
        run: NonZeroU64,
        receipts: &[Receipt],
    ) -> Result<RunbookSummary, RunbookError> {
        if receipts.len() > self.steps.len() {
            return Err(RunbookError::InvalidReceipt);
        }
        let mut last_request = 0;
        let mut verified = 0;
        let mut uncertain = false;
        let mut incomplete = false;
        let mut revision = self.expected_revision.map(|_| RevisionCheck::NotObserved);
        for (receipt, step) in receipts.iter().zip(&self.steps) {
            if uncertain
                || receipt.run != run
                || receipt.request.target != self.target
                || receipt.request.id.get() != last_request + 1
                || receipt.request.action != step.action
                || receipt.request.output_limit != step.output_limit
                || receipt.charged_bytes > step.output_limit
            {
                return Err(RunbookError::InvalidReceipt);
            }
            last_request = receipt.request.id.get();
            uncertain = receipt.verification == Outcome::Uncertain;
            if receipt.verification == Outcome::VerifiedSuccess {
                verified += 1;
                incomplete |= matches!(
                    receipt.evidence(),
                    Some(
                        Evidence::Logs {
                            truncated: true,
                            ..
                        } | Evidence::Session(SessionState::Unknown)
                            | Evidence::Service(ServiceState::Unknown)
                    )
                );
                if let (
                    Some(expected),
                    Some(Evidence::FileMetadata {
                        kind,
                        revision: observed,
                        ..
                    }),
                ) = (self.expected_revision, receipt.evidence())
                {
                    if *kind == FileKind::Regular {
                        revision = Some(if expected == *observed {
                            RevisionCheck::Matched
                        } else {
                            RevisionCheck::Different
                        });
                    } else {
                        incomplete = true;
                    }
                }
            }
        }
        Ok(RunbookSummary {
            coverage: if uncertain {
                Coverage::Uncertain
            } else if verified == self.steps.len() && !incomplete {
                Coverage::Complete
            } else {
                Coverage::Partial
            },
            verified_observations: verified,
            expected_observations: self.steps.len(),
            revision,
        })
    }
}

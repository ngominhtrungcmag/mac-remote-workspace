//! Reviewed, sequential multi-host fixture runbooks. No live provider, SSH,
//! process, filesystem, PTY, network, credential or mutation. Every selected
//! host needs an independent application-owned grant, never group authority.

use super::{
    broker::{
        BrokerError, Coverage, FixtureBroker, FixtureStep, OBSERVATION_METADATA_BYTES,
        RUNBOOK_VERSION, Receipt, RunbookParameters, RunbookPlan, RunbookSummary,
    },
    delegation::{Environment, Outcome, RunPolicy, TargetBinding},
    task_runtime::{
        Error as RuntimeError, Frame, Limits, Offer, Phase, ProviderChoice, ProviderEvent,
        TASK_PROTOCOL_VERSION, TaskRuntime, Tokens,
    },
};
use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_HOSTS: usize = 8;
const MAX_STEPS: usize = 48;
const MAX_BYTES: u64 = 64 * 1024;
const MAX_DURATION: Duration = Duration::from_secs(120);
const FIXTURE_TURN: Tokens = Tokens {
    input: 1,
    output: 1,
};

/// Only versioned built-in read-only templates. Export describes a reusable
/// template, never resolved identities, chosen parameters, authority, results
/// or arbitrary shell. Import rebinds all inputs and obtains new grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Template {
    ServiceHealth,
    DiskHealth,
    ConfigurationRevision,
}

impl Template {
    pub fn export(self) -> &'static str {
        match self {
            Self::ServiceHealth => "remote-workspace/runbook/v1\nservice-health\n",
            Self::DiskHealth => "remote-workspace/runbook/v1\ndisk-health\n",
            Self::ConfigurationRevision => "remote-workspace/runbook/v1\nconfiguration-revision\n",
        }
    }

    /// Strict allowlist, no free-form parser, interpolation or dynamic step.
    /// Unknown versions, extra lines, malformed UTF-8 and payloads fail closed.
    pub fn import(input: &[u8]) -> Result<Self, Error> {
        [
            Self::ServiceHealth,
            Self::DiskHealth,
            Self::ConfigurationRevision,
        ]
        .into_iter()
        .find(|kind| input == kind.export().as_bytes())
        .ok_or(Error::InvalidTemplate)
    }

    fn matches(self, parameters: &RunbookParameters) -> bool {
        matches!(
            (self, parameters),
            (
                Self::ServiceHealth,
                RunbookParameters::ServiceInvestigation { .. }
            ) | (
                Self::DiskHealth,
                RunbookParameters::DiskUsageDiagnosis { .. }
            ) | (
                Self::ConfigurationRevision,
                RunbookParameters::ConfigurationValidation { .. }
            )
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    pub hosts: usize,
    pub steps: usize,
    pub output_bytes: u64,
    pub duration: Duration,
}

impl Budget {
    fn valid(self) -> bool {
        (1..=MAX_HOSTS).contains(&self.hosts)
            && (1..=MAX_STEPS).contains(&self.steps)
            && (1..=MAX_BYTES).contains(&self.output_bytes)
            && !self.duration.is_zero()
            && self.duration <= MAX_DURATION
    }
}

/// Each input is selected/resolved separately by the trusted app, not copied
/// from another host's result or supplied as a provider-generated target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub target: TargetBinding,
    pub parameters: RunbookParameters,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidTemplate,
    InvalidBudget,
    BudgetExceeded,
    InvalidParameters,
    UnsupportedEnvironment,
    DuplicateTarget,
    WrongWorkspace,
    MismatchedFixture,
    DuplicateRun,
    NotActive,
    Cancelled,
    Deadline,
    ClockInvalid,
    Authorization,
    Runtime(RuntimeError),
    Broker(BrokerError),
}

/// Immutable dry-run preview. Constructing one cannot reserve or authorize
/// a task. Each individual plan carries exact target/arguments/step limits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    template: Template,
    hosts: Vec<RunbookPlan>,
    budget: Budget,
    total_steps: usize,
    total_bytes: u64,
}

impl Plan {
    pub fn new(
        template: Template,
        selections: Vec<Selection>,
        budget: Budget,
    ) -> Result<Self, Error> {
        if !budget.valid() {
            return Err(Error::InvalidBudget);
        }
        if selections.is_empty() || selections.len() > budget.hosts {
            return Err(Error::BudgetExceeded);
        }
        let workspace = selections[0].target.workspace;
        let mut hosts: Vec<RunbookPlan> = Vec::with_capacity(selections.len());
        let mut total_steps = 0;
        let mut total_bytes = 0;
        for selection in selections {
            let t = selection.target;
            if t.workspace != workspace {
                return Err(Error::WrongWorkspace);
            }
            if !matches!(t.environment, Environment::Development | Environment::Test) {
                return Err(Error::UnsupportedEnvironment);
            }
            // V1 refuses duplicate host inventory IDs or session IDs even if
            // the proposed account/route differs. No implicit fan-out/aliases.
            if hosts
                .iter()
                .any(|plan| plan.target().host == t.host || plan.target().session == t.session)
            {
                return Err(Error::DuplicateTarget);
            }
            if !template.matches(&selection.parameters) {
                return Err(Error::InvalidParameters);
            }
            let plan = RunbookPlan::new(RUNBOOK_VERSION, t, selection.parameters)
                .map_err(|_| Error::InvalidParameters)?;
            total_steps += plan.steps().len();
            total_bytes += plan
                .steps()
                .iter()
                .map(|step| u64::from(step.output_limit()))
                .sum::<u64>();
            if total_steps > budget.steps || total_bytes > budget.output_bytes {
                return Err(Error::BudgetExceeded);
            }
            hosts.push(plan);
        }
        Ok(Self {
            template,
            hosts,
            budget,
            total_steps,
            total_bytes,
        })
    }

    pub fn template(&self) -> Template {
        self.template
    }
    pub fn hosts(&self) -> &[RunbookPlan] {
        &self.hosts
    }
    pub fn budget(&self) -> Budget {
        self.budget
    }
    pub fn total_steps(&self) -> usize {
        self.total_steps
    }
    pub fn reserved_output_ceiling(&self) -> u64 {
        self.total_bytes
    }
    /// Concurrency is exactly one in this conservative synthetic slice.
    pub fn concurrency(&self) -> usize {
        1
    }
}

/// Separate reviewed application-owned grants and closed fixture scripts; no
/// automatic creation from a plan, group membership or previous host result.
/// Not cloneable and never exported. Instances and run IDs must be unique.
pub struct HostFixture {
    pub grant: RunPolicy,
    pub instance: NonZeroU64,
    pub steps: Vec<FixtureStep>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostStatus {
    Pending,
    Running,
    VerifiedObservations,
    Partial,
    Failed,
    Cancelled,
    Uncertain,
    NotRun,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    Cancelled,
    Deadline,
    ClockInvalid,
    Authorization,
    Uncertain,
    InvalidFixture,
    Budget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Ready,
    /// Every host has a terminal result; not a claim every observation passed.
    Finished,
    Stopped(StopReason),
}

/// A real broker receipt contains observed status, bounded scalar evidence,
/// elapsed time and independently verified outcome. No raw output, provider
/// text, credentials or other host results. Metadata is local only.
pub struct HostResult {
    plan: RunbookPlan,
    run: NonZeroU64,
    status: HostStatus,
    receipts: Vec<Receipt>,
    summary: RunbookSummary,
}

impl HostResult {
    pub fn target(&self) -> TargetBinding {
        self.plan.target()
    }
    pub fn run(&self) -> NonZeroU64 {
        self.run
    }
    pub fn status(&self) -> HostStatus {
        self.status
    }
    pub fn receipts(&self) -> &[Receipt] {
        &self.receipts
    }
    pub fn summary(&self) -> RunbookSummary {
        self.summary
    }
}

struct Worker {
    runtime: TaskRuntime,
    instance: NonZeroU64,
    broker: FixtureBroker,
    elapsed: Vec<Duration>,
}

/// Owns every synthetic runtime so completed/skipped/cancelled hosts have no
/// surviving task grant or unconsumed fixture bytes. Current target facts are
/// independently resolved by the trusted controller on EVERY dispatch.
pub struct FixtureBatch {
    plan: Plan,
    results: Vec<HostResult>,
    workers: Vec<Option<Worker>>,
    index: usize,
    deadline: Instant,
    last_clock: Instant,
    status: Status,
    reserved_steps: usize,
    reserved_bytes: u64,
    observed_bytes: u64,
}

impl FixtureBatch {
    pub fn new(plan: Plan, fixtures: Vec<HostFixture>, now: Instant) -> Result<Self, Error> {
        if fixtures.len() != plan.hosts.len() {
            return Err(Error::MismatchedFixture);
        }
        let deadline = now
            .checked_add(plan.budget.duration)
            .ok_or(Error::InvalidBudget)?;
        let mut results: Vec<HostResult> = Vec::with_capacity(fixtures.len());
        let mut workers: Vec<Option<Worker>> = Vec::with_capacity(fixtures.len());
        for (host, fixture) in plan.hosts.iter().zip(fixtures) {
            let run = fixture.grant.run_id();
            if results.iter().any(|r| r.run == run)
                || workers
                    .iter()
                    .flatten()
                    .any(|w| w.instance == fixture.instance)
            {
                return Err(Error::DuplicateRun);
            }
            if fixture.steps.len() != host.steps().len()
                || fixture.steps.iter().zip(host.steps()).enumerate().any(
                    |(i, (record, reviewed))| {
                        record.run != run
                            || record.request.target != host.target()
                            || record.request.id.get() != i as u64 + 1
                            || &record.request.action != reviewed.action()
                            || record.request.output_limit != reviewed.output_limit()
                    },
                )
            {
                return Err(Error::MismatchedFixture);
            }
            // Reject a script larger than the reviewed aggregate reservation
            // before retaining it in any worker, including metadata overhead.
            if fixture.steps.iter().any(|record| {
                record.reply.synthetic_output.len()
                    > record
                        .request
                        .output_limit
                        .saturating_sub(OBSERVATION_METADATA_BYTES) as usize
            }) {
                return Err(Error::BudgetExceeded);
            }
            let elapsed = fixture
                .steps
                .iter()
                .map(|step| step.reply.elapsed)
                .collect();
            let broker = FixtureBroker::new(fixture.steps).map_err(Error::Broker)?;
            let mut operations = Vec::new();
            for class in host.operation_classes() {
                if !operations.contains(&class) {
                    operations.push(class);
                }
            }
            let turns = (host.steps().len() + 1) as u16;
            let runtime = TaskRuntime::new(
                fixture.grant,
                host.target(),
                ProviderChoice::Fixture,
                fixture.instance,
                Offer {
                    protocol_version: TASK_PROTOCOL_VERSION,
                    operations,
                    cancellation: true,
                    usage_reports: true,
                },
                Limits {
                    duration: plan.budget.duration,
                    provider_turns: turns,
                    tokens: Tokens {
                        input: u64::from(turns),
                        output: u64::from(turns),
                    },
                },
                now,
            )
            .map_err(Error::Runtime)?;
            results.push(HostResult {
                plan: host.clone(),
                run,
                status: HostStatus::Pending,
                receipts: Vec::with_capacity(host.steps().len()),
                summary: host
                    .summarize(run, &[])
                    .map_err(|_| Error::MismatchedFixture)?,
            });
            workers.push(Some(Worker {
                runtime,
                instance: fixture.instance,
                broker,
                elapsed,
            }));
        }
        Ok(Self {
            plan,
            results,
            workers,
            index: 0,
            deadline,
            last_clock: now,
            status: Status::Ready,
            reserved_steps: 0,
            reserved_bytes: 0,
            observed_bytes: 0,
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }
    pub fn next_target(&self) -> Option<TargetBinding> {
        (self.status == Status::Ready).then(|| self.results[self.index].target())
    }
    pub fn results(&self) -> &[HostResult] {
        &self.results
    }
    pub fn reserved(&self) -> (usize, u64) {
        (self.reserved_steps, self.reserved_bytes)
    }
    pub fn observed_bytes(&self) -> u64 {
        self.observed_bytes
    }

    fn stop(&mut self, reason: StopReason, current: HostStatus) {
        if self.status != Status::Ready {
            return;
        }
        for (index, worker) in self.workers.iter_mut().enumerate().skip(self.index) {
            if let Some(mut worker) = worker.take() {
                worker.runtime.cancel();
            }
            self.results[index].status = if index == self.index {
                current
            } else {
                HostStatus::NotRun
            };
        }
        self.status = Status::Stopped(reason);
    }

    /// Explicit app stop, also dropping every future host's unused grant and
    /// script. Synthetic synchronous tasks have no external worker to reap.
    pub fn cancel(&mut self) {
        self.stop(StopReason::Cancelled, HostStatus::Cancelled);
    }

    fn finish_host(&mut self, status: HostStatus) {
        // All authority owned by this host is consumed/dropped; the next
        // independently authorized host never receives its outcome as input.
        self.workers[self.index] = None;
        self.results[self.index].status = status;
        self.index += 1;
        if self.index == self.results.len() {
            self.status = Status::Finished;
        }
    }

    /// Dispatch EXACTLY ONE reviewed step with an independently resolved live
    /// target. A caller must not pass cached plan fields as evidence that the
    /// selected host/account/session remains unchanged.
    pub fn dispatch_next(
        &mut self,
        current: TargetBinding,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<(), Error> {
        if self.status != Status::Ready {
            return Err(Error::NotActive);
        }
        if cancelled.load(Ordering::Acquire) {
            self.cancel();
            return Err(Error::Cancelled);
        }
        if now < self.last_clock {
            self.stop(StopReason::ClockInvalid, HostStatus::Failed);
            return Err(Error::ClockInvalid);
        }
        if now >= self.deadline {
            self.stop(StopReason::Deadline, HostStatus::Failed);
            return Err(Error::Deadline);
        }
        if current != self.results[self.index].target() {
            self.stop(StopReason::Authorization, HostStatus::Failed);
            return Err(Error::Authorization);
        }
        let i = self.index;
        let result = &self.results[i];
        let step_index = result.receipts.len();
        let step = &result.plan.steps()[step_index];
        let worker = self.workers[i].as_mut().expect("active host owns worker");
        let Some(finish) = now.checked_add(worker.elapsed[step_index]) else {
            self.stop(StopReason::Deadline, HostStatus::Failed);
            return Err(Error::Deadline);
        };
        // A synthetic script supplies elapsed time. A future real adapter
        // must enforce a global timer/cancel independently, not predict it.
        if finish >= self.deadline {
            self.stop(StopReason::Deadline, HostStatus::Failed);
            return Err(Error::Deadline);
        }
        if self.reserved_steps >= self.plan.budget.steps
            || self.reserved_bytes + u64::from(step.output_limit()) > self.plan.budget.output_bytes
        {
            self.stop(StopReason::Budget, HostStatus::Failed);
            return Err(Error::BudgetExceeded);
        }
        let admission = (|| {
            worker.runtime.check_live(current, now)?;
            if step_index == 0 {
                fixture_event(
                    worker,
                    current,
                    ProviderEvent::Plan(result.plan.operation_classes()),
                    now,
                )?;
            }
            fixture_event(
                worker,
                current,
                ProviderEvent::Tool {
                    target: current,
                    action: step.action().clone(),
                    output_limit: step.output_limit(),
                },
                now,
            )
        })();
        if let Err(error) = admission {
            self.stop(StopReason::Authorization, HostStatus::Failed);
            return Err(Error::Runtime(error));
        }
        // A denied grant may keep the runtime Ready. It is NOT authorization
        // to skip or borrow another host's scope, or to approve automatically.
        if worker.runtime.phase() != Phase::ReadyToDispatch {
            self.stop(StopReason::Authorization, HostStatus::Failed);
            return Err(Error::Authorization);
        }
        self.last_clock = now;
        self.reserved_steps += 1;
        self.reserved_bytes += u64::from(step.output_limit());
        self.results[i].status = HostStatus::Running;
        let dispatched = worker
            .broker
            .dispatch_next(&mut worker.runtime, current, now, cancelled);
        let phase = worker.runtime.phase();
        let receipt = match dispatched {
            Ok(receipt) => receipt,
            Err(error) => {
                let (reason, state) = if phase == Phase::Uncertain {
                    (
                        if cancelled.load(Ordering::Acquire) {
                            StopReason::Cancelled
                        } else {
                            StopReason::Uncertain
                        },
                        HostStatus::Uncertain,
                    )
                } else if cancelled.load(Ordering::Acquire) || phase == Phase::Cancelled {
                    (StopReason::Cancelled, HostStatus::Cancelled)
                } else {
                    (StopReason::InvalidFixture, HostStatus::Failed)
                };
                self.stop(reason, state);
                return Err(Error::Broker(error));
            }
        };
        self.last_clock = finish;
        self.observed_bytes += u64::from(receipt.charged_bytes());
        let verification = receipt.verification();
        let result = &mut self.results[i];
        result.receipts.push(receipt);
        match result.plan.summarize(result.run, &result.receipts) {
            Ok(summary) => result.summary = summary,
            Err(_) => {
                self.stop(StopReason::InvalidFixture, HostStatus::Uncertain);
                return Err(Error::MismatchedFixture);
            }
        }
        if verification == Outcome::Uncertain {
            self.stop(StopReason::Uncertain, HostStatus::Uncertain);
        } else if verification == Outcome::KnownFailure {
            // Known nonzero exit stops this host, not another distinct grant.
            // Continue only when the app explicitly dispatches the next host.
            self.finish_host(HostStatus::Failed);
        } else if result.receipts.len() == result.plan.steps().len() {
            let status = if result.summary.coverage == Coverage::Complete {
                HostStatus::VerifiedObservations
            } else {
                HostStatus::Partial
            };
            self.finish_host(status);
        }
        if cancelled.load(Ordering::Acquire) {
            self.cancel();
        }
        Ok(())
    }
}

fn fixture_event(
    worker: &mut Worker,
    current: TargetBinding,
    event: ProviderEvent,
    now: Instant,
) -> Result<(), RuntimeError> {
    let turn = worker.runtime.reserve_turn(current, FIXTURE_TURN, now)?;
    worker.runtime.receive(
        current,
        Frame {
            run: worker.runtime.run_id(),
            instance: worker.instance,
            turn,
            sequence: 1,
            event,
        },
        now,
    )
}

//! FR read-only metrics / US-023: a pure polling coordinator. It emits scoped
//! tickets, not commands. The caller must independently enforce transport
//! trust, consume cancellation, and acknowledge actual worker completion.

use super::{InterfaceRate, LinuxObservation, Reading, compute_cpu_percent, network_rates};

pub const POLL_INTERVAL_MS: u64 = 5_000;
pub const MAX_BACKOFF_MS: u64 = 60_000;
pub const PROBE_TIMEOUT_MS: u64 = 15_000;
pub const STALE_AFTER_MS: u64 = 15_000;

/// Non-secret identity selected by the UI. A new session ID is required for
/// each connection; increment context_revision whenever account, route,
/// endpoint or environment binding changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetricsScope {
    host_id: String,
    session_id: u64,
    context_revision: u64,
}
impl MetricsScope {
    pub fn new(host_id: &str, session_id: u64, context_revision: u64) -> Option<Self> {
        if host_id.is_empty() || host_id.len() > 128 || host_id.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            host_id: host_id.into(),
            session_id,
            context_revision,
        })
    }
    pub fn host_id(&self) -> &str {
        &self.host_id
    }
    pub fn session_id(&self) -> u64 {
        self.session_id
    }
    pub fn context_revision(&self) -> u64 {
        self.context_revision
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProbePolicy {
    #[default]
    InteractiveOnly,
    ReadOnlyMetricsAllowed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ViewContext {
    pub scope: Option<MetricsScope>,
    pub tool_open: bool,
    pub visible: bool,
    pub connected: bool,
    pub policy: ProbePolicy,
}
impl ViewContext {
    fn allows_polling(&self) -> bool {
        self.scope.is_some()
            && self.tool_open
            && self.visible
            && self.connected
            && self.policy == ProbePolicy::ReadOnlyMetricsAllowed
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PollTicket {
    scope: MetricsScope,
    generation: u64,
    sequence: u64,
    started_monotonic_ms: u64,
}
impl PollTicket {
    pub fn scope(&self) -> &MetricsScope {
        &self.scope
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn started_monotonic_ms(&self) -> u64 {
        self.started_monotonic_ms
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeFailure {
    Transport,
    TimedOut,
    Denied,
    InvalidClock,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    Published,
    Failed,
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DashboardState {
    Unavailable,
    Paused,
    Waiting,
    Polling,
    Fresh,
    Stale,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub scope: MetricsScope,
    /// Local wall-clock timestamp of accepted observation, for display only.
    pub sampled_at_unix_ms: u64,
    /// Local monotonic receive time; used for rates and staleness, never wall time.
    pub received_monotonic_ms: u64,
    pub observation: LinuxObservation,
    pub cpu_percent: Reading<f32>,
    pub network_rates: Reading<Vec<InterfaceRate>>,
}

struct Active {
    ticket: PollTicket,
    canceled: bool,
}

/// One active worker maximum, including a canceled worker until acknowledged.
/// No hidden poll timer exists here. A UI must call begin_poll only while open.
#[derive(Default)]
pub struct PollingController {
    view: ViewContext,
    generation: u64,
    sequence: u64,
    active: Option<Active>,
    next_due_ms: u64,
    failures: u32,
    failure: Option<ProbeFailure>,
    last: Option<Sample>,
    rate_baseline_valid: bool,
    stale: bool,
}
impl PollingController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconfigure after opening, switching hosts, closing, hiding, or losing
    /// the session. Return a ticket whose work must be canceled; retain it in
    /// the active slot until the transport confirms completion.
    pub fn reconfigure(&mut self, next: ViewContext, now_ms: u64) -> Option<PollTicket> {
        if self.view == next {
            return None;
        }
        if self.view.scope != next.scope {
            self.last = None;
        }
        self.view = next;
        self.generation = self.generation.saturating_add(1);
        self.rate_baseline_valid = false;
        self.stale = self.last.is_some();
        self.failure = None;
        self.failures = 0;
        self.next_due_ms = now_ms;
        self.cancel_active()
    }

    fn cancel_active(&mut self) -> Option<PollTicket> {
        let active = self.active.as_mut()?;
        if active.canceled {
            return None;
        }
        active.canceled = true;
        Some(active.ticket.clone())
    }

    /// A timeout requests cancellation rather than treating a worker as gone.
    /// A late reply still cannot publish, and a second probe cannot overlap it.
    pub fn cancel_timed_out(&mut self, now_ms: u64) -> Option<PollTicket> {
        let active = self.active.as_ref()?;
        if active.canceled
            || now_ms.checked_sub(active.ticket.started_monotonic_ms)? < PROBE_TIMEOUT_MS
        {
            return None;
        }
        self.fail(now_ms, ProbeFailure::TimedOut);
        self.cancel_active()
    }

    pub fn begin_poll(&mut self, now_ms: u64) -> Option<PollTicket> {
        if !self.view.allows_polling()
            || self.active.is_some()
            || self.failure == Some(ProbeFailure::Denied)
            || now_ms < self.next_due_ms
        {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        let ticket = PollTicket {
            scope: self.view.scope.clone()?,
            generation: self.generation,
            sequence: self.sequence,
            started_monotonic_ms: now_ms,
        };
        self.active = Some(Active {
            ticket: ticket.clone(),
            canceled: false,
        });
        Some(ticket)
    }

    /// The caller acknowledges a worker only after it actually exited. A
    /// mismatched, canceled or outdated ticket never publishes under a new scope.
    pub fn complete(
        &mut self,
        ticket: &PollTicket,
        received_ms: u64,
        sampled_at_unix_ms: u64,
        result: Result<LinuxObservation, ProbeFailure>,
    ) -> Completion {
        if !self
            .active
            .as_ref()
            .is_some_and(|active| active.ticket == *ticket)
        {
            return Completion::Discarded;
        }
        let Some(active) = self.active.take() else {
            return Completion::Discarded;
        };
        if active.canceled
            || ticket.generation != self.generation
            || self.view.scope.as_ref() != Some(&ticket.scope)
            || !self.view.allows_polling()
        {
            return Completion::Discarded;
        }
        let Some(request_age) = received_ms.checked_sub(ticket.started_monotonic_ms) else {
            self.fail(ticket.started_monotonic_ms, ProbeFailure::InvalidClock);
            return Completion::Failed;
        };
        if request_age >= PROBE_TIMEOUT_MS {
            self.fail(received_ms, ProbeFailure::TimedOut);
            return Completion::Failed;
        }
        let observation = match result {
            Ok(observation) => observation,
            Err(error) => {
                self.fail(received_ms, error);
                return Completion::Failed;
            }
        };
        let previous = self
            .last
            .as_ref()
            .filter(|last| self.rate_baseline_valid && last.scope == ticket.scope);
        if self.last.as_ref().is_some_and(|last| {
            last.scope == ticket.scope && received_ms <= last.received_monotonic_ms
        }) {
            self.fail(received_ms, ProbeFailure::InvalidClock);
            return Completion::Failed;
        }
        let previous = previous.filter(|last| {
            // Never compute deltas across a host reboot or long discontinuity.
            let uptime_reset = last
                .observation
                .uptime_seconds
                .value()
                .zip(observation.uptime_seconds.value())
                .is_some_and(|(before, after)| after < before);
            !uptime_reset && received_ms - last.received_monotonic_ms <= MAX_BACKOFF_MS
        });
        let cpu_percent = match &observation.cpu {
            Reading::Invalid => Reading::Invalid,
            Reading::Unknown => Reading::Unknown,
            Reading::Value(current) => previous
                .and_then(|last| last.observation.cpu.value())
                .and_then(|prior| compute_cpu_percent(*prior, *current))
                .map_or(Reading::Unknown, Reading::Value),
        };
        let network_rates = match &observation.network {
            Reading::Invalid => Reading::Invalid,
            Reading::Unknown => Reading::Unknown,
            Reading::Value(current) => {
                let (prior, elapsed) = previous.map_or((&[][..], 0), |last| {
                    (
                        last.observation
                            .network
                            .value()
                            .map_or(&[][..], Vec::as_slice),
                        received_ms - last.received_monotonic_ms,
                    )
                });
                Reading::Value(network_rates(prior, current, elapsed))
            }
        };
        self.last = Some(Sample {
            scope: ticket.scope.clone(),
            sampled_at_unix_ms,
            received_monotonic_ms: received_ms,
            observation,
            cpu_percent,
            network_rates,
        });
        self.rate_baseline_valid = true;
        self.stale = false;
        self.failure = None;
        self.failures = 0;
        self.next_due_ms = received_ms.saturating_add(POLL_INTERVAL_MS);
        Completion::Published
    }

    fn fail(&mut self, now_ms: u64, error: ProbeFailure) {
        self.failure = Some(error);
        self.stale = self.last.is_some();
        self.rate_baseline_valid = false;
        self.failures = self.failures.saturating_add(1);
        let delay = POLL_INTERVAL_MS
            .saturating_mul(1u64 << self.failures.min(8))
            .min(MAX_BACKOFF_MS);
        self.next_due_ms = now_ms.saturating_add(delay);
    }

    pub fn last_sample(&self) -> Option<&Sample> {
        self.last.as_ref()
    }
    pub fn last_failure(&self) -> Option<ProbeFailure> {
        self.failure
    }
    pub fn next_due_ms(&self) -> Option<u64> {
        (self.view.allows_polling() && self.failure != Some(ProbeFailure::Denied))
            .then_some(self.next_due_ms)
    }
    pub fn has_active_worker(&self) -> bool {
        self.active.is_some()
    }
    pub fn dashboard_state(&self, now_ms: u64) -> DashboardState {
        if self.view.scope.is_none() {
            return DashboardState::Unavailable;
        }
        if !self.view.allows_polling() {
            return DashboardState::Paused;
        }
        if let Some(last) = &self.last {
            if self.stale
                || now_ms
                    .checked_sub(last.received_monotonic_ms)
                    .is_none_or(|age| age >= STALE_AFTER_MS)
            {
                DashboardState::Stale
            } else {
                DashboardState::Fresh
            }
        } else if self.failure.is_some() {
            DashboardState::Error
        } else if self.active.as_ref().is_some_and(|active| !active.canceled) {
            DashboardState::Polling
        } else {
            DashboardState::Waiting
        }
    }
}

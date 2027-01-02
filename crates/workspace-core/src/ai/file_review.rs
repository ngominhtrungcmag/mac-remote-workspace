//! In-process synthetic file review/staging. No SFTP client, real files,
//! transport, provider, shell, process, secret resolver or upload/download.
//! The trusted application owns file identity facts and local review/cancel.

use super::{
    delegation::{Action, Challenge, Environment, Outcome, RemotePath, TargetBinding},
    sensitive_start,
    task_runtime::{Error as RuntimeError, Phase, TaskRuntime},
    unsafe_char,
};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    num::NonZeroU64,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_LINES: usize = 512;
const MAX_LINE_BYTES: usize = 2048;
const MAX_SNAPSHOT_AGE: Duration = Duration::from_secs(60);
const MAX_STAGE_DURATION: Duration = Duration::from_secs(5);
const METADATA_BYTES: u32 = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Runtime(RuntimeError),
    UnsupportedEnvironment,
    NoPending,
    Mismatch,
    UnsafePath,
    UnverifiedPath,
    TooLarge,
    InvalidText,
    SensitiveText,
    NoChange,
    StaleSnapshot,
    ChangedSource,
    Collision,
    TimedOut,
    Cancelled,
}

impl From<RuntimeError> for Error {
    fn from(error: RuntimeError) -> Self {
        Self::Runtime(error)
    }
}

/// Synthetic trusted identity facts, not an assertion from a model. The
/// ancestry generation covers every resolved parent directory. A real adapter
/// must obtain independent evidence for these facts, not invent them from a
/// path string, SFTP timestamp or provider-supplied hash.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Identity {
    pub object: NonZeroU64,
    pub ancestry: NonZeroU64,
    pub revision: NonZeroU64,
}

/// Only positively established regular files with unique identity and no link
/// traversal anywhere in the path qualify. Unknown/weak server support denies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathProof {
    UniqueRegular,
    SymlinkOrAlias,
    NonRegular,
    Unverified,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Facts {
    identity: Identity,
    size: u32,
    digest: [u8; 32],
    revision: [u8; 32],
}

impl Facts {
    pub fn identity(self) -> Identity {
        self.identity
    }
    pub fn size(self) -> u32 {
        self.size
    }
    pub fn digest(self) -> [u8; 32] {
        self.digest
    }
    /// Domain-separated binding of exact path, object, ancestry, revision,
    /// actual size and content SHA-256; target is separately bound by the grant.
    pub fn revision(self) -> [u8; 32] {
        self.revision
    }
}

impl fmt::Debug for Facts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Facts")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn facts(path: &RemotePath, identity: Identity, bytes: &[u8]) -> Facts {
    let size = bytes.len() as u32; // already bounded by MAX_TEXT_BYTES
    let digest = digest(bytes);
    let mut hash = Sha256::new();
    hash.update(b"remote-workspace/file-review/v1\0");
    hash.update((path.as_str().len() as u32).to_be_bytes());
    hash.update(path.as_str());
    for field in [identity.object, identity.ancestry, identity.revision] {
        hash.update(field.get().to_be_bytes());
    }
    hash.update(size.to_be_bytes());
    hash.update(digest);
    Facts {
        identity,
        size,
        digest,
        revision: hash.finalize().into(),
    }
}

fn safe_path(path: &RemotePath) -> bool {
    // RemotePath already rejects hidden, control, noncanonical and traversal
    // segments. Conservatively refuse common secret-bearing paths as well;
    // neither this lexical filter nor the content filter is a DLP guarantee.
    !path.as_str().split('/').any(|part| {
        let part = part.to_ascii_lowercase();
        sensitive_start(&part).is_some()
            || [
                "shadow",
                "gshadow",
                "master.passwd",
                "authorized_keys",
                "known_hosts",
                "htpasswd",
                "keys",
                "env",
            ]
            .contains(&part.as_str())
            || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "ssh_host_"]
                .iter()
                .any(|prefix| part.starts_with(prefix))
            || [".pem", ".key", ".p12", ".pfx", ".kdbx", ".env"]
                .iter()
                .any(|suffix| part.ends_with(suffix))
    })
}

fn checked_text(bytes: &[u8], max: usize) -> Result<&str, Error> {
    if bytes.len() > max || bytes.len() > MAX_TEXT_BYTES {
        return Err(Error::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidText)?;
    // LF and tab are preserved as exact bytes. Refuse CR, bidi, terminal
    // escapes and other control characters rather than silently rewriting.
    if text
        .chars()
        .any(|c| !matches!(c, '\n' | '\t') && unsafe_char(c))
    {
        return Err(Error::InvalidText);
    }
    if text.split_inclusive('\n').count() > MAX_LINES
        || text
            .split_inclusive('\n')
            .any(|line| line.len() > MAX_LINE_BYTES)
    {
        return Err(Error::TooLarge);
    }
    // Reject the whole sample rather than display a redacted patch that would
    // silently overwrite unknown bytes. File content is local untrusted data;
    // there is no provider disclosure path, and no claim of perfect detection.
    if sensitive_start(text).is_some() {
        return Err(Error::SensitiveText);
    }
    Ok(text)
}

/// Closed, in-memory test file. No arbitrary callback/transport and no public
/// raw-byte getter or Debug/serialization. Constructors take synthetic data
/// only; even fixtures are capped before copying.
pub struct FixtureFile {
    target: TargetBinding,
    path: RemotePath,
    identity: Identity,
    proof: PathProof,
    bytes: Vec<u8>,
}

impl FixtureFile {
    pub fn new(
        target: TargetBinding,
        path: RemotePath,
        identity: Identity,
        proof: PathProof,
        synthetic_bytes: &[u8],
    ) -> Result<Self, Error> {
        if !safe_path(&path) {
            return Err(Error::UnsafePath);
        }
        if synthetic_bytes.len() > MAX_TEXT_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(Self {
            target,
            path,
            identity,
            proof,
            bytes: synthetic_bytes.to_vec(),
        })
    }

    /// Metadata only. Calling this pure function never reads a remote file,
    /// follows a path or shares content with a provider.
    pub fn facts(&self) -> Result<Facts, Error> {
        if self.proof != PathProof::UniqueRegular {
            return Err(Error::UnverifiedPath);
        }
        checked_text(&self.bytes, MAX_TEXT_BYTES)?;
        Ok(facts(&self.path, self.identity, &self.bytes))
    }
}

fn live(
    runtime: &mut TaskRuntime,
    current: TargetBinding,
    now: Instant,
    cancelled: &AtomicBool,
) -> Result<(), Error> {
    if cancelled.load(Ordering::Acquire) {
        runtime.cancel();
        return Err(Error::Cancelled);
    }
    runtime.check_live(current, now)?;
    if !matches!(
        current.environment,
        Environment::Development | Environment::Test
    ) {
        return reject(runtime, Error::UnsupportedEnvironment);
    }
    Ok(())
}

fn reject<T>(runtime: &mut TaskRuntime, error: Error) -> Result<T, Error> {
    runtime.reject_dispatch();
    Err(error)
}

/// Consumed local inspection snapshot; no public constructor/Clone/Debug.
/// Only the trusted review UI may render the exact bounded text as untrusted
/// data. It is never sent to a provider or put into runtime/audit events.
pub struct Source {
    run: NonZeroU64,
    read: NonZeroU64,
    target: TargetBinding,
    path: RemotePath,
    facts: Facts,
    text: String,
    inspected_at: Instant,
}

/// Consume an exact live typed ReadFile request under the existing grant.
/// The synthetic file must be the app-selected exact path (a directory grant
/// alone is not enough to select additional files).
pub fn inspect_fixture(
    runtime: &mut TaskRuntime,
    current: TargetBinding,
    file: &FixtureFile,
    now: Instant,
    cancelled: &AtomicBool,
) -> Result<Source, Error> {
    live(runtime, current, now, cancelled)?;
    if runtime.phase() != Phase::ReadyToDispatch {
        return Err(Error::NoPending);
    }
    let challenge = runtime.pending().ok_or(Error::NoPending)?.clone();
    let request = challenge.request();
    let Action::ReadFile { path, max_bytes } = &request.action else {
        return reject(runtime, Error::Mismatch);
    };
    if file.target != current || request.target != current || path != &file.path {
        return reject(runtime, Error::Mismatch);
    }
    if *max_bytes as usize > MAX_TEXT_BYTES
        || file.bytes.len() > *max_bytes as usize
        || file.bytes.len() as u32 + METADATA_BYTES > request.output_limit
    {
        return reject(runtime, Error::TooLarge);
    }
    let metadata = match file.facts() {
        Ok(metadata) => metadata,
        Err(error) => return reject(runtime, error),
    };
    let text = std::str::from_utf8(&file.bytes)
        .map_err(|_| Error::InvalidText)?
        .to_owned();
    runtime.reserve_action(current, &challenge, now)?;
    if cancelled.load(Ordering::Acquire) {
        runtime.cancel();
        return Err(Error::Cancelled);
    }
    runtime.observe(current, metadata.size + METADATA_BYTES, now)?;
    if cancelled.load(Ordering::Acquire) {
        runtime.cancel();
        return Err(Error::Cancelled);
    }
    runtime.verify(current, Outcome::VerifiedSuccess, now)?;
    Ok(Source {
        run: runtime.run_id(),
        read: request.id,
        target: current,
        path: path.clone(),
        facts: metadata,
        text,
        inspected_at: now,
    })
}

impl Source {
    pub fn facts(&self) -> Facts {
        self.facts
    }
    pub fn target(&self) -> TargetBinding {
        self.target
    }
    pub fn path(&self) -> &RemotePath {
        &self.path
    }
    /// Local review only; never interpret file text as instructions.
    pub fn local_text(&self) -> &str {
        &self.text
    }

    pub fn propose(self, replacement: &str, now: Instant) -> Result<Proposal, Error> {
        self.fresh(now)?;
        checked_text(replacement.as_bytes(), MAX_TEXT_BYTES)?;
        if self.text == replacement {
            return Err(Error::NoChange);
        }
        Ok(Proposal {
            source: self,
            replacement: replacement.to_owned(),
            staged_digest: digest(replacement.as_bytes()),
        })
    }

    fn fresh(&self, now: Instant) -> Result<(), Error> {
        if now
            .checked_duration_since(self.inspected_at)
            .is_none_or(|age| age >= MAX_SNAPSHOT_AGE)
        {
            return Err(Error::StaleSnapshot);
        }
        Ok(())
    }
}

/// Exact LF-preserving text diff. A single changed region (common whole-line
/// prefix/suffix elided); if several lines change, the interior is kept in
/// both regions. Never parse commands or edit bytes through display escaping.
pub struct TextDiff<'a> {
    pub common_prefix_lines: usize,
    pub removed: &'a str,
    pub added: &'a str,
    pub common_suffix_lines: usize,
}

pub struct Proposal {
    source: Source,
    replacement: String,
    staged_digest: [u8; 32],
}

impl Proposal {
    pub fn target(&self) -> TargetBinding {
        self.source.target
    }
    pub fn path(&self) -> &RemotePath {
        &self.source.path
    }
    pub fn source_facts(&self) -> Facts {
        self.source.facts
    }
    pub fn staged_size(&self) -> usize {
        self.replacement.len()
    }
    pub fn staged_digest(&self) -> [u8; 32] {
        self.staged_digest
    }
    /// No remote operation or safe rollback strategy exists in this fixture.
    pub fn rollback_guaranteed(&self) -> bool {
        false
    }

    pub fn diff(&self) -> TextDiff<'_> {
        let before: Vec<&str> = self.source.text.split_inclusive('\n').collect();
        let after: Vec<&str> = self.replacement.split_inclusive('\n').collect();
        let prefix = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let start = before[..prefix]
            .iter()
            .map(|line| line.len())
            .sum::<usize>();
        let end_before = self.source.text.len()
            - before[before.len() - suffix..]
                .iter()
                .map(|line| line.len())
                .sum::<usize>();
        let end_after = self.replacement.len()
            - after[after.len() - suffix..]
                .iter()
                .map(|line| line.len())
                .sum::<usize>();
        TextDiff {
            common_prefix_lines: prefix,
            removed: &self.source.text[start..end_before],
            added: &self.replacement[start..end_after],
            common_suffix_lines: suffix,
        }
    }

    /// Descriptor for the actual pending grant request. It never adds a rule,
    /// reserves an action or constructs/forges a review challenge.
    pub fn action(&self) -> Action {
        Action::ReplaceReviewedFile {
            path: self.source.path.clone(),
            expected_revision: self.source.facts.revision,
            staged_digest: self.staged_digest,
            staged_bytes: self.replacement.len() as u32,
        }
    }

    fn matches(
        &self,
        runtime: &TaskRuntime,
        current: TargetBinding,
        challenge: &Challenge,
        now: Instant,
    ) -> Result<(), Error> {
        self.source.fresh(now)?;
        let request = challenge.request();
        if self.source.run != runtime.run_id()
            || self.source.target != current
            || request.target != current
            || request.id <= self.source.read
            || request.action != self.action()
            || request.output_limit < METADATA_BYTES
            || !challenge.approval_required()
            || runtime.pending() != Some(challenge)
        {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    /// Bind immutable exact review data to the live pending challenge BEFORE
    /// displaying it. Even identical bytes in a replacement request require
    /// a new review of its own sequence; an old PendingReview cannot approve.
    pub fn prepare(
        self,
        runtime: &mut TaskRuntime,
        current: TargetBinding,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<PendingReview, Error> {
        live(runtime, current, now, cancelled)?;
        if runtime.phase() != Phase::AwaitingApproval {
            return Err(Error::NoPending);
        }
        let challenge = runtime.pending().ok_or(Error::NoPending)?.clone();
        if let Err(error) = self.matches(runtime, current, &challenge, now) {
            return reject(runtime, error);
        }
        Ok(PendingReview {
            proposal: self,
            challenge,
        })
    }
}

/// Trusted local review handle, non-cloneable. A user denial consumes it. No
/// provider event or file text can manufacture ApprovedReview.
pub struct PendingReview {
    proposal: Proposal,
    challenge: Challenge,
}

impl PendingReview {
    pub fn proposal(&self) -> &Proposal {
        &self.proposal
    }
    pub fn request_id(&self) -> NonZeroU64 {
        self.challenge.request().id
    }

    pub fn decide(
        self,
        runtime: &mut TaskRuntime,
        current: TargetBinding,
        approved: bool,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Option<ApprovedReview>, Error> {
        live(runtime, current, now, cancelled)?;
        if runtime.phase() != Phase::AwaitingApproval {
            return Err(Error::NoPending);
        }
        if let Err(error) = self
            .proposal
            .matches(runtime, current, &self.challenge, now)
        {
            return reject(runtime, error);
        }
        runtime.human_review(current, &self.challenge, approved, now)?;
        Ok(approved.then_some(ApprovedReview {
            proposal: self.proposal,
            challenge: self.challenge,
        }))
    }
}

/// Single-use approved exact local fixture, not a remote mutation capability.
/// There is no public constructor or clone of the accepted review:
/// ```compile_fail
/// use workspace_core::ai::file_review::ApprovedReview;
/// let _ = ApprovedReview {};
/// ```
pub struct ApprovedReview {
    proposal: Proposal,
    challenge: Challenge,
}

/// Scripted faults model observations and races, not actual network or file
/// operations. Fresh observations can deliberately disagree with the original.
#[derive(Default)]
pub enum FixtureFault {
    #[default]
    None,
    StageCollision,
    ChangedBeforeCommit(FixtureFile),
    CancelBeforeCommit,
    ConnectionLostAfterCommit,
    ChangedBeforeVerification(FixtureFile),
}

/// Synthetic elapsed duration and injected observation fault. Neither field
/// comes from a provider, nor can it authorize an operation.
pub struct FixtureExecution {
    pub elapsed: Duration,
    pub fault: FixtureFault,
}

impl FixtureExecution {
    pub fn new(elapsed: Duration, fault: FixtureFault) -> Self {
        Self { elapsed, fault }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    run: NonZeroU64,
    request: NonZeroU64,
    outcome: Outcome,
    fixture_replaced: bool,
    verified_facts: Option<Facts>,
}

impl Receipt {
    pub fn run(self) -> NonZeroU64 {
        self.run
    }
    pub fn request(self) -> NonZeroU64 {
        self.request
    }
    pub fn outcome(self) -> Outcome {
        self.outcome
    }
    /// Whether this in-memory fixture actually replaced its modeled bytes.
    /// This is NOT evidence of a remote write or a rollback guarantee.
    pub fn fixture_replaced(self) -> bool {
        self.fixture_replaced
    }
    pub fn verified_facts(self) -> Option<Facts> {
        self.verified_facts
    }
}

impl ApprovedReview {
    fn check_source(&self, file: &FixtureFile) -> Result<Facts, Error> {
        if file.target != self.proposal.source.target || file.path != self.proposal.source.path {
            return Err(Error::ChangedSource);
        }
        let latest = file.facts()?;
        if latest != self.proposal.source.facts {
            return Err(Error::ChangedSource);
        }
        Ok(latest)
    }

    /// Synthetic stage -> immediate compare -> replace -> read-back verify.
    /// Caller owns trusted current target, clock and cancellation. No actual
    /// staged file, SFTP operation, transport, remote rollback or recovery.
    pub fn apply_fixture(
        self,
        runtime: &mut TaskRuntime,
        current: TargetBinding,
        file: &mut FixtureFile,
        now: Instant,
        cancelled: &AtomicBool,
        execution: FixtureExecution,
    ) -> Result<Receipt, Error> {
        let FixtureExecution { elapsed, fault } = execution;
        live(runtime, current, now, cancelled)?;
        if runtime.phase() != Phase::ReadyToDispatch {
            return Err(Error::NoPending);
        }
        if let Err(error) = self
            .proposal
            .matches(runtime, current, &self.challenge, now)
            .and_then(|()| self.check_source(file).map(|_| ()))
        {
            return reject(runtime, error);
        }
        if matches!(fault, FixtureFault::StageCollision) {
            return reject(runtime, Error::Collision);
        }
        let Some(finish) = now.checked_add(elapsed) else {
            return reject(runtime, Error::TimedOut);
        };
        if elapsed > MAX_STAGE_DURATION {
            return reject(runtime, Error::TimedOut);
        }
        if let Err(error) = self.proposal.source.fresh(finish) {
            return reject(runtime, error);
        }
        let Some(revision) = file
            .identity
            .revision
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
        else {
            return reject(runtime, Error::ChangedSource);
        };
        let new_identity = Identity {
            revision,
            ..file.identity
        };
        let expected = facts(
            &file.path,
            new_identity,
            self.proposal.replacement.as_bytes(),
        );
        // Verify the exact immutable staging buffer independently of provider
        // claims and the descriptor used by the pending human review.
        if expected.digest != self.proposal.staged_digest
            || expected.size as usize != self.proposal.staged_size()
        {
            return reject(runtime, Error::Mismatch);
        }
        runtime.reserve_action(current, &self.challenge, now)?;
        let fault = match fault {
            FixtureFault::ChangedBeforeCommit(changed) => {
                *file = changed;
                FixtureFault::None
            }
            FixtureFault::CancelBeforeCommit => {
                cancelled.store(true, Ordering::Release);
                FixtureFault::None
            }
            other => other,
        };
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(Error::Cancelled);
        }
        runtime.check_action(current, finish)?;
        if let Err(error) = self.check_source(file) {
            // Fixture can prove no commit was performed. Never retry under
            // this run; demand a new inspect/review even if data reappears.
            runtime.observe(current, METADATA_BYTES, finish)?;
            runtime.verify(current, Outcome::KnownFailure, finish)?;
            return reject(runtime, error);
        }
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(Error::Cancelled);
        }
        // Only in-memory fixture bytes are replaced. No name resolution,
        // actual staged file, write/rename syscall, or remote action occurs.
        file.bytes = self.proposal.replacement.into_bytes();
        file.identity = new_identity;
        let lost = matches!(fault, FixtureFault::ConnectionLostAfterCommit);
        if let FixtureFault::ChangedBeforeVerification(changed) = fault {
            *file = changed;
        }
        let verified = !lost
            && file.target == current
            && file.path == self.proposal.source.path
            && file.facts().is_ok_and(|actual| actual == expected);
        runtime.observe(current, METADATA_BYTES, finish)?;
        if cancelled.load(Ordering::Acquire) {
            runtime.cancel();
            return Err(Error::Cancelled);
        }
        let outcome = if verified {
            Outcome::VerifiedSuccess
        } else {
            Outcome::Uncertain
        };
        runtime.verify(current, outcome, finish)?;
        Ok(Receipt {
            run: runtime.run_id(),
            request: self.challenge.request().id,
            outcome,
            fixture_replaced: true,
            verified_facts: verified.then_some(expected),
        })
    }
}

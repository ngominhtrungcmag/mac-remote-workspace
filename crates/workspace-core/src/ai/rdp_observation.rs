//! Read-only consent and redaction fixtures for a selected RDP frame.
//! No screenshot acquisition, live desktop input, clipboard, remote/helper
//! connection, filesystem, provider request, or production operation.

use super::delegation::{Environment, TargetBinding};
use crate::rdp::{CertificateFingerprint, CertificateTrust, MAX_FRAME_DIMENSION};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fmt,
    num::NonZeroU64,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_FIXTURE_BYTES: usize = 1024 * 1024;
const MAX_REGION_BYTES: usize = 64 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024;
const MAX_MASKS: usize = 16;
const MAX_STEPS: u8 = 8;
const METADATA_BYTES: u32 = 128;
const MAX_DURATION: Duration = Duration::from_secs(120);
const FRAME_AGE: Duration = Duration::from_secs(15);
const APPROVAL_AGE: Duration = Duration::from_secs(5);
const MAX_EVENTS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    UnqualifiedBoundary,
    UnsupportedEnvironment,
    InvalidGeometry,
    TooLarge,
    InvalidBudget,
    UnsafeContext,
    UntrustedPeer,
    TargetChanged,
    ForeignFixture,
    UnknownPrivacy,
    UnmaskedPrivateRegion,
    InvalidMask,
    ClockInvalid,
    Expired,
    StaleFrame,
    Replay,
    Inactive,
    Busy,
    NoPending,
    StaleReview,
    ApprovalRequired,
    ApprovalExpired,
    UserDenied,
    BudgetExceeded,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Boundary {
    SyntheticFixture,
    NativeUnqualified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Result<Self, Error> {
        if width == 0
            || height == 0
            || x.checked_add(width)
                .is_none_or(|end| end > MAX_FRAME_DIMENSION)
            || y.checked_add(height)
                .is_none_or(|end| end > MAX_FRAME_DIMENSION)
        {
            return Err(Error::InvalidGeometry);
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }
    pub fn x(self) -> u32 {
        self.x
    }
    pub fn y(self) -> u32 {
        self.y
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
    fn right(self) -> u32 {
        self.x + self.width
    }
    fn bottom(self) -> u32 {
        self.y + self.height
    }
    fn contains(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
    fn contains_point(self, x: u32, y: u32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if x < right && y < bottom {
            Some(Self {
                x,
                y,
                width: right - x,
                height: bottom - y,
            })
        } else {
            None
        }
    }
    fn rgba_len(self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * 4
    }
}

/// Exact physical pixel dimensions of one selected displayed surface. Not
/// coordinates in the local macOS desktop or any other remote session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dimensions(Rect);
impl Dimensions {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        Ok(Self(Rect::new(0, 0, width, height)?))
    }
    pub fn width(self) -> u32 {
        self.0.width
    }
    pub fn height(self) -> u32 {
        self.0.height
    }
}

/// Opaque app-owned surface identity and generations. Changes to selected
/// window, foreground context or visibility must revoke native consent.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Surface {
    pub id: NonZeroU64,
    pub generation: NonZeroU64,
    pub foreground_generation: NonZeroU64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenState {
    HarmlessSample,
    Login,
    Locked,
    PermissionPrompt,
    AmbiguousDialog,
    Unknown,
    Disconnected,
}

/// Trusted app fixture facts; a model cannot declare the foreground safe,
/// a peer trusted, or its frame current. Real detection is not implemented.
#[derive(Clone, Eq, PartialEq)]
pub struct FrameMeta {
    pub target: TargetBinding,
    pub peer: CertificateTrust,
    pub surface: Surface,
    pub sequence: NonZeroU64,
    pub dimensions: Dimensions,
    pub state: ScreenState,
    pub visible: bool,
    pub captured_at: Instant,
}
impl fmt::Debug for FrameMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameMeta")
            .field("dimensions", &self.dimensions)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}
impl FrameMeta {
    fn fingerprint(&self) -> Result<CertificateFingerprint, Error> {
        match self.peer {
            CertificateTrust::Trusted { fingerprint } => Ok(fingerprint),
            _ => Err(Error::UntrustedPeer),
        }
    }
    fn safe(&self, now: Instant) -> Result<(), Error> {
        if !matches!(
            self.target.environment,
            Environment::Development | Environment::Test
        ) {
            return Err(Error::UnsupportedEnvironment);
        }
        self.fingerprint()?;
        if !self.visible || self.state != ScreenState::HarmlessSample {
            return Err(Error::UnsafeContext);
        }
        if now
            .checked_duration_since(self.captured_at)
            .is_none_or(|age| age >= FRAME_AGE)
        {
            return Err(Error::StaleFrame);
        }
        Ok(())
    }
}

/// Trusted *synthetic* sample labels. No image analysis, DLP claim or native
/// recognition of a password field is implemented. Unknown privacy denies
/// the entire frame. All known private rectangles must be masked in review.
#[derive(Clone, Eq, PartialEq)]
pub enum Privacy {
    Unknown,
    ReviewedSample { private_regions: Vec<Rect> },
}

/// In-memory synthetic RGBA fixture (not a screenshot or helper frame). Raw
/// pixels have no getter, Debug or serialization; bounded before copying.
pub struct FixtureFrame {
    metadata: FrameMeta,
    pixels: Vec<u8>,
    privacy: Privacy,
    digest: [u8; 32],
}
impl FixtureFrame {
    pub fn new(
        metadata: FrameMeta,
        synthetic_rgba: &[u8],
        privacy: Privacy,
    ) -> Result<Self, Error> {
        let bytes = metadata.dimensions.0.rgba_len();
        if bytes > MAX_FIXTURE_BYTES as u64 {
            return Err(Error::TooLarge);
        }
        if synthetic_rgba.len() as u64 != bytes {
            return Err(Error::InvalidGeometry);
        }
        if let Privacy::ReviewedSample { private_regions } = &privacy
            && (private_regions.len() > MAX_MASKS
                || private_regions
                    .iter()
                    .any(|r| !metadata.dimensions.0.contains(*r)))
        {
            return Err(Error::InvalidMask);
        }
        Ok(Self {
            metadata,
            pixels: synthetic_rgba.to_vec(),
            privacy,
            digest: Sha256::digest(synthetic_rgba).into(),
        })
    }

    fn verify_selection(&self, current: &FrameMeta, selected: &Selection) -> Result<(), Error> {
        if &self.metadata != current {
            return Err(Error::ForeignFixture);
        }
        if !current.dimensions.0.contains(selected.region) {
            return Err(Error::InvalidGeometry);
        }
        let Privacy::ReviewedSample { private_regions } = &self.privacy else {
            return Err(Error::UnknownPrivacy);
        };
        for private in private_regions {
            if let Some(overlap) = private.intersection(selected.region)
                && !selected.masks.iter().any(|mask| mask.contains(overlap))
            {
                return Err(Error::UnmaskedPrivateRegion);
            }
        }
        Ok(())
    }
}

/// User-selected region and absolute screen-space masks, themselves wholly
/// within that exact region. Conservative single-mask coverage per known
/// private overlap (does not infer arbitrary unions or sensitivity).
#[derive(Clone, Eq, PartialEq)]
pub struct Selection {
    region: Rect,
    masks: Vec<Rect>,
}
impl Selection {
    pub fn new(region: Rect, masks: Vec<Rect>) -> Result<Self, Error> {
        if region.rgba_len() > MAX_REGION_BYTES as u64 {
            return Err(Error::TooLarge);
        }
        if masks.len() > MAX_MASKS || masks.iter().any(|mask| !region.contains(*mask)) {
            return Err(Error::InvalidMask);
        }
        Ok(Self { region, masks })
    }
    pub fn region(&self) -> Rect {
        self.region
    }
    pub fn masks(&self) -> &[Rect] {
        &self.masks
    }
    fn charge(&self) -> u32 {
        self.region.rgba_len() as u32 + METADATA_BYTES
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    pub duration: Duration,
    pub observations: u8,
    pub output_bytes: u64,
}
impl Budget {
    fn valid(self) -> bool {
        !self.duration.is_zero()
            && self.duration <= MAX_DURATION
            && (1..=MAX_STEPS).contains(&self.observations)
            && (1..=MAX_TOTAL_BYTES).contains(&self.output_bytes)
    }
}

/// Immutable exact review challenge, not a bearer token. A user decision is
/// separate from proposing and from consuming the approved synthetic frame.
/// ```compile_fail
/// use workspace_core::ai::rdp_observation::Challenge;
/// let _ = Challenge {};
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct Challenge {
    run: NonZeroU64,
    frame: FrameMeta,
    selection: Selection,
    privacy: Privacy,
    digest: [u8; 32],
}
impl Challenge {
    pub fn frame(&self) -> &FrameMeta {
        &self.frame
    }
    pub fn selection(&self) -> &Selection {
        &self.selection
    }
    pub fn reserved_bytes(&self) -> u32 {
        self.selection.charge()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Active,
    Cancelled,
    Revoked,
    TakenOver,
    Expired,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Proposed,
    Approved,
    Denied(Error),
    Observed {
        charged_bytes: u32,
        masked_pixels: u32,
    },
    Stopped(Status),
}
struct Pending {
    challenge: Challenge,
    approved_at: Option<Instant>,
}

/// A separate, explicit per-session read-only fixture consent boundary.
/// Generic SSH grant/AI draft approval is not permission to inspect RDP
/// pixels. No method or descriptor for input/clipboard/remote actions.
pub struct Consent {
    run: NonZeroU64,
    target: TargetBinding,
    peer: CertificateFingerprint,
    surface: Surface,
    dimensions: Dimensions,
    expiry: Instant,
    clock: Instant,
    last_frame: u64,
    steps: u8,
    bytes: u64,
    pending: Option<Pending>,
    status: Status,
    audit: VecDeque<Event>,
}
impl Consent {
    pub fn new(
        run: NonZeroU64,
        current: &FrameMeta,
        boundary: Boundary,
        budget: Budget,
        now: Instant,
    ) -> Result<Self, Error> {
        if boundary != Boundary::SyntheticFixture {
            return Err(Error::UnqualifiedBoundary);
        }
        if !budget.valid() {
            return Err(Error::InvalidBudget);
        }
        current.safe(now)?;
        Ok(Self {
            run,
            target: current.target,
            peer: current.fingerprint()?,
            surface: current.surface,
            dimensions: current.dimensions,
            expiry: now
                .checked_add(budget.duration)
                .ok_or(Error::InvalidBudget)?,
            clock: now,
            last_frame: current.sequence.get() - 1,
            steps: budget.observations,
            bytes: budget.output_bytes,
            pending: None,
            status: Status::Active,
            audit: VecDeque::new(),
        })
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn remaining(&self) -> (u8, u64) {
        (self.steps, self.bytes)
    }
    pub fn audit(&self) -> impl Iterator<Item = &Event> {
        self.audit.iter()
    }
    fn log(&mut self, event: Event) {
        if self.audit.len() == MAX_EVENTS {
            self.audit.pop_front();
        }
        self.audit.push_back(event);
    }
    fn deny<T>(&mut self, reason: Error) -> Result<T, Error> {
        self.log(Event::Denied(reason));
        Err(reason)
    }
    fn stop(&mut self, status: Status) {
        if self.status == Status::Active {
            self.pending = None;
            self.status = status;
            self.log(Event::Stopped(status));
        }
    }
    fn revoke_error<T>(&mut self, reason: Error) -> Result<T, Error> {
        self.stop(Status::Revoked);
        self.deny(reason)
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

    /// Current facts must come separately from the trusted selected view on
    /// every proposal/approval/consumption. Cached review fields are not live
    /// evidence; real native capture/confinement is unqualified and disabled.
    pub fn check_live(
        &mut self,
        current: &FrameMeta,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<(), Error> {
        if self.status != Status::Active {
            return self.deny(Error::Inactive);
        }
        if cancelled.load(Ordering::Acquire) {
            self.cancel();
            return self.deny(Error::Cancelled);
        }
        if now < self.clock {
            return self.revoke_error(Error::ClockInvalid);
        }
        self.clock = now;
        if now >= self.expiry {
            self.stop(Status::Expired);
            return self.deny(Error::Expired);
        }
        if let Err(reason) = current.safe(now) {
            return self.revoke_error(reason);
        }
        if current.target != self.target
            || current.fingerprint() != Ok(self.peer)
            || current.surface != self.surface
            || current.dimensions != self.dimensions
        {
            return self.revoke_error(Error::TargetChanged);
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| &p.challenge.frame != current)
        {
            return self.revoke_error(Error::StaleFrame);
        }
        Ok(())
    }

    pub fn propose(
        &mut self,
        current: &FrameMeta,
        fixture: &FixtureFrame,
        selection: Selection,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Challenge, Error> {
        self.check_live(current, now, cancelled)?;
        if self.steps == 0 {
            return self.deny(Error::BudgetExceeded);
        }
        self.steps -= 1; // rejected proposals consume local step budget too
        if self.pending.is_some() {
            return self.deny(Error::Busy);
        }
        if current.sequence.get() <= self.last_frame {
            return self.deny(Error::Replay);
        }
        self.last_frame = current.sequence.get();
        if let Err(reason) = fixture.verify_selection(current, &selection) {
            return self.deny(reason);
        }
        if u64::from(selection.charge()) > self.bytes {
            return self.deny(Error::BudgetExceeded);
        }
        let challenge = Challenge {
            run: self.run,
            frame: current.clone(),
            selection,
            privacy: fixture.privacy.clone(),
            digest: fixture.digest,
        };
        self.pending = Some(Pending {
            challenge: challenge.clone(),
            approved_at: None,
        });
        self.log(Event::Proposed);
        Ok(challenge)
    }

    pub fn decide(
        &mut self,
        current: &FrameMeta,
        challenge: &Challenge,
        approve: bool,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<(), Error> {
        self.check_live(current, now, cancelled)?;
        let Some(pending) = self.pending.as_mut() else {
            return self.deny(Error::NoPending);
        };
        if &pending.challenge != challenge {
            return self.revoke_error(Error::StaleReview);
        }
        if !approve {
            self.pending = None;
            return self.deny(Error::UserDenied);
        }
        if pending.approved_at.is_some() {
            return self.deny(Error::Replay);
        }
        pending.approved_at = Some(now);
        self.log(Event::Approved);
        Ok(())
    }

    /// Only approved local synthetic bytes are cropped and redacted. No
    /// screen capture, real screenshot ingestion or provider export API.
    pub fn observe(
        &mut self,
        current: &FrameMeta,
        fixture: &FixtureFrame,
        challenge: &Challenge,
        now: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Observation, Error> {
        self.check_live(current, now, cancelled)?;
        let Some(pending) = self.pending.as_ref() else {
            return self.deny(Error::NoPending);
        };
        if &pending.challenge != challenge {
            return self.revoke_error(Error::StaleReview);
        }
        let Some(approved_at) = pending.approved_at else {
            return self.deny(Error::ApprovalRequired);
        };
        if now.duration_since(approved_at) >= APPROVAL_AGE {
            return self.revoke_error(Error::ApprovalExpired);
        }
        if let Err(reason) = fixture.verify_selection(current, &challenge.selection) {
            return self.revoke_error(reason);
        }
        if fixture.digest != challenge.digest || fixture.privacy != challenge.privacy {
            return self.revoke_error(Error::ForeignFixture);
        }
        let charge = challenge.selection.charge();
        if u64::from(charge) > self.bytes {
            return self.revoke_error(Error::BudgetExceeded);
        }
        self.pending = None; // consume approval and reserve bytes once
        self.bytes -= u64::from(charge);
        let region = challenge.selection.region;
        let mut output = Vec::with_capacity(region.rgba_len() as usize);
        let mut masked = 0_u32;
        let stride = current.dimensions.width() as usize * 4;
        for y in region.y..region.bottom() {
            if cancelled.load(Ordering::Acquire) {
                self.cancel();
                return self.deny(Error::Cancelled);
            }
            for x in region.x..region.right() {
                if challenge
                    .selection
                    .masks
                    .iter()
                    .any(|mask| mask.contains_point(x, y))
                {
                    // Mask all RGB channels AND alpha, not transparent pixels
                    // retaining private bytes underneath the visual mask.
                    output.extend_from_slice(&[0, 0, 0, 255]);
                    masked += 1;
                } else {
                    let offset = y as usize * stride + x as usize * 4;
                    output.extend_from_slice(&fixture.pixels[offset..offset + 4]);
                }
            }
        }
        if cancelled.load(Ordering::Acquire) {
            self.cancel();
            return self.deny(Error::Cancelled);
        }
        self.log(Event::Observed {
            charged_bytes: charge,
            masked_pixels: masked,
        });
        Ok(Observation {
            run: self.run,
            target: self.target,
            frame: current.sequence,
            region,
            pixels: output,
            masked_pixels: masked,
            charged_bytes: charge,
        })
    }
}

/// Actual masked *synthetic* local preview only. Private construction, no
/// raw source frame getter, Debug, Clone, serialization or provider channel.
pub struct Observation {
    run: NonZeroU64,
    target: TargetBinding,
    frame: NonZeroU64,
    region: Rect,
    pixels: Vec<u8>,
    masked_pixels: u32,
    charged_bytes: u32,
}
impl Observation {
    pub fn run(&self) -> NonZeroU64 {
        self.run
    }
    pub fn target(&self) -> TargetBinding {
        self.target
    }
    pub fn frame_sequence(&self) -> NonZeroU64 {
        self.frame
    }
    pub fn region(&self) -> Rect {
        self.region
    }
    pub fn local_preview_rgba(&self) -> &[u8] {
        &self.pixels
    }
    pub fn masked_pixels(&self) -> u32 {
        self.masked_pixels
    }
    pub fn charged_bytes(&self) -> u32 {
        self.charged_bytes
    }
}

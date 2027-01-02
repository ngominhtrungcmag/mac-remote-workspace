//! Experimental, opt-in LOCAL shell metadata model. This is intentionally
//! not connected to a terminal's byte stream, SSH, agent actions, or storage.
//! A future transport must independently establish an isolated marker source;
//! a correlation token is not authentication or proof of command execution.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const VERSION: &str = "MRW-SHELL/1";
const MAX_CWD_BYTES: usize = 1024;
const MAX_FRAME_BYTES: usize = 2200;
const MAX_RECORDS: usize = 200;
const MAX_QUERY_BYTES: usize = 128;
const MAX_PREVIEW_BYTES: usize = 8192;

/// Only these local shell fixture formats are understood. No heuristics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shell {
    Bash,
    Zsh,
}

impl Shell {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            _ => None,
        }
    }
}

/// Opaque per-session correlation ID. The future local adapter must create a
/// fresh 128-bit random value. It is deliberately not an access credential,
/// serializable metadata, or a proof that the marker source is trusted.
pub struct SessionToken([u8; 32]);

impl SessionToken {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        if value.len() != 32 || !value.bytes().all(is_lower_hex) {
            return Err("Invalid shell metadata session token.");
        }
        let mut token = [0; 32];
        token.copy_from_slice(value.as_bytes());
        Ok(Self(token))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseReason {
    NestedShell,
    Multiplexer,
    Unsupported,
    AmbiguousMarker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Disabled,
    AwaitingHello,
    Ready,
    CommandPending,
    Suspended(PauseReason),
}

/// A marker's claimed exit status, NOT authorization, a verified remote
/// command result, or a guarantee about child commands or remote state.
#[derive(Clone, Eq, PartialEq)]
pub struct CompletedCommand {
    pub sequence: u64,
    pub shell: Shell,
    /// Untrusted pointer for display/search only. Do not open, normalize,
    /// interpolate, or use it as a connection or command target.
    pub directory: Option<String>,
    pub reported_exit_status: u8,
    /// Approximation from the local monotonic times of marker receipt.
    pub observed_elapsed: Duration,
    pub bookmarked: bool,
}

struct Pending {
    sequence: u64,
    directory: Option<String>,
    observed_start: Instant,
}

enum Event {
    Hello(Shell),
    Begin(u64, Option<String>),
    End(u64, u8),
    Suspend(PauseReason),
}

/// No filesystem, clipboard, PTY, session reconnect or execution API.
/// Command text and terminal input/output are never collected here.
pub struct ShellHistory {
    state: State,
    configured: Option<(Shell, SessionToken)>,
    next_sequence: u64,
    pending: Option<Pending>,
    frame: Vec<u8>,
    records: VecDeque<CompletedCommand>,
}

impl Default for ShellHistory {
    fn default() -> Self {
        Self {
            state: State::Disabled,
            configured: None,
            next_sequence: 1,
            pending: None,
            frame: Vec::new(),
            records: VecDeque::new(),
        }
    }
}

impl ShellHistory {
    /// Explicit opt-in to a newly created LOCAL sideband source only.
    /// No shell is started. The current product does not call this method.
    pub fn enable_local(&mut self, shell: Shell, token: SessionToken) {
        self.clear_and_disable();
        self.configured = Some((shell, token));
        self.state = State::AwaitingHello;
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Accept only bytes from a separately established metadata source;
    /// never feed terminal output, OSC, shell input, or remote SSH bytes.
    /// Any ambiguous, oversized, stale, wrong-session or unsupported marker
    /// stops recording until a fresh explicit opt-in.
    pub fn accept_sideband(&mut self, bytes: &[u8], received_at: Instant) -> State {
        if matches!(self.state, State::Disabled | State::Suspended(_)) {
            return self.state;
        }

        for &byte in bytes {
            if byte == b'\n' {
                let event = self
                    .configured
                    .as_ref()
                    .and_then(|(_, token)| parse_event(&self.frame, token));
                self.frame.clear();
                if event.is_none_or(|event| !self.apply(event, received_at)) {
                    self.suspend(PauseReason::AmbiguousMarker);
                }
                if matches!(self.state, State::Suspended(_)) {
                    break;
                }
            } else if self.frame.len() == MAX_FRAME_BYTES {
                self.suspend(PauseReason::AmbiguousMarker);
                break;
            } else {
                self.frame.push(byte);
            }
        }
        self.state
    }

    /// Closing the marker source never completes a pending command.
    pub fn source_closed(&mut self) {
        if !matches!(self.state, State::Disabled | State::Suspended(_)) {
            self.suspend(PauseReason::Unsupported);
        }
    }

    fn suspend(&mut self, reason: PauseReason) {
        self.pending = None;
        self.frame.clear();
        self.state = State::Suspended(reason);
    }

    fn apply(&mut self, event: Event, at: Instant) -> bool {
        let Some((shell, _)) = self.configured.as_ref() else {
            return false;
        };
        match (self.state, event) {
            (State::AwaitingHello, Event::Hello(observed)) if observed == *shell => {
                self.state = State::Ready;
            }
            (_, Event::Suspend(reason)) => self.suspend(reason),
            (State::Ready, Event::Begin(sequence, directory)) if sequence == self.next_sequence => {
                self.pending = Some(Pending {
                    sequence,
                    directory,
                    observed_start: at,
                });
                self.state = State::CommandPending;
            }
            (State::CommandPending, Event::End(sequence, reported_exit_status)) => {
                let Some(pending) = self.pending.take() else {
                    return false;
                };
                let Some(next) = sequence.checked_add(1) else {
                    return false;
                };
                let Some(observed_elapsed) = at.checked_duration_since(pending.observed_start)
                else {
                    return false;
                };
                if sequence != pending.sequence {
                    return false;
                }
                if self.records.len() == MAX_RECORDS {
                    self.records.pop_front();
                }
                self.records.push_back(CompletedCommand {
                    sequence,
                    shell: *shell,
                    directory: pending.directory,
                    reported_exit_status,
                    observed_elapsed,
                    bookmarked: false,
                });
                self.next_sequence = next;
                self.state = State::Ready;
            }
            _ => return false,
        }
        true
    }

    pub fn records(&self) -> impl DoubleEndedIterator<Item = &CompletedCommand> {
        self.records.iter()
    }

    /// Search local metadata, not raw command lines or terminal transcripts.
    /// Most recent entries first, including bookmarked results if requested.
    pub fn search(&self, query: &str, bookmarked_only: bool) -> Vec<&CompletedCommand> {
        if query.len() > MAX_QUERY_BYTES || unsafe_display(query) {
            return Vec::new();
        }
        self.records()
            .rev()
            .filter(|record| {
                (!bookmarked_only || record.bookmarked)
                    && (query.is_empty()
                        || record
                            .directory
                            .as_ref()
                            .is_some_and(|path| path.contains(query))
                        || record.sequence.to_string().contains(query)
                        || record.reported_exit_status.to_string().contains(query))
            })
            .collect()
    }

    /// Bookmarks are local metadata only, never a reconnect or run operation.
    /// Old records (including bookmarks) remain subject to the same cap.
    pub fn set_bookmark(&mut self, sequence: u64, bookmarked: bool) -> bool {
        if let Some(record) = self.records.iter_mut().find(|r| r.sequence == sequence) {
            record.bookmarked = bookmarked;
            true
        } else {
            false
        }
    }

    /// A copyable *description*, not an executable command.
    pub fn summary_for_copy(&self, sequence: u64) -> Option<String> {
        let record = self.records().find(|r| r.sequence == sequence)?;
        Some(format!(
            "Command marker #{}; reported exit {}; observed {} ms; directory: {}",
            record.sequence,
            record.reported_exit_status,
            record.observed_elapsed.as_millis(),
            record.directory.as_deref().unwrap_or("(not reported)"),
        ))
    }

    /// Only text the user has separately chosen for review, never a command
    /// captured from a shell or from keyboard/clipboard events. This creates
    /// an ephemeral single-line review value; it does NOT insert or execute it,
    /// append Enter, write the clipboard, or retain text in history.
    pub fn prepare_review<'a>(
        &self,
        sequence: u64,
        user_selected_text: &'a str,
    ) -> Result<ReviewPreview<'a>, &'static str> {
        if !self.records().any(|record| record.sequence == sequence) {
            return Err("This command marker is no longer available.");
        }
        if user_selected_text.trim().is_empty()
            || user_selected_text.len() > MAX_PREVIEW_BYTES
            || unsafe_display(user_selected_text)
        {
            return Err("Review text must be one non-empty line without control characters.");
        }
        Ok(ReviewPreview { user_selected_text })
    }

    /// Purge all metadata and incomplete frames. No automatic resumption.
    pub fn clear_and_disable(&mut self) {
        *self = Self::default();
    }
}

/// Borrowed, transient display only; no serialization, Debug or send API.
pub struct ReviewPreview<'a> {
    user_selected_text: &'a str,
}

impl ReviewPreview<'_> {
    pub fn display_text(&self) -> &str {
        self.user_selected_text
    }
}

fn is_lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn hex_digit(byte: u8) -> u8 {
    if byte.is_ascii_digit() {
        byte - b'0'
    } else {
        byte - b'a' + 10
    }
}

fn unsafe_display(value: &str) -> bool {
    value.chars().any(|chr| {
        chr.is_control()
            || matches!(
                chr,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
    })
}

fn directory(value: &str) -> Option<Option<String>> {
    if value == "-" {
        return Some(None);
    }
    if value.is_empty()
        || value.len() > MAX_CWD_BYTES * 2
        || !value.len().is_multiple_of(2)
        || !value.bytes().all(is_lower_hex)
    {
        return None;
    }
    let decoded = value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| hex_digit(pair[0]) * 16 + hex_digit(pair[1]))
        .collect::<Vec<_>>();
    let path = String::from_utf8(decoded).ok()?;
    // Bash/Zsh report POSIX paths; don't resolve or read the filesystem.
    (path.starts_with('/') && !unsafe_display(&path)).then_some(Some(path))
}

fn number<T: std::str::FromStr>(value: &str) -> Option<T> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

fn parse_event(frame: &[u8], token: &SessionToken) -> Option<Event> {
    let mut fields = std::str::from_utf8(frame).ok()?.split('\t');
    if fields.next()? != VERSION || fields.next()?.as_bytes() != token.0 {
        return None;
    }
    let event = match fields.next()? {
        "hello" => Event::Hello(Shell::parse(fields.next()?)?),
        "begin" => Event::Begin(number(fields.next()?)?, directory(fields.next()?)?),
        "end" => Event::End(number(fields.next()?)?, number(fields.next()?)?),
        "suspend" => Event::Suspend(match fields.next()? {
            "nested" => PauseReason::NestedShell,
            "tmux" => PauseReason::Multiplexer,
            "unsupported" => PauseReason::Unsupported,
            _ => return None,
        }),
        _ => return None,
    };
    fields.next().is_none().then_some(event)
}

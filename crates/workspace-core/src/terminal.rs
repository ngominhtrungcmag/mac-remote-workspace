//! An explicitly started PTY, with bounded in-memory I/O.

#![allow(
    unsafe_code,
    reason = "PTY, serial device and process lifecycle adapters"
)]

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

#[cfg(unix)]
use std::time::Instant;

#[cfg(target_os = "macos")]
use std::{
    fs::File,
    os::unix::io::{AsRawFd, FromRawFd},
};

mod output;

use portable_pty::MasterPty;
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};

pub const ROWS: u16 = 24;
pub const COLS: u16 = 80;
const POLL: Duration = Duration::from_millis(15);
const MAX_INPUT: usize = 256;
const SHELL_PROMPT: &str = "workspace> ";

/// Per-session retained scrollback capacity, fixed at parser creation. No
/// parser/state recreation on appearance changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbackLimit {
    Off,
    Compact,
    Standard,
    #[default]
    Full,
}

impl ScrollbackLimit {
    pub const ALL: [Self; 4] = [Self::Off, Self::Compact, Self::Standard, Self::Full];

    pub const fn rows(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Compact => 1_000,
            Self::Standard => 5_000,
            Self::Full => 10_000,
        }
    }

    pub const fn from_rows(rows: usize) -> Option<Self> {
        match rows {
            0 => Some(Self::Off),
            1_000 => Some(Self::Compact),
            5_000 => Some(Self::Standard),
            10_000 => Some(Self::Full),
            _ => None,
        }
    }
}

/// Fixed platform-provided shells; no arbitrary executable or command string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalShell {
    #[default]
    System,
    #[cfg(unix)]
    Bash,
    #[cfg(unix)]
    Zsh,
}

impl LocalShell {
    pub const ALL: &'static [Self] = &[
        Self::System,
        #[cfg(unix)]
        Self::Bash,
        #[cfg(unix)]
        Self::Zsh,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            #[cfg(unix)]
            Self::Bash => "bash",
            #[cfg(unix)]
            Self::Zsh => "zsh",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|shell| shell.id() == value)
    }

    pub fn available(self) -> bool {
        self.executable().is_ok()
    }

    fn executable(self) -> Result<PathBuf, &'static str> {
        let executable = match self {
            Self::System => shell_path().map_err(|_| "The system shell could not be located.")?,
            #[cfg(unix)]
            Self::Bash => PathBuf::from("/bin/bash"),
            #[cfg(unix)]
            Self::Zsh => PathBuf::from("/bin/zsh"),
        };
        let metadata = std::fs::metadata(&executable).map_err(
            |_| "The selected system shell is unavailable. Choose another shell in Settings.",
        )?;
        if !executable.is_absolute() || !metadata.is_file() {
            return Err(
                "The selected system shell is not an executable file. Choose another shell.",
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err("The selected system shell is not executable. Choose another shell.");
            }
        }
        Ok(executable)
    }
}

/// Non-secret per-device preferences. None retains the disposable working
/// directory; HOME remains disposable even with a user-selected directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalShellOptions {
    shell: LocalShell,
    directory: Option<PathBuf>,
}

impl LocalShellOptions {
    pub fn new(shell: LocalShell, directory: Option<PathBuf>) -> Result<Self, &'static str> {
        if let Some(path) = &directory {
            validate_local_directory_path(path)?;
        }
        Ok(Self { shell, directory })
    }

    pub fn shell(&self) -> LocalShell {
        self.shell
    }
    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// Does not spawn. Revalidate the directory at the time of an explicit start.
    pub fn validated(&self) -> Result<Self, &'static str> {
        self.shell.executable()?;
        let directory = if let Some(path) = &self.directory {
            validate_local_directory_path(path)?;
            let canonical = path.canonicalize().map_err(|_| "The selected starting folder is unavailable. Choose another folder in Settings.")?;
            validate_local_directory_path(&canonical)?;
            if !canonical.is_dir() {
                return Err(
                    "The selected starting path is not a directory. Choose a folder in Settings.",
                );
            }
            Some(canonical)
        } else {
            None
        };
        Ok(Self {
            shell: self.shell,
            directory,
        })
    }
}

fn validate_local_directory_path(path: &Path) -> Result<(), &'static str> {
    if !path.is_absolute()
        || path
            .to_str()
            .is_none_or(|value| value.len() > 4096 || value.chars().any(char::is_control))
    {
        return Err(
            "Choose an absolute starting folder without control characters (at most 4096 bytes).",
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Running,
    Stopped,
    Exited(u32),
    Failed(&'static str),
}

impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    /// Input is accepted only while the PTY has reached its running state.
    /// Terminal consumers use this guard to disable editing during startup,
    /// shutdown, and after a session has ended.
    pub fn accepts_input(self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn closed(self) -> bool {
        !self.active()
    }
}

pub use vt100::Color;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

pub struct Run {
    pub col: u16,
    pub width: u16,
    pub style: Style,
    pub text: String,
}

fn styled_row(screen: &vt100::Screen, row: u16) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut join = false;
    for col in 0..screen.size().1 {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let style = Style {
            fg: cell.fgcolor(),
            bg: cell.bgcolor(),
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        };
        let text = cell.contents();
        // Isolate fallback fonts so their glyph advances cannot shift following columns.
        let simple = !cell.is_wide() && text.is_ascii();
        if !(simple && join && runs.last().is_some_and(|r| r.style == style)) {
            runs.push(Run {
                col,
                width: 0,
                style,
                text: String::new(),
            });
        }
        let run = runs.last_mut().unwrap();
        run.width += if cell.is_wide() { 2 } else { 1 };
        if text.is_empty() {
            run.text.push(' ')
        } else {
            run.text.push_str(text)
        }
        join = simple;
    }
    runs
}

pub struct Snapshot {
    alternate: bool,
    wrapped: Vec<bool>,
    pub offset: usize,
    pub runs: Vec<Vec<Run>>,
    pub size: (u16, u16),
    pub revision: u64,
    pub status: Status,
    pub lines: Vec<String>,
    pub cursor: Option<(u16, u16)>,
}

impl Run {
    /// Inclusive column range and grapheme for each occupied terminal cell.
    pub fn cells(&self) -> impl Iterator<Item = (u16, u16, &str)> {
        let ascii = self.text.is_ascii();
        (0..if ascii { self.width } else { 1 }).map(move |i| {
            let col = self.col + i;
            if ascii {
                (col, col, &self.text[i as usize..i as usize + 1])
            } else {
                (col, col + self.width - 1, self.text.as_str())
            }
        })
    }
}

impl Snapshot {
    /// The selection is viewport-relative. Never apply it to different text or
    /// to an alternate screen, even if its coordinates are still in bounds.
    pub fn same_selection_rows(&self, next: &Self, a: (usize, u16), b: (usize, u16)) -> bool {
        let rows = a.0.min(b.0)..=a.0.max(b.0);
        self.alternate == next.alternate
            && a.1.max(b.1) < next.size.1
            && self
                .lines
                .get(rows.clone())
                .is_some_and(|old| next.lines.get(rows.clone()) == Some(old))
            && self.wrapped.get(rows.clone()) == next.wrapped.get(rows)
    }

    pub fn word(&self, row: usize, col: u16) -> Option<(u16, u16)> {
        let mut start = None;
        let mut hit = false;
        let mut end = 0;
        for (a, b, text) in self.runs.get(row)?.iter().flat_map(Run::cells) {
            if text.trim().is_empty() {
                if hit {
                    break;
                }
                start = None;
                continue;
            }
            start.get_or_insert(a);
            hit |= (a..=b).contains(&col);
            end = b;
        }
        start.filter(|_| hit).map(|s| (s, end))
    }

    pub fn selected(&self, from: (usize, u16), to: (usize, u16)) -> String {
        let (first, last) = (from.min(to), from.max(to));
        let mut text = String::new();
        for (row, runs) in self
            .runs
            .iter()
            .enumerate()
            .take(last.0.saturating_add(1))
            .skip(first.0)
        {
            if row > first.0 && !self.wrapped[row - 1] {
                text.push('\n');
            }
            let mut line = String::new();
            for (a, b, glyph) in runs.iter().flat_map(Run::cells) {
                if (row, b) >= first && (row, a) <= last {
                    line.push_str(glyph);
                }
            }
            text.push_str(line.trim_end_matches(' '));
        }
        text
    }
}

/// Answers to terminal status queries, waiting to be written to the PTY.
/// ConPTY sends `CSI 6n` first and shows no output until it is answered.
#[derive(Default)]
struct Replies(Vec<u8>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if (i1, i2, c) != (None, None, 'n') {
            return;
        }
        let reply = match params {
            [[5]] => "\x1b[0n".to_owned(),
            [[6]] => {
                let (row, col) = screen.cursor_position();
                // A pending wrap leaves the column one past the edge.
                let col = (col + 1).min(screen.size().1);
                format!("\x1b[{};{col}R", row + 1)
            }
            _ => return,
        };
        // Untrusted output can repeat queries faster than input drains.
        if self.0.len() + reply.len() <= MAX_INPUT {
            self.0.extend_from_slice(reply.as_bytes());
        }
    }
}

struct Display {
    revision: u64,
    status: Status,
    pending_size: Option<(u16, u16)>,
    scrollback_limit: ScrollbackLimit,
    output_filter: output::Filter,
    parser: vt100::Parser<Replies>,
}

impl Display {
    fn process(&mut self, bytes: &[u8]) {
        self.output_filter.process(&mut self.parser, bytes);
    }

    fn scroll(&mut self, delta: isize) {
        let screen = self.parser.screen_mut();
        let old = screen.scrollback();
        screen.set_scrollback(old.saturating_add_signed(delta));
        if old != screen.scrollback() {
            self.revision += 1;
        }
    }

    #[cfg(test)]
    fn new() -> Self {
        Self::with_scrollback(ScrollbackLimit::default())
    }

    fn with_scrollback(scrollback_limit: ScrollbackLimit) -> Self {
        Self {
            revision: 1,
            status: Status::Starting,
            pending_size: None,
            scrollback_limit,
            output_filter: output::Filter::default(),
            parser: vt100::Parser::new_with_callbacks(
                ROWS,
                COLS,
                scrollback_limit.rows(),
                Replies::default(),
            ),
        }
    }
}

/// Xterm key sequences. Unmodified printable input belongs to the platform IME.
pub fn encode_key(
    key: &str,
    application: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> Option<Vec<u8>> {
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let final_byte = match key {
        "up" => 'A',
        "down" => 'B',
        "right" => 'C',
        "left" => 'D',
        "home" => 'H',
        "end" => 'F',
        "f1" => 'P',
        "f2" => 'Q',
        "f3" => 'R',
        "f4" => 'S',
        _ => '\0',
    };
    if final_byte != '\0' {
        let prefix = if application || key.starts_with('f') {
            'O'
        } else {
            '['
        };
        return Some(
            if modifier == 1 {
                format!("\x1b{prefix}{final_byte}")
            } else {
                format!("\x1b[1;{modifier}{final_byte}")
            }
            .into_bytes(),
        );
    }
    let number = match key {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => 0,
    };
    if number != 0 {
        return Some(
            if modifier == 1 {
                format!("\x1b[{number}~")
            } else {
                format!("\x1b[{number};{modifier}~")
            }
            .into_bytes(),
        );
    }
    let mut bytes = match key {
        "tab" if shift => b"\x1b[Z".to_vec(),
        "tab" => vec![9],
        "enter" => vec![13],
        "backspace" => vec![127],
        "escape" => vec![27],
        "space" if ctrl => vec![0],
        "space" if alt => vec![32],
        _ if ctrl => vec![match key.as_bytes() {
            [b'?' | b'8'] => 127,
            [b'2' | b' '] => 0,
            [n @ b'3'..=b'7'] => 27 + n - b'3',
            [c @ (b'@'..=b'_' | b'a'..=b'z')] => c & 31,
            _ => return None,
        }],
        _ if alt && key.chars().count() == 1 => {
            if shift {
                key.to_ascii_uppercase().into_bytes()
            } else {
                key.as_bytes().to_vec()
            }
        }
        _ => return None,
    };
    if alt {
        bytes.insert(0, 27)
    }
    Some(bytes)
}

#[derive(Clone, Copy)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

fn sgr_enabled(screen: &vt100::Screen) -> bool {
    screen.scrollback() == 0
        && screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None
        && screen.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr
}

fn sgr_mouse(code: u8, row: u16, col: u16, released: bool, alt: bool, ctrl: bool) -> Vec<u8> {
    let code = code + 8 * u8::from(alt) + 16 * u8::from(ctrl);
    let suffix = if released { 'm' } else { 'M' };
    format!(
        "\x1b[<{code};{};{}{suffix}",
        u32::from(col) + 1,
        u32::from(row) + 1
    )
    .into_bytes()
}

fn wheel_input(
    screen: &vt100::Screen,
    delta: isize,
    row: u16,
    col: u16,
    alt: bool,
    ctrl: bool,
) -> Option<Vec<u8>> {
    let (rows, cols) = screen.size();
    if delta == 0 || row >= rows || col >= cols {
        return None;
    }
    let bytes = if sgr_enabled(screen) {
        sgr_mouse(if delta > 0 { 64 } else { 65 }, row, col, false, alt, ctrl)
    } else if screen.alternate_screen()
        && screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
    {
        encode_key(
            if delta > 0 { "up" } else { "down" },
            screen.application_cursor(),
            false,
            false,
            false,
        )?
    } else {
        return None;
    };
    Some(bytes.repeat(delta.unsigned_abs().min(12)))
}

fn button_input(
    screen: &vt100::Screen,
    button: MouseButton,
    row: u16,
    col: u16,
    released: bool,
    alt: bool,
    ctrl: bool,
) -> Option<Vec<u8>> {
    let (rows, cols) = screen.size();
    if !sgr_enabled(screen)
        || row >= rows
        || col >= cols
        || (released && screen.mouse_protocol_mode() == vt100::MouseProtocolMode::Press)
    {
        return None;
    }
    let code = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    Some(sgr_mouse(code, row, col, released, alt, ctrl))
}

pub struct Terminal {
    input: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    display: Arc<Mutex<Display>>,
}

/// Match Unicode lowercase text but report byte ranges in the original row.
/// Only match at source character boundaries, including when lowercase expands
/// one character into multiple code points (for example İ -> i + dot).
fn search_row(line: &str, needle: &str, mut hit: impl FnMut(std::ops::Range<usize>)) {
    if line.is_ascii() {
        for (start, _) in line.to_ascii_lowercase().match_indices(needle) {
            hit(start..start + needle.len());
        }
        return;
    }
    let mut offsets = Vec::new();
    let mut folded = String::with_capacity(line.len());
    for (source, ch) in line.char_indices() {
        offsets.push((folded.len(), source));
        folded.extend(ch.to_lowercase());
    }
    offsets.push((folded.len(), line.len()));
    let mut from = 0;
    while let Some(found) = folded[from..].find(needle) {
        let start = from + found;
        let end = start + needle.len();
        if let (Ok(a), Ok(b)) = (
            offsets.binary_search_by_key(&start, |&(folded, _)| folded),
            offsets.binary_search_by_key(&end, |&(folded, _)| folded),
        ) {
            hit(offsets[a].1..offsets[b].1);
            from = end;
        } else {
            from = start + folded[start..].chars().next().unwrap().len_utf8();
        }
    }
}

pub struct SearchResult {
    pub count: usize,
    pub index: usize,
    revision: u64,
    hit: Option<(usize, u16, std::ops::Range<usize>)>,
}

impl Terminal {
    /// Run on the background executor. Restore the visible page before unlocking
    /// and discard stale results rather than blocking output for the entire scan.
    pub fn search(
        &self,
        query: String,
        index: usize,
    ) -> impl FnOnce() -> Option<SearchResult> + Send + 'static {
        let display = self.display.clone();
        move || {
            if query.is_empty() || query.len() > 256 {
                return None;
            }
            let query: String = query.chars().flat_map(char::to_lowercase).collect();
            let (revision, depth, rows, cols) = {
                let mut d = display.lock().unwrap();
                let screen = d.parser.screen_mut();
                let saved = screen.scrollback();
                screen.set_scrollback(usize::MAX);
                let depth = screen.scrollback();
                screen.set_scrollback(saved);
                let (rows, cols) = screen.size();
                (d.revision, depth, usize::from(rows), cols)
            };
            let mut result = SearchResult {
                revision,
                count: 0,
                index: 0,
                hit: None,
            };
            for start in (0..depth + rows).step_by(rows) {
                let offset = depth.saturating_sub(start);
                let skip = start.saturating_sub(depth);
                let lines = {
                    let mut d = display.lock().unwrap();
                    if d.revision != revision {
                        return None;
                    }
                    let screen = d.parser.screen_mut();
                    let saved = screen.scrollback();
                    screen.set_scrollback(offset);
                    let lines = screen.rows(0, cols).skip(skip).collect::<Vec<_>>();
                    screen.set_scrollback(saved);
                    lines
                };
                for (row, line) in lines.iter().enumerate() {
                    search_row(line, &query, |range| {
                        if result.count == 0 || result.count == index {
                            result.index = result.count;
                            result.hit = Some((offset, (skip + row) as u16, range));
                        }
                        result.count += 1;
                    });
                }
            }
            Some(result)
        }
    }

    pub fn reveal(&self, result: &SearchResult) -> Option<(usize, u16, u16)> {
        let (offset, row, range) = result.hit.as_ref()?;
        let mut d = self.display.lock().unwrap();
        if d.revision != result.revision {
            return None;
        }
        d.parser.screen_mut().set_scrollback(*offset);
        d.revision += 1;
        let mut byte = 0;
        let mut first = None;
        for (a, b, text) in styled_row(d.parser.screen(), *row)
            .iter()
            .flat_map(Run::cells)
        {
            byte += text.len();
            if byte > range.start {
                first.get_or_insert(a);
            }
            if byte >= range.end {
                return Some((usize::from(*row), first?, b));
            }
        }
        None
    }

    pub fn start() -> io::Result<Self> {
        Self::start_with_scrollback(ScrollbackLimit::default())
    }

    pub fn start_with_scrollback(scrollback_limit: ScrollbackLimit) -> io::Result<Self> {
        Self::start_worker(
            Arc::new(AtomicBool::new(false)),
            scrollback_limit,
            run_local,
        )
    }

    /// Actual retained row limit for this terminal, independent of Settings
    /// changes or another tab. It cannot be changed without losing history.
    pub fn scrollback_limit(&self) -> ScrollbackLimit {
        self.display.lock().unwrap().scrollback_limit
    }

    /// Starts only after an explicit caller action. Neither validation nor
    /// saving preferences allocates a PTY or opens a shell.
    pub fn start_local(options: &LocalShellOptions) -> Result<Self, &'static str> {
        Self::start_local_with_scrollback(options, ScrollbackLimit::default())
    }

    pub fn start_local_with_scrollback(
        options: &LocalShellOptions,
        scrollback_limit: ScrollbackLimit,
    ) -> Result<Self, &'static str> {
        if *options == LocalShellOptions::default() {
            return Self::start_with_scrollback(scrollback_limit)
                .map_err(|_| "Could not start the local terminal worker.");
        }
        let options = options.validated()?;
        Self::start_worker(
            Arc::new(AtomicBool::new(false)),
            scrollback_limit,
            move |input, stop, display| {
                // A selected removable/network directory can disappear between the
                // request and worker launch. Fail; never silently fall back to HOME.
                let options = options.validated()?;
                run_local_with_options(options, input, stop, display)
            },
        )
        .map_err(|_| "Could not start the local terminal worker.")
    }

    /// Starts a raw 115200-baud session on a macOS serial character device.
    ///
    /// Only `/dev/cu.<name>` devices are accepted. The device is opened without
    /// following symlinks, verified as a character device, and restored to its
    /// original termios settings when the session stops or is dropped.
    #[cfg(target_os = "macos")]
    pub fn start_serial(path: &str) -> io::Result<Self> {
        Self::start_serial_with_scrollback(path, ScrollbackLimit::default())
    }

    #[cfg(target_os = "macos")]
    pub fn start_serial_with_scrollback(
        path: &str,
        scrollback_limit: ScrollbackLimit,
    ) -> io::Result<Self> {
        let (device, restore) = open_serial_device(path)?;
        Self::start_serial_device(
            device,
            restore,
            Arc::new(AtomicBool::new(false)),
            scrollback_limit,
        )
    }

    #[cfg(target_os = "macos")]
    fn start_serial_device(
        device: File,
        restore: SerialTermios,
        stop: Arc<AtomicBool>,
        scrollback_limit: ScrollbackLimit,
    ) -> io::Result<Self> {
        Self::start_worker(stop, scrollback_limit, move |input, stop, display| {
            run_serial(device, restore, input, stop, display)
        })
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn start_ssh(
        command: CommandBuilder,
        home: tempfile::TempDir,
        stop: Arc<AtomicBool>,
        scrollback_limit: ScrollbackLimit,
    ) -> io::Result<Self> {
        Self::start_worker(stop, scrollback_limit, move |input, stop, display| {
            let result = run_command(command, false, input, stop, display);
            home.close()
                .map_err(|_| "Could not remove SSH session files")?;
            result
        })
    }

    fn start_worker(
        stop: Arc<AtomicBool>,
        scrollback_limit: ScrollbackLimit,
        run: impl FnOnce(
            Receiver<Vec<u8>>,
            &AtomicBool,
            &Mutex<Display>,
        ) -> Result<Status, &'static str>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let (input, rx) = mpsc::sync_channel(32);
        let display = Arc::new(Mutex::new(Display::with_scrollback(scrollback_limit)));
        let worker_stop = stop.clone();
        let worker_display = display.clone();
        thread::Builder::new()
            .name("workspace-pty".into())
            .spawn(move || {
                let status = run(rx, &worker_stop, &worker_display).unwrap_or_else(Status::Failed);
                set_status(&worker_display, status);
            })?;
        Ok(Self {
            input,
            stop,
            display,
        })
    }

    pub fn send(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.is_empty() || bytes.len() > MAX_INPUT {
            return Err("Terminal input is too large");
        }
        self.enqueue(bytes.to_vec())
    }

    /// False means the caller must confirm this exact multiline clipboard value.
    pub fn paste(&self, text: &str, confirmed: bool) -> Result<bool, &'static str> {
        if text.len() > 65536 {
            return Err("Paste exceeds the 64 KiB limit.");
        }
        let bracketed = {
            let d = self.display.lock().unwrap();
            if !d.status.accepts_input() || self.stop.load(Ordering::Relaxed) {
                return Err("The terminal has ended.");
            }
            d.parser.screen().bracketed_paste()
        };
        let mut body = text
            .replace("\x1b[201~", "")
            .replace("\u{9b}201~", "")
            .replace("\r\n", "\r")
            .replace('\n', "\r");
        body.retain(|c| !c.is_control() || matches!(c, '\r' | '\t'));
        if body.is_empty() {
            return Err("No pasteable text.");
        }
        if bracketed {
            body = format!("\x1b[200~{body}\x1b[201~");
        } else if !confirmed && body.contains('\r') {
            return Ok(false);
        }
        // One queue slot reserves the complete frame, including the closing marker.
        self.enqueue(body.into_bytes())?;
        Ok(true)
    }

    fn enqueue(&self, bytes: Vec<u8>) -> Result<(), &'static str> {
        self.input.try_send(bytes).map_err(|error| match error {
            TrySendError::Full(_) => "Terminal input is busy. Try again.",
            TrySendError::Disconnected(_) => "The terminal has ended.",
        })?;
        self.scroll(isize::MIN);
        Ok(())
    }

    pub fn wheel_input(
        &self,
        delta: isize,
        position: (u16, u16),
        alt: bool,
        ctrl: bool,
    ) -> Option<Vec<u8>> {
        let d = self.display.lock().unwrap();
        wheel_input(d.parser.screen(), delta, position.0, position.1, alt, ctrl)
    }

    pub fn button_input(
        &self,
        button: MouseButton,
        position: (u16, u16),
        released: bool,
        alt: bool,
        ctrl: bool,
    ) -> Option<Vec<u8>> {
        let d = self.display.lock().unwrap();
        button_input(
            d.parser.screen(),
            button,
            position.0,
            position.1,
            released,
            alt,
            ctrl,
        )
    }

    pub fn application_cursor(&self) -> bool {
        self.display
            .lock()
            .unwrap()
            .parser
            .screen()
            .application_cursor()
    }

    pub fn scroll(&self, delta: isize) {
        self.display.lock().unwrap().scroll(delta);
    }

    /// Only the latest pane geometry matters at the next worker tick.
    pub fn resize(&self, rows: u16, cols: u16) {
        let mut display = self.display.lock().unwrap();
        let size = (rows.clamp(2, 200), cols.clamp(12, 400));
        display.pending_size = (display.parser.screen().size() != size).then_some(size);
    }

    pub fn is_active(&self) -> bool {
        self.display.lock().unwrap().status.active()
    }

    /// Revision and status without building a snapshot, for panes that are not drawn.
    pub fn state(&self) -> (u64, Status) {
        let display = self.display.lock().unwrap();
        (display.revision, display.status)
    }

    /// Reports whether the worker is still running, even after the handle is dropped.
    pub fn activity(&self) -> impl Fn() -> bool + 'static {
        let display = self.display.clone();
        move || display.lock().unwrap().status.active()
    }

    pub fn accepts_input(&self) -> bool {
        self.display.lock().unwrap().status.accepts_input()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self, after: u64) -> Option<Snapshot> {
        let display = self.display.lock().unwrap();
        if display.revision == after {
            return None;
        }
        let screen = display.parser.screen();
        Some(Snapshot {
            revision: display.revision,
            status: display.status,
            runs: (0..screen.size().0)
                .map(|row| styled_row(screen, row))
                .collect(),
            size: screen.size(),
            lines: screen.rows(0, screen.size().1).collect(),
            alternate: screen.alternate_screen(),
            wrapped: (0..screen.size().0)
                .map(|row| screen.row_wrapped(row))
                .collect(),
            offset: screen.scrollback(),
            cursor: (display.status == Status::Running
                && screen.scrollback() == 0
                && !screen.hide_cursor())
            .then(|| screen.cursor_position()),
        })
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

fn set_status(display: &Mutex<Display>, status: Status) {
    let mut display = display.lock().unwrap();
    display.status = status;
    display.revision += 1;
}

fn shell(home: &Path) -> io::Result<CommandBuilder> {
    let mut command = CommandBuilder::new(shell_path()?);
    command.env_clear();
    command.cwd(home);
    command.env("HOME", home);
    command.env("TERM", "xterm");
    #[cfg(unix)]
    {
        command.arg("-i");
        // A literal path avoids shell expansion of the temporary directory name.
        command.env("ENV", "../startup");
        command.env("INPUTRC", "/dev/null");
        command.env("PATH", "/usr/bin:/bin");
        command.env("LANG", "C.UTF-8");
    }
    #[cfg(windows)]
    {
        command.arg("/D");
        command.env("USERPROFILE", home);
        command.env("PROMPT", SHELL_PROMPT);
    }
    Ok(command)
}

#[cfg(unix)]
fn shell_path() -> io::Result<PathBuf> {
    Ok(PathBuf::from("/bin/sh"))
}

#[cfg(windows)]
fn shell_path() -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut path = [0; 260];
    // The OS writes at most the supplied number of UTF-16 code units.
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= path.len() {
        return Err(io::Error::other("System directory path is too long"));
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..length])).join("cmd.exe"))
}

#[cfg(unix)]
fn literal_env_file(path: &Path) -> Result<PathBuf, &'static str> {
    // POSIX sh expands ENV before reading it. Only use our canonical private
    // startup file, with no characters that could cause shell expansion.
    let path = path
        .canonicalize()
        .map_err(|_| "Could not locate the private shell startup file.")?;
    if !path.is_absolute()
        || path.to_str().is_none_or(|value| {
            value.contains(['$', '`', '\\', '"', '\'']) || value.chars().any(char::is_control)
        })
    {
        return Err("The private shell startup path contains unsupported characters.");
    }
    Ok(path)
}

#[cfg(unix)]
fn isolated_unix_shell(executable: PathBuf, home: &Path) -> CommandBuilder {
    let mut command = CommandBuilder::new(executable);
    command.env_clear();
    command.cwd(home);
    command.env("HOME", home);
    command.env("TERM", "xterm");
    command.env("INPUTRC", "/dev/null");
    command.env("PATH", "/usr/bin:/bin");
    command.env("LANG", "C.UTF-8");
    command
}

fn configured_shell(
    home: &Path,
    options: &LocalShellOptions,
) -> Result<CommandBuilder, &'static str> {
    let mut command = match options.shell {
        LocalShell::System => {
            #[cfg(unix)]
            {
                let mut command = shell(home).map_err(|_| "Could not locate the system shell.")?;
                if options.directory.is_some() {
                    let startup = home
                        .parent()
                        .ok_or("Could not locate the private shell startup directory.")?
                        .join("startup");
                    command.env("ENV", literal_env_file(&startup)?);
                }
                command
            }
            #[cfg(windows)]
            {
                shell(home).map_err(|_| "Could not locate the system shell.")?
            }
        }
        #[cfg(unix)]
        LocalShell::Bash => {
            let mut command = isolated_unix_shell(options.shell.executable()?, home);
            let startup = home
                .parent()
                .ok_or("Could not locate the private shell startup directory.")?
                .join("startup");
            command.args(["--noprofile", "--rcfile"]);
            command.arg(startup);
            command.arg("-i");
            command
        }
        #[cfg(unix)]
        LocalShell::Zsh => {
            let mut command = isolated_unix_shell(options.shell.executable()?, home);
            // Avoid user init files and interactive job-control process groups;
            // the managed shell and its jobs must remain one cleanup group.
            command.args(["-f", "-d", "+m", "-i"]);
            command.env("ZDOTDIR", home);
            command.env("PS1", SHELL_PROMPT);
            command.env("PROMPT", SHELL_PROMPT);
            command
        }
    };
    if let Some(directory) = &options.directory {
        // A typed cwd, never a generated command or a quoted shell fragment.
        command.cwd(directory);
    }
    Ok(command)
}

fn run_local(
    input: Receiver<Vec<u8>>,
    stop: &AtomicBool,
    display: &Mutex<Display>,
) -> Result<Status, &'static str> {
    run_local_with_options(LocalShellOptions::default(), input, stop, display)
}

fn run_local_with_options(
    options: LocalShellOptions,
    input: Receiver<Vec<u8>>,
    stop: &AtomicBool,
    display: &Mutex<Display>,
) -> Result<Status, &'static str> {
    let disposable = tempfile::tempdir().map_err(|_| "Could not create the disposable home")?;
    #[cfg(unix)]
    let home = {
        let home = disposable.path().join("home");
        std::fs::create_dir(&home).map_err(|_| "Could not create the disposable home")?;
        // Bash initializes job control after reading ENV, so disable it again before the first prompt.
        std::fs::write(
            disposable.path().join("startup"),
            format!(
                "unset ENV HISTFILE\nset +m\n\
                 if [ -n \"${{BASH_VERSION-}}\" ]; then\n\
                 PROMPT_COMMAND='set +m; unset PROMPT_COMMAND'\n\
                 fi\nPS1='{SHELL_PROMPT}'\n"
            ),
        )
        .map_err(|_| "Could not configure the local shell")?;
        home
    };
    #[cfg(unix)]
    let home = home.as_path();
    #[cfg(windows)]
    let home = disposable.path();
    // Custom cwd must never make a relative private rc/home path resolve
    // against the user's selected folder.
    let canonical_home;
    let home = if options == LocalShellOptions::default() {
        home
    } else {
        canonical_home = home
            .canonicalize()
            .map_err(|_| "Could not locate the private shell home.")?;
        canonical_home.as_path()
    };
    let command = configured_shell(home, &options)?;
    let result = run_command(command, true, input, stop, display);
    disposable
        .close()
        .map_err(|_| "Could not remove the disposable home")?;
    if options != LocalShellOptions::default()
        && result == Err("Could not launch the terminal process")
    {
        Err(
            "Could not launch the selected shell in the chosen folder. Review the local shell settings.",
        )
    } else {
        result
    }
}

fn run_command(
    command: CommandBuilder,
    local: bool,
    input: Receiver<Vec<u8>>,
    stop: &AtomicBool,
    display: &Mutex<Display>,
) -> Result<Status, &'static str> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: ROWS,
            cols: COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|_| "Could not open a local PTY")?;
    #[cfg(unix)]
    set_nonblocking(&*pair.master).map_err(|_| "Could not configure PTY I/O")?;
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|_| "Could not open PTY output")?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|_| "Could not open PTY input")?;
    if stop.load(Ordering::Relaxed) {
        return Ok(Status::Stopped);
    }
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|_| "Could not launch the terminal process")?;
    drop(pair.slave);
    if !local {
        set_status(display, Status::Running);
    }

    let done = AtomicBool::new(false);
    let failed = AtomicBool::new(false);
    thread::scope(|scope| {
        let done = &done;
        let failed = &failed;
        let output = thread::Builder::new()
            .name("pty-output".into())
            .spawn_scoped(scope, move || read_output(reader, display, done));
        let input_thread = thread::Builder::new()
            .name("pty-input".into())
            .spawn_scoped(scope, move || {
                if write_input(writer, input, display, done).is_err() {
                    failed.store(true, Ordering::Relaxed);
                }
            });

        let result = if output.is_ok() && input_thread.is_ok() {
            wait_for_shell(&mut *child, stop, failed, display, &*pair.master)
        } else {
            Err("Could not start PTY I/O workers")
        };
        let status = reap_shell(&mut *child, result == Ok(true));
        done.store(true, Ordering::Relaxed);
        // Closing ConPTY with its output reader still active unblocks Windows pipe I/O.
        drop(pair.master);
        let status = status.map_err(|_| "Could not clean up the terminal process")?;
        result.map(|exited| {
            if exited {
                Status::Exited(status.exit_code())
            } else {
                Status::Stopped
            }
        })
    })
}

fn apply_resize(
    display: &Mutex<Display>,
    master: Option<&dyn MasterPty>,
) -> Result<(), &'static str> {
    let mut d = display.lock().unwrap();
    if let Some((rows, cols)) = d.pending_size.take() {
        if let Some(master) = master {
            master
                .resize(PtySize {
                    rows,
                    cols,
                    ..Default::default()
                })
                .map_err(|_| "Could not resize PTY")?;
        }
        d.parser.screen_mut().set_size(rows, cols);
        d.revision += 1;
    }
    Ok(())
}

fn wait_for_shell(
    child: &mut dyn Child,
    stop: &AtomicBool,
    failed: &AtomicBool,
    display: &Mutex<Display>,
    master: &dyn MasterPty,
) -> Result<bool, &'static str> {
    loop {
        apply_resize(display, Some(master))?;
        match shell_exited(child) {
            Ok(true) => return Ok(true),
            Err(_) => return Err("Could not read the terminal process exit status"),
            Ok(false) if failed.load(Ordering::Relaxed) => {
                return Err("Could not send input to the terminal process");
            }
            Ok(false) if stop.load(Ordering::Relaxed) => return Ok(false),
            Ok(false) => thread::sleep(POLL),
        }
    }
}

#[cfg(unix)]
fn shell_exited(child: &mut dyn Child) -> io::Result<bool> {
    let pid = shell_pid(child)?;
    // Keep the leader unreaped while signaling its group so the ID cannot be recycled.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(error)
        };
    }
    Ok(info.si_signo != 0)
}

#[cfg(windows)]
fn shell_exited(child: &mut dyn Child) -> io::Result<bool> {
    Ok(child.try_wait()?.is_some())
}

fn read_output(mut reader: impl Read, display: &Mutex<Display>, done: &AtomicBool) {
    let mut buffer = [0; 4096];
    #[cfg(unix)]
    let mut drain_deadline = None;
    #[cfg(windows)]
    let _ = done;
    loop {
        #[cfg(unix)]
        let draining = done.load(Ordering::Relaxed);
        #[cfg(unix)]
        if draining
            && Instant::now()
                >= *drain_deadline.get_or_insert_with(|| {
                    // Bound cleanup even if a process outside the shell group still holds the PTY.
                    Instant::now() + Duration::from_secs(1)
                })
        {
            break;
        }
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let mut display = display.lock().unwrap();
                display.process(&buffer[..count]);
                if display.status == Status::Starting
                    && display
                        .parser
                        .screen()
                        .contents()
                        .trim_end()
                        .ends_with(SHELL_PROMPT.trim_end())
                {
                    display.status = Status::Running;
                }
                display.revision += 1;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                #[cfg(unix)]
                if draining {
                    break;
                }
                thread::sleep(POLL);
            }
            Err(_) => break,
        }
    }
}

fn write_input(
    mut writer: impl Write,
    input: Receiver<Vec<u8>>,
    display: &Mutex<Display>,
    done: &AtomicBool,
) -> io::Result<()> {
    while !done.load(Ordering::Relaxed) {
        let replies = std::mem::take(&mut display.lock().unwrap().parser.callbacks_mut().0);
        let bytes = if replies.is_empty() {
            match input.recv_timeout(POLL) {
                Ok(bytes) => bytes,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            replies
        };
        let mut remaining = bytes.as_slice();
        while !remaining.is_empty() && !done.load(Ordering::Relaxed) {
            match writer.write(&remaining[..remaining.len().min(MAX_INPUT)]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => remaining = &remaining[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
struct SerialTermios {
    fd: libc::c_int,
    original: libc::termios,
}

#[cfg(target_os = "macos")]
impl Drop for SerialTermios {
    fn drop(&mut self) {
        // Restoration is best effort during shutdown. The descriptor remains
        // owned by the worker until this guard is dropped.
        unsafe {
            let _ = libc::tcsetattr(self.fd, libc::TCSANOW, &self.original);
        }
    }
}

#[cfg(target_os = "macos")]
fn validate_serial_path(path: &str) -> io::Result<()> {
    let Some(name) = path.strip_prefix("/dev/cu.") else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Serial devices must be under /dev/cu.",
        ));
    };
    if name.is_empty()
        || name == "."
        || name == ".."
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid macOS serial device name",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn open_serial_device(path: &str) -> io::Result<(File, SerialTermios)> {
    validate_serial_path(path)?;
    let path = std::ffi::CString::new(path).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Serial device path contains NUL",
        )
    })?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // From this point on, every early return closes the descriptor.
    let device = unsafe { File::from_raw_fd(fd) };
    let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(device.as_raw_fd(), &mut metadata) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if metadata.st_mode & libc::S_IFMT != libc::S_IFCHR {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Serial path is not a character device",
        ));
    }

    let restore = configure_serial_device(&device)?;
    Ok((device, restore))
}

#[cfg(target_os = "macos")]
fn configure_serial_device(device: &File) -> io::Result<SerialTermios> {
    let mut original: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(device.as_raw_fd(), &mut original) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut raw = original;
    unsafe {
        libc::cfmakeraw(&mut raw);
        if libc::cfsetspeed(&mut raw, libc::B115200) != 0 {
            return Err(io::Error::last_os_error());
        }
        raw.c_cflag |= libc::CLOCAL | libc::CREAD;
        // With O_NONBLOCK an idle line reads as WouldBlock, so zero bytes means hangup.
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if libc::tcsetattr(device.as_raw_fd(), libc::TCSANOW, &raw) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(SerialTermios {
        fd: device.as_raw_fd(),
        original,
    })
}

#[cfg(target_os = "macos")]
fn run_serial(
    device: File,
    restore: SerialTermios,
    input: Receiver<Vec<u8>>,
    stop: &AtomicBool,
    display: &Mutex<Display>,
) -> Result<Status, &'static str> {
    if stop.load(Ordering::Relaxed) {
        drop(restore);
        return Ok(Status::Stopped);
    }
    let reader = device
        .try_clone()
        .map_err(|_| "Could not open serial output")?;
    let writer = device
        .try_clone()
        .map_err(|_| "Could not open serial input")?;
    set_status(display, Status::Running);

    let done = Arc::new(AtomicBool::new(false));
    let output_done = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    thread::scope(|scope| {
        let output_done = output_done.clone();
        let done_for_output = done.clone();
        let output_done_for_thread = output_done.clone();
        let output = thread::Builder::new()
            .name("serial-output".into())
            .spawn_scoped(scope, move || {
                read_output(reader, display, &done_for_output);
                output_done_for_thread.store(true, Ordering::Relaxed);
            });
        let done_for_input = done.clone();
        let failed_for_input = failed.clone();
        let input_thread = thread::Builder::new()
            .name("serial-input".into())
            .spawn_scoped(scope, move || {
                if write_input(writer, input, display, &done_for_input).is_err() {
                    failed_for_input.store(true, Ordering::Relaxed);
                }
            });

        let result = if output.is_err() || input_thread.is_err() {
            Err("Could not start serial I/O workers")
        } else {
            loop {
                if failed.load(Ordering::Relaxed) {
                    break Err("Could not send input to the serial device");
                }
                if stop.load(Ordering::Relaxed) {
                    break Ok(Status::Stopped);
                }
                if let Err(error) = apply_resize(display, None) {
                    break Err(error);
                }
                if output_done.load(Ordering::Relaxed) {
                    break Ok(Status::Exited(0));
                }
                thread::sleep(POLL);
            }
        };
        done.store(true, Ordering::Relaxed);
        result
    })
    // Keep the guard alive until both I/O workers have stopped.
    .inspect(|_| drop(restore))
}

#[cfg(unix)]
fn set_nonblocking(master: &dyn MasterPty) -> io::Result<()> {
    let fd = master
        .as_raw_fd()
        .ok_or_else(|| io::Error::other("Missing PTY descriptor"))?;
    // Both cloned descriptors share the master's open file status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn shell_pid(child: &dyn Child) -> io::Result<libc::pid_t> {
    child
        .process_id()
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
        .filter(|pid| *pid > 1)
        .ok_or_else(|| io::Error::other("Missing PTY shell process ID"))
}

fn reap_shell(child: &mut dyn Child, exited: bool) -> io::Result<ExitStatus> {
    #[cfg(unix)]
    {
        // portable-pty calls setsid before exec, making the child its own group leader.
        let pid = shell_pid(child)?;
        if unsafe { libc::kill(-pid, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            // macOS can report EPERM when the only group member is the exited leader.
            let empty = error.raw_os_error() == Some(libc::ESRCH)
                || (cfg!(target_os = "macos")
                    && error.raw_os_error() == Some(libc::EPERM)
                    && (exited || shell_exited(child)?));
            if !empty {
                return Err(error);
            }
        }
    }
    #[cfg(windows)]
    if !exited {
        let _ = child.kill();
    }
    child.wait()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::time::Instant;

    fn wait_for(terminal: &Terminal, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let snapshot = terminal.snapshot(0).unwrap();
            if ready(&snapshot) {
                return snapshot;
            }
            assert!(
                !matches!(snapshot.status, Status::Failed(_)),
                "{:?}",
                snapshot.status
            );
            assert!(
                Instant::now() < deadline,
                "last shell status: {:?}",
                snapshot.status
            );
            thread::sleep(POLL);
        }
    }

    #[test]
    fn local_shell_preferences_reject_untrusted_choices_and_invalid_folders_before_spawn() {
        assert_eq!(LocalShell::parse("system"), Some(LocalShell::System));
        assert!(LocalShell::parse("/arbitrary/program").is_none());
        assert!(LocalShell::parse("bash -c anything").is_none());
        assert!(
            LocalShellOptions::new(LocalShell::System, Some(PathBuf::from("relative"))).is_err()
        );
        let private = tempfile::tempdir().unwrap();
        let missing = private.path().join("missing");
        let options = LocalShellOptions::new(LocalShell::System, Some(missing)).unwrap();
        assert!(options.validated().is_err());
        assert!(Terminal::start_local(&options).is_err());
        let file = private.path().join("file");
        std::fs::write(&file, b"synthetic").unwrap();
        let options = LocalShellOptions::new(LocalShell::System, Some(file)).unwrap();
        assert!(Terminal::start_local(&options).is_err());
        assert_eq!(
            LocalShellOptions::default().validated().unwrap(),
            LocalShellOptions::default()
        );
    }

    #[cfg(unix)]
    #[test]
    fn private_posix_env_path_cannot_expand_shell_syntax() {
        let private = tempfile::tempdir().unwrap();
        let unsafe_file = private.path().join("$HOME-startup");
        std::fs::write(&unsafe_file, b"# synthetic").unwrap();
        assert!(literal_env_file(&unsafe_file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn configured_local_shell_uses_typed_cwd_and_private_startup_only() {
        let private = tempfile::tempdir().unwrap();
        let home = private.path().join("home");
        let startup = private.path().join("startup");
        let work = private.path().join("work space;$(literal)");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&work).unwrap();
        std::fs::write(&startup, b"# synthetic private startup").unwrap();
        for &choice in LocalShell::ALL {
            if !choice.available() {
                continue;
            }
            let options = LocalShellOptions::new(choice, Some(work.clone()))
                .unwrap()
                .validated()
                .unwrap();
            let command = configured_shell(&home, &options).unwrap();
            assert_eq!(command.get_argv()[0], choice.executable().unwrap());
            assert_eq!(
                command.get_cwd().unwrap(),
                work.canonicalize().unwrap().as_os_str()
            );
            assert_eq!(command.get_env("HOME").unwrap(), home.as_os_str());
            assert!(command.get_env("SSH_AUTH_SOCK").is_none());
            assert!(command.get_argv().iter().all(|arg| arg != work.as_os_str()));
            if choice == LocalShell::System {
                assert_eq!(
                    command.get_env("ENV").unwrap(),
                    startup.canonicalize().unwrap().as_os_str()
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn supported_local_shells_start_in_literal_selected_folder_and_disable_job_control() {
        let private = tempfile::tempdir().unwrap();
        let work = private.path().join("work space;$(literal)");
        std::fs::create_dir(&work).unwrap();
        let work = work.canonicalize().unwrap();
        for &choice in LocalShell::ALL {
            if !choice.available() {
                continue;
            }
            let options = LocalShellOptions::new(choice, Some(work.clone())).unwrap();
            let terminal = Terminal::start_local(&options).unwrap();
            wait_for(&terminal, |s| s.status == Status::Running);
            terminal.resize(24, 200);
            wait_for(&terminal, |s| s.size == (24, 200));
            terminal.send(b"pwd\r").unwrap();
            wait_for(&terminal, |s| {
                has_local_shell_output(s, work.to_str().unwrap()) && at_local_prompt(s)
            });
            terminal
                .send(b"printf 'private-home:%s\\n' \"$HOME\"\r")
                .unwrap();
            let private_home = |snapshot: &Snapshot| {
                snapshot.lines.iter().find_map(|line| {
                    let line = line.trim();
                    let line = line
                        .strip_prefix(SHELL_PROMPT.trim_end())
                        .unwrap_or(line)
                        .trim_start();
                    line.strip_prefix("private-home:")
                        .map(PathBuf::from)
                        .filter(|path| path.is_absolute())
                })
            };
            let home = private_home(&wait_for(&terminal, |s| {
                private_home(s).is_some() && at_local_prompt(s)
            }))
            .unwrap();
            assert_ne!(home, work);
            assert_eq!(home.file_name().unwrap(), "home");
            assert_eq!(
                home.parent().unwrap().parent().unwrap(),
                std::env::temp_dir().canonicalize().unwrap()
            );

            terminal.send(b"case \"$-\" in *m*) printf 'monitor-on\\n';; *) printf 'monitor-off\\n';; esac\r").unwrap();
            wait_for(&terminal, |s| {
                has_local_shell_output(s, "monitor-off") && at_local_prompt(s)
            });
            terminal.send(b"exit\r").unwrap();
            assert_eq!(
                wait_for(&terminal, |s| !s.status.active()).status,
                Status::Exited(0)
            );
            assert!(!home.exists());
        }
    }

    #[test]
    fn shell_uses_empty_disposable_home_and_allowlisted_environment() {
        let home = tempfile::tempdir().unwrap();
        let command = shell(home.path()).unwrap();
        assert_eq!(command.get_cwd().unwrap(), home.path().as_os_str());
        assert_eq!(command.get_env("HOME").unwrap(), home.path().as_os_str());
        assert_eq!(home.path().read_dir().unwrap().count(), 0);
        #[cfg(unix)]
        let (arg, keys) = ("-i", ["ENV", "HOME", "INPUTRC", "LANG", "PATH", "TERM"]);
        #[cfg(windows)]
        let (arg, keys) = ("/D", ["HOME", "PROMPT", "TERM", "USERPROFILE"]);
        assert_eq!(command.get_argv()[1], arg);
        #[cfg(unix)]
        assert_eq!(command.get_env("ENV").unwrap(), "../startup");
        let actual: Vec<_> = command
            .iter_extra_env_as_str()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(actual, keys);
    }

    #[cfg(unix)]
    #[test]
    fn resize_matches_kernel_and_clamps() {
        let term = Terminal::start().unwrap();
        wait_for(&term, |s| s.status == Status::Running);
        term.resize(0, u16::MAX);
        wait_for(&term, |s| s.size == (2, 400));
        term.resize(27, 101);
        term.resize(30, 105);
        wait_for(&term, |s| s.size == (30, 105));
        term.send(b"stty size\r").unwrap();
        wait_for(&term, |s| {
            s.lines.iter().any(|line| line.trim() == "30 105")
        });
    }

    // The tty can echo the next command while the shell is still running the
    // preceding command. Its output then shares the next prompt's row. Match
    // an actual output marker, not its echoed command (e.g. "echo changed").
    fn has_local_shell_output(snapshot: &Snapshot, marker: &str) -> bool {
        snapshot.lines.iter().any(|line| {
            let line = line.trim();
            line == marker
                || line
                    .strip_prefix(SHELL_PROMPT.trim_end())
                    .is_some_and(|output| output.trim() == marker)
        })
    }

    fn at_local_prompt(snapshot: &Snapshot) -> bool {
        snapshot
            .lines
            .iter()
            .rev()
            .find(|line| !line.trim().is_empty())
            .is_some_and(|line| line.trim() == SHELL_PROMPT.trim_end())
    }

    #[test]
    fn delayed_result_from_changed_or_closed_session_is_discarded() {
        let first = Terminal::start().unwrap();
        wait_for(&first, |s| s.status == Status::Running);
        first.send(b"echo stale-result\r").unwrap();
        // Capture a real search hit, after the command and its prompt have
        // reached the parser. Previously this could search an empty screen.
        wait_for(&first, |s| {
            has_local_shell_output(s, "stale-result") && at_local_prompt(s)
        });
        let result = first.search("stale-result".into(), 0)().unwrap();
        assert!(result.hit.is_some());
        assert!(result.count > 0);
        first.send(b"echo changed\r").unwrap();
        wait_for(&first, |s| has_local_shell_output(s, "changed"));
        assert!(first.reveal(&result).is_none());
        first.stop();
        assert_eq!(
            wait_for(&first, |s| !s.status.active()).status,
            Status::Stopped
        );
        assert!(first.reveal(&result).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn queued_typeahead_delivers_output_and_natural_exit_without_dropping_input() {
        let terminal = Terminal::start().unwrap();
        wait_for(&terminal, |s| s.status == Status::Running);
        // Keep the first command in read until we explicitly release it.
        // Neither output marker exists as a contiguous string in the input,
        // so echoing input alone cannot satisfy these checks.
        terminal
            .send(b"printf '%s%s\\n' gather- ready; read gate; printf '%s%s\\n' stale- result\r")
            .unwrap();
        wait_for(&terminal, |s| has_local_shell_output(s, "gather-ready"));
        let result = terminal.search("gather-ready".into(), 0)().unwrap();
        assert!(result.hit.is_some());
        terminal
            .send(b"release\rprintf '%s%s\\n' chan ged\r")
            .unwrap();
        let updated = wait_for(&terminal, |s| {
            has_local_shell_output(s, "stale-result")
                && has_local_shell_output(s, "changed")
                && at_local_prompt(s)
        });
        assert_eq!(updated.status, Status::Running);
        assert!(terminal.reveal(&result).is_none());
        // In particular Linux typeahead can display "workspace> changed",
        // rather than a standalone "changed" row. The parser is correct:
        // it must preserve what the PTY actually wrote.
        terminal.send(b"exit\r").unwrap();
        assert_eq!(
            wait_for(&terminal, |s| !s.status.active()).status,
            Status::Exited(0)
        );
        assert!(terminal.send(b"not executed\r").is_err());
    }

    #[test]
    fn cloned_session_handles_keep_input_isolated() {
        let first = Terminal::start().unwrap();
        let second = Terminal::start().unwrap();
        wait_for(&first, |s| s.status == Status::Running);
        wait_for(&second, |s| s.status == Status::Running);
        first.send(b"echo first-session\r").unwrap();
        second.send(b"echo second-session\r").unwrap();
        wait_for(&first, |s| {
            s.lines.iter().any(|line| line.trim() == "first-session")
        });
        wait_for(&second, |s| {
            s.lines.iter().any(|line| line.trim() == "second-session")
        });
        assert!(
            !first
                .snapshot(0)
                .unwrap()
                .lines
                .iter()
                .any(|line| line.trim() == "second-session")
        );
        assert!(
            !second
                .snapshot(0)
                .unwrap()
                .lines
                .iter()
                .any(|line| line.trim() == "first-session")
        );
        first.stop();
        second.stop();
    }

    #[test]
    fn local_shell_echoes_and_exits() {
        let terminal = Terminal::start().unwrap();
        wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        terminal.send(b"echo workspace-pty-test\r").unwrap();
        wait_for(&terminal, |snapshot| {
            snapshot
                .lines
                .iter()
                .any(|line| line.trim() == "workspace-pty-test")
        });
        terminal.send(b"exit\r").unwrap();
        assert_eq!(
            wait_for(&terminal, |snapshot| !snapshot.status.active()).status,
            Status::Exited(0)
        );
    }

    #[test]
    fn status_queries_are_answered_and_bounded() {
        let display = Mutex::new(Display::new());
        let done = AtomicBool::new(false);
        read_output(&b"ab\x1b[6n\x1b[5n\x1b[?6n\x1b[7n"[..], &display, &done);
        let (tx, rx) = mpsc::sync_channel(1);
        drop(tx);
        let mut written = Vec::new();
        write_input(&mut written, rx, &display, &done).unwrap();
        assert_eq!(written, b"\x1b[1;3R\x1b[0n");

        read_output(&b"\x1b[6n".repeat(1000)[..], &display, &done);
        assert!(display.lock().unwrap().parser.callbacks().0.len() <= MAX_INPUT);
    }

    #[test]
    fn shell_stays_starting_until_the_prompt_is_ready() {
        let display = Mutex::new(Display::new());
        let done = AtomicBool::new(false);
        read_output(&b"shell startup\r\n"[..], &display, &done);
        assert_eq!(display.lock().unwrap().status, Status::Starting);

        let display = Mutex::new(Display::new());
        read_output(SHELL_PROMPT.as_bytes(), &display, &done);
        assert_eq!(display.lock().unwrap().status, Status::Running);
    }

    #[cfg(unix)]
    #[test]
    fn ctrl_c_at_idle_and_during_editing_returns_to_prompt() {
        let terminal = Terminal::start().unwrap();
        let prompt_row = |snapshot: &Snapshot| {
            snapshot
                .lines
                .iter()
                .rposition(|line| line.trim_end() == SHELL_PROMPT.trim_end())
        };
        let ready = wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        let initial_row = prompt_row(&ready).unwrap();

        terminal.send(b"\x03").unwrap();
        let idle = wait_for(&terminal, |snapshot| {
            prompt_row(snapshot) > Some(initial_row)
        });
        let idle_row = prompt_row(&idle);
        terminal.send(b"false ").unwrap();
        wait_for(&terminal, |snapshot| {
            snapshot.lines.iter().any(|line| {
                line.strip_prefix(SHELL_PROMPT)
                    .is_some_and(|input| input.trim_end() == "false")
            })
        });
        terminal.send(b"\x03").unwrap();
        wait_for(&terminal, |snapshot| prompt_row(snapshot) > idle_row);
        terminal.send(b"echo workspace-pty-survived\r").unwrap();
        wait_for(&terminal, |snapshot| {
            snapshot
                .lines
                .iter()
                .any(|line| line.trim() == "workspace-pty-survived")
        });
        terminal.send(b"exit\r").unwrap();
        assert_eq!(
            wait_for(&terminal, |snapshot| !snapshot.status.active()).status,
            Status::Exited(0)
        );
    }

    #[test]
    fn stop_reaps_an_idle_shell() {
        let terminal = Terminal::start().unwrap();
        wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        assert!(terminal.accepts_input());
        terminal.stop();
        let snapshot = wait_for(&terminal, |snapshot| !snapshot.status.active());
        assert_eq!(snapshot.status, Status::Stopped);
        assert!(snapshot.status.closed());
        assert!(!terminal.accepts_input());
        assert_eq!(
            terminal.send(b"replayed input\r"),
            Err("The terminal has ended.")
        );
    }

    #[test]
    fn status_input_and_closed_guards_are_explicit() {
        assert!(!Status::Starting.accepts_input());
        assert!(Status::Running.accepts_input());
        assert!(!Status::Running.closed());
        for status in [Status::Stopped, Status::Exited(0), Status::Failed("failed")] {
            assert!(!status.accepts_input());
            assert!(status.closed());
        }
    }

    #[cfg(unix)]
    #[test]
    fn background_job_ends_on_stop_and_normal_exit() {
        verify_background_job_ends(true);
        verify_background_job_ends(false);
    }

    #[cfg(unix)]
    fn verify_background_job_ends(stop: bool) {
        verify_background_job_ends_for(Terminal::start().unwrap(), stop);
    }

    #[cfg(unix)]
    #[test]
    fn selected_local_shells_reap_background_jobs_on_stop_and_exit() {
        let work = tempfile::tempdir().unwrap();
        for &shell in LocalShell::ALL {
            if !shell.available() {
                continue;
            }
            let options = LocalShellOptions::new(shell, Some(work.path().to_owned())).unwrap();
            verify_background_job_ends_for(Terminal::start_local(&options).unwrap(), true);
            verify_background_job_ends_for(Terminal::start_local(&options).unwrap(), false);
        }
    }

    #[cfg(unix)]
    fn verify_background_job_ends_for(terminal: Terminal, stop: bool) {
        wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        terminal.send(b"sleep 30 & echo background:$!\r").unwrap();
        let background_pid = |snapshot: &Snapshot| {
            snapshot.lines.iter().find_map(|line| {
                line.trim()
                    .strip_prefix("background:")?
                    .parse::<libc::pid_t>()
                    .ok()
                    .filter(|pid| *pid > 1)
            })
        };
        let snapshot = wait_for(&terminal, |snapshot| background_pid(snapshot).is_some());
        let pid = background_pid(&snapshot).unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        let expected = if stop {
            terminal.stop();
            Status::Stopped
        } else {
            terminal.send(b"exit\r").unwrap();
            Status::Exited(0)
        };
        assert_eq!(
            wait_for(&terminal, |snapshot| !snapshot.status.active()).status,
            expected
        );
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if unsafe { libc::kill(pid, 0) } != 0 {
                assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                break;
            }
            assert!(Instant::now() < deadline, "background job survived cleanup");
            thread::sleep(POLL);
        }
    }

    #[cfg(unix)]
    #[test]
    fn drains_multiple_output_reads_after_shell_exit() {
        let display = Mutex::new(Display::new());
        let done = AtomicBool::new(true);
        let mut queued = b"output line\r\n".repeat(800);
        queued.extend_from_slice("最後の行\r\n".as_bytes());
        read_output(queued.as_slice(), &display, &done);
        let display = display.lock().unwrap();
        assert!(display.parser.screen().contents().ends_with("最後の行"));
    }

    #[cfg(unix)]
    #[test]
    fn local_shell_preserves_multibyte_output_at_exit() {
        let terminal = Terminal::start().unwrap();
        wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        terminal
            .send("i=0; while [ \"$i\" -lt 200 ]; do echo disposable-output-line; i=$((i+1)); done; echo 最後の行; exit\r".as_bytes())
            .unwrap();
        let snapshot = wait_for(&terminal, |snapshot| !snapshot.status.active());
        assert_eq!(snapshot.status, Status::Exited(0));
        assert!(snapshot.lines.iter().any(|line| line.trim() == "最後の行"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn serial_rejects_unexpected_paths() {
        for path in [
            "",
            "/dev/tty.usbserial",
            "/dev/cu.",
            "/dev/cu../device",
            "/dev/cu.usb/../../etc/passwd",
            "/dev/cu.usb serial",
            "/tmp/cu.usbserial",
        ] {
            assert!(validate_serial_path(path).is_err(), "accepted {path:?}");
        }
        assert!(validate_serial_path("/dev/cu.usbserial-01").is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn serial_session_uses_disposable_pty_and_restores_termios() {
        let (master_fd, slave_fd) = disposable_pty();
        let mut master = unsafe { File::from_raw_fd(master_fd) };
        let slave = unsafe { File::from_raw_fd(slave_fd) };
        let inspector = slave.try_clone().unwrap();
        let original = get_termios(inspector.as_raw_fd());
        let restore = configure_serial_device(&slave).unwrap();
        let terminal = Terminal::start_serial_device(
            slave,
            restore,
            Arc::new(AtomicBool::new(false)),
            ScrollbackLimit::default(),
        )
        .unwrap();

        wait_for(&terminal, |snapshot| snapshot.status == Status::Running);
        master.write_all(b"serial-output\r\n").unwrap();
        wait_for(&terminal, |snapshot| {
            snapshot
                .lines
                .iter()
                .any(|line| line.contains("serial-output"))
        });

        // An idle line is not a hangup.
        thread::sleep(Duration::from_millis(400));
        terminal.send(b"serial-input").unwrap();
        let mut received = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && !received.windows(12).any(|bytes| bytes == b"serial-input")
        {
            let mut buffer = [0; 64];
            match (&master).read(&mut buffer) {
                Ok(count) => received.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
                Err(error) => panic!("reading disposable PTY: {error}"),
            }
        }
        assert!(received.windows(12).any(|bytes| bytes == b"serial-input"));

        terminal.stop();
        assert_eq!(
            wait_for(&terminal, |snapshot| !snapshot.status.active()).status,
            Status::Stopped
        );
        let restored = get_termios(inspector.as_raw_fd());
        // macOS may set the implementation-specific high lflag bit while the
        // disposable PTY drains its final input. The POSIX mode bits and all
        // device control settings must be restored exactly.
        assert_eq!(restored.c_iflag, original.c_iflag);
        assert_eq!(restored.c_oflag, original.c_oflag);
        assert_eq!(restored.c_cflag, original.c_cflag);
        assert_eq!(restored.c_cc, original.c_cc);
        assert_eq!(restored.c_ispeed, original.c_ispeed);
        assert_eq!(restored.c_ospeed, original.c_ospeed);
        assert_eq!(restored.c_lflag & 0x0fff, original.c_lflag & 0x0fff);
    }

    #[cfg(target_os = "macos")]
    fn disposable_pty() -> (libc::c_int, libc::c_int) {
        let mut master = -1;
        let mut slave = -1;
        let result = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(result, 0, "openpty failed: {}", io::Error::last_os_error());
        // The slave stands in for the device, which is opened nonblocking.
        for fd in [master, slave] {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            assert!(flags >= 0);
            assert_eq!(
                unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) },
                0
            );
        }
        (master, slave)
    }

    #[cfg(target_os = "macos")]
    fn get_termios(fd: libc::c_int) -> libc::termios {
        let mut value = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(fd, &mut value) }, 0);
        value
    }

    #[test]
    fn selection_rows_survive_unrelated_output_but_not_edits_or_scroll() {
        let (input, _rx) = mpsc::sync_channel(1);
        let term = Terminal {
            input,
            display: Arc::new(Mutex::new(Display::new())),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let process = |bytes: &[u8]| {
            term.display.lock().unwrap().parser.process(bytes);
            term.snapshot(0).unwrap()
        };
        let first = process("dòng một\r\ndòng hai\r\n".as_bytes());
        let next = process(b"unrelated log line");
        assert!(first.same_selection_rows(&next, (1, 7), (0, 0)));
        assert_eq!(next.selected((0, 0), (1, 7)), "dòng một\ndòng hai");
        let changed = process(b"\x1b[2;1Hchanged");
        assert!(!first.same_selection_rows(&changed, (0, 0), (1, 7)));
        let scrolled = process(&b"more output\r\n".repeat(30));
        assert!(!first.same_selection_rows(&scrolled, (0, 0), (1, 7)));
        let alt = process(b"\x1b[?1049h");
        assert!(!scrolled.same_selection_rows(&alt, (0, 0), (1, 7)));
    }

    #[test]
    fn search_ignores_vietnamese_case_without_losing_accents_or_offsets() {
        let (input, _rx) = mpsc::sync_channel(1);
        let mut d = Display::new();
        d.parser
            .process("İ界 ĐẶNG đặng dang ĐA\u{323}NG".as_bytes());
        let term = Terminal {
            input,
            display: Arc::new(Mutex::new(d)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let first = term.search("đặng".into(), 0)().unwrap();
        assert_eq!(first.count, 2);
        let (row, a, b) = term.reveal(&first).unwrap();
        assert_eq!((a, b), (4, 7));
        assert_eq!(
            term.snapshot(0).unwrap().selected((row, a), (row, b)),
            "ĐẶNG"
        );
        let second = term.search("ĐẶNG".into(), 1)().unwrap();
        let (row, a, b) = term.reveal(&second).unwrap();
        assert_eq!(
            term.snapshot(0).unwrap().selected((row, a), (row, b)),
            "đặng"
        );
        assert_eq!(term.search("DANG".into(), 0)().unwrap().count, 1);
        assert_eq!(term.search("đa\u{323}ng".into(), 0)().unwrap().count, 1);
        assert_eq!(term.search("i".into(), 0)().unwrap().count, 0);
        assert_eq!(term.search("İ".into(), 0)().unwrap().count, 1);
    }

    #[test]
    fn search_counts_deep_matches_and_maps_utf8_to_cells() {
        let (input, _rx) = mpsc::sync_channel(1);
        let mut d = Display::new();
        d.parser.process("界find find\r\n".as_bytes());
        d.parser.process(&b"miss\r\n".repeat(100));
        d.parser.process(b"find");
        let term = Terminal {
            input,
            display: Arc::new(Mutex::new(d)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let result = term.search("find".into(), 1)().unwrap();
        assert_eq!(result.count, 3);
        assert_eq!(term.snapshot(0).unwrap().offset, 0);
        assert_eq!(term.reveal(&result), Some((0, 7, 10)));
        assert_eq!(term.snapshot(0).unwrap().lines[0], "界find find");
        let last = term.search("find".into(), 2)().unwrap();
        assert_eq!(term.reveal(&last), Some((23, 0, 3)));
        assert_eq!(term.search("find".into(), 999)().unwrap().index, 0);
        assert_eq!(term.search("absent".into(), 0)().unwrap().count, 0);
        assert!(term.reveal(&result).is_none());
    }

    #[test]
    fn wheel_and_buttons_follow_alternate_screen_and_sgr_mouse_modes() {
        let mut parser = vt100::Parser::new(24, 80, 100);
        assert_eq!(wheel_input(parser.screen(), 8, 0, 0, false, false), None);
        parser.process(b"\x1b[?1049h\x1b[?1h");
        assert_eq!(
            wheel_input(parser.screen(), isize::MAX, 0, 0, false, false),
            Some(b"\x1bOA".repeat(12))
        );
        assert_eq!(
            wheel_input(parser.screen(), -1, 0, 0, false, false).unwrap(),
            b"\x1bOB"
        );
        parser.process(b"\x1b[?1000h");
        assert_eq!(wheel_input(parser.screen(), 1, 0, 0, false, false), None);
        parser.process(b"\x1b[?1006h");
        assert_eq!(
            wheel_input(parser.screen(), -2, 5, 9, false, true),
            Some(b"\x1b[<81;10;6M".repeat(2))
        );
        assert_eq!(
            button_input(
                parser.screen(),
                MouseButton::Right,
                5,
                9,
                false,
                true,
                false
            )
            .unwrap(),
            b"\x1b[<10;10;6M"
        );
        assert_eq!(
            button_input(
                parser.screen(),
                MouseButton::Right,
                5,
                9,
                true,
                false,
                false
            )
            .unwrap(),
            b"\x1b[<2;10;6m"
        );
        assert_eq!(
            button_input(
                parser.screen(),
                MouseButton::Left,
                24,
                0,
                false,
                false,
                false
            ),
            None
        );
        parser.process(b"\x1b[?9h");
        assert_eq!(
            button_input(parser.screen(), MouseButton::Left, 0, 0, true, false, false),
            None
        );
    }

    #[test]
    fn keys_follow_dec_cursor_mode_and_leave_printable_input_to_ime() {
        let key = |k, app| encode_key(k, app, false, false, false).unwrap();
        assert_eq!(key("up", false), b"\x1b[A");
        assert_eq!(key("up", true), b"\x1bOA");
        assert_eq!(key("home", true), b"\x1bOH");
        assert_eq!(key("end", false), b"\x1b[F");
        assert_eq!(key("pageup", true), b"\x1b[5~");
        assert_eq!(key("delete", false), b"\x1b[3~");
        assert_eq!(key("f1", false), b"\x1bOP");
        assert_eq!(key("f12", true), b"\x1b[24~");
        assert_eq!(encode_key("c", false, true, false, false).unwrap(), [3]);
        assert_eq!(
            encode_key("b", false, false, true, false).unwrap(),
            b"\x1bb"
        );
        assert_eq!(
            encode_key("left", true, true, false, false).unwrap(),
            b"\x1b[1;5D"
        );
        assert_eq!(encode_key("ế", false, false, false, false), None);
        assert_eq!(encode_key("f13", false, false, false, false), None);
    }

    #[test]
    fn paste_is_atomic_bounded_and_needs_consent() {
        let (input, rx) = mpsc::sync_channel(1);
        let term = Terminal {
            input,
            display: Arc::new(Mutex::new(Display::new())),
            stop: Arc::new(AtomicBool::new(false)),
        };
        set_status(&term.display, Status::Running);
        assert!(term.paste(&"x".repeat(65537), true).is_err());
        assert_eq!(term.paste("a\r\nb", false), Ok(false));
        assert!(rx.try_recv().is_err());
        assert_eq!(term.paste("a\r\nb", true), Ok(true));
        assert_eq!(rx.recv().unwrap(), b"a\rb");
        term.display.lock().unwrap().parser.process(b"\x1b[?2004h");
        term.display
            .lock()
            .unwrap()
            .parser
            .process("ab 界c\r\nxyz".as_bytes());
        let frame = term.snapshot(0).unwrap();
        assert_eq!(frame.word(0, 4), Some((3, 5)));
        assert_eq!(frame.selected((1, 1), (0, 4)), "界c\nxy");
        let text = "界".repeat(500);
        assert_eq!(term.paste(&format!("{text}\x1b[201~\n"), false), Ok(true));
        assert!(term.paste("full", false).is_err());
        drop(term);
        let mut result = Vec::new();
        write_input(
            &mut result,
            rx,
            &Mutex::new(Display::new()),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(result, format!("\x1b[200~{text}\r\x1b[201~").as_bytes());
    }

    #[test]
    fn every_retained_row_preset_is_a_real_parser_capacity() {
        for cap in ScrollbackLimit::ALL {
            assert_eq!(ScrollbackLimit::from_rows(cap.rows()), Some(cap));
            let mut display = Display::with_scrollback(cap);
            for _ in 0..10_050 {
                display.process(b"row\r\n");
            }
            display.scroll(isize::MAX);
            assert_eq!(display.parser.screen().scrollback(), cap.rows());
        }
        assert_eq!(ScrollbackLimit::default(), ScrollbackLimit::Full);
        assert_eq!(ScrollbackLimit::from_rows(10_001), None);
    }

    #[cfg(unix)]
    #[test]
    fn new_session_scrollback_caps_do_not_restart_existing_terminal() {
        let original = Terminal::start().unwrap();
        wait_for(&original, |frame| frame.status == Status::Running);
        original
            .send(b"printf '\noriginal-cap-fixture\n'\r")
            .unwrap();
        wait_for(&original, |frame| {
            frame
                .lines
                .iter()
                .any(|line| line.trim() == "original-cap-fixture")
        });
        assert_eq!(original.scrollback_limit(), ScrollbackLimit::Full);

        for cap in [ScrollbackLimit::Off, ScrollbackLimit::Compact] {
            let terminal = Terminal::start_with_scrollback(cap).unwrap();
            wait_for(&terminal, |frame| frame.status == Status::Running);
            assert_eq!(terminal.scrollback_limit(), cap);
            terminal.send(b"printf 'cap-hidden-first\n'; i=0; while [ \"$i\" -lt 1100 ]; do printf 'bounded-row-%04d\n' \"$i\"; i=$((i+1)); done; printf '\nend-cap-fixture\n'\r").unwrap();
            wait_for(&terminal, |frame| {
                frame
                    .lines
                    .iter()
                    .any(|line| line.trim() == "end-cap-fixture")
            });
            terminal.scroll(isize::MAX);
            assert_eq!(terminal.snapshot(0).unwrap().offset, cap.rows());
            assert_eq!(
                terminal.search("cap-hidden-first".into(), 0)()
                    .unwrap()
                    .count,
                0
            );
            // The unrelated original PTY is still active with its own parser.
            assert!(original.accepts_input());
            assert_eq!(original.scrollback_limit(), ScrollbackLimit::Full);
            assert!(
                original
                    .snapshot(0)
                    .unwrap()
                    .lines
                    .iter()
                    .any(|line| line.trim() == "original-cap-fixture")
            );
        }
    }

    #[test]
    fn wide_and_combining_cells_copy_without_extra_columns_across_wrapping() {
        let (input, _rx) = mpsc::sync_channel(1);
        let mut display = Display::new();
        display.parser.screen_mut().set_size(4, 6);
        display.status = Status::Running;
        display.process("ab界e\u{301}ZQ".as_bytes());
        let terminal = Terminal {
            input,
            display: Arc::new(Mutex::new(display)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let frame = terminal.snapshot(0).unwrap();
        assert_eq!(frame.cursor, Some((1, 1)));
        assert_eq!(frame.selected((0, 3), (0, 3)), "界");
        assert_eq!(frame.selected((0, 4), (0, 4)), "e\u{301}");
        assert_eq!(frame.selected((0, 2), (1, 0)), "界e\u{301}ZQ");
        let cells: Vec<_> = frame.runs[0].iter().flat_map(Run::cells).collect();
        assert!(cells.contains(&(2, 3, "界")));
        assert!(cells.contains(&(4, 4, "e\u{301}")));
    }

    #[test]
    fn unsupported_osc_links_clipboard_and_image_controls_cannot_reply_or_act() {
        let mut display = Display::with_scrollback(ScrollbackLimit::Off);
        display.process(b"\x1b]52;c;?\x07");
        display.process(b"\x1b]52;c;Y2FuYXJ5\x07");
        for uri in [
            "file:///synthetic/never-open",
            "javascript:synthetic",
            "https://example.test",
        ] {
            display.process(format!("\x1b]8;;{uri}\x1b\\label\x1b]8;;\x1b\\").as_bytes());
        }
        display.process(b"\x1bPqsynthetic-sixel-payload\x1b\\");
        display.process(b"\x1b_Gsynthetic-image-payload\x1b\\");
        assert_eq!(display.parser.screen().contents(), "labellabellabel");
        // The only outbound parser callback is bounded terminal status replies.
        // No OSC action enters the input channel or any OS integration.
        assert!(display.parser.callbacks_mut().0.is_empty());
        display.process(b"\x1b[5n");
        assert_eq!(display.parser.callbacks_mut().0, b"\x1b[0n");
    }

    #[test]
    fn deep_scrollback_is_bounded_and_separate_from_alt_screen() {
        let mut d = Display::new();
        d.parser.process(&b"past\r\n".repeat(10_050));
        d.scroll(isize::MAX);
        assert_eq!(d.parser.screen().scrollback(), 10_000);
        assert_eq!(d.parser.screen().rows(0, COLS).count(), ROWS as usize);
        d.parser.process(b"\x1b[?1049halt");
        d.scroll(50);
        assert_eq!(d.parser.screen().scrollback(), 0);
        assert_eq!(d.parser.screen().contents(), "alt");
        d.parser.process(b"\x1b[?1049l");
        d.scroll(isize::MIN);
        assert_eq!(d.parser.screen().scrollback(), 0);
        assert!(!d.parser.screen().contents().contains("alt"));
    }

    #[test]
    fn styled_runs_preserve_wide_columns() {
        let mut d = Display::new();
        d.parser
            .process("\x1b[1;3;4;7;31;48;5;170mab界\x1b[38;2;10;20;30mc".as_bytes());
        let runs = styled_row(d.parser.screen(), 0);
        assert_eq!(runs[0].text, "ab");
        let style = runs[0].style;
        assert_eq!((style.fg, style.bg), (Color::Idx(1), Color::Idx(170)));
        assert!(style.bold && style.italic && style.underline && style.inverse);
        assert_eq!((runs[1].width, runs[2].col), (2, 4));
        assert_eq!(runs[2].style.fg, Color::Rgb(10, 20, 30));
    }

    #[test]
    fn parser_hides_osc_payload_and_bounds_screen() {
        let mut display = Display::new();
        display.process(b"a\x1b[2Db\x1b]52;c;");
        for _ in 0..4096 {
            display.process(b"hidden OSC payload");
        }
        display.process(b"\x1b\\c");
        assert_eq!(display.parser.screen().contents(), "bc");
        for _ in 0..1000 {
            display.parser.process(b"bounded line\r\n");
        }
        assert_eq!(display.parser.screen().rows(0, COLS).count(), ROWS as usize);
        assert!(display.parser.screen().contents().len() <= ROWS as usize * COLS as usize);
    }
}

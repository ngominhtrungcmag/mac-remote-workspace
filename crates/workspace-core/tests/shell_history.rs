use std::time::{Duration, Instant};
use workspace_core::shell_history::{PauseReason, SessionToken, Shell, ShellHistory, State};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const OTHER: &str = "fedcba9876543210fedcba9876543210";

fn frame(token: &str, fields: &str) -> String {
    format!("MRW-SHELL/1\t{token}\t{fields}\n")
}

fn send(history: &mut ShellHistory, fields: &str, at: Instant) -> State {
    history.accept_sideband(frame(TOKEN, fields).as_bytes(), at)
}

fn enabled(shell: Shell) -> ShellHistory {
    let mut history = ShellHistory::default();
    history.enable_local(shell, SessionToken::parse(TOKEN).unwrap());
    history
}

fn tracking() -> ShellHistory {
    let mut history = enabled(Shell::Bash);
    assert_eq!(
        send(&mut history, "hello\tbash", Instant::now()),
        State::Ready
    );
    history
}

fn encode_path(path: &str) -> String {
    path.as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn record(history: &mut ShellHistory, sequence: u64, path: &str, status: u8) {
    let start = Instant::now();
    assert_eq!(
        send(
            history,
            &format!("begin\t{sequence}\t{}", encode_path(path)),
            start
        ),
        State::CommandPending,
    );
    assert_eq!(
        send(
            history,
            &format!("end\t{sequence}\t{status}"),
            start + Duration::from_millis(31)
        ),
        State::Ready,
    );
}

#[test]
fn requires_explicit_opt_in_and_matching_shell_negotiation() {
    let at = Instant::now();
    let mut history = ShellHistory::default();
    assert_eq!(send(&mut history, "hello\tbash", at), State::Disabled);
    assert!(history.records().next().is_none());
    for invalid in [
        "abc",
        "0123456789abcdef0123456789abcdeZ",
        "0123456789abcdef0123456789abcdeF",
    ] {
        assert!(SessionToken::parse(invalid).is_err());
    }
    history.enable_local(Shell::Zsh, SessionToken::parse(TOKEN).unwrap());
    assert_eq!(history.state(), State::AwaitingHello);
    assert_eq!(
        send(&mut history, "hello\tbash", at),
        State::Suspended(PauseReason::AmbiguousMarker)
    );
    // A matching hello cannot restart a suspended session.
    assert_eq!(send(&mut history, "hello\tzsh", at), history.state());
    history.enable_local(Shell::Zsh, SessionToken::parse(OTHER).unwrap());
    assert_eq!(
        history.accept_sideband(frame(OTHER, "hello\tzsh").as_bytes(), at),
        State::Ready
    );
    assert_eq!(
        history.accept_sideband(frame(TOKEN, "begin\t1\t2f").as_bytes(), at),
        State::Suspended(PauseReason::AmbiguousMarker)
    );
}

#[test]
fn fragmented_markers_report_directory_status_and_monotonic_elapsed_only() {
    let mut history = enabled(Shell::Zsh);
    let start = Instant::now();
    // A stream may split at every byte, including multibyte UTF-8 metadata.
    for byte in frame(TOKEN, "hello\tzsh").bytes() {
        history.accept_sideband(&[byte], start);
    }
    assert_eq!(history.state(), State::Ready);
    let path = "/tmp/fixture directory/Việt;$(not-a-command)";
    for byte in frame(TOKEN, &format!("begin\t1\t{}", encode_path(path))).bytes() {
        history.accept_sideband(&[byte], start);
    }
    assert_eq!(history.state(), State::CommandPending);
    assert!(history.records().next().is_none());
    let finish = start + Duration::from_millis(125);
    for byte in frame(TOKEN, "end\t1\t7").bytes() {
        history.accept_sideband(&[byte], finish);
    }
    let command = history.records().next().unwrap();
    assert_eq!(command.sequence, 1);
    assert_eq!(command.shell, Shell::Zsh);
    assert_eq!(command.directory.as_deref(), Some(path));
    assert_eq!(command.reported_exit_status, 7);
    assert_eq!(command.observed_elapsed, Duration::from_millis(125));
    assert_eq!(history.state(), State::Ready);
    // Unknown working directory is a legitimate explicit metadata value.
    assert_eq!(
        send(&mut history, "begin\t2\t-", finish),
        State::CommandPending
    );
    assert_eq!(send(&mut history, "end\t2\t0", finish), State::Ready);
    assert!(history.records().next_back().unwrap().directory.is_none());
}

#[test]
fn ambiguous_sequence_duplicate_end_and_incomplete_frames_never_complete_a_command() {
    let at = Instant::now();
    for fields in [
        vec!["end\t1\t0"],
        vec!["begin\t2\t2f"],
        vec!["begin\t1\t2f", "begin\t1\t2f"],
        vec!["begin\t1\t2f", "end\t2\t0"],
        vec!["begin\t1\t2f", "end\t1\t256"],
        vec!["hello\tbash"],
        vec!["begin\t001\t2f"],
        vec!["begin\t1\t2f", "end\t1\t0\tunexpected-field"],
    ] {
        let mut history = tracking();
        for field in &fields {
            send(&mut history, field, at);
        }
        assert_eq!(
            history.state(),
            State::Suspended(PauseReason::AmbiguousMarker),
            "{fields:?}"
        );
        assert!(history.records().next().is_none());
    }
    let mut history = tracking();
    record(&mut history, 1, "/fixture", 3);
    assert_eq!(
        send(&mut history, "end\t1\t0", at),
        State::Suspended(PauseReason::AmbiguousMarker)
    );
    assert_eq!(history.records().count(), 1);
    assert_eq!(history.records().next().unwrap().reported_exit_status, 3);

    let mut history = tracking();
    assert_eq!(
        send(&mut history, "begin\t1\t2f", at),
        State::CommandPending
    );
    let incomplete = frame(TOKEN, "end\t1\t0");
    history.accept_sideband(&incomplete.as_bytes()[..incomplete.len() - 1], at);
    history.source_closed();
    assert!(history.records().next().is_none());
    assert_eq!(history.state(), State::Suspended(PauseReason::Unsupported));

    let mut history = tracking();
    send(&mut history, "begin\t1\t2f", at + Duration::from_secs(1));
    send(&mut history, "end\t1\t0", at);
    assert_eq!(
        history.state(),
        State::Suspended(PauseReason::AmbiguousMarker)
    );
    assert!(history.records().next().is_none());
}

#[test]
fn invalid_directories_raw_osc_unknown_protocol_and_oversized_records_suspend() {
    let at = Instant::now();
    for invalid in [
        "2".to_owned(),
        "GG".to_owned(),
        "ff".to_owned(),
        encode_path("relative/path"),
        encode_path("/a\nsecret"),
        encode_path("/a\tsecret"),
        encode_path("/a\u{202e}unsafe"),
        encode_path("/a\x1b]133;D;0"),
        encode_path(&format!("/{}", "x".repeat(1024))),
    ] {
        let mut history = tracking();
        assert_eq!(
            send(&mut history, &format!("begin\t1\t{invalid}"), at),
            State::Suspended(PauseReason::AmbiguousMarker),
        );
        assert!(history.records().next().is_none());
    }
    for bytes in [
        b"\x1b]133;A\x07\n".as_slice(),
        b"MRW-SHELL/2\t0123456789abcdef0123456789abcdef\thello\tbash\n".as_slice(),
        b"password-like-raw-pty-output\n".as_slice(),
    ] {
        let mut history = tracking();
        assert_eq!(
            history.accept_sideband(bytes, at),
            State::Suspended(PauseReason::AmbiguousMarker)
        );
        assert!(history.records().next().is_none());
    }
    let mut history = tracking();
    assert_eq!(
        history.accept_sideband(&vec![b'x'; 100_000], at),
        State::Suspended(PauseReason::AmbiguousMarker)
    );
    assert!(history.records().next().is_none());
}

#[test]
fn nested_tmux_unsupported_and_source_close_never_resume_or_commit_pending() {
    let at = Instant::now();
    for (directive, reason) in [
        ("nested", PauseReason::NestedShell),
        ("tmux", PauseReason::Multiplexer),
        ("unsupported", PauseReason::Unsupported),
    ] {
        let mut history = tracking();
        record(&mut history, 1, "/fixture", 0);
        send(&mut history, "begin\t2\t2f", at);
        assert_eq!(
            send(&mut history, &format!("suspend\t{directive}"), at),
            State::Suspended(reason)
        );
        send(&mut history, "end\t2\t0", at);
        send(&mut history, "hello\tbash", at);
        assert_eq!(history.state(), State::Suspended(reason));
        assert_eq!(history.records().count(), 1);
    }
}

#[test]
fn memory_only_history_is_searchable_bookmarkable_bounded_and_clearable() {
    let mut history = tracking();
    for id in 1..=205 {
        let path = if id == 203 {
            "/retained-special"
        } else {
            "/fixture"
        };
        record(&mut history, id, path, if id == 203 { 42 } else { 0 });
        if id == 1 || id == 203 {
            assert!(history.set_bookmark(id, true));
        }
    }
    assert_eq!(history.records().count(), 200);
    assert_eq!(history.records().next().unwrap().sequence, 6);
    assert!(!history.set_bookmark(1, false)); // even bookmarks are bounded
    assert_eq!(history.search("retained-special", false)[0].sequence, 203);
    assert_eq!(history.search("", true).len(), 1);
    assert_eq!(history.search("", false)[0].sequence, 205);
    assert!(history.search("\x1b", false).is_empty());
    assert!(history.search(&"x".repeat(129), false).is_empty());
    let summary = history.summary_for_copy(203).unwrap();
    assert!(summary.contains("reported exit 42"));
    assert!(summary.contains("observed 31 ms"));
    assert!(summary.contains("/retained-special"));
    assert!(history.summary_for_copy(1).is_none());

    let at = Instant::now();
    send(&mut history, "begin\t206\t2f", at);
    history.clear_and_disable();
    assert!(history.records().next().is_none());
    assert_eq!(history.state(), State::Disabled);
    assert_eq!(send(&mut history, "end\t206\t0", at), State::Disabled);
}

#[test]
fn insertion_review_accepts_only_explicit_single_line_text_and_never_retains_it() {
    let mut history = tracking();
    record(&mut history, 1, "/fixture", 0);
    let explicitly_selected = "printf '%s' reviewed";
    let preview = history.prepare_review(1, explicitly_selected).unwrap();
    assert_eq!(preview.display_text(), explicitly_selected);
    assert!(
        !history
            .summary_for_copy(1)
            .unwrap()
            .contains(explicitly_selected)
    );
    for invalid in ["", "  ", "line\nnext", "line\r", "\x1b[a", "text\u{202e}"] {
        assert!(history.prepare_review(1, invalid).is_err());
    }
    assert!(history.prepare_review(1, &"x".repeat(8193)).is_err());
    assert!(history.prepare_review(99, explicitly_selected).is_err());
    history.clear_and_disable();
    assert!(history.prepare_review(1, explicitly_selected).is_err());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod local_fixture {
    use super::*;
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path, thread};

    // A real disposable PTY and fixed Bash/Zsh process, but *not* permission
    // for arbitrary descendants to emit trusted markers. This fixture keeps
    // the sideband separate from PTY output and runs controlled commands only.
    const SCRIPT: &str = include_str!("fixtures/shell-history-fixture.sh");

    fn run(shell: Shell, executable: &str, startup: &[&str]) {
        if !Path::new(executable).is_file() {
            eprintln!("Shell metadata PTY fixture not run: {executable} not installed");
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let marker_path = home.path().join("markers");
        let ack_path = home.path().join("ack");
        let folder = home.path().join("fixture directory");
        fs::create_dir(&folder).unwrap();
        let mut marker_reader = fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&marker_path)
            .unwrap();
        let mut command = CommandBuilder::new(executable);
        command.args(startup);
        command.args(["-c", SCRIPT]);
        command.env_clear();
        command.cwd(home.path());
        command.env("HOME", home.path());
        command.env("ZDOTDIR", home.path());
        command.env("PATH", "/usr/bin:/bin");
        command.env("LANG", "C");
        command.env("TERM", "xterm");
        command.env("MRW_FIXTURE_TOKEN", TOKEN);
        command.env("MRW_FIXTURE_MARKERS", &marker_path);
        command.env("MRW_FIXTURE_ACK", &ack_path);
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut child = pty.slave.spawn_command(command).unwrap();
        drop(pty.slave);
        let reader = pty.master.try_clone_reader().unwrap();
        let output = thread::spawn(move || {
            let mut bytes = Vec::new();
            // Fixed, synthetic fixture output only. No transcript is collected
            // by the history model. The cap prevents unbounded fixture output.
            let _ = reader.take(4096).read_to_end(&mut bytes);
            bytes
        });
        let mut history = enabled(shell);
        let mut acknowledged = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut buffer = [0; 256];
        let status = loop {
            loop {
                let count = marker_reader.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                history.accept_sideband(&buffer[..count], Instant::now());
            }
            if !acknowledged
                && history.records().count() == 3
                && history.state() == State::CommandPending
            {
                fs::write(&ack_path, []).unwrap();
                acknowledged = true;
            }
            if let Some(status) = child.try_wait().unwrap() {
                // Drain final marker bytes written immediately before exit.
                loop {
                    let count = marker_reader.read(&mut buffer).unwrap();
                    if count == 0 {
                        break;
                    }
                    history.accept_sideband(&buffer[..count], Instant::now());
                }
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                drop(pty.master);
                let _ = output.join();
                panic!("metadata fixture timed out for {shell:?}");
            }
            thread::sleep(Duration::from_millis(5));
        };
        drop(pty.master);
        let output = output.join().unwrap();
        assert!(
            status.success(),
            "fixture shell should exit normally: {shell:?}"
        );
        assert!(acknowledged);
        let records = history.records().collect::<Vec<_>>();
        assert_eq!(records.len(), 4);
        assert_eq!(
            records
                .iter()
                .map(|r| r.reported_exit_status)
                .collect::<Vec<_>>(),
            [0, 1, 0, 0]
        );
        assert_eq!(
            records[3]
                .directory
                .as_deref()
                .map(Path::new)
                .and_then(|p| p.canonicalize().ok()),
            Some(folder.canonicalize().unwrap())
        );
        assert!(records[3].observed_elapsed > Duration::ZERO);
        assert_eq!(history.state(), State::Suspended(PauseReason::NestedShell));
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("synthetic-auth-like-input-not-history"));
        assert!(output.contains("MRW-SHELL/1")); // actual forged frame in PTY data
        assert!(
            history
                .search("synthetic-auth-like-input-not-history", false)
                .is_empty()
        );
        assert!(history.summary_for_copy(5).is_none()); // forged raw PTY markers ignored
        eprintln!("Shell metadata fixture passed: {shell:?}, 4 boundaries, separate PTY/sideband");
    }

    #[test]
    fn actual_bash_and_zsh_pty_emit_metadata_without_collecting_terminal_data() {
        run(Shell::Bash, "/bin/bash", &["--noprofile", "--norc"]);
        run(Shell::Zsh, "/bin/zsh", &["-f"]);
    }
}

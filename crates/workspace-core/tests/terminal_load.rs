//! M2-04 local PTY load (US-009, FR-007, TC-007). Run explicitly on macOS/Linux:
//! `CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=3 cargo test --locked -p workspace-core --test terminal_load -- --ignored --nocapture`
//! The output audit uses only bounded, synthetic scrollback and never prints its contents.
//! Timing is observational: batch latency measures enqueue-to-visible completion, including polling.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::{
    io, thread,
    time::{Duration, Instant},
};
use workspace_core::terminal::{Status, Terminal};

const SESSIONS: usize = 10;
// Each session emits about 1.97 MB/min for 10 seconds, keeping all output under
// the terminal's 10,000-row scrollback limit for exact verification.
const BATCHES: usize = 20;
const LINES: usize = 256;
const BYTES_PER_LINE: usize = 64; // 63 printable ASCII bytes plus LF before PTY translation.
const CADENCE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(5);
const CLEANUP_LIMIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Sessions(Vec<Session>);

impl Drop for Sessions {
    fn drop(&mut self) {
        for session in &self.0 {
            session.terminal.stop();
        }
        // On assertion failure, still give every worker time to reap its shell.
        let deadline = Instant::now() + CLEANUP_LIMIT;
        while self.0.iter().any(|s| s.terminal.is_active()) && Instant::now() < deadline {
            thread::sleep(POLL);
        }
    }
}

struct Session {
    terminal: Terminal,
    started: Instant,
    pid: Option<libc::pid_t>,
}

struct Usage {
    cpu_seconds: f64,
    peak_rss_bytes: u64,
}

fn usage() -> Usage {
    // RUSAGE_SELF measures this test process (including all PTY workers), not its shells.
    let mut raw = std::mem::MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(
        unsafe { libc::getrusage(libc::RUSAGE_SELF, raw.as_mut_ptr()) },
        0
    );
    let raw = unsafe { raw.assume_init() };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1_000_000.0;
    Usage {
        cpu_seconds: seconds(raw.ru_utime) + seconds(raw.ru_stime),
        peak_rss_bytes: raw.ru_maxrss as u64 * if cfg!(target_os = "linux") { 1024 } else { 1 },
    }
}

fn wait_for(deadline: Instant, phase: &str, mut ready: impl FnMut() -> bool) {
    loop {
        assert!(Instant::now() < deadline, "timed out during {phase}");
        if ready() {
            return;
        }
        thread::sleep(POLL);
    }
}

fn send(session: &Session, command: &str) -> Instant {
    assert_eq!(session.terminal.state().1, Status::Running);
    let started = Instant::now();
    session
        .terminal
        .send(command.as_bytes())
        .expect("queue local fixture input");
    started
}

fn verify_output(session: &Session, id: usize, deadline: Instant) {
    let mut records = 0;
    session.terminal.scroll(isize::MAX);
    loop {
        assert!(Instant::now() < deadline, "timed out auditing session {id}");
        let snapshot = session.terminal.snapshot(0).expect("read retained output");
        let rows = snapshot.lines.len();
        // Walk oldest to newest without rechecking rows on the last, overlapping page.
        let step = snapshot.offset.min(rows);
        let count = if step == 0 { rows } else { step };
        for line in snapshot.lines.iter().take(count) {
            let line = line.trim_end();
            if !line.starts_with("rwload-") && !line.starts_with("rwdone-") {
                continue;
            }
            let batch = records / (LINES + 1);
            let row = records % (LINES + 1);
            let expected = if row == LINES {
                format!("rwdone-{id:02}-{batch:02}")
            } else {
                format!("rwload-{id:02}-{batch:02}-{row:03}:{:046}", 0)
            };
            // Do not include snapshot content in failure output, even for synthetic fixtures.
            assert!(
                line == expected,
                "wrong, missing, or foreign output in session {id}, record {records}"
            );
            records += 1;
        }
        if step == 0 {
            break;
        }
        session.terminal.scroll(-(step as isize));
    }
    assert_eq!(
        records,
        BATCHES * (LINES + 1),
        "record count for session {id}"
    );
}

fn verify_closed(session: &Session, expected: Status) -> bool {
    let status = session.terminal.state().1;
    if status.active() {
        return false;
    }
    assert_eq!(status, expected);
    assert_eq!(session.terminal.send(b"\r"), Err("The terminal has ended."));
    let pid = session.pid.expect("known shell PID");
    // A signal-0 probe verifies that the test's shell PID has been reaped.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "shell survived terminal closure"
    );
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    true
}

fn distribution(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    let percentile =
        |p: usize| samples[(samples.len() * p).div_ceil(100) - 1].as_secs_f64() * 1_000.0;
    println!(
        "{label}_ms n={} p50={:.2} p95={:.2} max={:.2}",
        samples.len(),
        percentile(50),
        percentile(95),
        percentile(100)
    );
}

#[test]
#[ignore = "opt-in: starts ten disposable local PTYs and runs a paced output workload"]
fn ten_concurrent_local_ptys() {
    let mut sessions = Sessions::default();
    let run_start = Instant::now();
    let deadline = run_start + Duration::from_secs(45);
    for _ in 0..SESSIONS {
        let started = Instant::now();
        let terminal = Terminal::start().expect("start local fixture terminal");
        sessions.0.push(Session {
            terminal,
            started,
            pid: None,
        });
    }
    let mut startup = [None; SESSIONS];
    wait_for(deadline, "terminal startup", || {
        for (session, duration) in sessions.0.iter().zip(&mut startup) {
            match session.terminal.state().1 {
                Status::Running => {
                    duration.get_or_insert_with(|| session.started.elapsed());
                }
                Status::Starting => {}
                other => panic!("unexpected startup status: {other:?}"),
            }
        }
        startup.iter().all(Option::is_some)
    });

    for (id, session) in sessions.0.iter().enumerate() {
        session.terminal.resize(24 + id as u16, 80 + id as u16);
    }
    wait_for(deadline, "independent terminal resize", || {
        sessions.0.iter().enumerate().all(|(id, session)| {
            session
                .terminal
                .snapshot(0)
                .is_some_and(|view| view.size == (24 + id as u16, 80 + id as u16))
        })
    });
    for session in &sessions.0 {
        send(
            session,
            "stty -echo; printf '\\nrwpid:%s\\nrwsize:%s\\n' \"$$\" \"$(stty size)\"\r",
        );
    }
    wait_for(deadline, "shell identity and PTY geometry", || {
        for (id, session) in sessions.0.iter_mut().enumerate() {
            let size = format!("rwsize:{} {}", 24 + id, 80 + id);
            let view = session.terminal.snapshot(0).unwrap();
            if view.lines.iter().any(|line| line.trim_end() == size) {
                session.pid = view.lines.iter().find_map(|line| {
                    line.trim_end()
                        .strip_prefix("rwpid:")?
                        .parse::<libc::pid_t>()
                        .ok()
                        .filter(|pid| *pid > 1)
                });
            }
        }
        sessions.0.iter().all(|s| s.pid.is_some())
    });
    for (id, session) in sessions.0.iter().enumerate() {
        assert!(
            sessions.0[..id].iter().all(|peer| session.pid != peer.pid),
            "duplicate shell PID"
        );
    }

    let before = usage();
    let load_start = Instant::now();
    let mut latency = Vec::with_capacity(SESSIONS * BATCHES);
    for batch in 0..BATCHES {
        let batch_start = Instant::now();
        let mut pending = Vec::with_capacity(SESSIONS);
        for (id, session) in sessions.0.iter().enumerate() {
            let marker = format!("rwdone-{id:02}-{batch:02}");
            let command = format!(
                // Input echo is disabled, so move off the prompt before emitting records.
                "/usr/bin/awk 'BEGIN{{print \"\";for(i=0;i<{LINES};i++)printf \"rwload-{id:02}-{batch:02}-%03d:%046d\\n\",i,0;print \"{marker}\"}}'\r"
            );
            pending.push((Some(send(session, &command)), marker, 0));
        }
        wait_for(deadline, "paced batch output", || {
            for (session, (started, marker, revision)) in sessions.0.iter().zip(&mut pending) {
                assert_eq!(session.terminal.state().1, Status::Running);
                if let Some(sent_at) = *started
                    && let Some(view) = session.terminal.snapshot(*revision)
                {
                    *revision = view.revision;
                    if view.lines.iter().any(|line| line.trim_end() == marker) {
                        latency.push(sent_at.elapsed());
                        *started = None;
                    }
                }
            }
            pending.iter().all(|(started, _, _)| started.is_none())
        });
        thread::sleep(CADENCE.saturating_sub(batch_start.elapsed()));
    }
    let load_elapsed = load_start.elapsed();
    let after = usage();

    for (id, session) in sessions.0.iter().enumerate() {
        verify_output(session, id, deadline);
    }

    let cleanup_start = Instant::now();
    let first = &sessions.0[0];
    first.terminal.stop();
    wait_for(
        deadline.min(cleanup_start + CLEANUP_LIMIT),
        "stop one session",
        || verify_closed(first, Status::Stopped),
    );
    let stop_one = cleanup_start.elapsed();

    for (id, session) in sessions.0.iter().enumerate().skip(1) {
        send(session, &format!("printf '\\nrwstill-{id:02}\\n'\r"));
    }
    wait_for(deadline, "survivor responsiveness", || {
        sessions.0.iter().enumerate().skip(1).all(|(id, session)| {
            let marker = format!("rwstill-{id:02}");
            session.terminal.snapshot(0).is_some_and(|view| {
                view.status == Status::Running
                    && view.lines.iter().any(|line| line.trim_end() == marker)
            })
        })
    });

    let cleanup_start = Instant::now();
    for (id, session) in sessions.0.iter().enumerate().skip(1) {
        if id % 2 == 0 {
            session.terminal.stop();
        } else {
            send(session, "exit 0\r");
        }
    }
    wait_for(
        deadline.min(cleanup_start + CLEANUP_LIMIT),
        "close the remaining sessions",
        || {
            sessions.0.iter().enumerate().skip(1).all(|(id, session)| {
                let expected = if id % 2 == 0 {
                    Status::Stopped
                } else {
                    Status::Exited(0)
                };
                verify_closed(session, expected)
            })
        },
    );
    let close_remaining = cleanup_start.elapsed();
    let total = run_start.elapsed();

    let bytes_per_session = BATCHES * LINES * BYTES_PER_LINE;
    println!(
        "sessions={SESSIONS} batches={BATCHES} data_lines={} payload_bytes={} load_s={:.3} payload_bytes_per_min_per_session={:.0} self_cpu_s={:.3} self_peak_rss_bytes={} baseline_peak_rss_bytes={}",
        SESSIONS * BATCHES * LINES,
        SESSIONS * bytes_per_session,
        load_elapsed.as_secs_f64(),
        bytes_per_session as f64 * 60.0 / load_elapsed.as_secs_f64(),
        after.cpu_seconds - before.cpu_seconds,
        after.peak_rss_bytes,
        before.peak_rss_bytes,
    );
    distribution("startup", &mut startup.map(Option::unwrap));
    distribution("batch_visible", &mut latency);
    println!(
        "stop_one_ms={:.2} close_remaining_ms={:.2} reaped={SESSIONS} total_s={:.3}",
        stop_one.as_secs_f64() * 1_000.0,
        close_remaining.as_secs_f64() * 1_000.0,
        total.as_secs_f64()
    );
}

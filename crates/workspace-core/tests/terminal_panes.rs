//! M2-01: resizing one local PTY must leave its neighbor intact.
#![cfg(unix)]

use std::time::{Duration, Instant};
use workspace_core::terminal::{Snapshot, Status, Terminal};

fn wait(term: &Terminal, ready: impl Fn(&Snapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut revision = 0;
    loop {
        if let Some(snapshot) = term.snapshot(revision) {
            if ready(&snapshot) {
                return;
            }
            revision = snapshot.revision;
        }
        assert!(
            Instant::now() < deadline,
            "PTY did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn check_size(term: &Terminal, size: (u16, u16), marker: &str) {
    wait(term, |s| s.size == size);
    // A fresh label prevents an earlier successful size check matching again.
    term.send(format!("printf '{marker} '; stty size\r").as_bytes())
        .unwrap();
    let expected = format!("{marker} {} {}", size.0, size.1);
    wait(term, |s| {
        s.size == size && s.lines.iter().any(|line| line.trim() == expected)
    });
}

#[test]
fn split_resize_maximize_and_close_keep_independent_kernel_sizes() {
    let left = Terminal::start().unwrap();
    let right = Terminal::start().unwrap();
    for term in [&left, &right] {
        wait(term, |s| s.status == Status::Running);
    }
    left.resize(27, 62);
    right.resize(27, 86);
    check_size(&left, (27, 62), "left");
    check_size(&right, (27, 86), "right");
    left.resize(27, 148);
    check_size(&left, (27, 148), "max");
    check_size(&right, (27, 86), "hidden");
    left.resize(27, 62);
    check_size(&left, (27, 62), "restored");
    check_size(&right, (27, 86), "visible");
    left.resize(27, 74);
    right.resize(27, 74);
    check_size(&left, (27, 74), "balanced_l");
    check_size(&right, (27, 74), "balanced_r");
    left.resize(12, 148);
    right.resize(15, 148);
    check_size(&left, (12, 148), "top");
    check_size(&right, (15, 148), "bottom");
    right.resize(27, 148);
    check_size(&right, (27, 148), "max_bottom");
    check_size(&left, (12, 148), "hidden_top");
    right.resize(15, 148);
    check_size(&right, (15, 148), "restored_bottom");
    left.stop();
    wait(&left, |s| !s.status.active());
    check_size(&right, (15, 148), "survivor");
    right.stop();
    wait(&right, |s| !s.status.active());
}

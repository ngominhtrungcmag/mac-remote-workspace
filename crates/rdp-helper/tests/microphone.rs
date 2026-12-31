#![cfg(target_os = "macos")]

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn static_mac_audin_is_present_but_unbundled_parent_cannot_prompt() {
    // This test executable is not the desktop bundle. The parent check precedes
    // AVFoundation, network setup and DVC initialization. E8 means missing addin.
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdp-helper"))
        .arg("--live")
        .env_clear()
        .env("HOME", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\x09\x00127.0.0.1\x01\x00\x20")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert_eq!(result.stdout, b"E\x07");
    assert!(result.stderr.is_empty());
}

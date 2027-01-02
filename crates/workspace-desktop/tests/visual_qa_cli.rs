use std::process::Command;

// These tests require neither a monitor nor a working display server. Explicit
// malformed/unauthorized debug flags must stop before platform or profile startup.
#[test]
fn visual_qa_without_disposable_attestation_never_starts_the_normal_app() {
    let result = Command::new(env!("CARGO_BIN_EXE_workspace-desktop"))
        .args(["--visual-qa", "hosts-populated", "720", "light", "en"])
        .env_remove("MRW_VISUAL_QA")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(
        !result
            .stdout
            .windows(19)
            .any(|w| w == b"MRW_VISUAL_QA_READY")
    );
}

#[test]
fn invalid_visual_qa_route_does_not_fall_back_to_normal_startup() {
    let result = Command::new(env!("CARGO_BIN_EXE_workspace-desktop"))
        .args(["--visual-qa", "ssh-live", "960", "dark", "vi"])
        .env("MRW_VISUAL_QA", "1")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
}

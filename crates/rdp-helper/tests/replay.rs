use std::process::Command;

const HELPER: &str = env!("CARGO_BIN_EXE_rdp-helper");

#[test]
fn emits_four_top_down_opaque_bgra_test_cards() {
    let output = Command::new(HELPER)
        .arg("--offline-replay")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());

    const STRIDE: usize = 480 * 4;
    const FRAME_BYTES: usize = 17 + STRIDE * 270;
    assert_eq!(output.stdout.len(), 4 * FRAME_BYTES);
    for (index, frame) in output
        .stdout
        .as_chunks::<FRAME_BYTES>()
        .0
        .iter()
        .enumerate()
    {
        let word = |offset| u32::from_be_bytes(frame[offset..offset + 4].try_into().unwrap());
        assert_eq!(
            (word(0), frame[4], word(5), word(9), word(13)),
            ((FRAME_BYTES - 4) as u32, 1, 480, 270, STRIDE as u32)
        );
        let pixel = |x, y| {
            let offset: usize = 17 + y * STRIDE + x * 4;
            &frame[offset..offset + 4]
        };
        assert_eq!(pixel(0, 0), [230, 236, 231, 255]);
        assert_eq!(pixel(60, 165), [243, 224, 101, 255]);
        assert_eq!(pixel(479, 195), [255; 4]);
        assert_eq!(pixel(0, 269), [35, 35, 35, 255]);
        let marker = 96 * (index + 1);
        assert_eq!(pixel(marker - 5, 269), [201, 228, 94, 255]);
        assert_eq!(pixel(marker + 5, 269), [201, 228, 94, 255]);
        assert_eq!(pixel(marker + 6, 269), [35, 35, 35, 255]);
        assert!(
            frame[17..]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
    }
}

#[test]
fn rejects_other_invocations_without_output() {
    for args in [
        &[][..],
        &["--other"],
        &["--offline-replay", "extra"],
        &["--live", "extra"],
    ] {
        let output = Command::new(HELPER).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn live_rejects_malformed_private_pipe_input_before_network_access() {
    use std::{io::Write, process::Stdio};
    for malformed in [
        b"\x00\x00".as_slice(),
        b"\xfe\x00",
        b"\x03\x00/a/\x01\x00",
        b"\x02\x00pc\x00\x00",
        b"\x02\x00pc\x01\x00",
        b"\x02\x00pc\x01\x00\x10\x00\x00",
    ] {
        let mut child = Command::new(HELPER)
            .arg("--live")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(malformed).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert_eq!(output.stdout, b"E\x04");
        assert!(output.stderr.is_empty());
    }
}

use workspace_core::vnc::{
    Framebuffer, MAX_DIMENSION, MAX_PIXEL_BYTES, MAX_RECTANGLES, MAX_UPDATE_BYTES, RawUpdate,
    RfbError, ServerInit, reject_security_offer, validate_version,
};

fn server_init(width: u16, height: u16, big_endian: bool) -> Vec<u8> {
    let mut wire = Vec::new();
    wire.extend(width.to_be_bytes());
    wire.extend(height.to_be_bytes());
    wire.extend([
        32,
        24,
        u8::from(big_endian),
        1,
        0,
        255,
        0,
        255,
        0,
        255,
        16,
        8,
        0,
        0,
        0,
        0,
    ]);
    wire.extend(7u32.to_be_bytes());
    wire.extend(b"fixture");
    wire
}
fn rect(wire: &mut Vec<u8>, x: u16, y: u16, width: u16, height: u16, encoding: i32, pixels: &[u8]) {
    for word in [x, y, width, height] {
        wire.extend(word.to_be_bytes());
    }
    wire.extend(encoding.to_be_bytes());
    wire.extend(pixels);
}
fn error<T>(result: Result<T, RfbError>, expected: RfbError) {
    assert_eq!(result.err(), Some(expected));
}

#[test]
fn no_security_offer_can_enable_a_session() {
    assert_eq!(validate_version(b"RFB 003.008\n"), Ok(()));
    for version in [
        b"RFB 003.003\n",
        b"RFB 003.007\n",
        b"RFB 003.009\n",
        b"RFB 004.000\n",
    ] {
        error(validate_version(version), RfbError::Version);
    }
    for offer in [
        vec![1, 1],
        vec![1, 2],
        vec![2, 1, 2],
        vec![1, 255],
        vec![0, 0, 0, 0, 0],
    ] {
        assert_eq!(reject_security_offer(&offer), RfbError::SecurityRejected);
    }
    for kind in [18, 19, 23, 24] {
        assert_eq!(
            reject_security_offer(&[2, 1, kind]),
            RfbError::SecureTransportNotImplemented
        );
    }
    assert_eq!(reject_security_offer(&[2, 19, 19]), RfbError::SecurityOffer);
    assert_eq!(reject_security_offer(&[1, 0]), RfbError::SecurityOffer);
    assert_eq!(reject_security_offer(&[2, 1]), RfbError::Truncated);
    assert_eq!(reject_security_offer(&[1, 2, 1]), RfbError::TrailingData);
    assert_eq!(reject_security_offer(&[33]), RfbError::Limit);
    assert_eq!(
        reject_security_offer(&[0, 255, 255, 255, 255]),
        RfbError::Limit
    );
    assert_eq!(
        reject_security_offer(&[0, 0, 0, 0, 2, b'x']),
        RfbError::Truncated
    );
}

#[test]
fn validates_init_geometry_formats_and_exact_boundaries() {
    let valid = server_init(2, 3, false);
    let init = ServerInit::decode(&valid).unwrap();
    assert_eq!(
        (init.width(), init.height(), init.pixel_bytes()),
        (2, 3, 24)
    );
    assert!(init.contains_point(1, 2));
    assert!(!init.contains_point(2, 2));
    assert!(!init.contains_point(1, 3));
    for i in 0..valid.len() {
        error(ServerInit::decode(&valid[..i]), RfbError::Truncated);
    }
    for (offset, value) in [(4, 16), (5, 32), (6, 2), (7, 0), (8, 1), (14, 0)] {
        let mut bad = valid.clone();
        bad[offset] = value;
        error(ServerInit::decode(&bad), RfbError::PixelFormat);
    }
    let mut bad = valid.clone();
    bad[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    error(ServerInit::decode(&bad), RfbError::Limit);
    bad = valid;
    bad.push(0);
    error(ServerInit::decode(&bad), RfbError::TrailingData);
    for (w, h) in [(0, 1), (1, 0), (MAX_DIMENSION + 1, 1), (1, u16::MAX)] {
        error(
            ServerInit::decode(&server_init(w, h, false)),
            RfbError::Dimensions,
        );
    }
    error(
        ServerInit::decode(&server_init(MAX_DIMENSION, MAX_DIMENSION, false)),
        RfbError::Limit,
    );
}

#[test]
fn raw_rectangles_compose_exact_opaque_pixels_in_both_byte_orders() {
    for big_endian in [false, true] {
        let init = ServerInit::decode(&server_init(3, 2, big_endian)).unwrap();
        let mut frame = Framebuffer::new(init).unwrap();
        let (p, q, r) = if big_endian {
            ([99, 30, 20, 10], [88, 60, 50, 40], [77, 90, 80, 70])
        } else {
            ([10, 20, 30, 99], [40, 50, 60, 88], [70, 80, 90, 77])
        };
        let mut wire = vec![0, 99, 0, 3]; // padding ignored
        rect(&mut wire, 1, 0, 2, 1, 0, &[p, q].concat());
        rect(&mut wire, 0, 1, 1, 1, 0, &r);
        rect(&mut wire, 2, 0, 1, 1, 0, &r); // last rect wins at an overlap
        let update = RawUpdate::decode(init, &wire).unwrap();
        assert_eq!(update.rectangle_count(), 3);
        frame.apply(&update).unwrap();
        assert_eq!(
            frame.pixels(),
            &[
                0, 0, 0, 255, 10, 20, 30, 255, 70, 80, 90, 255, 70, 80, 90, 255, 0, 0, 0, 255, 0,
                0, 0, 255,
            ]
        );
        let changed = ServerInit::decode(&server_init(3, 2, !big_endian)).unwrap();
        let wrong = RawUpdate::decode(changed, &wire).unwrap();
        let before = frame.pixels().to_vec();
        error(frame.apply(&wrong), RfbError::GeometryMismatch);
        assert_eq!(frame.pixels(), before);
    }
}

#[test]
fn malformed_update_never_mutates_existing_surface() {
    let init = ServerInit::decode(&server_init(2, 2, false)).unwrap();
    let mut frame = Framebuffer::new(init).unwrap();
    let mut wire = vec![0, 0, 0, 2];
    rect(&mut wire, 0, 0, 1, 1, 0, &[1, 2, 3, 4]);
    rect(&mut wire, 1, 1, 1, 1, 0, &[5, 6, 7, 8]);
    let before = frame.pixels().to_vec();
    for i in 0..wire.len() {
        error(RawUpdate::decode(init, &wire[..i]), RfbError::Truncated);
    }
    wire.push(0);
    error(RawUpdate::decode(init, &wire), RfbError::TrailingData);
    wire.pop();
    wire[0] = 3; // ServerCutText is not parsed
    error(RawUpdate::decode(init, &wire), RfbError::MessageType);
    wire[0] = 0;
    for encoding in [1, 5, 16, -223] {
        let mut bad = vec![0, 0, 0, 1];
        rect(&mut bad, 0, 0, 1, 1, encoding, &[]);
        error(RawUpdate::decode(init, &bad), RfbError::Encoding);
    }
    for (x, y, w, h) in [
        (2, 0, 1, 1),
        (u16::MAX, 0, 1, 1),
        (0, 2, 1, 1),
        (0, 0, 0, 1),
        (1, 0, 2, 1),
    ] {
        let mut bad = vec![0, 0, 0, 1];
        rect(&mut bad, x, y, w, h, 0, &[]);
        error(RawUpdate::decode(init, &bad), RfbError::Dimensions);
    }
    let mut too_many = vec![0, 0];
    too_many.extend(((MAX_RECTANGLES + 1) as u16).to_be_bytes());
    error(RawUpdate::decode(init, &too_many), RfbError::Limit);
    assert_eq!(frame.pixels(), before);
    frame
        .apply(&RawUpdate::decode(init, &wire).unwrap())
        .unwrap();
    assert_eq!(&frame.pixels()[0..4], &[1, 2, 3, 255]);
}

#[test]
fn actual_maximum_pixel_buffer_and_update_are_bounded() {
    // 4096 x 2048 x 4 = exactly 32 MiB.
    let init = ServerInit::decode(&server_init(4096, 2048, false)).unwrap();
    let mut frame = Framebuffer::new(init).unwrap();
    assert_eq!(frame.pixels().len(), MAX_PIXEL_BYTES);
    let mut wire = vec![0, 0, 0, 1];
    rect(&mut wire, 0, 0, 4096, 2048, 0, &[]);
    wire.resize(16 + MAX_PIXEL_BYTES, 0);
    wire[16..20].copy_from_slice(&[1, 2, 3, 4]);
    let last = wire.len() - 4;
    wire[last..].copy_from_slice(&[4, 5, 6, 7]);
    frame
        .apply(&RawUpdate::decode(init, &wire).unwrap())
        .unwrap();
    assert_eq!(&frame.pixels()[..4], &[1, 2, 3, 255]);
    assert_eq!(&frame.pixels()[MAX_PIXEL_BYTES - 4..], &[4, 5, 6, 255]);
    // Overlapping extra raw pixel would exceed cumulative budget.
    wire[3] = 2;
    rect(&mut wire, 0, 0, 1, 1, 0, &[0; 4]);
    error(RawUpdate::decode(init, &wire), RfbError::Limit);
    wire.resize(MAX_UPDATE_BYTES + 1, 0);
    error(RawUpdate::decode(init, &wire), RfbError::Limit);
}

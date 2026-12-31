use workspace_core::rdp::remote_app::{MappingError as Error, WindowMapping, WindowRegistry};

// MS-RDPEGFX unscaled mapping body: surface 0x1234, window 0x12345678, 800x600.
const BODY: [u8; 18] = [
    0x34, 0x12, 0x78, 0x56, 0x34, 0x12, 0, 0, 0, 0, 0x20, 3, 0, 0, 0x58, 2, 0, 0,
];

#[test]
fn decode_exact_unscaled_body_without_id_truncation() {
    assert_eq!(
        WindowMapping::decode_body(&BODY),
        WindowMapping::new(0x1234, 0x12345678, 800, 600)
    );
    for len in 0..BODY.len() {
        assert_eq!(
            WindowMapping::decode_body(&BODY[..len]),
            Err(Error::InvalidLength)
        );
    }
    let mut extra = BODY.to_vec();
    extra.push(0);
    assert_eq!(
        WindowMapping::decode_body(&extra),
        Err(Error::InvalidLength)
    );
    let mut alias = BODY;
    alias[6] = 1;
    assert_eq!(
        WindowMapping::decode_body(&alias),
        Err(Error::InvalidWindow)
    );
}

#[test]
fn mappings_require_live_distinct_windows_and_matching_surfaces() {
    let mut registry = WindowRegistry::default();
    let mapping = WindowMapping::new(0, 1, 800, 600).unwrap();
    assert_eq!(registry.bind(mapping), Err(Error::UnknownSurface));
    registry.create_surface(0, 800, 600).unwrap();
    assert_eq!(registry.bind(mapping), Err(Error::InvalidWindow));
    registry.create_window(1).unwrap();
    registry.create_window(2).unwrap();
    registry.create_surface(1, 800, 600).unwrap();
    let wrong = WindowMapping::new(0, 1, 801, 600).unwrap();
    assert_eq!(registry.bind(wrong), Err(Error::SizeMismatch));
    registry.bind(mapping).unwrap();
    for (surface, window) in [(0, 2), (1, 1), (0, 1)] {
        let conflict = WindowMapping::new(surface, window, 800, 600).unwrap();
        assert_eq!(registry.bind(conflict), Err(Error::ConflictingMapping));
    }
    assert_eq!(registry.create_window(1), Err(Error::DuplicateId));
    assert_eq!(registry.create_surface(0, 1, 1), Err(Error::DuplicateId));
    assert_eq!(registry.surface_for(1), Some(0));
    assert_eq!(registry.surface_for(2), None);
    let second = WindowMapping::new(1, 2, 800, 600).unwrap();
    registry.bind(second).unwrap();
    registry.delete_surface(0);
    registry.create_surface(0, 800, 600).unwrap();
    assert_eq!(registry.surface_for(1), None);
    registry.delete_window(2);
    registry.create_window(2).unwrap();
    assert_eq!(registry.surface_for(2), None);
    assert_eq!(registry.bind(second), Err(Error::UnknownSurface));
    registry.bind(mapping).unwrap();
}

#[test]
fn bound_untrusted_geometry_and_registry_growth() {
    let mut registry = WindowRegistry::default();
    assert_eq!(registry.create_window(0), Err(Error::InvalidWindow));
    for (w, h) in [(0, 1), (1, 0), (2561, 1), (1, 1601), (u32::MAX, u32::MAX)] {
        assert_eq!(registry.create_surface(0, w, h), Err(Error::InvalidSize));
        assert_eq!(WindowMapping::new(0, 1, w, h), Err(Error::InvalidSize));
    }
    for id in 1..=64 {
        registry.create_window(id).unwrap();
    }
    assert_eq!(registry.create_window(65), Err(Error::Capacity));
    for id in 0..4 {
        registry.create_surface(id, 2560, 1600).unwrap();
    }
    assert_eq!(registry.create_surface(4, 1, 1), Err(Error::Capacity));
}

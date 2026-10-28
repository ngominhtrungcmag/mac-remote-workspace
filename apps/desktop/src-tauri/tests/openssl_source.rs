#![cfg(all(feature = "fixed-openssl-source", target_os = "macos"))]

use std::ffi::CStr;

#[test]
fn linked_openssl_is_fixed_3_5_9() {
    let _session = ssh2::Session::new().expect("construct libssh2 session");
    let version =
        unsafe { CStr::from_ptr(openssl_sys::OpenSSL_version(openssl_sys::OPENSSL_VERSION)) };

    assert!(
        version.to_bytes().starts_with(b"OpenSSL 3.5.9 "),
        "linked OpenSSL version was {:?}",
        version
    );
}

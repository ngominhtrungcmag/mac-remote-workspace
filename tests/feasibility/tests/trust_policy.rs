use mrw_feasibility::{
    ERR_SEC_AUTH_FAILED, ERR_SEC_INTERACTION_NOT_ALLOWED, ERR_SEC_ITEM_NOT_FOUND,
    ERR_SEC_NOT_AVAILABLE, ERR_SEC_USER_CANCELED, KeychainAccessError, MAX_SSH_PASSWORD_BYTES,
    MAX_SSH_USERNAME_BYTES, SpikeError, TrustDecision, TrustOutcome, classify_keychain_status,
    evaluate_trust, validate_ssh_credentials,
};

#[test]
fn unknown_key_requires_user_approval() {
    assert_eq!(
        evaluate_trust("SHA256:server", TrustDecision::Unknown),
        TrustOutcome::RequiresApproval
    );
}

#[test]
fn rejected_unknown_key_never_becomes_trusted() {
    assert_eq!(
        evaluate_trust("SHA256:server", TrustDecision::Reject),
        TrustOutcome::Rejected
    );
}

#[test]
fn known_fingerprint_mismatch_is_blocked() {
    assert_eq!(
        evaluate_trust("SHA256:server", TrustDecision::Known("SHA256:old")),
        TrustOutcome::Mismatch
    );
}

#[test]
fn matching_fingerprint_or_explicit_once_approval_allows_auth() {
    assert_eq!(
        evaluate_trust("SHA256:server", TrustDecision::Known("SHA256:server")),
        TrustOutcome::Trusted
    );
    assert_eq!(
        evaluate_trust("SHA256:server", TrustDecision::TrustOnce),
        TrustOutcome::Trusted
    );
}

#[test]
fn ssh_credential_boundary_blocks_oversized_and_malformed_inputs_before_libssh2_ffi() {
    assert!(validate_ssh_credentials("developer", b"correct-horse-battery-staple").is_ok());

    let oversized_user = "u".repeat(MAX_SSH_USERNAME_BYTES + 1);
    assert!(matches!(
        validate_ssh_credentials(&oversized_user, b"secret"),
        Err(SpikeError::InvalidCredentials(_))
    ));

    let oversized_password = vec![b'p'; MAX_SSH_PASSWORD_BYTES + 1];
    assert!(matches!(
        validate_ssh_credentials("developer", &oversized_password),
        Err(SpikeError::InvalidCredentials(_))
    ));

    assert!(matches!(
        validate_ssh_credentials("", b"secret"),
        Err(SpikeError::InvalidCredentials(_))
    ));
    assert!(matches!(
        validate_ssh_credentials("dev\0user", b"secret"),
        Err(SpikeError::InvalidCredentials(_))
    ));
    assert!(matches!(
        validate_ssh_credentials("dev\nuser", b"secret"),
        Err(SpikeError::InvalidCredentials(_))
    ));
    assert!(matches!(
        validate_ssh_credentials("developer", b"sec\0ret"),
        Err(SpikeError::InvalidCredentials(_))
    ));
}

#[test]
fn keychain_status_codes_classify_locked_denied_and_missing_states_without_fallback() {
    assert_eq!(
        classify_keychain_status(ERR_SEC_ITEM_NOT_FOUND),
        KeychainAccessError::NotFound
    );
    assert_eq!(
        classify_keychain_status(ERR_SEC_USER_CANCELED),
        KeychainAccessError::AccessDenied
    );
    assert_eq!(
        classify_keychain_status(ERR_SEC_AUTH_FAILED),
        KeychainAccessError::AccessDenied
    );
    assert_eq!(
        classify_keychain_status(ERR_SEC_INTERACTION_NOT_ALLOWED),
        KeychainAccessError::LockedOrUnavailable
    );
    assert_eq!(
        classify_keychain_status(ERR_SEC_NOT_AVAILABLE),
        KeychainAccessError::LockedOrUnavailable
    );
}

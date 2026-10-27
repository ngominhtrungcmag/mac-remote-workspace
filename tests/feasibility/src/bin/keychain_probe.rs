#[cfg(target_os = "macos")]
fn main() {
    if run().is_err() {
        eprintln!("Keychain canary probe failed; no canary value was printed.");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Keychain probe is available only on macOS.");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, io};

    let mut args = env::args_os().skip(1);
    let Some(operation) = args.next() else {
        run_parent()?;
        println!(
            "Keychain canary persisted across subprocesses; redaction and cleanup checks succeeded."
        );
        return Ok(());
    };

    let operation = operation
        .into_string()
        .map_err(|_| io::Error::other("invalid operation"))?;
    let service = required_arg(args.next())?;
    let account = required_arg(args.next())?;
    if args.next().is_some() {
        return Err(io::Error::other("unexpected argument").into());
    }
    validate_probe_ids(&service, &account)?;

    match operation.as_str() {
        "write" => {
            let canary = read_canary()?;
            security_framework::passwords::set_generic_password(&service, &account, &canary.0)?;
            Ok(())
        }
        "read" => {
            let expected = read_canary()?;
            let actual = SecretBytes(security_framework::passwords::generic_password(
                security_framework::passwords::PasswordOptions::new_generic_password(
                    &service, &account,
                ),
            )?);
            if actual.0 != expected.0 {
                return Err(io::Error::other("Keychain value did not match").into());
            }
            Ok(())
        }
        "delete" => {
            security_framework::passwords::delete_generic_password(&service, &account)?;
            Ok(())
        }
        "missing" => verify_missing(&service, &account),
        "cleanup" => cleanup_in_child(&service, &account),
        _ => Err(io::Error::other("invalid operation").into()),
    }
}

#[cfg(target_os = "macos")]
const CANARY_LEN: usize = 32;

#[cfg(target_os = "macos")]
const SERVICE_PREFIX: &str = "com.mrw.feasibility.";

#[cfg(target_os = "macos")]
struct SecretBytes(Vec<u8>);

#[cfg(target_os = "macos")]
impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

#[cfg(target_os = "macos")]
struct CleanupItem {
    service: String,
    account: String,
    armed: bool,
}

#[cfg(target_os = "macos")]
impl Drop for CleanupItem {
    fn drop(&mut self) {
        if self.armed {
            let _ = security_framework::passwords::delete_generic_password(
                &self.service,
                &self.account,
            );
        }
    }
}

#[cfg(target_os = "macos")]
fn required_arg(value: Option<std::ffi::OsString>) -> Result<String, Box<dyn std::error::Error>> {
    value
        .ok_or_else(|| std::io::Error::other("missing item identifier"))?
        .into_string()
        .map_err(|_| std::io::Error::other("invalid item identifier").into())
}

#[cfg(target_os = "macos")]
fn validate_probe_ids(service: &str, account: &str) -> Result<(), Box<dyn std::error::Error>> {
    let service_id = service
        .strip_prefix(SERVICE_PREFIX)
        .ok_or_else(|| std::io::Error::other("item is outside probe namespace"))?;
    if service_id != account || uuid::Uuid::parse_str(account).is_err() {
        return Err(std::io::Error::other("item identifier is not probe-owned").into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_parent() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, io};

    use rusqlite::Connection;
    use security_framework::random::SecRandom;
    use tempfile::tempdir;
    use uuid::Uuid;

    let id = Uuid::new_v4().to_string();
    let mut cleanup = CleanupItem {
        service: format!("{SERVICE_PREFIX}{id}"),
        account: id,
        armed: true,
    };
    validate_probe_ids(&cleanup.service, &cleanup.account)?;

    let result = (|| {
        let mut canary = SecretBytes(vec![0; CANARY_LEN]);
        SecRandom::default().copy_bytes(&mut canary.0)?;

        // Exercise the guard with a harness failure; this does not model a Keychain denial.
        let mut wrote_for_cleanup_check = false;
        let failure = (|| {
            let _failure_cleanup = CleanupItem {
                service: cleanup.service.clone(),
                account: cleanup.account.clone(),
                armed: true,
            };
            invoke_child("write", &cleanup.service, &cleanup.account, Some(&canary.0))?;
            wrote_for_cleanup_check = true;
            Err::<(), Box<dyn std::error::Error>>(
                io::Error::other("injected cleanup self-check").into(),
            )
        })();
        if !wrote_for_cleanup_check || failure.is_ok() {
            return Err(io::Error::other("cleanup self-check did not fail after writing").into());
        }
        invoke_child("missing", &cleanup.service, &cleanup.account, None)?;

        invoke_child("write", &cleanup.service, &cleanup.account, Some(&canary.0))?;
        invoke_child("read", &cleanup.service, &cleanup.account, Some(&canary.0))?;

        let scratch = tempdir()?;
        let database_path = scratch.path().join("metadata.sqlite");
        let log_path = scratch.path().join("redacted.log");
        {
            let database = Connection::open(&database_path)?;
            database.execute_batch(
                "CREATE TABLE credential_refs (id TEXT NOT NULL); PRAGMA journal_mode=DELETE;",
            )?;
            database.execute(
                "INSERT INTO credential_refs (id) VALUES (?1)",
                [&cleanup.account],
            )?;
        }
        fs::write(
            &log_path,
            format!("credential.store outcome=ok ref={}\n", cleanup.account),
        )?;
        let database_bytes = fs::read(database_path)?;
        let log_bytes = fs::read(log_path)?;
        if [database_bytes.as_slice(), log_bytes.as_slice()]
            .iter()
            .any(|bytes| {
                bytes
                    .windows(canary.0.len())
                    .any(|window| window == canary.0.as_slice())
            })
        {
            return Err(io::Error::other("canary found in reference-only storage").into());
        }

        invoke_child("delete", &cleanup.service, &cleanup.account, None)?;
        invoke_child("missing", &cleanup.service, &cleanup.account, None)?;
        Ok::<_, Box<dyn std::error::Error>>(())
    })();

    match result {
        Ok(()) => {
            cleanup.armed = false;
            Ok(())
        }
        Err(error) => {
            if run_cleanup(&cleanup.service, &cleanup.account).is_ok() {
                cleanup.armed = false;
                Err(error)
            } else {
                Err(io::Error::other(
                    "probe failed and generated-item cleanup could not be verified",
                )
                .into())
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn invoke_child(
    operation: &str,
    service: &str,
    account: &str,
    canary: Option<&[u8]>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::{
        env,
        io::{self, Write},
        process::{Command, Stdio},
    };

    let mut child = Command::new(env::current_exe()?)
        .args([operation, service, account])
        .stdin(if canary.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    if let Some(canary) = canary {
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("missing child input pipe").into());
        };
        if let Err(error) = stdin.write_all(canary) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
    }

    if !child.wait()?.success() {
        return Err(io::Error::other("Keychain subprocess operation failed").into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn read_canary() -> Result<SecretBytes, Box<dyn std::error::Error>> {
    use std::io::{self, Read};

    let mut canary = SecretBytes(vec![0; CANARY_LEN]);
    let mut stdin = io::stdin().lock();
    stdin.read_exact(&mut canary.0)?;
    let mut extra = [0];
    if stdin.read(&mut extra)? != 0 {
        return Err(io::Error::other("invalid canary length").into());
    }
    Ok(canary)
}

#[cfg(target_os = "macos")]
fn verify_missing(service: &str, account: &str) -> Result<(), Box<dyn std::error::Error>> {
    use mrw_feasibility::{
        ERR_SEC_AUTH_FAILED, ERR_SEC_INTERACTION_NOT_ALLOWED, ERR_SEC_NOT_AVAILABLE,
        ERR_SEC_USER_CANCELED, KeychainAccessError, classify_keychain_status,
    };
    use std::io;

    if classify_keychain_status(ERR_SEC_INTERACTION_NOT_ALLOWED)
        != KeychainAccessError::LockedOrUnavailable
        || classify_keychain_status(ERR_SEC_NOT_AVAILABLE)
            != KeychainAccessError::LockedOrUnavailable
        || classify_keychain_status(ERR_SEC_AUTH_FAILED) != KeychainAccessError::AccessDenied
        || classify_keychain_status(ERR_SEC_USER_CANCELED) != KeychainAccessError::AccessDenied
    {
        return Err(io::Error::other("Keychain status classification check failed").into());
    }

    match security_framework::passwords::generic_password(
        security_framework::passwords::PasswordOptions::new_generic_password(service, account),
    ) {
        Err(error) if classify_keychain_status(error.code()) == KeychainAccessError::NotFound => {
            Ok(())
        }
        Ok(secret) => {
            drop(SecretBytes(secret));
            Err(io::Error::other("Keychain item was not missing after delete").into())
        }
        Err(_) => {
            Err(io::Error::other("Keychain missing-item result could not be verified").into())
        }
    }
}

#[cfg(target_os = "macos")]
fn cleanup_in_child(service: &str, account: &str) -> Result<(), Box<dyn std::error::Error>> {
    use mrw_feasibility::{KeychainAccessError, classify_keychain_status};

    match security_framework::passwords::delete_generic_password(service, account) {
        Ok(()) => {}
        Err(error) if classify_keychain_status(error.code()) == KeychainAccessError::NotFound => {}
        Err(_) => return Err(std::io::Error::other("generated-item cleanup failed").into()),
    }
    verify_missing(service, account)
}

#[cfg(target_os = "macos")]
fn run_cleanup(service: &str, account: &str) -> Result<(), Box<dyn std::error::Error>> {
    invoke_child("cleanup", service, account, None)
}

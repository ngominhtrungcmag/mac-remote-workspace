//! Versioned authenticated local metadata archive and review-only restore.
//! No inventory/credential store access, transport, or mutation API.

use crate::tunnel::{ForwardTarget, ProxyJumpHop};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"MRWBAK01";
const VERSION: u16 = 1;
const SUITE: u8 = 1; // Argon2id v19 + ChaCha20-Poly1305
const SALT_BYTES: usize = 16;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const HEADER_BYTES: usize = 8 + 2 + 1 + SALT_BYTES + NONCE_BYTES + 4;
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_ITERATIONS: u32 = 3;
const KDF_LANES: u32 = 4;
pub const MAX_ARCHIVE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PROFILES: usize = 2048;
const MAX_PASSWORD_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupError {
    InvalidMetadata,
    InvalidPassword,
    UnsupportedVersion,
    InvalidArchive,
    AuthenticationFailed,
    LimitExceeded,
    CryptoUnavailable,
    Storage,
    DestinationExists,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Ssh,
    Rdp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Development,
    Staging,
    Production,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    English,
    Vietnamese,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupHop {
    pub host: String,
    pub port: u16,
    pub user: String,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupProfile {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub protocol: Protocol,
    pub environment: Environment,
    pub tags: String,
    pub favorite: bool,
    pub ssh_user: Option<String>,
    /// Explicit hop identities only; no ProxyCommand, key paths or trust pins.
    #[serde(deserialize_with = "bounded_hops")]
    pub route: Vec<BackupHop>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupPreferences {
    pub theme: Theme,
    pub language: Language,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupMetadata {
    schema_version: u16,
    #[serde(deserialize_with = "bounded_profiles")]
    profiles: Vec<BackupProfile>,
    preferences: Option<BackupPreferences>,
}

impl fmt::Debug for BackupMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupMetadata")
            .field("profile_count", &self.profiles.len())
            .finish_non_exhaustive()
    }
}

fn bounded_vec<'de, D, T, const LIMIT: usize>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Bounded<T, const LIMIT: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const LIMIT: usize> Visitor<'de> for Bounded<T, LIMIT> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a list of at most {LIMIT} entries")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut rows = Vec::new();
            while let Some(row) = seq.next_element()? {
                if rows.len() >= LIMIT {
                    return Err(de::Error::custom("archive list exceeds limit"));
                }
                rows.push(row);
            }
            Ok(rows)
        }
    }
    deserializer.deserialize_seq(Bounded::<T, LIMIT>(std::marker::PhantomData))
}

fn bounded_profiles<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<BackupProfile>, D::Error> {
    bounded_vec::<D, BackupProfile, MAX_PROFILES>(d)
}
fn bounded_hops<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<BackupHop>, D::Error> {
    bounded_vec::<D, BackupHop, 8>(d)
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
            }
        })
}

fn valid_text(value: &str, max: usize, allow_empty: bool) -> bool {
    (allow_empty || !value.is_empty())
        && value.trim() == value
        && value.len() <= max
        && !value.chars().any(char::is_control)
}

fn valid_endpoint(host: &str, port: u16) -> bool {
    ForwardTarget::new(host, port).is_ok_and(|target| target.host == host)
}

impl BackupProfile {
    fn validate(&self) -> Result<(), BackupError> {
        if !valid_id(&self.id)
            || !valid_text(&self.name, 120, false)
            || !valid_text(&self.tags, 240, true)
            || !valid_endpoint(&self.address, self.port)
            || self.route.len() > 8
            || (self.protocol != Protocol::Ssh
                && (self.ssh_user.is_some() || !self.route.is_empty()))
            || self
                .ssh_user
                .as_ref()
                .is_some_and(|user| crate::ssh::validate_user(user).is_err())
        {
            return Err(BackupError::InvalidMetadata);
        }
        let canonical = |host: &str| {
            host.parse::<std::net::IpAddr>()
                .map(|ip| ip.to_canonical().to_string())
                .unwrap_or_else(|_| host.to_owned())
        };
        let destination = canonical(&self.address);
        let mut seen = HashSet::new();
        for hop in &self.route {
            if !valid_endpoint(&hop.host, hop.port)
                || ProxyJumpHop::new(&hop.host, hop.port, &hop.user).is_err()
                || (canonical(&hop.host) == destination && hop.port == self.port)
                || !seen.insert((canonical(&hop.host), hop.port))
            {
                return Err(BackupError::InvalidMetadata);
            }
        }
        Ok(())
    }
}

impl BackupMetadata {
    pub fn new(
        profiles: Vec<BackupProfile>,
        preferences: Option<BackupPreferences>,
    ) -> Result<Self, BackupError> {
        let document = Self {
            schema_version: VERSION,
            profiles,
            preferences,
        };
        document.validate()?;
        Ok(document)
    }
    pub(crate) fn validate(&self) -> Result<(), BackupError> {
        if self.schema_version != VERSION {
            return Err(BackupError::UnsupportedVersion);
        }
        if self.profiles.len() > MAX_PROFILES {
            return Err(BackupError::LimitExceeded);
        }
        let mut seen = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            if !seen.insert(profile.id.as_str()) {
                return Err(BackupError::InvalidMetadata);
            }
        }
        Ok(())
    }
    pub fn profiles(&self) -> &[BackupProfile] {
        &self.profiles
    }
    pub fn preferences(&self) -> Option<BackupPreferences> {
        self.preferences
    }
}

fn password_ok(password: &[u8]) -> Result<(), BackupError> {
    // Exact byte password, no trimming/normalization. Minimum prevents trivially
    // empty/short user input; a UI must teach strong unique passphrases.
    if (12..=MAX_PASSWORD_BYTES).contains(&password.len()) {
        Ok(())
    } else {
        Err(BackupError::InvalidPassword)
    }
}

fn derive_key(password: &[u8], salt: &[u8; SALT_BYTES]) -> Result<aead::LessSafeKey, BackupError> {
    let params = Params::new(KDF_MEMORY_KIB, KDF_ITERATIONS, KDF_LANES, Some(32))
        .map_err(|_| BackupError::CryptoUnavailable)?;
    let count = params.block_count();
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut memory = Zeroizing::new(Vec::<Block>::new());
    memory
        .try_reserve_exact(count)
        .map_err(|_| BackupError::CryptoUnavailable)?;
    memory.resize(count, Block::default());
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into_with_memory(password, salt, key.as_mut(), memory.as_mut_slice())
        .map_err(|_| BackupError::CryptoUnavailable)?;
    let unbound = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, key.as_ref())
        .map_err(|_| BackupError::CryptoUnavailable)?;
    Ok(aead::LessSafeKey::new(unbound))
}

fn encode(document: &BackupMetadata) -> Result<Zeroizing<Vec<u8>>, BackupError> {
    document.validate()?;
    let mut payload = Zeroizing::new(Vec::new());
    serde_json::to_writer(&mut *payload, document).map_err(|_| BackupError::InvalidMetadata)?;
    if payload.len() > MAX_ARCHIVE_BYTES - HEADER_BYTES - TAG_BYTES {
        return Err(BackupError::LimitExceeded);
    }
    Ok(payload)
}

fn header(salt: &[u8; SALT_BYTES], nonce: &[u8; NONCE_BYTES], encrypted_len: usize) -> Vec<u8> {
    let mut header = Vec::with_capacity(HEADER_BYTES);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&VERSION.to_be_bytes());
    header.push(SUITE);
    header.extend_from_slice(salt);
    header.extend_from_slice(nonce);
    header.extend_from_slice(&(encrypted_len as u32).to_be_bytes());
    header
}

/// Encrypt only this allowlisted metadata. Each call uses fresh OS CSPRNG
/// salt and nonce. Call on a background worker, never the UI thread.
pub fn seal(document: &BackupMetadata, password: &[u8]) -> Result<Vec<u8>, BackupError> {
    password_ok(password)?;
    let mut plaintext = encode(document)?;
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_BYTES];
    let mut nonce = [0u8; NONCE_BYTES];
    rng.fill(&mut salt)
        .map_err(|_| BackupError::CryptoUnavailable)?;
    rng.fill(&mut nonce)
        .map_err(|_| BackupError::CryptoUnavailable)?;
    let key = derive_key(password, &salt)?;
    let header = header(&salt, &nonce, plaintext.len() + TAG_BYTES);
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(&header),
        &mut *plaintext,
    )
    .map_err(|_| BackupError::CryptoUnavailable)?;
    let mut archive = header;
    archive.extend_from_slice(&plaintext);
    Ok(archive)
}

fn parse_header(archive: &[u8]) -> Result<([u8; SALT_BYTES], [u8; NONCE_BYTES]), BackupError> {
    if archive.len() > MAX_ARCHIVE_BYTES {
        return Err(BackupError::LimitExceeded);
    }
    if archive.len() < HEADER_BYTES + TAG_BYTES || !archive.starts_with(MAGIC) {
        return Err(BackupError::InvalidArchive);
    }
    if u16::from_be_bytes([archive[8], archive[9]]) != VERSION || archive[10] != SUITE {
        return Err(BackupError::UnsupportedVersion);
    }
    let len = u32::from_be_bytes(
        archive[HEADER_BYTES - 4..HEADER_BYTES]
            .try_into()
            .map_err(|_| BackupError::InvalidArchive)?,
    ) as usize;
    if len != archive.len() - HEADER_BYTES || len < TAG_BYTES {
        return Err(BackupError::InvalidArchive);
    }
    let salt = archive[11..11 + SALT_BYTES]
        .try_into()
        .map_err(|_| BackupError::InvalidArchive)?;
    let nonce = archive[11 + SALT_BYTES..HEADER_BYTES - 4]
        .try_into()
        .map_err(|_| BackupError::InvalidArchive)?;
    Ok((salt, nonce))
}

/// Decryption is in memory only. Unsupported version/size is rejected before
/// KDF work. Wrong password and authenticated header/payload tampering share an
/// authentication error. No restore or store write is performed.
pub fn open(archive: &[u8], password: &[u8]) -> Result<BackupMetadata, BackupError> {
    password_ok(password)?;
    let (salt, nonce) = parse_header(archive)?;
    let key = derive_key(password, &salt)?;
    let mut payload = Zeroizing::new(archive[HEADER_BYTES..].to_vec());
    let plaintext = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(&archive[..HEADER_BYTES]),
            &mut payload,
        )
        .map_err(|_| BackupError::AuthenticationFailed)?;
    if !plaintext.starts_with(b"{") {
        return Err(BackupError::InvalidMetadata);
    }
    let document: BackupMetadata =
        serde_json::from_slice(plaintext).map_err(|_| BackupError::InvalidMetadata)?;
    // Canonical serialization rejects positional struct arrays, duplicate or
    // alternate encodings, and unreviewed nested fields. No migration is yet applied.
    let encoded = encode(&document)?;
    if encoded.as_slice() != plaintext {
        return Err(BackupError::InvalidMetadata);
    }
    Ok(document)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewKind {
    New,
    Identical,
    Conflict,
}

pub struct ReviewRow<'a> {
    pub profile: &'a BackupProfile,
    pub kind: ReviewKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReviewSummary {
    pub incoming: usize,
    pub new: usize,
    pub identical: usize,
    pub conflicts: usize,
    pub existing_not_in_backup: usize,
    pub preferences_differ: bool,
}

/// Review-only object. No merge/replace executor exists in this slice.
/// Caller must display target and conflicts, then build a separate staged DB
/// restore with rollback and fresh-snapshot checks before committing anything.
pub struct RestoreReview {
    incoming: BackupMetadata,
    kinds: Vec<ReviewKind>,
    summary: ReviewSummary,
}

impl RestoreReview {
    pub fn summary(&self) -> ReviewSummary {
        self.summary
    }
    pub fn rows(&self) -> impl Iterator<Item = ReviewRow<'_>> {
        self.incoming
            .profiles
            .iter()
            .zip(&self.kinds)
            .map(|(profile, kind)| ReviewRow {
                profile,
                kind: *kind,
            })
    }
    pub fn preferences(&self) -> Option<BackupPreferences> {
        self.incoming.preferences
    }
}

pub fn preview_restore(
    archive: &[u8],
    password: &[u8],
    current: &BackupMetadata,
) -> Result<RestoreReview, BackupError> {
    current.validate()?;
    let incoming = open(archive, password)?;
    let current_by_id: HashMap<_, _> = current
        .profiles
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    let incoming_ids: HashSet<_> = incoming.profiles.iter().map(|p| p.id.as_str()).collect();
    let mut summary = ReviewSummary {
        incoming: incoming.profiles.len(),
        new: 0,
        identical: 0,
        conflicts: 0,
        existing_not_in_backup: current
            .profiles
            .iter()
            .filter(|p| !incoming_ids.contains(p.id.as_str()))
            .count(),
        preferences_differ: incoming
            .preferences
            .is_some_and(|prefs| current.preferences != Some(prefs)),
    };
    let kinds = incoming
        .profiles
        .iter()
        .map(|profile| match current_by_id.get(profile.id.as_str()) {
            None => {
                summary.new += 1;
                ReviewKind::New
            }
            Some(existing) if *existing == profile => {
                summary.identical += 1;
                ReviewKind::Identical
            }
            Some(_) => {
                summary.conflicts += 1;
                ReviewKind::Conflict
            }
        })
        .collect();
    Ok(RestoreReview {
        incoming,
        kinds,
        summary,
    })
}

/// Write ciphertext only to a same-directory private temporary file, sync and
/// persist without overwriting any existing destination. No plaintext file.
pub fn write_archive(
    destination: &Path,
    document: &BackupMetadata,
    password: &[u8],
) -> Result<(), BackupError> {
    let archive = seal(document, password)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| BackupError::Storage)?;
    temporary
        .write_all(&archive)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|_| BackupError::Storage)?;
    temporary.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            BackupError::DestinationExists
        } else {
            BackupError::Storage
        }
    })?;
    #[cfg(unix)]
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| BackupError::Storage)?;
    Ok(())
}

pub fn read_archive(source: &Path) -> Result<Vec<u8>, BackupError> {
    let metadata = fs::symlink_metadata(source).map_err(|_| BackupError::Storage)?;
    if !metadata.is_file() {
        return Err(BackupError::Storage);
    }
    if metadata.len() > MAX_ARCHIVE_BYTES as u64 {
        return Err(BackupError::LimitExceeded);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file: File = options.open(source).map_err(|_| BackupError::Storage)?;
    if !file.metadata().map_err(|_| BackupError::Storage)?.is_file() {
        return Err(BackupError::Storage);
    }
    let mut archive = Vec::new();
    file.take(MAX_ARCHIVE_BYTES as u64 + 1)
        .read_to_end(&mut archive)
        .map_err(|_| BackupError::Storage)?;
    if archive.len() > MAX_ARCHIVE_BYTES {
        return Err(BackupError::LimitExceeded);
    }
    Ok(archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_unknown_fields_and_positional_schema_fail_closed() {
        let password = b"synthetic fixture passphrase";
        for raw in [
            br#"{"schema_version":1,"profiles":[],"preferences":null,"credentials":[]}"#.as_slice(),
            br#"[1,[],null]"#,
        ] {
            let mut salt = [0; SALT_BYTES];
            let mut nonce = [0; NONCE_BYTES];
            let rng = SystemRandom::new();
            rng.fill(&mut salt).unwrap();
            rng.fill(&mut nonce).unwrap();
            let key = derive_key(password, &salt).unwrap();
            let mut payload = Zeroizing::new(raw.to_vec());
            let mut archive = header(&salt, &nonce, payload.len() + TAG_BYTES);
            key.seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(&archive),
                &mut *payload,
            )
            .unwrap();
            archive.extend_from_slice(&payload);
            assert_eq!(
                open(&archive, password).unwrap_err(),
                BackupError::InvalidMetadata
            );
        }
    }
}

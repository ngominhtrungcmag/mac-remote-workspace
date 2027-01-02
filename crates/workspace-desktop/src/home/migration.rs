//! FR-014 / UJ-05: safe desktop adapter for the unified core migration preview.
//! Preview and cancel are read-only; selected additions use an exact inventory
//! snapshot checked in the existing immediate SQLite transaction.
use super::{ConnectionOptions, Environment, Host, Profile, Protocol, store};
use std::{collections::HashSet, fs, io::Read, path::Path};
use workspace_core::importers::preview::{
    self, MetadataProfile, Preview, PreviewRow, ProfileIdentity, SourceFormat,
};

pub(super) const MAX_SOURCE_BYTES: usize = preview::MAX_SOURCE_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Disposition {
    Addable,
    Duplicate,
    Blocked(&'static str),
}

#[derive(Clone)]
pub(super) struct ReviewedRow {
    pub(super) source: PreviewRow,
    pub(super) disposition: Disposition,
    profile: Option<Profile>,
    options: Option<ConnectionOptions>,
}

pub(super) struct Review {
    pub(super) source: SourceFormat,
    pub(super) findings: Vec<preview::Finding>,
    pub(super) rows: Vec<ReviewedRow>,
    expected: Vec<Host>,
}

fn core_protocol(protocol: Protocol) -> preview::Protocol {
    match protocol {
        Protocol::Ssh => preview::Protocol::Ssh,
        Protocol::Rdp => preview::Protocol::Rdp,
    }
}
fn metadata_protocol(protocol: preview::Protocol) -> Protocol {
    match protocol {
        preview::Protocol::Ssh => Protocol::Ssh,
        preview::Protocol::Rdp => Protocol::Rdp,
    }
}

fn endpoint_collision(host: &Host, profile: &Profile) -> bool {
    host.profile.protocol == profile.protocol
        && host.profile.address == profile.address
        && host.profile.port == profile.port
}

/// The current inventory has no durable account/domain field. Do not invent
/// an account, silently discard key references, or pretend the source's
/// environment is known. Explicit ProxyJump metadata is retained verbatim;
/// trust decisions are not transferred.
fn prepare(
    profile: &MetadataProfile,
) -> Result<(Profile, ConnectionOptions, ProfileIdentity), &'static str> {
    if profile.account.is_some() || profile.domain.is_some() {
        return Err(
            "This row has an account or domain. Account-aware migration support is required; no data will be dropped.",
        );
    }
    if profile.key_reference.is_some() {
        return Err(
            "This row has a key-file reference. Review and relink the key manually before adding this profile.",
        );
    }
    // Existing folder metadata is flat. Preserve its entire path as one
    // unambiguous folder label; never split commas/slashes into extra groups.
    if profile
        .groups
        .iter()
        .any(|group| group.trim() != group || group.contains([',', '/', '\\']))
    {
        return Err("This folder path cannot be represented without losing group information.");
    }
    let tags = if profile.groups.is_empty() {
        String::new()
    } else {
        format!("folder:{}", profile.groups.join(" / "))
    };
    let identity = profile
        .identity()
        .map_err(|_| "The endpoint or route is invalid.")?;
    let mut value = Profile {
        name: profile.name.clone(),
        address: profile.address.clone(),
        port: profile.port,
        protocol: metadata_protocol(profile.protocol),
        environment: Environment::Development,
        tags,
    };
    value.validate()?;
    let options = ConnectionOptions {
        proxy_jump: profile.proxy_jump.clone(),
        ..Default::default()
    };
    Ok((value, options, identity))
}

impl Review {
    fn new(preview: Preview, expected: Vec<Host>) -> Self {
        let mut existing = HashSet::new();
        let mut ambiguous = Vec::new();
        for host in &expected {
            match ProfileIdentity::new(
                core_protocol(host.profile.protocol),
                &host.profile.address,
                host.profile.port,
                None,
                None,
                host.options.proxy_jump.as_deref(),
            ) {
                Ok(id) => {
                    existing.insert(id);
                }
                Err(_) => ambiguous.push(host),
            }
        }
        let mut introduced = HashSet::new();
        let rows = preview
            .rows
            .into_iter()
            .map(|source| {
                if !source.selectable() {
                    return ReviewedRow {
                        source,
                        disposition: Disposition::Blocked(
                            "Review the blocked or invalid source settings.",
                        ),
                        profile: None,
                        options: None,
                    };
                }
                let Some(profile) = source.profile.as_ref() else {
                    return ReviewedRow {
                        source,
                        disposition: Disposition::Blocked("The row has no valid endpoint."),
                        profile: None,
                        options: None,
                    };
                };
                match prepare(profile) {
                    Ok((value, options, id)) => {
                        let duplicate = existing.contains(&id)
                            || ambiguous
                                .iter()
                                .any(|host| endpoint_collision(host, &value))
                            || !introduced.insert(id);
                        ReviewedRow {
                            source,
                            disposition: if duplicate {
                                Disposition::Duplicate
                            } else {
                                Disposition::Addable
                            },
                            profile: Some(value),
                            options: Some(options),
                        }
                    }
                    Err(reason) => ReviewedRow {
                        source,
                        disposition: Disposition::Blocked(reason),
                        profile: None,
                        options: None,
                    },
                }
            })
            .collect();
        Self {
            source: preview.source,
            findings: preview.findings,
            rows,
            expected,
        }
    }

    pub(super) fn default_selection(&self) -> Vec<bool> {
        self.rows
            .iter()
            .map(|row| row.disposition == Disposition::Addable)
            .collect()
    }

    pub(super) fn apply(
        &self,
        path: &Path,
        selected: &[bool],
        environment: Environment,
    ) -> Result<(Vec<Host>, store::ImportResult), &'static str> {
        if selected.len() != self.rows.len() {
            return Err("The selection is no longer valid. Preview the import again.");
        }
        let mut ids: HashSet<String> = self.expected.iter().map(|host| host.id.clone()).collect();
        let mut rows = Vec::new();
        for (row, selected) in self.rows.iter().zip(selected) {
            if !selected {
                continue;
            }
            if row.disposition != Disposition::Addable {
                return Err("A selected row is blocked or duplicated.");
            }
            let mut profile = row
                .profile
                .clone()
                .ok_or("The selected row has no valid profile.")?;
            let options = row
                .options
                .clone()
                .ok_or("The selected row has no validated options.")?;
            profile.environment = environment;
            // Identity rather than display label seeds the ID; collision is
            // treated as an error, never an overwrite.
            let identity = row
                .source
                .profile
                .as_ref()
                .ok_or("The source profile is unavailable.")?
                .identity()
                .map_err(|_| "The source route is invalid.")?;
            // Account-less source routes can still differ by the exact jump
            // user. Hash the typed canonical identity before the legacy UUID
            // formatter normalizes its display-name seed to lowercase.
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            identity.hash(&mut hash);
            let id = super::deterministic_ssh_import_id(
                &format!("migration-{:016x}", hash.finish()),
                &profile.address,
                profile.port,
            );
            if !ids.insert(id.clone()) {
                return Err(
                    "A host identifier collides with the preview inventory. No hosts were imported.",
                );
            }
            rows.push(store::ImportRow {
                id,
                profile,
                favorite: false,
                expected: None,
                options: Some(options),
            });
        }
        if rows.is_empty() {
            return Err("Select at least one eligible host to import.");
        }
        store::import_batch_from_snapshot(path, rows, &self.expected)
    }
}

fn read_explicit_file(path: &Path) -> Result<Vec<u8>, String> {
    let initial =
        fs::symlink_metadata(path).map_err(|_| "Couldn’t open the selected export.".to_owned())?;
    if !initial.file_type().is_file() || initial.len() > MAX_SOURCE_BYTES as u64 {
        return Err("Choose a regular export file under 1 MiB (not a link).".into());
    }
    let file = fs::File::open(path).map_err(|_| "Couldn’t open the selected export.".to_owned())?;
    let opened = file
        .metadata()
        .map_err(|_| "Couldn’t inspect the selected export.".to_owned())?;
    if !opened.is_file() || opened.len() > MAX_SOURCE_BYTES as u64 {
        return Err("Choose a regular export file under 1 MiB.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if initial.dev() != opened.dev() || initial.ino() != opened.ino() {
            return Err("The selected export changed before it could be read.".into());
        }
    }
    let mut input = Vec::new();
    file.take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut input)
        .map_err(|_| "Couldn’t read the selected export.".to_owned())?;
    if input.len() > MAX_SOURCE_BYTES {
        return Err("The export is larger than 1 MiB.".into());
    }
    Ok(input)
}

pub(super) fn review(path: &Path, inventory: &Path) -> Result<Review, String> {
    let bytes = read_explicit_file(path)?;
    let preview = preview::preview(&bytes).map_err(|error| error.to_string())?;
    let expected = store::read_snapshot(inventory).map_err(str::to_owned)?;
    Ok(Review::new(preview, expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(body: &str) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("explicit-export");
        fs::write(&source, body).unwrap();
        let inventory = root.path().join("private").join("inventory.sqlite3");
        // Preview must not initialize a database; normal application load
        // initializes it before showing the import menu.
        store::load(&inventory).unwrap();
        (root, source, inventory)
    }

    #[test]
    fn preview_selection_is_read_only_blocks_unrepresentable_fields_and_reimports_without_duplicates()
     {
        let (_root, source, inventory) = fixture(
            "Host plain\n HostName host.example\nHost route\n HostName route.example\n ProxyJump ops@jump.example:2201\nHost account\n HostName account.example\n User deploy\nHost key\n HostName key.example\n IdentityFile /synthetic/nonexistent\nHost alias\n HostName host.example\n",
        );
        let before = store::read_snapshot(&inventory).unwrap();
        let preview = review(&source, &inventory).unwrap();
        assert_eq!(
            preview.default_selection(),
            [true, true, false, false, false]
        );
        assert!(matches!(
            preview.rows[2].disposition,
            Disposition::Blocked(_)
        ));
        assert!(matches!(
            preview.rows[3].disposition,
            Disposition::Blocked(_)
        ));
        assert_eq!(preview.rows[4].disposition, Disposition::Duplicate);
        // Closing without apply leaves inventory unchanged.
        drop(preview);
        assert_eq!(store::read_snapshot(&inventory).unwrap(), before);
        let preview = review(&source, &inventory).unwrap();
        assert!(
            preview
                .apply(
                    &inventory,
                    &[true, true, true, false, false],
                    Environment::Staging
                )
                .is_err()
        );
        assert_eq!(store::read_snapshot(&inventory).unwrap(), before);
        let (hosts, summary) = preview
            .apply(
                &inventory,
                &preview.default_selection(),
                Environment::Staging,
            )
            .unwrap();
        assert_eq!(summary.added, 2);
        assert_eq!(hosts.len(), 2);
        assert!(
            hosts
                .iter()
                .all(|host| host.profile.environment == Environment::Staging
                    && host.options.identity_path.is_none())
        );
        assert_eq!(
            hosts
                .iter()
                .find(|h| h.profile.address == "route.example")
                .unwrap()
                .options
                .proxy_jump
                .as_deref(),
            Some("ops@jump.example:2201")
        );
        let repeated = review(&source, &inventory).unwrap();
        assert!(
            repeated
                .default_selection()
                .iter()
                .all(|selected| !*selected)
        );
    }

    #[test]
    fn concurrent_inventory_change_rejects_entire_batch_even_for_different_ids() {
        let (_root, source, inventory) =
            fixture("Host first\n HostName first.example\nHost second\n HostName second.example\n");
        let preview = review(&source, &inventory).unwrap();
        let profile = Profile {
            name: "Another window".into(),
            address: "first.example".into(),
            port: 22,
            protocol: Protocol::Ssh,
            environment: Environment::Production,
            tags: String::new(),
        };
        store::write(&inventory, store::Change::Insert(profile)).unwrap();
        let changed = store::read_snapshot(&inventory).unwrap();
        assert!(
            preview
                .apply(&inventory, &[true, true], Environment::Development)
                .is_err()
        );
        assert_eq!(store::read_snapshot(&inventory).unwrap(), changed);
        assert_eq!(changed.len(), 1);
        let fresh = review(&source, &inventory).unwrap();
        assert_eq!(fresh.default_selection(), [false, true]);
    }

    #[test]
    fn nested_group_path_and_rdp_are_preserved_without_silent_account_mapping() {
        let (_root, source, inventory) = fixture(
            r#"<Connections><Node Type="Container" Name="Operations"><Node Type="Container" Name="Windows"><Node Type="Connection" Name="Server" Hostname="2001:db8::1" Port="3390" Protocol="RDP"/><Node Type="Connection" Name="Domain" Hostname="domain.example" Protocol="RDP" Username="ops" Domain="EXAMPLE"/></Node></Node></Connections>"#,
        );
        let preview = review(&source, &inventory).unwrap();
        assert_eq!(preview.default_selection(), [true, false]);
        let (hosts, summary) = preview
            .apply(&inventory, &[true, false], Environment::Production)
            .unwrap();
        assert_eq!(summary.added, 1);
        let host = &hosts[0];
        assert_eq!(host.profile.protocol, Protocol::Rdp);
        assert_eq!(host.profile.address, "2001:db8::1");
        assert_eq!(host.profile.port, 3390);
        assert_eq!(host.profile.tags, "folder:Operations / Windows");
        assert_eq!(host.profile.environment, Environment::Production);
    }

    #[test]
    fn explicit_file_is_bounded_and_preview_never_creates_missing_inventory() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("export");
        let inventory = root.path().join("does-not-exist.sqlite");
        fs::write(&source, "Host valid\n HostName valid.example\n").unwrap();
        assert_eq!(
            review(&source, &inventory).unwrap().default_selection(),
            [true]
        );
        assert!(!inventory.exists());
        fs::write(&source, vec![b'x'; MAX_SOURCE_BYTES + 1]).unwrap();
        assert!(review(&source, &inventory).is_err());
        #[cfg(unix)]
        {
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&source, &link).unwrap();
            assert!(review(&link, &inventory).is_err());
        }
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    #[test]
    fn large_review_preserves_selection_and_distinct_case_sensitive_jump_users() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("explicit-export");
        let inventory = root.path().join("private").join("inventory.sqlite3");
        store::load(&inventory).unwrap();
        let mut input = String::new();
        for i in 0..140 {
            input.push_str(&format!("Host item{i}\n HostName host{i}.example\n"));
        }
        input.push_str("Host route-a\n HostName routed.example\n ProxyJump Ops@jump.example\nHost route-b\n HostName routed.example\n ProxyJump ops@jump.example\n");
        fs::write(&source, input).unwrap();
        let preview = review(&source, &inventory).unwrap();
        assert_eq!(preview.rows.len(), 142);
        assert!(preview.default_selection().iter().all(|value| *value));
        let mut selected = (0..140).map(|index| index % 2 == 0).collect::<Vec<_>>();
        selected.extend([true, true]);
        let (hosts, result) = preview
            .apply(&inventory, &selected, Environment::Staging)
            .unwrap();
        assert_eq!((hosts.len(), result.added), (72, 72));
        let repeat = review(&source, &inventory).unwrap();
        assert_eq!(
            repeat
                .default_selection()
                .iter()
                .filter(|value| **value)
                .count(),
            70
        );
        assert_eq!(
            hosts
                .iter()
                .filter(|host| host.profile.address == "routed.example")
                .count(),
            2
        );
    }
}

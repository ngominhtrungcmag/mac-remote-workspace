// Compile the actual inventory store without mounting GPUI or using its data path.
// These stand-ins provide only the two enum contracts used by the store.
macro_rules! inventory_enum {
    ($name:ident { $($variant:ident => $label:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        enum $name { $($variant),+ }
        impl $name {
            fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }
            fn parse(value: &str) -> Option<Self> {
                match value { $($label => Some(Self::$variant)),+, _ => None }
            }
        }
    };
}

inventory_enum!(Environment {
    Development => "Development",
    Staging => "Staging",
    Production => "Production",
});
inventory_enum!(Protocol { Ssh => "SSH", Rdp => "RDP" });

// The source inclusion intentionally does not exercise unrelated production callers.
#[allow(dead_code)]
#[path = "../src/home/store.rs"]
mod store;

#[test]
fn ssh_config_import_failure_rolls_back_the_entire_batch() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/inventory.sqlite3");
    assert!(store::load(&path).unwrap().is_empty());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER qa_fail_second BEFORE INSERT ON hosts
         WHEN NEW.name = 'second' BEGIN SELECT RAISE(ABORT, 'qa failure'); END;",
    )
    .unwrap();
    drop(db);

    let entries = workspace_core::ssh_config::parse_config(
        "Host first\n HostName first.example.test\nHost second\n HostName second.example.test\n",
    )
    .unwrap();
    let rows: Vec<_> = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| store::ImportRow {
            options: None,
            id: format!("00000000-0000-4000-8000-{index:012}"),
            profile: store::Profile {
                name: entry.host,
                address: entry.hostname,
                port: entry.port,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            },
            favorite: false,
            expected: None,
        })
        .collect();
    assert!(store::import_batch(&path, rows.clone(), store::ConflictPolicy::Skip).is_err());
    assert!(store::load(&path).unwrap().is_empty());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER qa_fail_second")
        .unwrap();
    let (hosts, result) = store::import_batch(&path, rows, store::ConflictPolicy::Skip).unwrap();
    assert_eq!(result.added, 2);
    assert_eq!(hosts.len(), 2);
}

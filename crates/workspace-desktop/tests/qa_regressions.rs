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
#[ignore = "BUG-1: SSH config import commits earlier rows when a later insert fails"]
fn ssh_config_import_failure_should_leave_inventory_unchanged() {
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
    // Mirrors home::Screen::import_selected_ssh_config, targeting the real store.
    let result = entries.into_iter().try_for_each(|entry| {
        store::write(
            &path,
            store::Change::Insert(store::Profile {
                name: entry.host,
                address: entry.hostname,
                port: entry.port,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            }),
        )
        .map(|_| ())
    });
    assert!(result.is_err(), "the trigger must fail the second insert");
    let names: Vec<_> = store::load(&path)
        .unwrap()
        .into_iter()
        .map(|host| host.profile.name)
        .collect();
    assert!(names.is_empty(), "failed import persisted rows: {names:?}");
}

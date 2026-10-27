import sqlite3
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCHEMA = (ROOT / "specs" / "schema.sql").read_text()


class SchemaBaselineTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.executescript(SCHEMA)

    def tearDown(self):
        self.db.close()

    def add_inventory(self, workspace_id="w1", group_id="g1"):
        self.db.execute(
            "INSERT INTO workspaces(id, name) VALUES (?, ?)",
            (workspace_id, "Workspace"),
        )
        self.db.execute(
            "INSERT INTO host_groups(id, workspace_id, name) VALUES (?, ?, ?)",
            (group_id, workspace_id, "Group"),
        )
        self.db.execute(
            "INSERT INTO hosts(id, workspace_id, group_id, display_name, address, environment) "
            "VALUES ('h1', ?, ?, 'Host', 'host.example.test', 'development')",
            (workspace_id, group_id),
        )

    def test_schema_version_and_foreign_keys(self):
        self.assertEqual(self.db.execute("PRAGMA foreign_keys").fetchone()[0], 1)
        self.assertEqual(self.db.execute("PRAGMA user_version").fetchone()[0], 2)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO workspaces(id, name) VALUES (NULL, 'No id')")

    def test_group_delete_detaches_hosts_and_cross_workspace_groups_are_rejected(self):
        self.add_inventory()
        self.db.execute("INSERT INTO workspaces(id, name) VALUES ('w2', 'Other')")
        self.db.execute(
            "INSERT INTO host_groups(id, workspace_id, name) VALUES ('g2', 'w2', 'Other')"
        )
        self.db.commit()

        with self.assertRaises(sqlite3.IntegrityError):
            with self.db:
                self.db.execute(
                    "INSERT INTO hosts(id, workspace_id, group_id, display_name, address, environment) "
                    "VALUES ('h2', 'w1', 'g2', 'Bad host', 'bad.example.test', 'development')"
                )
        self.db.rollback()

        self.db.execute("DELETE FROM host_groups WHERE id = 'g1'")
        host = self.db.execute("SELECT workspace_id, group_id FROM hosts WHERE id = 'h1'").fetchone()
        self.assertEqual(host, ("w1", None))

    def test_port_and_secret_storage_constraints(self):
        self.add_inventory()
        columns = {
            row[1] for row in self.db.execute("PRAGMA table_info(credential_refs)").fetchall()
        }
        self.assertNotIn("secret", columns)
        self.assertNotIn("value", columns)
        self.assertNotIn("password", columns)

        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(
                "INSERT INTO connection_profiles(id, host_id, protocol, port, username, auth_method) "
                "VALUES ('p0', 'h1', 'ssh', 0, 'dev', 'ssh_agent')"
            )
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(
                "INSERT INTO connection_profiles(id, host_id, protocol, port, username, auth_method, options_json) "
                "VALUES ('p-json', 'h1', 'ssh', 22, 'dev', 'ssh_agent', 'not json')"
            )

    def test_json_fields_are_valid_and_workspace_delete_cascades_inventory(self):
        self.add_inventory()
        self.db.execute(
            "INSERT INTO layout_snapshots(id, workspace_id, name, layout_json) "
            "VALUES ('layout-1', 'w1', 'Default', '{\"version\":1,\"tabs\":[],\"activeTabId\":null}')"
        )
        self.db.execute(
            "INSERT INTO app_settings(key, json_value) VALUES ('theme', '\"dark\"')"
        )
        self.db.commit()

        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(
                "INSERT INTO layout_snapshots(id, workspace_id, name, layout_json) "
                "VALUES ('layout-bad', 'w1', 'Bad', 'not json')"
            )
        self.db.rollback()
        self.db.execute("DELETE FROM workspaces WHERE id = 'w1'")
        self.assertEqual(self.db.execute("SELECT count(*) FROM hosts").fetchone()[0], 0)
        self.assertEqual(self.db.execute("SELECT count(*) FROM host_groups").fetchone()[0], 0)
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM layout_snapshots").fetchone()[0], 0
        )

    def test_live_work_blocks_host_delete_and_credentials_survive_cleanup(self):
        self.add_inventory()
        self.db.execute(
            "INSERT INTO credential_refs(id, label, kind, keychain_item_id) "
            "VALUES ('c1', 'Deploy password', 'password', 'keychain-item-1')"
        )
        self.db.execute(
            "INSERT INTO connection_profiles(id, host_id, protocol, port, username, auth_method, credential_ref_id) "
            "VALUES ('p1', 'h1', 'ssh', 22, 'dev', 'password', 'c1')"
        )
        self.db.commit()
        with self.assertRaises(sqlite3.IntegrityError):
            with self.db:
                self.db.execute("DELETE FROM credential_refs WHERE id = 'c1'")
        self.db.rollback()
        self.db.execute(
            "INSERT INTO recent_sessions(id, connection_profile_id, status) "
            "VALUES ('s1', 'p1', 'connected')"
        )
        self.db.execute(
            "INSERT INTO transfer_jobs(id, connection_profile_id, direction, local_path, remote_path, "
            "conflict_policy, status) VALUES ('t1', 'p1', 'upload', '/tmp/file', '/srv/file', "
            "'skip', 'running')"
        )
        self.db.execute(
            "INSERT INTO audit_events(id, action, entity_type, entity_id, outcome) "
            "VALUES ('a1', 'host.delete', 'host', 'h1', 'success')"
        )
        self.db.commit()

        with self.assertRaises(sqlite3.IntegrityError):
            with self.db:
                self.db.execute("DELETE FROM hosts WHERE id = 'h1'")
        self.db.rollback()
        self.assertIsNotNone(
            self.db.execute("SELECT id FROM hosts WHERE id = 'h1'").fetchone()
        )

        self.db.execute(
            "UPDATE recent_sessions SET status = 'closed', ended_at = CURRENT_TIMESTAMP WHERE id = 's1'"
        )
        self.db.commit()
        with self.assertRaises(sqlite3.IntegrityError):
            with self.db:
                self.db.execute("DELETE FROM hosts WHERE id = 'h1'")
        self.db.rollback()

        self.db.execute(
            "UPDATE transfer_jobs SET status = 'cancelled', ended_at = CURRENT_TIMESTAMP WHERE id = 't1'"
        )
        self.db.commit()
        self.db.execute("DELETE FROM hosts WHERE id = 'h1'")
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM credential_refs WHERE id = 'c1'").fetchone()[0],
            1,
        )
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM audit_events WHERE id = 'a1'").fetchone()[0],
            1,
        )
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM recent_sessions WHERE id = 's1'").fetchone()[0],
            0,
        )
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM transfer_jobs WHERE id = 't1'").fetchone()[0],
            0,
        )


if __name__ == "__main__":
    unittest.main()

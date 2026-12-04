CREATE TABLE workspace_task_pins (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    host_id TEXT REFERENCES hosts(id) ON DELETE SET NULL,
    remote_directory TEXT
);

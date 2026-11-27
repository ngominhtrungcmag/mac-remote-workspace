-- US-014: disconnected placeholders only; never credentials or terminal contents.
CREATE TABLE IF NOT EXISTS restored_session_tabs (
  id TEXT NOT NULL PRIMARY KEY CHECK (length(trim(id)) > 0),
  workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  host_id TEXT NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  tab_order INTEGER NOT NULL CHECK (tab_order >= 0 AND tab_order < 8),
  updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  UNIQUE (host_id, tab_order)
);

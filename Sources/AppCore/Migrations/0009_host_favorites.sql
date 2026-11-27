ALTER TABLE hosts ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0 CHECK (is_favorite IN (0, 1));
CREATE INDEX IF NOT EXISTS idx_hosts_favorite ON hosts(is_favorite, display_name COLLATE NOCASE);

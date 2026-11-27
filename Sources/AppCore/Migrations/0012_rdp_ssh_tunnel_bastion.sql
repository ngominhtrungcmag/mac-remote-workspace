ALTER TABLE connection_profiles ADD COLUMN ssh_tunnel_host_id TEXT REFERENCES hosts(id) ON DELETE SET NULL;

//! Exercises the actual reviewed-plan queue against the existing disposable
//! OpenSSH loopback server. Never run with an arbitrary SSH agent or host.
use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};

struct Fixture {
    // Keep the generated directory alive through all queue cleanup.
    _directory: tempfile::TempDir,
    sandbox: PathBuf,
    local: PathBuf,
    remote: PathBuf,
    downloads: PathBuf,
    scope: plan::Scope,
    client: Arc<SftpClient>,
}

impl Fixture {
    fn new() -> Self {
        let socket = PathBuf::from(std::env::var_os("SSH_AUTH_SOCK").unwrap());
        assert_eq!(socket.file_name().unwrap(), "agent.sock");
        assert!(
            fs::symlink_metadata(&socket)
                .unwrap()
                .file_type()
                .is_socket()
        );
        let sandbox = socket.parent().unwrap().canonicalize().unwrap();
        assert!(
            sandbox
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        assert_eq!(
            fs::metadata(&sandbox).unwrap().permissions().mode() & 0o077,
            0
        );
        // The native fixture sets TMPDIR to its disposable root for this serial
        // test group. That also makes private-stage cleanup directly observable.
        assert_eq!(std::env::temp_dir().canonicalize().unwrap(), sandbox);
        let known_hosts = sandbox.join("known_hosts");
        assert!(
            fs::symlink_metadata(&known_hosts)
                .unwrap()
                .file_type()
                .is_file()
        );
        let port = std::env::var("MRW_RUST_TEST_SSH_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        assert!(port >= 1024);
        let endpoint = Endpoint::new("127.0.0.1", port).unwrap();
        let username = std::env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let client = Arc::new(SftpClient::new(endpoint.clone(), &username, known_hosts).unwrap());
        let directory = tempfile::tempdir_in(&sandbox).unwrap();
        let local = directory.path().join("local");
        let remote = directory.path().join("remote");
        let downloads = directory.path().join("downloads");
        fs::create_dir(&local).unwrap();
        fs::create_dir(&downloads).unwrap();
        client.mkdir(remote.to_str().unwrap()).unwrap();
        let scope = plan::Scope {
            generation: 1,
            host_id: Some("reviewed-upload-disposable-fixture".into()),
            endpoint,
            username,
            environment: "Development".into(),
            remote_directory: remote.to_str().unwrap().to_owned(),
        };
        Self {
            _directory: directory,
            sandbox,
            local,
            remote,
            downloads,
            scope,
            client,
        }
    }

    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.local.join(name);
        fs::write(&path, bytes).unwrap();
        // Match the explicit canonical local selection required by UploadPlan,
        // including macOS's /var or Unicode normalization behavior.
        path.canonicalize().unwrap()
    }

    fn confirm(&self, paths: Vec<PathBuf>) -> plan::ReviewedBatch {
        let entries = self.client.list(&self.scope.remote_directory).unwrap();
        let review = plan::UploadPlan::review(self.scope.clone(), paths, &entries).unwrap();
        let selection = review.default_selection();
        assert!(selection.iter().all(|selected| *selected));
        review.confirm(&self.scope, &selection).unwrap()
    }

    fn enqueue(
        &self,
        queue: &FixtureQueue,
        batch: plan::ReviewedBatch,
        client: Arc<SftpClient>,
        lease: Arc<AtomicBool>,
    ) -> Vec<u64> {
        let guard_client = client.clone();
        let scope = self.scope.clone();
        let ids = queue
            .0
            .enqueue_reviewed_uploads(client, batch, lease, move || {
                guard_client.matches_metadata_route(&scope.endpoint, &scope.username, None, None)
            })
            .unwrap();
        assert!(ids.iter().all(|id| queue.0.is_reviewed(*id)));
        ids
    }

    fn throttled_client(&self) -> Arc<SftpClient> {
        let mut client = self.client.independent(DEFAULT_TIMEOUT);
        client.bandwidth_limit_kbit = Some(512);
        Arc::new(client)
    }

    fn destination(&self, source: &Path) -> PathBuf {
        self.remote.join(source.file_name().unwrap())
    }

    fn wait_for_partial_remote_stage(&self, full_size: u64) {
        // Observe the *disposable server's* stage through its local filesystem.
        // The payload is throttled: this deterministically establishes that the
        // app passed its remote preflight and really started the SFTP put.
        wait_until(Duration::from_secs(30), || {
            fs::read_dir(&self.remote).unwrap().any(|entry| {
                let entry = entry.unwrap();
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mrw-upload-")
                    && entry
                        .metadata()
                        .is_ok_and(|meta| meta.len() > 0 && meta.len() < full_size)
            })
        });
    }

    fn assert_readback(&self, remote: &Path, expected: &[u8]) {
        let local = self.downloads.join(remote.file_name().unwrap());
        self.client
            .download(remote.to_str().unwrap(), &local, ConflictPolicy::Reject)
            .unwrap();
        let bytes = fs::read(local).unwrap();
        assert_eq!(bytes.len(), expected.len());
        assert_eq!(Sha256::digest(&bytes), Sha256::digest(expected));
    }

    fn assert_stages_clean(&self) {
        assert_no_staging(&self.remote);
        assert_no_staging(&self.local);
        assert_no_staging(&self.downloads);
        assert_no_staging(&self.sandbox);
        assert!(
            self.client
                .list(&self.scope.remote_directory)
                .unwrap()
                .iter()
                .all(|entry| !entry.name.starts_with(".mrw-"))
        );
    }

    fn remove_remote_files_and_directory(&self, paths: &[PathBuf]) {
        for path in paths {
            self.client.delete_file(path.to_str().unwrap()).unwrap();
        }
        assert!(
            self.client
                .list(&self.scope.remote_directory)
                .unwrap()
                .is_empty()
        );
        self.client
            .delete_directory(&self.scope.remote_directory)
            .unwrap();
        assert!(!self.remote.exists());
    }
}

struct FixtureQueue(TransferQueue);
impl FixtureQueue {
    fn new() -> Self {
        Self(TransferQueue::new())
    }

    fn finish(&self, ids: &[u64]) -> Vec<TransferSnapshot> {
        wait_until(Duration::from_secs(65), || {
            let rows = self.0.snapshot();
            rows.len() == ids.len()
                && rows.iter().all(|row| {
                    matches!(
                        row.status,
                        TransferStatus::Succeeded
                            | TransferStatus::Failed(_)
                            | TransferStatus::Cancelled
                    )
                })
        });
        let rows = self.0.snapshot();
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), ids);
        rows
    }
}
impl Drop for FixtureQueue {
    fn drop(&mut self) {
        // Even an assertion failure must not leave a worker on the temporary
        // server while its fixture directories are being removed.
        let _ = self.0.cancel_all_and_wait(Duration::from_secs(10));
    }
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "reviewed upload fixture timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_source_hash(path: &Path, original: &[u8]) {
    let after = fs::read(path).unwrap();
    assert_eq!(after.len(), original.len());
    assert_eq!(Sha256::digest(after), Sha256::digest(original));
}

#[test]
#[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
fn unicode_empty_and_binary_reviewed_uploads_have_exact_download_hashes() {
    let fixture = Fixture::new();
    let binary: Vec<u8> = (0..262_144).map(|i| (i % 256) as u8).collect();
    let unicode = fixture.source("Báo cáo  ü dữ liệu.bin", &binary);
    let empty = fixture.source("empty.txt", &[]);
    let paths = vec![unicode.clone(), empty.clone()];
    let expected = [binary.as_slice(), &[]];
    let batch = fixture.confirm(paths.clone());
    let queue = FixtureQueue::new();
    let ids = fixture.enqueue(&queue, batch, fixture.client.clone(), Arc::default());
    let rows = queue.finish(&ids);

    let listing = fixture
        .client
        .list_detailed(&fixture.scope.remote_directory)
        .unwrap();
    assert_eq!(listing.len(), paths.len());
    let mut destinations = Vec::new();
    for ((path, bytes), row) in paths.iter().zip(expected).zip(&rows) {
        let remote = fixture.destination(path);
        let size = bytes.len() as u64;
        assert_eq!(row.status, TransferStatus::Succeeded);
        assert_eq!(row.source, path.to_str().unwrap());
        assert_eq!(row.destination, remote.to_str().unwrap());
        assert_eq!(row.total_bytes, Some(size));
        assert_eq!(row.bytes_transferred, Some(size));
        assert!(listing.iter().any(|listed| {
            listed.entry.path == row.destination
                && listed.entry.kind == EntryKind::File
                && listed.entry.size == size
        }));
        fixture.assert_readback(&remote, bytes);
        assert_source_hash(path, bytes);
        destinations.push(remote);
    }

    let progress = plan::Progress::from_snapshots(&rows);
    assert_eq!(progress.files, 2);
    assert_eq!(progress.succeeded, 2);
    assert_eq!(progress.known_bytes, Some(binary.len() as u64));
    assert_eq!(progress.total_bytes, Some(binary.len() as u64));
    assert_eq!(progress.percent(), Some(100));
    fixture.assert_stages_clean();
    fixture.remove_remote_files_and_directory(&destinations);
}

#[test]
#[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
fn collisions_after_review_and_remote_staging_preserve_other_writer_bytes() {
    let fixture = Fixture::new();
    let early_payload = b"reviewed first payload";
    let late_payload = vec![0x8f; 1024 * 1024];
    let early = fixture.source("early.bin", early_payload);
    let late = fixture.source("late.bin", &late_payload);
    let early_destination = fixture.destination(&early);
    let late_destination = fixture.destination(&late);
    let batch = fixture.confirm(vec![early.clone(), late.clone()]);

    // A writer appears after the listing and confirmation but before queueing.
    let early_competitor = b"other writer before upload";
    let competitor = fixture.source("competitor.bin", early_competitor);
    fixture
        .client
        .upload(
            &competitor,
            early_destination.to_str().unwrap(),
            ConflictPolicy::Reject,
        )
        .unwrap();
    let queue = FixtureQueue::new();
    let ids = fixture.enqueue(&queue, batch, fixture.throttled_client(), Arc::default());

    // The second destination does not exist when remote preflight runs. Create
    // it only after observing a partially uploaded server stage. Exclusive
    // create below will fail if the app somehow published before this writer.
    fixture.wait_for_partial_remote_stage(late_payload.len() as u64);
    let late_competitor = b"other writer before publication";
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&late_destination)
        .unwrap()
        .write_all(late_competitor)
        .unwrap();

    let rows = queue.finish(&ids);
    assert_eq!(rows[0].status, TransferStatus::Failed(Error::Collision));
    // The no-clobber hard-link commit is rejected by OpenSSH; no replace
    // fallback is attempted and the published destination is not removed.
    assert_eq!(rows[1].status, TransferStatus::Failed(Error::Remote));
    assert!(rows.iter().all(|row| row.bytes_transferred.is_none()));
    fixture.assert_readback(&early_destination, early_competitor);
    fixture.assert_readback(&late_destination, late_competitor);
    assert_source_hash(&early, early_payload);
    assert_source_hash(&late, &late_payload);
    assert_source_hash(&competitor, early_competitor);
    fixture.assert_stages_clean();
    fixture.remove_remote_files_and_directory(&[early_destination, late_destination]);
}

#[test]
#[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
fn revoked_review_cancels_active_remote_stage_and_queued_file() {
    let fixture = Fixture::new();
    let payload = vec![0x37; 2 * 1024 * 1024];
    let active = fixture.source("active.bin", &payload);
    let queued_bytes = b"must not start";
    let pending = fixture.source("queued.txt", queued_bytes);
    let batch = fixture.confirm(vec![active.clone(), pending.clone()]);
    let queue = FixtureQueue::new();
    let lease = Arc::new(AtomicBool::new(false));
    let ids = fixture.enqueue(&queue, batch, fixture.throttled_client(), lease.clone());

    fixture.wait_for_partial_remote_stage(payload.len() as u64);
    let in_flight = queue.0.snapshot();
    assert_eq!(in_flight[0].status, TransferStatus::Running);
    assert_eq!(in_flight[1].status, TransferStatus::Queued);
    // Same lease that a Files host/folder/generation change revokes. Do not
    // call queue.cancel_all_and_wait until after asserting actual lease behavior.
    lease.store(true, Ordering::Release);
    let rows = queue.finish(&ids);
    assert!(
        rows.iter()
            .all(|row| row.status == TransferStatus::Cancelled)
    );
    assert!(rows.iter().all(|row| row.bytes_transferred.is_none()));
    assert!(!fixture.destination(&active).exists());
    assert!(!fixture.destination(&pending).exists());
    assert_source_hash(&active, &payload);
    assert_source_hash(&pending, queued_bytes);
    fixture.assert_stages_clean();
    fixture.remove_remote_files_and_directory(&[]);
}

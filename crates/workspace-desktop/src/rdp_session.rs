//! Private, bounded pipes to one isolated helper per remote desktop.
use gpui::{App, RenderImage, Task};
use smol::{
    Timer,
    channel::{self, Receiver, Sender},
    future,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Command, Stdio},
};
use std::{io, sync::Arc, time::Duration};
use workspace_core::rdp::{CertificateFingerprint, Endpoint};
use zeroize::{Zeroize, Zeroizing};

pub(super) const PRINT_OPTION: u8 = 64;
const PRINT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Credentials {
    pub width: u16,
    pub height: u16,
    pub domain: String,
    pub username: String,
    pub password: String,
}

impl Drop for Credentials {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

pub(super) enum Input {
    DisplayMode { fit: bool, retina: bool },
    Gateway(Credentials),
    Approve(Credentials),
    Mouse { flags: u16, x: u16, y: u16 },
    Key { flags: u16, code: u16 },
    Unicode { flags: u16, unit: u16 },
    Resize { width: u16, height: u16 },
    Dual { width: u16, height: u16 },
    Publish(Zeroizing<String>),
    Fetch,
    ReleasePrint,
    PublishImage(Zeroizing<Vec<u8>>),
    FetchImage,
    WatchClipboard(u32),
    SuspendClipboard,
}

pub(super) enum Event {
    GatewayTrust {
        hash: String,
        known: bool,
    },
    Trust {
        mode: (bool, bool),
        hash: String,
        known: bool,
        resolution: Option<(u16, u16)>,
    },
    Connected,
    ResizeSupported,
    DualSupported,
    Clipboard(Zeroizing<String>),
    Print(Zeroizing<Vec<u8>>),
    ClipboardImage(Zeroizing<Vec<u8>>),
    ClipboardChanged(u32),
    Frame(Arc<RenderImage>),
    Error(&'static str),
    Disconnected,
}

pub(super) enum Share {
    Folder(std::path::PathBuf),
    Files(FileShare),
}

// Drop the permissions guard before removing the temporary directory.
pub(super) struct FileShare {
    names: Vec<String>,
    _snapshot: workspace_core::rdp::snapshot::Snapshot,
    home: tempfile::TempDir,
}

fn new_private_home() -> io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
}

impl FileShare {
    pub fn prepare(files: workspace_core::rdp::snapshot::Selection) -> io::Result<Self> {
        let names = files.names().map(str::to_owned).collect();
        let home = new_private_home()?;
        let snapshot = files.prepare(home.path())?;
        Ok(Self {
            names,
            _snapshot: snapshot,
            home,
        })
    }

    pub(super) fn names(&self) -> &[String] {
        &self.names
    }
}

pub(super) struct Session {
    pub events: Receiver<Event>,
    inputs: Sender<Input>,
    // Cancelling the task drops the only child handle (kill + reap on drop).
    _task: Task<()>,
}

impl Session {
    pub fn start(
        host: String,
        port: u16,
        options: u8,
        gateway: Option<(String, u16)>,
        share: Option<Share>,
        cx: &mut App,
    ) -> Self {
        let (tx, events) = channel::bounded(2);
        let (inputs, rx) = channel::bounded(128);
        let task = cx.background_executor().spawn(async move {
            let result = run(&host, port, options, gateway, share, &tx, rx).await;
            let _ = tx
                .send(result.map_or_else(Event::Error, |()| Event::Disconnected))
                .await;
        });
        Self {
            events,
            inputs,
            _task: task,
        }
    }
    pub fn send(&self, input: Input) -> bool {
        self.inputs.try_send(input).is_ok()
    }
}

type Result<T> = std::result::Result<T, &'static str>;
pub(super) const MICROPHONE: u8 = 32;
const MIC_UNAVAILABLE: &str = "Microphone unavailable. Check Microphone in System Settings → Privacy & Security, or retry without sharing.";
const BROKEN: &str = "The RDP helper stopped responding.";
pub(super) const LOST: &str = "The network connection was interrupted.";
pub(super) const OFFLINE: &str = "Could not connect. Check the PC address, port and NLA support.";
pub(super) const TIMEOUT: &str = "The RDP connection timed out.";
const INVALID: &str = "Invalid RDP session data.";
const MISMATCH: &str =
    "The PC certificate changed. Connection blocked. Verify the change with your administrator.";

async fn timed<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    future::or(f, async {
        Timer::after(Duration::from_secs(30)).await;
        Err(TIMEOUT)
    })
    .await
}

async fn read<const N: usize>(r: &mut (impl AsyncRead + Unpin)) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes).await.map_err(|_| BROKEN)?;
    Ok(bytes)
}

async fn tag(r: &mut (impl AsyncRead + Unpin)) -> Result<u8> {
    let [kind] = read(r).await?;
    if kind != b'E' {
        return Ok(kind);
    }
    let [code] = read(r).await?;
    Err(match code {
        1 => OFFLINE,
        6 => LOST,
        7 => MIC_UNAVAILABLE,
        8 => "This RDP helper lacks the macOS microphone backend. Retry without sharing.",
        2 => "Windows sign-in failed. Check your account, domain and password.",
        3 => "The RDP certificate could not be verified.",
        5 => "Unsupported display size or graphics format.",
        _ => "RDP negotiation failed.",
    })
}

fn field(bytes: &mut Vec<u8>, value: &str, min: usize, max: usize) -> Result<()> {
    if !(min..=max).contains(&value.len()) || value.contains('\0') {
        return Err(INVALID);
    }
    bytes.extend_from_slice(&(value.len() as u16).to_le_bytes());
    bytes.extend_from_slice(value.as_bytes());
    Ok(())
}

fn approval(input: Input) -> Result<Zeroizing<Vec<u8>>> {
    let Input::Approve(c) = input else {
        return Err(INVALID);
    };
    if !valid_size(c.width, c.height) {
        return Err(INVALID);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(1291));
    bytes.push(b'A');
    bytes.extend_from_slice(&c.width.to_le_bytes());
    bytes.extend_from_slice(&c.height.to_le_bytes());
    field(&mut bytes, &c.domain, 0, 128)?;
    field(&mut bytes, &c.username, 1, 128)?;
    field(&mut bytes, &c.password, 1, 1024)?;
    Ok(bytes)
}

// The trust store contains only hashes. Never replace an existing pin, including
// when two windows concurrently approve different first-use certificates.
fn check_pin(path: &std::path::Path, fingerprint: &[u8; 32], save: bool) -> Result<bool> {
    use std::io::{Read, Write};
    const STORE: &str = "Could not verify the saved PC certificate.";
    if save {
        let parent = path.parent().ok_or(STORE)?;
        std::fs::create_dir_all(parent).map_err(|_| STORE)?;
        let mut pending = tempfile::NamedTempFile::new_in(parent).map_err(|_| STORE)?;
        pending.write_all(fingerprint).map_err(|_| STORE)?;
        pending.as_file().sync_all().map_err(|_| STORE)?;
        match pending.persist_noclobber(path) {
            Ok(_) => return Ok(true),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(STORE),
        }
    }
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => {
            let file = std::fs::File::open(path).map_err(|_| STORE)?;
            let mut stored = Vec::new();
            file.take(33).read_to_end(&mut stored).map_err(|_| STORE)?;
            if stored.as_slice() != fingerprint {
                return Err(MISMATCH);
            }
            Ok(true)
        }
        Ok(_) => Err(STORE),
        Err(e) if !save && e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(STORE),
    }
}

pub(super) const SIZES: [(u16, u16); 4] = [(1280, 800), (1600, 900), (1920, 1080), (2560, 1440)];

fn valid_size(width: u16, height: u16) -> bool {
    SIZES.contains(&(width, height))
}

fn display_mode(pin: &std::path::Path) -> (bool, bool) {
    use std::io::Read;
    let path = pin.with_extension("scale");
    let mut data = [0; 2];
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 2)
        && std::fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut data))
            .is_ok()
        && let [1, flags @ 0..=3] = data
    {
        return (flags & 1 != 0, flags & 2 != 0);
    }
    (false, false)
}

fn save_mode(pin: &std::path::Path, fit: bool, retina: bool) -> io::Result<()> {
    use std::io::Write;
    let mut tmp =
        tempfile::NamedTempFile::new_in(pin.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    tmp.write_all(&[1, u8::from(fit) | (u8::from(retina) << 1)])?;
    tmp.persist(pin.with_extension("scale"))?;
    Ok(())
}

// Keep display metadata separate from the immutable certificate pin. Only
// remember a requested mode after the server has accepted authentication.
fn last_size(pin: &std::path::Path) -> Option<(u16, u16)> {
    use std::io::Read;
    let path = pin.with_extension("display");
    let info = path.symlink_metadata().ok()?;
    if !info.is_file() || info.len() != 4 {
        return None;
    }
    let mut bytes = [0; 4];
    std::fs::File::open(path)
        .ok()?
        .read_exact(&mut bytes)
        .ok()?;
    let [a, b, c, d] = bytes;
    let size = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
    SIZES.contains(&size).then_some(size)
}

fn save_size(pin: &std::path::Path, size: (u16, u16)) -> io::Result<()> {
    use std::io::Write;
    if !SIZES.contains(&size) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = pin.with_extension("display");
    let mut file =
        tempfile::NamedTempFile::new_in(pin.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    file.write_all(&size.0.to_le_bytes())?;
    file.write_all(&size.1.to_le_bytes())?;
    file.persist(path)?;
    Ok(())
}

fn gateway_approval(input: Input) -> Result<Zeroizing<Vec<u8>>> {
    let Input::Gateway(c) = input else {
        return Err(INVALID);
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(1287));
    bytes.push(b'A');
    field(&mut bytes, &c.domain, 0, 128)?;
    field(&mut bytes, &c.username, 1, 128)?;
    field(&mut bytes, &c.password, 1, 1024)?;
    Ok(bytes)
}

pub(super) const ADAPTIVE_QUALITY: u8 = 128;

fn session_options(options: u8, gateway: bool, folder: bool) -> Result<u8> {
    if options & !(1 | 2 | 8 | PRINT_OPTION | MICROPHONE | ADAPTIVE_QUALITY) != 0 {
        return Err(INVALID);
    }
    Ok(options | if gateway { 16 } else { 0 } | if folder { 4 } else { 0 })
}

async fn run(
    host: &str,
    port: u16,
    options: u8,
    gateway: Option<(String, u16)>,
    share: Option<Share>,
    tx: &Sender<Event>,
    rx: Receiver<Input>,
) -> Result<()> {
    let options = session_options(options, gateway.is_some(), share.is_some())?;
    let endpoint = Endpoint::new(host, port)?;
    let address = super::rdp_launch::endpoint(&endpoint.address, port).map_err(|_| INVALID)?;
    let pin = dirs::data_local_dir()
        .ok_or(INVALID)?
        .join("Mac Remote Workspace Rust/rdp-trust")
        .join(CertificateFingerprint::sha256(address.as_bytes()).hex());
    let helper = std::env::current_exe()
        .map_err(|_| BROKEN)?
        .with_file_name("rdp-helper");
    // FreeRDP requires HOME for settings. Isolate it from the user's client profiles.
    let (private_home, _snapshot) = match share {
        Some(Share::Files(files)) => (files.home, Some(files._snapshot)),
        Some(Share::Folder(path)) => {
            let home = new_private_home().map_err(|_| BROKEN)?;
            let guard = workspace_core::rdp::snapshot::prepare(&path, home.path())
                .map_err(|_| "Cannot share folder. Limit: 64 MiB, 1024 entries, no links.")?;
            (home, Some(guard))
        }
        None => (new_private_home().map_err(|_| BROKEN)?, None),
    };
    let mut child = Command::new(helper)
        .arg("--live")
        .env_clear()
        .env("HOME", private_home.path())
        .current_dir(private_home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .reap_on_drop(true)
        .spawn()
        .map_err(|_| "Could not start the built-in RDP helper.")?;
    let mut w = child.stdin.take().ok_or(BROKEN)?;
    let mut r = child.stdout.take().ok_or(BROKEN)?;
    let mut hello = Vec::new();
    field(&mut hello, &endpoint.address, 1, 253)?;
    hello.extend_from_slice(&port.to_le_bytes());
    hello.push(options);
    if let Some((server, port)) = gateway {
        let gateway = Endpoint::new(&server, port)?;
        let address = super::rdp_launch::endpoint(&gateway.address, port).map_err(|_| INVALID)?;
        let gateway_pin = pin.with_file_name(format!(
            "gateway-{}",
            CertificateFingerprint::sha256(address.as_bytes()).hex()
        ));
        field(&mut hello, &gateway.address, 1, 253)?;
        hello.extend_from_slice(&port.to_le_bytes());
        let fingerprint: [u8; 32] = timed(async {
            w.write_all(&hello).await.map_err(|_| BROKEN)?;
            if tag(&mut r).await? != b'G' {
                return Err(INVALID);
            }
            read(&mut r).await
        })
        .await?;
        let known = check_pin(&gateway_pin, &fingerprint, false)?;
        let hash = fingerprint
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        tx.send(Event::GatewayTrust { hash, known })
            .await
            .map_err(|_| BROKEN)?;
        let credentials = future::or(
            async { gateway_approval(rx.recv().await.map_err(|_| BROKEN)?) },
            async {
                tag(&mut r).await?;
                Err(INVALID)
            },
        )
        .await?;
        check_pin(&gateway_pin, &fingerprint, true)?;
        timed(async { w.write_all(&credentials).await.map_err(|_| BROKEN) }).await?;
    } else {
        timed(async { w.write_all(&hello).await.map_err(|_| BROKEN) }).await?;
    }
    let fingerprint: [u8; 32] = timed(async {
        if tag(&mut r).await? != b'T' {
            return Err(INVALID);
        }
        read(&mut r).await
    })
    .await?;
    let known = check_pin(&pin, &fingerprint, false)?;
    let display = fingerprint
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let resolution = if known { last_size(&pin) } else { None };
    tx.send(Event::Trust {
        mode: if known {
            display_mode(&pin)
        } else {
            (false, false)
        },
        hash: display,
        known,
        resolution,
    })
    .await
    .map_err(|_| BROKEN)?;
    let (credentials, size) = future::or(
        async {
            let input = rx.recv().await.map_err(|_| BROKEN)?;
            let Input::Approve(ref c) = input else {
                return Err(INVALID);
            };
            let size = (c.width, c.height);
            Ok((approval(input)?, size))
        },
        async {
            tag(&mut r).await?;
            Err(INVALID)
        },
    )
    .await?;
    check_pin(&pin, &fingerprint, true)?;
    timed(async {
        w.write_all(&credentials).await.map_err(|_| BROKEN)?;
        drop(credentials);
        if tag(&mut r).await? != b'C' {
            return Err(INVALID);
        }
        Ok(())
    })
    .await?;
    if resolution != Some(size) {
        // Preferences are best-effort; a disk error must not end a live session.
        let _ = save_size(&pin, size);
    }
    tx.send(Event::Connected).await.map_err(|_| BROKEN)?;
    let result = future::or(
        frames(&mut r, tx, options & PRINT_OPTION != 0),
        input_loop(&mut w, rx, &pin),
    )
    .await;
    let _ = child.kill();
    let _ = child.status().await;
    result
}

async fn frames(r: &mut (impl AsyncRead + Unpin), tx: &Sender<Event>, print: bool) -> Result<()> {
    let mut resize_supported = false;
    loop {
        match tag(r).await? {
            b'D' => return Ok(()),
            b'J' if print => {
                let len = u32::from_le_bytes(read(r).await?) as usize;
                if len > PRINT_LIMIT {
                    return Err(INVALID);
                }
                let mut data = Zeroizing::new(vec![0; len]);
                r.read_exact(&mut data).await.map_err(|_| BROKEN)?;
                if len != 0 && !data.starts_with(b"%PDF-") {
                    return Err(INVALID);
                }
                tx.send(Event::Print(data)).await.map_err(|_| BROKEN)?;
                continue;
            }
            b'V' if resize_supported => {
                tx.send(Event::DualSupported).await.map_err(|_| BROKEN)?;
                continue;
            }
            b'W' => {
                let id = u32::from_le_bytes(timed(read(r)).await?);
                tx.send(Event::ClipboardChanged(id))
                    .await
                    .map_err(|_| BROKEN)?;
                continue;
            }
            kind @ (b'B' | b'I') => {
                let len = u32::from_le_bytes(timed(read(r)).await?) as usize;
                if len > if kind == b'I' { DIB_LIMIT } else { 65536 } {
                    return Err(INVALID);
                }
                let mut data = Zeroizing::new(vec![0; len]);
                timed(async { r.read_exact(&mut data).await.map_err(|_| BROKEN) }).await?;
                if kind == b'I' {
                    if len != 0 && dib_layout(&data).is_none() {
                        return Err(INVALID);
                    }
                    tx.send(Event::ClipboardImage(data))
                        .await
                        .map_err(|_| BROKEN)?;
                    continue;
                }
                let text = std::str::from_utf8(&data).map_err(|_| INVALID)?;
                if text.contains('\0') {
                    return Err(INVALID);
                }
                tx.send(Event::Clipboard(Zeroizing::new(text.to_owned())))
                    .await
                    .map_err(|_| BROKEN)?;
                continue;
            }
            b'S' => {
                if !resize_supported {
                    tx.send(Event::ResizeSupported).await.map_err(|_| BROKEN)?;
                    resize_supported = true;
                }
                continue;
            }
            b'F' => (),
            _ => return Err(INVALID),
        }
        let width = u16::from_le_bytes(read(r).await?) as u32;
        let height = u16::from_le_bytes(read(r).await?) as u32;
        if !(1..=2560).contains(&width) || !(1..=1600).contains(&height) {
            return Err(INVALID);
        }
        let mut data = vec![0; (width * height * 4) as usize];
        r.read_exact(&mut data).await.map_err(|_| BROKEN)?;
        let buffer = image::RgbaImage::from_raw(width, height, data).ok_or(INVALID)?;
        let frame = RenderImage::new([image::Frame::new(buffer)]);
        tx.send(Event::Frame(Arc::new(frame)))
            .await
            .map_err(|_| BROKEN)?;
    }
}

async fn input_loop(
    w: &mut (impl AsyncWrite + Unpin),
    rx: Receiver<Input>,
    pin: &std::path::Path,
) -> Result<()> {
    while let Ok(input) = rx.recv().await {
        let (kind, flags, a, b) = match input {
            Input::DisplayMode { fit, retina } => {
                // Preference writes are local only and never interrupt the session.
                let _ = save_mode(pin, fit, retina);
                continue;
            }
            Input::Mouse { flags, x, y } => (b'M', flags, x, Some(y)),
            Input::Key { flags, code } => (b'K', flags, code, None),
            Input::Unicode { flags, unit } => (b'U', flags, unit, None),
            Input::Resize {
                width: width @ 640..=2560,
                height: height @ 480..=1600,
            } if width % 2 == 0 => (b'R', width, height, None),
            Input::Resize { .. } => return Err(INVALID),
            Input::Dual {
                width: width @ 640..=1280,
                height: height @ 480..=1600,
            } if width % 2 == 0 && height % 2 == 0 => (b'L', width, height, None),
            Input::Dual { .. } => return Err(INVALID),
            Input::ReleasePrint => {
                w.write_all(b"Z").await.map_err(|_| BROKEN)?;
                continue;
            }
            Input::WatchClipboard(id) => {
                let mut msg = [b'A'; 5];
                msg[1..].copy_from_slice(&id.to_le_bytes());
                timed(async { w.write_all(&msg).await.map_err(|_| BROKEN) }).await?;
                continue;
            }
            Input::Fetch | Input::FetchImage | Input::SuspendClipboard => {
                let code = match input {
                    Input::Fetch => b'G',
                    Input::FetchImage => b'J',
                    _ => b'X',
                };
                timed(async { w.write_all(&[code]).await.map_err(|_| BROKEN) }).await?;
                continue;
            }
            Input::Publish(_) | Input::PublishImage(_) => {
                let (code, bytes): (u8, &[u8]) = match &input {
                    Input::Publish(text) if valid_clipboard(text) => (b'P', text.as_bytes()),
                    Input::PublishImage(dib) if dib_layout(dib).is_some() => (b'I', dib),
                    _ => return Err(INVALID),
                };
                timed(async {
                    w.write_all(&[code]).await.map_err(|_| BROKEN)?;
                    w.write_all(&(bytes.len() as u32).to_le_bytes())
                        .await
                        .map_err(|_| BROKEN)?;
                    w.write_all(bytes).await.map_err(|_| BROKEN)
                })
                .await?;
                continue;
            }
            Input::Approve(_) | Input::Gateway(_) => return Err(INVALID),
        };
        let mut buf = [0; 7];
        buf[0] = kind;
        buf[1..3].copy_from_slice(&flags.to_le_bytes());
        buf[3..5].copy_from_slice(&a.to_le_bytes());
        if let Some(b) = b {
            buf[5..].copy_from_slice(&b.to_le_bytes())
        }
        w.write_all(&buf[..if b.is_some() { 7 } else { 5 }])
            .await
            .map_err(|_| BROKEN)?;
    }
    Ok(())
}

pub(super) fn valid_clipboard(text: &str) -> bool {
    (1..=65536).contains(&text.len()) && !text.contains('\0')
}

const DIB_LIMIT: usize = 40 + 8 * 1024 * 1024;

// Only packed, uncompressed Windows BITMAPINFOHEADER data crosses IPC.
pub(super) fn dib_layout(data: &[u8]) -> Option<(usize, usize, usize, bool)> {
    let header = data.get(..40)?;
    let field = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap());
    let width = field(4) as usize;
    let signed = field(8) as i32;
    let height = signed.unsigned_abs() as usize;
    let bytes = match field(12) {
        0x00180001 => 3,
        0x00200001 => 4,
        _ => return None,
    };
    if field(0) != 40
        || field(16) != 0
        || field(32) != 0
        || field(36) != 0
        || !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
        || width * height > 2_097_152
    {
        return None;
    }
    let size = (width * bytes).next_multiple_of(4) * height;
    (data.len() == size + 40 && (field(20) == 0 || field(20) as usize == size)).then_some((
        width,
        height,
        bytes,
        signed < 0,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn prepared_share_preserves_only_approved_names_for_display() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let files = [dir.join("fixture-a.txt"), dir.join("fixture-b.txt")];
        for file in &files {
            std::fs::write(file, "synthetic").unwrap();
        }
        let selected = workspace_core::rdp::snapshot::Selection::inspect(&files).unwrap();
        let share = FileShare::prepare(selected).unwrap();
        assert_eq!(share.names(), ["fixture-a.txt", "fixture-b.txt"]);
        let private = share.home.path().to_path_buf();
        drop(share);
        assert!(!private.exists());
    }

    #[test]
    fn cancelling_a_prepared_drop_removes_the_private_share() {
        let src = tempfile::tempdir().unwrap();
        let file = src.path().canonicalize().unwrap().join("note.txt");
        std::fs::write(&file, "local").unwrap();
        let selection =
            workspace_core::rdp::snapshot::Selection::inspect(std::slice::from_ref(&file)).unwrap();
        let share = super::FileShare::prepare(selection).unwrap();
        let home = share.home.path().to_owned();
        assert!(home.join("Share/note.txt").exists());
        drop(share);
        assert!(!home.exists());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "local");
    }

    use super::*;

    #[test]
    fn discarding_print_does_not_quit_or_request_clipboard_image() {
        let (tx, rx) = channel::bounded(2);
        tx.try_send(Input::ReleasePrint).unwrap();
        tx.try_send(Input::FetchImage).unwrap();
        drop(tx);
        let mut wire = Vec::new();
        smol::block_on(input_loop(&mut wire, rx, std::path::Path::new(""))).unwrap();
        assert_eq!(wire, b"ZJ");
    }
    #[test]
    fn print_events_require_opt_in_and_bounded_pdf_data() {
        smol::block_on(async {
            let (tx, rx) = channel::bounded(2);
            let wire = b"J\x05\0\0\0%PDF-D";
            assert_eq!(frames(&mut &wire[..], &tx, false).await, Err(INVALID));
            for bad in [&b"J\x01\0\x80\0"[..], b"J\x04\0\0\0%PS!"] {
                assert_eq!(frames(&mut &bad[..], &tx, true).await, Err(INVALID));
            }
            assert!(rx.is_empty());
            frames(&mut &wire[..], &tx, true).await.unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::Print(job)) if job.as_slice() == b"%PDF-"));
            frames(&mut &b"J\0\0\0\0D"[..], &tx, true).await.unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::Print(job)) if job.is_empty()));
        });
    }
    #[test]
    fn concurrent_first_use_publishes_one_complete_pin() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("pc");
        let barrier = std::sync::Barrier::new(4);
        let results = std::thread::scope(|scope| {
            let jobs = [1, 1, 2, 2].map(|byte| {
                let barrier = &barrier;
                let path = &path;
                scope.spawn(move || {
                    barrier.wait();
                    (byte, check_pin(path, &[byte; 32], true))
                })
            });
            jobs.map(|job| job.join().unwrap())
        });
        let saved = std::fs::read(&path).unwrap();
        assert!(saved == [1; 32] || saved == [2; 32]);
        for (byte, result) in results {
            assert_eq!(
                result,
                if saved[0] == byte {
                    Ok(true)
                } else {
                    Err(MISMATCH)
                }
            );
        }
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(path, &alias).unwrap();
        for save in [false, true] {
            assert!(check_pin(&alias, &[saved[0]; 32], save).is_err());
        }
    }
    #[test]
    fn adaptive_quality_is_opt_in_and_cannot_enable_other_channels() {
        assert_eq!(session_options(0, false, false), Ok(0));
        assert_eq!(session_options(ADAPTIVE_QUALITY, false, false), Ok(128));
        assert_eq!(session_options(11 | ADAPTIVE_QUALITY, true, true), Ok(159));
        for invalid in [4, 16] {
            assert_eq!(
                session_options(ADAPTIVE_QUALITY | invalid, false, false),
                Err(INVALID)
            );
        }
    }

    #[test]
    fn microphone_requires_its_own_bit_and_failure_is_terminal() {
        assert_eq!(session_options(11, true, true), Ok(31));
        assert_eq!(session_options(MICROPHONE, false, false), Ok(32));
        assert_eq!(session_options(11 | MICROPHONE, true, true), Ok(63));
        for invalid in [4, 16] {
            assert_eq!(
                session_options(invalid | MICROPHONE, false, false),
                Err(INVALID)
            );
        }
        let mut reply = &b"E\x07"[..];
        assert_eq!(smol::block_on(tag(&mut reply)), Err(MIC_UNAVAILABLE));
    }
    #[test]
    fn display_preferences_are_local_and_isolated_from_trust() {
        let dir = tempfile::tempdir().unwrap();
        let pin = dir.path().join("pc");
        std::fs::write(&pin, b"unchanged").unwrap();
        let (tx, rx) = channel::bounded(1);
        tx.try_send(Input::DisplayMode {
            fit: true,
            retina: true,
        })
        .unwrap();
        drop(tx);
        let mut output = Vec::new();
        smol::block_on(input_loop(&mut output, rx, &pin)).unwrap();
        assert!(output.is_empty());
        assert_eq!(display_mode(&pin), (true, true));
        assert_eq!(display_mode(&dir.path().join("other")), (false, false));
        for bytes in [&[1, 4][..], &[2, 3], &[1], &[1, 3, 0]] {
            std::fs::write(pin.with_extension("scale"), bytes).unwrap();
            assert_eq!(display_mode(&pin), (false, false));
        }
        assert_eq!(std::fs::read(pin).unwrap(), b"unchanged");
    }
    #[test]
    fn gateway_cannot_consume_target_credentials() {
        let c = Credentials {
            width: 1280,
            height: 800,
            domain: String::new(),
            username: "user".into(),
            password: "fixture".into(),
        };
        assert!(gateway_approval(Input::Approve(c.clone())).is_err());
        assert!(approval(Input::Gateway(c.clone())).is_err());
        assert_eq!(
            &gateway_approval(Input::Gateway(c)).unwrap()[..5],
            b"A\0\0\x04\0"
        );
    }
    #[test]
    fn clipboard_watch_and_images_are_framed_and_validated() {
        smol::block_on(async {
            let mut dib = vec![0; 44];
            dib[0] = 40;
            dib[4] = 1;
            dib[8] = 1;
            dib[12] = 1;
            dib[14] = 32;
            let (tx, rx) = channel::bounded(4);
            tx.try_send(Input::WatchClipboard(17)).unwrap();
            tx.try_send(Input::PublishImage(Zeroizing::new(dib.clone())))
                .unwrap();
            tx.try_send(Input::FetchImage).unwrap();
            tx.try_send(Input::SuspendClipboard).unwrap();
            drop(tx);
            let mut out = Vec::new();
            input_loop(&mut out, rx, std::path::Path::new(""))
                .await
                .unwrap();
            assert_eq!(&out[..10], b"A\x11\0\0\0I\x2c\0\0\0");
            assert_eq!(&out[54..], b"JX");
            out[0] = b'W';
            out.truncate(54);
            out.push(b'D');
            let (tx, rx) = channel::bounded(2);
            frames(&mut &out[..], &tx, false).await.unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::ClipboardChanged(17))));
            assert!(matches!(rx.try_recv(), Ok(Event::ClipboardImage(bytes)) if *bytes == dib));
            out[10 + 16] = 1;
            assert_eq!(frames(&mut &out[5..], &tx, false).await, Err(INVALID));
            assert_eq!(
                frames(&mut &b"I\xff\xff\xff\xff"[..], &tx, false).await,
                Err(INVALID)
            );
        });
    }
    #[test]
    fn explicit_text_and_monitor_messages_are_bounded() {
        smol::block_on(async {
            let (tx, rx) = channel::bounded(4);
            frames(&mut &b"SVB\x02\0\0\0hiD"[..], &tx, false)
                .await
                .unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::ResizeSupported)));
            assert!(matches!(rx.try_recv(), Ok(Event::DualSupported)));
            assert!(matches!(rx.try_recv(),Ok(Event::Clipboard(s)) if *s=="hi"));
            for wire in [
                b"B\x01\0\x01\0".as_slice(),
                b"B\x01\0\0\0\xff",
                b"B\x01\0\0\0\0",
                b"V",
            ] {
                assert_eq!(frames(&mut &wire[..], &tx, false).await, Err(INVALID));
            }
            assert!(!valid_clipboard(&"a".repeat(65537)));
            assert!(!valid_clipboard("x\0"));
            let (tx, rx) = channel::bounded(3);
            tx.try_send(Input::Publish(Zeroizing::new("hi".into())))
                .unwrap();
            tx.try_send(Input::Fetch).unwrap();
            tx.try_send(Input::Dual {
                width: 1280,
                height: 800,
            })
            .unwrap();
            drop(tx);
            let mut output = Vec::new();
            input_loop(&mut output, rx, std::path::Path::new(""))
                .await
                .unwrap();
            assert_eq!(output, b"P\x02\0\0\0hiGL\0\x05\x20\x03");
        });
    }
    #[test]
    fn first_approval_pins_and_conflicting_approval_cannot_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc");
        assert!(!check_pin(&path, &[1; 32], false).unwrap());
        assert!(!path.exists());
        check_pin(&path, &[1; 32], true).unwrap();
        assert_eq!(check_pin(&path, &[2; 32], false), Err(MISMATCH));
        assert_eq!(check_pin(&path, &[2; 32], true), Err(MISMATCH));
        assert!(check_pin(&path, &[1; 32], false).unwrap());
    }
    #[test]
    fn resolution_is_scoped_to_pc_and_cannot_replace_trust() {
        let dir = tempfile::tempdir().unwrap();
        let pc = dir.path().join("pc");
        check_pin(&pc, &[3; 32], true).unwrap();
        for size in SIZES {
            save_size(&pc, size).unwrap();
            assert_eq!(last_size(&pc), Some(size));
            assert!(last_size(&dir.path().join("other")).is_none());
            assert!(check_pin(&pc, &[3; 32], false).unwrap());
        }
        assert!(save_size(&pc, (1, 1)).is_err());
        std::fs::write(pc.with_extension("display"), [0xff; 4]).unwrap();
        assert!(last_size(&pc).is_none());
    }
    #[test]
    fn approval_encodes_validated_geometry_before_login() {
        let login = |width, height| {
            Input::Approve(Credentials {
                width,
                height,
                domain: String::new(),
                username: "u".into(),
                password: "p".into(),
            })
        };
        assert_eq!(
            &approval(login(1920, 1080)).unwrap()[..7],
            b"A\x80\x07\x38\x04\0\0"
        );
        assert!(approval(login(1920, 800)).is_err());
        assert!(approval(login(0, 0)).is_err());
    }
    #[test]
    fn display_control_is_optional_and_resize_requests_are_bounded() {
        smol::block_on(async {
            let (tx, rx) = channel::bounded(3);
            frames(&mut &b"SSD"[..], &tx, false).await.unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::ResizeSupported)));
            assert!(rx.is_empty());
            for (width, height, valid) in [
                (640, 480, true),
                (2560, 1600, true),
                (639, 480, false),
                (641, 480, false),
                (2562, 1600, false),
                (640, 479, false),
                (640, 1601, false),
            ] {
                let (tx, rx) = channel::bounded(1);
                tx.send(Input::Resize { width, height }).await.unwrap();
                drop(tx);
                let mut output = Vec::new();
                assert_eq!(
                    input_loop(&mut output, rx, std::path::Path::new(""))
                        .await
                        .is_ok(),
                    valid
                );
                if valid {
                    assert_eq!(
                        output,
                        [b"R".as_slice(), &width.to_le_bytes(), &height.to_le_bytes()].concat()
                    );
                } else {
                    assert!(output.is_empty());
                }
            }
        });
    }

    #[test]
    fn malformed_frames_and_duplicate_approval_are_rejected() {
        smol::block_on(async {
            let (tx, _rx) = channel::bounded(1);
            for wire in [b"F\0\0\x01\0".as_slice(), b"F\xff\xff\xff\xff", b"T", b"C"] {
                assert_eq!(frames(&mut &wire[..], &tx, false).await, Err(INVALID));
            }
            let (tx, rx) = channel::bounded(1);
            tx.send(Input::Approve(Credentials {
                width: 1280,
                height: 800,
                domain: String::new(),
                username: "test".into(),
                password: "fixture".into(),
            }))
            .await
            .unwrap();
            let mut output = Vec::new();
            assert_eq!(
                input_loop(&mut output, rx, std::path::Path::new("")).await,
                Err(INVALID)
            );
            assert!(output.is_empty());
        });
    }
}

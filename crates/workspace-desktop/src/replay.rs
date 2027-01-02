use std::{env, sync::Arc, time::Duration};

use gpui::RenderImage;
use smol::{
    Timer,
    channel::Receiver,
    future,
    io::AsyncReadExt,
    process::{Child, Command, Stdio},
};
use workspace_core::frame::Frame;

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 270;
pub const FRAME_COUNT: usize = 4;
const FRAME_BYTES: usize = 17 + (WIDTH * HEIGHT * 4) as usize;
const REPLAY_BYTES: usize = FRAME_BYTES * FRAME_COUNT;
const TIMEOUT: Duration = Duration::from_secs(5);
const CANCELLED: &str = "The offline RDP replay was cancelled.";
pub const REAP_FAILED: &str = "Could not reap the offline RDP replay helper.";

type ReplayResult<T> = Result<T, &'static str>;

pub async fn load(cancel: Receiver<()>) -> ReplayResult<Vec<Arc<RenderImage>>> {
    if cancel.is_closed() {
        return Err(CANCELLED);
    }
    let helper = env::current_exe()
        .map_err(|_| "Could not locate the offline RDP replay helper.")?
        .with_file_name(format!("rdp-helper{}", env::consts::EXE_SUFFIX));
    let mut command = Command::new(helper);
    command.arg("--offline-replay");
    let bytes = read_pipe(spawn_helper(command)?, TIMEOUT, cancel).await?;
    decode_frames(&bytes)
}

fn spawn_helper(mut command: Command) -> ReplayResult<Child> {
    command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .reap_on_drop(true)
        .spawn()
        .map_err(|_| "Could not start the offline RDP replay helper.")
}

async fn read_pipe(
    mut child: Child,
    timeout: Duration,
    cancel: Receiver<()>,
) -> ReplayResult<Vec<u8>> {
    let mut stdout = child
        .stdout
        .take()
        .expect("replay helper stdout is piped")
        .take(REPLAY_BYTES as u64 + 1);
    let interrupted = future::or(
        async {
            let _ = cancel.recv().await;
            Err(CANCELLED)
        },
        async {
            Timer::after(timeout).await;
            Err("The offline RDP replay helper timed out.")
        },
    );
    let result = future::or(interrupted, async {
        let mut bytes = Vec::with_capacity(REPLAY_BYTES + 1);
        stdout
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| "Could not read offline RDP replay data.")?;
        if bytes.len() > REPLAY_BYTES {
            return Err("Offline RDP replay returned extra data.");
        }
        match child.status().await {
            Ok(status) if status.success() => Ok(bytes),
            _ => Err("The offline RDP replay helper failed."),
        }
    })
    .await;

    if result.is_err() {
        // The child may have exited between the read failure and the kill.
        let _ = child.kill();
        child.status().await.map_err(|_| REAP_FAILED)?;
    }
    result
}

fn decode_frames(bytes: &[u8]) -> ReplayResult<Vec<Arc<RenderImage>>> {
    if bytes.len() != REPLAY_BYTES {
        return Err("Offline RDP replay returned incomplete data.");
    }
    bytes
        .as_chunks::<FRAME_BYTES>()
        .0
        .iter()
        .map(|wire| {
            let frame = Frame::decode(wire).map_err(|_| "Invalid offline RDP replay frame.")?;
            if (frame.width(), frame.height()) != (WIDTH, HEIGHT) {
                return Err("Invalid offline RDP replay dimensions.");
            }
            // GPUI expects BGRA bytes in this four-channel buffer.
            let buffer = image::RgbaImage::from_raw(WIDTH, HEIGHT, frame.packed_bgra())
                .ok_or("Invalid offline RDP replay frame buffer.")?;
            Ok(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_swapped_dimensions_in_last_replay_frame() {
        let bytes = workspace_core::fixtures::replay_with_swapped_last_dimensions();
        assert_eq!(
            decode_frames(&bytes).err(),
            Some("Invalid offline RDP replay dimensions.")
        );
    }

    #[test]
    fn accepts_exact_frames_and_rejects_bad_ipc() {
        let mut bytes = vec![0; REPLAY_BYTES];
        for wire in bytes.as_chunks_mut::<FRAME_BYTES>().0 {
            wire[..4].copy_from_slice(&((FRAME_BYTES - 4) as u32).to_be_bytes());
            wire[4] = 1;
            wire[5..9].copy_from_slice(&WIDTH.to_be_bytes());
            wire[9..13].copy_from_slice(&HEIGHT.to_be_bytes());
            wire[13..17].copy_from_slice(&(WIDTH * 4).to_be_bytes());
        }
        assert_eq!(decode_frames(&bytes).unwrap().len(), FRAME_COUNT);
        assert!(decode_frames(&bytes[..REPLAY_BYTES - FRAME_BYTES]).is_err());
        assert!(decode_frames(&bytes[..REPLAY_BYTES - 1]).is_err());
        bytes.push(0);
        assert!(decode_frames(&bytes).is_err());
        bytes.pop();
        for (offset, word) in [(0, u32::MAX), (5, WIDTH - 1), (13, WIDTH * 4 + 1)] {
            let last = &mut bytes[REPLAY_BYTES - FRAME_BYTES..];
            let original: [u8; 4] = last[offset..offset + 4].try_into().unwrap();
            last[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
            assert!(decode_frames(&bytes).is_err());
            bytes[REPLAY_BYTES - FRAME_BYTES + offset..][..4].copy_from_slice(&original);
        }
        bytes[4] = 0;
        assert!(decode_frames(&bytes).is_err());
    }

    #[test]
    fn missing_helper_is_an_error() {
        let missing = env::current_exe().unwrap().join("rdp-helper-invalid-path");
        assert_eq!(
            spawn_helper(Command::new(missing)).unwrap_err(),
            "Could not start the offline RDP replay helper."
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_short_excess_failing_and_stalled_process_output() {
        let run = |path, args: &[&str], timeout| {
            let mut command = Command::new(path);
            command.args(args);
            let (_cancel, cancelled) = smol::channel::bounded(1);
            smol::block_on(read_pipe(
                spawn_helper(command).unwrap(),
                timeout,
                cancelled,
            ))
        };
        let short = run("/usr/bin/printf", &["short"], TIMEOUT).unwrap();
        assert!(decode_frames(&short).is_err());
        assert_eq!(
            run("/usr/bin/yes", &[], TIMEOUT).unwrap_err(),
            "Offline RDP replay returned extra data."
        );
        assert_eq!(
            run("/usr/bin/false", &[], TIMEOUT).unwrap_err(),
            "The offline RDP replay helper failed."
        );
        assert_eq!(
            run("/bin/sleep", &["30"], Duration::from_millis(100)).unwrap_err(),
            "The offline RDP replay helper timed out."
        );
    }

    #[cfg(unix)]
    #[test]
    #[allow(unsafe_code, reason = "Test-only waitpid verifies owned child cleanup")]
    fn quit_waits_for_the_stalled_helper_to_be_reaped() {
        use crate::ReplayShutdown;
        use std::{
            cell::{Cell, RefCell},
            ffi::c_int,
        };

        unsafe extern "C" {
            fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
        }

        const WNOHANG: c_int = 1;
        const ECHILD: c_int = 10;

        smol::block_on(async {
            let mut command = Command::new("/bin/sleep");
            command.arg("30");
            let child = spawn_helper(command).unwrap();
            let pid = c_int::try_from(child.id()).unwrap();
            let (cancel, cancelled) = smol::channel::bounded(1);
            let (complete, completion) = smol::channel::bounded(1);
            let shutdown = ReplayShutdown {
                cancel,
                completion: RefCell::new(Some(completion)),
                smoke_error: Cell::new(None),
            };
            let mut load = std::pin::pin!(read_pipe(child, TIMEOUT, cancelled));
            assert!(future::poll_once(load.as_mut()).await.is_none());
            let mut ready_to_quit = std::pin::pin!(shutdown.begin().unwrap());
            assert!(shutdown.begin().is_none());
            assert!(future::poll_once(ready_to_quit.as_mut()).await.is_none());
            let result = load.await;
            complete
                .try_send(!matches!(result, Err(REAP_FAILED)))
                .unwrap();
            assert!(ready_to_quit.await);
            assert_eq!(result.unwrap_err(), CANCELLED);

            // SAFETY: pid came from our child and a null status pointer is allowed.
            let waited = unsafe { waitpid(pid, std::ptr::null_mut(), WNOHANG) };
            assert_eq!(waited, -1, "helper PID {pid} was not reaped");
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(ECHILD));
        });
    }
}

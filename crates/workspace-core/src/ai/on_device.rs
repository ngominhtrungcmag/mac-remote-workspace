//! One request per process, no shared model history. The adapter has no
//! caller-supplied paths, process arguments or callbacks into the workspace.
use super::{AiAvailability as Status, AiRequest, AiResponse};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct OnDeviceProvider;

impl OnDeviceProvider {
    /// Blocking. Call only from a worker, in response to a user action.
    pub fn respond(request: AiRequest, cancelled: &AtomicBool) -> Result<AiResponse, Status> {
        if cancelled.load(Ordering::Acquire) {
            return Err(Status::Cancelled);
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return mac::respond(request, cancelled);
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = request;
            Err(if cfg!(target_os = "macos") {
                Status::IneligibleDevice
            } else {
                Status::UnsupportedOs
            })
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[allow(
    unsafe_code,
    reason = "Signed on-device helper process I/O and cleanup"
)]
mod mac {
    use super::*;
    use crate::ai::{
        AiHelperMessage, AiHelperOutcome, AiTask, CommandDraft, ContextLimits, MAX_AI_FRAME_BYTES,
    };
    use std::{
        io::{ErrorKind, Read, Write},
        os::fd::AsRawFd,
        process::{Child, Command, Stdio},
        sync::atomic::AtomicU64,
        time::{Duration, Instant},
    };

    static NEXT: AtomicU64 = AtomicU64::new(1);
    type Result<T> = std::result::Result<T, Status>;

    struct Deadline<'a> {
        end: Instant,
        cancelled: &'a AtomicBool,
    }

    impl Deadline<'_> {
        fn check(&self) -> Result<()> {
            if self.cancelled.load(Ordering::Acquire) {
                Err(Status::Cancelled)
            } else if Instant::now() >= self.end {
                Err(Status::Timeout)
            } else {
                Ok(())
            }
        }

        fn wait(&self, child: &mut Child) -> Result<()> {
            loop {
                self.check()?;
                if let Some(exit) = child.try_wait().map_err(|_| Status::ProtocolError)? {
                    return exit.success().then_some(()).ok_or(Status::ProtocolError);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    // Drop also covers cancellation, partial writes, invalid replies and timeouts.
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn spawn(command: &mut Command) -> Result<Guard> {
        command
            .current_dir("/")
            .env_clear()
            .stderr(Stdio::null())
            .spawn()
            .map(Guard)
            .map_err(|_| Status::HelperMissing)
    }

    fn verify(target: &std::ffi::OsStr, hash: &str, deadline: &Deadline) -> Result<()> {
        deadline.check()?;
        let mut verifier = spawn(
            Command::new("/usr/bin/codesign")
                .args([
                    "--verify",
                    "--strict",
                    "-R",
                    &format!("=cdhash H\"{hash}\""),
                ])
                .arg(target)
                .stdin(Stdio::null())
                .stdout(Stdio::null()),
        )?;
        deadline.wait(&mut verifier.0)
    }

    fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
        let fd = pipe.as_raw_fd();
        // SAFETY: the borrowed child pipe owns this descriptor for both calls.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(Status::ProtocolError);
        }
        Ok(())
    }

    fn exchange(child: &mut Child, mut frame: &[u8], deadline: &Deadline) -> Result<Vec<u8>> {
        let mut input = child.stdin.take().ok_or(Status::ProtocolError)?;
        let mut output = child.stdout.take().ok_or(Status::ProtocolError)?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        while !frame.is_empty() {
            deadline.check()?;
            match input.write(frame) {
                Ok(0) => return Err(Status::ProtocolError),
                Ok(n) => frame = &frame[n..],
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => return Err(Status::ProtocolError),
            }
        }
        drop(input);
        let mut response = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            deadline.check()?;
            match output.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) if response.len() + n <= MAX_AI_FRAME_BYTES => {
                    response.extend_from_slice(&buffer[..n])
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => return Err(Status::MalformedResponse),
            }
        }
        deadline.wait(child)?;
        Ok(response)
    }

    fn decode(bytes: &[u8], id: u64, task: AiTask, limits: ContextLimits) -> Result<AiResponse> {
        let Ok(AiHelperMessage::Response {
            request_id,
            outcome,
        }) = AiHelperMessage::decode_with_limits(bytes, limits)
        else {
            return Err(Status::MalformedResponse);
        };
        if request_id != id {
            return Err(Status::ProtocolError);
        }
        match outcome {
            AiHelperOutcome::Unavailable(reason) if !reason.is_available() => Err(reason),
            AiHelperOutcome::Response(response) => match (&response, task) {
                (
                    AiResponse::Explanation(_),
                    AiTask::ExplainDiagnostics | AiTask::ExplainTerminalSelection,
                ) => Ok(response),
                (AiResponse::CommandDraft(draft), AiTask::DraftCommand)
                    if CommandDraft::inspection(draft.as_str()).is_ok() =>
                {
                    Ok(response)
                }
                _ => Err(Status::MalformedResponse),
            },
            _ => Err(Status::ProtocolError),
        }
    }

    fn supported_os() -> bool {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        // SAFETY: sysctl receives a bounded writable buffer and no new value.
        let rc = unsafe {
            libc::sysctlbyname(
                c"kern.osproductversion".as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        rc == 0
            && std::str::from_utf8(&buf)
                .ok()
                .and_then(|s| s.split('.').next()?.parse::<u32>().ok())
                .is_some_and(|major| major >= 26)
    }

    pub(super) fn respond(request: AiRequest, cancelled: &AtomicBool) -> Result<AiResponse> {
        if !supported_os() {
            return Err(Status::UnsupportedOs);
        }
        let hash = option_env!("MRW_AI_CDHASH")
            .filter(|h| h.len() == 40 && h.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or(Status::HelperMissing)?;
        let path = std::env::current_exe()
            .map_err(|_| Status::HelperMissing)?
            .with_file_name("ai-helper");
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(Status::HelperMissing);
        }
        let limits = request.limits();
        let task = request.task();
        if !matches!(
            task,
            AiTask::DraftCommand | AiTask::ExplainDiagnostics | AiTask::ExplainTerminalSelection
        ) || limits.max_input_bytes > ContextLimits::default().max_input_bytes
            || limits.max_output_bytes > ContextLimits::default().max_output_bytes
            || request.prompt().contains("[REDACTED]")
        {
            return Err(Status::ProtocolError);
        }
        let request_id = NEXT.fetch_add(1, Ordering::Relaxed);
        let frame = AiHelperMessage::Request {
            request_id,
            request,
        }
        .encode()
        .map_err(|_| Status::ProtocolError)?;
        let deadline = Deadline {
            end: Instant::now() + Duration::from_secs(30),
            cancelled,
        };
        verify(path.as_os_str(), hash, &deadline)?;
        let mut helper = spawn(
            Command::new(path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        )?;
        // Recheck the live process before writing even the first byte. This
        // also covers a replacement between static verification and spawn.
        verify(helper.0.id().to_string().as_ref(), hash, &deadline)?;
        let bytes = exchange(&mut helper.0, &frame, &deadline)?;
        decode(&bytes, request_id, task, limits)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn reject_wrong_id_kind_budget_and_non_inspection_drafts() {
            let limits = ContextLimits::default();
            let reply = |response| {
                AiHelperMessage::Response {
                    request_id: 3,
                    outcome: AiHelperOutcome::Response(response),
                }
                .encode()
                .unwrap()
            };
            let text = reply(AiResponse::raw("hello"));
            assert!(decode(&text, 3, AiTask::ExplainDiagnostics, limits).is_ok());
            assert!(decode(&text, 4, AiTask::ExplainDiagnostics, limits).is_err());
            assert!(decode(&text, 3, AiTask::DraftCommand, limits).is_err());
            assert!(
                decode(
                    &text,
                    3,
                    AiTask::ExplainDiagnostics,
                    ContextLimits {
                        max_output_bytes: 4,
                        ..limits
                    }
                )
                .is_err()
            );
            let bad = reply(AiResponse::CommandDraft(CommandDraft::new("sh").unwrap()));
            assert!(decode(&bad, 3, AiTask::DraftCommand, limits).is_err());
        }

        #[test]
        fn stalled_helper_times_out_and_is_reaped() {
            let mut child = spawn(
                Command::new("/bin/sleep")
                    .arg("10")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped()),
            )
            .unwrap();
            let pid = child.0.id();
            let deadline = Deadline {
                end: Instant::now() + Duration::from_millis(30),
                cancelled: &AtomicBool::new(false),
            };
            assert_eq!(
                exchange(&mut child.0, b"test", &deadline),
                Err(Status::Timeout)
            );
            deadline.cancelled.store(true, Ordering::Release);
            assert_eq!(deadline.wait(&mut child.0), Err(Status::Cancelled));
            drop(child);
            // SAFETY: WNOHANG checks only this test's former child.
            assert_eq!(
                unsafe { libc::waitpid(pid as _, std::ptr::null_mut(), libc::WNOHANG) },
                -1
            );
        }
    }
}

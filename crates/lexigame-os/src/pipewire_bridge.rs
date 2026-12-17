//! PipeWire ScreenCast binary frame protocol (`helpers/pw_screencast_bridge.py`),
//! shared-memory ring reader (`LXGMSHM1`), and Linux bridge subprocess launcher.

use std::io::Read;
use std::path::{Path, PathBuf};

use lexigame_types::{LexiGameError, Result};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Fixed little-endian header size in bytes: `<IIQ` (`width: u32, height: u32, timestamp_ms: u64`).
pub const PW_FRAME_HEADER_LEN: usize = 16;

/// Guardrail maximum frame dimension (16K) / byte size (128 MiB) against malformed streams.
pub const MAX_BRIDGE_FRAME_BYTES: usize = 128 * 1024 * 1024;

/// Shared-memory ring header magic matching `helpers/pw_screencast_bridge.py`.
pub const SHM_RING_MAGIC: &[u8; 8] = b"LXGMSHM1";
pub const SHM_RING_VERSION: u32 = 1;
pub const SHM_FILE_HEADER_LEN: usize = 32;
pub const SHM_SLOT_HEADER_LEN: usize = 32;

/// Single decoded `BGRA8` video frame emitted by `pw_screencast_bridge.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeWireFrame {
    pub width: u32,
    pub height: u32,
    pub timestamp_ms: u64,
    pub bgra_bytes: Vec<u8>,
}

/// Encodes a `PipeWireFrame` into the 16-byte `<IIQ` header + raw `BGRA8` payload.
pub fn encode_bridge_frame(
    width: u32,
    height: u32,
    timestamp_ms: u64,
    bgra_bytes: &[u8],
) -> Result<Vec<u8>> {
    let expected = checked_bgra_len(width, height)?;
    if bgra_bytes.len() != expected {
        return Err(LexiGameError::Capture(format!(
            "cannot encode PipeWire frame {width}x{height}: expected {expected} bytes, got {}",
            bgra_bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(PW_FRAME_HEADER_LEN + expected);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(bgra_bytes);
    Ok(out)
}

/// Parses a 16-byte `<IIQ` header and validates resulting `BGRA8` payload byte length.
pub fn parse_bridge_header(header: &[u8; PW_FRAME_HEADER_LEN]) -> Result<(u32, u32, u64, usize)> {
    let width = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let height = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let timestamp_ms = u64::from_le_bytes([
        header[8], header[9], header[10], header[11], header[12], header[13], header[14],
        header[15],
    ]);
    let byte_len = checked_bgra_len(width, height)?;
    Ok((width, height, timestamp_ms, byte_len))
}

fn checked_bgra_len(width: u32, height: u32) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(LexiGameError::Capture(format!(
            "invalid PipeWire frame dimensions {width}x{height}"
        )));
    }
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| LexiGameError::Capture("PipeWire frame dimension overflow".into()))?;
    if len > MAX_BRIDGE_FRAME_BYTES {
        return Err(LexiGameError::Capture(format!(
            "PipeWire frame size {len} exceeds maximum {MAX_BRIDGE_FRAME_BYTES}"
        )));
    }
    Ok(len)
}

/// Reads the next frame from a synchronous byte stream. Returns `Ok(None)` on clean EOF.
pub fn read_bridge_frame_sync<R: Read>(reader: &mut R) -> Result<Option<PipeWireFrame>> {
    let mut header = [0u8; PW_FRAME_HEADER_LEN];
    let mut read_total = 0;
    while read_total < PW_FRAME_HEADER_LEN {
        match reader.read(&mut header[read_total..]) {
            Ok(0) => {
                if read_total == 0 {
                    return Ok(None);
                }
                return Err(LexiGameError::Capture(
                    "truncated PipeWire bridge frame header at EOF".into(),
                ));
            }
            Ok(n) => read_total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(LexiGameError::Io(e)),
        }
    }

    let (width, height, timestamp_ms, payload_len) = parse_bridge_header(&header)?;
    let mut bgra_bytes = vec![0u8; payload_len];
    reader.read_exact(&mut bgra_bytes).map_err(|e| {
        LexiGameError::Capture(format!("truncated PipeWire bridge BGRA payload: {e}"))
    })?;

    Ok(Some(PipeWireFrame {
        width,
        height,
        timestamp_ms,
        bgra_bytes,
    }))
}

/// Reads the next frame from an async byte stream. Returns `Ok(None)` on clean EOF.
pub async fn read_bridge_frame_async<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<PipeWireFrame>> {
    let mut header = [0u8; PW_FRAME_HEADER_LEN];
    let mut read_total = 0;
    while read_total < PW_FRAME_HEADER_LEN {
        let n = reader.read(&mut header[read_total..]).await?;
        if n == 0 {
            if read_total == 0 {
                return Ok(None);
            }
            return Err(LexiGameError::Capture(
                "truncated PipeWire bridge frame header at EOF".into(),
            ));
        }
        read_total += n;
    }

    let (width, height, timestamp_ms, payload_len) = parse_bridge_header(&header)?;
    let mut bgra_bytes = vec![0u8; payload_len];
    reader.read_exact(&mut bgra_bytes).await.map_err(|e| {
        LexiGameError::Capture(format!("truncated PipeWire bridge BGRA payload: {e}"))
    })?;

    Ok(Some(PipeWireFrame {
        width,
        height,
        timestamp_ms,
        bgra_bytes,
    }))
}

/// Decodes the latest frame from a `pw_screencast_bridge.py --shm-ring` byte buffer (`LXGMSHM1`).
pub fn decode_shm_ring_latest(ring_bytes: &[u8]) -> Result<Option<(u64, PipeWireFrame)>> {
    if ring_bytes.len() < SHM_FILE_HEADER_LEN {
        return Err(LexiGameError::Capture(
            "SHM ring buffer shorter than 32-byte file header".into(),
        ));
    }
    if &ring_bytes[0..8] != SHM_RING_MAGIC {
        return Err(LexiGameError::Capture("invalid SHM ring magic".into()));
    }
    let version = u32::from_le_bytes(ring_bytes[8..12].try_into().unwrap());
    if version != SHM_RING_VERSION {
        return Err(LexiGameError::Capture(format!(
            "unsupported SHM ring version {version}"
        )));
    }
    let slot_count = u32::from_le_bytes(ring_bytes[12..16].try_into().unwrap()) as usize;
    let slot_stride = u32::from_le_bytes(ring_bytes[16..20].try_into().unwrap()) as usize;
    let latest_slot = u32::from_le_bytes(ring_bytes[20..24].try_into().unwrap()) as usize;
    let write_seq = u64::from_le_bytes(ring_bytes[24..32].try_into().unwrap());

    if write_seq == 0 {
        return Ok(None);
    }
    if slot_count < 2 || latest_slot >= slot_count || slot_stride < SHM_SLOT_HEADER_LEN {
        return Err(LexiGameError::Capture(
            "corrupt SHM ring header geometry".into(),
        ));
    }

    let slot_off = SHM_FILE_HEADER_LEN
        .checked_add(
            latest_slot
                .checked_mul(slot_stride)
                .ok_or_else(|| LexiGameError::Capture("SHM slot offset overflow".into()))?,
        )
        .ok_or_else(|| LexiGameError::Capture("SHM slot offset overflow".into()))?;
    let slot_end = slot_off
        .checked_add(slot_stride)
        .ok_or_else(|| LexiGameError::Capture("SHM slot end overflow".into()))?;
    if ring_bytes.len() < slot_end {
        return Err(LexiGameError::Capture(
            "SHM ring buffer truncated inside latest slot".into(),
        ));
    }

    let slot_hdr = &ring_bytes[slot_off..slot_off + SHM_SLOT_HEADER_LEN];
    let seq = u64::from_le_bytes(slot_hdr[0..8].try_into().unwrap());
    let timestamp_ms = u64::from_le_bytes(slot_hdr[8..16].try_into().unwrap());
    let width = u32::from_le_bytes(slot_hdr[16..20].try_into().unwrap());
    let height = u32::from_le_bytes(slot_hdr[20..24].try_into().unwrap());
    let byte_len = u32::from_le_bytes(slot_hdr[24..28].try_into().unwrap()) as usize;

    let expected_len = checked_bgra_len(width, height)?;
    if byte_len != expected_len || SHM_SLOT_HEADER_LEN + byte_len > slot_stride {
        return Err(LexiGameError::Capture(
            "SHM slot byte length mismatch".into(),
        ));
    }
    let payload_off = slot_off + SHM_SLOT_HEADER_LEN;
    let bgra_bytes = ring_bytes[payload_off..payload_off + byte_len].to_vec();
    Ok(Some((
        seq,
        PipeWireFrame {
            width,
            height,
            timestamp_ms,
            bgra_bytes,
        },
    )))
}

/// Resolves the `pw_screencast_bridge.py` helper path using `$LEXIGAME_PW_BRIDGE`
/// or standard relative/installed candidate locations.
pub fn resolve_bridge_script_path() -> Result<PathBuf> {
    if let Some(env_path) = std::env::var_os("LEXIGAME_PW_BRIDGE") {
        if !env_path.is_empty() {
            let p = PathBuf::from(env_path);
            if p.is_file() {
                return Ok(p);
            }
            return Err(LexiGameError::Capture(format!(
                "LEXIGAME_PW_BRIDGE points to missing file: {}",
                p.display()
            )));
        }
    }

    let mut candidates = vec![
        PathBuf::from("helpers/pw_screencast_bridge.py"),
        PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../helpers/pw_screencast_bridge.py"
        )),
        PathBuf::from("/usr/share/lexigame/helpers/pw_screencast_bridge.py"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("helpers/pw_screencast_bridge.py"));
            candidates.push(dir.join("../share/lexigame/helpers/pw_screencast_bridge.py"));
        }
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(LexiGameError::Capture(
        "pw_screencast_bridge.py not found (set LEXIGAME_PW_BRIDGE)".into(),
    ))
}

/// Resolves the Python 3 interpreter (`$LEXIGAME_PYTHON` -> `/usr/bin/python3` -> `python3`).
pub fn resolve_python_executable() -> PathBuf {
    if let Some(py) = std::env::var_os("LEXIGAME_PYTHON") {
        if !py.is_empty() {
            return PathBuf::from(py);
        }
    }
    let sys_py = Path::new("/usr/bin/python3");
    if sys_py.is_file() {
        sys_py.to_path_buf()
    } else {
        PathBuf::from("python3")
    }
}

#[cfg(target_os = "linux")]
pub mod linux_spawn {
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::sync::Arc;

    use parking_lot::RwLock;
    use tokio::process::Child;
    use tokio::sync::Notify;

    use super::*;

    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;

    unsafe extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }

    /// Active background `pw_screencast_bridge.py` child process maintaining the latest
    /// decoded `BGRA8` frame in memory.
    pub struct PipeWireBridgeProcess {
        child: Child,
        _pipewire_fd: Option<OwnedFd>,
        latest_frame: Arc<RwLock<Option<PipeWireFrame>>>,
        frame_notify: Arc<Notify>,
        reader_task: tokio::task::JoinHandle<()>,
    }

    impl PipeWireBridgeProcess {
        /// Spawns `helpers/pw_screencast_bridge.py` for an open PipeWire remote `OwnedFd`
        /// (clearing `FD_CLOEXEC` only in the forked child via `pre_exec`) and `node_id`.
        pub fn spawn_pipewire(
            pipewire_fd: OwnedFd,
            node_id: u32,
            max_fps: f64,
            crop: Option<(i32, i32, u32, u32)>,
        ) -> Result<Self> {
            let script = resolve_bridge_script_path()?;
            let python = resolve_python_executable();
            let raw_fd = pipewire_fd.as_raw_fd();

            let mut cmd = std::process::Command::new(python);
            cmd.arg(script)
                .arg("--source")
                .arg("pipewire")
                .arg("--fd")
                .arg(raw_fd.to_string())
                .arg("--node-id")
                .arg(node_id.to_string())
                .arg("--max-fps")
                .arg(format!("{max_fps:.2}"))
                .arg("--output")
                .arg("-");

            if let Some((x, y, w, h)) = crop {
                cmd.arg("--crop")
                    .arg(format!("{},{},{},{}", x.max(0), y.max(0), w, h));
            }

            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            // SAFETY: Clearing FD_CLOEXEC inside pre_exec affects only the forked child
            // process immediately prior to exec, keeping parent FD_CLOEXEC hygiene intact.
            unsafe {
                cmd.pre_exec(move || {
                    let flags = fcntl(raw_fd, F_GETFD);
                    if flags < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if fcntl(raw_fd, F_SETFD, flags & !FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }

            Self::start_tokio_child(cmd, Some(pipewire_fd))
        }

        /// Spawns `helpers/pw_screencast_bridge.py --source videotestsrc` for offline testing.
        pub fn spawn_videotestsrc(
            width: u32,
            height: u32,
            max_frames: usize,
            crop: Option<(i32, i32, u32, u32)>,
        ) -> Result<Self> {
            let script = resolve_bridge_script_path()?;
            let python = resolve_python_executable();

            let mut cmd = std::process::Command::new(python);
            cmd.arg(script)
                .arg("--source")
                .arg("videotestsrc")
                .arg("--test-size")
                .arg(format!("{width}x{height}"))
                .arg("--max-frames")
                .arg(max_frames.to_string())
                .arg("--max-fps")
                .arg("0")
                .arg("--output")
                .arg("-");

            if let Some((x, y, w, h)) = crop {
                cmd.arg("--crop")
                    .arg(format!("{},{},{},{}", x.max(0), y.max(0), w, h));
            }

            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            Self::start_tokio_child(cmd, None)
        }

        fn start_tokio_child(
            std_cmd: std::process::Command,
            pipewire_fd: Option<OwnedFd>,
        ) -> Result<Self> {
            let mut tokio_cmd = tokio::process::Command::from(std_cmd);
            let mut child = tokio_cmd.spawn().map_err(|e| {
                LexiGameError::Capture(format!("failed to spawn pw_screencast_bridge.py: {e}"))
            })?;

            let mut stdout = child.stdout.take().ok_or_else(|| {
                LexiGameError::Capture("pw_screencast_bridge stdout pipe missing".into())
            })?;
            let stderr = child.stderr.take();

            if let Some(mut err_stream) = stderr {
                tokio::spawn(async move {
                    use tokio::io::AsyncReadExt;
                    let mut buf = Vec::new();
                    let _ = err_stream.read_to_end(&mut buf).await;
                    if !buf.is_empty() {
                        let msg = String::from_utf8_lossy(&buf);
                        tracing::debug!(stderr = %msg.trim(), "pw_screencast_bridge stderr");
                    }
                });
            }

            let latest_frame = Arc::new(RwLock::new(None));
            let frame_notify = Arc::new(Notify::new());
            let latest_clone = Arc::clone(&latest_frame);
            let notify_clone = Arc::clone(&frame_notify);

            let reader_task = tokio::spawn(async move {
                loop {
                    match read_bridge_frame_async(&mut stdout).await {
                        Ok(Some(frame)) => {
                            *latest_clone.write() = Some(frame);
                            notify_clone.notify_waiters();
                        }
                        Ok(None) => break,
                        Err(err) => {
                            tracing::warn!(error = %err, "pw_screencast_bridge stream ended");
                            break;
                        }
                    }
                }
            });

            Ok(Self {
                child,
                _pipewire_fd: pipewire_fd,
                latest_frame,
                frame_notify,
                reader_task,
            })
        }

        /// Returns a clone of the most recently decoded frame, waiting up to `timeout`
        /// if no frame has arrived yet.
        pub async fn latest_or_wait(&self, timeout: std::time::Duration) -> Result<PipeWireFrame> {
            if let Some(frame) = self.latest_frame.read().clone() {
                return Ok(frame);
            }
            let _ = tokio::time::timeout(timeout, self.frame_notify.notified()).await;
            self.latest_frame.read().clone().ok_or_else(|| {
                LexiGameError::Capture("timed out waiting for PipeWire bridge frame".into())
            })
        }

        /// Terminates the bridge process cleanly.
        pub async fn stop(mut self) -> Result<()> {
            self.reader_task.abort();
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
            Ok(())
        }
    }
}

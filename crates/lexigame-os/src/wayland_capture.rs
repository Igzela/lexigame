//! Linux Wayland ScreenCast (`ashpd 0.14`) + PipeWire GStreamer bridge
//! (`helpers/pw_screencast_bridge.py`) + one-shot `spectacle` / `Portal Screenshot` snip fallback.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::screenshot::Screenshot;
use ashpd::desktop::{PersistMode, ResponseError};
use ashpd::Error as AshpdError;
use async_trait::async_trait;
use lexigame_types::{
    CaptureBackend, CaptureFrame, CaptureStatus, LexiGameError, NormalizedRect, Result,
    ScreenRectPx, SourceMode,
};
use parking_lot::Mutex;

use crate::pipewire_bridge::linux_spawn::PipeWireBridgeProcess;
use crate::pipewire_bridge::{read_bridge_frame_sync, resolve_python_executable, PipeWireFrame};
use crate::pixel::{apply_self_exclusion_mask, crop_bgra8};

static SNIP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Wayland `xdg-desktop-portal` `ScreenCast` + PipeWire bridge capture backend.
pub struct WaylandCaptureBackend {
    status: CaptureStatus,
    source_mode: SourceMode,
    restore_token: Option<String>,
    stream_is_monitor: bool,
    monitor_id: String,
    dpi_scale: f64,
    frame_counter: u64,
    max_fps: f64,
    bridge: Option<PipeWireBridgeProcess>,
    self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>,
}

impl WaylandCaptureBackend {
    pub fn new(
        restore_token: Option<String>,
        dpi_scale: f64,
        self_overlay_rect: Arc<Mutex<Option<ScreenRectPx>>>,
    ) -> Self {
        Self {
            status: CaptureStatus::Idle,
            source_mode: SourceMode::SubtitleWatch,
            restore_token,
            stream_is_monitor: true,
            monitor_id: "wayland:portal".to_string(),
            dpi_scale: dpi_scale.max(0.25),
            frame_counter: 0,
            max_fps: 8.0,
            bridge: None,
            self_overlay_rect,
        }
    }

    pub fn set_dpi_scale(&mut self, dpi_scale: f64) {
        self.dpi_scale = dpi_scale.max(0.25);
    }

    fn finalize_frame(
        &mut self,
        raw: PipeWireFrame,
        roi_norm: Option<NormalizedRect>,
    ) -> Result<CaptureFrame> {
        let (rect, bgra_bytes) = crop_bgra8(raw.width, raw.height, &raw.bgra_bytes, roi_norm)?;
        self.frame_counter += 1;

        let mut frame = CaptureFrame {
            frame_id: self.frame_counter,
            timestamp_ms: raw.timestamp_ms,
            source_mode: self.source_mode,
            monitor_id: self.monitor_id.clone(),
            dpi_scale: self.dpi_scale,
            screen_rect_px: rect,
            width: rect.w,
            height: rect.h,
            bgra_bytes,
        };

        if self.stream_is_monitor {
            let self_rect = *self.self_overlay_rect.lock();
            apply_self_exclusion_mask(&mut frame, self_rect);
        }

        if frame.is_near_black() {
            self.status = CaptureStatus::DrmBlackFrame;
        } else {
            self.status = CaptureStatus::Active;
        }
        Ok(frame)
    }

    /// One-shot snip fallback when ScreenCast isn't active (`spectacle -b -n -o` -> Portal Screenshot).
    async fn grab_one_shot_snip(&mut self) -> Result<PipeWireFrame> {
        let seq = SNIP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_png =
            std::env::temp_dir().join(format!("lexigame-snip-{}-{seq}.png", std::process::id()));

        // 1. Try KDE Spectacle non-interactive background capture if available.
        if let Ok(output) = tokio::process::Command::new("spectacle")
            .arg("-b")
            .arg("-n")
            .arg("-o")
            .arg(&temp_png)
            .output()
            .await
        {
            if output.status.success() && temp_png.is_file() {
                let decoded = decode_image_to_bgra8_via_python(&temp_png).await;
                let _ = std::fs::remove_file(&temp_png);
                if let Ok(frame) = decoded {
                    self.monitor_id = "wayland:spectacle".to_string();
                    self.stream_is_monitor = true;
                    return Ok(frame);
                }
            }
        }
        let _ = std::fs::remove_file(&temp_png);

        // 2. Fall back to `org.freedesktop.portal.Screenshot`.
        let request = Screenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await
            .map_err(map_ashpd_capture_error)?;
        let response = request.response().map_err(|e| {
            if is_cancelled(&e) {
                self.status = CaptureStatus::PortalCancelled;
            }
            map_ashpd_capture_error(e)
        })?;
        let uri_str = response.uri().as_str();
        let path_str = uri_str.strip_prefix("file://").ok_or_else(|| {
            LexiGameError::Capture(format!("unsupported Screenshot URI scheme: {uri_str}"))
        })?;
        self.monitor_id = "wayland:portal_screenshot".to_string();
        self.stream_is_monitor = true;
        decode_image_to_bgra8_via_python(Path::new(path_str)).await
    }
}

#[async_trait]
impl CaptureBackend for WaylandCaptureBackend {
    fn name(&self) -> &'static str {
        "ashpd_screencast_pw_bridge"
    }

    async fn start(
        &mut self,
        source_mode: SourceMode,
        _roi_norm: Option<NormalizedRect>,
    ) -> Result<()> {
        self.stop().await?;
        self.source_mode = source_mode;

        let proxy = Screencast::new().await.map_err(map_ashpd_capture_error)?;
        let session = proxy
            .create_session(Default::default())
            .await
            .map_err(map_ashpd_capture_error)?;

        let mut opts = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_cursor_mode(CursorMode::METADATA)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_multiple(false);
        if let Some(tok) = self.restore_token.as_deref() {
            opts = opts.set_restore_token(Some(tok));
        }

        proxy
            .select_sources(&session, opts)
            .await
            .map_err(map_ashpd_capture_error)?
            .response()
            .map_err(map_ashpd_capture_error)?;

        let streams = proxy
            .start(&session, None, StartCastOptions::default())
            .await
            .map_err(map_ashpd_capture_error)?
            .response()
            .map_err(|e| {
                if is_cancelled(&e) {
                    self.status = CaptureStatus::PortalCancelled;
                } else {
                    self.status = CaptureStatus::PermissionRequired;
                }
                map_ashpd_capture_error(e)
            })?;

        if let Some(tok) = streams.restore_token() {
            self.restore_token = Some(tok.to_string());
        }

        let stream = streams.streams().first().ok_or_else(|| {
            self.status = CaptureStatus::PortalCancelled;
            LexiGameError::Capture("ScreenCast portal returned zero streams".into())
        })?;

        let node_id = stream.pipe_wire_node_id();
        self.stream_is_monitor = stream
            .source_type()
            .map(|t| !t.contains(SourceType::WINDOW) || t.contains(SourceType::MONITOR))
            .unwrap_or(true);
        self.monitor_id = stream
            .id()
            .map(|id| format!("pw:{id}"))
            .unwrap_or_else(|| format!("pw:{node_id}"));

        let pw_fd = proxy
            .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
            .await
            .map_err(map_ashpd_capture_error)?;

        let bridge = PipeWireBridgeProcess::spawn_pipewire(pw_fd, node_id, self.max_fps, None)?;
        self.bridge = Some(bridge);
        self.status = CaptureStatus::Active;
        Ok(())
    }

    async fn grab_frame(&mut self, roi_norm: Option<NormalizedRect>) -> Result<CaptureFrame> {
        if let Some(bridge) = &self.bridge {
            match bridge.latest_or_wait(Duration::from_millis(1200)).await {
                Ok(raw) => return self.finalize_frame(raw, roi_norm),
                Err(err) if self.source_mode != SourceMode::SubtitleWatch => {
                    tracing::warn!(error = %err, "PipeWire stream stalled on snip; falling back to one-shot screenshot");
                }
                Err(err) => {
                    self.status = CaptureStatus::AccessLost;
                    return Err(err);
                }
            }
        }

        if self.source_mode != SourceMode::SubtitleWatch {
            let raw = self.grab_one_shot_snip().await?;
            return self.finalize_frame(raw, roi_norm);
        }

        Err(LexiGameError::Capture(
            "Wayland ScreenCast session has not been started".into(),
        ))
    }

    async fn stop(&mut self) -> Result<()> {
        if let Some(bridge) = self.bridge.take() {
            bridge.stop().await?;
        }
        self.status = CaptureStatus::Idle;
        Ok(())
    }

    fn status(&self) -> CaptureStatus {
        self.status
    }

    fn restore_token(&self) -> Option<&str> {
        self.restore_token.as_deref()
    }
}

fn is_cancelled(err: &AshpdError) -> bool {
    matches!(err, AshpdError::Response(ResponseError::Cancelled))
}

fn map_ashpd_capture_error(err: AshpdError) -> LexiGameError {
    LexiGameError::Capture(format!("xdg-desktop-portal error: {err}"))
}

/// Decodes a screenshot image file (e.g. PNG from Spectacle or Portal Screenshot)
/// into a [`PipeWireFrame`] using `/usr/bin/python3` (`GdkPixbuf` or `cv2`) so
/// `lexigame-os` needs zero C image-codec build headers.
async fn decode_image_to_bgra8_via_python(path: &Path) -> Result<PipeWireFrame> {
    let py = resolve_python_executable();
    let script = r#"
import struct, sys, time
path = sys.argv[1]
ts_ms = int(time.monotonic_ns() // 1_000_000)
try:
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    pb = GdkPixbuf.Pixbuf.new_from_file(path)
    if not pb.get_has_alpha():
        pb = pb.add_alpha(False, 0, 0, 0)
    w, h, stride = pb.get_width(), pb.get_height(), pb.get_rowstride()
    raw = pb.get_pixels()
    out = bytearray(w * h * 4)
    for y in range(h):
        row = raw[y * stride : y * stride + w * 4]
        dst_off = y * w * 4
        for x in range(w):
            s = x * 4
            d = dst_off + x * 4
            out[d] = row[s + 2]
            out[d + 1] = row[s + 1]
            out[d + 2] = row[s]
            out[d + 3] = row[s + 3]
except Exception:
    import cv2
    img = cv2.imread(path, cv2.IMREAD_UNCHANGED)
    if img is None:
        sys.exit(2)
    if img.ndim == 2:
        img = cv2.cvtColor(img, cv2.COLOR_GRAY2BGRA)
    elif img.shape[2] == 3:
        img = cv2.cvtColor(img, cv2.COLOR_BGR2BGRA)
    h, w = img.shape[:2]
    out = img.tobytes()
sys.stdout.buffer.write(struct.pack("<IIQ", w, h, ts_ms))
sys.stdout.buffer.write(out)
"#;
    let out = tokio::process::Command::new(py)
        .arg("-c")
        .arg(script)
        .arg(path)
        .output()
        .await?;
    if !out.status.success() {
        return Err(LexiGameError::Capture(format!(
            "failed to decode screenshot image {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let mut cursor = std::io::Cursor::new(&out.stdout);
    let mut frame = read_bridge_frame_sync(&mut cursor)?
        .ok_or_else(|| LexiGameError::Capture("screenshot decoder produced empty frame".into()))?;
    if frame.timestamp_ms == 0 {
        frame.timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
    }
    Ok(frame)
}

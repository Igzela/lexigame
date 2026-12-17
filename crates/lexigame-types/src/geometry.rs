use serde::{Deserialize, Serialize};

/// Canonical capture source mode unified across Rust, UI, and SQLite (Seam 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceMode {
    SubtitleWatch,
    ScreenSnip,
    CursorSnip,
}

/// Canonical pixel layout carried by `CaptureFrame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    #[default]
    Bgra8,
    Rgba8,
}

/// Rectangle in physical screen/buffer pixels relative to the capture target origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScreenRectPx {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl ScreenRectPx {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// Returns `true` if `self` and `other` have a non-empty pixel intersection.
    pub fn overlaps(&self, other: &Self) -> bool {
        let ax2 = self.x.saturating_add_unsigned(self.w);
        let ay2 = self.y.saturating_add_unsigned(self.h);
        let bx2 = other.x.saturating_add_unsigned(other.w);
        let by2 = other.y.saturating_add_unsigned(other.h);
        self.x < bx2 && other.x < ax2 && self.y < by2 && other.y < ay2
    }
}

/// Resolution-independent `[0.0, 1.0]` normalized rectangle relative to captured
/// target physical dimensions `(W_phys, H_phys)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormalizedRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Clamps origin and extent strictly inside `[0.0, 1.0]`.
    pub fn clamped(self) -> Self {
        let x = self.x.clamp(0.0, 1.0);
        let y = self.y.clamp(0.0, 1.0);
        let w = self.w.clamp(0.0, 1.0 - x);
        let h = self.h.clamp(0.0, 1.0 - y);
        Self { x, y, w, h }
    }

    /// Converts normalized coordinates into physical pixels within `(frame_w, frame_h)`.
    pub fn to_physical(&self, frame_w: u32, frame_h: u32) -> ScreenRectPx {
        let c = self.clamped();
        let x = ((c.x as f64) * (frame_w as f64)).round() as i32;
        let y = ((c.y as f64) * (frame_h as f64)).round() as i32;
        let w = ((c.w as f64) * (frame_w as f64)).round().max(0.0) as u32;
        let h = ((c.h as f64) * (frame_h as f64)).round().max(0.0) as u32;
        ScreenRectPx { x, y, w, h }
    }

    /// Converts a physical rectangle inside `(frame_w, frame_h)` into normalized `[0.0, 1.0]` ratios.
    pub fn from_physical(rect: ScreenRectPx, frame_w: u32, frame_h: u32) -> Self {
        if frame_w == 0 || frame_h == 0 {
            return Self::new(0.0, 0.0, 0.0, 0.0);
        }
        Self {
            x: (rect.x.max(0) as f32) / (frame_w as f32),
            y: (rect.y.max(0) as f32) / (frame_h as f32),
            w: (rect.w as f32) / (frame_w as f32),
            h: (rect.h as f32) / (frame_h as f32),
        }
        .clamped()
    }
}

/// Converts a logical coordinate `x_log` on a monitor with origin `monitor_origin_log`
/// and fractional scale `dpi_scale` (`physical_px / logical_px`) into physical pixels.
pub fn logical_to_physical(x_log: f64, monitor_origin_log: f64, dpi_scale: f64) -> i32 {
    ((x_log - monitor_origin_log) * dpi_scale).round() as i32
}

/// Converts a logical width/height `extent_log` using `dpi_scale` into physical pixels.
pub fn logical_extent_to_physical(extent_log: f64, dpi_scale: f64) -> u32 {
    (extent_log * dpi_scale).round().max(0.0) as u32
}

/// Canonical captured frame handed from `lexigame-os` to `lexigame-ocr` (Seam 2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureFrame {
    pub frame_id: u64,
    pub timestamp_ms: u64,
    pub source_mode: SourceMode,
    pub monitor_id: String,
    /// `physical_px / logical_px` (e.g., `1.5` on 1080p KDE 150% fractional scaling).
    pub dpi_scale: f64,
    /// ROI origin and extent in physical pixels.
    pub screen_rect_px: ScreenRectPx,
    pub width: u32,
    pub height: u32,
    /// Always normalized to BGRA8 SDR, stride = `width * 4`.
    pub bgra_bytes: Vec<u8>,
}

impl CaptureFrame {
    /// Expected byte length for `width * height * 4`.
    pub fn expected_byte_len(&self) -> usize {
        (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4)
    }

    /// Computes sampled Rec.601 luminance `(mean, stddev)` for DRM/HDCP black-frame diagnostics.
    pub fn luma_stats(&self) -> (f64, f64) {
        let pixel_count = (self.width as usize).saturating_mul(self.height as usize);
        if pixel_count == 0 || self.bgra_bytes.len() < pixel_count * 4 {
            return (0.0, 0.0);
        }

        // Stride sampling keeps this < 0.2 ms even on 4K snips.
        let stride_pixels = (pixel_count / 2048).max(1);
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut n = 0_usize;

        for idx in (0..pixel_count).step_by(stride_pixels) {
            let off = idx * 4;
            let b = self.bgra_bytes[off] as f64;
            let g = self.bgra_bytes[off + 1] as f64;
            let r = self.bgra_bytes[off + 2] as f64;
            let luma = 0.114 * b + 0.587 * g + 0.299 * r;
            sum += luma;
            sum_sq += luma * luma;
            n += 1;
        }

        if n == 0 {
            return (0.0, 0.0);
        }
        let mean = sum / (n as f64);
        let var = (sum_sq / (n as f64) - mean * mean).max(0.0);
        (mean, var.sqrt())
    }

    /// Returns `true` when the frame exhibits near-black zero-variance characteristics
    /// (`mean < 16.0 && stddev < 1.0`), indicating HDCP/DRM/Exclusive-Fullscreen occlusion.
    pub fn is_near_black(&self) -> bool {
        let (mean, stddev) = self.luma_stats();
        mean < 16.0 && stddev < 1.0
    }
}

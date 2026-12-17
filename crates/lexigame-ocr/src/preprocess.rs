//! Dual-track game frame preprocessing (`fast_image_resize` + `imageproc` + `image`)
//! and DRM/HDCP black-frame diagnostics.

use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage};
use imageproc::contrast::stretch_contrast;
use imageproc::morphology::{grayscale_close, grayscale_open, Mask};
use lexigame_types::{
    CaptureFrame, FontProfile, LexiGameError, NormalizedRect, Result, ScreenRectPx, SourceMode,
};
use serde::{Deserialize, Serialize};

/// Border padding strategy applied before DBNet inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderFillMode {
    #[default]
    EdgeReplicate,
    MedianBorder,
}

/// Configuration for Track A (non-destructive PP-OCR) & Track B (rescue) preprocessing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreprocessConfig {
    pub font_profile: FontProfile,
    /// Minimum glyph height threshold below which Lanczos3/Nearest upscaling triggers (default `24`).
    pub min_text_height_px: u32,
    /// Optional explicit text height hint in source ROI pixels.
    pub estimated_text_height_px: Option<u32>,
    /// Max dimension cap in `SubtitleWatch` mode (default `960`).
    pub max_side_watch: u32,
    /// Max dimension cap in `ScreenSnip` / `CursorSnip` mode (default `1600`).
    pub max_side_snip: u32,
    /// Border padding on all 4 sides in pixels (default `20`).
    pub border_pad_px: u32,
    pub border_fill: BorderFillMode,
    /// Global luminance spread `P95 - P05` threshold below which LAB CLAHE triggers (default `85.0`).
    pub clahe_delta_l_threshold: f32,
    pub clahe_clip_limit: f32,
    pub clahe_grid_size: (usize, usize),
    pub force_clahe: bool,
}

impl Default for PreprocessConfig {
    fn default() -> Self {
        Self {
            font_profile: FontProfile::Auto,
            min_text_height_px: 24,
            estimated_text_height_px: None,
            max_side_watch: 960,
            max_side_snip: 1600,
            border_pad_px: 20,
            border_fill: BorderFillMode::EdgeReplicate,
            clahe_delta_l_threshold: 85.0,
            clahe_clip_limit: 2.0,
            clahe_grid_size: (8, 8),
            force_clahe: false,
        }
    }
}

/// Explicit frame health diagnostic for DRM/HDCP or empty capture frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameGuardStatus {
    Valid {
        mean_luma: f64,
        stddev_luma: f64,
    },
    DrmOrEmptyFrame {
        mean_luma: f64,
        stddev_luma: f64,
        is_empty: bool,
    },
}

impl FrameGuardStatus {
    pub fn is_drm_or_empty(&self) -> bool {
        matches!(self, Self::DrmOrEmptyFrame { .. })
    }
}

/// Evaluates whether a `CaptureFrame` is empty, truncated, or HDCP/DRM black-occluded (`stddev < 1.0`).
pub fn diagnose_frame(frame: &CaptureFrame) -> FrameGuardStatus {
    let expected = frame.expected_byte_len();
    if frame.width == 0 || frame.height == 0 || expected == 0 || frame.bgra_bytes.len() < expected {
        return FrameGuardStatus::DrmOrEmptyFrame {
            mean_luma: 0.0,
            stddev_luma: 0.0,
            is_empty: true,
        };
    }

    let (mean_luma, stddev_luma) = frame.luma_stats();
    if stddev_luma < 1.0 {
        FrameGuardStatus::DrmOrEmptyFrame {
            mean_luma,
            stddev_luma,
            is_empty: false,
        }
    } else {
        FrameGuardStatus::Valid {
            mean_luma,
            stddev_luma,
        }
    }
}

/// Enforces the DRM/HDCP black-frame guard (`stddev < 1.0`) and returns `Err(LexiGameError::DrmProtected)`
/// or `Err(LexiGameError::Capture(...))` on invalid/empty frames.
pub fn guard_frame(frame: &CaptureFrame) -> Result<FrameGuardStatus> {
    let status = diagnose_frame(frame);
    match &status {
        FrameGuardStatus::Valid { .. } => Ok(status),
        FrameGuardStatus::DrmOrEmptyFrame { is_empty: true, .. } => Err(LexiGameError::Capture(
            "empty or truncated BGRA capture frame".to_owned(),
        )),
        FrameGuardStatus::DrmOrEmptyFrame {
            is_empty: false,
            mean_luma,
            stddev_luma,
        } => {
            tracing::debug!(
                mean_luma,
                stddev_luma,
                "DRM/HDCP or uniform blank frame rejected (stddev < 1.0)"
            );
            Err(LexiGameError::DrmProtected)
        }
    }
}

/// Scaling algorithm actually chosen during Track A normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppliedScaleMode {
    None,
    IntegerNearest,
    Lanczos3,
}

/// Invertible spatial mapping between source ROI/frame pixels and preprocessed image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PreprocessTransform {
    pub crop_origin_x: u32,
    pub crop_origin_y: u32,
    pub source_roi_w: u32,
    pub source_roi_h: u32,
    pub full_frame_w: u32,
    pub full_frame_h: u32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub pad_left: u32,
    pub pad_top: u32,
    pub processed_w: u32,
    pub processed_h: u32,
}

impl PreprocessTransform {
    /// Maps a bounding box `(x, y, w, h)` in preprocessed padded coordinates back to
    /// full-frame physical pixel coordinates `(fx, fy, fw, fh)`.
    pub fn map_box_to_frame_px(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let sx = self.scale_x.max(f32::EPSILON);
        let sy = self.scale_y.max(f32::EPSILON);
        let unpadded_x = (x - self.pad_left as f32) / sx;
        let unpadded_y = (y - self.pad_top as f32) / sy;
        let unpadded_w = w / sx;
        let unpadded_h = h / sy;

        let fx = (self.crop_origin_x as f32 + unpadded_x).clamp(0.0, self.full_frame_w as f32);
        let fy = (self.crop_origin_y as f32 + unpadded_y).clamp(0.0, self.full_frame_h as f32);
        let max_w = (self.full_frame_w as f32 - fx).max(0.0);
        let max_h = (self.full_frame_h as f32 - fy).max(0.0);
        let fw = unpadded_w.clamp(0.0, max_w);
        let fh = unpadded_h.clamp(0.0, max_h);
        (fx, fy, fw, fh)
    }

    /// Maps a bounding box `(x, y, w, h)` in preprocessed padded coordinates directly
    /// to normalized `[0.0, 1.0]` coordinates relative to the full `CaptureFrame`.
    pub fn map_box_to_norm(&self, x: f32, y: f32, w: f32, h: f32) -> NormalizedRect {
        if self.full_frame_w == 0 || self.full_frame_h == 0 {
            return NormalizedRect::new(0.0, 0.0, 0.0, 0.0);
        }
        let (fx, fy, fw, fh) = self.map_box_to_frame_px(x, y, w, h);
        NormalizedRect::new(
            fx / self.full_frame_w as f32,
            fy / self.full_frame_h as f32,
            fw / self.full_frame_w as f32,
            fh / self.full_frame_h as f32,
        )
        .clamped()
    }
}

/// Metadata summarizing decisions made by Track A preprocessing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreprocessMeta {
    pub guard_status: FrameGuardStatus,
    pub scale_mode: AppliedScaleMode,
    pub integer_scale_factor: u32,
    pub estimated_text_height_px: u32,
    pub delta_luma_p95_p05: f32,
    pub clahe_applied: bool,
}

/// Output of Track A preprocessing ready for DBNet/SVTR or backend OCR.
#[derive(Debug, Clone)]
pub struct PreprocessedFrame {
    pub rgb: RgbImage,
    pub transform: PreprocessTransform,
    pub meta: PreprocessMeta,
}

impl PreprocessedFrame {
    /// Converts the preprocessed RGB image into an interleaved `BGR` byte buffer `[B, G, R, ...]`.
    pub fn to_bgr_bytes(&self) -> Vec<u8> {
        let raw = self.rgb.as_raw();
        let mut out = Vec::with_capacity(raw.len());
        for px in raw.chunks_exact(3) {
            out.push(px[2]);
            out.push(px[1]);
            out.push(px[0]);
        }
        out
    }
}

/// Output variants from Track B rescue preprocessing for low-confidence retries / Tesseract.
#[derive(Debug, Clone)]
pub struct RescueVariants {
    /// Max-channel luminance (`max(R, G, B)`) preserving colored cyan/gold/red HUD text.
    pub max_rgb_luma: GrayImage,
    /// White Top-Hat (`luma - open(luma)`) isolating bright text strokes over bright backgrounds.
    pub white_top_hat: GrayImage,
    /// Black-Hat (`close(luma) - luma`) isolating dark ink on bright parchment.
    pub black_hat: GrayImage,
    /// Polarity-normalized & contrast-stretched grayscale for Tesseract fallback.
    pub tesseract_luma: GrayImage,
    /// Pseudo-RGB image built from `white_top_hat` blended with `max_rgb_luma` for ONNX retry.
    pub rescue_rgb: RgbImage,
    pub inverted_for_tesseract: bool,
}

/// Extracts an ROI (or full frame if `roi` is `None`) from `BGRA8` into an `RgbImage`
/// plus clamped crop origin/dimensions.
pub fn bgra_frame_to_rgb(
    frame: &CaptureFrame,
    roi: Option<ScreenRectPx>,
) -> Result<(RgbImage, (u32, u32, u32, u32))> {
    let expected = frame.expected_byte_len();
    if frame.width == 0 || frame.height == 0 || frame.bgra_bytes.len() < expected {
        return Err(LexiGameError::Capture(
            "invalid or truncated BGRA capture buffer".to_owned(),
        ));
    }

    let (cx, cy, cw, ch) = match roi {
        Some(r) => {
            let x0 = r.x.max(0) as u32;
            let y0 = r.y.max(0) as u32;
            if x0 >= frame.width || y0 >= frame.height || r.w == 0 || r.h == 0 {
                return Err(LexiGameError::Config(
                    "ROI lies outside capture frame bounds or has zero area".to_owned(),
                ));
            }
            let w = r.w.min(frame.width - x0);
            let h = r.h.min(frame.height - y0);
            (x0, y0, w, h)
        }
        None => (0, 0, frame.width, frame.height),
    };

    let mut rgb_bytes = Vec::with_capacity((cw as usize) * (ch as usize) * 3);
    let stride = (frame.width as usize) * 4;
    for row in cy..(cy + ch) {
        let row_off = (row as usize) * stride;
        let start = row_off + (cx as usize) * 4;
        let end = start + (cw as usize) * 4;
        for bgra in frame.bgra_bytes[start..end].chunks_exact(4) {
            rgb_bytes.push(bgra[2]);
            rgb_bytes.push(bgra[1]);
            rgb_bytes.push(bgra[0]);
        }
    }

    let img = RgbImage::from_raw(cw, ch, rgb_bytes)
        .ok_or_else(|| LexiGameError::Ocr("failed to build RgbImage from BGRA crop".to_owned()))?;
    Ok((img, (cx, cy, cw, ch)))
}

/// Converts an `image::DynamicImage` (e.g., loaded from PNG fixtures) into a canonical `BGRA8` `CaptureFrame`.
pub fn dynamic_image_to_capture_frame(
    img: &DynamicImage,
    frame_id: u64,
    timestamp_ms: u64,
    source_mode: SourceMode,
) -> CaptureFrame {
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let raw = rgba.as_raw();
    let mut bgra_bytes = Vec::with_capacity(raw.len());
    for px in raw.chunks_exact(4) {
        bgra_bytes.push(px[2]);
        bgra_bytes.push(px[1]);
        bgra_bytes.push(px[0]);
        bgra_bytes.push(px[3]);
    }

    CaptureFrame {
        frame_id,
        timestamp_ms,
        source_mode,
        monitor_id: "fixture".to_owned(),
        dpi_scale: 1.0,
        screen_rect_px: ScreenRectPx::new(0, 0, width, height),
        width,
        height,
        bgra_bytes,
    }
}

/// Runs Track A non-destructive preprocessing:
/// 1. DRM/HDCP guard (`stddev < 1.0`)
/// 2. ROI crop & BGRA8 -> RGB8 conversion
/// 3. Integer Nearest-Neighbor (pixel fonts) or Lanczos3 upscaling (`text_height < 24 px`)
/// 4. 20 px edge-replicated / median border padding
/// 5. Conditional CIE `L*a*b*` CLAHE when `P95(L) - P05(L) < 85`
pub fn preprocess_track_a(
    frame: &CaptureFrame,
    roi: Option<ScreenRectPx>,
    config: &PreprocessConfig,
) -> Result<PreprocessedFrame> {
    let guard_status = guard_frame(frame)?;
    let (cropped_rgb, (crop_x, crop_y, roi_w, roi_h)) = bgra_frame_to_rgb(frame, roi)?;

    let max_side = match frame.source_mode {
        SourceMode::SubtitleWatch => config.max_side_watch,
        SourceMode::ScreenSnip | SourceMode::CursorSnip => config.max_side_snip,
    }
    .max(64);

    let est_text_h = config
        .estimated_text_height_px
        .unwrap_or_else(|| estimate_text_height_px(&cropped_rgb));

    let use_pixel_mode = match config.font_profile {
        FontProfile::Pixel => true,
        FontProfile::AntiAliased => false,
        FontProfile::Auto => looks_like_pixel_art(&cropped_rgb),
    };

    let (scaled_rgb, scale_mode, int_scale) = scale_for_ocr(
        &cropped_rgb,
        use_pixel_mode,
        est_text_h,
        config.min_text_height_px,
        max_side,
    )?;

    let scale_x = (scaled_rgb.width() as f32) / (roi_w as f32);
    let scale_y = (scaled_rgb.height() as f32) / (roi_h as f32);

    let pad = config.border_pad_px;
    let padded_rgb = pad_rgb_image(&scaled_rgb, pad, config.border_fill);

    let delta_l = measure_luma_spread_p95_p05(&padded_rgb);
    let (final_rgb, clahe_applied) =
        if config.force_clahe || delta_l < config.clahe_delta_l_threshold {
            (
                apply_lab_clahe(&padded_rgb, config.clahe_clip_limit, config.clahe_grid_size),
                true,
            )
        } else {
            (padded_rgb, false)
        };

    let transform = PreprocessTransform {
        crop_origin_x: crop_x,
        crop_origin_y: crop_y,
        source_roi_w: roi_w,
        source_roi_h: roi_h,
        full_frame_w: frame.width,
        full_frame_h: frame.height,
        scale_x,
        scale_y,
        pad_left: pad,
        pad_top: pad,
        processed_w: final_rgb.width(),
        processed_h: final_rgb.height(),
    };

    Ok(PreprocessedFrame {
        rgb: final_rgb,
        transform,
        meta: PreprocessMeta {
            guard_status,
            scale_mode,
            integer_scale_factor: int_scale,
            estimated_text_height_px: est_text_h,
            delta_luma_p95_p05: delta_l,
            clahe_applied,
        },
    })
}

/// Runs Track B rescue preprocessing on an RGB crop (`top-hat`, `black-hat`, `max(R,G,B)`,
/// and polarity-normalized Tesseract contrast stretch).
pub fn preprocess_rescue_variants(rgb: &RgbImage) -> RescueVariants {
    let max_rgb_luma = max_rgb_luma_image(rgb);
    // Radius 3 -> 7x7 structuring mask per ocr-and-selection.md §3.2.5.
    let mask = Mask::square(3);
    let opened = grayscale_open(&max_rgb_luma, &mask);
    let closed = grayscale_close(&max_rgb_luma, &mask);

    let (w, h) = max_rgb_luma.dimensions();
    let mut white_top_hat = GrayImage::new(w, h);
    let mut black_hat = GrayImage::new(w, h);
    let mut rescue_rgb = RgbImage::new(w, h);

    let src_raw = max_rgb_luma.as_raw();
    let open_raw = opened.as_raw();
    let close_raw = closed.as_raw();
    let wth_raw = white_top_hat.as_mut();
    let bh_raw = black_hat.as_mut();
    let rgb_raw = rgb.as_raw();
    let rescue_raw = rescue_rgb.as_mut();

    for i in 0..(w as usize * h as usize) {
        let v = src_raw[i];
        let o = open_raw[i];
        let c = close_raw[i];
        let top = v.saturating_sub(o);
        let blk = c.saturating_sub(v);
        wth_raw[i] = top;
        bh_raw[i] = blk;

        // Suppress low-frequency sky/glare while boosting sharp colored glyphs for ONNX retry.
        let base_idx = i * 3;
        let boost = (top as u16).saturating_mul(2).min(255) as u8;
        rescue_raw[base_idx] = rgb_raw[base_idx].max(boost);
        rescue_raw[base_idx + 1] = rgb_raw[base_idx + 1].max(boost);
        rescue_raw[base_idx + 2] = rgb_raw[base_idx + 2].max(boost);
    }

    let border_median = median_border_luma(&max_rgb_luma);
    let inverted_for_tesseract = border_median < 110;
    let polarity = if inverted_for_tesseract {
        let mut inv = GrayImage::new(w, h);
        for (dst, &src) in inv.as_mut().iter_mut().zip(src_raw.iter()) {
            *dst = 255 - src;
        }
        inv
    } else {
        max_rgb_luma.clone()
    };

    let (p02, p98) = luma_percentiles(&polarity, 0.02, 0.98);
    let tesseract_luma = if p98 > p02 {
        stretch_contrast(&polarity, p02, p98, 0, 255)
    } else {
        polarity
    };

    RescueVariants {
        max_rgb_luma,
        white_top_hat,
        black_hat,
        tesseract_luma,
        rescue_rgb,
        inverted_for_tesseract,
    }
}

/// Computes `max(R, G, B)` grayscale preserving colored HUD text (cyan, gold, crimson).
pub fn max_rgb_luma_image(rgb: &RgbImage) -> GrayImage {
    let (w, h) = rgb.dimensions();
    let mut out = GrayImage::new(w, h);
    for (dst, px) in out.as_mut().iter_mut().zip(rgb.as_raw().chunks_exact(3)) {
        *dst = px[0].max(px[1]).max(px[2]);
    }
    out
}

/// Detects whether an image has crisp 2x2 nearest-neighbor pixel blocks typical of retro pixel art.
pub fn looks_like_pixel_art(rgb: &RgbImage) -> bool {
    let (w, h) = rgb.dimensions();
    if w < 16 || h < 16 || w > 960 || h > 360 {
        return false;
    }
    let raw = rgb.as_raw();
    let stride = (w as usize) * 3;
    let mut exact_2x2_blocks = 0_usize;
    let mut total_blocks = 0_usize;
    for y in (0..(h as usize - 1)).step_by(2) {
        let row0 = y * stride;
        let row1 = (y + 1) * stride;
        for x in (0..(w as usize - 1)).step_by(2) {
            let i00 = row0 + x * 3;
            let i01 = i00 + 3;
            let i10 = row1 + x * 3;
            let i11 = i10 + 3;
            total_blocks += 1;
            if raw[i00..i00 + 3] == raw[i01..i01 + 3]
                && raw[i00..i00 + 3] == raw[i10..i10 + 3]
                && raw[i00..i00 + 3] == raw[i11..i11 + 3]
            {
                exact_2x2_blocks += 1;
            }
        }
    }
    total_blocks > 0 && (exact_2x2_blocks as f64 / total_blocks as f64) > 0.72
}

/// Estimates dominant glyph height from vertical edge runs inside an RGB ROI.
fn estimate_text_height_px(rgb: &RgbImage) -> u32 {
    let (w, h) = rgb.dimensions();
    if w < 4 || h < 4 {
        return h.max(1);
    }
    let luma = max_rgb_luma_image(rgb);
    let raw = luma.as_raw();
    let wu = w as usize;
    let hu = h as usize;

    // Horizontal gradient active pixel count per row to estimate active text band height.
    let mut active_rows = Vec::with_capacity(hu);
    for y in 0..hu {
        let row = &raw[y * wu..(y + 1) * wu];
        let mut edges = 0_usize;
        for x in 1..wu {
            if row[x].abs_diff(row[x - 1]) > 28 {
                edges += 1;
            }
        }
        active_rows.push(edges > (wu / 60).max(2));
    }

    let mut runs = Vec::new();
    let mut cur = 0_u32;
    for &active in &active_rows {
        if active {
            cur += 1;
        } else if cur > 0 {
            if cur >= 5 {
                runs.push(cur);
            }
            cur = 0;
        }
    }
    if cur >= 5 {
        runs.push(cur);
    }

    if runs.is_empty() {
        (h / 4).clamp(10, 32)
    } else {
        runs.sort_unstable();
        runs[runs.len() / 2]
    }
}

fn scale_for_ocr(
    src: &RgbImage,
    pixel_mode: bool,
    est_text_h: u32,
    min_text_h: u32,
    max_side: u32,
) -> Result<(RgbImage, AppliedScaleMode, u32)> {
    let (w, h) = src.dimensions();
    let max_dim = w.max(h);
    let upscale_cap = max_side.max(1600);

    if pixel_mode {
        let desired = if est_text_h < 12 {
            3_u32
        } else if est_text_h < min_text_h {
            2_u32
        } else {
            1_u32
        };
        let mut factor = desired;
        while factor > 1 && max_dim.saturating_mul(factor) > upscale_cap {
            factor -= 1;
        }
        if factor <= 1 {
            return Ok((src.clone(), AppliedScaleMode::None, 1));
        }
        let dst_w = w.saturating_mul(factor);
        let dst_h = h.saturating_mul(factor);
        let resized = resize_rgb_fir(src, dst_w, dst_h, ResizeAlg::Nearest)?;
        return Ok((resized, AppliedScaleMode::IntegerNearest, factor));
    }

    if est_text_h < min_text_h && max_dim < upscale_cap {
        let raw_scale = (28.0 / (est_text_h.max(8) as f32)).clamp(1.5, 2.0);
        let cap_scale = (upscale_cap as f32) / (max_dim as f32);
        let scale = raw_scale.min(cap_scale);
        if scale > 1.05 {
            let dst_w = ((w as f32) * scale).round().max(1.0) as u32;
            let dst_h = ((h as f32) * scale).round().max(1.0) as u32;
            let resized = resize_rgb_fir(
                src,
                dst_w,
                dst_h,
                ResizeAlg::Convolution(FilterType::Lanczos3),
            )?;
            return Ok((resized, AppliedScaleMode::Lanczos3, 1));
        }
    } else if max_dim > max_side {
        let scale = (max_side as f32) / (max_dim as f32);
        let dst_w = ((w as f32) * scale).round().max(1.0) as u32;
        let dst_h = ((h as f32) * scale).round().max(1.0) as u32;
        let resized = resize_rgb_fir(
            src,
            dst_w,
            dst_h,
            ResizeAlg::Convolution(FilterType::Lanczos3),
        )?;
        return Ok((resized, AppliedScaleMode::Lanczos3, 1));
    }

    Ok((src.clone(), AppliedScaleMode::None, 1))
}

/// Resizes an `RgbImage` using SIMD-accelerated `fast_image_resize 6.2`.
pub fn resize_rgb_fir(src: &RgbImage, dst_w: u32, dst_h: u32, alg: ResizeAlg) -> Result<RgbImage> {
    let dyn_src = DynamicImage::ImageRgb8(src.clone());
    let mut dst = FirImage::new(dst_w.max(1), dst_h.max(1), PixelType::U8x3);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new().resize_alg(alg);
    resizer
        .resize(&dyn_src, &mut dst, &opts)
        .map_err(|e| LexiGameError::Ocr(format!("fast_image_resize failed: {e}")))?;

    RgbImage::from_raw(dst_w.max(1), dst_h.max(1), dst.into_vec())
        .ok_or_else(|| LexiGameError::Ocr("failed to construct resized RgbImage".to_owned()))
}

/// Pads all 4 borders of an `RgbImage` by `pad` pixels.
pub fn pad_rgb_image(src: &RgbImage, pad: u32, mode: BorderFillMode) -> RgbImage {
    if pad == 0 {
        return src.clone();
    }
    let (w, h) = src.dimensions();
    if w == 0 || h == 0 {
        return src.clone();
    }
    let nw = w + pad * 2;
    let nh = h + pad * 2;
    let mut out = RgbImage::new(nw, nh);

    let median_px = match mode {
        BorderFillMode::EdgeReplicate => None,
        BorderFillMode::MedianBorder => Some(compute_median_border_rgb(src)),
    };

    for dy in 0..nh {
        let sy = dy.saturating_sub(pad).min(h - 1);
        for dx in 0..nw {
            let in_core = dx >= pad && dx < pad + w && dy >= pad && dy < pad + h;
            let px = if in_core {
                *src.get_pixel(dx - pad, dy - pad)
            } else if let Some(med) = median_px {
                med
            } else {
                let sx = dx.saturating_sub(pad).min(w - 1);
                *src.get_pixel(sx, sy)
            };
            out.put_pixel(dx, dy, px);
        }
    }
    out
}

fn compute_median_border_rgb(src: &RgbImage) -> Rgb<u8> {
    let (w, h) = src.dimensions();
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    for x in 0..w {
        for &y in &[0, h - 1] {
            let p = src.get_pixel(x, y);
            rs.push(p[0]);
            gs.push(p[1]);
            bs.push(p[2]);
        }
    }
    for y in 0..h {
        for &x in &[0, w - 1] {
            let p = src.get_pixel(x, y);
            rs.push(p[0]);
            gs.push(p[1]);
            bs.push(p[2]);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    Rgb([rs[mid], gs[mid], bs[mid]])
}

/// Measures luminance spread `P95 - P05` on a 1/4 subsampled grayscale view.
pub fn measure_luma_spread_p95_p05(rgb: &RgbImage) -> f32 {
    let (w, h) = rgb.dimensions();
    let mut hist = [0_u64; 256];
    let mut total = 0_u64;
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let p = rgb.get_pixel(x, y);
            let luma = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
                .round()
                .clamp(0.0, 255.0) as usize;
            hist[luma] += 1;
            total += 1;
        }
    }
    if total == 0 {
        return 0.0;
    }
    let p05_target = ((total as f64) * 0.05).floor() as u64;
    let p95_target = ((total as f64) * 0.95).ceil() as u64;
    let mut acc = 0_u64;
    let mut p05 = 0_u8;
    let mut p95 = 255_u8;
    let mut found_p05 = false;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if !found_p05 && acc >= p05_target {
            p05 = val as u8;
            found_p05 = true;
        }
        if acc >= p95_target {
            p95 = val as u8;
            break;
        }
    }
    (p95 as f32) - (p05 as f32)
}

/// Applies tiled CIE `L*a*b*` CLAHE (`clipLimit`, `tileGrid`) to `L*` channel only,
/// preserving hue/chroma (`a*`, `b*`).
pub fn apply_lab_clahe(rgb: &RgbImage, clip_limit: f32, grid: (usize, usize)) -> RgbImage {
    let (w, h) = rgb.dimensions();
    let wu = w as usize;
    let hu = h as usize;
    if wu == 0 || hu == 0 {
        return rgb.clone();
    }

    let n = wu * hu;
    let mut l_u8 = vec![0_u8; n];
    let mut ab_store = vec![(0.0_f32, 0.0_f32); n];

    for (idx, px) in rgb.as_raw().chunks_exact(3).enumerate() {
        let (l, a, b) = srgb_to_lab(px[0], px[1], px[2]);
        l_u8[idx] = ((l / 100.0) * 255.0).round().clamp(0.0, 255.0) as u8;
        ab_store[idx] = (a, b);
    }

    let gx = grid.0.max(1).min(wu);
    let gy = grid.1.max(1).min(hu);

    // Precompute clipped & cumulative histograms for each tile.
    let mut tile_luts = vec![[0_u8; 256]; gx * gy];
    for ty in 0..gy {
        let y0 = ty * hu / gy;
        let y1 = (ty + 1) * hu / gy;
        for tx in 0..gx {
            let x0 = tx * wu / gx;
            let x1 = (tx + 1) * wu / gx;
            let mut hist = [0_u32; 256];
            let mut count = 0_u32;
            for y in y0..y1 {
                let row_off = y * wu;
                for x in x0..x1 {
                    hist[l_u8[row_off + x] as usize] += 1;
                    count += 1;
                }
            }
            if count == 0 {
                for (i, slot) in tile_luts[ty * gx + tx].iter_mut().enumerate() {
                    *slot = i as u8;
                }
                continue;
            }

            let avg_bin = (count as f32) / 256.0;
            let clip_cap = (clip_limit.max(1.0) * avg_bin).round().max(1.0) as u32;
            let mut excess = 0_u32;
            for bin in &mut hist {
                if *bin > clip_cap {
                    excess += *bin - clip_cap;
                    *bin = clip_cap;
                }
            }
            let redist = excess / 256;
            let rem = (excess % 256) as usize;
            for (i, bin) in hist.iter_mut().enumerate() {
                *bin += redist + if i < rem { 1 } else { 0 };
            }

            let mut cdf = 0_u32;
            let mut cdf_min = None;
            let lut = &mut tile_luts[ty * gx + tx];
            for (i, &bin) in hist.iter().enumerate() {
                cdf += bin;
                if cdf_min.is_none() && cdf > 0 {
                    cdf_min = Some(cdf);
                }
                let min_v = cdf_min.unwrap_or(0);
                let denom = count.saturating_sub(min_v).max(1) as f32;
                let mapped = (((cdf.saturating_sub(min_v)) as f32) / denom) * 255.0;
                lut[i] = mapped.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let tile_w = (wu as f32) / (gx as f32);
    let tile_h = (hu as f32) / (gy as f32);
    let mut out = RgbImage::new(w, h);
    let out_raw = out.as_mut();

    for y in 0..hu {
        let fy = ((y as f32 + 0.5) / tile_h) - 0.5;
        let ty0 = (fy.floor() as isize).clamp(0, (gy - 1) as isize) as usize;
        let ty1 = (ty0 + 1).min(gy - 1);
        let wy = (fy - ty0 as f32).clamp(0.0, 1.0);

        for x in 0..wu {
            let fx = ((x as f32 + 0.5) / tile_w) - 0.5;
            let tx0 = (fx.floor() as isize).clamp(0, (gx - 1) as isize) as usize;
            let tx1 = (tx0 + 1).min(gx - 1);
            let wx = (fx - tx0 as f32).clamp(0.0, 1.0);

            let idx = y * wu + x;
            let v = l_u8[idx] as usize;
            let c00 = tile_luts[ty0 * gx + tx0][v] as f32;
            let c10 = tile_luts[ty0 * gx + tx1][v] as f32;
            let c01 = tile_luts[ty1 * gx + tx0][v] as f32;
            let c11 = tile_luts[ty1 * gx + tx1][v] as f32;

            let top = c00 * (1.0 - wx) + c10 * wx;
            let bot = c01 * (1.0 - wx) + c11 * wx;
            let l_new = ((top * (1.0 - wy) + bot * wy) / 255.0) * 100.0;

            let (a, b) = ab_store[idx];
            let (r, g, b_rgb) = lab_to_srgb(l_new, a, b);
            let p_off = idx * 3;
            out_raw[p_off] = r;
            out_raw[p_off + 1] = g;
            out_raw[p_off + 2] = b_rgb;
        }
    }

    out
}

fn srgb_to_linear(c: u8) -> f32 {
    let v = (c as f32) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> u8 {
    let clamped = v.clamp(0.0, 1.0);
    let s = if clamped <= 0.0031308 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn lab_f(t: f32) -> f32 {
    const EPS: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    if t > EPS {
        t.cbrt()
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn lab_f_inv(t: f32) -> f32 {
    const DELTA: f32 = 6.0 / 29.0;
    if t > DELTA {
        t * t * t
    } else {
        3.0 * DELTA * DELTA * (t - 4.0 / 29.0)
    }
}

fn srgb_to_lab(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);

    // sRGB D65 -> XYZ
    let x = (0.4124564 * lr + 0.3575761 * lg + 0.1804375 * lb) / 0.95047;
    let y = 0.2126729 * lr + 0.7151522 * lg + 0.0721750 * lb;
    let z = (0.0193339 * lr + 0.119_192 * lg + 0.9503041 * lb) / 1.08883;

    let fx = lab_f(x);
    let fy = lab_f(y);
    let fz = lab_f(z);

    let l = 116.0 * fy - 16.0;
    let a = 500.0 * (fx - fy);
    let b_lab = 200.0 * (fy - fz);
    (l, a, b_lab)
}

fn lab_to_srgb(l: f32, a: f32, b_lab: f32) -> (u8, u8, u8) {
    let fy = (l + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b_lab / 200.0;

    let x = 0.95047 * lab_f_inv(fx);
    let y = lab_f_inv(fy);
    let z = 1.08883 * lab_f_inv(fz);

    let lr = 3.2404542 * x - 1.5371385 * y - 0.4985314 * z;
    let lg = -0.969_266 * x + 1.8760108 * y + 0.0415560 * z;
    let lb = 0.0556434 * x - 0.2040259 * y + 1.0572252 * z;

    (linear_to_srgb(lr), linear_to_srgb(lg), linear_to_srgb(lb))
}

fn median_border_luma(img: &GrayImage) -> u8 {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return 0;
    }
    // Inset slightly inside the ROI so decorative 1-2px bright UI box borders don't mask
    // a dark dialogue background (`neon_hud_tooltip`, `dark_rpg_subtitle`, `pixel_retro_dialogue`).
    let inset_x = if w > 24 { (w / 16).clamp(4, 10) } else { 0 };
    let inset_y = if h > 24 { (h / 16).clamp(4, 10) } else { 0 };
    let x_lo = inset_x;
    let x_hi = (w - 1).saturating_sub(inset_x).max(x_lo);
    let y_lo = inset_y;
    let y_hi = (h - 1).saturating_sub(inset_y).max(y_lo);

    let mut vals = Vec::with_capacity(((w + h) * 2) as usize);
    for x in x_lo..=x_hi {
        vals.push(img.get_pixel(x, y_lo)[0]);
        vals.push(img.get_pixel(x, y_hi)[0]);
    }
    for y in y_lo..=y_hi {
        vals.push(img.get_pixel(x_lo, y)[0]);
        vals.push(img.get_pixel(x_hi, y)[0]);
    }
    vals.sort_unstable();
    vals[vals.len() / 2]
}

fn luma_percentiles(img: &GrayImage, low_q: f64, high_q: f64) -> (u8, u8) {
    let mut hist = [0_u64; 256];
    let raw = img.as_raw();
    if raw.is_empty() {
        return (0, 255);
    }
    for &v in raw {
        hist[v as usize] += 1;
    }
    let total = raw.len() as f64;
    let lo_t = (total * low_q).floor() as u64;
    let hi_t = (total * high_q).ceil() as u64;
    let mut acc = 0_u64;
    let mut lo = 0_u8;
    let mut hi = 255_u8;
    let mut got_lo = false;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if !got_lo && acc >= lo_t {
            lo = v as u8;
            got_lo = true;
        }
        if acc >= hi_t {
            hi = v as u8;
            break;
        }
    }
    (lo, hi)
}

/// Converts a gray image to RGB (`[v, v, v]`) when passing rescue variants into RGB OCR models.
pub fn gray_to_rgb(gray: &GrayImage) -> RgbImage {
    let (w, h) = gray.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, Luma([v])) in gray.enumerate_pixels() {
        rgb.put_pixel(x, y, Rgb([*v, *v, *v]));
    }
    rgb
}

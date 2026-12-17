use std::path::{Path, PathBuf};

use image::codecs::webp::WebPEncoder;
use image::imageops::{blur, crop_imm, resize, FilterType};
use image::{ExtendedColorType, ImageFormat, RgbaImage};
use lexigame_types::{CaptureFrame, LexiGameError, NormalizedRect, Result, StoragePaths};

pub const MAX_SCREENSHOT_WIDTH: u32 = 1280;
pub const MAX_SCREENSHOT_HEIGHT: u32 = 720;

/// Metadata produced when encoding and persisting a content-addressed `.webp` crop.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedScreenshotCrop {
    pub relative_path: String,
    pub absolute_path: PathBuf,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub target_bbox_rel: Option<NormalizedRect>,
    pub target_bbox_rel_json: Option<String>,
    pub byte_len: usize,
}

/// Converts a `CaptureFrame` (`BGRA8` SDR), optionally crops to `crop_norm`, caps resolution to
/// `<= 1280x720`, encodes to pure-Rust lossless WebP, and stores at Seam 5 path:
/// `media/screenshots/<sha256[..2]>/<sha256>.webp`.
pub fn save_capture_crop_webp(
    paths: &StoragePaths,
    frame: &CaptureFrame,
    crop_norm: Option<NormalizedRect>,
    target_bbox_frame_norm: Option<NormalizedRect>,
) -> Result<SavedScreenshotCrop> {
    if frame.width == 0 || frame.height == 0 {
        return Err(LexiGameError::Config(
            "cannot encode screenshot from empty frame".into(),
        ));
    }
    let expected = frame.expected_byte_len();
    if frame.bgra_bytes.len() < expected {
        return Err(LexiGameError::Config(format!(
            "CaptureFrame byte length {} < expected {}",
            frame.bgra_bytes.len(),
            expected
        )));
    }

    let rgba_full = bgra8_to_rgba_image(frame.width, frame.height, &frame.bgra_bytes[..expected])?;

    let effective_crop = crop_norm
        .map(|r| r.clamped())
        .filter(|r| r.w > 0.0 && r.h > 0.0)
        .unwrap_or_else(|| NormalizedRect::new(0.0, 0.0, 1.0, 1.0));

    let phys = effective_crop.to_physical(frame.width, frame.height);
    let cx = (phys.x.max(0) as u32).min(frame.width.saturating_sub(1));
    let cy = (phys.y.max(0) as u32).min(frame.height.saturating_sub(1));
    let cw = phys.w.max(1).min(frame.width - cx);
    let ch = phys.h.max(1).min(frame.height - cy);

    let cropped = crop_imm(&rgba_full, cx, cy, cw, ch).to_image();
    let bounded = clamp_dimensions(&cropped, MAX_SCREENSHOT_WIDTH, MAX_SCREENSHOT_HEIGHT);
    let out_w = bounded.width();
    let out_h = bounded.height();

    let webp_bytes = encode_rgba_webp(&bounded)?;
    let sha256 = StoragePaths::sha256_hex(&webp_bytes);
    let rel_buf = StoragePaths::relative_screenshot_path(&sha256);
    let abs_path = paths.screenshot_path(&sha256);

    if let Some(parent) = abs_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !abs_path.exists() {
        write_atomic(&abs_path, &webp_bytes)?;
    }

    // Transform frame-normalized target bbox into crop-relative normalized coordinates.
    let actual_crop_norm = NormalizedRect::new(
        cx as f32 / frame.width as f32,
        cy as f32 / frame.height as f32,
        cw as f32 / frame.width as f32,
        ch as f32 / frame.height as f32,
    );
    let target_bbox_rel =
        target_bbox_frame_norm.and_then(|tb| project_target_to_crop(tb, actual_crop_norm));
    let target_bbox_rel_json = target_bbox_rel
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;

    Ok(SavedScreenshotCrop {
        relative_path: rel_buf.to_string_lossy().replace('\\', "/"),
        absolute_path: abs_path,
        sha256,
        width: out_w,
        height: out_h,
        target_bbox_rel,
        target_bbox_rel_json,
        byte_len: webp_bytes.len(),
    })
}

/// Maps `target_in_frame` into `[0.0, 1.0]` relative to `crop_in_frame`.
/// Returns `None` if the target lies completely outside the crop.
pub fn project_target_to_crop(
    target_in_frame: NormalizedRect,
    crop_in_frame: NormalizedRect,
) -> Option<NormalizedRect> {
    if crop_in_frame.w <= 0.0 || crop_in_frame.h <= 0.0 {
        return None;
    }
    let tx1 = target_in_frame.x;
    let ty1 = target_in_frame.y;
    let tx2 = target_in_frame.x + target_in_frame.w;
    let ty2 = target_in_frame.y + target_in_frame.h;

    let cx1 = crop_in_frame.x;
    let cy1 = crop_in_frame.y;
    let cx2 = crop_in_frame.x + crop_in_frame.w;
    let cy2 = crop_in_frame.y + crop_in_frame.h;

    let ix1 = tx1.max(cx1);
    let iy1 = ty1.max(cy1);
    let ix2 = tx2.min(cx2);
    let iy2 = ty2.min(cy2);
    if ix2 <= ix1 || iy2 <= iy1 {
        return None;
    }

    Some(
        NormalizedRect::new(
            (ix1 - cx1) / crop_in_frame.w,
            (iy1 - cy1) / crop_in_frame.h,
            (ix2 - ix1) / crop_in_frame.w,
            (iy2 - iy1) / crop_in_frame.h,
        )
        .clamped(),
    )
}

/// Blurs **only** the pixels inside `target_bbox_rel` (`learning-science.md` §8 & §13.1),
/// leaving the surrounding game scene crisp for Paivio Dual Coding context cues.
pub fn blur_target_bbox(img: &RgbaImage, target_bbox_rel: NormalizedRect) -> RgbaImage {
    let mut out = img.clone();
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return out;
    }

    let rect = target_bbox_rel.to_physical(w, h);
    let rx = (rect.x.max(0) as u32).min(w.saturating_sub(1));
    let ry = (rect.y.max(0) as u32).min(h.saturating_sub(1));
    let rw = rect.w.min(w - rx);
    let rh = rect.h.min(h - ry);
    if rw == 0 || rh == 0 {
        return out;
    }

    let sub = crop_imm(img, rx, ry, rw, rh).to_image();
    // Pixelate + Gaussian blur ensures text glyphs inside the target bbox cannot be read.
    let small_w = (rw / 6).max(1);
    let small_h = (rh / 6).max(1);
    let down = resize(&sub, small_w, small_h, FilterType::Triangle);
    let up = resize(&down, rw, rh, FilterType::Nearest);
    let blurred = blur(&up, 2.5);

    for py in 0..rh {
        for px in 0..rw {
            out.put_pixel(rx + px, ry + py, *blurred.get_pixel(px, py));
        }
    }
    out
}

/// Loads a WebP screenshot crop from disk (accepting either Seam 5 relative path or absolute path).
pub fn load_webp_crop(paths: &StoragePaths, path_str: &str) -> Result<RgbaImage> {
    let p = Path::new(path_str);
    let resolved = if p.is_absolute() {
        p.to_path_buf()
    } else {
        paths.root_dir.join(p)
    };
    let bytes = std::fs::read(&resolved)?;
    let dyn_img = image::load_from_memory_with_format(&bytes, ImageFormat::WebP)
        .map_err(|e| LexiGameError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    Ok(dyn_img.to_rgba8())
}

pub fn bgra8_to_rgba_image(width: u32, height: u32, bgra: &[u8]) -> Result<RgbaImage> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if bgra.len() < expected {
        return Err(LexiGameError::Config(format!(
            "BGRA buffer too small: {} < {expected}",
            bgra.len()
        )));
    }
    let mut rgba = Vec::with_capacity(expected);
    for px in bgra[..expected].chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| LexiGameError::Config("invalid RGBA image dimensions".into()))
}

pub fn encode_rgba_webp(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    WebPEncoder::new_lossless(&mut buf)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| LexiGameError::Io(std::io::Error::other(e)))?;
    Ok(buf)
}

fn clamp_dimensions(img: &RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    let w = img.width();
    let h = img.height();
    if w <= max_w && h <= max_h {
        return img.clone();
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let new_w = ((w as f64 * scale).round() as u32).clamp(1, max_w);
    let new_h = ((h as f64 * scale).round() as u32).clamp(1, max_h);
    resize(img, new_w, new_h, FilterType::Triangle)
}

fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("crop.webp");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

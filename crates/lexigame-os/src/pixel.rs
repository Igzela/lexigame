//! Pure-Rust pixel format conversions, HDR tone-mapping to BGRA8 SDR,
//! and self-exclusion ROI masking.

use lexigame_types::{CaptureFrame, LexiGameError, NormalizedRect, Result, ScreenRectPx};

/// Validates that `bytes.len() == width * height * 4` without overflow.
pub fn validate_rgba_or_bgra_len(width: u32, height: u32, bytes: &[u8]) -> Result<()> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| LexiGameError::OsPlatform("pixel buffer dimension overflow".into()))?;
    if bytes.len() != expected {
        return Err(LexiGameError::OsPlatform(format!(
            "pixel buffer length mismatch: expected {expected} bytes for {width}x{height}, got {}",
            bytes.len()
        )));
    }
    Ok(())
}

/// Converts straight `RGBA8` bytes to premultiplied `ARGB8888` little-endian bytes (`[B, G, R, A]`)
/// expected by Wayland `wl_shm::Format::Argb8888`.
pub fn rgba8_to_premultiplied_argb8888(rgba: &[u8], out: &mut [u8]) {
    let count = rgba.len().min(out.len()) / 4;
    for i in 0..count {
        let off = i * 4;
        let r = rgba[off] as u16;
        let g = rgba[off + 1] as u16;
        let b = rgba[off + 2] as u16;
        let a = rgba[off + 3] as u16;
        if a == 255 {
            out[off] = b as u8;
            out[off + 1] = g as u8;
            out[off + 2] = r as u8;
            out[off + 3] = 255;
        } else if a == 0 {
            out[off] = 0;
            out[off + 1] = 0;
            out[off + 2] = 0;
            out[off + 3] = 0;
        } else {
            out[off] = ((b * a + 127) / 255) as u8;
            out[off + 1] = ((g * a + 127) / 255) as u8;
            out[off + 2] = ((r * a + 127) / 255) as u8;
            out[off + 3] = a as u8;
        }
    }
}

/// Converts `RGBA8` pixels into `softbuffer` packed `0x00RRGGBB` `u32` pixels.
pub fn rgba8_to_softbuffer_u32(rgba: &[u8], out: &mut [u32]) {
    let count = (rgba.len() / 4).min(out.len());
    for (i, dst) in out.iter_mut().take(count).enumerate() {
        let off = i * 4;
        let r = rgba[off] as u32;
        let g = rgba[off + 1] as u32;
        let b = rgba[off + 2] as u32;
        *dst = (r << 16) | (g << 8) | b;
    }
}

/// Crops a `BGRA8` source buffer `(src_w, src_h)` to a clamped pixel rectangle.
/// Returns `(cropped_rect, cropped_bgra_bytes)`.
pub fn crop_bgra8(
    src_w: u32,
    src_h: u32,
    src_bgra: &[u8],
    roi_norm: Option<NormalizedRect>,
) -> Result<(ScreenRectPx, Vec<u8>)> {
    validate_rgba_or_bgra_len(src_w, src_h, src_bgra)?;
    if src_w == 0 || src_h == 0 {
        return Ok((ScreenRectPx::new(0, 0, 0, 0), Vec::new()));
    }
    let rect = match roi_norm {
        Some(norm) => {
            let mut r = norm.to_physical(src_w, src_h);
            let x0 = r.x.clamp(0, src_w as i32) as u32;
            let y0 = r.y.clamp(0, src_h as i32) as u32;
            r.w = r.w.min(src_w.saturating_sub(x0));
            r.h = r.h.min(src_h.saturating_sub(y0));
            r.x = x0 as i32;
            r.y = y0 as i32;
            r
        }
        None => ScreenRectPx::new(0, 0, src_w, src_h),
    };

    if rect.w == 0 || rect.h == 0 {
        return Ok((rect, Vec::new()));
    }
    if rect.x == 0 && rect.y == 0 && rect.w == src_w && rect.h == src_h {
        return Ok((rect, src_bgra.to_vec()));
    }

    let x0 = rect.x as usize;
    let y0 = rect.y as usize;
    let out_w = rect.w as usize;
    let out_h = rect.h as usize;
    let src_stride = (src_w as usize) * 4;
    let dst_stride = out_w * 4;

    let mut out = vec![0u8; out_h * dst_stride];
    for row in 0..out_h {
        let src_off = (y0 + row) * src_stride + x0 * 4;
        let dst_off = row * dst_stride;
        out[dst_off..dst_off + dst_stride]
            .copy_from_slice(&src_bgra[src_off..src_off + dst_stride]);
    }
    Ok((rect, out))
}

/// Computes the pixel intersection between two `ScreenRectPx` rectangles, if non-empty.
pub fn rect_intersection(a: ScreenRectPx, b: ScreenRectPx) -> Option<ScreenRectPx> {
    let ax1 = a.x;
    let ay1 = a.y;
    let ax2 = a.x.saturating_add_unsigned(a.w);
    let ay2 = a.y.saturating_add_unsigned(a.h);

    let bx1 = b.x;
    let by1 = b.y;
    let bx2 = b.x.saturating_add_unsigned(b.w);
    let by2 = b.y.saturating_add_unsigned(b.h);

    let ix1 = ax1.max(bx1);
    let iy1 = ay1.max(by1);
    let ix2 = ax2.min(bx2);
    let iy2 = ay2.min(by2);

    if ix1 < ix2 && iy1 < iy2 {
        Some(ScreenRectPx::new(
            ix1,
            iy1,
            (ix2 - ix1) as u32,
            (iy2 - iy1) as u32,
        ))
    } else {
        None
    }
}

/// Masks out pixels in `frame` that intersect `self_overlay_rect_px` (solid opaque black
/// `[0, 0, 0, 255]`) so monitor-level capture never triggers recursive self-OCR on LexiGame's
/// own companion dock. Returns the masked intersection in screen coordinates, if any.
pub fn apply_self_exclusion_mask(
    frame: &mut CaptureFrame,
    self_overlay_rect_px: Option<ScreenRectPx>,
) -> Option<ScreenRectPx> {
    let overlay_rect = self_overlay_rect_px?;
    let overlap = rect_intersection(frame.screen_rect_px, overlay_rect)?;
    if frame.width == 0 || frame.height == 0 {
        return None;
    }

    let local_x = (overlap.x - frame.screen_rect_px.x).max(0) as u32;
    let local_y = (overlap.y - frame.screen_rect_px.y).max(0) as u32;
    let mask_w = overlap.w.min(frame.width.saturating_sub(local_x));
    let mask_h = overlap.h.min(frame.height.saturating_sub(local_y));
    if mask_w == 0 || mask_h == 0 {
        return None;
    }

    let stride = (frame.width as usize) * 4;
    if frame.bgra_bytes.len() < (frame.height as usize) * stride {
        return None;
    }

    for row in local_y..(local_y + mask_h) {
        let row_start = (row as usize) * stride + (local_x as usize) * 4;
        for col in 0..(mask_w as usize) {
            let off = row_start + col * 4;
            frame.bgra_bytes[off] = 0;
            frame.bgra_bytes[off + 1] = 0;
            frame.bgra_bytes[off + 2] = 0;
            frame.bgra_bytes[off + 3] = 255;
        }
    }

    Some(overlap)
}

/// Decodes IEEE-754 binary16 half-float (`u16`) to `f32`.
#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = (bits & 0x7c00) >> 10;
    let mant = (bits & 0x03ff) as u32;

    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        // Subnormal half-float
        let mut m = mant;
        let mut e = -14_i32;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03ff;
        let f_exp = ((e + 127) as u32) << 23;
        return f32::from_bits(sign | f_exp | (m << 13));
    }
    if exp == 31 {
        let f_exp = 0xff_u32 << 23;
        return f32::from_bits(sign | f_exp | (mant << 13));
    }

    let f_exp = ((exp as u32) + 112) << 23;
    f32::from_bits(sign | f_exp | (mant << 13))
}

#[inline]
fn linear_to_srgb_u8(linear: f32) -> u8 {
    if !linear.is_finite() || linear <= 0.0 {
        return 0;
    }
    // Soft Reinhard tone-map for HDR values (> 1.0 SDR white = 80 nits in scRGB)
    let mapped = linear / (1.0 + 0.5 * linear);
    let clamped = mapped.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Converts Windows HDR scRGB `DXGI_FORMAT_R16G16B16A16_FLOAT` (`8` bytes/pixel) rows
/// into tightly packed SDR `BGRA8` (`width * height * 4` bytes).
pub fn hdr_fp16_scrgb_to_bgra8(
    width: u32,
    height: u32,
    src_pitch: usize,
    src: &[u8],
) -> Result<Vec<u8>> {
    let row_bytes = (width as usize) * 8;
    if height > 0
        && (src_pitch < row_bytes || src.len() < (height as usize - 1) * src_pitch + row_bytes)
    {
        return Err(LexiGameError::Capture(
            "HDR FP16 buffer shorter than expected stride/height".into(),
        ));
    }

    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..(height as usize) {
        let srow = &src[y * src_pitch..y * src_pitch + row_bytes];
        let drow = &mut out[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        for x in 0..(width as usize) {
            let off = x * 8;
            let r = f16_to_f32(u16::from_le_bytes([srow[off], srow[off + 1]]));
            let g = f16_to_f32(u16::from_le_bytes([srow[off + 2], srow[off + 3]]));
            let b = f16_to_f32(u16::from_le_bytes([srow[off + 4], srow[off + 5]]));
            let a = f16_to_f32(u16::from_le_bytes([srow[off + 6], srow[off + 7]]));

            let doff = x * 4;
            drow[doff] = linear_to_srgb_u8(b);
            drow[doff + 1] = linear_to_srgb_u8(g);
            drow[doff + 2] = linear_to_srgb_u8(r);
            drow[doff + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Ok(out)
}

/// Converts 10-bit `DXGI_FORMAT_R10G10B10A2_UNORM` (`4` bytes/pixel, little-endian)
/// into tightly packed `BGRA8` SDR.
pub fn r10g10b10a2_to_bgra8(
    width: u32,
    height: u32,
    src_pitch: usize,
    src: &[u8],
) -> Result<Vec<u8>> {
    let row_bytes = (width as usize) * 4;
    if height > 0
        && (src_pitch < row_bytes || src.len() < (height as usize - 1) * src_pitch + row_bytes)
    {
        return Err(LexiGameError::Capture(
            "R10G10B10A2 buffer shorter than expected stride/height".into(),
        ));
    }

    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..(height as usize) {
        let srow = &src[y * src_pitch..y * src_pitch + row_bytes];
        let drow = &mut out[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        for x in 0..(width as usize) {
            let off = x * 4;
            let packed =
                u32::from_le_bytes([srow[off], srow[off + 1], srow[off + 2], srow[off + 3]]);
            let r10 = packed & 0x3ff;
            let g10 = (packed >> 10) & 0x3ff;
            let b10 = (packed >> 20) & 0x3ff;
            let a2 = (packed >> 30) & 0x3;

            drow[off] = ((b10 * 255 + 511) / 1023) as u8;
            drow[off + 1] = ((g10 * 255 + 511) / 1023) as u8;
            drow[off + 2] = ((r10 * 255 + 511) / 1023) as u8;
            drow[off + 3] = (a2 * 85) as u8;
        }
    }
    Ok(out)
}

/// Copies strided `BGRA8` / `BGRX8` rows into tightly packed `BGRA8` (forcing alpha `255` when opaque).
pub fn strided_bgra_to_tight_bgra8(
    width: u32,
    height: u32,
    src_pitch: usize,
    src: &[u8],
    force_opaque: bool,
) -> Result<Vec<u8>> {
    let row_bytes = (width as usize) * 4;
    if height > 0
        && (src_pitch < row_bytes || src.len() < (height as usize - 1) * src_pitch + row_bytes)
    {
        return Err(LexiGameError::Capture(
            "BGRA buffer shorter than expected stride/height".into(),
        ));
    }

    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..(height as usize) {
        let srow = &src[y * src_pitch..y * src_pitch + row_bytes];
        let drow = &mut out[y * row_bytes..(y + 1) * row_bytes];
        drow.copy_from_slice(srow);
        if force_opaque {
            for px in drow.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
    }
    Ok(out)
}

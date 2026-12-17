//! Subtitle-watch stability detection (`<3 ms` Sobel stroke-energy + 64-bit dHash),
//! edge-stabilized debounce state machine, and post-OCR `strsim` + prefix-merge deduplication.

use std::collections::VecDeque;

use fast_image_resize::images::{Image as FirImage, ImageRef as FirImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use lexigame_types::{CaptureFrame, LexiGameError, OcrSnapshot, Result, ScreenRectPx};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::preprocess::{diagnose_frame, FrameGuardStatus};

/// User-selectable tuning presets for Subtitle Watch (`ocr-and-selection.md` §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchPreset {
    InstantVn,
    #[default]
    StandardRpg,
    FastAction,
}

/// Configuration for the fast ROI change detector and debounce state machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchConfig {
    pub downsample_max_width: u32,
    pub grad_threshold: u16,
    pub min_pixels: f64,
    pub t_change_edge: f64,
    pub t_change_dhash: u32,
    pub t_stable_edge: f64,
    pub t_stable_dhash: u32,
    pub debounce_ms: u64,
    pub max_wait_ms: u64,
    pub empty_rho_threshold: f64,
    pub empty_ticks_to_idle: u32,
}

impl WatchConfig {
    pub fn from_preset(preset: WatchPreset) -> Self {
        match preset {
            WatchPreset::InstantVn => Self {
                debounce_ms: 120,
                ..Self::default()
            },
            WatchPreset::StandardRpg => Self::default(),
            WatchPreset::FastAction => Self {
                debounce_ms: 200,
                max_wait_ms: 900,
                ..Self::default()
            },
        }
    }
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            downsample_max_width: 320,
            grad_threshold: 35,
            min_pixels: 20.0,
            t_change_edge: 0.018,
            t_change_dhash: 4,
            t_stable_edge: 0.006,
            t_stable_dhash: 1,
            debounce_ms: 250,
            max_wait_ms: 1100,
            empty_rho_threshold: 0.004,
            empty_ticks_to_idle: 2,
        }
    }
}

/// Binary Sobel stroke-energy mask `M_t` and 64-bit perceptual `dHash` computed on a `<= 320 px` ROI.
#[derive(Debug, Clone, PartialEq)]
pub struct RoiStrokeSignature {
    pub width: u32,
    pub height: u32,
    /// Binary stroke mask (`0` or `1`) of length `width * height`.
    pub mask: Vec<u8>,
    pub active_pixels: usize,
    pub rho_stroke: f64,
    pub dhash: u64,
}

impl RoiStrokeSignature {
    /// Computes `Delta_edge = sum(|M_t - M_{t-1}|) / max(sum(M_t), sum(M_{t-1}), min_pixels)`.
    pub fn delta_edge(&self, prev: &Self, min_pixels: f64) -> f64 {
        if self.width != prev.width || self.height != prev.height {
            return 1.0;
        }
        let mut diff = 0_usize;
        for (&a, &b) in self.mask.iter().zip(prev.mask.iter()) {
            if a != b {
                diff += 1;
            }
        }
        let denom = (self.active_pixels as f64)
            .max(prev.active_pixels as f64)
            .max(min_pixels);
        (diff as f64) / denom
    }

    /// Computes 64-bit Hamming distance between two dHashes.
    pub fn dhash_hamming(&self, prev: &Self) -> u32 {
        (self.dhash ^ prev.dhash).count_ones()
    }
}

/// Computes `<3 ms` downsampled (`<= 320 px`) max-RGB Sobel stroke mask `M_t` and 64-bit `dHash`.
pub fn compute_roi_stroke_signature(
    frame: &CaptureFrame,
    roi: Option<ScreenRectPx>,
    max_width: u32,
    grad_threshold: u16,
) -> Result<RoiStrokeSignature> {
    let expected = frame.expected_byte_len();
    if frame.width == 0 || frame.height == 0 || frame.bgra_bytes.len() < expected {
        return Err(LexiGameError::Capture(
            "invalid or truncated BGRA capture buffer".to_owned(),
        ));
    }

    let (rx, ry, rw, rh) = match roi {
        Some(r) => {
            let x0 = r.x.max(0) as u32;
            let y0 = r.y.max(0) as u32;
            if x0 >= frame.width || y0 >= frame.height || r.w == 0 || r.h == 0 {
                return Err(LexiGameError::Config(
                    "watch ROI outside frame bounds or zero-sized".to_owned(),
                ));
            }
            (
                x0,
                y0,
                r.w.min(frame.width - x0),
                r.h.min(frame.height - y0),
            )
        }
        None => (0, 0, frame.width, frame.height),
    };

    let target_w = rw.min(max_width.max(16));
    let target_h = ((rh as f64) * (target_w as f64) / (rw as f64))
        .round()
        .max(16.0) as u32;

    let mut dst = FirImage::new(target_w, target_h, PixelType::U8x4);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new()
        .crop(rx as f64, ry as f64, rw as f64, rh as f64)
        .resize_alg(ResizeAlg::Convolution(FilterType::Box));

    if let Ok(src_view) = FirImageRef::new(
        frame.width,
        frame.height,
        &frame.bgra_bytes[..expected],
        PixelType::U8x4,
    ) {
        resizer
            .resize(&src_view, &mut dst, &opts)
            .map_err(|e| LexiGameError::Ocr(format!("watch downsample failed: {e}")))?;
    } else {
        // Fallback aligned copy if caller passed an unaligned slice.
        let mut aligned = Vec::with_capacity((rw as usize) * (rh as usize) * 4);
        let stride = (frame.width as usize) * 4;
        for row in ry..(ry + rh) {
            let off = (row as usize) * stride + (rx as usize) * 4;
            aligned.extend_from_slice(&frame.bgra_bytes[off..off + (rw as usize) * 4]);
        }
        let src_owned = FirImage::from_vec_u8(rw, rh, aligned, PixelType::U8x4)
            .map_err(|e| LexiGameError::Ocr(format!("watch buffer wrap failed: {e}")))?;
        let opts_nocrop = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Box));
        resizer
            .resize(&src_owned, &mut dst, &opts_nocrop)
            .map_err(|e| LexiGameError::Ocr(format!("watch downsample failed: {e}")))?;
    }

    let bgra = dst.buffer();
    let wu = target_w as usize;
    let hu = target_h as usize;
    let area = wu * hu;

    // Max-channel luminance Y_t = max(R, G, B) preserves colored HUD fonts (gold, cyan, crimson).
    let mut y_luma = Vec::with_capacity(area);
    for px in bgra.chunks_exact(4) {
        y_luma.push(px[0].max(px[1]).max(px[2]));
    }

    // 3x3 Sobel gradient magnitude |Gx| + |Gy| > grad_threshold.
    let mut mask = vec![0_u8; area];
    let mut active_pixels = 0_usize;
    let thresh = grad_threshold as i32;

    for y in 0..hu {
        let ym1 = y.saturating_sub(1);
        let yp1 = (y + 1).min(hu - 1);
        let row_m1 = ym1 * wu;
        let row_0 = y * wu;
        let row_p1 = yp1 * wu;
        for x in 0..wu {
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(wu - 1);

            let p00 = y_luma[row_m1 + xm1] as i32;
            let p10 = y_luma[row_m1 + x] as i32;
            let p20 = y_luma[row_m1 + xp1] as i32;
            let p01 = y_luma[row_0 + xm1] as i32;
            let p21 = y_luma[row_0 + xp1] as i32;
            let p02 = y_luma[row_p1 + xm1] as i32;
            let p12 = y_luma[row_p1 + x] as i32;
            let p22 = y_luma[row_p1 + xp1] as i32;

            let gx = -p00 + p20 - 2 * p01 + 2 * p21 - p02 + p22;
            let gy = -p00 - 2 * p10 - p20 + p02 + 2 * p12 + p22;
            if gx.abs() + gy.abs() > thresh {
                mask[row_0 + x] = 1;
                active_pixels += 1;
            }
        }
    }

    let rho_stroke = (active_pixels as f64) / (area.max(1) as f64);
    let dhash = compute_mask_dhash(&mask, wu, hu);

    Ok(RoiStrokeSignature {
        width: target_w,
        height: target_h,
        mask,
        active_pixels,
        rho_stroke,
        dhash,
    })
}

/// Computes a 64-bit dHash over a 5x5 Gaussian-smoothed stroke mask downsampled to 9x8.
fn compute_mask_dhash(mask: &[u8], w: usize, h: usize) -> u64 {
    if w == 0 || h == 0 || mask.len() != w * h {
        return 0;
    }

    // Separable 5-tap Gaussian [1, 4, 6, 4, 1] / 16 over mask * 255.0.
    let mut tmp = vec![0.0_f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let xm2 = x.saturating_sub(2);
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(w - 1);
            let xp2 = (x + 2).min(w - 1);
            let acc = (mask[row + xm2] as f32)
                + 4.0 * (mask[row + xm1] as f32)
                + 6.0 * (mask[row + x] as f32)
                + 4.0 * (mask[row + xp1] as f32)
                + (mask[row + xp2] as f32);
            tmp[row + x] = (acc / 16.0) * 255.0;
        }
    }

    let mut blurred = vec![0.0_f32; w * h];
    for y in 0..h {
        let ym2 = y.saturating_sub(2) * w;
        let ym1 = y.saturating_sub(1) * w;
        let y0 = y * w;
        let yp1 = (y + 1).min(h - 1) * w;
        let yp2 = (y + 2).min(h - 1) * w;
        for x in 0..w {
            let acc = tmp[ym2 + x]
                + 4.0 * tmp[ym1 + x]
                + 6.0 * tmp[y0 + x]
                + 4.0 * tmp[yp1 + x]
                + tmp[yp2 + x];
            blurred[y0 + x] = acc / 16.0;
        }
    }

    // Area-average downsample to 9x8 grid.
    let mut grid = [0.0_f32; 9 * 8];
    for gy in 0..8 {
        let y0 = (gy * h) / 8;
        let y1 = (((gy + 1) * h) / 8).max(y0 + 1).min(h);
        for gx in 0..9 {
            let x0 = (gx * w) / 9;
            let x1 = (((gx + 1) * w) / 9).max(x0 + 1).min(w);
            let mut sum = 0.0_f32;
            let mut cnt = 0_usize;
            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    sum += blurred[row + x];
                    cnt += 1;
                }
            }
            grid[gy * 9 + gx] = sum / (cnt.max(1) as f32);
        }
    }

    let mut hash = 0_u64;
    for row in 0..8 {
        let off = row * 9;
        for col in 0..8 {
            hash <<= 1;
            if grid[off + col + 1] > grid[off + col] {
                hash |= 1;
            }
        }
    }
    hash
}

/// Edge-stabilized subtitle watch state (`Idle` -> `Unstable` -> `Stabilizing` -> `Commit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchState {
    Idle,
    Unstable,
    Stabilizing,
    Commit,
}

/// Reason a frame committed to OCR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitReason {
    Debounced,
    MaxWaitStarvationGuard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InternalState {
    Idle,
    Unstable {
        started_ms: u64,
    },
    Stabilizing {
        unstable_started_ms: u64,
        stable_since_ms: u64,
    },
}

/// Detailed tick output emitted by [`SubtitleWatchEngine::process_frame`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchTickOutcome {
    pub state: WatchState,
    pub should_run_ocr: bool,
    pub commit_reason: Option<CommitReason>,
    pub delta_edge: f64,
    pub dhash_hamming: u32,
    pub rho_stroke: f64,
    pub drm_or_empty: bool,
}

/// Stateful subtitle-watch stability and anti-starvation state machine.
pub struct SubtitleWatchEngine {
    config: WatchConfig,
    internal: InternalState,
    prev_signature: Option<RoiStrokeSignature>,
    consecutive_empty_ticks: u32,
}

impl SubtitleWatchEngine {
    pub fn new(config: WatchConfig) -> Self {
        Self {
            config,
            internal: InternalState::Idle,
            prev_signature: None,
            consecutive_empty_ticks: 0,
        }
    }

    pub fn from_preset(preset: WatchPreset) -> Self {
        Self::new(WatchConfig::from_preset(preset))
    }

    pub fn config(&self) -> &WatchConfig {
        &self.config
    }

    pub fn current_state(&self) -> WatchState {
        match self.internal {
            InternalState::Idle => WatchState::Idle,
            InternalState::Unstable { .. } => WatchState::Unstable,
            InternalState::Stabilizing { .. } => WatchState::Stabilizing,
        }
    }

    pub fn reset(&mut self) {
        self.internal = InternalState::Idle;
        self.prev_signature = None;
        self.consecutive_empty_ticks = 0;
    }

    /// Processes a single polled frame tick (`<3 ms`), returning whether OCR should commit.
    pub fn process_frame(
        &mut self,
        frame: &CaptureFrame,
        roi: Option<ScreenRectPx>,
    ) -> Result<WatchTickOutcome> {
        if let FrameGuardStatus::DrmOrEmptyFrame { .. } = diagnose_frame(frame) {
            self.reset();
            return Ok(WatchTickOutcome {
                state: WatchState::Idle,
                should_run_ocr: false,
                commit_reason: None,
                delta_edge: 0.0,
                dhash_hamming: 0,
                rho_stroke: 0.0,
                drm_or_empty: true,
            });
        }

        let sig = compute_roi_stroke_signature(
            frame,
            roi,
            self.config.downsample_max_width,
            self.config.grad_threshold,
        )?;
        let ts = frame.timestamp_ms;

        let (delta_edge, dhash_hamming, is_first) = match &self.prev_signature {
            Some(prev) => (
                sig.delta_edge(prev, self.config.min_pixels),
                sig.dhash_hamming(prev),
                false,
            ),
            None => (1.0, 64, true),
        };
        let rho_stroke = sig.rho_stroke;
        self.prev_signature = Some(sig);

        let is_empty_roi = rho_stroke < self.config.empty_rho_threshold;
        if is_empty_roi {
            self.consecutive_empty_ticks += 1;
            if self.consecutive_empty_ticks >= self.config.empty_ticks_to_idle {
                self.internal = InternalState::Idle;
                return Ok(WatchTickOutcome {
                    state: WatchState::Idle,
                    should_run_ocr: false,
                    commit_reason: None,
                    delta_edge,
                    dhash_hamming,
                    rho_stroke,
                    drm_or_empty: false,
                });
            }
        } else {
            self.consecutive_empty_ticks = 0;
        }

        let changed = is_first
            || delta_edge > self.config.t_change_edge
            || dhash_hamming >= self.config.t_change_dhash;
        let stable =
            delta_edge <= self.config.t_stable_edge && dhash_hamming <= self.config.t_stable_dhash;

        match self.internal {
            InternalState::Idle => {
                if !is_empty_roi && changed {
                    if self.config.debounce_ms == 0 {
                        return Ok(WatchTickOutcome {
                            state: WatchState::Commit,
                            should_run_ocr: true,
                            commit_reason: Some(CommitReason::Debounced),
                            delta_edge,
                            dhash_hamming,
                            rho_stroke,
                            drm_or_empty: false,
                        });
                    }
                    self.internal = InternalState::Unstable { started_ms: ts };
                    Ok(WatchTickOutcome {
                        state: WatchState::Unstable,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                } else {
                    Ok(WatchTickOutcome {
                        state: WatchState::Idle,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                }
            }
            InternalState::Unstable { started_ms } => {
                if ts.saturating_sub(started_ms) >= self.config.max_wait_ms {
                    self.internal = InternalState::Idle;
                    return Ok(WatchTickOutcome {
                        state: WatchState::Commit,
                        should_run_ocr: true,
                        commit_reason: Some(CommitReason::MaxWaitStarvationGuard),
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    });
                }

                if stable {
                    if self.config.debounce_ms == 0 {
                        self.internal = InternalState::Idle;
                        return Ok(WatchTickOutcome {
                            state: WatchState::Commit,
                            should_run_ocr: true,
                            commit_reason: Some(CommitReason::Debounced),
                            delta_edge,
                            dhash_hamming,
                            rho_stroke,
                            drm_or_empty: false,
                        });
                    }
                    self.internal = InternalState::Stabilizing {
                        unstable_started_ms: started_ms,
                        stable_since_ms: ts,
                    };
                    Ok(WatchTickOutcome {
                        state: WatchState::Stabilizing,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                } else {
                    Ok(WatchTickOutcome {
                        state: WatchState::Unstable,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                }
            }
            InternalState::Stabilizing {
                unstable_started_ms,
                stable_since_ms,
            } => {
                if !stable || changed {
                    if ts.saturating_sub(unstable_started_ms) >= self.config.max_wait_ms {
                        self.internal = InternalState::Idle;
                        return Ok(WatchTickOutcome {
                            state: WatchState::Commit,
                            should_run_ocr: true,
                            commit_reason: Some(CommitReason::MaxWaitStarvationGuard),
                            delta_edge,
                            dhash_hamming,
                            rho_stroke,
                            drm_or_empty: false,
                        });
                    }
                    self.internal = InternalState::Unstable {
                        started_ms: unstable_started_ms,
                    };
                    return Ok(WatchTickOutcome {
                        state: WatchState::Unstable,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    });
                }

                if ts.saturating_sub(stable_since_ms) >= self.config.debounce_ms {
                    self.internal = InternalState::Idle;
                    Ok(WatchTickOutcome {
                        state: WatchState::Commit,
                        should_run_ocr: true,
                        commit_reason: Some(CommitReason::Debounced),
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                } else if ts.saturating_sub(unstable_started_ms) >= self.config.max_wait_ms {
                    self.internal = InternalState::Idle;
                    Ok(WatchTickOutcome {
                        state: WatchState::Commit,
                        should_run_ocr: true,
                        commit_reason: Some(CommitReason::MaxWaitStarvationGuard),
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                } else {
                    Ok(WatchTickOutcome {
                        state: WatchState::Stabilizing,
                        should_run_ocr: false,
                        commit_reason: None,
                        delta_edge,
                        dhash_hamming,
                        rho_stroke,
                        drm_or_empty: false,
                    })
                }
            }
        }
    }
}

/// Configuration for post-OCR fuzzy deduplication & typewriter prefix merging.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DedupConfig {
    /// Minimum normalized similarity (`>= 0.92`) to suppress/upgrade near-duplicate OCR snapshots.
    pub duplicate_similarity_threshold: f64,
    /// Window in ms for suppressing duplicate snapshots (default `2500`).
    pub dedup_window_ms: u64,
    /// Minimum shared character prefix ratio (`>= 0.75`) for typewriter merge.
    pub prefix_merge_threshold: f64,
    /// Window in ms for merging growing typewriter sequences (default `2000`).
    pub prefix_window_ms: u64,
}

impl Default for DedupConfig {
    fn default() -> Self {
        Self {
            duplicate_similarity_threshold: 0.92,
            dedup_window_ms: 2500,
            prefix_merge_threshold: 0.75,
            prefix_window_ms: 2000,
        }
    }
}

/// Outcome of post-OCR text deduplication and prefix merging.
#[derive(Debug, Clone, PartialEq)]
pub enum DedupDecision {
    /// Distinct new subtitle line; append to stream.
    EmitNew(OcrSnapshot),
    /// Typewriter extension of the active line; replace `replaces_snapshot_id` in place.
    PrefixMergeInPlace(OcrSnapshot),
    /// Identical/near-duplicate line with higher mean confidence; upgrade in place.
    UpgradeConfidenceInPlace(OcrSnapshot),
    /// Duplicate flicker suppressed (`norm_sim >= 0.92` without confidence gain).
    SuppressDuplicate {
        suppressed_snapshot_id: Uuid,
        duplicate_of: Uuid,
        similarity: f64,
    },
}

/// Deduplicates sequential `OcrSnapshot`s via `strsim` (`>= 0.92`) and `75%` prefix-merge.
pub struct TextDeduplicator {
    config: DedupConfig,
    last_emitted: Option<(OcrSnapshot, String)>,
}

impl TextDeduplicator {
    pub fn new(config: DedupConfig) -> Self {
        Self {
            config,
            last_emitted: None,
        }
    }

    pub fn with_default_config() -> Self {
        Self::new(DedupConfig::default())
    }

    pub fn reset(&mut self) {
        self.last_emitted = None;
    }

    pub fn evaluate(&mut self, mut candidate: OcrSnapshot) -> DedupDecision {
        let curr_norm = normalize_snapshot_text(&candidate);
        if curr_norm.is_empty() {
            return DedupDecision::EmitNew(candidate);
        }

        let Some((prev, prev_norm)) = &self.last_emitted else {
            candidate.is_stream_update = false;
            candidate.replaces_snapshot_id = None;
            self.last_emitted = Some((candidate.clone(), curr_norm));
            return DedupDecision::EmitNew(candidate);
        };

        let elapsed_ms = candidate.timestamp_ms.saturating_sub(prev.timestamp_ms);
        let prev_chars: Vec<char> = prev_norm.chars().collect();
        let curr_chars: Vec<char> = curr_norm.chars().collect();
        let common_prefix = prev_chars
            .iter()
            .zip(curr_chars.iter())
            .take_while(|(a, b)| a == b)
            .count();

        let prefix_ratio = if prev_chars.is_empty() {
            0.0
        } else {
            (common_prefix as f64) / (prev_chars.len() as f64)
        };

        let lev_sim = strsim::normalized_levenshtein(prev_norm, &curr_norm);
        let jw_sim = strsim::jaro_winkler(prev_norm, &curr_norm);

        // Check typewriter extension BEFORE duplicate suppression so shared prefixes
        // with high Jaro-Winkler don't prematurely suppress longer continuations.
        if elapsed_ms <= self.config.prefix_window_ms
            && curr_chars.len() > prev_chars.len()
            && prefix_ratio >= self.config.prefix_merge_threshold
            && lev_sim < 0.97
        {
            candidate.is_stream_update = true;
            candidate.replaces_snapshot_id = Some(prev.snapshot_id);
            self.last_emitted = Some((candidate.clone(), curr_norm));
            return DedupDecision::PrefixMergeInPlace(candidate);
        }

        let is_near_dup = if prev_norm == &curr_norm {
            true
        } else {
            let max_sim = lev_sim.max(jw_sim);
            // Allow Jaro-Winkler >= 0.92 only when lengths are comparable (avoiding prefix inflation).
            let len_ratio = (prev_chars.len().min(curr_chars.len()) as f64)
                / (prev_chars.len().max(curr_chars.len()).max(1) as f64);
            lev_sim >= self.config.duplicate_similarity_threshold
                || (len_ratio >= 0.85 && max_sim >= self.config.duplicate_similarity_threshold)
        };

        if elapsed_ms <= self.config.dedup_window_ms && is_near_dup {
            if candidate.mean_confidence > prev.mean_confidence + 0.01 {
                candidate.is_stream_update = true;
                candidate.replaces_snapshot_id = Some(prev.snapshot_id);
                self.last_emitted = Some((candidate.clone(), curr_norm));
                return DedupDecision::UpgradeConfidenceInPlace(candidate);
            }
            return DedupDecision::SuppressDuplicate {
                suppressed_snapshot_id: candidate.snapshot_id,
                duplicate_of: prev.snapshot_id,
                similarity: lev_sim.max(jw_sim),
            };
        }

        candidate.is_stream_update = false;
        candidate.replaces_snapshot_id = None;
        self.last_emitted = Some((candidate.clone(), curr_norm));
        DedupDecision::EmitNew(candidate)
    }
}

/// Sticky session buffer retaining pinned + scrollable subtitle stream history (`last N lines`).
pub struct SubtitleStreamBuffer {
    max_entries: usize,
    entries: VecDeque<OcrSnapshot>,
    dedup: TextDeduplicator,
}

impl SubtitleStreamBuffer {
    pub fn new(max_entries: usize, dedup_config: DedupConfig) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: VecDeque::new(),
            dedup: TextDeduplicator::new(dedup_config),
        }
    }

    pub fn push(&mut self, snapshot: OcrSnapshot) -> DedupDecision {
        let decision = self.dedup.evaluate(snapshot);
        match &decision {
            DedupDecision::EmitNew(snap) => {
                if self.entries.len() == self.max_entries {
                    self.entries.pop_front();
                }
                self.entries.push_back(snap.clone());
            }
            DedupDecision::PrefixMergeInPlace(snap)
            | DedupDecision::UpgradeConfidenceInPlace(snap) => {
                if let Some(target_id) = snap.replaces_snapshot_id {
                    if let Some(pos) = self
                        .entries
                        .iter()
                        .rposition(|e| e.snapshot_id == target_id)
                    {
                        self.entries[pos] = snap.clone();
                        return decision;
                    }
                }
                if self.entries.len() == self.max_entries {
                    self.entries.pop_front();
                }
                self.entries.push_back(snap.clone());
            }
            DedupDecision::SuppressDuplicate { .. } => {}
        }
        decision
    }

    pub fn entries(&self) -> &VecDeque<OcrSnapshot> {
        &self.entries
    }

    pub fn latest(&self) -> Option<&OcrSnapshot> {
        self.entries.back()
    }
}

/// Joins normalized sentence texts from an `OcrSnapshot` for similarity comparison.
pub fn normalize_snapshot_text(snapshot: &OcrSnapshot) -> String {
    let raw = if !snapshot.sentences.is_empty() {
        snapshot
            .sentences
            .iter()
            .map(|s| s.text.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        snapshot
            .words
            .iter()
            .map(|w| w.raw_text.trim())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };

    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

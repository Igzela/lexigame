//! Native Rust PP-OCR SVTR line rectification, CTC greedy decoding,
//! `return_word_box` CTC peak grouping, and vertical Sobel whitespace projection word splitting.

use std::path::Path;

use image::RgbImage;
use lexigame_types::{LexiGameError, Result};
use ndarray::{Array4, ArrayView2};
use serde::{Deserialize, Serialize};

use crate::preprocess::max_rgb_luma_image;

/// Configuration for SVTR text line recognition & CTC word-box alignment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvtrConfig {
    /// Fixed input height expected by PP-OCRv4/v5 SVTR models (default `48`).
    pub rec_image_height: u32,
    pub min_crop_width: u32,
    pub max_crop_width: u32,
    /// Channel order (`true` = BGR matching standard PaddleOCR ONNX weights).
    pub use_bgr: bool,
    /// Enable vertical Sobel whitespace projection whenever CTC boxes disagree with tokens.
    pub enable_sobel_projection_fallback: bool,
}

impl Default for SvtrConfig {
    fn default() -> Self {
        Self {
            rec_image_height: 48,
            min_crop_width: 32,
            max_crop_width: 1024,
            use_bgr: true,
            enable_sobel_projection_fallback: true,
        }
    }
}

/// CTC character dictionary where index `0` is reserved for the CTC blank token.
#[derive(Debug, Clone)]
pub struct CharacterDict {
    /// Index 0 = `<blank>`, indices `1..` = vocabulary characters.
    tokens: Vec<String>,
}

impl CharacterDict {
    /// Builds a dictionary from file lines (`use_space_char` appends `' '` if not present).
    pub fn from_file(path: &Path, use_space_char: bool) -> Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            LexiGameError::Ocr(format!(
                "failed to read OCR character dict `{}`: {e}",
                path.display()
            ))
        })?;
        let lines: Vec<String> = content
            .lines()
            .map(|l| l.trim_end_matches('\r').to_owned())
            .collect();
        Ok(Self::from_lines(&lines, use_space_char))
    }

    pub fn from_lines<S: AsRef<str>>(lines: &[S], use_space_char: bool) -> Self {
        let mut tokens = Vec::with_capacity(lines.len() + 2);
        tokens.push(String::new()); // Index 0: CTC blank
        for line in lines {
            let s = line.as_ref();
            if !s.is_empty() {
                tokens.push(s.to_owned());
            }
        }
        if use_space_char && !tokens.iter().any(|t| t == " ") {
            tokens.push(" ".to_owned());
        }
        Self { tokens }
    }

    /// Compact ASCII + English punctuation dictionary (useful for offline tests & fallback).
    pub fn default_ascii_en() -> Self {
        let chars: Vec<String> = (33_u8..=126_u8).map(|b| (b as char).to_string()).collect();
        Self::from_lines(&chars, true)
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.len() <= 1
    }

    pub fn get(&self, idx: usize) -> Option<&str> {
        if idx == 0 {
            None
        } else {
            self.tokens.get(idx).map(String::as_str)
        }
    }

    pub fn index_of(&self, ch: &str) -> Option<usize> {
        self.tokens
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, t)| t.as_str() == ch)
            .map(|(i, _)| i)
    }

    /// Ensures trailing space token exists if model output class dimension is `self.len() + 1`.
    pub fn fit_num_classes(&self, num_classes: usize) -> Self {
        if num_classes == self.tokens.len() + 1 && !self.tokens.iter().any(|t| t == " ") {
            let mut next = self.tokens.clone();
            next.push(" ".to_owned());
            Self { tokens: next }
        } else {
            self.clone()
        }
    }
}

/// Word bounding span inside a rectified horizontal text-line crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CtcWordBox {
    pub text: String,
    pub confidence: f32,
    pub x_start_px: f32,
    pub x_end_px: f32,
    pub timestep_span: (usize, usize),
}

/// Result of decoding one rectified line crop via SVTR CTC + optional Sobel projection refinement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CtcLineResult {
    pub text: String,
    pub confidence: f32,
    pub words: Vec<CtcWordBox>,
    pub used_sobel_fallback: bool,
}

/// Perspective/bilinear quad crop of a detected text line into a horizontal strip of height `rec_height`.
pub fn rectify_line_crop(
    src: &RgbImage,
    quad: &[(f32, f32); 4],
    rec_height: u32,
    min_width: u32,
    max_width: u32,
) -> RgbImage {
    let [tl, tr, br, bl] = *quad;
    let top_w = dist(tl, tr);
    let bot_w = dist(bl, br);
    let left_h = dist(tl, bl);
    let right_h = dist(tr, br);

    let box_w = top_w.max(bot_w).max(1.0);
    let box_h = left_h.max(right_h).max(1.0);
    let aspect = box_w / box_h;

    let target_h = rec_height.max(8);
    let target_w = ((target_h as f32) * aspect)
        .round()
        .clamp(min_width.max(8) as f32, max_width.max(32) as f32) as u32;

    let (src_w, src_h) = src.dimensions();
    let mut dst = RgbImage::new(target_w, target_h);
    if src_w == 0 || src_h == 0 {
        return dst;
    }

    let max_sx = (src_w - 1) as f32;
    let max_sy = (src_h - 1) as f32;

    for dy in 0..target_h {
        let v = if target_h > 1 {
            (dy as f32) / ((target_h - 1) as f32)
        } else {
            0.5
        };
        for dx in 0..target_w {
            let u = if target_w > 1 {
                (dx as f32) / ((target_w - 1) as f32)
            } else {
                0.5
            };

            let sx = (1.0 - u) * (1.0 - v) * tl.0
                + u * (1.0 - v) * tr.0
                + u * v * br.0
                + (1.0 - u) * v * bl.0;
            let sy = (1.0 - u) * (1.0 - v) * tl.1
                + u * (1.0 - v) * tr.1
                + u * v * br.1
                + (1.0 - u) * v * bl.1;

            let px = sample_rgb_bilinear(src, sx.clamp(0.0, max_sx), sy.clamp(0.0, max_sy));
            dst.put_pixel(dx, dy, px);
        }
    }

    dst
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    (dx * dx + dy * dy).sqrt()
}

fn sample_rgb_bilinear(img: &RgbImage, x: f32, y: f32) -> image::Rgb<u8> {
    let (w, h) = img.dimensions();
    let x0 = (x.floor() as u32).min(w - 1);
    let y0 = (y.floor() as u32).min(h - 1);
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - (x0 as f32);
    let fy = y - (y0 as f32);

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let mut out = [0_u8; 3];
    for c in 0..3 {
        let top = (p00[c] as f32) * (1.0 - fx) + (p10[c] as f32) * fx;
        let bot = (p01[c] as f32) * (1.0 - fx) + (p11[c] as f32) * fx;
        let val = top * (1.0 - fy) + bot * fy;
        out[c] = val.round().clamp(0.0, 255.0) as u8;
    }
    image::Rgb(out)
}

/// Packs a batch of rectified line crops (all having height `rec_image_height`) into
/// an `[N, 3, H, W_pad]` normalized tensor (`((px / 255.0) - 0.5) / 0.5`).
pub fn prepare_svtr_batch_tensor(crops: &[RgbImage], config: &SvtrConfig) -> Array4<f32> {
    let n = crops.len();
    let h = config.rec_image_height as usize;
    let max_w = crops
        .iter()
        .map(|c| c.width())
        .max()
        .unwrap_or(config.min_crop_width)
        .max(config.min_crop_width);
    let w_pad = (max_w.div_ceil(8) * 8) as usize;

    let mut data = vec![0.0_f32; n * 3 * h * w_pad];
    let hw = h * w_pad;

    for (b_idx, crop) in crops.iter().enumerate() {
        let cw = (crop.width() as usize).min(w_pad);
        let ch = (crop.height() as usize).min(h);
        let raw = crop.as_raw();
        let src_w = crop.width() as usize;
        let batch_off = b_idx * 3 * hw;

        for y in 0..ch {
            for x in 0..cw {
                let s_idx = (y * src_w + x) * 3;
                let r = ((raw[s_idx] as f32 / 255.0) - 0.5) / 0.5;
                let g = ((raw[s_idx + 1] as f32 / 255.0) - 0.5) / 0.5;
                let b = ((raw[s_idx + 2] as f32 / 255.0) - 0.5) / 0.5;

                let p_idx = y * w_pad + x;
                if config.use_bgr {
                    data[batch_off + p_idx] = b;
                    data[batch_off + hw + p_idx] = g;
                    data[batch_off + 2 * hw + p_idx] = r;
                } else {
                    data[batch_off + p_idx] = r;
                    data[batch_off + hw + p_idx] = g;
                    data[batch_off + 2 * hw + p_idx] = b;
                }
            }
        }
    }

    Array4::from_shape_vec((n, 3, h, w_pad), data)
        .expect("SVTR batch tensor shape matches allocated buffer")
}

/// Decodes an SVTR `[T, C]` logits/probability matrix using CTC greedy decoding and
/// groups non-whitespace CTC character peaks into word bounding spans (`return_word_box`).
pub fn ctc_decode_with_word_boxes(
    logits_or_probs: ArrayView2<'_, f32>,
    dict: &CharacterDict,
    crop_width_px: f32,
) -> CtcLineResult {
    let timesteps = logits_or_probs.nrows();
    let num_classes = logits_or_probs.ncols();
    if timesteps == 0 || num_classes == 0 {
        return CtcLineResult {
            text: String::new(),
            confidence: 0.0,
            words: Vec::new(),
            used_sobel_fallback: false,
        };
    }

    let fitted_dict = dict.fit_num_classes(num_classes);

    #[derive(Clone)]
    struct EmittedChar {
        ch: String,
        prob: f32,
        t_start: usize,
        t_end: usize,
    }

    let mut emitted: Vec<EmittedChar> = Vec::new();
    let mut prev_idx: usize = 0;

    for t in 0..timesteps {
        let row = logits_or_probs.row(t);
        let (best_idx, best_prob) = argmax_prob(row.as_slice().unwrap_or(&[]));
        let (best_idx, best_prob) = if row.as_slice().is_none() {
            let owned: Vec<f32> = row.iter().copied().collect();
            argmax_prob(&owned)
        } else {
            (best_idx, best_prob)
        };

        if best_idx != 0 {
            if best_idx == prev_idx {
                if let Some(last) = emitted.last_mut() {
                    last.t_end = t + 1;
                    last.prob = last.prob.max(best_prob);
                }
            } else if let Some(ch) = fitted_dict.get(best_idx) {
                emitted.push(EmittedChar {
                    ch: ch.to_owned(),
                    prob: best_prob,
                    t_start: t,
                    t_end: t + 1,
                });
            }
        }
        prev_idx = best_idx;
    }

    let mut full_text = String::new();
    let mut total_prob = 0.0_f32;
    let mut total_chars = 0_usize;

    for ec in &emitted {
        full_text.push_str(&ec.ch);
        total_prob += ec.prob;
        total_chars += 1;
    }

    let mut words = Vec::new();
    let mut cur_text = String::new();
    let mut cur_probs = Vec::new();
    let mut cur_t_start = usize::MAX;
    let mut cur_t_end = 0_usize;

    let flush_word = |words: &mut Vec<CtcWordBox>,
                      text: &mut String,
                      probs: &mut Vec<f32>,
                      t_start: &mut usize,
                      t_end: &mut usize| {
        if text.is_empty() {
            return;
        }
        let mean_p = probs.iter().sum::<f32>() / (probs.len().max(1) as f32);
        let x0 = ((*t_start as f32) / (timesteps as f32)) * crop_width_px;
        let x1 = ((*t_end as f32) / (timesteps as f32)) * crop_width_px;
        words.push(CtcWordBox {
            text: std::mem::take(text),
            confidence: mean_p,
            x_start_px: x0.clamp(0.0, crop_width_px),
            x_end_px: x1.clamp(x0 + 1.0, crop_width_px).min(crop_width_px),
            timestep_span: (*t_start, *t_end),
        });
        probs.clear();
        *t_start = usize::MAX;
        *t_end = 0;
    };

    for ec in &emitted {
        if ec.ch.trim().is_empty() {
            flush_word(
                &mut words,
                &mut cur_text,
                &mut cur_probs,
                &mut cur_t_start,
                &mut cur_t_end,
            );
        } else {
            cur_text.push_str(&ec.ch);
            cur_probs.push(ec.prob);
            cur_t_start = cur_t_start.min(ec.t_start);
            cur_t_end = cur_t_end.max(ec.t_end);
        }
    }
    flush_word(
        &mut words,
        &mut cur_text,
        &mut cur_probs,
        &mut cur_t_start,
        &mut cur_t_end,
    );

    let line_conf = if total_chars == 0 {
        0.0
    } else {
        total_prob / (total_chars as f32)
    };

    CtcLineResult {
        text: full_text.trim().to_owned(),
        confidence: line_conf,
        words,
        used_sobel_fallback: false,
    }
}

fn argmax_prob(row: &[f32]) -> (usize, f32) {
    if row.is_empty() {
        return (0, 0.0);
    }

    let mut max_idx = 0_usize;
    let mut max_val = f32::NEG_INFINITY;
    let mut sum = 0.0_f32;
    let mut all_unit = true;

    for (i, &v) in row.iter().enumerate() {
        if !(0.0..=1.0).contains(&v) {
            all_unit = false;
        }
        sum += v;
        if v > max_val {
            max_val = v;
            max_idx = i;
        }
    }

    // If values already form a normalized probability distribution, return directly;
    // otherwise apply numerically stable softmax around `max_val`.
    if all_unit && (sum - 1.0).abs() <= 0.05 {
        (max_idx, max_val.clamp(0.0, 1.0))
    } else {
        let mut exp_sum = 0.0_f64;
        for &v in row {
            exp_sum += ((v - max_val) as f64).exp();
        }
        let prob = (1.0_f64 / exp_sum.max(1e-12)) as f32;
        (max_idx, prob.clamp(0.0, 1.0))
    }
}

/// Decodes an SVTR line output and automatically runs the vertical Sobel whitespace projection
/// word splitter whenever CTC word-box alignment mismatches token count or collapses word boxes.
pub fn decode_line_with_word_boxes(
    logits_or_probs: ArrayView2<'_, f32>,
    dict: &CharacterDict,
    rectified_crop: &RgbImage,
    config: &SvtrConfig,
) -> CtcLineResult {
    let crop_w = rectified_crop.width() as f32;
    let mut ctc = ctc_decode_with_word_boxes(logits_or_probs, dict, crop_w);
    if ctc.text.is_empty() {
        return ctc;
    }

    let whitespace_tokens: Vec<&str> = ctc.text.split_whitespace().collect();
    let needs_fallback = config.enable_sobel_projection_fallback
        && whitespace_tokens.len() > 1
        && needs_projection_refinement(&whitespace_tokens, &ctc.words, crop_w);

    if needs_fallback {
        let splits =
            split_words_by_sobel_projection(rectified_crop, &whitespace_tokens, ctc.confidence);
        if splits.len() == whitespace_tokens.len() {
            ctc.words = splits;
            ctc.used_sobel_fallback = true;
        }
    }

    ctc
}

fn needs_projection_refinement(
    tokens: &[&str],
    ctc_words: &[CtcWordBox],
    crop_width_px: f32,
) -> bool {
    if ctc_words.len() != tokens.len() {
        return true;
    }
    let total_w: f32 = ctc_words.iter().map(|w| w.x_end_px - w.x_start_px).sum();
    if total_w < crop_width_px * 0.25 {
        return true;
    }
    for w in ctc_words {
        if w.x_end_px - w.x_start_px < 2.0 {
            return true;
        }
    }
    false
}

/// Vertical Sobel whitespace projection word splitter (`ocr-and-selection.md` §5.1.2):
/// computes `C[x] = sum_y |sobel_x(x, y)|`, locates `K - 1` deepest valleys constrained
/// monotonically to proportional token widths, and returns non-overlapping word spans.
pub fn split_words_by_sobel_projection(
    crop: &RgbImage,
    tokens: &[&str],
    line_confidence: f32,
) -> Vec<CtcWordBox> {
    let (w, h) = crop.dimensions();
    if tokens.is_empty() || w == 0 || h == 0 {
        return Vec::new();
    }
    if tokens.len() == 1 {
        return vec![CtcWordBox {
            text: tokens[0].to_owned(),
            confidence: line_confidence,
            x_start_px: 0.0,
            x_end_px: w as f32,
            timestep_span: (0, 1),
        }];
    }

    let luma = max_rgb_luma_image(crop);
    let raw = luma.as_raw();
    let wu = w as usize;
    let hu = h as usize;

    // Column energy C[x] = sum_y |Gx(x, y)|.
    let mut energy = vec![0.0_f32; wu];
    for y in 1..hu.saturating_sub(1) {
        let rm1 = (y - 1) * wu;
        let r0 = y * wu;
        let rp1 = (y + 1) * wu;
        for x in 1..wu.saturating_sub(1) {
            let gx = -(raw[rm1 + x - 1] as i32) + (raw[rm1 + x + 1] as i32)
                - 2 * (raw[r0 + x - 1] as i32)
                + 2 * (raw[r0 + x + 1] as i32)
                - (raw[rp1 + x - 1] as i32)
                + (raw[rp1 + x + 1] as i32);
            energy[x] += gx.abs() as f32;
        }
    }

    // Light 3-tap smoothing [1, 2, 1] / 4 to suppress sub-glyph inner gaps.
    let mut smooth = vec![0.0_f32; wu];
    for x in 0..wu {
        let l = if x > 0 { energy[x - 1] } else { energy[x] };
        let r = if x + 1 < wu { energy[x + 1] } else { energy[x] };
        smooth[x] = (l + 2.0 * energy[x] + r) * 0.25;
    }

    let max_e = smooth.iter().copied().fold(0.0_f32, f32::max);
    let active_thresh = max_e * 0.06;
    let ink_left = smooth.iter().position(|&v| v > active_thresh).unwrap_or(0);
    let ink_right = smooth
        .iter()
        .rposition(|&v| v > active_thresh)
        .map(|p| (p + 1).min(wu))
        .unwrap_or(wu);
    let active_span = (ink_right.saturating_sub(ink_left)).max(tokens.len() * 2);

    // Proportional character length weights (counting inter-word spaces as ~0.8 char).
    let char_lens: Vec<f32> = tokens
        .iter()
        .map(|t| (t.chars().count().max(1)) as f32)
        .collect();
    let total_units: f32 = char_lens.iter().sum::<f32>() + ((tokens.len() - 1) as f32) * 0.8;

    let mut cut_xs = Vec::with_capacity(tokens.len() + 1);
    cut_xs.push(ink_left);

    let mut cum_units = 0.0_f32;
    let slack = ((active_span as f32) / (tokens.len() as f32) * 0.42).max(4.0);
    let min_word_px = 2_usize;

    for (idx, &clen) in char_lens.iter().enumerate().take(tokens.len() - 1) {
        cum_units += clen + 0.4;
        let expected = ink_left as f32 + (cum_units / total_units) * (active_span as f32);
        cum_units += 0.4;

        let prev_cut = *cut_xs.last().unwrap_or(&ink_left);
        let remaining_tokens = tokens.len() - 1 - idx;
        let lo = ((expected - slack).floor() as usize)
            .max(prev_cut + min_word_px)
            .min(ink_right.saturating_sub(remaining_tokens * min_word_px));
        let hi = ((expected + slack).ceil() as usize)
            .min(ink_right.saturating_sub(remaining_tokens * min_word_px))
            .max(lo);

        let mut best_x = ((lo + hi) / 2).min(wu.saturating_sub(1));
        let mut best_val = f32::INFINITY;
        for (x, &val) in smooth
            .iter()
            .enumerate()
            .take(hi.min(wu.saturating_sub(1)) + 1)
            .skip(lo)
        {
            if val < best_val {
                best_val = val;
                best_x = x;
            }
        }
        cut_xs.push(best_x);
    }
    cut_xs.push(ink_right);

    let mut out = Vec::with_capacity(tokens.len());
    for (i, tok) in tokens.iter().enumerate() {
        let x0 = cut_xs[i] as f32;
        let x1 = (cut_xs[i + 1] as f32).max(x0 + 1.0);
        out.push(CtcWordBox {
            text: (*tok).to_owned(),
            confidence: line_confidence,
            x_start_px: x0,
            x_end_px: x1,
            timestep_span: (i, i + 1),
        });
    }
    out
}

/// Projects a word's horizontal interval `[x_start_px, x_end_px]` inside a rectified
/// crop of width `crop_w` back onto the source line `quad` `[tl, tr, br, bl]`.
pub fn map_crop_word_to_image_bbox(
    quad: &[(f32, f32); 4],
    x_start_px: f32,
    x_end_px: f32,
    crop_w: f32,
) -> (f32, f32, f32, f32) {
    let denom = crop_w.max(1.0);
    let u0 = (x_start_px / denom).clamp(0.0, 1.0);
    let u1 = (x_end_px / denom).clamp(u0, 1.0);
    let [tl, tr, br, bl] = *quad;

    let lerp = |a: (f32, f32), b: (f32, f32), t: f32| -> (f32, f32) {
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };
    let p_tl = lerp(tl, tr, u0);
    let p_tr = lerp(tl, tr, u1);
    let p_bl = lerp(bl, br, u0);
    let p_br = lerp(bl, br, u1);

    let min_x = p_tl.0.min(p_tr.0).min(p_bl.0).min(p_br.0);
    let max_x = p_tl.0.max(p_tr.0).max(p_bl.0).max(p_br.0);
    let min_y = p_tl.1.min(p_tr.1).min(p_bl.1).min(p_br.1);
    let max_y = p_tl.1.max(p_tr.1).max(p_bl.1).max(p_br.1);

    (
        min_x,
        min_y,
        (max_x - min_x).max(1.0),
        (max_y - min_y).max(1.0),
    )
}

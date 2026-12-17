//! Reading-order clustering (recursive XY-cut), line grouping, de-hyphenation,
//! UTF-8 `(char_start, char_end)` alignment, Voronoi padded hit-testing, and span selection.

use lexigame_types::{
    slice_char_span, LookupRequest, NormalizedRect, OcrDimensions, OcrEngineKind, OcrSentence,
    OcrSnapshot, OcrWord, SelectionMode, SourceMode,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Raw word detection produced by an OCR backend before layout clustering and offset alignment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawWordDetection {
    pub raw_text: String,
    pub confidence: f32,
    /// Bounding box `(x, y, w, h)` in full-frame physical pixels.
    pub bbox_px: (f32, f32, f32, f32),
}

/// Parameters controlling XY-cut column splitting, line grouping, and sentence segmentation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutConfig {
    /// Minimum vertical whitespace gutter width as a multiple of `median_line_height` (default `1.5`).
    pub column_gutter_ratio: f32,
    /// Minimum vertical overlap fraction (`0.60`) required to consider left/right clusters multi-column.
    pub column_height_coverage: f32,
    /// Minimum vertical IoU for two words to share the same visual line (default `0.45`).
    pub line_iou_threshold: f32,
    /// Vertical gap ratio above which a paragraph/sentence break is forced (default `1.4`).
    pub paragraph_gap_ratio: f32,
    /// Mean confidence below which `low_confidence_flag` is set (default `0.72`).
    pub low_confidence_threshold: f32,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            column_gutter_ratio: 1.5,
            column_height_coverage: 0.60,
            line_iou_threshold: 0.45,
            paragraph_gap_ratio: 1.4,
            low_confidence_threshold: 0.72,
        }
    }
}

/// Strips outer punctuation while preserving inner apostrophes, hyphens, and gaming symbols
/// (`"slain," -> "slain"`, `"You've" -> "You've"`, `"+25%" -> "+25%"`, `"4.5s," -> "4.5s"`).
pub fn clean_lookup_token(raw_token: &str) -> String {
    const TRIM_CHARS: &[char] = &[
        '.', ',', ';', ':', '!', '?', '"', '\'', '(', ')', '[', ']', '{', '}', '—', '–', '…',
    ];
    let trimmed = raw_token.trim_matches(TRIM_CHARS);
    if trimmed.is_empty() {
        raw_token.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Performs recursive XY-cut multi-column clustering and line grouping on raw word detections.
pub fn cluster_reading_order(
    detections: &[RawWordDetection],
    config: &LayoutConfig,
) -> Vec<(usize, Vec<RawWordDetection>)> {
    if detections.is_empty() {
        return Vec::new();
    }

    let mut heights: Vec<f32> = detections.iter().map(|d| d.bbox_px.3.max(1.0)).collect();
    heights.sort_by(f32::total_cmp);
    let median_h = heights[heights.len() / 2];

    let all_indices: Vec<usize> = (0..detections.len()).collect();
    let mut columns: Vec<Vec<usize>> = Vec::new();
    recursive_xy_cut(detections, &all_indices, median_h, config, &mut columns);

    let mut clustered_lines: Vec<(usize, Vec<RawWordDetection>)> = Vec::new();
    for (col_id, col_indices) in columns.into_iter().enumerate() {
        let lines = group_cluster_into_lines(detections, &col_indices, config.line_iou_threshold);
        for line in lines {
            clustered_lines.push((col_id, line));
        }
    }

    clustered_lines
}

fn recursive_xy_cut(
    detections: &[RawWordDetection],
    indices: &[usize],
    median_h: f32,
    config: &LayoutConfig,
    out_leaf_clusters: &mut Vec<Vec<usize>>,
) {
    if indices.len() <= 1 {
        if !indices.is_empty() {
            out_leaf_clusters.push(indices.to_vec());
        }
        return;
    }

    let (_min_x, min_y, _max_x, max_y) = cluster_bounds(detections, indices);
    let cluster_h = (max_y - min_y).max(1.0);

    // 1. Check for a vertical column gutter (X-cut) first when both sides span substantial height,
    // so side-by-side columns are read top-to-bottom per column even if row Y positions align.
    if cluster_h >= median_h * 1.5 {
        if let Some((x_cut, left_idx, right_idx)) =
            find_best_x_cut(detections, indices, min_y, max_y, median_h, config)
        {
            let _ = x_cut;
            recursive_xy_cut(detections, &left_idx, median_h, config, out_leaf_clusters);
            recursive_xy_cut(detections, &right_idx, median_h, config, out_leaf_clusters);
            return;
        }
    }

    // 2. Otherwise check for a full-width horizontal paragraph/header cut (Y-cut),
    // which separates e.g. a spanning banner header from a multi-column body beneath it.
    if let Some((top_idx, bot_idx)) =
        find_best_y_cut(detections, indices, median_h * config.paragraph_gap_ratio)
    {
        recursive_xy_cut(detections, &top_idx, median_h, config, out_leaf_clusters);
        recursive_xy_cut(detections, &bot_idx, median_h, config, out_leaf_clusters);
        return;
    }

    out_leaf_clusters.push(indices.to_vec());
}

fn cluster_bounds(detections: &[RawWordDetection], indices: &[usize]) -> (f32, f32, f32, f32) {
    indices.iter().fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(x0, y0, x1, y1), &idx| {
            let b = detections[idx].bbox_px;
            (
                x0.min(b.0),
                y0.min(b.1),
                x1.max(b.0 + b.2),
                y1.max(b.1 + b.3),
            )
        },
    )
}

fn find_best_x_cut(
    detections: &[RawWordDetection],
    indices: &[usize],
    min_y: f32,
    max_y: f32,
    median_h: f32,
    config: &LayoutConfig,
) -> Option<(f32, Vec<usize>, Vec<usize>)> {
    let mut x_intervals: Vec<(f32, f32)> = indices
        .iter()
        .map(|&i| {
            let b = detections[i].bbox_px;
            (b.0, b.0 + b.2.max(1.0))
        })
        .collect();
    x_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (s, e) in x_intervals {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }

    if merged.len() < 2 {
        return None;
    }

    let min_gutter = median_h * config.column_gutter_ratio;
    let cluster_h = (max_y - min_y).max(1.0);
    let mut best: Option<(f32, f32, Vec<usize>, Vec<usize>)> = None;

    for pair in merged.windows(2) {
        let gap_start = pair[0].1;
        let gap_end = pair[1].0;
        let gap_w = gap_end - gap_start;
        if gap_w <= min_gutter {
            continue;
        }
        let cut_x = 0.5 * (gap_start + gap_end);
        let mut left = Vec::new();
        let mut right = Vec::new();
        for &i in indices {
            let b = detections[i].bbox_px;
            let cx = b.0 + 0.5 * b.2;
            if cx < cut_x {
                left.push(i);
            } else {
                right.push(i);
            }
        }
        if left.is_empty() || right.is_empty() {
            continue;
        }

        let (_, ly0, _, ly1) = cluster_bounds(detections, &left);
        let (_, ry0, _, ry1) = cluster_bounds(detections, &right);
        let overlap_y = (ly1.min(ry1) - ly0.max(ry0)).max(0.0);
        let coverage = overlap_y / cluster_h;

        if coverage >= config.column_height_coverage {
            let take = best.as_ref().is_none_or(|b| gap_w > b.0);
            if take {
                best = Some((gap_w, cut_x, left, right));
            }
        }
    }

    best.map(|(_, cut_x, l, r)| (cut_x, l, r))
}

fn find_best_y_cut(
    detections: &[RawWordDetection],
    indices: &[usize],
    min_y_gap: f32,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let mut y_intervals: Vec<(f32, f32)> = indices
        .iter()
        .map(|&i| {
            let b = detections[i].bbox_px;
            (b.1, b.1 + b.3.max(1.0))
        })
        .collect();
    y_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (s, e) in y_intervals {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }

    if merged.len() < 2 {
        return None;
    }

    let mut best_gap = 0.0_f32;
    let mut best_cut = None;
    for pair in merged.windows(2) {
        let gap = pair[1].0 - pair[0].1;
        if gap > min_y_gap && gap > best_gap {
            best_gap = gap;
            best_cut = Some(0.5 * (pair[0].1 + pair[1].0));
        }
    }

    let cut_y = best_cut?;
    let mut top = Vec::new();
    let mut bot = Vec::new();
    for &i in indices {
        let b = detections[i].bbox_px;
        let cy = b.1 + 0.5 * b.3;
        if cy < cut_y {
            top.push(i);
        } else {
            bot.push(i);
        }
    }
    if top.is_empty() || bot.is_empty() {
        None
    } else {
        Some((top, bot))
    }
}

fn group_cluster_into_lines(
    detections: &[RawWordDetection],
    indices: &[usize],
    iou_threshold: f32,
) -> Vec<Vec<RawWordDetection>> {
    let mut sorted: Vec<RawWordDetection> =
        indices.iter().map(|&i| detections[i].clone()).collect();
    sorted.sort_by(|a, b| {
        let ay = a.bbox_px.1 + 0.5 * a.bbox_px.3;
        let by = b.bbox_px.1 + 0.5 * b.bbox_px.3;
        ay.total_cmp(&by)
            .then_with(|| a.bbox_px.0.total_cmp(&b.bbox_px.0))
    });

    struct LineAcc {
        y0: f32,
        y1: f32,
        words: Vec<RawWordDetection>,
    }

    let mut lines: Vec<LineAcc> = Vec::new();
    for w in sorted {
        let wy0 = w.bbox_px.1;
        let wh = w.bbox_px.3.max(1.0);
        let wy1 = wy0 + wh;
        let wyc = wy0 + 0.5 * wh;

        let mut placed = false;
        for line in lines.iter_mut().rev() {
            let line_h = (line.y1 - line.y0).max(1.0);
            let line_yc = 0.5 * (line.y0 + line.y1);
            let inter = (line.y1.min(wy1) - line.y0.max(wy0)).max(0.0);
            let union = (line.y1.max(wy1) - line.y0.min(wy0)).max(1.0);
            let iou_y = inter / union;
            let center_close = (line_yc - wyc).abs() < 0.5 * line_h.min(wh);

            if iou_y >= iou_threshold || center_close {
                line.y0 = line.y0.min(wy0);
                line.y1 = line.y1.max(wy1);
                line.words.push(w.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            lines.push(LineAcc {
                y0: wy0,
                y1: wy1,
                words: vec![w],
            });
        }
    }

    lines.sort_by(|a, b| (0.5 * (a.y0 + a.y1)).total_cmp(&(0.5 * (b.y0 + b.y1))));
    for line in &mut lines {
        line.words
            .sort_by(|a, b| a.bbox_px.0.total_cmp(&b.bbox_px.0));
    }

    lines.into_iter().map(|l| l.words).collect()
}

/// Builds a complete Seam-3-compliant `OcrSnapshot` from raw word detections:
/// - Recursive XY-cut column clustering
/// - Line grouping and soft-hyphenation merging (`joined_from_hyphen`)
/// - Sentence splitting via terminal punctuation & paragraph spacing
/// - Exact Unicode scalar `(char_start, char_end)` alignment inside `OcrSentence::text`
#[allow(clippy::too_many_arguments)]
pub fn build_ocr_snapshot(
    frame_id: u64,
    timestamp_ms: u64,
    source_mode: SourceMode,
    engine: OcrEngineKind,
    latency_ms: u32,
    image_dimensions: OcrDimensions,
    detections: &[RawWordDetection],
    config: &LayoutConfig,
) -> OcrSnapshot {
    let clustered_lines = cluster_reading_order(detections, config);

    let mut heights: Vec<f32> = detections.iter().map(|d| d.bbox_px.3.max(1.0)).collect();
    heights.sort_by(f32::total_cmp);
    let median_word_h = heights.get(heights.len() / 2).copied().unwrap_or(16.0);

    let mut lines_meta: Vec<(usize, f32, f32, Vec<RawWordDetection>)> = clustered_lines
        .into_iter()
        .map(|(col_id, words)| {
            let min_y = words
                .iter()
                .map(|w| w.bbox_px.1)
                .fold(f32::INFINITY, f32::min);
            let max_y = words
                .iter()
                .map(|w| w.bbox_px.1 + w.bbox_px.3)
                .fold(f32::NEG_INFINITY, f32::max);
            (col_id, min_y, max_y, words)
        })
        .collect();

    #[derive(Clone)]
    struct PendingWord {
        line_index: usize,
        sentence_id: usize,
        raw_text: String,
        clean_text: String,
        confidence: f32,
        bbox_px: (f32, f32, f32, f32),
        joined_from_hyphen: bool,
        /// When two physical words form one hyphen-wrapped token, the second carries no separate
        /// emission into the sentence text and shares the first's `(char_start, char_end)`.
        shares_prev_span: bool,
        trailing_punct_for_text: String,
    }

    let mut pending_words: Vec<PendingWord> = Vec::new();
    let mut current_sentence_id = 0_usize;
    let mut sentence_has_words = false;
    let mut prev_col_id: Option<usize> = None;
    let mut prev_line_max_y: Option<f32> = None;

    let mut line_idx = 0_usize;
    while line_idx < lines_meta.len() {
        let col_id = lines_meta[line_idx].0;
        let min_y = lines_meta[line_idx].1;

        if sentence_has_words {
            let column_changed = prev_col_id.is_some_and(|c| c != col_id);
            let paragraph_break = prev_line_max_y
                .is_some_and(|py| (min_y - py) > median_word_h * config.paragraph_gap_ratio);
            if column_changed || paragraph_break {
                current_sentence_id += 1;
                sentence_has_words = false;
            }
        }

        let words_len = lines_meta[line_idx].3.len();
        let mut w_idx = 0_usize;
        while w_idx < words_len {
            let w = lines_meta[line_idx].3[w_idx].clone();
            let is_last_on_line = w_idx + 1 == words_len;

            // Check soft-hyphenation wrap across consecutive lines in the same column.
            let hyphen_continuation = if is_last_on_line
                && line_idx + 1 < lines_meta.len()
                && lines_meta[line_idx + 1].0 == col_id
                && !lines_meta[line_idx + 1].3.is_empty()
            {
                let next_min_y = lines_meta[line_idx + 1].1;
                let curr_max_y = lines_meta[line_idx].2;
                let same_paragraph =
                    (next_min_y - curr_max_y) <= median_word_h * config.paragraph_gap_ratio;
                let ends_with_hyphen =
                    w.raw_text.ends_with('-') || w.raw_text.ends_with('\u{00AD}');
                let stem = w.raw_text.trim_end_matches(['-', '\u{00AD}']);
                let stem_alpha = stem.chars().last().is_some_and(char::is_alphabetic);
                let next_word = &lines_meta[line_idx + 1].3[0];
                let next_alpha = next_word
                    .raw_text
                    .chars()
                    .next()
                    .is_some_and(char::is_alphabetic);
                same_paragraph && ends_with_hyphen && stem_alpha && next_alpha
            } else {
                false
            };

            if hyphen_continuation {
                let next_w = lines_meta[line_idx + 1].3.remove(0);
                let stem = w.raw_text.trim_end_matches(['-', '\u{00AD}']);
                let next_clean = clean_lookup_token(&next_w.raw_text);
                let joined_clean = format!("{stem}{next_clean}");

                // Extract any trailing outer punctuation after `next_clean` inside `next_w.raw_text`.
                let trailing = if let Some(pos) = next_w.raw_text.rfind(&next_clean) {
                    next_w.raw_text[pos + next_clean.len()..].to_owned()
                } else {
                    String::new()
                };

                pending_words.push(PendingWord {
                    line_index: line_idx,
                    sentence_id: current_sentence_id,
                    raw_text: w.raw_text.clone(),
                    clean_text: joined_clean.clone(),
                    confidence: w.confidence,
                    bbox_px: w.bbox_px,
                    joined_from_hyphen: true,
                    shares_prev_span: false,
                    trailing_punct_for_text: trailing.clone(),
                });
                pending_words.push(PendingWord {
                    line_index: line_idx + 1,
                    sentence_id: current_sentence_id,
                    raw_text: next_w.raw_text.clone(),
                    clean_text: joined_clean,
                    confidence: next_w.confidence,
                    bbox_px: next_w.bbox_px,
                    joined_from_hyphen: true,
                    shares_prev_span: true,
                    trailing_punct_for_text: String::new(),
                });
                sentence_has_words = true;

                if is_terminal_sentence_token(&next_w.raw_text) {
                    current_sentence_id += 1;
                    sentence_has_words = false;
                }
            } else {
                let clean = clean_lookup_token(&w.raw_text);
                pending_words.push(PendingWord {
                    line_index: line_idx,
                    sentence_id: current_sentence_id,
                    raw_text: w.raw_text.clone(),
                    clean_text: clean,
                    confidence: w.confidence,
                    bbox_px: w.bbox_px,
                    joined_from_hyphen: false,
                    shares_prev_span: false,
                    trailing_punct_for_text: String::new(),
                });
                sentence_has_words = true;

                if is_terminal_sentence_token(&w.raw_text) {
                    current_sentence_id += 1;
                    sentence_has_words = false;
                }
            }
            w_idx += 1;
        }

        prev_col_id = Some(col_id);
        prev_line_max_y = Some(lines_meta[line_idx].2);
        line_idx += 1;
    }

    // Build OcrSentence texts and exact Unicode scalar `(char_start, char_end)` offsets.
    let mut sentences: Vec<OcrSentence> = Vec::new();
    let mut ocr_words: Vec<OcrWord> = Vec::with_capacity(pending_words.len());

    let img_w = image_dimensions.w.max(1) as f32;
    let img_h = image_dimensions.h.max(1) as f32;

    let mut p_idx = 0_usize;
    while p_idx < pending_words.len() {
        let s_id = pending_words[p_idx].sentence_id;
        let actual_s_id = sentences.len();
        let mut s_text = String::new();
        let first_reading_idx = ocr_words.len();
        let mut last_span = (0_usize, 0_usize);

        while p_idx < pending_words.len() && pending_words[p_idx].sentence_id == s_id {
            let pw = &pending_words[p_idx];
            let reading_index = ocr_words.len();

            let (c_start, c_end) = if pw.shares_prev_span {
                last_span
            } else {
                if !s_text.is_empty() {
                    s_text.push(' ');
                }
                if pw.joined_from_hyphen {
                    let c_start = s_text.chars().count();
                    s_text.push_str(&pw.clean_text);
                    let c_end = s_text.chars().count();
                    s_text.push_str(&pw.trailing_punct_for_text);
                    last_span = (c_start, c_end);
                    (c_start, c_end)
                } else {
                    let base_char = s_text.chars().count();
                    s_text.push_str(&pw.raw_text);
                    let (c_start, c_end) =
                        locate_clean_chars_in_raw(&pw.raw_text, &pw.clean_text, base_char);
                    last_span = (c_start, c_end);
                    (c_start, c_end)
                }
            };

            let bbox_norm = NormalizedRect::new(
                pw.bbox_px.0 / img_w,
                pw.bbox_px.1 / img_h,
                pw.bbox_px.2 / img_w,
                pw.bbox_px.3 / img_h,
            )
            .clamped();

            ocr_words.push(OcrWord {
                reading_index,
                line_index: pw.line_index,
                sentence_id: actual_s_id,
                raw_text: pw.raw_text.clone(),
                clean_text: pw.clean_text.clone(),
                char_start: c_start,
                char_end: c_end,
                confidence: pw.confidence,
                bbox_norm,
                joined_from_hyphen: pw.joined_from_hyphen,
            });
            p_idx += 1;
        }

        let last_reading_idx = ocr_words.len().saturating_sub(1);
        sentences.push(OcrSentence {
            sentence_id: actual_s_id,
            text: s_text,
            word_range: [first_reading_idx, last_reading_idx],
        });
    }

    let mean_confidence = if ocr_words.is_empty() {
        0.0
    } else {
        ocr_words.iter().map(|w| w.confidence).sum::<f32>() / (ocr_words.len() as f32)
    };
    let low_confidence_flag =
        !ocr_words.is_empty() && mean_confidence < config.low_confidence_threshold;

    OcrSnapshot {
        snapshot_id: Uuid::new_v4(),
        frame_id,
        timestamp_ms,
        source_mode,
        engine,
        latency_ms,
        is_stream_update: false,
        replaces_snapshot_id: None,
        mean_confidence,
        low_confidence_flag,
        image_dimensions,
        crop_artifact_id: None,
        sentences,
        words: ocr_words,
    }
}

fn locate_clean_chars_in_raw(raw: &str, clean: &str, base_char: usize) -> (usize, usize) {
    if let Some(byte_pos) = raw.find(clean) {
        let prefix_chars = raw[..byte_pos].chars().count();
        let clean_chars = clean.chars().count();
        (
            base_char + prefix_chars,
            base_char + prefix_chars + clean_chars,
        )
    } else {
        let raw_chars = raw.chars().count();
        (base_char, base_char + raw_chars)
    }
}

fn is_terminal_sentence_token(raw: &str) -> bool {
    let trimmed = raw.trim_end_matches(['"', '\'', ')', ']', '}']);
    trimmed.ends_with('.')
        || trimmed.ends_with('!')
        || trimmed.ends_with('?')
        || trimmed.ends_with('…')
}

/// Voronoi padded hit-testing (`±5 px` horizontal, `±6 px` vertical default) over `OcrWord`
/// hitboxes displayed on a canvas of size `(canvas_w, canvas_h)`.
///
/// When multiple padded boxes overlap, resolves ambiguity via exact Voronoi minimum distance
/// to the unpadded core bounding box (and core center as tie-breaker).
pub fn hit_test_word_voronoi(
    words: &[OcrWord],
    canvas_w: f32,
    canvas_h: f32,
    px: f32,
    py: f32,
    pad_x: f32,
    pad_y: f32,
) -> Option<usize> {
    if words.is_empty() || canvas_w <= 0.0 || canvas_h <= 0.0 {
        return None;
    }

    let mut best: Option<(usize, f32, f32)> = None;
    for w in words {
        let x0 = w.bbox_norm.x * canvas_w;
        let y0 = w.bbox_norm.y * canvas_h;
        let x1 = x0 + w.bbox_norm.w * canvas_w;
        let y1 = y0 + w.bbox_norm.h * canvas_h;

        if px < x0 - pad_x || px > x1 + pad_x || py < y0 - pad_y || py > y1 + pad_y {
            continue;
        }

        let dx = if px < x0 {
            x0 - px
        } else if px > x1 {
            px - x1
        } else {
            0.0
        };
        let dy = if py < y0 {
            y0 - py
        } else if py > y1 {
            py - y1
        } else {
            0.0
        };
        let rect_dist_sq = dx * dx + dy * dy;

        let cx = 0.5 * (x0 + x1);
        let cy = 0.5 * (y0 + y1);
        let center_dist_sq = (px - cx) * (px - cx) + (py - cy) * (py - cy);

        let is_better = match best {
            None => true,
            Some((_, best_rect_sq, best_center_sq)) => {
                rect_dist_sq < best_rect_sq - 1e-4
                    || ((rect_dist_sq - best_rect_sq).abs() <= 1e-4
                        && center_dist_sq < best_center_sq)
            }
        };
        if is_better {
            best = Some((w.reading_index, rect_dist_sq, center_dist_sq));
        }
    }

    best.map(|(idx, _, _)| idx)
}

/// Reading-order contiguous selection helper (`reading_index in [min(anchor, focus)..=max(anchor, focus)]`).
pub fn select_span(
    snapshot: &OcrSnapshot,
    anchor_idx: usize,
    focus_idx: usize,
    game_profile_id: &str,
) -> Option<LookupRequest> {
    if snapshot.words.is_empty() {
        return None;
    }

    let lo = anchor_idx.min(focus_idx);
    let hi = anchor_idx.max(focus_idx);
    let selected: Vec<&OcrWord> = snapshot
        .words
        .iter()
        .filter(|w| w.reading_index >= lo && w.reading_index <= hi)
        .collect();

    build_lookup_request_from_words(snapshot, &selected, game_profile_id, false)
}

/// `Alt + Drag` rectangular geometric intersection filter for multi-column stat/attribute tables.
pub fn select_rect_alt_drag(
    snapshot: &OcrSnapshot,
    drag_rect_norm: NormalizedRect,
    game_profile_id: &str,
) -> Option<LookupRequest> {
    if snapshot.words.is_empty() {
        return None;
    }
    let rect = drag_rect_norm.clamped();
    let rx0 = rect.x;
    let ry0 = rect.y;
    let rx1 = rect.x + rect.w;
    let ry1 = rect.y + rect.h;

    let selected: Vec<&OcrWord> = snapshot
        .words
        .iter()
        .filter(|w| {
            let wx0 = w.bbox_norm.x;
            let wy0 = w.bbox_norm.y;
            let wx1 = wx0 + w.bbox_norm.w;
            let wy1 = wy0 + w.bbox_norm.h;
            wx0 < rx1 && rx0 < wx1 && wy0 < ry1 && ry0 < wy1
        })
        .collect();

    build_lookup_request_from_words(snapshot, &selected, game_profile_id, true)
}

fn build_lookup_request_from_words(
    snapshot: &OcrSnapshot,
    selected: &[&OcrWord],
    game_profile_id: &str,
    force_phrase_for_noncontiguous: bool,
) -> Option<LookupRequest> {
    if selected.is_empty() {
        return None;
    }

    let selected_indices: Vec<usize> = selected.iter().map(|w| w.reading_index).collect();
    let mean_ocr_confidence =
        selected.iter().map(|w| w.confidence).sum::<f32>() / (selected.len() as f32);

    let line_bbox_norm = union_normalized_rects(selected.iter().map(|w| w.bbox_norm));

    // Collect distinct covered sentence IDs in order.
    let mut sentence_ids: Vec<usize> = Vec::new();
    for w in selected {
        if !sentence_ids.contains(&w.sentence_id) {
            sentence_ids.push(w.sentence_id);
        }
    }

    let (enclosing_sentence, clicked_char_span, selected_text, selection_mode) =
        if sentence_ids.len() == 1 {
            let sid = sentence_ids[0];
            let sent = snapshot.sentences.iter().find(|s| s.sentence_id == sid)?;
            let c_start = selected.iter().map(|w| w.char_start).min().unwrap_or(0);
            let c_end = selected.iter().map(|w| w.char_end).max().unwrap_or(0);

            let selected_text =
                if force_phrase_for_noncontiguous && !is_contiguous(&selected_indices) {
                    selected
                        .iter()
                        .map(|w| w.clean_text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    slice_char_span(&sent.text, c_start, c_end)
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            selected
                                .iter()
                                .map(|w| w.clean_text.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                };

            let mode = if selected.len() == 1
                || (selected.len() == 2
                    && selected[0].joined_from_hyphen
                    && selected[1].joined_from_hyphen
                    && selected[0].char_start == selected[1].char_start)
            {
                SelectionMode::Word
            } else if selected_indices.first().copied() == Some(sent.word_range[0])
                && selected_indices.last().copied() == Some(sent.word_range[1])
                && is_contiguous(&selected_indices)
            {
                SelectionMode::Sentence
            } else {
                SelectionMode::Phrase
            };

            (sent.text.clone(), [c_start, c_end], selected_text, mode)
        } else {
            // Selection spans multiple sentences: join covered sentences with single space.
            let mut enclosing = String::new();
            let mut global_start = usize::MAX;
            let mut global_end = 0_usize;

            for sid in &sentence_ids {
                if let Some(sent) = snapshot.sentences.iter().find(|s| s.sentence_id == *sid) {
                    if !enclosing.is_empty() {
                        enclosing.push(' ');
                    }
                    let offset = enclosing.chars().count();
                    enclosing.push_str(&sent.text);

                    for w in selected.iter().filter(|w| w.sentence_id == *sid) {
                        global_start = global_start.min(offset + w.char_start);
                        global_end = global_end.max(offset + w.char_end);
                    }
                }
            }

            if global_start > global_end {
                global_start = 0;
                global_end = 0;
            }
            let selected_text = slice_char_span(&enclosing, global_start, global_end)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    selected
                        .iter()
                        .map(|w| w.clean_text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                });

            (
                enclosing,
                [global_start, global_end],
                selected_text,
                SelectionMode::Phrase,
            )
        };

    Some(LookupRequest {
        snapshot_id: snapshot.snapshot_id,
        selection_mode,
        enclosing_sentence,
        selected_text,
        clicked_char_span,
        selected_word_indices: selected_indices,
        mean_ocr_confidence,
        crop_artifact_id: snapshot.crop_artifact_id.clone(),
        line_bbox_norm: Some(line_bbox_norm),
        game_profile_id: game_profile_id.to_owned(),
        trigger_vlm_refine: false,
    })
}

fn is_contiguous(indices: &[usize]) -> bool {
    indices.windows(2).all(|w| w[1] == w[0] + 1)
}

fn union_normalized_rects(rects: impl Iterator<Item = NormalizedRect>) -> NormalizedRect {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for r in rects {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    if !x0.is_finite() {
        NormalizedRect::new(0.0, 0.0, 0.0, 0.0)
    } else {
        NormalizedRect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)).clamped()
    }
}

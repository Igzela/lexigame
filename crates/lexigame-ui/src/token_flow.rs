use std::collections::BTreeSet;

use egui::{
    pos2, vec2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, Vec2,
};
use lexigame_types::{
    slice_char_span, LookupRequest, NormalizedRect, OcrSentence, OcrSnapshot, OcrWord,
    SelectionMode, SentenceIPlus1Status, SourceMode,
};
use uuid::Uuid;

use crate::actions::{SnipCanvasState, StreamUtterance, UiAction};

/// Logical distance threshold separating a click from a drag gesture.
pub const DRAG_THRESHOLD_PX: f32 = 4.0;
/// Horizontal Voronoi hitbox padding around small OCR tokens (`ocr-and-selection.md` §5.3).
pub const VORONOI_PAD_X_PX: f32 = 5.0;
/// Vertical Voronoi hitbox padding around small OCR tokens (`ocr-and-selection.md` §5.3).
pub const VORONOI_PAD_Y_PX: f32 = 6.0;
/// Fallback snap radius if a click lands slightly outside padded boxes.
pub const VORONOI_FALLBACK_SNAP_PX: f32 = 12.0;

/// Interactive word hitbox used by both Mode A stream layout and Mode B frozen snip overlays.
#[derive(Debug, Clone, PartialEq)]
pub struct TokenHitbox {
    pub snapshot_id: Uuid,
    pub reading_index: usize,
    pub line_index: usize,
    pub sentence_id: usize,
    pub rect: Rect,
}

/// Result produced on pointer release inside a `TokenFlow` surface.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenSelectionOutcome {
    SingleWord {
        snapshot_id: Uuid,
        reading_index: usize,
    },
    Span {
        snapshot_id: Uuid,
        word_indices: Vec<usize>,
    },
}

/// Stateful reading-order & `Alt+Drag` column selection controller (`TokenFlow`).
#[derive(Debug, Clone, Default)]
pub struct TokenFlowController {
    pub active_snapshot_id: Option<Uuid>,
    pub anchor_idx: Option<usize>,
    pub focus_idx: Option<usize>,
    pub anchor_pos: Option<Pos2>,
    pub current_pos: Option<Pos2>,
    pub pointer_down: bool,
    pub is_dragging: bool,
    pub alt_rect_mode: bool,
    pub selected_indices: BTreeSet<usize>,
    pub last_completed_request: Option<LookupRequest>,
    pub last_hitboxes: Vec<TokenHitbox>,
}

impl TokenFlowController {
    pub fn clear(&mut self) {
        self.active_snapshot_id = None;
        self.anchor_idx = None;
        self.focus_idx = None;
        self.anchor_pos = None;
        self.current_pos = None;
        self.pointer_down = false;
        self.is_dragging = false;
        self.alt_rect_mode = false;
        self.selected_indices.clear();
    }

    pub fn on_pointer_down(&mut self, pos: Pos2, alt_held: bool, hitboxes: &[TokenHitbox]) {
        self.pointer_down = true;
        self.is_dragging = false;
        self.anchor_pos = Some(pos);
        self.current_pos = Some(pos);
        self.alt_rect_mode = alt_held;

        if let Some(hit) = voronoi_hit_test(pos, hitboxes) {
            self.active_snapshot_id = Some(hit.snapshot_id);
            self.anchor_idx = Some(hit.reading_index);
            self.focus_idx = Some(hit.reading_index);
            self.selected_indices.clear();
            self.selected_indices.insert(hit.reading_index);
        } else {
            self.active_snapshot_id = None;
            self.anchor_idx = None;
            self.focus_idx = None;
            self.selected_indices.clear();
        }
    }

    pub fn on_pointer_move(&mut self, pos: Pos2, alt_held: bool, hitboxes: &[TokenHitbox]) {
        if !self.pointer_down {
            return;
        }
        self.current_pos = Some(pos);
        self.alt_rect_mode = alt_held;

        let Some(anchor_pos) = self.anchor_pos else {
            return;
        };
        if (pos - anchor_pos).length() > DRAG_THRESHOLD_PX {
            self.is_dragging = true;
        }

        if !self.is_dragging {
            return;
        }

        if self.alt_rect_mode {
            // Escape hatch (`Alt + Drag`): geometric intersection for multi-column stat tables.
            let drag_rect = Rect::from_two_pos(anchor_pos, pos);
            let target_snap = self
                .active_snapshot_id
                .or_else(|| voronoi_hit_test(anchor_pos, hitboxes).map(|h| h.snapshot_id));
            self.selected_indices.clear();
            if let Some(sid) = target_snap {
                self.active_snapshot_id = Some(sid);
                for hb in hitboxes.iter().filter(|h| h.snapshot_id == sid) {
                    if hb.rect.intersects(drag_rect) {
                        self.selected_indices.insert(hb.reading_index);
                    }
                }
            }
            return;
        }

        // Default reading-order contiguous span `[min(anchor, focus) ..= max(anchor, focus)]`.
        let scoped: Vec<&TokenHitbox> = if let Some(sid) = self.active_snapshot_id {
            hitboxes.iter().filter(|h| h.snapshot_id == sid).collect()
        } else {
            Vec::new()
        };

        let nearest = if scoped.is_empty() {
            voronoi_hit_test(pos, hitboxes)
        } else {
            nearest_word_in_slice(pos, &scoped)
        };

        if let Some(hit) = nearest {
            if self.anchor_idx.is_none() {
                self.active_snapshot_id = Some(hit.snapshot_id);
                self.anchor_idx = Some(hit.reading_index);
            }
            self.focus_idx = Some(hit.reading_index);
            if let (Some(a), Some(f)) = (self.anchor_idx, self.focus_idx) {
                let lo = a.min(f);
                let hi = a.max(f);
                self.selected_indices.clear();
                for hb in hitboxes
                    .iter()
                    .filter(|h| Some(h.snapshot_id) == self.active_snapshot_id)
                {
                    if hb.reading_index >= lo && hb.reading_index <= hi {
                        self.selected_indices.insert(hb.reading_index);
                    }
                }
            }
        }
    }

    pub fn on_pointer_up(
        &mut self,
        pos: Pos2,
        alt_held: bool,
        hitboxes: &[TokenHitbox],
    ) -> Option<TokenSelectionOutcome> {
        if !self.pointer_down {
            return None;
        }
        self.on_pointer_move(pos, alt_held, hitboxes);
        self.pointer_down = false;

        let sid = self.active_snapshot_id?;
        if !self.is_dragging {
            let idx = self.anchor_idx?;
            self.selected_indices.clear();
            self.selected_indices.insert(idx);
            return Some(TokenSelectionOutcome::SingleWord {
                snapshot_id: sid,
                reading_index: idx,
            });
        }

        if self.selected_indices.is_empty() {
            return None;
        }
        let word_indices: Vec<usize> = self.selected_indices.iter().copied().collect();
        if word_indices.len() == 1 {
            Some(TokenSelectionOutcome::SingleWord {
                snapshot_id: sid,
                reading_index: word_indices[0],
            })
        } else {
            Some(TokenSelectionOutcome::Span {
                snapshot_id: sid,
                word_indices,
            })
        }
    }

    pub fn active_alt_drag_rect(&self) -> Option<Rect> {
        if self.pointer_down && self.is_dragging && self.alt_rect_mode {
            if let (Some(a), Some(b)) = (self.anchor_pos, self.current_pos) {
                return Some(Rect::from_two_pos(a, b));
            }
        }
        None
    }
}

/// Padded Voronoi hit-testing (`±5 px` horizontal, `±6 px` vertical, midpoint distance split).
pub fn voronoi_hit_test(pos: Pos2, hitboxes: &[TokenHitbox]) -> Option<&TokenHitbox> {
    let mut best_padded: Option<(&TokenHitbox, f32)> = None;
    for hb in hitboxes {
        let expanded = hb.rect.expand2(vec2(VORONOI_PAD_X_PX, VORONOI_PAD_Y_PX));
        if expanded.contains(pos) {
            let dist_sq = rect_distance_sq(hb.rect, pos);
            if best_padded.is_none_or(|(_, d)| dist_sq < d) {
                best_padded = Some((hb, dist_sq));
            }
        }
    }
    if let Some((hit, _)) = best_padded {
        return Some(hit);
    }

    // Snap within 12 px if the user clicked just outside padded regions.
    let max_d2 = VORONOI_FALLBACK_SNAP_PX * VORONOI_FALLBACK_SNAP_PX;
    let mut best_snap: Option<(&TokenHitbox, f32)> = None;
    for hb in hitboxes {
        let dist_sq = rect_distance_sq(hb.rect, pos);
        if dist_sq <= max_d2 && best_snap.is_none_or(|(_, d)| dist_sq < d) {
            best_snap = Some((hb, dist_sq));
        }
    }
    best_snap.map(|(h, _)| h)
}

fn nearest_word_in_slice<'a>(pos: Pos2, hitboxes: &[&'a TokenHitbox]) -> Option<&'a TokenHitbox> {
    let mut best: Option<(&TokenHitbox, f32)> = None;
    for &hb in hitboxes {
        let d = rect_distance_sq(hb.rect, pos);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((hb, d));
        }
    }
    best.map(|(h, _)| h)
}

#[inline]
fn rect_distance_sq(rect: Rect, pos: Pos2) -> f32 {
    let cx = pos.x.clamp(rect.min.x, rect.max.x);
    let cy = pos.y.clamp(rect.min.y, rect.max.y);
    let dx = pos.x - cx;
    let dy = pos.y - cy;
    dx * dx + dy * dy
}

/// Builds a canonical Seam 3 `LookupRequest` from an `OcrSnapshot` and selected `reading_index` list.
pub fn build_lookup_request(
    snapshot: &OcrSnapshot,
    selected_word_indices: &[usize],
    game_profile_id: &str,
) -> Option<LookupRequest> {
    if selected_word_indices.is_empty() {
        return None;
    }

    let selected_words: Vec<&OcrWord> = selected_word_indices
        .iter()
        .filter_map(|idx| snapshot.words.iter().find(|w| w.reading_index == *idx))
        .collect();
    if selected_words.is_empty() {
        return None;
    }

    let first_word = selected_words[0];
    let sentence: Option<&OcrSentence> = snapshot
        .sentences
        .iter()
        .find(|s| s.sentence_id == first_word.sentence_id);

    let same_sentence = selected_words
        .iter()
        .all(|w| w.sentence_id == first_word.sentence_id);

    let (enclosing_sentence, selected_text, clicked_char_span) = if same_sentence {
        if let Some(sent) = sentence {
            let min_c = selected_words
                .iter()
                .map(|w| w.char_start)
                .min()
                .unwrap_or(0);
            let max_c = selected_words
                .iter()
                .map(|w| w.char_end)
                .max()
                .unwrap_or(min_c);
            let text = if selected_words.len() == 1 {
                first_word.clean_text.clone()
            } else {
                slice_char_span(&sent.text, min_c, max_c)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        selected_words
                            .iter()
                            .map(|w| w.raw_text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
            };
            (sent.text.clone(), text, [min_c, max_c])
        } else {
            let full = snapshot
                .sentences
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let text = selected_words
                .iter()
                .map(|w| w.raw_text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let len = text.chars().count();
            (full, text, [0, len])
        }
    } else {
        let full = snapshot
            .sentences
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let text = selected_words
            .iter()
            .map(|w| w.raw_text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let len = text.chars().count();
        (full, text, [0, len])
    };

    let selection_mode = if selected_words.len() == 1 {
        SelectionMode::Word
    } else if same_sentence
        && sentence.is_some_and(|sent| {
            selected_words.len() >= (sent.word_range[1].saturating_sub(sent.word_range[0]) + 1)
        })
    {
        SelectionMode::Sentence
    } else {
        SelectionMode::Phrase
    };

    let mean_conf =
        selected_words.iter().map(|w| w.confidence).sum::<f32>() / (selected_words.len() as f32);

    let line_bbox_norm = merge_normalized_bboxes(&selected_words);

    Some(LookupRequest {
        snapshot_id: snapshot.snapshot_id,
        selection_mode,
        enclosing_sentence,
        selected_text,
        clicked_char_span,
        selected_word_indices: selected_words.iter().map(|w| w.reading_index).collect(),
        mean_ocr_confidence: mean_conf,
        crop_artifact_id: snapshot.crop_artifact_id.clone(),
        line_bbox_norm: Some(line_bbox_norm),
        game_profile_id: game_profile_id.to_string(),
        trigger_vlm_refine: false,
    })
}

/// Builds a full-sentence `LookupRequest` for the quiet `"句式拆解"` chip.
pub fn build_sentence_analysis_request(
    snapshot: &OcrSnapshot,
    sentence_id: usize,
    game_profile_id: &str,
) -> Option<LookupRequest> {
    let sentence = snapshot
        .sentences
        .iter()
        .find(|s| s.sentence_id == sentence_id)
        .or_else(|| snapshot.sentences.first())?;
    let words: Vec<&OcrWord> = snapshot
        .words
        .iter()
        .filter(|w| w.sentence_id == sentence.sentence_id)
        .collect();
    let indices: Vec<usize> = words.iter().map(|w| w.reading_index).collect();
    let mean_conf = if words.is_empty() {
        snapshot.mean_confidence
    } else {
        words.iter().map(|w| w.confidence).sum::<f32>() / (words.len() as f32)
    };
    let bbox = if words.is_empty() {
        None
    } else {
        Some(merge_normalized_bboxes(&words))
    };

    Some(LookupRequest {
        snapshot_id: snapshot.snapshot_id,
        selection_mode: SelectionMode::Sentence,
        enclosing_sentence: sentence.text.clone(),
        selected_text: sentence.text.clone(),
        clicked_char_span: [0, sentence.text.chars().count()],
        selected_word_indices: indices,
        mean_ocr_confidence: mean_conf,
        crop_artifact_id: snapshot.crop_artifact_id.clone(),
        line_bbox_norm: bbox,
        game_profile_id: game_profile_id.to_string(),
        trigger_vlm_refine: false,
    })
}

fn merge_normalized_bboxes(words: &[&OcrWord]) -> NormalizedRect {
    let mut min_x = 1.0_f32;
    let mut min_y = 1.0_f32;
    let mut max_x = 0.0_f32;
    let mut max_y = 0.0_f32;
    for w in words {
        min_x = min_x.min(w.bbox_norm.x);
        min_y = min_y.min(w.bbox_norm.y);
        max_x = max_x.max(w.bbox_norm.x + w.bbox_norm.w);
        max_y = max_y.max(w.bbox_norm.y + w.bbox_norm.h);
    }
    NormalizedRect::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    )
    .clamped()
}

/// Renders Mode A (Live Subtitle Watch Stream) with clean `i+0` text, at most 2 dotted `i+1`
/// underlines per visual line, amber dots on due FSRS cards, quiet `"句式拆解"` chip on `i+2+`,
/// and `TokenFlow` click + cross-line drag selection.
pub fn render_watch_stream(
    ui: &mut Ui,
    utterances: &[StreamUtterance],
    controller: &mut TokenFlowController,
    font_scale: f32,
    game_profile_id: &str,
    actions: &mut Vec<UiAction>,
) {
    if utterances.is_empty() {
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("Waiting for stabilized subtitles in watch ROI...")
                .color(Color32::from_rgb(148, 163, 184))
                .size(13.0 * font_scale),
        );
        return;
    }

    let mut all_hitboxes: Vec<TokenHitbox> = Vec::new();
    let base_font_px = (14.5 * font_scale).clamp(11.0, 26.0);
    let line_height = base_font_px * 1.48;
    let max_width = ui.available_width().max(120.0);

    let scroll_area_id = ui.scope_id().with("watch_stream_scroll");
    egui::ScrollArea::vertical()
        .id_salt(scroll_area_id)
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(max_width);
            for utt in utterances {
                render_single_utterance(
                    ui,
                    utt,
                    controller,
                    base_font_px,
                    line_height,
                    max_width - 10.0,
                    game_profile_id,
                    &mut all_hitboxes,
                    actions,
                );
                ui.add_space(6.0);
            }
        });

    controller.last_hitboxes = all_hitboxes.clone();
    handle_token_flow_pointer(
        ui,
        controller,
        &all_hitboxes,
        |sid| {
            utterances
                .iter()
                .find(|u| u.snapshot.snapshot_id == sid)
                .map(|u| &u.snapshot)
        },
        game_profile_id,
        actions,
    );

    // Inline floating pill when a multi-word span was selected.
    if let Some(req) = &controller.last_completed_request {
        if req.selection_mode != SelectionMode::Word {
            ui.add_space(4.0);
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(30, 41, 59, 235))
                .stroke(Stroke::new(1.0, Color32::from_rgb(56, 189, 248)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("\"{}\"", req.selected_text))
                                .color(Color32::from_rgb(226, 232, 240))
                                .size(12.0 * font_scale),
                        );
                        if ui.small_button("⚡ 句式拆解").clicked() {
                            actions.push(UiAction::RequestSentenceAnalysis(req.clone()));
                        }
                        if ui.small_button("🔊").clicked() {
                            actions.push(UiAction::PlayTts {
                                text: req.selected_text.clone(),
                                cache_key: None,
                                speech_rate: 1.0,
                            });
                        }
                    });
                });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_utterance(
    ui: &mut Ui,
    utt: &StreamUtterance,
    controller: &TokenFlowController,
    base_font_px: f32,
    line_height: f32,
    content_width: f32,
    game_profile_id: &str,
    hitboxes: &mut Vec<TokenHitbox>,
    actions: &mut Vec<UiAction>,
) {
    let snap = &utt.snapshot;
    let card_frame = egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(24, 30, 44, 175))
        .stroke(Stroke::new(
            1.0,
            match utt.i_plus_1_status {
                SentenceIPlus1Status::IPlus0 => Color32::from_rgba_unmultiplied(71, 85, 105, 90),
                SentenceIPlus1Status::IPlus1 => Color32::from_rgba_unmultiplied(56, 189, 248, 110),
                SentenceIPlus1Status::IPlus2Plus => {
                    Color32::from_rgba_unmultiplied(245, 158, 11, 130)
                }
            },
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(8, 6));

    card_frame.show(ui, |ui| {
        let mut cursor_x = 0.0_f32;
        let mut visual_line = 0_usize;
        let mut targets_in_visual_line = 0_usize;

        // Pre-compute visual word placements so we know exact height before allocating.
        struct PlacedWord<'a> {
            word: &'a OcrWord,
            rel_pos: Pos2,
            size: Vec2,
            galley: std::sync::Arc<egui::Galley>,
            is_target: bool,
            is_due: bool,
            is_lore: bool,
        }

        let mut placed: Vec<PlacedWord<'_>> = Vec::with_capacity(snap.words.len());
        let space_w = (base_font_px * 0.34).max(4.0);
        let avail_w = content_width.max(80.0);

        for word in &snap.words {
            let is_lore = utt.lore_word_indices.contains(&word.reading_index);
            let is_due = utt.due_word_indices.contains(&word.reading_index);
            let is_target_candidate = utt.target_word_indices.contains(&word.reading_index);

            let text_color = if is_lore {
                Color32::from_rgb(138, 152, 172)
            } else {
                Color32::from_rgb(241, 245, 249)
            };

            let galley = ui.painter().layout_no_wrap(
                word.raw_text.clone(),
                FontId::proportional(base_font_px),
                text_color,
            );
            let w = galley.size().x.max(6.0);
            let h = galley.size().y.max(base_font_px);

            if cursor_x > 0.0 && cursor_x + w > avail_w {
                cursor_x = 0.0;
                visual_line += 1;
                targets_in_visual_line = 0;
            }

            // Enforce `max 2` i+1 target underlines per visual line (`learning-science.md` §9).
            let is_target = is_target_candidate && targets_in_visual_line < 2;
            if is_target {
                targets_in_visual_line += 1;
            }

            placed.push(PlacedWord {
                word,
                rel_pos: pos2(cursor_x, (visual_line as f32) * line_height),
                size: vec2(w, h),
                galley,
                is_target,
                is_due,
                is_lore,
            });
            cursor_x += w + space_w;
        }

        let total_lines = (visual_line + 1).max(1);
        let total_height = (total_lines as f32) * line_height;
        let (block_rect, _) = ui.allocate_exact_size(vec2(avail_w, total_height), Sense::hover());
        let painter = ui.painter();

        for item in placed {
            let word_rect = Rect::from_min_size(block_rect.min + item.rel_pos.to_vec2(), item.size);
            let selected = controller.active_snapshot_id == Some(snap.snapshot_id)
                && controller
                    .selected_indices
                    .contains(&item.word.reading_index);

            if selected {
                painter.rect_filled(
                    word_rect.expand2(vec2(2.0, 1.5)),
                    CornerRadius::same(4),
                    Color32::from_rgba_unmultiplied(56, 189, 248, 85),
                );
                painter.rect_stroke(
                    word_rect.expand2(vec2(2.0, 1.5)),
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_rgb(56, 189, 248)),
                    StrokeKind::Inside,
                );
            }

            painter.galley(word_rect.min, item.galley, Color32::TRANSPARENT);

            // Lore subtle muted underline indicator
            if item.is_lore {
                let y = word_rect.max.y + 0.5;
                painter.line_segment(
                    [pos2(word_rect.min.x, y), pos2(word_rect.max.x, y)],
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(100, 116, 139, 90)),
                );
            }

            // Subtle dotted underline for at most 2 `i+1` targets per line
            if item.is_target {
                let y = word_rect.max.y + 1.0;
                draw_dotted_underline(
                    painter,
                    word_rect.min.x,
                    word_rect.max.x,
                    y,
                    Color32::from_rgb(56, 189, 248),
                );
            }

            // Amber dot on due FSRS cards
            if item.is_due {
                painter.circle_filled(
                    pos2(word_rect.max.x - 1.0, word_rect.min.y + 1.0),
                    2.6,
                    Color32::from_rgb(245, 158, 11),
                );
            }

            hitboxes.push(TokenHitbox {
                snapshot_id: snap.snapshot_id,
                reading_index: item.word.reading_index,
                line_index: item.word.line_index,
                sentence_id: item.word.sentence_id,
                rect: word_rect,
            });
        }

        // Bottom utterance badge row: i+1 status & quiet `"句式拆解"` chip on `i+2+` lines.
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let status_label = match utt.i_plus_1_status {
                SentenceIPlus1Status::IPlus0 => "i+0",
                SentenceIPlus1Status::IPlus1 => "i+1",
                SentenceIPlus1Status::IPlus2Plus => "i+2+",
            };
            ui.label(
                egui::RichText::new(format!(
                    "{status_label} · {:.0}%",
                    utt.sentence_coverage * 100.0
                ))
                .size(10.5)
                .color(Color32::from_rgb(148, 163, 184)),
            );

            if utt.i_plus_1_status == SentenceIPlus1Status::IPlus2Plus {
                let chip = egui::Button::new(
                    egui::RichText::new("句式拆解")
                        .size(11.0)
                        .color(Color32::from_rgb(253, 224, 71)),
                )
                .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 35))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(245, 158, 11, 140),
                ))
                .corner_radius(CornerRadius::same(4));
                if ui.add(chip).clicked() {
                    let sent_id = snap.sentences.first().map(|s| s.sentence_id).unwrap_or(0);
                    if let Some(req) =
                        build_sentence_analysis_request(snap, sent_id, game_profile_id)
                    {
                        actions.push(UiAction::RequestSentenceAnalysis(req));
                    }
                }
            }
        });
    });
}

fn draw_dotted_underline(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    let mut x = x0;
    while x < x1 {
        let seg_end = (x + 2.5).min(x1);
        painter.line_segment([pos2(x, y), pos2(seg_end, y)], Stroke::new(1.3, color));
        x += 5.0;
    }
}

/// Renders Mode B (Frozen-Frame Snip & Cursor Canvas) with background screenshot texture,
/// interactive drag-to-snip ROI box, and Voronoi/reading-order clickable OCR `bbox_norm` overlays.
#[allow(clippy::too_many_arguments)]
pub fn render_snip_canvas(
    ui: &mut Ui,
    ctx: &egui::Context,
    snip: &mut SnipCanvasState,
    snip_texture: &mut Option<TextureHandle>,
    controller: &mut TokenFlowController,
    game_profile_id: &str,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(!snip.draw_roi_mode, "🎯 Select Tokens")
            .clicked()
        {
            snip.draw_roi_mode = false;
        }
        if ui
            .selectable_label(snip.draw_roi_mode, "✂ Draw ROI")
            .clicked()
        {
            snip.draw_roi_mode = true;
        }
        if ui.button("📸 New Snip").clicked() {
            actions.push(UiAction::StartSnip {
                source_mode: SourceMode::ScreenSnip,
                roi_norm: snip.active_roi_norm,
            });
        }
        if let Some(snap) = &snip.snapshot {
            let deep_label = if snap.low_confidence_flag {
                "✨ AI Deep Read (Low Conf)"
            } else {
                "✨ AI Deep Read"
            };
            if ui.button(deep_label).clicked() {
                actions.push(UiAction::RequestVlmDeepRead {
                    snapshot_id: snap.snapshot_id,
                    crop_artifact_id: snap.crop_artifact_id.clone(),
                });
            }
        }
    });

    ui.label(
        egui::RichText::new(
            "Tip: Drag across OCR boxes for reading-order span; hold Alt+Drag for column filter.",
        )
        .size(10.5)
        .color(Color32::from_rgb(148, 163, 184)),
    );
    ui.add_space(4.0);

    // Upload or refresh screenshot texture when dirty.
    if snip.texture_dirty || snip_texture.is_none() {
        if let Some((w, h, rgba)) = &snip.image_rgba {
            if *w > 0 && *h > 0 && rgba.len() >= (*w as usize) * (*h as usize) * 4 {
                let color_img = ColorImage::from_rgba_unmultiplied(
                    [*w as usize, *h as usize],
                    &rgba[..(*w as usize) * (*h as usize) * 4],
                );
                let handle =
                    ctx.load_texture("lexigame_snip_frame", color_img, TextureOptions::LINEAR);
                *snip_texture = Some(handle);
                snip.texture_dirty = false;
            }
        }
    }

    let avail_w = ui.available_width().max(160.0);
    let (img_w, img_h) = snip
        .image_rgba
        .as_ref()
        .map(|(w, h, _)| ((*w).max(1) as f32, (*h).max(1) as f32))
        .unwrap_or((360.0, 200.0));
    let scale = avail_w / img_w;
    let display_size = vec2(avail_w, (img_h * scale).clamp(110.0, 260.0));
    let (canvas_rect, response) = ui.allocate_exact_size(display_size, Sense::click_and_drag());
    let painter = ui.painter_at(canvas_rect);

    if let Some(tex) = snip_texture.as_ref() {
        painter.image(
            tex.id(),
            canvas_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.rect_filled(
            canvas_rect,
            CornerRadius::same(6),
            Color32::from_rgb(20, 26, 38),
        );
        painter.text(
            canvas_rect.center(),
            egui::Align2::CENTER_CENTER,
            "No frozen snip frame loaded — press New Snip",
            FontId::proportional(12.5),
            Color32::from_rgb(148, 163, 184),
        );
    }

    // Draw saved ROI overlay if active.
    if let Some(roi) = snip.active_roi_norm {
        let roi_rect = Rect::from_min_size(
            canvas_rect.min + vec2(roi.x * canvas_rect.width(), roi.y * canvas_rect.height()),
            vec2(roi.w * canvas_rect.width(), roi.h * canvas_rect.height()),
        );
        painter.rect_stroke(
            roi_rect,
            CornerRadius::same(2),
            Stroke::new(1.5, Color32::from_rgb(34, 197, 94)),
            StrokeKind::Inside,
        );
    }

    if snip.draw_roi_mode {
        if response.dragged() {
            if let (Some(origin), Some(curr)) = (
                ui.input(|i| i.pointer.press_origin()),
                ui.input(|i| i.pointer.interact_pos()),
            ) {
                let drag_rect = Rect::from_two_pos(origin, curr).intersect(canvas_rect);
                painter.rect_filled(
                    drag_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(34, 197, 94, 45),
                );
                painter.rect_stroke(
                    drag_rect,
                    CornerRadius::ZERO,
                    Stroke::new(1.5, Color32::from_rgb(34, 197, 94)),
                    StrokeKind::Inside,
                );
            }
        }
        if response.drag_stopped() {
            if let (Some(origin), Some(curr)) = (
                ui.input(|i| i.pointer.press_origin()),
                ui.input(|i| i.pointer.interact_pos()),
            ) {
                let drag_rect = Rect::from_two_pos(origin, curr).intersect(canvas_rect);
                if drag_rect.width() > 6.0 && drag_rect.height() > 6.0 {
                    let roi = NormalizedRect::new(
                        (drag_rect.min.x - canvas_rect.min.x) / canvas_rect.width(),
                        (drag_rect.min.y - canvas_rect.min.y) / canvas_rect.height(),
                        drag_rect.width() / canvas_rect.width(),
                        drag_rect.height() / canvas_rect.height(),
                    )
                    .clamped();
                    snip.active_roi_norm = Some(roi);
                    snip.draw_roi_mode = false;
                    actions.push(UiAction::StartSnip {
                        source_mode: SourceMode::ScreenSnip,
                        roi_norm: Some(roi),
                    });
                }
            }
        }
        return;
    }

    // Token overlay mode (`OcrWord.bbox_norm` projected 1:1 over captured crop).
    let mut hitboxes = Vec::new();
    if let Some(snap) = &snip.snapshot {
        for word in &snap.words {
            let b = word.bbox_norm.clamped();
            let word_rect = Rect::from_min_size(
                canvas_rect.min + vec2(b.x * canvas_rect.width(), b.y * canvas_rect.height()),
                vec2(
                    (b.w * canvas_rect.width()).max(4.0),
                    (b.h * canvas_rect.height()).max(6.0),
                ),
            );
            let is_selected = controller.active_snapshot_id == Some(snap.snapshot_id)
                && controller.selected_indices.contains(&word.reading_index);

            let (fill, stroke) = if is_selected {
                (
                    Color32::from_rgba_unmultiplied(56, 189, 248, 95),
                    Stroke::new(1.5, Color32::from_rgb(56, 189, 248)),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(148, 163, 184, 140)),
                )
            };
            painter.rect(
                word_rect,
                CornerRadius::same(2),
                fill,
                stroke,
                StrokeKind::Inside,
            );

            hitboxes.push(TokenHitbox {
                snapshot_id: snap.snapshot_id,
                reading_index: word.reading_index,
                line_index: word.line_index,
                sentence_id: word.sentence_id,
                rect: word_rect,
            });
        }

        controller.last_hitboxes = hitboxes.clone();
        handle_token_flow_pointer(
            ui,
            controller,
            &hitboxes,
            |sid| {
                if snap.snapshot_id == sid {
                    Some(snap)
                } else {
                    None
                }
            },
            game_profile_id,
            actions,
        );

        if let Some(alt_rect) = controller.active_alt_drag_rect() {
            painter.rect_filled(
                alt_rect.intersect(canvas_rect),
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(245, 158, 11, 45),
            );
            painter.rect_stroke(
                alt_rect.intersect(canvas_rect),
                CornerRadius::ZERO,
                Stroke::new(1.5, Color32::from_rgb(245, 158, 11)),
                StrokeKind::Inside,
            );
        }
    }
}

fn handle_token_flow_pointer<'a>(
    ui: &Ui,
    controller: &mut TokenFlowController,
    hitboxes: &[TokenHitbox],
    find_snapshot: impl Fn(Uuid) -> Option<&'a OcrSnapshot>,
    game_profile_id: &str,
    actions: &mut Vec<UiAction>,
) {
    if hitboxes.is_empty() {
        return;
    }
    let (primary_pressed, primary_down, primary_released, pos, alt_held) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
            i.modifiers.alt,
        )
    });

    if let Some(p) = pos {
        if primary_pressed && voronoi_hit_test(p, hitboxes).is_some() {
            controller.on_pointer_down(p, alt_held, hitboxes);
        } else if primary_down && controller.pointer_down {
            controller.on_pointer_move(p, alt_held, hitboxes);
        }

        if primary_released && controller.pointer_down {
            if let Some(outcome) = controller.on_pointer_up(p, alt_held, hitboxes) {
                match outcome {
                    TokenSelectionOutcome::SingleWord {
                        snapshot_id,
                        reading_index,
                    } => {
                        if let Some(snap) = find_snapshot(snapshot_id) {
                            if let Some(req) =
                                build_lookup_request(snap, &[reading_index], game_profile_id)
                            {
                                controller.last_completed_request = Some(req.clone());
                                actions.push(UiAction::LookupWord(req));
                            }
                        }
                    }
                    TokenSelectionOutcome::Span {
                        snapshot_id,
                        word_indices,
                    } => {
                        if let Some(snap) = find_snapshot(snapshot_id) {
                            if let Some(req) =
                                build_lookup_request(snap, &word_indices, game_profile_id)
                            {
                                controller.last_completed_request = Some(req.clone());
                                actions.push(UiAction::LookupSpan(req));
                            }
                        }
                    }
                }
            }
        }
    }
}

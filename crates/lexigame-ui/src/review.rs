use std::collections::HashMap;

use egui::{
    vec2, Color32, ColorImage, CornerRadius, RichText, Stroke, TextureHandle, TextureOptions, Ui,
};
use lexigame_types::ReviewRating;

use crate::actions::{ClozeReviewState, DiagnosticModalState, UiAction};
use crate::drawer::{register_badge, render_clause_breakdown_panel};
use crate::renderer::blur_target_region_rgba;

/// Texture cache key for Cloze review screenshot crops (`(context_id, blurred_bool)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReviewTextureKey {
    pub context_id: i64,
    pub blurred: bool,
}

/// Renders Post-Session Dual-Coding Cloze Mini-Review with `target_bbox_rel` blur mask,
/// progressive `Hint` button (`Tier 0 -> 1 -> 2`), TTS button, and Hint-Capped FSRS ratings.
#[allow(clippy::too_many_arguments)]
pub fn render_cloze_review(
    ui: &mut Ui,
    ctx: &egui::Context,
    review: &mut ClozeReviewState,
    diagnostic: &mut DiagnosticModalState,
    review_textures: &mut HashMap<ReviewTextureKey, TextureHandle>,
    font_scale: f32,
    now_ms: u64,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal(|ui| {
        let total = review.queue.len();
        let pos = if total == 0 {
            0
        } else {
            (review.current_index + 1).min(total)
        };
        ui.label(
            RichText::new(format!("Dual-Coding Cloze Review ({pos}/{total})"))
                .strong()
                .size(13.5 * font_scale)
                .color(Color32::from_rgb(248, 250, 252)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("🎯 24-Item IRT Diagnostic").clicked() {
                diagnostic.open_fresh();
                actions.push(UiAction::StartDiagnostic);
            }
        });
    });

    let Some(item) = review.current_item().cloned() else {
        ui.add_space(14.0);
        ui.label(
            RichText::new(if review.completed_in_session > 0 {
                format!(
                    "Session recap: {} cards reviewed! Great retention.",
                    review.completed_in_session
                )
            } else {
                "No due FSRS cards queued right now. Save words from Watch or Snip!".to_string()
            })
            .size(13.0 * font_scale)
            .color(Color32::from_rgb(148, 163, 184)),
        );
        return;
    };

    ui.add_space(4.0);

    // Dual-Coding Game Screenshot Crop: blurred ONLY inside `target_bbox_rel` until Tier 2 reveal!
    let blurred = review.current_hint_tier < 2;
    if let Some((w, h, raw_rgba)) = &item.screenshot_rgba {
        if *w > 0 && *h > 0 && raw_rgba.len() >= (*w as usize) * (*h as usize) * 4 {
            let key = ReviewTextureKey {
                context_id: item.context_id,
                blurred,
            };
            let tex = review_textures.entry(key).or_insert_with(|| {
                let pixels = if blurred {
                    blur_target_region_rgba(raw_rgba, *w, *h, item.target_bbox_rel)
                } else {
                    raw_rgba[..(*w as usize) * (*h as usize) * 4].to_vec()
                };
                let img = ColorImage::from_rgba_unmultiplied([*w as usize, *h as usize], &pixels);
                ctx.load_texture(
                    format!("cloze_ctx_{}_{}", item.context_id, blurred),
                    img,
                    TextureOptions::LINEAR,
                )
            });

            let avail_w = ui.available_width().max(180.0);
            let aspect = (*h as f32) / (*w as f32);
            let img_size = vec2(avail_w, (avail_w * aspect).clamp(80.0, 175.0));
            ui.image((tex.id(), img_size));
            if blurred && item.target_bbox_rel.is_some() {
                ui.label(
                    RichText::new("Target bbox masked until Reveal (Dual-Coding active recall)")
                        .size(10.0)
                        .color(Color32::from_rgb(148, 163, 184)),
                );
            }
        }
    }

    ui.add_space(6.0);

    // Cloze prompt card
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(24, 30, 44, 220))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(100, 116, 139, 130),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            let display_sentence = if review.current_hint_tier >= 2 {
                item.sentence_text.clone()
            } else {
                format_cloze_display(&item.cloze_masked_text)
            };
            ui.label(
                RichText::new(display_sentence)
                    .size(14.0 * font_scale)
                    .color(Color32::from_rgb(248, 250, 252)),
            );

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(tag) = item.register_tag {
                    register_badge(ui, tag);
                }
                if ui.button("🔊 Sentence Audio").clicked() {
                    actions.push(UiAction::PlayTts {
                        text: item.sentence_text.clone(),
                        cache_key: item.tts_audio_path.clone(),
                        speech_rate: 1.0,
                    });
                }
                if ui
                    .button(format!(
                        "💡 Hint (Tier {})",
                        (review.current_hint_tier + 1).min(2)
                    ))
                    .clicked()
                {
                    review.advance_hint();
                }
                if review.current_hint_tier < 2 && ui.button("👁 Reveal").clicked() {
                    review.reveal_answer();
                }
            });
        });

    // Tier 0 structural nudge (always shown beside Cloze blank)
    if let Some(t0) = &item.hint_tier0_struct {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Tier 0 · {t0}"))
                .size(11.5 * font_scale)
                .color(Color32::from_rgb(148, 163, 184)),
        );
    }

    // Tier 1 inferential English cue
    if review.current_hint_tier >= 1 {
        if let Some(t1) = &item.hint_tier1_cue {
            ui.label(
                RichText::new(format!("Tier 1 · {t1}"))
                    .size(12.0 * font_scale)
                    .color(Color32::from_rgb(253, 230, 138)),
            );
        }
    }

    // Tier 2 bilingual answer + IPA + pragmatic note
    if review.current_hint_tier >= 2 {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 225))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{} → {}", item.target_surface, item.target_lemma))
                            .strong()
                            .size(14.0 * font_scale)
                            .color(Color32::from_rgb(56, 189, 248)),
                    );
                    if let Some(ipa) = &item.ipa {
                        ui.label(
                            RichText::new(format!("/{}/", ipa.trim_matches('/')))
                                .size(12.0 * font_scale)
                                .color(Color32::from_rgb(203, 213, 225)),
                        );
                    }
                });
                ui.label(
                    RichText::new(&item.context_sense_zh)
                        .size(13.0 * font_scale)
                        .color(Color32::from_rgb(248, 250, 252)),
                );
                if let Some(note) = &item.pragmatic_note {
                    ui.label(
                        RichText::new(note)
                            .size(11.0 * font_scale)
                            .color(Color32::from_rgb(148, 163, 184)),
                    );
                }

                if let Some(analysis) = &item.clause_breakdown {
                    render_clause_breakdown_panel(ui, analysis, &item.game_id, font_scale, actions);
                }
            });
    }

    // Hint-Capped FSRS Rating Bar
    ui.add_space(6.0);
    let max_rec = review.recommended_max_rating();
    if review.max_hint_tier_used > 0 {
        let cap_text = if review.max_hint_tier_used == 1 {
            "Hint-Capped Guard (Tier 1 used): max recommended Good (Easy disabled)"
        } else {
            "Hint-Capped Guard (Tier 2 revealed): Again recommended"
        };
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(180, 83, 9, 55))
            .stroke(Stroke::new(1.0, Color32::from_rgb(245, 158, 11)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(cap_text)
                        .size(10.5)
                        .color(Color32::from_rgb(253, 230, 138)),
                );
            });
        ui.add_space(4.0);
    }

    ui.horizontal_wrapped(|ui| {
        let ratings = [
            (
                ReviewRating::Again,
                "1 Again",
                0usize,
                Color32::from_rgb(248, 113, 113),
            ),
            (
                ReviewRating::Hard,
                "2 Hard",
                1usize,
                Color32::from_rgb(251, 146, 60),
            ),
            (
                ReviewRating::Good,
                "3 Good",
                2usize,
                Color32::from_rgb(74, 222, 128),
            ),
            (
                ReviewRating::Easy,
                "4 Easy",
                3usize,
                Color32::from_rgb(56, 189, 248),
            ),
        ];

        for (rating, label, idx, color) in ratings {
            let allowed = rating.as_u8() <= max_rec.as_u8() || rating == ReviewRating::Again;
            let interval = &item.next_intervals_preview[idx];
            let btn_label = if rating == max_rec && review.max_hint_tier_used >= 2 {
                format!("{label} ({interval}) ★")
            } else {
                format!("{label} ({interval})")
            };
            let button = egui::Button::new(RichText::new(btn_label).size(11.5).color(if allowed {
                color
            } else {
                Color32::from_rgb(100, 116, 139)
            }))
            .stroke(Stroke::new(
                if rating == max_rec { 1.5 } else { 1.0 },
                if allowed {
                    color
                } else {
                    Color32::from_rgb(71, 85, 105)
                },
            ));

            if ui.add_enabled(allowed, button).clicked() {
                let dur = now_ms
                    .saturating_sub(review.card_opened_ms)
                    .min(u32::MAX as u64) as u32;
                actions.push(UiAction::ReviewAnswer {
                    card_id: item.card_id,
                    context_id: item.context_id,
                    rating,
                    max_hint_tier_used: review.max_hint_tier_used,
                    duration_ms: dur,
                });
                review.completed_in_session += 1;
                if review.current_index + 1 < review.queue.len() {
                    review.current_index += 1;
                } else {
                    review.queue.clear();
                    review.current_index = 0;
                }
                review.reset_card_progress(now_ms);
            }
        }
    });
}

/// Renders the 24-Item Stratified IRT Diagnostic Modal (`learning-science.md` §12.2).
pub fn render_diagnostic_modal(
    ctx: &egui::Context,
    diagnostic: &mut DiagnosticModalState,
    on_apply: impl FnOnce(f32, String),
) {
    if !diagnostic.open {
        return;
    }

    let mut apply_result: Option<(f32, String)> = None;

    egui::Modal::new(egui::Id::unique("lexigame_irt_diagnostic_modal")).show(ctx, |ui| {
        ui.set_max_width(340.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("24-Item Zipf IRT Calibration")
                    .strong()
                    .size(14.5)
                    .color(Color32::from_rgb(248, 250, 252)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✕").clicked() {
                    diagnostic.open = false;
                }
            });
        });
        ui.separator();

        if let (Some(theta), Some(cefr)) = (
            diagnostic.estimated_theta,
            diagnostic.estimated_cefr.clone(),
        ) {
            ui.label(
                RichText::new(format!(
                    "Calibration Complete: {cefr} (θ_Zipf = {theta:.2})"
                ))
                .strong()
                .size(14.0)
                .color(Color32::from_rgb(74, 222, 128)),
            );
            ui.label("Your i+1 target zone has been calibrated across 6 frequency strata.");
            ui.add_space(6.0);
            if ui.button("Apply Calibration").clicked() {
                apply_result = Some((theta, cefr));
                diagnostic.open = false;
            }
        } else if let Some(item) = diagnostic.items.get(diagnostic.current_index).cloned() {
            let total = diagnostic.items.len();
            let num = diagnostic.current_index + 1;
            ui.label(
                RichText::new(format!(
                    "Item {num} / {total} · Zipf stratum {:.1}",
                    item.zipf_stratum
                ))
                .size(11.5)
                .color(Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(&item.word)
                        .strong()
                        .size(22.0)
                        .color(Color32::from_rgb(248, 250, 252)),
                );
                ui.label(
                    RichText::new(format!("({})", item.hint))
                        .size(12.0)
                        .color(Color32::from_rgb(148, 163, 184)),
                );
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("✓ I know this word").clicked() {
                    diagnostic.answer_current(true);
                }
                if ui.button("✗ Don't know").clicked() {
                    diagnostic.answer_current(false);
                }
            });
        }
    });

    if let Some((theta, cefr)) = apply_result {
        on_apply(theta, cefr);
    }
}

fn format_cloze_display(cloze: &str) -> String {
    let mut out = String::with_capacity(cloze.len());
    let mut rest = cloze;
    while let Some(start) = rest.find("{{c") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(end) = after.find("}}") {
            out.push_str("[ _____ ]");
            rest = &after[end + 2..];
        } else {
            out.push_str(after);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

use egui::{Color32, CornerRadius, RichText, Stroke, Ui};
use lexigame_types::{
    GameplayHintMode, LexiGameSentenceAnalysis, RegisterTag, SyntacticRole, WordLookupResult,
};

use crate::actions::{LearningDrawerState, SaveCardPayload, UiAction};

/// Renders the 4-Stage Learning Drawer (`flow_instant` & `scaffolded`) and Tier 3 `"句式拆解"` panel.
pub fn render_learning_drawer(
    ui: &mut Ui,
    drawer: &mut LearningDrawerState,
    hint_mode: GameplayHintMode,
    game_id: &str,
    font_scale: f32,
    actions: &mut Vec<UiAction>,
) {
    if drawer.active_lookup.is_none()
        && drawer.active_analysis.is_none()
        && !drawer.analysis_loading
    {
        return;
    }

    ui.separator();
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(18, 24, 36, 235))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(56, 189, 248, 120),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            if let Some(lookup) = drawer.active_lookup.clone() {
                render_lookup_stages(ui, drawer, &lookup, hint_mode, game_id, font_scale, actions);
            }

            if drawer.analysis_loading {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("⏳ Analyzing sentence structure (句式拆解)...")
                        .size(12.0 * font_scale)
                        .color(Color32::from_rgb(56, 189, 248)),
                );
            }

            if let Some(analysis) = drawer.active_analysis.clone() {
                ui.add_space(6.0);
                render_clause_breakdown_panel(ui, &analysis, game_id, font_scale, actions);
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_lookup_stages(
    ui: &mut Ui,
    drawer: &mut LearningDrawerState,
    lookup: &WordLookupResult,
    hint_mode: GameplayHintMode,
    game_id: &str,
    font_scale: f32,
    actions: &mut Vec<UiAction>,
) {
    // Header: surface -> lemma, POS, IPA, TTS, register badge
    ui.horizontal_wrapped(|ui| {
        let head = if lookup.surface.eq_ignore_ascii_case(&lookup.lemma) {
            lookup.surface.clone()
        } else {
            format!("{} → {}", lookup.surface, lookup.lemma)
        };
        ui.label(
            RichText::new(head)
                .strong()
                .size(15.0 * font_scale)
                .color(Color32::from_rgb(248, 250, 252)),
        );

        ui.label(
            RichText::new(format!("({})", lookup.contextual_pos))
                .size(12.0 * font_scale)
                .color(Color32::from_rgb(56, 189, 248)),
        );

        if drawer.revealed_tier >= 2 {
            if let Some(ipa) = lookup.ipa_us.as_deref().or(lookup.ipa_uk.as_deref()) {
                ui.label(
                    RichText::new(format!("/{}/", ipa.trim_matches('/')))
                        .size(12.5 * font_scale)
                        .color(Color32::from_rgb(203, 213, 225)),
                );
            }
        }

        if ui
            .small_button("🔊")
            .on_hover_text("Play pronunciation")
            .clicked()
        {
            actions.push(UiAction::PlayTts {
                text: lookup.surface.clone(),
                cache_key: Some(lookup.tts_cache_key.clone()),
                speech_rate: 1.0,
            });
        }

        register_badge(ui, lookup.register_tag);
    });

    // Tier 0: Morphology / POS / MWE chunk nudge
    if let Some(note) = &lookup.morph_note {
        ui.label(
            RichText::new(format!("Tier 0 · {note} [{}]", lookup.morph_tag))
                .size(11.5 * font_scale)
                .color(Color32::from_rgb(148, 163, 184)),
        );
    }
    for mwe in &lookup.overlapping_mwes {
        ui.label(
            RichText::new(format!(
                "Chunk: \"{}\" · {}",
                mwe.phrase_lower, mwe.translation_zh
            ))
            .size(11.5 * font_scale)
            .color(Color32::from_rgb(125, 211, 252)),
        );
    }

    // Scaffolded progression controls when in Scaffolded mode
    if hint_mode == GameplayHintMode::Scaffolded && drawer.revealed_tier < 2 {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if drawer.revealed_tier == 0 && ui.button("💡 Tier 1: English Clue").clicked() {
                drawer.revealed_tier = 1;
            }
            if ui.button("Space · Reveal ZH (Tier 2)").clicked() {
                drawer.revealed_tier = 2;
            }
        });
    }

    // Tier 1: English sense cue (shown in Scaffolded tier >= 1, or optionally below Tier 2)
    if drawer.revealed_tier >= 1 {
        if let Some(primary) = lookup.definitions.first() {
            if !primary.en.is_empty() {
                ui.label(
                    RichText::new(format!("💡 {}", primary.en))
                        .size(12.0 * font_scale)
                        .color(Color32::from_rgb(253, 230, 138)),
                );
            }
        }
    }

    // Tier 2: Direct context-matched Chinese gloss + frequency band + action buttons
    if drawer.revealed_tier >= 2 {
        if let Some(primary) = lookup.definitions.first() {
            ui.add_space(3.0);
            ui.label(
                RichText::new(format!("{} · {}", primary.pos, primary.zh))
                    .strong()
                    .size(13.5 * font_scale)
                    .color(Color32::from_rgb(241, 245, 249)),
            );
        }

        if lookup.definitions.len() > 1 {
            let toggle_text = if drawer.expanded_secondary_senses {
                "▾ Hide secondary senses"
            } else {
                "▸ Secondary senses"
            };
            if ui.small_button(toggle_text).clicked() {
                drawer.expanded_secondary_senses = !drawer.expanded_secondary_senses;
            }
            if drawer.expanded_secondary_senses {
                for def in &lookup.definitions[1..] {
                    ui.label(
                        RichText::new(format!("  • ({}) {}", def.pos, def.zh))
                            .size(11.5 * font_scale)
                            .color(Color32::from_rgb(148, 163, 184)),
                    );
                }
            }
        }

        // Frequency / Zipf / Oxford metadata line
        let mut meta_parts = Vec::new();
        if let Some(z) = lookup.frequency.subtlex_zipf {
            meta_parts.push(format!("Zipf {z:.2}"));
        }
        if lookup.frequency.frq_rank > 0 {
            meta_parts.push(format!("COCA #{}", lookup.frequency.frq_rank));
        }
        if lookup.frequency.oxford_core {
            meta_parts.push("Oxford Core".to_string());
        }
        if !meta_parts.is_empty() {
            ui.label(
                RichText::new(meta_parts.join(" · "))
                    .size(10.5)
                    .color(Color32::from_rgb(148, 163, 184)),
            );
        }
    }

    // Action row: Save Card / In Deck, Ignore Lore, Mark Known, Tier 3 句式拆解
    ui.add_space(5.0);
    ui.horizontal_wrapped(|ui| {
        let save_label = if drawer.in_deck_count > 0 {
            format!("✓ In Deck ({}×)", drawer.in_deck_count)
        } else {
            "★ Save Card".to_string()
        };
        if ui.button(save_label).clicked() {
            let sentence = drawer
                .active_request
                .as_ref()
                .map(|r| r.enclosing_sentence.clone())
                .unwrap_or_else(|| lookup.surface.clone());
            let primary_def = lookup.definitions.first();
            let payload = SaveCardPayload {
                lemma: lookup.lemma.clone(),
                surface: lookup.surface.clone(),
                sentence,
                context_sense_zh: primary_def.map(|d| d.zh.clone()).unwrap_or_default(),
                literal_gloss_zh: None,
                hint_tier0_struct: Some(format!(
                    "{} · {}",
                    lookup.contextual_pos,
                    lookup.morph_note.as_deref().unwrap_or(&lookup.morph_tag)
                )),
                hint_tier1_cue: primary_def.map(|d| d.en.clone()),
                ipa: lookup.ipa_us.clone().or_else(|| lookup.ipa_uk.clone()),
                register_tag: Some(lookup.register_tag),
                pragmatic_note: None,
                crop_artifact_id: drawer
                    .active_request
                    .as_ref()
                    .and_then(|r| r.crop_artifact_id.clone()),
                target_bbox_norm: drawer
                    .active_request
                    .as_ref()
                    .and_then(|r| r.line_bbox_norm),
                analysis: drawer.active_analysis.clone(),
                game_id: game_id.to_string(),
            };
            drawer.in_deck_count += 1;
            drawer.save_toast = Some("Saved to FSRS · Due in 1d".to_string());
            actions.push(UiAction::SaveCard(payload));
        }

        if ui.button("✓ Mark Known").clicked() {
            actions.push(UiAction::MarkKnown {
                lemma: lookup.lemma.clone(),
                surface: lookup.surface.clone(),
            });
        }

        if ui.button("🚫 Ignore Lore").clicked() {
            actions.push(UiAction::IgnoreLore {
                surface: lookup.surface.clone(),
                game_id: game_id.to_string(),
            });
        }

        if let Some(req) = &drawer.active_request {
            if ui.button("⚡ 句式拆解").clicked() {
                drawer.analysis_loading = true;
                drawer.revealed_tier = 3;
                actions.push(UiAction::RequestSentenceAnalysis(req.clone()));
            }
        }
    });

    if let Some(toast) = &drawer.save_toast {
        ui.label(
            RichText::new(toast)
                .size(11.0)
                .color(Color32::from_rgb(74, 222, 128)),
        );
    }
}

/// Renders Tier 3 `"句式拆解"` Panel (`LexiGameSentenceAnalysis`).
pub fn render_clause_breakdown_panel(
    ui: &mut Ui,
    analysis: &LexiGameSentenceAnalysis,
    game_id: &str,
    font_scale: f32,
    actions: &mut Vec<UiAction>,
) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("句式拆解 (Tier 3)")
                .strong()
                .size(13.0 * font_scale)
                .color(Color32::from_rgb(253, 224, 71)),
        );
        ui.label(
            RichText::new(&analysis.syntactic_breakdown.sentence_pattern_zh)
                .size(11.5 * font_scale)
                .color(Color32::from_rgb(148, 163, 184)),
        );
    });

    // Natural Chinese translation
    ui.label(
        RichText::new(&analysis.idiomatic_zh)
            .size(13.0 * font_scale)
            .color(Color32::from_rgb(248, 250, 252)),
    );
    ui.add_space(4.0);

    // Color-coded `literal_mapping` alignment chips
    if !analysis.literal_mapping.is_empty() {
        ui.label(
            RichText::new("逐块对照 (Literal Alignment):")
                .size(11.0 * font_scale)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.horizontal_wrapped(|ui| {
            for item in &analysis.literal_mapping {
                let (bg, border, role_label) = role_chip_style(item.syntactic_role);
                egui::Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!("[{role_label}] {}", item.en_span))
                                    .size(11.0 * font_scale)
                                    .color(Color32::from_rgb(241, 245, 249)),
                            );
                            ui.label(
                                RichText::new(&item.literal_zh)
                                    .size(11.0 * font_scale)
                                    .color(Color32::from_rgb(203, 213, 225)),
                            );
                        });
                    });
            }
        });
        ui.add_space(4.0);
    }

    // `syntactic_breakdown`: main_clause, subordinate_clauses, tense_aspect_mood, special_constructions
    let sb = &analysis.syntactic_breakdown;
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 200))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "主句: {} | S: {} · V: {}{}",
                    sb.main_clause.span,
                    sb.main_clause.subject,
                    sb.main_clause.verb_phrase,
                    sb.main_clause
                        .object_or_complement
                        .as_deref()
                        .map(|o| format!(" · O/C: {o}"))
                        .unwrap_or_default()
                ))
                .size(11.5 * font_scale)
                .color(Color32::from_rgb(226, 232, 240)),
            );

            for sub in &sb.subordinate_clauses {
                ui.label(
                    RichText::new(format!(
                        "从句 ({:?}{}): \"{}\" → {}",
                        sub.clause_type,
                        sub.connector
                            .as_deref()
                            .map(|c| format!(" · {c}"))
                            .unwrap_or_default(),
                        sub.span,
                        sub.function_zh
                    ))
                    .size(11.0 * font_scale)
                    .color(Color32::from_rgb(125, 211, 252)),
                );
            }

            let tam = &sb.tense_aspect_mood;
            ui.label(
                RichText::new(format!(
                    "时态/语态/语气: {} · {} · {:?} · {:?} — {}",
                    tam.tense, tam.aspect, tam.voice, tam.mood, tam.explanation_zh
                ))
                .size(11.0 * font_scale)
                .color(Color32::from_rgb(196, 181, 253)),
            );

            for sp in &sb.special_constructions {
                ui.label(
                    RichText::new(format!(
                        "特殊结构 [{:?}]: \"{}\" — {}",
                        sp.kind, sp.span, sp.explanation_zh
                    ))
                    .size(11.0 * font_scale)
                    .color(Color32::from_rgb(253, 224, 71)),
                );
            }
        });

    // Collocations & chunks
    if !analysis.collocations_and_chunks.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("搭配与词块 (Collocations):")
                .size(11.0 * font_scale)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        for chunk in &analysis.collocations_and_chunks {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "• {} ({}): {}",
                        chunk.chunk, chunk.lemma_form, chunk.meaning_zh
                    ))
                    .size(11.5 * font_scale)
                    .color(Color32::from_rgb(167, 243, 208)),
                );
                if ui.small_button("★ Save").clicked() {
                    actions.push(UiAction::SaveCard(SaveCardPayload {
                        lemma: chunk.lemma_form.clone(),
                        surface: chunk.chunk.clone(),
                        sentence: analysis.source_text.clone(),
                        context_sense_zh: chunk.meaning_zh.clone(),
                        literal_gloss_zh: Some(chunk.usage_note_zh.clone()),
                        hint_tier0_struct: Some(format!("{:?}", chunk.category)),
                        hint_tier1_cue: None,
                        ipa: None,
                        register_tag: None,
                        pragmatic_note: Some(chunk.usage_note_zh.clone()),
                        crop_artifact_id: None,
                        target_bbox_norm: None,
                        analysis: Some(analysis.clone()),
                        game_id: game_id.to_string(),
                    }));
                }
            });
        }
    }

    // Pragmatic & i+1 notes
    for note in &analysis.i_plus_1_notes {
        ui.horizontal_wrapped(|ui| {
            register_badge(ui, note.register_tag);
            ui.label(
                RichText::new(format!("{}: {}", note.target_item, note.why_here_zh))
                    .size(11.0 * font_scale)
                    .color(Color32::from_rgb(203, 213, 225)),
            );
        });
    }
}

pub fn register_badge(ui: &mut Ui, tag: RegisterTag) {
    let (label, color) = match tag {
        RegisterTag::Everyday => ("日常", Color32::from_rgb(74, 222, 128)),
        RegisterTag::LiteraryArchaic => ("古风/书面", Color32::from_rgb(196, 181, 253)),
        RegisterTag::GamingSlang => ("游戏黑话", Color32::from_rgb(245, 158, 11)),
        RegisterTag::Formal => ("正式", Color32::from_rgb(56, 189, 248)),
        RegisterTag::Colloquial => ("口语", Color32::from_rgb(251, 146, 60)),
    };
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(30, 41, 59, 220))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(10.0).color(color));
        });
}

fn role_chip_style(role: SyntacticRole) -> (Color32, Color32, &'static str) {
    match role {
        SyntacticRole::Subject => (
            Color32::from_rgba_unmultiplied(30, 64, 175, 75),
            Color32::from_rgb(96, 165, 250),
            "主语",
        ),
        SyntacticRole::Predicate => (
            Color32::from_rgba_unmultiplied(153, 27, 27, 75),
            Color32::from_rgb(248, 113, 113),
            "谓语",
        ),
        SyntacticRole::Object => (
            Color32::from_rgba_unmultiplied(22, 101, 52, 75),
            Color32::from_rgb(74, 222, 128),
            "宾语",
        ),
        SyntacticRole::Complement => (
            Color32::from_rgba_unmultiplied(14, 116, 144, 75),
            Color32::from_rgb(34, 211, 238),
            "补语",
        ),
        SyntacticRole::Adverbial => (
            Color32::from_rgba_unmultiplied(146, 64, 14, 75),
            Color32::from_rgb(251, 191, 36),
            "状语",
        ),
        SyntacticRole::Modifier => (
            Color32::from_rgba_unmultiplied(91, 33, 182, 75),
            Color32::from_rgb(167, 139, 250),
            "定语",
        ),
        SyntacticRole::ClauseMarker => (
            Color32::from_rgba_unmultiplied(157, 23, 77, 75),
            Color32::from_rgb(244, 114, 182),
            "从句引导",
        ),
        SyntacticRole::Interjection => (
            Color32::from_rgba_unmultiplied(71, 85, 105, 85),
            Color32::from_rgb(148, 163, 184),
            "感叹/插入",
        ),
    }
}

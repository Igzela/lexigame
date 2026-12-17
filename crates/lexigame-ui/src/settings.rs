use egui::{Color32, RichText, Ui};
use lexigame_types::{
    DockEdge, FontProfile, GameProfile, GameplayHintMode, NormalizedRect, OverlayConfig,
    UserProfile,
};

use crate::actions::{DiagnosticModalState, ProfileUpdatePayload, UiAction, UiSettingsState};

/// Renders the Settings & Game Profile Panel (BYOK LLM, offline Mode B toggle, hotkeys,
/// `gameplay_hint_mode` toggle, opacity/font scale, and normalized ROI editor).
#[allow(clippy::too_many_arguments)]
pub fn render_settings_panel(
    ui: &mut Ui,
    user_profile: &mut UserProfile,
    game_profile: &mut GameProfile,
    overlay_config: &mut OverlayConfig,
    settings: &mut UiSettingsState,
    diagnostic: &mut DiagnosticModalState,
    actions: &mut Vec<UiAction>,
) {
    let font_scale = overlay_config.font_scale.clamp(0.85, 1.60);
    let mut changed = false;

    egui::ScrollArea::vertical()
        .id_salt(ui.scope_id().with("settings_scroll"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 1. Pedagogy & Calibration
            ui.label(
                RichText::new("Pedagogy & Calibration")
                    .strong()
                    .size(13.0 * font_scale)
                    .color(Color32::from_rgb(56, 189, 248)),
            );
            ui.horizontal(|ui| {
                ui.label("Hint Mode:");
                if ui
                    .selectable_label(
                        user_profile.gameplay_hint_mode == GameplayHintMode::FlowInstant,
                        "Flow Instant",
                    )
                    .clicked()
                {
                    user_profile.gameplay_hint_mode = GameplayHintMode::FlowInstant;
                    settings.gameplay_hint_mode = GameplayHintMode::FlowInstant;
                    changed = true;
                }
                if ui
                    .selectable_label(
                        user_profile.gameplay_hint_mode == GameplayHintMode::Scaffolded,
                        "Scaffolded",
                    )
                    .clicked()
                {
                    user_profile.gameplay_hint_mode = GameplayHintMode::Scaffolded;
                    settings.gameplay_hint_mode = GameplayHintMode::Scaffolded;
                    changed = true;
                }
            });

            if ui.button("🎯 Start 24-Item IRT Diagnostic").clicked() {
                diagnostic.open_fresh();
                actions.push(UiAction::StartDiagnostic);
            }

            ui.separator();

            // 2. Appearance & Overlay Controls
            ui.label(
                RichText::new("Companion Dock & Readability")
                    .strong()
                    .size(13.0 * font_scale)
                    .color(Color32::from_rgb(56, 189, 248)),
            );
            ui.horizontal(|ui| {
                ui.label("Card Opacity:");
                if ui
                    .add(egui::Slider::new(&mut overlay_config.opacity, 0.35..=0.98))
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Font Scale:");
                if ui
                    .add(egui::Slider::new(
                        &mut overlay_config.font_scale,
                        0.85..=1.60,
                    ))
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Edge:");
                if ui
                    .selectable_label(overlay_config.edge == DockEdge::Left, "Left")
                    .clicked()
                {
                    overlay_config.edge = DockEdge::Left;
                    settings.preferred_edge = DockEdge::Left;
                    changed = true;
                }
                if ui
                    .selectable_label(overlay_config.edge == DockEdge::Right, "Right")
                    .clicked()
                {
                    overlay_config.edge = DockEdge::Right;
                    settings.preferred_edge = DockEdge::Right;
                    changed = true;
                }
            });

            ui.separator();

            // 3. BYOK LLM & Offline Mode B
            ui.label(
                RichText::new("Translation & Clause Breakdown (BYOK LLM)")
                    .strong()
                    .size(13.0 * font_scale)
                    .color(Color32::from_rgb(56, 189, 248)),
            );
            if ui
                .checkbox(
                    &mut settings.offline_mode_b,
                    "Offline Mode B (Rule Chunker, zero cloud)",
                )
                .changed()
            {
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Endpoint:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.llm.endpoint).desired_width(220.0),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Model:");
                if ui
                    .add(egui::TextEdit::singleline(&mut settings.llm.model).desired_width(180.0))
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("API Key:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.llm.api_key)
                            .password(true)
                            .desired_width(180.0),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                if ui.button("🔌 Test Connection").clicked() {
                    actions.push(UiAction::TestConnection {
                        endpoint: settings.llm.endpoint.clone(),
                        model: settings.llm.model.clone(),
                        api_key: settings.llm.api_key.clone(),
                    });
                }
                if let Some(status) = &settings.llm.status_message {
                    ui.label(
                        RichText::new(status)
                            .size(11.0)
                            .color(Color32::from_rgb(148, 163, 184)),
                    );
                }
            });

            ui.separator();

            // 4. Game Profile & Normalized ROI Editor
            ui.label(
                RichText::new("Game Profile & Subtitle ROI")
                    .strong()
                    .size(13.0 * font_scale)
                    .color(Color32::from_rgb(56, 189, 248)),
            );
            ui.horizontal(|ui| {
                ui.label("Game Title:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut game_profile.game_title)
                            .desired_width(180.0),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Typography:");
                for (fp, name) in [
                    (FontProfile::Auto, "Auto"),
                    (FontProfile::AntiAliased, "AA"),
                    (FontProfile::Pixel, "Pixel"),
                ] {
                    if ui
                        .selectable_label(game_profile.font_profile == fp, name)
                        .clicked()
                    {
                        game_profile.font_profile = fp;
                        settings.preferred_font_profile = fp;
                        changed = true;
                    }
                }
            });

            let roi = game_profile
                .subtitle_roi_norm
                .get_or_insert(NormalizedRect::new(0.10, 0.72, 0.80, 0.22));
            ui.horizontal(|ui| {
                ui.label("ROI X/Y:");
                if ui
                    .add(
                        egui::DragValue::new(&mut roi.x)
                            .speed(0.01)
                            .range(0.0..=1.0),
                    )
                    .changed()
                {
                    *roi = roi.clamped();
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut roi.y)
                            .speed(0.01)
                            .range(0.0..=1.0),
                    )
                    .changed()
                {
                    *roi = roi.clamped();
                    changed = true;
                }
                ui.label("W/H:");
                if ui
                    .add(
                        egui::DragValue::new(&mut roi.w)
                            .speed(0.01)
                            .range(0.05..=1.0),
                    )
                    .changed()
                {
                    *roi = roi.clamped();
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut roi.h)
                            .speed(0.01)
                            .range(0.05..=1.0),
                    )
                    .changed()
                {
                    *roi = roi.clamped();
                    changed = true;
                }
            });

            ui.separator();

            // 5. Hotkey Bindings
            ui.label(
                RichText::new("Global Hotkey Bindings")
                    .strong()
                    .size(13.0 * font_scale)
                    .color(Color32::from_rgb(56, 189, 248)),
            );
            hotkey_row(ui, "Snip Region:", &mut settings.hotkeys.snip, &mut changed);
            hotkey_row(
                ui,
                "Cursor Snap:",
                &mut settings.hotkeys.cursor_lookup,
                &mut changed,
            );
            hotkey_row(
                ui,
                "Click-Through:",
                &mut settings.hotkeys.toggle_click_through,
                &mut changed,
            );
            hotkey_row(
                ui,
                "Toggle Dock:",
                &mut settings.hotkeys.toggle_dock,
                &mut changed,
            );
            hotkey_row(
                ui,
                "Analyze Line:",
                &mut settings.hotkeys.analyze_sentence,
                &mut changed,
            );

            ui.add_space(6.0);
            if ui.button("💾 Apply & Save Profile").clicked() || changed {
                actions.push(UiAction::UpdateProfile(ProfileUpdatePayload {
                    user_profile: user_profile.clone(),
                    game_profile: game_profile.clone(),
                    overlay_config: overlay_config.clone(),
                    settings: settings.clone(),
                }));
            }
        });
}

fn hotkey_row(ui: &mut Ui, label: &str, value: &mut String, changed: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(label);
        if ui
            .add(egui::TextEdit::singleline(value).desired_width(130.0))
            .changed()
        {
            *changed = true;
        }
    });
}

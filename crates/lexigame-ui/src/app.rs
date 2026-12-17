use std::collections::{HashMap, VecDeque};

use egui::{Context, TextureHandle};
use lexigame_types::{
    CaptureStatus, DockState, GameProfile, LexiGameSentenceAnalysis, LookupRequest, OcrSnapshot,
    OverlayConfig, OverlayMode, PlatformCapabilities, UserProfile, WordLookupResult,
};

use crate::actions::{
    ClozeReviewItem, ClozeReviewState, CompanionTab, DiagnosticModalState, LearningDrawerState,
    ProfileUpdatePayload, SnipCanvasState, StreamUtterance, UiAction, UiSettingsState,
};
use crate::dock::{dock_scrim_frame, render_collapsed_pill, render_dock_header, render_mini_hud};
use crate::drawer::render_learning_drawer;
use crate::review::{render_cloze_review, render_diagnostic_modal, ReviewTextureKey};
use crate::settings::render_settings_panel;
use crate::token_flow::{render_snip_canvas, render_watch_stream, TokenFlowController};

const MAX_STREAM_UTTERANCES: usize = 50;

/// Unified Pure-Rust `egui` state machine for LexiGame's 3-state floating companion dock,
/// Mode A/B TokenFlow, 4-stage Learning Drawer, Dual-Coding Cloze Review, Diagnostic Modal, and Settings.
pub struct LexiGameUi {
    pub capabilities: PlatformCapabilities,
    pub overlay_config: OverlayConfig,
    pub user_profile: UserProfile,
    pub game_profile: GameProfile,
    pub capture_status: CaptureStatus,
    pub active_tab: CompanionTab,
    pub utterances: VecDeque<StreamUtterance>,
    pub has_unread_subtitle: bool,
    pub snip: SnipCanvasState,
    pub drawer: LearningDrawerState,
    pub review: ClozeReviewState,
    pub diagnostic: DiagnosticModalState,
    pub settings: UiSettingsState,
    pub token_flow: TokenFlowController,
    snip_texture: Option<TextureHandle>,
    review_textures: HashMap<ReviewTextureKey, TextureHandle>,
}

impl LexiGameUi {
    pub fn new(capabilities: PlatformCapabilities) -> Self {
        Self {
            capabilities,
            overlay_config: OverlayConfig::default(),
            user_profile: UserProfile::default(),
            game_profile: GameProfile::default(),
            capture_status: CaptureStatus::Idle,
            active_tab: CompanionTab::Watch,
            utterances: VecDeque::with_capacity(MAX_STREAM_UTTERANCES),
            has_unread_subtitle: false,
            snip: SnipCanvasState::default(),
            drawer: LearningDrawerState::default(),
            review: ClozeReviewState::default(),
            diagnostic: DiagnosticModalState::default(),
            settings: UiSettingsState::default(),
            token_flow: TokenFlowController::default(),
            snip_texture: None,
            review_textures: HashMap::new(),
        }
    }

    /// Recommended logical window size `[w, h]` for the active `DockState`.
    pub fn logical_dimensions(&self) -> [u32; 2] {
        match self.overlay_config.dock_state {
            DockState::Expanded => [
                self.overlay_config.width_log,
                self.overlay_config.height_log,
            ],
            DockState::MiniHud => [360, 96],
            DockState::CollapsedPill => [36, 96],
        }
    }

    /// Returns `OverlayMode::TextInputActive` only when an `egui` text field owns keyboard focus,
    /// preserving non-activating game clicks otherwise.
    pub fn desired_overlay_mode(&self, ctx: &Context) -> OverlayMode {
        if ctx.egui_wants_keyboard_input() {
            OverlayMode::TextInputActive
        } else {
            OverlayMode::NonActivating
        }
    }

    /// Pushes a stabilized OCR utterance into the Mode A stream, honoring `is_stream_update`
    /// and `replaces_snapshot_id` in-place prefix merges.
    pub fn push_utterance(&mut self, utterance: StreamUtterance) {
        if let Some(replace_id) = utterance.snapshot.replaces_snapshot_id {
            if let Some(existing) = self
                .utterances
                .iter_mut()
                .find(|u| u.snapshot.snapshot_id == replace_id)
            {
                *existing = utterance;
                self.has_unread_subtitle = true;
                return;
            }
        }
        if utterance.snapshot.is_stream_update {
            if let Some(last) = self.utterances.back_mut() {
                if last.snapshot.snapshot_id == utterance.snapshot.snapshot_id {
                    *last = utterance;
                    self.has_unread_subtitle = true;
                    return;
                }
            }
        }

        if self.utterances.len() >= MAX_STREAM_UTTERANCES {
            self.utterances.pop_front();
        }
        self.utterances.push_back(utterance);
        self.has_unread_subtitle = true;
    }

    /// Updates Mode B's frozen-frame screenshot crop and optional OCR token overlay.
    pub fn set_snip_frame(
        &mut self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        snapshot: Option<OcrSnapshot>,
    ) {
        self.snip.image_rgba = Some((width, height, rgba));
        self.snip.snapshot = snapshot;
        self.snip.texture_dirty = true;
        self.snip.draw_roi_mode = self.snip.snapshot.is_none();
        self.active_tab = CompanionTab::Snip;
        self.overlay_config.dock_state = DockState::Expanded;
    }

    /// Displays an instant `<30ms` lookup result in the 4-stage Learning Drawer.
    pub fn set_lookup_result(
        &mut self,
        request: LookupRequest,
        result: WordLookupResult,
        in_deck_count: u32,
    ) {
        let hint_mode = self
            .game_profile
            .default_hint_mode
            .unwrap_or(self.user_profile.gameplay_hint_mode);
        self.drawer
            .open_lookup(request, result, in_deck_count, hint_mode);
    }

    /// Displays a Tier 3 `"句式拆解"` analysis payload in the Learning Drawer.
    pub fn set_sentence_analysis(&mut self, analysis: LexiGameSentenceAnalysis) {
        self.drawer.set_analysis(analysis);
    }

    /// Populates the Post-Session Dual-Coding Cloze review batch.
    pub fn set_review_queue(&mut self, items: Vec<ClozeReviewItem>, now_ms: u64) {
        self.review.queue = items;
        self.review.current_index = 0;
        self.review.completed_in_session = 0;
        self.review.reset_card_progress(now_ms);
        self.review_textures.clear();
    }

    /// Runs one immediate-mode `egui` frame and returns all emitted `UiAction`s.
    pub fn draw(&mut self, ctx: &Context, now_ms: u64) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let active_hint_mode = self
            .game_profile
            .default_hint_mode
            .unwrap_or(self.user_profile.gameplay_hint_mode);

        ctx.root_ui(|root_ui| {
            egui::CentralPanel::no_frame().show(root_ui, |ui| {
                let scrim = dock_scrim_frame(self.overlay_config.opacity);
                scrim.show(ui, |ui| {
                    ui.expand_to_include_rect(ui.max_rect());

                    match self.overlay_config.dock_state {
                        DockState::CollapsedPill => {
                            render_collapsed_pill(
                                ui,
                                &mut self.overlay_config,
                                self.review.queue.len(),
                                self.has_unread_subtitle,
                                &mut actions,
                            );
                        }
                        DockState::MiniHud => {
                            let utts: Vec<StreamUtterance> =
                                self.utterances.iter().cloned().collect();
                            render_mini_hud(
                                ui,
                                &utts,
                                &mut self.overlay_config,
                                &self.game_profile,
                                &mut self.token_flow,
                                &mut actions,
                            );
                        }
                        DockState::Expanded => {
                            self.has_unread_subtitle = false;
                            render_dock_header(
                                ui,
                                &self.user_profile,
                                &self.game_profile,
                                &mut self.overlay_config,
                                &self.capabilities,
                                self.capture_status,
                                self.active_tab,
                                self.review.queue.len(),
                                &mut actions,
                            );

                            // Apply tab switches immediately inside the frame state.
                            for act in &actions {
                                if let UiAction::SwitchMode(tab) = act {
                                    self.active_tab = *tab;
                                }
                            }

                            match self.active_tab {
                                CompanionTab::Watch => {
                                    let utts: Vec<StreamUtterance> =
                                        self.utterances.iter().cloned().collect();
                                    let stream_h = if self.drawer.active_lookup.is_some()
                                        || self.drawer.active_analysis.is_some()
                                        || self.drawer.analysis_loading
                                    {
                                        (ui.available_height() * 0.44).max(110.0)
                                    } else {
                                        ui.available_height().max(140.0)
                                    };

                                    ui.allocate_ui(
                                        egui::vec2(ui.available_width(), stream_h),
                                        |ui| {
                                            render_watch_stream(
                                                ui,
                                                &utts,
                                                &mut self.token_flow,
                                                self.overlay_config.font_scale,
                                                &self.game_profile.game_id,
                                                &mut actions,
                                            );
                                        },
                                    );

                                    egui::ScrollArea::vertical()
                                        .id_salt("learning_drawer_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            render_learning_drawer(
                                                ui,
                                                &mut self.drawer,
                                                active_hint_mode,
                                                &self.game_profile.game_id,
                                                self.overlay_config.font_scale,
                                                &mut actions,
                                            );
                                        });
                                }
                                CompanionTab::Snip => {
                                    render_snip_canvas(
                                        ui,
                                        ctx,
                                        &mut self.snip,
                                        &mut self.snip_texture,
                                        &mut self.token_flow,
                                        &self.game_profile.game_id,
                                        &mut actions,
                                    );
                                    egui::ScrollArea::vertical()
                                        .id_salt("snip_drawer_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            render_learning_drawer(
                                                ui,
                                                &mut self.drawer,
                                                active_hint_mode,
                                                &self.game_profile.game_id,
                                                self.overlay_config.font_scale,
                                                &mut actions,
                                            );
                                        });
                                }
                                CompanionTab::Review => {
                                    egui::ScrollArea::vertical()
                                        .id_salt("cloze_review_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            render_cloze_review(
                                                ui,
                                                ctx,
                                                &mut self.review,
                                                &mut self.diagnostic,
                                                &mut self.review_textures,
                                                self.overlay_config.font_scale,
                                                now_ms,
                                                &mut actions,
                                            );
                                        });
                                }
                                CompanionTab::Settings => {
                                    render_settings_panel(
                                        ui,
                                        &mut self.user_profile,
                                        &mut self.game_profile,
                                        &mut self.overlay_config,
                                        &mut self.settings,
                                        &mut self.diagnostic,
                                        &mut actions,
                                    );
                                }
                            }
                        }
                    }
                });
            });
        });

        let mut applied_diag: Option<(f32, String)> = None;
        render_diagnostic_modal(ctx, &mut self.diagnostic, |theta, cefr| {
            applied_diag = Some((theta, cefr));
        });
        if let Some((theta, cefr)) = applied_diag {
            self.user_profile.theta_zipf = theta;
            self.user_profile.theta_sigma = 0.35;
            self.user_profile.cefr_estimate = cefr;
            actions.push(UiAction::UpdateProfile(ProfileUpdatePayload {
                user_profile: self.user_profile.clone(),
                game_profile: self.game_profile.clone(),
                overlay_config: self.overlay_config.clone(),
                settings: self.settings.clone(),
            }));
        }

        // Keep `active_tab` synchronized if SwitchMode was emitted from any nested helper.
        for act in &actions {
            if let UiAction::SwitchMode(tab) = act {
                self.active_tab = *tab;
            }
        }

        actions
    }
}

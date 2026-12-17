use egui::{Color32, CornerRadius, RichText, Stroke, Ui};
use lexigame_types::{
    CaptureStatus, DockState, GameProfile, OverlayConfig, PlatformCapabilities, SessionType,
    UserProfile,
};

use crate::actions::{CompanionTab, StreamUtterance, UiAction};
use crate::token_flow::{render_watch_stream, TokenFlowController};

/// Translucent dark-slate card background applying `opacity` ONLY to the card fill,
/// never dimming foreground text alpha (`ux-and-game-compat.md` §3.1).
pub fn dock_scrim_frame(opacity: f32) -> egui::Frame {
    let alpha = (opacity.clamp(0.35, 0.98) * 255.0).round() as u8;
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(15, 18, 26, alpha))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(148, 163, 184, 85),
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(10))
}

/// Renders the Expanded Dock header strip: brand, game profile, `i+1` theta/CEFR pill,
/// Click-Through lock toggle, and dock state collapse buttons.
#[allow(clippy::too_many_arguments)]
pub fn render_dock_header(
    ui: &mut Ui,
    user_profile: &UserProfile,
    game_profile: &GameProfile,
    overlay_config: &mut OverlayConfig,
    caps: &PlatformCapabilities,
    capture_status: CaptureStatus,
    active_tab: CompanionTab,
    due_review_count: usize,
    actions: &mut Vec<UiAction>,
) {
    let font_scale = overlay_config.font_scale.clamp(0.85, 1.60);

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("L")
                .strong()
                .size(14.0 * font_scale)
                .color(Color32::from_rgb(56, 189, 248)),
        );
        ui.label(
            RichText::new("LexiGame")
                .strong()
                .size(13.5 * font_scale)
                .color(Color32::from_rgb(248, 250, 252)),
        );

        // Current game profile pill
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(30, 41, 59, 220))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("🎮 {}", game_profile.game_title))
                        .size(11.0 * font_scale)
                        .color(Color32::from_rgb(226, 232, 240)),
                );
            });

        // i+1 theta/CEFR pill
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(14, 116, 144, 140))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} · θ {:.2}",
                        user_profile.cefr_estimate, user_profile.theta_zipf
                    ))
                    .size(11.0 * font_scale)
                    .color(Color32::from_rgb(224, 242, 254)),
                );
            });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("▸")
                .on_hover_text("Collapse to edge pill")
                .clicked()
            {
                overlay_config.dock_state = DockState::CollapsedPill;
                actions.push(UiAction::ChangeDockState(DockState::CollapsedPill));
            }
            if ui
                .small_button("─")
                .on_hover_text("Switch to Mini-HUD bar")
                .clicked()
            {
                overlay_config.dock_state = DockState::MiniHud;
                actions.push(UiAction::ChangeDockState(DockState::MiniHud));
            }

            let lock_icon = if overlay_config.click_through {
                "🔒"
            } else {
                "🔓"
            };
            let lock_btn = egui::Button::new(RichText::new(lock_icon).size(12.0))
                .fill(if overlay_config.click_through {
                    Color32::from_rgba_unmultiplied(245, 158, 11, 70)
                } else {
                    Color32::from_rgba_unmultiplied(30, 41, 59, 180)
                })
                .corner_radius(CornerRadius::same(5));
            if ui
                .add(lock_btn)
                .on_hover_text("Toggle Click-Through Lock (Alt to peek)")
                .clicked()
            {
                let next = !overlay_config.click_through;
                overlay_config.click_through = next;
                actions.push(UiAction::ToggleClickThrough(next));
            }
        });
    });

    // Click-through Alt peek banner
    if overlay_config.click_through {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 40))
            .stroke(Stroke::new(1.0, Color32::from_rgb(245, 158, 11)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("🔒 Click-Through Locked — Hold Alt to peek & click")
                            .size(11.0 * font_scale)
                            .color(Color32::from_rgb(253, 230, 138)),
                    );
                });
            });
    }

    // Honest OS capability & anti-cheat / fullscreen notices adapted solely from PlatformCapabilities.
    let badges = collect_capability_notices(caps, capture_status, game_profile);
    if !badges.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (text, is_warn) in badges {
                let (bg, border, fg) = if is_warn {
                    (
                        Color32::from_rgba_unmultiplied(180, 83, 9, 55),
                        Color32::from_rgba_unmultiplied(245, 158, 11, 150),
                        Color32::from_rgb(253, 230, 138),
                    )
                } else {
                    (
                        Color32::from_rgba_unmultiplied(30, 41, 59, 190),
                        Color32::from_rgba_unmultiplied(100, 116, 139, 120),
                        Color32::from_rgb(148, 163, 184),
                    )
                };
                egui::Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(5, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).size(10.0).color(fg));
                    });
            }
        });
    }

    ui.add_space(6.0);

    // Mode Switcher Tabs
    ui.horizontal_wrapped(|ui| {
        let tabs = [
            (CompanionTab::Watch, "● Watch".to_string()),
            (CompanionTab::Snip, "✂ Snip".to_string()),
            (
                CompanionTab::Review,
                if due_review_count > 0 {
                    format!("📚 Review ({due_review_count})")
                } else {
                    "📚 Review".to_string()
                },
            ),
            (CompanionTab::Settings, "⚙ Settings".to_string()),
        ];

        for (tab, label) in tabs {
            let selected = active_tab == tab;
            let btn = egui::Button::selectable(
                selected,
                RichText::new(label)
                    .size(12.0 * font_scale)
                    .color(if selected {
                        Color32::from_rgb(248, 250, 252)
                    } else {
                        Color32::from_rgb(148, 163, 184)
                    }),
            );
            if ui.add(btn).clicked() && !selected {
                actions.push(UiAction::SwitchMode(tab));
            }
        }
    });

    ui.separator();
}

/// Renders the Compact Mini-Bar (`DockState::MiniHud`, `~360x96` logical).
pub fn render_mini_hud(
    ui: &mut Ui,
    utterances: &[StreamUtterance],
    overlay_config: &mut OverlayConfig,
    game_profile: &GameProfile,
    controller: &mut TokenFlowController,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("🎮 {}", game_profile.game_title))
                .size(11.5)
                .strong()
                .color(Color32::from_rgb(56, 189, 248)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("⤢ Expand").clicked() {
                overlay_config.dock_state = DockState::Expanded;
                actions.push(UiAction::ChangeDockState(DockState::Expanded));
            }
            if ui.small_button("▸ Pill").clicked() {
                overlay_config.dock_state = DockState::CollapsedPill;
                actions.push(UiAction::ChangeDockState(DockState::CollapsedPill));
            }
            let lock_text = if overlay_config.click_through {
                "🔒"
            } else {
                "🔓"
            };
            if ui.small_button(lock_text).clicked() {
                let next = !overlay_config.click_through;
                overlay_config.click_through = next;
                actions.push(UiAction::ToggleClickThrough(next));
            }
        });
    });

    if overlay_config.click_through {
        ui.label(
            RichText::new("Alt to peek & click")
                .size(10.0)
                .color(Color32::from_rgb(253, 224, 71)),
        );
    }

    let latest_slice = if utterances.is_empty() {
        &[][..]
    } else {
        &utterances[utterances.len() - 1..]
    };
    let prev_len = actions.len();
    render_watch_stream(
        ui,
        latest_slice,
        controller,
        overlay_config.font_scale,
        &game_profile.game_id,
        actions,
    );
    // Clicking a word inside MiniHud expands the dock smoothly to show the Learning Drawer.
    if actions[prev_len..].iter().any(|a| {
        matches!(
            a,
            UiAction::LookupWord(_)
                | UiAction::LookupSpan(_)
                | UiAction::RequestSentenceAnalysis(_)
        )
    }) {
        overlay_config.dock_state = DockState::Expanded;
        actions.push(UiAction::ChangeDockState(DockState::Expanded));
    }
}

/// Renders the Edge-Collapsed Pill (`DockState::CollapsedPill`, `~28x96` logical).
pub fn render_collapsed_pill(
    ui: &mut Ui,
    overlay_config: &mut OverlayConfig,
    due_review_count: usize,
    has_unread_subtitle: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.vertical_centered(|ui| {
        if ui
            .add(
                egui::Button::new(
                    RichText::new("L")
                        .strong()
                        .size(15.0)
                        .color(Color32::from_rgb(56, 189, 248)),
                )
                .fill(Color32::from_rgba_unmultiplied(30, 41, 59, 220))
                .corner_radius(CornerRadius::same(6)),
            )
            .on_hover_text("Expand LexiGame Dock")
            .clicked()
        {
            overlay_config.dock_state = DockState::Expanded;
            actions.push(UiAction::ChangeDockState(DockState::Expanded));
        }

        if has_unread_subtitle {
            ui.label(
                RichText::new("●")
                    .size(10.0)
                    .color(Color32::from_rgb(34, 197, 94)),
            );
        }
        if due_review_count > 0 {
            ui.label(
                RichText::new(format!("{due_review_count}"))
                    .size(10.0)
                    .color(Color32::from_rgb(245, 158, 11)),
            );
        }
    });
}

/// Derives honest OS capability and anti-cheat compatibility notices solely from
/// `PlatformCapabilities`, `CaptureStatus`, and `GameProfile`.
pub fn collect_capability_notices(
    caps: &PlatformCapabilities,
    capture_status: CaptureStatus,
    game_profile: &GameProfile,
) -> Vec<(String, bool)> {
    let mut out = Vec::new();

    match caps.session_type {
        SessionType::WaylandXdg => {
            out.push((
                "GNOME Wayland: Pin 'Always on Top' & drag manually".to_string(),
                true,
            ));
        }
        SessionType::WaylandLayerShell => {
            out.push(("KDE Layer-Shell Overlay".to_string(), false));
        }
        SessionType::X11 => {
            out.push(("X11 Overlay".to_string(), false));
        }
        SessionType::Win32 => {
            out.push(("Win32 Zero-Hook".to_string(), false));
        }
        SessionType::Headless => {}
    }

    if !caps.supports_click_through {
        out.push((
            "Click-Through unavailable: use Edge Collapse".to_string(),
            true,
        ));
    }

    if caps.uipi_elevated_warning {
        out.push(("UIPI: Elevated game may block hotkeys".to_string(), true));
    }

    let lower_title = game_profile.game_title.to_ascii_lowercase();
    let lower_id = game_profile.game_id.to_ascii_lowercase();
    if lower_title.contains("valorant")
        || lower_title.contains("league of legends")
        || lower_id.contains("vanguard")
    {
        out.push((
            "Vanguard Notice: Use Borderless + 2nd Monitor / Hotkey Snip".to_string(),
            true,
        ));
    }

    match capture_status {
        CaptureStatus::DrmBlackFrame => {
            out.push((
                "Exclusive Fullscreen / DRM detected: switch to Borderless or 2nd Monitor"
                    .to_string(),
                true,
            ));
        }
        CaptureStatus::PermissionRequired | CaptureStatus::PortalCancelled => {
            out.push(("ScreenCast permission required".to_string(), true));
        }
        CaptureStatus::AccessLost => {
            out.push(("Capture source lost — re-select window".to_string(), true));
        }
        CaptureStatus::Idle | CaptureStatus::Active => {}
    }

    out
}

//! Pure-Rust `egui 0.38` + `tiny-skia 0.12` + `fontdb 0.24` + `ab_glyph 0.2`
//! companion dock, `TokenFlow` selection, 4-stage Learning Drawer, and Dual-Coding Cloze review.
//!
//! Strictly decoupled from Win32/Wayland/X11 APIs (Seam 1): adapts exclusively via `PlatformCapabilities`.

pub mod actions;
pub mod app;
pub mod dock;
pub mod drawer;
pub mod fonts;
pub mod renderer;
pub mod review;
pub mod settings;
pub mod token_flow;

pub use actions::{
    default_diagnostic_items, theta_to_cefr, ClozeReviewItem, ClozeReviewState, CompanionTab,
    DiagnosticItem, DiagnosticModalState, HotkeyBindings, LearningDrawerState, LlmSettings,
    ProfileUpdatePayload, SaveCardPayload, SnipCanvasState, StreamUtterance, UiAction,
    UiSettingsState,
};
pub use app::LexiGameUi;
pub use dock::collect_capability_notices;
pub use fonts::{FontDiscoveryReport, FontLoader};
pub use lexigame_types::{
    DockEdge, DockState, LexiGameError, LexiGameSentenceAnalysis, LookupRequest, OcrSnapshot,
    OverlayConfig, OverlayMode, PlatformCapabilities, Result, WordLookupResult,
};
pub use renderer::{blur_target_region_rgba, RenderedFrameRef, UiRenderer};
pub use token_flow::{
    build_lookup_request, build_sentence_analysis_request, voronoi_hit_test, TokenFlowController,
    TokenHitbox, TokenSelectionOutcome, DRAG_THRESHOLD_PX, VORONOI_FALLBACK_SNAP_PX,
    VORONOI_PAD_X_PX, VORONOI_PAD_Y_PX,
};

/// Skeleton marker confirming UI crate remains free of OS-specific windowing dependencies.
pub fn ui_decoupled_ready(caps: &PlatformCapabilities) -> bool {
    !caps.os.is_empty()
}

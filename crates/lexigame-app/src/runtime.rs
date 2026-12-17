use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use image::{ImageBuffer, Rgba};
use lexigame_nlp::{CachedTtsProvider, MockTtsProvider, TtsDiskCache};
use lexigame_ocr::{
    dynamic_image_to_capture_frame, FixtureOcrEngine, MockOcrEngine, RawWordDetection,
};
#[cfg(unix)]
use lexigame_os::ipc::unix_uds::UdsCtlServer;
#[cfg(windows)]
use lexigame_os::ipc::windows_pipe::NamedPipeCtlServer;
use lexigame_os::ipc::StatusProvider;
#[cfg(target_os = "linux")]
use lexigame_os::wayland_hotkeys::WaylandHotkeyRouter;
#[cfg(target_os = "linux")]
use lexigame_os::wayland_overlay::WaylandOverlay;
#[cfg(target_os = "windows")]
use lexigame_os::windows_backend::WinHotkeyRouter;
#[cfg(target_os = "linux")]
use lexigame_os::x11_backend::X11HotkeyRouter;
use lexigame_os::{
    create_capture_backend, create_overlay, detect_capabilities, stub_capabilities,
    HeadlessOverlay, SharedSelfRect,
};
use lexigame_sla::{diagnostic_probe_items, DiagnosticResponse};
use lexigame_types::{
    AudioFormat, AudioSink, CaptureBackend, CaptureFrame, CaptureStatus, CtlCommand, DockState,
    HotkeyAction, HotkeyRouter, LexiGameError, NormalizedRect, OcrEngine, OcrEngineKind,
    OverlayConfig, OverlayInputEvent, OverlayMode, PlatformCapabilities, PlatformOverlay, Result,
    SessionType, SourceMode, APP_ID,
};
use lexigame_ui::{
    build_lookup_request, build_sentence_analysis_request, CompanionTab, SaveCardPayload,
    UiRenderer,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::config::{AppArgs, AppConfig, OnboardingNotice, ResolvedRuntimeEnv};
use crate::pipeline::{current_epoch_ms, AppPipeline, PipelineOptions};

/// Structured capability, storage, and onboarding diagnostic printed by `lexigame --print-info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintInfoReport {
    pub app_id: String,
    pub env: ResolvedRuntimeEnv,
    pub capabilities: PlatformCapabilities,
    pub onboarding_notices: Vec<OnboardingNotice>,
    pub active_game_id: String,
    pub offline_mode_b: bool,
}

/// Collects resolved Seam 5 paths, OS capabilities, and onboarding compatibility notices.
pub fn collect_print_info(args: &AppArgs) -> Result<PrintInfoReport> {
    let env = ResolvedRuntimeEnv::resolve(args);
    let caps = detect_capabilities(args.xwayland);
    let mut config = AppConfig::load_or_default(&env.config_path)?;
    if let Some(ref game_id) = args.game_id {
        config.ensure_game_profile(game_id);
    }
    if args.offline {
        config.llm.offline_mode_b = true;
    }
    config.normalize_all();
    let onboarding_notices = config.collect_onboarding_notices(&caps);

    Ok(PrintInfoReport {
        app_id: APP_ID.to_string(),
        env,
        capabilities: caps,
        onboarding_notices,
        active_game_id: config.active_game_id.clone(),
        offline_mode_b: config.llm.offline_mode_b,
    })
}

/// Summary metrics produced by `lexigame --headless-smoke`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeadlessSmokeReport {
    pub data_dir: PathBuf,
    pub config_path: PathBuf,
    pub lexicon_loaded: bool,
    pub ocr_tokens: usize,
    pub clicked_word: String,
    pub sentence_summary: String,
    pub saved_card_id: Option<i64>,
    pub card_webp_exists: bool,
    pub review_outcome_state: Option<String>,
    pub diagnostic_theta_zipf: f32,
    pub rendered_width_px: u32,
    pub rendered_height_px: u32,
    pub rendered_non_blank_pixels: usize,
    pub headless_overlay_frames_presented: usize,
}

/// Zero-dependency silent audio sink used in headless smoke & headless CI runs.
#[derive(Debug, Default)]
pub struct NullAudioSink;

impl AudioSink for NullAudioSink {
    fn backend_name(&self) -> &'static str {
        "null_headless"
    }

    fn play_file<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _path: &'life1 Path,
        _volume: f32,
        _rate: f32,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }

    fn play_pcm_wav<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _wav_bytes: &'life1 [u8],
        _volume: f32,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }

    fn stop(&self) -> Result<()> {
        Ok(())
    }
}

/// Deterministic in-memory frame queue implementing `CaptureBackend` for `--demo`,
/// `--headless-smoke`, and headless integration pipelines.
#[derive(Debug, Default)]
pub struct QueuedCaptureBackend {
    frames: VecDeque<CaptureFrame>,
    last_frame: Option<CaptureFrame>,
    status: CaptureStatus,
    restore_token: Option<String>,
}

impl QueuedCaptureBackend {
    pub fn new(frames: Vec<CaptureFrame>) -> Self {
        let mut queue = VecDeque::with_capacity(frames.len());
        for f in frames {
            queue.push_back(f);
        }
        Self {
            frames: queue,
            last_frame: None,
            status: CaptureStatus::Idle,
            restore_token: None,
        }
    }

    pub fn push_frame(&mut self, frame: CaptureFrame) {
        self.frames.push_back(frame);
    }

    pub fn with_restore_token(mut self, token: impl Into<String>) -> Self {
        self.restore_token = Some(token.into());
        self
    }
}

impl CaptureBackend for QueuedCaptureBackend {
    fn name(&self) -> &'static str {
        "queued_demo"
    }

    fn start<'life0, 'async_trait>(
        &'life0 mut self,
        _source_mode: SourceMode,
        _roi_norm: Option<NormalizedRect>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.status = CaptureStatus::Active;
            Ok(())
        })
    }

    fn grab_frame<'life0, 'async_trait>(
        &'life0 mut self,
        _roi_norm: Option<NormalizedRect>,
    ) -> Pin<Box<dyn Future<Output = Result<CaptureFrame>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            if let Some(frame) = self.frames.pop_front() {
                self.last_frame = Some(frame.clone());
                Ok(frame)
            } else if let Some(last) = &self.last_frame {
                Ok(last.clone())
            } else {
                Err(LexiGameError::Capture(
                    "queued capture backend has no frames enqueued".into(),
                ))
            }
        })
    }

    fn stop<'life0, 'async_trait>(
        &'life0 mut self,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.status = CaptureStatus::Idle;
            Ok(())
        })
    }

    fn status(&self) -> CaptureStatus {
        self.status
    }

    fn restore_token(&self) -> Option<&str> {
        self.restore_token.as_deref()
    }
}

/// Concrete display overlay wrapper exposing Wayland pointer/scale events when available
/// and delegating `PlatformOverlay` operations cleanly across Linux, Windows, and Headless.
pub enum RuntimeOverlay {
    #[cfg(target_os = "linux")]
    Wayland(Box<WaylandOverlay>),
    Headless(Box<HeadlessOverlay>),
    Generic(Box<dyn PlatformOverlay>),
}

impl RuntimeOverlay {
    pub fn connect(
        caps: PlatformCapabilities,
        config: OverlayConfig,
        shared_self_rect: SharedSelfRect,
        force_headless: bool,
    ) -> Result<Self> {
        if force_headless || caps.session_type == SessionType::Headless {
            return Ok(Self::Headless(Box::new(HeadlessOverlay::new(caps, config))));
        }

        #[cfg(target_os = "linux")]
        if matches!(
            caps.session_type,
            SessionType::WaylandLayerShell | SessionType::WaylandXdg
        ) {
            match WaylandOverlay::connect(
                caps.clone(),
                config.clone(),
                Some(shared_self_rect.clone()),
            ) {
                Ok(wl) => return Ok(Self::Wayland(Box::new(wl))),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "WaylandOverlay::connect failed; falling back to headless overlay"
                    );
                    return Ok(Self::Headless(Box::new(HeadlessOverlay::new(caps, config))));
                }
            }
        }

        match create_overlay(caps.clone(), config.clone(), Some(shared_self_rect)) {
            Ok(ov) => Ok(Self::Generic(ov)),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "create_overlay failed; falling back to headless overlay"
                );
                Ok(Self::Headless(Box::new(HeadlessOverlay::new(caps, config))))
            }
        }
    }

    pub fn as_platform(&self) -> &dyn PlatformOverlay {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(ov) => ov.as_ref(),
            Self::Headless(ov) => ov.as_ref(),
            Self::Generic(ov) => ov.as_ref(),
        }
    }

    pub fn as_platform_mut(&mut self) -> &mut dyn PlatformOverlay {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(ov) => ov.as_mut(),
            Self::Headless(ov) => ov.as_mut(),
            Self::Generic(ov) => ov.as_mut(),
        }
    }

    pub fn dpi_scale(&self) -> f64 {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(ov) => ov.dpi_scale(),
            _ => 1.0,
        }
    }

    /// Polls platform overlay input, text, key, resize, DPI, and close events uniformly
    /// via `PlatformOverlay::poll_events` across Wayland, X11, Win32, and Headless backends.
    pub fn poll_egui_events(
        &mut self,
        current_dpi: &mut f32,
        modifier_peek: &mut bool,
    ) -> (Vec<egui::Event>, bool, Option<[u32; 2]>) {
        let initial_closed = match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(ov) => ov.is_closed(),
            _ => false,
        };
        let events = match self.as_platform_mut().poll_events() {
            Ok(evs) => evs,
            Err(err) => {
                tracing::warn!(error = %err, "PlatformOverlay::poll_events failed");
                return (Vec::new(), initial_closed, None);
            }
        };
        let (egui_events, polled_close, resized_log) =
            translate_overlay_events(events, current_dpi, modifier_peek);
        (egui_events, initial_closed || polled_close, resized_log)
    }
}

fn map_overlay_key_code(code: &str) -> Option<egui::Key> {
    if let Some(k) = egui::Key::from_name(code) {
        return Some(k);
    }
    match code {
        "-" | "Minus" => Some(egui::Key::Minus),
        "=" | "Equals" | "Plus" => Some(egui::Key::Equals),
        "/" | "Slash" => Some(egui::Key::Slash),
        "." | "Period" => Some(egui::Key::Period),
        "," | "Comma" => Some(egui::Key::Comma),
        ";" | "Semicolon" => Some(egui::Key::Semicolon),
        "[" | "OpenBracket" => Some(egui::Key::OpenBracket),
        "]" | "CloseBracket" => Some(egui::Key::CloseBracket),
        "\\" | "Backslash" => Some(egui::Key::Backslash),
        "'" | "Quote" => Some(egui::Key::Quote),
        "`" | "Backtick" => Some(egui::Key::Backtick),
        _ => None,
    }
}

/// Translates normalized [`OverlayInputEvent`] values from any OS overlay backend into
/// `egui::Event` items plus lifecycle flags `(egui_events, close_requested, resized_log)`.
pub fn translate_overlay_events(
    events: Vec<OverlayInputEvent>,
    current_dpi: &mut f32,
    modifier_peek: &mut bool,
) -> (Vec<egui::Event>, bool, Option<[u32; 2]>) {
    let mut egui_events = Vec::new();
    let mut close_requested = false;
    let mut resized_log = None;

    for ev in events {
        match ev {
            OverlayInputEvent::CloseRequested => {
                close_requested = true;
            }
            OverlayInputEvent::Configured {
                width_log,
                height_log,
            } => {
                resized_log = Some([width_log.max(64), height_log.max(48)]);
            }
            OverlayInputEvent::DpiChanged { dpi_scale } => {
                *current_dpi = (dpi_scale as f32).clamp(0.5, 4.0);
            }
            OverlayInputEvent::ModifierPeekChanged(down) => {
                *modifier_peek = down;
            }
            OverlayInputEvent::PointerMoved { x_log, y_log } => {
                egui_events.push(egui::Event::PointerMoved(egui::pos2(
                    x_log as f32,
                    y_log as f32,
                )));
            }
            OverlayInputEvent::PointerButton {
                button,
                pressed,
                x_log,
                y_log,
            } => {
                let btn = match button {
                    1 => egui::PointerButton::Secondary,
                    2 => egui::PointerButton::Middle,
                    _ => egui::PointerButton::Primary,
                };
                egui_events.push(egui::Event::PointerButton {
                    pos: egui::pos2(x_log as f32, y_log as f32),
                    button: btn,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
            OverlayInputEvent::PointerScroll {
                horizontal,
                vertical,
            } => {
                egui_events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(horizontal as f32, vertical as f32),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::default(),
                });
            }
            OverlayInputEvent::TextInput(text) => {
                let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
                if !cleaned.is_empty() {
                    egui_events.push(egui::Event::Text(cleaned));
                }
            }
            OverlayInputEvent::Key {
                code,
                pressed,
                repeat,
                ctrl,
                shift,
                alt,
            } => {
                let modifiers = egui::Modifiers {
                    alt,
                    ctrl,
                    shift,
                    mac_cmd: false,
                    command: ctrl,
                };
                if let Some(key) = map_overlay_key_code(&code) {
                    egui_events.push(egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat,
                        modifiers,
                    });
                }
            }
        }
    }

    (egui_events, close_requested, resized_log)
}

/// Combines platform global hotkey routing (`WaylandHotkeyRouter` / `X11HotkeyRouter` /
/// `WinHotkeyRouter`) with direct IPC `lexigame-ctl` listening (`UdsCtlServer` / `NamedPipeCtlServer`).
pub struct RuntimeCtlAndHotkeys {
    hotkey_router: Option<Box<dyn HotkeyRouter>>,
    #[cfg(unix)]
    uds_server: Option<UdsCtlServer>,
    #[cfg(windows)]
    pipe_server: Option<NamedPipeCtlServer>,
}

impl RuntimeCtlAndHotkeys {
    pub async fn start(
        caps: &PlatformCapabilities,
        ctl_socket_path: &Path,
        status_provider: StatusProvider,
        enable_ipc: bool,
    ) -> Self {
        let mut hotkey_router: Option<Box<dyn HotkeyRouter>> = None;

        #[cfg(target_os = "linux")]
        {
            match caps.session_type {
                SessionType::WaylandLayerShell | SessionType::WaylandXdg => {
                    let mut router = WaylandHotkeyRouter::new().with_uds_listener(false);
                    if let Err(err) = router.register_defaults().await {
                        tracing::warn!(error = %err, "Wayland hotkey registration failed");
                    } else {
                        hotkey_router = Some(Box::new(router));
                    }
                }
                SessionType::X11 => {
                    let mut router = X11HotkeyRouter::new().with_uds_listener(false);
                    if let Err(err) = router.register_defaults().await {
                        tracing::warn!(error = %err, "X11 hotkey registration failed");
                    } else {
                        hotkey_router = Some(Box::new(router));
                    }
                }
                _ => {}
            }
        }

        #[cfg(target_os = "windows")]
        if caps.session_type == SessionType::Win32 {
            let mut router = WinHotkeyRouter::new().with_pipe_listener(false);
            if let Err(err) = router.register_defaults().await {
                tracing::warn!(error = %err, "Windows hotkey registration failed");
            } else {
                hotkey_router = Some(Box::new(router));
            }
        }

        let _ = caps;

        #[cfg(unix)]
        let uds_server = if enable_ipc {
            match UdsCtlServer::bind(ctl_socket_path) {
                Ok(server) => {
                    server.set_status_provider(status_provider);
                    Some(server)
                }
                Err(err) => {
                    tracing::warn!(
                        socket = %ctl_socket_path.display(),
                        error = %err,
                        "UDS control server failed to bind; continuing without IPC socket"
                    );
                    None
                }
            }
        } else {
            None
        };

        #[cfg(windows)]
        let pipe_server = if enable_ipc {
            match NamedPipeCtlServer::bind(ctl_socket_path) {
                Ok(server) => {
                    server.set_status_provider(status_provider);
                    Some(server)
                }
                Err(err) => {
                    tracing::warn!(
                        pipe = %ctl_socket_path.display(),
                        error = %err,
                        "NamedPipeCtlServer failed to bind"
                    );
                    None
                }
            }
        } else {
            None
        };

        Self {
            hotkey_router,
            #[cfg(unix)]
            uds_server,
            #[cfg(windows)]
            pipe_server,
        }
    }

    pub async fn next_hotkey_action(&mut self) -> Option<HotkeyAction> {
        let router = self.hotkey_router.as_mut()?;
        match router.next_action().await {
            Ok(Some(action)) => Some(action),
            Ok(None) => {
                // Router channel closed / inactive; disable further polling so `select!` does not spin.
                self.hotkey_router = None;
                None
            }
            Err(err) => {
                tracing::warn!(error = %err, "hotkey router next_action error; disabling hotkey router");
                self.hotkey_router = None;
                None
            }
        }
    }

    pub fn has_active_hotkey_router(&self) -> bool {
        self.hotkey_router.is_some()
    }

    pub fn poll_ctl_commands(&mut self) -> Vec<CtlCommand> {
        let mut out = Vec::new();
        #[cfg(unix)]
        if let Some(server) = &mut self.uds_server {
            while let Some(cmd) = server.try_recv_command() {
                out.push(cmd);
            }
        }
        #[cfg(windows)]
        if let Some(server) = &mut self.pipe_server {
            while let Some(cmd) = server.try_recv_command() {
                out.push(cmd);
            }
        }
        out
    }
}

/// Drops an ephemeral temporary smoke directory created when `LEXIGAME_DATA_DIR` and `--data-dir`
/// were not specified.
struct TempDirGuard(Option<PathBuf>);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub fn find_fixtures_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("tests/fixtures"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("tests/fixtures"));
            candidates.push(dir.join("../../tests/fixtures"));
            candidates.push(dir.join("../../../tests/fixtures"));
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest.join("../../tests/fixtures"));
    candidates
        .into_iter()
        .find(|p| p.join("index.json").is_file())
}

fn synthetic_demo_frame(
    frame_id: u64,
    timestamp_ms: u64,
    sentence: &str,
) -> (CaptureFrame, Vec<RawWordDetection>) {
    let width = 1280u32;
    let height = 720u32;
    let mut img = ImageBuffer::from_pixel(width, height, Rgba([20u8, 26u8, 40u8, 255u8]));

    // Draw bright subtitle band in lower ROI so SubtitleWatchEngine detects foreground luminance.
    for y in 550..635 {
        for x in 220..1060 {
            let is_text_stripe = (y % 16 >= 4 && y % 16 <= 11) && (x % 22 < 14);
            let px = if is_text_stripe {
                Rgba([244u8, 246u8, 250u8, 255u8])
            } else {
                Rgba([14u8, 16u8, 24u8, 255u8])
            };
            img.put_pixel(x, y, px);
        }
    }

    let dyn_img = image::DynamicImage::ImageRgba8(img);
    let frame =
        dynamic_image_to_capture_frame(&dyn_img, frame_id, timestamp_ms, SourceMode::SubtitleWatch);

    let words: Vec<&str> = sentence.split_whitespace().collect();
    let count = words.len().max(1);
    let span_w = 800.0 / count as f32;
    let detections = words
        .iter()
        .enumerate()
        .map(|(i, raw)| RawWordDetection {
            raw_text: (*raw).to_string(),
            confidence: 0.96,
            bbox_px: (
                230.0 + i as f32 * span_w,
                572.0,
                (span_w * 0.84).max(24.0),
                34.0,
            ),
        })
        .collect();

    (frame, detections)
}

/// Loads real PNG fixtures + `FixtureOcrEngine` when available on disk, or synthesizes crisp
/// in-memory `CaptureFrame` + `MockOcrEngine` detections when run outside the source checkout.
pub fn build_demo_frames_and_ocr() -> Result<(CaptureFrame, CaptureFrame, Arc<dyn OcrEngine>)> {
    if let Some(dir) = find_fixtures_dir() {
        let f1_path = dir.join("dark_rpg_subtitle.png");
        let f2_path = dir.join("neon_hud_tooltip.png");
        if f1_path.is_file() {
            if let Ok(mut fixture_engine) = FixtureOcrEngine::from_fixtures_dir(&dir) {
                let img1 = image::open(&f1_path).map_err(|e| {
                    LexiGameError::Ocr(format!("open fixture {}: {e}", f1_path.display()))
                })?;
                let frame1 = dynamic_image_to_capture_frame(
                    &img1,
                    1,
                    1_700_000_000_100,
                    SourceMode::SubtitleWatch,
                );
                fixture_engine.bind_frame_id(1, "dark_rpg_subtitle")?;

                let frame2 = if f2_path.is_file() {
                    let img2 = image::open(&f2_path).map_err(|e| {
                        LexiGameError::Ocr(format!("open fixture {}: {e}", f2_path.display()))
                    })?;
                    let mut f2 = dynamic_image_to_capture_frame(
                        &img2,
                        2,
                        1_700_000_000_500,
                        SourceMode::ScreenSnip,
                    );
                    f2.source_mode = SourceMode::ScreenSnip;
                    fixture_engine.bind_frame_id(2, "neon_hud_tooltip")?;
                    f2
                } else {
                    let mut f2 = frame1.clone();
                    f2.frame_id = 2;
                    f2.source_mode = SourceMode::ScreenSnip;
                    fixture_engine.bind_frame_id(2, "dark_rpg_subtitle")?;
                    f2
                };

                return Ok((frame1, frame2, Arc::new(fixture_engine)));
            }
        }
    }

    let (frame1, dets1) = synthetic_demo_frame(
        101,
        1_700_000_000_100,
        "You've crossed the ancient threshold, but the bastion remains perilous.",
    );
    let (mut frame2, dets2) = synthetic_demo_frame(
        102,
        1_700_000_000_500,
        "AEGIS COUNTER: Parry grants +25% stamina recovery against ruthless foes.",
    );
    frame2.source_mode = SourceMode::ScreenSnip;

    let engine = MockOcrEngine::new(OcrEngineKind::OnnxPpOcrV5)
        .with_frame_detections(frame1.frame_id, dets1.clone())
        .with_frame_detections(frame2.frame_id, dets2)
        .with_default_detections(dets1);
    Ok((frame1, frame2, Arc::new(engine)))
}

/// Executes a full zero-display headless pipeline smoke test (`--headless-smoke`):
/// Seam 5 config -> Watch stability OCR -> offline lookup -> Mode B clause analysis ->
/// FSRS card + WebP crop -> Cloze review -> 24-item diagnostic -> `UiRenderer` -> `HeadlessOverlay`.
pub async fn run_headless_smoke(args: AppArgs) -> Result<HeadlessSmokeReport> {
    let mut smoke_args = args.clone();
    let _temp_guard =
        if smoke_args.data_dir.is_none() && std::env::var_os("LEXIGAME_DATA_DIR").is_none() {
            let dir = std::env::temp_dir().join(format!(
                "lexigame-headless-smoke-{}-{}",
                std::process::id(),
                current_epoch_ms()
            ));
            std::fs::create_dir_all(&dir)?;
            smoke_args.data_dir = Some(dir.clone());
            TempDirGuard(Some(dir))
        } else {
            TempDirGuard(None)
        };
    smoke_args.offline = true;

    let (frame1, frame2, ocr_engine) = build_demo_frames_and_ocr()?;
    let caps = stub_capabilities();
    let resolved_smoke_env = ResolvedRuntimeEnv::resolve(&smoke_args);
    let smoke_tts_cache = TtsDiskCache::new(resolved_smoke_env.storage_paths());

    let mut opts = PipelineOptions::from_args(smoke_args, caps.clone());
    opts.ocr_override = Some(Arc::clone(&ocr_engine));
    opts.tts_override = Some(Arc::new(CachedTtsProvider::new(
        MockTtsProvider::default(),
        smoke_tts_cache,
        AudioFormat::Wav,
    )));
    opts.audio_override = Some(Arc::new(NullAudioSink));

    let mut pipeline = AppPipeline::initialize(opts)?;
    let mut overlay = HeadlessOverlay::new(caps, pipeline.config.overlay.clone());

    let mut f1b = frame1.clone();
    f1b.timestamp_ms += 180;
    let mut f1c = frame1.clone();
    f1c.timestamp_ms += 360;
    let mut capture =
        QueuedCaptureBackend::new(vec![frame1.clone(), f1b.clone(), f1c, frame2.clone()]);
    capture
        .start(SourceMode::SubtitleWatch, pipeline.active_roi_norm())
        .await?;

    let mut now_ms = current_epoch_ms() as u64;
    let mut watch_res = pipeline.process_watch_frame(&frame1, now_ms).await?;
    for step in 1..=4 {
        if watch_res.emitted_snapshot.is_some() {
            break;
        }
        let mut next_frame = frame1.clone();
        next_frame.timestamp_ms += step * 180;
        now_ms += 180;
        watch_res = pipeline.process_watch_frame(&next_frame, now_ms).await?;
    }

    let snapshot = match watch_res.emitted_snapshot {
        Some(s) => s,
        None => {
            ocr_engine
                .recognize(&frame1, pipeline.active_font_profile())
                .await?
        }
    };

    let target_word = snapshot
        .words
        .iter()
        .max_by_key(|w| w.clean_text.len())
        .ok_or_else(|| LexiGameError::Ocr("smoke snapshot contained no OCR words".into()))?;
    let first_sentence_id = target_word.sentence_id;
    let clicked_word = target_word.clean_text.clone();
    let game_id = pipeline.config.active_game_id.clone();

    let lookup_req = build_lookup_request(&snapshot, &[target_word.reading_index], &game_id)
        .ok_or_else(|| LexiGameError::Ocr("failed to build lookup request from snapshot".into()))?;
    let _lookup_res = pipeline.lookup_word(lookup_req, now_ms).await?;

    let sentence_req = build_sentence_analysis_request(&snapshot, first_sentence_id, &game_id)
        .ok_or_else(|| {
            LexiGameError::Ocr("failed to build sentence analysis request from snapshot".into())
        })?;
    let analysis = pipeline.analyze_sentence(sentence_req, now_ms).await?;

    let snip_snap = pipeline
        .process_snip_frame(frame2.clone(), now_ms + 50)
        .await?;

    let save_word = snip_snap
        .words
        .iter()
        .max_by_key(|w| w.clean_text.len())
        .unwrap_or(target_word);
    let save_sentence = snip_snap
        .sentences
        .iter()
        .find(|s| s.sentence_id == save_word.sentence_id)
        .or_else(|| snip_snap.sentences.first())
        .map(|s| s.text.clone())
        .unwrap_or_else(|| save_word.raw_text.clone());

    let save_payload = SaveCardPayload {
        lemma: save_word.clean_text.to_ascii_lowercase(),
        surface: save_word.raw_text.clone(),
        sentence: save_sentence,
        context_sense_zh: pipeline
            .ui
            .drawer
            .active_lookup
            .as_ref()
            .and_then(|l| l.definitions.first())
            .map(|d| d.zh.clone())
            .unwrap_or_else(|| "离线释义".to_string()),
        literal_gloss_zh: (!analysis.literal_mapping.is_empty()).then(|| {
            analysis
                .literal_mapping
                .iter()
                .map(|m| m.literal_zh.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        }),
        hint_tier0_struct: Some("Clause cue".to_string()),
        hint_tier1_cue: Some(analysis.idiomatic_zh.clone()),
        ipa: pipeline
            .ui
            .drawer
            .active_lookup
            .as_ref()
            .and_then(|l| l.ipa_us.clone()),
        register_tag: Some(pipeline.config.active_game().game_profile.register_hint),
        pragmatic_note: None,
        crop_artifact_id: snip_snap.crop_artifact_id.clone(),
        target_bbox_norm: Some(save_word.bbox_norm),
        analysis: Some(analysis.clone()),
        game_id: pipeline.config.active_game_id.clone(),
    };
    let (saved_card, saved_context) = pipeline.save_card(save_payload, now_ms + 100).await?;
    let card_webp_exists = saved_context
        .screenshot_crop_path
        .as_deref()
        .map(|rel| pipeline.paths.root_dir.join(rel).is_file())
        .unwrap_or(false);

    let _queued = pipeline.refresh_review_queue(now_ms + 150)?;
    let mut review_outcome_state = None;
    if let Some(item) = pipeline.ui.review.queue.first().cloned() {
        let transition = pipeline.submit_review_answer(
            item.card_id,
            item.context_id,
            lexigame_types::ReviewRating::Good,
            0,
            1_400,
            now_ms + 200,
        )?;
        review_outcome_state = Some(format!("{:?}", transition.updated_card.state));
    }

    let items = diagnostic_probe_items();
    let probe_responses: Vec<DiagnosticResponse> = items
        .iter()
        .map(|item| DiagnosticResponse {
            word: item.word.to_string(),
            known: !item.is_foil && item.target_zipf <= 4.8,
        })
        .collect();
    let (_diag_score, diag_profile) =
        pipeline.run_diagnostic_probe(&probe_responses, now_ms + 250)?;

    pipeline.ui.overlay_config.dock_state = DockState::Expanded;
    pipeline.ui.active_tab = CompanionTab::Watch;
    let [w_log, h_log] = pipeline.ui.logical_dimensions();
    let mut ui_renderer = UiRenderer::new(w_log, h_log, 1.0);
    let mut smoke_actions = Vec::new();
    let frame_ref = ui_renderer.render_pass([w_log, h_log], 1.0, |ctx| {
        smoke_actions = pipeline.ui.draw(ctx, now_ms + 300);
    });
    let rendered_width_px = frame_ref.width_px;
    let rendered_height_px = frame_ref.height_px;
    let rendered_non_blank_pixels = frame_ref
        .rgba_bytes
        .chunks_exact(4)
        .filter(|px| px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0))
        .count();
    overlay.present_rgba(
        frame_ref.width_px,
        frame_ref.height_px,
        frame_ref.rgba_bytes,
    )?;

    for action in smoke_actions {
        pipeline
            .handle_ui_action(action, &mut overlay, &mut capture, now_ms + 310)
            .await?;
    }
    let presented_count = overlay.last_frame_size().map(|_| 1usize).unwrap_or(0);
    pipeline.shutdown(now_ms + 350)?;

    Ok(HeadlessSmokeReport {
        data_dir: pipeline.paths.root_dir.clone(),
        config_path: pipeline.config_path.clone(),
        lexicon_loaded: pipeline.lexicon.is_some(),
        ocr_tokens: snapshot.words.len(),
        clicked_word,
        sentence_summary: analysis.idiomatic_zh,
        saved_card_id: Some(saved_card.card_id),
        card_webp_exists,
        review_outcome_state,
        diagnostic_theta_zipf: diag_profile.theta_zipf,
        rendered_width_px,
        rendered_height_px,
        rendered_non_blank_pixels,
        headless_overlay_frames_presented: presented_count,
    })
}

async fn populate_demo_state(
    pipeline: &mut AppPipeline,
    frame1: &CaptureFrame,
    frame2: &CaptureFrame,
    ocr_engine: &Arc<dyn OcrEngine>,
    now_ms: u64,
) -> Result<()> {
    let mut watch_res = pipeline.process_watch_frame(frame1, now_ms).await?;
    for step in 1..=4 {
        if watch_res.emitted_snapshot.is_some() {
            break;
        }
        let mut next = frame1.clone();
        next.timestamp_ms += step * 180;
        watch_res = pipeline
            .process_watch_frame(&next, now_ms + step * 180)
            .await?;
    }

    let snap = match watch_res.emitted_snapshot {
        Some(s) => s,
        None => {
            ocr_engine
                .recognize(frame1, pipeline.active_font_profile())
                .await?
        }
    };

    if let Some(word) = snap.words.iter().max_by_key(|w| w.clean_text.len()) {
        let game_id = pipeline.config.active_game_id.clone();
        if let Some(req) = build_lookup_request(&snap, &[word.reading_index], &game_id) {
            let _ = pipeline.lookup_word(req, now_ms + 400).await?;
        }
        if let Some(sreq) = build_sentence_analysis_request(&snap, word.sentence_id, &game_id) {
            let _ = pipeline.analyze_sentence(sreq, now_ms + 450).await?;
        }
    }

    let _ = pipeline
        .process_snip_frame(frame2.clone(), now_ms + 500)
        .await;
    pipeline.ui.overlay_config.dock_state = DockState::Expanded;
    pipeline.ui.active_tab = CompanionTab::Watch;
    pipeline.update_status_summary();
    Ok(())
}

/// Runs the full `lexigame` desktop companion runtime loop (or requested CLI mode).
pub async fn run_runtime(args: AppArgs) -> Result<()> {
    if args.print_info {
        let info = collect_print_info(&args)?;
        println!("{}", serde_json::to_string_pretty(&info)?);
        return Ok(());
    }

    if args.headless_smoke {
        let report = run_headless_smoke(args).await?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let caps = detect_capabilities(args.xwayland);
    let is_headless = caps.session_type == SessionType::Headless;
    let mut demo_bundle: Option<(CaptureFrame, CaptureFrame, Arc<dyn OcrEngine>)> = None;
    let mut opts = PipelineOptions::from_args(args.clone(), caps.clone());

    if args.demo {
        let (f1, f2, ocr) = build_demo_frames_and_ocr()?;
        opts.ocr_override = Some(Arc::clone(&ocr));
        demo_bundle = Some((f1, f2, ocr));
    }
    if is_headless {
        opts.audio_override = Some(Arc::new(NullAudioSink));
    }

    let mut pipeline = AppPipeline::initialize(opts)?;
    let start_ms = current_epoch_ms() as u64;
    let _ = pipeline.maybe_run_weekly_fsrs_optimizer(start_ms as i64);

    if args.diagnostic {
        pipeline.ui.overlay_config.dock_state = DockState::Expanded;
        pipeline.ui.diagnostic.open_fresh();
        if is_headless || args.once {
            let items = diagnostic_probe_items();
            let responses: Vec<DiagnosticResponse> = items
                .iter()
                .map(|item| DiagnosticResponse {
                    word: item.word.to_string(),
                    known: !item.is_foil && item.target_zipf <= 4.6,
                })
                .collect();
            let (score, profile) = pipeline.run_diagnostic_probe(&responses, start_ms)?;
            tracing::info!(
                theta_zipf = profile.theta_zipf,
                real_known = score.real_words_known,
                real_total = score.real_words_total,
                foils_claimed = score.foils_claimed_known,
                "Headless IRT diagnostic calibration complete"
            );
            pipeline.shutdown(start_ms + 50)?;
            return Ok(());
        }
    }

    if let Some((ref f1, ref f2, ref ocr)) = demo_bundle {
        populate_demo_state(&mut pipeline, f1, f2, ocr, start_ms).await?;
    }

    let shared_self_rect: SharedSelfRect = Arc::new(Mutex::new(None));
    let mut overlay = RuntimeOverlay::connect(
        caps.clone(),
        pipeline.ui.overlay_config.clone(),
        shared_self_rect.clone(),
        is_headless,
    )?;

    let mut capture: Box<dyn CaptureBackend> = if let Some((ref f1, ref f2, _)) = demo_bundle {
        Box::new(QueuedCaptureBackend::new(vec![f1.clone(), f2.clone()]))
    } else if is_headless {
        Box::new(QueuedCaptureBackend::default())
    } else {
        create_capture_backend(
            &caps,
            pipeline.config.onboarding.restore_token.clone(),
            overlay.dpi_scale(),
            shared_self_rect,
        )
    };

    if pipeline.watch_enabled && pipeline.active_source_mode() == SourceMode::SubtitleWatch {
        if let Err(err) = capture
            .start(SourceMode::SubtitleWatch, pipeline.active_roi_norm())
            .await
        {
            tracing::warn!(error = %err, "initial capture.start failed; continuing with overlay active");
        } else {
            pipeline.sync_restore_token(capture.as_ref());
        }
    }

    let mut ctl_hotkeys = RuntimeCtlAndHotkeys::start(
        &caps,
        &pipeline.env.ctl_socket_path,
        pipeline.status_provider(),
        !is_headless && !args.once,
    )
    .await;

    let [mut width_log, mut height_log] = pipeline.ui.logical_dimensions();
    let mut current_dpi = (overlay.dpi_scale() as f32).clamp(0.5, 4.0);
    let mut modifier_peek = false;
    let mut ui_renderer = UiRenderer::new(width_log, height_log, current_dpi);
    ui_renderer.mark_dirty();

    if is_headless || args.once {
        let now_ms = current_epoch_ms() as u64;
        let mut actions = Vec::new();
        let frame_ref = ui_renderer.render_pass([width_log, height_log], current_dpi, |ctx| {
            actions = pipeline.ui.draw(ctx, now_ms);
        });
        overlay.as_platform_mut().present_rgba(
            frame_ref.width_px,
            frame_ref.height_px,
            frame_ref.rgba_bytes,
        )?;
        for action in actions {
            pipeline
                .handle_ui_action(action, overlay.as_platform_mut(), capture.as_mut(), now_ms)
                .await?;
        }
        let _ = capture.stop().await;
        pipeline.shutdown(now_ms + 25)?;
        return Ok(());
    }

    let mut frame_interval = tokio::time::interval(Duration::from_millis(16));
    frame_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut watch_interval = tokio::time::interval(Duration::from_millis(166));
    watch_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut close_requested = false;
    let mut last_overlay_mode = OverlayMode::NonActivating;
    let mut last_peek_state = false;

    loop {
        tokio::select! {
            _ = frame_interval.tick() => {
                let now_ms = current_epoch_ms() as u64;
                let (egui_events, ev_close, resized) =
                    overlay.poll_egui_events(&mut current_dpi, &mut modifier_peek);
                if ev_close {
                    close_requested = true;
                }
                if let Some([_w, _h]) = resized {
                    ui_renderer.mark_dirty();
                }
                if !egui_events.is_empty() {
                    ui_renderer.push_events(egui_events);
                }
                if modifier_peek != last_peek_state {
                    last_peek_state = modifier_peek;
                    ui_renderer.mark_dirty();
                }

                for cmd in ctl_hotkeys.poll_ctl_commands() {
                    pipeline
                        .handle_ctl_command(
                            cmd,
                            overlay.as_platform_mut(),
                            capture.as_mut(),
                            now_ms,
                        )
                        .await?;
                    ui_renderer.mark_dirty();
                }

                [width_log, height_log] = pipeline.ui.logical_dimensions();
                let mut actions = Vec::new();
                if let Some(frame_ref) = ui_renderer.render_if_needed(
                    [width_log, height_log],
                    current_dpi,
                    |ctx| {
                        actions = pipeline.ui.draw(ctx, now_ms);
                    },
                ) {
                    overlay.as_platform_mut().present_rgba(
                        frame_ref.width_px,
                        frame_ref.height_px,
                        frame_ref.rgba_bytes,
                    )?;
                }

                for action in actions {
                    pipeline
                        .handle_ui_action(
                            action,
                            overlay.as_platform_mut(),
                            capture.as_mut(),
                            now_ms,
                        )
                        .await?;
                    ui_renderer.mark_dirty();
                }

                let desired_mode = if modifier_peek {
                    OverlayMode::TextInputActive
                } else {
                    pipeline.ui.desired_overlay_mode(ui_renderer.egui_context())
                };
                if desired_mode != last_overlay_mode {
                    last_overlay_mode = desired_mode;
                    let _ = overlay.as_platform_mut().set_input_focus(desired_mode);
                }

                if close_requested || pipeline.quit_requested {
                    break;
                }
            }
            maybe_hotkey = ctl_hotkeys.next_hotkey_action(), if ctl_hotkeys.has_active_hotkey_router() => {
                if let Some(hotkey) = maybe_hotkey {
                    let now_ms = current_epoch_ms() as u64;
                    pipeline
                        .handle_hotkey_action(
                            hotkey,
                            overlay.as_platform_mut(),
                            capture.as_mut(),
                            now_ms,
                        )
                        .await?;
                    ui_renderer.mark_dirty();
                }
            }
            _ = watch_interval.tick() => {
                if pipeline.watch_enabled && pipeline.active_source_mode() == SourceMode::SubtitleWatch {
                    let roi_norm = pipeline.active_roi_norm();
                    if let Ok(frame) = capture.grab_frame(roi_norm).await {
                        pipeline.sync_restore_token(capture.as_ref());
                        let now_ms = current_epoch_ms() as u64;
                        match pipeline.process_watch_frame(&frame, now_ms).await {
                            Ok(res) if res.emitted_snapshot.is_some() || res.drm_or_empty => {
                                ui_renderer.mark_dirty();
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::debug!(error = %err, "watch OCR frame failed");
                            }
                        }
                    }
                }
            }
        }
    }

    let _ = capture.stop().await;
    pipeline.shutdown(current_epoch_ms() as u64)?;
    Ok(())
}

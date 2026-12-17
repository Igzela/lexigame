use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use lexigame_nlp::WinRtTtsProvider;
use lexigame_nlp::{
    is_spd_say_available, normalize_tts_text, speak_live_via_spd_say, tts_cache_hash,
    CachedTranslatorProvider, CachedTtsProvider, LexiconStore, LlmTranslator,
    OfflineClauseAnalyzer, OpenAiTtsProvider, RollingDialogueContext, TranslationCache,
    TtsDiskCache,
};
#[cfg(not(target_os = "windows"))]
use lexigame_nlp::{EspeakNgTtsProvider, LinuxLocalTtsProvider, MockTtsProvider, PiperTtsProvider};
#[cfg(target_os = "windows")]
use lexigame_ocr::WinrtOcrEngine;
use lexigame_ocr::{
    tesseract_cli_available, CommitReason, DedupConfig, DedupDecision, HybridOcrEngine,
    OnnxModelConfig, OnnxPpOcrEngine, SubtitleStreamBuffer, SubtitleWatchEngine,
    TesseractCliEngine, VlmOcrEngine, WatchConfig, WatchState,
};
use lexigame_sla::{
    save_capture_crop_webp, strip_genitive_and_punct, DiagnosticResponse, DiagnosticScore,
    LearningSession, LoreTokenInput, OptimizationOutcome, RecurringWordNudge, ReviewTransition,
    SaveClozeCardRequest, SentenceLexicalUnit, SlaEngine,
};
use lexigame_types::{
    slice_char_span, AudioFormat, AudioSink, CaptureBackend, CaptureFrame, CaptureStatus,
    CardContext, CtlCommand, DockState, FsrsCard, GameplayHintMode, HotkeyAction, LexiGameError,
    LexiGameSentenceAnalysis, LookupRequest, LoreEntityType, MweMatch, NormalizedRect, OcrEngine,
    OcrSnapshot, PlatformCapabilities, PlatformOverlay, PromptType, Result, ReviewRating,
    ScreenRectPx, SelectionMode, SourceMode, StoragePaths, TranslationContext, TranslatorProvider,
    TtsProvider, TtsSynthesisRequest, UserProfile, WordClassification, WordDefinition,
    WordFamiliarityStatus, WordFrequencyInfo, WordLookupResult,
};
use lexigame_ui::{
    build_lookup_request, build_sentence_analysis_request, ClozeReviewItem, CompanionTab,
    LexiGameUi, SaveCardPayload, StreamUtterance, UiAction,
};
use parking_lot::RwLock;
use uuid::Uuid;

use crate::config::{AppArgs, AppConfig, LlmConfig, OnboardingNotice, ResolvedRuntimeEnv};

const MAX_CACHED_FRAMES: usize = 32;
const WEEKLY_OPTIMIZER_INTERVAL_MS: i64 = 7 * 86_400_000;

/// Options for initializing [`AppPipeline`].
pub struct PipelineOptions {
    pub args: AppArgs,
    pub caps: PlatformCapabilities,
    pub in_memory_db: bool,
    pub ocr_override: Option<Arc<dyn OcrEngine>>,
    pub tts_override: Option<Arc<dyn TtsProvider>>,
    pub audio_override: Option<Arc<dyn AudioSink>>,
    pub lexicon_override: Option<Arc<LexiconStore>>,
}

impl PipelineOptions {
    pub fn from_args(args: AppArgs, caps: PlatformCapabilities) -> Self {
        Self {
            args,
            caps,
            in_memory_db: false,
            ocr_override: None,
            tts_override: None,
            audio_override: None,
            lexicon_override: None,
        }
    }
}

/// Outcome of feeding a captured frame through the live Subtitle Watch stage.
#[derive(Debug, Clone)]
pub struct WatchProcessResult {
    pub watch_state: WatchState,
    pub committed_ocr: bool,
    pub commit_reason: Option<CommitReason>,
    pub drm_or_empty: bool,
    pub emitted_snapshot: Option<OcrSnapshot>,
    pub encounter_id: Option<i64>,
}

/// End-to-end runtime pipeline coordinating OS overlay/capture, OCR, NLP, SLA/FSRS, and `egui` UI.
pub struct AppPipeline {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub paths: StoragePaths,
    pub env: ResolvedRuntimeEnv,
    pub caps: PlatformCapabilities,
    pub lexicon: Option<Arc<LexiconStore>>,
    pub sla: SlaEngine,
    pub ocr_engine: Arc<dyn OcrEngine>,
    pub vlm_engine: Option<Arc<VlmOcrEngine>>,
    pub watch_engine: SubtitleWatchEngine,
    pub stream_buffer: SubtitleStreamBuffer,
    pub rolling_dialogue: RollingDialogueContext,
    pub translation_cache: Arc<TranslationCache>,
    pub offline_analyzer: Arc<OfflineClauseAnalyzer>,
    pub llm_translator: Option<Arc<CachedTranslatorProvider<LlmTranslator>>>,
    pub tts_provider: Arc<dyn TtsProvider>,
    pub tts_cache: TtsDiskCache,
    pub audio_sink: Arc<dyn AudioSink>,
    pub ui: LexiGameUi,
    pub session: LearningSession,
    pub watch_enabled: bool,
    pub quit_requested: bool,
    pub onboarding_notices: Vec<OnboardingNotice>,
    pub recent_nudges: Vec<RecurringWordNudge>,
    pub last_watch_frame: Option<CaptureFrame>,
    pub last_snip_frame: Option<CaptureFrame>,
    frame_artifacts: VecDeque<(String, CaptureFrame)>,
    snapshot_artifacts: HashMap<Uuid, String>,
    snapshot_encounters: HashMap<Uuid, i64>,
    status_summary: Arc<RwLock<String>>,
}

impl AppPipeline {
    /// Initializes all subsystems cleanly using Seam 5 storage, environment overrides,
    /// `AppConfig`, `LexiconStore`, `SlaEngine`, `HybridOcrEngine`, `CachedTtsProvider`,
    /// `TranslationCache`/`OfflineClauseAnalyzer`/`LlmTranslator`, and `LexiGameUi`.
    pub fn initialize(opts: PipelineOptions) -> Result<Self> {
        let env = ResolvedRuntimeEnv::resolve(&opts.args);
        let paths = env.storage_paths();
        if !opts.in_memory_db {
            std::fs::create_dir_all(&paths.root_dir)?;
            std::fs::create_dir_all(paths.models_dir())?;
        }

        let mut config = AppConfig::load_or_default(&env.config_path)?;
        if let Some(ref game_id) = opts.args.game_id {
            config.ensure_game_profile(game_id);
        }
        if opts.args.offline {
            config.llm.offline_mode_b = true;
        }
        config.normalize_all();

        let lexicon = match opts.lexicon_override {
            Some(lex) => Some(lex),
            None => {
                if env.lexicon_db_path.is_file() {
                    match LexiconStore::open(&env.lexicon_db_path) {
                        Ok(store) => Some(Arc::new(store)),
                        Err(err) => {
                            tracing::warn!(
                                path = %env.lexicon_db_path.display(),
                                error = %err,
                                "failed opening lexicon.db; continuing with fallback lexicon"
                            );
                            None
                        }
                    }
                } else {
                    tracing::warn!(
                        path = %env.lexicon_db_path.display(),
                        "lexicon.db not found; set LEXIGAME_LEXICON_DB or run scripts/build_lexicon.py"
                    );
                    None
                }
            }
        };

        let sla = if opts.in_memory_db {
            SlaEngine::open_in_memory()?
        } else {
            SlaEngine::open(paths.clone())?
        };

        let translation_cache = if opts.in_memory_db {
            Arc::new(TranslationCache::open_in_memory()?)
        } else {
            Arc::new(TranslationCache::open(
                paths.root_dir.join("translation_cache.db"),
            )?)
        };

        let offline_analyzer = match &lexicon {
            Some(lex) => Arc::new(OfflineClauseAnalyzer::new(Arc::clone(lex))),
            None => Arc::new(OfflineClauseAnalyzer::standalone()?),
        };

        let llm_translator = build_llm_translator(&config, &translation_cache);

        let vlm_engine = if config.vlm.enabled {
            VlmOcrEngine::new(config.vlm.to_vlm_config())
                .ok()
                .map(Arc::new)
        } else {
            None
        };

        let ocr_engine = match opts.ocr_override {
            Some(eng) => eng,
            None => build_default_ocr_engine(&env, vlm_engine.clone()),
        };

        let tts_cache = TtsDiskCache::new(paths.clone());
        let tts_provider = match opts.tts_override {
            Some(tts) => tts,
            None => build_default_tts_provider(&config, tts_cache.clone()),
        };

        let audio_sink: Arc<dyn AudioSink> = match opts.audio_override {
            Some(sink) => sink,
            None => match lexigame_os::create_audio_sink() {
                Ok(sink) => Arc::from(sink),
                Err(err) => {
                    tracing::warn!(error = %err, "native audio sink unavailable; using LinuxCliAudioSink");
                    Arc::new(lexigame_os::LinuxCliAudioSink::detect())
                }
            },
        };

        let now_ms = current_epoch_ms();
        let active_entry = config.active_game();
        let mut user_profile = sla.store.get_user_profile()?;
        user_profile.gameplay_hint_mode = active_entry.gameplay_hint_mode;

        let session = sla.store.start_learning_session(
            &active_entry.game_profile.game_id,
            Some(&active_entry.game_profile.game_title),
            Some(user_profile.theta_zipf),
            now_ms,
        )?;

        let watch_cfg = watch_config_for_entry(&active_entry);
        let watch_engine = SubtitleWatchEngine::new(watch_cfg);
        let stream_buffer = SubtitleStreamBuffer::new(50, DedupConfig::default());
        let rolling_dialogue = RollingDialogueContext::default();

        let mut ui = LexiGameUi::new(opts.caps.clone());
        ui.user_profile = user_profile;
        ui.game_profile = active_entry.game_profile.clone();
        ui.overlay_config = config.overlay.clone();
        ui.settings = config.to_ui_settings(&active_entry);
        if opts.args.diagnostic {
            ui.diagnostic.open_fresh();
        }

        let onboarding_notices = config.collect_onboarding_notices(&opts.caps);
        let status_summary = Arc::new(RwLock::new(format!(
            "running game={} watch=on due=0",
            config.active_game_id
        )));

        let mut pipeline = Self {
            config_path: env.config_path.clone(),
            config,
            paths,
            env,
            caps: opts.caps,
            lexicon,
            sla,
            ocr_engine,
            vlm_engine,
            watch_engine,
            stream_buffer,
            rolling_dialogue,
            translation_cache,
            offline_analyzer,
            llm_translator,
            tts_provider,
            tts_cache,
            audio_sink,
            ui,
            session,
            watch_enabled: true,
            quit_requested: false,
            onboarding_notices,
            recent_nudges: Vec::new(),
            last_watch_frame: None,
            last_snip_frame: None,
            frame_artifacts: VecDeque::with_capacity(MAX_CACHED_FRAMES),
            snapshot_artifacts: HashMap::new(),
            snapshot_encounters: HashMap::new(),
            status_summary,
        };

        let _ = pipeline.refresh_review_queue(now_ms as u64);
        pipeline.update_status_summary();

        if !opts.in_memory_db && !pipeline.config_path.exists() {
            let _ = pipeline.persist_config();
        }

        Ok(pipeline)
    }

    /// Shared status string callback handle suitable for `UdsCtlServer::set_status_provider` /
    /// `NamedPipeCtlServer::set_status_provider`.
    pub fn status_provider(&self) -> lexigame_os::ipc::StatusProvider {
        let shared = Arc::clone(&self.status_summary);
        Arc::new(move || shared.read().clone())
    }

    pub fn update_status_summary(&self) {
        let due = self.ui.review.queue.len();
        let watch_lbl = if self.watch_enabled { "on" } else { "off" };
        let summary = format!(
            "running game={} watch={} capture={:?} due={} theta={:.2}",
            self.config.active_game_id,
            watch_lbl,
            self.ui.capture_status,
            due,
            self.ui.user_profile.theta_zipf
        );
        *self.status_summary.write() = summary;
    }

    pub fn active_source_mode(&self) -> SourceMode {
        self.config.active_game().source_mode
    }

    pub fn active_roi_norm(&self) -> Option<NormalizedRect> {
        self.config.active_game().normalized_roi
    }

    pub fn active_font_profile(&self) -> lexigame_types::FontProfile {
        self.config.active_game().game_profile.font_profile
    }

    pub fn persist_config(&self) -> Result<()> {
        self.config.save_atomic(&self.config_path)
    }

    /// Syncs newly granted Wayland ScreenCast `restore_token` from `CaptureBackend` into `config.json`.
    pub fn sync_restore_token(&mut self, capture: &dyn CaptureBackend) {
        if let Some(tok) = capture.restore_token() {
            if self.config.onboarding.restore_token.as_deref() != Some(tok) {
                self.config.onboarding.restore_token = Some(tok.to_string());
                self.onboarding_notices = self.config.collect_onboarding_notices(&self.caps);
                let _ = self.persist_config();
            }
        }
    }

    /// Feeds one captured frame into the Mode A `SubtitleWatchEngine` -> OCR -> `TextDeduplicator` ->
    /// `lore_filter` + `i+1` classification -> `TokenFlow` UI & `encounter_events` pipeline.
    pub async fn process_watch_frame(
        &mut self,
        frame: &CaptureFrame,
        now_ms: u64,
    ) -> Result<WatchProcessResult> {
        self.last_watch_frame = Some(frame.clone());
        let roi_px = self.roi_px_for_frame(frame);
        let tick = self.watch_engine.process_frame(frame, roi_px)?;

        if tick.drm_or_empty {
            if frame.is_near_black() {
                self.ui.capture_status = CaptureStatus::DrmBlackFrame;
            }
            self.update_status_summary();
            return Ok(WatchProcessResult {
                watch_state: tick.state,
                committed_ocr: false,
                commit_reason: None,
                drm_or_empty: true,
                emitted_snapshot: None,
                encounter_id: None,
            });
        }

        self.ui.capture_status = CaptureStatus::Active;
        if !tick.should_run_ocr {
            return Ok(WatchProcessResult {
                watch_state: tick.state,
                committed_ocr: false,
                commit_reason: tick.commit_reason,
                drm_or_empty: false,
                emitted_snapshot: None,
                encounter_id: None,
            });
        }

        let font_profile = self.active_font_profile();
        let mut snapshot = match self.ocr_engine.recognize(frame, font_profile).await {
            Ok(s) => s,
            Err(LexiGameError::DrmProtected) => {
                self.ui.capture_status = CaptureStatus::DrmBlackFrame;
                self.update_status_summary();
                return Ok(WatchProcessResult {
                    watch_state: tick.state,
                    committed_ocr: false,
                    commit_reason: tick.commit_reason,
                    drm_or_empty: true,
                    emitted_snapshot: None,
                    encounter_id: None,
                });
            }
            Err(e) => return Err(e),
        };

        let artifact_id = snapshot
            .crop_artifact_id
            .clone()
            .unwrap_or_else(|| format!("watch-{}", snapshot.frame_id));
        snapshot.crop_artifact_id = Some(artifact_id.clone());
        self.cache_frame_artifact(&artifact_id, snapshot.snapshot_id, frame.clone());

        let decision = self.stream_buffer.push(snapshot);
        match decision {
            DedupDecision::SuppressDuplicate { .. } => Ok(WatchProcessResult {
                watch_state: tick.state,
                committed_ocr: true,
                commit_reason: tick.commit_reason,
                drm_or_empty: false,
                emitted_snapshot: None,
                encounter_id: None,
            }),
            DedupDecision::EmitNew(snap)
            | DedupDecision::PrefixMergeInPlace(snap)
            | DedupDecision::UpgradeConfidenceInPlace(snap) => {
                let (utterance, encounter_id) =
                    self.enrich_and_record_snapshot(&snap, now_ms, false)?;
                self.ui.push_utterance(utterance);
                self.update_status_summary();
                Ok(WatchProcessResult {
                    watch_state: tick.state,
                    committed_ocr: true,
                    commit_reason: tick.commit_reason,
                    drm_or_empty: false,
                    emitted_snapshot: Some(snap),
                    encounter_id: Some(encounter_id),
                })
            }
        }
    }

    /// Runs OCR directly on a Mode B frozen snip frame, converts BGRA8 -> RGBA8,
    /// records the encounter, and loads the frozen canvas + hitboxes into `LexiGameUi`.
    pub async fn process_snip_frame(
        &mut self,
        frame: CaptureFrame,
        now_ms: u64,
    ) -> Result<OcrSnapshot> {
        self.last_snip_frame = Some(frame.clone());
        let font_profile = self.active_font_profile();
        let mut snapshot = self.ocr_engine.recognize(&frame, font_profile).await?;
        let artifact_id = snapshot
            .crop_artifact_id
            .clone()
            .unwrap_or_else(|| format!("snip-{}", snapshot.frame_id));
        snapshot.crop_artifact_id = Some(artifact_id.clone());
        self.cache_frame_artifact(&artifact_id, snapshot.snapshot_id, frame.clone());

        let _ = self.enrich_and_record_snapshot(&snapshot, now_ms, true)?;
        let rgba = bgra8_to_rgba8(&frame.bgra_bytes);
        self.ui
            .set_snip_frame(rgba, frame.width, frame.height, Some(snapshot.clone()));
        self.update_status_summary();
        Ok(snapshot)
    }

    /// Handles a semantic `UiAction` emitted by `LexiGameUi`.
    pub async fn handle_ui_action(
        &mut self,
        action: UiAction,
        overlay: &mut dyn PlatformOverlay,
        capture: &mut dyn CaptureBackend,
        now_ms: u64,
    ) -> Result<()> {
        match action {
            UiAction::LookupWord(req) => {
                let _ = self.lookup_word(req, now_ms).await?;
            }
            UiAction::LookupSpan(req) => {
                self.lookup_span(req, now_ms).await?;
            }
            UiAction::RequestSentenceAnalysis(req) => {
                let _ = self.analyze_sentence(req, now_ms).await?;
            }
            UiAction::SaveCard(payload) => {
                let _ = self.save_card(payload, now_ms).await?;
            }
            UiAction::MarkKnown { lemma, surface } => {
                self.mark_known(&lemma, &surface, now_ms)?;
            }
            UiAction::IgnoreLore { surface, game_id } => {
                let _ = self.ignore_lore(&surface, &game_id, now_ms)?;
            }
            UiAction::PlayTts {
                text,
                cache_key: _,
                speech_rate,
            } => {
                self.play_tts(&text, speech_rate).await?;
            }
            UiAction::ReviewAnswer {
                card_id,
                context_id,
                rating,
                max_hint_tier_used,
                duration_ms,
            } => {
                let _ = self.submit_review_answer(
                    card_id,
                    context_id,
                    rating,
                    max_hint_tier_used,
                    duration_ms,
                    now_ms,
                )?;
            }
            UiAction::ToggleClickThrough(locked) => {
                self.config.overlay.click_through = locked;
                self.ui.overlay_config.click_through = locked;
                overlay.set_click_through(locked)?;
            }
            UiAction::SwitchMode(tab) => {
                self.ui.active_tab = tab;
                if tab == CompanionTab::Review {
                    let _ = self.refresh_review_queue(now_ms)?;
                }
            }
            UiAction::StartSnip {
                source_mode,
                roi_norm,
            } => {
                if let Err(err) = self
                    .run_capture_snip(source_mode, roi_norm, overlay, capture, now_ms)
                    .await
                {
                    tracing::warn!(error = %err, "Mode B screen snip failed");
                    self.ui.capture_status = capture.status();
                }
            }
            UiAction::StartDiagnostic => {
                self.ui.diagnostic.open_fresh();
            }
            UiAction::UpdateProfile(payload) => {
                let mut user_profile = payload.user_profile.clone();
                self.config
                    .apply_profile_update(&payload, &mut user_profile);
                self.sla.store.update_user_profile(&user_profile)?;
                self.ui.user_profile = user_profile;
                self.ui.game_profile = self.config.active_game().game_profile;
                self.llm_translator = build_llm_translator(&self.config, &self.translation_cache);
                self.watch_engine =
                    SubtitleWatchEngine::new(watch_config_for_entry(&self.config.active_game()));
                overlay.set_dock_state(
                    self.config.overlay.dock_state,
                    self.config.overlay.edge,
                    self.config.overlay.width_log,
                    self.config.overlay.height_log,
                )?;
                overlay.set_click_through(self.config.overlay.click_through)?;
                self.persist_config()?;
            }
            UiAction::TestConnection {
                endpoint,
                model,
                api_key,
            } => {
                self.test_llm_connection(endpoint, model, api_key).await;
            }
            UiAction::ChangeDockState(state) => {
                self.config.overlay.dock_state = state;
                self.ui.overlay_config.dock_state = state;
                overlay.set_dock_state(
                    state,
                    self.config.overlay.edge,
                    self.config.overlay.width_log,
                    self.config.overlay.height_log,
                )?;
            }
            UiAction::RequestVlmDeepRead {
                snapshot_id,
                crop_artifact_id,
            } => {
                if let Err(err) = self
                    .run_vlm_deep_read(snapshot_id, crop_artifact_id.as_deref(), now_ms)
                    .await
                {
                    tracing::warn!(error = %err, "VLM deep read failed");
                }
            }
        }
        self.update_status_summary();
        Ok(())
    }

    /// Dispatches a `CtlCommand` from `lexigame-ctl` IPC or OS global hotkeys.
    pub async fn handle_ctl_command(
        &mut self,
        cmd: CtlCommand,
        overlay: &mut dyn PlatformOverlay,
        capture: &mut dyn CaptureBackend,
        now_ms: u64,
    ) -> Result<()> {
        match cmd {
            CtlCommand::Ping | CtlCommand::Status => {
                self.update_status_summary();
            }
            CtlCommand::Review => {
                self.ui.overlay_config.dock_state = DockState::Expanded;
                self.config.overlay.dock_state = DockState::Expanded;
                self.ui.active_tab = CompanionTab::Review;
                overlay.set_dock_state(
                    DockState::Expanded,
                    self.config.overlay.edge,
                    self.config.overlay.width_log,
                    self.config.overlay.height_log,
                )?;
                let _ = self.refresh_review_queue(now_ms)?;
            }
            CtlCommand::Quit => {
                self.quit_requested = true;
            }
            _ => {
                if let Some(action) = cmd.as_hotkey_action() {
                    self.handle_hotkey_action(action, overlay, capture, now_ms)
                        .await?;
                }
            }
        }
        self.update_status_summary();
        Ok(())
    }

    /// Dispatches one of the 8 `HotkeyAction` chords cleanly.
    pub async fn handle_hotkey_action(
        &mut self,
        action: HotkeyAction,
        overlay: &mut dyn PlatformOverlay,
        capture: &mut dyn CaptureBackend,
        now_ms: u64,
    ) -> Result<()> {
        match action {
            HotkeyAction::Snip => {
                if let Err(err) = self
                    .run_capture_snip(SourceMode::ScreenSnip, None, overlay, capture, now_ms)
                    .await
                {
                    tracing::warn!(error = %err, "Hotkey Snip capture failed");
                    self.ui.capture_status = capture.status();
                }
            }
            HotkeyAction::CursorLookup => {
                let cursor_roi = NormalizedRect::new(0.25, 0.30, 0.45, 0.32);
                if let Err(err) = self
                    .run_capture_snip(
                        SourceMode::CursorSnip,
                        Some(cursor_roi),
                        overlay,
                        capture,
                        now_ms,
                    )
                    .await
                {
                    tracing::warn!(error = %err, "Hotkey CursorLookup capture failed");
                    self.ui.capture_status = capture.status();
                }
            }
            HotkeyAction::ToggleWatch => {
                self.watch_enabled = !self.watch_enabled;
                self.ui.capture_status = if self.watch_enabled {
                    CaptureStatus::Active
                } else {
                    CaptureStatus::Idle
                };
            }
            HotkeyAction::ToggleClickThrough => {
                let next = !self.ui.overlay_config.click_through;
                self.config.overlay.click_through = next;
                self.ui.overlay_config.click_through = next;
                overlay.set_click_through(next)?;
            }
            HotkeyAction::ToggleDock => {
                let next = match self.ui.overlay_config.dock_state {
                    DockState::Expanded => DockState::CollapsedPill,
                    DockState::MiniHud | DockState::CollapsedPill => DockState::Expanded,
                };
                self.config.overlay.dock_state = next;
                self.ui.overlay_config.dock_state = next;
                overlay.set_dock_state(
                    next,
                    self.config.overlay.edge,
                    self.config.overlay.width_log,
                    self.config.overlay.height_log,
                )?;
            }
            HotkeyAction::AnalyzeSentence => {
                let req = self.ui.drawer.active_request.clone().or_else(|| {
                    let utt = self.ui.utterances.back()?;
                    let sid = utt
                        .snapshot
                        .sentences
                        .first()
                        .map(|s| s.sentence_id)
                        .unwrap_or(0);
                    build_sentence_analysis_request(&utt.snapshot, sid, &self.config.active_game_id)
                });
                if let Some(req) = req {
                    self.ui.overlay_config.dock_state = DockState::Expanded;
                    let _ = self.analyze_sentence(req, now_ms).await?;
                }
            }
            HotkeyAction::SaveCard => {
                if let Some(payload) = self.build_hotkey_save_payload(now_ms).await {
                    let _ = self.save_card(payload, now_ms).await?;
                }
            }
            HotkeyAction::RevealHint => {
                if self.ui.active_tab == CompanionTab::Review {
                    self.ui.review.advance_hint();
                } else if self.ui.drawer.revealed_tier < 3 {
                    self.ui.drawer.revealed_tier += 1;
                }
            }
        }
        self.update_status_summary();
        Ok(())
    }

    /// Captures a Mode B frozen frame respecting self-exclusion / brief hide ordering
    /// on unmasked monitor ScreenCast surfaces, then processes OCR and populates `SnipCanvasState`.
    pub async fn run_capture_snip(
        &mut self,
        source_mode: SourceMode,
        roi_norm: Option<NormalizedRect>,
        overlay: &mut dyn PlatformOverlay,
        capture: &mut dyn CaptureBackend,
        now_ms: u64,
    ) -> Result<OcrSnapshot> {
        let needs_brief_hide = !self.caps.supports_self_exclusion
            || (self.caps.session_type == lexigame_types::SessionType::WaylandXdg
                && overlay.self_screen_rect_px().is_none());
        let prev_dock = self.ui.overlay_config.dock_state;

        if needs_brief_hide && prev_dock != DockState::CollapsedPill {
            let _ = overlay.set_dock_state(
                DockState::CollapsedPill,
                self.config.overlay.edge,
                self.config.overlay.width_log,
                self.config.overlay.height_log,
            );
        }

        if capture.status() == CaptureStatus::Idle {
            capture.start(source_mode, roi_norm).await?;
        }
        let grab_res = capture.grab_frame(roi_norm).await;
        self.sync_restore_token(capture);

        if needs_brief_hide && prev_dock != DockState::CollapsedPill {
            let _ = overlay.set_dock_state(
                DockState::Expanded,
                self.config.overlay.edge,
                self.config.overlay.width_log,
                self.config.overlay.height_log,
            );
        }

        let frame = grab_res?;
        self.process_snip_frame(frame, now_ms).await
    }

    /// `<30 ms` offline word lookup + guarded IRT `ClickedLookup` update + optional auto TTS.
    pub async fn lookup_word(
        &mut self,
        req: LookupRequest,
        now_ms: u64,
    ) -> Result<WordLookupResult> {
        let user_theta = self.ui.user_profile.theta_zipf;
        let lookup = self.perform_lookup(&req, user_theta)?;
        let encounter_id = self.snapshot_encounters.get(&req.snapshot_id).copied();

        let (item, _delta) = self.sla.record_word_lookup(
            Some(self.session.session_id),
            encounter_id,
            &req.game_profile_id,
            &lookup,
            req.clicked_char_span[0],
            req.clicked_char_span[1],
            req.mean_ocr_confidence,
            match self
                .config
                .games
                .get(&req.game_profile_id)
                .map(|g| g.gameplay_hint_mode)
                .unwrap_or(self.ui.user_profile.gameplay_hint_mode)
            {
                GameplayHintMode::FlowInstant => 2,
                GameplayHintMode::Scaffolded => 0,
            },
            now_ms as i64,
        )?;

        let in_deck_count = self.sla.store.list_fsrs_cards_for_item(item.item_id)?.len() as u32;
        self.ui.user_profile = self.sla.store.get_user_profile()?;
        self.ui
            .set_lookup_result(req, lookup.clone(), in_deck_count);

        if self.config.tts.enabled && self.config.tts.auto_play_on_lookup {
            if let Err(err) = self
                .play_tts(&lookup.surface, self.config.tts.speech_rate)
                .await
            {
                tracing::debug!(error = %err, "auto TTS skipped/unavailable");
            }
        }

        Ok(lookup)
    }

    /// Handles a cross-line or multi-word span drag (`TokenFlow`), providing immediate offline
    /// structural/MWE lookup and clause breakdown.
    pub async fn lookup_span(&mut self, req: LookupRequest, now_ms: u64) -> Result<()> {
        if req.selected_word_indices.len() <= 1 && req.selection_mode == SelectionMode::Word {
            let _ = self.lookup_word(req, now_ms).await?;
            return Ok(());
        }

        let user_theta = self.ui.user_profile.theta_zipf;
        if let Ok(lookup) = self.perform_lookup(&req, user_theta) {
            let in_deck_count = self
                .sla
                .store
                .find_lexical_item_by_lemma(&lookup.lemma)?
                .map(|item| {
                    self.sla
                        .store
                        .list_fsrs_cards_for_item(item.item_id)
                        .map(|c| c.len() as u32)
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            self.ui
                .set_lookup_result(req.clone(), lookup, in_deck_count);
        }

        let _ = self.analyze_sentence(req, now_ms).await?;
        Ok(())
    }

    /// Runs `"句式拆解"` using Mode A LLM (with `TranslationCache` + `realign_char_ranges`)
    /// or Mode B pure-Rust `OfflineClauseAnalyzer` fallback.
    pub async fn analyze_sentence(
        &mut self,
        req: LookupRequest,
        now_ms: u64,
    ) -> Result<LexiGameSentenceAnalysis> {
        let target_text = if req.selection_mode == SelectionMode::Phrase
            && !req.selected_text.trim().is_empty()
        {
            req.selected_text.as_str()
        } else if !req.enclosing_sentence.trim().is_empty() {
            req.enclosing_sentence.as_str()
        } else {
            req.selected_text.as_str()
        };

        let ctx = self.build_translation_context(target_text, now_ms);

        // Immediately compute offline Mode B analysis so UI always has responsive structure.
        let offline_analysis = self
            .offline_analyzer
            .analyze_sentence_sync(target_text, &ctx);

        let analysis = if !self.config.llm.offline_mode_b {
            if let Some(llm) = &self.llm_translator {
                match llm.analyze_sentence(target_text, &ctx).await {
                    Ok(mut a) => {
                        lexigame_nlp::realign_char_ranges(&mut a);
                        a
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Mode A LLM analysis failed; using Mode B OfflineClauseAnalyzer");
                        offline_analysis
                    }
                }
            } else {
                offline_analysis
            }
        } else {
            // Cache Mode B analysis cleanly through TranslationCache too.
            let cache_key = lexigame_nlp::compute_translation_cache_key(
                target_text,
                &ctx,
                self.offline_analyzer.provider_id(),
            );
            if let Some(hit) = self.translation_cache.get(&cache_key)? {
                hit
            } else {
                let mut a = offline_analysis;
                lexigame_nlp::realign_char_ranges(&mut a);
                self.translation_cache.put(
                    &cache_key,
                    target_text,
                    self.offline_analyzer.provider_id(),
                    &a,
                    now_ms as i64,
                )?;
                a
            }
        };

        self.ui.set_sentence_analysis(analysis.clone());
        Ok(analysis)
    }

    /// 1-click Save FSRS Card with WebP game screenshot crop (`target_bbox_rel_json`),
    /// cached TTS clip, and `fsrs_cards` / `card_contexts` persistence.
    pub async fn save_card(
        &mut self,
        payload: SaveCardPayload,
        now_ms: u64,
    ) -> Result<(FsrsCard, CardContext)> {
        let user_theta = self.ui.user_profile.theta_zipf;
        let active_lookup = self.ui.drawer.active_lookup.clone().filter(|l| {
            l.lemma.eq_ignore_ascii_case(&payload.lemma)
                || l.surface.eq_ignore_ascii_case(&payload.surface)
        });

        let mut lookup = match active_lookup {
            Some(l) => l,
            None => {
                let (c_start, c_end) = find_target_char_span(&payload.sentence, &payload.surface);
                let dummy_req = LookupRequest {
                    snapshot_id: Uuid::nil(),
                    selection_mode: SelectionMode::Word,
                    enclosing_sentence: payload.sentence.clone(),
                    selected_text: payload.surface.clone(),
                    clicked_char_span: [c_start, c_end],
                    selected_word_indices: Vec::new(),
                    mean_ocr_confidence: 0.95,
                    crop_artifact_id: payload.crop_artifact_id.clone(),
                    line_bbox_norm: payload.target_bbox_norm,
                    game_profile_id: payload.game_id.clone(),
                    trigger_vlm_refine: false,
                };
                self.perform_lookup(&dummy_req, user_theta)?
            }
        };

        if lookup.definitions.is_empty() && !payload.context_sense_zh.is_empty() {
            lookup.definitions.push(WordDefinition {
                pos: lookup.contextual_pos.clone(),
                zh: payload.context_sense_zh.clone(),
                en: payload.hint_tier1_cue.clone().unwrap_or_default(),
            });
        }

        let (target_char_start, target_char_end) = self
            .ui
            .drawer
            .active_request
            .as_ref()
            .filter(|r| {
                r.enclosing_sentence == payload.sentence
                    && r.clicked_char_span[0] < r.clicked_char_span[1]
                    && r.clicked_char_span[1] <= payload.sentence.chars().count()
            })
            .map(|r| (r.clicked_char_span[0], r.clicked_char_span[1]))
            .unwrap_or_else(|| find_target_char_span(&payload.sentence, &payload.surface));

        let encounter_id = self
            .ui
            .drawer
            .active_request
            .as_ref()
            .and_then(|r| self.snapshot_encounters.get(&r.snapshot_id).copied());

        // Capture WebP crop & relative target bbox if a backing frame is cached.
        let (screenshot_crop_path, target_bbox_rel_json) = if let Some(frame) =
            self.resolve_frame_for_payload(&payload)
        {
            let crop_norm = self.resolve_crop_norm_for_save(&frame, payload.target_bbox_norm);
            let saved =
                save_capture_crop_webp(&self.paths, &frame, crop_norm, payload.target_bbox_norm)?;
            (Some(saved.relative_path), saved.target_bbox_rel_json)
        } else {
            (
                None,
                payload
                    .target_bbox_norm
                    .as_ref()
                    .and_then(|b| serde_json::to_string(b).ok()),
            )
        };

        // Synthesize/cache TTS audio clip when enabled.
        let (tts_audio_path, tts_voice_key) = if self.config.tts.enabled {
            let synth_text = if payload.sentence.trim().is_empty() {
                payload.surface.as_str()
            } else {
                payload.sentence.as_str()
            };
            let req = TtsSynthesisRequest {
                text: synth_text.to_string(),
                voice_key: self.tts_provider.voice_key().to_string(),
                speech_rate: self.config.tts.speech_rate,
            };
            match self.tts_provider.synthesize(&req).await {
                Ok(clip) => {
                    let hash = tts_cache_hash(synth_text, self.config.tts.speech_rate);
                    let ext = match clip.format {
                        AudioFormat::Wav => "wav",
                        AudioFormat::Opus => "opus",
                    };
                    let rel = StoragePaths::relative_audio_path(
                        self.tts_provider.voice_key(),
                        &hash,
                        ext,
                    );
                    (
                        Some(rel.to_string_lossy().replace('\\', "/")),
                        Some(self.tts_provider.voice_key().to_string()),
                    )
                }
                Err(err) => {
                    tracing::debug!(error = %err, "TTS clip synthesis skipped during SaveCard");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };

        let item_type = if lookup.classification.is_gaming_slang {
            lexigame_types::ItemType::GamingSlang
        } else if payload.surface.contains(' ') {
            lexigame_types::ItemType::Collocation
        } else {
            lexigame_types::ItemType::Word
        };
        let prompt_type = if item_type == lexigame_types::ItemType::Collocation {
            PromptType::ChunkRecall
        } else {
            PromptType::Cloze
        };

        let analysis_ref = payload
            .analysis
            .as_ref()
            .or(self.ui.drawer.active_analysis.as_ref());

        let (card, ctx) = self.sla.save_cloze_card(&SaveClozeCardRequest {
            game_id: &payload.game_id,
            encounter_id,
            lookup: &lookup,
            item_type,
            sense_id: "default",
            prompt_type,
            sentence_text: &payload.sentence,
            target_char_start,
            target_char_end,
            sentence_analysis: analysis_ref,
            screenshot_crop_path,
            target_bbox_rel_json,
            tts_audio_path,
            tts_voice_key,
            is_primary: true,
            now_ms: now_ms as i64,
        })?;

        self.ui.drawer.save_toast = Some(format!(
            "Saved '{}' to FSRS (Due in {}d)",
            lookup.lemma, card.scheduled_days
        ));
        let _ = self.refresh_review_queue(now_ms)?;
        Ok((card, ctx))
    }

    /// Stage 4 one-click `"Ignore Name / Lore (L)"` with retroactive IRT delta undo.
    pub fn ignore_lore(&mut self, surface: &str, game_id: &str, now_ms: u64) -> Result<bool> {
        let reverted =
            self.sla
                .ignore_lore(game_id, surface, LoreEntityType::Unknown, now_ms as i64)?;
        self.ui.user_profile = self.sla.store.get_user_profile()?;

        let (clean, _) = strip_genitive_and_punct(surface);
        let norm = clean.to_lowercase();
        for utt in &mut self.ui.utterances {
            for w in &utt.snapshot.words {
                let (w_clean, _) = strip_genitive_and_punct(&w.raw_text);
                if w_clean.to_lowercase() == norm
                    && !utt.lore_word_indices.contains(&w.reading_index)
                {
                    utt.lore_word_indices.push(w.reading_index);
                    utt.target_word_indices
                        .retain(|idx| *idx != w.reading_index);
                }
            }
        }
        Ok(reverted)
    }

    /// Marks an item as known (`user_known_override = 1`) and updates IRT `theta_zipf`.
    pub fn mark_known(&mut self, lemma: &str, surface: &str, now_ms: u64) -> Result<()> {
        let item = match self.sla.store.find_lexical_item_by_lemma(lemma)? {
            Some(existing) => existing,
            None => {
                let lookup_res = self
                    .lexicon
                    .as_ref()
                    .and_then(|lex| lex.lookup_word(surface).ok());
                let zipf = lookup_res
                    .as_ref()
                    .and_then(|r| r.frequency.subtlex_zipf)
                    .or(Some(self.ui.user_profile.theta_zipf));
                let pos = lookup_res
                    .as_ref()
                    .map(|r| r.contextual_pos.clone())
                    .unwrap_or_default();
                self.sla
                    .store
                    .upsert_lexical_item(&lexigame_sla::NewLexicalItem {
                        lemma: lemma.to_string(),
                        surface_display: surface.to_string(),
                        item_type: lexigame_types::ItemType::Word,
                        pos,
                        ipa: lookup_res.and_then(|r| r.ipa_us),
                        zipf_score: zipf,
                        bnc_coca_band: None,
                        cefr_level: None,
                        is_oxford_3k: false,
                        is_oxford_5k: false,
                        dict_payload_json: None,
                        now_ms: now_ms as i64,
                    })?
            }
        };

        let (encounter_id, char_start, char_end) = self
            .ui
            .drawer
            .active_request
            .as_ref()
            .map(|req| {
                (
                    self.snapshot_encounters.get(&req.snapshot_id).copied(),
                    req.clicked_char_span[0],
                    req.clicked_char_span[1],
                )
            })
            .unwrap_or((None, 0, surface.chars().count()));

        let _ = self.sla.mark_word_known(
            encounter_id,
            item.item_id,
            surface,
            char_start,
            char_end,
            now_ms as i64,
        )?;
        self.ui.user_profile = self.sla.store.get_user_profile()?;
        Ok(())
    }

    /// Synthesizes (or loads cached) TTS audio and plays it via `AudioSink`.
    pub async fn play_tts(&self, text: &str, speech_rate: f32) -> Result<()> {
        let norm = normalize_tts_text(text);
        if norm.is_empty() {
            return Ok(());
        }
        let req = TtsSynthesisRequest {
            text: norm.clone(),
            voice_key: self.tts_provider.voice_key().to_string(),
            speech_rate,
        };
        match self.tts_provider.synthesize(&req).await {
            Ok(clip) => {
                if clip.format == AudioFormat::Wav {
                    self.audio_sink
                        .play_pcm_wav(&clip.bytes, self.config.tts.volume)
                        .await
                } else {
                    let path = self.tts_cache.clip_path(
                        self.tts_provider.voice_key(),
                        &norm,
                        speech_rate,
                        clip.format,
                    );
                    self.audio_sink
                        .play_file(&path, self.config.tts.volume, speech_rate)
                        .await
                }
            }
            Err(err) => {
                if !cfg!(target_os = "windows") && is_spd_say_available() {
                    return speak_live_via_spd_say(&norm, speech_rate).await;
                }
                Err(err)
            }
        }
    }

    /// Submits a Post-Session Cloze review rating with Hint-Capped FSRS Grading Guard,
    /// refreshes IRT profile, and checks weekly FSRS parameter optimization (`>= 200` logs).
    pub fn submit_review_answer(
        &mut self,
        card_id: i64,
        context_id: i64,
        rating: ReviewRating,
        max_hint_tier_used: u8,
        duration_ms: u32,
        now_ms: u64,
    ) -> Result<ReviewTransition> {
        let transition = self.sla.submit_review(
            card_id,
            (context_id > 0).then_some(context_id),
            rating,
            max_hint_tier_used,
            Some(duration_ms),
            now_ms as i64,
            true,
        )?;
        self.ui.user_profile = self.sla.store.get_user_profile()?;
        let _ = self.maybe_run_weekly_fsrs_optimizer(now_ms as i64)?;
        Ok(transition)
    }

    /// Reloads due FSRS cards and Dual-Coding WebP crops into `LexiGameUi::review.queue`.
    pub fn refresh_review_queue(&mut self, now_ms: u64) -> Result<usize> {
        let cap = (self.ui.user_profile.daily_review_cap as usize).max(1);
        let due_cards = self.sla.store.list_due_fsrs_cards(now_ms as i64, cap)?;
        let scheduler = self.sla.scheduler()?;
        let mut items = Vec::with_capacity(due_cards.len());

        for card in due_cards {
            let Some(ctx) = self.sla.store.select_context_for_review(card.card_id)? else {
                continue;
            };
            let Some(item) = self.sla.store.get_lexical_item(card.item_id)? else {
                continue;
            };

            let target_surface = lexigame_sla::extract_cloze_target(&ctx.cloze_masked_text)
                .unwrap_or(&item.surface_display)
                .to_string();

            let target_bbox_rel = ctx
                .target_bbox_rel_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<NormalizedRect>(j).ok());

            let screenshot_rgba = ctx.screenshot_crop_path.as_deref().and_then(|rel_path| {
                lexigame_sla::load_webp_crop(&self.paths, rel_path)
                    .ok()
                    .map(|img| {
                        let (w, h) = img.dimensions();
                        (w, h, img.into_raw())
                    })
            });

            let clause_breakdown = ctx
                .clause_breakdown_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<LexiGameSentenceAnalysis>(j).ok());

            let outcomes = scheduler.preview_outcomes(&card, now_ms as i64)?;
            let next_intervals_preview = [
                format_interval(&outcomes.again, now_ms as i64),
                format_interval(&outcomes.hard, now_ms as i64),
                format_interval(&outcomes.good, now_ms as i64),
                format_interval(&outcomes.easy, now_ms as i64),
            ];

            items.push(ClozeReviewItem {
                card_id: card.card_id,
                context_id: ctx.context_id,
                game_id: ctx.game_id,
                target_lemma: item.lemma,
                target_surface,
                sentence_text: ctx.sentence_text,
                cloze_masked_text: ctx.cloze_masked_text,
                hint_tier0_struct: ctx.hint_tier0_struct,
                hint_tier1_cue: ctx.hint_tier1_cue,
                context_sense_zh: ctx.context_sense_zh,
                literal_gloss_zh: ctx.literal_gloss_zh,
                ipa: item.ipa,
                register_tag: ctx.register_tag,
                pragmatic_note: ctx.pragmatic_note,
                target_bbox_rel,
                screenshot_rgba,
                tts_audio_path: ctx.tts_audio_path,
                clause_breakdown,
                state: card.state,
                reps: card.reps,
                next_intervals_preview,
            });
        }

        let count = items.len();
        self.ui.set_review_queue(items, now_ms);
        self.update_status_summary();
        Ok(count)
    }

    /// Applies the 24-item (+2 foil) IRT Diagnostic probe directly to `SlaEngine` and `LexiGameUi`.
    pub fn run_diagnostic_probe(
        &mut self,
        responses: &[DiagnosticResponse],
        now_ms: u64,
    ) -> Result<(DiagnosticScore, UserProfile)> {
        let (score, profile) = self.sla.apply_diagnostic_probe(responses, now_ms as i64)?;
        self.ui.user_profile = profile.clone();
        self.config.onboarding.completed = true;
        self.update_status_summary();
        Ok((score, profile))
    }

    /// Triggers FSRS-5/6 weekly parameter optimization once `>= 200` authentic logs accumulate
    /// and at least 7 days have elapsed since the previous optimization run.
    pub fn maybe_run_weekly_fsrs_optimizer(&mut self, now_ms: i64) -> Result<OptimizationOutcome> {
        if let Some(last) = self.config.last_fsrs_optimize_ms {
            if now_ms.saturating_sub(last) < WEEKLY_OPTIMIZER_INTERVAL_MS {
                let count = self.sla.store.count_review_logs()?;
                return Ok(OptimizationOutcome::InsufficientData {
                    current_logs: count,
                    required_logs: lexigame_sla::DEFAULT_OPTIMIZER_MIN_LOGS,
                });
            }
        }
        let outcome = self.sla.optimize_parameters(now_ms)?;
        if let OptimizationOutcome::Optimized { .. } = &outcome {
            self.config.last_fsrs_optimize_ms = Some(now_ms);
            self.ui.user_profile = self.sla.store.get_user_profile()?;
            let _ = self.persist_config();
        }
        Ok(outcome)
    }

    pub async fn test_llm_connection(&mut self, endpoint: String, model: String, api_key: String) {
        let kind = LlmConfig::infer_provider_from_url(&endpoint);
        let cfg = lexigame_nlp::LlmTranslatorConfig {
            kind,
            endpoint,
            model,
            api_key,
            timeout_secs: 10,
            use_gbnf: false,
        };
        match LlmTranslator::new(cfg) {
            Ok(translator) => {
                let ctx = self.build_translation_context("Hold fast.", current_epoch_ms() as u64);
                match translator.analyze_sentence("Hold fast.", &ctx).await {
                    Ok(_) => {
                        self.ui.settings.llm.status_message =
                            Some("Connected OK (JSON schema verified)".to_string());
                    }
                    Err(err) => {
                        self.ui.settings.llm.status_message = Some(format!("Error: {err}"));
                    }
                }
            }
            Err(err) => {
                self.ui.settings.llm.status_message = Some(format!("Invalid config: {err}"));
            }
        }
    }

    /// Cleanly closes the active learning session and saves `config.json`.
    pub fn shutdown(&mut self, now_ms: u64) -> Result<()> {
        let _ = self.sla.store.end_learning_session(
            self.session.session_id,
            now_ms as i64,
            Some(self.ui.user_profile.theta_zipf),
        )?;
        self.persist_config()?;
        Ok(())
    }

    fn perform_lookup(&self, req: &LookupRequest, user_theta: f32) -> Result<WordLookupResult> {
        if let Some(lex) = &self.lexicon {
            return lex.lookup_request(req, user_theta);
        }

        // Minimal deterministic fallback when lexicon.db is absent on disk.
        let clean_surface = req.selected_text.trim();
        let lemma = clean_surface.to_lowercase();
        Ok(WordLookupResult {
            latency_ms: 0.2,
            surface: clean_surface.to_string(),
            lemma,
            contextual_pos: "NOUN".to_string(),
            morph_tag: "NN".to_string(),
            morph_note: Some("Offline lexicon.db not loaded (fallback cue)".to_string()),
            ipa_us: None,
            ipa_uk: None,
            lemma_ipa_us: None,
            definitions: vec![WordDefinition {
                pos: "lex".to_string(),
                zh: "（离线词库未加载）".to_string(),
                en: format!("in-game term '{clean_surface}'"),
            }],
            frequency: WordFrequencyInfo::default(),
            classification: WordClassification {
                is_proper_noun: false,
                is_proper_noun_candidate: false,
                is_gaming_slang: false,
                lore_score: 0.0,
                i_plus_1_status: WordFamiliarityStatus::TargetIPlus1,
            },
            overlapping_mwes: Vec::new(),
            register_tag: self.config.active_game().game_profile.register_hint,
            tts_cache_key: tts_cache_hash(clean_surface, 1.0),
        })
    }

    fn enrich_and_record_snapshot(
        &mut self,
        snap: &OcrSnapshot,
        now_ms: u64,
        is_snip: bool,
    ) -> Result<(StreamUtterance, i64)> {
        let game_id = self.config.active_game_id.clone();
        let profile = self.sla.store.get_user_profile()?;
        let scheduler = self.sla.scheduler()?;

        let mut all_units: Vec<SentenceLexicalUnit> = Vec::new();
        let mut unit_word_indices: Vec<usize> = Vec::new();
        let mut lore_word_indices: Vec<usize> = Vec::new();
        let mut joined_sentence = String::new();
        let mut sentence_char_base = 0usize;

        for sent in &snap.sentences {
            if !joined_sentence.is_empty() {
                joined_sentence.push(' ');
                sentence_char_base = joined_sentence.chars().count();
            }
            joined_sentence.push_str(&sent.text);

            let sent_words: Vec<&lexigame_types::OcrWord> = snap
                .words
                .iter()
                .filter(|w| w.sentence_id == sent.sentence_id)
                .collect();

            let mut lore_inputs: Vec<LoreTokenInput> = Vec::with_capacity(sent_words.len());
            let mut word_meta: Vec<(bool, Option<f32>, bool, bool)> =
                Vec::with_capacity(sent_words.len());

            for w in &sent_words {
                let (clean, _) = strip_genitive_and_punct(&w.clean_text);
                let mut is_known = None;
                let mut zipf = None;
                let mut lemma_hint = None;
                let mut is_slang = false;
                let mut is_ox3k = false;

                if let Some(lex) = &self.lexicon {
                    let known = lex.known_word_check(&clean);
                    is_known = Some(known);
                    zipf = lex.subtlex_zipf(&clean);
                    if let Ok(res) = lex.lookup_in_sentence(
                        &sent.text,
                        [w.char_start, w.char_end],
                        profile.theta_zipf,
                        Some(&game_id),
                    ) {
                        lemma_hint = Some(res.lemma);
                        is_slang = res.classification.is_gaming_slang;
                        is_ox3k = res.frequency.oxford_core;
                        if zipf.is_none() {
                            zipf = res.frequency.subtlex_zipf;
                        }
                    }
                }

                lore_inputs.push(LoreTokenInput {
                    raw_text: w.raw_text.clone(),
                    char_start: w.char_start,
                    char_end: w.char_end,
                    ocr_confidence: w.confidence,
                    is_in_standard_lexicon: is_known,
                    zipf_score: zipf,
                    lemma_hint,
                    is_gaming_slang: is_slang,
                });
                word_meta.push((is_known.unwrap_or(false), zipf, is_slang, is_ox3k));
            }

            let decisions = self.sla.lore_filter.evaluate_tokens(
                &self.sla.store,
                &game_id,
                &lore_inputs,
                now_ms as i64,
            )?;

            for (w_idx, w) in sent_words.iter().enumerate() {
                let dec = decisions
                    .iter()
                    .find(|d| d.char_start == w.char_start && d.char_end == w.char_end);
                let Some(dec) = dec else { continue };

                let (_is_known, zipf, _is_slang, is_ox3k) = word_meta[w_idx];
                if dec.is_lore {
                    lore_word_indices.push(w.reading_index);
                }

                let existing_item = self.sla.store.find_lexical_item_by_lemma(&dec.lemma)?;
                let (user_known_override, seen_count, fsrs_card) = if let Some(item) = existing_item
                {
                    let cards = self.sla.store.list_fsrs_cards_for_item(item.item_id)?;
                    (
                        item.user_known_override,
                        item.seen_count,
                        cards.into_iter().next(),
                    )
                } else {
                    (false, 0, None)
                };

                all_units.push(SentenceLexicalUnit {
                    canonical_key: dec.lemma.clone(),
                    surface: dec.clean_surface.clone(),
                    char_start: sentence_char_base + w.char_start,
                    char_end: sentence_char_base + w.char_end,
                    is_lore: dec.is_lore,
                    is_ocr_artifact: dec.is_ocr_artifact_suspect,
                    zipf_score: zipf,
                    is_oxford_3k: is_ox3k,
                    is_oxford_5k: false,
                    user_known_override,
                    fsrs_card,
                    seen_count,
                });
                unit_word_indices.push(w.reading_index);
            }
        }

        if joined_sentence.trim().is_empty() {
            joined_sentence = snap
                .words
                .iter()
                .map(|w| w.raw_text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
        }

        if !snap.is_stream_update && !is_snip {
            self.rolling_dialogue
                .push_line(snap.timestamp_ms, &joined_sentence);
        }

        let dwell_ms = if is_snip {
            0
        } else {
            self.watch_engine.config().debounce_ms
        };

        let (encounter_id, classification) = self.sla.record_passive_encounter(
            Some(self.session.session_id),
            &game_id,
            snap.source_mode,
            &joined_sentence,
            &all_units,
            dwell_ms,
            false,
            false,
            snap.mean_confidence,
            now_ms as i64,
        )?;
        self.snapshot_encounters
            .insert(snap.snapshot_id, encounter_id);

        // Map highlighted targets (max 2) and due FSRS cards back to reading_index.
        let mut target_word_indices = Vec::new();
        for target in &classification.highlighted_targets {
            for (u_idx, unit) in all_units.iter().enumerate() {
                if unit.char_start == target.char_start
                    && unit
                        .canonical_key
                        .eq_ignore_ascii_case(&target.canonical_key)
                {
                    let ridx = unit_word_indices[u_idx];
                    if !target_word_indices.contains(&ridx) {
                        target_word_indices.push(ridx);
                    }
                }
            }
        }

        let due_set: HashSet<String> = classification
            .due_card_keys
            .iter()
            .map(|k| k.to_lowercase())
            .collect();
        let mut due_word_indices = Vec::new();
        for (u_idx, unit) in all_units.iter().enumerate() {
            if due_set.contains(&unit.canonical_key.to_lowercase()) {
                let ridx = unit_word_indices[u_idx];
                if !due_word_indices.contains(&ridx) {
                    due_word_indices.push(ridx);
                }
            }
        }

        let mwe_spans: Vec<MweMatch> = self
            .lexicon
            .as_ref()
            .map(|lex| lex.find_mwes(&joined_sentence))
            .unwrap_or_default();

        // Check N >= 3 recurring unsaved encounters for subtle recurring nudges.
        if let Ok(nudges) = self.sla.store.detect_recurring_nudges(3) {
            self.recent_nudges = nudges;
        }

        // Verify scheduler stays valid; refresh UI profile in case passive dwell updated IRT.
        let _ = scheduler;
        if let Ok(updated_profile) = self.sla.store.get_user_profile() {
            self.ui.user_profile = updated_profile;
        }

        let utterance = StreamUtterance {
            snapshot: snap.clone(),
            i_plus_1_status: classification.status,
            sentence_coverage: classification.coverage,
            target_word_indices,
            due_word_indices,
            lore_word_indices,
            mwe_spans,
        };

        Ok((utterance, encounter_id))
    }

    async fn run_vlm_deep_read(
        &mut self,
        snapshot_id: Uuid,
        crop_artifact_id: Option<&str>,
        now_ms: u64,
    ) -> Result<()> {
        let vlm = self.vlm_engine.clone().ok_or_else(|| {
            LexiGameError::Config("Tier 3 VLM OCR fallback is disabled in config.json".to_string())
        })?;
        let frame = self
            .find_cached_frame(Some(snapshot_id), crop_artifact_id)
            .ok_or_else(|| {
                LexiGameError::Ocr("cached frame not available for VLM deep read".to_string())
            })?;
        let mut snap = vlm.recognize(&frame, self.active_font_profile()).await?;
        let artifact_id = crop_artifact_id
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("vlm-{}", snap.frame_id));
        snap.crop_artifact_id = Some(artifact_id.clone());
        self.cache_frame_artifact(&artifact_id, snap.snapshot_id, frame.clone());
        let rgba = bgra8_to_rgba8(&frame.bgra_bytes);
        self.ui
            .set_snip_frame(rgba, frame.width, frame.height, Some(snap.clone()));
        let _ = self.enrich_and_record_snapshot(&snap, now_ms, true)?;
        Ok(())
    }

    fn build_translation_context(&mut self, sentence: &str, now_ms: u64) -> TranslationContext {
        let game_profile = self.config.active_game().game_profile;
        let preceding_lines = self.rolling_dialogue.preceding_lines(now_ms);
        let mut known_gaming_terms = Vec::new();
        let mut proper_nouns_do_not_translate = Vec::new();
        let mut target_i_plus_1_words = Vec::new();

        if let Some(lex) = &self.lexicon {
            for mwe in lex.find_mwes(sentence) {
                if mwe.category == lexigame_types::MweCategory::GamingSlang {
                    known_gaming_terms.push(mwe.phrase_lower);
                }
            }
        }

        if let Ok(decisions) = self.sla.lore_filter.evaluate_sentence_text(
            &self.sla.store,
            &game_profile.game_id,
            sentence,
            0.95,
            now_ms as i64,
        ) {
            for d in decisions {
                if d.is_lore {
                    proper_nouns_do_not_translate.push(d.clean_surface);
                } else if !d.is_ocr_artifact_suspect && target_i_plus_1_words.len() < 4 {
                    target_i_plus_1_words.push(d.lemma);
                }
            }
        }

        TranslationContext {
            game_profile,
            preceding_lines,
            known_gaming_terms,
            proper_nouns_do_not_translate,
            target_i_plus_1_words,
            user_cefr_band: self.ui.user_profile.cefr_estimate.clone(),
        }
    }

    async fn build_hotkey_save_payload(&mut self, now_ms: u64) -> Option<SaveCardPayload> {
        if let Some(lookup) = self.ui.drawer.active_lookup.clone() {
            let req = self.ui.drawer.active_request.clone();
            let sentence = req
                .as_ref()
                .map(|r| r.enclosing_sentence.clone())
                .unwrap_or_else(|| lookup.surface.clone());
            let primary = lookup.definitions.first();
            return Some(SaveCardPayload {
                lemma: lookup.lemma.clone(),
                surface: lookup.surface.clone(),
                sentence,
                context_sense_zh: primary.map(|d| d.zh.clone()).unwrap_or_default(),
                literal_gloss_zh: None,
                hint_tier0_struct: Some(format!(
                    "{} · {}",
                    lookup.contextual_pos,
                    lookup.morph_note.as_deref().unwrap_or(&lookup.morph_tag)
                )),
                hint_tier1_cue: primary.map(|d| d.en.clone()),
                ipa: lookup.ipa_us.clone().or(lookup.ipa_uk.clone()),
                register_tag: Some(lookup.register_tag),
                pragmatic_note: None,
                crop_artifact_id: req.as_ref().and_then(|r| r.crop_artifact_id.clone()),
                target_bbox_norm: req.as_ref().and_then(|r| r.line_bbox_norm),
                analysis: self.ui.drawer.active_analysis.clone(),
                game_id: self.config.active_game_id.clone(),
            });
        }

        // If no drawer lookup is open yet, look up the first i+1 target word in the latest stream line.
        let utt = self.ui.utterances.back()?.clone();
        let target_idx = utt
            .target_word_indices
            .first()
            .copied()
            .or_else(|| utt.snapshot.words.first().map(|w| w.reading_index))?;
        let req = build_lookup_request(&utt.snapshot, &[target_idx], &self.config.active_game_id)?;
        let lookup = self.lookup_word(req.clone(), now_ms).await.ok()?;
        let primary = lookup.definitions.first();
        Some(SaveCardPayload {
            lemma: lookup.lemma,
            surface: lookup.surface,
            sentence: req.enclosing_sentence,
            context_sense_zh: primary.map(|d| d.zh.clone()).unwrap_or_default(),
            literal_gloss_zh: None,
            hint_tier0_struct: Some(lookup.contextual_pos),
            hint_tier1_cue: primary.map(|d| d.en.clone()),
            ipa: lookup.ipa_us.or(lookup.ipa_uk),
            register_tag: Some(lookup.register_tag),
            pragmatic_note: None,
            crop_artifact_id: req.crop_artifact_id,
            target_bbox_norm: req.line_bbox_norm,
            analysis: None,
            game_id: self.config.active_game_id.clone(),
        })
    }

    fn roi_px_for_frame(&self, frame: &CaptureFrame) -> Option<ScreenRectPx> {
        let roi_norm = self.active_roi_norm()?;
        // If the backend already cropped the frame to a smaller sub-region matching screen_rect_px,
        // inspect the full delivered frame rather than applying the full-frame ROI twice.
        if frame.screen_rect_px.x != 0 || frame.screen_rect_px.y != 0 {
            return None;
        }
        Some(roi_norm.to_physical(frame.width, frame.height))
    }

    fn resolve_frame_for_payload(&self, payload: &SaveCardPayload) -> Option<CaptureFrame> {
        self.find_cached_frame(None, payload.crop_artifact_id.as_deref())
            .or_else(|| self.last_snip_frame.clone())
            .or_else(|| self.last_watch_frame.clone())
    }

    fn resolve_crop_norm_for_save(
        &self,
        frame: &CaptureFrame,
        target_bbox: Option<NormalizedRect>,
    ) -> Option<NormalizedRect> {
        if frame.screen_rect_px.x != 0 || frame.screen_rect_px.y != 0 {
            return None;
        }
        if frame.source_mode != SourceMode::SubtitleWatch {
            return None;
        }
        let roi = self.active_roi_norm()?;
        match target_bbox {
            Some(tb) => {
                // Only apply ROI crop if target_bbox lies inside roi so target_bbox_rel stays valid.
                let ix1 = tb.x.max(roi.x);
                let iy1 = tb.y.max(roi.y);
                let ix2 = (tb.x + tb.w).min(roi.x + roi.w);
                let iy2 = (tb.y + tb.h).min(roi.y + roi.h);
                if ix2 > ix1 && iy2 > iy1 {
                    Some(roi)
                } else {
                    None
                }
            }
            None => Some(roi),
        }
    }

    fn cache_frame_artifact(&mut self, artifact_id: &str, snapshot_id: Uuid, frame: CaptureFrame) {
        self.snapshot_artifacts
            .insert(snapshot_id, artifact_id.to_string());
        self.frame_artifacts.retain(|(id, _)| id != artifact_id);
        if self.frame_artifacts.len() >= MAX_CACHED_FRAMES {
            self.frame_artifacts.pop_front();
        }
        self.frame_artifacts
            .push_back((artifact_id.to_string(), frame));
    }

    fn find_cached_frame(
        &self,
        snapshot_id: Option<Uuid>,
        artifact_id: Option<&str>,
    ) -> Option<CaptureFrame> {
        if let Some(id) = artifact_id {
            if let Some((_, frame)) = self.frame_artifacts.iter().rev().find(|(k, _)| k == id) {
                return Some(frame.clone());
            }
        }
        if let Some(sid) = snapshot_id {
            if let Some(id) = self.snapshot_artifacts.get(&sid) {
                if let Some((_, frame)) = self.frame_artifacts.iter().rev().find(|(k, _)| k == id) {
                    return Some(frame.clone());
                }
            }
        }
        None
    }
}

fn watch_config_for_entry(entry: &crate::config::GameProfileEntry) -> WatchConfig {
    let mut cfg = WatchConfig::from_preset(entry.watch_preset);
    if entry.game_profile.debounce_ms > 0 {
        cfg.debounce_ms = entry.game_profile.debounce_ms as u64;
    }
    if entry.game_profile.max_wait_ms > 0 {
        cfg.max_wait_ms = entry.game_profile.max_wait_ms as u64;
    }
    cfg
}

fn build_llm_translator(
    config: &AppConfig,
    cache: &Arc<TranslationCache>,
) -> Option<Arc<CachedTranslatorProvider<LlmTranslator>>> {
    if config.llm.offline_mode_b {
        return None;
    }
    let needs_key = matches!(
        config.llm.provider,
        lexigame_nlp::LlmProviderKind::OpenAiCompatible | lexigame_nlp::LlmProviderKind::Gemini
    );
    if needs_key && config.llm.api_key.trim().is_empty() {
        return None;
    }
    LlmTranslator::new(config.llm.to_translator_config())
        .ok()
        .map(|t| Arc::new(CachedTranslatorProvider::new(t, Arc::clone(cache))))
}

fn build_default_ocr_engine(
    env: &ResolvedRuntimeEnv,
    vlm_fallback: Option<Arc<VlmOcrEngine>>,
) -> Arc<dyn OcrEngine> {
    #[cfg(target_os = "windows")]
    let winrt_fast_path: Option<Arc<dyn OcrEngine>> = WinrtOcrEngine::new_english()
        .ok()
        .map(|e| Arc::new(e) as Arc<dyn OcrEngine>);
    #[cfg(not(target_os = "windows"))]
    let winrt_fast_path: Option<Arc<dyn OcrEngine>> = None;

    let onnx_cfg = OnnxModelConfig {
        models_dir: env.models_dir.clone(),
        ort_lib_path: env.ort_lib_path.clone(),
        ..Default::default()
    };
    let primary_onnx = match OnnxPpOcrEngine::from_config(onnx_cfg) {
        Ok(engine) => Some(Arc::new(engine) as Arc<dyn OcrEngine>),
        Err(err) => {
            tracing::info!(reason = %err, "ONNX PP-OCR engine not loaded; using fallback tiers");
            None
        }
    };

    let tesseract_fallback = if tesseract_cli_available(None) {
        Some(Arc::new(TesseractCliEngine::default()) as Arc<dyn OcrEngine>)
    } else {
        None
    };

    Arc::new(HybridOcrEngine::new(
        winrt_fast_path,
        primary_onnx,
        tesseract_fallback,
        vlm_fallback,
    ))
}

fn build_default_tts_provider(config: &AppConfig, cache: TtsDiskCache) -> Arc<dyn TtsProvider> {
    if config.tts.use_cloud_openai && !config.tts.openai_api_key.trim().is_empty() {
        if let Ok(oa) = OpenAiTtsProvider::new(config.tts.to_openai_tts_config()) {
            return Arc::new(CachedTtsProvider::new(oa, cache, AudioFormat::Opus));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let winrt = if config.tts.voice_key.trim().is_empty() {
            WinRtTtsProvider::default()
        } else {
            WinRtTtsProvider {
                voice_key: config.tts.voice_key.clone(),
            }
        };
        return Arc::new(CachedTtsProvider::new(winrt, cache, AudioFormat::Wav));
    }

    #[cfg(not(target_os = "windows"))]
    {
        let piper = match (&config.tts.piper_binary, &config.tts.piper_model) {
            (Some(bin), Some(model)) => Some(PiperTtsProvider::new(
                bin.clone(),
                model.clone(),
                config.tts.voice_key.clone(),
            )),
            _ => None,
        };
        let linux_tts = LinuxLocalTtsProvider {
            piper,
            espeak: EspeakNgTtsProvider::default(),
        };
        let has_local = linux_tts
            .piper
            .as_ref()
            .is_some_and(PiperTtsProvider::is_available)
            || linux_tts.espeak.is_available();
        if has_local {
            Arc::new(CachedTtsProvider::new(linux_tts, cache, AudioFormat::Wav))
        } else {
            // Retain deterministic offline WAV cacheability when neither piper nor espeak-ng is installed.
            Arc::new(CachedTtsProvider::new(
                MockTtsProvider::new(&config.tts.voice_key),
                cache,
                AudioFormat::Wav,
            ))
        }
    }
}

fn bgra8_to_rgba8(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    rgba
}

fn find_target_char_span(sentence: &str, surface: &str) -> (usize, usize) {
    let total = sentence.chars().count();
    if total == 0 {
        return (0, 0);
    }
    let needle = surface.trim();
    if needle.is_empty() {
        return (0, total);
    }

    if let Some(byte_pos) = sentence.find(needle) {
        let start = sentence[..byte_pos].chars().count();
        let end = start + needle.chars().count();
        return (start, end.min(total));
    }

    // ASCII case-insensitive scan avoiding byte-length drift for ASCII substrings.
    let s_lower = sentence.to_lowercase();
    let n_lower = needle.to_lowercase();
    if let Some(byte_pos) = s_lower.find(&n_lower) {
        let start = s_lower[..byte_pos].chars().count();
        let end = start + n_lower.chars().count();
        if slice_char_span(sentence, start, end).is_some() {
            return (start, end);
        }
    }

    (0, total)
}

fn format_interval(choice: &lexigame_sla::ScheduledChoice, now_ms: i64) -> String {
    if choice.scheduled_days >= 1 {
        format!("{}d", choice.scheduled_days)
    } else {
        let mins = ((choice.due_at - now_ms) / 60_000).max(1);
        if mins >= 60 {
            format!("{}h", mins / 60)
        } else {
            format!("{mins}m")
        }
    }
}

pub fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

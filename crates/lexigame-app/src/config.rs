use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use clap::Parser;
use lexigame_nlp::{LexiconStore, LlmProviderKind, LlmTranslatorConfig, OpenAiTtsConfig};
use lexigame_ocr::{VlmConfig, VlmProviderKind, WatchPreset};
use lexigame_types::{
    AudioFormat, FontProfile, GameProfile, GameplayHintMode, LexiGameError, NormalizedRect,
    OverlayConfig, PlatformCapabilities, RegisterTag, Result, SessionType, SourceMode,
    StoragePaths, UserProfile,
};
use lexigame_ui::{HotkeyBindings, LlmSettings, ProfileUpdatePayload, UiSettingsState};
use serde::{Deserialize, Serialize};

const CONFIG_SCHEMA_VERSION: u32 = 1;
static TEMP_CONFIG_SEQ: AtomicU64 = AtomicU64::new(1);

/// Command-line flags for the `lexigame` desktop companion binary.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "lexigame",
    version,
    about = "LexiGame zero-touch floating English-learning companion"
)]
pub struct AppArgs {
    /// Run a self-contained demo showcase using synthetic game fixtures.
    #[arg(long)]
    pub demo: bool,

    /// Force XWayland/X11 backend on Linux Wayland sessions (opt-in fallback).
    #[arg(long)]
    pub xwayland: bool,

    /// Initialize and verify the full runtime pipeline headless without a display server, then exit.
    #[arg(long)]
    pub headless_smoke: bool,

    /// Launch or execute the 24-item stratified Zipf IRT calibration diagnostic.
    #[arg(long)]
    pub diagnostic: bool,

    /// Override path to `<Seam5 Root>/config.json`.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Override Seam 5 root data directory (`$LEXIGAME_DATA_DIR`).
    #[arg(long, value_name = "DIR")]
    pub data_dir: Option<PathBuf>,

    /// Activate or create a specific per-game profile ID on startup.
    #[arg(long, value_name = "ID")]
    pub game_id: Option<String>,

    /// Force Mode B offline clause analysis (disable external LLM calls).
    #[arg(long)]
    pub offline: bool,

    /// Execute a single runtime loop iteration (used for deterministic smoke/CI runs).
    #[arg(long)]
    pub once: bool,

    /// Print resolved Seam 5 storage paths, env overrides, and capabilities, then exit.
    #[arg(long)]
    pub print_info: bool,
}

/// Resolved runtime environment paths honoring all Seam 5 and `LEXIGAME_*` overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedRuntimeEnv {
    pub data_dir: PathBuf,
    pub config_path: PathBuf,
    pub user_db_path: PathBuf,
    pub lexicon_db_path: PathBuf,
    pub lexicon_db_exists: bool,
    pub models_dir: PathBuf,
    pub ort_lib_path: Option<PathBuf>,
    pub pw_bridge_path: Option<PathBuf>,
    pub ctl_socket_path: PathBuf,
}

impl ResolvedRuntimeEnv {
    pub fn resolve(args: &AppArgs) -> Self {
        let paths = match &args.data_dir {
            Some(dir) => StoragePaths::from_root(dir),
            None => StoragePaths::resolve_default(),
        };

        let config_path = AppConfig::config_path_for(&paths, args.config.as_deref());
        let user_db_path = paths.user_db_path();

        let lexicon_db_path = if let Some(override_path) = env_non_empty("LEXIGAME_LEXICON_DB") {
            PathBuf::from(override_path)
        } else {
            let seam5 = paths.lexicon_db_path();
            if seam5.exists() {
                seam5
            } else {
                LexiconStore::resolve_lexicon_db_path()
            }
        };
        let lexicon_db_exists = lexicon_db_path.is_file();

        let models_dir = paths.models_dir();
        let ort_lib_path = env_non_empty("LEXIGAME_ORT_LIB").map(PathBuf::from);
        let pw_bridge_path = env_non_empty("LEXIGAME_PW_BRIDGE")
            .map(PathBuf::from)
            .or_else(|| lexigame_os::pipewire_bridge::resolve_bridge_script_path().ok());
        let ctl_socket_path = StoragePaths::default_ctl_endpoint();

        Self {
            data_dir: paths.root_dir,
            config_path,
            user_db_path,
            lexicon_db_path,
            lexicon_db_exists,
            models_dir,
            ort_lib_path,
            pw_bridge_path,
            ctl_socket_path,
        }
    }

    pub fn storage_paths(&self) -> StoragePaths {
        StoragePaths::from_root(&self.data_dir)
    }
}

fn env_non_empty(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

/// Persisted BYOK LLM configuration (`provider`, `base_url`, `model`, `api_key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmConfig {
    pub provider: LlmProviderKind,
    #[serde(alias = "endpoint")]
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_llm_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub use_gbnf: bool,
    #[serde(default)]
    pub offline_mode_b: bool,
}

fn default_llm_timeout_secs() -> u64 {
    30
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: LlmProviderKind::OpenAiCompatible,
            base_url: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "gpt-4o-mini".to_string(),
            api_key: String::new(),
            timeout_secs: default_llm_timeout_secs(),
            use_gbnf: false,
            offline_mode_b: false,
        }
    }
}

impl LlmConfig {
    pub fn to_translator_config(&self) -> LlmTranslatorConfig {
        LlmTranslatorConfig {
            kind: self.provider,
            endpoint: self.base_url.clone(),
            model: self.model.clone(),
            api_key: self.api_key.clone(),
            timeout_secs: self.timeout_secs.max(1),
            use_gbnf: self.use_gbnf,
        }
    }

    pub fn infer_provider_from_url(endpoint: &str) -> LlmProviderKind {
        let lower = endpoint.trim().to_ascii_lowercase();
        if lower.contains("generativelanguage.googleapis.com") || lower.contains(":generatecontent")
        {
            LlmProviderKind::Gemini
        } else if lower.contains("11434") || lower.contains("/api/chat") || lower.contains("ollama")
        {
            LlmProviderKind::Ollama
        } else if lower.ends_with("/completion") || lower.contains("llamacpp") {
            LlmProviderKind::LlamaCpp
        } else {
            LlmProviderKind::OpenAiCompatible
        }
    }
}

/// Persisted TTS audio synthesis and playback settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsConfig {
    pub enabled: bool,
    pub auto_play_on_lookup: bool,
    pub speech_rate: f32,
    pub volume: f32,
    pub voice_key: String,
    pub use_cloud_openai: bool,
    pub openai_endpoint: String,
    pub openai_model: String,
    pub openai_voice: String,
    pub openai_api_key: String,
    pub piper_binary: Option<PathBuf>,
    pub piper_model: Option<PathBuf>,
}

impl Default for TtsConfig {
    fn default() -> Self {
        let oa = OpenAiTtsConfig::default();
        Self {
            enabled: true,
            auto_play_on_lookup: false,
            speech_rate: 1.0,
            volume: 0.90,
            voice_key: if cfg!(target_os = "windows") {
                "winrt_default".to_string()
            } else {
                "espeak_en_us".to_string()
            },
            use_cloud_openai: false,
            openai_endpoint: oa.endpoint,
            openai_model: oa.model,
            openai_voice: oa.voice,
            openai_api_key: String::new(),
            piper_binary: None,
            piper_model: None,
        }
    }
}

impl TtsConfig {
    pub fn to_openai_tts_config(&self) -> OpenAiTtsConfig {
        OpenAiTtsConfig {
            endpoint: self.openai_endpoint.clone(),
            model: self.openai_model.clone(),
            voice: self.openai_voice.clone(),
            api_key: self.openai_api_key.clone(),
            format: AudioFormat::Opus,
            timeout_secs: 20,
        }
    }
}

/// Optional Tier 3 Vision-LLM OCR configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlmOcrConfig {
    pub enabled: bool,
    pub provider: VlmProviderKind,
    pub endpoint_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout_ms: u64,
}

impl Default for VlmOcrConfig {
    fn default() -> Self {
        let def = VlmConfig::default();
        Self {
            enabled: false,
            provider: def.provider,
            endpoint_url: def.endpoint_url,
            model: def.model,
            api_key: def.api_key,
            timeout_ms: def.timeout_ms,
        }
    }
}

impl VlmOcrConfig {
    pub fn to_vlm_config(&self) -> VlmConfig {
        VlmConfig {
            provider: self.provider,
            endpoint_url: self.endpoint_url.clone(),
            model: self.model.clone(),
            api_key: self.api_key.clone(),
            timeout_ms: self.timeout_ms,
        }
    }
}

/// Per-game persisted profile storing `normalized_roi`, `gameplay_hint_mode`, `source_mode`,
/// and full `GameProfile` metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameProfileEntry {
    pub game_profile: GameProfile,
    pub normalized_roi: Option<NormalizedRect>,
    pub gameplay_hint_mode: GameplayHintMode,
    pub source_mode: SourceMode,
    #[serde(default)]
    pub watch_preset: WatchPreset,
}

impl Default for GameProfileEntry {
    fn default() -> Self {
        let gp = GameProfile::default();
        Self {
            normalized_roi: gp.subtitle_roi_norm,
            gameplay_hint_mode: gp
                .default_hint_mode
                .unwrap_or(GameplayHintMode::FlowInstant),
            source_mode: SourceMode::SubtitleWatch,
            watch_preset: WatchPreset::StandardRpg,
            game_profile: gp,
        }
    }
}

impl GameProfileEntry {
    pub fn new(game_id: impl Into<String>, game_title: impl Into<String>) -> Self {
        let id = game_id.into();
        let title = game_title.into();
        let gp = GameProfile {
            game_id: id,
            game_title: title,
            genre: "RPG".to_string(),
            register_hint: RegisterTag::Everyday,
            window_matchers: Vec::new(),
            subtitle_roi_norm: Some(NormalizedRect::new(0.10, 0.72, 0.80, 0.22)),
            secondary_roi_norm: None,
            font_profile: FontProfile::Auto,
            debounce_ms: 250,
            max_wait_ms: 1100,
            default_hint_mode: Some(GameplayHintMode::FlowInstant),
        };
        Self {
            normalized_roi: gp.subtitle_roi_norm,
            gameplay_hint_mode: GameplayHintMode::FlowInstant,
            source_mode: SourceMode::SubtitleWatch,
            watch_preset: WatchPreset::StandardRpg,
            game_profile: gp,
        }
    }

    /// Synchronizes duplicated fields between `GameProfile` and top-level profile settings.
    pub fn synchronize(&mut self) {
        if let Some(roi) = self.normalized_roi {
            let clamped = roi.clamped();
            self.normalized_roi = Some(clamped);
            self.game_profile.subtitle_roi_norm = Some(clamped);
        } else if let Some(roi) = self.game_profile.subtitle_roi_norm {
            let clamped = roi.clamped();
            self.normalized_roi = Some(clamped);
            self.game_profile.subtitle_roi_norm = Some(clamped);
        }
        self.game_profile.default_hint_mode = Some(self.gameplay_hint_mode);
    }
}

/// First-run onboarding & platform advisory persistence.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OnboardingState {
    pub completed: bool,
    pub restore_token: Option<String>,
    pub gnome_always_on_top_ack: bool,
    pub windows_borderless_ack: bool,
    pub vanguard_notice_ack: bool,
    pub dpi_notice_ack: bool,
    pub initial_cefr_prior: Option<String>,
}

/// Actionable platform onboarding notice surfaced on first run or when relevant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingNotice {
    pub id: String,
    pub title: String,
    pub message: String,
    pub is_warning: bool,
}

/// Root persistent application configuration stored at `<Seam5 Root>/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub active_game_id: String,
    pub llm: LlmConfig,
    pub tts: TtsConfig,
    pub vlm: VlmOcrConfig,
    pub hotkeys: HotkeyBindings,
    pub overlay: OverlayConfig,
    pub auto_collapse_secs: u32,
    pub peek_on_new_subtitle: bool,
    pub onboarding: OnboardingState,
    pub last_fsrs_optimize_ms: Option<i64>,
    pub games: BTreeMap<String, GameProfileEntry>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut games = BTreeMap::new();
        let default_entry = GameProfileEntry::default();
        games.insert(default_entry.game_profile.game_id.clone(), default_entry);

        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            active_game_id: "default".to_string(),
            llm: LlmConfig::default(),
            tts: TtsConfig::default(),
            vlm: VlmOcrConfig::default(),
            hotkeys: HotkeyBindings::default(),
            overlay: OverlayConfig::default(),
            auto_collapse_secs: 0,
            peek_on_new_subtitle: true,
            onboarding: OnboardingState::default(),
            last_fsrs_optimize_ms: None,
            games,
        }
    }
}

impl AppConfig {
    /// Resolves `<Seam5 Root>/config.json` unless overridden by CLI `--config`.
    pub fn config_path_for(paths: &StoragePaths, override_path: Option<&Path>) -> PathBuf {
        match override_path {
            Some(p) => p.to_path_buf(),
            None => paths.root_dir.join("config.json"),
        }
    }

    /// Loads `config.json` if present, or returns a synchronized default config.
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() {
            let mut cfg = Self::default();
            cfg.normalize_all();
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(path)?;
        let mut cfg: Self = serde_json::from_str(&raw).map_err(|e| {
            LexiGameError::Config(format!("failed parsing config {}: {e}", path.display()))
        })?;
        cfg.normalize_all();
        Ok(cfg)
    }

    /// Atomically persists `config.json` using a sibling temp file + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        let seq = TEMP_CONFIG_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.json");
        let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        std::fs::write(&tmp, json.as_bytes())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn normalize_all(&mut self) {
        self.overlay.opacity = self.overlay.opacity.clamp(0.35, 0.98);
        self.overlay.font_scale = self.overlay.font_scale.clamp(0.85, 1.60);
        if self.active_game_id.trim().is_empty() {
            self.active_game_id = "default".to_string();
        }
        if !self.games.contains_key(&self.active_game_id) {
            let title = if self.active_game_id == "default" {
                "Default Game".to_string()
            } else {
                self.active_game_id.clone()
            };
            self.games.insert(
                self.active_game_id.clone(),
                GameProfileEntry::new(&self.active_game_id, title),
            );
        }
        for entry in self.games.values_mut() {
            entry.synchronize();
        }
    }

    pub fn ensure_game_profile(&mut self, game_id: &str) -> &mut GameProfileEntry {
        let id = if game_id.trim().is_empty() {
            "default"
        } else {
            game_id.trim()
        };
        self.active_game_id = id.to_string();
        self.games
            .entry(self.active_game_id.clone())
            .or_insert_with(|| GameProfileEntry::new(&self.active_game_id, &self.active_game_id))
    }

    pub fn active_game(&self) -> GameProfileEntry {
        self.games
            .get(&self.active_game_id)
            .cloned()
            .unwrap_or_else(GameProfileEntry::default)
    }

    pub fn active_game_mut(&mut self) -> &mut GameProfileEntry {
        let id = self.active_game_id.clone();
        self.ensure_game_profile(&id)
    }

    pub fn upsert_game(&mut self, mut entry: GameProfileEntry) {
        entry.synchronize();
        let id = entry.game_profile.game_id.clone();
        self.games.insert(id, entry);
    }

    pub fn to_ui_settings(&self, active_entry: &GameProfileEntry) -> UiSettingsState {
        UiSettingsState {
            llm: LlmSettings {
                endpoint: self.llm.base_url.clone(),
                model: self.llm.model.clone(),
                api_key: self.llm.api_key.clone(),
                status_message: None,
            },
            offline_mode_b: self.llm.offline_mode_b,
            hotkeys: self.hotkeys.clone(),
            gameplay_hint_mode: active_entry.gameplay_hint_mode,
            auto_collapse_secs: self.auto_collapse_secs,
            peek_on_new_subtitle: self.peek_on_new_subtitle,
            preferred_edge: self.overlay.edge,
            preferred_font_profile: active_entry.game_profile.font_profile,
        }
    }

    pub fn apply_profile_update(
        &mut self,
        payload: &ProfileUpdatePayload,
        user_profile_out: &mut UserProfile,
    ) {
        *user_profile_out = payload.user_profile.clone();
        self.overlay = payload.overlay_config.clone();
        self.overlay.opacity = self.overlay.opacity.clamp(0.35, 0.98);
        self.overlay.font_scale = self.overlay.font_scale.clamp(0.85, 1.60);

        self.llm.base_url = payload.settings.llm.endpoint.clone();
        self.llm.model = payload.settings.llm.model.clone();
        self.llm.api_key = payload.settings.llm.api_key.clone();
        self.llm.provider = LlmConfig::infer_provider_from_url(&self.llm.base_url);
        self.llm.offline_mode_b = payload.settings.offline_mode_b;

        self.hotkeys = payload.settings.hotkeys.clone();
        self.auto_collapse_secs = payload.settings.auto_collapse_secs;
        self.peek_on_new_subtitle = payload.settings.peek_on_new_subtitle;

        let mut gp = payload.game_profile.clone();
        if gp.game_id.trim().is_empty() {
            gp.game_id = self.active_game_id.clone();
        }
        let prev_source_mode = self
            .games
            .get(&gp.game_id)
            .map(|e| e.source_mode)
            .unwrap_or(SourceMode::SubtitleWatch);
        let prev_preset = self
            .games
            .get(&gp.game_id)
            .map(|e| e.watch_preset)
            .unwrap_or(WatchPreset::StandardRpg);

        let mut entry = GameProfileEntry {
            normalized_roi: gp.subtitle_roi_norm,
            gameplay_hint_mode: payload.user_profile.gameplay_hint_mode,
            source_mode: prev_source_mode,
            watch_preset: prev_preset,
            game_profile: gp,
        };
        entry.synchronize();
        self.active_game_id = entry.game_profile.game_id.clone();
        self.games.insert(self.active_game_id.clone(), entry);
    }

    /// Generates honest first-run onboarding and compatibility notices adapted from `PlatformCapabilities`
    /// and the active `GameProfile`.
    pub fn collect_onboarding_notices(&self, caps: &PlatformCapabilities) -> Vec<OnboardingNotice> {
        let mut notices = Vec::new();
        let active = self.active_game();

        match caps.session_type {
            SessionType::WaylandLayerShell | SessionType::WaylandXdg => {
                if self.onboarding.restore_token.is_none() {
                    notices.push(OnboardingNotice {
                        id: "wayland_screencast_token".to_string(),
                        title: "Wayland ScreenCast Permission".to_string(),
                        message: "First capture opens the portal permission prompt; select your game window to save a persistent restore_token.".to_string(),
                        is_warning: false,
                    });
                }
                if caps.session_type == SessionType::WaylandXdg
                    && !self.onboarding.gnome_always_on_top_ack
                {
                    notices.push(OnboardingNotice {
                        id: "gnome_always_on_top".to_string(),
                        title: "GNOME Always-on-Top".to_string(),
                        message: "GNOME Mutter omits wlr-layer-shell: pin LexiGame 'Always on Top' (Alt+Space) and drag once to an edge or second monitor.".to_string(),
                        is_warning: true,
                    });
                }
            }
            SessionType::Win32 => {
                if !self.onboarding.windows_borderless_ack {
                    notices.push(OnboardingNotice {
                        id: "windows_borderless".to_string(),
                        title: "Borderless Windowed Recommended".to_string(),
                        message: "Use Borderless Windowed with Windows 11 'Optimizations for windowed games' ON; Exclusive Fullscreen bypasses DWM.".to_string(),
                        is_warning: false,
                    });
                }
                if !self.onboarding.dpi_notice_ack {
                    notices.push(OnboardingNotice {
                        id: "windows_dpi".to_string(),
                        title: "Per-Monitor DPI Active".to_string(),
                        message: "ROIs persist as normalized [0..1] ratios across mixed DPI scales; avoid running games as Administrator (UIPI blocks hotkeys).".to_string(),
                        is_warning: caps.uipi_elevated_warning,
                    });
                }
            }
            SessionType::X11 | SessionType::Headless => {}
        }

        let lower_id = active.game_profile.game_id.to_ascii_lowercase();
        let lower_title = active.game_profile.game_title.to_ascii_lowercase();
        if !self.onboarding.vanguard_notice_ack
            && (lower_id.contains("vanguard")
                || lower_title.contains("valorant")
                || lower_title.contains("league of legends"))
        {
            notices.push(OnboardingNotice {
                id: "vanguard_compat".to_string(),
                title: "Riot Vanguard Compatibility".to_string(),
                message: "Vanguard may hide same-screen topmost overlays; use Second Monitor Mode or Hotkey Snip in Borderless Windowed.".to_string(),
                is_warning: true,
            });
        }

        notices
    }
}

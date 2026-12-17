use std::path::PathBuf;

use sha2::{Digest, Sha256};

/// Unified local data & media storage path resolver matching Seam 5.
///
/// - Linux root: `$LEXIGAME_DATA_DIR`, else `$XDG_DATA_HOME/lexigame` (`~/.local/share/lexigame`)
/// - Windows root: `$LEXIGAME_DATA_DIR`, else `%LOCALAPPDATA%\LexiGame`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePaths {
    pub root_dir: PathBuf,
}

impl StoragePaths {
    pub fn from_root(root_dir: impl Into<PathBuf>) -> Self {
        Self {
            root_dir: root_dir.into(),
        }
    }

    /// Resolves the canonical Seam 5 storage root from environment variables or OS standard dirs.
    pub fn resolve_default() -> Self {
        if let Some(override_dir) = std::env::var_os("LEXIGAME_DATA_DIR") {
            if !override_dir.is_empty() {
                return Self::from_root(PathBuf::from(override_dir));
            }
        }

        let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        #[cfg(target_os = "windows")]
        let app_dir = base.join("LexiGame");
        #[cfg(not(target_os = "windows"))]
        let app_dir = base.join("lexigame");

        Self::from_root(app_dir)
    }

    /// User state, FSRS-5 cards, IRT calibration, and translation cache (`lexigame.db`).
    pub fn user_db_path(&self) -> PathBuf {
        self.root_dir.join("lexigame.db")
    }

    /// Read-only dictionary, inflection, MWE, and Zipf database (`lexicon.db`).
    pub fn lexicon_db_path(&self) -> PathBuf {
        if let Some(override_path) = std::env::var_os("LEXIGAME_LEXICON_DB") {
            if !override_path.is_empty() {
                return PathBuf::from(override_path);
            }
        }
        self.root_dir.join("lexicon.db")
    }

    /// ONNX PP-OCR / TTS model storage directory.
    pub fn models_dir(&self) -> PathBuf {
        if let Some(override_path) = std::env::var_os("LEXIGAME_MODELS_DIR") {
            if !override_path.is_empty() {
                return PathBuf::from(override_path);
            }
        }
        self.root_dir.join("models")
    }

    /// Relative Seam 5 path for a content-addressed `.webp` game screenshot crop.
    pub fn relative_screenshot_path(sha256_hex: &str) -> PathBuf {
        let prefix = sha256_hex.get(0..2).unwrap_or("00");
        PathBuf::from("media")
            .join("screenshots")
            .join(prefix)
            .join(format!("{sha256_hex}.webp"))
    }

    /// Absolute path for a content-addressed `.webp` game screenshot crop.
    pub fn screenshot_path(&self, sha256_hex: &str) -> PathBuf {
        self.root_dir
            .join(Self::relative_screenshot_path(sha256_hex))
    }

    /// Relative Seam 5 path for a cached TTS clip (`media/audio/<voice_key>/<sha256>.<ext>`).
    pub fn relative_audio_path(voice_key: &str, text_rate_sha256_hex: &str, ext: &str) -> PathBuf {
        let safe_voice: String = voice_key
            .chars()
            .map(|c| match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
                _ => '_',
            })
            .collect();
        let clean_ext = ext.trim_start_matches('.');
        PathBuf::from("media")
            .join("audio")
            .join(safe_voice)
            .join(format!("{text_rate_sha256_hex}.{clean_ext}"))
    }

    /// Absolute path for a cached TTS audio clip.
    pub fn audio_path(&self, voice_key: &str, text_rate_sha256_hex: &str, ext: &str) -> PathBuf {
        self.root_dir.join(Self::relative_audio_path(
            voice_key,
            text_rate_sha256_hex,
            ext,
        ))
    }

    /// Computes canonical SHA-256 hex key for TTS caching: `sha256(norm_text + "|" + speech_rate)`.
    pub fn tts_content_hash(normalized_text: &str, speech_rate: f32) -> String {
        let mut hasher = Sha256::new();
        hasher.update(normalized_text.trim().as_bytes());
        hasher.update(b"|");
        hasher.update(format!("{speech_rate:.2}").as_bytes());
        let digest = hasher.finalize();
        hex_lower(&digest)
    }

    /// Computes lowercase SHA-256 hex digest for arbitrary bytes (e.g. screenshot WebP bytes).
    pub fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hex_lower(&hasher.finalize())
    }

    /// IPC socket/pipe endpoint for `lexigame-ctl`.
    pub fn default_ctl_endpoint() -> PathBuf {
        if let Some(override_sock) = std::env::var_os("LEXIGAME_CTL_SOCKET") {
            if !override_sock.is_empty() {
                return PathBuf::from(override_sock);
            }
        }
        #[cfg(target_os = "windows")]
        {
            PathBuf::from(r"\\.\pipe\lexigame-ctl")
        }
        #[cfg(not(target_os = "windows"))]
        {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            runtime.join("lexigame-ctl.sock")
        }
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

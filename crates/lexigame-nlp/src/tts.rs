use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lexigame_types::{
    AudioFormat, LexiGameError, Result, StoragePaths, TtsAudioClip, TtsProvider,
    TtsSynthesisRequest,
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::normalize::normalize_ocr_text;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Normalizes text for deterministic TTS cache key hashing and synthesis.
pub fn normalize_tts_text(text: &str) -> String {
    normalize_ocr_text(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Computes canonical SHA-256 hex digest `sha256(norm_text + "|" + speech_rate)` matching Seam 5.
pub fn tts_cache_hash(text: &str, speech_rate: f32) -> String {
    let norm = normalize_tts_text(text);
    StoragePaths::tts_content_hash(&norm, speech_rate)
}

/// Content-addressed audio disk cache under Seam 5 (`media/audio/<voice_key>/<sha256>.<ext>`).
#[derive(Debug, Clone)]
pub struct TtsDiskCache {
    paths: StoragePaths,
}

impl TtsDiskCache {
    pub fn new(paths: StoragePaths) -> Self {
        Self { paths }
    }

    pub fn from_root(root_dir: impl Into<PathBuf>) -> Self {
        Self {
            paths: StoragePaths::from_root(root_dir),
        }
    }

    pub fn storage_paths(&self) -> &StoragePaths {
        &self.paths
    }

    /// Computes the exact disk path for `(voice_key, text, speech_rate, format)`.
    pub fn clip_path(
        &self,
        voice_key: &str,
        text: &str,
        speech_rate: f32,
        format: AudioFormat,
    ) -> PathBuf {
        let hash = tts_cache_hash(text, speech_rate);
        let ext = format_extension(format);
        self.paths.audio_path(voice_key, &hash, ext)
    }

    /// Reads an already cached clip if present on disk.
    pub fn lookup(
        &self,
        voice_key: &str,
        text: &str,
        speech_rate: f32,
        format: AudioFormat,
    ) -> Result<Option<(PathBuf, TtsAudioClip)>> {
        let hash = tts_cache_hash(text, speech_rate);
        let path = self
            .paths
            .audio_path(voice_key, &hash, format_extension(format));
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let duration_ms = match format {
            AudioFormat::Wav => parse_wav_duration_ms(&bytes),
            AudioFormat::Opus => None,
        };
        Ok(Some((
            path,
            TtsAudioClip {
                cache_key: hash,
                format,
                bytes,
                duration_ms,
            },
        )))
    }

    /// Atomically persists a synthesized clip into the Seam 5 content-addressed cache.
    pub fn store(
        &self,
        voice_key: &str,
        text: &str,
        speech_rate: f32,
        clip: &TtsAudioClip,
    ) -> Result<PathBuf> {
        let hash = tts_cache_hash(text, speech_rate);
        let target = self
            .paths
            .audio_path(voice_key, &hash, format_extension(clip.format));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = target.with_extension(format!(
            "{}.tmp.{}.{}",
            format_extension(clip.format),
            std::process::id(),
            seq
        ));
        std::fs::write(&tmp, &clip.bytes)?;
        std::fs::rename(&tmp, &target)?;
        Ok(target)
    }
}

/// Caching wrapper around any [`TtsProvider`] implementing Dual-Coding disk caching (`< 5 ms` hits).
pub struct CachedTtsProvider<P: TtsProvider> {
    inner: P,
    cache: TtsDiskCache,
    preferred_format: AudioFormat,
}

impl<P: TtsProvider> CachedTtsProvider<P> {
    pub fn new(inner: P, cache: TtsDiskCache, preferred_format: AudioFormat) -> Self {
        Self {
            inner,
            cache,
            preferred_format,
        }
    }

    pub fn inner(&self) -> &P {
        &self.inner
    }

    pub fn cache(&self) -> &TtsDiskCache {
        &self.cache
    }

    pub fn cached_path_for(&self, req: &TtsSynthesisRequest) -> PathBuf {
        let voice = effective_voice_key(&self.inner, req);
        self.cache
            .clip_path(voice, &req.text, req.speech_rate, self.preferred_format)
    }
}

#[async_trait]
impl<P: TtsProvider> TtsProvider for CachedTtsProvider<P> {
    fn provider_id(&self) -> &str {
        self.inner.provider_id()
    }

    fn voice_key(&self) -> &str {
        self.inner.voice_key()
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let voice = effective_voice_key(&self.inner, req);
        let norm_text = normalize_tts_text(&req.text);
        if norm_text.is_empty() {
            return Err(LexiGameError::Tts(
                "cannot synthesize empty text".to_string(),
            ));
        }

        if let Some((_, clip)) =
            self.cache
                .lookup(voice, &norm_text, req.speech_rate, self.preferred_format)?
        {
            return Ok(clip);
        }
        let alt_format = match self.preferred_format {
            AudioFormat::Wav => AudioFormat::Opus,
            AudioFormat::Opus => AudioFormat::Wav,
        };
        if let Some((_, clip)) =
            self.cache
                .lookup(voice, &norm_text, req.speech_rate, alt_format)?
        {
            return Ok(clip);
        }

        let norm_req = TtsSynthesisRequest {
            text: norm_text.clone(),
            voice_key: voice.to_string(),
            speech_rate: req.speech_rate,
        };
        let mut clip = self.inner.synthesize(&norm_req).await?;
        clip.cache_key = tts_cache_hash(&norm_text, req.speech_rate);
        if clip.duration_ms.is_none() && clip.format == AudioFormat::Wav {
            clip.duration_ms = parse_wav_duration_ms(&clip.bytes);
        }
        let _ = self
            .cache
            .store(voice, &norm_text, req.speech_rate, &clip)?;
        Ok(clip)
    }
}

fn effective_voice_key<'a, P: TtsProvider>(
    provider: &'a P,
    req: &'a TtsSynthesisRequest,
) -> &'a str {
    let trimmed = req.voice_key.trim();
    if trimmed.is_empty() {
        provider.voice_key()
    } else {
        trimmed
    }
}

/// Out-of-process `espeak-ng` WAV synthesis provider (strictly CLI-invoked; never statically linked).
#[derive(Debug, Clone)]
pub struct EspeakNgTtsProvider {
    pub binary_path: PathBuf,
    pub voice: String,
    pub voice_key: String,
}

impl Default for EspeakNgTtsProvider {
    fn default() -> Self {
        Self {
            binary_path: PathBuf::from("espeak-ng"),
            voice: "en-us".to_string(),
            voice_key: "espeak_en_us".to_string(),
        }
    }
}

impl EspeakNgTtsProvider {
    pub fn with_voice(voice: impl Into<String>) -> Self {
        let v = voice.into();
        let vk = format!("espeak_{}", v.replace('-', "_"));
        Self {
            binary_path: PathBuf::from("espeak-ng"),
            voice: v,
            voice_key: vk,
        }
    }

    pub fn is_available(&self) -> bool {
        binary_exists(&self.binary_path)
    }
}

#[async_trait]
impl TtsProvider for EspeakNgTtsProvider {
    fn provider_id(&self) -> &str {
        "espeak-ng-cli"
    }

    fn voice_key(&self) -> &str {
        &self.voice_key
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let norm = normalize_tts_text(&req.text);
        if norm.is_empty() {
            return Err(LexiGameError::Tts("empty TTS text".to_string()));
        }
        let wpm = (170.0 * req.speech_rate.clamp(0.4, 2.5)).round() as u32;
        let temp_wav = unique_temp_wav_path("espeak");
        let voice = if req.voice_key.trim().is_empty() || req.voice_key.starts_with("espeak_") {
            self.voice.as_str()
        } else {
            req.voice_key.as_str()
        };

        let mut child = Command::new(&self.binary_path)
            .arg("-w")
            .arg(&temp_wav)
            .arg("-s")
            .arg(wpm.to_string())
            .arg("-v")
            .arg(voice)
            .arg("--stdin")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| LexiGameError::Tts(format!("failed to spawn espeak-ng: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(norm.as_bytes())
                .await
                .map_err(|e| LexiGameError::Tts(format!("espeak-ng stdin write failed: {e}")))?;
        }

        let out = child
            .wait_with_output()
            .await
            .map_err(|e| LexiGameError::Tts(format!("espeak-ng wait failed: {e}")))?;

        let wav_bytes = std::fs::read(&temp_wav);
        let _ = std::fs::remove_file(&temp_wav);

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(LexiGameError::Tts(format!(
                "espeak-ng exited with {}: {}",
                out.status, err
            )));
        }

        let bytes = wav_bytes?;
        let duration_ms = parse_wav_duration_ms(&bytes);
        Ok(TtsAudioClip {
            cache_key: tts_cache_hash(&norm, req.speech_rate),
            format: AudioFormat::Wav,
            bytes,
            duration_ms,
        })
    }
}

/// Optional `piper` neural VITS binary subprocess TTS provider (`nlp-and-translation.md` §4.2).
#[derive(Debug, Clone)]
pub struct PiperTtsProvider {
    pub binary_path: PathBuf,
    pub model_path: PathBuf,
    pub voice_key: String,
}

impl PiperTtsProvider {
    pub fn new(
        binary_path: impl Into<PathBuf>,
        model_path: impl Into<PathBuf>,
        voice_key: impl Into<String>,
    ) -> Self {
        Self {
            binary_path: binary_path.into(),
            model_path: model_path.into(),
            voice_key: voice_key.into(),
        }
    }

    pub fn is_available(&self) -> bool {
        binary_exists(&self.binary_path) && self.model_path.is_file()
    }
}

#[async_trait]
impl TtsProvider for PiperTtsProvider {
    fn provider_id(&self) -> &str {
        "piper-cli"
    }

    fn voice_key(&self) -> &str {
        &self.voice_key
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let norm = normalize_tts_text(&req.text);
        if norm.is_empty() {
            return Err(LexiGameError::Tts("empty TTS text".to_string()));
        }
        if !self.model_path.is_file() {
            return Err(LexiGameError::Tts(format!(
                "piper voice model not found at {}",
                self.model_path.display()
            )));
        }

        let length_scale = (1.0 / req.speech_rate.clamp(0.4, 2.5)).clamp(0.4, 2.5);
        let temp_wav = unique_temp_wav_path("piper");

        let mut child = Command::new(&self.binary_path)
            .arg("--model")
            .arg(&self.model_path)
            .arg("--output_file")
            .arg(&temp_wav)
            .arg("--length_scale")
            .arg(format!("{length_scale:.2}"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| LexiGameError::Tts(format!("failed to spawn piper: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(norm.as_bytes())
                .await
                .map_err(|e| LexiGameError::Tts(format!("piper stdin write failed: {e}")))?;
        }

        let out = child
            .wait_with_output()
            .await
            .map_err(|e| LexiGameError::Tts(format!("piper wait failed: {e}")))?;

        let wav_bytes = std::fs::read(&temp_wav);
        let _ = std::fs::remove_file(&temp_wav);

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(LexiGameError::Tts(format!(
                "piper exited with {}: {}",
                out.status, err
            )));
        }

        let bytes = wav_bytes?;
        let duration_ms = parse_wav_duration_ms(&bytes);
        Ok(TtsAudioClip {
            cache_key: tts_cache_hash(&norm, req.speech_rate),
            format: AudioFormat::Wav,
            bytes,
            duration_ms,
        })
    }
}

/// Checks whether `spd-say` (`speech-dispatcher`) is installed on Linux.
pub fn is_spd_say_available() -> bool {
    binary_exists(Path::new("spd-say"))
}

/// Speaks text directly through Linux `spd-say` (`speech-dispatcher`) when live playback without
/// WAV caching is desired as an emergency fallback.
pub async fn speak_live_via_spd_say(text: &str, speech_rate: f32) -> Result<()> {
    let norm = normalize_tts_text(text);
    if norm.is_empty() {
        return Ok(());
    }
    let rate_arg = (((speech_rate.clamp(0.4, 2.0) - 1.0) * 100.0).round() as i32).clamp(-100, 100);
    let status = Command::new("spd-say")
        .arg("-w")
        .arg("-l")
        .arg("en")
        .arg("-r")
        .arg(rate_arg.to_string())
        .arg(&norm)
        .status()
        .await
        .map_err(|e| LexiGameError::Tts(format!("failed to execute spd-say: {e}")))?;
    if !status.success() {
        return Err(LexiGameError::Tts(format!(
            "spd-say exited with status {status}"
        )));
    }
    Ok(())
}

/// Composite Linux local WAV provider preferring `piper` (when installed & configured) then `espeak-ng`.
#[derive(Debug, Clone, Default)]
pub struct LinuxLocalTtsProvider {
    pub piper: Option<PiperTtsProvider>,
    pub espeak: EspeakNgTtsProvider,
}

#[async_trait]
impl TtsProvider for LinuxLocalTtsProvider {
    fn provider_id(&self) -> &str {
        if self
            .piper
            .as_ref()
            .is_some_and(PiperTtsProvider::is_available)
        {
            "piper-cli"
        } else {
            "espeak-ng-cli"
        }
    }

    fn voice_key(&self) -> &str {
        if let Some(ref p) = self.piper {
            if p.is_available() {
                return p.voice_key();
            }
        }
        self.espeak.voice_key()
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        if let Some(ref piper) = self.piper {
            if piper.is_available() {
                if let Ok(clip) = piper.synthesize(req).await {
                    return Ok(clip);
                }
            }
        }
        if self.espeak.is_available() {
            return self.espeak.synthesize(req).await;
        }
        Err(LexiGameError::Tts(
            "no local WAV TTS binary available (piper / espeak-ng not found on PATH)".to_string(),
        ))
    }
}

/// Windows 10/11 native offline WinRT `Windows.Media.SpeechSynthesis.SpeechSynthesizer` provider.
#[cfg(target_os = "windows")]
#[derive(Debug, Clone)]
pub struct WinRtTtsProvider {
    pub voice_key: String,
}

#[cfg(target_os = "windows")]
impl Default for WinRtTtsProvider {
    fn default() -> Self {
        Self {
            voice_key: "winrt_default".to_string(),
        }
    }
}

#[cfg(target_os = "windows")]
#[async_trait]
impl TtsProvider for WinRtTtsProvider {
    fn provider_id(&self) -> &str {
        "winrt-speech-synthesis"
    }

    fn voice_key(&self) -> &str {
        &self.voice_key
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let norm = normalize_tts_text(&req.text);
        if norm.is_empty() {
            return Err(LexiGameError::Tts("empty TTS text".to_string()));
        }
        let rate = req.speech_rate.clamp(0.5, 2.5) as f64;
        let requested_voice = req.voice_key.clone();
        let bytes = tokio::task::spawn_blocking(move || {
            synthesize_winrt_wav(&norm, rate, &requested_voice)
        })
        .await
        .map_err(|e| LexiGameError::Tts(format!("WinRT TTS join error: {e}")))??;

        let duration_ms = parse_wav_duration_ms(&bytes);
        Ok(TtsAudioClip {
            cache_key: tts_cache_hash(&req.text, req.speech_rate),
            format: AudioFormat::Wav,
            bytes,
            duration_ms,
        })
    }
}

#[cfg(target_os = "windows")]
fn synthesize_winrt_wav(text: &str, speech_rate: f64, requested_voice: &str) -> Result<Vec<u8>> {
    use windows::core::HSTRING;
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let synth = SpeechSynthesizer::new()
        .map_err(|e| LexiGameError::Tts(format!("SpeechSynthesizer::new failed: {e}")))?;

    if !requested_voice.trim().is_empty() && requested_voice != "winrt_default" {
        if let Ok(voices) = SpeechSynthesizer::AllVoices() {
            let count = voices.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(v) = voices.GetAt(i) {
                    let id_str = v.Id().map(|s| s.to_string_lossy()).unwrap_or_default();
                    let name_str = v
                        .DisplayName()
                        .map(|s| s.to_string_lossy())
                        .unwrap_or_default();
                    if id_str == requested_voice || name_str.eq_ignore_ascii_case(requested_voice) {
                        let _ = synth.SetVoice(&v);
                        break;
                    }
                }
            }
        }
    }

    if let Ok(opts) = synth.Options() {
        let _ = opts.SetSpeakingRate(speech_rate);
    }

    let htext = HSTRING::from(text);
    let stream = synth
        .SynthesizeTextToStreamAsync(&htext)
        .map_err(|e| LexiGameError::Tts(format!("SynthesizeTextToStreamAsync failed: {e}")))?
        .join()
        .map_err(|e| LexiGameError::Tts(format!("WinRT synthesis await failed: {e}")))?;

    let size = stream
        .Size()
        .map_err(|e| LexiGameError::Tts(format!("SpeechSynthesisStream::Size failed: {e}")))?;
    if size == 0 || size > (u32::MAX as u64) {
        return Err(LexiGameError::Tts(format!(
            "invalid WinRT audio stream size: {size}"
        )));
    }
    let size_u32 = size as u32;
    let input = stream
        .GetInputStreamAt(0)
        .map_err(|e| LexiGameError::Tts(format!("GetInputStreamAt failed: {e}")))?;
    let reader = DataReader::CreateDataReader(&input)
        .map_err(|e| LexiGameError::Tts(format!("CreateDataReader failed: {e}")))?;
    reader
        .LoadAsync(size_u32)
        .map_err(|e| LexiGameError::Tts(format!("DataReader::LoadAsync failed: {e}")))?
        .join()
        .map_err(|e| LexiGameError::Tts(format!("DataReader load join failed: {e}")))?;

    let mut buf = vec![0u8; size_u32 as usize];
    reader
        .ReadBytes(&mut buf)
        .map_err(|e| LexiGameError::Tts(format!("DataReader::ReadBytes failed: {e}")))?;
    Ok(buf)
}

/// Configuration for [`OpenAiTtsProvider`] (`/v1/audio/speech`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiTtsConfig {
    pub endpoint: String,
    pub model: String,
    pub voice: String,
    pub api_key: String,
    pub format: AudioFormat,
    pub timeout_secs: u64,
}

impl Default for OpenAiTtsConfig {
    fn default() -> Self {
        Self {
            endpoint: "https://api.openai.com/v1/audio/speech".to_string(),
            model: "gpt-4o-mini-tts".to_string(),
            voice: "alloy".to_string(),
            api_key: String::new(),
            format: AudioFormat::Opus,
            timeout_secs: 20,
        }
    }
}

/// Optional cloud OpenAI-compatible TTS HTTP provider over `reqwest 0.12` (`rustls-tls`).
pub struct OpenAiTtsProvider {
    config: OpenAiTtsConfig,
    client: Client,
    voice_key: String,
}

impl OpenAiTtsProvider {
    pub fn new(config: OpenAiTtsConfig) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .build()
            .map_err(|e| LexiGameError::Tts(format!("failed to build TTS HTTP client: {e}")))?;
        let voice_key = format!("openai_{}", config.voice.trim());
        Ok(Self {
            config,
            client,
            voice_key,
        })
    }

    pub fn resolved_endpoint_url(&self) -> String {
        let trimmed = self.config.endpoint.trim().trim_end_matches('/');
        if trimmed.ends_with("/audio/speech") {
            trimmed.to_string()
        } else if trimmed.ends_with("/v1") {
            format!("{trimmed}/audio/speech")
        } else {
            format!("{trimmed}/v1/audio/speech")
        }
    }

    pub fn build_request_body(&self, req: &TtsSynthesisRequest) -> serde_json::Value {
        let voice = if req.voice_key.trim().is_empty() || req.voice_key.starts_with("openai_") {
            self.config.voice.as_str()
        } else {
            req.voice_key.as_str()
        };
        json!({
            "model": self.config.model,
            "input": normalize_tts_text(&req.text),
            "voice": voice,
            "speed": req.speech_rate.clamp(0.25, 4.0),
            "response_format": format_extension(self.config.format),
        })
    }
}

#[async_trait]
impl TtsProvider for OpenAiTtsProvider {
    fn provider_id(&self) -> &str {
        "openai-tts"
    }

    fn voice_key(&self) -> &str {
        &self.voice_key
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let norm = normalize_tts_text(&req.text);
        if norm.is_empty() {
            return Err(LexiGameError::Tts("empty TTS text".to_string()));
        }
        let url = self.resolved_endpoint_url();
        let body = self.build_request_body(req);
        let mut http_req = self.client.post(&url).json(&body);
        if !self.config.api_key.trim().is_empty() {
            http_req = http_req.bearer_auth(self.config.api_key.trim());
        }
        let resp = http_req
            .send()
            .await
            .map_err(|e| LexiGameError::Tts(format!("TTS HTTP error: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let err_txt = resp.text().await.unwrap_or_default();
            return Err(LexiGameError::Tts(format!(
                "TTS endpoint returned HTTP {status}: {err_txt}"
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| LexiGameError::Tts(format!("TTS response read error: {e}")))?
            .to_vec();
        let duration_ms = match self.config.format {
            AudioFormat::Wav => parse_wav_duration_ms(&bytes),
            AudioFormat::Opus => None,
        };
        Ok(TtsAudioClip {
            cache_key: tts_cache_hash(&norm, req.speech_rate),
            format: self.config.format,
            bytes,
            duration_ms,
        })
    }
}

/// Deterministic in-memory mock TTS provider for offline unit/integration testing.
#[derive(Debug, Clone)]
pub struct MockTtsProvider {
    voice_key: String,
    synthesis_calls: Arc<AtomicUsize>,
}

impl Default for MockTtsProvider {
    fn default() -> Self {
        Self::new("mock_en_us")
    }
}

impl MockTtsProvider {
    pub fn new(voice_key: impl Into<String>) -> Self {
        Self {
            voice_key: voice_key.into(),
            synthesis_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn synthesis_count(&self) -> usize {
        self.synthesis_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl TtsProvider for MockTtsProvider {
    fn provider_id(&self) -> &str {
        "mock-tts"
    }

    fn voice_key(&self) -> &str {
        &self.voice_key
    }

    async fn synthesize(&self, req: &TtsSynthesisRequest) -> Result<TtsAudioClip> {
        let norm = normalize_tts_text(&req.text);
        if norm.is_empty() {
            return Err(LexiGameError::Tts("empty TTS text".to_string()));
        }
        self.synthesis_calls.fetch_add(1, Ordering::SeqCst);
        let duration_ms = ((norm.split_whitespace().count() as u32) * 280).clamp(240, 5000);
        let bytes = generate_pcm_wav(440.0, duration_ms, 16_000);
        Ok(TtsAudioClip {
            cache_key: tts_cache_hash(&norm, req.speech_rate),
            format: AudioFormat::Wav,
            bytes,
            duration_ms: Some(duration_ms),
        })
    }
}

/// Parses RIFF PCM WAV duration in milliseconds from header bytes.
pub fn parse_wav_duration_ms(bytes: &[u8]) -> Option<u32> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut byte_rate = 0u32;
    let mut data_size = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_sz = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?);
        let payload_start = offset + 8;
        if chunk_id == b"fmt " && payload_start + 12 <= bytes.len() {
            byte_rate = u32::from_le_bytes(
                bytes[payload_start + 8..payload_start + 12]
                    .try_into()
                    .ok()?,
            );
        } else if chunk_id == b"data" {
            let actual = (chunk_sz as usize).min(bytes.len().saturating_sub(payload_start));
            data_size = Some(actual as u32);
            break;
        }
        let step = 8usize + chunk_sz as usize + ((chunk_sz as usize) & 1);
        offset = offset.saturating_add(step);
    }

    let ds = data_size?;
    if byte_rate == 0 {
        return None;
    }
    Some(((ds as u64 * 1000) / byte_rate as u64) as u32)
}

/// Generates a clean mono 16-bit PCM RIFF WAV clip (used by mock/test synthesis).
pub fn generate_pcm_wav(freq_hz: f32, duration_ms: u32, sample_rate: u32) -> Vec<u8> {
    let total_samples = ((sample_rate as u64 * duration_ms as u64) / 1000) as usize;
    let data_bytes = (total_samples * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = sample_rate * 2;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    let two_pi = std::f32::consts::TAU;
    for i in 0..total_samples {
        let t = i as f32 / sample_rate as f32;
        let sample = ((two_pi * freq_hz * t).sin() * 4000.0) as i16;
        buf.extend_from_slice(&sample.to_le_bytes());
    }
    buf
}

fn format_extension(fmt: AudioFormat) -> &'static str {
    match fmt {
        AudioFormat::Wav => "wav",
        AudioFormat::Opus => "opus",
    }
}

fn binary_exists(bin: &Path) -> bool {
    if bin.components().count() > 1 {
        return bin.is_file();
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
        #[cfg(target_os = "windows")]
        {
            if candidate.with_extension("exe").is_file() {
                return true;
            }
        }
        false
    })
}

fn unique_temp_wav_path(prefix: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "lexigame_tts_{prefix}_{}_{}.wav",
        std::process::id(),
        seq
    ))
}

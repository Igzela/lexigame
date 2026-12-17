//! Cross-platform audio sinks (`LinuxCliAudioSink` default on Linux;
//! `NativeRodioAudioSink` behind `native-audio` for Windows & optional Linux CI).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use lexigame_types::{AudioSink, LexiGameError, Result};
use parking_lot::Mutex;

/// Ordered preference of Linux CLI audio playback binaries (`verification-and-synthesis.md` §3).
pub const LINUX_CLI_PLAYERS: [&str; 4] = ["pw-play", "paplay", "aplay", "gst-launch-1.0"];

/// Ordered fallback CLI TTS speech tools (`espeak-ng` -> `spd-say`).
pub const LINUX_CLI_TTS_FALLBACKS: [&str; 2] = ["espeak-ng", "spd-say"];

static TEMP_WAV_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Abstraction for probing executable presence on `PATH` (injectable for offline tests).
pub trait BinaryProbe: Send + Sync {
    fn find_binary(&self, name: &str) -> Option<PathBuf>;
}

/// Real `PATH` filesystem binary probe.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemPathProbe;

impl BinaryProbe for SystemPathProbe {
    fn find_binary(&self, name: &str) -> Option<PathBuf> {
        let paths = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }
}

/// Probes the first available Linux CLI audio player on `PATH`.
pub fn probe_first_cli_player() -> Option<String> {
    probe_first_cli_player_with(&SystemPathProbe)
}

/// Probes the first available Linux CLI audio player using a custom [`BinaryProbe`].
pub fn probe_first_cli_player_with(probe: &dyn BinaryProbe) -> Option<String> {
    LINUX_CLI_PLAYERS
        .iter()
        .find(|&&bin| probe.find_binary(bin).is_some())
        .map(|&bin| bin.to_string())
}

/// Probes the first available Linux CLI TTS fallback (`espeak-ng` -> `spd-say`).
pub fn probe_first_cli_tts_with(probe: &dyn BinaryProbe) -> Option<String> {
    LINUX_CLI_TTS_FALLBACKS
        .iter()
        .find(|&&bin| probe.find_binary(bin).is_some())
        .map(|&bin| bin.to_string())
}

/// Selected CLI audio backend kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliPlayerKind {
    PwPlay,
    Paplay,
    Aplay,
    GstLaunch,
}

impl CliPlayerKind {
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::PwPlay => "pw-play",
            Self::Paplay => "paplay",
            Self::Aplay => "aplay",
            Self::GstLaunch => "gst-launch-1.0",
        }
    }

    pub fn from_binary_name(name: &str) -> Option<Self> {
        match name {
            "pw-play" => Some(Self::PwPlay),
            "paplay" => Some(Self::Paplay),
            "aplay" => Some(Self::Aplay),
            "gst-launch-1.0" => Some(Self::GstLaunch),
            _ => None,
        }
    }

    /// Formats deterministic CLI arguments for playing `path` at `volume` (`0.0..=1.5`) and `rate`.
    pub fn build_args(self, path: &Path, volume: f32, rate: f32) -> Vec<String> {
        let clamped_vol = volume.clamp(0.0, 1.5);
        let path_str = path.to_string_lossy().into_owned();
        match self {
            Self::PwPlay => {
                let mut args = vec!["--volume".to_string(), format!("{clamped_vol:.2}")];
                if (rate - 1.0).abs() > 0.05 {
                    args.push("--rate".to_string());
                    args.push(((48_000.0 * rate.clamp(0.5, 2.0)).round() as u32).to_string());
                }
                args.push(path_str);
                args
            }
            Self::Paplay => {
                let pa_vol = ((clamped_vol * 65536.0).round() as u32).min(98304);
                vec![format!("--volume={pa_vol}"), path_str]
            }
            Self::Aplay => vec!["-q".to_string(), path_str],
            Self::GstLaunch => {
                let uri = format!("file://{}", path_str);
                vec![
                    "-q".to_string(),
                    "playbin".to_string(),
                    format!("uri={uri}"),
                    format!("volume={clamped_vol:.2}"),
                ]
            }
        }
    }
}

/// Builds CLI arguments for `espeak-ng` or `spd-say` fallback TTS synthesis.
pub fn build_cli_tts_args(tool: &str, text: &str, rate: f32) -> Option<Vec<String>> {
    let clamped_rate = rate.clamp(0.5, 2.0);
    match tool {
        "espeak-ng" => {
            let wpm = (175.0 * clamped_rate).round() as u32;
            Some(vec!["-s".to_string(), wpm.to_string(), text.to_string()])
        }
        "spd-say" => {
            let pct = ((clamped_rate - 1.0) * 100.0).round().clamp(-100.0, 100.0) as i32;
            Some(vec!["-r".to_string(), pct.to_string(), text.to_string()])
        }
        _ => None,
    }
}

/// Linux default CLI audio sink requiring zero `alsa-sys` / `libpulse-devel` build headers.
#[derive(Debug)]
pub struct LinuxCliAudioSink {
    player: Option<(CliPlayerKind, PathBuf)>,
    tts_fallback: Option<(String, PathBuf)>,
    active_child: Arc<Mutex<Option<Child>>>,
}

impl LinuxCliAudioSink {
    /// Probes the host `PATH` in priority order (`pw-play` -> `paplay` -> `aplay` -> `gst-launch-1.0`).
    pub fn detect() -> Self {
        Self::detect_with(&SystemPathProbe)
    }

    /// Probes using a custom [`BinaryProbe`] (useful for deterministic unit tests).
    pub fn detect_with(probe: &dyn BinaryProbe) -> Self {
        let player = LINUX_CLI_PLAYERS.iter().find_map(|&name| {
            let path = probe.find_binary(name)?;
            let kind = CliPlayerKind::from_binary_name(name)?;
            Some((kind, path))
        });
        let tts_fallback = LINUX_CLI_TTS_FALLBACKS.iter().find_map(|&name| {
            let path = probe.find_binary(name)?;
            Some((name.to_string(), path))
        });
        Self {
            player,
            tts_fallback,
            active_child: Arc::new(Mutex::new(None)),
        }
    }

    /// Returns the detected primary CLI player kind, if any.
    pub fn detected_player(&self) -> Option<CliPlayerKind> {
        self.player.as_ref().map(|(kind, _)| *kind)
    }

    /// Returns the detected fallback CLI TTS binary (`espeak-ng` or `spd-say`), if any.
    pub fn detected_tts_fallback(&self) -> Option<&str> {
        self.tts_fallback.as_ref().map(|(name, _)| name.as_str())
    }

    /// Emergency CLI TTS playback fallback using `espeak-ng` or `spd-say`.
    pub async fn speak_text_fallback(&self, text: &str, rate: f32) -> Result<()> {
        let (tool, bin_path) = self.tts_fallback.as_ref().ok_or_else(|| {
            LexiGameError::Audio("no Linux CLI TTS fallback (espeak-ng/spd-say) found".into())
        })?;
        let args = build_cli_tts_args(tool, text, rate)
            .ok_or_else(|| LexiGameError::Audio(format!("unsupported TTS tool: {tool}")))?;
        self.spawn_and_track(bin_path.clone(), args).await
    }

    async fn spawn_and_track(&self, bin_path: PathBuf, args: Vec<String>) -> Result<()> {
        self.stop()?;
        let child = Command::new(&bin_path)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                LexiGameError::Audio(format!(
                    "failed to spawn audio command {}: {e}",
                    bin_path.display()
                ))
            })?;

        *self.active_child.lock() = Some(child);
        let active_ref = Arc::clone(&self.active_child);

        tokio::task::spawn_blocking(move || loop {
            let exited = {
                let mut guard = active_ref.lock();
                let Some(child) = guard.as_mut() else {
                    break;
                };
                match child.try_wait() {
                    Ok(Some(_status)) => {
                        *guard = None;
                        true
                    }
                    Ok(None) => false,
                    Err(_) => {
                        *guard = None;
                        true
                    }
                }
            };
            if exited {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        })
        .await
        .map_err(|e| LexiGameError::Audio(format!("audio wait task panicked: {e}")))?;

        Ok(())
    }
}

#[async_trait]
impl AudioSink for LinuxCliAudioSink {
    fn backend_name(&self) -> &'static str {
        self.player
            .as_ref()
            .map(|(k, _)| k.binary_name())
            .unwrap_or("linux_cli_none")
    }

    async fn play_file(&self, path: &Path, volume: f32, rate: f32) -> Result<()> {
        let (kind, bin_path) = self.player.as_ref().ok_or_else(|| {
            LexiGameError::Audio(
                "no Linux CLI audio player found (tried pw-play, paplay, aplay, gst-launch-1.0)"
                    .into(),
            )
        })?;
        if !path.is_file() {
            return Err(LexiGameError::Audio(format!(
                "audio file does not exist: {}",
                path.display()
            )));
        }
        let args = kind.build_args(path, volume, rate);
        self.spawn_and_track(bin_path.clone(), args).await
    }

    async fn play_pcm_wav(&self, wav_bytes: &[u8], volume: f32) -> Result<()> {
        let seq = TEMP_WAV_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path =
            std::env::temp_dir().join(format!("lexigame-tts-{}-{seq}.wav", std::process::id()));
        std::fs::write(&temp_path, wav_bytes)?;
        let res = self.play_file(&temp_path, volume, 1.0).await;
        let _ = std::fs::remove_file(&temp_path);
        res
    }

    fn stop(&self) -> Result<()> {
        if let Some(mut child) = self.active_child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(())
    }
}

#[cfg(feature = "native-audio")]
pub mod native_rodio {
    use std::fs::File;
    use std::io::{BufReader, Cursor};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Sender};

    use async_trait::async_trait;
    use lexigame_types::{AudioSink, LexiGameError, Result};
    use rodio::{Decoder, DeviceSinkBuilder, Player};

    enum AudioCommand {
        PlayFile {
            path: PathBuf,
            volume: f32,
            rate: f32,
            done: tokio::sync::oneshot::Sender<Result<()>>,
        },
        PlayWav {
            bytes: Vec<u8>,
            volume: f32,
            done: tokio::sync::oneshot::Sender<Result<()>>,
        },
        Stop,
    }

    /// Native `rodio 0.23` + `cpal 0.18` audio sink (WASAPI Shared on Windows,
    /// ALSA/PipeWire when `native-audio` feature is explicitly enabled on Linux).
    pub struct NativeRodioAudioSink {
        tx: Sender<AudioCommand>,
    }

    impl NativeRodioAudioSink {
        /// Starts a dedicated audio worker owning `MixerDeviceSink` + `Player`.
        pub fn new() -> Result<Self> {
            let (tx, rx) = mpsc::channel::<AudioCommand>();
            let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);

            std::thread::Builder::new()
                .name("lexigame-rodio".into())
                .spawn(move || {
                    let mut device_sink = match DeviceSinkBuilder::open_default_sink() {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = init_tx.send(Err(LexiGameError::Audio(format!(
                                "failed to open default rodio device sink: {e}"
                            ))));
                            return;
                        }
                    };
                    device_sink.log_on_drop(false);
                    let player = Player::connect_new(device_sink.mixer());
                    let _ = init_tx.send(Ok(()));

                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            AudioCommand::PlayFile {
                                path,
                                volume,
                                rate,
                                done,
                            } => {
                                let res = (|| {
                                    let file = File::open(&path)?;
                                    let decoder =
                                        Decoder::try_from(BufReader::new(file)).map_err(|e| {
                                            LexiGameError::Audio(format!(
                                                "rodio decode error for {}: {e}",
                                                path.display()
                                            ))
                                        })?;
                                    player.stop();
                                    player.set_volume(volume.clamp(0.0, 1.5));
                                    player.set_speed(rate.clamp(0.5, 2.0));
                                    player.append(decoder);
                                    player.play();
                                    player.sleep_until_end();
                                    Ok(())
                                })();
                                let _ = done.send(res);
                            }
                            AudioCommand::PlayWav {
                                bytes,
                                volume,
                                done,
                            } => {
                                let res = (|| {
                                    let decoder =
                                        Decoder::try_from(Cursor::new(bytes)).map_err(|e| {
                                            LexiGameError::Audio(format!(
                                                "rodio WAV decode error: {e}"
                                            ))
                                        })?;
                                    player.stop();
                                    player.set_volume(volume.clamp(0.0, 1.5));
                                    player.set_speed(1.0);
                                    player.append(decoder);
                                    player.play();
                                    player.sleep_until_end();
                                    Ok(())
                                })();
                                let _ = done.send(res);
                            }
                            AudioCommand::Stop => {
                                player.stop();
                            }
                        }
                    }
                })
                .map_err(|e| LexiGameError::Audio(format!("failed to spawn rodio thread: {e}")))?;

            init_rx.recv().map_err(|_| {
                LexiGameError::Audio("rodio audio thread exited during startup".into())
            })??;

            Ok(Self { tx })
        }
    }

    #[async_trait]
    impl AudioSink for NativeRodioAudioSink {
        fn backend_name(&self) -> &'static str {
            if cfg!(target_os = "windows") {
                "rodio_cpal_wasapi"
            } else {
                "rodio_cpal"
            }
        }

        async fn play_file(&self, path: &Path, volume: f32, rate: f32) -> Result<()> {
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            self.tx
                .send(AudioCommand::PlayFile {
                    path: path.to_path_buf(),
                    volume,
                    rate,
                    done: done_tx,
                })
                .map_err(|_| LexiGameError::Audio("rodio worker stopped".into()))?;
            done_rx
                .await
                .map_err(|_| LexiGameError::Audio("rodio playback cancelled".into()))?
        }

        async fn play_pcm_wav(&self, wav_bytes: &[u8], volume: f32) -> Result<()> {
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            self.tx
                .send(AudioCommand::PlayWav {
                    bytes: wav_bytes.to_vec(),
                    volume,
                    done: done_tx,
                })
                .map_err(|_| LexiGameError::Audio("rodio worker stopped".into()))?;
            done_rx
                .await
                .map_err(|_| LexiGameError::Audio("rodio playback cancelled".into()))?
        }

        fn stop(&self) -> Result<()> {
            let _ = self.tx.send(AudioCommand::Stop);
            Ok(())
        }
    }
}

#[cfg(feature = "native-audio")]
pub use native_rodio::NativeRodioAudioSink;

/// Creates the platform-default [`AudioSink`].
pub fn create_audio_sink() -> Result<Box<dyn AudioSink>> {
    #[cfg(all(target_os = "windows", feature = "native-audio"))]
    {
        Ok(Box::new(NativeRodioAudioSink::new()?))
    }

    #[cfg(all(target_os = "windows", not(feature = "native-audio")))]
    {
        Err(LexiGameError::Unsupported(
            "Windows audio playback requires the `native-audio` feature".into(),
        ))
    }

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(feature = "native-audio")]
        {
            match NativeRodioAudioSink::new() {
                Ok(sink) => return Ok(Box::new(sink)),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "native-audio init failed, falling back to LinuxCliAudioSink"
                    );
                }
            }
        }
        Ok(Box::new(LinuxCliAudioSink::detect()))
    }
}

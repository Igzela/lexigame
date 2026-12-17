//! LexiGame application integration core (`config`, `pipeline`, `runtime`).

pub mod config;
pub mod pipeline;
pub mod runtime;

pub use config::{
    AppArgs, AppConfig, GameProfileEntry, LlmConfig, OnboardingNotice, OnboardingState,
    ResolvedRuntimeEnv, TtsConfig, VlmOcrConfig,
};
pub use pipeline::{AppPipeline, PipelineOptions, WatchProcessResult};
pub use runtime::{run_headless_smoke, run_runtime, HeadlessSmokeReport};

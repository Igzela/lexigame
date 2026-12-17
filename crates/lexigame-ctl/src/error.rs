use std::path::PathBuf;

use lexigame_types::CtlCommand;
use serde::Serialize;
use thiserror::Error;

/// Process exit codes returned by `lexigame-ctl`.
pub mod exit_codes {
    pub const SUCCESS: i32 = 0;
    pub const USAGE: i32 = 2;
    pub const DAEMON_NOT_RUNNING: i32 = 3;
    pub const TIMEOUT: i32 = 4;
    pub const COMMAND_REJECTED: i32 = 5;
    pub const IPC_ERROR: i32 = 6;
}

/// Structured error diagnostics returned by `lexigame-ctl`.
#[derive(Debug, Error)]
pub enum CtlError {
    #[error("invalid IPC socket/pipe path: must not be empty")]
    InvalidSocketPath,

    #[error("LexiGame daemon is not running at {endpoint}: {reason}")]
    DaemonNotRunning { endpoint: PathBuf, reason: String },

    #[error("permission denied accessing LexiGame IPC endpoint {endpoint}: {reason}")]
    PermissionDenied { endpoint: PathBuf, reason: String },

    #[error("timed out after {timeout_ms} ms waiting for LexiGame daemon at {endpoint}")]
    Timeout { endpoint: PathBuf, timeout_ms: u64 },

    #[error("LexiGame daemon at {endpoint} rejected command '{command:?}': {reason}")]
    CommandRejected {
        endpoint: PathBuf,
        command: CtlCommand,
        reason: String,
    },

    #[error("LexiGame daemon at {endpoint} closed IPC connection without a response")]
    EmptyResponse { endpoint: PathBuf },

    #[error("malformed IPC acknowledgement from {endpoint} ({reason}): {raw:?}")]
    MalformedAck {
        endpoint: PathBuf,
        raw: String,
        reason: String,
    },

    #[error("IPC transport is unsupported on this OS for endpoint {endpoint}")]
    UnsupportedPlatform { endpoint: PathBuf },

    #[error("IPC I/O error on {endpoint}: {source}")]
    Io {
        endpoint: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("IPC JSON serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

impl CtlError {
    /// Returns the non-zero process exit code associated with this error.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::InvalidSocketPath => exit_codes::USAGE,
            Self::DaemonNotRunning { .. } => exit_codes::DAEMON_NOT_RUNNING,
            Self::Timeout { .. } => exit_codes::TIMEOUT,
            Self::CommandRejected { .. } => exit_codes::COMMAND_REJECTED,
            Self::PermissionDenied { .. }
            | Self::EmptyResponse { .. }
            | Self::MalformedAck { .. }
            | Self::UnsupportedPlatform { .. }
            | Self::Io { .. }
            | Self::Serialization(_) => exit_codes::IPC_ERROR,
        }
    }

    /// Stable machine-readable error code for `--json` failure output.
    pub fn code_str(&self) -> &'static str {
        match self {
            Self::InvalidSocketPath => "invalid_socket_path",
            Self::DaemonNotRunning { .. } => "daemon_not_running",
            Self::PermissionDenied { .. } => "permission_denied",
            Self::Timeout { .. } => "timeout",
            Self::CommandRejected { .. } => "command_rejected",
            Self::EmptyResponse { .. } => "empty_response",
            Self::MalformedAck { .. } => "malformed_ack",
            Self::UnsupportedPlatform { .. } => "unsupported_platform",
            Self::Io { .. } => "ipc_io_error",
            Self::Serialization(_) => "serialization_error",
        }
    }

    /// Optional endpoint involved in the failure.
    pub fn endpoint(&self) -> Option<&PathBuf> {
        match self {
            Self::DaemonNotRunning { endpoint, .. }
            | Self::PermissionDenied { endpoint, .. }
            | Self::Timeout { endpoint, .. }
            | Self::CommandRejected { endpoint, .. }
            | Self::EmptyResponse { endpoint }
            | Self::MalformedAck { endpoint, .. }
            | Self::UnsupportedPlatform { endpoint }
            | Self::Io { endpoint, .. } => Some(endpoint),
            Self::InvalidSocketPath | Self::Serialization(_) => None,
        }
    }

    /// Actionable troubleshooting hint for human and `--json` diagnostics.
    pub fn hint(&self) -> &'static str {
        match self {
            Self::InvalidSocketPath => {
                "Pass a non-empty socket/pipe path via --socket <path> or omit it to use the default endpoint."
            }
            Self::DaemonNotRunning { .. } => {
                "Start the LexiGame daemon ('lexigame' or 'lexigame-launch.sh'), or pass --socket <path> / set LEXIGAME_CTL_SOCKET."
            }
            Self::PermissionDenied { .. } => {
                "Verify socket/pipe ownership and ensure lexigame-ctl runs as the same user as the LexiGame daemon."
            }
            Self::Timeout { .. } => {
                "Verify the LexiGame daemon is responsive or increase --timeout-ms."
            }
            Self::CommandRejected { .. } => {
                "Ensure the running LexiGame daemon version supports this command."
            }
            Self::EmptyResponse { .. } | Self::MalformedAck { .. } => {
                "Ensure the endpoint belongs to a compatible LexiGame daemon."
            }
            Self::UnsupportedPlatform { .. } => {
                "Run lexigame-ctl on Linux (UNIX domain sockets) or Windows (named pipes)."
            }
            Self::Io { .. } | Self::Serialization(_) => {
                "Check that the IPC endpoint is reachable and healthy."
            }
        }
    }

    /// Renders a structured JSON diagnostic payload matching `CtlAck`'s `ok: false` convention.
    pub fn to_json_diagnostic(&self, command: Option<CtlCommand>) -> String {
        let payload = JsonErrorDiagnostic {
            ok: false,
            code: self.code_str(),
            command,
            endpoint: self.endpoint().map(|p| p.to_string_lossy().into_owned()),
            error: self.to_string(),
            hint: self.hint(),
        };
        serde_json::to_string(&payload).unwrap_or_else(|_| {
            r#"{"ok":false,"code":"serialization_error","error":"failed to format diagnostic"}"#
                .to_string()
        })
    }
}

#[derive(Serialize)]
struct JsonErrorDiagnostic<'a> {
    ok: bool,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<CtlCommand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    error: String,
    hint: &'a str,
}

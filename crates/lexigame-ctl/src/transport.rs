use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lexigame_types::{CtlAck, CtlCommand, StoragePaths};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::CtlError;

/// Resolves the IPC socket/pipe endpoint from `--socket`, else `$LEXIGAME_CTL_SOCKET` / OS default.
pub fn resolve_endpoint(override_socket: Option<&Path>) -> Result<PathBuf, CtlError> {
    if let Some(path) = override_socket {
        if path.as_os_str().is_empty() {
            return Err(CtlError::InvalidSocketPath);
        }
        return Ok(path.to_path_buf());
    }
    Ok(StoragePaths::default_ctl_endpoint())
}

/// Encodes a [`CtlCommand`] using `lexigame-os/src/ipc.rs`'s newline-terminated JSON framing.
pub fn encode_wire_command(command: CtlCommand) -> Result<Vec<u8>, serde_json::Error> {
    let mut line = serde_json::to_vec(&command)?;
    line.push(b'\n');
    Ok(line)
}

/// Decodes a newline-terminated [`CtlAck`] JSON response line.
pub fn decode_wire_ack(endpoint: &Path, raw: &str) -> Result<CtlAck, CtlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CtlError::EmptyResponse {
            endpoint: endpoint.to_path_buf(),
        });
    }
    serde_json::from_str::<CtlAck>(trimmed).map_err(|err| CtlError::MalformedAck {
        endpoint: endpoint.to_path_buf(),
        raw: trimmed.to_string(),
        reason: err.to_string(),
    })
}

/// Sends a single [`CtlCommand`] to `endpoint` within `timeout` and validates the daemon's [`CtlAck`].
pub async fn send_command(
    endpoint: &Path,
    command: CtlCommand,
    timeout: Duration,
) -> Result<CtlAck, CtlError> {
    let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    let ack = tokio::time::timeout(timeout, connect_and_exchange(endpoint, command))
        .await
        .map_err(|_| CtlError::Timeout {
            endpoint: endpoint.to_path_buf(),
            timeout_ms,
        })??;

    if !ack.ok {
        return Err(CtlError::CommandRejected {
            endpoint: endpoint.to_path_buf(),
            command,
            reason: ack
                .error
                .unwrap_or_else(|| "daemon rejected command without details".to_string()),
        });
    }

    Ok(ack)
}

async fn connect_and_exchange(endpoint: &Path, command: CtlCommand) -> Result<CtlAck, CtlError> {
    #[cfg(unix)]
    {
        let stream = tokio::net::UnixStream::connect(endpoint)
            .await
            .map_err(|err| classify_connect_error(endpoint, err))?;
        exchange_over_stream(endpoint, stream, command).await
    }

    #[cfg(target_os = "windows")]
    {
        // Windows ERROR_PIPE_BUSY (231): pipe server exists but is busy cycling instances.
        const ERROR_PIPE_BUSY: i32 = 231;
        let stream = loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
                Ok(client) => break client,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => return Err(classify_connect_error(endpoint, err)),
            }
        };
        exchange_over_stream(endpoint, stream, command).await
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = command;
        Err(CtlError::UnsupportedPlatform {
            endpoint: endpoint.to_path_buf(),
        })
    }
}

async fn exchange_over_stream<S>(
    endpoint: &Path,
    mut stream: S,
    command: CtlCommand,
) -> Result<CtlAck, CtlError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let payload = encode_wire_command(command)?;
    if let Err(source) = stream.write_all(&payload).await {
        return Err(map_stream_io_error(endpoint, source, true));
    }
    if let Err(source) = stream.flush().await {
        return Err(map_stream_io_error(endpoint, source, true));
    }

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    let read = reader
        .read_line(&mut resp_line)
        .await
        .map_err(|source| map_stream_io_error(endpoint, source, resp_line.trim().is_empty()))?;
    if read == 0 {
        return Err(CtlError::EmptyResponse {
            endpoint: endpoint.to_path_buf(),
        });
    }

    decode_wire_ack(endpoint, &resp_line)
}

fn map_stream_io_error(endpoint: &Path, source: std::io::Error, no_payload: bool) -> CtlError {
    if no_payload
        && matches!(
            source.kind(),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof
        )
    {
        CtlError::EmptyResponse {
            endpoint: endpoint.to_path_buf(),
        }
    } else {
        CtlError::Io {
            endpoint: endpoint.to_path_buf(),
            source,
        }
    }
}

fn classify_connect_error(endpoint: &Path, err: std::io::Error) -> CtlError {
    match err.kind() {
        ErrorKind::NotFound => CtlError::DaemonNotRunning {
            endpoint: endpoint.to_path_buf(),
            reason: "IPC endpoint not found".to_string(),
        },
        ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe => {
            #[cfg(unix)]
            let reason = match std::fs::symlink_metadata(endpoint) {
                Ok(meta) => {
                    use std::os::unix::fs::FileTypeExt;
                    if meta.file_type().is_socket() {
                        "connection refused (stale socket; daemon exited or is not listening)"
                            .to_string()
                    } else {
                        "path exists but is not a listening UNIX domain socket".to_string()
                    }
                }
                Err(_) => err.to_string(),
            };
            #[cfg(not(unix))]
            let reason = err.to_string();

            CtlError::DaemonNotRunning {
                endpoint: endpoint.to_path_buf(),
                reason,
            }
        }
        ErrorKind::PermissionDenied => CtlError::PermissionDenied {
            endpoint: endpoint.to_path_buf(),
            reason: err.to_string(),
        },
        _ => CtlError::Io {
            endpoint: endpoint.to_path_buf(),
            source: err,
        },
    }
}

//! Local `lexigame-ctl` IPC protocol, UNIX domain socket listener (`$LEXIGAME_CTL_SOCKET` /
//! `$XDG_RUNTIME_DIR/lexigame-ctl.sock`), and Windows named pipe listener (`\\.\pipe\lexigame-ctl`).

use std::path::PathBuf;
use std::sync::Arc;

use lexigame_types::{HotkeyAction, LexiGameError, Result, StoragePaths};
use parking_lot::RwLock;
use tokio::sync::mpsc;

pub use lexigame_types::{CtlAck, CtlCommand, CtlWireMessage};

/// Shared status callback queried by the IPC server on `CtlCommand::Status`.
pub type StatusProvider = Arc<dyn Fn() -> String + Send + Sync>;

/// Encodes a [`CtlCommand`] as a newline-terminated JSON line.
pub fn encode_ctl_command(command: CtlCommand) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(&command)?;
    line.push(b'\n');
    Ok(line)
}

/// Encodes a [`HotkeyAction`] as a newline-terminated JSON line (backwards-compatible wrapper).
pub fn encode_ctl_action(action: HotkeyAction) -> Result<Vec<u8>> {
    encode_ctl_command(CtlCommand::from(action))
}

/// Decodes a [`CtlCommand`] from bare JSON (`"snip"`, `"review"`, `"ping"`),
/// `{"action": "..."}`, or `{"command": "..."}`.
pub fn decode_ctl_command(raw: &[u8]) -> Result<CtlCommand> {
    let text = std::str::from_utf8(raw)
        .map_err(|e| LexiGameError::Hotkey(format!("invalid UTF-8 in ctl message: {e}")))?
        .trim();
    if text.is_empty() {
        return Err(LexiGameError::Hotkey("empty ctl message".into()));
    }
    let parsed: CtlWireMessage = serde_json::from_str(text)?;
    Ok(parsed.into_command())
}

/// Decodes a [`HotkeyAction`] from a wire payload (returns an error for non-hotkey
/// daemon commands such as `ping`/`status`/`quit`/`review`).
pub fn decode_ctl_action(raw: &[u8]) -> Result<HotkeyAction> {
    let cmd = decode_ctl_command(raw)?;
    cmd.as_hotkey_action()
        .ok_or_else(|| LexiGameError::Hotkey(format!("ctl command {cmd:?} is not a HotkeyAction")))
}

/// Resolves the canonical `lexigame-ctl` socket / named-pipe endpoint.
pub fn resolve_ctl_endpoint() -> PathBuf {
    StoragePaths::default_ctl_endpoint()
}

fn build_success_ack(cmd: CtlCommand, status_fn: Option<&StatusProvider>) -> CtlAck {
    let status = match cmd {
        CtlCommand::Ping => Some("pong".to_string()),
        CtlCommand::Status => Some(
            status_fn
                .map(|f| f())
                .unwrap_or_else(|| "running".to_string()),
        ),
        CtlCommand::Review | CtlCommand::Quit => Some("accepted".to_string()),
        _ => None,
    };
    CtlAck {
        ok: true,
        command: Some(cmd),
        action: cmd.as_hotkey_action(),
        status,
        error: None,
    }
}

#[cfg(unix)]
pub mod unix_uds {
    use std::os::unix::fs::FileTypeExt;
    use std::path::Path;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::task::JoinHandle;

    use super::*;

    /// Asynchronous UNIX domain socket listener receiving `lexigame-ctl` [`CtlCommand`]s.
    pub struct UdsCtlServer {
        socket_path: PathBuf,
        rx: mpsc::UnboundedReceiver<CtlCommand>,
        status_provider: Arc<RwLock<Option<StatusProvider>>>,
        accept_task: JoinHandle<()>,
    }

    impl UdsCtlServer {
        /// Binds `StoragePaths::default_ctl_endpoint()`.
        pub fn bind_default() -> Result<Self> {
            Self::bind(resolve_ctl_endpoint())
        }

        /// Binds a UNIX domain socket listener at `socket_path`.
        pub fn bind(socket_path: impl Into<PathBuf>) -> Result<Self> {
            let socket_path = socket_path.into();
            if let Some(parent) = socket_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            if let Ok(meta) = std::fs::symlink_metadata(&socket_path) {
                if meta.file_type().is_socket() {
                    let _ = std::fs::remove_file(&socket_path);
                } else {
                    return Err(LexiGameError::Hotkey(format!(
                        "ctl socket path exists and is not a socket: {}",
                        socket_path.display()
                    )));
                }
            }

            let listener = UnixListener::bind(&socket_path).map_err(|e| {
                LexiGameError::Hotkey(format!("failed to bind UDS {}: {e}", socket_path.display()))
            })?;

            let (tx, rx) = mpsc::unbounded_channel();
            let status_provider = Arc::new(RwLock::new(None));
            let status_clone = Arc::clone(&status_provider);

            let accept_task = tokio::spawn(async move {
                loop {
                    match listener.accept().await {
                        Ok((stream, _)) => {
                            let tx_clone = tx.clone();
                            let sp_clone = Arc::clone(&status_clone);
                            tokio::spawn(async move {
                                let _ = handle_unix_client(stream, tx_clone, sp_clone).await;
                            });
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "UDS ctl listener accept failed");
                            break;
                        }
                    }
                }
            });

            Ok(Self {
                socket_path,
                rx,
                status_provider,
                accept_task,
            })
        }

        pub fn socket_path(&self) -> &Path {
            &self.socket_path
        }

        /// Registers an optional status formatter used when `CtlCommand::Status` is queried.
        pub fn set_status_provider(&self, provider: StatusProvider) {
            *self.status_provider.write() = Some(provider);
        }

        /// Receives the next [`CtlCommand`] triggered via `lexigame-ctl`.
        pub async fn recv_command(&mut self) -> Option<CtlCommand> {
            self.rx.recv().await
        }

        /// Non-blocking poll for any queued [`CtlCommand`].
        pub fn try_recv_command(&mut self) -> Option<CtlCommand> {
            self.rx.try_recv().ok()
        }

        /// Receives the next [`HotkeyAction`] triggered via `lexigame-ctl`
        /// (skipping non-hotkey control commands such as `Ping`/`Status`).
        pub async fn recv(&mut self) -> Option<HotkeyAction> {
            while let Some(cmd) = self.rx.recv().await {
                if let Some(action) = cmd.as_hotkey_action() {
                    return Some(action);
                }
            }
            None
        }

        /// Non-blocking poll for the next queued [`HotkeyAction`].
        pub fn try_recv(&mut self) -> Option<HotkeyAction> {
            while let Ok(cmd) = self.rx.try_recv() {
                if let Some(action) = cmd.as_hotkey_action() {
                    return Some(action);
                }
            }
            None
        }
    }

    impl Drop for UdsCtlServer {
        fn drop(&mut self) {
            self.accept_task.abort();
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    async fn handle_unix_client(
        stream: UnixStream,
        tx: mpsc::UnboundedSender<CtlCommand>,
        status_provider: Arc<RwLock<Option<StatusProvider>>>,
    ) -> Result<()> {
        let (reader, mut writer) = stream.into_split();
        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        let n = buf_reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(());
        }

        let ack = match decode_ctl_command(line.as_bytes()) {
            Ok(cmd) => {
                let sp = status_provider.read().clone();
                let ack = build_success_ack(cmd, sp.as_ref());
                let _ = tx.send(cmd);
                ack
            }
            Err(err) => CtlAck {
                ok: false,
                command: None,
                action: None,
                status: None,
                error: Some(err.to_string()),
            },
        };
        let mut resp = serde_json::to_vec(&ack)?;
        resp.push(b'\n');
        writer.write_all(&resp).await?;
        writer.flush().await?;
        Ok(())
    }

    /// Sends a [`CtlCommand`] to `socket_path` and awaits the server's [`CtlAck`].
    pub async fn send_uds_command(
        socket_path: impl AsRef<Path>,
        command: CtlCommand,
    ) -> Result<CtlAck> {
        let mut stream = UnixStream::connect(socket_path.as_ref()).await?;
        let payload = encode_ctl_command(command)?;
        stream.write_all(&payload).await?;
        stream.flush().await?;

        let mut reader = BufReader::new(stream);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await?;
        let ack: CtlAck = serde_json::from_str(resp_line.trim())?;
        Ok(ack)
    }

    /// Sends a single [`HotkeyAction`] to `socket_path` and awaits the server's [`CtlAck`].
    pub async fn send_uds_action(
        socket_path: impl AsRef<Path>,
        action: HotkeyAction,
    ) -> Result<CtlAck> {
        send_uds_command(socket_path, CtlCommand::from(action)).await
    }
}

#[cfg(windows)]
pub mod windows_pipe {
    use std::path::Path;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
    use tokio::task::JoinHandle;

    use super::*;

    /// Asynchronous Windows named-pipe listener (`\\.\pipe\lexigame-ctl`).
    pub struct NamedPipeCtlServer {
        pipe_name: PathBuf,
        rx: mpsc::UnboundedReceiver<CtlCommand>,
        status_provider: Arc<RwLock<Option<StatusProvider>>>,
        accept_task: JoinHandle<()>,
    }

    impl NamedPipeCtlServer {
        pub fn bind_default() -> Result<Self> {
            Self::bind(resolve_ctl_endpoint())
        }

        pub fn bind(pipe_name: impl Into<PathBuf>) -> Result<Self> {
            let pipe_name = pipe_name.into();
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&pipe_name)
                .map_err(|e| {
                    LexiGameError::Hotkey(format!(
                        "failed to create named pipe {}: {e}",
                        pipe_name.display()
                    ))
                })?;

            let (tx, rx) = mpsc::unbounded_channel();
            let status_provider = Arc::new(RwLock::new(None));
            let status_clone = Arc::clone(&status_provider);
            let pipe_loop = pipe_name.clone();

            let accept_task = tokio::spawn(async move {
                loop {
                    if let Err(e) = server.connect().await {
                        tracing::warn!(error = %e, "named pipe connect failed");
                        break;
                    }
                    let client = server;
                    match ServerOptions::new().create(&pipe_loop) {
                        Ok(next_server) => server = next_server,
                        Err(e) => {
                            tracing::warn!(error = %e, "failed to create next named pipe instance");
                            let tx_clone = tx.clone();
                            let sp_clone = Arc::clone(&status_clone);
                            let _ = handle_pipe_client(client, tx_clone, sp_clone).await;
                            break;
                        }
                    }
                    let tx_clone = tx.clone();
                    let sp_clone = Arc::clone(&status_clone);
                    tokio::spawn(async move {
                        let _ = handle_pipe_client(client, tx_clone, sp_clone).await;
                    });
                }
            });

            Ok(Self {
                pipe_name,
                rx,
                status_provider,
                accept_task,
            })
        }

        pub fn pipe_name(&self) -> &Path {
            &self.pipe_name
        }

        /// Registers an optional status formatter used when `CtlCommand::Status` is queried.
        pub fn set_status_provider(&self, provider: StatusProvider) {
            *self.status_provider.write() = Some(provider);
        }

        /// Receives the next [`CtlCommand`] sent over the named pipe.
        pub async fn recv_command(&mut self) -> Option<CtlCommand> {
            self.rx.recv().await
        }

        /// Non-blocking poll for the next [`CtlCommand`].
        pub fn try_recv_command(&mut self) -> Option<CtlCommand> {
            self.rx.try_recv().ok()
        }

        /// Receives the next [`HotkeyAction`] sent over the named pipe.
        pub async fn recv(&mut self) -> Option<HotkeyAction> {
            while let Some(cmd) = self.rx.recv().await {
                if let Some(action) = cmd.as_hotkey_action() {
                    return Some(action);
                }
            }
            None
        }

        /// Non-blocking poll for the next [`HotkeyAction`].
        pub fn try_recv(&mut self) -> Option<HotkeyAction> {
            while let Ok(cmd) = self.rx.try_recv() {
                if let Some(action) = cmd.as_hotkey_action() {
                    return Some(action);
                }
            }
            None
        }
    }

    impl Drop for NamedPipeCtlServer {
        fn drop(&mut self) {
            self.accept_task.abort();
        }
    }

    async fn handle_pipe_client(
        stream: tokio::net::windows::named_pipe::NamedPipeServer,
        tx: mpsc::UnboundedSender<CtlCommand>,
        status_provider: Arc<RwLock<Option<StatusProvider>>>,
    ) -> Result<()> {
        let mut buf_reader = BufReader::new(stream);
        let mut line = String::new();
        let n = buf_reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(());
        }
        let ack = match decode_ctl_command(line.as_bytes()) {
            Ok(cmd) => {
                let sp = status_provider.read().clone();
                let ack = build_success_ack(cmd, sp.as_ref());
                let _ = tx.send(cmd);
                ack
            }
            Err(err) => CtlAck {
                ok: false,
                command: None,
                action: None,
                status: None,
                error: Some(err.to_string()),
            },
        };
        let mut resp = serde_json::to_vec(&ack)?;
        resp.push(b'\n');
        let mut stream = buf_reader.into_inner();
        stream.write_all(&resp).await?;
        stream.flush().await?;
        Ok(())
    }

    /// Sends a [`CtlCommand`] to a Windows named pipe endpoint and returns [`CtlAck`].
    pub async fn send_named_pipe_command(
        pipe_name: impl AsRef<Path>,
        command: CtlCommand,
    ) -> Result<CtlAck> {
        let mut client = ClientOptions::new().open(pipe_name.as_ref())?;
        let payload = encode_ctl_command(command)?;
        client.write_all(&payload).await?;
        client.flush().await?;

        let mut reader = BufReader::new(client);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await?;
        let ack: CtlAck = serde_json::from_str(resp_line.trim())?;
        Ok(ack)
    }

    /// Sends a [`HotkeyAction`] to a Windows named pipe endpoint and returns [`CtlAck`].
    pub async fn send_named_pipe_action(
        pipe_name: impl AsRef<Path>,
        action: HotkeyAction,
    ) -> Result<CtlAck> {
        send_named_pipe_command(pipe_name, CtlCommand::from(action)).await
    }
}

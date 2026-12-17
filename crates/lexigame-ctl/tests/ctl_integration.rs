use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use clap::Parser;
use lexigame_ctl::cli::{ActionArg, Cli, Commands, DEFAULT_TIMEOUT_MS};
use lexigame_ctl::error::{exit_codes, CtlError};
use lexigame_ctl::transport::{
    decode_wire_ack, encode_wire_command, resolve_endpoint, send_command,
};
use lexigame_types::{CtlAck, CtlCommand, CtlWireMessage, HotkeyAction};

fn ctl_bin() -> &'static str {
    env!("CARGO_BIN_EXE_lexigame-ctl")
}

#[test]
fn cli_parses_all_subcommands_aliases_and_global_flags() {
    let cases: &[(&[&str], CtlCommand)] = &[
        (&["toggle-dock"], CtlCommand::ToggleDock),
        (&["toggle-click-through"], CtlCommand::ToggleClickThrough),
        (&["snip"], CtlCommand::Snip),
        (&["cursor-lookup"], CtlCommand::CursorLookup),
        (&["watch-toggle"], CtlCommand::ToggleWatch),
        (&["toggle-watch"], CtlCommand::ToggleWatch),
        (&["analyze-sentence"], CtlCommand::AnalyzeSentence),
        (&["save-card"], CtlCommand::SaveCard),
        (&["reveal-hint"], CtlCommand::RevealHint),
        (&["review"], CtlCommand::Review),
        (&["ping"], CtlCommand::Ping),
        (&["status"], CtlCommand::Status),
        (&["quit"], CtlCommand::Quit),
        (&["trigger", "snip"], CtlCommand::Snip),
        (&["trigger", "cursor-lookup"], CtlCommand::CursorLookup),
        (&["trigger", "toggle-watch"], CtlCommand::ToggleWatch),
        (&["trigger", "watch-toggle"], CtlCommand::ToggleWatch),
        (
            &["trigger", "toggle-click-through"],
            CtlCommand::ToggleClickThrough,
        ),
        (&["trigger", "toggle-dock"], CtlCommand::ToggleDock),
        (
            &["trigger", "analyze-sentence"],
            CtlCommand::AnalyzeSentence,
        ),
        (&["trigger", "save-card"], CtlCommand::SaveCard),
        (&["trigger", "reveal-hint"], CtlCommand::RevealHint),
        (&["trigger", "review"], CtlCommand::Review),
        (&["trigger", "ping"], CtlCommand::Ping),
        (&["trigger", "status"], CtlCommand::Status),
        (&["trigger", "quit"], CtlCommand::Quit),
    ];

    for (args, expected) in cases {
        let mut argv = vec!["lexigame-ctl"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(&argv).unwrap_or_else(|e| panic!("failed {argv:?}: {e}"));
        assert_eq!(cli.command.as_ctl_command(), Some(*expected));
        assert_eq!(cli.global.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert!(!cli.global.json);
        assert_eq!(cli.global.socket, None);
    }

    // Global options work both before and after the subcommand
    let before = Cli::try_parse_from([
        "lexigame-ctl",
        "--socket",
        "/tmp/custom.sock",
        "--json",
        "--timeout-ms",
        "750",
        "review",
    ])
    .expect("global options before subcommand");
    assert_eq!(
        before.global.socket,
        Some(PathBuf::from("/tmp/custom.sock"))
    );
    assert!(before.global.json);
    assert_eq!(before.global.timeout_ms, 750);
    assert_eq!(before.command.as_ctl_command(), Some(CtlCommand::Review));

    let after = Cli::try_parse_from([
        "lexigame-ctl",
        "watch-toggle",
        "--socket",
        "/tmp/other.sock",
        "--json",
        "--timeout-ms",
        "1200",
    ])
    .expect("global options after subcommand");
    assert_eq!(after.global.socket, Some(PathBuf::from("/tmp/other.sock")));
    assert!(after.global.json);
    assert_eq!(after.global.timeout_ms, 1200);
    assert_eq!(
        after.command.as_ctl_command(),
        Some(CtlCommand::ToggleWatch)
    );

    // Endpoint command maps to None wire command
    let endpoint_cli = Cli::try_parse_from(["lexigame-ctl", "endpoint"]).expect("endpoint");
    assert_eq!(endpoint_cli.command, Commands::Endpoint);
    assert_eq!(endpoint_cli.command.as_ctl_command(), None);

    // Exhaustive ActionArg -> CtlCommand coverage
    let all_args = [
        ActionArg::Snip,
        ActionArg::CursorLookup,
        ActionArg::ToggleWatch,
        ActionArg::ToggleClickThrough,
        ActionArg::ToggleDock,
        ActionArg::AnalyzeSentence,
        ActionArg::SaveCard,
        ActionArg::RevealHint,
        ActionArg::Review,
        ActionArg::Ping,
        ActionArg::Status,
        ActionArg::Quit,
    ];
    for arg in all_args {
        let cmd = CtlCommand::from(arg);
        assert!(encode_wire_command(cmd).is_ok());
    }

    // Invalid timeout-ms=0 and unknown subcommand are rejected by clap
    assert!(Cli::try_parse_from(["lexigame-ctl", "--timeout-ms", "0", "ping"]).is_err());
    assert!(Cli::try_parse_from(["lexigame-ctl", "nonexistent-command"]).is_err());
}

#[test]
fn wire_framing_matches_ipc_contract_and_legacy_ack() {
    let commands = [
        CtlCommand::Snip,
        CtlCommand::CursorLookup,
        CtlCommand::ToggleWatch,
        CtlCommand::ToggleClickThrough,
        CtlCommand::ToggleDock,
        CtlCommand::AnalyzeSentence,
        CtlCommand::SaveCard,
        CtlCommand::RevealHint,
        CtlCommand::Review,
        CtlCommand::Ping,
        CtlCommand::Status,
        CtlCommand::Quit,
    ];

    for cmd in commands {
        let encoded = encode_wire_command(cmd).expect("encode wire command");
        assert!(encoded.ends_with(b"\n"));
        let decoded: CtlWireMessage =
            serde_json::from_slice(encoded.trim_ascii_end()).expect("decode CtlWireMessage");
        assert_eq!(decoded.into_command(), cmd);

        if let Some(hotkey) = cmd.as_hotkey_action() {
            let decoded_hotkey: HotkeyAction =
                serde_json::from_slice(encoded.trim_ascii_end()).expect("back-compat HotkeyAction");
            assert_eq!(decoded_hotkey, hotkey);
        }
    }

    let endpoint = PathBuf::from("/tmp/test.sock");
    let legacy_ack: CtlAck =
        decode_wire_ack(&endpoint, r#"{"ok":true,"action":"snip"}"#).expect("legacy");
    assert!(legacy_ack.ok);
    assert_eq!(legacy_ack.action, Some(HotkeyAction::Snip));
    assert_eq!(legacy_ack.command, None);

    let full_ack: CtlAck =
        decode_wire_ack(&endpoint, r#"{"ok":true,"command":"ping","status":"pong"}"#)
            .expect("full ack");
    assert!(full_ack.ok);
    assert_eq!(full_ack.command, Some(CtlCommand::Ping));
    assert_eq!(full_ack.status.as_deref(), Some("pong"));

    assert!(matches!(
        decode_wire_ack(&endpoint, "   "),
        Err(CtlError::EmptyResponse { .. })
    ));
    assert!(matches!(
        decode_wire_ack(&endpoint, "{not-json"),
        Err(CtlError::MalformedAck { .. })
    ));
}

#[test]
fn endpoint_resolution_and_subcommand_output() {
    assert!(matches!(
        resolve_endpoint(Some(PathBuf::new().as_path())),
        Err(CtlError::InvalidSocketPath)
    ));
    assert_eq!(
        resolve_endpoint(Some(PathBuf::from("/tmp/override.sock").as_path())).unwrap(),
        PathBuf::from("/tmp/override.sock")
    );

    // Subprocess `endpoint` respects $LEXIGAME_CTL_SOCKET and `--socket` override
    let out_env = Command::new(ctl_bin())
        .arg("endpoint")
        .env("LEXIGAME_CTL_SOCKET", "/tmp/from-env.sock")
        .output()
        .expect("run endpoint with env");
    assert!(out_env.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out_env.stdout).trim(),
        "/tmp/from-env.sock"
    );

    let out_override = Command::new(ctl_bin())
        .args(["--socket", "/tmp/from-flag.sock", "endpoint", "--json"])
        .env("LEXIGAME_CTL_SOCKET", "/tmp/from-env.sock")
        .output()
        .expect("run endpoint with --socket --json");
    assert!(out_override.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&out_override.stdout).expect("endpoint json");
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["endpoint"], "/tmp/from-flag.sock");
}

#[tokio::test]
async fn daemon_not_running_returns_actionable_diagnostics() {
    let missing_endpoint = if cfg!(windows) {
        PathBuf::from(format!(
            r"\\.\pipe\lexigame-ctl-missing-{}",
            std::process::id()
        ))
    } else {
        std::env::temp_dir().join(format!("lexigame-ctl-missing-{}.sock", std::process::id()))
    };

    let err = send_command(
        &missing_endpoint,
        CtlCommand::Ping,
        Duration::from_millis(500),
    )
    .await
    .expect_err("missing endpoint should fail");
    assert_eq!(err.exit_code(), exit_codes::DAEMON_NOT_RUNNING);
    assert!(matches!(err, CtlError::DaemonNotRunning { .. }));

    // Subprocess plain diagnostic
    let plain = Command::new(ctl_bin())
        .args(["--socket", &missing_endpoint.to_string_lossy(), "ping"])
        .output()
        .expect("run ping against missing endpoint");
    assert_eq!(plain.status.code(), Some(exit_codes::DAEMON_NOT_RUNNING));
    let stderr_plain = String::from_utf8_lossy(&plain.stderr);
    assert!(stderr_plain.contains("not running"));
    assert!(stderr_plain.contains(&*missing_endpoint.to_string_lossy()));

    // Subprocess --json diagnostic
    let json_out = Command::new(ctl_bin())
        .args([
            "--socket",
            &missing_endpoint.to_string_lossy(),
            "--json",
            "ping",
        ])
        .output()
        .expect("run --json ping against missing endpoint");
    assert_eq!(json_out.status.code(), Some(exit_codes::DAEMON_NOT_RUNNING));
    assert!(json_out.stdout.is_empty());
    let err_json: serde_json::Value =
        serde_json::from_slice(&json_out.stderr).expect("stderr must be valid JSON");
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["code"], "daemon_not_running");
    assert_eq!(err_json["command"], "ping");
    assert_eq!(
        err_json["endpoint"],
        missing_endpoint.to_string_lossy().as_ref()
    );
}

#[test]
fn output_formatting_and_error_exit_codes_are_consistent() {
    use lexigame_ctl::CommandOutput;

    let status_out = CommandOutput::Ack {
        command: CtlCommand::Status,
        ack: CtlAck {
            ok: true,
            command: Some(CtlCommand::Status),
            action: None,
            status: Some("watching:eldenring".to_string()),
            error: None,
        },
    };
    assert_eq!(status_out.format_stdout(false), "watching:eldenring");
    let status_json: serde_json::Value =
        serde_json::from_str(&status_out.format_stdout(true)).expect("status json");
    assert_eq!(status_json["ok"], true);
    assert_eq!(status_json["status"], "watching:eldenring");

    let snip_out = CommandOutput::Ack {
        command: CtlCommand::Snip,
        ack: CtlAck {
            ok: true,
            command: Some(CtlCommand::Snip),
            action: Some(HotkeyAction::Snip),
            status: None,
            error: None,
        },
    };
    assert_eq!(snip_out.format_stdout(false), "ok: snip");

    let timeout_err = CtlError::Timeout {
        endpoint: PathBuf::from("/tmp/s.sock"),
        timeout_ms: 250,
    };
    assert_eq!(timeout_err.exit_code(), exit_codes::TIMEOUT);
    assert_eq!(timeout_err.code_str(), "timeout");
    assert!(!timeout_err.hint().is_empty());
    let timeout_json: serde_json::Value =
        serde_json::from_str(&timeout_err.to_json_diagnostic(Some(CtlCommand::Status))).unwrap();
    assert_eq!(timeout_json["ok"], false);
    assert_eq!(timeout_json["code"], "timeout");
}

#[cfg(unix)]
mod unix_roundtrip_tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;

    use super::*;

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    struct TempSocket {
        path: PathBuf,
    }

    impl TempSocket {
        fn new(tag: &str) -> Self {
            let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lexigame-ctl-{tag}-{}-{seq}-{nanos}.sock",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            Self { path }
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    enum ServerBehavior {
        /// Mirrors `lexigame_os::ipc::unix_uds::UdsCtlServer` wire framing.
        Standard,
        Reject(String),
        Stall(Duration),
        DropAfterRead,
        DropBeforeRead,
        MalformedAck,
    }

    struct MockUdsServer {
        sock: TempSocket,
        rx: mpsc::UnboundedReceiver<CtlCommand>,
        task: JoinHandle<()>,
    }

    impl MockUdsServer {
        fn start(tag: &str, behavior: ServerBehavior) -> Self {
            let sock = TempSocket::new(tag);
            let listener = UnixListener::bind(&sock.path).expect("bind mock UDS listener");
            let (tx, rx) = mpsc::unbounded_channel();

            let task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let tx = tx.clone();
                    match &behavior {
                        ServerBehavior::Standard => {
                            tokio::spawn(async move {
                                let (reader, mut writer) = stream.into_split();
                                let mut buf_reader = BufReader::new(reader);
                                let mut line = String::new();
                                if buf_reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                                    return;
                                }
                                let ack = match serde_json::from_str::<CtlWireMessage>(line.trim())
                                {
                                    Ok(msg) => {
                                        let cmd = msg.into_command();
                                        let _ = tx.send(cmd);
                                        let status = match cmd {
                                            CtlCommand::Ping => Some("pong".to_string()),
                                            CtlCommand::Status => Some("running".to_string()),
                                            CtlCommand::Review | CtlCommand::Quit => {
                                                Some("accepted".to_string())
                                            }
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
                                    Err(err) => CtlAck {
                                        ok: false,
                                        command: None,
                                        action: None,
                                        status: None,
                                        error: Some(err.to_string()),
                                    },
                                };
                                let mut resp = serde_json::to_vec(&ack).unwrap();
                                resp.push(b'\n');
                                let _ = writer.write_all(&resp).await;
                                let _ = writer.flush().await;
                            });
                        }
                        ServerBehavior::Reject(reason) => {
                            let reason = reason.clone();
                            tokio::spawn(async move {
                                let (reader, mut writer) = stream.into_split();
                                let mut line = String::new();
                                let _ = BufReader::new(reader).read_line(&mut line).await;
                                let ack = CtlAck {
                                    ok: false,
                                    command: None,
                                    action: None,
                                    status: None,
                                    error: Some(reason),
                                };
                                let mut resp = serde_json::to_vec(&ack).unwrap();
                                resp.push(b'\n');
                                let _ = writer.write_all(&resp).await;
                                let _ = writer.flush().await;
                            });
                        }
                        ServerBehavior::Stall(delay) => {
                            let delay = *delay;
                            tokio::spawn(async move {
                                let _keep_open = stream;
                                tokio::time::sleep(delay).await;
                            });
                        }
                        ServerBehavior::DropAfterRead => {
                            tokio::spawn(async move {
                                let mut line = String::new();
                                let _ = BufReader::new(stream).read_line(&mut line).await;
                            });
                        }
                        ServerBehavior::DropBeforeRead => {
                            drop(stream);
                        }
                        ServerBehavior::MalformedAck => {
                            tokio::spawn(async move {
                                let (reader, mut writer) = stream.into_split();
                                let mut line = String::new();
                                let _ = BufReader::new(reader).read_line(&mut line).await;
                                let _ = writer.write_all(b"{corrupt-ack\n").await;
                                let _ = writer.flush().await;
                            });
                        }
                    }
                }
            });

            Self { sock, rx, task }
        }

        fn path(&self) -> &std::path::Path {
            &self.sock.path
        }
    }

    impl Drop for MockUdsServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_cli_binary_ipc_roundtrips_for_all_subcommands() {
        let mut server = MockUdsServer::start("roundtrip", ServerBehavior::Standard);
        let sock_str = server.path().to_string_lossy().into_owned();

        let subcommand_matrix: &[(&[&str], CtlCommand, Option<&str>)] = &[
            (&["toggle-dock"], CtlCommand::ToggleDock, None),
            (
                &["toggle-click-through"],
                CtlCommand::ToggleClickThrough,
                None,
            ),
            (&["snip"], CtlCommand::Snip, None),
            (&["cursor-lookup"], CtlCommand::CursorLookup, None),
            (&["watch-toggle"], CtlCommand::ToggleWatch, None),
            (&["toggle-watch"], CtlCommand::ToggleWatch, None),
            (&["analyze-sentence"], CtlCommand::AnalyzeSentence, None),
            (&["save-card"], CtlCommand::SaveCard, None),
            (&["reveal-hint"], CtlCommand::RevealHint, None),
            (&["review"], CtlCommand::Review, Some("accepted")),
            (&["ping"], CtlCommand::Ping, Some("pong")),
            (&["status"], CtlCommand::Status, Some("running")),
            (&["quit"], CtlCommand::Quit, Some("accepted")),
            (&["trigger", "snip"], CtlCommand::Snip, None),
            (&["trigger", "toggle-watch"], CtlCommand::ToggleWatch, None),
            (&["trigger", "review"], CtlCommand::Review, Some("accepted")),
        ];

        for (args, expected_cmd, expected_status) in subcommand_matrix {
            // 1. Run real binary with --json and --socket
            let bin = ctl_bin().to_string();
            let sock_flag = sock_str.clone();
            let owned_args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();

            let output = tokio::task::spawn_blocking(move || {
                Command::new(bin)
                    .arg("--socket")
                    .arg(sock_flag)
                    .arg("--json")
                    .args(&owned_args)
                    .output()
                    .expect("spawn lexigame-ctl")
            })
            .await
            .unwrap();

            assert!(
                output.status.success(),
                "command {args:?} failed: stderr={}",
                String::from_utf8_lossy(&output.stderr)
            );
            let ack: CtlAck = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
                panic!(
                    "invalid CtlAck JSON for {args:?}: {e}; stdout={}",
                    String::from_utf8_lossy(&output.stdout)
                )
            });
            assert!(ack.ok);
            assert_eq!(ack.command, Some(*expected_cmd));
            assert_eq!(ack.action, expected_cmd.as_hotkey_action());
            assert_eq!(ack.status.as_deref(), *expected_status);

            let received = tokio::time::timeout(Duration::from_secs(2), server.rx.recv())
                .await
                .expect("timed out waiting for server receive")
                .expect("server channel closed");
            assert_eq!(received, *expected_cmd);
        }

        // 2. Verify plain human output and $LEXIGAME_CTL_SOCKET env fallback (no --socket)
        let bin = ctl_bin().to_string();
        let sock_env = sock_str.clone();
        let ping_plain = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .arg("ping")
                .env("LEXIGAME_CTL_SOCKET", sock_env)
                .output()
                .expect("spawn ping via env")
        })
        .await
        .unwrap();
        assert!(ping_plain.status.success());
        assert_eq!(String::from_utf8_lossy(&ping_plain.stdout).trim(), "pong");
        let received = tokio::time::timeout(Duration::from_secs(2), server.rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received, CtlCommand::Ping);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_cli_binary_handles_timeout_rejection_stale_socket_and_corrupt_acks() {
        // 1. Timeout
        let stall_server =
            MockUdsServer::start("stall", ServerBehavior::Stall(Duration::from_secs(2)));
        let sock_str = stall_server.path().to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let timeout_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "--timeout-ms", "60", "status"])
                .output()
                .expect("spawn timeout test")
        })
        .await
        .unwrap();
        assert_eq!(timeout_out.status.code(), Some(exit_codes::TIMEOUT));
        assert!(String::from_utf8_lossy(&timeout_out.stderr).contains("timed out"));

        // 2. Server rejection (`ok: false`)
        let reject_server = MockUdsServer::start(
            "reject",
            ServerBehavior::Reject("capture source busy".to_string()),
        );
        let sock_str = reject_server.path().to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let reject_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "--json", "snip"])
                .output()
                .expect("spawn reject test")
        })
        .await
        .unwrap();
        assert_eq!(reject_out.status.code(), Some(exit_codes::COMMAND_REJECTED));
        let err_json: serde_json::Value =
            serde_json::from_slice(&reject_out.stderr).expect("reject stderr json");
        assert_eq!(err_json["ok"], false);
        assert_eq!(err_json["code"], "command_rejected");
        assert!(err_json["error"]
            .as_str()
            .unwrap()
            .contains("capture source busy"));

        // 3a. Empty EOF response (server reads command then closes cleanly without reply)
        let drop_after = MockUdsServer::start("drop_after", ServerBehavior::DropAfterRead);
        let sock_str = drop_after.path().to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let drop_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "ping"])
                .output()
                .expect("spawn eof after read test")
        })
        .await
        .unwrap();
        assert_eq!(drop_out.status.code(), Some(exit_codes::IPC_ERROR));
        assert!(String::from_utf8_lossy(&drop_out.stderr).contains("without a response"));

        // 3b. Connection reset (server drops immediately before reading)
        let drop_before = MockUdsServer::start("drop_before", ServerBehavior::DropBeforeRead);
        let sock_str = drop_before.path().to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let reset_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "ping"])
                .output()
                .expect("spawn drop before read test")
        })
        .await
        .unwrap();
        assert_eq!(reset_out.status.code(), Some(exit_codes::IPC_ERROR));
        assert!(String::from_utf8_lossy(&reset_out.stderr).contains("without a response"));

        // 4. Malformed JSON ack
        let bad_server = MockUdsServer::start("malformed", ServerBehavior::MalformedAck);
        let sock_str = bad_server.path().to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let bad_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "ping"])
                .output()
                .expect("spawn malformed test")
        })
        .await
        .unwrap();
        assert_eq!(bad_out.status.code(), Some(exit_codes::IPC_ERROR));
        assert!(String::from_utf8_lossy(&bad_out.stderr).contains("malformed"));

        // 5. Stale socket file left on disk after listener drops
        let stale_sock = TempSocket::new("stale");
        {
            let _listener = UnixListener::bind(&stale_sock.path).expect("bind stale socket");
        }
        assert!(stale_sock.path.exists());
        let sock_str = stale_sock.path.to_string_lossy().into_owned();
        let bin = ctl_bin().to_string();
        let stale_out = tokio::task::spawn_blocking(move || {
            Command::new(bin)
                .args(["--socket", &sock_str, "ping"])
                .output()
                .expect("spawn stale socket test")
        })
        .await
        .unwrap();
        assert_eq!(
            stale_out.status.code(),
            Some(exit_codes::DAEMON_NOT_RUNNING)
        );
        assert!(String::from_utf8_lossy(&stale_out.stderr).contains("stale socket"));
    }
}

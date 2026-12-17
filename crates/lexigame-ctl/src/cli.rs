use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use lexigame_types::CtlCommand;

/// Default IPC connect + response timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 2_000;

/// CLI parser for `lexigame-ctl`.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "lexigame-ctl",
    version,
    about = "LexiGame IPC trigger and daemon controller",
    long_about = "Sends hotkey triggers and daemon control commands to a running `lexigame` instance over a local UNIX domain socket or Windows named pipe."
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOptions,

    #[command(subcommand)]
    pub command: Commands,
}

/// Global options shared across all `lexigame-ctl` subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct GlobalOptions {
    /// Override IPC socket path (Linux UDS) or named pipe (Windows).
    /// Defaults to $LEXIGAME_CTL_SOCKET, else $XDG_RUNTIME_DIR/lexigame-ctl.sock or \\.\pipe\lexigame-ctl.
    #[arg(long, global = true, value_name = "PATH")]
    pub socket: Option<PathBuf>,

    /// Emit machine-readable JSON output on stdout (and JSON diagnostics on stderr).
    #[arg(long, global = true)]
    pub json: bool,

    /// IPC connect and acknowledgement timeout in milliseconds.
    #[arg(
        long,
        global = true,
        default_value_t = DEFAULT_TIMEOUT_MS,
        value_name = "MS",
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub timeout_ms: u64,
}

/// Subcommands supported by `lexigame-ctl`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Commands {
    /// Toggle the floating companion dock (Expanded / Mini-HUD / Collapsed Pill).
    ToggleDock,
    /// Toggle click-through lock on the overlay window.
    ToggleClickThrough,
    /// Trigger Mode B frozen-frame screen snip.
    Snip,
    /// Trigger cursor-region word/phrase lookup.
    CursorLookup,
    /// Toggle live subtitle watch loop (alias: toggle-watch).
    #[command(visible_alias = "toggle-watch")]
    WatchToggle,
    /// Request syntactic sentence-pattern breakdown on the active selection.
    AnalyzeSentence,
    /// Save the active word or sentence as a Dual-Coding FSRS-5 flashcard.
    SaveCard,
    /// Reveal the next progressive hint tier in scaffolded mode or review.
    RevealHint,
    /// Open the post-session Dual-Coding Cloze review modal.
    Review,
    /// Ping the running LexiGame daemon over IPC.
    Ping,
    /// Query current LexiGame daemon status over IPC.
    Status,
    /// Request graceful shutdown of the running LexiGame daemon.
    Quit,
    /// Trigger a hotkey or control command by name.
    Trigger {
        #[arg(value_enum)]
        action: ActionArg,
    },
    /// Print the resolved local IPC socket / named-pipe endpoint.
    Endpoint,
}

/// Argument values accepted by `lexigame-ctl trigger <ACTION>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ActionArg {
    Snip,
    CursorLookup,
    #[value(alias = "watch-toggle")]
    ToggleWatch,
    ToggleClickThrough,
    ToggleDock,
    AnalyzeSentence,
    SaveCard,
    RevealHint,
    Review,
    Ping,
    Status,
    Quit,
}

impl From<ActionArg> for CtlCommand {
    fn from(value: ActionArg) -> Self {
        match value {
            ActionArg::Snip => Self::Snip,
            ActionArg::CursorLookup => Self::CursorLookup,
            ActionArg::ToggleWatch => Self::ToggleWatch,
            ActionArg::ToggleClickThrough => Self::ToggleClickThrough,
            ActionArg::ToggleDock => Self::ToggleDock,
            ActionArg::AnalyzeSentence => Self::AnalyzeSentence,
            ActionArg::SaveCard => Self::SaveCard,
            ActionArg::RevealHint => Self::RevealHint,
            ActionArg::Review => Self::Review,
            ActionArg::Ping => Self::Ping,
            ActionArg::Status => Self::Status,
            ActionArg::Quit => Self::Quit,
        }
    }
}

impl Commands {
    /// Converts an IPC subcommand into its wire [`CtlCommand`], or `None` for local-only commands.
    pub const fn as_ctl_command(&self) -> Option<CtlCommand> {
        match self {
            Self::ToggleDock => Some(CtlCommand::ToggleDock),
            Self::ToggleClickThrough => Some(CtlCommand::ToggleClickThrough),
            Self::Snip => Some(CtlCommand::Snip),
            Self::CursorLookup => Some(CtlCommand::CursorLookup),
            Self::WatchToggle => Some(CtlCommand::ToggleWatch),
            Self::AnalyzeSentence => Some(CtlCommand::AnalyzeSentence),
            Self::SaveCard => Some(CtlCommand::SaveCard),
            Self::RevealHint => Some(CtlCommand::RevealHint),
            Self::Review => Some(CtlCommand::Review),
            Self::Ping => Some(CtlCommand::Ping),
            Self::Status => Some(CtlCommand::Status),
            Self::Quit => Some(CtlCommand::Quit),
            Self::Trigger { action } => Some(match action {
                ActionArg::Snip => CtlCommand::Snip,
                ActionArg::CursorLookup => CtlCommand::CursorLookup,
                ActionArg::ToggleWatch => CtlCommand::ToggleWatch,
                ActionArg::ToggleClickThrough => CtlCommand::ToggleClickThrough,
                ActionArg::ToggleDock => CtlCommand::ToggleDock,
                ActionArg::AnalyzeSentence => CtlCommand::AnalyzeSentence,
                ActionArg::SaveCard => CtlCommand::SaveCard,
                ActionArg::RevealHint => CtlCommand::RevealHint,
                ActionArg::Review => CtlCommand::Review,
                ActionArg::Ping => CtlCommand::Ping,
                ActionArg::Status => CtlCommand::Status,
                ActionArg::Quit => CtlCommand::Quit,
            }),
            Self::Endpoint => None,
        }
    }
}

/// Canonical CLI display label for a [`CtlCommand`].
pub const fn command_label(command: CtlCommand) -> &'static str {
    match command {
        CtlCommand::ToggleDock => "toggle-dock",
        CtlCommand::ToggleClickThrough => "toggle-click-through",
        CtlCommand::Snip => "snip",
        CtlCommand::CursorLookup => "cursor-lookup",
        CtlCommand::ToggleWatch => "watch-toggle",
        CtlCommand::AnalyzeSentence => "analyze-sentence",
        CtlCommand::SaveCard => "save-card",
        CtlCommand::RevealHint => "reveal-hint",
        CtlCommand::Review => "review",
        CtlCommand::Ping => "ping",
        CtlCommand::Status => "status",
        CtlCommand::Quit => "quit",
    }
}

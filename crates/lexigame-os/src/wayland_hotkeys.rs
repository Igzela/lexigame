//! Linux Wayland GlobalShortcuts portal (`ashpd 0.14`, `APP_ID = "io.lexigame.LexiGame"`)
//! combined with the universal `lexigame-ctl` UNIX domain socket listener.

use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use async_trait::async_trait;
use lexigame_types::{CtlCommand, HotkeyAction, HotkeyRouter, LexiGameError, Result};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zbus::export::futures_core::stream::Stream;

use crate::ipc::unix_uds::UdsCtlServer;

/// Canonical shortcut IDs & preferred XDG triggers matching `ux-and-game-compat.md`.
pub const PORTAL_SHORTCUT_SPECS: [(HotkeyAction, &str, &str, &str); 8] = [
    (
        HotkeyAction::Snip,
        "snip",
        "LexiGame: Screen Snip Lookup",
        "<Control><Shift>s",
    ),
    (
        HotkeyAction::CursorLookup,
        "cursor_lookup",
        "LexiGame: Cursor Region Lookup",
        "<Control><Shift>x",
    ),
    (
        HotkeyAction::ToggleWatch,
        "toggle_watch",
        "LexiGame: Toggle Subtitle Watch",
        "<Control><Shift>w",
    ),
    (
        HotkeyAction::ToggleClickThrough,
        "toggle_click_through",
        "LexiGame: Toggle Click-Through Lock",
        "<Control><Shift>l",
    ),
    (
        HotkeyAction::ToggleDock,
        "toggle_dock",
        "LexiGame: Collapse / Expand Dock",
        "<Control><Shift>h",
    ),
    (
        HotkeyAction::AnalyzeSentence,
        "analyze_sentence",
        "LexiGame: Analyze Current Sentence",
        "<Control><Shift>a",
    ),
    (
        HotkeyAction::SaveCard,
        "save_card",
        "LexiGame: Save Word to FSRS Deck",
        "<Control><Shift>d",
    ),
    (
        HotkeyAction::RevealHint,
        "reveal_hint",
        "LexiGame: Reveal Next Hint",
        "<Control><Shift>space",
    ),
];

/// Maps a portal shortcut ID string back to [`HotkeyAction`].
pub fn portal_id_to_action(id: &str) -> Option<HotkeyAction> {
    PORTAL_SHORTCUT_SPECS
        .iter()
        .find(|(_, spec_id, _, _)| *spec_id == id)
        .map(|(action, _, _, _)| *action)
}

/// Wayland `GlobalShortcuts` portal + `lexigame-ctl` UNIX socket router.
pub struct WaylandHotkeyRouter {
    uds: Option<UdsCtlServer>,
    portal_rx: Option<mpsc::UnboundedReceiver<HotkeyAction>>,
    portal_task: Option<JoinHandle<()>>,
    portal_active: bool,
    bind_uds: bool,
}

impl WaylandHotkeyRouter {
    pub fn new() -> Self {
        Self {
            uds: None,
            portal_rx: None,
            portal_task: None,
            portal_active: false,
            bind_uds: true,
        }
    }

    /// Disables binding the UDS socket inside this router when the host app owns
    /// [`UdsCtlServer`] directly for [`CtlCommand`] dispatch.
    pub fn with_uds_listener(mut self, enabled: bool) -> Self {
        self.bind_uds = enabled;
        self
    }

    /// Receives the next [`CtlCommand`] from either `lexigame-ctl` UDS or GlobalShortcuts portal.
    pub async fn next_command(&mut self) -> Result<Option<CtlCommand>> {
        match (&mut self.uds, &mut self.portal_rx) {
            (Some(uds), Some(portal)) => {
                tokio::select! {
                    cmd = uds.recv_command() => Ok(cmd),
                    act = portal.recv() => Ok(act.map(CtlCommand::from)),
                }
            }
            (Some(uds), None) => Ok(uds.recv_command().await),
            (None, Some(portal)) => Ok(portal.recv().await.map(CtlCommand::from)),
            (None, None) => Ok(None),
        }
    }

    async fn try_register_portal(&mut self) -> Result<()> {
        let proxy = GlobalShortcuts::new()
            .await
            .map_err(|e| LexiGameError::Hotkey(format!("GlobalShortcuts unavailable: {e}")))?;
        let session = proxy
            .create_session(Default::default())
            .await
            .map_err(|e| LexiGameError::Hotkey(format!("GlobalShortcuts create_session: {e}")))?;

        let shortcuts: Vec<NewShortcut> = PORTAL_SHORTCUT_SPECS
            .iter()
            .map(|(_, id, desc, trigger)| NewShortcut::new(*id, *desc).preferred_trigger(*trigger))
            .collect();

        proxy
            .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
            .await
            .map_err(|e| LexiGameError::Hotkey(format!("GlobalShortcuts bind_shortcuts: {e}")))?
            .response()
            .map_err(|e| LexiGameError::Hotkey(format!("GlobalShortcuts bind response: {e}")))?;

        let stream = proxy.receive_activated().await.map_err(|e| {
            LexiGameError::Hotkey(format!("GlobalShortcuts receive_activated: {e}"))
        })?;

        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let _keep_session_alive = session;
            let mut stream = std::pin::pin!(stream);
            while let Some(activated) =
                std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await
            {
                if let Some(action) = portal_id_to_action(activated.shortcut_id()) {
                    let _ = tx.send(action);
                }
            }
        });

        self.portal_rx = Some(rx);
        self.portal_task = Some(task);
        self.portal_active = true;
        Ok(())
    }
}

impl Default for WaylandHotkeyRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WaylandHotkeyRouter {
    fn drop(&mut self) {
        if let Some(task) = self.portal_task.take() {
            task.abort();
        }
    }
}

#[async_trait]
impl HotkeyRouter for WaylandHotkeyRouter {
    fn backend_name(&self) -> &'static str {
        if self.portal_active {
            "ashpd_global_shortcuts+uds"
        } else {
            "uds_ctl"
        }
    }

    async fn register_defaults(&mut self) -> Result<()> {
        if self.bind_uds && self.uds.is_none() {
            self.uds = Some(UdsCtlServer::bind_default()?);
        }
        if !self.portal_active {
            if let Err(err) = self.try_register_portal().await {
                tracing::warn!(
                    error = %err,
                    "GlobalShortcuts portal unavailable; continuing with lexigame-ctl UDS IPC"
                );
            }
        }
        Ok(())
    }

    async fn next_action(&mut self) -> Result<Option<HotkeyAction>> {
        match (&mut self.uds, &mut self.portal_rx) {
            (Some(uds), Some(portal)) => {
                tokio::select! {
                    act = uds.recv() => Ok(act),
                    act = portal.recv() => Ok(act),
                }
            }
            (Some(uds), None) => Ok(uds.recv().await),
            (None, Some(portal)) => Ok(portal.recv().await),
            (None, None) => Ok(None),
        }
    }

    fn is_uipi_blocked(&self) -> bool {
        false
    }
}

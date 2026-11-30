//! Typed IPC messages between Browser UI and engine/process hosts.
//!
//! Messages stay process-agnostic so same-process channels can later become
//! cross-process without changing call sites.

use serde::{Deserialize, Serialize};

/// Stable identifier for a browser tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub u64);

/// Opaque handle for an engine-backed content view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViewHandle(pub u64);

/// Navigation / document load lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavState {
    Idle,
    Loading,
    Committed,
    Failed,
}

/// Permission kinds mediated by the Browser process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionKind {
    Notifications,
    Microphone,
    Camera,
    Geolocation,
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionDecision {
    Allow,
    Deny,
}

/// Commands from UI / Browser logic toward the engine host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BrowserCommand {
    CreateTab { tab_id: TabId },
    CloseTab { tab_id: TabId },
    ActivateTab { tab_id: TabId },
    Navigate { tab_id: TabId, url: String },
    GoBack { tab_id: TabId },
    GoForward { tab_id: TabId },
    Reload { tab_id: TabId },
    RecreateView { tab_id: TabId },
    ResolvePermission {
        tab_id: TabId,
        kind: PermissionKind,
        decision: PermissionDecision,
    },
}

/// Events emitted by the engine / content side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineEvent {
    ViewCreated {
        tab_id: TabId,
        view: ViewHandle,
    },
    TitleChanged {
        tab_id: TabId,
        title: String,
    },
    UrlChanged {
        tab_id: TabId,
        url: String,
    },
    NavStateChanged {
        tab_id: TabId,
        state: NavState,
    },
    LoadFailed {
        tab_id: TabId,
        message: String,
    },
    Crash {
        tab_id: TabId,
        reason: String,
    },
    PermissionRequested {
        tab_id: TabId,
        kind: PermissionKind,
        origin: String,
    },
    CanNavigateHistory {
        tab_id: TabId,
        can_go_back: bool,
        can_go_forward: bool,
    },
}

/// Envelope for future cross-process framing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcMessage {
    pub seq: u64,
    pub payload: IpcPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcPayload {
    Command(BrowserCommand),
    Event(EngineEvent),
}

impl IpcMessage {
    pub fn command(seq: u64, command: BrowserCommand) -> Self {
        Self {
            seq,
            payload: IpcPayload::Command(command),
        }
    }

    pub fn event(seq: u64, event: EngineEvent) -> Self {
        Self {
            seq,
            payload: IpcPayload::Event(event),
        }
    }
}

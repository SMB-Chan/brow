//! Typed boundaries: ShellCommand (UI→Session), EngineCommand/EngineEvent (Session↔Host).
//! Events are keyed by ViewHandle. TabId is Session-only; the engine never sees it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViewHandle(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NavigationId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PermissionRequestId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DownloadRequestId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Initiator {
    Browser,
    Renderer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavPhase {
    Idle,
    Started,
    Committed,
    Finished,
    Failed,
}

/// Legacy alias used during migration; prefer [`NavPhase`].
pub type NavState = NavPhase;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminateReason {
    Crashed,
    OutOfMemory,
    Killed,
}

/// UI → BrowserSession (validated, origin-checked at the shell boundary).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ShellCommand {
    CreateTab { url: Option<String> },
    CloseTab { tab: TabId },
    ActivateTab { tab: TabId },
    Navigate { input: String },
    GoBack,
    GoForward,
    Reload,
    Stop,
    ResolvePermission {
        req: PermissionRequestId,
        decision: PermissionDecision,
    },
    ResolveDownload {
        req: DownloadRequestId,
        decision: PermissionDecision,
    },
    /// debug-hooks: simulate renderer death on the active tab
    CrashActive,
    RequestPermission { kind: PermissionKind },
}

/// Session → EngineHost. Fire-and-forget except CreateView which returns a handle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineCommand {
    CreateView,
    DestroyView { view: ViewHandle },
    SetVisible { view: ViewHandle, visible: bool },
    Navigate { view: ViewHandle, url: String },
    GoBack { view: ViewHandle },
    GoForward { view: ViewHandle },
    Reload { view: ViewHandle },
    Stop { view: ViewHandle },
    ResolvePermission {
        req: PermissionRequestId,
        decision: PermissionDecision,
    },
}

/// Host → Session. Always keyed by ViewHandle (I5: drop unknown handles).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineEvent {
    ViewCreated {
        view: ViewHandle,
    },
    NavStarted {
        view: ViewHandle,
        nav: NavigationId,
        url: String,
        initiator: Initiator,
    },
    NavCommitted {
        view: ViewHandle,
        nav: NavigationId,
        url: String,
    },
    NavFinished {
        view: ViewHandle,
        nav: NavigationId,
    },
    NavFailed {
        view: ViewHandle,
        nav: NavigationId,
        url: String,
        error: String,
    },
    NavigationBlocked {
        view: ViewHandle,
        url: String,
        reason: String,
    },
    TitleChanged {
        view: ViewHandle,
        title: String,
    },
    HistoryChanged {
        view: ViewHandle,
        can_back: bool,
        can_fwd: bool,
    },
    RendererTerminated {
        view: ViewHandle,
        reason: TerminateReason,
    },
    PermissionRequested {
        view: ViewHandle,
        req: PermissionRequestId,
        kind: PermissionKind,
        origin: String,
    },
    NewWindowRequested {
        /// Opener content view.
        view: ViewHandle,
        url: String,
        /// If the host already created a related view (with_related_view), attach this.
        created_view: Option<ViewHandle>,
    },
    DownloadRequested {
        view: ViewHandle,
        req: DownloadRequestId,
        url: String,
        suggested_name: String,
    },
}

/// Framing envelope for a future cross-process host (not on the hot path yet).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcMessage {
    pub seq: u64,
    pub payload: IpcPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcPayload {
    Shell(ShellCommand),
    EngineCmd(EngineCommand),
    Event(EngineEvent),
}

/// Temporary compatibility alias while call sites migrate.
pub type BrowserCommand = ShellCommand;

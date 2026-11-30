use brow_ipc::{EngineEvent, PermissionDecision, PermissionKind, TabId, ViewHandle};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("unknown tab {0:?}")]
    UnknownTab(TabId),
    #[error("unknown view {0:?}")]
    UnknownView(ViewHandle),
    #[error("engine failure: {0}")]
    Failure(String),
}

/// Callback surface from embedded content back into the Browser process.
pub trait EngineListener: Send {
    fn on_title_changed(&mut self, tab_id: TabId, title: String);
    fn on_url_changed(&mut self, tab_id: TabId, url: String);
    fn on_loading(&mut self, tab_id: TabId, loading: bool);
    fn on_load_failed(&mut self, tab_id: TabId, message: String);
    fn on_crash(&mut self, tab_id: TabId, reason: String);
    fn on_permission_requested(&mut self, tab_id: TabId, kind: PermissionKind, origin: String);
    fn on_history_changed(&mut self, tab_id: TabId, can_go_back: bool, can_go_forward: bool);
}

/// No-op listener used before Browser wires its own handler.
#[derive(Debug, Default)]
pub struct NullListener;

impl EngineListener for NullListener {
    fn on_title_changed(&mut self, _tab_id: TabId, _title: String) {}
    fn on_url_changed(&mut self, _tab_id: TabId, _url: String) {}
    fn on_loading(&mut self, _tab_id: TabId, _loading: bool) {}
    fn on_load_failed(&mut self, _tab_id: TabId, _message: String) {}
    fn on_crash(&mut self, _tab_id: TabId, _reason: String) {}
    fn on_permission_requested(
        &mut self,
        _tab_id: TabId,
        _kind: PermissionKind,
        _origin: String,
    ) {
    }
    fn on_history_changed(
        &mut self,
        _tab_id: TabId,
        _can_go_back: bool,
        _can_go_forward: bool,
    ) {
    }
}

/// Thin adapter over an embedded engine implementation.
pub trait EngineHost {
    fn create_view(&mut self, tab_id: TabId) -> Result<ViewHandle, EngineError>;
    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError>;
    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError>;
    fn resolve_permission(
        &mut self,
        view: ViewHandle,
        kind: PermissionKind,
        decision: PermissionDecision,
    ) -> Result<(), EngineError>;
    /// Simulate a renderer crash for isolation experiments.
    fn simulate_crash(&mut self, view: ViewHandle, reason: &str) -> Result<(), EngineError>;
    /// Drain engine-originated events (title/url/load/crash/permission).
    fn drain_events(&mut self) -> Vec<EngineEvent>;
}

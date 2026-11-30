//! P10 CEF host scaffold.
//!
//! This module is enabled by `cef-backend` but does **not** link the `cef` crate yet.
//! Binding candidate: [`cef`](https://crates.io/crates/cef) 158.x (tauri-apps/cef-rs).
//! See `docs/cef_spike.md` for the verified hard parts and exit criteria.
//!
//! When a real CEF runtime is wired, this type should implement [`EngineHost`] with the
//! same event order as [`crate::SimEngineHost`] / [`crate::WebKitGtkHost`] so
//! `brow-browser` contract tests pass unchanged.

use brow_ipc::{
    EngineEvent, PermissionDecision, PermissionRequestId, ViewHandle,
};

use crate::host::{EngineError, EngineHost};

/// Placeholder CEF adapter. All operations fail until the `cef` runtime is linked.
pub struct CefHost {
    next_view: u64,
    events: Vec<EngineEvent>,
}

impl CefHost {
    pub fn new() -> Self {
        Self {
            next_view: 1,
            events: Vec::new(),
        }
    }
}

impl Default for CefHost {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineHost for CefHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError> {
        let view = ViewHandle(self.next_view);
        self.next_view += 1;
        self.events.push(EngineEvent::ViewCreated { view });
        Err(EngineError::Failure(
            "cef-backend scaffold: link cef runtime (see docs/cef_spike.md)".into(),
        ))
    }

    fn destroy_view(&mut self, _view: ViewHandle) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn navigate(&mut self, _view: ViewHandle, _url: &str) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn go_back(&mut self, _view: ViewHandle) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn go_forward(&mut self, _view: ViewHandle) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn reload(&mut self, _view: ViewHandle) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn stop(&mut self, _view: ViewHandle) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn set_visible(&mut self, _view: ViewHandle, _visible: bool) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn resolve_permission(
        &mut self,
        _req: PermissionRequestId,
        _decision: PermissionDecision,
    ) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn begin_download(&mut self, _view: ViewHandle, _url: &str) -> Result<(), EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn view_responsive(&self, _view: ViewHandle) -> Result<bool, EngineError> {
        Err(EngineError::Failure("cef-backend scaffold: not linked".into()))
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }
}

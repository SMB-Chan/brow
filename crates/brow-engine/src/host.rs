use brow_ipc::{EngineCommand, EngineEvent, PermissionDecision, PermissionRequestId, ViewHandle};
#[cfg(feature = "debug-hooks")]
use brow_ipc::PermissionKind;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("unknown view {0:?}")]
    UnknownView(ViewHandle),
    #[error("engine failure: {0}")]
    Failure(String),
}

/// Thin adapter over an embedded engine. Commands return only handle allocation
/// or immediate argument errors (I7). Engine state arrives exclusively as events.
pub trait EngineHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError>;
    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError>;
    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn stop(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError>;
    fn resolve_permission(
        &mut self,
        req: PermissionRequestId,
        decision: PermissionDecision,
    ) -> Result<(), EngineError>;
    /// Resume a download the Browser UI allowed (after an earlier deny-in-handler).
    fn begin_download(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError>;
    /// Whether the view's renderer still appears responsive (isolation probe after crash).
    fn view_responsive(&self, view: ViewHandle) -> Result<bool, EngineError>;
    fn execute(&mut self, cmd: EngineCommand) -> Result<Option<ViewHandle>, EngineError> {
        match cmd {
            EngineCommand::CreateView => self.create_view().map(Some),
            EngineCommand::DestroyView { view } => {
                self.destroy_view(view)?;
                Ok(None)
            }
            EngineCommand::SetVisible { view, visible } => {
                self.set_visible(view, visible)?;
                Ok(None)
            }
            EngineCommand::Navigate { view, url } => {
                self.navigate(view, &url)?;
                Ok(None)
            }
            EngineCommand::GoBack { view } => {
                self.go_back(view)?;
                Ok(None)
            }
            EngineCommand::GoForward { view } => {
                self.go_forward(view)?;
                Ok(None)
            }
            EngineCommand::Reload { view } => {
                self.reload(view)?;
                Ok(None)
            }
            EngineCommand::Stop { view } => {
                self.stop(view)?;
                Ok(None)
            }
            EngineCommand::ResolvePermission { req, decision } => {
                self.resolve_permission(req, decision)?;
                Ok(None)
            }
        }
    }
    /// Drain engine-originated events. Prefer EventSink wake-on-event (P8).
    fn drain_events(&mut self) -> Vec<EngineEvent>;

    /// Access demo/test hooks when `debug-hooks` is enabled (F17).
    #[cfg(feature = "debug-hooks")]
    fn debug_hooks(&mut self) -> &mut dyn EngineDebugHooks;
}

/// Test / demo hooks. Not part of the production command surface (F17).
#[cfg(feature = "debug-hooks")]
pub trait EngineDebugHooks {
    fn kill_renderer(&mut self, view: ViewHandle) -> Result<(), EngineError>;
    fn inject_permission_request(
        &mut self,
        view: ViewHandle,
        kind: PermissionKind,
        origin: &str,
    ) -> Result<(), EngineError>;
}

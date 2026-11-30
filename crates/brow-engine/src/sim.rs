//! Deterministic test double with the same EngineEvent order as WebKitGtkHost.
//! Educational process-role table is optional print-out only.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use brow_ipc::{
    EngineEvent, Initiator, NavigationId, PermissionDecision, PermissionKind, PermissionRequestId,
    TerminateReason, ViewHandle,
};
use tracing::info;

use crate::host::{EngineError, EngineHost};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimProcessRole {
    Browser,
    Renderer,
    Gpu,
    Utility,
}

#[derive(Debug, Clone)]
pub struct SimProcessInfo {
    pub role: SimProcessRole,
    pub pid_hint: u32,
    pub view: Option<ViewHandle>,
}

struct SimView {
    committed_url: String,
    pending_url: Option<String>,
    visible: bool,
    crashed: bool,
    /// Engine-owned history stack (index points at current entry).
    history: Vec<String>,
    history_index: usize,
    renderer_pid_hint: u32,
    active_nav: Option<NavigationId>,
}

/// Simulator host used in contract / session tests.
pub struct SimEngineHost {
    views: HashMap<ViewHandle, SimView>,
    next_view: u64,
    next_nav: u64,
    next_perm: u64,
    next_pid: u32,
    processes: Vec<SimProcessInfo>,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
    /// Pending async nav steps: each pump drains one step per view FIFO.
    pending_steps: Vec<EngineEvent>,
}

impl Default for SimEngineHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SimEngineHost {
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let mut host = Self {
            views: HashMap::new(),
            next_view: 1,
            next_nav: 1,
            next_perm: 1,
            next_pid: 1000,
            processes: Vec::new(),
            event_tx,
            event_rx,
            pending_steps: Vec::new(),
        };
        host.spawn_process(SimProcessRole::Browser, None);
        host.spawn_process(SimProcessRole::Gpu, None);
        host
    }

    pub fn processes(&self) -> &[SimProcessInfo] {
        &self.processes
    }

    fn spawn_process(&mut self, role: SimProcessRole, view: Option<ViewHandle>) -> u32 {
        let pid = self.next_pid;
        self.next_pid += 1;
        self.processes.push(SimProcessInfo {
            role,
            pid_hint: pid,
            view,
        });
        info!(?role, pid_hint = pid, ?view, "sim process registered");
        pid
    }

    fn emit_now(&self, event: EngineEvent) {
        let _ = self.event_tx.send(event);
    }

    fn queue_nav_pipeline(
        &mut self,
        view: ViewHandle,
        url: String,
        initiator: Initiator,
        update_history: bool,
    ) -> Result<(), EngineError> {
        let nav = NavigationId(self.next_nav);
        self.next_nav += 1;

        {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.crashed {
                return Err(EngineError::Failure("renderer crashed".into()));
            }
            state.pending_url = Some(url.clone());
            state.active_nav = Some(nav);
            if update_history {
                // Truncate forward entries, push new URL (like a real navigation).
                let next = state.history_index + 1;
                if next < state.history.len() {
                    state.history.truncate(next);
                }
                // Avoid duplicating if navigating to the same as current via replace of blank-only start.
                state.history.push(url.clone());
                state.history_index = state.history.len() - 1;
            }
        }

        self.pending_steps.push(EngineEvent::NavStarted {
            view,
            nav,
            url: url.clone(),
            initiator,
        });
        self.pending_steps.push(EngineEvent::NavCommitted {
            view,
            nav,
            url: url.clone(),
        });
        self.pending_steps
            .push(EngineEvent::NavFinished { view, nav });
        self.pending_steps.push(EngineEvent::TitleChanged {
            view,
            title: format!("Sim: {url}"),
        });
        let (can_back, can_fwd) = self.history_flags(view);
        self.pending_steps.push(EngineEvent::HistoryChanged {
            view,
            can_back,
            can_fwd,
        });
        Ok(())
    }

    fn history_flags(&self, view: ViewHandle) -> (bool, bool) {
        self.views
            .get(&view)
            .map(|s| {
                (
                    s.history_index > 0,
                    s.history_index + 1 < s.history.len(),
                )
            })
            .unwrap_or((false, false))
    }

    /// Advance simulated async navigation by flushing all pending steps into the event channel.
    pub fn flush_pending(&mut self) {
        let steps: Vec<_> = self.pending_steps.drain(..).collect();
        for ev in steps {
            if let EngineEvent::NavCommitted { view, ref url, .. } = ev {
                if let Some(state) = self.views.get_mut(&view) {
                    state.committed_url = url.clone();
                    state.pending_url = None;
                }
            }
            self.emit_now(ev);
        }
    }
}

impl EngineHost for SimEngineHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError> {
        let handle = ViewHandle(self.next_view);
        self.next_view += 1;
        let renderer_pid = self.spawn_process(SimProcessRole::Renderer, Some(handle));
        self.views.insert(
            handle,
            SimView {
                committed_url: "about:blank".into(),
                pending_url: None,
                visible: false,
                crashed: false,
                history: vec!["about:blank".into()],
                history_index: 0,
                renderer_pid_hint: renderer_pid,
                active_nav: None,
            },
        );
        self.emit_now(EngineEvent::ViewCreated { view: handle });
        self.emit_now(EngineEvent::HistoryChanged {
            view: handle,
            can_back: false,
            can_fwd: false,
        });
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        self.processes
            .retain(|p| p.pid_hint != state.renderer_pid_hint);
        self.pending_steps.retain(|ev| match ev {
            EngineEvent::NavStarted { view: v, .. }
            | EngineEvent::NavCommitted { view: v, .. }
            | EngineEvent::NavFinished { view: v, .. }
            | EngineEvent::NavFailed { view: v, .. }
            | EngineEvent::TitleChanged { view: v, .. }
            | EngineEvent::HistoryChanged { view: v, .. } => *v != view,
            _ => true,
        });
        Ok(())
    }

    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        self.queue_nav_pipeline(view, url.to_string(), Initiator::Browser, true)
    }

    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let url = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.crashed {
                return Err(EngineError::Failure("renderer crashed".into()));
            }
            if state.history_index == 0 {
                return Ok(());
            }
            state.history_index -= 1;
            state.history[state.history_index].clone()
        };
        // History traversal must NOT truncate/re-push (F10).
        self.queue_nav_pipeline(view, url, Initiator::Browser, false)
    }

    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let url = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.crashed {
                return Err(EngineError::Failure("renderer crashed".into()));
            }
            if state.history_index + 1 >= state.history.len() {
                return Ok(());
            }
            state.history_index += 1;
            state.history[state.history_index].clone()
        };
        self.queue_nav_pipeline(view, url, Initiator::Browser, false)
    }

    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let url = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .committed_url
            .clone();
        self.queue_nav_pipeline(view, url, Initiator::Browser, false)
    }

    fn stop(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let _ = self.views.get(&view).ok_or(EngineError::UnknownView(view))?;
        self.pending_steps.retain(|ev| match ev {
            EngineEvent::NavStarted { view: v, .. }
            | EngineEvent::NavCommitted { view: v, .. }
            | EngineEvent::NavFinished { view: v, .. }
            | EngineEvent::TitleChanged { view: v, .. }
            | EngineEvent::HistoryChanged { view: v, .. } => *v != view,
            _ => true,
        });
        Ok(())
    }

    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError> {
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        state.visible = visible;
        Ok(())
    }

    fn resolve_permission(
        &mut self,
        _req: PermissionRequestId,
        _decision: PermissionDecision,
    ) -> Result<(), EngineError> {
        Ok(())
    }

    fn begin_download(&mut self, view: ViewHandle, _url: &str) -> Result<(), EngineError> {
        let _ = self.views.get(&view).ok_or(EngineError::UnknownView(view))?;
        Ok(())
    }

    fn view_responsive(&self, view: ViewHandle) -> Result<bool, EngineError> {
        let state = self.views.get(&view).ok_or(EngineError::UnknownView(view))?;
        Ok(!state.crashed)
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        self.flush_pending();
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }

    #[cfg(feature = "debug-hooks")]
    fn debug_hooks(&mut self) -> &mut dyn crate::EngineDebugHooks {
        self
    }
}

#[cfg(feature = "debug-hooks")]
impl crate::EngineDebugHooks for SimEngineHost {
    fn kill_renderer(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        state.crashed = true;
        state.visible = false;
        self.emit_now(EngineEvent::RendererTerminated {
            view,
            reason: TerminateReason::Killed,
        });
        Ok(())
    }

    fn inject_permission_request(
        &mut self,
        view: ViewHandle,
        kind: PermissionKind,
        origin: &str,
    ) -> Result<(), EngineError> {
        let _ = self.views.get(&view).ok_or(EngineError::UnknownView(view))?;
        let req = PermissionRequestId(self.next_perm);
        self.next_perm += 1;
        self.emit_now(EngineEvent::PermissionRequested {
            view,
            req,
            kind,
            origin: origin.to_string(),
        });
        Ok(())
    }
}

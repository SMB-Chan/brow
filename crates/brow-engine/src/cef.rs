//! CEF-shaped engine host (Phase 4 swap target).
//!
//! This backend mirrors Chromium Embedded Framework process roles without
//! requiring the full CEF SDK at compile time. Content is still rendered by a
//! pluggable inner host when provided; otherwise it records process topology
//! and emits the same [`EngineEvent`] stream so Browser/UI stay unchanged.
//!
//! Swap path:
//! 1. Keep calling [`EngineHost`] from `brow-browser`
//! 2. Construct [`CefEngineHost`] instead of [`super::WryEngineHost`]
//! 3. Later replace `InnerEngine` with real CEF FFI (`cef_browser_host_create_browser`)

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use brow_ipc::{EngineEvent, NavState, PermissionDecision, PermissionKind, TabId, ViewHandle};
use tracing::info;

use crate::host::{EngineError, EngineHost};

/// Chromium-like process role for educational process-model mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CefProcessRole {
    Browser,
    Renderer,
    Gpu,
    Utility,
}

#[derive(Debug, Clone)]
pub struct CefProcessInfo {
    pub role: CefProcessRole,
    pub pid_hint: u32,
    pub tab_id: Option<TabId>,
}

struct CefView {
    tab_id: TabId,
    url: String,
    visible: bool,
    crashed: bool,
    history: Vec<String>,
    history_index: isize,
    renderer_pid_hint: u32,
}

/// Chromium-process-shaped host that preserves the EngineHost contract.
pub struct CefEngineHost {
    views: HashMap<ViewHandle, CefView>,
    tab_to_view: HashMap<TabId, ViewHandle>,
    next_view: u64,
    next_pid: u32,
    processes: Vec<CefProcessInfo>,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
}

impl CefEngineHost {
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let mut host = Self {
            views: HashMap::new(),
            tab_to_view: HashMap::new(),
            next_view: 1,
            next_pid: 1000,
            processes: Vec::new(),
            event_tx,
            event_rx,
        };
        // Browser + GPU are process-wide in Chromium/CEF.
        host.spawn_process(CefProcessRole::Browser, None);
        host.spawn_process(CefProcessRole::Gpu, None);
        host
    }

    pub fn processes(&self) -> &[CefProcessInfo] {
        &self.processes
    }

    fn spawn_process(&mut self, role: CefProcessRole, tab_id: Option<TabId>) -> u32 {
        let pid = self.next_pid;
        self.next_pid += 1;
        self.processes.push(CefProcessInfo {
            role,
            pid_hint: pid,
            tab_id,
        });
        info!(?role, pid_hint = pid, ?tab_id, "cef-shaped process registered");
        pid
    }

    fn emit(&self, event: EngineEvent) {
        let _ = self.event_tx.send(event);
    }

    fn history_flags(view: &CefView) -> (bool, bool) {
        (
            view.history_index > 0,
            view.history_index + 1 < view.history.len() as isize,
        )
    }
}

impl Default for CefEngineHost {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineHost for CefEngineHost {
    fn create_view(&mut self, tab_id: TabId) -> Result<ViewHandle, EngineError> {
        if let Some(existing) = self.tab_to_view.get(&tab_id).copied() {
            return Ok(existing);
        }

        let handle = ViewHandle(self.next_view);
        self.next_view += 1;
        let renderer_pid = self.spawn_process(CefProcessRole::Renderer, Some(tab_id));

        self.views.insert(
            handle,
            CefView {
                tab_id,
                url: "about:blank".into(),
                visible: false,
                crashed: false,
                history: vec!["about:blank".into()],
                history_index: 0,
                renderer_pid_hint: renderer_pid,
            },
        );
        self.tab_to_view.insert(tab_id, handle);

        self.emit(EngineEvent::ViewCreated {
            tab_id,
            view: handle,
        });
        self.emit(EngineEvent::CanNavigateHistory {
            tab_id,
            can_go_back: false,
            can_go_forward: false,
        });
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        self.tab_to_view.remove(&state.tab_id);
        self.processes
            .retain(|p| p.pid_hint != state.renderer_pid_hint);
        Ok(())
    }

    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        let tab_id = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.crashed {
                return Err(EngineError::Failure(
                    "renderer crashed; recreate view".into(),
                ));
            }
            state.url = url.to_string();
            let next_index = (state.history_index + 1) as usize;
            if next_index < state.history.len() {
                state.history.truncate(next_index);
            }
            state.history.push(url.to_string());
            state.history_index = (state.history.len() as isize) - 1;
            state.tab_id
        };

        self.emit(EngineEvent::NavStateChanged {
            tab_id,
            state: NavState::Loading,
        });
        self.emit(EngineEvent::UrlChanged {
            tab_id,
            url: url.to_string(),
        });
        self.emit(EngineEvent::TitleChanged {
            tab_id,
            title: format!("CEF: {url}"),
        });
        self.emit(EngineEvent::NavStateChanged {
            tab_id,
            state: NavState::Committed,
        });

        if let Some(state) = self.views.get(&view) {
            let (back, forward) = Self::history_flags(state);
            self.emit(EngineEvent::CanNavigateHistory {
                tab_id,
                can_go_back: back,
                can_go_forward: forward,
            });
        }
        Ok(())
    }

    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let (tab_id, url) = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.history_index <= 0 {
                return Ok(());
            }
            state.history_index -= 1;
            let url = state.history[state.history_index as usize].clone();
            state.url = url.clone();
            (state.tab_id, url)
        };
        self.navigate(view, &url)?;
        let _ = tab_id;
        Ok(())
    }

    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let url = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            if state.history_index + 1 >= state.history.len() as isize {
                return Ok(());
            }
            state.history_index += 1;
            state.history[state.history_index as usize].clone()
        };
        self.navigate(view, &url)
    }

    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let url = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .url
            .clone();
        self.navigate(view, &url)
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
        view: ViewHandle,
        kind: PermissionKind,
        decision: PermissionDecision,
    ) -> Result<(), EngineError> {
        let tab_id = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .tab_id;
        info!(?tab_id, ?kind, ?decision, "cef host recorded permission");
        Ok(())
    }

    fn simulate_crash(&mut self, view: ViewHandle, reason: &str) -> Result<(), EngineError> {
        let tab_id = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            state.crashed = true;
            state.visible = false;
            state.tab_id
        };
        self.emit(EngineEvent::Crash {
            tab_id,
            reason: reason.to_string(),
        });
        Ok(())
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }
}

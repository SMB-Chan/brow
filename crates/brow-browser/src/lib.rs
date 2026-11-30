//! Browser-process logic separated from windowing / widgets.

mod permission;
mod tab;

use brow_engine::EngineHost;
use brow_ipc::{
    BrowserCommand, EngineEvent, NavState, PermissionDecision, PermissionKind, TabId, ViewHandle,
};
use brow_net::NetworkPolicy;
use tracing::{info, warn};

pub use permission::{PermissionPrompt, PermissionRecord};
pub use tab::{Tab, TabManager};

/// Snapshot consumed by the shell UI (HTML chrome or native widgets).
#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    pub permission_prompt: Option<PermissionPrompt>,
    pub status: String,
}

/// Owns tab state, policy, and command/event handling. UI stays thin.
pub struct BrowserSession {
    tabs: TabManager,
    policy: NetworkPolicy,
    permission_prompt: Option<PermissionPrompt>,
    permission_log: Vec<PermissionRecord>,
    status: String,
    ipc_seq: u64,
    auto_recreate_on_crash: bool,
}

impl Default for BrowserSession {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserSession {
    pub fn new() -> Self {
        Self {
            tabs: TabManager::new(),
            policy: NetworkPolicy::default(),
            permission_prompt: None,
            permission_log: Vec::new(),
            status: "Ready".into(),
            ipc_seq: 0,
            auto_recreate_on_crash: true,
        }
    }

    pub fn policy_mut(&mut self) -> &mut NetworkPolicy {
        &mut self.policy
    }

    pub fn set_auto_recreate_on_crash(&mut self, enabled: bool) {
        self.auto_recreate_on_crash = enabled;
    }

    pub fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            tabs: self.tabs.tabs().to_vec(),
            active_tab: self.tabs.active_id(),
            permission_prompt: self.permission_prompt.clone(),
            status: self.status.clone(),
        }
    }

    pub fn permission_log(&self) -> &[PermissionRecord] {
        &self.permission_log
    }

    pub fn next_seq(&mut self) -> u64 {
        self.ipc_seq += 1;
        self.ipc_seq
    }

    pub fn ensure_initial_tab(&mut self, engine: &mut dyn EngineHost) {
        if self.tabs.is_empty() {
            let _ = self.handle_command(engine, BrowserCommand::CreateTab { tab_id: TabId(0) });
            if let Some(id) = self.tabs.active_id() {
                let _ = self.handle_command(
                    engine,
                    BrowserCommand::Navigate {
                        tab_id: id,
                        url: "https://example.com".into(),
                    },
                );
            }
        }
    }

    pub fn handle_command(
        &mut self,
        engine: &mut dyn EngineHost,
        command: BrowserCommand,
    ) -> Result<(), String> {
        let seq = self.next_seq();
        info!(seq, ?command, "browser command");

        match command {
            BrowserCommand::CreateTab { tab_id } => {
                let id = if tab_id.0 == 0 && self.tabs.is_empty() {
                    self.tabs.allocate_id()
                } else if self.tabs.get(tab_id).is_some() {
                    tab_id
                } else if tab_id.0 != 0 {
                    self.tabs.allocate_specific(tab_id)
                } else {
                    self.tabs.allocate_id()
                };

                let view = engine
                    .create_view(id)
                    .map_err(|e| e.to_string())?;
                self.tabs.attach_view(id, view);
                self.tabs.activate(id);
                self.update_visibility(engine)?;
                self.status = format!("Tab {} created", id.0);
            }
            BrowserCommand::CloseTab { tab_id } => {
                if let Some(tab) = self.tabs.remove(tab_id) {
                    if let Some(view) = tab.view {
                        engine.destroy_view(view).map_err(|e| e.to_string())?;
                    }
                }
                self.update_visibility(engine)?;
                self.status = format!("Tab {} closed", tab_id.0);
            }
            BrowserCommand::ActivateTab { tab_id } => {
                if self.tabs.get(tab_id).is_none() {
                    return Err(format!("unknown tab {tab_id:?}"));
                }
                self.tabs.activate(tab_id);
                self.update_visibility(engine)?;
                self.status = format!("Tab {} active", tab_id.0);
            }
            BrowserCommand::Navigate { tab_id, url } => {
                let url = self.policy.check_navigation(&url).map_err(|e| e.to_string())?;
                let view = self.ensure_view(engine, tab_id)?;
                self.tabs.set_nav_state(tab_id, NavState::Loading);
                self.tabs.set_url(tab_id, url.clone());
                engine.navigate(view, &url).map_err(|e| e.to_string())?;
                self.status = format!("Loading {url}");
            }
            BrowserCommand::GoBack { tab_id } => {
                let view = self.view_of(tab_id)?;
                engine.go_back(view).map_err(|e| e.to_string())?;
            }
            BrowserCommand::GoForward { tab_id } => {
                let view = self.view_of(tab_id)?;
                engine.go_forward(view).map_err(|e| e.to_string())?;
            }
            BrowserCommand::Reload { tab_id } => {
                let view = self.view_of(tab_id)?;
                engine.reload(view).map_err(|e| e.to_string())?;
            }
            BrowserCommand::RecreateView { tab_id } => {
                self.recreate_view(engine, tab_id)?;
                self.status = format!("Recreated renderer for tab {}", tab_id.0);
            }
            BrowserCommand::ResolvePermission {
                tab_id,
                kind,
                decision,
            } => {
                self.resolve_permission(engine, tab_id, kind, decision)?;
            }
        }
        Ok(())
    }

    pub fn handle_event(
        &mut self,
        engine: &mut dyn EngineHost,
        event: EngineEvent,
    ) -> Result<(), String> {
        let seq = self.next_seq();
        info!(seq, ?event, "engine event");

        match event {
            EngineEvent::ViewCreated { tab_id, view } => {
                self.tabs.attach_view(tab_id, view);
            }
            EngineEvent::TitleChanged { tab_id, title } => {
                self.tabs.set_title(tab_id, title);
            }
            EngineEvent::UrlChanged { tab_id, url } => {
                self.tabs.set_url(tab_id, url);
            }
            EngineEvent::NavStateChanged { tab_id, state } => {
                self.tabs.set_nav_state(tab_id, state);
                if state == NavState::Committed {
                    self.status = "Loaded".into();
                }
            }
            EngineEvent::LoadFailed { tab_id, message } => {
                self.tabs.set_nav_state(tab_id, NavState::Failed);
                self.status = format!("Load failed: {message}");
            }
            EngineEvent::Crash { tab_id, reason } => {
                self.tabs.mark_crashed(tab_id, true);
                self.status = format!("Tab {} crashed: {reason}", tab_id.0);
                warn!(?tab_id, %reason, "tab renderer crash");
                if self.auto_recreate_on_crash {
                    self.recreate_view(engine, tab_id)?;
                    if let Some(tab) = self.tabs.get(tab_id) {
                        let url = tab.url.clone();
                        let view = self.view_of(tab_id)?;
                        engine.navigate(view, &url).map_err(|e| e.to_string())?;
                    }
                    self.status =
                        format!("Tab {} recovered after crash", tab_id.0);
                }
            }
            EngineEvent::PermissionRequested {
                tab_id,
                kind,
                origin,
            } => {
                self.permission_prompt = Some(PermissionPrompt {
                    tab_id,
                    kind,
                    origin,
                });
                self.status = format!("Permission requested: {kind:?}");
            }
            EngineEvent::CanNavigateHistory {
                tab_id,
                can_go_back,
                can_go_forward,
            } => {
                self.tabs
                    .set_history_flags(tab_id, can_go_back, can_go_forward);
            }
        }
        Ok(())
    }

    pub fn pump_engine(&mut self, engine: &mut dyn EngineHost) -> Result<(), String> {
        let events = engine.drain_events();
        for event in events {
            self.handle_event(engine, event)?;
        }
        Ok(())
    }

    fn recreate_view(&mut self, engine: &mut dyn EngineHost, tab_id: TabId) -> Result<(), String> {
        if let Some(old) = self.tabs.get(tab_id).and_then(|t| t.view) {
            let _ = engine.destroy_view(old);
        }
        let view = engine.create_view(tab_id).map_err(|e| e.to_string())?;
        self.tabs.attach_view(tab_id, view);
        self.tabs.mark_crashed(tab_id, false);
        self.update_visibility(engine)?;
        Ok(())
    }

    fn resolve_permission(
        &mut self,
        engine: &mut dyn EngineHost,
        tab_id: TabId,
        kind: PermissionKind,
        decision: PermissionDecision,
    ) -> Result<(), String> {
        let origin = self
            .permission_prompt
            .as_ref()
            .map(|p| p.origin.clone())
            .unwrap_or_default();
        let view = self.view_of(tab_id)?;
        engine
            .resolve_permission(view, kind, decision)
            .map_err(|e| e.to_string())?;
        self.permission_log.push(PermissionRecord {
            tab_id,
            kind,
            decision,
            origin,
        });
        self.permission_prompt = None;
        self.status = format!("Permission {kind:?} -> {decision:?}");
        Ok(())
    }

    fn ensure_view(
        &mut self,
        engine: &mut dyn EngineHost,
        tab_id: TabId,
    ) -> Result<ViewHandle, String> {
        if let Some(view) = self.tabs.get(tab_id).and_then(|t| t.view) {
            if !self.tabs.get(tab_id).map(|t| t.crashed).unwrap_or(true) {
                return Ok(view);
            }
        }
        if self.tabs.get(tab_id).is_none() {
            self.tabs.allocate_specific(tab_id);
        }
        let view = engine.create_view(tab_id).map_err(|e| e.to_string())?;
        self.tabs.attach_view(tab_id, view);
        self.tabs.mark_crashed(tab_id, false);
        Ok(view)
    }

    fn view_of(&self, tab_id: TabId) -> Result<ViewHandle, String> {
        self.tabs
            .get(tab_id)
            .and_then(|t| t.view)
            .ok_or_else(|| format!("tab {tab_id:?} has no view"))
    }

    fn update_visibility(&mut self, engine: &mut dyn EngineHost) -> Result<(), String> {
        let active = self.tabs.active_id();
        let pairs: Vec<(TabId, Option<ViewHandle>)> = self
            .tabs
            .tabs()
            .iter()
            .map(|t| (t.id, t.view))
            .collect();
        for (id, view) in pairs {
            if let Some(view) = view {
                let visible = Some(id) == active;
                engine
                    .set_visible(view, visible)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

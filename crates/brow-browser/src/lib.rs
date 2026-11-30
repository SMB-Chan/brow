//! Browser-process logic separated from windowing / widgets.

mod permission;
mod tab;

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use brow_engine::EngineHost;
use brow_ipc::{
    DownloadRequestId, EngineEvent, Initiator, NavPhase, PermissionDecision, PermissionRequestId,
    ShellCommand, TabId, TerminateReason, ViewHandle,
};
use brow_net::NetworkPolicy;
use tracing::{info, warn};

pub use permission::{DownloadPrompt, PermissionPrompt, PermissionRecord};
pub use tab::{Tab, TabManager};

#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub version: u64,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    pub permission_prompt: Option<PermissionPrompt>,
    pub download_prompt: Option<DownloadPrompt>,
    pub status: String,
    pub last_error: Option<String>,
}

pub struct BrowserSession {
    tabs: TabManager,
    policy: NetworkPolicy,
    /// Per-tab FIFO of pending permission prompts (I3).
    permission_queues: std::collections::HashMap<TabId, VecDeque<PermissionPrompt>>,
    permission_log: Vec<PermissionRecord>,
    download_queues: std::collections::HashMap<TabId, VecDeque<DownloadPrompt>>,
    status: String,
    last_error: Option<String>,
    ui_version: u64,
    /// Max auto-reloads after crash within 60s window.
    crash_auto_reloads: u32,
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
            permission_queues: std::collections::HashMap::new(),
            permission_log: Vec::new(),
            download_queues: std::collections::HashMap::new(),
            status: "Ready".into(),
            last_error: None,
            ui_version: 1,
            crash_auto_reloads: 2,
        }
    }

    pub fn policy_mut(&mut self) -> &mut NetworkPolicy {
        &mut self.policy
    }

    fn bump(&mut self) {
        self.ui_version = self.ui_version.saturating_add(1);
    }

    pub fn snapshot(&self) -> UiSnapshot {
        let active = self.tabs.active_id();
        let permission_prompt = active.and_then(|id| {
            self.permission_queues
                .get(&id)
                .and_then(|q| q.front().cloned())
        });
        let download_prompt = active.and_then(|id| {
            self.download_queues
                .get(&id)
                .and_then(|q| q.front().cloned())
        });
        UiSnapshot {
            version: self.ui_version,
            tabs: self.tabs.tabs().to_vec(),
            active_tab: active,
            permission_prompt,
            download_prompt,
            status: self.status.clone(),
            last_error: self.last_error.clone(),
        }
    }

    pub fn permission_log(&self) -> &[PermissionRecord] {
        &self.permission_log
    }

    pub fn ensure_initial_tab(&mut self, engine: &mut dyn EngineHost) {
        if self.tabs.is_empty() {
            let _ = self.handle_shell(
                engine,
                ShellCommand::CreateTab {
                    url: Some("https://example.com".into()),
                },
            );
        }
    }

    pub fn handle_shell(
        &mut self,
        engine: &mut dyn EngineHost,
        command: ShellCommand,
    ) -> Result<(), String> {
        info!(?command, "shell command");
        let result = self.handle_shell_inner(engine, command);
        if let Err(ref err) = result {
            self.last_error = Some(err.clone());
            self.status = format!("Error: {err}");
            self.bump();
        } else {
            self.last_error = None;
        }
        result
    }

    /// Compatibility wrapper for older call sites.
    pub fn handle_command(
        &mut self,
        engine: &mut dyn EngineHost,
        command: ShellCommand,
    ) -> Result<(), String> {
        self.handle_shell(engine, command)
    }

    fn handle_shell_inner(
        &mut self,
        engine: &mut dyn EngineHost,
        command: ShellCommand,
    ) -> Result<(), String> {
        match command {
            ShellCommand::CreateTab { url } => {
                let id = self.tabs.allocate(None);
                let view = engine.create_view().map_err(|e| e.to_string())?;
                self.tabs.attach_view(id, view);
                self.tabs.activate(id);
                self.update_visibility(engine)?;
                self.status = format!("Tab {} created", id.0);
                self.bump();
                if let Some(input) = url {
                    self.navigate_active(engine, &input)?;
                }
            }
            ShellCommand::CloseTab { tab } => {
                self.auto_deny_all(tab);
                if let Some(removed) = self.tabs.remove(tab) {
                    if let Some(view) = removed.view {
                        let _ = engine.destroy_view(view);
                    }
                }
                self.permission_queues.remove(&tab);
                self.download_queues.remove(&tab);
                self.update_visibility(engine)?;
                self.status = format!("Tab {} closed", tab.0);
                self.bump();
            }
            ShellCommand::ActivateTab { tab } => {
                if self.tabs.get(tab).is_none() {
                    return Err(format!("unknown tab {tab:?}"));
                }
                self.tabs.activate(tab);
                self.update_visibility(engine)?;
                self.status = format!("Tab {} active", tab.0);
                self.bump();
            }
            ShellCommand::Navigate { input } => {
                self.navigate_active(engine, &input)?;
            }
            ShellCommand::GoBack => {
                let view = self.active_view()?;
                engine.go_back(view).map_err(|e| e.to_string())?;
            }
            ShellCommand::GoForward => {
                let view = self.active_view()?;
                engine.go_forward(view).map_err(|e| e.to_string())?;
            }
            ShellCommand::Reload => {
                let view = self.active_view()?;
                engine.reload(view).map_err(|e| e.to_string())?;
            }
            ShellCommand::Stop => {
                let view = self.active_view()?;
                engine.stop(view).map_err(|e| e.to_string())?;
            }
            ShellCommand::ResolvePermission { req, decision } => {
                self.resolve_permission(engine, req, decision)?;
            }
            ShellCommand::ResolveDownload { req, decision } => {
                self.resolve_download(engine, req, decision)?;
            }
            ShellCommand::CrashActive => {
                #[cfg(feature = "debug-hooks")]
                {
                    let view = self.active_view()?;
                    engine
                        .debug_hooks()
                        .kill_renderer(view)
                        .map_err(|e| e.to_string())?;
                    self.pump_engine(engine)?;
                }
                #[cfg(not(feature = "debug-hooks"))]
                {
                    return Err("CrashActive requires debug-hooks".into());
                }
            }
            ShellCommand::RequestPermission { kind } => {
                #[cfg(feature = "debug-hooks")]
                {
                    let view = self.active_view()?;
                    let origin = self
                        .tabs
                        .active_id()
                        .and_then(|id| self.tabs.get(id))
                        .map(|t| t.committed_url.clone())
                        .unwrap_or_else(|| "about:blank".into());
                    engine
                        .debug_hooks()
                        .inject_permission_request(view, kind, &origin)
                        .map_err(|e| e.to_string())?;
                    self.pump_engine(engine)?;
                }
                #[cfg(not(feature = "debug-hooks"))]
                {
                    let _ = kind;
                    return Err("RequestPermission requires debug-hooks".into());
                }
            }
        }
        Ok(())
    }

    fn navigate_active(&mut self, engine: &mut dyn EngineHost, input: &str) -> Result<(), String> {
        let url = self.policy.check_navigation(input).map_err(|e| e.to_string())?;
        let tab_id = self
            .tabs
            .active_id()
            .ok_or_else(|| "no active tab".to_string())?;
        let view = self.ensure_view(engine, tab_id)?;
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.pending_url = Some(url.clone()); // browser-initiated → I1 pending
            tab.nav_phase = NavPhase::Started;
        }
        engine.navigate(view, &url).map_err(|e| e.to_string())?;
        self.status = format!("Loading {url}");
        self.bump();
        Ok(())
    }

    pub fn handle_event(
        &mut self,
        engine: &mut dyn EngineHost,
        event: EngineEvent,
    ) -> Result<(), String> {
        // I5: drop unknown views (except ViewCreated which Session already mapped).
        let view = event_view(&event);
        if let Some(view) = view {
            if !matches!(event, EngineEvent::ViewCreated { .. })
                && self.tabs.tab_for_view(view).is_none()
            {
                info!(?view, "drop stale engine event");
                return Ok(());
            }
        }
        info!(?event, "engine event");

        match event {
            EngineEvent::ViewCreated { view } => {
                // Session attaches views itself on create; ignore unsolicited.
                let _ = view;
            }
            EngineEvent::NavStarted {
                view,
                nav,
                url,
                initiator,
            } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        tab.nav_id = Some(nav);
                        tab.nav_phase = NavPhase::Started;
                        // I1: pending URL only for browser-initiated.
                        if initiator == Initiator::Browser {
                            tab.pending_url = Some(url);
                        }
                    }
                    self.bump();
                }
            }
            EngineEvent::NavCommitted { view, nav, url } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    self.auto_deny_all(tab_id); // I3 cross-document
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        if tab.nav_id.is_none() || tab.nav_id == Some(nav) {
                            tab.nav_id = Some(nav);
                            tab.nav_phase = NavPhase::Committed;
                            tab.committed_url = url;
                            tab.pending_url = None;
                        }
                    }
                    self.status = "Committed".into();
                    self.bump();
                }
            }
            EngineEvent::NavFinished { view, nav } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        if tab.nav_id.is_none() || tab.nav_id == Some(nav) {
                            tab.nav_phase = NavPhase::Finished;
                        }
                    }
                    self.status = "Loaded".into();
                    self.bump();
                }
            }
            EngineEvent::NavFailed {
                view,
                nav,
                url,
                error,
            } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        tab.nav_id = Some(nav);
                        tab.nav_phase = NavPhase::Failed;
                        tab.pending_url = None;
                        let _ = url;
                    }
                    self.status = format!("Load failed: {error}");
                    self.bump();
                }
            }
            EngineEvent::NavigationBlocked { view, url, reason } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        tab.pending_url = None;
                    }
                    let _ = tab_id;
                    self.status = format!("Blocked {url}: {reason}");
                    self.bump();
                }
            }
            EngineEvent::TitleChanged { view, title } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        tab.title = title;
                    }
                    self.bump();
                }
            }
            EngineEvent::HistoryChanged {
                view,
                can_back,
                can_fwd,
            } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        tab.can_go_back = can_back;
                        tab.can_go_forward = can_fwd;
                    }
                    self.bump();
                }
            }
            EngineEvent::RendererTerminated { view, reason } => {
                self.on_renderer_terminated(engine, view, reason)?;
            }
            EngineEvent::PermissionRequested {
                view,
                req,
                kind,
                origin,
            } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    let prompt = PermissionPrompt {
                        req,
                        tab_id,
                        kind,
                        origin,
                    };
                    self.permission_queues
                        .entry(tab_id)
                        .or_default()
                        .push_back(prompt);
                    self.status = format!("Permission requested: {kind:?}");
                    self.bump();
                }
            }
            EngineEvent::NewWindowRequested {
                view,
                url,
                created_view,
            } => {
                let opener = self.tabs.tab_for_view(view);
                let id = self.tabs.allocate(opener);
                if let Some(new_view) = created_view {
                    // Host already built a related_view; just attach.
                    self.tabs.attach_view(id, new_view);
                    self.tabs.activate(id);
                    self.update_visibility(engine)?;
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.committed_url = url;
                        tab.pending_url = None;
                    }
                } else {
                    let new_view = engine.create_view().map_err(|e| e.to_string())?;
                    self.tabs.attach_view(id, new_view);
                    self.tabs.activate(id);
                    self.update_visibility(engine)?;
                    let checked = self
                        .policy
                        .check_navigation(&url)
                        .map_err(|e| e.to_string())?;
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.pending_url = Some(checked.clone());
                        tab.nav_phase = NavPhase::Started;
                    }
                    engine
                        .navigate(new_view, &checked)
                        .map_err(|e| e.to_string())?;
                }
                self.status = format!("Popup → tab {}", id.0);
                self.bump();
            }
            EngineEvent::DownloadRequested {
                view,
                req,
                url,
                suggested_name,
            } => {
                if let Some(tab_id) = self.tabs.tab_for_view(view) {
                    self.download_queues.entry(tab_id).or_default().push_back(
                        DownloadPrompt {
                            req,
                            tab_id,
                            url: url.clone(),
                            suggested_name: suggested_name.clone(),
                        },
                    );
                    self.status = format!("Download: {suggested_name}");
                    self.bump();
                }
            }
        }
        Ok(())
    }

    fn on_renderer_terminated(
        &mut self,
        engine: &mut dyn EngineHost,
        view: ViewHandle,
        reason: TerminateReason,
    ) -> Result<(), String> {
        let Some(tab_id) = self.tabs.tab_for_view(view) else {
            return Ok(());
        };
        warn!(?tab_id, ?view, ?reason, "renderer terminated");
        self.auto_deny_all(tab_id);

        // Measure isolation before tearing down the crashed view (design crash_flow).
        let mut isolation = Vec::new();
        for tab in self.tabs.tabs() {
            if tab.id == tab_id {
                continue;
            }
            if let Some(other) = tab.view {
                let ok = engine.view_responsive(other).unwrap_or(false);
                isolation.push((tab.id.0, ok));
                info!(other_tab = tab.id.0, ?other, responsive = ok, "isolation probe");
            }
        }

        let now = now_ms();
        let committed = self
            .tabs
            .get(tab_id)
            .map(|t| t.committed_url.clone())
            .unwrap_or_else(|| "about:blank".into());

        // I6: destroy before create.
        self.tabs.detach_view(view);
        let _ = engine.destroy_view(view);

        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.sad = true;
            tab.view = None;
            tab.crash_timestamps_ms
                .retain(|t| now.saturating_sub(*t) <= 60_000);
            tab.crash_timestamps_ms.push(now);
        }

        let crashes = self
            .tabs
            .get(tab_id)
            .map(|t| t.crash_timestamps_ms.len() as u32)
            .unwrap_or(0);

        let iso = if isolation.is_empty() {
            "no peers".into()
        } else {
            isolation
                .iter()
                .map(|(id, ok)| format!("tab{id}:{}", if *ok { "ok" } else { "down" }))
                .collect::<Vec<_>>()
                .join(",")
        };

        if crashes <= self.crash_auto_reloads {
            let new_view = engine.create_view().map_err(|e| e.to_string())?;
            self.tabs.attach_view(tab_id, new_view);
            self.update_visibility(engine)?;
            engine
                .navigate(new_view, &committed)
                .map_err(|e| e.to_string())?;
            self.status = format!(
                "Tab {} recovered after {:?} | isolation[{iso}]",
                tab_id.0, reason
            );
        } else {
            self.status = format!(
                "Tab {} crashed (sad tab) — reload manually | isolation[{iso}]",
                tab_id.0
            );
        }
        self.bump();
        Ok(())
    }

    fn resolve_permission(
        &mut self,
        engine: &mut dyn EngineHost,
        req: PermissionRequestId,
        decision: PermissionDecision,
    ) -> Result<(), String> {
        let mut found: Option<(TabId, PermissionPrompt)> = None;
        for (tab_id, q) in self.permission_queues.iter_mut() {
            if let Some(pos) = q.iter().position(|p| p.req == req) {
                let prompt = q.remove(pos).expect("position valid");
                found = Some((*tab_id, prompt));
                break;
            }
        }
        let Some((tab_id, prompt)) = found else {
            return Err(format!("unknown permission request {req:?}"));
        };
        engine
            .resolve_permission(req, decision)
            .map_err(|e| e.to_string())?;
        self.permission_log.push(PermissionRecord {
            tab_id,
            kind: prompt.kind,
            decision,
            origin: prompt.origin,
        });
        self.status = format!("Permission {:?} -> {:?}", prompt.kind, decision);
        self.bump();
        Ok(())
    }

    fn resolve_download(
        &mut self,
        engine: &mut dyn EngineHost,
        req: DownloadRequestId,
        decision: PermissionDecision,
    ) -> Result<(), String> {
        let mut found: Option<(TabId, DownloadPrompt)> = None;
        for (tab_id, q) in self.download_queues.iter_mut() {
            if let Some(pos) = q.iter().position(|p| p.req == req) {
                let prompt = q.remove(pos).expect("position valid");
                found = Some((*tab_id, prompt));
                break;
            }
        }
        let Some((_tab_id, prompt)) = found else {
            return Err(format!("unknown download request {req:?}"));
        };
        let view = self
            .tabs
            .get(prompt.tab_id)
            .and_then(|t| t.view)
            .ok_or_else(|| "download tab has no view".to_string())?;
        match decision {
            PermissionDecision::Allow => {
                engine
                    .begin_download(view, &prompt.url)
                    .map_err(|e| e.to_string())?;
                self.status = format!("Downloading {}", prompt.suggested_name);
            }
            PermissionDecision::Deny => {
                self.status = format!("Download denied: {}", prompt.suggested_name);
            }
        }
        self.bump();
        Ok(())
    }

    fn auto_deny_all(&mut self, tab_id: TabId) {
        if let Some(mut q) = self.permission_queues.remove(&tab_id) {
            while let Some(p) = q.pop_front() {
                self.permission_log.push(PermissionRecord {
                    tab_id,
                    kind: p.kind,
                    decision: PermissionDecision::Deny,
                    origin: p.origin,
                });
            }
        }
        self.download_queues.remove(&tab_id);
    }

    pub fn pump_engine(&mut self, engine: &mut dyn EngineHost) -> Result<(), String> {
        let events = engine.drain_events();
        for event in events {
            if let Err(err) = self.handle_event(engine, event) {
                self.report_error(&err);
                return Err(err);
            }
        }
        Ok(())
    }

    /// Surface a non-shell failure (e.g. pump) into the UI snapshot (F13).
    pub fn report_error(&mut self, err: &str) {
        self.last_error = Some(err.to_string());
        self.status = format!("Error: {err}");
        self.bump();
    }

    fn ensure_view(
        &mut self,
        engine: &mut dyn EngineHost,
        tab_id: TabId,
    ) -> Result<ViewHandle, String> {
        if let Some(tab) = self.tabs.get(tab_id) {
            if let Some(view) = tab.view {
                if !tab.sad {
                    return Ok(view);
                }
                // I6: destroy crashed/sad view before replacement.
                self.tabs.detach_view(view);
                let _ = engine.destroy_view(view);
            }
        }
        let view = engine.create_view().map_err(|e| e.to_string())?;
        self.tabs.attach_view(tab_id, view);
        Ok(view)
    }

    fn active_view(&self) -> Result<ViewHandle, String> {
        let tab_id = self
            .tabs
            .active_id()
            .ok_or_else(|| "no active tab".to_string())?;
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
                engine
                    .set_visible(view, Some(id) == active)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

fn event_view(event: &EngineEvent) -> Option<ViewHandle> {
    match event {
        EngineEvent::ViewCreated { view }
        | EngineEvent::NavStarted { view, .. }
        | EngineEvent::NavCommitted { view, .. }
        | EngineEvent::NavFinished { view, .. }
        | EngineEvent::NavFailed { view, .. }
        | EngineEvent::NavigationBlocked { view, .. }
        | EngineEvent::TitleChanged { view, .. }
        | EngineEvent::HistoryChanged { view, .. }
        | EngineEvent::RendererTerminated { view, .. }
        | EngineEvent::PermissionRequested { view, .. }
        | EngineEvent::NewWindowRequested { view, .. }
        | EngineEvent::DownloadRequested { view, .. } => Some(*view),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

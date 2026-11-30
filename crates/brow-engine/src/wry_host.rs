//! WebKitGTK-backed engine host via wry (+ direct webkit2gtk signals where needed).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};

use brow_ipc::{
    EngineEvent, Initiator, NavigationId, PermissionDecision, PermissionKind, PermissionRequestId,
    TerminateReason, ViewHandle,
};
use brow_net::policy::{check, Decision, Initiator as PolicyInitiator, NavPolicy};
use raw_window_handle::HasWindowHandle;
use tao::window::Window;
use tracing::{info, warn};
use url::Url;
use webkit2gtk::WebViewExt;
use wry::dpi::Size as WrySize;
use wry::{Rect, WebView, WebViewBuilder, WebViewExtUnix};

use crate::host::{EngineError, EngineHost};

struct ViewState {
    webview: WebView,
    crashed: bool,
    active_nav: Option<NavigationId>,
    /// Browser-initiated pending URL (I1); not used for omnibox from subframe.
    pending_browser_url: Option<String>,
    last_committed_url: String,
}

pub struct WryEngineHost {
    window: Window,
    views: HashMap<ViewHandle, ViewState>,
    next_view: u64,
    next_nav: u64,
    next_perm: u64,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
    content_bounds: (f64, f64, f64, f64),
    policy: Arc<RwLock<NavPolicy>>,
}

impl WryEngineHost {
    pub fn new(window: Window, content_bounds: (f64, f64, f64, f64)) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            window,
            views: HashMap::new(),
            next_view: 1,
            next_nav: 1,
            next_perm: 1,
            event_tx,
            event_rx,
            content_bounds,
            policy: Arc::new(RwLock::new(NavPolicy::default())),
        }
    }

    pub fn set_policy(&self, policy: NavPolicy) {
        if let Ok(mut guard) = self.policy.write() {
            *guard = policy;
        }
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn set_content_bounds(&mut self, bounds: (f64, f64, f64, f64)) {
        self.content_bounds = bounds;
        let ids: Vec<ViewHandle> = self.views.keys().copied().collect();
        for id in ids {
            let _ = self.apply_bounds(id);
        }
    }

    fn emit(&self, event: EngineEvent) {
        let _ = self.event_tx.send(event);
    }

    fn apply_bounds(&self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        let (x, y, w, h) = self.content_bounds;
        let rect = Rect {
            position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(x, y)),
            size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
        };
        state
            .webview
            .set_bounds(rect)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        Ok(())
    }

    fn alloc_nav(&mut self) -> NavigationId {
        let id = NavigationId(self.next_nav);
        self.next_nav += 1;
        id
    }

    fn emit_history(&self, view: ViewHandle) {
        if let Some(state) = self.views.get(&view) {
            let wk = state.webview.webview();
            self.emit(EngineEvent::HistoryChanged {
                view,
                can_back: wk.can_go_back(),
                can_fwd: wk.can_go_forward(),
            });
        }
    }
}

impl EngineHost for WryEngineHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError> {
        let handle = ViewHandle(self.next_view);
        self.next_view += 1;

        let tx = self.event_tx.clone();
        let view_for_load = handle;
        let view_for_term = handle;
        let policy = self.policy.clone();

        let (x, y, w, h) = self.content_bounds;
        // F1/F2: navigation_handler = policy only; never update omnibox here.
        let builder = WebViewBuilder::new()
            .with_bounds(Rect {
                position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(x, y)),
                size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
            })
            .with_visible(false)
            .with_navigation_handler({
                let tx = tx.clone();
                move |url: String| {
                    let parsed = match Url::parse(&url) {
                        Ok(u) => u,
                        Err(_) => {
                            let _ = tx.send(EngineEvent::NavigationBlocked {
                                view: view_for_load,
                                url,
                                reason: "invalid url".into(),
                            });
                            return false;
                        }
                    };
                    let decision = policy
                        .read()
                        .map(|p| check(&parsed, PolicyInitiator::Renderer, &p))
                        .unwrap_or(Decision::Allow);
                    match decision {
                        Decision::Allow => true,
                        Decision::Block(reason) => {
                            let _ = tx.send(EngineEvent::NavigationBlocked {
                                view: view_for_load,
                                url,
                                reason,
                            });
                            false
                        }
                    }
                }
            })
            .with_document_title_changed_handler({
                let tx = tx.clone();
                move |title: String| {
                    let _ = tx.send(EngineEvent::TitleChanged {
                        view: view_for_load,
                        title,
                    });
                }
            })
            .with_on_page_load_handler({
                let tx = tx.clone();
                move |event, url: String| {
                    // wry maps Committed→Started, Finished→Finished (F5 awareness).
                    match event {
                        wry::PageLoadEvent::Started => {
                            let _ = tx.send(EngineEvent::NavCommitted {
                                view: view_for_load,
                                nav: NavigationId(0),
                                url,
                            });
                        }
                        wry::PageLoadEvent::Finished => {
                            let _ = tx.send(EngineEvent::NavFinished {
                                view: view_for_load,
                                nav: NavigationId(0),
                            });
                        }
                    }
                }
            })
            .with_url("about:blank");

        let _ = self
            .window
            .window_handle()
            .map_err(|e| EngineError::Failure(e.to_string()))?;

        let webview = builder
            .build_as_child(&self.window)
            .map_err(|e| EngineError::Failure(e.to_string()))?;

        // Linux: connect WebKit WebProcess termination directly (not on wry Darwin API).
        {
            let tx = self.event_tx.clone();
            let wk = webview.webview();
            wk.connect_web_process_terminated(move |_wv, reason| {
                let mapped = match reason {
                    webkit2gtk::WebProcessTerminationReason::Crashed => TerminateReason::Crashed,
                    webkit2gtk::WebProcessTerminationReason::ExceededMemoryLimit => {
                        TerminateReason::OutOfMemory
                    }
                    _ => TerminateReason::Killed,
                };
                let _ = tx.send(EngineEvent::RendererTerminated {
                    view: view_for_term,
                    reason: mapped,
                });
            });
        }

        self.views.insert(
            handle,
            ViewState {
                webview,
                crashed: false,
                active_nav: None,
                pending_browser_url: None,
                last_committed_url: "about:blank".into(),
            },
        );

        self.emit(EngineEvent::ViewCreated { view: handle });
        self.emit_history(handle);
        info!(?handle, "created wry content view");
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let _state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        info!(?view, "destroyed wry content view");
        Ok(())
    }

    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        let nav = self.alloc_nav();
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure(
                "view crashed; destroy and recreate".into(),
            ));
        }
        state.active_nav = Some(nav);
        state.pending_browser_url = Some(url.to_string());
        state
            .webview
            .load_url(url)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        self.emit(EngineEvent::NavStarted {
            view,
            nav,
            url: url.to_string(),
            initiator: Initiator::Browser,
        });
        Ok(())
    }

    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure("view crashed".into()));
        }
        let wk = state.webview.webview();
        if wk.can_go_back() {
            wk.go_back();
        }
        Ok(())
    }

    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure("view crashed".into()));
        }
        let wk = state.webview.webview();
        if wk.can_go_forward() {
            wk.go_forward();
        }
        Ok(())
    }

    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure("view crashed".into()));
        }
        let url = state.last_committed_url.clone();
        state
            .webview
            .load_url(&url)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        Ok(())
    }

    fn stop(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        state.webview.webview().stop_loading();
        Ok(())
    }

    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError> {
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed && visible {
            return Err(EngineError::Failure("view crashed".into()));
        }
        state
            .webview
            .set_visible(visible)
            .map_err(|e| EngineError::Failure(e.to_string()))
    }

    fn resolve_permission(
        &mut self,
        req: PermissionRequestId,
        decision: PermissionDecision,
    ) -> Result<(), EngineError> {
        // Full WebKit PermissionRequest wiring lands in P7.
        info!(?req, ?decision, "permission resolved (shell-side stub)");
        Ok(())
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        let mut history_views = Vec::new();
        for ev in &events {
            if let EngineEvent::NavCommitted { view, url, .. } = ev {
                if let Some(state) = self.views.get_mut(view) {
                    state.last_committed_url = url.clone();
                    state.pending_browser_url = None;
                }
                history_views.push(*view);
            }
        }
        for view in history_views {
            self.emit_history(view);
        }
        // Pull any HistoryChanged emitted above.
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }

    fn kill_renderer(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        state.crashed = true;
        let _ = state.webview.set_visible(false);
        // Prefer real terminate when available.
        state.webview.webview().terminate_web_process();
        warn!(?view, "requested web process terminate");
        // Fallback event if signal is slow/missing in tests.
        self.emit(EngineEvent::RendererTerminated {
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
        self.emit(EngineEvent::PermissionRequested {
            view,
            req,
            kind,
            origin: origin.to_string(),
        });
        Ok(())
    }
}

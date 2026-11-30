//! WebKitGTK-backed engine host via wry `build_gtk` + `gtk::Fixed` (X11 + Wayland).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};

use brow_ipc::{
    EngineEvent, Initiator, NavigationId, PermissionDecision, PermissionKind, PermissionRequestId,
    TerminateReason, ViewHandle,
};
use brow_net::policy::{check, Decision, Initiator as PolicyInitiator, NavPolicy};
use tao::window::Window;
use tracing::{info, warn};
use url::Url;
use webkit2gtk::{PermissionRequestExt, WebViewExt};
use wry::dpi::Size as WrySize;
use wry::{
    NewWindowResponse, Rect, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix,
};

use crate::host::{EngineError, EngineHost};

/// Optional wake callback (e.g. EventLoopProxy) — F12 wake-on-event.
pub type EventWake = Arc<dyn Fn() + Send + Sync>;

struct ViewState {
    webview: WebView,
    crashed: bool,
    active_nav: Option<NavigationId>,
    pending_browser_url: Option<String>,
    last_committed_url: String,
}

pub struct WryEngineHost {
    window: Window,
    fixed: gtk::Fixed,
    views: HashMap<ViewHandle, ViewState>,
    next_view: Arc<AtomicU64>,
    next_nav: u64,
    next_perm: Arc<AtomicU64>,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
    content_bounds: Arc<RwLock<(f64, f64, f64, f64)>>,
    policy: Arc<RwLock<NavPolicy>>,
    pending_perms:
        Arc<Mutex<HashMap<PermissionRequestId, (ViewHandle, webkit2gtk::PermissionRequest)>>>,
    wake: Option<EventWake>,
}

impl WryEngineHost {
    pub fn new(window: Window, fixed: gtk::Fixed, content_bounds: (f64, f64, f64, f64)) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            window,
            fixed,
            views: HashMap::new(),
            next_view: Arc::new(AtomicU64::new(1)),
            next_nav: 1,
            next_perm: Arc::new(AtomicU64::new(1)),
            event_tx,
            event_rx,
            content_bounds: Arc::new(RwLock::new(content_bounds)),
            policy: Arc::new(RwLock::new(NavPolicy::default())),
            pending_perms: Arc::new(Mutex::new(HashMap::new())),
            wake: None,
        }
    }

    pub fn set_wake(&mut self, wake: EventWake) {
        self.wake = Some(wake);
    }

    pub fn set_policy(&self, policy: NavPolicy) {
        if let Ok(mut guard) = self.policy.write() {
            *guard = policy;
        }
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn fixed(&self) -> &gtk::Fixed {
        &self.fixed
    }

    pub fn set_content_bounds(&mut self, bounds: (f64, f64, f64, f64)) {
        if let Ok(mut g) = self.content_bounds.write() {
            *g = bounds;
        }
        let ids: Vec<ViewHandle> = self.views.keys().copied().collect();
        for id in ids {
            let _ = self.apply_bounds(id);
        }
    }

    fn emit(&self, event: EngineEvent) {
        let _ = self.event_tx.send(event);
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    fn alloc_perm_id(&self) -> PermissionRequestId {
        PermissionRequestId(self.next_perm.fetch_add(1, Ordering::SeqCst))
    }

    fn alloc_view_id(&self) -> ViewHandle {
        ViewHandle(self.next_view.fetch_add(1, Ordering::SeqCst))
    }

    fn deny_pending_for_view(&self, view: ViewHandle) {
        let mut map = self.pending_perms.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<_> = map
            .iter()
            .filter_map(|(id, (v, _))| (*v == view).then_some(*id))
            .collect();
        for id in ids {
            if let Some((_, req)) = map.remove(&id) {
                req.deny();
            }
        }
    }

    fn apply_bounds(&self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        let (x, y, w, h) = *self
            .content_bounds
            .read()
            .unwrap_or_else(|e| e.into_inner());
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

    fn wire_webkit_signals(
        &self,
        webview: &WebView,
        handle: ViewHandle,
        push: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) {
        let wk = webview.webview();
        {
            let push = Arc::clone(&push);
            wk.connect_web_process_terminated(move |_wv, reason| {
                let mapped = match reason {
                    webkit2gtk::WebProcessTerminationReason::Crashed => TerminateReason::Crashed,
                    webkit2gtk::WebProcessTerminationReason::ExceededMemoryLimit => {
                        TerminateReason::OutOfMemory
                    }
                    _ => TerminateReason::Killed,
                };
                push(EngineEvent::RendererTerminated {
                    view: handle,
                    reason: mapped,
                });
            });
        }
        let push = Arc::clone(&push);
        let pending = self.pending_perms.clone();
        let next_perm = self.next_perm.clone();
        wk.connect_permission_request(move |_wv, request| {
            let kind = map_permission_kind(request);
            let origin = _wv
                .uri()
                .map(|u| u.to_string())
                .unwrap_or_else(|| "about:blank".into());
            let req = PermissionRequestId(next_perm.fetch_add(1, Ordering::SeqCst));
            if let Ok(mut map) = pending.lock() {
                map.insert(req, (handle, request.clone()));
            }
            push(EngineEvent::PermissionRequested {
                view: handle,
                req,
                kind,
                origin,
            });
            true
        });
    }

    fn build_content_builder(
        &self,
        handle: ViewHandle,
        push: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) -> WebViewBuilder<'_> {
        let (x, y, w, h) = *self
            .content_bounds
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let policy = self.policy.clone();
        let bounds = Rect {
            position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(x, y)),
            size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
        };

        let builder = WebViewBuilder::new()
            .with_bounds(bounds)
            .with_visible(false)
            .with_navigation_handler({
                let push = Arc::clone(&push);
                move |url: String| {
                    let parsed = match Url::parse(&url) {
                        Ok(u) => u,
                        Err(_) => {
                            push(EngineEvent::NavigationBlocked {
                                view: handle,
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
                            push(EngineEvent::NavigationBlocked {
                                view: handle,
                                url,
                                reason,
                            });
                            false
                        }
                    }
                }
            })
            .with_document_title_changed_handler({
                let push = Arc::clone(&push);
                move |title: String| {
                    push(EngineEvent::TitleChanged { view: handle, title });
                }
            })
            .with_on_page_load_handler({
                let push = Arc::clone(&push);
                move |event, url: String| match event {
                    wry::PageLoadEvent::Started => {
                        push(EngineEvent::NavCommitted {
                            view: handle,
                            nav: NavigationId(0),
                            url,
                        });
                    }
                    wry::PageLoadEvent::Finished => {
                        push(EngineEvent::NavFinished {
                            view: handle,
                            nav: NavigationId(0),
                        });
                    }
                }
            })
            .with_download_started_handler({
                let push = Arc::clone(&push);
                move |url: String, path: &mut PathBuf| {
                    let suggested = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("download")
                        .to_string();
                    push(EngineEvent::DownloadRequested {
                        view: handle,
                        url,
                        suggested_name: suggested,
                    });
                    false
                }
            });

        // related_view Create needs capturing gtk::Fixed in a Send+Sync wry handler,
        // which the gtk-rs types forbid without broader unsafe. Fall back to Deny +
        // Session-owned tab (created_view=None); opener relation is recorded in Session.
        builder
            .with_new_window_req_handler(move |url: String, _features| {
                push(EngineEvent::NewWindowRequested {
                    view: handle,
                    url,
                    created_view: None,
                });
                NewWindowResponse::Deny
            })
            .with_url("about:blank")
    }
}

impl EngineHost for WryEngineHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError> {
        let handle = self.alloc_view_id();
        let tx = self.event_tx.clone();
        let wake = self.wake.clone();
        let push: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(move |event: EngineEvent| {
            let _ = tx.send(event);
            if let Some(w) = &wake {
                w();
            }
        });

        let builder = self.build_content_builder(handle, Arc::clone(&push));
        let webview = builder
            .build_gtk(&self.fixed)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        self.wire_webkit_signals(&webview, handle, push);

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
        info!(?handle, "created gtk content view");
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let _state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        self.deny_pending_for_view(view);
        info!(?view, "destroyed gtk content view");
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
        let mut map = self.pending_perms.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_view, permission)) = map.remove(&req) else {
            return Err(EngineError::Failure(format!(
                "unknown permission request {req:?}"
            )));
        };
        match decision {
            PermissionDecision::Allow => permission.allow(),
            PermissionDecision::Deny => permission.deny(),
        }
        info!(?req, ?decision, "permission resolved via WebKit PermissionRequest");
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
        state.webview.webview().terminate_web_process();
        warn!(?view, "requested web process terminate");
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
        let req = self.alloc_perm_id();
        self.emit(EngineEvent::PermissionRequested {
            view,
            req,
            kind,
            origin: origin.to_string(),
        });
        Ok(())
    }
}

fn map_permission_kind(request: &webkit2gtk::PermissionRequest) -> PermissionKind {
    use glib::object::ObjectExt;
    if request.is::<webkit2gtk::NotificationPermissionRequest>() {
        PermissionKind::Notifications
    } else if request.is::<webkit2gtk::GeolocationPermissionRequest>() {
        PermissionKind::Geolocation
    } else if request.is::<webkit2gtk::UserMediaPermissionRequest>() {
        PermissionKind::Microphone
    } else {
        PermissionKind::Clipboard
    }
}

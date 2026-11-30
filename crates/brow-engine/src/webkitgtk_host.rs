//! WebKitGTK-backed engine host via wry `build_gtk` + `gtk::Fixed` (X11 + Wayland).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};

use brow_ipc::{
    DownloadRequestId, EngineEvent, Initiator, NavigationId, PermissionDecision, PermissionKind,
    PermissionRequestId, TerminateReason, ViewHandle,
};
use brow_net::policy::{check, Decision, Initiator as PolicyInitiator, NavPolicy};
use glib::object::Cast;
use tao::window::Window;
use tracing::{info, warn};
use url::Url;
use webkit2gtk::{
    LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, PermissionRequestExt,
    PolicyDecisionExt, PolicyDecisionType, URIRequestExt, WebViewExt,
};
use wry::dpi::Size as WrySize;
use wry::{
    NewWindowResponse, Rect, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix,
};

use crate::host::{EngineError, EngineHost};

/// Optional wake callback (e.g. EventLoopProxy) — F12 wake-on-event.
pub type EventWake = Arc<dyn Fn() + Send + Sync>;

/// GTK / WebKit objects are main-thread only; wry's new-window handler requires Send+Sync
/// (same pattern as wry's own `unsafe impl Send for NewWindowOpener`).
struct SendFixed(gtk::Fixed);
unsafe impl Send for SendFixed {}
unsafe impl Sync for SendFixed {}

impl SendFixed {
    /// Avoid projecting `.0` inside wry's Send+Sync closure (precise capture
    /// would otherwise capture bare `gtk::Fixed` and drop the unsafe impl).
    fn container(&self) -> &gtk::Fixed {
        &self.0
    }
}

struct SendPerm(webkit2gtk::PermissionRequest);
unsafe impl Send for SendPerm {}
unsafe impl Sync for SendPerm {}

impl SendPerm {
    fn allow(&self) {
        self.0.allow();
    }
    fn deny(&self) {
        self.0.deny();
    }
}

struct SendWryWebView(WebView);
unsafe impl Send for SendWryWebView {}
unsafe impl Sync for SendWryWebView {}

impl SendWryWebView {
    fn into_inner(self) -> WebView {
        self.0
    }
}

/// Shared with WebKit load-changed/failed handlers (main-thread signals).
struct ViewNav {
    active: Option<NavigationId>,
    /// Browser `navigate` already emitted `NavStarted` for `active`.
    started_emitted: bool,
    pending_browser_url: Option<String>,
}

struct ViewState {
    webview: WebView,
    crashed: bool,
    nav: Arc<Mutex<ViewNav>>,
    last_committed_url: String,
}

struct PendingPopup {
    handle: ViewHandle,
    webview: SendWryWebView,
    nav: Arc<Mutex<ViewNav>>,
}

pub struct WebKitGtkHost {
    window: Window,
    fixed: gtk::Fixed,
    views: HashMap<ViewHandle, ViewState>,
    next_view: Arc<AtomicU64>,
    next_nav: Arc<AtomicU64>,
    next_perm: Arc<AtomicU64>,
    next_download: Arc<AtomicU64>,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
    content_bounds: Arc<RwLock<(f64, f64, f64, f64)>>,
    policy: Arc<RwLock<NavPolicy>>,
    pending_perms: Arc<Mutex<HashMap<PermissionRequestId, (ViewHandle, SendPerm)>>>,
    pending_popups: Arc<Mutex<Vec<PendingPopup>>>,
    /// URLs the Browser UI already allowed; next download_started for these returns true.
    allowed_downloads: Arc<Mutex<HashSet<String>>>,
    wake: Option<EventWake>,
}

impl WebKitGtkHost {
    pub fn new(window: Window, fixed: gtk::Fixed, content_bounds: (f64, f64, f64, f64)) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            window,
            fixed,
            views: HashMap::new(),
            next_view: Arc::new(AtomicU64::new(1)),
            next_nav: Arc::new(AtomicU64::new(1)),
            next_perm: Arc::new(AtomicU64::new(1)),
            next_download: Arc::new(AtomicU64::new(1)),
            event_tx,
            event_rx,
            content_bounds: Arc::new(RwLock::new(content_bounds)),
            policy: Arc::new(RwLock::new(NavPolicy::default())),
            pending_perms: Arc::new(Mutex::new(HashMap::new())),
            pending_popups: Arc::new(Mutex::new(Vec::new())),
            allowed_downloads: Arc::new(Mutex::new(HashSet::new())),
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

    fn make_push(&self) -> Arc<dyn Fn(EngineEvent) + Send + Sync> {
        let tx = self.event_tx.clone();
        let wake = self.wake.clone();
        Arc::new(move |event: EngineEvent| {
            let _ = tx.send(event);
            if let Some(w) = &wake {
                w();
            }
        })
    }

    fn absorb_pending_popups(&mut self) {
        let pending: Vec<_> = self
            .pending_popups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for popup in pending {
            // Signals were already wired inside the new-window handler.
            self.views.insert(
                popup.handle,
                ViewState {
                    webview: popup.webview.into_inner(),
                    crashed: false,
                    nav: popup.nav,
                    last_committed_url: "about:blank".into(),
                },
            );
            info!(view = ?popup.handle, "absorbed related_view popup");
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

    fn alloc_nav(&self) -> NavigationId {
        NavigationId(self.next_nav.fetch_add(1, Ordering::SeqCst))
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
        nav: Arc<Mutex<ViewNav>>,
        push: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) {
        Self::wire_webkit_signals_owned(
            webview,
            handle,
            nav,
            push,
            self.pending_perms.clone(),
            self.next_perm.clone(),
            self.next_nav.clone(),
            self.policy.clone(),
        );
    }

    fn wire_webkit_signals_owned(
        webview: &WebView,
        handle: ViewHandle,
        nav: Arc<Mutex<ViewNav>>,
        push: Arc<dyn Fn(EngineEvent) + Send + Sync>,
        pending_perms: Arc<Mutex<HashMap<PermissionRequestId, (ViewHandle, SendPerm)>>>,
        next_perm: Arc<AtomicU64>,
        next_nav: Arc<AtomicU64>,
        policy: Arc<RwLock<NavPolicy>>,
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
        {
            let push = Arc::clone(&push);
            let pending = pending_perms;
            let next_perm = next_perm;
            wk.connect_permission_request(move |_wv, request| {
                let kind = map_permission_kind(request);
                let origin = _wv
                    .uri()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| "about:blank".into());
                let req = PermissionRequestId(next_perm.fetch_add(1, Ordering::SeqCst));
                if let Ok(mut map) = pending.lock() {
                    map.insert(req, (handle, SendPerm(request.clone())));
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

        // Main-frame decide-policy (P6 / I2): enforce NavPolicy for Navigation/NewWindow.
        {
            let push = Arc::clone(&push);
            let policy = policy;
            let nav = Arc::clone(&nav);
            wk.connect_decide_policy(move |_wv, decision, decision_type| {
                match decision_type {
                    PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction => {}
                    _ => return false,
                }
                let Some(nav_decision) = decision.downcast_ref::<NavigationPolicyDecision>() else {
                    return false;
                };
                let Some(mut action) = nav_decision.navigation_action() else {
                    return false;
                };
                // Main frame only: named frames keep WebKit's default policy.
                if let Some(name) = action.frame_name() {
                    if !name.is_empty() {
                        return false;
                    }
                }
                let Some(request) = action.request() else {
                    return false;
                };
                let Some(uri) = request.uri() else {
                    return false;
                };
                let url_str = uri.as_str();
                let Ok(parsed) = Url::parse(url_str) else {
                    decision.ignore();
                    push(EngineEvent::NavigationBlocked {
                        view: handle,
                        url: url_str.to_string(),
                        reason: "invalid url".into(),
                    });
                    return true;
                };
                let initiator = {
                    let slot = nav.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.pending_browser_url.as_deref() == Some(url_str) {
                        PolicyInitiator::Browser
                    } else {
                        PolicyInitiator::Renderer
                    }
                };
                let verdict = policy
                    .read()
                    .map(|p| check(&parsed, initiator, &p))
                    .unwrap_or(Decision::Allow);
                match verdict {
                    Decision::Allow => {
                        decision.use_();
                        true
                    }
                    Decision::Block(reason) => {
                        decision.ignore();
                        push(EngineEvent::NavigationBlocked {
                            view: handle,
                            url: url_str.to_string(),
                            reason,
                        });
                        true
                    }
                }
            });
        }

        // Direct load-changed/failed (F5): real NavigationId + correct Started→Committed→Finished.
        {
            let push = Arc::clone(&push);
            let nav = Arc::clone(&nav);
            let next_nav = next_nav.clone();
            wk.connect_load_changed(move |wv, event| {
                let uri = wv
                    .uri()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| "about:blank".into());
                match event {
                    LoadEvent::Started => {
                        let mut slot = nav.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.active.is_none() {
                            let id = NavigationId(next_nav.fetch_add(1, Ordering::SeqCst));
                            slot.active = Some(id);
                            slot.started_emitted = true;
                            drop(slot);
                            push(EngineEvent::NavStarted {
                                view: handle,
                                nav: id,
                                url: uri,
                                initiator: Initiator::Renderer,
                            });
                        } else if !slot.started_emitted {
                            let id = slot.active.expect("active set");
                            slot.started_emitted = true;
                            drop(slot);
                            push(EngineEvent::NavStarted {
                                view: handle,
                                nav: id,
                                url: uri,
                                initiator: Initiator::Renderer,
                            });
                        }
                        // Browser navigate already emitted NavStarted — skip duplicate.
                    }
                    LoadEvent::Committed => {
                        let mut slot = nav.lock().unwrap_or_else(|e| e.into_inner());
                        let id = match slot.active {
                            Some(id) => id,
                            None => {
                                let id = NavigationId(next_nav.fetch_add(1, Ordering::SeqCst));
                                slot.active = Some(id);
                                slot.started_emitted = true;
                                id
                            }
                        };
                        drop(slot);
                        push(EngineEvent::NavCommitted {
                            view: handle,
                            nav: id,
                            url: uri,
                        });
                    }
                    LoadEvent::Finished => {
                        let mut slot = nav.lock().unwrap_or_else(|e| e.into_inner());
                        let Some(id) = slot.active.take() else {
                            return;
                        };
                        slot.started_emitted = false;
                        slot.pending_browser_url = None;
                        drop(slot);
                        push(EngineEvent::NavFinished {
                            view: handle,
                            nav: id,
                        });
                    }
                    LoadEvent::Redirected | _ => {}
                }
            });
        }
        {
            let push = Arc::clone(&push);
            let nav = Arc::clone(&nav);
            let next_nav = next_nav.clone();
            wk.connect_load_failed(move |wv, _load_event, failing_uri, error| {
                let mut slot = nav.lock().unwrap_or_else(|e| e.into_inner());
                let id = match slot.active.take() {
                    Some(id) => id,
                    None => NavigationId(next_nav.fetch_add(1, Ordering::SeqCst)),
                };
                slot.started_emitted = false;
                slot.pending_browser_url = None;
                drop(slot);
                let url = if failing_uri.is_empty() {
                    wv.uri()
                        .map(|u| u.to_string())
                        .unwrap_or_else(|| "about:blank".into())
                } else {
                    failing_uri.to_string()
                };
                push(EngineEvent::NavFailed {
                    view: handle,
                    nav: id,
                    url,
                    error: error.to_string(),
                });
                // false = let WebKit show its error page if any.
                false
            });
        }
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
        let bounds = Rect {
            position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(x, y)),
            size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
        };

        // Policy runs in connect_decide_policy (main-frame). wry navigation_handler removed
        // to avoid duplicate NavigationBlocked events.
        let builder = WebViewBuilder::new()
            .with_bounds(bounds)
            .with_visible(false)
            .with_document_title_changed_handler({
                let push = Arc::clone(&push);
                move |title: String| {
                    push(EngineEvent::TitleChanged { view: handle, title });
                }
            })
            // load-changed/failed + decide-policy wired in `wire_webkit_signals`.
            .with_download_started_handler({
                let push = Arc::clone(&push);
                let allowed = self.allowed_downloads.clone();
                let next_download = self.next_download.clone();
                move |url: String, path: &mut PathBuf| {
                    if let Ok(mut set) = allowed.lock() {
                        if set.remove(&url) {
                            let name = path
                                .file_name()
                                .map(|s| s.to_os_string())
                                .unwrap_or_else(|| "download".into());
                            if let Ok(home) = std::env::var("HOME") {
                                let dir = PathBuf::from(home).join("Downloads");
                                let _ = std::fs::create_dir_all(&dir);
                                *path = dir.join(name);
                            }
                            return true;
                        }
                    }
                    let suggested = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("download")
                        .to_string();
                    let req = DownloadRequestId(next_download.fetch_add(1, Ordering::SeqCst));
                    push(EngineEvent::DownloadRequested {
                        view: handle,
                        req,
                        url,
                        suggested_name: suggested,
                    });
                    false
                }
            });

        let fixed = SendFixed(self.fixed.clone());
        let next_view = self.next_view.clone();
        let bounds_arc = self.content_bounds.clone();
        let pending_popups = self.pending_popups.clone();
        let pending_perms = self.pending_perms.clone();
        let next_perm = self.next_perm.clone();
        let next_nav = self.next_nav.clone();
        let policy = self.policy.clone();
        let push_nw = Arc::clone(&push);

        builder
            .with_new_window_req_handler(move |url: String, features| {
                let child = ViewHandle(next_view.fetch_add(1, Ordering::SeqCst));
                let (x, y, w, h) = *bounds_arc.read().unwrap_or_else(|e| e.into_inner());
                let nav = Arc::new(Mutex::new(ViewNav {
                    active: None,
                    started_emitted: false,
                    pending_browser_url: None,
                }));

                let child_builder = WebViewBuilder::new()
                    .with_related_view(features.opener.webview.clone())
                    .with_bounds(Rect {
                        position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(
                            x, y,
                        )),
                        size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
                    })
                    .with_visible(false);

                let Ok(webview) = child_builder.build_gtk(fixed.container()) else {
                    push_nw(EngineEvent::NewWindowRequested {
                        view: handle,
                        url,
                        created_view: None,
                    });
                    return NewWindowResponse::Deny;
                };

                Self::wire_webkit_signals_owned(
                    &webview,
                    child,
                    Arc::clone(&nav),
                    Arc::clone(&push_nw),
                    pending_perms.clone(),
                    next_perm.clone(),
                    next_nav.clone(),
                    policy.clone(),
                );

                let wk_for_create = webview.webview();
                if let Ok(mut q) = pending_popups.lock() {
                    q.push(PendingPopup {
                        handle: child,
                        webview: SendWryWebView(webview),
                        nav,
                    });
                }
                push_nw(EngineEvent::NewWindowRequested {
                    view: handle,
                    url,
                    created_view: Some(child),
                });
                NewWindowResponse::Create {
                    webview: wk_for_create,
                }
            })
            .with_url("about:blank")
    }
}

impl EngineHost for WebKitGtkHost {
    fn create_view(&mut self) -> Result<ViewHandle, EngineError> {
        self.absorb_pending_popups();
        let handle = self.alloc_view_id();
        let push = self.make_push();

        let nav = Arc::new(Mutex::new(ViewNav {
            active: None,
            started_emitted: false,
            pending_browser_url: None,
        }));
        let builder = self.build_content_builder(handle, Arc::clone(&push));
        let webview = builder
            .build_gtk(&self.fixed)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        self.wire_webkit_signals(&webview, handle, Arc::clone(&nav), push);

        self.views.insert(
            handle,
            ViewState {
                webview,
                crashed: false,
                nav,
                last_committed_url: "about:blank".into(),
            },
        );

        self.emit(EngineEvent::ViewCreated { view: handle });
        self.emit_history(handle);
        info!(?handle, "created gtk content view");
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        self.absorb_pending_popups();
        let _state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        self.deny_pending_for_view(view);
        info!(?view, "destroyed gtk content view");
        Ok(())
    }

    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        self.absorb_pending_popups();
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
        {
            let mut slot = state.nav.lock().unwrap_or_else(|e| e.into_inner());
            slot.active = Some(nav);
            slot.started_emitted = true;
            slot.pending_browser_url = Some(url.to_string());
        }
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
        self.absorb_pending_popups();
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
        self.absorb_pending_popups();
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
        self.absorb_pending_popups();
        let nav = self.alloc_nav();
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure("view crashed".into()));
        }
        let url = state.last_committed_url.clone();
        {
            let mut slot = state.nav.lock().unwrap_or_else(|e| e.into_inner());
            slot.active = Some(nav);
            slot.started_emitted = true;
            slot.pending_browser_url = Some(url.clone());
        }
        state
            .webview
            .load_url(&url)
            .map_err(|e| EngineError::Failure(e.to_string()))?;
        self.emit(EngineEvent::NavStarted {
            view,
            nav,
            url,
            initiator: Initiator::Browser,
        });
        Ok(())
    }

    fn stop(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        self.absorb_pending_popups();
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        state.webview.webview().stop_loading();
        Ok(())
    }

    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError> {
        self.absorb_pending_popups();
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
        self.absorb_pending_popups();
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

    fn begin_download(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        self.absorb_pending_popups();
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure("view crashed".into()));
        }
        if let Ok(mut set) = self.allowed_downloads.lock() {
            set.insert(url.to_string());
        }
        let _ = state.webview.webview().download_uri(url);
        info!(?view, %url, "begin_download via download_uri");
        Ok(())
    }

    fn view_responsive(&self, view: ViewHandle) -> Result<bool, EngineError> {
        let state = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Ok(false);
        }
        Ok(state.webview.webview().is_web_process_responsive())
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        self.absorb_pending_popups();
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        let mut history_views = Vec::new();
        for ev in &events {
            if let EngineEvent::NavCommitted { view, url, .. } = ev {
                if let Some(state) = self.views.get_mut(view) {
                    state.last_committed_url = url.clone();
                    if let Ok(mut slot) = state.nav.lock() {
                        slot.pending_browser_url = None;
                    }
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

    #[cfg(feature = "debug-hooks")]
    fn debug_hooks(&mut self) -> &mut dyn crate::EngineDebugHooks {
        self
    }
}

#[cfg(feature = "debug-hooks")]
impl crate::EngineDebugHooks for WebKitGtkHost {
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

//! wry / WebKitGTK-backed engine host (default on Linux).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use brow_ipc::{EngineEvent, NavState, PermissionDecision, PermissionKind, TabId, ViewHandle};
use raw_window_handle::HasWindowHandle;
use tao::window::Window;
use tracing::{info, warn};
use wry::dpi::Size as WrySize;
use wry::Rect;
use wry::{WebView, WebViewBuilder};

use crate::host::{EngineError, EngineHost};

struct ViewState {
    tab_id: TabId,
    webview: WebView,
    url: String,
    crashed: bool,
    history: Vec<String>,
    history_index: isize,
}

/// Embedded WebView host. Content views are child webviews of `window`.
pub struct WryEngineHost {
    window: Window,
    views: HashMap<ViewHandle, ViewState>,
    tab_to_view: HashMap<TabId, ViewHandle>,
    next_view: u64,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
    /// Logical pixel rect for content webviews (below browser chrome).
    content_bounds: (f64, f64, f64, f64), // x, y, w, h
}

impl WryEngineHost {
    pub fn new(window: Window, content_bounds: (f64, f64, f64, f64)) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            window,
            views: HashMap::new(),
            tab_to_view: HashMap::new(),
            next_view: 1,
            event_tx,
            event_rx,
            content_bounds,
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

    pub fn view_for_tab(&self, tab_id: TabId) -> Option<ViewHandle> {
        self.tab_to_view.get(&tab_id).copied()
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

    fn with_view_mut<R>(
        &mut self,
        view: ViewHandle,
        f: impl FnOnce(&mut ViewState) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let state = self
            .views
            .get_mut(&view)
            .ok_or(EngineError::UnknownView(view))?;
        if state.crashed {
            return Err(EngineError::Failure(format!(
                "view {view:?} crashed; recreate the tab view"
            )));
        }
        f(state)
    }
}

impl EngineHost for WryEngineHost {
    fn create_view(&mut self, tab_id: TabId) -> Result<ViewHandle, EngineError> {
        if let Some(existing) = self.tab_to_view.get(&tab_id).copied() {
            return Ok(existing);
        }

        let handle = ViewHandle(self.next_view);
        self.next_view += 1;

        let tx = self.event_tx.clone();
        let tab_for_title = tab_id;
        let tab_for_nav = tab_id;
        let tab_for_load = tab_id;

        let (x, y, w, h) = self.content_bounds;
        let builder = WebViewBuilder::new()
            .with_bounds(Rect {
                position: wry::dpi::Position::Logical(wry::dpi::LogicalPosition::new(x, y)),
                size: WrySize::Logical(wry::dpi::LogicalSize::new(w.max(1.0), h.max(1.0))),
            })
            .with_visible(false)
            .with_navigation_handler({
                let tx = tx.clone();
                move |url: String| {
                    let _ = tx.send(EngineEvent::UrlChanged {
                        tab_id: tab_for_nav,
                        url,
                    });
                    let _ = tx.send(EngineEvent::NavStateChanged {
                        tab_id: tab_for_nav,
                        state: NavState::Loading,
                    });
                    true
                }
            })
            .with_document_title_changed_handler({
                let tx = tx.clone();
                move |title: String| {
                    let _ = tx.send(EngineEvent::TitleChanged {
                        tab_id: tab_for_title,
                        title,
                    });
                }
            })
            .with_page_load_handler({
                let tx = tx.clone();
                move |event, url: String| {
                    match event {
                        wry::PageLoadEvent::Started => {
                            let _ = tx.send(EngineEvent::UrlChanged {
                                tab_id: tab_for_load,
                                url,
                            });
                            let _ = tx.send(EngineEvent::NavStateChanged {
                                tab_id: tab_for_load,
                                state: NavState::Loading,
                            });
                        }
                        wry::PageLoadEvent::Finished => {
                            let _ = tx.send(EngineEvent::UrlChanged {
                                tab_id: tab_for_load,
                                url,
                            });
                            let _ = tx.send(EngineEvent::NavStateChanged {
                                tab_id: tab_for_load,
                                state: NavState::Committed,
                            });
                        }
                    }
                }
            })
            .with_url("about:blank")
            .map_err(|e| EngineError::Failure(e.to_string()))?;

        // Ensure window handle is valid before building child webview.
        let _ = self
            .window
            .window_handle()
            .map_err(|e| EngineError::Failure(e.to_string()))?;

        let webview = builder
            .build_as_child(&self.window)
            .map_err(|e| EngineError::Failure(e.to_string()))?;

        self.views.insert(
            handle,
            ViewState {
                tab_id,
                webview,
                url: "about:blank".into(),
                crashed: false,
                history: vec!["about:blank".into()],
                history_index: 0,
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

        info!(?tab_id, ?handle, "created wry content view");
        Ok(handle)
    }

    fn destroy_view(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let state = self
            .views
            .remove(&view)
            .ok_or(EngineError::UnknownView(view))?;
        self.tab_to_view.remove(&state.tab_id);
        info!(?view, tab = ?state.tab_id, "destroyed wry content view");
        Ok(())
    }

    fn navigate(&mut self, view: ViewHandle, url: &str) -> Result<(), EngineError> {
        let tab_id = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .tab_id;
        self.with_view_mut(view, |state| {
            state
                .webview
                .load_url(url)
                .map_err(|e| EngineError::Failure(e.to_string()))?;
            state.url = url.to_string();
            // Truncate forward history on new navigation.
            let next_index = (state.history_index + 1) as usize;
            if next_index < state.history.len() {
                state.history.truncate(next_index);
            }
            state.history.push(url.to_string());
            state.history_index = (state.history.len() as isize) - 1;
            Ok(())
        })?;

        let (back, forward) = self.history_flags(view);
        self.emit(EngineEvent::CanNavigateHistory {
            tab_id,
            can_go_back: back,
            can_go_forward: forward,
        });
        Ok(())
    }

    fn go_back(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let tab_id = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .tab_id;
        let url = self.with_view_mut(view, |state| {
            if state.history_index <= 0 {
                return Ok(None);
            }
            state.history_index -= 1;
            let url = state.history[state.history_index as usize].clone();
            state
                .webview
                .load_url(&url)
                .map_err(|e| EngineError::Failure(e.to_string()))?;
            state.url = url.clone();
            Ok(Some(url))
        })?;
        if url.is_some() {
            let (back, forward) = self.history_flags(view);
            self.emit(EngineEvent::CanNavigateHistory {
                tab_id,
                can_go_back: back,
                can_go_forward: forward,
            });
        }
        Ok(())
    }

    fn go_forward(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        let tab_id = self
            .views
            .get(&view)
            .ok_or(EngineError::UnknownView(view))?
            .tab_id;
        let url = self.with_view_mut(view, |state| {
            if state.history_index + 1 >= state.history.len() as isize {
                return Ok(None);
            }
            state.history_index += 1;
            let url = state.history[state.history_index as usize].clone();
            state
                .webview
                .load_url(&url)
                .map_err(|e| EngineError::Failure(e.to_string()))?;
            state.url = url.clone();
            Ok(Some(url))
        })?;
        if url.is_some() {
            let (back, forward) = self.history_flags(view);
            self.emit(EngineEvent::CanNavigateHistory {
                tab_id,
                can_go_back: back,
                can_go_forward: forward,
            });
        }
        Ok(())
    }

    fn reload(&mut self, view: ViewHandle) -> Result<(), EngineError> {
        self.with_view_mut(view, |state| {
            let url = state.url.clone();
            state
                .webview
                .load_url(&url)
                .map_err(|e| EngineError::Failure(e.to_string()))
        })
    }

    fn set_visible(&mut self, view: ViewHandle, visible: bool) -> Result<(), EngineError> {
        self.with_view_mut(view, |state| {
            state
                .webview
                .set_visible(visible)
                .map_err(|e| EngineError::Failure(e.to_string()))
        })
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
        // WebKitGTK permission APIs vary; shell records the decision and notifies.
        info!(?tab_id, ?kind, ?decision, "permission resolved by browser shell");
        let _ = view;
        Ok(())
    }

    fn simulate_crash(&mut self, view: ViewHandle, reason: &str) -> Result<(), EngineError> {
        let tab_id = {
            let state = self
                .views
                .get_mut(&view)
                .ok_or(EngineError::UnknownView(view))?;
            state.crashed = true;
            let _ = state.webview.set_visible(false);
            state.tab_id
        };
        warn!(?tab_id, ?view, %reason, "simulated renderer crash");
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

impl WryEngineHost {
    fn history_flags(&self, view: ViewHandle) -> (bool, bool) {
        self.views
            .get(&view)
            .map(|s| {
                (
                    s.history_index > 0,
                    s.history_index + 1 < s.history.len() as isize,
                )
            })
            .unwrap_or((false, false))
    }

    /// Request a permission prompt as if the page asked (for shell experiments).
    pub fn request_permission_prompt(&self, tab_id: TabId, kind: PermissionKind, origin: &str) {
        self.emit(EngineEvent::PermissionRequested {
            tab_id,
            kind,
            origin: origin.to_string(),
        });
    }
}

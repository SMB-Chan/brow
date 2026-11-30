use brow_ipc::{NavPhase, NavigationId, TabId, ViewHandle};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub title: String,
    pub committed_url: String,
    pub pending_url: Option<String>,
    pub nav_id: Option<NavigationId>,
    pub nav_phase: NavPhase,
    pub view: Option<ViewHandle>,
    pub sad: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub opener: Option<TabId>,
    pub crash_timestamps_ms: Vec<u64>,
}

impl Tab {
    /// Omnibox display URL per I1.
    pub fn display_url(&self) -> &str {
        if let Some(pending) = &self.pending_url {
            pending
        } else {
            &self.committed_url
        }
    }
}

#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: u64,
    view_to_tab: std::collections::HashMap<ViewHandle, TabId>,
}

impl TabManager {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            view_to_tab: std::collections::HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab_for_view(&self, view: ViewHandle) -> Option<TabId> {
        self.view_to_tab.get(&view).copied()
    }

    pub fn allocate(&mut self, opener: Option<TabId>) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            title: "New Tab".into(),
            committed_url: "about:blank".into(),
            pending_url: None,
            nav_id: None,
            nav_phase: NavPhase::Idle,
            view: None,
            sad: false,
            can_go_back: false,
            can_go_forward: false,
            opener,
            crash_timestamps_ms: Vec::new(),
        });
        if self.active.is_none() {
            self.active = Some(id);
        }
        id
    }

    pub fn attach_view(&mut self, id: TabId, view: ViewHandle) {
        if let Some(old) = self.get(id).and_then(|t| t.view) {
            self.view_to_tab.remove(&old);
        }
        if let Some(tab) = self.get_mut(id) {
            tab.view = Some(view);
            tab.sad = false;
        }
        self.view_to_tab.insert(view, id);
    }

    pub fn activate(&mut self, id: TabId) {
        if self.get(id).is_some() {
            self.active = Some(id);
        }
    }

    pub fn remove(&mut self, id: TabId) -> Option<Tab> {
        let idx = self.tabs.iter().position(|t| t.id == id)?;
        let removed = self.tabs.remove(idx);
        if let Some(view) = removed.view {
            self.view_to_tab.remove(&view);
        }
        if self.active == Some(id) {
            // Neighbor, not always first tab (F19-ish UX).
            let neighbor = if idx > 0 {
                self.tabs.get(idx - 1).map(|t| t.id)
            } else {
                self.tabs.first().map(|t| t.id)
            };
            self.active = neighbor;
        }
        Some(removed)
    }

    pub fn detach_view(&mut self, view: ViewHandle) {
        self.view_to_tab.remove(&view);
        if let Some(tab_id) = self.tabs.iter().find(|t| t.view == Some(view)).map(|t| t.id) {
            if let Some(tab) = self.get_mut(tab_id) {
                tab.view = None;
            }
        }
    }
}

use brow_ipc::{NavState, TabId, ViewHandle};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub title: String,
    pub url: String,
    pub nav_state: NavState,
    pub view: Option<ViewHandle>,
    pub crashed: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: u64,
}

impl TabManager {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            next_id: 1,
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

    pub fn allocate_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            title: "New Tab".into(),
            url: "about:blank".into(),
            nav_state: NavState::Idle,
            view: None,
            crashed: false,
            can_go_back: false,
            can_go_forward: false,
        });
        if self.active.is_none() {
            self.active = Some(id);
        }
        id
    }

    pub fn allocate_specific(&mut self, id: TabId) -> TabId {
        if self.get(id).is_some() {
            return id;
        }
        if id.0 >= self.next_id {
            self.next_id = id.0 + 1;
        }
        self.tabs.push(Tab {
            id,
            title: "New Tab".into(),
            url: "about:blank".into(),
            nav_state: NavState::Idle,
            view: None,
            crashed: false,
            can_go_back: false,
            can_go_forward: false,
        });
        if self.active.is_none() {
            self.active = Some(id);
        }
        id
    }

    pub fn attach_view(&mut self, id: TabId, view: ViewHandle) {
        if let Some(tab) = self.get_mut(id) {
            tab.view = Some(view);
        }
    }

    pub fn activate(&mut self, id: TabId) {
        if self.get(id).is_some() {
            self.active = Some(id);
        }
    }

    pub fn remove(&mut self, id: TabId) -> Option<Tab> {
        let idx = self.tabs.iter().position(|t| t.id == id)?;
        let removed = self.tabs.remove(idx);
        if self.active == Some(id) {
            self.active = self.tabs.first().map(|t| t.id);
        }
        Some(removed)
    }

    pub fn set_title(&mut self, id: TabId, title: String) {
        if let Some(tab) = self.get_mut(id) {
            tab.title = title;
        }
    }

    pub fn set_url(&mut self, id: TabId, url: String) {
        if let Some(tab) = self.get_mut(id) {
            tab.url = url;
        }
    }

    pub fn set_nav_state(&mut self, id: TabId, state: NavState) {
        if let Some(tab) = self.get_mut(id) {
            tab.nav_state = state;
        }
    }

    pub fn mark_crashed(&mut self, id: TabId, crashed: bool) {
        if let Some(tab) = self.get_mut(id) {
            tab.crashed = crashed;
        }
    }

    pub fn set_history_flags(&mut self, id: TabId, can_go_back: bool, can_go_forward: bool) {
        if let Some(tab) = self.get_mut(id) {
            tab.can_go_back = can_go_back;
            tab.can_go_forward = can_go_forward;
        }
    }
}

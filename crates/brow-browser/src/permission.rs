use brow_ipc::{PermissionDecision, PermissionKind, TabId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionPrompt {
    pub tab_id: TabId,
    pub kind: PermissionKind,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRecord {
    pub tab_id: TabId,
    pub kind: PermissionKind,
    pub decision: PermissionDecision,
    pub origin: String,
}

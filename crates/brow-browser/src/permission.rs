use brow_ipc::{
    DownloadRequestId, PermissionDecision, PermissionKind, PermissionRequestId, TabId,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionPrompt {
    pub req: PermissionRequestId,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadPrompt {
    pub req: DownloadRequestId,
    pub tab_id: TabId,
    pub url: String,
    pub suggested_name: String,
}

use brow_browser::UiSnapshot;
use serde::Deserialize;

pub const CHROME_HEIGHT: f64 = 96.0;

pub const SHELL_HTML: &str = r#"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8" />
<style>
  :root {
    --bg: #1b1f24; --panel: #252b33; --text: #e8eef5; --muted: #9aa7b5;
    --accent: #3d8bfd; --danger: #d45454; --border: #343b45;
  }
  * { box-sizing: border-box; }
  html, body {
    margin: 0; height: 100%;
    background: linear-gradient(180deg, #1b1f24 0%, #15191e 100%);
    color: var(--text);
    font: 13px/1.3 "IBM Plex Sans", "Noto Sans JP", sans-serif;
    user-select: none;
  }
  .wrap { display: flex; flex-direction: column; height: 100%; padding: 8px 10px 6px; gap: 6px; }
  .tabs { display: flex; gap: 4px; align-items: center; overflow-x: auto; }
  .tab {
    display: flex; align-items: center; gap: 6px; max-width: 180px; padding: 6px 10px;
    background: var(--panel); border: 1px solid var(--border); border-radius: 8px;
    color: var(--muted); cursor: pointer;
  }
  .tab.active { color: var(--text); border-color: var(--accent); }
  .tab .title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tab .x { opacity: 0.6; border: 0; background: transparent; color: inherit; cursor: pointer; }
  .new-tab {
    border: 1px dashed var(--border); background: transparent; color: var(--muted);
    border-radius: 8px; padding: 6px 10px; cursor: pointer;
  }
  .nav { display: flex; gap: 6px; align-items: center; }
  .nav button {
    background: var(--panel); color: var(--text); border: 1px solid var(--border);
    border-radius: 8px; padding: 7px 10px; cursor: pointer;
  }
  .nav button:disabled { opacity: 0.4; cursor: default; }
  #url {
    flex: 1; border-radius: 999px; border: 1px solid var(--border);
    background: #0f1318; color: var(--text); padding: 8px 14px; outline: none;
  }
  .status { color: var(--muted); font-size: 11px; min-height: 14px; }
  .prompt {
    display: none; align-items: center; gap: 8px;
    background: #2a2230; border: 1px solid #5a3b55; border-radius: 8px;
    padding: 6px 10px; font-size: 12px;
  }
  .prompt.show { display: flex; }
  .prompt .allow { background: var(--accent); border: 0; color: white; border-radius: 6px; padding: 4px 8px; }
  .prompt .deny { background: var(--danger); border: 0; color: white; border-radius: 6px; padding: 4px 8px; }
</style>
</head>
<body>
  <div class="wrap">
    <div class="tabs" id="tabs"></div>
    <div class="nav">
      <button id="back">←</button>
      <button id="forward">→</button>
      <button id="reload">⟳</button>
      <input id="url" placeholder="Search or enter address" />
      <button id="go">Go</button>
      <button id="crash">Crash</button>
      <button id="perm">Perm</button>
    </div>
    <div class="prompt" id="prompt">
      <span id="prompt-text"></span>
      <button class="allow" id="allow">Allow</button>
      <button class="deny" id="deny">Deny</button>
    </div>
    <div class="status" id="status"></div>
  </div>
<script>
  let lastVersion = -1;
  const ipc = (msg) => window.ipc.postMessage(JSON.stringify(msg));
  const tabsEl = document.getElementById('tabs');
  const urlEl = document.getElementById('url');
  const statusEl = document.getElementById('status');
  const promptEl = document.getElementById('prompt');
  const promptText = document.getElementById('prompt-text');
  const backBtn = document.getElementById('back');
  const forwardBtn = document.getElementById('forward');

  document.getElementById('go').onclick = () => ipc({ type: 'navigate', input: urlEl.value });
  urlEl.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') ipc({ type: 'navigate', input: urlEl.value });
  });
  backBtn.onclick = () => ipc({ type: 'go_back' });
  forwardBtn.onclick = () => ipc({ type: 'go_forward' });
  document.getElementById('reload').onclick = () => ipc({ type: 'reload' });
  document.getElementById('crash').onclick = () => ipc({ type: 'crash_active' });
  document.getElementById('perm').onclick = () => ipc({ type: 'request_permission', kind: 'notifications' });
  document.getElementById('allow').onclick = () => {
    const kind = promptEl.dataset.kind || 'permission';
    if (kind === 'download') ipc({ type: 'resolve_download', decision: 'allow' });
    else ipc({ type: 'resolve_permission', decision: 'allow' });
  };
  document.getElementById('deny').onclick = () => {
    const kind = promptEl.dataset.kind || 'permission';
    if (kind === 'download') ipc({ type: 'resolve_download', decision: 'deny' });
    else ipc({ type: 'resolve_permission', decision: 'deny' });
  };

  window.browApplyState = (state) => {
    if (typeof state.version === 'number' && state.version <= lastVersion) return;
    lastVersion = state.version || 0;
    tabsEl.innerHTML = '';
    for (const tab of state.tabs) {
      const el = document.createElement('div');
      el.className = 'tab' + (state.active_tab === tab.id ? ' active' : '');
      const title = document.createElement('span');
      title.className = 'title';
      title.textContent = tab.sad ? ('⚠ ' + tab.title) : tab.title;
      title.onclick = () => ipc({ type: 'activate_tab', tab: tab.id });
      const x = document.createElement('button');
      x.className = 'x';
      x.textContent = '×';
      x.onclick = (e) => { e.stopPropagation(); ipc({ type: 'close_tab', tab: tab.id }); };
      el.appendChild(title); el.appendChild(x); tabsEl.appendChild(el);
      if (state.active_tab === tab.id) {
        if (document.activeElement !== urlEl) urlEl.value = tab.display_url;
        backBtn.disabled = !tab.can_go_back;
        forwardBtn.disabled = !tab.can_go_forward;
      }
    }
    const neo = document.createElement('button');
    neo.className = 'new-tab'; neo.textContent = '+';
    neo.onclick = () => ipc({ type: 'create_tab' });
    tabsEl.appendChild(neo);
    statusEl.textContent = (state.last_error ? ('ERR: ' + state.last_error + ' | ') : '') + (state.status || '');
    if (state.permission_prompt) {
      promptEl.classList.add('show');
      promptEl.dataset.kind = 'permission';
      promptText.textContent = state.permission_prompt.kind + ' for ' + state.permission_prompt.origin;
      promptEl.dataset.req = state.permission_prompt.req;
    } else if (state.download_prompt) {
      promptEl.classList.add('show');
      promptEl.dataset.kind = 'download';
      promptText.textContent = 'Download ' + state.download_prompt.suggested_name + ' from ' + state.download_prompt.url;
      promptEl.dataset.req = state.download_prompt.req;
    } else {
      promptEl.classList.remove('show');
      delete promptEl.dataset.kind;
    }
  };
</script>
</body>
</html>"#;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShellMessage {
    CreateTab,
    CloseTab { tab: u64 },
    ActivateTab { tab: u64 },
    Navigate { input: String },
    GoBack,
    GoForward,
    Reload,
    CrashActive,
    RequestPermission { kind: String },
    ResolvePermission { decision: String },
    ResolveDownload { decision: String },
}

pub fn snapshot_json(snap: &UiSnapshot) -> String {
    let tabs: Vec<serde_json::Value> = snap
        .tabs
        .iter()
        .map(|t| {
            serde_json::json!({
                "id": t.id.0,
                "title": t.title,
                "display_url": t.display_url(),
                "nav_phase": format!("{:?}", t.nav_phase),
                "sad": t.sad,
                "can_go_back": t.can_go_back,
                "can_go_forward": t.can_go_forward,
            })
        })
        .collect();

    let prompt = snap.permission_prompt.as_ref().map(|p| {
        serde_json::json!({
            "req": p.req.0,
            "tab_id": p.tab_id.0,
            "kind": format!("{:?}", p.kind).to_lowercase(),
            "origin": p.origin,
        })
    });
    let download = snap.download_prompt.as_ref().map(|d| {
        serde_json::json!({
            "req": d.req.0,
            "tab_id": d.tab_id.0,
            "url": d.url,
            "suggested_name": d.suggested_name,
        })
    });

    serde_json::json!({
        "version": snap.version,
        "tabs": tabs,
        "active_tab": snap.active_tab.map(|t| t.0),
        "permission_prompt": prompt,
        "download_prompt": download,
        "status": snap.status,
        "last_error": snap.last_error,
    })
    .to_string()
}

# brow

Chrome-class **browser shell** experiment in Rust. The HTML/CSS/JS engine is **not** reinvented — compatibility comes from an embedded engine. This repo focuses on Chromium-like browser process concerns: tabs, navigation state, IPC messages, permission prompts, and renderer crash recovery.

## Architecture

| Crate | Role |
|-------|------|
| `brow-app` | Window + shell chrome UI (HTML) + event loop |
| `brow-browser` | Browser-process logic (tabs, permissions, commands) |
| `brow-engine` | `EngineHost` trait, wry/WebKitGTK host, CEF-shaped host |
| `brow-ipc` | Typed command/event protocol |
| `brow-net` | Navigation policy only (HTTP stays in the engine) |

Default engine backend: **wry** (WebKitGTK on Linux).  
Phase-4 swap target: `brow_engine::CefEngineHost` (Chromium process-role model with the same `EngineHost` API).

## Requirements (Linux)

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev
```

## Run

```bash
cargo run -p brow-app
```

Shell chrome controls:

- Tabs / URL bar / back-forward / reload
- **Crash** — simulate renderer crash and auto-recreate the tab view
- **Perm** — exercise permission prompt mediation in the Browser process

## CEF-shaped process model demo

```bash
cargo run -p brow-engine --example cef_demo
```

## License

MIT

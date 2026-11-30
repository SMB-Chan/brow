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
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libgio-2.0-dev
```

If you cannot install system `-dev` packages, extract them into `~/.local/brow-sysroot` and:

```bash
source scripts/dev-env.sh
```

## Run

```bash
cargo run -p brow-app
```

On Wayland desktops, `brow` forces X11/XWayland for wry child webviews. To keep the native Wayland session vars untouched for debugging, set `BROW_ALLOW_WAYLAND=1` (child webviews may fail until wry gains Wayland parent support).

Shell chrome controls:

- Tabs / URL bar / back-forward / reload
- **Crash** — simulate renderer crash and auto-recreate the tab view
- **Perm** — exercise permission prompt mediation in the Browser process

## CEF-shaped process model demo

```bash
cargo run -p brow-engine --example sim_demo
```

Tests (no GUI):

```bash
cargo test -p brow-net -p brow-engine -p brow-browser
```

## License

MIT

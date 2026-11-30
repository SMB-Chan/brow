# brow

Chrome-class **browser shell** experiment in Rust. The HTML/CSS/JS engine is **not** reinvented — compatibility comes from an embedded engine. This repo focuses on Chromium-like browser process concerns: tabs, navigation state, IPC messages, permission prompts, and renderer crash recovery.

## Architecture

| Crate | Role |
|-------|------|
| `brow-app` | Window + shell chrome UI (HTML) + event loop |
| `brow-browser` | Browser-process logic (tabs, permissions, commands) |
| `brow-engine` | `EngineHost` trait, WebKitGTK host, `SimEngineHost` test double |
| `brow-ipc` | Typed command/event protocol |
| `brow-net` | Navigation policy only (HTTP stays in the engine) |

Default engine backend: **WebKitGTK via wry** (`WebKitGtkHost`).  
Future swap target: real CEF behind `cef-backend` (same `EngineHost` API; stub + notes in `docs/cef_spike.md`). Demo/test hooks need `debug-hooks`.

## Requirements (Linux)

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libgio-2.0-dev
```

If you cannot install system `-dev` packages, extract them into `~/.local/brow-sysroot` and:

```bash
source scripts/dev-env.sh
```

## Run (dev)

```bash
source scripts/dev-env.sh   # if using ~/.local/brow-sysroot
cargo run -p brow-app
# optional URL:
cargo run -p brow-app -- https://example.com
```

Linux uses wry `build_gtk` into a `gtk::Fixed` (X11 + Wayland). To force the legacy XWayland path, set `BROW_FORCE_X11=1`.

Shell chrome controls:

- Tabs / URL bar / back-forward / reload
- **Crash** — simulate renderer crash and auto-recreate the tab view
- **Perm** — exercise permission prompt mediation in the Browser process
- Download / permission prompts (Allow / Deny)

## Install as a desktop browser (Linux)

Registers a user-local launcher, icon, and `.desktop` entry (http/https handlers):

```bash
chmod +x scripts/install-desktop.sh scripts/uninstall-desktop.sh
./scripts/install-desktop.sh
```

Then:

- App menu: **brow**
- CLI: `brow` or `brow https://example.com`
- Files land under `~/.local/{bin,libexec/brow,share/applications,share/icons}`

Uninstall:

```bash
./scripts/uninstall-desktop.sh
```

## Sim process-model demo

```bash
cargo run -p brow-engine --example sim_demo --features debug-hooks
```

Tests (no GUI):

```bash
cargo test -p brow-net -p brow-browser
cargo test -p brow-engine --features debug-hooks
```

## License

MIT

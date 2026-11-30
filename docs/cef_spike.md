# P10 CEF spike

## Binding candidate

- Crate: [`cef`](https://crates.io/crates/cef) (tauri-apps/cef-rs)
- Checked version: `158.0.0+158.0.6` (2026-11-27)
- Targets: Linux / macOS / Windows, x86_64 + ARM64

## Hard parts EngineHost does **not** hide

1. **Subprocess dispatch first** — CEF `execute_process` / helper must run before tao/GTK init. `brow-app` `main` structure must change (feature-gated path).
2. **Message loop** — external pump + scheduled `do_message_loop_work` (or CEF-owned loop) integrated with tao.
3. **Async browser creation** — `ViewCreated` arrives later; I7 already allows fire-and-forget + events.
4. **Distribution** — hundreds of MB of CEF binaries + sandbox helper (`CEF_PATH` / `export-cef-dir`).

## Scaffold in-tree

- Feature: `brow-engine/cef-backend` enables `CefHost` stub (`crates/brow-engine/src/cef_host.rs`).
- The stub deliberately does **not** depend on the `cef` crate yet (avoids downloading the runtime on every `cargo build`).
- Next step when ready: optional `dep:cef`, LibraryLoader, wrap_app / Client handlers, map CEF callbacks → `EngineEvent`.

## Exit criterion

`cargo test -p brow-engine --features debug-hooks` contract tests pass against a real `CefHost` with **no** `brow-browser` changes.

## Run notes (when linking cef)

```bash
cargo run -p export-cef-dir -- --force "$HOME/.local/share/cef"
export CEF_PATH="$HOME/.local/share/cef"
export LD_LIBRARY_PATH="$LD_LIBRARY_PATH:$CEF_PATH"
# then: cargo build -p brow-engine --features cef-backend
```

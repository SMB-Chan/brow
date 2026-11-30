//! Phase 4: exercise the CEF-shaped EngineHost without the full CEF SDK.

use brow_browser::BrowserSession;
use brow_engine::{CefEngineHost, CefProcessRole, EngineHost};
use brow_ipc::{BrowserCommand, TabId};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .init();

    let mut engine = CefEngineHost::new();
    let mut browser = BrowserSession::new();

    browser
        .handle_command(&mut engine, BrowserCommand::CreateTab { tab_id: TabId(0) })
        .expect("create tab");
    let tab = browser.snapshot().active_tab.expect("active tab");
    browser
        .handle_command(
            &mut engine,
            BrowserCommand::Navigate {
                tab_id: tab,
                url: "https://example.com".into(),
            },
        )
        .expect("navigate");
    browser.pump_engine(&mut engine).expect("pump");

    println!("=== CEF-shaped processes ===");
    for proc in engine.processes() {
        let role = match proc.role {
            CefProcessRole::Browser => "Browser",
            CefProcessRole::Renderer => "Renderer",
            CefProcessRole::Gpu => "GPU",
            CefProcessRole::Utility => "Utility",
        };
        println!(
            "role={role:10} pid_hint={} tab={:?}",
            proc.pid_hint, proc.tab_id
        );
    }

    let snap = browser.snapshot();
    println!("active_tab={:?}", snap.active_tab);
    for tab in &snap.tabs {
        println!(
            "tab {} title={} url={} nav={:?}",
            tab.id.0, tab.title, tab.url, tab.nav_state
        );
    }

    let view = snap.tabs[0].view.expect("view");
    engine
        .simulate_crash(view, "cef demo crash")
        .expect("crash");
    browser.pump_engine(&mut engine).expect("recover");
    println!("status after crash recovery: {}", browser.snapshot().status);
}

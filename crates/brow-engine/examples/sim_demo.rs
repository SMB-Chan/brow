//! Educational SimEngineHost process-role demo (was cef_demo).

use brow_browser::BrowserSession;
use brow_engine::{SimEngineHost, SimProcessRole};
use brow_ipc::ShellCommand;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .init();

    let mut engine = SimEngineHost::new();
    let mut browser = BrowserSession::new();

    browser
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com".into()),
            },
        )
        .expect("create tab");
    browser.pump_engine(&mut engine).expect("pump");

    println!("=== Sim process roles ===");
    for proc in engine.processes() {
        let role = match proc.role {
            SimProcessRole::Browser => "Browser",
            SimProcessRole::Renderer => "Renderer",
            SimProcessRole::Gpu => "GPU",
            SimProcessRole::Utility => "Utility",
        };
        println!(
            "role={role:10} pid_hint={} view={:?}",
            proc.pid_hint, proc.view
        );
    }

    let snap = browser.snapshot();
    for tab in &snap.tabs {
        println!(
            "tab {} title={} display={} phase={:?}",
            tab.id.0,
            tab.title,
            tab.display_url(),
            tab.nav_phase
        );
    }

    browser
        .handle_shell(&mut engine, ShellCommand::CrashActive)
        .expect("crash");
    println!("status after crash: {}", browser.snapshot().status);
}

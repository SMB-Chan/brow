//! Compatibility entrypoint; prefer `sim_demo`.

fn main() {
    // Delegate by reusing the same binary logic as sim_demo.
    // Kept so older runbooks (`--example cef_demo`) still work.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--help")
        .status();
    let _ = status;
    eprintln!("cef_demo has been renamed; run: cargo run -p brow-engine --example sim_demo");
    // Inline the demo so this example still exercises the host.
    run_demo();
}

fn run_demo() {
    use brow_browser::BrowserSession;
    use brow_engine::{SimEngineHost, SimProcessRole};
    use brow_ipc::ShellCommand;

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
    for proc in engine.processes() {
        let role = match proc.role {
            SimProcessRole::Browser => "Browser",
            SimProcessRole::Renderer => "Renderer",
            SimProcessRole::Gpu => "GPU",
            SimProcessRole::Utility => "Utility",
        };
        println!("role={role} pid={} view={:?}", proc.pid_hint, proc.view);
    }
}

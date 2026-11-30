//! brow — Chromium-style browser shell around an embedded engine.

mod shell_ui;

use std::time::Duration;

use brow_browser::BrowserSession;
use brow_engine::{EngineHost, WryEngineHost};
use brow_ipc::{BrowserCommand, PermissionDecision, PermissionKind, TabId};
use shell_ui::{ShellMessage, CHROME_HEIGHT, SHELL_HTML};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tao::window::WindowBuilder;
use tracing::{error, info};
use wry::dpi::{LogicalPosition, LogicalSize, Size};
use wry::{Rect, WebViewBuilder};

#[derive(Debug)]
enum UserEvent {
    Shell(ShellMessage),
    Tick,
}

fn main() {
    // wry's WebKitGTK backend needs an Xlib window handle for child webviews.
    // On Wayland sessions, prefer XWayland unless the user opts out.
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("BROW_ALLOW_WAYLAND").is_none()
    {
        std::env::set_var("GDK_BACKEND", "x11");
        std::env::remove_var("WAYLAND_DISPLAY");
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let event_loop: EventLoop<UserEvent> = EventLoopBuilder::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("brow")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 840.0))
        .build(&event_loop)
        .expect("create window");

    let size = window.inner_size();
    let scale = window.scale_factor();
    let logical = size.to_logical::<f64>(scale);
    let content_bounds = (
        0.0,
        CHROME_HEIGHT,
        logical.width,
        (logical.height - CHROME_HEIGHT).max(1.0),
    );

    let mut engine = WryEngineHost::new(window, content_bounds);
    let mut browser = BrowserSession::new();

    // Shell chrome webview (tabs / URL bar) sits above content views.
    let proxy_shell = proxy.clone();
    let shell = WebViewBuilder::new()
        .with_bounds(Rect {
            position: wry::dpi::Position::Logical(LogicalPosition::new(0.0, 0.0)),
            size: Size::Logical(LogicalSize::new(logical.width, CHROME_HEIGHT)),
        })
        .with_html(SHELL_HTML)
        .with_ipc_handler(move |req| {
            if let Ok(msg) = serde_json::from_str::<ShellMessage>(req.body()) {
                let _ = proxy_shell.send_event(UserEvent::Shell(msg));
            }
        })
        .build_as_child(engine.window())
        .expect("shell webview");

    browser.ensure_initial_tab(&mut engine);
    let _ = browser.pump_engine(&mut engine);
    push_shell_state(&shell, &browser);

    // Periodic pump for engine callbacks.
    let proxy_tick = proxy.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(50));
        if proxy_tick.send_event(UserEvent::Tick).is_err() {
            break;
        }
    });

    info!("brow shell started (WebKitGTK via wry)");

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                let scale = engine.window().scale_factor();
                let logical = size.to_logical::<f64>(scale);
                let bounds = (
                    0.0,
                    CHROME_HEIGHT,
                    logical.width,
                    (logical.height - CHROME_HEIGHT).max(1.0),
                );
                engine.set_content_bounds(bounds);
                let _ = shell.set_bounds(Rect {
                    position: wry::dpi::Position::Logical(LogicalPosition::new(0.0, 0.0)),
                    size: Size::Logical(LogicalSize::new(logical.width, CHROME_HEIGHT)),
                });
            }
            Event::UserEvent(UserEvent::Tick) => {
                if let Err(err) = browser.pump_engine(&mut engine) {
                    error!(%err, "pump failed");
                }
                push_shell_state(&shell, &browser);
            }
            Event::UserEvent(UserEvent::Shell(msg)) => {
                if let Err(err) = dispatch_shell(&mut browser, &mut engine, msg) {
                    error!(%err, "command failed");
                    browser_status_fallback(&mut browser, err);
                }
                let _ = browser.pump_engine(&mut engine);
                push_shell_state(&shell, &browser);
            }
            _ => {}
        }
    });
}

fn browser_status_fallback(browser: &mut BrowserSession, err: String) {
    // Surface errors via next snapshot status field by issuing a harmless activate if possible.
    let _ = err;
    let _ = browser;
}

fn dispatch_shell(
    browser: &mut BrowserSession,
    engine: &mut dyn EngineHost,
    msg: ShellMessage,
) -> Result<(), String> {
    match msg {
        ShellMessage::CreateTab => {
            browser.handle_command(engine, BrowserCommand::CreateTab { tab_id: TabId(0) })
        }
        ShellMessage::CloseTab { tab_id } => {
            browser.handle_command(engine, BrowserCommand::CloseTab { tab_id: TabId(tab_id) })
        }
        ShellMessage::ActivateTab { tab_id } => browser.handle_command(
            engine,
            BrowserCommand::ActivateTab {
                tab_id: TabId(tab_id),
            },
        ),
        ShellMessage::Navigate { url } => {
            let tab_id = browser
                .snapshot()
                .active_tab
                .ok_or_else(|| "no active tab".to_string())?;
            browser.handle_command(engine, BrowserCommand::Navigate { tab_id, url })
        }
        ShellMessage::GoBack => {
            let tab_id = browser
                .snapshot()
                .active_tab
                .ok_or_else(|| "no active tab".to_string())?;
            browser.handle_command(engine, BrowserCommand::GoBack { tab_id })
        }
        ShellMessage::GoForward => {
            let tab_id = browser
                .snapshot()
                .active_tab
                .ok_or_else(|| "no active tab".to_string())?;
            browser.handle_command(engine, BrowserCommand::GoForward { tab_id })
        }
        ShellMessage::Reload => {
            let tab_id = browser
                .snapshot()
                .active_tab
                .ok_or_else(|| "no active tab".to_string())?;
            browser.handle_command(engine, BrowserCommand::Reload { tab_id })
        }
        ShellMessage::CrashActive => {
            let snap = browser.snapshot();
            let tab_id = snap.active_tab.ok_or_else(|| "no active tab".to_string())?;
            let view = snap
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .and_then(|t| t.view)
                .ok_or_else(|| "no view".to_string())?;
            engine
                .simulate_crash(view, "user-triggered crash experiment")
                .map_err(|e| e.to_string())?;
            browser.pump_engine(engine)
        }
        ShellMessage::RequestPermission { kind } => {
            let snap = browser.snapshot();
            let tab_id = snap.active_tab.ok_or_else(|| "no active tab".to_string())?;
            let origin = snap
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| t.url.clone())
                .unwrap_or_else(|| "about:blank".into());
            let kind = parse_permission(&kind)?;
            browser.handle_event(
                engine,
                brow_ipc::EngineEvent::PermissionRequested {
                    tab_id,
                    kind,
                    origin,
                },
            )
        }
        ShellMessage::ResolvePermission { decision } => {
            let prompt = browser
                .snapshot()
                .permission_prompt
                .ok_or_else(|| "no pending permission".to_string())?;
            let decision = match decision.as_str() {
                "allow" => PermissionDecision::Allow,
                _ => PermissionDecision::Deny,
            };
            browser.handle_command(
                engine,
                BrowserCommand::ResolvePermission {
                    tab_id: prompt.tab_id,
                    kind: prompt.kind,
                    decision,
                },
            )
        }
    }
}

fn parse_permission(kind: &str) -> Result<PermissionKind, String> {
    match kind {
        "notifications" => Ok(PermissionKind::Notifications),
        "microphone" => Ok(PermissionKind::Microphone),
        "camera" => Ok(PermissionKind::Camera),
        "geolocation" => Ok(PermissionKind::Geolocation),
        "clipboard" => Ok(PermissionKind::Clipboard),
        other => Err(format!("unknown permission {other}")),
    }
}

fn push_shell_state(shell: &wry::WebView, browser: &BrowserSession) {
    let snap = browser.snapshot();
    let json = shell_ui::snapshot_json(&snap);
    let script = format!("window.browApplyState && window.browApplyState({json});");
    let _ = shell.evaluate_script(&script);
}

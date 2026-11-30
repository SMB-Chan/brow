//! brow — Chromium-style browser shell around an embedded engine.

mod shell_ui;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use brow_browser::BrowserSession;
use brow_engine::{EngineHost, WryEngineHost};
use brow_ipc::{PermissionDecision, PermissionKind, PermissionRequestId, ShellCommand, TabId};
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
    // wry child webviews need Xlib; prefer XWayland unless BROW_ALLOW_WAYLAND=1.
    // P9 will switch to build_gtk + gtk::Fixed; BROW_FORCE_X11 stays as opt-in then.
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
    engine.set_policy(browser.policy_mut().snapshot());
    let mut last_ui_version = 0u64;

    let proxy_shell = proxy.clone();
    let shell_loaded = Arc::new(AtomicBool::new(false));
    let shell_loaded_nav = shell_loaded.clone();
    let shell = WebViewBuilder::new()
        .with_bounds(Rect {
            position: wry::dpi::Position::Logical(LogicalPosition::new(0.0, 0.0)),
            size: Size::Logical(LogicalSize::new(logical.width, CHROME_HEIGHT)),
        })
        .with_html(SHELL_HTML)
        // F4: deny navigations after the initial document is in place.
        .with_navigation_handler(move |url: String| {
            if !shell_loaded_nav.swap(true, Ordering::SeqCst) {
                return true;
            }
            tracing::warn!(%url, "blocked shell navigation");
            false
        })
        .with_ipc_handler(move |req| {
            // F4: only accept ipc from the shell document itself.
            let uri = req.uri().to_string();
            if !(uri.starts_with("data:")
                || uri.starts_with("about:")
                || uri.starts_with("http://localhost")
                || uri == "null"
                || uri.is_empty())
            {
                tracing::warn!(%uri, "rejected shell ipc from unexpected uri");
                return;
            }
            if let Ok(msg) = serde_json::from_str::<ShellMessage>(req.body()) {
                let _ = proxy_shell.send_event(UserEvent::Shell(msg));
            }
        })
        .build_as_child(engine.window())
        .expect("shell webview");

    browser.ensure_initial_tab(&mut engine);
    let _ = browser.pump_engine(&mut engine);
    push_shell_state(&shell, &browser, &mut last_ui_version);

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
                push_shell_state(&shell, &browser, &mut last_ui_version);
            }
            Event::UserEvent(UserEvent::Shell(msg)) => {
                if let Err(err) = dispatch_shell(&mut browser, &mut engine, msg) {
                    error!(%err, "command failed");
                }
                let _ = browser.pump_engine(&mut engine);
                push_shell_state(&shell, &browser, &mut last_ui_version);
            }
            _ => {}
        }
    });
}

fn dispatch_shell(
    browser: &mut BrowserSession,
    engine: &mut dyn EngineHost,
    msg: ShellMessage,
) -> Result<(), String> {
    match msg {
        ShellMessage::CreateTab => browser.handle_shell(
            engine,
            ShellCommand::CreateTab { url: None },
        ),
        ShellMessage::CloseTab { tab } => {
            browser.handle_shell(engine, ShellCommand::CloseTab { tab: TabId(tab) })
        }
        ShellMessage::ActivateTab { tab } => {
            browser.handle_shell(engine, ShellCommand::ActivateTab { tab: TabId(tab) })
        }
        ShellMessage::Navigate { input } => {
            browser.handle_shell(engine, ShellCommand::Navigate { input })
        }
        ShellMessage::GoBack => browser.handle_shell(engine, ShellCommand::GoBack),
        ShellMessage::GoForward => browser.handle_shell(engine, ShellCommand::GoForward),
        ShellMessage::Reload => browser.handle_shell(engine, ShellCommand::Reload),
        ShellMessage::CrashActive => browser.handle_shell(engine, ShellCommand::CrashActive),
        ShellMessage::RequestPermission { kind } => {
            let kind = parse_permission(&kind)?;
            browser.handle_shell(engine, ShellCommand::RequestPermission { kind })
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
            browser.handle_shell(
                engine,
                ShellCommand::ResolvePermission {
                    req: PermissionRequestId(prompt.req.0),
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

fn push_shell_state(shell: &wry::WebView, browser: &BrowserSession, last_version: &mut u64) {
    let snap = browser.snapshot();
    if snap.version == *last_version {
        return;
    }
    *last_version = snap.version;
    let json = shell_ui::snapshot_json(&snap);
    let script = format!("window.browApplyState && window.browApplyState({json});");
    let _ = shell.evaluate_script(&script);
}

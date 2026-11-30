use brow_browser::BrowserSession;
use brow_engine::{EngineHost, SimEngineHost};
use brow_ipc::{PermissionDecision, ShellCommand};

#[test]
fn crash_recreate_uses_committed_url_and_fresh_handle() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();

    let before = session.snapshot().tabs[0].view;
    session
        .handle_shell(&mut engine, ShellCommand::CrashActive)
        .unwrap();
    let after = session.snapshot();
    assert_ne!(before, after.tabs[0].view);
    assert!(after.status.contains("recovered") || after.tabs[0].view.is_some());
    assert_eq!(after.tabs[0].committed_url, "https://example.com/");
}

#[test]
fn crash_probes_peer_tab_isolation() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://a.example/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://b.example/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    // Crash the active (second) tab; first peer should still report responsive.
    session
        .handle_shell(&mut engine, ShellCommand::CrashActive)
        .unwrap();
    let status = session.snapshot().status;
    assert!(
        status.contains("isolation[") && status.contains(":ok"),
        "expected isolation probe in status, got: {status}"
    );
}

#[test]
fn permission_queue_fifo_and_resolve() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();

    session
        .handle_shell(
            &mut engine,
            ShellCommand::RequestPermission {
                kind: brow_ipc::PermissionKind::Notifications,
            },
        )
        .unwrap();
    let snap = session.snapshot();
    let req = snap.permission_prompt.expect("prompt").req;
    session
        .handle_shell(
            &mut engine,
            ShellCommand::ResolvePermission {
                req,
                decision: PermissionDecision::Allow,
            },
        )
        .unwrap();
    assert!(session.snapshot().permission_prompt.is_none());
    assert_eq!(session.permission_log().len(), 1);
}

#[test]
fn popup_opens_tab_with_opener() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    let opener_view = session.snapshot().tabs[0].view.unwrap();
    let opener_tab = session.snapshot().active_tab.unwrap();
    session
        .handle_event(
            &mut engine,
            brow_ipc::EngineEvent::NewWindowRequested {
                view: opener_view,
                url: "https://popup.example/".into(),
                created_view: None,
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    let snap = session.snapshot();
    assert_eq!(snap.tabs.len(), 2);
    let popup = snap.tabs.iter().find(|t| t.id != opener_tab).unwrap();
    assert_eq!(popup.opener, Some(opener_tab));
}

#[test]
fn popup_with_created_view_attaches_without_extra_navigate() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    let opener_view = session.snapshot().tabs[0].view.unwrap();
    let opener_tab = session.snapshot().active_tab.unwrap();

    // Host already created a related view (as wry Create would).
    let created = engine.create_view().unwrap();
    session
        .handle_event(
            &mut engine,
            brow_ipc::EngineEvent::NewWindowRequested {
                view: opener_view,
                url: "https://popup.example/oauth".into(),
                created_view: Some(created),
            },
        )
        .unwrap();
    let snap = session.snapshot();
    assert_eq!(snap.tabs.len(), 2);
    let popup = snap.tabs.iter().find(|t| t.id != opener_tab).unwrap();
    assert_eq!(popup.opener, Some(opener_tab));
    assert_eq!(popup.view, Some(created));
    assert_eq!(popup.committed_url, "https://popup.example/oauth");
    assert!(popup.pending_url.is_none());
}

#[test]
fn download_prompt_queue_and_resolve() {
    use brow_ipc::{DownloadRequestId, EngineEvent, PermissionDecision};

    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    let view = session.snapshot().tabs[0].view.unwrap();

    session
        .handle_event(
            &mut engine,
            EngineEvent::DownloadRequested {
                view,
                req: DownloadRequestId(7),
                url: "https://example.com/file.zip".into(),
                suggested_name: "file.zip".into(),
            },
        )
        .unwrap();
    let snap = session.snapshot();
    assert!(snap.permission_prompt.is_none());
    let dl = snap.download_prompt.expect("download prompt");
    assert_eq!(dl.req, DownloadRequestId(7));
    assert_eq!(dl.suggested_name, "file.zip");

    session
        .handle_shell(
            &mut engine,
            ShellCommand::ResolveDownload {
                req: DownloadRequestId(7),
                decision: PermissionDecision::Deny,
            },
        )
        .unwrap();
    assert!(session.snapshot().download_prompt.is_none());
    assert!(session.snapshot().status.contains("denied"));
}

#[test]
fn stale_view_events_dropped() {
    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: None,
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();
    let view = session.snapshot().tabs[0].view.unwrap();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CloseTab {
                tab: session.snapshot().active_tab.unwrap(),
            },
        )
        .unwrap();
    // Manually inject a stale event.
    session
        .handle_event(
            &mut engine,
            brow_ipc::EngineEvent::TitleChanged {
                view,
                title: "stale".into(),
            },
        )
        .unwrap();
    assert!(session.snapshot().tabs.iter().all(|t| t.title != "stale"));
}

#[test]
fn stale_nav_finished_ignored() {
    use brow_ipc::{EngineEvent, NavigationId, NavPhase};

    let mut engine = SimEngineHost::new();
    let mut session = BrowserSession::new();
    session
        .handle_shell(
            &mut engine,
            ShellCommand::CreateTab {
                url: Some("https://example.com/".into()),
            },
        )
        .unwrap();
    session.pump_engine(&mut engine).unwrap();

    let view = session.snapshot().tabs[0].view.unwrap();
    let current = session.snapshot().tabs[0].nav_id.expect("nav id after load");
    assert_eq!(session.snapshot().tabs[0].nav_phase, NavPhase::Finished);

    session
        .handle_event(
            &mut engine,
            EngineEvent::NavFinished {
                view,
                nav: NavigationId(current.0.wrapping_add(99)),
            },
        )
        .unwrap();
    assert_eq!(session.snapshot().tabs[0].nav_phase, NavPhase::Finished);
    // A mismatched Committed must not overwrite the URL.
    session
        .handle_event(
            &mut engine,
            EngineEvent::NavCommitted {
                view,
                nav: NavigationId(current.0.wrapping_add(99)),
                url: "https://evil.example/".into(),
            },
        )
        .unwrap();
    assert_eq!(
        session.snapshot().tabs[0].committed_url,
        "https://example.com/"
    );
}

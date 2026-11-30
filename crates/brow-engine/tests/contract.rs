//! Contract tests for EngineHost implementations (Sim in CI).
//! Rule from braw.md: each finding fix starts with a SimEngineHost test.

use brow_engine::{EngineHost, SimEngineHost};
use brow_ipc::{EngineEvent, Initiator};

fn drain_until_idle(host: &mut SimEngineHost) -> Vec<EngineEvent> {
    host.drain_events()
}

#[test]
fn back_forward_preserves_history_stack() {
    let mut host = SimEngineHost::new();
    let view = host.create_view().unwrap();
    let _ = drain_until_idle(&mut host);

    host.navigate(view, "https://a.example/").unwrap();
    let _ = drain_until_idle(&mut host);
    host.navigate(view, "https://b.example/").unwrap();
    let evs = drain_until_idle(&mut host);
    let hist = evs
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::HistoryChanged {
                can_back, can_fwd, ..
            } => Some((*can_back, *can_fwd)),
            _ => None,
        })
        .unwrap();
    assert_eq!(hist, (true, false));

    host.go_back(view).unwrap();
    let evs = drain_until_idle(&mut host);
    let committed: Vec<_> = evs
        .iter()
        .filter_map(|e| match e {
            EngineEvent::NavCommitted { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert!(committed.contains(&"https://a.example/"));

    let hist = evs
        .iter()
        .rev()
        .find_map(|e| match e {
            EngineEvent::HistoryChanged {
                can_back, can_fwd, ..
            } => Some((*can_back, *can_fwd)),
            _ => None,
        })
        .unwrap();
    // After back from B→A: can go back to blank, can go forward to B.
    assert_eq!(hist, (true, true));

    host.go_forward(view).unwrap();
    let evs = drain_until_idle(&mut host);
    let last = evs.iter().rev().find_map(|e| match e {
        EngineEvent::NavCommitted { url, .. } => Some(url.clone()),
        _ => None,
    });
    assert_eq!(last.as_deref(), Some("https://b.example/"));
}

#[test]
fn recreate_gets_fresh_view_handle() {
    let mut host = SimEngineHost::new();
    let v1 = host.create_view().unwrap();
    let _ = drain_until_idle(&mut host);
    host.destroy_view(v1).unwrap();
    let v2 = host.create_view().unwrap();
    assert_ne!(v1, v2, "I6: replacement ViewHandle must be fresh");
}

#[test]
fn nav_event_order_started_committed_finished() {
    let mut host = SimEngineHost::new();
    let view = host.create_view().unwrap();
    let _ = drain_until_idle(&mut host);
    host.navigate(view, "https://example.com/").unwrap();
    let evs = drain_until_idle(&mut host);

    let phases: Vec<&str> = evs
        .iter()
        .filter_map(|e| match e {
            EngineEvent::NavStarted {
                initiator: Initiator::Browser,
                ..
            } => Some("started"),
            EngineEvent::NavCommitted { .. } => Some("committed"),
            EngineEvent::NavFinished { .. } => Some("finished"),
            _ => None,
        })
        .collect();
    assert!(
        phases.windows(3).any(|w| w == ["started", "committed", "finished"]),
        "expected Started→Committed→Finished, got {phases:?}"
    );
}

#[test]
fn stale_events_after_destroy_are_not_emitted() {
    let mut host = SimEngineHost::new();
    let view = host.create_view().unwrap();
    host.navigate(view, "https://example.com/").unwrap();
    // Destroy before flush: pending steps for this view must be dropped.
    host.destroy_view(view).unwrap();
    let evs = drain_until_idle(&mut host);
    assert!(
        !evs.iter().any(|e| matches!(
            e,
            EngineEvent::NavStarted { view: v, .. }
            | EngineEvent::NavCommitted { view: v, .. }
            | EngineEvent::NavFinished { view: v, .. } if *v == view
        )),
        "destroyed view must not emit pending nav events"
    );
}

#[test]
fn kill_renderer_emits_terminated() {
    let mut host = SimEngineHost::new();
    let view = host.create_view().unwrap();
    let _ = drain_until_idle(&mut host);
    host.debug_hooks().kill_renderer(view).unwrap();
    let evs = drain_until_idle(&mut host);
    assert!(evs.iter().any(|e| matches!(
        e,
        EngineEvent::RendererTerminated { view: v, .. } if *v == view
    )));
}

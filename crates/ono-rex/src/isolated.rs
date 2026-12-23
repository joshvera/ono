#![cfg(unix)]
mod support;

use std::os::unix::net::UnixStream;
use support::Server;

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn dropping_a_server_only_removes_its_own_endpoint() {
    let first = Server::start();
    let second = Server::start();
    let socket = first.socket.clone();
    drop(first);
    assert!(!socket.exists());
    UnixStream::connect(&second.socket).unwrap();
}

use crate::{
    Change, ExitReason, Launch, MuxDriver, MuxEvent, OpenError, RecordId, RexDriver, RexEvents,
    Status, TabId, TabRead, control::Control, wire::ids,
};
use serde_json::json;
use std::{io, sync::mpsc, time::Duration};

fn shell(script: &str) -> Launch {
    Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: "/tmp".into(),
        env: Default::default(),
        mark: "test".into(),
    }
}

// Consume only when requested, so a test can force both Undo and re-close
// ahead of the very first view read. Bound the wait even if an event is lost.
struct Stream {
    requests: mpsc::Sender<()>,
    events: mpsc::Receiver<io::Result<MuxEvent>>,
    seq: u64,
}
impl Stream {
    fn new(mut events: RexEvents) -> Self {
        let (requests, rx) = mpsc::channel();
        let (tx, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let Some(event) = events.next() else { break };
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            events: receiver,
            seq: 0,
        }
    }
    fn next(&mut self) -> io::Result<MuxEvent> {
        self.requests.send(()).unwrap();
        let event = self
            .events
            .recv_timeout(Duration::from_secs(8))
            .expect("Rex event timed out")?;
        self.seq += 1;
        assert_eq!(event.seq, self.seq);
        Ok(event)
    }
    fn until(&mut self, id: &TabId, predicate: impl Fn(&Change) -> bool) -> Change {
        loop {
            for (tab, change) in self.next().unwrap().changes {
                if tab == *id && predicate(&change) {
                    return change;
                }
            }
        }
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn terminal_evidence_including_signal_and_explicit_close() {
    use ExitReason::{Crashed, Normal};
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    for (script, code, expected, reason) in [
        ("exit 0", 0, None, Normal),
        ("exit 7", 7, Some("exit status 7"), Crashed),
        ("exit 129", 129, Some("exit status 129"), Normal),
        ("kill -HUP $$", -1, Some("signal: hangup"), Normal),
        ("kill -INT $$", -1, Some("signal: interrupt"), Normal),
        ("kill -KILL $$", -1, Some("signal: killed"), Crashed),
    ] {
        let tab = driver.open("exits", &shell(script)).unwrap();
        let change = events.until(&tab, |c| ExitReason::observed(c).is_some());
        assert_eq!(ExitReason::observed(&change), Some(reason), "{script}");
        assert!(
            matches!(change, Change::ChildExited{exit_code,ref error} if exit_code==code && error.as_deref()==expected),
            "{script}: {change:?} {expected:?}"
        );
    }
    let tab = driver.open("exits", &shell("exec sleep 60")).unwrap();
    driver.close(&tab).unwrap();
    let change = events.until(&tab, |c| ExitReason::observed(c).is_some());
    assert!(matches!(change, Change::BlockClosed));
    assert!(driver.escape(&tab).is_err());
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn reports_and_removals_precede_exit() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let tab = driver
        .open(
            "reports",
            &shell(
                r#"
        for state in idle working working blocked:kind=permission:id=startup/hooks error done; do
            printf '\033]7501;state=%s\007' "$state"
        done
        exit 7"#,
            ),
        )
        .unwrap();
    let mut reports = vec![];
    let mut removed = vec![];
    loop {
        match events.until(&tab, |c| {
            matches!(
                c,
                Change::Reported { .. }
                    | Change::Removed { .. }
                    | Change::ChildExited { .. }
                    | Change::BlockClosed
            )
        }) {
            Change::Reported { record, report } => {
                assert!(report.updated_at > 0);
                reports.push((record, report.status));
            }
            Change::Removed {
                record,
                child_exited,
            } => removed.push((record, child_exited)),
            Change::ChildExited { exit_code: 7, .. } => break,
            other => panic!("{other:?}"),
        }
    }
    use RecordId::{Main, Named};
    assert_eq!(
        reports,
        [
            (Main, Status::Idle),
            (Main, Status::Working),
            (Main, Status::Working),
            (
                Named("startup/hooks".into()),
                Status::Blocked {
                    kind: "permission".into()
                }
            ),
            (Main, Status::Error),
            (Main, Status::Done)
        ]
    );
    assert!(
        removed.contains(&(Named("startup/hooks".into()), true)),
        "{removed:?}"
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn startup_undo_reclose_needs_membership_or_a_stream_break() {
    let server = Server::start();
    let launcher = RexDriver::new(&server.socket);
    let subscription = launcher.events().unwrap();
    let tab = launcher.open("undo", &shell("exec sleep 60")).unwrap();
    drop(subscription);
    let (session, _) = ids(&tab).unwrap();
    let mut app = Control::connect(&server.socket).unwrap();
    let attach = json!({"session_id":session});
    let close = json!({"session_id":session,"undoable":true});
    app.call("session.attach", attach.clone()).unwrap();
    app.call("session.destroy", close.clone()).unwrap();

    let seeded = RexDriver::new(&server.socket).with_known_tabs([tab.clone()]);
    let fresh = RexDriver::new(&server.socket);
    let mut tracked = Stream::new(seeded.events().unwrap());
    let mut unknown = Stream::new(fresh.events().unwrap());
    assert!(seeded.reconcile().unwrap().tabs.is_empty());
    app.call("client.undo_close", json!({})).unwrap();
    app.call("session.attach", attach).unwrap();
    app.call("session.destroy", close).unwrap();
    let TabRead::NotFound { seq } = seeded.program_status_records(&tab).unwrap() else {
        panic!("session still visible")
    };
    let mut changes = vec![];
    while tracked.seq < seq {
        for (id, change) in tracked.next().unwrap().changes {
            if id == tab {
                changes.push(change);
            }
        }
    }
    assert!(
        matches!(changes.first(), Some(Change::Returned)),
        "{changes:?}"
    );
    assert!(
        matches!(changes.last(), Some(Change::Hidden)),
        "{changes:?}"
    );
    let err = loop {
        if let Err(e) = unknown.next() {
            break e;
        }
    };
    assert!(
        err.to_string().contains("unresolved Rex session_created"),
        "{err}"
    );
    assert!(fresh.reconcile().is_err());
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn reconnect_reads_current_records_and_detects_transport_loss() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let tab = driver
        .open(
            "snapshot",
            &shell(
                r#"
        printf '\033]7501;state=working\007\033]7501;state=blocked:kind=question:id=child\007'
        read -r line
        printf '\033]7501;state=done\007'
        read -r line"#,
            ),
        )
        .unwrap();
    let change = events.until(&tab, |c| {
        matches!(
            c,
            Change::Reported {
                record: RecordId::Named(_),
                ..
            }
        )
    });
    let Change::Reported { record, report } = change else {
        unreachable!()
    };
    let snapshot = driver.reconcile().unwrap();
    let entry = &snapshot.tabs[&tab];
    assert_eq!(entry.group, "snapshot");
    assert!(entry.root_pid.is_some());
    assert_eq!(entry.records[&RecordId::Main].status, Status::Working);
    assert_eq!(entry.records[&record], report);
    assert_eq!(
        report.status,
        Status::Blocked {
            kind: "question".into()
        }
    );
    driver.enter(&tab).unwrap();
    let Change::Reported { report: done, .. } = events.until(&tab, |c| {
        matches!(
            c,
            Change::Reported {
                record: RecordId::Main,
                ..
            }
        )
    }) else {
        unreachable!()
    };
    assert_eq!(done.status, Status::Done);
    drop(events);
    let restart = RexDriver::new(&server.socket).with_known_tabs([tab.clone()]);
    let mut resumed = Stream::new(restart.events().unwrap());
    let snapshot = restart.reconcile().unwrap();
    let TabRead::Found { seq, records } = restart.program_status_records(&tab).unwrap() else {
        panic!("missing tab")
    };
    assert!(seq >= snapshot.seq && seq > 0);
    while resumed.seq < seq {
        resumed.next().unwrap();
    }
    assert_eq!(records, snapshot.tabs[&tab].records);
    assert_eq!(records[&RecordId::Main], done);
    assert_eq!(records[&record], report);
    drop(server);
    assert!(restart.program_status_records(&tab).is_err());
    assert!(resumed.next().is_err());
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn split_focus_and_input_reach_the_selected_pty() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let parent = driver.open("input", &shell("exec sleep 60")).unwrap();
    let output = server.socket.with_extension("bytes");
    let text = "two words 'quoted' $HOME 🦀";
    let mut launch = shell(
        r#"
        stty raw -echo
        printf '\033]7501;state=idle\007'
        exec dd bs=1 count="$COUNT" of="$OUTPUT" 2>/dev/null"#,
    );
    launch
        .env
        .insert("COUNT".into(), (text.len() + 3).to_string().into());
    launch
        .env
        .insert("OUTPUT".into(), output.clone().into_os_string());
    let pane = driver.split(&parent, &launch).unwrap();
    driver.focus(&parent).unwrap();
    events.until(&pane, |c| matches!(c, Change::Reported { .. }));
    driver.paste(&pane, text).unwrap();
    driver.enter(&pane).unwrap();
    driver.escape(&pane).unwrap();
    driver.ctrl_c(&pane).unwrap();
    let change = events.until(&pane, |c| matches!(c, Change::ChildExited { .. }));
    assert!(matches!(change, Change::ChildExited { exit_code: 0, .. }));
    assert_eq!(
        std::fs::read(output).unwrap(),
        format!("{text}\r\x1b\x03").as_bytes()
    );
    assert!(matches!(
        driver.program_status_records(&parent).unwrap(),
        TabRead::Found { .. }
    ));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn window_and_split_undo_preserve_identity_and_require_a_fresh_read() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let launch = shell("exec sleep 60");
    let anchor = driver.open("tabs", &launch).unwrap();
    let tab = driver.open("tabs", &launch).unwrap();
    let pane = driver.split(&anchor, &launch).unwrap();
    let (session, _) = ids(&anchor).unwrap();
    let mut app = Control::connect(&server.socket).unwrap();
    let attached = app
        .call("session.attach", json!({"session_id":session}))
        .unwrap();
    let locations = crate::wire::locations(session, attached.payload["view"].clone()).unwrap();
    let (_, block) = ids(&pane).unwrap();
    let before = driver.reconcile().unwrap();
    driver.focus(&anchor).unwrap();
    let TabRead::Found { seq, .. } = driver.program_status_records(&anchor).unwrap() else {
        panic!("missing anchor")
    };
    while events.seq < seq {
        assert!(
            events
                .next()
                .unwrap()
                .changes
                .iter()
                .all(|(_, change)| !matches!(change, Change::Hidden))
        );
    }
    for (id, method, args) in [
        (
            &tab,
            "session.close_window",
            json!({"session_id":session,"window_id":locations[&tab].window,"undoable":true}),
        ),
        (
            &pane,
            "block.close",
            json!({"session_id":session,"block_id":block,"undoable":true}),
        ),
    ] {
        app.call(method, args).unwrap();
        events.until(id, |c| matches!(c, Change::Hidden));
        let TabRead::NotFound { seq } = driver.program_status_records(id).unwrap() else {
            panic!("hidden tab found")
        };
        assert!(seq >= events.seq);
        app.call("client.undo_close", json!({})).unwrap();
        events.until(id, |c| matches!(c, Change::Returned));
        assert!(matches!(
            driver.program_status_records(id).unwrap(),
            TabRead::Found { .. }
        ));
        assert_eq!(
            driver.reconcile().unwrap().tabs[id].root_pid,
            before.tabs[id].root_pid
        );
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn close_during_disconnect_has_no_observed_exit_after_restart() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let subscription = driver.events().unwrap();
    let tab = driver.open("lost", &shell("exec sleep 60")).unwrap();
    let (session, block) = ids(&tab).unwrap();
    drop(subscription);
    let mut app = Control::connect(&server.socket).unwrap();
    app.call("session.attach", json!({"session_id":session}))
        .unwrap();
    app.call(
        "block.close",
        json!({"session_id":session,"block_id":block}),
    )
    .unwrap();
    let restarted = RexDriver::new(&server.socket).with_known_tabs([tab.clone()]);
    let mut events = Stream::new(restarted.events().unwrap());
    let snapshot = restarted.reconcile().unwrap();
    assert!(!snapshot.tabs.contains_key(&tab));
    let TabRead::NotFound { seq } = restarted.program_status_records(&tab).unwrap() else {
        panic!("closed tab visible")
    };
    assert!(seq >= snapshot.seq);
    while events.seq < seq {
        assert!(
            events
                .next()
                .unwrap()
                .changes
                .iter()
                .all(|(id, _)| id != &tab)
        );
    }
    // onod supplies the two boot IDs after its absence gate has cleared.
    assert_eq!(ExitReason::missing("a", "a"), ExitReason::Crashed);
    assert_eq!(ExitReason::missing("a", "b"), ExitReason::HostRebooted);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn focus_in_a_nonterminal_session_keeps_the_stream_contiguous() {
    let server = Server::start();
    let mut app = Control::connect(&server.socket).unwrap();
    let window = json!({"layout":{"block":{"flavor":"com.superlogical.onboarding.onboarding"}}});
    let created = app
        .call("session.create", json!({"initial_windows":[window,window]}))
        .unwrap();
    let session = &created.payload["session_id"];
    let windows = &created.payload["initial_windows"];
    let attached = app
        .call("session.attach", json!({"session_id":session}))
        .unwrap();
    let mut active = attached.payload["view"]["active_window_id"].clone();

    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let mut seq = driver.reconcile().unwrap().seq;
    for _ in 0..3 {
        let next = if active == windows[0]["window_id"] {
            1
        } else {
            0
        };
        active = windows[next]["window_id"].clone();
        app.call(
            "session.focus_window",
            json!({"session_id":session,"window_id":active}),
        )
        .unwrap();
        let snapshot = driver.reconcile().unwrap();
        assert!(snapshot.seq > seq, "focus must advance the event stream");
        assert!(snapshot.tabs.is_empty());
        seq = snapshot.seq;
        while events.seq < seq {
            assert!(events.next().unwrap().changes.is_empty());
        }
    }
}

/// Passes one connection on to Rex, until the client sends `method`. Then the
/// connection ends, before or after Rex has carried that request out.
fn cut_at(server: &Server, method: &'static str, reaches_rex: bool) -> std::path::PathBuf {
    use tungstenite::{Message, client::IntoClientRequest, handshake::server as ws};
    const HEADER: &str = "sec-websocket-protocol";
    let path = server.socket.with_file_name("proxy.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let rex = server.socket.clone();
    std::thread::spawn(move || {
        let (client, _) = listener.accept().unwrap();
        let mut client =
            tungstenite::accept_hdr(client, |request: &ws::Request, mut reply: ws::Response| {
                let protocol = request.headers()[HEADER].clone();
                reply.headers_mut().insert(HEADER, protocol);
                Ok(reply)
            })
            .unwrap();
        let mut request = "ws://rex/api/control".into_client_request().unwrap();
        let protocol = tungstenite::http::HeaderValue::from_static("rex.control.v1");
        request.headers_mut().insert(HEADER, protocol);
        let (mut rex, _) = tungstenite::client(request, UnixStream::connect(rex).unwrap()).unwrap();
        while let Ok(message) = client.read() {
            let Message::Text(text) = &message else {
                continue;
            };
            let asked: serde_json::Value = serde_json::from_str(text).unwrap();
            let last = asked["method"] == method;
            if last && !reaches_rex {
                break;
            }
            rex.send(message).unwrap();
            // Events come in between.
            loop {
                let answer = rex.read().unwrap();
                let Message::Text(text) = &answer else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(text).unwrap();
                if last && value["type"] != "event" {
                    return;
                }
                client.send(answer).unwrap();
                if value["type"] != "event" {
                    break;
                }
            }
        }
    });
    path
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_without_an_answer_is_told_apart_from_a_refused_one() {
    // What the proxy cuts, whether Rex still gets it, and whether that is a tab.
    for (method, reaches_rex, unanswered, tabs) in [
        ("session.create", false, false, 0),
        ("session.create", true, false, 0),
        ("session.attach", true, false, 0),
        ("session.new_window", false, true, 0),
        ("session.new_window", true, true, 1),
    ] {
        let what = format!("{method}, reaches Rex: {reaches_rex}");
        let server = Server::start();
        let driver = RexDriver::new(cut_at(&server, method, reaches_rex));
        let _events = driver.events().unwrap();
        let mut launch = shell("exec sleep 60");
        launch.mark = "ono the-session".into();
        let error = driver.open("group", &launch).unwrap_err();
        assert_eq!(
            matches!(error, OpenError::Unanswered(_)),
            unanswered,
            "{what}: {error:?}"
        );
        // Nothing gets out over a connection that has failed.
        let again = driver.open("group", &launch).unwrap_err();
        assert!(matches!(again, OpenError::Refused(_)), "{what}: {again:?}");

        let next = RexDriver::new(&server.socket);
        let _events = next.events().unwrap();
        let found = next.reconcile().unwrap().tabs;
        let marks: Vec<_> = found.values().map(|t| t.mark.as_str()).collect();
        assert_eq!(marks, vec!["ono the-session"; tabs], "{what}");
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_that_rex_refuses_leaves_nothing_behind() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let mut launch = shell("exec sleep 60");
    launch.mark = "too long ".repeat(20);
    let error = driver.open("group", &launch).unwrap_err();
    assert!(matches!(error, OpenError::Refused(_)), "{error:?}");
    let mut app = Control::connect(&server.socket).unwrap();
    let list = |app: &mut Control| app.call("session.list", json!({})).unwrap().payload;
    assert!(!list(&mut app).to_string().contains("session:"));
    // A session that others had already is not ours to remove.
    app.call("session.create", json!({"label":"group"}))
        .unwrap();
    driver.open("group", &launch).unwrap_err();
    assert!(list(&mut app).to_string().contains("session:"));
    launch.mark = "short".into();
    driver.open("group", &launch).unwrap();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_snapshot_tells_how_the_program_of_an_open_tab_ended() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let running = driver.open("exits", &shell("exec sleep 60")).unwrap();
    // Rex closes the tab if the program took a moment longer to fail.
    let (tab, change) = (0..20)
        .find_map(|_| {
            let tab = driver.open("exits", &shell("exit 7")).unwrap();
            let change = events.until(&tab, |c| matches!(c, Change::ChildExited { .. }));
            let kept = driver.reconcile().unwrap().tabs.contains_key(&tab);
            kept.then_some((tab, change))
        })
        .expect("Rex kept no tab");
    let tabs = driver.reconcile().unwrap().tabs;
    assert_eq!(tabs[&running].exit, None);
    let exit = tabs[&tab].exit.clone().unwrap();
    assert!(
        matches!(change, Change::ChildExited { exit_code, error }
            if exit_code == exit.exit_code && error == exit.error),
        "{exit:?}"
    );
    assert_eq!(exit.exit_code, 7);
}

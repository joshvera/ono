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
    Change, ExitReason, Launch, MuxDriver, MuxEvent, OpenError, OpenedAs, RecordId, RexDriver,
    RexEvents, Settled, Status, TabId, TabRead, control::Control, wire::ids,
};
use serde_json::json;
use std::{io, sync::mpsc, time::Duration};

fn shell(script: &str) -> Launch {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: "/tmp".into(),
        env: Default::default(),
        mark: format!("test {next}"),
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
    let launch = || shell("exec sleep 60");
    let anchor = driver.open("tabs", &launch()).unwrap();
    let tab = driver.open("tabs", &launch()).unwrap();
    let pane = driver.split(&anchor, &launch()).unwrap();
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

/// What the proxy does with the first request for `method`. Either way, its
/// client gets no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Before,
    After,
    /// Rex gets it only when the test says so.
    Hold,
}

/// Passes one connection on to Rex, up to that request.
fn cut_at(
    server: &Server,
    method: &'static str,
    cut: Cut,
) -> (std::path::PathBuf, mpsc::Sender<()>, mpsc::Receiver<String>) {
    use tungstenite::{Message, client::IntoClientRequest, handshake::server as ws};
    const HEADER: &str = "sec-websocket-protocol";
    let path = server.socket.with_file_name("proxy.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let rex = server.socket.clone();
    let (release, released) = mpsc::channel();
    let (tell, late_answer) = mpsc::channel();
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
        let mut client = Some(&mut client);
        while let Some(message) = client.as_mut().and_then(|c| c.read().ok()) {
            let Message::Text(text) = &message else {
                continue;
            };
            let asked: serde_json::Value = serde_json::from_str(text).unwrap();
            let last = asked["method"] == method;
            if last && cut == Cut::Before {
                return;
            }
            if last && cut == Cut::Hold {
                let client = client.take().unwrap();
                client.get_ref().shutdown(std::net::Shutdown::Both).unwrap();
                released.recv().unwrap();
            }
            rex.send(message).unwrap();
            // Events come in between.
            loop {
                let answer = rex.read().unwrap();
                let Message::Text(text) = &answer else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(text).unwrap();
                let is_event = value["type"] == "event";
                if last && !is_event {
                    let _ = tell.send(text.to_string());
                    return;
                }
                if let Some(client) = &mut client {
                    client.send(answer).unwrap();
                }
                if !is_event {
                    break;
                }
            }
        }
    });
    (path, release, late_answer)
}

fn marked(mark: &str) -> Launch {
    let mut launch = shell("exec sleep 60");
    launch.mark = mark.into();
    launch
}

fn proof(server: &Server) -> std::path::PathBuf {
    server.socket.with_file_name("proof")
}

/// Asks until there is an answer.
fn settled(server: &Server, driver: &RexDriver, mark: &str, opened_as: OpenedAs) -> Settled {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match driver.settle(mark, opened_as, &proof(server)) {
            Ok(settled) => return settled,
            Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn labels(server: &Server) -> Vec<String> {
    let mut app = Control::connect(&server.socket).unwrap();
    let sessions = app.call("session.attach_all", json!({"event_scope":"all"}));
    let sessions = sessions.unwrap().payload["sessions"].clone();
    let mut labels = vec![];
    for session in sessions.as_array().into_iter().flatten() {
        let id = session["session_id"].as_str().unwrap();
        let reply = app.call("session.attach", json!({"session_id":id}));
        let tabs = crate::wire::locations(id, reply.unwrap().payload["view"].clone()).unwrap();
        labels.extend(tabs.into_values().map(|t| t.label));
    }
    labels.sort();
    labels
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_without_an_answer_is_told_apart_from_a_refused_one_and_settled() {
    for (method, cut, unanswered, opened) in [
        ("session.create", Cut::Before, false, false),
        ("session.create", Cut::After, false, false),
        ("session.attach", Cut::After, false, false),
        ("session.new_window", Cut::Before, true, false),
        ("session.new_window", Cut::After, true, true),
    ] {
        let what = format!("{method}, cut {cut:?}");
        let server = Server::start();
        let (proxy, ..) = cut_at(&server, method, cut);
        let driver = RexDriver::new(proxy);
        let _events = driver.events().unwrap();
        let error = driver.open("group", &marked("m")).unwrap_err();
        assert_eq!(
            matches!(error, OpenError::Unanswered(_)),
            unanswered,
            "{what}: {error:?}"
        );
        // Nothing gets out over a connection that has failed.
        let again = driver.open("group", &marked("m")).unwrap_err();
        assert!(matches!(again, OpenError::Refused(_)), "{what}: {again:?}");

        assert_eq!(labels(&server), vec!["m"; usize::from(opened)], "{what}");
        let next = RexDriver::new(&server.socket);
        let _events = next.events().unwrap();
        // Asking twice changes nothing.
        for _ in 0..2 {
            let settled = settled(&server, &next, "m", OpenedAs::Tab);
            assert_eq!(matches!(settled, Settled::Opened(_)), opened, "{what}");
        }
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_that_reaches_rex_after_it_was_settled_opens_nothing() {
    for opened_as in [OpenedAs::Tab, OpenedAs::Split] {
        let server = Server::start();
        let next = RexDriver::new(&server.socket);
        let _events = next.events().unwrap();
        let beside = next.open("group", &marked("beside")).unwrap();
        let method = match opened_as {
            OpenedAs::Tab => "session.new_window",
            OpenedAs::Split => "session.new_split",
        };
        let (proxy, release, late_answer) = cut_at(&server, method, Cut::Hold);
        let driver = RexDriver::new(proxy);
        let _held = driver.events().unwrap();
        let error = match opened_as {
            OpenedAs::Tab => driver.open("group", &marked("m")).unwrap_err(),
            OpenedAs::Split => driver.split(&beside, &marked("m")).unwrap_err(),
        };
        assert!(matches!(error, OpenError::Unanswered(_)), "{error:?}");
        assert_eq!(settled(&server, &next, "m", opened_as), Settled::Never);
        release.send(()).unwrap();
        let answer = late_answer.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(answer.contains("block_ids"), "{answer}");
        assert!(!labels(&server).contains(&"m".to_owned()), "{opened_as:?}");
        assert_eq!(settled(&server, &next, "m", opened_as), Settled::Never);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_is_found_after_a_person_has_renamed_it_and_not_guessed_between_two() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let tab = driver.open("group", &marked("m")).unwrap();
    let pane = driver.split(&tab, &marked("n")).unwrap();
    let mut app = Control::connect(&server.socket).unwrap();
    let mut rename = |tab: &TabId, label: &str| {
        let (session, block) = ids(tab).unwrap();
        app.call("session.attach", json!({"session_id":session}))
            .unwrap();
        let args = json!({"session_id":session,"block_id":block,"label":label});
        app.call("session.set_block_label", args).unwrap();
    };
    // Not even that name makes it the placeholder.
    rename(&tab, "ono placeholder");
    rename(&pane, "mine too");
    let settle = |mark, opened_as| settled(&server, &driver, mark, opened_as);
    assert_eq!(settle("m", OpenedAs::Tab), Settled::Opened(tab.clone()));
    assert_eq!(settle("n", OpenedAs::Split), Settled::Opened(pane.clone()));
    rename(&tab, "same");
    rename(&pane, "same");
    assert_eq!(settle("same", OpenedAs::Tab), Settled::Ambiguous);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_that_undo_can_bring_back_is_not_taken_for_one_that_never_opened() {
    for (whole_session, opened_as) in [
        (true, OpenedAs::Tab),
        (false, OpenedAs::Tab),
        (false, OpenedAs::Split),
    ] {
        let server = Server::start();
        let driver = RexDriver::new(&server.socket);
        let _events = driver.events().unwrap();
        let beside = driver.open("group", &marked("beside")).unwrap();
        let tab = match opened_as {
            OpenedAs::Tab => driver.open("group", &marked("m")).unwrap(),
            OpenedAs::Split => driver.split(&beside, &marked("m")).unwrap(),
        };
        let (session, block) = ids(&tab).unwrap();
        let mut app = Control::connect(&server.socket).unwrap();
        app.call("session.attach", json!({"session_id":session}))
            .unwrap();
        let (method, mut args) = if whole_session {
            ("session.destroy", json!({"session_id":session}))
        } else {
            (
                "block.close",
                json!({"session_id":session,"block_id":block}),
            )
        };
        args["undoable"] = json!(true);
        app.call(method, args).unwrap();
        for _ in 0..20 {
            let early = driver.settle("m", opened_as, &proof(&server));
            assert!(early.is_err(), "{early:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        app.call("client.undo_close", json!({})).unwrap();
        assert_eq!(
            settled(&server, &driver, "m", opened_as),
            Settled::Opened(tab)
        );
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_renamed_placeholder_is_not_taken_for_the_tab() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    // One that has not proved itself yet, with a new name.
    let tab = driver.open("ono placeholder", &marked("m")).unwrap();
    let (session, block) = ids(&tab).unwrap();
    let mut app = Control::connect(&server.socket).unwrap();
    app.call("session.attach", json!({"session_id":session}))
        .unwrap();
    let args = json!({"session_id":session,"block_id":block,"label":"mine"});
    app.call("session.set_block_label", args).unwrap();
    // A proof of another block says nothing about this one either.
    std::fs::write(proof(&server), "block:other").unwrap();
    for _ in 0..3 {
        let early = driver.settle("m", OpenedAs::Tab, &proof(&server));
        assert!(early.is_err(), "{early:?}");
    }
    std::fs::write(proof(&server), block).unwrap();
    assert_eq!(
        driver.settle("m", OpenedAs::Tab, &proof(&server)).unwrap(),
        Settled::Never
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_placeholder_closes_by_itself() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    for (mark, opened_as) in [("m", OpenedAs::Tab), ("n", OpenedAs::Split)] {
        assert_eq!(settled(&server, &driver, mark, opened_as), Settled::Never);
        // It has to stay for long enough that every event stream sees it.
        assert!(labels(&server).contains(&"ono placeholder".to_owned()));
        std::thread::sleep(Duration::from_millis(500));
        assert!(labels(&server).contains(&"ono placeholder".to_owned()));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !labels(&server).is_empty() {
        assert!(std::time::Instant::now() < deadline, "it is still there");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_that_rex_refuses_is_final() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let error = driver
        .open("group", &marked(&"too long ".repeat(20)))
        .unwrap_err();
    assert!(matches!(error, OpenError::Refused(_)), "{error:?}");
    assert!(labels(&server).is_empty());
    // The session stays, and the next open uses it.
    driver.open("group", &marked("short")).unwrap();
    assert_eq!(labels(&server), ["short"]);
}

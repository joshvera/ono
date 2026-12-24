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
    Change, ExitReason, LabelError, Launch, MuxDriver, MuxEvent, OpenError, OpenedAs, RecordId,
    RexDriver, RexEvents, Status, TabId, TabRead, Tabs, WindowChange, WindowLabel,
    control::{Control, Reply},
    is_label,
    wire::ids,
};
use serde_json::json;
use std::{collections::BTreeMap, io, sync::mpsc, time::Duration};

fn shell(script: &str) -> Launch {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: "/tmp".into(),
        env: Default::default(),
        env_remove: Default::default(),
        key: format!("test {next}"),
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
        let tab = driver.open("exits", None, &shell(script)).unwrap();
        let change = events.until(&tab, |c| ExitReason::observed(c).is_some());
        assert_eq!(ExitReason::observed(&change), Some(reason), "{script}");
        assert!(
            matches!(change, Change::ChildExited{exit_code,ref error} if exit_code==code && error.as_deref()==expected),
            "{script}: {change:?} {expected:?}"
        );
    }
    let tab = driver.open("exits", None, &shell("exec sleep 60")).unwrap();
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
            None,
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
            Change::Reported { record, report, .. } => {
                assert!(report.updated_at > 0);
                reports.push((record, report.status));
            }
            Change::Removed { record, why } => removed.push((record, why)),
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
        removed.contains(&(Named("startup/hooks".into()), crate::Removal::ChildExited)),
        "{removed:?}"
    );
}

/// Once the shell has had the foreground for a moment, Rex takes away what a killed
/// program last reported, unless that was a status at rest.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn rex_removes_the_status_of_a_killed_program_that_was_at_work() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    for (state, removed) in [
        ("working", true),
        ("blocked:kind=permission", true),
        ("idle", false),
        ("done", false),
        ("error", false),
    ] {
        let script = format!(
            "set -m\n/bin/sh -c 'printf \"\\033]7501;state={state}\\007\"; sleep 0.3; kill -9 $$'\n\
             sleep 1\nprintf '\\033]7501;state=done:id=last\\007'\nexec sleep 60"
        );
        let tab = driver.open("killed", None, &shell(&script)).unwrap();
        let mut removals = vec![];
        loop {
            match events.until(&tab, |c| {
                matches!(c, Change::Reported { .. } | Change::Removed { .. })
            }) {
                Change::Removed { record, why } => removals.push((record, why)),
                Change::Reported { record, .. } if record != RecordId::Main => break,
                _ => {}
            }
        }
        let expected = removed.then_some((RecordId::Main, crate::Removal::ByRex));
        assert_eq!(removals, Vec::from_iter(expected), "{state}");
        driver.close(&tab).unwrap();
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_named_record_at_rest_outlasts_a_main_one_that_rex_removes() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let named = RecordId::Named("other".into());
    for (then, why) in [
        (
            r#"printf "\033]7501;state=clear\007""#,
            crate::Removal::Cleared,
        ),
        ("kill -9 $$", crate::Removal::ByRex),
    ] {
        let report = r"\033]7501;state=working\007\033]7501;state=done:id=other\007";
        let script =
            format!("set -m\n/bin/sh -c 'printf \"{report}\"; sleep 0.3; {then}'\nexec sleep 60");
        let tab = driver.open("named", None, &shell(&script)).unwrap();
        let removed = events.until(&tab, |c| matches!(c, Change::Removed { .. }));
        assert!(
            matches!(&removed, Change::Removed { record: RecordId::Main, why: w } if *w == why),
            "{removed:?}"
        );
        let read = driver.program_status_records(&tab).unwrap();
        let TabRead::Found { records, .. } = read else {
            panic!("{read:?}")
        };
        let left = (why == crate::Removal::ByRex).then_some(&named);
        assert_eq!(records.keys().collect::<Vec<_>>(), Vec::from_iter(left));
        driver.close(&tab).unwrap();
    }
}

/// Agents that follow each other in one shell. Rex keeps the report of one that was
/// killed until the next replaces it, and says nothing of that.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn each_report_names_the_process_that_made_it() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let agent = |state: &str, then: &str| {
        format!("/bin/sh -c 'printf \"\\033]7501;state={state}:app=claude-code\\007\"; {then}'\n")
    };
    let script = [
        "set -m\n".to_owned(),
        agent("working", "read -r line; kill -9 $$"),
        agent(
            "idle",
            "read -r line; printf \"\\033]7501;state=clear\\007\"; sleep 0.3",
        ),
        agent("done", "read -r line"),
        "exec sleep 60".to_owned(),
    ]
    .concat();
    let tab = driver.open("replaced", None, &shell(&script)).unwrap();
    let mut seen = vec![];
    let mut reporters = vec![];
    while reporters.len() < 3 {
        let change = events.until(&tab, |c| {
            matches!(c, Change::Reported { .. } | Change::Removed { .. })
        });
        let Change::Reported {
            record,
            report,
            reporter,
        } = change
        else {
            assert!(matches!(
                change,
                Change::Removed {
                    why: crate::Removal::Cleared,
                    ..
                }
            ));
            seen.push(None);
            continue;
        };
        seen.push(Some(report.status.clone()));
        reporters.push(reporter.expect("Rex names the process"));
        let read = driver.program_status_records(&tab).unwrap();
        let TabRead::Found { reporters: now, .. } = read else {
            panic!("{read:?}")
        };
        assert_eq!(now[&record], reporter);
        driver.enter(&tab).unwrap();
    }
    // The one that cleared its status did that itself.
    use Status::{Done, Idle, Working};
    assert_eq!(seen, [Some(Working), Some(Idle), None, Some(Done)]);
    reporters.dedup();
    assert_eq!(reporters.len(), 3, "each is a process of its own");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn startup_undo_reclose_needs_membership_or_a_stream_break() {
    let server = Server::start();
    let launcher = RexDriver::new(&server.socket);
    let subscription = launcher.events().unwrap();
    let tab = launcher
        .open("undo", None, &shell("exec sleep 60"))
        .unwrap();
    drop(subscription);
    let (session, _) = ids(&tab).unwrap();
    let mut app = undoing(&server);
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
            None,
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
    let Change::Reported { record, report, .. } = change else {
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
    let TabRead::Found { seq, records, .. } = restart.program_status_records(&tab).unwrap() else {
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
    let parent = driver.open("input", None, &shell("exec sleep 60")).unwrap();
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
    driver.send(&pane, text).unwrap();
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
fn a_screen_has_its_styles_and_cursor_and_keys_that_delete_arrive_together() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let output = server.socket.with_extension("keys");
    let mut launch = shell(
        r#"
        stty raw -echo
        printf 'plain \033[2mdim\033[0m\r\nbelow\033[1;3H'
        printf '\033]7501;state=idle\007'
        exec dd bs=1 count=129 of="$OUTPUT" 2>/dev/null"#,
    );
    launch
        .env
        .insert("OUTPUT".into(), output.clone().into_os_string());
    let pane = driver.open("screen", None, &launch).unwrap();
    events.until(&pane, |c| matches!(c, Change::Reported { .. }));
    let screen = driver.screen(&pane).unwrap();
    assert!(
        screen.contains("plain ") && screen.contains("below"),
        "{screen:?}"
    );
    assert!(
        screen.contains("\x1b[2m") || screen.contains(";2m"),
        "{screen:?}"
    );
    assert!(screen.contains("\x1b[1;3H"), "{screen:?}");
    driver.delete_text(&pane).unwrap();
    events.until(&pane, |c| matches!(c, Change::ChildExited { .. }));
    let mut keys = [[0x0b; 64], [0x15; 64]].concat();
    keys.push(0x7f);
    assert_eq!(std::fs::read(output).unwrap(), keys);
}

/// A client that closes tabs so that it can undo that, which later revisions do not offer.
fn undoing(server: &Server) -> Control {
    Control::connect_with(&server.socket, 31).unwrap()
}

/// The cursor's row counts from the top of the live screen, so the rows have to as well.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_screen_leaves_out_what_has_scrolled_away() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let launch = shell(
        r#"
        i=0
        while [ $i -lt 200 ]; do i=$((i + 1)); printf 'row %s.\r\n' $i; done
        printf 'last\033]7501;state=idle\007'
        exec sleep 60"#,
    );
    let pane = driver.open("scrolled", None, &launch).unwrap();
    events.until(&pane, |c| matches!(c, Change::Reported { .. }));
    let screen = driver.screen(&pane).unwrap();
    assert!(!screen.contains("row 1."), "{screen:?}");
    let rows: Vec<_> = screen.split("\r\n").collect();
    let last = rows.iter().position(|row| row.contains("last")).unwrap();
    let cursor = format!("\x1b[{};5H", last + 1);
    assert!(screen.contains(&cursor), "{cursor:?} in {screen:?}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn window_and_split_undo_preserve_identity_and_require_a_fresh_read() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let launch = || shell("exec sleep 60");
    let anchor = driver.open("tabs", None, &launch()).unwrap();
    let tab = driver.open("tabs", None, &launch()).unwrap();
    let pane = driver.split(&anchor, &launch()).unwrap();
    let (session, _) = ids(&anchor).unwrap();
    let mut app = undoing(&server);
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

/// A client that comes while a tab is in no window hears when it gets one.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_that_was_in_no_window_at_first_is_reported_once_it_gets_one() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let launch = || shell("exec sleep 60");
    let tabs = [(); 2].map(|()| driver.open("tabs", None, &launch()).unwrap());
    let [detached, other] = &tabs;
    let mut app = person(&server, detached);
    let (session, block) = ids(detached).unwrap();
    let args = json!({"session_id":session,"block_id":block});
    app.call("session.detach_block", args).unwrap();
    events.until(detached, |c| matches!(c, Change::Hidden));

    let later = RexDriver::new(&server.socket).with_known_tabs(tabs.iter().cloned());
    let mut later_events = Stream::new(later.events().unwrap());
    assert_eq!(later.window(detached).unwrap(), None);
    let args = json!({"session_id":session,"block_id":block,"anchor_block_id":other.block()});
    app.call("session.move_block", args).unwrap();
    let end = later.tabs().unwrap().seq;
    let mut moved = Vec::new();
    while later_events.seq < end {
        moved.extend(later_events.next().unwrap().windows);
    }
    assert_eq!(moved, [WindowChange::Moved(detached.clone())]);
}

/// Otherwise no wait for a missing tab would ever end in a session that is in use.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_missing_tab_is_not_reported_again_whenever_the_focus_changes() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let launch = || shell("exec sleep 60");
    let tabs = [(); 3].map(|()| driver.open("tabs", None, &launch()).unwrap());
    let [hidden, others @ ..] = &tabs;
    let mut app = person(&server, hidden);
    let (session, block) = ids(hidden).unwrap();
    let args = json!({"session_id":session,"block_id":block,"undoable":true});
    app.call("block.close", args).unwrap();
    events.until(hidden, |c| matches!(c, Change::Hidden));
    // As after a restart of onod.
    let restarted = RexDriver::new(&server.socket).with_known_tabs(tabs.iter().cloned());
    let mut restarted_events = Stream::new(restarted.events().unwrap());
    for (driver, events) in [(&driver, &mut events), (&restarted, &mut restarted_events)] {
        // The rest of the close.
        let mut end = driver.tabs().unwrap().seq;
        while events.seq < end {
            events.next().unwrap();
        }
        for other in others.iter().chain(others) {
            driver.focus(other).unwrap();
        }
        end = driver.tabs().unwrap().seq;
        assert!(end > events.seq, "the focus never changed");
        while events.seq < end {
            for (tab, change) in events.next().unwrap().changes {
                assert!(tab != *hidden, "{change:?}");
            }
        }
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn close_during_disconnect_has_no_observed_exit_after_restart() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let subscription = driver.events().unwrap();
    let tab = driver.open("lost", None, &shell("exec sleep 60")).unwrap();
    let (session, block) = ids(&tab).unwrap();
    drop(subscription);
    let mut app = undoing(&server);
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
    let mut app = undoing(&server);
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

fn keyed(key: &str) -> Launch {
    let mut launch = shell("while :; do sleep 60; done");
    launch.key = key.into();
    launch
}

/// Every tab with its label, seen by another client. Placeholders have theirs.
fn labels(server: &Server) -> BTreeMap<TabId, String> {
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    listed(&driver).labels
}

fn listed(driver: &RexDriver) -> Tabs {
    loop {
        match driver.tabs() {
            Ok(tabs) => return tabs,
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::Interrupted, "{e}"),
        }
    }
}

const PLACEHOLDER: &str = "ono placeholder";

fn agents(server: &Server) -> usize {
    let labels = labels(server);
    labels.values().filter(|l| *l != PLACEHOLDER).count()
}

/// Another client, attached to the tab's session.
fn person(server: &Server, tab: &TabId) -> Control {
    let mut app = undoing(server);
    let session = ids(tab).unwrap().0;
    app.call("session.attach", json!({"session_id":session}))
        .unwrap();
    app
}

fn window_of(app: &mut Control, tab: &TabId) -> serde_json::Value {
    let (session, block) = ids(tab).unwrap();
    let args = json!({"session_id":session});
    let reply = app.call("session.list_blocks", args).unwrap();
    let blocks = reply.payload["blocks"].as_array().unwrap();
    let found = blocks.iter().find(|b| b["block_id"] == block).unwrap();
    found["window_id"].clone()
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_without_an_answer_is_told_apart_from_a_refused_one() {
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
        let error = driver.open("group", None, &keyed("k")).unwrap_err();
        assert_eq!(
            matches!(error, OpenError::Unanswered(_)),
            unanswered,
            "{what}: {error:?}"
        );
        // Nothing gets out over a connection that has failed.
        let again = driver.open("group", None, &keyed("k")).unwrap_err();
        assert!(matches!(again, OpenError::Refused(_)), "{what}: {again:?}");

        let before = labels(&server);
        assert_eq!(before.len(), usize::from(opened), "{what}");
        let next = RexDriver::new(&server.socket);
        let _events = next.events().unwrap();
        let ask = || next.reopen("k", OpenedAs::Tab, &keyed("")).unwrap();
        let block = ask();
        let found = before.keys().any(|tab| tab.block() == block);
        assert_eq!(found, opened, "{what}");
        // Asking twice changes nothing.
        assert_eq!(ask(), block, "{what}");
        assert_eq!(labels(&server).len(), 1, "{what}");
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_that_reaches_rex_after_a_placeholder_opens_nothing() {
    for opened_as in [OpenedAs::Tab, OpenedAs::Split] {
        let server = Server::start();
        let next = RexDriver::new(&server.socket);
        let _events = next.events().unwrap();
        let beside = next.open("group", None, &keyed("beside")).unwrap();
        let method = match opened_as {
            OpenedAs::Tab => "session.new_window",
            OpenedAs::Split => "session.new_split",
        };
        let (proxy, release, late_answer) = cut_at(&server, method, Cut::Hold);
        let driver = RexDriver::new(proxy);
        let _held = driver.events().unwrap();
        let error = match opened_as {
            OpenedAs::Tab => driver.open("group", None, &keyed("k")).unwrap_err(),
            OpenedAs::Split => driver.split(&beside, &keyed("k")).unwrap_err(),
        };
        assert!(matches!(error, OpenError::Unanswered(_)), "{error:?}");
        let block = next.reopen("k", opened_as, &keyed("")).unwrap();
        release.send(()).unwrap();
        let answer = late_answer.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(answer.contains(&block), "{answer}");
        assert_eq!(agents(&server), 1, "only the one beside: {opened_as:?}");
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_key_gives_its_tab_whatever_a_person_did_to_it() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let beside = driver.open("group", None, &keyed("beside")).unwrap();
    let tab = driver.open("group", None, &keyed("k")).unwrap();
    let pane = driver.split(&beside, &keyed("k")).unwrap();
    let (session, block) = ids(&tab).unwrap();
    let mut app = person(&server, &tab);
    let ask = |opened_as| driver.reopen("k", opened_as, &keyed("")).unwrap();
    let both = |what: &str| {
        assert_eq!(ask(OpenedAs::Tab), tab.block(), "{what}");
        assert_eq!(ask(OpenedAs::Split), pane.block(), "{what}");
        let mut listed = listed(&driver).labels;
        listed.retain(|tab, _| tab.block() == block);
        listed.into_iter().next()
    };

    let args = json!({"session_id":session,"block_id":block,"label":PLACEHOLDER});
    app.call("session.set_block_label", args).unwrap();
    assert_eq!(both("renamed"), Some((tab.clone(), PLACEHOLDER.to_owned())));
    let program = driver.program(&tab).unwrap().unwrap();
    assert_ne!(program.name, "rex", "it has been there for a while");
    assert_eq!(program.cwd.unwrap().file_name().unwrap(), "tmp");

    let to = app.call("session.create", json!({"label":"elsewhere"}));
    let to = to.unwrap().payload["session_id"].clone();
    let window = window_of(&mut app, &tab);
    let args = json!({"session_id":session,"window_id":window,"to_session_id":to});
    app.call("session.transfer_window", args).unwrap();
    let (moved, _) = both("moved").unwrap();
    assert_ne!(moved, tab);
    assert_eq!(ids(&moved).unwrap().0, to);
    let read = driver.program_status_records(&tab).unwrap();
    assert!(
        matches!(&read, TabRead::Found { tab, .. } if *tab == moved),
        "looked for where it was: {read:?}"
    );

    let mut app = person(&server, &moved);
    let args = json!({"session_id":to,"block_id":block});
    app.call("session.detach_block", args.clone()).unwrap();
    assert_eq!(both("detached").unwrap().0, moved);
    assert!(driver.program(&moved).unwrap().is_some());
    let read = driver.program_status_records(&moved).unwrap();
    assert!(matches!(read, TabRead::Found { .. }), "detached: {read:?}");
    assert!(driver.reconcile().unwrap().tabs.contains_key(&moved));

    let args = json!({"session_id":to,"block_id":block,"undoable":true});
    app.call("block.close", args).unwrap();
    assert_eq!(both("hidden"), None);
    let read = driver.program_status_records(&moved).unwrap();
    assert!(matches!(read, TabRead::NotFound { .. }), "hidden: {read:?}");
}

/// While it moves, a tab can be in no session. The events have to tell.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_list_that_lacks_a_moving_tab_is_followed_by_its_return() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let tab = driver.open("one", None, &keyed("k")).unwrap();
    let other = driver.open("two", None, &keyed("other")).unwrap();
    let mut app = person(&server, &tab);
    let homes = [&tab, &other].map(|t| ids(t).unwrap().0.to_owned());
    app.call("session.attach", json!({"session_id":homes[1]}))
        .unwrap();
    let window = window_of(&mut app, &tab);
    let (mut found, mut missing, mut again) = (0, 0, 0);
    for round in 0..300 {
        let (from, to) = (&homes[round % 2], &homes[(round + 1) % 2]);
        let args = json!({"session_id":from,"window_id":window,"to_session_id":to});
        let listed_during = std::thread::scope(|scope| {
            scope.spawn(|| {
                // Hits another moment of the list each time.
                std::thread::sleep(Duration::from_micros(round as u64 * 37 % 1500));
                app.call("session.transfer_window", args).unwrap();
                while app.since(0).next().is_some() {
                    app.poll().unwrap();
                }
            });
            driver.tabs()
        });
        let lacking = match listed_during {
            Ok(tabs) if tabs.labels.keys().any(|t| t.block() == tab.block()) => {
                found += 1;
                None
            }
            Ok(tabs) => {
                missing += 1;
                Some(tabs.seq)
            }
            Err(e) => {
                assert_eq!(e.kind(), io::ErrorKind::Interrupted, "{e}");
                again += 1;
                None
            }
        };
        let end = listed(&driver).seq;
        let mut returned = 0;
        while events.seq < end {
            let event = events.next().unwrap();
            let mut changes = event.changes.iter();
            if changes.any(|(t, c)| t.block() == tab.block() && matches!(c, Change::Returned)) {
                returned = event.seq;
            }
        }
        assert!(lacking.is_none_or(|seq| returned > seq), "round {round}");
    }
    assert!(
        found > 0 && missing + again > 0,
        "{found} found, {missing} missing, {again} again"
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn another_instance_has_forgotten_the_keys_but_not_the_tabs() {
    let mut server = Server::start_to_restore();
    let connect = || {
        let driver = RexDriver::new(&server.socket);
        let events = driver.events().unwrap();
        let instance = driver.instance().unwrap();
        (driver, events, instance)
    };
    let (driver, _events, first) = connect();
    let tab = driver.open("group", None, &keyed("k")).unwrap();
    assert_eq!(connect().2, first);
    server.restart();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    assert_ne!(driver.instance().unwrap(), first);
    assert!(listed(&driver).labels.contains_key(&tab));
    let block = driver.reopen("k", OpenedAs::Tab, &keyed("")).unwrap();
    assert_ne!(block, tab.block());
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_that_rex_refuses_is_final() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let error = driver
        .open("group", None, &keyed(&"too long".repeat(20)))
        .unwrap_err();
    assert!(matches!(error, OpenError::Refused(_)), "{error:?}");
    assert!(labels(&server).is_empty());
    // The session stays, and the next open uses it.
    driver.open("group", None, &keyed("short")).unwrap();
    assert_eq!(agents(&server), 1);
}

// ─── What windows are called ─────────────────────────────────────────────────

/// Sets a window's label as a person would, and returns its revision.
fn rename(app: &mut Control, at: &WindowLabel, label: &str) -> u64 {
    let args = json!({"session_id":at.session,"window_id":at.window,"label":label});
    let reply = app.call("session.set_window_label", args).unwrap();
    reply.payload["revision"].as_u64().unwrap()
}

/// What the events up to the one with this revision say of windows.
fn told(events: &mut Stream, revision: u64) -> Vec<WindowChange> {
    let mut all = Vec::new();
    loop {
        for change in events.next().unwrap().windows {
            let last = matches!(&change, WindowChange::Labeled(at) if at.revision == revision);
            all.push(change);
            if last {
                return all;
            }
        }
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_window_has_its_label_from_the_start_and_nobody_is_told_of_a_rename() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let named = driver
        .open("group", Some("🔥 Fix login"), &keyed("a"))
        .unwrap();
    let plain = driver.open("group", None, &keyed("b")).unwrap();
    let pane = driver.split(&named, &keyed("c")).unwrap();
    let of = |tab| driver.window(tab).unwrap().unwrap();
    assert_eq!(of(&named).label.as_deref(), Some("🔥 Fix login"));
    assert_eq!(of(&plain).label, None);
    assert_eq!(of(&pane), of(&named), "a split is in the same window");
    // The label of the block is another one, and stays as it was.
    let blocks = listed(&driver).labels;
    assert_eq!(blocks[&named], blocks[&plain]);
    let end = listed(&driver).seq;
    while events.seq < end {
        assert_eq!(events.next().unwrap().windows, []);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_answer_tells_its_own_label_from_everybody_elses() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let tab = driver.open("group", None, &keyed("a")).unwrap();
    let other = driver.open("other", None, &keyed("b")).unwrap();
    let at = driver.window(&tab).unwrap().unwrap();
    let mut app = person(&server, &tab);
    let as_event = |label: Option<&str>, revision| {
        WindowChange::Labeled(WindowLabel {
            label: label.map(str::to_owned),
            revision,
            ..at.clone()
        })
    };
    let theirs = rename(&mut app, &at, "Theirs");
    assert_eq!(
        told(&mut events, theirs),
        [as_event(Some("Theirs"), theirs)]
    );
    let ours = driver.label(&at.session, &at.window, Some("Ours")).unwrap();
    assert!(ours > theirs);
    assert_eq!(told(&mut events, ours), [as_event(Some("Ours"), ours)]);
    // The same again is no change, and no event.
    assert_eq!(
        driver.label(&at.session, &at.window, Some("Ours")).unwrap(),
        ours
    );
    let cleared = driver.label(&at.session, &at.window, None).unwrap();
    assert_eq!(told(&mut events, cleared), [as_event(None, cleared)]);
    let read = driver.window(&tab).unwrap().unwrap();
    assert_eq!((read.label, read.revision), (None, cleared));

    // Whatever comes from blocks and other sessions in between, each has its own.
    let there = driver.window(&other).unwrap().unwrap();
    let mut app_there = person(&server, &other);
    let mut expected = Vec::new();
    for n in 0..20 {
        let label = format!("n{n}");
        let args = json!({"session_id":at.session,"block_id":ids(&tab).unwrap().1,"label":label});
        app.call("session.set_block_label", args).unwrap();
        rename(&mut app_there, &there, &label);
        let revision = rename(&mut app, &at, &label);
        expected.push(as_event(Some(&label), revision));
    }
    let WindowChange::Labeled(last) = &expected[19] else {
        unreachable!()
    };
    let mut here = told(&mut events, last.revision);
    here.retain(|c| matches!(c, WindowChange::Labeled(w) if w.session == at.session));
    assert_eq!(here, expected);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn labels_whose_revision_is_open_are_read_and_no_others() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let tab = driver.open("group", Some("now"), &keyed("a")).unwrap();
    let at = driver.window(&tab).unwrap().unwrap();
    let session_event = |kind: &str, payload: serde_json::Value| {
        let event = json!({"type":kind,"payload":payload});
        json!({"type":"session_event","payload":{"session_id":at.session,"event":event}})
    };
    let labeled = |label: &str| {
        let payload = json!({"window_id":at.window,"label":label});
        session_event("window_label_changed", payload)
    };
    let viewed = |revision| session_event("session_view_changed", json!({"revision":revision}));
    // What came of these events, and how often that asked Rex.
    let take = |payloads: Vec<serde_json::Value>| {
        driver
            .connected(|c| {
                let before = c.control.request;
                let mut windows = Vec::new();
                for payload in payloads {
                    windows.extend(c.translate(Reply { seq: 0, payload })?.windows);
                }
                Ok((windows, c.control.request - before))
            })
            .unwrap()
    };
    let with = |label: &str, revision| {
        WindowChange::Labeled(WindowLabel {
            label: Some(label.into()),
            revision,
            ..at.clone()
        })
    };
    // A change of the view is always read, for the sake of hidden tabs.
    let burst = (90..110).flat_map(|n| [labeled(&n.to_string()), viewed(n)]);
    let expected: Vec<_> = (90..110).map(|n| with(&n.to_string(), n)).collect();
    assert_eq!(take(burst.collect()), (expected, 20));
    // Which of the two has revision 7 is open. One read tells of both.
    let twice = vec![labeled("a"), labeled("b"), viewed(7), viewed(8)];
    assert_eq!(take(twice), (vec![with("now", at.revision)], 3));
    // The session has gone before the revision came.
    let end = json!({"type":"session_destroyed","payload":{"session_id":at.session}});
    let (windows, _) = take(vec![labeled("a"), end, viewed(9)]);
    let is_label = |change: &WindowChange| matches!(change, WindowChange::Labeled(_));
    assert!(!windows.iter().any(is_label), "{windows:?}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_tab_is_told_with_its_new_window() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let mut events = Stream::new(driver.events().unwrap());
    let tab = driver.open("group", Some("first"), &keyed("a")).unwrap();
    let pane = driver.split(&tab, &keyed("b")).unwrap();
    let first = driver.window(&pane).unwrap().unwrap();
    let other = driver.open("group", Some("second"), &keyed("c")).unwrap();
    let mut app = person(&server, &tab);
    let moved = |events: &mut Stream| {
        let end = listed(&driver).seq;
        let mut tabs = Vec::new();
        while events.seq < end {
            let event = events.next().unwrap();
            let returned = event.changes.into_iter();
            tabs.extend(returned.filter_map(|(tab, change)| {
                matches!(change, Change::Returned).then(|| tab.block().to_owned())
            }));
            tabs.extend(event.windows.into_iter().filter_map(|change| match change {
                WindowChange::Moved(tab) => Some(tab.block().to_owned()),
                WindowChange::Labeled(_) => None,
            }));
        }
        tabs.dedup();
        tabs
    };
    moved(&mut events);
    let (session, block) = ids(&pane).unwrap();
    let args = json!({"session_id":session,"block_id":block,"anchor_block_id":other.block(),
        "direction":"horizontal","side":"after"});
    app.call("session.move_block", args).unwrap();
    assert_eq!(moved(&mut events), [block]);
    let second = driver.window(&pane).unwrap().unwrap();
    assert_eq!(second, driver.window(&other).unwrap().unwrap());
    assert_eq!(second.label.as_deref(), Some("second"));
    assert_eq!(driver.window(&tab).unwrap().unwrap().window, first.window);

    // A window takes its label along to another session, which counts for itself.
    let to = app
        .call("session.create", json!({"label":"elsewhere"}))
        .unwrap();
    let to = to.payload["session_id"].clone();
    let args = json!({"session_id":session,"window_id":first.window,"to_session_id":to});
    app.call("session.transfer_window", args).unwrap();
    assert!(moved(&mut events).contains(&tab.block().to_owned()));
    let there = driver.window(&tab).unwrap().unwrap();
    assert_eq!((&there.window, &there.label), (&first.window, &first.label));
    assert_eq!(there.session, to);
    // Asked for where it was, the window is not there.
    let late = driver.label(&first.session, &first.window, Some("late"));
    assert!(matches!(late, Err(LabelError::Refused(_))), "{late:?}");

    let args = json!({"session_id":to,"block_id":tab.block(),"undoable":true});
    let mut app = person(&server, &there_tab(&there, &tab));
    app.call("block.close", args).unwrap();
    assert_eq!(driver.window(&tab).unwrap(), None, "it is hidden");
}

fn there_tab(at: &WindowLabel, tab: &TabId) -> TabId {
    TabId(format!("{}/{}", at.session, tab.block()))
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn is_label_knows_what_rex_takes_as_it_stands() {
    let server = Server::start();
    let driver = RexDriver::new(&server.socket);
    let _events = driver.events().unwrap();
    let tab = driver.open("group", None, &keyed("a")).unwrap();
    let at = driver.window(&tab).unwrap().unwrap();
    let long = "é".repeat(128);
    for good in ["x", "a  b", "🔥 Fix login", long.as_str()] {
        assert!(is_label(good), "{good}");
        driver.label(&at.session, &at.window, Some(good)).unwrap();
        let read = driver.window(&tab).unwrap().unwrap();
        assert_eq!(read.label.as_deref(), Some(good));
    }
    let too_long = "é".repeat(129);
    for (n, bad) in ["a\tb", "a\x7fb", "a\u{85}b", too_long.as_str()]
        .into_iter()
        .enumerate()
    {
        assert!(!is_label(bad), "{bad:?}");
        let refused = driver.label(&at.session, &at.window, Some(bad));
        assert!(
            matches!(refused, Err(LabelError::BadLabel(_))),
            "{refused:?}"
        );
        let refused = driver.open("group", Some(bad), &keyed(&format!("bad {n}")));
        assert!(matches!(refused, Err(OpenError::Refused(_))), "{refused:?}");
    }
    for changed in ["", " ", " x", "x "] {
        assert!(!is_label(changed), "{changed:?}");
    }
}

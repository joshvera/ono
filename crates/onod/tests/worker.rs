//! The connection to the worker, against one that a test scripts: gaps, refusals and
//! takeovers, which the real one shows only when something has gone wrong.
//! `crates/ono/tests/cloud.rs` has the real one.
mod common;
#[path = "common/machine.rs"]
mod machine;
use common::*;
use machine::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::{Change, RecordId, Status, WindowLabel};
use onod::process::ProcessIdentity;
use onod::{
    decision::{Decision, Source},
    delivery::{Adoption, Conversation, Sighting},
    ipc,
    names::{Era, Names, Now},
    worker::{WorkerStatus, link::Link},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs,
    io::Write,
    net::TcpStream,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{Request, Response},
    protocol::{CloseFrame, frame::coding::CloseCode},
};

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum Said {
    Report(HostReport),
    Own(Own),
}
#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Own {
    Event {
        event: Event,
    },
    Reply {
        key: Unresolved,
        result: DeliveryResult,
    },
    Unresolved {
        key: Unresolved,
    },
    Adopt {
        request: String,
        session: String,
        name: Option<String>,
        emoji: Option<String>,
    },
    AskUnresolved {
        request: String,
        session: String,
    },
    Decide {
        request: String,
        decision: Decision,
    },
}

impl Machine {
    /// The next connection, which has to bring this token.
    fn accept(&self, token: &str) -> Worker {
        let expected = format!("Bearer {token}");
        #[allow(clippy::result_large_err)]
        let check = |request: &Request, response: Response| {
            assert_eq!(request.uri(), "/api/hosts/mac/ws");
            assert_eq!(request.headers()["authorization"], expected);
            // Without it the worker refuses to open an agent with an effort.
            assert_eq!(
                request.headers()["ono-features"],
                "effort,names,recovery,adopt"
            );
            Ok(response)
        };
        Worker(tungstenite::accept_hdr(self.knock(), check).unwrap())
    }
}

struct Worker(WebSocket<TcpStream>);
impl Worker {
    fn say(&mut self, message: &serde_json::Value) {
        self.0.send(Message::text(message.to_string())).unwrap();
    }
    fn hear(&mut self) -> Said {
        let message = self.0.read().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }
    fn holds(&mut self) -> Vec<ActiveHold> {
        match self.hear() {
            Said::Report(HostReport::TabHolds { host, holds }) => {
                assert_eq!(host, "mac");
                holds
            }
            other => panic!("expected the holds first: {other:?}"),
        }
    }
    /// Says what this worker knows, and hears the refusals if it knows of them.
    fn hello(&mut self, features: &[&str]) -> Vec<String> {
        self.say(&json!({"type": "hello", "features": features, "adopted": []}));
        if !features.contains(&"recovery") {
            return vec![];
        }
        match self.hear() {
            Said::Report(HostReport::ComposerRefusals { host, sessions }) => {
                assert_eq!(host, "mac");
                sessions
            }
            other => panic!("expected the refusals: {other:?}"),
        }
    }
    fn event(&mut self) -> Event {
        match self.hear() {
            Said::Own(Own::Event { event }) => event,
            other => panic!("expected an event: {other:?}"),
        }
    }
    fn sequences(&mut self, count: usize) -> Vec<u32> {
        (0..count).map(|_| self.event().sequence).collect()
    }
    fn ack(&mut self, event: &Event) {
        self.say(&json!({"type": "ack_event", "session": event.session, "id": event.id}));
    }
    fn refuse(&mut self, id: &str, error: &serde_json::Value) {
        self.say(&json!({"type": "refused", "session": "s", "id": id, "error": error}));
    }
    /// Everything before this has been handled, and nothing else was said.
    fn nothing_more(&mut self) {
        let key = Unresolved {
            message: "m".into(),
            session: "nobody".into(),
            attempt: "a".into(),
        };
        self.confirm(key);
    }
    /// The tab's gate is closed.
    fn confirm(&mut self, key: Unresolved) {
        self.say(&json!({"type": "confirm", "key": key}));
        let gate_open = false;
        let answer = HostReport::Confirmed { key, gate_open };
        assert_eq!(self.hear(), Said::Report(answer));
    }
}

/// Four events and a hold: ready, working, turn ended, and working again.
fn busy() -> Host {
    let mut host = Host::new(Harness::Claude);
    host.report(Status::Idle);
    host.report(Status::Working);
    host.report(Status::Done);
    host.report(Status::Working);
    host.report(Status::Idle);
    assert!(host.s().hold().is_some());
    host
}

#[test]
fn every_connection_starts_with_the_holds_then_all_that_nobody_acknowledged() {
    let host = busy();
    let logged: Vec<_> = host.s().events().iter().cloned().collect();
    let mut machine = Machine::linked(Some(host));
    let mut worker = machine.accept(TOKEN);
    assert!(matches!(&worker.holds()[..], [ActiveHold::Held { key }] if key.session == "s"));
    let heard: Vec<_> = (0..logged.len()).map(|_| worker.event()).collect();
    assert_eq!(heard, logged);
    machine.until(
        "connection",
        |s| matches!(s, WorkerStatus::Connected { host, .. } if host == "mac"),
    );

    // An acknowledgement out of order takes nothing.
    worker.ack(&logged[2]);
    worker.ack(&logged[0]);
    worker.nothing_more();
    drop(worker);
    let mut worker = machine.accept(TOKEN);
    assert_eq!(worker.holds().len(), 1);
    let heard: Vec<_> = (1..logged.len()).map(|_| worker.event()).collect();
    assert_eq!(heard, logged[1..]);
    for event in &heard {
        worker.ack(event);
    }
    worker.nothing_more();

    // Also when onod itself starts again.
    machine.daemon = None;
    machine.start();
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.nothing_more();
}

#[test]
fn a_rename_is_told_only_to_a_worker_that_knows_of_names_until_it_is_taken() {
    let mut host = Host::new(Harness::Claude);
    let era = Era {
        instance: "rex".into(),
        boot: "boot".into(),
    };
    let now = Now {
        awake_ms: 0,
        era: &era,
    };
    let at = |label: &str, revision| WindowLabel {
        session: "session".into(),
        window: "window".into(),
        label: Some(label.into()),
        revision,
    };
    let rename = |names: &mut Names| {
        *names = Names::opened(Some("Old".into()), false);
        names.found(Some(at("Old", 1)), false, now);
        names.labeled(&at("Mine", 2), now);
    };
    host.log.names("s", rename).unwrap();
    let machine = Machine::linked(Some(host));
    let renamed = Said::Report(HostReport::Renamed {
        session: "s".into(),
        count: 1,
        label: Some("Mine".into()),
    });
    let hello = |features: &[&str]| json!({"type":"hello","features":features,"adopted":[]});

    // An older worker says no hello, and would drop the connection over the report.
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.nothing_more();
    drop(worker);
    for features in [&["effort"][..], &["effort", "names"]] {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        worker.say(&hello(features));
        if features.contains(&"names") {
            assert_eq!(worker.hear(), renamed);
        }
        worker.nothing_more();
    }

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.say(&hello(&["names"]));
    assert_eq!(worker.hear(), renamed);
    // One from before it was taken, and one for an agent that is not here.
    for (session, taken) in [("s", 0), ("nobody", 0), ("s", 1)] {
        let name = json!({"type":"name","session":session,"label":"Mine","taken":taken});
        worker.say(&name);
    }
    worker.nothing_more();
    drop(worker);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.say(&hello(&["names"]));
    worker.nothing_more();
}

/// The rest is in `worker::activity`: here are the real file and the real connection.
#[test]
fn a_worker_that_knows_of_activity_hears_on_each_connection_when_the_transcript_was_written() {
    let mut host = Host::new(Harness::Claude);
    let path = host.dir.0.join("projects/work/c1.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let transcript = fs::File::create(&path).unwrap();
    let conversation = Conversation {
        id: "c1".into(),
        transcript: Some(path),
    };
    let sighting = Sighting::new(Harness::Claude, &conversation, &Moment::Start, None);
    host.log.see("s", sighting.as_ref()).unwrap();
    host.report(Status::Idle);
    host.report(Status::Working);
    let events = host.s().events().len();
    let written = SystemTime::now() - Duration::from_secs(90);
    transcript.set_modified(written).unwrap();
    let machine = Machine::linked(Some(host));
    for features in [&["causes", "activity"][..], &["activity"], &["causes"]] {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        worker.sequences(events);
        worker.hello(features);
        if features.contains(&"activity") {
            let Said::Report(HostReport::Activity { host, sessions }) = worker.hear() else {
                panic!("expected the activity");
            };
            assert_eq!((host.as_str(), sessions.len()), ("mac", 1));
            assert_eq!(sessions[0].session, "s");
            let quiet = sessions[0].quiet_seconds;
            assert!((90..120).contains(&quiet), "{quiet}");
        }
        worker.nothing_more();
    }
}

#[test]
fn attempts_and_their_turns_follow_the_events_and_an_answer_follows_its_effects() {
    let mut host = Host::new(Harness::Claude);
    host.report(Status::Idle);
    host.send("taken");
    host.report(Status::Working);
    assert!(host.take());
    host.report(Status::Done);
    // onod stops before this one is confirmed.
    host.send("lost");
    let attempt = key_of;
    let events = host.s().events().len();
    let turn = match host.s().links().next().unwrap() {
        HostReport::TurnLinked { turn, .. } => turn,
        other => panic!("{other:?}"),
    };
    let machine = Machine::linked(Some(host));
    let linked = Said::Report(HostReport::TurnLinked {
        key: attempt("taken"),
        turn,
    });

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(events);
    let key = attempt("lost");
    let unresolved = Said::Own(Own::Unresolved { key: key.clone() });
    assert_eq!(worker.hear(), unresolved);
    assert_eq!(worker.hear(), linked);
    worker.nothing_more();
    drop(worker);

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(events);
    assert_eq!(worker.hear(), unresolved);
    assert_eq!(worker.hear(), linked);
    worker.say(&json!({"type": "ack_unresolved", "key": key}));
    let settle = Settle {
        message: key.message.clone(),
        session: key.session.clone(),
        attempt: key.attempt.clone(),
        action: SettleAction::Release,
    };
    let gate_open = false;
    let tab = AttemptKey {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
    };
    // The tab turns dirty, and only then is the message settled.
    worker.say(&json!({"type": "settle", "settle": settle}));
    let change = ClearState::Active(ActiveHold::Dirty { key: tab.clone() });
    assert_eq!(worker.hear(), Said::Report(HostReport::TabHold { change }));
    let settled = HostReport::Settled { key, gate_open };
    assert_eq!(worker.hear(), Said::Report(settled));
    drop(worker);

    let mut worker = machine.accept(TOKEN);
    assert_eq!(worker.holds(), [ActiveHold::Dirty { key: tab.clone() }]);
    worker.sequences(events);
    assert_eq!(worker.hear(), linked);
    let key = Clear::Attempt(AttemptClear {
        session: tab.session,
        attempt: tab.attempt,
        state: Some(AttemptState::Dirty),
    });
    // Without Rex nobody can empty the composer, so the tab stays as it is.
    worker.hello(&["names", "recovery"]);
    worker.say(&json!({"type": "clear", "clear": key}));
    let failed = HostReport::ClearFailed { key };
    assert_eq!(worker.hear(), Said::Report(failed));
}

#[test]
fn a_late_prompt_and_a_refusal_are_told_on_every_connection_until_they_are_over() {
    let mut host = given_up();
    assert!(host.take());
    let place = host.s().place().unwrap().clone();
    let names = Names::opened(None, false);
    host.log
        .place("t", Harness::Claude, "boot", place, names)
        .unwrap();
    let mut other = Rex {
        records: host.tab.records.clone(),
        composer: "a draft".into(),
        ..Rex::default()
    };
    let change = Change::Reported {
        record: RecordId::Main,
        report: other.records[&RecordId::Main].clone(),
        reporter: None,
    };
    host.log.change("t", change, &host.time).unwrap();
    let mail = Delivery {
        session: "t".into(),
        ..mail("b")
    };
    host.log.deliver(&mail, &mut other, &host.time).unwrap();
    let events: usize = host.log.sessions().map(|s| s.events().len()).sum();
    let machine = Machine::linked(Some(host));

    let taken = Said::Report(HostReport::Taken { key: key() });
    let connect = || {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        worker.sequences(events);
        assert_eq!(worker.hello(&["names", "recovery"]), ["t"]);
        worker
    };
    for _ in 0..2 {
        assert_eq!(connect().hear(), taken);
    }
    let mut worker = connect();
    assert_eq!(worker.hear(), taken);
    worker.confirm(key());
    drop(worker);
    connect().nothing_more();
}

/// Workers from before `recovery` close the connection over a message, an event or a
/// state that they do not know. Those before `names` do not even say hello.
const OLDER: [Option<&[&str]>; 2] = [Some(&["names"]), None];

#[test]
fn an_older_worker_hears_no_report_that_it_does_not_know() {
    let mut host = given_up();
    assert!(host.take());
    let place = host.s().place().unwrap().clone();
    let names = Names::opened(None, false);
    host.log
        .place("t", Harness::Claude, "boot", place, names)
        .unwrap();
    let mut other = Rex {
        records: host.tab.records.clone(),
        composer: "a draft".into(),
        ..Rex::default()
    };
    let change = Change::Reported {
        record: RecordId::Main,
        report: other.records[&RecordId::Main].clone(),
        reporter: None,
    };
    host.log.change("t", change, &host.time).unwrap();
    let mail = Delivery {
        session: "t".into(),
        ..mail("b")
    };
    host.log.deliver(&mail, &mut other, &host.time).unwrap();
    assert!(host.log.session("t").unwrap().is_refused());
    let events: usize = host.log.sessions().map(|s| s.events().len()).sum();
    let machine = Machine::linked(Some(host));
    for features in OLDER {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        worker.sequences(events);
        if let Some(features) = features {
            worker.hello(features);
        }
        worker.nothing_more();
    }
    // Nothing of it is lost once the worker is newer.
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(events);
    assert_eq!(worker.hello(&["names", "recovery"]), ["t"]);
    let taken = HostReport::Taken { key: key() };
    assert_eq!(worker.hear(), Said::Report(taken));
}

#[test]
fn an_older_worker_gets_a_gap_as_an_event_that_changes_nothing_there() {
    let mut host = given_up();
    host.log.gap("s").unwrap();
    host.read();
    host.report(Status::Working);
    let logged: Vec<_> = host.s().events().iter().cloned().collect();
    let gap = logged.iter().position(|e| e.event == Lifecycle::Gap);
    let gap = gap.expect("a held tab has a gap");
    assert!(gap + 1 < logged.len(), "something has to follow it");
    let machine = Machine::linked(Some(host));

    for features in OLDER {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        for event in &logged[..gap] {
            assert_eq!(&worker.event(), event);
        }
        assert!(matches!(worker.hear(), Said::Own(Own::Unresolved { .. })));
        // Nothing behind it is said before onod knows which worker this is.
        match features {
            Some(features) => drop(worker.hello(features)),
            None => worker.say(&json!({"type": "ack_event", "session": "s", "id": "none"})),
        }
        let stand_in = worker.event();
        let (id, sequence) = (&logged[gap].id, logged[gap].sequence);
        assert_eq!((&stand_in.id, stand_in.sequence), (id, sequence));
        assert!(
            matches!(&stand_in.event, Lifecycle::Unblocked { record: Some(_) }),
            "{stand_in:?}"
        );
        for event in &logged[gap + 1..] {
            assert_eq!(&worker.event(), event);
        }
        worker.nothing_more();
    }

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(gap);
    worker.hear();
    worker.hello(&["names", "recovery"]);
    for event in &logged[gap..] {
        assert_eq!(&worker.event(), event);
    }
}

/// Also one that was newer and has been rolled back: the events are still on file here.
#[test]
fn an_older_worker_gets_a_late_cause_as_an_event_that_changes_nothing_there() {
    let mut host = Host::new(Harness::Pi);
    for status in [Status::Idle, Status::Working, Status::Error] {
        host.report(status);
    }
    host.log.stopped("s", Some(FailureCause::Auth)).unwrap();
    host.report(Status::Working);
    let logged: Vec<_> = host.s().events().iter().cloned().collect();
    let is_late = |e: &Event| matches!(e.event, Lifecycle::FailureExplained { .. });
    let late = logged.iter().position(is_late).expect("the cause is late");
    assert!(late + 1 < logged.len(), "something has to follow it");
    let machine = Machine::linked(Some(host));

    for features in [
        Some(&["names", "recovery", "adopt"][..]),
        OLDER[0],
        OLDER[1],
    ] {
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        for event in &logged[..late] {
            assert_eq!(&worker.event(), event);
        }
        // Nothing behind it is said before onod knows which worker this is.
        match features {
            Some(features) => {
                worker.say(&json!({"type": "hello", "features": features, "adopted": []}));
            }
            None => worker.say(&json!({"type": "ack_event", "session": "s", "id": "none"})),
        }
        let mut heard = vec![];
        while heard.len() < logged.len() - late {
            match worker.hear() {
                Said::Own(Own::Event { event }) => heard.push(event),
                Said::Report(HostReport::ComposerRefusals { .. } | HostReport::Found { .. }) => {}
                other => panic!("expected an event: {other:?}"),
            }
        }
        let numbers = |events: &[Event]| -> Vec<_> {
            let numbered = events.iter().map(|e| (e.id.clone(), e.sequence));
            numbered.collect()
        };
        assert_eq!(numbers(&heard), numbers(&logged[late..]));
        assert!(
            matches!(&heard[0].event, Lifecycle::Unblocked { record: Some(_) }),
            "{features:?}: {:?}",
            heard[0]
        );
        assert_eq!(heard[1..], logged[late + 1..]);
    }

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(late);
    worker.hello(&["names", "recovery", "causes"]);
    for event in &logged[late..] {
        assert_eq!(&worker.event(), event);
    }
}

/// It would close the connection of the whole host over a kind that it does not know.
#[test]
fn an_older_worker_gets_a_turn_that_goes_on_as_an_event_that_changes_nothing_there() {
    let mut host = Host::new(Harness::Claude);
    for status in [
        Status::Idle,
        Status::Working,
        Status::Resting,
        Status::Working,
        Status::Done,
    ] {
        host.report(status);
    }
    let logged: Vec<_> = host.s().events().iter().cloned().collect();
    let goes_on = |e: &Event| matches!(e.event, Lifecycle::Continued { .. });
    let at = logged.iter().position(goes_on).expect("it goes on");
    let machine = Machine::linked(Some(host));

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(at);
    // Nothing behind it is said before onod knows which worker this is.
    worker.hello(&["names", "recovery"]);
    let stand_in = worker.event();
    assert_eq!(
        (&stand_in.id, stand_in.sequence),
        (&logged[at].id, logged[at].sequence)
    );
    assert!(
        matches!(&stand_in.event, Lifecycle::Unblocked { record: Some(_) }),
        "{stand_in:?}"
    );
    for event in &logged[at + 1..] {
        assert_eq!(&worker.event(), event);
    }
    drop(worker);

    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(at);
    worker.hello(&["names", "recovery", "continued"]);
    for event in &logged[at..] {
        assert_eq!(&worker.event(), event);
    }
}

#[test]
fn an_older_worker_hears_that_a_tab_is_still_dirty_after_a_clear_that_failed() {
    let mut host = given_up();
    host.settle(release());
    let events = host.s().events().len();
    let machine = Machine::linked(Some(host));
    for features in OLDER {
        let mut worker = machine.accept(TOKEN);
        let holds = worker.holds();
        let [hold @ ActiveHold::Dirty { key: tab }] = &holds[..] else {
            panic!("{holds:?}")
        };
        worker.sequences(events);
        if let Some(features) = features {
            worker.hello(features);
        }
        // It names no state, since it knows of none.
        let key = Clear::Attempt(AttemptClear {
            session: tab.session.clone(),
            attempt: tab.attempt.clone(),
            state: None,
        });
        worker.say(&json!({"type": "clear", "clear": key}));
        let gate_open = false;
        let answer = HostReport::Cleared { key, gate_open };
        assert_eq!(worker.hear(), Said::Report(answer));
        let change = ClearState::Active(hold.clone());
        assert_eq!(worker.hear(), Said::Report(HostReport::TabHold { change }));
        worker.nothing_more();
    }
}

#[test]
fn after_a_gap_the_events_start_again_where_the_worker_says_if_they_still_exist() {
    let host = busy();
    let logged: Vec<_> = host.s().events().iter().cloned().collect();
    let count = logged.len();
    let machine = Machine::linked(Some(host));
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(count);
    worker.ack(&logged[0]);
    // It refuses everything behind a gap, but wants it only once.
    let gap = json!({"code": "sequence_gap", "session": "s", "expected": 2});
    worker.refuse(&logged[2].id, &gap);
    let expected: Vec<_> = (2..=u32::try_from(count).unwrap()).collect();
    assert_eq!(worker.sequences(count - 1), expected);
    for event in &logged[3..] {
        worker.refuse(&event.id, &gap);
    }
    worker.nothing_more();

    // The first one was acknowledged, so nobody has it any more.
    let gone = json!({"code": "sequence_gap", "session": "s", "expected": 1});
    worker.refuse(&logged[1].id, &gone);
    worker.nothing_more();
    assert!(machine.journal().contains("misses event 1 of session s"));

    drop(worker);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(count - 1);
    let unknown = json!({"code": "not_found", "resource": "session", "id": "s"});
    worker.refuse(&logged[1].id, &unknown);
    worker.nothing_more();
    let daemon = machine.daemon.as_ref().unwrap();
    let kept = daemon.with(|e| e.log().session("s").map(|s| s.events().len()));
    assert_eq!(kept.unwrap(), count - 1);
}

#[test]
fn a_connection_that_was_replaced_stays_away_until_there_is_a_new_link() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    assert_eq!(worker.holds(), []);
    let code = CloseCode::from(4409);
    let reason = "This host connected again.".into();
    worker.0.close(Some(CloseFrame { code, reason })).unwrap();
    machine.until(
        "retreat",
        |s| matches!(s, WorkerStatus::Unusable { reason } if reason.contains("another onod")),
    );
    // Had the old link been tried again, its token would come first.
    let link = machine.link(OTHER);
    machine.approve(&link);
    link.save(&machine.state()).unwrap();
    machine.accept(OTHER).holds();
}

#[test]
fn onod_only_connects_where_an_administrator_said_so() {
    let mut machine = Machine::new(None);
    let (link, other) = (machine.link(TOKEN), machine.link(OTHER));
    machine.approve(&other);
    link.save(&machine.state()).unwrap();
    machine.start();
    let unapproved = |s: &WorkerStatus| matches!(s, WorkerStatus::Unusable { reason } if reason.contains("no administrator"));
    machine.until("refusal", unapproved);
    machine.approve(&link);
    let mut worker = machine.accept(TOKEN);
    worker.holds();

    // An agent links the machine elsewhere: the old connection ends, and no new one begins.
    other.save(&machine.state()).unwrap();
    machine.until("refusal", unapproved);
    Link::remove(&machine.state()).unwrap();
    machine.until("unlinking", |s| *s == WorkerStatus::NotLinked);
    let journal = machine.journal();
    assert!(
        !journal.contains(TOKEN) && !journal.contains(OTHER),
        "{journal}"
    );
}

#[test]
fn an_approval_taken_back_during_the_handshake_ends_the_connection_before_it_says_anything() {
    let machine = Machine::linked(None);
    let stream = machine.knock();
    // onod has sent its request, and waits for the answer.
    fs::remove_file(machine.dir.0.join("approval.json")).unwrap();
    let mut worker = Worker(tungstenite::accept(stream).unwrap());
    if let Ok(message) = worker.0.read() {
        assert!(!message.is_text(), "{message:?}");
    }
    machine.until(
        "refusal",
        |s| matches!(s, WorkerStatus::Unusable { reason } if reason.contains("no administrator")),
    );
}

#[test]
fn what_the_worker_says_on_closing_is_shown_nowhere() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    let code = CloseCode::from(4400);
    let reason = format!("Bearer {TOKEN}").into();
    worker.0.close(Some(CloseFrame { code, reason })).unwrap();
    machine.until(
        "end",
        |s| matches!(s, WorkerStatus::Offline { reason, .. } if reason.contains("4400")),
    );
    let shown = format!("{:?} {}", machine.status(), machine.journal());
    assert!(!shown.contains(TOKEN), "{shown}");
}

#[test]
fn the_commands_for_one_session_are_carried_out_in_the_order_they_came() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    let sessions: Vec<_> = (0..40).map(|n| format!("s{n}")).collect();
    let daemon = machine.daemon.as_ref().unwrap();
    // Nothing can begin until all of them have arrived.
    let sent = daemon.with(|_| {
        for session in &sessions {
            let mut open = json!({
                "type": "host_command", "request": format!("open {session}"), "host": "mac",
                "session": session, "harness": "claude", "workspace": "file://mac/",
                "placement": null, "resumedFrom": null,
                "command": {"name": "agents_create", "args": {"idempotencyKey": "k", "digest": "d"}},
            });
            worker.say(&open);
            open["request"] = json!(format!("delete {session}"));
            open["command"] = json!({"name": "agents_delete", "args": {"mode": "archive"}});
            worker.say(&open);
        }
        std::thread::sleep(Duration::from_millis(300));
        Ok(())
    });
    sent.unwrap();
    let mut answered = Vec::new();
    while answered.len() < 2 * sessions.len() {
        match worker.hear() {
            Said::Report(HostReport::HostResult { request, .. }) => answered.push(request),
            other => panic!("{other:?}"),
        }
    }
    for session in &sessions {
        let at = |what: &str| {
            let request = format!("{what} {session}");
            answered.iter().position(|r| *r == request).unwrap()
        };
        assert!(at("open") < at("delete"), "{session}: {answered:?}");
    }
}

#[test]
fn a_refused_token_is_tried_again_later_and_a_new_link_at_once() {
    let machine = Machine::linked(None);
    for _ in 0..4 {
        let mut stream = machine.knock();
        stream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
            .unwrap();
        // Closed only once it was read, or the answer could get lost.
        let _ = std::io::copy(&mut stream, &mut std::io::sink());
        machine.until("reason", |s| {
            matches!(s, WorkerStatus::Offline { reason, .. } if reason.contains("does not know the token"))
        });
    }
    // The next try is four seconds away, but not for another link.
    let link = machine.link(OTHER);
    machine.approve(&link);
    link.save(&machine.state()).unwrap();
    let linked = Instant::now();
    machine.accept(OTHER).holds();
    assert!(linked.elapsed() < Duration::from_secs(3), "waited it out");
}

#[test]
fn what_onod_cannot_do_is_answered_and_never_stops_it() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    let assignment = Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: String::new(),
        revision: 1,
    };
    // The worker assigns before it opens, so onod cannot know the session yet.
    worker.say(&json!({"type": "assign", "session": "new", "assignment": assignment}));
    worker.say(&json!({"type": "from a later version"}));
    worker.0.send(Message::text("no JSON at all")).unwrap();
    worker.say(&json!({"type": "ack_unresolved", "key": key()}));

    let Unresolved { message, .. } = key();
    let delivery = Delivery {
        message,
        ..mail("a")
    };
    worker.say(&json!({"type": "deliver", "delivery": delivery}));
    let (key, result) = (key(), DeliveryResult::SessionEnded);
    assert_eq!(worker.hear(), Said::Own(Own::Reply { key, result }));

    worker.say(&json!({
        "type": "host_command", "request": "r", "host": "mac", "session": "new",
        "harness": "claude", "workspace": "file://mac/", "placement": null, "resumedFrom": null,
        "command": {"name": "agents_create", "args": {"idempotencyKey": "k", "digest": "d"}},
    }));
    match worker.hear() {
        Said::Report(HostReport::HostResult {
            request,
            session,
            result: HostResult::Failed { reason },
        }) => {
            assert_eq!((&*request, &*session), ("r", "new"));
            assert!(reason.contains("hooks for claude"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    worker.nothing_more();
}

// ─── Adoption (RFD 0003, section 1) ─────────────────────────────────────────

/// As `busy`, but a person has started it. This process stands in for the agent.
fn busy_by_hand() -> Host {
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    let mut host = Host::with_agent(Harness::Claude, Some(agent));
    host.tab.reporter = Some(agent.pid);
    for status in [Status::Idle, Status::Working, Status::Idle] {
        host.report(status);
    }
    assert!(host.s().hold().is_some());
    host
}
fn adopted() -> Host {
    let mut host = busy_by_hand();
    host.log.adopt("s", Names::adopted(None, None)).unwrap();
    host.report(Status::Working);
    host.report(Status::Done);
    host
}
/// Takes out what an onod from before adoptions does not keep.
fn forget_the_mark(machine: &Machine) {
    for entry in fs::read_dir(machine.state().join("sessions")).unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_none_or(|ending| ending != "session") {
            continue;
        }
        let mut image: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        for field in ["adoption", "line"] {
            assert!(image.as_object_mut().unwrap().remove(field).is_some());
        }
        fs::write(&file, serde_json::to_vec(&image).unwrap()).unwrap();
    }
}
fn hello(adopted: &[(&str, bool)]) -> serde_json::Value {
    let adopted = adopted.iter();
    let adopted = adopted.map(|(session, pending)| json!({"session": session, "pending": pending}));
    let adopted: Vec<_> = adopted.collect();
    json!({"type": "hello", "features": ["effort", "names", "adopt"], "adopted": adopted})
}
/// Without Rex every tab is out of sight, so nobody is on it.
fn empty_list() -> Said {
    Said::Report(HostReport::Found {
        host: "mac".into(),
        agents: vec![],
    })
}
impl Machine {
    fn start_with(host: Host, mark: bool) -> (Self, usize) {
        let count = host.s().events().len();
        let mut machine = Self::new(Some(host));
        if !mark {
            forget_the_mark(&machine);
        }
        let link = machine.link(TOKEN);
        machine.approve(&link);
        link.save(&machine.state()).unwrap();
        machine.start();
        (machine, count)
    }
    fn adoption(&self) -> Option<Adoption> {
        let daemon = self.daemon.as_ref().unwrap();
        daemon
            .with(|e| Ok(e.log().session("s").ok().and_then(|s| s.adoption())))
            .unwrap()
    }
    /// `ono adopt s`, which waits for its answer.
    fn ask_to_adopt(&self, name: Option<&str>) -> JoinHandle<ipc::Response> {
        self.ask(&ipc::Request::Adopt {
            session: Some("s".into()),
            name: name.map(str::to_owned),
            emoji: None,
        })
    }
    /// What `ono` asks, which waits for its answer.
    fn ask(&self, request: &ipc::Request) -> JoinHandle<ipc::Response> {
        let stream = UnixStream::connect(ipc::socket(&self.state())).unwrap();
        // onod itself waits as long as LIMIT for a worker.
        stream.set_read_timeout(Some(LIMIT * 2)).unwrap();
        ipc::send(&stream, request).unwrap();
        std::thread::spawn(move || ipc::Receiver::new(&stream).receive().unwrap().unwrap())
    }
    /// As an administrator writes it, if `mode` lets nobody else.
    fn decide(&self, decision: &Decision, mode: u32) {
        let file = self.dir.0.join("settle.json");
        fs::write(&file, serde_json::to_vec(decision).unwrap()).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }
}
fn refusal(asked: JoinHandle<ipc::Response>) -> String {
    match asked.join().unwrap() {
        ipc::Response::Error { message } => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_adopted_agent_is_served_at_once_and_one_without_a_mark_after_the_hello() {
    let (machine, count) = Machine::start_with(adopted(), true);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    assert_eq!(worker.sequences(count)[0], 1);
    worker.nothing_more();
    // Nothing comes twice, and an older worker is told of no list.
    worker.say(&hello(&[("s", false)]));
    assert_eq!(worker.hear(), empty_list());
    worker.nothing_more();

    let (machine, count) = Machine::start_with(adopted(), false);
    let mut worker = machine.accept(TOKEN);
    assert_eq!(worker.holds(), []);
    worker.nothing_more();
    assert_eq!(machine.adoption(), Some(Adoption::Unsaid));
    worker.say(&hello(&[("s", false)]));
    let all: Vec<_> = (1..=u32::try_from(count).unwrap()).collect();
    assert_eq!(worker.sequences(count), all);
    let hold = worker.hear();
    assert!(
        matches!(hold, Said::Report(HostReport::TabHold { .. })),
        "{hold:?}"
    );
    assert_eq!(worker.hear(), empty_list());
    worker.nothing_more();
}

#[test]
fn an_agent_that_the_worker_does_not_have_is_nobodys_whatever_the_file_says() {
    for (host, mark, before, after) in [
        (adopted(), true, Adoption::Adopted, Adoption::LetGo),
        (adopted(), false, Adoption::Unsaid, Adoption::Found),
        (busy_by_hand(), true, Adoption::Found, Adoption::Found),
    ] {
        let (machine, count) = Machine::start_with(host, mark);
        let mut worker = machine.accept(TOKEN);
        worker.holds();
        if before == Adoption::Adopted {
            worker.sequences(count);
        }
        worker.nothing_more();
        assert_eq!(machine.adoption(), Some(before));
        worker.say(&hello(&[]));
        assert_eq!(worker.hear(), empty_list());
        worker.nothing_more();
        assert_eq!(machine.adoption(), Some(after));
        drop(worker);
        let mut worker = machine.accept(TOKEN);
        assert_eq!(worker.holds(), []);
        worker.nothing_more();
    }
}

#[test]
fn a_hold_comes_after_the_events_of_an_agent_that_the_worker_turns_out_to_have() {
    let mut host = busy_by_hand();
    host.log.adopt("s", Names::adopted(None, None)).unwrap();
    let hold = host.s().hold().unwrap().to_owned();
    host.report(Status::Working);
    host.report(Status::Idle);
    let hold = host.s().hold().map_or(hold, str::to_owned);
    let (machine, count) = Machine::start_with(host, false);
    let mut worker = machine.accept(TOKEN);
    assert_eq!(worker.holds(), []);
    worker.say(&hello(&[("s", false)]));
    worker.sequences(count);
    let key = HoldKey {
        session: "s".into(),
        hold,
    };
    let change = ClearState::Active(ActiveHold::Held { key });
    assert_eq!(worker.hear(), Said::Report(HostReport::TabHold { change }));
    assert_eq!(worker.hear(), empty_list());
    worker.nothing_more();
}

#[test]
fn a_composer_with_text_in_it_is_told_of_an_agent_that_the_worker_turns_out_to_have() {
    let mut host = adopted();
    let session = "s".to_owned();
    if let Some(hold) = host.s().hold().map(str::to_owned) {
        host.clear(Clear::Hold(HoldKey { session, hold }));
    }
    host.tab.menu = true;
    let composer = BusyState::Composer;
    assert_eq!(host.send("a"), DeliveryResult::Busy { state: composer });
    let (machine, count) = Machine::start_with(host, false);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.nothing_more();
    let mut hello = hello(&[("s", false)]);
    hello["features"] = json!(["names", "recovery", "adopt"]);
    worker.say(&hello);
    worker.sequences(count);
    let told = HostReport::ComposerRefusals {
        host: "mac".into(),
        sessions: vec!["s".into()],
    };
    assert_eq!(worker.hear(), Said::Report(told));
    assert_eq!(worker.hear(), empty_list());
    worker.nothing_more();
}

#[test]
fn the_file_of_an_adopted_agent_that_has_ended_goes_when_the_worker_does_not_know_it() {
    let mut host = adopted();
    host.log.leave("s").unwrap();
    assert!(host.s().ended());
    let (machine, count) = Machine::start_with(host, true);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    let first = worker.event();
    worker.sequences(count - 1);
    // It has ended, so it is not on the worker's list, and is not found again either.
    worker.say(&hello(&[]));
    assert_eq!(worker.hear(), empty_list());
    worker.nothing_more();
    assert_eq!(machine.adoption(), Some(Adoption::Adopted));
    let unknown = json!({"code": "not_found", "resource": "session", "id": "s"});
    worker.refuse(&first.id, &unknown);
    worker.nothing_more();
    assert_eq!(machine.adoption(), None);
}

#[test]
fn ono_adopt_needs_a_worker_that_knows_of_it() {
    let (machine, _) = Machine::start_with(busy_by_hand(), true);
    let error = refusal(machine.ask_to_adopt(None));
    assert!(error.contains("not connected to a worker"), "{error}");
    // One that is just connecting has a moment to say its hello, and an older one says none.
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    let error = refusal(machine.ask_to_adopt(None));
    assert!(error.contains("too old"), "{error}");
    let older = json!({"type": "hello", "features": ["effort", "names"]});
    worker.say(&older);
    worker.nothing_more();
    let error = refusal(machine.ask_to_adopt(None));
    assert!(error.contains("too old"), "{error}");
    worker.nothing_more();
}

/// The request that `ono adopt` makes of the worker.
fn asked(worker: &mut Worker, expected: Option<&str>) -> String {
    match worker.hear() {
        Said::Own(Own::Adopt {
            request,
            session,
            name,
            emoji,
        }) => {
            assert_eq!((&*session, name.as_deref(), emoji), ("s", expected, None));
            request
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ono_adopt_says_what_the_worker_answers_and_no_more_than_onod_knows() {
    let (machine, _) = Machine::start_with(busy_by_hand(), true);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.say(&hello(&[]));
    assert_eq!(worker.hear(), empty_list());
    let call = machine.ask_to_adopt(Some("Lead"));
    let request = asked(&mut worker, Some("Lead"));
    let answer = json!({"type": "adopt_result", "request": request, "error": "no such agent"});
    worker.say(&answer);
    assert_eq!(refusal(call), "no such agent");

    // Registered. Without Rex there is no line, so it goes on waiting.
    let call = machine.ask_to_adopt(None);
    let request = asked(&mut worker, None);
    worker.say(&json!({"type": "adopt_result", "request": request, "error": null}));
    worker.say(
        &json!({"type": "host_command", "request": "r", "host": "mac", "session": "s",
        "command": {"name": "agents_adopt", "args": {"agentId": "s"}}, "label": "Old"}),
    );
    worker.nothing_more();
    std::thread::sleep(Duration::from_millis(700));
    assert!(!call.is_finished());
    drop(worker);
    let error = refusal(call);
    assert!(
        error.contains("not known") && error.contains("ono ls"),
        "{error}"
    );
}

#[test]
fn ono_adopt_of_an_adopted_agent_waits_for_the_worker_only() {
    let (machine, count) = Machine::start_with(adopted(), true);
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.sequences(count);
    worker.say(&hello(&[("s", false)]));
    assert_eq!(worker.hear(), empty_list());
    let call = machine.ask_to_adopt(None);
    let request = asked(&mut worker, None);
    worker.say(&json!({"type": "adopt_result", "request": request, "error": null}));
    let answer = call.join().unwrap();
    assert!(
        matches!(&answer, ipc::Response::Adopted { session } if session == "s"),
        "{answer:?}"
    );
    // The same command once more, which changes nothing.
    worker.say(
        &json!({"type": "host_command", "request": "r", "host": "mac", "session": "s",
        "command": {"name": "agents_adopt", "args": {"agentId": "s"}}, "label": null}),
    );
    let ok = HostReport::HostResult {
        request: "r".into(),
        session: "s".into(),
        result: HostResult::Ok,
    };
    assert_eq!(worker.hear(), Said::Report(ok));
    worker.nothing_more();
}

fn decision(action: SettleAction, seen: u32) -> Decision {
    let Unresolved {
        message,
        session,
        attempt,
    } = key();
    Decision {
        message,
        session,
        attempt,
        action,
        seen,
    }
}
fn settling(action: SettleAction) -> ipc::Request {
    let settle = decision(action, 0).settle();
    ipc::Request::Settle { settle }
}
/// Everything a worker of today knows, without the answers to it.
fn greet(worker: &mut Worker) {
    worker.holds();
    worker.hello(&["names", "recovery", "adopt", "causes", "settle"]);
    assert_eq!(worker.hear(), empty_list());
}

/// An agent can send this request as well as a person can.
#[test]
fn a_decision_goes_to_the_worker_only_as_an_administrator_approved_it() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    greet(&mut worker);
    let not_approved = |action| {
        let response = machine.ask(&settling(action)).join().unwrap();
        assert!(
            matches!(response, ipc::Response::NotApproved),
            "{response:?}"
        );
    };
    not_approved(SettleAction::Read);
    // One that this user's own programs could have written.
    machine.decide(&decision(SettleAction::Read, 7), 0o666);
    not_approved(SettleAction::Read);
    let approved = decision(SettleAction::Read, 7);
    machine.decide(&approved, 0o644);
    not_approved(SettleAction::Resend);
    not_approved(SettleAction::Release);
    let mut other = approved.settle();
    other.attempt = "another".into();
    let asked = machine.ask(&ipc::Request::Settle { settle: other });
    assert!(matches!(asked.join().unwrap(), ipc::Response::NotApproved));
    // The worker has heard of none of them.
    worker.nothing_more();

    for error in [
        None,
        Some("Nobody has to decide about this prompt any more."),
    ] {
        let asked = machine.ask(&settling(SettleAction::Read));
        let Said::Own(Own::Decide { request, decision }) = worker.hear() else {
            panic!("no decision");
        };
        // With what the person saw when it was approved.
        assert_eq!(decision, approved);
        worker.say(&json!({"type": "decide_result", "request": request, "error": error}));
        match (asked.join().unwrap(), error) {
            (ipc::Response::Done, None) => {}
            (ipc::Response::Error { message }, Some(error)) => assert_eq!(message, error),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn what_there_is_to_decide_comes_from_the_worker() {
    let machine = Machine::linked(None);
    let mut worker = machine.accept(TOKEN);
    greet(&mut worker);
    let session = "s".to_owned();
    let ask = ipc::Request::Undecided { session };
    let entry = json!({
        "key": key(), "agentId": "mac:s", "message": "m", "text": "go", "createdAt": 4, "startedAt": 5, "seen": 7,
        "hasTurnSince": false, "from": {"type": "prompt"},
    });
    for prompts in [json!([entry]), json!([]), json!(null)] {
        let asked = machine.ask(&ask);
        let Said::Own(Own::AskUnresolved { request, session }) = worker.hear() else {
            panic!("no question");
        };
        assert_eq!(session, "s");
        // An answer to somebody else is not taken for this one.
        worker.say(&json!({"type": "unresolved_list", "request": "other", "prompts": []}));
        worker.say(&json!({"type": "unresolved_list", "request": request, "prompts": prompts}));
        match asked.join().unwrap() {
            ipc::Response::Undecided { prompts: found } => {
                assert_eq!(found.len(), prompts.as_array().unwrap().len());
                for prompt in found {
                    assert_eq!((prompt.key, prompt.seen), (key(), 7));
                    assert_eq!((&*prompt.text, prompt.from), ("go", Source::Prompt));
                }
            }
            ipc::Response::Error { message } => {
                assert!(prompts.is_null() && message.contains("no such session"));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_worker_that_does_not_answer_leaves_nobody_waiting_and_is_not_taken_for_a_no() {
    let machine = Machine::linked(None);
    machine.decide(&decision(SettleAction::Read, 7), 0o644);
    let mut worker = machine.accept(TOKEN);
    greet(&mut worker);
    let asked = machine.ask(&settling(SettleAction::Read));
    assert!(matches!(worker.hear(), Said::Own(Own::Decide { .. })));
    let refused = refusal(asked);
    assert!(refused.contains("did not answer in time"), "{refused}");
    assert!(refused.contains("not known whether"), "{refused}");
}

/// It would close the connection over a message that it does not know.
#[test]
fn an_older_worker_is_asked_nothing_and_a_lost_connection_is_no_answer() {
    let machine = Machine::linked(None);
    machine.decide(&decision(SettleAction::Read, 7), 0o644);
    let session = "s".to_owned();
    let list = ipc::Request::Undecided { session };
    let mut worker = machine.accept(TOKEN);
    worker.holds();
    worker.hello(&["names", "recovery"]);
    for request in [&list, &settling(SettleAction::Read)] {
        assert!(refusal(machine.ask(request)).contains("too old"));
    }
    worker.nothing_more();
    drop(worker);

    let mut worker = machine.accept(TOKEN);
    greet(&mut worker);
    let asked = machine.ask(&settling(SettleAction::Read));
    assert!(matches!(worker.hear(), Said::Own(Own::Decide { .. })));
    drop(worker);
    let refused = refusal(asked);
    assert!(refused.contains("not known whether"), "{refused}");

    // It is not repeated by itself, and the approval is still good for asking again.
    let mut worker = machine.accept(TOKEN);
    greet(&mut worker);
    worker.nothing_more();
    let asked = machine.ask(&settling(SettleAction::Read));
    let Said::Own(Own::Decide { request, .. }) = worker.hear() else {
        panic!("no decision");
    };
    worker.say(&json!({"type": "decide_result", "request": request, "error": null}));
    assert!(matches!(asked.join().unwrap(), ipc::Response::Done));
}

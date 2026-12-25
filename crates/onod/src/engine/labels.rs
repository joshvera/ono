//! One name for an agent and its tab, with a real Rex (RFD 0003).
use super::{tests::*, *};
use crate::link::support::Server;
use crate::names::Stage;
use ono_rex::{RexEvents, WindowLabel};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

/// Any client of Rex but onod, such as its app.
pub(super) struct Person {
    pub(super) driver: RexDriver,
    _events: RexEvents,
}
impl Person {
    fn at(server: &Server) -> Self {
        let driver = RexDriver::new(&server.socket);
        let _events = driver.events().unwrap();
        Self { driver, _events }
    }
    fn window(&self, tab: &TabId) -> WindowLabel {
        self.driver.window(tab).unwrap().unwrap()
    }
    fn rename(&self, tab: &TabId, label: Option<&str>) {
        let at = self.window(tab);
        self.driver.label(&at.session, &at.window, label).unwrap();
    }
}

pub(super) struct Rig {
    engine: Option<Engine>,
    pub(super) person: Person,
    server: Server,
    pub(super) state: PathBuf,
}
impl Rig {
    pub(super) fn new() -> Self {
        let (engine, server, state) = connected();
        Self {
            engine: Some(engine),
            person: Person::at(&server),
            server,
            state,
        }
    }

    pub(super) fn engine(&mut self) -> &mut Engine {
        self.engine.as_mut().unwrap()
    }

    fn opening(&self, session: &str, label: Option<&str>, beside: Option<&str>) -> HostCommand {
        let Action::Open(mut open) = sleeper(&self.state) else {
            unreachable!();
        };
        open.label = label.map(str::to_owned);
        if let Some(beside) = beside {
            open.placement = Placement::SplitWith(beside.into());
        }
        command(session, &format!("open {session}"), Action::Open(open))
    }

    fn open(&mut self, session: &str, label: Option<&str>, beside: Option<&str>) {
        let open = self.opening(session, label, beside);
        let finished = work(self.engine(), &open).run();
        let report = self.engine().complete(finished).unwrap();
        let ok = report_of(&open, HostResult::Ok);
        assert_eq!(report, Some(ok));
    }

    /// A tab with that name, once onod has read it.
    fn with(label: Option<&str>) -> Self {
        let mut rig = Self::new();
        rig.open("s", label, None);
        rig.settle();
        rig
    }

    pub(super) fn tab(&mut self, session: &str) -> TabId {
        self.engine().tab(session).unwrap().unwrap()
    }

    /// Of the window, and not of the block.
    pub(super) fn label(&mut self, session: &str) -> Label {
        let tab = self.tab(session);
        self.person.window(&tab).label
    }

    pub(super) fn rename(&mut self, session: &str, label: Option<&str>) {
        let tab = self.tab(session);
        self.person.rename(&tab, label);
    }

    /// Takes its pane out of the window. The agent goes on in no window.
    fn detach(&mut self, session: &str) {
        let tab = self.tab(session);
        let args = json!({"session_id":tab.session(),"block_id":tab.block()});
        person(&self.server, "session.detach_block", args);
        self.settle();
        assert_eq!(self.person.driver.window(&tab).unwrap(), None);
    }

    /// Puts its pane beside the other's, wherever it was before.
    fn put_beside(&mut self, session: &str, other: &str) {
        let [tab, there] = [session, other].map(|id| self.tab(id));
        let args = json!({"session_id":tab.session(),"block_id":tab.block(),
            "anchor_block_id":there.block(),"direction":"horizontal","side":"after"});
        person(&self.server, "session.move_block", args);
        self.settle();
    }

    fn is_guest(&mut self, session: &str) -> bool {
        let session = self.engine().log.session(session).unwrap();
        session.names().unwrap().is_guest()
    }

    pub(super) fn tell(&mut self, session: &str, label: Option<&str>, taken: u32) {
        let label = label.map(str::to_owned);
        self.engine().name(session, label, taken).unwrap();
    }

    /// What the worker has not taken.
    pub(super) fn untaken(&mut self) -> Vec<(String, u32, Label)> {
        let renamed = |report| match report {
            HostReport::Renamed {
                session,
                count,
                label,
            } => (session, count, label),
            other => panic!("{other:?}"),
        };
        self.engine().renames().into_iter().map(renamed).collect()
    }

    /// Until onod knows of all that has happened, and has nothing to ask or to write.
    pub(super) fn settle(&mut self) {
        let is_idle = |e: &Engine| {
            let link = e.link.as_ref();
            link.is_some_and(|link| !link.asks_any())
                && e.tabs.values().all(|id| {
                    let names = e.log.session(id).unwrap().names();
                    names
                        .is_none_or(|names| !names.wants_read() && names.stored().writing.is_none())
                        && e.seen.get(id).is_none_or(|seen| !seen.wants_read())
                })
        };
        // A write is followed by its event, and an event by a write.
        for _ in 0..3 {
            until(self.engine(), "labels", is_idle);
            let seq = Arc::clone(self.engine().link.as_ref().unwrap().driver());
            let seq = seq.tabs().unwrap().seq;
            until(self.engine(), "events", |e| {
                e.link.as_ref().is_some_and(|link| link.taken() >= seq)
            });
            self.engine().step().unwrap();
        }
        until(self.engine(), "labels", is_idle);
    }

    pub(super) fn stop(&mut self) {
        self.engine = None;
    }

    /// onod is there again, and has not heard of Rex.
    pub(super) fn start(&mut self) {
        self.stop();
        let settings = settings(&self.state, &self.server.socket);
        self.engine = Some(Engine::open(settings).unwrap());
    }

    pub(super) fn restart(&mut self) {
        self.start();
        self.settle();
    }

    /// As if an onod from before the RFD had written the files.
    fn forget_names(&mut self) {
        self.stop();
        for entry in std::fs::read_dir(self.state.join("sessions")).unwrap() {
            let file = entry.unwrap().path();
            if file.extension().is_none_or(|ending| ending != "session") {
                continue;
            }
            let mut image: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert!(image.as_object_mut().unwrap().remove("names").is_some());
            std::fs::write(&file, serde_json::to_vec(&image).unwrap()).unwrap();
        }
    }
}

fn report_of(command: &HostCommand, result: HostResult) -> HostReport {
    super::report(&command.request, &command.session, result)
}

pub(super) fn renamed(session: &str, count: u32, label: Option<&str>) -> (String, u32, Label) {
    (session.into(), count, label.map(str::to_owned))
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_new_tab_is_called_like_its_agent_whatever_title_that_sets() {
    for label in [Some("🔥 Fix login"), Some("Fix login"), Some("🔥"), None] {
        let mut rig = Rig::new();
        let agent =
            "#!/bin/sh\nwhile :; do printf '\\033]0;Busy\\007\\033]2;Busy\\007'; sleep 0.1; done\n";
        std::fs::write(rig.state.join("agent"), agent).unwrap();
        rig.open("s", label, None);
        assert_eq!(rig.label("s").as_deref(), label);
        rig.settle();
        thread::sleep(Duration::from_millis(300));
        rig.settle();
        assert_eq!(rig.label("s").as_deref(), label);
        assert_eq!(rig.untaken(), []);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_rename_on_either_side_reaches_the_other_once() {
    let mut rig = Rig::with(Some("Old"));
    rig.tell("s", Some("🔥 New"), 0);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("🔥 New"));
    assert_eq!(rig.untaken(), [], "that was no person");

    rig.rename("s", Some("Mine"));
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("s", 1, Some("Mine"))]);
    // One that the worker sent before it heard of that.
    rig.tell("s", Some("Crossed"), 0);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("Mine"));
    rig.tell("s", Some("Mine"), 1);
    rig.settle();
    assert_eq!(rig.untaken(), []);

    // Without a label the tab has Rex's own, and the agent has no name.
    rig.rename("s", None);
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("s", 2, None)]);
    rig.tell("s", None, 2);
    rig.tell("s", Some("Again"), 2);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("Again"));
    rig.tell("s", None, 2);
    rig.settle();
    assert_eq!(rig.label("s"), None);
    assert_eq!(rig.untaken(), []);
}

/// The worker keeps the emoji, so onod puts it back. Whatever the person types meanwhile
/// is a rename too, whether Rex takes it before that write or after it.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_rename_beside_the_write_that_puts_the_emoji_back_is_never_lost() {
    let mut rig = Rig::with(Some("🔥 Old"));
    let tab = rig.tab("s");
    let mut taken = 0;
    for n in 0..60 {
        let [first, second] = ["first", "second"].map(|name| format!("{name} {n}"));
        rig.rename("s", Some(&first));
        rig.settle();
        taken += 1;
        assert_eq!(rig.untaken(), [renamed("s", taken, Some(&first))]);
        rig.tell("s", Some(&format!("🔥 {first}")), taken);
        let person = Person::at(&rig.server);
        thread::scope(|scope| {
            let typing = scope.spawn(|| {
                thread::sleep(Duration::from_millis(n));
                person.rename(&tab, Some(&second));
            });
            while !typing.is_finished() {
                rig.engine().step().unwrap();
            }
        });
        rig.settle();
        taken += 1;
        assert_eq!(rig.untaken(), [renamed("s", taken, Some(&second))], "{n}");
        rig.tell("s", Some(&format!("🔥 {second}")), taken);
        rig.settle();
        assert_eq!(rig.label("s"), Some(format!("🔥 {second}")));
        assert_eq!(rig.untaken(), [], "its own write is no rename");
    }
}

/// That is how a person takes only the emoji away, so the worker has to hear of both.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_label_that_is_cleared_and_typed_again_beside_a_correction_is_told_twice() {
    let mut rig = Rig::with(Some("🔥 Old"));
    let tab = rig.tab("s");
    let mut taken = 0;
    for n in 0..30 {
        rig.rename("s", Some("one"));
        rig.settle();
        taken += 1;
        rig.tell("s", Some("🔥 one"), taken);
        rig.engine().drain_reports();
        let person = Person::at(&rig.server);
        thread::scope(|scope| {
            let typing = scope.spawn(|| {
                thread::sleep(Duration::from_millis(n * 2));
                person.rename(&tab, None);
                person.rename(&tab, Some("two"));
            });
            while !typing.is_finished() {
                rig.engine().step().unwrap();
            }
        });
        rig.settle();
        let told = [(1, None), (2, Some("two"))].map(|(more, label)| HostReport::Renamed {
            session: "s".into(),
            count: taken + more,
            label: label.map(str::to_owned),
        });
        assert_eq!(rig.engine().drain_reports(), told, "{n}");
        taken += 2;
        rig.tell("s", Some("two"), taken);
        rig.settle();
        assert_eq!(rig.label("s").as_deref(), Some("two"));
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_emoji_is_put_back_after_a_restart_too() {
    for is_told_before in [true, false] {
        let mut rig = Rig::with(Some("🔥 Old"));
        rig.rename("s", Some("ono"));
        rig.settle();
        if is_told_before {
            rig.tell("s", Some("🔥 ono"), 1);
        }
        // Rex has not been asked, or the worker has not answered.
        rig.restart();
        if !is_told_before {
            assert_eq!(rig.untaken(), [renamed("s", 1, Some("ono"))]);
            rig.tell("s", Some("🔥 ono"), 1);
            rig.settle();
        }
        assert_eq!(rig.label("s").as_deref(), Some("🔥 ono"));
        let tab = rig.tab("s");
        let before = rig.person.window(&tab).revision;
        rig.restart();
        assert_eq!(
            rig.person.window(&tab).revision,
            before,
            "one write is enough"
        );
        assert_eq!(rig.untaken(), []);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_label_that_rex_refuses_stops_no_agent_and_is_asked_for_once() {
    let mut rig = Rig::with(Some("a\tb"));
    assert_eq!(rig.label("s"), None);
    assert_eq!(rig.untaken(), []);
    let long = "x".repeat(129);
    rig.tell("s", Some(&long), 0);
    rig.settle();
    rig.restart();
    assert_eq!((rig.label("s"), rig.untaken()), (None, vec![]));
    let log = std::fs::read_to_string(rig.state.join("onod.log")).unwrap();
    assert_eq!(log.matches("Rex takes no such label").count(), 2, "{log}");
    rig.tell("s", Some("Good"), 0);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("Good"));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_without_an_answer_ends_with_the_name_of_now() {
    let mut rig = Rig::new();
    let open = rig.opening("s", Some("First"), None);
    unanswered(rig.engine(), &open);
    // It comes ahead of the tab, as an assignment can.
    rig.tell("s", Some("Second"), 0);
    until(rig.engine(), "the tab", |e| e.known("s"));
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("Second"));
    assert_eq!(rig.untaken(), []);
    assert_eq!(tab_count(rig.engine()), 1);
    assert!(rig.engine().early_names.is_empty());
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_name_that_comes_before_its_tab_is_kept_for_this_link_only() {
    for (host, expected) in [("mac", Some("New")), ("another", Some("Old"))] {
        let mut rig = Rig::new();
        rig.engine().replay(&linked_as("mac"));
        let open = rig.opening("s", Some("Old"), None);
        let work = work(rig.engine(), &open);
        rig.tell("s", Some("New"), 0);
        rig.tell("not opening", Some("New"), 0);
        rig.engine().replay(&linked_as(host));
        assert!(!rig.engine().early_names.contains_key("not opening"));
        rig.engine().complete(work.run()).unwrap();
        rig.settle();
        assert_eq!(rig.label("s").as_deref(), expected, "{host}");
        assert_eq!(rig.untaken(), []);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn what_was_renamed_while_onod_was_away_is_found_on_either_side() {
    // (in Rex, in ono, both afterwards, reported)
    for (in_rex, in_ono, expected, reported) in [
        (Some("Mine"), None, "Mine", true),
        (None, Some("Theirs"), "Theirs", false),
        // The person was at the tab, and the worker has not heard of it yet.
        (Some("Mine"), Some("Theirs"), "Mine", true),
    ] {
        let mut rig = Rig::with(Some("Old"));
        let tab = rig.tab("s");
        rig.stop();
        if in_rex.is_some() {
            rig.person.rename(&tab, in_rex);
        }
        rig.restart();
        rig.tell("s", Some(in_ono.unwrap_or("Old")), 0);
        rig.settle();
        assert_eq!(rig.label("s").as_deref(), Some(expected));
        let report = renamed("s", 1, Some(expected));
        let reports: Vec<_> = reported.then_some(report).into_iter().collect();
        assert_eq!(rig.untaken(), reports);
        // It comes again until it is taken.
        rig.restart();
        assert_eq!(rig.untaken(), reports);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_tab_of_an_older_onod_gets_its_agents_name() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum First {
        Rex,
        Worker,
    }
    // (label, name, renamed in between, both afterwards, reported)
    for (label, name, between, expected, reported) in [
        (None, Some("Agent"), None, "Agent", false),
        (Some("Tab"), Some("Agent"), None, "Agent", false),
        (Some("Tab"), None, None, "Tab", true),
        (Some("Tab"), Some("Agent"), Some("Mine"), "Mine", true),
    ] {
        for first in [First::Rex, First::Worker] {
            let what = format!("{label:?}, {name:?}, {between:?}, {first:?}");
            // Only a rename that onod can tell from what was there before counts.
            if between.is_some() && first == First::Worker {
                continue;
            }
            let mut rig = Rig::with(label);
            rig.forget_names();
            rig.start();
            if first == First::Rex {
                rig.settle();
                let session = rig.engine().log.session("s").unwrap();
                assert_eq!(session.names().unwrap().stored().stage, Stage::Read);
                assert_eq!(rig.label("s").as_deref(), label, "{what}");
                assert_eq!(rig.untaken(), [], "{what}");
            }
            if between.is_some() {
                rig.rename("s", between);
            }
            // The worker has taken three renames before.
            rig.tell("s", name, 3);
            rig.settle();
            assert_eq!(rig.label("s").as_deref(), Some(expected), "{what}");
            let report = renamed("s", 4, Some(expected));
            let reports: Vec<_> = reported.then_some(report).into_iter().collect();
            assert_eq!(rig.untaken(), reports, "{what}");
            // From here on it is like any other.
            let count = if reported { 5 } else { 4 };
            rig.rename("s", Some("Later"));
            rig.settle();
            assert_eq!(
                rig.untaken(),
                [renamed("s", count, Some("Later"))],
                "{what}"
            );
        }
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_write_whose_answer_was_lost_is_nobodys_rename() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Done {
        Never,
        Before,
        /// When onod is back already.
        Late,
    }
    for done in [Done::Never, Done::Before, Done::Late] {
        let mut rig = Rig::with(Some("Old"));
        let tab = rig.tab("s");
        rig.tell("s", Some("Asked"), 0);
        let engine = rig.engine();
        let era = engine.era().unwrap();
        // It is on file, and onod is gone before Rex says a word.
        let write = engine.log.names("s", |names| names.write(&era)).unwrap();
        assert_eq!(write.unwrap().label.as_deref(), Some("Asked"));
        rig.stop();
        if done == Done::Before {
            rig.person.rename(&tab, Some("Asked"));
        }
        rig.start();
        rig.tell("s", Some("Newer"), 0);
        rig.settle();
        if done == Done::Late {
            rig.person.rename(&tab, Some("Asked"));
            rig.settle();
        }
        assert_eq!(rig.label("s").as_deref(), Some("Newer"), "{done:?}");
        assert_eq!(rig.untaken(), [], "{done:?}");
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_window_keeps_the_name_of_the_agent_that_was_there_first() {
    for restarted in [false, true] {
        let mut rig = Rig::with(Some("First"));
        rig.open("t", Some("Second"), Some("s"));
        rig.settle();
        let same = [rig.label("s"), rig.label("t")];
        assert_eq!(same, [Some("First".into()), Some("First".into())]);
        // The other's name is its own affair, and a rename is the first one's.
        rig.tell("t", Some("Still second"), 0);
        rig.rename("s", Some("Mine"));
        rig.settle();
        assert_eq!(rig.label("t").as_deref(), Some("Mine"));
        assert_eq!(rig.untaken(), [renamed("s", 1, Some("Mine"))]);
        rig.tell("s", Some("Mine"), 1);
        if restarted {
            rig.restart();
        }

        let first = rig.tab("s");
        let args = json!({"session_id":first.session(),"block_id":first.block(),"undoable":false});
        person(&rig.server, "block.close", args);
        until(rig.engine(), "the end", |e| {
            e.log.session("s").unwrap().ended()
        });
        rig.settle();
        assert_eq!(rig.label("t").as_deref(), Some("Mine"), "nobody renamed it");
        assert_eq!(rig.untaken(), []);
        rig.rename("t", Some("Ours"));
        rig.settle();
        assert_eq!(rig.untaken(), [renamed("t", 1, Some("Ours"))]);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_that_is_left_in_a_window_without_a_name_gives_it_its_own() {
    let mut rig = Rig::with(None);
    rig.open("t", Some("Second"), Some("s"));
    rig.settle();
    assert_eq!(rig.label("t"), None, "it is the first one's window");
    let first = rig.tab("s");
    let args = json!({"session_id":first.session(),"block_id":first.block(),"undoable":false});
    person(&rig.server, "block.close", args);
    until(rig.engine(), "the end", |e| {
        e.log.session("s").unwrap().ended()
    });
    rig.settle();
    assert_eq!(rig.label("t").as_deref(), Some("Second"));
    assert_eq!(rig.untaken(), []);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_pane_that_leaves_keeps_its_agents_name_and_leaves_the_window_to_the_other() {
    let mut rig = Rig::with(None);
    rig.open("t", Some("Second"), Some("s"));
    rig.open("elsewhere", Some("Elsewhere"), None);
    rig.settle();
    rig.tell("s", Some("First"), 0);
    rig.settle();
    rig.put_beside("s", "elsewhere");
    // Nobody has renamed anything. Each window goes on with the name that it had.
    assert_eq!(rig.label("s").as_deref(), Some("Elsewhere"));
    assert_eq!(rig.label("t").as_deref(), Some("First"));
    assert_eq!(rig.untaken(), []);
    rig.rename("t", Some("Left behind"));
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("t", 1, Some("Left behind"))]);
    rig.tell("t", Some("Left behind"), 1);

    // Without a window there is nothing to call by a name, until it is back in one.
    rig.detach("s");
    rig.tell("s", Some("Detached"), 0);
    rig.settle();
    assert_eq!(rig.label("elsewhere").as_deref(), Some("Elsewhere"));
    assert_eq!(rig.untaken(), []);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_detached_pane_leaves_its_window_to_the_other_and_comes_back_as_a_guest() {
    let mut rig = Rig::with(Some("First"));
    rig.open("t", Some("Second"), Some("s"));
    rig.settle();
    assert!(!rig.is_guest("s") && rig.is_guest("t"));

    rig.detach("s");
    rig.tell("s", Some("Away"), 0);
    rig.settle();
    assert_eq!(rig.label("t").as_deref(), Some("First"), "it is not there");
    assert_eq!(rig.untaken(), []);
    rig.rename("t", Some("Ours"));
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("t", 1, Some("Ours"))]);
    rig.tell("t", Some("Ours"), 1);

    rig.put_beside("s", "t");
    assert!(rig.is_guest("s") && !rig.is_guest("t"));
    rig.tell("s", Some("Back"), 0);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("Ours"));
    assert_eq!(rig.untaken(), []);
    rig.rename("s", Some("Still ours"));
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("t", 2, Some("Still ours"))]);
}

/// onod reads the tabs in the order of their blocks. So either agent can be the first
/// that it hears of, and the one in no window must not pass for the owner until then.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_window_that_was_left_to_another_agent_stays_with_it_after_a_restart() {
    for is_older in [false, true] {
        let mut rig = Rig::new();
        if is_older {
            rig.open("t", Some("Second"), None);
        }
        rig.open("s", Some("First"), None);
        if is_older {
            rig.settle();
            rig.put_beside("t", "s");
        } else {
            rig.open("t", Some("Second"), Some("s"));
        }
        rig.settle();
        assert_eq!(rig.tab("t").block() < rig.tab("s").block(), is_older);
        rig.detach("s");
        rig.tell("t", Some("Mine"), 0);
        rig.settle();
        assert_eq!(rig.label("t").as_deref(), Some("Mine"));

        // Renamed in Rex while onod is away.
        let tab = rig.tab("t");
        rig.stop();
        rig.person.rename(&tab, Some("Ours"));
        rig.restart();
        assert!(!rig.is_guest("t"), "older: {is_older}");
        let report = [renamed("t", 1, Some("Ours"))];
        assert_eq!(rig.untaken(), report, "older: {is_older}");
        rig.tell("t", Some("Ours"), 1);

        // Renamed in ono while it is away.
        rig.start();
        rig.tell("t", Some("Theirs"), 1);
        rig.settle();
        let label = rig.label("t");
        assert_eq!(label.as_deref(), Some("Theirs"), "older: {is_older}");
        assert_eq!(rig.untaken(), []);
        rig.put_beside("s", "t");
        assert!(rig.is_guest("s") && !rig.is_guest("t"));
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_window_takes_its_name_along_and_can_be_renamed_there() {
    let mut rig = Rig::with(Some("Old"));
    let tab = rig.tab("s");
    for n in 0..5 {
        rig.rename("s", Some(&format!("n{n}")));
    }
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("s", 5, Some("n4"))]);
    rig.tell("s", Some("n4"), 5);
    let before = rig.person.window(&tab).revision;
    move_away(&rig.server, tab.session(), tab.block());
    rig.settle();
    assert_eq!(rig.untaken(), [], "to move is not to rename");
    assert!(rig.person.window(&tab).revision < before);
    rig.person.rename(&tab, Some("There"));
    rig.settle();
    assert_eq!(rig.untaken(), [renamed("s", 6, Some("There"))]);
    rig.tell("s", Some("Back"), 6);
    rig.settle();
    assert_eq!(rig.person.window(&tab).label.as_deref(), Some("Back"));
}

/// Four clients rename the tab while onod does. All that it reports is theirs.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn no_rename_is_reported_that_no_other_client_made() {
    let mut rig = Rig::with(Some("Old"));
    let tab = rig.tab("s");
    let done = AtomicBool::new(false);
    let mut reported = Vec::new();
    let people: Vec<_> = (0..4).map(|_| Person::at(&rig.server)).collect();
    thread::scope(|scope| {
        let threads: Vec<_> = people
            .iter()
            .enumerate()
            .map(|(n, person)| {
                let tab = &tab;
                scope.spawn(move || {
                    for m in 0..25 {
                        person.rename(tab, Some(&format!("person {n} {m}")));
                        thread::sleep(Duration::from_millis(10 + (n as u64 * 7 + m * 13) % 31));
                    }
                })
            })
            .collect();
        scope.spawn(|| {
            for thread in threads {
                thread.join().unwrap();
            }
            done.store(true, Ordering::Relaxed);
        });
        let (mut taken, mut n) = (0, 0);
        while !done.load(Ordering::Relaxed) {
            rig.engine().step().unwrap();
            for report in rig.engine().drain_reports() {
                if let HostReport::Renamed { count, label, .. } = report {
                    taken = count;
                    reported.push(label.unwrap());
                }
            }
            // Not each time, or no other label would last until onod hears of it.
            n += 1;
            if n % 5 == 0 {
                rig.tell("s", Some(&format!("ono {n}")), taken);
            }
            thread::sleep(Duration::from_millis(2));
        }
    });
    assert!(reported.len() > 5, "{reported:?}");
    let is_theirs = |label: &String| label.starts_with("person ");
    assert!(reported.iter().all(is_theirs), "{reported:?}");
    rig.settle();
    let taken = rig.engine().log.session("s").unwrap();
    let taken = taken.names().unwrap().stored().renames;
    rig.tell("s", Some("The end"), taken);
    rig.settle();
    assert_eq!(rig.label("s").as_deref(), Some("The end"));
    assert_eq!(rig.untaken(), []);
}

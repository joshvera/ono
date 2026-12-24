//! Which text of a transcript is a session's, and how the worker gets a page of it. The
//! daemon and the files are real. The test plays the harness and the worker.
//! What a page shows of each harness is in `crates/ono-harnesses/tests/history.rs`.
mod common;
#[path = "common/machine.rs"]
mod machine;
use common::*;
use machine::*;
use ono_harnesses::{Moment, event::*, history::*};
use ono_rex::*;
use onod::{
    delivery::{Conversation, Part, Sighting, Source},
    names::Names,
    process::ProcessIdentity,
};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::TcpStream,
    path::PathBuf,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{Request, Response},
};

/// An agent in a tab, and the files that it writes.
struct Agent {
    host: Host,
    conversation: Conversation,
}

impl Agent {
    fn new(harness: Harness) -> Self {
        Self::on(Host::new(harness))
    }
    fn on(host: Host) -> Self {
        let mut agent = Self {
            conversation: Conversation {
                id: String::new(),
                transcript: None,
            },
            host,
        };
        agent.goes_to("c1");
        agent
    }
    /// The conversation that its next hooks name.
    fn goes_to(&mut self, id: &str) {
        let dir = &self.host.dir.0;
        let path = match self.host.s().harness() {
            Harness::Agy => dir.join(".gemini").join(id).join("transcript_full.jsonl"),
            _ => dir.join("projects/work").join(format!("{id}.jsonl")),
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        self.conversation = Conversation {
            id: id.into(),
            transcript: Some(path),
        };
    }
    fn path(&self) -> PathBuf {
        self.conversation.transcript.clone().unwrap()
    }
    fn length(&self) -> u64 {
        fs::metadata(self.path()).map_or(0, |found| found.len())
    }
    fn write(&self, line: &Value) {
        let mut options = OpenOptions::new();
        let mut file = options.append(true).create(true).open(self.path()).unwrap();
        writeln!(file, "{line}").unwrap();
    }
    fn prompt(&self, native: &str, text: &str) {
        self.write(&match self.host.s().harness() {
            Harness::Agy => json!({ "type": "USER_INPUT",
                "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>") }),
            _ => json!({ "type": "user", "origin": { "kind": "human" }, "promptId": native,
                "message": { "content": text } }),
        });
    }
    fn say(&self, text: &str) {
        self.write(&match self.host.s().harness() {
            Harness::Agy => json!({ "type": "PLANNER_RESPONSE", "content": text }),
            _ => json!({ "type": "assistant", "message": { "stop_reason": "end_turn",
                "content": [{ "type": "text", "text": text }] } }),
        });
    }
    /// What `Engine::hook` does with a hook.
    fn hook(&mut self, moment: Moment, prompt: Option<(&str, &str)>) -> bool {
        let harness = self.host.s().harness();
        let has_native = matches!(harness, Harness::Claude | Harness::Codex);
        let native = prompt.map(|(native, _)| native).filter(|_| has_native);
        let sighting = Sighting::new(harness, &self.conversation, &moment, native);
        let Host { log, tab, time, .. } = &mut self.host;
        log.see("s", sighting.as_ref()).unwrap();
        let text = prompt.map(|(_, text)| text);
        let typed = log.hook("s", moment.clone(), text, tab, time).unwrap();
        log.converse("s", self.conversation.clone(), &moment, typed)
            .unwrap();
        typed
    }
    /// The hook of the prompt that onod has just typed. The agent writes it afterwards,
    /// except `agy`.
    fn takes(&mut self, attempt: &str) {
        assert_eq!(self.host.send(attempt), busy(BusyState::Typing));
        let text = self.host.tab.pastes.last().unwrap().clone();
        let is_written_first = self.host.s().harness() == Harness::Agy;
        if is_written_first {
            self.prompt(attempt, &text);
        }
        assert!(self.hook(Moment::Prompt, Some((attempt, &text))));
        if !is_written_first {
            self.prompt(attempt, &text);
        }
    }
    fn turn(&mut self, attempt: &str, answer: &str) -> String {
        if self.host.s().records().is_empty() {
            self.host.report(Status::Idle);
        }
        self.takes(attempt);
        self.host.report(Status::Working);
        self.say(answer);
        self.host.report(Status::Done);
        self.turn_of(attempt)
    }
    /// One that a person typed.
    fn persons_turn(&mut self, prompt: &str, answer: &str) {
        self.hook(Moment::Prompt, Some(("person", prompt)));
        self.prompt("person", prompt);
        self.host.report(Status::Working);
        self.say(answer);
        self.host.report(Status::Done);
    }
    fn turn_of(&self, attempt: &str) -> String {
        let mut links = self.host.s().links();
        let turn = links.find_map(|report| match report {
            HostReport::TurnLinked { key, turn } if key.attempt == attempt => Some(turn),
            _ => None,
        });
        turn.unwrap()
    }
    fn source(&self, turn: &str) -> Source {
        self.source_at(turn, Instant::now()).unwrap()
    }
    fn source_at(&self, turn: &str, now: Instant) -> Result<Source, HistoryRefusal> {
        self.host.s().source(Some(turn), None, now)
    }
    fn part(&self) -> Part {
        self.host
            .s()
            .source(None, None, Instant::now())
            .unwrap()
            .part
    }
}

// ─── What onod keeps ─────────────────────────────────────────────────────────

/// `confirmation` makes the link only with the next `working`. By then the prompt is
/// in the file, and a search from there on would miss it.
#[test]
fn the_length_is_that_at_the_hook_however_long_working_takes() {
    let mut agent = Agent::new(Harness::Claude);
    agent.persons_turn("before", "text");
    let hooked = agent.length();
    agent.takes("a");
    assert!(agent.host.s().awaiting_link());
    agent.say("already answered");
    agent.host.report(Status::Working);
    let turn = agent.turn_of("a");
    let source = agent.source(&turn);
    let (place, ending) = source.turn.unwrap();
    let linked = &source.linked[place];
    assert_eq!((linked.hooked, linked.until), (hooked, None));
    assert_eq!(linked.native.as_deref(), Some("a"));
    assert_eq!(ending, Ending::Fresh, "it runs");
    let is_around = |text: String| {
        let mut pairs = linked.markers.iter();
        pairs.any(|m| text.starts_with(&m.opening) && text.ends_with(&m.closing))
    };
    assert!(is_around(typed_text("a")) && is_around(old_text("a")));
}

#[test]
fn a_turn_from_an_older_onod_is_still_read_without_its_markers() {
    for harness in [Harness::Claude, Harness::Agy] {
        let mut agent = Agent::new(harness);
        agent.host.report(Status::Idle);
        assert_eq!(agent.host.send("a"), busy(BusyState::Typing));
        *agent.host.tab.pastes.last_mut().unwrap() = old_text("a");
        let text = old_text("a");
        if harness == Harness::Agy {
            agent.prompt("a", &text);
        }
        assert!(agent.hook(Moment::Prompt, Some(("a", &text))));
        if harness != Harness::Agy {
            agent.prompt("a", &text);
        }
        agent.host.report(Status::Working);
        agent.say("one");
        agent.host.report(Status::Done);
        let turn = agent.turn_of("a");
        agent.host = agent.host.reopen();

        let source = agent.source(&turn);
        let (place, ending) = source.turn.unwrap();
        let file = fs::File::open(&source.part.path).unwrap();
        let range = (0, source.part.end);
        let id = &source.part.conversation;
        let path = &source.part.path;
        let transcript = Transcript::open(harness, id, path, &file, range, &source.linked).unwrap();
        let page = transcript.read(&Query {
            turn: Some((&source.linked[place], ending)),
            from: HistoryEnd::Start,
            position: None,
            limit: 10,
        });
        let items = page.unwrap().items;
        let HistoryContent::User { text, .. } = &items[0].content else {
            panic!("no prompt: {items:?}");
        };
        assert_eq!(text, "private prompt", "{harness:?}");
        assert_eq!(items[0].message.as_deref(), Some("m"), "{harness:?}");
        assert_eq!(items.len(), 2, "{harness:?}");
    }
}

#[test]
fn the_length_at_the_end_of_a_turn_is_kept_only_if_onod_saw_that_end() {
    let mut agent = Agent::new(Harness::Claude);
    let seen = agent.turn("a", "one");
    let end = agent.length();
    agent.takes("b");
    agent.host.report(Status::Working);
    agent.say("two");
    let unseen = agent.turn_of("b");
    // onod was away when it ended.
    agent.host = agent.host.reopen();
    agent.host.queue(RecordId::Main, Status::Done);
    agent.host.tab.pending.clear();
    agent.host.read();
    assert_eq!(agent.host.s().turn(), None);
    let until = |turn: &str| {
        let source = agent.source(turn);
        source.linked[source.turn.unwrap().0].until
    };
    assert_eq!((until(&seen), until(&unseen)), (Some(end), None));
}

#[test]
fn a_turn_may_miss_its_end_for_five_seconds_unless_somebody_stopped_it() {
    let mut agent = Agent::new(Harness::Codex);
    let done = agent.turn("a", "one");
    // After the turn, which can take more than a second on a busy machine.
    let now = Instant::now();
    let ending = |agent: &Agent, turn: &str, after| {
        let source = agent.source_at(turn, now + Duration::from_secs(after));
        source.unwrap().turn.unwrap().1
    };
    assert_eq!(ending(&agent, &done, 4), Ending::Fresh);
    assert_eq!(ending(&agent, &done, 6), Ending::Over);
    agent.takes("b");
    agent.host.report(Status::Working);
    let turn = agent.turn_of("b");
    assert_eq!(ending(&agent, &turn, 1000), Ending::Fresh, "it runs");
    agent.host.report(Status::Idle);
    assert_eq!(ending(&agent, &turn, 0), Ending::Interrupted);
}

#[test]
fn a_hook_that_names_another_file_begins_another_part() {
    let mut agent = Agent::new(Harness::Claude);
    let first = agent.turn("a", "one");
    let end = agent.length();
    agent.goes_to("c2");
    agent.hook(Moment::Clear, None);
    // It is written only with the next prompt.
    assert_eq!((agent.part().begin, agent.part().file), (0, None));
    let second = agent.turn("b", "two");
    assert!(agent.part().file.is_some());

    let old = agent.source(&first);
    assert_eq!((old.number, old.part.end), (0, Some(end)));
    assert_eq!(old.linked.len(), 1);
    let new = agent.source(&second);
    assert_eq!((new.number, new.part.end), (1, None));

    // Whatever others wrote there meanwhile is not this session's.
    agent.goes_to("c1");
    agent.persons_turn("somebody else's", "text");
    agent.say("CANARY");
    let begin = agent.length();
    agent.goes_to("c2");
    agent.hook(Moment::Stopped { background: false }, None);
    agent.goes_to("c1");
    agent.hook(Moment::Start, None);
    let part = agent.part();
    assert_eq!((part.begin, part.end), (begin, None));
}

#[test]
fn a_part_ends_with_its_session_and_where_onod_last_saw_it_if_nobody_saw_the_end() {
    for is_seen in [true, false] {
        let mut agent = Agent::new(Harness::Claude);
        agent.turn("a", "one");
        let known = agent.length();
        agent.say("last words, or another session's");
        let all = agent.length();
        if !is_seen {
            agent.host = agent.host.reopen();
        }
        agent.host.tab.missing = true;
        agent.host.block_closes();
        agent.host.seconds(200);
        assert!(agent.host.s().ended());
        let expected = if is_seen { all } else { known };
        assert_eq!(agent.part().end, Some(expected), "seen: {is_seen}");
        // The hooks of whoever goes on there change nothing.
        agent.say("CANARY");
        agent.hook(Moment::Start, None);
        assert_eq!(agent.part().end, Some(expected));
    }
}

#[test]
fn an_adoption_begins_a_part_of_its_own_and_before_it_nothing_is_kept() {
    let agent = Some(ProcessIdentity {
        pid: 4711,
        started: 0,
    });
    let mut host = Host::with_agent(Harness::Claude, agent);
    host.tab.reporter = Some(4711);
    let mut agent = Agent::on(host);
    agent.host.report(Status::Idle);
    agent.persons_turn("private", "CANARY");
    let source = |agent: &Agent| agent.host.s().source(None, None, Instant::now());
    assert_eq!(source(&agent).unwrap_err(), HistoryRefusal::Unsupported);
    let line = agent.length();
    let adopt = |agent: &mut Agent| {
        let names = Names::adopted(Some("Mine".into()), None);
        agent.host.log.adopt("s", names).unwrap();
    };
    adopt(&mut agent);
    assert_eq!((agent.part().begin, agent.part().end), (line, None));
    let turn = agent.turn("a", "one");
    assert_eq!(agent.source(&turn).number, 0);

    // Not for an account that does not have it.
    agent.host.log.let_go("s").unwrap();
    assert_eq!(source(&agent).unwrap_err(), HistoryRefusal::Unsupported);
    let line = agent.length();
    adopt(&mut agent);
    assert_eq!(agent.part().begin, line);
    let old = agent.source_at(&turn, Instant::now());
    assert_eq!(old.unwrap_err(), HistoryRefusal::TurnUnmapped);
}

#[test]
fn a_session_file_from_before_has_no_turn_to_read_and_begins_a_part_with_its_next_hook() {
    let mut agent = Agent::new(Harness::Claude);
    let turn = agent.turn("a", "one");
    let file = fs::read_dir(&agent.host.dir.0).unwrap();
    let mut file = file.map(|entry| entry.unwrap().path());
    let file = file.find(|p| p.extension().is_some_and(|x| x == "session"));
    let file = file.unwrap();
    let Host {
        log,
        dir,
        tab,
        time,
    } = agent.host;
    drop(log);
    let mut old: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for added in ["parts", "located"] {
        assert!(old.as_object_mut().unwrap().remove(added).is_some());
    }
    fs::write(&file, old.to_string()).unwrap();
    let log = onod::log::Log::open(&dir.0).unwrap();
    agent.host = Host {
        log,
        dir,
        tab,
        time,
    };
    let source = agent.source_at(&turn, Instant::now());
    assert_eq!(source.unwrap_err(), HistoryRefusal::TurnUnmapped);
    let begin = agent.length();
    agent.hook(Moment::Stopped { background: false }, None);
    assert_eq!(agent.part().begin, begin);
}

// ─── What the worker gets ────────────────────────────────────────────────────

/// The worker's end of the connection for transcripts.
struct Reader(WebSocket<TcpStream>);
impl Reader {
    fn hear(&mut self) -> HistoryReply {
        loop {
            match self.0.read().unwrap() {
                Message::Text(text) if text.as_str() == "ping" => {
                    self.0.send(Message::text("pong")).unwrap();
                }
                Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
                other => panic!("{other:?}"),
            }
        }
    }
    fn ask(&mut self, read: HistoryRead) {
        let request = serde_json::to_string(&HistoryRequest::Read(read)).unwrap();
        self.0.send(Message::text(request)).unwrap();
    }
    fn read(&mut self, read: HistoryRead) -> Result<Shown, HistoryRefusal> {
        self.ask(read);
        let answer = loop {
            match self.hear() {
                // A person has changed who may read.
                HistoryReply::Hello { .. } => {}
                answer => break answer,
            }
        };
        match answer {
            HistoryReply::Page {
                items,
                cursor,
                partial,
                ..
            } => Ok(Shown {
                items,
                cursor,
                partial,
            }),
            HistoryReply::Refuse { reason, .. } => Err(reason),
            HistoryReply::Hello { .. } => unreachable!(),
        }
    }
}
#[derive(Debug, PartialEq)]
struct Shown {
    items: Vec<HistoryItem>,
    cursor: Option<String>,
    partial: bool,
}
impl Shown {
    fn texts(&self) -> Vec<&str> {
        let texts = self.items.iter().map(|item| match &item.content {
            HistoryContent::User { text, .. } | HistoryContent::Assistant { text, .. } => text,
            HistoryContent::Tool { name, .. } => name,
        });
        texts.map(String::as_str).collect()
    }
}
fn whole() -> HistoryRead {
    HistoryRead {
        id: "r".into(),
        reader: HistoryReader::Viewer,
        session: "s".into(),
        turn: None,
        from: HistoryEnd::End,
        cursor: None,
        limit: 200,
    }
}
fn of(turn: &str) -> HistoryRead {
    HistoryRead {
        turn: Some(turn.into()),
        ..whole()
    }
}
fn after(read: &HistoryRead, page: &Shown) -> HistoryRead {
    assert!(page.cursor.is_some());
    HistoryRead {
        cursor: page.cursor.clone(),
        ..read.clone()
    }
}

impl Machine {
    fn export(&self, viewer: bool, mcp: bool) {
        let config = json!({ "harnesses": {}, "history": { "viewer": viewer, "mcp": mcp } });
        fs::write(self.state().join("config.json"), config.to_string()).unwrap();
    }
    fn exporting(agent: Agent, viewer: bool, mcp: bool) -> Self {
        let mut machine = Self::new(Some(agent.host));
        machine.export(viewer, mcp);
        let link = machine.link(TOKEN);
        machine.approve(&link);
        link.save(&machine.state()).unwrap();
        machine.start();
        machine
    }
    /// The next connection of each kind, whichever comes first.
    fn accept(&self) -> (WebSocket<TcpStream>, String) {
        let mut path = String::new();
        #[allow(clippy::result_large_err)]
        let check = |request: &Request, response: Response| {
            let token = format!("Bearer {TOKEN}");
            assert_eq!(request.headers()["authorization"], token);
            path = request.uri().to_string();
            Ok(response)
        };
        let socket = tungstenite::accept_hdr(self.knock(), check).unwrap();
        (socket, path)
    }
    fn both(&self) -> (WebSocket<TcpStream>, Reader) {
        let (mut control, mut reader) = (None, None);
        while control.is_none() || reader.is_none() {
            let (socket, path) = self.accept();
            match path.as_str() {
                "/api/hosts/mac/ws" => control = Some(socket),
                "/api/hosts/mac/history" => reader = Some(Reader(socket)),
                other => panic!("{other}"),
            }
        }
        (control.unwrap(), reader.unwrap())
    }
    /// After its `hello`.
    fn reader(&self) -> (WebSocket<TcpStream>, Reader) {
        let (control, mut reader) = self.both();
        assert!(matches!(reader.hear(), HistoryReply::Hello { .. }));
        (control, reader)
    }
}

#[test]
fn a_page_has_the_turns_of_the_session_and_nothing_from_before_it() {
    for harness in [Harness::Claude, Harness::Agy] {
        let mut agent = Agent::new(harness);
        agent.prompt("x", "before this session");
        agent.say("CANARY");
        let first = agent.turn("a", "one");
        let second = agent.turn("b", "two");
        let machine = Machine::exporting(agent, true, false);
        let (_control, mut reader) = machine.reader();
        let page = reader.read(of(&first)).unwrap();
        assert_eq!(page.texts(), ["private prompt", "one"], "{harness:?}");
        assert_eq!(page.items[0].message.as_deref(), Some("m"));
        assert!(!page.partial && page.cursor.is_none());

        let page = reader.read(whole()).unwrap();
        let texts = ["private prompt", "one", "private prompt", "two"];
        assert_eq!(page.texts(), texts, "{harness:?}");
        let turns: Vec<_> = page.items.iter().map(|i| i.turn.clone().unwrap()).collect();
        assert_eq!(turns, [&first, &first, &second, &second].map(Clone::clone));
        assert!(!page.partial);

        for unknown in ["s:999", ""] {
            assert_eq!(reader.read(of(unknown)), Err(HistoryRefusal::TurnUnmapped));
        }
        let nobody = HistoryRead {
            session: "nobody".into(),
            ..whole()
        };
        assert_eq!(reader.read(nobody), Err(HistoryRefusal::Unsupported));
    }
}

#[test]
fn a_cursor_stays_in_its_file_and_the_last_page_says_that_there_is_an_older_one() {
    let mut agent = Agent::new(Harness::Claude);
    agent.turn("a", "one");
    agent.goes_to("c2");
    agent.hook(Moment::Clear, None);
    let turn = agent.turn("b", "two");
    let path = agent.path();
    let machine = Machine::exporting(agent, true, true);
    let (_control, mut reader) = machine.reader();
    let one = HistoryRead {
        limit: 1,
        reader: HistoryReader::Mcp,
        ..whole()
    };
    let last = reader.read(one.clone()).unwrap();
    assert_eq!((last.texts(), last.partial), (vec!["two"], false));
    assert!(last.cursor.as_ref().unwrap().len() <= 512);
    // What is written meanwhile is for a new read.
    let more =
        json!({ "type": "user", "origin": { "kind": "human" }, "message": { "content": "new" } });
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{more}").unwrap();
    let first = reader.read(after(&one, &last)).unwrap();
    assert_eq!(first.texts(), ["private prompt"]);
    assert!(first.partial && first.cursor.is_none());
    assert_eq!(reader.read(one.clone()).unwrap().texts(), ["new"]);

    // With other arguments it is no cursor of theirs.
    for other in [
        HistoryRead {
            from: HistoryEnd::Start,
            ..after(&one, &last)
        },
        HistoryRead {
            turn: Some(turn),
            ..after(&one, &last)
        },
    ] {
        assert_eq!(reader.read(other), Err(HistoryRefusal::StaleCursor));
    }
}

#[test]
fn an_invented_cursor_shows_nothing() {
    let mut agent = Agent::new(Harness::Claude);
    agent.prompt("x", "before this session");
    agent.say("CANARY");
    agent.turn("a", "one");
    agent.goes_to("c2");
    agent.hook(Moment::Clear, None);
    agent.turn("b", "two");
    let machine = Machine::exporting(agent, true, true);
    let (_control, mut reader) = machine.reader();
    let one = HistoryRead {
        limit: 1,
        ..whole()
    };
    let page = reader.read(one.clone()).unwrap();
    let cursor = page.cursor.clone().unwrap();
    let fields: Vec<_> = cursor.split('-').collect();
    // version, arguments, part, device, inode, end, its hash, position, items
    assert_eq!(fields.len(), 9);
    let with = |changes: &[(usize, &str)]| {
        let mut fields = fields.clone();
        for (at, value) in changes {
            fields[*at] = value;
        }
        fields.join("-")
    };
    assert!(reader.read(after(&one, &page)).is_ok());
    for invented in [
        with(&[(0, "2")]),
        with(&[(1, "0")]),
        with(&[(2, "0")]),
        with(&[(2, "7")]),
        with(&[(2, "ffffffffffffffff")]),
        with(&[(4, "1")]),
        with(&[(5, "0")]),
        with(&[(6, "0")]),
        with(&[(7, "3")]),
        with(&[(7, "ffffffffffffffff")]),
        with(&[(8, "ffffffff")]),
        with(&[(8, "100000000")]),
        with(&[(8, "+1")]),
        with(&[(8, "")]),
        format!("{cursor}-0"),
        format!("{cursor}{}", " ".repeat(600)),
        "../../etc/passwd".into(),
        String::new(),
    ] {
        let read = HistoryRead {
            cursor: Some(invented.clone()),
            ..one.clone()
        };
        assert_eq!(
            reader.read(read),
            Err(HistoryRefusal::StaleCursor),
            "{invented}"
        );
    }
}

#[test]
fn a_file_that_was_cut_replaced_or_linked_elsewhere_gives_no_next_page() {
    for case in ["cut", "replaced", "linked", "gone"] {
        let mut agent = Agent::new(Harness::Claude);
        agent.turn("a", "one");
        let path = agent.path();
        let elsewhere = agent.host.dir.0.join("elsewhere.jsonl");
        let machine = Machine::exporting(agent, true, true);
        let (_control, mut reader) = machine.reader();
        let one = HistoryRead {
            limit: 1,
            ..whole()
        };
        let page = reader.read(one.clone()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        match case {
            "cut" => fs::write(&path, &text[..text.len() / 2]).unwrap(),
            "replaced" => {
                fs::write(&elsewhere, text.replace("one", "CANARY")).unwrap();
                fs::rename(&elsewhere, &path).unwrap();
            }
            "linked" => {
                fs::rename(&path, &elsewhere).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
            }
            _ => fs::remove_file(&path).unwrap(),
        }
        let next = reader.read(after(&one, &page));
        assert_eq!(next, Err(HistoryRefusal::StaleCursor), "{case}");
        if ["replaced", "linked"].contains(&case) {
            assert_eq!(
                reader.read(whole()),
                Err(HistoryRefusal::Unsupported),
                "{case}"
            );
        }
    }
}

/// Any program in the tab can name a file in a hook.
#[test]
fn a_file_outside_the_harnesss_own_directory_or_of_another_conversation_is_not_read() {
    for case in ["outside", "through a link", "another conversation", "pipe"] {
        let mut agent = Agent::new(Harness::Claude);
        let root = agent.host.dir.0.clone();
        let outside = root.join("private");
        fs::create_dir(&outside).unwrap();
        let path = match case {
            "outside" => outside.join("c1.jsonl"),
            "through a link" => {
                std::os::unix::fs::symlink(&outside, root.join("projects/link")).unwrap();
                root.join("projects/link/c1.jsonl")
            }
            "pipe" => root.join("projects/work/c1.jsonl"),
            _ => root.join("projects/work/c9.jsonl"),
        };
        agent.conversation.transcript = Some(path.clone());
        if case == "pipe" {
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.unwrap().success());
            agent.host.report(Status::Idle);
            agent.hook(Moment::Start, None);
        } else {
            agent.turn("a", "CANARY");
        }
        let machine = Machine::exporting(agent, true, true);
        let (_control, mut reader) = machine.reader();
        assert_eq!(
            reader.read(whole()),
            Err(HistoryRefusal::Unsupported),
            "{case}"
        );
    }
}

#[test]
fn only_those_may_read_whom_the_person_lets() {
    for (viewer, mcp) in [(true, false), (false, true)] {
        let mut agent = Agent::new(Harness::Claude);
        agent.turn("a", "one");
        let machine = Machine::exporting(agent, viewer, mcp);
        let (_control, mut reader) = machine.both();
        assert_eq!(reader.hear(), HistoryReply::Hello { viewer, mcp });
        for (who, is_allowed) in [(HistoryReader::Viewer, viewer), (HistoryReader::Mcp, mcp)] {
            let read = HistoryRead {
                reader: who,
                ..whole()
            };
            match reader.read(read) {
                Ok(page) => assert!(is_allowed && page.items.len() == 2),
                Err(refusal) => {
                    assert_eq!((refusal, is_allowed), (HistoryRefusal::Denied, false));
                }
            }
        }
        // It counts at once, and within five seconds the worker hears of it.
        machine.export(mcp, viewer);
        let read = HistoryRead {
            reader: if viewer {
                HistoryReader::Viewer
            } else {
                HistoryReader::Mcp
            },
            ..whole()
        };
        assert_eq!(reader.read(read), Err(HistoryRefusal::Denied));
        let swapped = HistoryReply::Hello {
            viewer: mcp,
            mcp: viewer,
        };
        assert_eq!(reader.hear(), swapped);
        // A file that cannot be read allows nothing.
        fs::write(machine.state().join("config.json"), "{").unwrap();
        assert!(matches!(reader.0.read(), Ok(Message::Close(_))));
    }
}

#[test]
fn a_config_that_says_nothing_of_transcripts_lets_both_read() {
    let mut agent = Agent::new(Harness::Claude);
    agent.turn("a", "one");
    let mut machine = Machine::new(Some(agent.host));
    // As `ono link` wrote it before the default was on.
    fs::create_dir_all(machine.state()).unwrap();
    let config = machine.state().join("config.json");
    fs::write(&config, r#"{"harnesses":{},"path":"/bin"}"#).unwrap();
    let link = machine.link(TOKEN);
    machine.approve(&link);
    link.save(&machine.state()).unwrap();
    machine.start();
    let (_control, mut reader) = machine.both();
    let hello = HistoryReply::Hello {
        viewer: true,
        mcp: true,
    };
    assert_eq!(reader.hear(), hello);
    for who in [HistoryReader::Viewer, HistoryReader::Mcp] {
        let read = HistoryRead {
            reader: who,
            ..whole()
        };
        assert_eq!(reader.read(read).unwrap().items.len(), 2, "{who:?}");
    }
    // Without the file nobody knows whether the person had said no.
    fs::remove_file(config).unwrap();
    assert!(matches!(reader.0.read(), Ok(Message::Close(_))));
}

/// So the worker can tell that from a machine that is away.
#[test]
fn without_an_export_the_second_connection_says_so_and_reads_nothing() {
    let mut agent = Agent::new(Harness::Claude);
    agent.turn("a", "one");
    let machine = Machine::exporting(agent, false, false);
    let (_control, mut reader) = machine.both();
    let hello = |viewer, mcp| HistoryReply::Hello { viewer, mcp };
    assert_eq!(reader.hear(), hello(false, false));
    for who in [HistoryReader::Viewer, HistoryReader::Mcp] {
        let read = HistoryRead {
            reader: who,
            ..whole()
        };
        assert_eq!(reader.read(read), Err(HistoryRefusal::Denied), "{who:?}");
    }
    machine.export(true, false);
    assert_eq!(reader.hear(), hello(true, false));
    assert!(reader.read(whole()).is_ok());
}

/// One that takes a while: 60 MiB behind the prompt, in which nothing ends the turn. The
/// answer is behind them, and a page parses only 4.
fn slow() -> (Machine, String) {
    let mut agent = Agent::new(Harness::Claude);
    agent.host.report(Status::Idle);
    agent.takes("a");
    agent.host.report(Status::Working);
    let turn = agent.turn_of("a");
    let line = json!({ "type": "progress", "data": "x".repeat(1024 * 1024) });
    let text = format!("{line}\n").repeat(60);
    let mut file = OpenOptions::new().append(true).open(agent.path()).unwrap();
    file.write_all(text.as_bytes()).unwrap();
    agent.say("one");
    agent.host.report(Status::Done);
    (Machine::exporting(agent, true, true), turn)
}

#[test]
fn a_fifth_read_at_once_is_refused_and_each_answer_has_the_id_of_its_question() {
    let (machine, turn) = slow();
    let (_control, mut reader) = machine.reader();
    for id in ["1", "2", "3", "4", "5"] {
        reader.ask(HistoryRead {
            id: id.into(),
            ..of(&turn)
        });
    }
    let reason = HistoryRefusal::Busy;
    let busy = HistoryReply::Refuse {
        id: "5".into(),
        reason,
    };
    assert_eq!(reader.hear(), busy);
    let mut answered: Vec<_> = (0..4)
        .map(|_| match reader.hear() {
            HistoryReply::Page {
                id, items, cursor, ..
            } => {
                assert!(items.len() == 1 && cursor.is_some());
                id
            }
            other => panic!("{other:?}"),
        })
        .collect();
    answered.sort();
    assert_eq!(answered, ["1", "2", "3", "4"]);
    assert_eq!(reader.read(of(&turn)).unwrap().texts(), ["one"]);
}

#[test]
fn an_export_that_stops_during_a_read_holds_its_answer_back() {
    let mut agent = Agent::new(Harness::Claude);
    let turn = agent.turn("a", "one");
    let machine = Machine::exporting(agent, true, true);
    let (_control, mut reader) = machine.reader();
    let read = HistoryRead {
        reader: HistoryReader::Mcp,
        ..of(&turn)
    };
    assert!(reader.read(read.clone()).is_ok());
    // No read gets past the engine while the test has it.
    let daemon = machine.daemon.as_ref().unwrap();
    let hold = |_: &mut onod::engine::Engine| {
        reader.ask(read);
        // Time for its first look at the export. Without it the answer is the same.
        std::thread::sleep(Duration::from_millis(200));
        machine.export(true, false);
        Ok(())
    };
    daemon.with(hold).unwrap();
    let reason = HistoryRefusal::Denied;
    let denied = HistoryReply::Refuse {
        id: "r".into(),
        reason,
    };
    assert_eq!(reader.hear(), denied);
    assert!(reader.read(of(&turn)).is_ok(), "the viewer still may");
}

/// supervision_is_the_same_without_it
#[test]
fn the_first_connection_goes_on_whatever_happens_to_the_second() {
    let (machine, turn) = slow();
    let (mut control, mut reader) = machine.reader();
    let confirm = |control: &mut WebSocket<TcpStream>| {
        let key = key_of("nobody's");
        let ask = json!({ "type": "confirm", "key": key });
        control.send(Message::text(ask.to_string())).unwrap();
        let answer = HostReport::Confirmed {
            key,
            gate_open: false,
        };
        let answer = serde_json::to_value(answer).unwrap();
        loop {
            let text = control.read().unwrap();
            let heard: Value = serde_json::from_str(text.to_text().unwrap()).unwrap();
            if heard == answer {
                return;
            }
            assert_ne!(heard["type"], "page");
        }
    };
    confirm(&mut control);
    for id in ["1", "2", "3", "4"] {
        reader.ask(HistoryRead {
            id: id.into(),
            ..of(&turn)
        });
    }
    let began = Instant::now();
    confirm(&mut control);
    assert!(began.elapsed() < Duration::from_secs(2));
    reader.0.send(Message::text("not JSON")).unwrap();
    drop(reader);
    confirm(&mut control);
    // The next one comes by itself, and knows nothing of the old requests.
    let (socket, path) = machine.accept();
    assert_eq!(path, "/api/hosts/mac/history");
    let mut reader = Reader(socket);
    assert!(matches!(reader.hear(), HistoryReply::Hello { .. }));
    assert_eq!(reader.read(of(&turn)).unwrap().texts(), ["one"]);
    confirm(&mut control);
    assert!(!machine.journal().contains("private prompt"));
}

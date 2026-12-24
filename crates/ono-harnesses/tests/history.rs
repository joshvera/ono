//! The recordings are of Claude Code 2.1.357, Codex 0.180.0, agy 1.6.3 and Pi 1.10.0 with a
//! fake model, each driven through onod. Long lines that no reader looks at were taken out,
//! and the lengths in `links.jsonl` moved with them.
use HistoryEnd::{End, Start};
use ono_harnesses::{
    event::Harness,
    history::{
        Ending, Failure, HistoryContent, HistoryEnd, HistoryItem, HistoryRefusal, Linked, Markers,
        PAGE, Page, Position, Query, Snapshot, ToolStatus, Transcript, last_prompt,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

const HARNESSES: [Harness; 4] = [Harness::Claude, Harness::Codex, Harness::Agy, Harness::Pi];

fn linked(turn: &str, message: &str, attempt: &str, hooked: u64) -> Linked {
    let ids = json!([message, attempt]).to_string();
    // onod's is another hash. To the reader it is only text.
    let mut hash = DefaultHasher::new();
    ids.hash(&mut hash);
    let tag = format!("{:016x}", hash.finish());
    let markers = [&tag[..12], &ids].map(|name| Markers {
        opening: format!("[ono {name}]"),
        closing: format!("[/ono {name}]"),
    });
    Linked {
        turn: turn.into(),
        message: message.into(),
        markers: markers.into(),
        native: None,
        hooked,
        until: None,
    }
}

/// A transcript in a directory of its own, named as the harness would.
struct Written {
    harness: Harness,
    root: PathBuf,
    path: PathBuf,
    linked: Vec<Linked>,
}

const CONVERSATION: &str = "c0";

impl Written {
    fn new(harness: Harness) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("ono-history-{}-{next}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let path = match harness {
            Harness::Agy => root.join(CONVERSATION).join("transcript_full.jsonl"),
            Harness::Claude => root.join(format!("{CONVERSATION}.jsonl")),
            Harness::Codex | Harness::Pi => root.join("rollout.jsonl"),
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        let mut written = Self {
            harness,
            root,
            path,
            linked: vec![],
        };
        match harness {
            Harness::Codex => {
                written.line(json!({ "type": "session_meta", "payload": { "id": CONVERSATION } }));
            }
            Harness::Pi => written.line(json!({ "type": "session", "id": CONVERSATION })),
            _ => {}
        }
        written
    }
    fn length(&self) -> u64 {
        fs::metadata(&self.path).unwrap().len()
    }
    fn raw(&self, text: &str) {
        let mut all = fs::read(&self.path).unwrap();
        all.extend_from_slice(text.as_bytes());
        fs::write(&self.path, all).unwrap();
    }
    fn line(&mut self, line: Value) {
        self.raw(&format!("{line}\n"));
    }
    fn prompt(&mut self, native: &str, text: &str) {
        self.line(match self.harness {
            Harness::Claude => json!({
                "type": "user", "promptId": native, "origin": { "kind": "human" },
                "message": { "role": "user", "content": text },
            }),
            Harness::Codex => item(native, json!({
                "type": "UserMessage", "content": [{ "type": "text", "text": text }],
            })),
            Harness::Agy => json!({
                "type": "USER_INPUT",
                "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x"),
            }),
            Harness::Pi => json!({
                "type": "message",
                "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
            }),
        });
    }
    /// What onod types, as its hook and the transcript have it.
    fn deliver(&mut self, name: &str, text: &str) {
        self.deliver_in(0, name, text)
    }
    /// `form` 0 is what onod types now, and 1 what it typed before.
    fn deliver_in(&mut self, form: usize, name: &str, text: &str) {
        let mut link = linked(&format!("turn-{name}"), &format!("message-{name}"), name, 0);
        let native = format!("native-{name}");
        if matches!(self.harness, Harness::Claude | Harness::Codex) {
            link.native = Some(native.clone());
        }
        link.hooked = self.length();
        let Markers { opening, closing } = &link.markers[form];
        let text = format!("{opening}\n{text}\n{closing}");
        self.prompt(&native, &text);
        if self.harness == Harness::Agy {
            link.hooked = self.length();
        }
        self.linked.push(link);
    }
    fn say(&mut self, native: &str, text: &str, ends: bool) {
        self.line(match self.harness {
            Harness::Claude => json!({ "type": "assistant", "message": {
                "content": [{ "type": "text", "text": text }],
                "stop_reason": if ends { "end_turn" } else { "tool_use" },
            }}),
            Harness::Codex => item(
                native,
                json!({
                    "type": "AgentMessage", "content": [{ "type": "Text", "text": text }],
                }),
            ),
            Harness::Agy => json!({
                "type": "PLANNER_RESPONSE", "status": "DONE", "content": text,
                "tool_calls": if ends { json!([]) } else { json!([{ "name": "run", "args": {} }]) },
            }),
            Harness::Pi => json!({ "type": "message", "message": {
                "role": "assistant", "content": [{ "type": "text", "text": text }],
                "stopReason": if ends { "stop" } else { "toolUse" },
            }}),
        });
        if ends && self.harness == Harness::Codex {
            self.line(json!({ "type": "event_msg", "payload": {
                "type": "task_complete", "turn_id": native,
            }}));
        }
    }
    fn turn(&mut self, name: &str, prompt: &str, answer: &str) {
        self.deliver(name, prompt);
        self.say(&format!("native-{name}"), answer, true);
        self.linked.last_mut().unwrap().until = Some(self.length());
    }
    fn with<T>(&self, range: (u64, Option<u64>), f: impl FnOnce(Transcript) -> T) -> T {
        let file = File::open(&self.path).unwrap();
        let linked = &self.linked;
        f(Transcript::open(self.harness, CONVERSATION, &self.path, &file, range, linked).unwrap())
    }
    fn whole(&self, from: HistoryEnd, position: Option<Position>, limit: usize) -> Page {
        self.with((0, None), |transcript| {
            let query = Query {
                turn: None,
                from,
                position,
                limit,
            };
            transcript.read(&query).unwrap()
        })
    }
    fn of_turn(&self, name: &str, ending: Ending) -> Result<Page, HistoryRefusal> {
        let turn = format!("turn-{name}");
        let linked = self.linked.iter().find(|l| l.turn == turn).unwrap();
        self.with((0, None), |transcript| {
            let page = transcript.read(&Query {
                turn: Some((linked, ending)),
                from: End,
                position: None,
                limit: 200,
            });
            page.map_err(refusal)
        })
    }
}
impl Drop for Written {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn item(turn: &str, item: Value) -> Value {
    json!({ "type": "event_msg", "payload": {
        "type": "item_completed", "thread_id": CONVERSATION, "turn_id": turn, "item": item,
    }})
}
fn refusal(stop: Failure) -> HistoryRefusal {
    match stop {
        Failure::Refused(refusal) => refusal,
        Failure::Io(error) => panic!("{error}"),
    }
}
fn text(item: &HistoryItem) -> &str {
    match &item.content {
        HistoryContent::User { text, .. } | HistoryContent::Assistant { text, .. } => text,
        HistoryContent::Tool { name, .. } => name,
    }
}
fn texts(page: &Page) -> Vec<&str> {
    page.items.iter().map(text).collect()
}
fn answers(items: &[HistoryItem]) -> Vec<&str> {
    let is_answer = |item: &&HistoryItem| matches!(item.content, HistoryContent::Assistant { .. });
    items.iter().filter(is_answer).map(text).collect()
}

// ─── The probe ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct Recorded {
    file: String,
    harness: Harness,
    conversation: String,
    turn: String,
    message: String,
    attempt: String,
    native: Option<String>,
    hooked: u64,
    until: Option<u64>,
    answers: Vec<String>,
    /// Another prompt was in the file already when onod saw the end of this turn.
    cut: bool,
}

fn fixture(name: &str) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/history");
    fixtures.join(name)
}
fn recorded() -> Vec<Recorded> {
    let all = fs::read_to_string(fixture("links.jsonl")).unwrap();
    let all = all.lines().map(|line| serde_json::from_str(line).unwrap());
    all.collect()
}
fn links_of(file: &str) -> Vec<Linked> {
    let all = recorded().into_iter().filter(|row| row.file == file);
    let mut all: Vec<_> = all
        .map(|row| Linked {
            native: row.native,
            until: row.until,
            ..linked(&row.turn, &row.message, &row.attempt, row.hooked)
        })
        .collect();
    all.sort_by_key(|linked| linked.hooked);
    all
}
/// The recordings do not have the names that the harnesses gave them.
fn named(row: &Recorded) -> PathBuf {
    match row.harness {
        Harness::Agy => Path::new(&row.conversation).join("transcript_full.jsonl"),
        _ => format!("{}.jsonl", row.conversation).into(),
    }
}

#[test]
fn every_linked_turn_of_the_probe_shows_its_own_prompt_and_answer_and_no_other() {
    let all = recorded();
    assert_eq!(all.len(), 104);
    for row in &all {
        let name = format!("{} {}", row.file, row.attempt);
        let linked = links_of(&row.file);
        let own = linked.iter().find(|l| l.turn == row.turn).unwrap();
        let file = File::open(fixture(&row.file)).unwrap();
        let path = named(row);
        let transcript = Transcript::open(
            row.harness,
            &row.conversation,
            &path,
            &file,
            (0, None),
            &linked,
        )
        .unwrap();
        for from in [Start, End] {
            let page = transcript
                .read(&Query {
                    turn: Some((own, Ending::Over)),
                    from,
                    position: None,
                    limit: 200,
                })
                .unwrap_or_else(|stop| panic!("{name}: {stop}"));
            assert_eq!(answers(&page.items), row.answers, "{name}");
            let prompt = &page.items[0];
            let expected = format!("PROBE-{} please.", row.attempt);
            assert!(text(prompt).starts_with(&expected), "{name}");
            assert!(!text(prompt).contains("[ono "), "{name}");
            assert!(!text(prompt).contains("[/ono "), "{name}");
            assert_eq!(prompt.message.as_ref(), Some(&row.message), "{name}");
            let is_own = |item: &HistoryItem| item.turn.as_ref() == Some(&row.turn);
            assert!(page.items.iter().all(is_own), "{name}");
            if row.until.is_some() {
                assert_eq!(page.partial, row.cut, "{name}");
            }
        }
    }
}

#[test]
fn reading_a_whole_recording_gives_the_same_items_from_both_ends_and_in_any_pages() {
    let mut files: Vec<_> = recorded();
    files.dedup_by(|a, b| a.file == b.file);
    for row in &files {
        let linked = links_of(&row.file);
        let file = File::open(fixture(&row.file)).unwrap();
        let path = named(row);
        let transcript = Transcript::open(
            row.harness,
            &row.conversation,
            &path,
            &file,
            (0, None),
            &linked,
        )
        .unwrap();
        let all = |from, limit| {
            let mut pages = vec![];
            let mut position = None;
            loop {
                let page = transcript
                    .read(&Query {
                        turn: None,
                        from,
                        position,
                        limit,
                    })
                    .unwrap();
                assert!(!page.items.is_empty() && page.items.len() <= limit);
                pages.push(page.items);
                position = page.next;
                if position.is_none() {
                    break;
                }
            }
            if from == End {
                pages.reverse();
            }
            pages.concat()
        };
        let items = all(Start, 200);
        for limit in [1, 3, 200] {
            assert_eq!(all(End, limit), items, "{} {limit}", row.file);
            assert_eq!(all(Start, limit), items, "{} {limit}", row.file);
        }
        // The turns that can be asked for are marked here too, and nothing else is.
        for linked in &linked {
            let own: Vec<_> = items
                .iter()
                .filter(|i| i.turn.as_ref() == Some(&linked.turn))
                .cloned()
                .collect();
            let page = transcript.read(&Query {
                turn: Some((linked, Ending::Over)),
                from: Start,
                position: None,
                limit: 200,
            });
            assert_eq!(own, page.unwrap().items, "{} {}", row.file, linked.turn);
        }
    }
}

// ─── Whose text it is ────────────────────────────────────────────────────────

#[test]
fn a_turn_is_not_found_anywhere_but_where_its_hook_was() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER-a");
        // The same marked text again, as after a rewind.
        let Markers { opening, closing } = &file.linked[0].markers[0];
        let marked = format!("{opening}\none\n{closing}");
        file.prompt("native-other", &marked);
        file.say("native-other", "ANSWER-other", true);
        let page = file.of_turn("a", Ending::Over).unwrap();
        assert_eq!(texts(&page), ["one", "ANSWER-a"], "{harness:?}");

        // A person's own prompt is where the hook was. It only quotes the marked text.
        file.turn("b", "two", "ANSWER-b");
        let hooked = file.length();
        file.prompt("native-c", &format!("what is this?\n{marked}"));
        file.say("native-c", "ANSWER-c", true);
        let last = file.linked.last_mut().unwrap();
        last.hooked = if harness == Harness::Agy {
            file.path.metadata().unwrap().len()
        } else {
            hooked
        };
        let refused = file.of_turn("b", Ending::Over).unwrap_err();
        assert_eq!(refused, HistoryRefusal::TurnUnmapped, "{harness:?}");
        let whole = file.whole(End, None, 200);
        let unproven = whole.items.iter().filter(|item| item.turn.is_none());
        assert_eq!(unproven.count(), 6, "{harness:?}");
    }
}

#[test]
fn the_lines_of_either_form_are_taken_off_but_not_one_of_each() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        for (form, name) in [(0, "new"), (1, "old")] {
            file.deliver_in(form, name, "[ono what]\ntext");
            file.say(&format!("native-{name}"), "ANSWER", true);
            let page = file.of_turn(name, Ending::Over).unwrap();
            assert_eq!(texts(&page), ["[ono what]\ntext", "ANSWER"], "{harness:?}");
        }
        file.deliver("mixed", "text");
        let [new, old] = &mut file.linked[2].markers[..] else {
            panic!("not two forms");
        };
        std::mem::swap(&mut new.closing, &mut old.closing);
        file.say("native-mixed", "ANSWER", true);
        let refused = file.of_turn("mixed", Ending::Over).unwrap_err();
        assert_eq!(refused, HistoryRefusal::TurnUnmapped, "{harness:?}");
    }
}

#[test]
fn a_native_id_that_differs_is_no_match() {
    for harness in [Harness::Claude, Harness::Codex] {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER");
        file.linked[0].native = Some("another".into());
        assert_eq!(
            file.of_turn("a", Ending::Over),
            Err(HistoryRefusal::TurnUnmapped)
        );
    }
}

#[test]
fn a_prompt_typed_during_the_turn_sets_partial_except_for_codex() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.deliver("a", "one");
        file.say("native-a", "ANSWER-a", harness != Harness::Codex);
        file.prompt("native-a", "and this?");
        file.say("native-a", "ANSWER-two", true);
        let end = file.length();
        // Without a length nobody can tell when the second prompt came.
        for until in [Some(end), None] {
            file.linked[0].until = until;
            let page = file.of_turn("a", Ending::Over).unwrap();
            if harness == Harness::Codex {
                assert_eq!(texts(&page), ["one", "ANSWER-a", "and this?", "ANSWER-two"]);
                assert!(!page.partial);
            } else {
                assert_eq!(texts(&page), ["one", "ANSWER-a"], "{harness:?}");
                assert!(page.partial, "{harness:?}");
            }
        }
    }
}

#[test]
fn a_prompt_that_claude_took_into_the_turn_is_shown_and_ends_nothing() {
    let mut file = Written::new(Harness::Claude);
    file.deliver("a", "one");
    for (kind, text) in [("human", "also do this"), ("task-notification", "CANARY")] {
        file.line(json!({ "type": "attachment", "attachment": {
            "type": "queued_command", "prompt": text, "origin": { "kind": kind },
        }}));
    }
    file.say("native-a", "both done", true);
    file.linked[0].until = Some(file.length());
    let page = file.of_turn("a", Ending::Over).unwrap();
    assert_eq!(texts(&page), ["one", "also do this", "both done"]);
    assert!(!page.partial);
}

#[test]
fn what_the_harness_starts_by_itself_after_a_turn_is_not_part_of_it() {
    for harness in [Harness::Claude, Harness::Agy, Harness::Pi] {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER-a");
        file.line(match harness {
            Harness::Claude => json!({
                "type": "user", "origin": { "kind": "task-notification" }, "promptId": "p",
                "message": { "content": "CANARY" },
            }),
            Harness::Agy => json!({ "type": "SYSTEM_MESSAGE", "content": "CANARY" }),
            _ => json!({ "type": "custom_message", "content": "CANARY" }),
        });
        file.say("p", "ANSWER-later", true);
        let page = file.of_turn("a", Ending::Over).unwrap();
        assert_eq!(texts(&page), ["one", "ANSWER-a"], "{harness:?}");
        assert!(!page.partial, "{harness:?}");
        let whole = file.whole(End, None, 200);
        assert_eq!(
            texts(&whole),
            ["one", "ANSWER-a", "ANSWER-later"],
            "{harness:?}"
        );
        assert_eq!(whole.items[2].turn, None, "{harness:?}");
    }
}

#[test]
fn a_turn_whose_end_is_not_on_disk_waits_only_while_it_can_still_come() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.deliver("a", "one");
        file.say("native-a", "working on it", false);
        assert_eq!(
            file.of_turn("a", Ending::Fresh),
            Err(HistoryRefusal::Pending),
            "{harness:?}"
        );
        let page = file.of_turn("a", Ending::Over).unwrap();
        assert!(page.partial, "{harness:?}");
        let page = file.of_turn("a", Ending::Interrupted).unwrap();
        assert!(!page.partial, "{harness:?}");
        file.say("native-a", "done", true);
        let page = file.of_turn("a", Ending::Fresh).unwrap();
        assert!(!page.partial, "{harness:?}");
    }
    // Not even the prompt is there.
    let mut file = Written::new(Harness::Pi);
    let hooked = file.length();
    file.linked.push(linked("turn-a", "m", "a", hooked));
    assert_eq!(
        file.of_turn("a", Ending::Fresh),
        Err(HistoryRefusal::Pending)
    );
    assert_eq!(
        file.of_turn("a", Ending::Over),
        Err(HistoryRefusal::TurnUnmapped)
    );
}

#[test]
fn nothing_outside_the_sessions_part_is_shown() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "CANARY-before");
        let begin = file.length();
        file.turn("b", "two", "ANSWER-b");
        let end = file.length();
        file.turn("c", "three", "CANARY-after");
        // A length can have been taken while a line was being written.
        for (begin, end) in [(begin, end), (begin - 5, end + 5)] {
            for from in [Start, End] {
                let page = file.with((begin, Some(end)), |transcript| {
                    let query = Query {
                        turn: None,
                        from,
                        position: None,
                        limit: 200,
                    };
                    transcript.read(&query).unwrap()
                });
                assert_eq!(texts(&page), ["two", "ANSWER-b"], "{harness:?}");
            }
            for name in [0, 2] {
                let refused = file.with((begin, Some(end)), |transcript| {
                    let turn = Some((&file.linked[name], Ending::Over));
                    let query = Query {
                        turn,
                        from: End,
                        position: None,
                        limit: 200,
                    };
                    refusal(transcript.read(&query).unwrap_err())
                });
                assert_eq!(refused, HistoryRefusal::TurnUnmapped, "{harness:?}");
            }
        }
    }
}

#[test]
fn the_last_prompt_before_a_place_is_found_and_nothing_but_a_prompt() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        let empty = file.length();
        let last = |file: &Written, at| {
            let opened = File::open(&file.path).unwrap();
            last_prompt(harness, CONVERSATION, &opened, at).unwrap()
        };
        assert_eq!(last(&file, empty), empty, "{harness:?}");
        file.turn("a", "one", "ANSWER-a");
        let second = file.length();
        file.turn("b", "two", "ANSWER-b");
        assert_eq!(last(&file, file.length()), second, "{harness:?}");
        assert_eq!(last(&file, second), empty, "{harness:?}");
        // The file became shorter.
        assert_eq!(last(&file, u64::MAX), second, "{harness:?}");
    }
}

// ─── What is shown ───────────────────────────────────────────────────────────

#[test]
fn reasoning_tool_arguments_results_and_system_text_never_leave_the_file() {
    let lines = |harness| match harness {
        Harness::Claude => vec![
            json!({ "type": "assistant", "message": { "stop_reason": "tool_use", "content": [
                { "type": "thinking", "thinking": "CANARY" },
                { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "CANARY" } },
            ]}}),
            json!({ "type": "user", "toolUseResult": "CANARY", "message": { "content": [
                { "type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "CANARY" },
            ]}}),
            json!({ "type": "user", "isMeta": true, "message": { "content": "CANARY" } }),
            json!({ "type": "user", "isCompactSummary": true, "message": { "content": "CANARY" } }),
            json!({ "type": "assistant", "isSidechain": true,
                "message": { "content": [{ "type": "text", "text": "CANARY" }] } }),
            json!({ "type": "last-prompt", "lastPrompt": "CANARY" }),
            json!({ "type": "system", "content": "CANARY" }),
        ],
        Harness::Codex => vec![
            item(
                "native-a",
                json!({ "type": "Reasoning", "summary_text": ["CANARY"] }),
            ),
            item(
                "native-a",
                json!({ "type": "CommandExecution", "command": "CANARY",
                "aggregated_output": "CANARY", "status": "failed", "exit_code": 1 }),
            ),
            json!({ "type": "response_item", "payload": { "type": "message", "role": "assistant",
                "content": [{ "type": "output_text", "text": "CANARY" }] } }),
            json!({ "type": "response_item", "payload": { "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "<environment_context>CANARY" }] } }),
            json!({ "type": "event_msg", "payload": { "type": "item_completed",
                "thread_id": "a subagent", "turn_id": "native-a",
                "item": { "type": "AgentMessage", "content": [{ "type": "Text", "text": "CANARY" }] } } }),
        ],
        Harness::Agy => vec![
            json!({ "type": "SYSTEM_MESSAGE", "content": "CANARY" }),
            json!({ "type": "PLANNER_RESPONSE", "thinking": "CANARY",
                "tool_calls": [{ "name": "Bash", "args": { "command": "CANARY" } }] }),
            json!({ "type": "GENERIC", "status": "ERROR", "content": "CANARY" }),
            json!({ "type": "CHECKPOINT", "content": "CANARY" }),
        ],
        Harness::Pi => vec![
            json!({ "type": "custom_message", "content": "CANARY" }),
            json!({ "type": "message", "message": { "role": "system", "content": "CANARY" } }),
            json!({ "type": "message", "message": { "role": "assistant", "stopReason": "toolUse",
                "content": [
                    { "type": "thinking", "thinking": "CANARY" },
                    { "type": "toolCall", "id": "t1", "name": "Bash", "arguments": { "c": "CANARY" } },
                ] } }),
            json!({ "type": "message", "message": { "role": "toolResult", "toolCallId": "t1",
                "isError": true, "content": [{ "type": "text", "text": "CANARY" }] } }),
            json!({ "type": "compaction", "summary": "CANARY" }),
        ],
    };
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        let assignment = "<ono-assignment revision=\"3\">\nCANARY\n</ono-assignment>\n";
        file.deliver("a", &format!("{assignment}one"));
        for line in lines(harness) {
            file.line(line);
        }
        file.say("native-a", "done", true);
        for page in [
            file.of_turn("a", Ending::Over).unwrap(),
            file.whole(Start, None, 200),
        ] {
            let shown = serde_json::to_string(&page.items).unwrap();
            assert!(!shown.contains("CANARY"), "{harness:?}: {shown}");
            let tool = if harness == Harness::Codex {
                "shell"
            } else {
                "Bash"
            };
            assert_eq!(texts(&page), ["one", tool, "done"], "{harness:?}");
            let HistoryContent::Tool { status, .. } = page.items[1].content else {
                panic!("no tool");
            };
            assert_eq!(status, ToolStatus::Error, "{harness:?}");
        }
        // The result of the last call of a page is behind the page.
        let first = file.whole(Start, None, 2);
        let next = file.whole(End, None, 1).next;
        for page in [first, file.whole(End, next, 1)] {
            let tool = page.items.last().unwrap();
            let expected = HistoryContent::Tool {
                name: text(tool).into(),
                status: ToolStatus::Error,
            };
            assert_eq!(tool.content, expected, "{harness:?}");
        }
    }
}

#[test]
fn a_page_is_at_most_8_kib_of_json_and_ends_between_items() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        for n in 0..12 {
            file.turn(
                &n.to_string(),
                &"\"quoted\"\n".repeat(100),
                &"é\u{1}\t".repeat(200),
            );
        }
        for from in [Start, End] {
            let (mut position, mut count, mut pages) = (None, 0, 0);
            loop {
                let page = file.whole(from, position, 200);
                assert!(serde_json::to_string(&page.items).unwrap().len() <= PAGE);
                assert!(!page.partial);
                count += page.items.len();
                pages += 1;
                position = page.next;
                if position.is_none() {
                    break;
                }
            }
            assert_eq!(count, 24, "{harness:?}");
            assert!(pages > 3, "{harness:?}");
        }
    }
}

#[test]
fn an_item_too_large_for_a_page_keeps_the_end_that_was_asked_for_and_whole_characters() {
    let long = format!("first {} last", "é漢🎼\"".repeat(4000));
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", &long);
        for from in [Start, End] {
            let mut page = file.whole(from, None, 200);
            if from == Start {
                assert_eq!(texts(&page), ["one"]);
                page = file.whole(from, page.next, 200);
            }
            let HistoryContent::Assistant { text, truncated } = &page.items[0].content else {
                panic!("no answer");
            };
            assert!(*truncated && page.partial);
            let is_kept = match from {
                Start => long.starts_with(text.as_str()),
                End => long.ends_with(text.as_str()),
            };
            assert!(is_kept, "{harness:?}");
            let size = serde_json::to_string(&page.items).unwrap().len();
            assert!((PAGE - 1200..=PAGE).contains(&size), "{size}");
        }
    }
}

#[test]
fn a_secret_at_the_cut_is_taken_out_before_the_cut() {
    let secret = format!("ghp_{}", "aB3dE6gH".repeat(5));
    let mut file = Written::new(Harness::Pi);
    // The cut falls into the secret for some of these.
    for before in (6200..7700).step_by(20) {
        let text = format!("{}{secret}{}", "x".repeat(before), " y".repeat(4000));
        fs::write(&file.path, "").unwrap();
        file.line(json!({ "type": "session", "id": CONVERSATION }));
        file.say("", &text, true);
        let page = file.whole(Start, None, 1);
        assert!(!self::text(&page.items[0]).contains("ghp_"), "{before}");
        let reversed = format!("{}{secret}{}", "y ".repeat(4000), "x".repeat(before));
        fs::write(&file.path, "").unwrap();
        file.line(json!({ "type": "session", "id": CONVERSATION }));
        file.say("", &reversed, true);
        let page = file.whole(End, None, 1);
        assert!(!self::text(&page.items[0]).contains("aB3dE6gH"), "{before}");
    }
}

// ─── Limits ──────────────────────────────────────────────────────────────────

const MIB: usize = 1024 * 1024;

#[test]
fn a_line_over_4_mib_is_left_out_of_the_session_and_ends_a_turn() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.deliver("a", "one");
        file.say("native-a", "before", false);
        file.raw(&format!("{{\"type\":\"{}\"}}\n", "x".repeat(4 * MIB)));
        file.say("native-a", "after", true);
        for from in [Start, End] {
            let mut items = vec![];
            let mut is_partial = false;
            let mut position = None;
            loop {
                let page = file.whole(from, position, 200);
                is_partial |= page.partial;
                items.extend(answers(&page.items).iter().map(|text| text.to_string()));
                position = page.next;
                if position.is_none() {
                    break;
                }
            }
            items.sort();
            assert_eq!(items, ["after", "before"], "{harness:?}");
            assert!(is_partial, "{harness:?}");
        }
        let turn = file.of_turn("a", Ending::Over).unwrap();
        assert_eq!(answers(&turn.items), ["before"], "{harness:?}");
        assert!(turn.partial, "{harness:?}");
    }
}

#[test]
fn a_page_ends_with_a_position_once_4_mib_were_parsed() {
    let mut file = Written::new(Harness::Claude);
    file.turn("a", "one", "ANSWER");
    let quiet = format!(
        "{}\n",
        json!({ "type": "system", "content": "x".repeat(MIB) })
    );
    file.raw(&quiet.repeat(9));
    let first = file.whole(End, None, 200);
    assert_eq!((texts(&first), first.partial), (vec![], false));
    let mut next = first.next;
    let mut pages = 1;
    let last = loop {
        let page = file.whole(End, Some(next.unwrap()), 200);
        pages += 1;
        next = page.next;
        if next.is_none() {
            break page;
        }
    };
    assert_eq!(texts(&last), ["one", "ANSWER"]);
    assert_eq!(pages, 3);
}

#[test]
fn a_prompt_farther_than_64_mib_is_too_large() {
    let mut file = Written::new(Harness::Codex);
    file.deliver("a", "one");
    let filler = format!("{}\n", "x".repeat(2 * MIB)).repeat(33);
    file.raw(&filler);
    file.say("native-a", "done", true);
    assert_eq!(
        file.of_turn("a", Ending::Over),
        Err(HistoryRefusal::TooLarge)
    );
}

// ─── From one page to the next ───────────────────────────────────────────────

#[test]
fn later_pages_end_where_the_file_ended_at_the_first_one() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER-a");
        let snapshot = file.with((0, None), |transcript| transcript.snapshot().unwrap());
        let next = file.whole(Start, None, 1).next;
        file.turn("b", "two", "ANSWER-b");
        let page = file.with((0, None), |transcript| {
            let query = Query {
                turn: None,
                from: Start,
                position: next,
                limit: 200,
            };
            transcript.at(snapshot).unwrap().read(&query).unwrap()
        });
        assert_eq!(texts(&page), ["ANSWER-a"], "{harness:?}");
        assert_eq!(page.next, None);
    }
}

#[test]
fn a_position_or_snapshot_that_no_page_gave_is_refused() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER-a");
        let middle = file.length();
        file.turn("b", "two", "ANSWER-b");
        let snapshot = file.with((0, None), |t| t.snapshot().unwrap());
        let read = |range, position, turn: Option<usize>| {
            file.with(range, |transcript| {
                let query = Query {
                    turn: turn.map(|n| (&file.linked[n], Ending::Over)),
                    from: End,
                    position: Some(position),
                    limit: 200,
                };
                transcript.read(&query).map_err(refusal)
            })
        };
        let at = |at, skip| Position { at, skip };
        let stale = Err(HistoryRefusal::StaleCursor);
        assert!(read((0, None), at(middle, 0), None).is_ok());
        for bad in [
            at(middle - 3, 0),
            at(snapshot.end + 1, 0),
            at(u64::MAX, 0),
            at(middle, 9),
        ] {
            assert_eq!(read((0, None), bad, None), stale, "{harness:?} {bad:?}");
        }
        // Outside the part, and outside the turn.
        assert_eq!(read((middle, None), at(0, 0), None), stale);
        assert_eq!(read((0, Some(middle)), at(snapshot.end, 0), None), stale);
        assert_eq!(read((0, None), at(0, 0), Some(1)), stale);
        assert_eq!(read((0, None), at(snapshot.end, 0), Some(0)), stale);

        for bad in [
            Snapshot {
                hash: snapshot.hash ^ 1,
                ..snapshot
            },
            Snapshot {
                end: snapshot.end - 1,
                ..snapshot
            },
            Snapshot {
                end: snapshot.end + 1,
                ..snapshot
            },
            Snapshot {
                end: u64::MAX,
                ..snapshot
            },
        ] {
            let refused = file.with((0, None), |t| refusal(t.at(bad).err().unwrap()));
            assert_eq!(refused, HistoryRefusal::StaleCursor, "{harness:?}");
        }
        // The file was written anew.
        let text = fs::read_to_string(&file.path).unwrap();
        fs::write(&file.path, text.replace("ANSWER-b", "ANSWER-x")).unwrap();
        assert!(file.with((0, None), |t| t.at(snapshot).is_err()));
        fs::write(&file.path, &text[..text.len() / 2]).unwrap();
        assert!(file.with((0, None), |t| t.at(snapshot).is_err()));
    }
}

#[test]
fn a_file_of_another_conversation_or_format_is_not_read() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER");
        let opened = File::open(&file.path).unwrap();
        let open = |conversation, path: &Path| {
            let transcript = Transcript::open(
                harness,
                conversation,
                path,
                &opened,
                (0, None),
                &file.linked,
            );
            transcript.map(|_| ()).map_err(refusal)
        };
        assert_eq!(open(CONVERSATION, &file.path), Ok(()));
        let unsupported = Err(HistoryRefusal::Unsupported);
        assert_eq!(open("another", &file.path), unsupported, "{harness:?}");
        let packed = file.path.with_extension("jsonl.zst");
        assert_eq!(open(CONVERSATION, &packed), unsupported, "{harness:?}");
    }
}

#[test]
fn a_line_that_cannot_be_read_is_left_out_with_partial() {
    for harness in HARNESSES {
        let mut file = Written::new(harness);
        file.turn("a", "one", "ANSWER-a");
        file.raw("{\"type\":\"us\n");
        file.turn("b", "two", "ANSWER-b");
        // Still being written.
        file.raw("{\"type\":");
        let page = file.whole(End, None, 200);
        assert_eq!(
            texts(&page),
            ["one", "ANSWER-a", "two", "ANSWER-b"],
            "{harness:?}"
        );
        assert!(page.partial);
        // Only the page that passed the line says so.
        for from in [Start, End] {
            let mut partial = vec![];
            let mut position = None;
            loop {
                let page = file.whole(from, position, 1);
                partial.push(page.partial);
                position = page.next;
                if position.is_none() {
                    break;
                }
            }
            assert_eq!(partial.iter().filter(|is| **is).count(), 1, "{harness:?}");
        }
    }
}

#[test]
fn a_session_without_text_has_an_empty_page() {
    for harness in HARNESSES {
        let file = Written::new(harness);
        let page = file.whole(End, None, 200);
        assert_eq!((page.items, page.next, page.partial), (vec![], None, false));
    }
}

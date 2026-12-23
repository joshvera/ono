//! When a prompt that onod types has the assignment in it, and when its hook adds it.
//! `specs/assignment.spock` has the rules.
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::delivery::{Conversation, Injection, Slot};

/// An agent at rest, and the conversation in its tab.
struct Chat {
    h: Host,
    conversation: &'static str,
    attempts: u32,
}
impl Chat {
    /// The conversation holds nothing yet.
    fn new(harness: Harness) -> Self {
        let mut h = Host::new(harness);
        h.report(Status::Idle);
        let mut chat = Self {
            h,
            conversation: "one",
            attempts: 0,
        };
        chat.assign(1);
        chat
    }
    /// The conversation has the assignment, from a prompt that brought it.
    fn told(harness: Harness) -> Self {
        let mut chat = Self::new(harness);
        assert!(chat.prompt(), "the first prompt brings it");
        chat
    }
    fn assign(&mut self, revision: u32) {
        let assignment = Assignment {
            role: Role::Worker,
            project_id: None,
            project_name: None,
            instructions: "rules".into(),
            revision,
        };
        self.h.log.assign("s", assignment).unwrap();
    }
    /// As the engine handles it: what the hook adds, which `answered` then confirms.
    fn hook(&mut self, moment: Moment, prompt: Option<&str>) -> Option<Injection> {
        let Host { log, tab, time, .. } = &mut self.h;
        let typed = log.hook("s", moment.clone(), prompt, tab, time).unwrap();
        let conversation = Conversation {
            id: self.conversation.into(),
            transcript: None,
        };
        log.converse("s", conversation, &moment, typed).unwrap();
        let session = log.session("s").unwrap();
        let assignment = session.context(&moment, typed)?;
        Some(session.injection(assignment))
    }
    fn answered(&mut self, injection: &Injection) {
        self.h.log.injected(injection).unwrap();
    }
    /// Pastes a prompt and tells whether it is a full one.
    fn paste(&mut self) -> bool {
        self.attempts += 1;
        let typing = DeliveryResult::Busy {
            state: BusyState::Typing,
        };
        let attempt = format!("a{}", self.attempts);
        assert_eq!(self.h.send(&attempt), typing);
        let text = self.h.tab.pastes.last().unwrap();
        let bare = typed_text(&attempt);
        // `agy` looks for the tag, so a bare prompt has no trace of the block.
        assert_eq!(!text.contains("ono-assignment"), *text == bare, "{text}");
        *text != bare
    }
    /// The agent takes what was pasted. What the hook adds is for the caller to answer.
    fn take(&mut self, moment: Moment) -> Option<Injection> {
        let text = self.h.tab.pastes.last().unwrap().clone();
        self.hook(moment, Some(&text))
    }
    fn turn(&mut self, end: Status) {
        self.h.report(Status::Working);
        self.h.report(end);
    }
    /// A whole turn of a prompt whose hook has nothing to add. Tells whether it was full.
    fn prompt(&mut self) -> bool {
        let full = self.paste();
        assert_eq!(self.take(Moment::Prompt), None);
        self.turn(Status::Done);
        full
    }
    /// A prompt that is typed and never taken, until a person clears the tab.
    fn fail(&mut self) -> bool {
        self.h.tab.swallows = true;
        let full = self.paste();
        self.h.tab.swallows = false;
        self.h.tab.composer = "changed by hand".into();
        self.h.tick(5000);
        let attempt = format!("a{}", self.attempts);
        let release = Settle {
            message: key_of(&attempt).message,
            attempt: attempt.clone(),
            action: SettleAction::Release,
            ..settle()
        };
        assert!(self.h.settle(release).is_some());
        assert_eq!(self.h.clear(clear(&attempt)), None);
        self.h.seconds(3);
        assert_eq!(self.h.s().slot(), &Slot::Free);
        full
    }
}

#[test]
fn a_prompt_is_full_only_if_the_conversation_may_lack_the_assignment() {
    let mut chat = Chat::told(Harness::Claude);
    assert!(!chat.prompt(), "it has it");
    chat.assign(2);
    assert!(chat.prompt(), "a new revision");
    assert!(!chat.prompt());

    // The start hook after a `/compact` adds it, and so does the one after a `/clear`.
    let compacted = chat.hook(Moment::Start, None).unwrap();
    chat.answered(&compacted);
    assert!(!chat.prompt());
    chat.conversation = "two";
    let cleared = chat.hook(Moment::Clear, None).unwrap();
    chat.answered(&cleared);
    assert!(!chat.prompt());

    // onod may have missed either.
    chat.h = chat.h.reopen();
    chat.h.read();
    assert!(chat.prompt(), "after a restart");
}

#[test]
fn without_an_assignment_nothing_is_added() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.send("a");
    assert_eq!(h.tab.pastes, [typed_text("a")]);
}

#[test]
fn a_full_prompt_follows_a_start_hook_that_got_no_answer() {
    for moment in [Moment::Start, Moment::Clear] {
        let mut chat = Chat::told(Harness::Claude);
        assert!(!chat.prompt());
        assert!(chat.hook(moment.clone(), None).is_some());
        assert!(chat.prompt(), "{moment:?}");
        assert!(!chat.prompt());
    }
}

#[test]
fn the_hook_of_a_bare_prompt_adds_what_was_lost_after_the_paste() {
    let mut chat = Chat::told(Harness::Codex);
    assert!(!chat.paste());
    assert!(chat.hook(Moment::Start, None).is_some(), "not answered");
    let added = chat.take(Moment::Prompt).expect("its own hook adds it");
    chat.answered(&added);
    chat.turn(Status::Done);
    assert!(!chat.prompt());

    // If that answer is lost too, the next prompt makes up for it.
    assert!(!chat.paste());
    assert!(chat.hook(Moment::Start, None).is_some());
    assert!(chat.take(Moment::Prompt).is_some());
    chat.turn(Status::Done);
    assert!(chat.prompt());
}

/// Pi and `agy` tell of a compaction with the hook of the next prompt.
#[test]
fn a_start_that_comes_with_a_prompt_adds_the_assignment_unless_the_text_has_it() {
    for harness in [Harness::Pi, Harness::Agy] {
        let mut chat = Chat::told(harness);
        assert!(!chat.paste());
        assert!(chat.take(Moment::Start).is_some(), "not answered");
        chat.turn(Status::Done);
        assert!(chat.paste());
        assert_eq!(chat.take(Moment::Start), None, "the text has it");
        chat.turn(Status::Done);
        assert!(!chat.prompt());
    }
}

#[test]
fn a_bare_prompt_shows_that_the_start_hook_of_another_conversation_was_lost() {
    let mut chat = Chat::told(Harness::Claude);
    chat.conversation = "two";
    assert!(!chat.paste());
    assert!(chat.take(Moment::Prompt).is_some());
    chat.turn(Status::Done);
    // A full one needs nothing more, wherever it arrives.
    chat.conversation = "three";
    assert!(chat.prompt());
    assert!(!chat.prompt());
}

#[test]
fn a_late_answer_proves_nothing_once_the_conversation_may_have_lost_it() {
    type Loss = fn(&mut Chat);
    let losses: [(&str, Loss); 4] = [
        ("compacted", |chat| {
            assert!(chat.hook(Moment::Start, None).is_some());
        }),
        ("another conversation", |chat| {
            chat.conversation = "two";
            assert_eq!(chat.hook(Moment::Other, None), None);
        }),
        ("interrupted", |chat| {
            chat.turn(Status::Idle);
            let hold = chat.h.s().hold().unwrap().to_owned();
            let session = "s".into();
            let hold = Clear::Hold(HoldKey { session, hold });
            chat.h.log.clear(hold).unwrap();
        }),
        ("in another tab", |chat| chat.h.log.untie("s").unwrap()),
    ];
    for (what, lose) in losses {
        let mut chat = Chat::new(Harness::Claude);
        let added = chat.hook(Moment::Prompt, Some("typed by a person"));
        lose(&mut chat);
        chat.answered(&added.unwrap());
        assert!(chat.prompt(), "{what}");
    }

    // Without that, the answer counts.
    let mut chat = Chat::new(Harness::Claude);
    let added = chat.hook(Moment::Prompt, Some("typed by a person"));
    chat.turn(Status::Done);
    chat.answered(&added.unwrap());
    assert!(!chat.prompt());
}

#[test]
fn an_untied_session_has_to_be_told_again() {
    let mut chat = Chat::told(Harness::Codex);
    chat.h.log.untie("s").unwrap();
    assert!(chat.prompt());
}

/// Esc while its hook runs: the agent took the prompt, but no turn began that could
/// tell of the interruption.
#[test]
fn a_full_prompt_that_is_cleared_before_its_turn_proves_nothing() {
    let mut chat = Chat::new(Harness::Claude);
    assert!(chat.paste());
    assert_eq!(chat.take(Moment::Prompt), None, "the text has it");
    assert!(matches!(chat.h.s().slot(), Slot::Submitted { .. }));
    let attempt = format!("a{}", chat.attempts);
    chat.h.log.clear(clear(&attempt)).unwrap();
    assert!(chat.prompt(), "the conversation may lack it");
    assert!(!chat.prompt());
}

/// If the start hook of a compaction never reaches onod, nothing else tells of it.
#[test]
fn after_nine_prompts_without_the_assignment_one_has_it_again() {
    let mut chat = Chat::told(Harness::Claude);
    for round in 0..3 {
        for n in 1..=9 {
            assert!(!chat.prompt(), "prompt {n} of round {round}");
        }
        assert!(chat.prompt(), "round {round}");
    }
}

#[test]
fn only_a_confirmed_prompt_counts() {
    let mut chat = Chat::told(Harness::Claude);
    for _ in 0..4 {
        assert!(!chat.prompt());
        assert!(!chat.fail(), "a bare one that was never taken");
    }
    for _ in 0..5 {
        assert!(!chat.prompt());
    }
    // As long as no full one is confirmed, the next one is full as well.
    assert!(chat.fail());
    assert!(chat.fail());
    assert!(chat.prompt());
    assert!(!chat.prompt());
}

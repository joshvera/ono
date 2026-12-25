//! Hooks from a session that Claude Code has moved to the background. They come from a
//! process of a daemon that all tabs share, so no tab's own process sent them
//! (docs/research/2026-12-24-claude-in-the-background.md, specs/background.spock).
use super::*;
use crate::delivery::Moved;
use ono_harnesses::Origin;

/// Claude Code's own record of a session is a few kilobytes.
const MOST_BYTES: u64 = 1 << 20;

/// Whose hook it is, although no tab's own agent sent it.
pub(super) struct Sender {
    pub session: String,
    /// Set if this very prompt has to prove it.
    pub proof: Option<Proof>,
}
pub(super) struct Proof {
    pub agent: ProcessIdentity,
    prompt: String,
    /// When the hook came, on the awake clock.
    at: u64,
}

/// `jobs/<start of the ID>/state.json` in Claude Code's directory. It says where a copy
/// comes from until the copy's first turn is over.
#[derive(Deserialize)]
struct Job {
    #[serde(rename = "sessionId")]
    session: String,
    #[serde(rename = "movedFromSessionId")]
    moved_from: String,
}

impl Engine {
    /// The session of a hook that is refused because of where it comes from. Only the
    /// marker of an attempt that was typed just now says so, and from then on the process
    /// that took it. A hook below that process is another agent's, as in a tab.
    pub(super) fn background(
        &mut self,
        caller: Option<ProcessIdentity>,
        event: &str,
        payload: &[u8],
    ) -> io::Result<Option<Sender>> {
        let Ok(parsed) = self.adapters.claude.parse(event, payload) else {
            return Ok(None);
        };
        let open = self.log.sessions().filter(|s| !s.ended());
        let known = open.filter_map(|s| Some((s.id().to_owned(), s.background()?)));
        let known = known.collect();
        let tied = caller::session_of(caller, &known).ok();
        let agent = caller::hosted_agent(caller);
        if let (None, Some(agent)) = (tied, agent) {
            match parsed.hook.origin() {
                Some(Origin::New) => {
                    self.begun.retain(|begun| begun.is_running());
                    self.begun.push(agent);
                }
                Some(Origin::Copy) => self.note_move(&parsed.conversation.id)?,
                None => {}
            }
        }
        let sender = |session: &str, proof| {
            Some(Sender {
                session: session.into(),
                proof,
            })
        };
        let Some(prompt) = parsed.prompt else {
            return Ok(tied.and_then(|id| sender(id, None)));
        };
        let at = self.clock.awake_ms();
        let awaiting = self.log.awaiting(Harness::Claude, &prompt, at);
        Ok(match (&awaiting[..], tied, agent) {
            ([id], Some(tied), _) if *id == tied => sender(tied, None),
            // Whatever tab showed it before, this one does now.
            ([id], _, Some(agent)) if !self.begun.contains(&agent) => {
                sender(id, Some(Proof { agent, prompt, at }))
            }
            ([], Some(tied), _) if !self.log.is_anothers_prompt(tied, &prompt) => {
                sender(tied, None)
            }
            _ => None,
        })
    }

    /// Whether it still holds, now that the tab's events have been handled.
    pub(super) fn is_proved(&self, id: &str, proof: &Proof) -> io::Result<bool> {
        Ok(self.log.session(id)?.awaits(&proof.prompt, proof.at))
    }

    /// Finds the session whose conversation was moved to this copy, and notes that for a
    /// resume. It can have ended already, since `/background` closes the tab.
    fn note_move(&mut self, copy: &str) -> io::Result<()> {
        if !is_uuid(copy) {
            return Ok(());
        }
        let mut origins = BTreeMap::new();
        let moved: Vec<_> = self
            .log
            .sessions()
            .filter(|s| s.harness() == Harness::Claude)
            .filter_map(|s| {
                let from = &s.conversation()?.id;
                let dir = config_dir(s)?;
                let origin = origins
                    .entry(dir)
                    .or_insert_with_key(|dir| moved_from(dir, copy));
                (origin.as_ref() == Some(from)).then_some(s)
            })
            .collect();
        let resumed: BTreeSet<_> = self
            .log
            .sessions()
            .filter_map(|s| s.place()?.resumed_from.as_deref())
            .collect();
        let (open, ended): (Vec<_>, Vec<_>) = moved.into_iter().partition(|s| !s.ended());
        let ended = ended.into_iter().filter(|s| !resumed.contains(s.id()));
        let candidates = if open.is_empty() {
            ended.collect()
        } else {
            open
        };
        let [session] = candidates[..] else {
            return Ok(());
        };
        let Some(from) = session.conversation().map(|c| c.id.clone()) else {
            return Ok(());
        };
        let id = session.id().to_owned();
        let copy = copy.to_owned();
        self.note(&format!("session {id} was moved to the background"));
        self.log.note_move(&id, Moved { from, copy })
    }
}

/// The conversation that a resume of this session opens. A copy that nothing was added to
/// has no transcript, and the one on file holds the same.
pub(super) fn latest(session: &Session) -> Option<ono_harnesses::Conversation> {
    let filed = session.conversation()?;
    let copy = session.copy().and_then(|copy| {
        let transcript = filed.transcript.as_ref()?;
        let transcript = transcript.with_file_name(format!("{copy}.jsonl"));
        let is_saved = std::fs::metadata(&transcript).is_ok_and(|m| m.is_file() && m.len() > 0);
        is_saved.then(|| ono_harnesses::Conversation {
            id: copy.into(),
            transcript: Some(transcript),
        })
    });
    Some(copy.unwrap_or_else(|| ono_harnesses::Conversation {
        id: filed.id.clone(),
        transcript: filed.transcript.clone(),
    }))
}

/// Claude Code's directory, from `projects/<project>/<conversation>.jsonl` in it.
fn config_dir(session: &Session) -> Option<&Path> {
    let transcript = session.conversation()?.transcript.as_deref()?;
    transcript.ancestors().nth(3)
}

fn moved_from(config_dir: &Path, copy: &str) -> Option<String> {
    let path = config_dir.join("jobs").join(copy.get(..8)?);
    let file = File::open(path.join("state.json")).ok()?;
    let mut text = Vec::new();
    file.take(MOST_BYTES).read_to_end(&mut text).ok()?;
    let job: Job = serde_json::from_slice(&text).ok()?;
    (job.session == copy).then_some(job.moved_from)
}

/// It becomes part of a path.
fn is_uuid(id: &str) -> bool {
    let is_right = |(at, byte): (usize, u8)| match at {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    };
    id.len() == 36 && id.bytes().enumerate().all(is_right)
}

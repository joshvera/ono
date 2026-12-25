//! Whether a tab is so much at rest that it may be closed (RFD 0010), and the hold on
//! deliveries while a restart waits for that.
use crate::{
    config::{self, Config},
    delivery::{input::READ_MS, *},
    process::ProcessIdentity,
};
use ono_harnesses::{
    install::has_hooks,
    names_a_model,
    parked::{self, Parked},
};
use std::path::Path;

/// A person's prompt leaves the composer empty before the agent says that it works.
const AFTER_A_PROMPT_MS: u64 = 5000;

/// Why a tab is not at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unrest {
    Ended,
    Busy(BusyState),
    Subagents,
    Background,
    JustPrompted,
    Composer,
    Unread,
}

impl std::fmt::Display for Unrest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ended => "the session has ended",
            Self::Busy(BusyState::RexUnavailable) => "Rex does not answer",
            Self::Busy(BusyState::Closing) => "the tab is out of sight",
            Self::Busy(BusyState::Starting) => "the agent is starting",
            Self::Busy(BusyState::Working) => "the agent is working",
            Self::Busy(BusyState::Blocked) => "the agent waits for a person",
            Self::Busy(BusyState::Typing | BusyState::Submitted) => "a prompt is on its way",
            Self::Busy(BusyState::Dirty | BusyState::Unconfirmed) => "a prompt is unconfirmed",
            Self::Busy(BusyState::Held) => "the tab is held",
            Self::Busy(BusyState::Composer) | Self::Composer => "there is text in the composer",
            Self::Subagents => "subagents are running",
            Self::Background => "background work is running",
            Self::JustPrompted => "a prompt has just been sent",
            Self::Unread => "the tab cannot be read",
        })
    }
}

impl Session {
    /// Why the open that follows a close could not work. Nobody is to lose a tab to that,
    /// or to be left to resume by hand, which makes a session that ono cannot wake.
    pub fn reopen_refusal(&self, config: &Config) -> Option<String> {
        let name = config::name(self.harness);
        let entry = match config.launcher(name) {
            Ok((entry, ..)) => entry,
            Err(why) => return Some(why),
        };
        // The file is often the person's own settings, which outlasts ono's part of it.
        if !std::fs::read_to_string(&entry.hooks).is_ok_and(|text| has_hooks(&text, name)) {
            let hooks = entry.hooks.display();
            return Some(format!(
                "ono's hooks for {name} are not in {hooks}: run `ono hooks install`"
            ));
        }
        let real = |dir: &Path| dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
        if let Some(opened) = self.place().and_then(|p| p.config_dir.as_deref())
            && real(opened) != real(&entry.config_dir)
        {
            return Some(format!(
                "{name} is now opened with {}, and its conversation is in {}",
                entry.config_dir.display(),
                opened.display()
            ));
        }
        self.lacks_model(&entry.config_dir)
            .or_else(|| self.resume_refusal())
    }

    fn lacks_model(&self, config_dir: &Path) -> Option<String> {
        if self.harness != Harness::Codex || !self.place().is_some_and(|p| p.effort_only) {
            return None;
        }
        let conversation = self.conversation.as_ref()?;
        // A resume without a transcript fails as one that names no model does.
        let transcript = conversation.transcript.as_deref();
        let has_model = transcript.is_some_and(|t| names_a_model(&conversation.id, t, config_dir));
        (!has_model).then(|| {
            "it was opened with an effort and no model, and no transcript names a model to \
             resume it with"
                .into()
        })
    }

    /// Why the conversation that onod knows cannot be opened again, or why opening it would
    /// leave its work behind. None if nothing that onod can see speaks against it.
    pub fn resume_refusal(&self) -> Option<String> {
        // The first one names the job to stop, so it goes first.
        self.moved_away()
            .or_else(|| self.followed_away())
            .or_else(|| self.lacks_transcript())
    }

    /// Claude Code names the file before it writes it, and `--resume` finds nothing until
    /// it has. It also deletes old ones.
    fn lacks_transcript(&self) -> Option<String> {
        let transcript = self.conversation()?.transcript.as_ref()?;
        match transcript.try_exists() {
            Ok(true) => None,
            Ok(false) => Some(
                "there is no transcript to resume its conversation from (none is written before \
                 the first prompt)"
                    .into(),
            ),
            Err(e) => Some(format!("cannot tell whether its transcript is there: {e}")),
        }
    }

    /// Claude Code's background sessions are not onod's to stop, and closing a tab leaves
    /// them running.
    /// onod follows a session into the background, but closing its tab does not end it
    /// there, and a resume would run the conversation twice.
    fn followed_away(&self) -> Option<String> {
        (self.goes_on_elsewhere() || self.copy().is_some()).then(|| {
            "Claude Code moved it to the background, and closing its tab would not end it \
             there (`claude agents` lists it). Do not resume it with `claude --resume`. To \
             get an orchestrator that ono can restart, start a new one with agents_create and \
             give it the role with projects_orchestrate"
                .into()
        })
    }

    fn moved_away(&self) -> Option<String> {
        if self.harness != Harness::Claude {
            return None;
        }
        let config_dir = self.place()?.config_dir.as_ref()?;
        let conversation = &self.conversation()?.id;
        let is_running = |pid| ProcessIdentity::of(pid).is_some();
        match parked::parked(config_dir, conversation, is_running) {
            Ok(None) => None,
            Ok(Some(Parked { job })) => {
                let job = job.as_deref().unwrap_or("<id>");
                Some(format!(
                    "Claude Code moved its conversation to the background session {job}, which a \
                     restart does not stop (`claude stop {job}` ends it). Do not resume it with `claude \
                     --resume`: ono could not wake, close or resume that session, and the role \
                     would be vacant. To get an orchestrator that ono can restart, start a new one \
                     with agents_create and give it the role with projects_orchestrate"
                ))
            }
            Err(e) => Some(format!("cannot tell whether its conversation moved: {e}")),
        }
    }
}

impl Log {
    /// Keeps deliveries back, or lets them go on. The worker, which may have been told
    /// `busy`, hears that the gate is open.
    pub fn hold_for_restart(&mut self, id: &str, held: bool) -> io::Result<()> {
        self.update(id, |s| {
            let was = std::mem::replace(&mut s.held_for_restart, held);
            if was && !held && s.gate && !s.ended {
                s.emit(Lifecycle::Ready)?;
            }
            Ok(())
        })
    }

    pub(super) fn hears_of_rest(
        &mut self,
        id: &str,
        moment: &Moment,
        has_prompt: bool,
        clock: &impl Clock,
    ) -> io::Result<()> {
        // Pi can tell of a person's prompt as a start that has it.
        if has_prompt || matches!(moment, Moment::Prompt | Moment::AgentPrompt) {
            let now = clock.awake_ms();
            self.remember(id, |s| s.prompted_at = Some(now))?;
        }
        // Claude Code says `working` for as long as anything of its own runs.
        let session = self.session(id)?;
        let left_running = match moment {
            // Only a stop says whether it goes on. A turn that is interrupted says nothing.
            Moment::Stopped { background } if session.harness == Harness::Agy => *background,
            _ => session.left_running,
        };
        if left_running != session.left_running {
            self.update(id, |s| {
                s.left_running = left_running;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// What stands in the way of a close by what is known of the session, without reading its tab.
    pub fn unrest_known(&self, id: &str, clock: &impl Clock) -> io::Result<Option<Unrest>> {
        let s = self.session(id)?;
        if s.ended {
            return Ok(Some(Unrest::Ended));
        }
        if let Some(busy) = s.busy() {
            return Ok(Some(Unrest::Busy(busy)));
        }
        // Its turn is over, but a close would end the shells.
        if s.rests() {
            return Ok(Some(Unrest::Background));
        }
        // Not only the main record: each of them is something that runs or asks.
        let works = s.records.values().any(|r| r.status == Status::Working);
        if works || s.turn.is_some() {
            return Ok(Some(Unrest::Busy(BusyState::Working)));
        }
        if !s.owed.is_empty() {
            return Ok(Some(Unrest::Subagents));
        }
        if s.left_running {
            return Ok(Some(Unrest::Background));
        }
        let now = clock.awake_ms();
        if s.prompted_at
            .is_some_and(|at| now < at.saturating_add(AFTER_A_PROMPT_MS))
        {
            return Ok(Some(Unrest::JustPrompted));
        }
        Ok(None)
    }

    /// Looks at the tab now. None if nothing that onod can see would be lost by closing it.
    pub fn unrest(
        &mut self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<Option<Unrest>> {
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        if self.session(id)?.ended {
            return Ok(Some(Unrest::Ended));
        }
        let read = self.checked_read(id, tab, clock, deadline)?;
        let s = self.session(id)?;
        if s.ended {
            return Ok(Some(Unrest::Ended));
        }
        if read.is_err() {
            return Ok(Some(Unrest::Unread));
        }
        if let Some(why) = self.unrest_known(id, clock)? {
            return Ok(Some(why));
        }
        let s = self.session(id)?;
        let harness = s.harness;
        let Some(screen) = tab.screen(clock.awake_ms().saturating_add(READ_MS)) else {
            return Ok(Some(Unrest::Unread));
        };
        if !screen.is_empty_composer(harness) {
            return Ok(Some(Unrest::Composer));
        }
        if harness == Harness::Codex && screen.shows_background_terminals() {
            return Ok(Some(Unrest::Background));
        }
        Ok(None)
    }
}

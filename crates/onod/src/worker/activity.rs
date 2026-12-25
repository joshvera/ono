//! Which agents have written to their transcripts, so that a long turn does not look like a
//! hang (RFD 0009). One connection's view, kept nowhere: the next one says it all again.
use crate::delivery::Source;
use ono_harnesses::event::Written;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, SystemTime},
};

/// The shortest limit for a silence is 5 minutes. Each report wakes `ono-worker`.
const LOOK_EVERY_MS: u64 = 2 * 60 * 1000;
/// A file system can round up. A time further ahead is from before the clock was set back.
const AHEAD: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Activity {
    looked: Option<u64>,
    /// The file and the time that were last told, by session.
    told: BTreeMap<String, (PathBuf, SystemTime)>,
}

impl Activity {
    /// Whether it is time to look, by a clock that goes on while the machine sleeps.
    pub(super) fn is_due(&mut self, now_ms: u64) -> bool {
        let is_recent = |looked| now_ms.saturating_sub(looked) < LOOK_EVERY_MS;
        if self.looked.is_some_and(is_recent) {
            return false;
        }
        self.looked = Some(now_ms);
        true
    }

    /// Those of `at_work` that have written since they were last told. Any other time than
    /// that one counts, or a clock that was set back would hide what is written after it.
    pub(super) fn news(
        &mut self,
        at_work: Vec<(String, Source)>,
        now: impl Fn() -> SystemTime,
        last_written: impl Fn(&Source) -> Option<SystemTime>,
    ) -> Vec<Written> {
        self.told
            .retain(|id, _| at_work.iter().any(|(session, _)| session == id));
        let mut news = vec![];
        for (session, source) in at_work {
            let Some(at) = last_written(&source) else {
                continue;
            };
            // Now, and not before the first of them: a disk can be slow.
            let quiet = match now().duration_since(at) {
                Ok(quiet) => quiet,
                Err(ahead) if ahead.duration() <= AHEAD => Duration::ZERO,
                Err(_) => continue,
            };
            let written = (source.part.path, at);
            if self.told.get(&session) == Some(&written) {
                continue;
            }
            self.told.insert(session.clone(), written);
            news.push(Written {
                session,
                quiet_seconds: quiet.as_secs().try_into().unwrap_or(u32::MAX),
            });
        }
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        clock::SystemClock,
        config::{Config, HarnessConfig},
        delivery::{Conversation, Sighting},
        history::last_written,
        log::Log,
        worker::{
            outgoing::Outgoing,
            wire::{HostMessage, Refusal},
        },
    };
    use ono_harnesses::{
        Moment,
        event::{BusyState, Harness, HostReport},
    };
    use ono_rex::{Change, RecordId, Report, Status};

    struct Tabs {
        log: Log,
        dir: PathBuf,
        reports: u64,
    }
    impl Tabs {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("onod-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let log = Log::open(&dir).unwrap();
            let reports = 0;
            Self { log, dir, reports }
        }
        /// An agent that has said these, one after the other.
        fn open(&mut self, id: &str, said: &[Status]) {
            self.log.register(id, Harness::Claude, "boot").unwrap();
            let conversation = Conversation {
                id: id.into(),
                transcript: Some(self.dir.join(id)),
            };
            let sighting = Sighting::new(Harness::Claude, &conversation, &Moment::Start, None);
            self.log.see(id, sighting.as_ref()).unwrap();
            for status in said {
                self.reports += 1;
                let change = Change::Reported {
                    record: RecordId::Main,
                    reporter: None,
                    report: Report {
                        status: status.clone(),
                        updated_at: self.reports,
                    },
                };
                self.log.change(id, change, &SystemClock).unwrap();
            }
        }
    }
    impl Drop for Tabs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn only_agents_whose_silence_counts_are_looked_at() {
        let mut tabs = Tabs::new("at-work");
        let kind = "permission".to_owned();
        tabs.open("working", &[Status::Idle, Status::Working]);
        tabs.open("idle", &[Status::Idle]);
        tabs.open("done", &[Status::Idle, Status::Working, Status::Done]);
        tabs.open("asks", &[Status::Working, Status::Blocked { kind }]);
        tabs.open("unknown there", &[Status::Idle, Status::Working]);
        // The hold says less than the question behind it.
        let kind = "permission".to_owned();
        tabs.open(
            "asks, and is held",
            &[
                Status::Working,
                Status::Idle,
                Status::Working,
                Status::Blocked { kind },
            ],
        );
        let held = tabs.log.session("asks, and is held").unwrap();
        assert!(held.turn().is_some());
        assert_eq!(held.waiting_for(), Some(BusyState::Held));
        let mut outgoing = Outgoing::default();
        let ids = |outgoing: &Outgoing| {
            let found = outgoing.at_work(&tabs.log).into_iter();
            found.map(|(id, _)| id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&outgoing), ["unknown there", "working"]);
        outgoing.refused("unknown there", &Refusal::NotFound, None);
        assert_eq!(ids(&outgoing), ["working"]);

        // The worker can refuse one while its file is looked at.
        let quiet_seconds = 0;
        let news = ["unknown there", "working"].map(|session| Written {
            session: session.into(),
            quiet_seconds,
        });
        outgoing.add_activity(vec![news[0].clone()]);
        assert!(outgoing.next().is_none());
        outgoing.add_activity(news.to_vec());
        let Some(HostMessage::Report(HostReport::Activity { sessions, .. })) = outgoing.next()
        else {
            panic!("no activity");
        };
        assert_eq!(sessions, news[1..]);
    }

    #[test]
    fn a_write_is_told_once_and_a_clock_that_was_set_back_hides_no_later_one() {
        let mut tabs = Tabs::new("writes");
        tabs.open("s", &[Status::Idle, Status::Working]);
        let at_work = || Outgoing::default().at_work(&tabs.log);
        let now = SystemTime::now();
        let mut activity = Activity::default();
        let mut quiet = |at: Option<SystemTime>| {
            let news = activity.news(at_work(), || now, |_| at);
            news.first().map(|written| written.quiet_seconds)
        };
        let ago = |seconds| Some(now - Duration::from_secs(seconds));
        let ahead = |seconds| Some(now + Duration::from_secs(seconds));
        assert_eq!(quiet(None), None);
        assert_eq!(quiet(ago(60)), Some(60));
        assert_eq!(quiet(ago(60)), None);
        assert_eq!(quiet(ago(90)), Some(90), "the clock was set back");
        assert_eq!(quiet(ahead(1)), Some(0));
        assert_eq!(quiet(ahead(3600)), None, "nobody knows when that was");
        assert_eq!(activity.news(vec![], || now, |_| ago(1)), []);
        assert!(activity.told.is_empty());
    }

    #[test]
    fn only_a_regular_file_where_the_harness_writes_says_when() {
        let mut tabs = Tabs::new("where");
        tabs.open("s", &[Status::Idle, Status::Working]);
        let work = tabs.dir.join("projects/work");
        std::fs::create_dir_all(work.join("directory")).unwrap();
        for file in [work.join("file"), tabs.dir.join("outside")] {
            std::fs::write(file, "").unwrap();
        }
        std::os::unix::fs::symlink(work.join("file"), work.join("link")).unwrap();
        let config = Config {
            harnesses: BTreeMap::from([(
                "claude".to_owned(),
                HarnessConfig {
                    config_dir: tabs.dir.clone(),
                    hooks: tabs.dir.join("settings.json"),
                },
            )]),
            ..Config::default()
        };
        let (_, mut source) = Outgoing::default().at_work(&tabs.log).remove(0);
        let mut is_known = |path: PathBuf| {
            source.part.path = path;
            last_written(&source, &config).is_some()
        };
        assert!(is_known(work.join("file")));
        for name in ["link", "directory", "missing", "../../outside"] {
            assert!(!is_known(work.join(name)), "{name}");
        }
        assert!(!is_known(tabs.dir.join("outside")));
    }

    #[test]
    fn it_looks_at_once_and_then_every_two_minutes() {
        let mut activity = Activity::default();
        let due = [0, 119_999, 120_000, 200_000, 240_000].map(|now| activity.is_due(now));
        assert_eq!(due, [true, false, true, false, true]);
    }
}

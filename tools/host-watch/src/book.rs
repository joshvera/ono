//! What is wrong now, what was told, and what is still to be told. See specs/host-watch.spock.
//!
//! Pure: the caller saves it before a prompt goes out, and settles the prompt once it is answered.

use crate::rule::{Rule, Sign};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROMPTS_PER_HOUR: usize = 6;
const HOUR: u64 = 3_600;
/// Of one rule. With more, the oldest are no longer mentioned.
const MOST_PAST: usize = 50;

/// Seconds since 1970. Also the name of an incident, so no two incidents of a rule have the same.
pub type Moment = u64;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Past {
    pub since: Moment,
    pub until: Moment,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct Signal {
    open: Option<Moment>,
    /// The latest incident whose beginning was told.
    told: Option<Moment>,
    /// Those that are over, and nobody was told that.
    past: Vec<Past>,
    /// The latest that a person was shown.
    shown: Option<Moment>,
    latest: Moment,
    /// Nothing about this rule is told, only written down.
    is_silent: bool,
    /// Whether this run has seen how things are. What the file says can be long over, so until then nothing is told.
    #[serde(skip)]
    is_known: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Sent {
    id: String,
    at: Moment,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Book {
    signals: BTreeMap<Rule, Signal>,
    /// The prompts of the last hour, with those that may have arrived.
    sent: Vec<Sent>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Began(Moment),
    Ended(Past),
}

/// One change to tell, as things are now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct News {
    pub rule: Rule,
    pub change: Change,
    /// Earlier incidents that this is the first notice of.
    pub untold: usize,
}

impl News {
    /// The same for each try, so ono-worker knows a second one. It takes letters, digits and _.:- in it.
    pub fn request_id(&self) -> String {
        let (since, what) = match self.change {
            Change::Began(since) => (since, "began"),
            Change::Ended(past) => (past.since, "ended"),
        };
        format!("host-watch:{}:{since}:{what}", self.rule.name())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Next {
    Nothing,
    /// There is news, but there were enough prompts for this hour.
    Capped,
    Tell(News),
}

impl Signal {
    fn look(&mut self, sign: Sign, now: Moment) -> Option<Change> {
        self.is_known |= sign != Sign::Unclear;
        match (self.open, sign) {
            (None, Sign::Begins) => {
                // The clock can be set back, and a name is given once.
                self.latest = now.max(self.latest + 1);
                self.open = Some(self.latest);
                Some(Change::Began(self.latest))
            }
            (Some(since), Sign::Ends) => {
                self.open = None;
                let past = Past {
                    since,
                    until: now.max(since),
                };
                self.past.push(past);
                if self.past.len() > MOST_PAST {
                    self.past.remove(0);
                }
                Some(Change::Ended(past))
            }
            _ => None,
        }
    }

    fn news(&self, rule: Rule) -> Option<News> {
        if !self.is_known {
            return None;
        }
        let (change, before) = match (self.open, self.past.last()) {
            (Some(since), _) if self.told == Some(since) => return None,
            (Some(since), _) => (Change::Began(since), &self.past[..]),
            (None, Some(past)) => (Change::Ended(*past), &self.past[..self.past.len() - 1]),
            (None, None) => return None,
        };
        let untold = before
            .iter()
            .filter(|past| self.told != Some(past.since))
            .count();
        Some(News {
            rule,
            change,
            untold,
        })
    }

    /// By the news that was sent. Meanwhile the incident can have ended, and that is still to be told.
    fn settle(&mut self, change: Change) {
        match change {
            Change::Began(since) => {
                self.told = Some(since);
                self.past.retain(|past| past.since >= since);
            }
            Change::Ended(last) => self.past.retain(|past| past.since > last.since),
        }
    }
}

impl Book {
    /// Rules that are not in `told` are silent. One that was silent until now starts with what is open.
    pub fn set_told(&mut self, told: &[Rule]) {
        for rule in Rule::ALL {
            let signal = self.signals.entry(rule).or_default();
            let is_silent = !told.contains(&rule);
            if signal.is_silent && !is_silent {
                signal.told = None;
                signal.shown = None;
                signal.past.clear();
            }
            signal.is_silent = is_silent;
        }
    }

    pub fn look(&mut self, rule: Rule, sign: Sign, now: Moment) -> Option<Change> {
        self.signals.entry(rule).or_default().look(sign, now)
    }

    pub fn is_open(&self, rule: Rule) -> bool {
        self.signals
            .get(&rule)
            .is_some_and(|signal| signal.open.is_some())
    }

    fn news(&self, is_silent: bool) -> impl Iterator<Item = News> + '_ {
        let of_kind = self
            .signals
            .iter()
            .filter(move |(_, signal)| signal.is_silent == is_silent);
        of_kind.filter_map(|(rule, signal)| signal.news(*rule))
    }

    /// The next news to send. It counts as a prompt from now on, whatever becomes of it.
    pub fn take(&mut self, now: Moment, per_hour: usize) -> Next {
        self.sent.retain(|sent| now.abs_diff(sent.at) < HOUR);
        let mut is_capped = false;
        let next = self.news(false).find(|news| {
            let id = news.request_id();
            // A second try is no second prompt.
            let may_go = self.sent.iter().any(|sent| sent.id == id) || self.sent.len() < per_hour;
            is_capped |= !may_go;
            may_go
        });
        let Some(news) = next else {
            return if is_capped {
                Next::Capped
            } else {
                Next::Nothing
            };
        };
        let id = news.request_id();
        if self.sent.iter().all(|sent| sent.id != id) {
            self.sent.push(Sent { id, at: now });
        }
        Next::Tell(news)
    }

    pub fn settle(&mut self, news: &News) {
        if let Some(signal) = self.signals.get_mut(&news.rule) {
            signal.settle(news.change);
        }
    }

    /// What the silent rules would have told.
    pub fn take_silent(&mut self) -> Vec<News> {
        let all: Vec<News> = self.news(true).collect();
        all.iter().for_each(|news| self.settle(news));
        all
    }

    /// What a person is to be shown, once for each incident. With `is_cut_off` also what the orchestrator cannot be told.
    pub fn take_for_a_person(&mut self, is_cut_off: bool) -> Vec<News> {
        let mut all = Vec::new();
        for (rule, signal) in &mut self.signals {
            let Some(since) = signal.open else { continue };
            let is_untold = is_cut_off && signal.told != Some(since);
            if signal.is_silent
                || !signal.is_known
                || signal.shown == Some(since)
                || !(rule.needs_a_person() || is_untold)
            {
                continue;
            }
            signal.shown = Some(since);
            all.push(News {
                rule: *rule,
                change: Change::Began(since),
                untold: 0,
            });
        }
        all
    }
}

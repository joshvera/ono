//! When a problem begins and when it is over. Pure: readings come in with the time at which they were taken.

use crate::GIB;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Duration;

/// In the order in which news is told.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    DiskUrgent,
    Pressure,
    SwapFast,
    Rex,
    Ono,
    SwapHigh,
    DiskLow,
}

impl Rule {
    pub const ALL: [Rule; 7] = [
        Rule::DiskUrgent,
        Rule::Pressure,
        Rule::SwapFast,
        Rule::Rex,
        Rule::Ono,
        Rule::SwapHigh,
        Rule::DiskLow,
    ];

    /// As in the configuration and in request IDs.
    pub fn name(self) -> &'static str {
        match self {
            Rule::DiskUrgent => "disk-urgent",
            Rule::Pressure => "pressure",
            Rule::SwapFast => "swap-fast",
            Rule::Rex => "rex",
            Rule::Ono => "ono",
            Rule::SwapHigh => "swap-high",
            Rule::DiskLow => "disk-low",
        }
    }

    pub fn is_about_memory(self) -> bool {
        matches!(self, Rule::Pressure | Rule::SwapFast | Rule::SwapHigh)
    }

    /// Whether a person is shown it too: it is urgent, or the way to the orchestrator may be what is broken.
    pub fn needs_a_person(self) -> bool {
        !matches!(self, Rule::SwapHigh | Rule::DiskLow)
    }
}

/// What the latest reading says about a rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sign {
    Begins,
    Ends,
    /// Neither, so what is open stays open, and what is not does not begin.
    Between,
    /// Too few readings since the program started to tell whether something from before is over.
    Unclear,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pressure {
    Normal,
    Warning,
    Critical,
}

pub const DISK_LOW: (u64, u64) = (60 * GIB, 90 * GIB);
pub const DISK_URGENT: (u64, u64) = (20 * GIB, 40 * GIB);
/// More than the first begins it, less than the second ends it.
pub const SWAP_HIGH: (u64, u64) = (32 * GIB, 16 * GIB);
pub const SWAP_JUMP: u64 = 8 * GIB;
pub const SWAP_JUMP_WITHIN: Duration = Duration::from_secs(30);
const SWAP_IS_STILL: u64 = GIB / 2;
const STILL_FOR: Duration = Duration::from_secs(300);
const CRITICAL_FOR: Duration = Duration::from_secs(5);
const REX_FAILURES: u32 = 2;
const ONO_FAILURES: u32 = 3;
const GOOD_CHECKS: u32 = 2;

fn below((begins, ends): (u64, u64), value: u64) -> Sign {
    match value {
        value if value < begins => Sign::Begins,
        value if value > ends => Sign::Ends,
        _ => Sign::Between,
    }
}

pub fn disk(free: u64) -> [(Rule, Sign); 2] {
    [
        (Rule::DiskUrgent, below(DISK_URGENT, free)),
        (Rule::DiskLow, below(DISK_LOW, free)),
    ]
}

/// The rules that need more than the latest reading. Times are of a clock that stands still while the Mac sleeps.
#[derive(Debug, Default)]
pub struct Rules {
    /// The first is the newest that is at least five minutes old, once there is one.
    swap: VecDeque<(Duration, u64)>,
    jumped: Option<Duration>,
    critical_since: Option<Duration>,
    normal_since: Option<Duration>,
    first_pressure: Option<Duration>,
    rex: Streak,
    ono: Streak,
}

impl Rules {
    pub fn swap(&mut self, now: Duration, used: u64) -> [(Rule, Sign); 2] {
        self.swap.push_back((now, used));
        while self
            .swap
            .get(1)
            .is_some_and(|(at, _)| now.saturating_sub(*at) >= STILL_FOR)
        {
            self.swap.pop_front();
        }
        let grown = used.saturating_sub(self.least_within(now, SWAP_JUMP_WITHIN));
        let is_past = |at: Duration| now.saturating_sub(at) >= STILL_FOR;
        let fast = if grown >= SWAP_JUMP {
            self.jumped = Some(now);
            Sign::Begins
        } else if self.is_still(now, used) {
            Sign::Ends
        } else if self.swap.front().is_some_and(|(at, _)| is_past(*at)) {
            Sign::Between
        } else {
            Sign::Unclear
        };
        let high = match used {
            used if used > SWAP_HIGH.0 => Sign::Begins,
            used if used < SWAP_HIGH.1 => Sign::Ends,
            _ => Sign::Between,
        };
        [(Rule::SwapFast, fast), (Rule::SwapHigh, high)]
    }

    fn least_within(&self, now: Duration, span: Duration) -> u64 {
        let recent = self
            .swap
            .iter()
            .rev()
            .take_while(|(at, _)| now.saturating_sub(*at) <= span);
        recent.map(|(_, used)| *used).min().unwrap_or_default()
    }

    /// Small changes do not matter, only what they add up to.
    fn is_still(&self, now: Duration, used: u64) -> bool {
        let is_past = |at: Duration| now.saturating_sub(at) >= STILL_FOR;
        self.jumped.is_none_or(is_past)
            && self.swap.front().is_some_and(|(at, before)| {
                is_past(*at) && used.saturating_sub(*before) < SWAP_IS_STILL
            })
    }

    pub fn swap_grown(&self, now: Duration) -> u64 {
        let used = self.swap.back().map_or(0, |(_, used)| *used);
        used.saturating_sub(self.least_within(now, SWAP_JUMP_WITHIN))
    }

    pub fn pressure(&mut self, now: Duration, pressure: Pressure) -> (Rule, Sign) {
        let since = |is_so: bool, since: Option<Duration>| is_so.then(|| since.unwrap_or(now));
        self.critical_since = since(pressure == Pressure::Critical, self.critical_since);
        self.normal_since = since(pressure == Pressure::Normal, self.normal_since);
        self.first_pressure.get_or_insert(now);
        let lasts =
            |since: Option<Duration>, span| since.is_some_and(|at| now.saturating_sub(at) >= span);
        let sign = if lasts(self.critical_since, CRITICAL_FOR) {
            Sign::Begins
        } else if lasts(self.normal_since, STILL_FOR) {
            Sign::Ends
        } else if lasts(self.first_pressure, STILL_FOR) {
            Sign::Between
        } else {
            Sign::Unclear
        };
        (Rule::Pressure, sign)
    }

    pub fn rex(&mut self, is_good: bool) -> (Rule, Sign) {
        (Rule::Rex, self.rex.after(is_good, REX_FAILURES))
    }

    pub fn ono(&mut self, is_good: bool) -> (Rule, Sign) {
        (Rule::Ono, self.ono.after(is_good, ONO_FAILURES))
    }
}

/// Checks with the same result, one after another.
#[derive(Debug, Default)]
struct Streak {
    is_good: bool,
    length: u32,
    /// Of all checks.
    count: u32,
}

impl Streak {
    fn after(&mut self, is_good: bool, failures: u32) -> Sign {
        self.length = if self.is_good == is_good {
            self.length.saturating_add(1)
        } else {
            1
        };
        self.is_good = is_good;
        self.count = self.count.saturating_add(1);
        match is_good {
            true if self.length >= GOOD_CHECKS => Sign::Ends,
            false if self.length >= failures => Sign::Begins,
            _ if self.count < GOOD_CHECKS => Sign::Unclear,
            _ => Sign::Between,
        }
    }
}

//! Who no longer looks. Each program counts its looks in its file. One is late when a reader has seen the same count for the
//! whole time, while the reader itself looked steadily.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

/// A reader that was away for longer (it was held up, or the machine slept) has seen nothing in between.
const STEADY: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub struct Watch<K> {
    last: Option<Duration>,
    seen: HashMap<K, Seen>,
}

#[derive(Debug)]
struct Seen {
    count: u64,
    since: Duration,
    is_new: bool,
}

impl<K: Eq + Hash> Default for Watch<K> {
    fn default() -> Watch<K> {
        Watch {
            last: None,
            seen: HashMap::new(),
        }
    }
}

/// The time that one reader has spent looking. While the machine sleeps, nobody else gets on either, so a gap counts as little.
#[derive(Debug, Default)]
pub struct Awake {
    last: Option<Duration>,
    time: Duration,
}

impl Awake {
    /// To be asked at each look.
    pub fn at(&mut self, now: Duration) -> Duration {
        let gap = self
            .last
            .map_or(Duration::ZERO, |last| now.saturating_sub(last));
        self.last = Some(now);
        self.time += gap.min(STEADY);
        self.time
    }
}

impl<K: Eq + Hash> Watch<K> {
    /// Forgets how long the counts have stood still.
    pub fn start_over(&mut self) {
        self.seen.clear();
    }

    /// One look at all that there is now.
    pub fn look(&mut self, now: Duration, counts: impl IntoIterator<Item = (K, u64)>) {
        let is_steady = self
            .last
            .is_some_and(|last| now.saturating_sub(last) <= STEADY);
        self.last = Some(now);
        for seen in self.seen.values_mut() {
            seen.is_new = false;
        }
        for (key, count) in counts {
            let since = match self.seen.get(&key) {
                Some(seen) if is_steady && seen.count == count => seen.since,
                _ => now,
            };
            let is_new = true;
            self.seen.insert(
                key,
                Seen {
                    count,
                    since,
                    is_new,
                },
            );
        }
        self.seen.retain(|_, seen| seen.is_new);
    }

    /// As of the last look.
    pub fn is_late(&self, key: &K, limit: Duration) -> bool {
        self.last
            .zip(self.seen.get(key))
            .is_some_and(|(last, seen)| last.saturating_sub(seen.since) >= limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(2);

    fn at(tenths: u64) -> Duration {
        Duration::from_millis(tenths * 100)
    }

    #[test]
    fn one_that_no_longer_counts_is_late_after_the_limit() {
        let mut watch = Watch::default();
        for tenths in 0..20 {
            watch.look(at(tenths), [("counts", tenths), ("hangs", 7)]);
            assert!(!watch.is_late(&"hangs", LIMIT));
        }
        watch.look(at(20), [("counts", 20), ("hangs", 7)]);
        assert!(watch.is_late(&"hangs", LIMIT));
        assert!(!watch.is_late(&"counts", LIMIT));
        assert!(!watch.is_late(&"unknown", LIMIT));
        watch.look(at(21), [("hangs", 8)]);
        assert!(!watch.is_late(&"hangs", LIMIT));
    }

    #[test]
    fn a_gap_counts_as_little() {
        let mut awake = Awake::default();
        assert_eq!(awake.at(at(7)), at(0));
        assert_eq!(awake.at(at(12)), at(5));
        // The machine slept for an hour.
        assert_eq!(awake.at(at(36_012)), at(15));
        assert_eq!(awake.at(at(36_013)), at(16));
    }

    #[test]
    fn a_reader_that_starts_over_has_seen_nothing_before() {
        let mut watch = Watch::default();
        for tenths in 0..=20 {
            watch.look(at(tenths), [("a", 7)]);
        }
        assert!(watch.is_late(&"a", LIMIT));
        watch.start_over();
        assert!(!watch.is_late(&"a", LIMIT));
        watch.look(at(21), [("a", 7)]);
        assert!(!watch.is_late(&"a", LIMIT));
    }

    #[test]
    fn a_reader_that_was_away_starts_again() {
        let mut watch = Watch::default();
        for tenths in 0..19 {
            watch.look(at(tenths), [("a", 7)]);
        }
        // The machine slept for an hour. Then both go on, and the reader is the first.
        watch.look(at(36_000), [("a", 7)]);
        assert!(!watch.is_late(&"a", LIMIT));
        watch.look(at(36_005), [("a", 7)]);
        assert!(!watch.is_late(&"a", LIMIT));
        for tenths in 36_006..36_021 {
            watch.look(at(tenths), [("a", 7)]);
        }
        assert!(watch.is_late(&"a", LIMIT));
    }
}

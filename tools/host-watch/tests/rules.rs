//! When something begins and ends, with made-up readings and with the free space of two real days.

use host_watch::GIB;
use host_watch::book::{Book, Change, Next};
use host_watch::rule::{Pressure, Rule, Rules, Sign, disk};
use std::time::Duration;

const START: u64 = 1_800_000_000;

/// Every notice about a disk, if each is told at once.
fn told(samples: impl Iterator<Item = (u64, u64)>) -> Vec<(Rule, Change)> {
    let mut book = Book::default();
    book.set_told(&[Rule::DiskLow, Rule::DiskUrgent]);
    let mut told = Vec::new();
    for (at, free) in samples {
        for (rule, sign) in disk(free) {
            book.look(rule, sign, at);
        }
        while let Next::Tell(news) = book.take(at, usize::MAX) {
            book.settle(&news);
            told.push((news.rule, news.change));
        }
    }
    told
}

#[test]
fn two_real_days_give_three_notices_of_little_space_and_two_urgent_ones() {
    let samples = include_str!("data/free-space.tsv").lines().map(|line| {
        let (seconds, gib) = line.split_once('\t').unwrap();
        let free: f64 = gib.parse().unwrap();
        (
            START + seconds.parse::<u64>().unwrap(),
            (free * GIB as f64) as u64,
        )
    });
    let told = told(samples);
    let of = |rule, began| {
        let is_so = |(which, change): &&(Rule, Change)| {
            *which == rule && matches!(change, Change::Began(_)) == began
        };
        told.iter().filter(is_so).count()
    };
    assert_eq!(
        (of(Rule::DiskLow, true), of(Rule::DiskUrgent, true)),
        (3, 2),
        "{told:?}"
    );
    // Each of them is over at the end of the two days, and that is told too.
    assert_eq!(
        (of(Rule::DiskLow, false), of(Rule::DiskUrgent, false)),
        (3, 2),
        "{told:?}"
    );
}

#[test]
fn free_space_between_the_two_limits_changes_nothing() {
    let gib = [61, 59, 61, 89, 59, 91, 89, 61, 19, 21, 39, 19, 41, 91];
    let told = told(
        gib.iter()
            .enumerate()
            .map(|(at, gib)| (START + at as u64, gib * GIB)),
    );
    let begins = |rule| (rule, true);
    let ends = |rule| (rule, false);
    let short: Vec<_> = told
        .iter()
        .map(|(rule, change)| (*rule, matches!(change, Change::Began(_))))
        .collect();
    assert_eq!(
        short,
        [
            begins(Rule::DiskLow),
            ends(Rule::DiskLow),
            begins(Rule::DiskUrgent),
            begins(Rule::DiskLow),
            ends(Rule::DiskUrgent),
            ends(Rule::DiskLow),
        ]
    );
}

/// Feeds one value a second, and returns when each rule about swap began and ended.
fn swap(used: impl Fn(u64) -> u64, seconds: u64) -> Vec<(u64, Rule, bool)> {
    let (mut rules, mut book) = (Rules::default(), Book::default());
    let mut changes = Vec::new();
    for second in 0..seconds {
        for (rule, sign) in rules.swap(Duration::from_secs(second), used(second)) {
            if let Some(change) = book.look(rule, sign, START + second) {
                changes.push((second, rule, matches!(change, Change::Began(_))));
            }
        }
    }
    changes
}

#[test]
fn a_slow_leak_is_told() {
    // 5 GiB a minute, which is never 8 GiB in 30 seconds.
    let changes = swap(|second| second * 5 * GIB / 60, 900);
    assert_eq!(changes, [(385, Rule::SwapHigh, true)]);
}

#[test]
fn high_swap_ends_only_when_it_is_much_lower() {
    let used = |second| match second {
        0..10 => 33 * GIB,
        10..20 => 17 * GIB,
        20..30 => 31 * GIB,
        _ => 15 * GIB,
    };
    let of_high: Vec<_> = swap(used, 40)
        .into_iter()
        .filter(|(_, rule, _)| *rule == Rule::SwapHigh)
        .collect();
    assert_eq!(
        of_high,
        [(0, Rule::SwapHigh, true), (30, Rule::SwapHigh, false)]
    );
}

#[test]
fn small_changes_do_not_hold_a_jump_open() {
    // 9 GiB in 9 seconds, and then up and down by a quarter of a GiB for as long as it lasts.
    let used = |second: u64| second.min(9) * GIB + second % 2 * GIB / 4;
    let changes = swap(used, 700);
    let [
        (began, Rule::SwapFast, true),
        (ended, Rule::SwapFast, false),
    ] = changes[..]
    else {
        panic!("{changes:?}");
    };
    assert!((8..=9).contains(&began), "{began}");
    // Five minutes after the last second in which it was 8 GiB more than half a minute before.
    assert!((330..=345).contains(&ended), "{ended}");
}

#[test]
fn a_jump_lasts_while_swap_goes_on_growing_slowly() {
    let used = |second: u64| {
        if second < 9 {
            second * GIB
        } else {
            9 * GIB + (second - 9) * GIB / 300
        }
    };
    assert_eq!(
        swap(used, 2_000)
            .iter()
            .filter(|(_, rule, _)| *rule == Rule::SwapFast)
            .count(),
        1
    );
}

#[test]
fn swap_that_is_given_back_first_can_still_jump() {
    let used = |second: u64| match second {
        0..20 => 10 * GIB,
        20..25 => GIB,
        _ => 9 * GIB + GIB / 2,
    };
    assert!(swap(used, 30).contains(&(25, Rule::SwapFast, true)));
}

#[test]
fn pressure_has_to_stay_critical_for_five_seconds_and_normal_for_five_minutes() {
    let mut rules = Rules::default();
    let mut sign = |second, pressure| rules.pressure(Duration::from_secs(second), pressure).1;
    assert_eq!(sign(0, Pressure::Critical), Sign::Unclear);
    assert_eq!(sign(4, Pressure::Critical), Sign::Unclear);
    assert_eq!(sign(5, Pressure::Warning), Sign::Unclear);
    assert_eq!(sign(6, Pressure::Critical), Sign::Unclear);
    assert_eq!(sign(11, Pressure::Critical), Sign::Begins);
    assert_eq!(sign(12, Pressure::Normal), Sign::Unclear);
    assert_eq!(sign(311, Pressure::Normal), Sign::Between);
    assert_eq!(sign(311, Pressure::Warning), Sign::Between);
    assert_eq!(sign(312, Pressure::Normal), Sign::Between);
    assert_eq!(sign(612, Pressure::Normal), Sign::Ends);
}

#[test]
fn rex_fails_twice_and_ono_three_times_before_it_is_a_problem() {
    let mut rules = Rules::default();
    let rex: Vec<Sign> = [true, false, true, false, false, true, true]
        .map(|good| rules.rex(good).1)
        .to_vec();
    use Sign::{Begins, Between, Ends, Unclear};
    assert_eq!(
        rex,
        [Unclear, Between, Between, Between, Begins, Between, Ends]
    );
    let ono: Vec<Sign> = [false, false, true, false, false, false, true, true]
        .map(|good| rules.ono(good).1)
        .to_vec();
    assert_eq!(
        ono,
        [
            Unclear, Between, Between, Between, Between, Begins, Between, Ends
        ]
    );
}

#[test]
fn after_a_start_it_takes_five_minutes_to_know_that_swap_grows_no_more() {
    let mut rules = Rules::default();
    // Slowly, so that it is neither a jump nor over.
    let mut sign = |second: u64| rules.swap(Duration::from_secs(second), second * GIB / 300)[0].1;
    let signs: Vec<Sign> = (0..=300).map(&mut sign).collect();
    assert!(signs[..300].iter().all(|sign| *sign == Sign::Unclear));
    assert_eq!(signs[300], Sign::Between);
}

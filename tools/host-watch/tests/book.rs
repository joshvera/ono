//! What specs/host-watch.spock leaves out: more than one rule, silent rules, notifications and the clock.

use host_watch::book::{Book, Change, News, Next, Past};
use host_watch::rule::{Rule, Sign};

fn told(rules: &[Rule]) -> Book {
    let mut book = Book::default();
    book.set_told(rules);
    book
}

fn next(book: &mut Book, now: u64) -> News {
    match book.take(now, 6) {
        Next::Tell(news) => news,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_urgent_comes_first_and_the_ids_fit_ono_worker() {
    let mut book = told(&Rule::ALL);
    for rule in Rule::ALL.into_iter().rev() {
        book.look(rule, Sign::Begins, 100);
    }
    let mut ids = Vec::new();
    while let Next::Tell(news) = book.take(100, usize::MAX) {
        book.settle(&news);
        ids.push(news.request_id());
    }
    let expected = Rule::ALL.map(|rule| format!("host-watch:{}:100:began", rule.name()));
    assert_eq!(ids, expected);
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte);
    assert!(
        ids.iter()
            .all(|id| id.len() <= 128 && id.bytes().all(is_allowed))
    );
}

#[test]
fn six_prompts_an_hour_over_all_rules_and_then_the_news_of_then() {
    let mut book = told(&[Rule::DiskLow, Rule::DiskUrgent]);
    for at in 0..3 {
        book.look(Rule::DiskLow, Sign::Begins, 100 + at * 10);
        let news = next(&mut book, 100 + at * 10);
        book.settle(&news);
        book.look(Rule::DiskLow, Sign::Ends, 105 + at * 10);
        let news = next(&mut book, 105 + at * 10);
        book.settle(&news);
    }
    book.look(Rule::DiskUrgent, Sign::Begins, 200);
    assert_eq!(book.take(200, 6), Next::Capped);
    book.look(Rule::DiskUrgent, Sign::Ends, 300);
    assert_eq!(book.take(3_699, 6), Next::Capped);
    assert_eq!(
        next(&mut book, 3_700).change,
        Change::Ended(Past {
            since: 200,
            until: 300
        })
    );
}

#[test]
fn a_notice_counts_the_earlier_ones_that_nobody_was_told_of() {
    let mut book = told(&[Rule::DiskLow]);
    for at in [100, 200] {
        book.look(Rule::DiskLow, Sign::Begins, at);
        book.look(Rule::DiskLow, Sign::Ends, at + 50);
    }
    book.look(Rule::DiskLow, Sign::Begins, 300);
    let news = next(&mut book, 300);
    assert_eq!((news.change, news.untold), (Change::Began(300), 2));
    book.settle(&news);
    book.look(Rule::DiskLow, Sign::Ends, 350);
    let news = next(&mut book, 350);
    assert_eq!(
        (news.change, news.untold),
        (
            Change::Ended(Past {
                since: 300,
                until: 350
            }),
            0
        )
    );
}

#[test]
fn a_clock_that_is_set_back_gives_no_name_twice() {
    let mut book = told(&[Rule::DiskLow]);
    book.look(Rule::DiskLow, Sign::Begins, 1_000);
    book.look(Rule::DiskLow, Sign::Ends, 900);
    assert_eq!(
        book.look(Rule::DiskLow, Sign::Begins, 500),
        Some(Change::Began(1_001))
    );
}

#[test]
fn a_silent_rule_tells_nobody_and_one_that_is_turned_on_starts_with_what_is_open() {
    let mut book = told(&[]);
    book.look(Rule::SwapHigh, Sign::Begins, 100);
    book.look(Rule::Rex, Sign::Begins, 100);
    book.look(Rule::Rex, Sign::Ends, 200);
    assert_eq!(book.take(200, 6), Next::Nothing);
    assert!(book.take_for_a_person(true).is_empty());
    let would: Vec<_> = book.take_silent().iter().map(News::request_id).collect();
    assert_eq!(
        would,
        ["host-watch:rex:100:ended", "host-watch:swap-high:100:began"]
    );
    assert!(book.take_silent().is_empty(), "each of them once");
    book.look(Rule::Rex, Sign::Begins, 300);
    book.look(Rule::Rex, Sign::Ends, 400);

    book.set_told(&Rule::ALL);
    let news = next(&mut book, 500);
    assert_eq!(
        (news.rule, news.change),
        (Rule::SwapHigh, Change::Began(100))
    );
    book.settle(&news);
    assert_eq!(
        book.take(500, 6),
        Next::Nothing,
        "what a silent rule saw before is not told later"
    );
}

#[test]
fn a_person_is_shown_each_incident_once_and_little_space_only_if_ono_cannot_be_reached() {
    let mut book = told(&Rule::ALL);
    for rule in [Rule::DiskUrgent, Rule::DiskLow, Rule::Ono, Rule::SwapHigh] {
        book.look(rule, Sign::Begins, 100);
    }
    let shown = |book: &mut Book, is_cut_off| {
        book.take_for_a_person(is_cut_off)
            .iter()
            .map(|news| news.rule)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&mut book, false), [Rule::DiskUrgent, Rule::Ono]);
    assert!(shown(&mut book, false).is_empty());
    let settled = News {
        rule: Rule::SwapHigh,
        change: Change::Began(100),
        untold: 0,
    };
    book.settle(&settled);
    assert_eq!(shown(&mut book, true), [Rule::DiskLow]);
    assert!(shown(&mut book, true).is_empty());
}

#[test]
fn after_a_restart_each_rule_waits_until_it_is_known_how_things_are() {
    let mut before = told(&Rule::ALL);
    for rule in [Rule::DiskUrgent, Rule::Ono, Rule::Rex] {
        before.look(rule, Sign::Begins, 100);
    }
    before.look(Rule::Rex, Sign::Ends, 200);
    let saved = serde_json::to_string(&before).unwrap();
    let mut book: Book = serde_json::from_str(&saved).unwrap();
    book.set_told(&Rule::ALL);
    book.look(Rule::Ono, Sign::Unclear, 300);
    assert_eq!(book.take(300, 6), Next::Nothing);
    assert!(book.take_for_a_person(true).is_empty());
    // Between its limits it is still open.
    book.look(Rule::DiskUrgent, Sign::Between, 300);
    let news = next(&mut book, 300);
    assert_eq!(
        (news.rule, news.change),
        (Rule::DiskUrgent, Change::Began(100))
    );
    book.settle(&news);
    assert_eq!(book.take_for_a_person(true), [news]);
    assert_eq!(book.take(300, 6), Next::Nothing);
    book.look(Rule::Ono, Sign::Ends, 400);
    let news = next(&mut book, 400);
    let over = Past {
        since: 100,
        until: 400,
    };
    assert_eq!((news.rule, news.change), (Rule::Ono, Change::Ended(over)));
}

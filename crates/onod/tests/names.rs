//! What the worker hears of the names of a tab (RFD 0003), with the log that is on disk.
mod common;
use common::*;
use ono_harnesses::event::*;
use ono_rex::WindowLabel;
use onod::names::{Era, Names, Now};

fn at(label: Option<&str>, revision: u64) -> WindowLabel {
    WindowLabel {
        session: "session".into(),
        window: "window".into(),
        label: label.map(str::to_owned),
        revision,
    }
}
fn renamed(count: u32, label: Option<&str>) -> HostReport {
    HostReport::Renamed {
        session: "s".into(),
        count,
        label: label.map(str::to_owned),
    }
}

/// To take only the emoji away, a person clears the label and types the name. The worker
/// has to hear of both, or it keeps the emoji.
#[test]
fn each_rename_that_waited_for_an_answer_is_told() {
    let era = Era {
        instance: "rex".into(),
        boot: "boot".into(),
    };
    let now = Now {
        awake_ms: 0,
        era: &era,
    };
    // Before the write or after it, as Rex has it.
    for written_at in [5, 3] {
        let mut h = Host::with_agent(Harness::Claude, None);
        let mut names = |f: &mut dyn FnMut(&mut Names)| {
            h.log.names("s", |names| f(names)).unwrap();
            h.log.drain_reports()
        };
        names(&mut |n| *n = Names::opened(Some("🔥 Old".into()), false));
        names(&mut |n| n.found(Some(at(Some("🔥 Old"), 1)), false, now));
        let one = names(&mut |n| n.labeled(&at(Some("one"), 2), now));
        assert_eq!(one, [renamed(1, Some("one"))]);
        names(&mut |n| n.told(Some("🔥 one".into()), 1));
        names(&mut |n| assert!(n.write(&era).is_some()));
        let typed = if written_at == 5 { [3, 4] } else { [4, 5] };
        for (label, revision) in [None, Some("two")].into_iter().zip(typed) {
            let reports = names(&mut |n| n.labeled(&at(label, revision), now));
            assert_eq!(reports, [], "that waits for the answer");
        }
        let reports = names(&mut |n| n.answered(Ok(written_at), now));
        assert_eq!(reports, [renamed(2, None), renamed(3, Some("two"))]);
    }
}

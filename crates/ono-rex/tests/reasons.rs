use ExitReason::{Crashed, HostRebooted, Normal};
use ono_rex::{Change, ExitReason};

#[test]
fn classifies_observed_evidence_without_inferring_a_signal_from_shell_status() {
    for (exit_code, error, expected) in [
        (0, None, Normal),
        (129, Some("exit status 129"), Normal),
        (-1, Some("signal: hangup"), Normal),
        (-1, Some("signal: interrupt"), Normal),
        (1, Some("exit status 1"), Crashed),
        (7, Some("exit status 7"), Crashed),
        (130, None, Crashed),
        (-1, Some("signal: killed"), Crashed),
        (-1, None, Crashed),
    ] {
        let change = Change::ChildExited {
            exit_code,
            error: error.map(String::from),
        };
        assert_eq!(ExitReason::observed(&change), Some(expected), "{change:?}");
    }
    assert_eq!(ExitReason::observed(&Change::BlockClosed), Some(Normal));
    assert_eq!(ExitReason::observed(&Change::Hidden), None);
    assert_eq!(ExitReason::observed(&Change::Returned), None);
}

#[test]
fn missing_after_reconnect_depends_on_boot_identity() {
    assert_eq!(ExitReason::missing("boot-a", "boot-a"), Crashed);
    assert_eq!(ExitReason::missing("boot-a", "boot-b"), HostRebooted);
}

use ono_harnesses::event::*;
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Debug;

fn round_trip<T: Serialize + DeserializeOwned + Debug + PartialEq>(value: T) -> String {
    let wire = serde_json::to_string(&value).unwrap();
    assert_eq!(serde_json::from_str::<T>(&wire).unwrap(), value);
    wire
}

#[test]
fn lifecycle_preserves_record_and_exit_evidence() {
    for event in [
        Lifecycle::Ready,
        Lifecycle::Working,
        Lifecycle::Blocked {
            on: "question".into(),
            record: Some("startup/hooks".into()),
        },
        Lifecycle::Unblocked { record: None },
        Lifecycle::TurnEnded {
            outcome: Outcome::Unknown,
        },
        Lifecycle::Ended {
            reason: EndReason::HostRebooted,
            stranded: true,
        },
    ] {
        let reboot = matches!(event, Lifecycle::Ended { .. });
        let wire = round_trip(Event {
            id: "ev1".into(),
            session: "s1".into(),
            sequence: 7,
            event,
        });
        if reboot {
            assert!(wire.contains(r#""reason":"host_rebooted""#));
        }
    }
}

#[test]
fn assignment_uses_worker_field_names() {
    let wire = round_trip(Assignment {
        role: Role::Coordinator,
        project_id: Some("p1".into()),
        project_name: Some("Ono".into()),
        instructions: "Review".into(),
        revision: 2,
    });
    assert!(wire.contains(r#""projectId":"p1""#));
    assert!(wire.contains(r#""projectName":"Ono""#));
}

#[test]
fn final_unconfirmed_and_in_progress_are_distinct() {
    let pending = round_trip(DeliveryResult::Busy {
        state: BusyState::Typing,
    });
    let abandoned = round_trip(DeliveryResult::Busy {
        state: BusyState::Unconfirmed,
    });
    assert_ne!(pending, abandoned);
    assert!(abandoned.contains(r#""state":"unconfirmed""#));
}

#[test]
fn delayed_controls_must_identify_the_attempt() {
    let settle = Settle {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
        action: SettleAction::Release,
    };
    round_trip(Clear {
        session: settle.session.clone(),
        attempt: settle.attempt.clone(),
    });
    round_trip(settle);
    assert!(serde_json::from_str::<Clear>(r#"{"session":"s"}"#).is_err());
    assert!(
        serde_json::from_str::<Settle>(r#"{"session":"s","message":"m","action":"release"}"#)
            .is_err()
    );
}

#[test]
fn host_acknowledgements_keep_attempt_and_gate_after_mail_leaves() {
    let key = Unresolved {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
    };
    let tab = Clear {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
    };
    for report in [
        HostReport::Settled {
            key: key.clone(),
            gate_open: false,
        },
        HostReport::Confirmed {
            key,
            gate_open: false,
        },
        HostReport::Cleared {
            key: tab.clone(),
            gate_open: true,
        },
    ] {
        assert!(round_trip(report).contains(r#""gateOpen":"#));
    }
    for state in [HoldState::Submitted, HoldState::Dirty, HoldState::Freed] {
        round_trip(HostReport::TabHold {
            key: tab.clone(),
            state,
        });
    }
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"tab_hold","key":{"session":"s"},"state":"submitted"}"#
        )
        .is_err()
    );
}

#[test]
fn failed_open_names_the_new_session_and_request() {
    round_trip(HostReport::HostResult {
        request: "wake-1".into(),
        session: "new".into(),
        result: HostResult::Failed {
            reason: "Rex refused the open".into(),
        },
    });
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"host_result","request":"wake-1","result":{"type":"ok"}}"#
        )
        .is_err()
    );
}

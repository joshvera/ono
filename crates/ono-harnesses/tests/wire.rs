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

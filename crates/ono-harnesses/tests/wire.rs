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
        Lifecycle::Gap,
        Lifecycle::Continued { turn: "t".into() },
        Lifecycle::TurnEnded {
            turn: "t".into(),
            outcome: Outcome::Unknown,
            subagents: Subagents::Unknown,
            asked: false,
            cause: None,
        },
        Lifecycle::Ended {
            reason: EndReason::HostRebooted,
            stranded: true,
            evidence: None,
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
fn a_cause_is_a_kind_and_at_most_a_time() {
    let failed = |cause| Lifecycle::TurnEnded {
        turn: "t".into(),
        outcome: Outcome::Errored,
        subagents: Subagents::Count(0),
        asked: false,
        cause,
    };
    let limit = FailureCause::UsageLimit {
        resets_at: ResetsAt::new(1_798_138_508, 1_798_130_528),
    };
    let wire = round_trip(failed(Some(limit)));
    let cause = r#""cause":{"type":"usage_limit","resets_at":1798138508}"#;
    assert!(wire.contains(cause), "{wire}");
    // A worker from before knows neither field.
    assert!(!round_trip(failed(None)).contains("cause"));
    let limit = FailureCause::UsageLimit { resets_at: None };
    assert_eq!(round_trip(limit), r#"{"type":"usage_limit"}"#);
    assert_eq!(
        round_trip(Lifecycle::FailureExplained {
            turn: "t".into(),
            cause: FailureCause::Connection,
        }),
        r#"{"type":"failure_explained","turn":"t","cause":{"type":"connection"}}"#
    );
}

#[test]
fn assignment_uses_worker_field_names() {
    let wire = round_trip(Assignment {
        role: Role::Orchestrator,
        project_id: Some("p1".into()),
        project_name: Some("Ono".into()),
        instructions: "Review".into(),
        revision: 2,
    });
    assert!(wire.contains(r#""projectId":"p1""#));
    assert!(wire.contains(r#""projectName":"Ono""#));
    assert!(wire.contains(r#""role":"orchestrator""#));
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
    for (state, name) in [
        (AttemptState::Submitted, "submitted"),
        (AttemptState::Dirty, "dirty"),
    ] {
        let wire = round_trip(Clear::Attempt(AttemptClear {
            session: settle.session.clone(),
            attempt: settle.attempt.clone(),
            state: Some(state),
        }));
        assert!(wire.contains(&format!(r#""state":"{name}""#)));
    }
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
    let tab = AttemptKey {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
    };
    let clear = Clear::Attempt(AttemptClear {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
        state: None,
    });
    round_trip(HostReport::Taken { key: key.clone() });
    round_trip(HostReport::ClearFailed { key: clear.clone() });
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
            key: clear.clone(),
            gate_open: true,
        },
    ] {
        assert!(round_trip(report).contains(r#""gateOpen":"#));
    }
    for change in [
        ClearState::Active(ActiveHold::Submitted { key: tab.clone() }),
        ClearState::Active(ActiveHold::Dirty { key: tab.clone() }),
        ClearState::Freed { key: clear },
    ] {
        round_trip(HostReport::TabHold { change });
    }
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"tab_hold","key":{"session":"s"},"state":"submitted"}"#
        )
        .is_err()
    );
}

#[test]
fn only_a_message_that_is_sent_again_names_what_the_person_saw() {
    let first = Delivery {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
        text: "hello".into(),
        seen: None,
    };
    assert!(!round_trip(first.clone()).contains("seen"));
    let again = Delivery {
        seen: Some(7),
        ..first
    };
    assert!(round_trip(again).contains(r#""seen":7"#));
}

#[test]
fn a_refusal_is_reported_alone_and_in_a_list() {
    assert_eq!(round_trip(BusyState::Composer), r#""composer""#);
    round_trip(HostReport::ComposerRefusal {
        session: "s".into(),
        refused: true,
    });
    round_trip(HostReport::ComposerRefusals {
        host: "mac".into(),
        sessions: vec!["s".into()],
    });
}

#[test]
fn activity_says_how_long_ago_and_not_when() {
    let wire = round_trip(HostReport::Activity {
        host: "mac".into(),
        sessions: vec![Written {
            session: "s".into(),
            quiet_seconds: 12,
        }],
    });
    assert_eq!(
        wire,
        r#"{"type":"activity","host":"mac","sessions":[{"session":"s","quietSeconds":12}]}"#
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

#[test]
fn clear_rejects_ambiguous_attempt_and_turn() {
    assert!(
        serde_json::from_str::<Clear>(r#"{"session":"s","attempt":"a","turn":"t"}"#).is_err(),
        "a clear must never name both an attempt and a turn"
    );
}

#[test]
fn held_composer_uses_the_ending_independently_of_delivery() {
    let key = HoldKey {
        session: "s".into(),
        hold: "ended-1".into(),
    };
    round_trip(HostReport::TabHold {
        change: ClearState::Active(ActiveHold::Held { key: key.clone() }),
    });
    round_trip(HostReport::Cleared {
        key: Clear::Hold(key.clone()),
        gate_open: false,
    });
    round_trip(HostReport::Cleared {
        key: Clear::Both(AttemptAndHold {
            session: key.session,
            attempt: "a".into(),
            state: Some(AttemptState::Dirty),
            hold: key.hold,
        }),
        gate_open: true,
    });
    assert!(
        serde_json::from_str::<Clear>(
            r#"{"session":"s","attempt":"a","hold":"ended-1","turn":"working-1"}"#
        )
        .is_err()
    );
    assert_eq!(round_trip(BusyState::Held), r#""held""#);
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"tab_hold","state":"held","key":{"session":"s","attempt":"a"}}"#
        )
        .is_err()
    );
}

#[test]
fn unknown_subagents_are_distinct_from_zero_and_finished() {
    assert_eq!(round_trip(Subagents::Count(0)), "0");
    assert_eq!(round_trip(Subagents::Unknown), r#""unknown""#);
    let turn = "working-1".to_owned();
    round_trip(Lifecycle::TurnEnded {
        turn: turn.clone(),
        outcome: Outcome::Completed,
        subagents: Subagents::Count(2),
        asked: true,
        cause: None,
    });
    for outcome in [SubagentOutcome::Finished, SubagentOutcome::Unknown] {
        let wire = round_trip(Lifecycle::SubagentsEnded {
            turn: turn.clone(),
            outcome,
        });
        assert!(wire.contains(r#""type":"subagents_ended""#));
    }
    for evidence in [
        ExitEvidence::ExitCode(129),
        ExitEvidence::Signal("hangup".into()),
    ] {
        round_trip(Lifecycle::Ended {
            reason: EndReason::Normal,
            stranded: true,
            evidence: Some(evidence),
        });
    }
}

#[test]
fn retired_turn_clear_is_rejected() {
    assert!(
        serde_json::from_str::<Clear>(r#"{"session":"s","turn":"working-1"}"#).is_err(),
        "a working event ID cannot release a hold created by an ending"
    );
}

#[test]
fn retired_stop_result_is_rejected() {
    assert!(
        serde_json::from_str::<StopResult>(r#""requested""#).is_err(),
        "a stop reply must distinguish a confirmed Esc from a lost reply"
    );
}

#[test]
fn stop_results_distinguish_key_evidence_from_turn_outcome() {
    let stop = Stop {
        session: "s".into(),
        turn: "working-1".into(),
    };
    for (result, name) in [
        (StopResult::Sent, "sent"),
        (StopResult::Uncertain, "uncertain"),
        (StopResult::AlreadyOver, "already_over"),
        (StopResult::Lost, "lost"),
        (StopResult::Blocked, "blocked"),
        (StopResult::Unavailable, "unavailable"),
    ] {
        assert_eq!(round_trip(result), format!(r#""{name}""#));
        round_trip(HostReport::StopResult {
            stop: stop.clone(),
            result,
        });
    }
}

#[test]
fn linked_turn_requires_the_delivery_attempt() {
    let key = Unresolved {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
    };
    let wire = round_trip(HostReport::TurnLinked {
        key,
        turn: "working-1".into(),
    });
    assert!(wire.contains(r#""type":"turn_linked""#));
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"turn_linked","key":{"message":"m","session":"s"},"turn":"working-1"}"#
        )
        .is_err()
    );
}

#[test]
fn reconnect_requires_a_complete_list_of_active_holds() {
    for holds in [
        vec![],
        vec![
            ActiveHold::Held {
                key: HoldKey {
                    session: "s".into(),
                    hold: "end".into(),
                },
            },
            ActiveHold::Dirty {
                key: AttemptKey {
                    session: "s".into(),
                    attempt: "a".into(),
                },
            },
        ],
    ] {
        round_trip(HostReport::TabHolds {
            host: "h".into(),
            holds,
        });
    }
    for invalid in [
        r#"{"type":"tab_holds","host":"h"}"#,
        r#"{"type":"tab_holds","holds":[]}"#,
        r#"{"type":"tab_holds","host":"h","holds":[{"state":"freed","key":{"session":"s","hold":"end"}}]}"#,
    ] {
        assert!(
            serde_json::from_str::<HostReport>(invalid).is_err(),
            "{invalid}"
        );
    }
}

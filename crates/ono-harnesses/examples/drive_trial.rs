//! Phase 0 stdio trial. Only the stub owns a receipt and counts pastes.
use ono_harnesses::event::{BusyState, Delivery, DeliveryResult};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: Action },
    Quit,
}

#[derive(Deserialize)]
enum Action {
    #[serde(rename = "Tab::deliver")]
    Deliver,
    #[serde(rename = "Tab::retry")]
    Retry,
    #[serde(rename = "Tab::second")]
    Second,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    IgnoreReceipt,
    PasteTwice,
}

#[derive(Default)]
struct Tab {
    receipt: Option<Delivery>,
    answer: Option<DeliveryResult>,
    pastes: u32,
}

impl Tab {
    fn deliver(&mut self, input: Delivery, fault: Fault) -> DeliveryResult {
        if let Some(receipt) = &self.receipt {
            if fault != Fault::IgnoreReceipt && receipt.attempt == input.attempt {
                if fault == Fault::PasteTwice {
                    self.pastes += 1;
                }
                return DeliveryResult::Delivered;
            }
            return DeliveryResult::Busy {
                state: BusyState::Submitted,
            };
        }
        self.receipt = Some(input);
        self.pastes += 1;
        DeliveryResult::Delivered
    }

    fn step(&mut self, action: Action, fault: Fault) -> &'static str {
        let attempt = match (action, self.receipt.is_some()) {
            (Action::Deliver, false) | (Action::Retry, true) => "a",
            (Action::Second, true) => "b",
            _ => return "refused",
        };
        let delivery = Delivery {
            message: "m".into(),
            session: "s".into(),
            attempt: attempt.into(),
            text: "hello".into(),
            seen: None,
        };
        self.answer = Some(self.deliver(delivery, fault));
        "took"
    }
}

#[derive(Serialize)]
struct State {
    receipt: bool,
    delivered: bool,
    busy: bool,
    pastes: u32,
}

#[derive(Serialize)]
struct Reply {
    outcome: &'static str,
    state: State,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fault = match std::env::args().nth(1).as_deref() {
        None => Fault::None,
        Some("--ignore-receipt") => Fault::IgnoreReceipt,
        Some("--paste-twice") => Fault::PasteTwice,
        Some(arg) => return Err(format!("unknown fault: {arg}").into()),
    };
    let mut tab = Tab::default();
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Reset => {
                tab = Tab::default();
                "took"
            }
            Request::Step { action } => tab.step(action, fault),
            Request::Quit => break,
        };
        let state = State {
            receipt: tab.receipt.is_some(),
            delivered: tab.answer == Some(DeliveryResult::Delivered),
            busy: matches!(tab.answer, Some(DeliveryResult::Busy { .. })),
            pastes: tab.pastes,
        };
        println!("{}", serde_json::to_string(&Reply { outcome, state })?);
    }
    Ok(())
}

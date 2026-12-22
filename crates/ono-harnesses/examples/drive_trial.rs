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

#[derive(Default)]
struct Tab {
    receipt: Option<Delivery>,
    answer: Option<DeliveryResult>,
    pastes: u32,
}

impl Tab {
    fn deliver(&mut self, input: Delivery, ignore_receipt: bool) -> DeliveryResult {
        if let Some(receipt) = &self.receipt {
            if !ignore_receipt && receipt.attempt == input.attempt {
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

    fn step(&mut self, action: Action, ignore_receipt: bool) -> &'static str {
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
        };
        self.answer = Some(self.deliver(delivery, ignore_receipt));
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
    let ignore_receipt = std::env::args().any(|arg| arg == "--ignore-receipt");
    let mut tab = Tab::default();
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Reset => {
                tab = Tab::default();
                "took"
            }
            Request::Step { action } => tab.step(action, ignore_receipt),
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

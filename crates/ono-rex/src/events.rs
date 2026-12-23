use crate::{
    Change, MuxEvent, TabId,
    control::{Reply, Result, invalid},
    driver::Connection,
    wire::{self, field, ids, tab},
};
use serde_json::Value;
use std::io;

type Changes = Vec<(TabId, Change)>;

impl Connection {
    pub fn translate(&mut self, message: Reply) -> Result<MuxEvent> {
        let event = message.payload;
        let p = &event["payload"];
        let changes = match field(&event, "type")? {
            "session_created" => {
                self.visibility(field(&p["session"], "session_id")?, None, "session_created")?
            }
            "session_destroyed" => {
                self.visibility(field(p, "session_id")?, None, "session_destroyed")?
            }
            "session_event" => self.session_event(field(p, "session_id")?, &p["event"])?,
            _ => vec![],
        };
        Ok(MuxEvent {
            seq: message.seq,
            changes,
        })
    }

    fn session_event(&mut self, session: &str, event: &Value) -> Result<Changes> {
        let p = &event["payload"];
        let target = || field(p, "block_id").map(|id| tab(session, id));
        match field(event, "type")? {
            kind @ ("window_closed" | "window_created") => {
                self.visibility(session, Some(field(p, "window_id")?), kind)
            }
            "session_view_changed" => self.visibility(session, None, "session_view_changed"),
            "block_closed" => {
                let id = target()?;
                self.known.remove(&id);
                Ok(vec![(id, Change::BlockClosed)])
            }
            "block_owner_changed" if p["reason"] == "take" => {
                Ok(vec![(target()?, Change::Returned)])
            }
            "block_event" if p["creator_name"] == "com.superlogical.terminal" => {
                terminal(target()?, field(p, "name")?, &p["payload"])
            }
            _ => Ok(vec![]),
        }
    }

    fn visibility(&mut self, session: &str, window: Option<&str>, kind: &str) -> Result<Changes> {
        let close = matches!(kind, "session_destroyed" | "window_closed");
        let mut empty = false;
        let view_only = kind == "session_view_changed";
        let current = if close {
            Default::default()
        } else {
            match self.view(session) {
                Ok((_, locations)) => {
                    empty = window.is_none() && locations.is_empty();
                    locations
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Default::default(),
                Err(e) => return Err(e),
            }
        };
        let mut affected = vec![];
        let mut resolved = false;
        for (id, last_window) in &self.known {
            if ids(id)?.0 != session {
                continue;
            }
            // A seed without a window may belong to any window in this session.
            if let (Some(w), Some(last)) = (window, last_window)
                && w != last
            {
                continue;
            }
            resolved = true;
            if view_only && current.contains_key(id) {
                continue;
            }
            let change = if close || view_only {
                Change::Hidden
            } else {
                Change::Returned
            };
            affected.push((id.clone(), change));
        }
        // Focus also changes the view. Only creation can hide an unresolved
        // return here. A restored split pane has its own owner "take" event.
        // A new session is empty at first. Its first window has its own event.
        if !close && !view_only && !resolved && !empty {
            return Err(invalid(format!("unresolved Rex {kind} for {session}")));
        }
        Ok(affected)
    }
}

fn terminal(id: TabId, name: &str, p: &Value) -> Result<Changes> {
    let change = match name {
        "program_status_changed" => {
            let (record, report) = wire::report(p["record"].clone())?;
            Change::Reported { record, report }
        }
        "program_status_removed" => {
            let removed: Vec<String> = serde_json::from_value(p["ids"].clone())?;
            let child_exited = field(p, "reason")? == "child_exited";
            return Ok(removed
                .into_iter()
                .map(|key| {
                    (
                        id.clone(),
                        Change::Removed {
                            record: wire::record_id(&key),
                            child_exited,
                        },
                    )
                })
                .collect());
        }
        "child_exited" => Change::ChildExited {
            exit_code: serde_json::from_value(p["exit_code"].clone())?,
            error: serde_json::from_value(p["error"].clone())?,
        },
        _ => return Ok(vec![]),
    };
    Ok(vec![(id, change)])
}

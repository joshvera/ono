use crate::{
    Change, MuxEvent, Removal, TabId, WindowChange, WindowLabel,
    control::{Reply, Result, invalid},
    driver::{Connection, Known},
    wire::{self, field, tab},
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
                // Its windows are gone, or tell of their arrival in another session.
                self.labeled.remove(field(p, "session_id")?);
                self.visibility(field(p, "session_id")?, None, "session_destroyed")?
            }
            "session_event" => self.session_event(field(p, "session_id")?, &p["event"])?,
            _ => vec![],
        };
        Ok(MuxEvent {
            seq: message.seq,
            changes,
            windows: std::mem::take(&mut self.windows),
        })
    }

    fn session_event(&mut self, session: &str, event: &Value) -> Result<Changes> {
        let p = &event["payload"];
        let target = || field(p, "block_id").map(|id| tab(session, id));
        match field(event, "type")? {
            kind @ ("window_closed" | "window_created") => {
                self.visibility(session, Some(field(p, "window_id")?), kind)
            }
            "window_label_changed" => {
                self.labeled(session, field(p, "window_id")?, field(p, "label")?)?;
                Ok(vec![])
            }
            "session_view_changed" => {
                if let Some((window, label)) = self.labeled.remove(session) {
                    let revision = p["revision"]
                        .as_u64()
                        .ok_or_else(|| invalid("missing Rex revision"))?;
                    self.windows.push(WindowChange::Labeled(WindowLabel {
                        session: session.into(),
                        label: wire::label(&window, label),
                        window,
                        revision,
                    }));
                }
                self.visibility(session, None, "session_view_changed")
            }
            "block_closed" => {
                let id = target()?;
                // A view may have shown it in its next session already.
                let here = |known: &Known| known.session == session;
                if self.known.get(id.block()).is_some_and(here) {
                    self.known.remove(id.block());
                }
                Ok(vec![(id, Change::BlockClosed)])
            }
            // It is new, or has moved here.
            "block_created" => {
                let id = target()?;
                let known = Known {
                    session: session.into(),
                    window: None,
                    shown: false,
                    new: true,
                };
                self.known.insert(id.block().into(), known);
                Ok(vec![(id, Change::Returned)])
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

    /// The event of a new label has no revision. Rex sends it right after, with the
    /// next change of that session's view.
    fn labeled(&mut self, session: &str, window: &str, label: &str) -> Result<()> {
        let label = (window.to_owned(), label.to_owned());
        let Some((earlier, _)) = self.labeled.insert(session.into(), label) else {
            return Ok(());
        };
        // Two in a row, so it is open which revision is whose. A view has both labels.
        self.labeled.remove(session);
        let locations = match self.view(session) {
            Ok((_, locations)) => locations,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut found: Vec<_> = locations
            .into_values()
            .filter(|at| at.window == earlier || at.window == window)
            .collect();
        found.dedup();
        self.windows
            .extend(found.into_iter().map(WindowChange::Labeled));
        Ok(())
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
        for (block, known) in &mut self.known {
            if known.session != session {
                continue;
            }
            // A seed without a window may belong to any window in this session.
            if let (Some(w), Some(last)) = (window, &known.window)
                && w != last
            {
                continue;
            }
            resolved = true;
            let id = tab(session, block);
            // The view also changes with the focus. A tab goes missing once.
            if view_only && (!known.shown || current.contains_key(&id)) {
                continue;
            }
            let change = if close || view_only {
                known.shown = false;
                Change::Hidden
            } else {
                Change::Returned
            };
            affected.push((id, change));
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
            let reporter = wire::reporter(&p["record"]);
            let (record, report) = wire::report(p["record"].clone())?;
            Change::Reported {
                record,
                report,
                reporter,
            }
        }
        "program_status_removed" => {
            let removed: Vec<String> = serde_json::from_value(p["ids"].clone())?;
            let why = match field(p, "reason")? {
                "child_exited" => Removal::ChildExited,
                "clear" => Removal::Cleared,
                _ => Removal::ByRex,
            };
            return Ok(removed
                .into_iter()
                .map(|key| {
                    (
                        id.clone(),
                        Change::Removed {
                            record: wire::record_id(&key),
                            why,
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

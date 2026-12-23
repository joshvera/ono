use crate::{
    Launch, MuxDriver, MuxEvent, OpenError, OpenedAs, Program, Snapshot, TabId, TabRead,
    TabSnapshot, Tabs,
    control::{Control, Result, invalid},
    wire::{self, Locations, Session, field, ids, tab},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Duration,
};

/// Targets only the supplied Unix socket. Persist TabId verbatim, including
/// the session prefix, so a hidden session can be identified after restart.
/// Start with `events()` and retain its iterator for the lifetime of the
/// connection. Calls without a subscription fail. To reconnect, drop the
/// iterator and build a new driver with updated `with_known_tabs` seeds.
/// Opening tabs does not update the original seeds.
///
/// Moving a window between sessions changes the tab ID. The old ID receives
/// `BlockClosed` even if the program continues in the destination session.
pub struct RexDriver {
    socket: PathBuf,
    seeds: Vec<TabId>,
    active: Mutex<Weak<Mutex<Connection>>>,
}

pub struct RexEvents(Option<Arc<Mutex<Connection>>>);

pub(crate) struct Connection {
    pub control: Control,
    // Keep the last window while hidden. Startup seeds may lack a window.
    pub known: BTreeMap<TabId, Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    m.lock()
        .map_err(|_| io::Error::other("Rex connection lock poisoned"))
}

/// The label of a tab that is only there to use up a key, and of its session.
const PLACEHOLDER: &str = "ono placeholder";

impl From<io::Error> for OpenError<io::Error> {
    /// For whatever comes before the request that opens the tab.
    fn from(error: io::Error) -> Self {
        Self::Refused(error)
    }
}

impl RexDriver {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            seeds: Vec::new(),
            active: Mutex::default(),
        }
    }

    /// Include all potentially live tabs, even when missing from Rex's list.
    pub fn with_known_tabs(mut self, tabs: impl IntoIterator<Item = TabId>) -> Self {
        self.seeds.extend(tabs);
        self
    }

    fn connected<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let active = lock(&self.active)?
            .upgrade()
            .ok_or(io::ErrorKind::NotConnected)?;
        let mut connection = lock(&active)?;
        f(&mut connection)
    }

    fn action(&self, target: &TabId, method: &str, mut args: Value) -> Result<()> {
        let (session, block) = ids(target)?;
        args["session_id"] = json!(session);
        args["block_id"] = json!(block);
        self.connected(|c| c.control.call(method, args).map(|_| ()))
    }

    fn key(&self, target: &TabId, key: &str, mods: &str, code: u32) -> Result<()> {
        self.action(
            target,
            "block.event",
            json!({"event":{"type":"key","payload":{
                "key":key,"mods":mods,"action":"press","unshifted_codepoint":code
            }}}),
        )
    }
}

impl Connection {
    pub fn sessions(&mut self) -> Result<(u64, Vec<Session>)> {
        let reply = self
            .control
            .call("session.attach_all", json!({"event_scope":"all"}))?;
        let sessions = reply
            .payload
            .get("sessions")
            .ok_or_else(|| invalid("missing sessions"))?;
        Ok((
            reply.seq,
            serde_json::from_value::<Option<Vec<Session>>>(sessions.clone())?.unwrap_or_default(),
        ))
    }

    pub fn remember(&mut self, locations: &Locations) {
        self.known.extend(
            locations
                .iter()
                .map(|(id, at)| (id.clone(), Some(at.window.clone()))),
        );
    }

    pub fn view(&mut self, session: &str) -> Result<(u64, Locations)> {
        let reply = self
            .control
            .call("session.attach", json!({"session_id":session}))?;
        let locations = wire::locations(session, reply.payload["view"].clone())?;
        self.remember(&locations);
        Ok((reply.seq, locations))
    }

    /// Every tab of a session with its label. `view` leaves out the detached ones.
    fn blocks(&mut self, session: &str) -> Result<(u64, BTreeMap<TabId, String>)> {
        self.view(session)?;
        let args = json!({"session_id":session});
        let reply = self.control.call("session.list_blocks", args)?;
        let blocks = reply.payload["blocks"].clone();
        let blocks: Option<Vec<wire::Listed>> = serde_json::from_value(blocks)?;
        let blocks = blocks.into_iter().flatten();
        let tabs = blocks.filter(|b| b.creator_name == wire::TERMINAL);
        let labels = tabs.map(|b| (tab(session, &b.block_id), b.label));
        Ok((reply.seq, labels.collect()))
    }

    fn read(&mut self, target: &TabId) -> Result<TabRead> {
        let (session, block) = ids(target)?;
        // A block can disappear between attach and program_status. Only
        // a fresh attach that actually excludes it is an absence witness.
        for _ in 0..2 {
            let (seq, tabs) = match self.blocks(session) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let (seq, list) = self.sessions()?;
                    if list.iter().all(|s| s.session_id != session) {
                        return Ok(TabRead::NotFound { seq });
                    }
                    continue;
                }
                other => other?,
            };
            if !tabs.contains_key(target) {
                return Ok(TabRead::NotFound { seq });
            }
            let response = self.control.call(
                "com.superlogical.terminal.program_status",
                json!({"session_id":session,"block_id":block,"args":{}}),
            );
            match response {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => {
                    let records = other?.payload["records"]
                        .as_array()
                        .ok_or_else(|| invalid("missing status records"))?
                        .iter()
                        .cloned()
                        .map(wire::report)
                        .collect::<Result<_>>()?;
                    return Ok(TabRead::Found { seq, records });
                }
            }
        }
        Err(io::Error::other("Rex tab changed during read"))
    }

    fn snapshot(&mut self) -> Result<Snapshot> {
        let (seq, sessions) = self.sessions()?;
        let mut tabs = BTreeMap::new();
        for session in sessions {
            let id = session.session_id;
            let (_, tabs_here) = self.blocks(&id)?;
            for target in tabs_here.into_keys() {
                let (_, block) = ids(&target)?;
                let args = json!({"session_id":id,"block_id":block,"args":{}});
                let process = "com.superlogical.terminal.process";
                let process = match self.control.call(process, args) {
                    // It has closed since it was listed.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    other => other?,
                };
                let root_pid = serde_json::from_value(process.payload["child"]["pid"].clone())?;
                let exit = serde_json::from_value(process.payload["last_exit"].clone())?;
                if let TabRead::Found { seq, records } = self.read(&target)? {
                    tabs.insert(
                        target,
                        TabSnapshot {
                            group: session.label.clone(),
                            root_pid,
                            exit,
                            seq,
                            records,
                        },
                    );
                }
            }
        }
        Ok(Snapshot { seq, tabs })
    }

    /// Finds or creates the session. An empty one is no tab yet. If the answer to
    /// an earlier creation was lost, there can be two, and either will do.
    fn group(&mut self, group: &str) -> Result<String> {
        let (_, sessions) = self.sessions()?;
        let mut sessions = sessions.into_iter();
        let found = sessions.find(|s| s.session_id == group || s.label == group);
        if let Some(session) = found {
            return Ok(session.session_id);
        }
        let reply = self
            .control
            .call("session.create", json!({"label":group}))?;
        Ok(field(&reply.payload, "session_id")?.into())
    }

    fn reopen(&mut self, key: &str, opened_as: OpenedAs, placeholder: Value) -> Result<String> {
        let session = self.group(PLACEHOLDER)?;
        self.view(&session)?;
        let mut window = json!({"session_id":session,"layout":placeholder,"focus":false});
        let reply = match opened_as {
            OpenedAs::Tab => {
                window["idempotency_key"] = json!(key);
                self.control.call("session.new_window", window)?
            }
            OpenedAs::Split => {
                // It needs a tab to stand beside. This one gets no key.
                let beside = self.control.call("session.new_window", window)?;
                let split = json!({"session_id":session,"anchor_id":beside.payload["block_ids"][0],
                    "direction":"horizontal","side":"after","layout":placeholder,"focus":false,
                    "idempotency_key":key});
                self.control.call("session.new_split", split)?
            }
        };
        let block = reply.payload["block_ids"][0].as_str();
        Ok(block
            .ok_or_else(|| invalid("missing launched block"))?
            .into())
    }

    fn tabs(&mut self) -> Result<Tabs> {
        let (began, sessions) = self.sessions()?;
        let mut tabs = Tabs {
            seq: began,
            labels: BTreeMap::new(),
        };
        for session in sessions {
            let id = session.session_id;
            let (seq, blocks) = match self.blocks(&id) {
                // The whole session has gone. What was moved out of it before shows
                // in the events.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => other?,
            };
            tabs.seq = tabs.seq.max(seq);
            tabs.labels.extend(blocks);
        }
        let appeared = |event: &Value| {
            let kind = match &event["type"] {
                kind if kind == "session_event" => &event["payload"]["event"]["type"],
                kind => kind,
            };
            ["session_created", "window_created", "block_created"]
                .iter()
                .any(|created| kind == created)
        };
        if self.control.since(began).any(appeared) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "a tab appeared while Rex listed them",
            ));
        }
        Ok(tabs)
    }

    /// Sends the one request that opens a tab.
    fn launch(
        &mut self,
        session: &str,
        method: &str,
        args: Value,
        window: impl FnOnce(&Value) -> Option<String>,
    ) -> Result<TabId, OpenError<io::Error>> {
        if self.control.broken {
            return Err(OpenError::Refused(io::ErrorKind::NotConnected.into()));
        }
        let reply = match self.control.call(method, args) {
            Ok(reply) => reply.payload,
            // Rex opens all of a layout or nothing, so its refusal is final.
            Err(e) if !self.control.broken => return Err(OpenError::Refused(e)),
            Err(e) => return Err(OpenError::Unanswered(e)),
        };
        let window = window(&reply);
        self.launched(session, &reply, window)
            .map_err(OpenError::Unanswered)
    }

    fn launched(&mut self, session: &str, result: &Value, window: Option<String>) -> Result<TabId> {
        let block = result["block_ids"][0]
            .as_str()
            .ok_or_else(|| invalid("missing launched block"))?;
        let target = tab(session, block);
        self.known.insert(target.clone(), window);
        Ok(target)
    }
}

impl MuxDriver for RexDriver {
    type Error = io::Error;
    type Events = RexEvents;

    fn events(&self) -> Result<RexEvents> {
        let mut active = lock(&self.active)?;
        if active.upgrade().is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut c = Connection {
            control: Control::connect(&self.socket)?,
            known: BTreeMap::new(),
        };
        for seed in &self.seeds {
            ids(seed)?;
            c.known.insert(seed.clone(), None);
        }
        let (_, sessions) = c.sessions()?;
        for session in sessions {
            c.view(&session.session_id)?;
        }
        let connection = Arc::new(Mutex::new(c));
        *active = Arc::downgrade(&connection);
        Ok(RexEvents(Some(connection)))
    }

    fn program_status_records(&self, target: &TabId) -> Result<TabRead> {
        self.connected(|c| c.read(target))
    }
    fn reconcile(&self) -> Result<Snapshot> {
        self.connected(Connection::snapshot)
    }

    fn open(&self, group: &str, launch: &Launch) -> Result<TabId, OpenError<io::Error>> {
        let layout = wire::layout(launch, None)?;
        self.connected(|c| {
            // Under load Rex sends nothing of a tab's first moments if the session
            // was created together with it.
            // If Rex refuses the window, a new session stays. Another client may
            // already use it, and the next open in this group does.
            let id = c.group(group)?;
            c.view(&id)?;
            let args = json!({"session_id":id,"layout":layout,"idempotency_key":launch.key});
            Ok(c.launch(&id, "session.new_window", args, |reply| {
                reply["window_id"].as_str().map(str::to_owned)
            }))
        })?
    }

    fn split(&self, beside: &TabId, launch: &Launch) -> Result<TabId, OpenError<io::Error>> {
        let (session, block) = ids(beside)?;
        let layout = wire::layout(launch, None)?;
        self.connected(|c| {
            let window = c.known.get(beside).cloned().flatten();
            let args = json!({"session_id":session,"anchor_id":block,
                "direction":"horizontal","side":"after","layout":layout,"focus":true,
                "idempotency_key":launch.key});
            Ok(c.launch(session, "session.new_split", args, |_| window))
        })?
    }

    fn reopen(&self, key: &str, opened_as: OpenedAs, placeholder: &Launch) -> Result<String> {
        let layout = wire::layout(placeholder, Some(PLACEHOLDER))?;
        self.connected(|c| c.reopen(key, opened_as, layout))
    }
    fn instance(&self) -> Result<String> {
        self.connected(|c| {
            let status = c.control.call("server.status", json!({}))?;
            Ok(field(&status.payload, "instance_id")?.into())
        })
    }
    fn tabs(&self) -> Result<Tabs> {
        self.connected(Connection::tabs)
    }
    fn program(&self, target: &TabId) -> Result<Option<Program>> {
        let (session, block) = ids(target)?;
        let args = json!({"session_id":session,"block_id":block,"args":{}});
        self.connected(|c| {
            c.view(session)?;
            let process = c.control.call("com.superlogical.terminal.process", args)?;
            Ok(serde_json::from_value(process.payload["child"].clone())?)
        })
    }

    fn close(&self, t: &TabId) -> Result<()> {
        self.action(t, "block.close", json!({}))
    }
    fn focus(&self, t: &TabId) -> Result<()> {
        self.action(t, "session.focus_block", json!({}))
    }
    fn paste(&self, t: &TabId, text: &str) -> Result<()> {
        self.action(
            t,
            "block.event",
            json!({"event":{"type":"paste","payload":{"text":text}}}),
        )
    }
    fn enter(&self, t: &TabId) -> Result<()> {
        self.key(t, "enter", "", 0)
    }
    fn escape(&self, t: &TabId) -> Result<()> {
        self.key(t, "escape", "", 0)
    }
    fn ctrl_c(&self, t: &TabId) -> Result<()> {
        self.key(t, "key_c", "ctrl", 99)
    }
}

impl Iterator for RexEvents {
    type Item = Result<MuxEvent>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let connection = self.0.as_ref()?;
            let result = lock(connection).and_then(|mut c| {
                if c.control.broken {
                    return Err(io::ErrorKind::NotConnected.into());
                }
                let result = c
                    .control
                    .poll()
                    .and_then(|event| event.map(|e| c.translate(e)).transpose());
                if result.is_err() {
                    c.control.broken = true;
                }
                result
            });
            match result {
                Ok(Some(event)) => return Some(Ok(event)),
                Err(e) => {
                    self.0 = None;
                    return Some(Err(e));
                }
                // Release the connection between bounded reads for concurrent RPCs.
                Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
}

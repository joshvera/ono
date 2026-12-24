use crate::{
    Agent, LabelError, Launch, MuxDriver, MuxEvent, OpenError, OpenedAs, Program, Records,
    Reporters, Snapshot, TabId, TabRead, TabSnapshot, Tabs, WindowChange, WindowLabel,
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
/// A tab can move to another session. Its block stays the same, and `TabId` says
/// where it is now. A read finds it wherever it is.
pub struct RexDriver {
    socket: PathBuf,
    seeds: Vec<TabId>,
    active: Mutex<Weak<Mutex<Connection>>>,
}

pub struct RexEvents(Option<Arc<Mutex<Connection>>>);

pub(crate) struct Connection {
    pub control: Control,
    /// By block.
    pub known: BTreeMap<String, Known>,
    /// Labels whose revision comes with the next change of the view, by session.
    pub labeled: BTreeMap<String, (String, String)>,
    /// What a view has told of windows. The next event brings it along.
    pub windows: Vec<WindowChange>,
}

/// Where a tab was last, kept while it is hidden.
pub(crate) struct Known {
    pub session: String,
    /// Startup seeds may lack a window.
    pub window: Option<String>,
    /// Whether the last view had it. Only a tab that was there can go missing.
    pub shown: bool,
    /// Whether it has only just come into the session, which was told already.
    pub new: bool,
}

fn lock<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    m.lock()
        .map_err(|_| io::Error::other("Rex connection lock poisoned"))
}

/// How often `delete_text` presses each of its two keys: enough for most texts, and all
/// four agents are done with them in well under a second.
const DELETIONS: usize = 64;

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

    pub(crate) fn connected<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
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

    /// One write, whatever its parts are.
    fn input(&self, target: &TabId, parts: Vec<Value>) -> Result<()> {
        self.action(
            target,
            "com.superlogical.terminal.input",
            json!({"args":{"parts":parts}}),
        )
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
        for (tab, at) in locations {
            let known = Known {
                session: tab.session().into(),
                window: Some(at.window.clone()),
                shown: true,
                new: false,
            };
            let old = self.known.insert(tab.block().into(), known);
            // Rex tells of a tab that comes into a session, but not of one that changes
            // its window there, or gets one again. It may have had none all along.
            let has_moved =
                |old: Known| !old.new && (!old.shown || old.window.is_some_and(|w| w != at.window));
            if old.is_some_and(has_moved) {
                self.windows.push(WindowChange::Moved(tab.clone()));
            }
        }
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

    /// Where a tab is now, and the last event before that was known. The events up
    /// to there may still say that it was on its way to another session.
    fn find(&mut self, target: &TabId) -> Result<(u64, Option<TabId>)> {
        // It rarely moves.
        match self.blocks(target.session()) {
            Ok((seq, tabs)) if tabs.contains_key(target) => return Ok((seq, Some(target.clone()))),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let (mut last, sessions) = self.sessions()?;
        for session in sessions {
            let (seq, tabs) = match self.blocks(&session.session_id) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    // Its last tab may just have moved to a session listed before.
                    last = last.max(self.sessions()?.0);
                    continue;
                }
                other => other?,
            };
            last = last.max(seq);
            let mut tabs = tabs.into_keys();
            if let Some(tab) = tabs.find(|tab| tab.block() == target.block()) {
                return Ok((seq, Some(tab)));
            }
        }
        Ok((last, None))
    }

    fn window(&mut self, target: &TabId) -> Result<Option<WindowLabel>> {
        // It can move between being found and the view.
        for _ in 0..2 {
            let Some(tab) = self.find(target)?.1 else {
                return Ok(None);
            };
            match self.view(tab.session()) {
                Ok((_, mut locations)) => return Ok(locations.remove(&tab)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("Rex tab changed during read"))
    }

    fn read(&mut self, target: &TabId) -> Result<TabRead> {
        Ok(self.status(target)?.0)
    }

    /// The process call's answer, for a tab at exactly this place.
    fn process(&mut self, target: &TabId) -> Result<Value> {
        let (session, block) = ids(target)?;
        let args = json!({"session_id":session,"block_id":block,"args":{}});
        let reply = self
            .control
            .call("com.superlogical.terminal.process", args)?;
        Ok(reply.payload)
    }

    /// A read, and who reported what it found.
    fn status(&mut self, target: &TabId) -> Result<(TabRead, Option<Agent>)> {
        ids(target)?;
        // A block can disappear between being found and program_status. Only
        // a fresh search that does not find it is an absence witness.
        for _ in 0..2 {
            let (seq, found) = self.find(target)?;
            let Some(tab) = found else {
                return Ok((TabRead::NotFound { seq }, None));
            };
            let response = self.control.call(
                "com.superlogical.terminal.program_status",
                json!({"session_id":tab.session(),"block_id":tab.block(),"args":{}}),
            );
            match response {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => {
                    let payload = other?.payload;
                    let records = payload["records"]
                        .as_array()
                        .ok_or_else(|| invalid("missing status records"))?;
                    let agent = wire::agent(records);
                    let mut reporters = Reporters::new();
                    let mut reports = Records::new();
                    for record in records {
                        let (id, report) = wire::report(record.clone())?;
                        reporters.insert(id.clone(), wire::reporter(record));
                        reports.insert(id, report);
                    }
                    let read = TabRead::Found {
                        tab,
                        seq,
                        records: reports,
                        reporters,
                    };
                    return Ok((read, agent));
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
                let process = match self.process(&target) {
                    // It has closed since it was listed.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    other => other?,
                };
                let root_pid = serde_json::from_value(process["child"]["pid"].clone())?;
                let exit = serde_json::from_value(process["last_exit"].clone())?;
                let cwd = serde_json::from_value(process["foreground"]["cwd"].clone())?;
                if let (
                    TabRead::Found {
                        tab, seq, records, ..
                    },
                    agent,
                ) = self.status(&target)?
                {
                    tabs.insert(
                        tab,
                        TabSnapshot {
                            group: session.label.clone(),
                            agent,
                            cwd,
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
        let known = Known {
            session: session.into(),
            window,
            shown: true,
            new: false,
        };
        self.known.insert(block.into(), known);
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
            labeled: BTreeMap::new(),
            windows: Vec::new(),
        };
        for seed in &self.seeds {
            ids(seed)?;
            let known = Known {
                session: seed.session().into(),
                window: None,
                shown: false,
                new: false,
            };
            c.known.insert(seed.block().into(), known);
        }
        let (_, sessions) = c.sessions()?;
        for session in sessions {
            c.view(&session.session_id)?;
        }
        // That is where the tabs are, and no news.
        c.windows.clear();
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

    fn open(
        &self,
        group: &str,
        label: Option<&str>,
        launch: &Launch,
    ) -> Result<TabId, OpenError<io::Error>> {
        let layout = wire::layout(launch, None)?;
        self.connected(|c| {
            // Under load Rex sends nothing of a tab's first moments if the session
            // was created together with it.
            // If Rex refuses the window, a new session stays. Another client may
            // already use it, and the next open in this group does.
            let id = c.group(group)?;
            c.view(&id)?;
            let mut args = json!({"session_id":id,"layout":layout,"idempotency_key":launch.key});
            // Rex does not take null for none.
            if let Some(label) = label {
                args["window_label"] = json!(label);
            }
            Ok(c.launch(&id, "session.new_window", args, |reply| {
                reply["window_id"].as_str().map(str::to_owned)
            }))
        })?
    }

    fn split(&self, beside: &TabId, launch: &Launch) -> Result<TabId, OpenError<io::Error>> {
        let (session, block) = ids(beside)?;
        let layout = wire::layout(launch, None)?;
        self.connected(|c| {
            let window = c.known.get(block).and_then(|known| known.window.clone());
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
        self.connected(|c| {
            c.view(target.session())?;
            Ok(serde_json::from_value(c.process(target)?["child"].clone())?)
        })
    }
    fn foreground(&self, target: &TabId) -> Result<Option<u32>> {
        self.connected(|c| {
            let process = c.process(target)?;
            Ok(serde_json::from_value(
                process["foreground"]["pid"].clone(),
            )?)
        })
    }

    fn window(&self, target: &TabId) -> Result<Option<WindowLabel>> {
        self.connected(|c| c.window(target))
    }
    fn label(
        &self,
        session: &str,
        window: &str,
        label: Option<&str>,
    ) -> Result<u64, LabelError<io::Error>> {
        // A blank one brings Rex's own back.
        let args = json!({"session_id":session,"window_id":window,"label":label.unwrap_or("")});
        self.connected(|c| {
            let reply = match c.control.call("session.set_window_label", args) {
                Ok(reply) => reply.payload,
                Err(e) if c.control.broken => return Ok(Err(LabelError::Unanswered(e))),
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                    return Ok(Err(LabelError::BadLabel(e)));
                }
                Err(e) => return Ok(Err(LabelError::Refused(e))),
            };
            let revision = reply["revision"].as_u64();
            Ok(revision
                .ok_or_else(|| LabelError::Unanswered(invalid("missing the label's revision"))))
        })
        .map_err(LabelError::Unanswered)?
    }

    fn close(&self, t: &TabId) -> Result<()> {
        self.action(t, "block.close", json!({}))
    }
    fn focus(&self, t: &TabId) -> Result<()> {
        self.action(t, "session.focus_block", json!({}))
    }
    fn send(&self, t: &TabId, text: &str) -> Result<()> {
        self.input(t, vec![json!({"paste":text}), json!({"key":"enter"})])
    }
    fn screen(&self, t: &TabId) -> Result<String> {
        let (session, block) = ids(t)?;
        let args = json!({"session_id":session,"block_id":block,"args":{
            "format":"vt","extra_style":true,"extra_cursor":true,
            "area":{"from":{"tag":"active","x":0,"y":0}}}});
        self.connected(|c| {
            let reply = c.control.call("com.superlogical.terminal.format", args)?;
            Ok(field(&reply.payload, "content")?.into())
        })
    }
    fn delete_text(&self, t: &TabId) -> Result<()> {
        let times = |key: &str| vec![json!({"key":key}); DELETIONS];
        let mut keys = times("ctrl+k");
        keys.extend(times("ctrl+u"));
        // Leaves a shell mode.
        keys.push(json!({"key":"backspace"}));
        self.input(t, keys)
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

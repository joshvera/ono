//! The messages on the host connection, one JSON object each. The other side of it
//! is `packages/ono-worker/src/protocol.ts`.
use crate::{
    config::{self, Config, DEFAULT_GROUP},
    decision::{Decision, Undecided},
    engine::{self, Action},
    ipc::{OpenTab, Placement},
};
use ono_harnesses::event::{
    Assignment, Clear, Delivery, DeliveryResult, Effort, Event, Harness, HostReport, Settle, Stop,
    Unresolved,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum HostMessage {
    Report(HostReport),
    Own(Own),
}
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Own {
    Event {
        event: Event,
    },
    Reply {
        key: Unresolved,
        result: DeliveryResult,
    },
    Unresolved {
        key: Unresolved,
    },
    /// `ono adopt`. It has no field for a project or a role, since an agent can run it.
    Adopt {
        request: String,
        session: String,
        name: Option<String>,
        emoji: Option<String>,
    },
    /// `ono settle`: what there is to decide about a session.
    AskUnresolved {
        request: String,
        session: String,
    },
    /// The decision, which an administrator has approved.
    Decide {
        request: String,
        decision: Decision,
    },
    /// `ono restart`, which an administrator has approved. Without `apply` it only asks
    /// whether this session can be restarted. With it, the session has ended.
    Restart {
        request: String,
        session: String,
        apply: bool,
    },
}
impl From<HostReport> for HostMessage {
    fn from(report: HostReport) -> Self {
        Self::Report(report)
    }
}
impl From<Own> for HostMessage {
    fn from(own: Own) -> Self {
        Self::Own(own)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum WorkerMessage {
    /// The first message, if this worker knows any of onod's features.
    Hello {
        features: Vec<String>,
        /// The agents of this host that a person started and the worker has.
        #[serde(default)]
        adopted: Vec<engine::Adopted>,
    },
    AdoptResult {
        request: String,
        /// None if the agent is registered.
        error: Option<String>,
    },
    UnresolvedList {
        request: String,
        /// None if this host has no such session.
        prompts: Option<Vec<Undecided>>,
    },
    RestartResult {
        request: String,
        #[serde(flatten)]
        answer: engine::Restarted,
    },
    DecideResult {
        request: String,
        error: Option<String>,
    },
    /// What an agent is called, and how many renames of its tab the worker has taken.
    Name {
        session: String,
        label: Option<String>,
        taken: u32,
    },
    Assign {
        session: String,
        assignment: Assignment,
    },
    Stop {
        stop: Stop,
    },
    Deliver {
        delivery: Delivery,
    },
    AckEvent {
        session: String,
        id: String,
    },
    AckUnresolved {
        key: Unresolved,
    },
    Confirm {
        key: Unresolved,
    },
    Settle {
        settle: Settle,
    },
    Clear {
        clear: Clear,
    },
    HostCommand(HostCommand),
    Refused {
        session: String,
        error: Refusal,
    },
    /// `ono-web` asks them. onod has nowhere to show a question.
    Elicit,
    ElicitClosed,
    /// From a newer worker.
    #[serde(other)]
    Unknown,
}

/// Why the worker did not store an event.
#[derive(Debug, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub(super) enum Refusal {
    SequenceGap {
        expected: u32,
    },
    NotFound,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub(super) struct HostCommand {
    request: String,
    session: String,
    #[serde(flatten)]
    what: What,
}
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum What {
    Open(Box<Open>),
    Other {
        command: Command,
        /// What the tab of an adopted agent was called on onod's list.
        label: Option<String>,
    },
}
#[derive(Debug, Deserialize)]
struct Open {
    command: Opening,
    harness: Harness,
    workspace: String,
    placement: Option<Where>,
    #[serde(rename = "resumedFrom")]
    resumed_from: Option<String>,
    /// An older worker has none.
    label: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "name", content = "args", rename_all = "snake_case")]
enum Opening {
    AgentsCreate {
        prompt: Option<String>,
        model: Option<String>,
        effort: Option<Effort>,
    },
    /// What the ended session was opened with, as far as it is to be passed again.
    AgentsWake {
        model: Option<String>,
        effort: Option<Effort>,
    },
}
#[derive(Debug, Deserialize)]
#[serde(tag = "name", content = "args")]
enum Command {
    #[serde(rename = "agents_delete")]
    Delete { mode: Mode },
    #[serde(rename = "agents_configure")]
    Configure {},
    #[serde(rename = "agents_adopt")]
    Adopt {},
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Archive,
    Erase,
}
#[derive(Debug, Deserialize)]
enum Where {
    #[serde(rename = "group")]
    Group(String),
    #[serde(rename = "splitWith")]
    SplitWith(String),
}

impl HostCommand {
    /// What the engine has to do. Something that cannot be done is a command as well:
    /// only the engine knows if this request was carried out before.
    pub(super) fn into_engine(
        self,
        config: impl FnOnce() -> Result<Config, String>,
    ) -> engine::HostCommand {
        let action = match self.what {
            What::Open(open) => config().and_then(|config| open.tab(&config)).map_or_else(
                |reason| Action::Refuse { reason },
                |tab| Action::Open(Box::new(tab)),
            ),
            What::Other {
                command: Command::Delete { mode },
                ..
            } => Action::Delete {
                erase: mode == Mode::Erase,
            },
            What::Other {
                command: Command::Adopt {},
                label,
            } => Action::Adopt { label },
            What::Other {
                command: Command::Configure {},
                ..
            } => Action::Refuse {
                reason: "onod cannot change the model of an open agent: use the agent's own tab"
                    .into(),
            },
        };
        engine::HostCommand {
            request: self.request,
            session: self.session,
            action,
        }
    }
}

impl Open {
    fn tab(self, config: &Config) -> Result<OpenTab, String> {
        let name = config::name(self.harness);
        let entry = config.harnesses.get(name).ok_or_else(|| {
            format!(
                "ono's hooks for {name} are not installed on this machine: run `ono hooks install`"
            )
        })?;
        let path = config
            .path
            .as_ref()
            .ok_or("this machine has no PATH for agents: run `ono link` again")?;
        let program = config::find_program(name, path.as_ref())
            .ok_or_else(|| format!("{name} is not on the PATH that `ono link` was run with"))?;
        let rest = self.workspace.strip_prefix("file://");
        let cwd = rest
            .and_then(|rest| rest.find('/').map(|at| &rest[at..]))
            .ok_or_else(|| format!("{} is not file://<host>/<path>", self.workspace))?;
        let (prompt, model, effort) = match self.command {
            Opening::AgentsCreate {
                prompt,
                model,
                effort,
            } => (prompt, model, effort),
            Opening::AgentsWake { model, effort } => (None, model, effort),
        };
        Ok(OpenTab {
            harness: self.harness,
            cwd: cwd.into(),
            config_dir: entry.config_dir.clone(),
            placement: match self.placement {
                Some(Where::Group(group)) => Placement::Group(group),
                Some(Where::SplitWith(session)) => Placement::SplitWith(session),
                None => Placement::Group(DEFAULT_GROUP.into()),
            },
            prompt,
            model,
            effort,
            resumed_from: self.resumed_from,
            label: self.label,
            program: Some(program),
            env: BTreeMap::from([("PATH".into(), path.clone())]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HarnessConfig;

    // The worker's messages are written out, since no Rust type of ours makes them.
    // `crates/ono/tests/cloud.rs` checks them against the real worker.
    fn action(message: &str, config: Config) -> Action {
        match serde_json::from_str(message).unwrap() {
            WorkerMessage::HostCommand(command) => command.into_engine(|| Ok(config)).action,
            other => panic!("{other:?}"),
        }
    }

    fn open(command: &str, placement: &str) -> String {
        format!(
            r#"{{"type":"host_command","request":"r","host":"mac","session":"s","harness":"claude",
            "workspace":"file://mac/a b/c","placement":{placement},"resumedFrom":null,"command":{command}}}"#
        )
    }

    fn configured() -> Config {
        // `sh` is a program that is there. Its name does not matter here.
        let dir = std::env::temp_dir().join(format!("onod-wire-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("claude");
        if !program.exists() {
            let _ = std::os::unix::fs::symlink("/bin/sh", &program);
        }
        let entry = HarnessConfig {
            config_dir: "/config".into(),
            hooks: "/config/hooks".into(),
        };
        Config {
            rex: None,
            allow_default_rex: false,
            harnesses: BTreeMap::from([("claude".into(), entry)]),
            path: Some(dir.to_str().unwrap().into()),
            trusted_roots: Vec::new(),
            history: Default::default(),
        }
    }

    #[test]
    fn an_open_goes_where_the_worker_says_with_this_machines_own_settings() {
        let create = r#"{"name":"agents_create","args":{"digest":"d","idempotencyKey":"k",
            "prompt":"hello","model":"m","effort":"xhigh","superviseOn":["failed"]}}"#;
        for (placement, expected) in [
            ("null", Placement::Group("ono".into())),
            (r#"{"group":"Ono"}"#, Placement::Group("Ono".into())),
            (r#"{"splitWith":"t"}"#, Placement::SplitWith("t".into())),
        ] {
            let Action::Open(tab) = action(&open(create, placement), configured()) else {
                panic!("no open for {placement}");
            };
            assert_eq!(tab.placement, expected);
            assert_eq!(tab.cwd, std::path::Path::new("/a b/c"));
            assert_eq!(tab.config_dir, std::path::Path::new("/config"));
            assert_eq!(tab.prompt.as_deref(), Some("hello"));
            assert_eq!(tab.model.as_deref(), Some("m"));
            assert_eq!(tab.effort, Some(Effort::Xhigh));
            assert_eq!(tab.label, None, "an older worker sends none");
        }
        for (label, expected) in [("null", None), (r#""🔥 Fix""#, Some("🔥 Fix"))] {
            let message = open(create, "null").replacen('{', &format!(r#"{{"label":{label},"#), 1);
            let Action::Open(tab) = action(&message, configured()) else {
                panic!("no open for {label}");
            };
            assert_eq!(tab.label.as_deref(), expected);
        }
        for (args, model, effort) in [
            // From a worker that does not know the two yet.
            (r#"{"agentId":"old"}"#, None, None),
            (
                r#"{"agentId":"old","model":null,"effort":null}"#,
                None,
                None,
            ),
            (
                r#"{"agentId":"old","model":"m","effort":"low"}"#,
                Some("m"),
                Some(Effort::Low),
            ),
        ] {
            let wake = format!(r#"{{"name":"agents_wake","args":{args}}}"#);
            let Action::Open(tab) = action(&open(&wake, "null"), configured()) else {
                panic!("no open for a wake");
            };
            assert_eq!(tab.prompt, None);
            assert_eq!((tab.model.as_deref(), tab.effort), (model, effort));
        }
    }

    #[test]
    fn a_level_that_not_every_harness_knows_opens_nothing() {
        for name in ["agents_create", "agents_wake"] {
            let command = format!(r#"{{"name":"{name}","args":{{"effort":"ultra"}}}}"#);
            assert!(serde_json::from_str::<WorkerMessage>(&open(&command, "null")).is_err());
        }
    }

    #[test]
    fn what_this_machine_cannot_do_has_a_reason() {
        let create = open(r#"{"name":"agents_create","args":{}}"#, "null");
        let without_path = Config {
            path: None,
            ..configured()
        };
        let configure = r#"{"type":"host_command","request":"r","host":"mac","session":"s",
            "command":{"name":"agents_configure","args":{"agentId":"s","modelId":"m"}}}"#;
        for (message, config, expected) in [
            (
                &*create,
                Config::default(),
                "hooks for claude are not installed",
            ),
            (&*create, without_path, "`ono link`"),
            (configure, configured(), "cannot change the model"),
        ] {
            let Action::Refuse { reason } = action(message, config) else {
                panic!("not refused: {message}");
            };
            assert!(reason.contains(expected), "{reason}");
        }
    }

    #[test]
    fn a_delete_erases_only_if_asked_to_and_unknown_messages_are_no_error() {
        for (mode, expected) in [("archive", false), ("erase", true)] {
            let message = format!(
                r#"{{"type":"host_command","request":"r","host":"mac","session":"s",
                "command":{{"name":"agents_delete","args":{{"agentId":"s","mode":"{mode}"}}}}}}"#
            );
            let Action::Delete { erase } = action(&message, Config::default()) else {
                panic!("no delete");
            };
            assert_eq!(erase, expected);
        }
        for message in [
            r#"{"type":"later","x":1}"#,
            r#"{"type":"elicit","host":"mac"}"#,
        ] {
            assert!(serde_json::from_str::<WorkerMessage>(message).is_ok());
        }
    }
}

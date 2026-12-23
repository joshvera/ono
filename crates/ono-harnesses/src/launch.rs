//! What the four command lines have in common.
use crate::{Conversation, LaunchRequest, event::Effort, hook::HarnessError};
use ono_rex::Launch;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::Path,
};

pub(crate) struct Command {
    launch: Launch,
}

impl Command {
    pub(crate) fn new(
        program: &OsString,
        request: &LaunchRequest<'_>,
    ) -> Result<Self, HarnessError> {
        // A relative directory would depend on where the tab starts.
        if !request.config_dir.is_absolute() {
            return Err(HarnessError::ConfigDirNotAbsolute(
                request.config_dir.to_owned(),
            ));
        }
        Ok(Self {
            launch: Launch {
                program: program.clone(),
                args: Vec::new(),
                cwd: request.cwd.to_owned(),
                env: BTreeMap::new(),
                env_remove: BTreeSet::new(),
                // onod knows which session it is for.
                key: String::new(),
            },
        })
    }

    pub(crate) fn env(mut self, name: &str, value: &Path) -> Self {
        self.launch.env.insert(name.into(), value.into());
        self
    }

    pub(crate) fn env_remove(mut self, name: &str) -> Self {
        self.launch.env_remove.insert(name.into());
        self
    }

    pub(crate) fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.launch.args.push(arg.into());
        self
    }

    pub(crate) fn option(self, name: &str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.arg(name).arg(value),
            None => self,
        }
    }

    pub(crate) fn effort(self, name: &str, effort: Option<Effort>) -> Self {
        self.option(name, effort.map(Effort::as_str))
    }

    /// The prompt as the last argument. `--` keeps one that starts with a dash,
    /// or that reads like a subcommand, from being parsed.
    pub(crate) fn prompt(self, prompt: Option<&str>) -> Self {
        match prompt.filter(|prompt| !prompt.trim().is_empty()) {
            Some(prompt) => self.arg("--").arg(prompt),
            None => self,
        }
    }

    pub(crate) fn finish(self) -> Launch {
        self.launch
    }
}

/// Codex, agy and Pi choose the ID. Dropping a requested one silently would
/// leave onod waiting for a conversation that never exists.
pub(crate) fn chooses_own_id(request: &LaunchRequest<'_>) -> Result<(), HarnessError> {
    match request.conversation_id {
        Some(_) => Err(HarnessError::ConversationIdNotSupported),
        None => Ok(()),
    }
}

/// An ID goes into the command line, where a leading dash would make it a flag.
pub(crate) fn conversation_arg(id: &str) -> Result<&str, HarnessError> {
    let valid = !id.is_empty()
        && !id.starts_with('-')
        && !id.chars().any(|c| c.is_control() || c.is_whitespace());
    if valid {
        Ok(id)
    } else {
        Err(HarnessError::InvalidConversationId(id.to_owned()))
    }
}

pub(crate) fn resumed(conversation: &Conversation) -> Result<&str, HarnessError> {
    conversation_arg(&conversation.id)
}

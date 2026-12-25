//! What the caller of `heavy run` asks for.

use crate::queue::Need;
use crate::settings::{Settings, bytes};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub const MEMORY: &str = "HEAVY_GB";
pub const CORES: &str = "HEAVY_CPUS";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Request {
    /// As the caller wrote them.
    pub memory: Option<String>,
    pub cores: Option<String>,
    /// A folder of its own, for tests.
    pub state: Option<PathBuf>,
    pub command: Vec<OsString>,
}

impl Request {
    /// The arguments after `run`.
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Request, String> {
        let mut arguments = arguments.into_iter();
        let mut request = Request::default();
        while let Some(argument) = arguments.next() {
            let text = argument.to_str().unwrap_or("");
            let (name, value) = match text.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
                _ => (text, None),
            };
            if !matches!(name, "--memory" | "--cores" | "--state") {
                if name.starts_with('-') && name != "--" {
                    return Err(format!("unknown option {name}"));
                }
                if name != "--" {
                    request.command.push(argument);
                }
                request.command.extend(arguments);
                break;
            }
            let given = || arguments.next().and_then(|value| value.into_string().ok());
            let value = value
                .or_else(given)
                .ok_or(format!("{name} needs a value"))?;
            match name {
                "--memory" => request.memory = Some(value),
                "--cores" => request.cores = Some(value),
                _ => request.state = Some(PathBuf::from(value)),
            }
        }
        if request.command.is_empty() {
            return Err("a command is missing".to_owned());
        }
        Ok(request)
    }

    /// An option counts before a variable, and that before the default. An empty variable says nothing.
    pub fn need(
        &self,
        settings: &Settings,
        variable: impl Fn(&str) -> Option<String>,
    ) -> Result<Need, String> {
        let default = if only_compiles(&self.command) {
            settings.cargo
        } else {
            settings.job
        };
        let given = |option: &Option<String>, name: &str| {
            let set = || variable(name).filter(|value| !value.trim().is_empty());
            option.clone().or_else(set)
        };
        let memory = match given(&self.memory, MEMORY) {
            Some(text) => text
                .trim()
                .parse()
                .ok()
                .and_then(bytes)
                .ok_or(format!("{text} is not an amount of memory in GB"))?,
            None => default.memory,
        };
        let cores = match given(&self.cores, CORES) {
            Some(text) => text
                .trim()
                .parse()
                .ok()
                .filter(|cores| *cores > 0)
                .ok_or(format!("{text} is not a whole number of cores"))?,
            None => default.cores,
        };
        Ok(Need { memory, cores })
    }
}

/// Whether this is `cargo build`, `check`, `clippy` or `test --no-run`, which run nothing that was built.
pub fn only_compiles(command: &[OsString]) -> bool {
    let is_cargo = command
        .first()
        .and_then(|program| Path::new(program).file_name())
        .is_some_and(|name| name == OsStr::new("cargo"));
    if !is_cargo {
        return false;
    }
    let mut words = command
        .iter()
        .skip(1)
        .map(|word| word.to_str().unwrap_or(""));
    while let Some(word) = words.next() {
        match word {
            "--color" | "--config" | "-Z" | "-C" => {
                words.next();
            }
            "build" | "b" | "check" | "c" | "clippy" => return true,
            "test" | "t" => {
                return words
                    .take_while(|word| *word != "--")
                    .any(|word| word == "--no-run");
            }
            _ if word.starts_with(['-', '+']) => {}
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &str) -> Result<Request, String> {
        Request::parse(words.split_whitespace().map(OsString::from))
    }

    fn need(words: &str, variables: &[(&str, &str)]) -> Result<(u64, u32), String> {
        let settings = Settings::of_machine(128 * crate::settings::GIB, 16);
        let variable = |name: &str| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        let need = parse(words)?.need(&settings, variable)?;
        Ok((need.memory / crate::settings::GIB, need.cores))
    }

    #[test]
    fn options_end_where_the_command_begins() {
        let request = parse("--memory 4 --cores=2 make --memory 9 -- -j").unwrap();
        assert_eq!(request.memory.as_deref(), Some("4"));
        assert_eq!(request.cores.as_deref(), Some("2"));
        assert_eq!(request.command, ["make", "--memory", "9", "--", "-j"]);
        assert_eq!(parse("-- --odd").unwrap().command, ["--odd"]);
        for wrong in ["", "--", "--memory", "--memory 4", "-m 4 make"] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn an_option_counts_before_a_variable_and_that_before_the_default() {
        let set = [(MEMORY, "8"), (CORES, "2")];
        assert_eq!(need("make", &[]), Ok((20, 4)));
        assert_eq!(need("make", &set), Ok((8, 2)));
        assert_eq!(need("--memory 3 make", &set), Ok((3, 2)));
        assert_eq!(need("make", &[(MEMORY, " "), (CORES, "")]), Ok((20, 4)));
        for wrong in ["x", "0", "-1", "inf", "NaN"] {
            assert!(need("make", &[(MEMORY, wrong)]).is_err(), "{wrong}");
            assert!(need("make", &[(CORES, wrong)]).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_what_compiles_gets_the_smaller_default() {
        for command in [
            "cargo build",
            "/opt/bin/cargo +nightly --color always check",
            "cargo -q clippy -- -D warnings",
            "cargo test --workspace --no-run",
        ] {
            assert_eq!(need(command, &[]), Ok((12, 4)), "{command}");
        }
        for command in [
            "cargo test",
            "cargo test -- --no-run",
            "cargo run",
            "cargo",
            "make build",
        ] {
            assert_eq!(need(command, &[]), Ok((20, 4)), "{command}");
        }
    }
}

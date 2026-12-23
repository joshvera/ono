//! Just enough argument parsing: words, `--flag` and `--option value`.
use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Path, PathBuf},
};

pub struct Args(VecDeque<OsString>);

impl Args {
    pub fn new(args: impl Iterator<Item = OsString>) -> Self {
        Self(args.collect())
    }

    pub fn next_word(&mut self) -> Option<String> {
        self.0.pop_front()?.into_string().ok()
    }

    /// Prints `usage` if help was asked for before any `--`.
    pub fn help(&self, usage: &str) -> bool {
        let asked = self
            .0
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--help" || arg == "-h");
        if asked {
            println!("{usage}");
        }
        asked
    }

    pub fn flag(&mut self, name: &str) -> bool {
        let found = self.position(name);
        found.inspect(|at| drop(self.0.remove(*at))).is_some()
    }

    pub fn option(&mut self, name: &str) -> Result<Option<String>, String> {
        self.raw(name)?
            .map(|value| {
                value
                    .into_string()
                    .map_err(|_| format!("{name} is not valid UTF-8"))
            })
            .transpose()
    }

    /// Relative paths are relative to where `ono` runs, not onod.
    pub fn path(&mut self, name: &str) -> Result<Option<PathBuf>, String> {
        self.raw(name)?.map(|value| absolute(&value)).transpose()
    }

    /// What is left, which must not look like an option. After `--` anything goes.
    pub fn rest(mut self) -> Result<Vec<String>, String> {
        let mut words = Vec::new();
        while let Some(word) = self.next_text()? {
            if word == "--" {
                while let Some(word) = self.next_text()? {
                    words.push(word);
                }
            } else if word.starts_with('-') && word != "-" {
                return Err(format!("unknown option {word}"));
            } else {
                words.push(word);
            }
        }
        Ok(words)
    }

    pub fn done(self) -> Result<(), String> {
        match self.rest()?.first() {
            Some(word) => Err(format!("unexpected argument {word}")),
            None => Ok(()),
        }
    }

    fn next_text(&mut self) -> Result<Option<String>, String> {
        self.0
            .pop_front()
            .map(|word| {
                word.into_string()
                    .map_err(|_| "an argument is not valid UTF-8".to_owned())
            })
            .transpose()
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.0
            .iter()
            .take_while(|arg| *arg != "--")
            .position(|arg| arg == name)
    }

    fn raw(&mut self, name: &str) -> Result<Option<OsString>, String> {
        let Some(at) = self.position(name) else {
            return Ok(None);
        };
        self.0.remove(at);
        match self.0.remove(at) {
            Some(value) if value != "--" => Ok(Some(value)),
            _ => Err(format!("{name} needs a value")),
        }
    }
}

pub fn absolute(path: impl AsRef<Path>) -> Result<PathBuf, String> {
    let path = path.as_ref();
    std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Args {
        Args::new(words.iter().map(OsString::from))
    }

    #[test]
    fn a_prompt_after_two_dashes_is_never_read_as_an_option() {
        let mut a = args(&["--model", "m", "--", "--model", "--help"]);
        assert!(!a.help("usage"));
        assert_eq!(a.option("--model"), Ok(Some("m".into())));
        assert_eq!(a.option("--model"), Ok(None));
        assert_eq!(a.rest(), Ok(vec!["--model".into(), "--help".into()]));
    }

    #[test]
    fn unknown_options_and_missing_values_are_errors() {
        assert!(args(&["--what"]).rest().is_err());
        assert!(args(&["word"]).done().is_err());
        assert!(args(&["--model"]).option("--model").is_err());
        assert!(args(&["--model", "--", "x"]).option("--model").is_err());
        assert_eq!(args(&["-"]).rest(), Ok(vec!["-".into()]));
    }
}

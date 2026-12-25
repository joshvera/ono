//! Claude Code can move a conversation into a background session, with a new ID, while the
//! process that had it stays in its tab (the left arrow on an empty composer does). Its hooks,
//! its screen and its statuses do not tell. Only its record in `sessions/<pid>.json` does,
//! which is not documented (seen with 2.1.358).

use serde::Deserialize;
use std::{fs, io, path::Path};

/// The background session that has a conversation now.
#[derive(Debug, PartialEq, Eq)]
pub struct Parked {
    /// What `claude stop` and `claude attach` take. None if it is not safe to print.
    pub job: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    pid: u32,
    session_id: String,
    parked_job_id: Option<String>,
}

/// Where `conversation` has moved, if a running process of Claude Code, as configured in
/// `config_dir`, says that it has.
pub fn parked(
    config_dir: &Path,
    conversation: &str,
    is_running: impl Fn(u32) -> bool,
) -> io::Result<Option<Parked>> {
    let entries = match fs::read_dir(config_dir.join("sessions")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        // One that is gone or half written is another process's, or is read the next time.
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
            continue;
        };
        if record.session_id != conversation || !is_running(record.pid) {
            continue;
        }
        if let Some(job) = record.parked_job_id {
            // It is told to a person, to be typed into a shell. Whatever it says, it has moved.
            let is_plain =
                !job.is_empty() && job.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            let job = is_plain.then_some(job);
            return Ok(Some(Parked { job }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_running_process_of_this_conversation_says_that_it_moved() {
        let config = std::env::temp_dir().join(format!("ono-parked-{}", std::process::id()));
        let records = config.join("sessions");
        fs::create_dir_all(&records).unwrap();
        let none = |_: u32| false;
        let all = |_: u32| true;
        assert_eq!(parked(&config.join("no"), "a", all).unwrap(), None);
        fs::write(records.join("1.json"), r#"{"pid":1,"sessionId":"a"}"#).unwrap();
        fs::write(records.join("2.json"), "{").unwrap();
        assert_eq!(parked(&config, "a", all).unwrap(), None);
        let moved = r#"{"pid":3,"sessionId":"a","parkedJobId":"3342c65f"}"#;
        fs::write(records.join("3.json"), moved).unwrap();
        let job = Some("3342c65f".into());
        assert_eq!(parked(&config, "a", all).unwrap(), Some(Parked { job }));
        assert_eq!(parked(&config, "a", none).unwrap(), None);
        assert_eq!(parked(&config, "b", all).unwrap(), None);
        for odd in ["", "a b; rm", "a_b"] {
            let moved = format!(r#"{{"pid":3,"sessionId":"a","parkedJobId":"{odd}"}}"#);
            fs::write(records.join("3.json"), moved).unwrap();
            assert_eq!(
                parked(&config, "a", all).unwrap(),
                Some(Parked { job: None })
            );
        }
        fs::remove_dir_all(config).unwrap();
    }
}

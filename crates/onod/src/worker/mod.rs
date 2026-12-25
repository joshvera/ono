//! onod's connection to `ono-worker`. It dials out, says what the worker may have
//! missed, and carries out what the worker asks for.
//!
//! One thread has the socket and never waits for Rex, so that its pings go out in time.
//! Another one carries out the messages in their order. Commands that open or close a
//! tab can take long, so each session has a thread for them while there are any.
//!
//! Reading transcripts has a connection of its own, see `history`.
mod activity;
mod connection;
pub(crate) mod history;
pub mod link;
mod outgoing;
mod wire;

use crate::daemon::Shared;
use connection::End;
use link::{Approvals, Link};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    os::unix::net::UnixStream,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// A connection that lasted this long was a good one.
const STABLE: Duration = Duration::from_secs(30);
/// How soon onod notices that `ono link` was run.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// How the connection is, for `ono daemon status`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WorkerStatus {
    #[default]
    NotLinked,
    /// The link cannot be used, and only a person can change that.
    Unusable {
        reason: String,
    },
    /// Not connected, but onod keeps trying.
    Offline {
        worker: String,
        reason: String,
    },
    Connected {
        worker: String,
        host: String,
    },
}

/// Doubles the wait after each failure, until a connection has held for a while.
struct Backoff(Duration);
impl Backoff {
    fn new() -> Self {
        Self(FIRST_WAIT)
    }
    fn after(&mut self, lasted: Duration) -> Duration {
        if lasted >= STABLE {
            *self = Self::new();
        }
        let wait = self.0;
        self.0 = (wait * 2).min(LONGEST_WAIT);
        wait
    }
}

/// The link, if a person approved it.
fn usable(state: &Path, approvals: &Approvals) -> Result<Option<Link>, String> {
    let link = Link::load(state).map_err(|e| e.to_string())?;
    match link {
        Some(link) if !approvals.allow(&link) => Err(format!(
            "no administrator has approved the link to {} as {}: run `ono link` again",
            link.worker, link.host
        )),
        link => Ok(link),
    }
}

/// A link that is not to be tried now.
struct Resting {
    link: Link,
    /// None if another connection took its place. Only a new link changes that.
    until: Option<Instant>,
}

/// Runs until the daemon stops. `woken` can be read after every change.
pub(crate) fn run(shared: &Arc<Shared>, state: &Path, approvals: &Approvals, woken: &UnixStream) {
    let mut backoff = Backoff::new();
    let mut resting: Option<Resting> = None;
    while !shared.is_stopping() {
        let status = match usable(state, approvals) {
            Ok(None) => WorkerStatus::NotLinked,
            Err(reason) => WorkerStatus::Unusable { reason },
            Ok(Some(link)) => {
                if resting.take_if(|old| old.link != link).is_some() {
                    backoff = Backoff::new();
                }
                if let Some(old) = &resting {
                    let left = old.until.map_or(LOOK_AGAIN, |until| {
                        until.saturating_duration_since(Instant::now())
                    });
                    if !left.is_zero() {
                        rest(shared, woken, left.min(LOOK_AGAIN));
                        continue;
                    }
                }
                let began = Instant::now();
                let still_linked =
                    || usable(state, approvals).is_ok_and(|l| l.as_ref() == Some(&link));
                let end = match connection::open(&link) {
                    // The handshake can take long enough for a person to change their mind.
                    Ok(_) if !still_linked() => End::Relinked,
                    Ok(socket) => {
                        connection::serve(shared, state, &link, socket, woken, still_linked)
                    }
                    Err(reason) => End::Lost(reason),
                };
                let (status, until) = match end {
                    End::Stopping => return,
                    End::Relinked => continue,
                    End::Replaced => {
                        let reason = format!(
                            "another onod connected to {} as {}: give each machine its own name and token",
                            link.worker, link.host
                        );
                        (WorkerStatus::Unusable { reason }, None)
                    }
                    End::Lost(reason) => {
                        let worker = link.worker.to_string();
                        let wait = backoff.after(began.elapsed());
                        let status = WorkerStatus::Offline { worker, reason };
                        (status, Some(Instant::now() + wait))
                    }
                };
                resting = Some(Resting { link, until });
                if shared.set_worker(status).is_err() {
                    return;
                }
                continue;
            }
        };
        if shared.set_worker(status).is_err() {
            return;
        }
        rest(shared, woken, LOOK_AGAIN);
    }
}

/// Waits without a connection. Reports of single holds are for a live one only.
fn rest(shared: &Shared, woken: &UnixStream, wait: Duration) {
    let until = Instant::now() + wait;
    while !shared.is_stopping() {
        if let Ok(mut engine) = shared.engine() {
            engine.drain_reports();
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || connection::poll(&mut [connection::readable(woken)], left).is_err() {
            return;
        }
        drain(woken);
    }
}

fn drain(mut woken: &UnixStream) {
    let mut bytes = [0; 256];
    loop {
        match woken.read(&mut bytes) {
            Ok(n) if n > 0 => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_a_limit_and_starts_over_after_a_good_connection() {
        let mut backoff = Backoff::new();
        let short = Duration::from_secs(1);
        let waits: Vec<_> = (0..8).map(|_| backoff.after(short).as_millis()).collect();
        assert_eq!(waits, [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000]);
        assert_eq!(backoff.after(STABLE), FIRST_WAIT);
        assert_eq!(backoff.after(short), FIRST_WAIT * 2);
    }
}

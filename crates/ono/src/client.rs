//! A connection to onod.
use crate::config::State;
use onod::ipc::{self, Receiver, Request, Response};
use std::{io, os::unix::net::UnixStream, time::Duration};

/// Each connection answers one request.
pub struct Client {
    stream: UnixStream,
    replies: Receiver<UnixStream>,
}

impl Client {
    pub fn connect(state: &State) -> Result<Self, String> {
        let socket = ipc::socket(&state.0);
        let open = || -> io::Result<Self> {
            let stream = UnixStream::connect(&socket)?;
            // Opening a tab takes the longest, up to a few calls to Rex.
            stream.set_read_timeout(Some(Duration::from_secs(30)))?;
            let replies = Receiver::new(stream.try_clone()?);
            Ok(Self { stream, replies })
        };
        open().map_err(|e| {
            format!(
                "onod does not answer at {}: {e}\nRun `ono doctor` to see what is missing.",
                socket.display()
            )
        })
    }

    pub fn ask(&mut self, request: &Request) -> Result<Response, String> {
        ipc::send(&self.stream, request).map_err(|e| format!("onod: {e}"))?;
        self.next()?.ok_or_else(|| {
            "onod closed the connection. If it is older than this `ono`, run `ono daemon restart`"
                .into()
        })
    }

    /// The next message of a request with more than one answer.
    pub fn next(&mut self) -> Result<Option<Response>, String> {
        match self.replies.receive() {
            Ok(Some(Response::Error { message })) => Err(message),
            Ok(response) => Ok(response),
            Err(e) => Err(format!("onod: {e}")),
        }
    }

    pub fn wait_forever(&self) -> Result<(), String> {
        self.stream
            .set_read_timeout(None)
            .map_err(|e| e.to_string())
    }
}

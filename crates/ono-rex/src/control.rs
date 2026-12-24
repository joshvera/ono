//! One outstanding request. Events can precede an older snapshot reply, so
//! queue them without interpreting the reply's seq as a delivery cursor.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io,
    os::unix::net::UnixStream,
    path::Path,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

pub(crate) type Result<T, E = io::Error> = std::result::Result<T, E>;
pub(crate) fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

#[derive(Deserialize)]
pub(crate) struct Reply {
    pub seq: u64,
    pub payload: Value,
}

#[derive(Deserialize)]
struct Rejection {
    code: String,
    message: String,
}

pub(crate) struct Control {
    ws: WebSocket<UnixStream>,
    pending: VecDeque<Reply>,
    sequence: u64,
    /// How many there have been.
    pub request: u64,
    pub broken: bool,
}

const TIMEOUT: Duration = Duration::from_secs(5);
const PROTOCOL: &str = "rex.control.v1";
/// The first with which Rex keeps to the `area` of a `format` call. Before that it returns
/// the scrollback too, and the cursor's row does not fit the rows.
const REVISION: u32 = 37;

impl Control {
    pub fn connect(path: &Path) -> Result<Self> {
        Self::connect_with(path, REVISION)
    }

    pub fn connect_with(path: &Path, revision: u32) -> Result<Self> {
        let socket = UnixStream::connect(path)?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let mut req = "ws://rex/api/control"
            .into_client_request()
            .map_err(io::Error::other)?;
        req.headers_mut().insert(
            "sec-websocket-protocol",
            tungstenite::http::HeaderValue::from_static(PROTOCOL),
        );
        let (ws, _) =
            tungstenite::client(req, socket).map_err(|e| io::Error::other(e.to_string()))?;
        let mut control = Self {
            ws,
            pending: VecDeque::new(),
            sequence: 0,
            request: 0,
            broken: false,
        };
        control.send(json!({"type":"hello","api_revision":revision,"client":{
            "kind":"cli","name":"ono","platform":std::env::consts::OS,"version":env!("CARGO_PKG_VERSION")
        }}))?;
        let welcome = control.receive()?.ok_or(io::ErrorKind::TimedOut)?;
        if welcome["type"] != "welcome" || welcome["protocol"] != PROTOCOL {
            return Err(invalid("Rex did not welcome control v1"));
        }
        Ok(control)
    }

    fn send(&mut self, msg: Value) -> Result<()> {
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .map_err(io::Error::other)
    }

    fn receive(&mut self) -> Result<Option<Value>> {
        match self.ws.read() {
            Ok(Message::Text(text)) => Ok(Some(serde_json::from_str(&text)?)),
            Ok(Message::Ping(_) | Message::Pong(_)) => {
                self.ws.flush().map_err(io::Error::other)?;
                Ok(None)
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(io::Error::other(e)),
            _ => Err(invalid("closed or unexpected Rex frame")),
        }
    }

    fn event(&mut self, value: Value) -> Result<Reply> {
        if value["type"] != "event" {
            return Err(invalid("unexpected Rex message"));
        }
        let event: Reply = serde_json::from_value(value)?;
        if self.sequence.checked_add(1) != Some(event.seq) {
            return Err(invalid("Rex sequence gap"));
        }
        self.sequence = event.seq;
        Ok(event)
    }

    /// The events after `seq` that nobody has polled yet.
    pub fn since(&self, seq: u64) -> impl Iterator<Item = &Value> {
        let later = self.pending.iter().filter(move |event| event.seq > seq);
        later.map(|event| &event.payload)
    }

    pub fn poll(&mut self) -> Result<Option<Reply>> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(Some(event));
        }
        self.ws
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(20)))?;
        self.receive()?.map(|v| self.event(v)).transpose()
    }

    pub fn call(&mut self, method: &str, payload: Value) -> Result<Reply> {
        if self.broken {
            return Err(io::ErrorKind::NotConnected.into());
        }
        // Any incomplete exchange invalidates the connection. Never resend.
        self.broken = true;
        self.request += 1;
        let id = self.request.to_string();
        self.send(json!({"type":"request","id":id,"method":method,"payload":payload}))?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            self.ws.get_ref().set_read_timeout(Some(remaining))?;
            let Some(value) = self.receive()? else {
                continue;
            };
            if value["type"] == "event" {
                if self.pending.len() >= 8192 {
                    return Err(invalid("Rex event backlog exceeded"));
                }
                let event = self.event(value)?;
                self.pending.push_back(event);
                continue;
            }
            if value["type"] != "response" || value["id"] != id {
                return Err(invalid("unexpected Rex reply"));
            }
            if let Some(error) = value.get("error") {
                let error: Rejection = serde_json::from_value(error.clone())?;
                self.broken = false;
                let kind = match error.code.as_str() {
                    "session_not_found" | "not_found" => io::ErrorKind::NotFound,
                    "bad_request" => io::ErrorKind::InvalidInput,
                    _ => io::ErrorKind::Other,
                };
                return Err(io::Error::new(
                    kind,
                    format!("{method}: {}: {}", error.code, error.message),
                ));
            }
            let reply = serde_json::from_value(value)?;
            self.broken = false;
            return Ok(reply);
        }
    }
}

// Real Rex will not deliberately skip a sequence or lose just one reply.
// Use a local WebSocket peer to inject those transport faults on Linux CI too.
#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::protocol::Role;

    fn pair() -> (Control, WebSocket<UnixStream>) {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_read_timeout(Some(TIMEOUT)).unwrap();
        (
            Control {
                ws: WebSocket::from_raw_socket(client, Role::Client, None),
                pending: VecDeque::new(),
                sequence: 0,
                request: 0,
                broken: false,
            },
            WebSocket::from_raw_socket(server, Role::Server, None),
        )
    }

    #[test]
    fn events_ahead_of_snapshot_stay_queued_and_a_gap_invalidates_reads() {
        let (mut client, mut server) = pair();
        let peer = std::thread::spawn(move || {
            let request: Value =
                serde_json::from_str(server.read().unwrap().to_text().unwrap()).unwrap();
            for value in [
                json!({"type":"event","seq":1,"payload":{"type":"client_left"}}),
                json!({"type":"response","id":request["id"],"seq":0,"payload":{"sessions":[]}}),
                json!({"type":"event","seq":3,"payload":{"type":"client_left"}}),
            ] {
                server.send(Message::text(value.to_string())).unwrap();
            }
            server.read().unwrap();
            // Keep the peer open until join. On macOS, closing it can make
            // set_read_timeout fail before the client reads the queued gap.
            server
        });
        let snapshot = client
            .call("session.attach_all", json!({"event_scope":"all"}))
            .unwrap();
        assert_eq!(snapshot.seq, 0);
        assert_eq!(client.poll().unwrap().unwrap().seq, 1);
        let Err(e) = client.call("session.attach_all", json!({"event_scope":"all"})) else {
            panic!("accepted gap")
        };
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(client.broken);
        peer.join().unwrap();
    }

    #[test]
    fn lost_key_reply_invalidates_connection() {
        let (mut client, mut server) = pair();
        let peer = std::thread::spawn(move || {
            server.read().unwrap();
            server
                .get_ref()
                .shutdown(std::net::Shutdown::Write)
                .unwrap();
            assert!(server.read().is_err());
        });
        assert!(client.call("block.event", json!({})).is_err());
        assert!(
            matches!(client.call("session.attach_all",json!({})),Err(e) if e.kind()==io::ErrorKind::NotConnected)
        );
        drop(client);
        peer.join().unwrap();
    }
}

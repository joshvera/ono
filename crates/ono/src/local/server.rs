//! The local worker from outside: is it there, and whom does it let in?
use super::grants::{Base64Url, Port};
use serde::Deserialize;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

const ANSWER: Duration = Duration::from_secs(5);
/// launchd starts a program at most every 10 s.
const START: Duration = Duration::from_secs(40);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq, Eq)]
pub enum Health {
    /// Nobody listens.
    Down,
    /// Something listens, but does not answer as the worker does.
    Strange,
    /// It cannot use its list of passkeys, so nobody can sign in.
    Misconfigured,
    /// With the passkeys that can sign in on the page that was asked about.
    Ready(Vec<Base64Url>),
}

/// Asks for a sign-in, as the page on `page` does.
pub fn health(port: Port, page: Port) -> Health {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port.number()));
    let Ok(stream) = TcpStream::connect_timeout(&address, ANSWER) else {
        return Health::Down;
    };
    let Ok(answer) = ask(&stream, page) else {
        return Health::Strange;
    };
    let Some((head, body)) = answer.split_once("\r\n\r\n") else {
        return Health::Strange;
    };
    match head.split(' ').nth(1) {
        Some("500") if body.contains("misconfigured") => Health::Misconfigured,
        Some("200") => offered(body).map_or(Health::Strange, Health::Ready),
        _ => Health::Strange,
    }
}

fn ask(mut stream: &TcpStream, page: Port) -> io::Result<String> {
    stream.set_read_timeout(Some(ANSWER))?;
    stream.set_write_timeout(Some(ANSWER))?;
    write!(
        stream,
        "POST /api/signin/options HTTP/1.1\r\nhost: localhost:{page}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    )?;
    let mut answer = String::new();
    stream.take(1 << 20).read_to_string(&mut answer)?;
    Ok(answer)
}

fn offered(body: &str) -> Option<Vec<Base64Url>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Offer {
        allow_credentials: Vec<Credential>,
    }
    #[derive(Deserialize)]
    struct Credential {
        id: Base64Url,
    }
    let offer: Offer = serde_json::from_str(body).ok()?;
    Some(offer.allow_credentials.into_iter().map(|c| c.id).collect())
}

/// Until it offers what it should on this page.
pub fn wait(port: Port, page: Port, wanted: impl Fn(&[Base64Url]) -> bool) -> Result<(), String> {
    let deadline = Instant::now() + START;
    loop {
        let found = health(port, page);
        match &found {
            Health::Ready(ids) if wanted(ids) => return Ok(()),
            Health::Misconfigured => {
                return Err("it cannot use its list of passkeys, so nobody can sign in".into());
            }
            _ if Instant::now() < deadline => thread::sleep(LOOK_AGAIN),
            Health::Down => return Err("it does not answer".into()),
            Health::Strange => return Err("something else answers on its port".into()),
            Health::Ready(_) => return Err("it still uses the old list".into()),
        }
    }
}

/// The worker does not start without both addresses of localhost.
pub fn can_listen(port: Port) -> Result<(), String> {
    for address in [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port.number())),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port.number())),
    ] {
        TcpListener::bind(address).map_err(|e| format!("cannot listen on {address}: {e}"))?;
    }
    Ok(())
}

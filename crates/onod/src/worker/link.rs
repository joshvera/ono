//! Which worker this machine belongs to: what `ono link` stores, and the proof
//! that a person asked for it.
//!
//! The link has the token, so only its owner may read it. The approval has none. It
//! is a file that only an administrator can write, because an agent can run `ono link`
//! too and could attach the machine to someone else's account (RFD 0001, section 6).
//! The hash of the token in it stands for the account, which only the token names.
use crate::{admin::AdminFile, log::replace};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
use tungstenite::http::Uri;

/// The approval shows the token's hash to everyone, so it must not be guessable.
const MIN_TOKEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub worker: WorkerUrl,
    pub host: HostName,
    pub token: Token,
}

/// `https://<host>[:<port>]`. Without TLS the token would travel in the open, so
/// plain `http` is only for a worker on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WorkerUrl {
    secure: bool,
    host: String,
    port: Option<u16>,
}

/// As `ono-worker` takes it, since it goes into addresses such as `<host>:<session>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostName(String);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Token(String);

impl WorkerUrl {
    /// The worker of `ono local`. By number, since any program could answer for a name.
    pub fn of_this_machine(port: u16) -> Self {
        Self {
            secure: false,
            host: "127.0.0.1".into(),
            port: Some(port),
        }
    }
    /// For `TcpStream`, which takes an IPv6 address without its brackets.
    pub(super) fn address(&self) -> (&str, u16) {
        let host = self.host.trim_start_matches('[').trim_end_matches(']');
        let port = if self.secure { 443 } else { 80 };
        (host, self.port.unwrap_or(port))
    }
    pub(super) fn socket(&self, host: &HostName) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        format!("{scheme}://{}/api/hosts/{host}/ws", self.authority())
    }
    pub(super) fn history(&self, host: &HostName) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        format!("{scheme}://{}/api/hosts/{host}/history", self.authority())
    }
    fn authority(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }
}
impl TryFrom<String> for WorkerUrl {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        const EXPECTED: &str =
            "the worker's address must look like https://ono.example.workers.dev";
        let uri: Uri = text.parse().map_err(|_| EXPECTED)?;
        let authority = uri.authority().ok_or(EXPECTED)?;
        if authority.as_str().contains('@') || !matches!(uri.path(), "" | "/") {
            return Err(EXPECTED.into());
        }
        if uri.query().is_some() || authority.host().is_empty() {
            return Err(EXPECTED.into());
        }
        let host = authority.host().to_ascii_lowercase();
        let secure = match uri.scheme_str() {
            Some("https") => true,
            Some("http") if matches!(&*host, "127.0.0.1" | "localhost" | "[::1]") => false,
            Some("http") => return Err("a worker elsewhere needs https".into()),
            _ => return Err(EXPECTED.into()),
        };
        let port = authority.port_u16();
        Ok(Self { secure, host, port })
    }
}
impl fmt::Display for WorkerUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = if self.secure { "https" } else { "http" };
        write!(f, "{scheme}://{}", self.authority())
    }
}
impl From<WorkerUrl> for String {
    fn from(url: WorkerUrl) -> Self {
        url.to_string()
    }
}

/// What `ono-worker` takes as the name of a host, an account or a passkey.
pub fn is_name(text: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.len() <= 64
        && text.chars().all(allowed)
}

impl TryFrom<String> for HostName {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        if !is_name(&text) {
            return Err(r#"a host's name is up to 64 letters, digits, ".", "_" or "-""#.into());
        }
        Ok(Self(text))
    }
}
impl fmt::Display for HostName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<HostName> for String {
    fn from(name: HostName) -> Self {
        name.0
    }
}

impl Token {
    pub(super) fn authorization(&self) -> String {
        format!("Bearer {}", self.0)
    }
    /// A new one, as `ono-worker`'s `token` script makes it, but with 256 bits in hex.
    pub fn random() -> io::Result<Self> {
        let mut bytes = [0_u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self(format!("ono_{hex}")))
    }
    pub fn sha256(&self) -> String {
        let hash = Sha256::digest(self.0.as_bytes());
        hash.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}
impl TryFrom<String> for Token {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        // Never says what it got.
        if text.len() < MIN_TOKEN || !text.chars().all(|c| c.is_ascii_graphic()) {
            return Err(format!(
                "a token is one word of at least {MIN_TOKEN} characters"
            ));
        }
        Ok(Self(text))
    }
}
impl From<Token> for String {
    fn from(token: Token) -> Self {
        token.0
    }
}
impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(…)")
    }
}

impl Link {
    fn file(state: &Path) -> PathBuf {
        state.join("worker.json")
    }

    /// None if this machine is linked to no worker.
    pub fn load(state: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(Self::file(state)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if file.metadata()?.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "others can read worker.json, so its token is no secret: revoke it and link again",
            ));
        }
        // An error of serde_json could quote the token.
        let link = serde_json::from_reader(io::BufReader::new(file));
        link.map(Some)
            .map_err(|_| io::Error::other("worker.json is damaged: link again"))
    }

    pub fn save(&self, state: &Path) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        replace(&File::open(state)?, &Self::file(state), &bytes)
    }

    /// False if there was none.
    pub fn remove(state: &Path) -> io::Result<bool> {
        match fs::remove_file(Self::file(state)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// What an administrator has to have written down for onod to use a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    worker: WorkerUrl,
    host: HostName,
    token_sha256: String,
}
impl From<&Link> for Approval {
    fn from(link: &Link) -> Self {
        Self {
            worker: link.worker.clone(),
            host: link.host.clone(),
            token_sha256: link.token.sha256(),
        }
    }
}

/// Where the approval is.
#[derive(Debug, Clone)]
pub struct Approvals(AdminFile);
impl Approvals {
    pub fn of_this_machine() -> Self {
        Self(AdminFile::of_this_machine(""))
    }

    pub fn at(file: PathBuf, owner: u32) -> Self {
        Self(AdminFile::at(file, owner))
    }

    pub fn file(&self) -> &Path {
        self.0.path()
    }

    pub fn allow(&self, link: &Link) -> bool {
        self.read().is_ok_and(|found| found == Approval::from(link))
    }

    /// The worker that this user's onod may connect to, whatever its state directory.
    pub fn worker(&self) -> Option<WorkerUrl> {
        self.read().ok().map(|found| found.worker)
    }

    fn read(&self) -> io::Result<Approval> {
        self.0.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const TOKEN: &str = "ono_a-token-that-nobody-could-ever-guess";

    fn link(host: &str, token: &str) -> Link {
        Link {
            worker: WorkerUrl::try_from("https://ono.test".to_owned()).unwrap(),
            host: HostName::try_from(host.to_owned()).unwrap(),
            token: Token::try_from(token.to_owned()).unwrap(),
        }
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onod-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn a_token_only_goes_over_tls_or_to_this_machine() {
        let parse = |text: &str| WorkerUrl::try_from(text.to_owned());
        let host = HostName::try_from("mac".to_owned()).unwrap();
        for (given, socket) in [
            ("https://Ono.test/", "wss://ono.test/api/hosts/mac/ws"),
            (
                "https://ono.test:8443",
                "wss://ono.test:8443/api/hosts/mac/ws",
            ),
            ("http://127.0.0.1:87", "ws://127.0.0.1:87/api/hosts/mac/ws"),
            ("http://[::1]:87", "ws://[::1]:87/api/hosts/mac/ws"),
        ] {
            assert_eq!(parse(given).unwrap().socket(&host), socket);
        }
        assert_eq!(parse("http://[::1]:87").unwrap().address(), ("::1", 87));
        assert_eq!(
            parse("https://ono.test").unwrap().address(),
            ("ono.test", 443)
        );
        for refused in [
            "http://ono.test",
            "http://127.0.0.1.ono.test",
            "https://user:secret@ono.test",
            "https://ono.test/path",
            "https://ono.test/?token=x",
            "ws://127.0.0.1",
            "ono.test",
            "",
        ] {
            assert!(parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn the_link_is_for_its_owner_only_and_never_shows_its_token() {
        let state = directory("link");
        assert_eq!(Link::load(&state).unwrap(), None);
        let link = link("mac", TOKEN);
        link.save(&state).unwrap();
        assert_eq!(Link::load(&state).unwrap(), Some(link.clone()));
        let file = state.join("worker.json");
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        assert!(!format!("{link:?}").contains(TOKEN));

        fs::write(&file, format!(r#"{{"token": 1, "{TOKEN}": 2}}"#)).unwrap();
        let error = Link::load(&state).unwrap_err().to_string();
        assert!(
            error.contains("damaged") && !error.contains(TOKEN),
            "{error}"
        );

        link.save(&state).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let error = Link::load(&state).unwrap_err().to_string();
        assert!(error.contains("others can read"), "{error}");

        assert!(Link::remove(&state).unwrap());
        assert!(!Link::remove(&state).unwrap());
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn an_approval_is_for_one_worker_host_and_token_and_only_from_its_owner() {
        let dir = directory("approval");
        let file = dir.join("approval.json");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let approved = link("mac", TOKEN);
        let mine = Approvals::at(file.clone(), me);
        assert!(!mine.allow(&approved));
        let text = serde_json::to_string(&Approval::from(&approved)).unwrap();
        assert!(!text.contains(TOKEN));
        fs::write(&file, text).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(mine.allow(&approved));

        // Another account has another token.
        assert!(!mine.allow(&link("mac", &TOKEN.replace("ono_", "eve_"))));
        assert!(!mine.allow(&link("linux", TOKEN)));
        let mut elsewhere = approved.clone();
        elsewhere.worker = WorkerUrl::try_from("https://eve.test".to_owned()).unwrap();
        assert!(!mine.allow(&elsewhere));

        // What the user's own programs can write proves nothing.
        assert!(!Approvals::at(file.clone(), me + 1).allow(&approved));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(!mine.allow(&approved));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        let alias = dir.join("alias.json");
        std::os::unix::fs::symlink(&file, &alias).unwrap();
        assert!(!Approvals::at(alias, me).allow(&approved));

        // Nor does a file in a place where they could put another one.
        for mode in [0o775, 0o757] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
            assert!(!mine.allow(&approved), "{mode:o}");
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(mine.allow(&approved));
        let elsewhere = dir.with_extension("alias");
        std::os::unix::fs::symlink(&dir, &elsewhere).unwrap();
        assert!(!Approvals::at(elsewhere.join("approval.json"), me).allow(&approved));
        fs::remove_file(elsewhere).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}

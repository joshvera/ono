//! Who may talk to the local worker: its port, the hashes of the tokens, and the passkeys
//! that sign the person in. Nothing in here is secret, but only root may change it.
use onod::worker::link::{HostName, Token, is_name};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The account of everything here. It names the database, so another one would look like
/// lost data.
const ACCOUNT: &str = "local";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    pub port: Port,
    pub host: Host,
    pub agents: Vec<Agents>,
    pub passkeys: Vec<Passkey>,
}

/// onod on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub name: HostName,
    pub token_sha256: String,
}

/// A token for the MCP configuration of agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agents {
    pub name: Name,
    pub token_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    pub name: Name,
    /// Of the page that made it. Through a forward it can be another one than the server's.
    pub port: Port,
    pub alg: Algorithm,
    pub id: Base64Url,
    /// As SubjectPublicKeyInfo.
    pub public_key: Base64Url,
}

/// What a person calls a browser, or the agents with one token. Unique among both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Name(String);

/// Not 80, which a browser leaves out of the origin that it signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Port(u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Algorithm {
    ES256,
    RS256,
}

/// Without padding, and with one spelling for each value, as the worker wants it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Base64Url(String);

impl Grants {
    pub fn has(&self, name: &Name) -> bool {
        self.agents.iter().any(|a| a.name == *name) || self.passkeys.iter().any(|p| p.name == *name)
    }

    /// `ONO_ACCESS` and `ONO_PASSKEYS` of `ono-worker`, see its access.ts and passkeys.ts.
    pub fn environment(&self) -> serde_json::Result<[(&'static str, String); 2]> {
        #[derive(Serialize)]
        struct Access<'a> {
            account: &'a str,
            role: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            host: Option<&'a HostName>,
            sha256: &'a str,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Entry<'a> {
            account: &'a str,
            name: &'a Name,
            origin: String,
            id: &'a Base64Url,
            alg: Algorithm,
            public_key: &'a Base64Url,
        }
        let mut access = vec![Access {
            account: ACCOUNT,
            role: "host",
            host: Some(&self.host.name),
            sha256: &self.host.token_sha256,
        }];
        access.extend(self.agents.iter().map(|agents| Access {
            account: ACCOUNT,
            role: "mcp",
            host: None,
            sha256: &agents.token_sha256,
        }));
        let passkeys: Vec<_> = self
            .passkeys
            .iter()
            .map(|passkey| Entry {
                account: ACCOUNT,
                name: &passkey.name,
                origin: passkey.port.page(),
                id: &passkey.id,
                alg: passkey.alg,
                public_key: &passkey.public_key,
            })
            .collect();
        Ok([
            ("ONO_ACCESS", serde_json::to_string(&access)?),
            ("ONO_PASSKEYS", serde_json::to_string(&passkeys)?),
        ])
    }
}

impl Agents {
    pub fn new(name: Name, token: &Token) -> Self {
        let token_sha256 = token.sha256();
        Self { name, token_sha256 }
    }
}

impl Passkey {
    /// From what ono-web shows: `<port>:<alg>:<id>:<public key>`. One wrong key keeps everyone
    /// out, so a line that was not copied whole must not get into the list.
    pub fn parse(name: Name, line: &str) -> Result<Self, String> {
        const EXPECTED: &str =
            "a passkey looks like 47800:ES256:<id>:<public key>. Copy the whole line from the page";
        let mut parts = line.split(':');
        let mut next = || parts.next().ok_or(EXPECTED);
        let (port, alg, id, public_key) = (next()?, next()?, next()?, next()?);
        if parts.next().is_some() {
            return Err(EXPECTED.into());
        }
        let alg = match alg {
            "ES256" => Algorithm::ES256,
            "RS256" => Algorithm::RS256,
            _ => return Err(EXPECTED.into()),
        };
        let passkey = Self {
            name,
            port: port.parse()?,
            alg,
            id: Base64Url::try_from(id.to_owned()).map_err(|_| EXPECTED)?,
            public_key: Base64Url::try_from(public_key.to_owned()).map_err(|_| EXPECTED)?,
        };
        if !alg.fits(&passkey.public_key) {
            return Err(format!("this is no whole public key. {EXPECTED}"));
        }
        Ok(passkey)
    }
}

impl Algorithm {
    /// Whether it has the length and the algorithm that it should. The worker imports it, which
    /// says more, but only once it is on the list.
    fn fits(self, key: &Base64Url) -> bool {
        /// A sequence of the algorithm (id-ecPublicKey, prime256v1) and 66 bytes: none unused,
        /// and an uncompressed point.
        const P256: [u8; 27] = [
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
        ];
        /// rsaEncryption, after the sequence and its length in two bytes.
        const RSA: [u8; 15] = [
            0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05,
            0x00,
        ];
        let Some(bytes) = decode(&key.0) else {
            return false;
        };
        match self {
            Self::ES256 => bytes.len() == P256.len() + 64 && bytes.starts_with(&P256),
            Self::RS256 => match bytes.as_slice() {
                [0x30, 0x82, high, low, rest @ ..] => {
                    rest.len() == usize::from(u16::from_be_bytes([*high, *low]))
                        && rest.starts_with(&RSA)
                }
                _ => false,
            },
        }
    }
}

impl Port {
    pub const DEFAULT: Self = Self(47800);

    pub fn number(self) -> u16 {
        self.0
    }
    /// The address of a page on it. Passkeys do not work on an IP address.
    pub fn page(self) -> String {
        format!("http://localhost:{self}")
    }
}
impl TryFrom<u16> for Port {
    type Error = String;
    fn try_from(port: u16) -> Result<Self, String> {
        if matches!(port, 0 | 80) {
            return Err("a port is a number up to 65535, but not 80".into());
        }
        Ok(Self(port))
    }
}
impl std::str::FromStr for Port {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        // As a browser writes it, so not +47800 or 047800.
        let port = text.parse().unwrap_or(0_u16);
        Self::try_from(if port.to_string() == text { port } else { 0 })
    }
}
impl From<Port> for u16 {
    fn from(port: Port) -> Self {
        port.0
    }
}
impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl TryFrom<String> for Name {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        if !is_name(&text) {
            return Err(r#"a name is up to 64 letters, digits, ".", "_" or "-""#.into());
        }
        Ok(Self(text))
    }
}
impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.0
    }
}
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Base64Url {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        if decode(&text).is_none() {
            return Err("this is not base64url without padding".into());
        }
        Ok(Self(text))
    }
}
impl From<Base64Url> for String {
    fn from(text: Base64Url) -> Self {
        text.0
    }
}
impl fmt::Display for Base64Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// None also if bits are left over at the end, which would give one value two spellings.
fn decode(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let (mut held, mut bits) = (0_u16, 0);
    for char in text.bytes() {
        let value = match char {
            b'A'..=b'Z' => char - b'A',
            b'a'..=b'z' => char - b'a' + 26,
            b'0'..=b'9' => char - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        held = held << 6 | u16::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            let [_, byte] = (held >> bits).to_be_bytes();
            bytes.push(byte);
            held &= (1 << bits) - 1;
        }
    }
    (held == 0).then_some(bytes)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Recorded {
        alg: Algorithm,
        id: String,
        #[serde(rename = "publicKey")]
        public_key: String,
    }

    pub fn name(text: &str) -> Name {
        Name::try_from(text.to_owned()).unwrap()
    }

    /// As ono-web shows them, with keys that Chrome and Firefox made.
    pub fn lines(port: u16) -> Vec<String> {
        let recorded =
            include_str!("../../../../packages/ono-worker/test/support/browser-assertions.json");
        let recorded: Vec<Recorded> = serde_json::from_str(recorded).unwrap();
        let line = |r: &Recorded| format!("{port}:{:?}:{}:{}", r.alg, r.id, r.public_key);
        recorded.iter().map(line).collect()
    }

    #[test]
    fn a_passkey_is_taken_only_as_a_whole_line_of_the_page() {
        let parse = |line: &str| Passkey::parse(name("laptop"), line);
        let lines = lines(47801);
        assert!(lines.iter().any(|line| line.contains("RS256")));
        for line in &lines {
            let passkey = parse(line).unwrap();
            assert_eq!(passkey.port.page(), "http://localhost:47801");
            assert!(line.contains(&passkey.id.to_string()));
            // However much of the end is missing, or if something was added.
            for length in 0..line.len() {
                assert!(parse(&line[..length]).is_err(), "{length} of {line}");
            }
            for more in ["A", "AAAA", "=", ":", " ", "\n"] {
                assert!(parse(&format!("{line}{more}")).is_err(), "{more:?}");
            }
            let other = if line.contains("ES256") {
                line.replace("ES256", "RS256")
            } else {
                line.replace("RS256", "ES256")
            };
            assert!(parse(&other).is_err());
            for port in ["", "0", "80", "047801", "+47801", "65536", "localhost"] {
                assert!(parse(&line.replace("47801:", &format!("{port}:"))).is_err());
            }
        }
    }

    #[test]
    fn base64url_has_one_spelling_for_each_value() {
        assert_eq!(decode("AAEC_-8"), Some(vec![0, 1, 2, 255, 239]));
        assert_eq!(decode("_w"), Some(vec![255]));
        for wrong in ["", "A", "_x", "AAECA", "a+/b", "_w==", "é"] {
            assert_eq!(decode(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_list_with_anything_unexpected_in_it_is_no_list() {
        let list = |port: u32, name: &str| {
            format!(
                r#"{{"port":{port},"host":{{"name":"mac","token_sha256":""}},"agents":[{{"name":"{name}","token_sha256":""}}],"passkeys":[]}}"#
            )
        };
        assert!(serde_json::from_str::<Grants>(&list(47800, "agents")).is_ok());
        for wrong in [
            list(80, "agents"),
            list(47800, "-x"),
            list(1, "a\",\"b\":\""),
        ] {
            assert!(serde_json::from_str::<Grants>(&wrong).is_err(), "{wrong}");
        }
    }
}

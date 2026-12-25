//! The two tools of ono-worker's public MCP endpoint that are needed here. It answers each POST with one JSON object and
//! keeps no MCP session, so there is nothing to initialize.

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use ureq::tls::TlsConfig;

const CHECK_WITHIN: Duration = Duration::from_secs(10);
const ANSWER_WITHIN: Duration = Duration::from_secs(45);
const LONGEST_ANSWER: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Receipt {
    Delivered,
    /// ono-worker had this request already.
    Duplicate,
    /// It had this request with other words, so the news is known.
    Conflict,
}

/// Never has the token in it, nor anything that ono-worker or a stranger wrote, except for a short code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Trouble {
    Token,
    Unreachable(String),
    Status(u16),
    Malformed,
    Refused(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Token => f.write_str("there is no token under mcp in the token file"),
            Trouble::Unreachable(why) => write!(f, "ono-worker cannot be reached: {why}"),
            Trouble::Status(status) => write!(f, "ono-worker answered {status}"),
            Trouble::Malformed => f.write_str("ono-worker's answer cannot be understood"),
            Trouble::Refused(code) => write!(f, "ono-worker refused: {code}"),
        }
    }
}

pub trait Ono {
    /// The agent that has the role, or None while it is vacant.
    fn orchestrator(&self) -> Result<Option<String>, Trouble>;
    fn prompt(&self, agent: &str, request_id: &str, text: &str) -> Result<Receipt, Trouble>;
}

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    endpoint: String,
    project_id: String,
    token_file: PathBuf,
}

#[derive(Serialize)]
struct Call<'a, A> {
    jsonrpc: &'static str,
    id: u32,
    method: &'static str,
    params: Params<'a, A>,
}
#[derive(Serialize)]
struct Params<'a, A> {
    name: &'a str,
    arguments: A,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GetProject<'a> {
    project_id: &'a str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Prompt<'a> {
    agent_id: &'a str,
    request_id: &'a str,
    text: &'a str,
}

#[derive(Deserialize)]
struct Answer<T> {
    error: Option<IgnoredAny>,
    result: Option<Outcome<T>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outcome<T> {
    structured_content: Content<T>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Content<T> {
    Refused { error: Refusal },
    Good(T),
}
#[derive(Deserialize)]
struct Refusal {
    code: String,
}
#[derive(Deserialize)]
struct ProjectAnswer {
    project: Project,
}
#[derive(Deserialize)]
struct Project {
    orchestrator: Role,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Role {
    Held { id: String },
    Word(Vacant),
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Vacant {
    Vacant,
}
#[derive(Deserialize)]
struct Prompted {
    duplicate: bool,
}
#[derive(Deserialize)]
struct Tokens {
    mcp: String,
}

impl Client {
    #[expect(
        deprecated,
        reason = "onod's TLS is ring's too, and the other provider needs a C compiler"
    )]
    pub fn new(endpoint: String, project_id: String, token_file: PathBuf) -> Client {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            // The token goes nowhere else.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .new_agent();
        Client {
            agent,
            endpoint,
            project_id,
            token_file,
        }
    }

    /// Read for each call, so a new token needs no restart.
    fn token(&self) -> Result<String, Trouble> {
        let source = std::fs::read(&self.token_file).map_err(|_| Trouble::Token)?;
        let tokens: Tokens = serde_json::from_slice(&source).map_err(|_| Trouble::Token)?;
        let is_fine =
            !tokens.mcp.is_empty() && tokens.mcp.bytes().all(|byte| byte.is_ascii_graphic());
        is_fine.then_some(tokens.mcp).ok_or(Trouble::Token)
    }

    fn call<T: DeserializeOwned>(
        &self,
        name: &str,
        arguments: impl Serialize,
        within: Duration,
    ) -> Result<T, Trouble> {
        let call = Call {
            jsonrpc: "2.0",
            id: 1,
            method: "tools/call",
            params: Params { name, arguments },
        };
        let body = serde_json::to_vec(&call).map_err(|_| Trouble::Malformed)?;
        let unreachable = |error: ureq::Error| Trouble::Unreachable(reason(&error).to_owned());
        let request = self
            .agent
            .post(&self.endpoint)
            .config()
            .timeout_global(Some(within))
            .build();
        let mut response = request
            .header("authorization", format!("Bearer {}", self.token()?))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .send(&body)
            .map_err(unreachable)?;
        if response.status() != 200 {
            return Err(Trouble::Status(response.status().as_u16()));
        }
        let answer = response
            .body_mut()
            .with_config()
            .limit(LONGEST_ANSWER)
            .read_to_vec()
            .map_err(unreachable)?;
        let answer: Answer<T> = serde_json::from_slice(&answer).map_err(|_| Trouble::Malformed)?;
        match (answer.error, answer.result) {
            (
                None,
                Some(Outcome {
                    structured_content: Content::Good(good),
                }),
            ) => Ok(good),
            (
                None,
                Some(Outcome {
                    structured_content: Content::Refused { error },
                }),
            ) => Err(Trouble::Refused(code(error.code))),
            _ => Err(Trouble::Malformed),
        }
    }

    fn project(&self, within: Duration) -> Result<Project, Trouble> {
        let arguments = GetProject {
            project_id: &self.project_id,
        };
        self.call::<ProjectAnswer>("projects_get", arguments, within)
            .map(|answer| answer.project)
    }

    /// Whether ono-worker can be used, by one read.
    pub fn check(&self) -> bool {
        self.project(CHECK_WITHIN).is_ok()
    }
}

/// Without the address.
fn reason(error: &ureq::Error) -> &'static str {
    match error {
        ureq::Error::Timeout(_) => "no answer in time",
        ureq::Error::HostNotFound => "its name is not known",
        ureq::Error::ConnectionFailed => "no connection",
        ureq::Error::Io(_) => "the connection broke",
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => "TLS failed",
        ureq::Error::BodyExceedsLimit(_) => "its answer is too long",
        _ => "HTTP failed",
    }
}

fn code(given: String) -> String {
    let is_code = (1..=64).contains(&given.len())
        && given
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    if is_code { given } else { "unknown".to_owned() }
}

impl Ono for Client {
    fn orchestrator(&self) -> Result<Option<String>, Trouble> {
        match self.project(ANSWER_WITHIN)?.orchestrator {
            Role::Held { id } => Ok(Some(id)),
            Role::Word(Vacant::Vacant) => Ok(None),
        }
    }

    fn prompt(&self, agent_id: &str, request_id: &str, text: &str) -> Result<Receipt, Trouble> {
        match self.call::<Prompted>(
            "agents_prompt",
            Prompt {
                agent_id,
                request_id,
                text,
            },
            ANSWER_WITHIN,
        ) {
            Ok(Prompted { duplicate: false }) => Ok(Receipt::Delivered),
            Ok(Prompted { duplicate: true }) => Ok(Receipt::Duplicate),
            Err(Trouble::Refused(code)) if code == "idempotencyConflict" => Ok(Receipt::Conflict),
            Err(trouble) => Err(trouble),
        }
    }
}

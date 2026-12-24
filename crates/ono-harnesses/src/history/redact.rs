//! Takes secrets out of a text before it leaves the machine. The shapes are those of
//! `recall`'s redactor, which has gitleaks' rules: tokens that give themselves away, and
//! values that a name such as `api_key` stands before. It is a net and no proof.

/// Letters and digits, and these as well.
struct Token {
    rule: &'static str,
    starts: &'static [&'static str],
    also: &'static str,
    least: usize,
    /// The start is short enough to come up inside a word.
    alone: bool,
    /// Names in code have the same shape. A token also has a digit or a capital.
    mixed: bool,
}

const fn token(
    rule: &'static str,
    starts: &'static [&'static str],
    also: &'static str,
    least: usize,
) -> Token {
    Token {
        rule,
        starts,
        also,
        least,
        alone: false,
        mixed: false,
    }
}
const fn alone(token: Token) -> Token {
    Token {
        alone: true,
        ..token
    }
}

const fn mixed(token: Token) -> Token {
    Token {
        mixed: true,
        ..token
    }
}

const TOKENS: &[Token] = &[
    // Our own, for agents, viewers and hosts.
    mixed(token("ono-token", &["ono_"], "_-", 32)),
    token(
        "github-token",
        &["ghp_", "gho_", "ghs_", "ghu_", "ghr_"],
        "",
        16,
    ),
    token("github-token", &["github_pat_"], "_", 16),
    token(
        "gitlab-token",
        &["glpat-", "gldt-", "glrt-", "glcbt-", "glptt-"],
        "_-",
        16,
    ),
    token("anthropic-key", &["sk-ant-"], "_-", 10),
    token(
        "openai-key",
        &["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-or-v1-"],
        "_-",
        16,
    ),
    alone(token("secret-key", &["sk-"], "", 32)),
    token("linear-token", &["lin_api_", "lin_oauth_"], "", 16),
    token("aws-key-id", &["AKIA", "ASIA", "ABIA", "ACCA"], "", 16),
    token(
        "slack-token",
        &[
            "xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-", "xoxe-", "xoxe.", "xapp-",
        ],
        "-.",
        10,
    ),
    token("slack-webhook", &["hooks.slack.com/services/"], "/", 20),
    alone(token("google-key", &["AIza"], "_-", 30)),
    alone(token("google-token", &["ya29."], "_-", 20)),
    token("npm-token", &["npm_"], "", 30),
    token("pypi-token", &["pypi-AgE"], "_-", 40),
    alone(token("hugging-face-token", &["hf_", "api_org_"], "", 30)),
    token(
        "stripe-key",
        &[
            "sk_live_", "sk_test_", "rk_live_", "rk_test_", "sk_prod_", "whsec_",
        ],
        "+/=",
        10,
    ),
    alone(token("sendgrid-key", &["SG."], "_-.", 40)),
    token(
        "digitalocean-token",
        &["dop_v1_", "doo_v1_", "dor_v1_"],
        "",
        32,
    ),
    token(
        "shopify-token",
        &["shpat_", "shpca_", "shppa_", "shpss_"],
        "",
        32,
    ),
    token("docker-token", &["dckr_pat_", "dckr_oat_"], "_-", 20),
    token("vault-token", &["hvs.", "hvb."], "_-", 20),
    token("tailscale-key", &["tskey-"], "-", 16),
    token("neon-key", &["napi_"], "", 30),
    token("planetscale-token", &["pscale_"], "_-.=", 30),
    token("databricks-token", &["dapi"], "-", 32),
    token("supabase-token", &["sbp_", "sb_secret_"], "_-", 20),
    alone(token("groq-key", &["gsk_"], "", 40)),
    alone(token("replicate-token", &["r8_"], "", 30)),
    token("figma-token", &["figd_"], "_-", 30),
    token("grafana-token", &["glc_", "glsa_"], "_+/=", 30),
    token("1password-token", &["ops_eyJ"], "+/=", 100),
    token("age-key", &["AGE-SECRET-KEY-1"], "", 50),
];

/// A value after one of these is a secret if it looks at all random.
const SURE_NAMES: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "private_key",
    "privatekey",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "accesskey",
    "access_token",
    "accesstoken",
    "auth_token",
    "authtoken",
];
/// After these it has to look like nothing else.
const VAGUE_NAMES: &[&str] = &["token", "credential", "creds", "auth", "key", "passphrase"];

#[derive(Debug, Clone, Copy)]
struct Span {
    from: usize,
    to: usize,
    rule: &'static str,
    /// Only its surroundings gave it away, so it has to be looked for elsewhere too.
    named: bool,
}

/// How many secrets are also taken out where nothing else marks them.
const MOST_ECHOES: usize = 256;

pub(super) fn redact(text: &str) -> String {
    let mut spans = vec![];
    private_keys(text, &mut spans);
    tokens(text, &mut spans);
    json_web_tokens(text, &mut spans);
    url_passwords(text, &mut spans);
    authorizations(text, &mut spans);
    named_values(text, &mut spans);
    let named: Vec<_> = spans.iter().filter(|s| s.named).copied().collect();
    for span in named.into_iter().take(MOST_ECHOES) {
        let secret = &text[span.from..span.to];
        spans.extend(text.match_indices(secret).map(|(from, _)| Span {
            from,
            to: from + secret.len(),
            ..span
        }));
    }
    spans.sort_by_key(|span| (span.from, std::cmp::Reverse(span.to)));

    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for span in spans {
        if span.from >= done {
            out.push_str(&text[done..span.from]);
            out.push_str("[REDACTED:");
            out.push_str(span.rule);
            out.push(']');
        }
        done = done.max(span.to);
    }
    out.push_str(&text[done..]);
    out
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
/// Where the run of these bytes ends. They are all ASCII, so it is between characters.
fn run(text: &str, from: usize, is_part: impl Fn(u8) -> bool) -> usize {
    let rest = &text.as_bytes()[from..];
    from + rest.iter().position(|b| !is_part(*b)).unwrap_or(rest.len())
}
fn begins_word(text: &str, at: usize) -> bool {
    at == 0 || !is_word(text.as_bytes()[at - 1])
}

fn tokens(text: &str, spans: &mut Vec<Span>) {
    for token in TOKENS {
        for start in token.starts {
            for (from, _) in text.match_indices(start) {
                if token.alone && !begins_word(text, from) {
                    continue;
                }
                let begin = from + start.len();
                let also = token.also.as_bytes();
                let to = run(text, begin, |b| {
                    b.is_ascii_alphanumeric() || also.contains(&b)
                });
                let is_mixed = || {
                    let mut bytes = text[begin..to].bytes();
                    bytes.any(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
                };
                if to - begin >= token.least && (!token.mixed || is_mixed()) {
                    spans.push(Span {
                        from,
                        to,
                        rule: token.rule,
                        named: false,
                    });
                }
            }
        }
    }
}

fn private_keys(text: &str, spans: &mut Vec<Span>) {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    for (from, _) in text.match_indices(BEGIN) {
        let label = from + BEGIN.len();
        let to = run(text, label, |b| {
            b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' '
        });
        if !text[label..to].contains("PRIVATE KEY") {
            continue;
        }
        // A key that was cut off is still one.
        let close = text[to..].find(END).map(|at| to + at + END.len());
        let to = close.map_or(text.len(), |at| {
            text[at..]
                .find("-----")
                .map_or(text.len(), |end| at + end + 5)
        });
        spans.push(Span {
            from,
            to,
            rule: "private-key",
            named: false,
        });
    }
}

fn json_web_tokens(text: &str, spans: &mut Vec<Span>) {
    let part = |from| run(text, from, |b| is_word(b) || b == b'-');
    for (from, _) in text.match_indices("eyJ") {
        let header = part(from);
        if header - from < 12 || !text[header..].starts_with('.') {
            continue;
        }
        let claims = part(header + 1);
        if claims - header <= 10 {
            continue;
        }
        let to = run(text, claims, |b| is_word(b) || b == b'-' || b == b'.');
        spans.push(Span {
            from,
            to,
            rule: "jwt",
            named: false,
        });
    }
}

/// `scheme://user:password@host`
fn url_passwords(text: &str, spans: &mut Vec<Span>) {
    for (at, _) in text.match_indices("://") {
        let begin = at + 3;
        let end = run(text, begin, |b| {
            !b.is_ascii_whitespace() && !matches!(b, b'/' | b'"' | b'\'' | b'`' | b'<' | b'>')
        });
        let Some((login, _)) = text[begin..end].rsplit_once('@') else {
            continue;
        };
        let Some((user, password)) = login.split_once(':') else {
            continue;
        };
        if password.is_empty() || is_placeholder(password) {
            continue;
        }
        let from = begin + user.len() + 1;
        spans.push(Span {
            from,
            to: from + password.len(),
            rule: "url-password",
            named: password.len() >= 8,
        });
    }
}

fn authorizations(text: &str, spans: &mut Vec<Span>) {
    let lower = text.to_ascii_lowercase();
    for scheme in ["bearer ", "basic "] {
        for (at, _) in lower.match_indices(scheme) {
            if !begins_word(text, at) {
                continue;
            }
            let from = at + scheme.len();
            let to = run(text, from, |b| is_word(b) || b"-.~+/=".contains(&b));
            if to - from >= 16 && is_random(&text[from..to], 3.0) {
                spans.push(Span {
                    from,
                    to,
                    rule: "authorization",
                    named: true,
                });
            }
        }
    }
}

/// `api_key = "…"`, `"clientSecret": "…"`, `PASSWORD=…` and the like.
fn named_values(text: &str, spans: &mut Vec<Span>) {
    let lower = text.to_ascii_lowercase();
    let mut look = |names: &[&str], least: usize, entropy: f64| {
        for name in names {
            for (at, _) in lower.match_indices(name) {
                let Some((from, to)) = value_after(text, at + name.len()) else {
                    continue;
                };
                let value = &text[from..to];
                if value.len() >= least && !is_placeholder(value) && is_random(value, entropy) {
                    spans.push(Span {
                        from,
                        to,
                        rule: "named-secret",
                        named: true,
                    });
                }
            }
        }
    };
    look(SURE_NAMES, 8, 2.5);
    look(VAGUE_NAMES, 16, 3.5);
}

/// The value that is assigned to a name whose last known part ends here.
fn value_after(text: &str, name: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let is_quote = |b: u8| matches!(b, b'"' | b'\'' | b'`' | b'\\');
    let name = run(text, name, |b| is_word(b) || b == b'-' || b == b'.');
    let sign = run(text, name, |b| {
        is_quote(b) || matches!(b, b' ' | b'\t' | b']')
    });
    let value = run(text, sign, |b| matches!(b, b'=' | b':' | b'>'));
    if value == sign || value - sign > 3 || sign - name > 5 {
        return None;
    }
    let from = run(text, value, |b| is_quote(b) || matches!(b, b' ' | b'\t'));
    let is_quoted = from > value && is_quote(bytes[from - 1]);
    let to = run(text, from, |b| {
        b.is_ascii_graphic()
            && !is_quote(b)
            && (is_quoted || !matches!(b, b',' | b';' | b')' | b'}' | b']' | b'<' | b'>' | b'&'))
    });
    Some((from, to))
}

/// It says where the secret is, and is not the secret.
fn is_placeholder(value: &str) -> bool {
    value.starts_with(['$', '{', '<', '%', '[', '('])
        || value.contains(['(', '{', '['])
        || value
            .bytes()
            .all(|b| matches!(b, b'*' | b'x' | b'X' | b'.'))
}

fn is_random(value: &str, least: f64) -> bool {
    value.bytes().any(|b| b.is_ascii_digit()) && entropy(value) >= least
}

/// Shannon's, in bits for each byte.
fn entropy(value: &str) -> f64 {
    let mut counts = [0_u32; 256];
    for byte in value.bytes() {
        counts[usize::from(byte)] += 1;
    }
    let length = value.len() as f64;
    let parts = counts.iter().filter(|count| **count > 0);
    parts
        .map(|count| f64::from(*count) / length)
        .map(|share| -share * share.log2())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks random and is always the same. No secret stands in this file as a whole, or
    /// a scan of the repository would find it.
    fn randomish(seed: u32, length: usize) -> String {
        const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
            char::from(LETTERS[(x >> 16) as usize % LETTERS.len()])
        };
        (0..length).map(|_| next()).collect()
    }

    #[track_caller]
    fn hides(before: &str, secret: &str, after: &str) {
        let out = redact(&format!("{before}{secret}{after}"));
        assert!(!out.contains(secret), "{before}…{after} shows the secret");
        assert!(out.contains("[REDACTED:"), "{out}");
        assert!(out.ends_with(after), "{out}");
    }

    #[test]
    fn a_token_that_gives_itself_away_is_taken_out_wherever_it_stands() {
        for token in TOKENS {
            for start in token.starts {
                let secret = format!("{start}{}", randomish(7, token.least.max(36)));
                hides("before ", &secret, " after");
                hides("é", &secret, "é");
                hides("", &secret, "");
            }
        }
        let jwt = format!(
            "eyJ{}.eyJ{}.{}",
            randomish(1, 20),
            randomish(2, 40),
            randomish(3, 43)
        );
        hides("token ", &jwt, " after");
    }

    #[test]
    fn a_token_of_ono_is_taken_out_and_a_name_that_begins_like_one_is_not() {
        // As `onod`'s `Token::random` makes it, and `ono-worker`'s `token` script.
        let bytes = randomish(9, 32).into_bytes();
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let base64url = format!(
            "{}-{}_{}",
            randomish(1, 20),
            randomish(2, 10),
            randomish(3, 11)
        );
        assert_eq!((hex.len(), base64url.len()), (64, 43));
        for secret in [format!("ono_{hex}"), format!("ono_{base64url}")] {
            hides("", &secret, "");
            // What `ono local token` says.
            hides(
                "with this token. It is not shown again:\n\n  ",
                &secret,
                "\n",
            );
            // A line break in quoted JSON is a letter before it.
            hides("{\"text\":\"\\n", &secret, "\\n\"}");
        }
        let name = "ono_adopt_of_an_adopted_agent_waits_for_the_worker_only";
        assert_eq!(redact(name), name);
    }

    #[test]
    fn a_private_key_is_taken_out_also_if_its_end_is_missing() {
        let label = ["RSA", "PRIVATE", "KEY"].join(" ");
        let body = [randomish(1, 64), randomish(2, 64)].join("\n");
        let key = format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----");
        assert_eq!(
            redact(&format!("a\n{key}\nb")),
            "a\n[REDACTED:private-key]\nb"
        );
        assert_eq!(redact(&key[..key.len() - 40]), "[REDACTED:private-key]");
        let public = key.replace("PRIVATE", "PUBLIC");
        assert_eq!(redact(&public), public);
    }

    #[test]
    fn a_value_is_taken_out_because_of_its_name_and_then_everywhere() {
        let secret = randomish(5, 32);
        hides("API_KEY=", &secret, "\nnext");
        hides("{\"clientSecret\": \"", &secret, "\"}");
        hides("{\\\"access_token\\\":\\\"", &secret, "\\\"}");
        hides("password: '", &secret, "'");
        hides("token => ", &secret, "");
        hides("curl -H 'Authorization: Bearer ", &secret, "'");
        hides("postgres://me:", &secret, "@db.test/x");
        let twice = format!("SECRET={secret}\nand then {secret} again");
        assert!(!redact(&twice).contains(&secret));
    }

    #[test]
    fn ordinary_text_stays_as_it_is() {
        for text in [
            "The key idea: a token is only read once.",
            "password = os.environ[\"DB_PASSWORD_2\"]",
            "let token = self.next_token();",
            "API_KEY=${API_KEY_2}",
            "See https://example.test/a:b@c and git@github.com:ono/x1.git",
            "a commit 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
            "task-based risk-free sk-short AKIA",
            "ключ: значение, 鍵: 値",
            "",
        ] {
            assert_eq!(redact(text), text);
        }
    }
}

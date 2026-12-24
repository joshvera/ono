//! The two lines around each text that onod types. The hook of the prompt shows them, so
//! that onod knows which attempts the agent has.
//!
//! The model reads them too, so they are short: `[ono 7f3a9c12b4e0]`, with a hash of the ids.
//! Nothing has to find the ids from it, since onod only looks for attempts that it has on
//! record. An older onod wrote the ids themselves, `[ono ["message","attempt"]]`. Those lines
//! count as well: they can be in a tab that outlived that onod, and are in old transcripts.
use ono_harnesses::{event::Unresolved, history::Markers};
use sha2::{Digest, Sha256};

const OPENS: &str = "[ono ";
const CLOSES: &str = "[/ono ";
/// 48 bits. They only have to tell apart the attempts that are on record.
const TAG_BYTES: usize = 6;
const TAG: usize = 2 * TAG_BYTES;

/// As JSON, no two pairs of ids look the same.
fn ids(key: &Unresolved) -> String {
    serde_json::json!([key.message, key.attempt]).to_string()
}
fn tag(key: &Unresolved) -> String {
    let hash = Sha256::digest(ids(key).as_bytes());
    let start = hash.iter().take(TAG_BYTES);
    start.map(|byte| format!("{byte:02x}")).collect()
}
fn around(name: &str) -> Markers {
    Markers {
        opening: format!("{OPENS}{name}]"),
        closing: format!("{CLOSES}{name}]"),
    }
}
/// What onod types around this attempt's text.
pub(super) fn markers(key: &Unresolved) -> Markers {
    around(&tag(key))
}
/// What can be around it in a transcript, which may be older than the short form.
pub(super) fn ever_typed(key: &Unresolved) -> Vec<Markers> {
    vec![markers(key), around(&ids(key))]
}

/// How a marker names its attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Name {
    Tag(String),
    Ids { message: String, attempt: String },
}
impl Name {
    /// `text` is what follows the start of a marker.
    fn read(text: &str) -> Option<Self> {
        let is_hex = |tag: &&str| tag.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if let Some(tag) = text.get(..TAG).filter(is_hex) {
            return text[TAG..].starts_with(']').then(|| Self::Tag(tag.into()));
        }
        let mut ids = serde_json::Deserializer::from_str(text).into_iter::<(String, String)>();
        let (message, attempt) = ids.next()?.ok()?;
        let is_whole = text[ids.byte_offset()..].starts_with(']');
        is_whole.then_some(Self::Ids { message, attempt })
    }
}

/// A marker in a prompt, and where it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    pub at: usize,
    name: Name,
}
impl Marker {
    pub(super) fn names(&self, key: &Unresolved) -> bool {
        match &self.name {
            Name::Tag(found) => *found == tag(key),
            Name::Ids { message, attempt } => *message == key.message && *attempt == key.attempt,
        }
    }
    /// For the log, if the attempt is not on record. It comes from a prompt, so it could
    /// be anything.
    pub(super) fn unknown_attempt(&self) -> String {
        match &self.name {
            Name::Tag(tag) => format!("tagged {tag}"),
            Name::Ids { attempt, .. } => attempt.clone(),
        }
    }
}

fn find<'a>(prompt: &'a str, start: &'a str) -> impl Iterator<Item = Marker> + 'a {
    prompt.match_indices(start).filter_map(move |(at, _)| {
        let name = Name::read(&prompt[at + start.len()..])?;
        Some(Marker { at, name })
    })
}
pub(super) fn openings(prompt: &str) -> impl Iterator<Item = Marker> + '_ {
    find(prompt, OPENS)
}
/// Whether an opening marker has its closing one behind it. Alone it is a quote.
pub(super) fn is_closed(prompt: &str, opening: &Marker) -> bool {
    find(prompt, CLOSES).any(|closing| closing.at > opening.at && closing.name == opening.name)
}
pub(super) fn starts_with_one(prompt: &str) -> bool {
    prompt.starts_with(OPENS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(attempt: &str) -> Unresolved {
        Unresolved {
            message: "a \"message\"]".into(),
            session: "s".into(),
            attempt: attempt.into(),
        }
    }
    /// The short form and the old one.
    fn forms() -> [fn(&str) -> Markers; 2] {
        [|k| markers(&key(k)), |k| around(&ids(&key(k)))]
    }
    fn text(Markers { opening, closing }: &Markers) -> String {
        format!("{opening}\nhello\n{closing}")
    }
    /// Which of the attempts "a" and "b" have their whole text in the prompt, in its order.
    fn whole(prompt: &str) -> Vec<&'static str> {
        let whole = openings(prompt).filter(|marker| is_closed(prompt, marker));
        let known = |marker: Marker| ["a", "b"].into_iter().find(|k| marker.names(&key(k)));
        whole.filter_map(known).collect()
    }

    #[test]
    fn the_typed_form_is_short_and_the_same_for_every_onod() {
        let key = Unresolved {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
        };
        let Markers { opening, closing } = markers(&key);
        assert_eq!(opening, "[ono 5db0040dce52]");
        assert_eq!(closing, "[/ono 5db0040dce52]");
        let other = |message: &str, attempt: &str| Unresolved {
            message: message.into(),
            attempt: attempt.into(),
            ..key.clone()
        };
        // The same letters, divided differently.
        assert_ne!(tag(&other("ma", "b")), tag(&other("m", "ab")));
        assert_ne!(tag(&other("m\",\"a", "b")), tag(&other("m", "a\",\"b")));
    }

    #[test]
    fn a_text_counts_anywhere_but_only_with_both_markers_in_order() {
        for form in forms() {
            let (a, b) = (form("a"), form("b"));
            assert_eq!(whole(&text(&a)), ["a"]);
            assert_eq!(whole(&format!("x{}y{}", text(&a), text(&b))), ["a", "b"]);
            assert_eq!(whole(&format!("{}{}", text(&b), text(&a))), ["b", "a"]);
            let quote = format!("why is {} stuck?", a.opening);
            assert_eq!(whole(&quote), [""; 0]);
            assert_eq!(whole(&format!("{quote} {}", text(&b))), ["b"]);
            assert_eq!(whole(&format!("{}{}", a.closing, a.opening)), [""; 0]);
            assert_eq!(whole(&format!("{}{}", a.opening, b.closing)), [""; 0]);
        }
    }

    #[test]
    fn a_marker_names_the_message_as_well_as_the_attempt() {
        let own = key("a");
        let other = Unresolved {
            message: "another".into(),
            ..key("a")
        };
        for form in forms() {
            let opening = form("a").opening;
            let found: Vec<_> = openings(&opening).collect();
            assert_eq!(found.len(), 1, "{opening}");
            assert!(found[0].names(&own) && !found[0].names(&other), "{opening}");
        }
    }

    #[test]
    fn a_text_that_was_cut_anywhere_does_not_count() {
        for form in forms() {
            let text = text(&form("a"));
            for (at, _) in text.char_indices().skip(1) {
                assert_eq!(whole(&text[..at]), [""; 0], "{}", &text[..at]);
                assert_eq!(whole(&text[at..]), [""; 0], "{}", &text[at..]);
            }
        }
    }

    #[test]
    fn a_pair_is_of_one_form() {
        let [short, old] = forms().map(|form| form("a"));
        assert_eq!(whole(&format!("{}{}", short.opening, old.closing)), [""; 0]);
        assert_eq!(whole(&format!("{}{}", old.opening, short.closing)), [""; 0]);
        // One prompt can still have a text of each.
        let both = format!("{}{}", text(&old), text(&forms()[0]("b")));
        assert_eq!(whole(&both), ["a", "b"]);
    }

    #[test]
    fn what_only_looks_like_a_marker_is_none() {
        for name in [
            "what",
            "record",
            "",
            "7f3a9c12b4e",
            "7f3a9c12b4e01",
            "7F3A9C12B4E0",
            "7f3a9c12b4g0",
            " 7f3a9c12b4e0",
            "7f3a9c12b4e0 ",
            "7f3a9c12b4é",
            "é7f3a9c12b4e",
            r#"["m"]"#,
            r#"["m","a","b"]"#,
            r#"["m","a"] "#,
        ] {
            let Markers { opening, closing } = around(name);
            assert_eq!(
                openings(&format!("{opening}{closing}")).count(),
                0,
                "{name}"
            );
        }
        assert_eq!(openings("[ono 7f3a9c12b4e0").count(), 0);
    }
}

//! The two lines around each text that onod types. The hook of the prompt shows them, so
//! that onod knows which attempts the agent has.
use ono_harnesses::event::Unresolved;
use std::io;

const OPENS: &str = "[ono ";
const CLOSES: &str = "[/ono ";

fn line(start: &str, key: &Unresolved) -> io::Result<String> {
    let ids = serde_json::to_string(&(&key.message, &key.attempt))?;
    Ok(format!("{start}{ids}]"))
}
pub(super) fn opening(key: &Unresolved) -> io::Result<String> {
    line(OPENS, key)
}
pub(super) fn closing(key: &Unresolved) -> io::Result<String> {
    line(CLOSES, key)
}

/// The ids in a marker, and where it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    pub at: usize,
    pub message: String,
    pub attempt: String,
}
impl Marker {
    pub(super) fn names(&self, key: &Unresolved) -> bool {
        self.message == key.message && self.attempt == key.attempt
    }
}

fn find<'a>(prompt: &'a str, start: &'a str) -> impl Iterator<Item = Marker> + 'a {
    prompt.match_indices(start).filter_map(move |(at, _)| {
        let rest = &prompt[at + start.len()..];
        let mut ids = serde_json::Deserializer::from_str(rest).into_iter::<(String, String)>();
        let (message, attempt) = ids.next()?.ok()?;
        let marker = Marker {
            at,
            message,
            attempt,
        };
        rest[ids.byte_offset()..].starts_with(']').then_some(marker)
    })
}
pub(super) fn openings(prompt: &str) -> impl Iterator<Item = Marker> + '_ {
    find(prompt, OPENS)
}
/// Whether an opening marker has its closing one behind it. Alone it is a quote.
pub(super) fn is_closed(prompt: &str, opening: &Marker) -> bool {
    find(prompt, CLOSES).any(|closing| {
        closing.at > opening.at
            && closing.message == opening.message
            && closing.attempt == opening.attempt
    })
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
    fn whole(prompt: &str) -> Vec<String> {
        let whole = openings(prompt).filter(|marker| is_closed(prompt, marker));
        whole.map(|marker| marker.attempt).collect()
    }

    #[test]
    fn a_text_counts_anywhere_but_only_with_both_markers_in_order() {
        let (opens, closes) = (|k| opening(&key(k)).unwrap(), |k| closing(&key(k)).unwrap());
        let text = |k| format!("{}\nhello\n{}", opens(k), closes(k));
        assert_eq!(whole(&text("a")), ["a"]);
        assert_eq!(whole(&format!("x{}y{}", text("a"), text("b"))), ["a", "b"]);
        assert_eq!(whole(&format!("why is {} stuck?", opens("a"))), [""; 0]);
        assert_eq!(whole(&format!("{}{}", closes("a"), opens("a"))), [""; 0]);
        assert_eq!(whole(&format!("{}{}", opens("a"), closes("b"))), [""; 0]);
        assert_eq!(whole("[ono what] [/ono what]"), [""; 0]);
    }
}

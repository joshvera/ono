//! What an agent's composer shows, read from Rex's styled screen. A reading that is not
//! clearly one thing counts as something else, so an unknown layout stops deliveries
//! instead of pasting into a menu or a person's draft.
//! Measured in docs/research/2026-12-23-delivery-recovery-and-composer-wipe.md.
use crate::event::Harness;

/// Claude Code, agy and Pi draw one above and one below their composer.
const RULE: [char; 5] = ['─', '╭', '╰', '▀', '▄'];
const RULE_WIDTH: usize = 20;
/// How much of our closing marker has to be left of the cursor.
const MARKER_TAIL: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    text: char,
    dim: bool,
}

/// One answer of Rex's `format` with `vt`, `extra_style` and `extra_cursor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    rows: Vec<Vec<Cell>>,
    /// Row and column, from 0.
    cursor: Option<(usize, usize)>,
}

/// What onod typed last, as far as it takes to know it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    closing: String,
    newlines: usize,
    chars: usize,
    /// The same without the carriage returns that an agent may drop.
    plain_chars: usize,
}
impl Typed {
    /// `closing` is the last line of `text`.
    pub fn new(text: &str, closing: &str) -> Self {
        let plain = text.replace("\r\n", "\n");
        Self {
            closing: closing.into(),
            newlines: plain.matches('\n').count(),
            chars: text.chars().count(),
            plain_chars: plain.chars().count(),
        }
    }
}

/// The sign at the start of the composer's row.
fn sign(harness: Harness) -> Option<char> {
    match harness {
        Harness::Claude => Some('❯'),
        Harness::Codex => Some('›'),
        Harness::Agy => Some('>'),
        Harness::Pi => None,
    }
}

impl Screen {
    pub fn parse(vt: &str) -> Self {
        let mut screen = Self {
            rows: vec![vec![]],
            cursor: None,
        };
        let (mut dim, mut row, mut column) = (false, 0, 0);
        let mut rest = vt;
        while let Some(next) = rest.chars().next() {
            rest = &rest[next.len_utf8()..];
            match next {
                '\x1b' => {
                    let (sequence, after) = escape(rest);
                    rest = after;
                    let Escape::Control { parameters, last } = sequence else {
                        continue;
                    };
                    let number = |at: usize| {
                        let given = parameters.split(';').nth(at);
                        given.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0)
                    };
                    match last {
                        'm' => dim = dims(parameters, dim),
                        'C' => column += number(0).max(1),
                        'H' => {
                            let at = |n| number(n).saturating_sub(1);
                            screen.cursor = Some((at(0), at(1)));
                        }
                        _ => {}
                    }
                }
                '\r' => column = 0,
                '\n' => {
                    row += 1;
                    column = 0;
                    screen.rows.push(vec![]);
                }
                text => {
                    let blank = Cell {
                        text: ' ',
                        dim: false,
                    };
                    let cells = &mut screen.rows[row];
                    if cells.len() <= column {
                        cells.resize(column + 1, blank);
                    }
                    cells[column] = Cell { text, dim };
                    column += 1;
                }
            }
        }
        screen
    }

    fn row(&self, at: usize) -> &[Cell] {
        self.rows.get(at).map_or(&[], Vec::as_slice)
    }

    fn is_blank(&self, at: usize) -> bool {
        self.row(at).iter().all(|cell| cell.text.is_whitespace())
    }

    fn is_rule(&self, at: usize) -> bool {
        let cells = self.row(at).iter().map(|cell| cell.text);
        let drawn = cells.skip_while(|c| c.is_whitespace());
        drawn.take_while(|c| RULE.contains(c)).count() >= RULE_WIDTH
    }

    /// Whether the whole composer is clearly empty. Dim text that the agent itself shows
    /// in an empty one does not count.
    pub fn is_empty_composer(&self, harness: Harness) -> bool {
        let Some((at, column)) = self.cursor else {
            return false;
        };
        let row = self.row(at);
        let start = match sign(harness) {
            Some(sign) => {
                let is_sign = row.first().is_some_and(|cell| cell.text == sign);
                if !is_sign || row.get(1).is_some_and(|cell| !cell.text.is_whitespace()) {
                    return false;
                }
                2
            }
            None => 0,
        };
        let rest = row.get(start..).unwrap_or(&[]);
        let blank = rest.iter().all(|cell| cell.text.is_whitespace());
        if harness == Harness::Codex {
            // It draws no rules. Its placeholder shows only while all of it is empty.
            if blank || !self.is_blank(at + 1) {
                return false;
            }
        } else {
            // A draft of several lines can have the cursor on an empty first one.
            let above = at.checked_sub(1).is_some_and(|above| self.is_rule(above));
            if !above || !self.is_rule(at + 1) {
                return false;
            }
            if blank {
                return true;
            }
        }
        // Claude Code draws the letter under the cursor as usual.
        let under_cursor = usize::from(harness == Harness::Claude);
        let mut hint = rest
            .iter()
            .skip(under_cursor)
            .filter(|cell| !cell.text.is_whitespace())
            .peekable();
        column == start && hint.peek().is_some() && hint.all(|cell| cell.dim)
    }

    /// Whether the text left of the cursor ends as ours does, or with the agent's sign for
    /// a paste of that size. Neither is so once a person has typed behind it.
    pub fn ends_with(&self, typed: &Typed, harness: Harness) -> bool {
        let Some((at, column)) = self.cursor else {
            return false;
        };
        let row = self.row(at);
        let left: String = row[..column.min(row.len())]
            .iter()
            .map(|cell| cell.text)
            .collect();
        let left = left.trim();
        let left = match sign(harness) {
            Some(sign) => left.strip_prefix(sign).unwrap_or(left).trim_start(),
            None => left,
        };
        let is_tail = left.chars().count() >= MARKER_TAIL && typed.closing.ends_with(left);
        is_tail || is_paste_sign(left, typed, harness)
    }
}

/// Whether a row ends with, for example, `[Pasted text #1 +41 lines]`.
fn is_paste_sign(left: &str, typed: &Typed, harness: Harness) -> bool {
    let Some((_, sign)) = left.rsplit_once('[') else {
        return false;
    };
    let Some(sign) = sign.strip_suffix(']') else {
        return false;
    };
    let lines = |name: &str| {
        let numbers = sign.strip_prefix(name)?.strip_suffix(" lines")?;
        let (paste, lines) = numbers.split_once(" +")?;
        paste.parse::<usize>().ok()?;
        lines.parse::<usize>().ok()
    };
    match harness {
        // Claude Code counts the line breaks, the others the lines.
        Harness::Claude => lines("Pasted text #") == Some(typed.newlines),
        Harness::Agy => lines("Pasted text #") == Some(typed.newlines + 1),
        Harness::Pi => lines("paste #") == Some(typed.newlines + 1),
        Harness::Codex => sign
            .strip_prefix("Pasted Content ")
            .and_then(|size| size.strip_suffix(" chars"))
            .and_then(|size| size.parse::<usize>().ok())
            .is_some_and(|size| size == typed.chars || size == typed.plain_chars),
    }
}

enum Escape<'a> {
    Control { parameters: &'a str, last: char },
    Other,
}

/// Splits off the escape sequence that a text starts with, after its ESC.
fn escape(text: &str) -> (Escape<'_>, &str) {
    if let Some(control) = text.strip_prefix('[') {
        let Some(end) = control.find(|c| ('\x40'..='\x7e').contains(&c)) else {
            return (Escape::Other, "");
        };
        let (parameters, rest) = control.split_at(end);
        let mut rest = rest.chars();
        return match rest.next() {
            Some(last) => (Escape::Control { parameters, last }, rest.as_str()),
            None => (Escape::Other, ""),
        };
    }
    if let Some(command) = text.strip_prefix(']') {
        // A link or a title, up to BEL or ESC \\.
        let ends = [("\x07", 1), ("\x1b\\", 2)];
        let ends = ends
            .iter()
            .filter_map(|(end, n)| Some((command.find(end)?, n)));
        return match ends.min() {
            Some((at, length)) => (Escape::Other, &command[at + length..]),
            None => (Escape::Other, ""),
        };
    }
    let mut rest = text.chars();
    rest.next();
    (Escape::Other, rest.as_str())
}

/// Whether text is dim after these style parameters.
fn dims(parameters: &str, before: bool) -> bool {
    let mut dim = before;
    let mut parts = parameters.split(';');
    while let Some(part) = parts.next() {
        match part {
            "" | "0" | "22" => dim = false,
            "2" => dim = true,
            // A colour. Its numbers follow, and one of them can be a 2.
            "38" | "48" | "58" => match parts.next() {
                Some("2") => drop(parts.by_ref().take(3).count()),
                Some("5") => drop(parts.next()),
                _ => {}
            },
            _ => {}
        }
    }
    dim
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULER: &str = "────────────────────────────────────────";
    const ALL: [Harness; 4] = [Harness::Claude, Harness::Codex, Harness::Agy, Harness::Pi];

    /// The rows from the one above the cursor's, which is row 2. The column counts from 1.
    fn screen(rows: &[&str], column: usize) -> Screen {
        Screen::parse(&format!("{}\x1b[0m\x1b[2;{column}H", rows.join("\r\n")))
    }
    fn ruled(row: &str, column: usize) -> Screen {
        screen(&[RULER, row, RULER], column)
    }

    #[test]
    fn an_empty_composer_of_each_agent_is_seen() {
        for (harness, screen) in [
            (Harness::Claude, ruled("❯\u{a0}", 3)),
            (
                Harness::Claude,
                ruled("❯ \x1b[7mT\x1b[0;2mry \"fix lint\"\x1b[0m", 3),
            ),
            (
                Harness::Codex,
                ruled_not("\x1b[1m›\x1b[22m \x1b[2mAsk Codex to do anything\x1b[0m"),
            ),
            (Harness::Agy, ruled(">", 3)),
            (Harness::Pi, ruled("", 1)),
        ] {
            assert!(screen.is_empty_composer(harness), "{harness:?}: {screen:?}");
        }
    }
    /// Codex has a blank row above and below instead.
    fn ruled_not(row: &str) -> Screen {
        screen(&["", row, "", "  \x1b[2mgpt · ~/code\x1b[0m"], 3)
    }

    #[test]
    fn a_draft_a_menu_and_an_unknown_layout_are_not_empty() {
        for (harness, screen) in [
            // The words of a suggestion, but typed.
            (Harness::Claude, ruled("❯ Try \"fix lint\"", 17)),
            (Harness::Claude, ruled("❯ T\x1b[2mry\x1b[0m", 4)),
            (Harness::Claude, ruled("❯ a", 4)),
            // The first letter only.
            (Harness::Claude, ruled("❯ a", 3)),
            (Harness::Claude, ruled("!\u{a0}", 3)),
            (Harness::Agy, ruled("> \x1b[38;2;1;2;3mred\x1b[0m", 3)),
            (Harness::Codex, ruled_not("› a draft")),
            (Harness::Codex, ruled_not("›")),
            (Harness::Pi, ruled("a", 2)),
            // Text only below an empty first row.
            (Harness::Claude, screen(&[RULER, "❯", "  below", RULER], 3)),
            (Harness::Agy, screen(&[RULER, ">", "", RULER], 3)),
            (Harness::Pi, screen(&[RULER, "", "below", RULER], 1)),
            (
                Harness::Codex,
                screen(&["", "› \x1b[2mAsk\x1b[0m", "  below", ""], 3),
            ),
        ] {
            assert!(
                !screen.is_empty_composer(harness),
                "{harness:?}: {screen:?}"
            );
        }
        for harness in ALL {
            let menu = screen(&["Select a model", "* 1. Default", "  2. Other"], 1);
            assert!(!menu.is_empty_composer(harness));
            assert!(!Screen::parse("").is_empty_composer(harness));
        }
    }

    #[test]
    fn our_own_text_is_known_by_its_end_or_by_the_sign_for_its_size() {
        let closing = r#"[/ono ["message-1","attempt-1"]]"#;
        let long = format!("[ono x]\n{}\n{closing}", ["a line"; 12].join("\n"));
        let typed = Typed::new(&long, closing);
        let size = long.chars().count();
        for (harness, row) in [
            (Harness::Claude, "❯ [Pasted text #1 +13 lines]".to_owned()),
            (Harness::Codex, format!("› [Pasted Content {size} chars]")),
            (Harness::Agy, "> [Pasted text #3 +14 lines]".into()),
            (Harness::Pi, "[paste #1 +14 lines]".into()),
        ] {
            let column = row.chars().count() + 1;
            assert!(ruled(&row, column).ends_with(&typed, harness), "{row}");
            let more = format!("{row} and");
            assert!(
                !ruled(&more, column + 4).ends_with(&typed, harness),
                "{more}"
            );
        }
        let other = "❯ [Pasted text #1 +40 lines]";
        assert!(!ruled(other, 29).ends_with(&typed, Harness::Claude));
        for harness in ALL {
            // The end of a marker that was wrapped.
            assert!(ruled("  \"attempt-1\"]]", 16).ends_with(&typed, harness));
            assert!(!ruled("  \"attempt-1\"]]!", 17).ends_with(&typed, harness));
            assert!(
                !ruled("  -1\"]]", 8).ends_with(&typed, harness),
                "too short"
            );
            assert!(!ruled("", 1).ends_with(&typed, harness));
        }
    }

    #[test]
    fn links_and_colours_are_no_text() {
        let row = "❯ \x1b]8;;https://example.org\x1b\\\x1b[48;5;2;2mhint\x1b]8;;\x07\x1b[0m";
        // The first letter is under the cursor.
        assert!(ruled(row, 3).is_empty_composer(Harness::Claude));
        let red = "❯ h\x1b[38;5;2mint\x1b[0m";
        assert!(!ruled(red, 3).is_empty_composer(Harness::Claude));
    }
}

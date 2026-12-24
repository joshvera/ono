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
enum Colour {
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    dim: bool,
    /// None is the terminal's own colour for text.
    colour: Option<Colour>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    text: char,
    style: Style,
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
        let (mut style, mut row, mut column) = (Style::default(), 0, 0);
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
                        'm' => style = style.after(parameters),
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
                        style: Style::default(),
                    };
                    let cells = &mut screen.rows[row];
                    if cells.len() <= column {
                        cells.resize(column + 1, blank);
                    }
                    cells[column] = Cell { text, style };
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

    /// Whether the whole composer is clearly empty. A hint that the agent itself shows in
    /// an empty one does not count.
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
        if harness == Harness::Agy {
            return column == start && row.first().is_some_and(|sign| is_agy_hint(*sign, rest));
        }
        if harness == Harness::Claude && is_claude_suggestion(rest) {
            return column == start;
        }
        // Claude Code can draw the letter under the cursor as usual.
        let under_cursor = usize::from(harness == Harness::Claude);
        let mut hint = rest
            .iter()
            .skip(under_cursor)
            .filter(|cell| !cell.text.is_whitespace())
            .peekable();
        column == start && hint.peek().is_some() && hint.all(|cell| cell.style.dim)
    }

    /// Whether Codex says, just above its composer, that a background terminal runs. It reports
    /// `done` to Rex all the same, so this line is all there is to see of it.
    pub fn shows_background_terminals(&self) -> bool {
        const ABOVE: usize = 6;
        let Some((at, _)) = self.cursor else {
            return false;
        };
        (at.saturating_sub(ABOVE)..at).any(|row| {
            let line: String = self.row(row).iter().map(|cell| cell.text).collect();
            let rest = line
                .trim_start()
                .trim_start_matches(|c: char| c.is_ascii_digit());
            // A number, and then these words.
            rest.len() < line.trim_start().len()
                && (rest.starts_with(" background terminal running")
                    || rest.starts_with(" background terminals running"))
        })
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

/// Whether agy shows only its mode, as in `Auto mode: edits & safe commands auto-approved`.
/// It cuts the end off in a narrow tab. The hint is not dim but has a colour of its own,
/// which depends on the colour scheme. Typed text has none, except for a known command
/// such as `/help`, which has the colour of the sign. So neither the words nor a colour alone
/// are enough, and without colours the hint counts as a draft.
fn is_agy_hint(sign: Cell, rest: &[Cell]) -> bool {
    let text: String = rest.iter().map(|cell| cell.text).collect();
    let Some((name, _)) = text.split_once(" mode: ") else {
        return false;
    };
    let is_name = !name.is_empty() && name.chars().all(|c| c.is_alphabetic() || c == '-');
    let mut colours = rest
        .iter()
        .filter(|cell| !cell.text.is_whitespace())
        .map(|cell| cell.style.colour);
    let colour = colours.next().flatten();
    is_name && colour.is_some() && colour != sign.style.colour && colours.all(|c| c == colour)
}

/// What Claude Code's light themes give a suggestion instead of making it dim: in true
/// colour, with 256 colours, and in `light-ansi`.
const CLAUDE_SUGGESTION: [Colour; 3] = [
    Colour::Rgb(95, 95, 95),
    Colour::Indexed(240),
    Colour::Indexed(8),
];

/// Whether Claude Code shows only a suggestion, in a light theme. Typed text has no colour
/// there, except for commands and keywords, which are never gray. Without colours a suggestion
/// looks like typed text and counts as a draft.
fn is_claude_suggestion(rest: &[Cell]) -> bool {
    let mut colours = rest
        .iter()
        .filter(|cell| !cell.text.is_whitespace())
        .map(|cell| cell.style.colour);
    let Some(colour) = colours.next().flatten() else {
        return false;
    };
    CLAUDE_SUGGESTION.contains(&colour) && colours.all(|c| c == Some(colour))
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

impl Style {
    /// The style after these parameters of an SGR sequence.
    fn after(self, parameters: &str) -> Self {
        let mut style = self;
        let mut parts = parameters.split(';');
        while let Some(part) = parts.next() {
            match part {
                "" | "0" => style = Self::default(),
                "2" => style.dim = true,
                "22" => style.dim = false,
                "38" => style.colour = colour(&mut parts),
                "39" => style.colour = None,
                // Of the background and of underlines. One of its numbers can be a 2.
                "48" | "58" => drop(colour(&mut parts)),
                _ => match part.parse() {
                    Ok(n @ 30..=37) => style.colour = Some(Colour::Indexed(n - 30)),
                    Ok(n @ 90..=97) => style.colour = Some(Colour::Indexed(n - 82)),
                    _ => {}
                },
            }
        }
        style
    }
}

/// Takes the numbers behind a 38, 48 or 58.
fn colour<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<Colour> {
    let kind = parts.next()?;
    let mut number = || parts.next().map(|n| n.parse().ok());
    match kind {
        "2" => {
            let (red, green, blue) = (number()?, number()?, number()?);
            Some(Colour::Rgb(red?, green?, blue?))
        }
        "5" => number()?.map(Colour::Indexed),
        _ => None,
    }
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

    // agy 1.6.3, as Rex 1.1.0-preview.2 gave it in "solarized dark" and 80 columns, with
    // the cursor at 13;3. The hint stays until someone types, also after a turn.
    const AGY_RULE: &str = "\x1b[0m\x1b[38;2;7;54;66m────────────────────────────────────────────────────────────────────────────────\x1b[0m";
    const AGY_HINT: &str = "\x1b[0m\x1b[38;2;38;139;210m>\x1b[0m \x1b[0m\x1b[38;2;131;148;150mAuto mode: edits & safe commands auto-approved (shift+tab to cycle)\x1b[0m";
    /// The same words, typed. The cursor was moved to their start.
    const AGY_TYPED: &str = "\x1b[0m\x1b[38;2;38;139;210m>\x1b[0m Auto mode: edits & safe commands auto-approved (shift+tab to cycle)";
    /// A command that agy knows, typed. The cursor was moved to its start.
    const AGY_COMMAND: &str =
        "\x1b[0m\x1b[38;2;38;139;210m>\x1b[0m \x1b[0m\x1b[38;2;38;139;210m/help\x1b[0m";
    const AGY_FOOTER: &str = "\x1b[0m\x1b[38;2;131;148;150m? for shortcuts\x1b[38C\x1b[0m\x1b[38;2;203;75;22mauto\x1b[0m\x1b[38;2;131;148;150m · Gemini Neon · medium\x1b[0m";

    fn agy(row: &str, column: usize) -> Screen {
        screen(&[AGY_RULE, row, AGY_RULE, AGY_FOOTER], column)
    }
    /// A row as agy draws it: its sign in one colour and what follows in another.
    fn agy_row(sign: &str, hint: &str, text: &str) -> String {
        format!("\x1b[0m\x1b[{sign}m>\x1b[0m \x1b[0m\x1b[{hint}m{text}\x1b[0m")
    }

    #[test]
    fn a_running_background_terminal_is_read_above_the_composer_only() {
        let at_composer = |above: &str| {
            let text = format!("{above}\r\n\r\n› \r\n\x1b[3;3H");
            Screen::parse(&text).shows_background_terminals()
        };
        for running in [
            "  1 background terminal running · /ps to view · /stop to close",
            "  12 background terminals running",
        ] {
            assert!(at_composer(running), "{running}");
        }
        for other in [
            "",
            "background terminal running",
            "  the docs say: 1 background terminal running",
            "  1 background terminal stopped",
        ] {
            assert!(!at_composer(other), "{other}");
        }
        let below = "\r\n\r\n› \r\n1 background terminal running\x1b[3;3H";
        assert!(!Screen::parse(below).shows_background_terminals());
    }

    #[test]
    fn the_hint_that_agy_shows_in_an_empty_composer_is_no_draft() {
        assert!(agy(AGY_HINT, 3).is_empty_composer(Harness::Agy));
        // The sign and the hint in each colour scheme, and with 16 colours.
        for (sign, hint) in [
            ("38;5;12", "38;5;8"),
            ("38;5;12", "38;5;7"),
            // The short codes for the same colours. Rex did not use them here.
            ("94", "90"),
            ("34", "37"),
            ("38;2;66;133;244", "38;2;95;99;104"),
            ("38;2;38;139;210", "38;2;101;123;131"),
            ("38;2;138;180;248", "38;2;154;160;166"),
            ("38;2;38;139;210", "38;2;131;148;150"),
            ("38;2;122;162;247", "38;2;126;134;173"),
        ] {
            for text in [
                "Accept-edits mode: file edits auto-approved (shift+tab to cycle)",
                "Plan mode: research & plan only (shift+tab to cycle)",
                // In 60, 45 and 30 columns.
                "Accept-edits mode: file edits auto-approved (shift+tab...",
                "Accept-edits mode: file edits auto-appr...",
                "Accept-edits mode: file ...",
            ] {
                let row = agy_row(sign, hint, text);
                assert!(agy(&row, 3).is_empty_composer(Harness::Agy), "{row:?}");
            }
        }
        // Rex can skip a blank instead of writing it.
        let skipped = AGY_HINT.replacen("m>\x1b[0m ", "m>\x1b[1C", 1);
        assert!(agy(&skipped, 3).is_empty_composer(Harness::Agy));
    }

    #[test]
    fn a_draft_in_agy_is_never_taken_for_its_hint() {
        let words = "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)";
        let blue = "38;2;38;139;210";
        let gray = "38;2;131;148;150";
        for (what, row) in [
            ("the words of the hint, typed", AGY_TYPED.to_owned()),
            ("a command, which has a colour", AGY_COMMAND.into()),
            ("a draft", AGY_TYPED.replace(words, "fix the bug")),
            (
                "a paste",
                AGY_TYPED.replace(words, "[Pasted text #1 +30 lines]"),
            ),
            // Without colours the two look the same.
            ("no colours", format!("> {words}")),
            // Not seen in agy.
            ("the colour of the sign", agy_row(blue, blue, words)),
            ("the same in two codes", agy_row("94", "38;5;12", words)),
            ("other gray words", agy_row(blue, gray, "fix the bug")),
            ("more words before", agy_row(blue, gray, "In plan mode: go")),
            ("no name", agy_row(blue, gray, " mode: go")),
            ("typed behind the hint", format!("{AGY_HINT} and")),
            (
                "two colours",
                AGY_HINT.replace("commands", "\x1b[38;5;1mcommands"),
            ),
            (
                "the colour ends early",
                AGY_HINT.replace("commands", "\x1b[39mcommands"),
            ),
            // The hint is there in a shell mode too, which takes no prompts.
            ("a shell mode", AGY_HINT.replacen('>', "!", 1)),
        ] {
            assert!(
                !agy(&row, 3).is_empty_composer(Harness::Agy),
                "{what}: {row:?}"
            );
        }
        for column in [1, 2, 4, 70] {
            let screen = agy(AGY_HINT, column);
            assert!(!screen.is_empty_composer(Harness::Agy), "{column}");
        }
        let more = screen(&[AGY_RULE, AGY_HINT, "  below", AGY_RULE], 3);
        assert!(!more.is_empty_composer(Harness::Agy));
        // The hint is agy's alone.
        for harness in [Harness::Claude, Harness::Codex, Harness::Pi] {
            assert!(!agy(AGY_HINT, 3).is_empty_composer(harness));
        }
    }

    // Claude Code 2.1.358, as Rex 1.1.0-preview.2 gave it in 80 columns, with the cursor at
    // 22;3. Only the light themes give the suggestion a colour. The dark ones make it dim.
    const CLAUDE_RULE: &str = "\x1b[0m\x1b[38;2;138;138;138m────────────────────────────────────────────────────────────────────────────────\x1b[0m";
    const CLAUDE_GHOST: &str = "❯ \x1b[0m\x1b[38;2;95;95;95mfix the add function in calc.py\x1b[0m";
    /// The same after Tab, which makes it a draft. The cursor was moved to its start.
    const CLAUDE_ACCEPTED: &str = "❯ fix the add function in calc.py";
    const CLAUDE_FOOTER: &str =
        "\x1b[2C\x1b[0m\x1b[38;2;95;95;95m⏸ manual mode on · ? for shortcuts · ← 1 agent\x1b[0m";

    fn claude(row: &str, column: usize) -> Screen {
        screen(&[CLAUDE_RULE, row, CLAUDE_RULE, CLAUDE_FOOTER], column)
    }

    #[test]
    fn the_prompt_that_claude_code_suggests_is_no_draft_in_any_theme() {
        for row in [
            CLAUDE_GHOST,
            // At the start, in light, light with 256 colours, and light-ansi.
            "❯ \x1b[0m\x1b[38;2;95;95;95mTry \"create a util logging.py that…\"\x1b[0m",
            "❯ \x1b[0m\x1b[38;5;240mTry\x1b[1C\"fix\x1b[1Ctypecheck\x1b[1Cerrors\"\x1b[0m",
            "❯ \x1b[0m\x1b[38;5;8mTry \"how does <filepath> work?\"\x1b[0m",
            // Cut off in 24 columns.
            "❯ \x1b[0m\x1b[38;2;95;95;95mTry \"create a util lo…\x1b[0m",
            // In dark, and with the blanks skipped.
            "❯ \x1b[0m\x1b[2mfix the add function\x1b[0m",
            "❯ \x1b[0m\x1b[2mTry\x1b[1C\"refactor\x1b[1C<filepath>\"\x1b[0m",
        ] {
            assert!(claude(row, 3).is_empty_composer(Harness::Claude), "{row:?}");
        }
    }

    #[test]
    fn a_draft_in_claude_code_is_never_taken_for_its_suggestion() {
        for (what, row) in [
            ("an accepted suggestion", CLAUDE_ACCEPTED.to_owned()),
            (
                "a command",
                "❯ \x1b[0m\x1b[38;2;76;76;238m/help\x1b[0m".into(),
            ),
            (
                "a command and its argument",
                "❯ \x1b[0m\x1b[38;2;76;76;238m/model\x1b[0m haiku".into(),
            ),
            (
                "a keyword",
                "❯ u\x1b[0m\x1b[38;2;135;0;255mltracode\x1b[0m".into(),
            ),
            ("a paste", "❯ [Pasted text #1 +4 lines]".into()),
            // The suggestion stays there in the shell mode.
            (
                "an empty shell mode",
                "\x1b[0m\x1b[38;2;217;0;128m! \x1b[0m\x1b[38;2;95;95;95mTry \"create a util logging.py that…\"\x1b[0m".into(),
            ),
            (
                "a shell command",
                "\x1b[0m\x1b[38;2;217;0;128m! \x1b[0mls".into(),
            ),
            // With NO_COLOR it looks like typed text.
            ("no colours", "❯ fix\x1b[1Cthe\x1b[1Cadd\x1b[1Cfunction".into()),
            // Not seen in Claude Code.
            ("typed behind it", format!("{CLAUDE_GHOST} and")),
            ("a typed first letter", CLAUDE_GHOST.replacen("❯ ", "❯ a", 1)),
            (
                "the colour ends early",
                CLAUDE_GHOST.replace("function", "\x1b[39mfunction"),
            ),
            (
                "two of the colours",
                CLAUDE_GHOST.replace("function", "\x1b[38;5;240mfunction"),
            ),
            (
                "the gray of the rules",
                CLAUDE_GHOST.replace("95;95;95", "138;138;138"),
            ),
        ] {
            assert!(
                !claude(&row, 3).is_empty_composer(Harness::Claude),
                "{what}: {row:?}"
            );
        }
        for column in [1, 2, 4, 34] {
            let screen = claude(CLAUDE_GHOST, column);
            assert!(!screen.is_empty_composer(Harness::Claude), "{column}");
        }
        // Drafts of several lines with the cursor on the first.
        for (first, second) in [("❯ ", "  below"), ("❯ one", "  two"), (CLAUDE_GHOST, "")] {
            let more = screen(&[CLAUDE_RULE, first, second, CLAUDE_RULE], 3);
            assert!(!more.is_empty_composer(Harness::Claude), "{first:?}");
        }
        // Row 5 of an open /model menu, which has the cursor.
        let menu = screen(
            &[
                "    \x1b[0m\x1b[38;2;95;95;95m4.  \x1b[0mSonnet 5.6",
                "  \x1b[0m\x1b[38;2;76;76;238m❯\x1b[0m \x1b[0m\x1b[38;2;95;95;95m5.  \x1b[0m\x1b[38;2;25;122;59mHaiku 5.5\x1b[0m",
                "\x1b[4C\x1b[0m\x1b[38;2;95;95;95m▸   \x1b[0mMore models",
            ],
            3,
        );
        assert!(!menu.is_empty_composer(Harness::Claude));
        // These colours are Claude Code's alone.
        let gray = "\x1b[38;2;95;95;95mdraft\x1b[0m";
        for (harness, screen) in [
            (Harness::Codex, ruled_not(&format!("› {gray}"))),
            (Harness::Agy, ruled(&format!("> {gray}"), 3)),
            (Harness::Pi, ruled(gray, 1)),
        ] {
            assert!(!screen.is_empty_composer(harness), "{harness:?}");
        }
    }

    #[test]
    fn our_own_text_is_known_by_its_end_or_by_the_sign_for_its_size() {
        let closing = "[/ono 7f3a9c12b4e0]";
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
            assert!(ruled("  3a9c12b4e0]", 14).ends_with(&typed, harness));
            assert!(!ruled("  3a9c12b4e0]!", 15).ends_with(&typed, harness));
            assert!(
                !ruled("  12b4e0]", 10).ends_with(&typed, harness),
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

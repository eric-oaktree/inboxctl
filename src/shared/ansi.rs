//! Reading the color a program printed.
//!
//! A button's command is a tool the reader chose, not one this program
//! wrote: `gh run view --log-failed`, `git diff --color=always`, `cargo
//! test`. Those say what is wrong in color, and the escapes carrying it
//! would otherwise be drawn as the literal characters `ESC[31m`.
//!
//! The same reading applies to any plain string an action program sends,
//! so a script can color a line by printing escapes instead of building
//! the object form.
//!
//! Named colors are kept as palette names, not as pixels. The palette
//! belongs to the theme, and an answer outlives the theme it arrived
//! under, so `31` is kept as `red` and resolved when it is drawn. The
//! 256-color and 24-bit forms name a color exactly, so they are kept
//! exactly.

use serde::Deserialize;

use super::color::{parse_color, Rgb};

/// Splits `text` into runs, reading SGR escapes as style and dropping
/// every other escape.
///
/// Text with no escapes in it comes back as one plain run, which is the
/// common case and allocates nothing beyond the one span.
pub fn spans(text: &str) -> Vec<Span> {
    if !text.contains('\x1b') {
        return match text.is_empty() {
            true => Vec::new(),
            false => vec![Span::Plain(text.to_string())],
        };
    }
    let mut out: Vec<Span> = Vec::new();
    let mut style = Style::default();
    let mut run = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        let (before, after) = rest.split_at(at);
        run.push_str(before);
        let Some((escape, remainder)) = take_escape(after) else {
            // A lone ESC at the end of the output, with nothing to say.
            rest = "";
            break;
        };
        if let Some(codes) = sgr_codes(escape) {
            // The style is about to change, so what came before it ends
            // here and keeps the old one.
            push(&mut out, &mut run, &style);
            style.apply(&codes);
        }
        rest = remainder;
    }
    run.push_str(rest);
    push(&mut out, &mut run, &style);
    out
}

/// True when `text` carries an escape worth reading.
pub fn present(text: &str) -> bool {
    text.contains('\x1b')
}

fn push(out: &mut Vec<Span>, run: &mut String, style: &Style) {
    if run.is_empty() {
        return;
    }
    let text = std::mem::take(run);
    out.push(style.span(text));
}

/// Takes one escape sequence off the front of `text`, answering it and
/// what follows. `text` starts at the ESC.
fn take_escape(text: &str) -> Option<(&str, &str)> {
    let mut chars = text.char_indices();
    chars.next()?; // the ESC itself
    let (_, kind) = chars.next()?;
    match kind {
        // CSI: parameters, then a byte in @ through ~ ends it.
        '[' => {
            for (index, c) in chars {
                if ('\x40'..='\x7e').contains(&c) {
                    let end = index + c.len_utf8();
                    return Some((&text[..end], &text[end..]));
                }
            }
            None
        }
        // OSC and the other string-argument sequences run to a BEL or a
        // string terminator. Nothing here reads them; they are dropped.
        ']' | 'P' | 'X' | '^' | '_' => {
            let body = &text[2..];
            let bel = body.find('\x07').map(|at| (at, at + 1));
            let st = body.find("\x1b\\").map(|at| (at, at + 2));
            let (_, past) = match (bel, st) {
                (Some(bel), Some(st)) if bel.0 < st.0 => bel,
                (_, Some(st)) => st,
                (Some(bel), None) => bel,
                (None, None) => return Some((text, "")),
            };
            let end = 2 + past;
            Some((&text[..end], &text[end..]))
        }
        // A two-character escape: ESC and one more.
        other => {
            let end = 1 + other.len_utf8();
            Some((&text[..end], &text[end..]))
        }
    }
}

/// The numbers of an SGR escape (`ESC [ ... m`), or `None` for any other
/// sequence. An empty parameter list means a reset, as `ESC[m` does.
fn sgr_codes(escape: &str) -> Option<Vec<u16>> {
    let body = escape.strip_prefix("\x1b[")?.strip_suffix('m')?;
    // A private sequence (`ESC[?...m`) is not SGR.
    if body.starts_with(['?', '<', '=', '>']) {
        return None;
    }
    if body.is_empty() {
        return Some(vec![0]);
    }
    Some(body.split(';').map(|part| part.parse::<u16>().unwrap_or(0)).collect())
}

/// The style an SGR sequence leaves in force.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Style {
    bold: bool,
    color: Option<String>,
    background: Option<String>,
}

impl Style {
    fn span(&self, text: String) -> Span {
        if !self.bold && self.color.is_none() && self.background.is_none() {
            return Span::Plain(text);
        }
        Span::Styled(Styled {
            text,
            bold: self.bold,
            color: self.color.clone(),
            background: self.background.clone(),
        })
    }

    fn apply(&mut self, codes: &[u16]) {
        let mut at = 0;
        while at < codes.len() {
            let code = codes[at];
            match code {
                0 => *self = Style::default(),
                1 => self.bold = true,
                // 21 is doubly-underlined on some terminals and bold-off
                // on others; only 22 is agreed on.
                22 => self.bold = false,
                30..=37 => self.color = Some(named(code - 30).to_string()),
                90..=97 => self.color = Some(named(code - 90).to_string()),
                39 => self.color = None,
                40..=47 => self.background = Some(named(code - 40).to_string()),
                100..=107 => self.background = Some(named(code - 100).to_string()),
                49 => self.background = None,
                // `38`/`48` carry their color in the parameters after them.
                38 | 48 => {
                    let (color, used) = extended(&codes[at + 1..]);
                    match code {
                        38 => self.color = color,
                        _ => self.background = color,
                    }
                    at += used;
                }
                _ => {}
            }
            at += 1;
        }
    }
}

/// The palette name for one of the eight ANSI colors. The bright half maps
/// to the same names: a theme has one `red`, chosen to read on its own
/// background, and that is the red a rules file gets too.
fn named(index: u16) -> &'static str {
    match index {
        0 => "black",
        1 => "red",
        2 => "green",
        3 => "yellow",
        4 => "blue",
        5 => "purple",
        6 => "cyan",
        _ => "white",
    }
}

/// Reads the parameters after a `38` or `48`, answering the color and how
/// many of them were used.
fn extended(rest: &[u16]) -> (Option<String>, usize) {
    match rest.first() {
        // 5;<n>: the 256-color table.
        Some(5) => match rest.get(1) {
            Some(index) => (Some(from_256(*index)), 2),
            None => (None, 1),
        },
        // 2;<r>;<g>;<b>: exactly that color.
        Some(2) => match (rest.get(1), rest.get(2), rest.get(3)) {
            (Some(r), Some(g), Some(b)) => (Some(hex(*r as u8, *g as u8, *b as u8)), 4),
            _ => (None, rest.len().min(3)),
        },
        _ => (None, 0),
    }
}

/// The 256-color table: sixteen named colors, a 6x6x6 cube, then a gray
/// ramp.
fn from_256(index: u16) -> String {
    match index {
        0..=7 => named(index).to_string(),
        8..=15 => named(index - 8).to_string(),
        16..=231 => {
            let index = index - 16;
            // Each axis is one of six levels, and the levels are not even:
            // the first step is the largest.
            let level = |value: u16| match value {
                0 => 0u8,
                other => (55 + other * 40) as u8,
            };
            hex(level(index / 36), level((index / 6) % 6), level(index % 6))
        }
        _ => {
            let step = (8 + (index - 232) * 10) as u8;
            hex(step, step, step)
        }
    }
}

fn hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A run of text, and how it is drawn.
///
/// A bare string is a run with nothing asked of it, which is how the space
/// between two colored words is written without an object around it. Its
/// escapes are read, so a program can color a line by printing instead of
/// building the object form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Plain(String),
    Styled(Styled),
}

/// What a run asks to be drawn as. An attribute this release does not know
/// is ignored, so a program written for a later one still parses.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct Styled {
    pub text: String,
    #[serde(default)]
    pub bold: bool,
    /// A palette name or `#rrggbb`, resolved by
    /// [`parse_color`] when the run is drawn. A color this
    /// theme does not know leaves the run in the ordinary text color.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
}

fn resolve(name: &Option<String>) -> Option<Rgb> {
    name.as_deref().and_then(|name| parse_color(name).ok())
}

impl Span {
    pub fn text(&self) -> &str {
        match self {
            Span::Plain(text) => text,
            Span::Styled(styled) => &styled.text,
        }
    }

    pub fn bold(&self) -> bool {
        matches!(self, Span::Styled(styled) if styled.bold)
    }

    pub fn color(&self) -> Option<Rgb> {
        match self {
            Span::Plain(_) => None,
            Span::Styled(styled) => resolve(&styled.color),
        }
    }

    pub fn background(&self) -> Option<Rgb> {
        match self {
            Span::Plain(_) => None,
            Span::Styled(styled) => resolve(&styled.background),
        }
    }

    /// True when the run asks for nothing, and so needs no drawing state.
    pub fn is_plain(&self) -> bool {
        match self {
            Span::Plain(_) => true,
            Span::Styled(styled) => {
                !styled.bold && styled.color.is_none() && styled.background.is_none()
            }
        }
    }

    /// Splits a run on the escapes inside it.
    ///
    /// A run that already says what it wants keeps saying it: escapes are
    /// read for what the run did not name, so `{"text": "...", "bold":
    /// true}` stays bold through a color escape.
    pub fn read_escapes(self) -> Vec<Span> {
        match self {
            Span::Plain(text) => spans(&text),
            Span::Styled(styled) if !present(&styled.text) => {
                vec![Span::Styled(styled)]
            }
            Span::Styled(styled) => spans(&styled.text)
                .into_iter()
                .map(|inner| {
                    let (text, bold, color, background) = match inner {
                        Span::Plain(text) => (text, false, None, None),
                        Span::Styled(read) => (read.text, read.bold, read.color, read.background),
                    };
                    Span::Styled(Styled {
                        text,
                        bold: bold || styled.bold,
                        color: color.or_else(|| styled.color.clone()),
                        background: background.or_else(|| styled.background.clone()),
                    })
                })
                .collect(),
        }
    }

    /// A run in the color a failure is drawn in.
    pub fn failed(text: impl Into<String>) -> Self {
        Span::Styled(Styled {
            text: text.into(),
            color: Some("red".to_string()),
            ..Styled::default()
        })
    }
}

impl From<&str> for Span {
    fn from(text: &str) -> Self {
        Span::Plain(text.to_string())
    }
}


impl<'de> Deserialize<'de> for Span {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        span_from_value(serde_json::Value::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

pub fn span_from_value(value: serde_json::Value) -> Result<Span, String> {
    match value {
        serde_json::Value::String(text) => Ok(Span::Plain(text)),
        serde_json::Value::Object(_) => serde_json::from_value(value)
            .map(Span::Styled)
            .map_err(|error| format!("a run is missing its text: {error}")),
        other => Err(format!(
            "a run is a string or an object with `text`, not {}",
            kind_of(&other)
        )),
    }
}

pub fn kind_of(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a true or false",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "a list",
        serde_json::Value::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(spans: &[Span]) -> String {
        spans.iter().map(Span::text).collect()
    }

    #[test]
    fn text_with_no_escapes_is_one_plain_run() {
        let runs = spans("nothing to read here");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0], Span::Plain("nothing to read here".to_string()));
        assert!(spans("").is_empty());
    }

    #[test]
    fn a_colored_run_ends_where_the_reset_is() {
        let runs = spans("\x1b[31mFAIL\x1b[0m test_foo");
        assert_eq!(text_of(&runs), "FAIL test_foo", "the escapes are not drawn");
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].text(), "FAIL");
        assert_eq!(runs[0].color(), Some(super::super::color::DEFAULT_PALETTE.red));
        assert_eq!(runs[1].text(), " test_foo");
        assert_eq!(runs[1].color(), None);
    }

    #[test]
    fn a_named_color_is_kept_as_its_name_so_the_theme_still_decides() {
        // Pixels here would freeze the theme the output arrived under.
        let runs = spans("\x1b[32mok");
        match &runs[0] {
            Span::Styled(styled) => assert_eq!(styled.color.as_deref(), Some("green")),
            other => panic!("expected a styled run, got {other:?}"),
        }
    }

    #[test]
    fn the_bright_half_takes_the_same_palette_name() {
        let plain = spans("\x1b[31ma");
        let bright = spans("\x1b[91ma");
        assert_eq!(plain[0].color(), bright[0].color());
    }

    #[test]
    fn bold_turns_on_and_off_without_touching_the_color() {
        let runs = spans("\x1b[1;31mloud\x1b[22mquiet");
        assert_eq!(runs.len(), 2);
        assert!(runs[0].bold());
        assert!(!runs[1].bold());
        assert_eq!(runs[1].color(), runs[0].color(), "22 leaves the color alone");
    }

    #[test]
    fn a_background_is_read_and_cleared_on_its_own() {
        let runs = spans("\x1b[41mred back\x1b[49mnone");
        assert!(runs[0].background().is_some());
        assert_eq!(runs[1].background(), None);
    }

    #[test]
    fn the_extended_forms_name_a_color_exactly() {
        let exact = spans("\x1b[38;2;108;198;68mgreen");
        assert_eq!(exact[0].color(), Some((0x6c, 0xc6, 0x44)));

        // The 6x6x6 cube: index 16 is its black corner, 231 its white one.
        let cube = spans("\x1b[38;5;16ma");
        assert_eq!(cube[0].color(), Some((0, 0, 0)));
        let white = spans("\x1b[38;5;231ma");
        assert_eq!(white[0].color(), Some((0xff, 0xff, 0xff)));
        // The low sixteen are the named colors.
        let named = spans("\x1b[38;5;1ma");
        assert_eq!(named[0].color(), Some(super::super::color::DEFAULT_PALETTE.red));
        // The gray ramp at the end.
        let gray = spans("\x1b[38;5;232ma");
        assert_eq!(gray[0].color(), Some((8, 8, 8)));
    }

    #[test]
    fn an_escape_this_reader_does_not_use_is_dropped_not_drawn() {
        // Cursor movement, erase, and an OSC title, all mixed into output.
        let runs = spans("\x1b[2K\x1b[1;1Hclean\x1b]0;a title\x07 end\x1b[?25h");
        assert_eq!(text_of(&runs), "clean end");
    }

    #[test]
    fn an_incomplete_escape_at_the_end_swallows_no_text() {
        assert_eq!(text_of(&spans("done\x1b")), "done");
        assert_eq!(text_of(&spans("done\x1b[")), "done");
        assert_eq!(text_of(&spans("done\x1b[31")), "done");
    }

    #[test]
    fn a_reset_clears_everything_at_once() {
        let runs = spans("\x1b[1;31;42mloud\x1b[0mplain");
        assert!(runs[0].bold());
        assert!(runs[0].color().is_some());
        assert!(runs[0].background().is_some());
        assert_eq!(runs[1], Span::Plain("plain".to_string()));
        // `ESC[m` with no parameters resets too.
        let bare = spans("\x1b[31ma\x1b[mb");
        assert_eq!(bare[1], Span::Plain("b".to_string()));
    }

    #[test]
    fn newlines_are_carried_through_untouched() {
        // Lines are made by the text, so the reader must not eat them.
        let runs = spans("\x1b[31mfirst\nsecond\x1b[0m");
        assert_eq!(text_of(&runs), "first\nsecond");
    }

    #[test]
    fn a_style_that_never_resets_reaches_the_end() {
        let runs = spans("plain\x1b[31mred to the end");
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].color(), None);
        assert_eq!(runs[1].text(), "red to the end");
        assert!(runs[1].color().is_some());
    }
}

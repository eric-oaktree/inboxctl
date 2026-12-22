//! The line a reply opens its quote with, as an identity's `reply_line`
//! writes it: text with fields in braces.
//!
//! | field                | |
//! | -------------------- | --- |
//! | `{sender}`           | `Anna Roth <anna@example.test>`, or the bare address. |
//! | `{name}`             | The sender's name, or the address when there is none. |
//! | `{address}`          | The sender's address. |
//! | `{subject}`          | The answered message's subject. |
//! | `{date}`             | When it was sent, as `%Y-%m-%d %H:%M` local time. |
//! | `{date:<strftime>}`  | The same, in a `strftime` format of the writer's own. |
//!
//! `{{` and `}}` are a brace. The line is checked as the file loads, so a
//! misspelled field is refused there rather than written into a reply.

use chrono::TimeZone;
use chrono::format::StrftimeItems;

/// What a date field without a format of its own is written as.
pub const DATE_FORMAT: &str = "%Y-%m-%d %H:%M";

/// The message being answered, as far as the line can name it.
#[derive(Debug, Clone, Copy)]
pub struct Answered<'a> {
    pub name: Option<&'a str>,
    pub address: &'a str,
    pub subject: &'a str,
    /// Unix seconds.
    pub date: i64,
}

#[derive(Debug, PartialEq, Eq)]
enum Piece<'a> {
    Text(String),
    Sender,
    Name,
    Address,
    Subject,
    Date(&'a str),
}

/// What is wrong with `line`, if anything.
pub fn check(line: &str) -> Result<(), String> {
    parse(line).map(|_| ())
}

/// `line` with its fields filled from `answered`. A line [`check`] refuses
/// is written as it stands; loading the file is what keeps one from
/// getting here.
pub fn render(line: &str, answered: &Answered) -> String {
    let Ok(pieces) = parse(line) else { return line.to_string() };
    let name = answered.name.filter(|name| !name.is_empty());
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Sender => match name {
                Some(name) => out.push_str(&format!("{name} <{}>", answered.address)),
                None => out.push_str(answered.address),
            },
            Piece::Name => out.push_str(name.unwrap_or(answered.address)),
            Piece::Address => out.push_str(answered.address),
            Piece::Subject => out.push_str(answered.subject),
            Piece::Date(format) => {
                if let Some(date) = chrono::Local.timestamp_opt(answered.date, 0).single() {
                    out.push_str(&date.format(format).to_string());
                }
            }
        }
    }
    out
}

fn parse(line: &str) -> Result<Vec<Piece<'_>>, String> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(['{', '}']) {
        text.push_str(&rest[..at]);
        let brace = &rest[at..];
        if brace.starts_with("{{") || brace.starts_with("}}") {
            text.push_str(&brace[..1]);
            rest = &brace[2..];
            continue;
        }
        if brace.starts_with('}') {
            return Err(crate::labels::identities::reply_line_stray_brace(at));
        }
        let Some(end) = brace.find('}') else {
            return Err(crate::labels::identities::reply_line_unclosed_field(at));
        };
        let field = &brace[1..end];
        let piece = match field.split_once(':') {
            Some(("date", format)) => {
                StrftimeItems::new(format)
                    .parse_to_owned()
                    .map_err(|error| crate::labels::identities::reply_line_date_format(format, error))?;
                Piece::Date(format)
            }
            None if field == "date" => Piece::Date(DATE_FORMAT),
            None if field == "sender" => Piece::Sender,
            None if field == "name" => Piece::Name,
            None if field == "address" => Piece::Address,
            None if field == "subject" => Piece::Subject,
            _ => return Err(crate::labels::identities::reply_line_unknown_field(field)),
        };
        if !text.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut text)));
        }
        pieces.push(piece);
        rest = &brace[end + 1..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    Ok(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(name: Option<&'static str>) -> Answered<'static> {
        let date = chrono::Local.with_ymd_and_hms(2026, 9, 3, 15, 38, 0).unwrap().timestamp();
        Answered { name, address: "anna@example.test", subject: "Review", date }
    }

    #[test]
    fn fields_are_filled_from_the_answered_message() {
        let line = "On {date:%d.%m.%Y}, {sender} wrote about {subject}:";
        assert_eq!(
            render(line, &answered(Some("Anna Roth"))),
            "On 03.09.2026, Anna Roth <anna@example.test> wrote about Review:"
        );
        assert_eq!(render("{date} {name} ({address})", &answered(Some("Anna"))), "2026-09-03 15:38 Anna (anna@example.test)");
    }

    #[test]
    fn a_sender_without_a_name_is_named_by_address() {
        assert_eq!(render("{name} / {sender}", &answered(None)), "anna@example.test / anna@example.test");
        assert_eq!(render("{name}", &answered(Some(""))), "anna@example.test");
    }

    #[test]
    fn doubled_braces_are_braces() {
        assert_eq!(render("{{{name}}} wrote", &answered(Some("Anna"))), "{Anna} wrote");
    }

    #[test]
    fn a_line_that_cannot_be_filled_is_refused() {
        assert!(check("{nmae} wrote:").is_err());
        assert!(check("{name wrote:").is_err());
        assert!(check("name} wrote:").is_err());
        assert!(check("{subject:%Y}").is_err());
        assert!(check("{date:%Q}").is_err());
        assert!(check("On {date:%A}, {sender} wrote:").is_ok());
    }
}

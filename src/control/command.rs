//! The vocabulary the socket answers, and what each word turns into.
//!
//! One request becomes a list of [`Step`]s the connection runs in order.
//! A step is either something for the window to do, a pause, or an answer
//! the socket produces on its own. Spelling a request out this way makes
//! the vocabulary testable without a window.
//!
//! Command names are written with dashes and read with either: a Ruby
//! script that reaches for `wait_for_start` gets the same command as a
//! shell line that types `wait-for-start`.

use std::time::Duration;

use crate::control::Action;

/// One entry of the vocabulary, for the usage text and for `help`.
pub struct Command {
    pub name: &'static str,
    pub args: &'static str,
    pub help: &'static str,
}

/// Every command the socket answers.
pub const COMMANDS: &[Command] = &[
    Command { name: "ping", args: "", help: "answer `pong` once the window is up" },
    Command { name: "status", args: "", help: "what the window is showing, as JSON" },
    Command { name: "wait", args: "<duration>", help: "pause the script (`120ms`, `2s`)" },
    Command { name: "help", args: "", help: "list the commands this build answers" },
    Command { name: "mcp", args: "<json>", help: "one JSON-RPC message for the MCP server" },
];

/// One thing a request does.
#[derive(Debug)]
pub enum Step {
    /// The window does this and says how it went.
    Perform(Action),
    /// The connection waits. The window is not held while it does.
    Sleep(Duration),
    /// The socket's own answer, without troubling the window.
    Answer(serde_json::Value),
}

/// Spells a command name one way: `wait_for_start`, `wait-for-start` and
/// `WAIT-FOR-START` are the same command.
pub fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace('_', "-")
}

/// Reads a pause that names its unit: `50ms`, `1.5s`, `2m`.
pub fn parse_duration(word: &str) -> Option<Duration> {
    let word = word.trim();
    let (number, scale) = if let Some(number) = word.strip_suffix("ms") {
        (number, 1e-3)
    } else if let Some(number) = word.strip_suffix('s') {
        (number, 1.0)
    } else {
        let number = word.strip_suffix('m')?;
        (number, 60.0)
    };
    seconds(number, scale)
}

/// The same, with the unit left off for milliseconds: `wait 250`.
pub fn parse_wait(word: &str) -> Option<Duration> {
    parse_duration(word).or_else(|| seconds(word.trim(), 1e-3))
}

fn seconds(number: &str, scale: f64) -> Option<Duration> {
    let value: f64 = number.trim().parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(Duration::from_secs_f64(value * scale))
}

/// The steps a request runs, or why it cannot.
pub fn plan(command: &str, args: &[String]) -> Result<Vec<Step>, String> {
    let name = normalize(command);
    match name.as_str() {
        "ping" => Ok(vec![Step::Perform(Action::Ping)]),
        "status" => Ok(vec![Step::Perform(Action::Status)]),
        "help" => Ok(vec![Step::Answer(help_json())]),
        "wait" => {
            let [word] = args else {
                return Err("wait takes one duration, e.g. `wait 250ms`".to_string());
            };
            let pause = parse_wait(word)
                .ok_or_else(|| format!("`{word}` is not a duration"))?;
            Ok(vec![Step::Sleep(pause)])
        }
        "mcp" => {
            let message = args.join(" ");
            let answer = crate::control::mcp::handle(&message);
            let mut steps = vec![Step::Answer(answer.reply)];
            // The store changed under the window, which shows it afresh and
            // hands the change to the server. It answers with nothing, so
            // the reply stays the server's.
            if answer.mail_changed {
                steps.push(Step::Perform(Action::MailChanged));
            }
            Ok(steps)
        }
        _ => Err(format!("no such command: {name}")),
    }
}

fn help_json() -> serde_json::Value {
    serde_json::Value::Array(
        COMMANDS
            .iter()
            .map(|command| {
                serde_json::json!({
                    "name": command.name,
                    "args": command.args,
                    "help": command.help,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_name_is_read_with_dashes_or_underscores() {
        assert_eq!(normalize("wait_for_start"), normalize("wait-for-start"));
        assert_eq!(normalize(" WAIT_FOR_START "), "wait-for-start");
    }

    #[test]
    fn a_duration_reads_its_unit() {
        assert_eq!(parse_duration("50ms"), Some(Duration::from_millis(50)));
        assert_eq!(parse_duration("1.5s"), Some(Duration::from_millis(1500)));
        assert_eq!(parse_duration("2m"), Some(Duration::from_secs(120)));
        assert_eq!(parse_duration("later"), None);
        assert_eq!(parse_duration("-5ms"), None);
        assert_eq!(parse_duration("250"), None);
        assert_eq!(parse_wait("250"), Some(Duration::from_millis(250)));
        assert_eq!(parse_wait("2s"), Some(Duration::from_secs(2)));
    }

    #[test]
    fn every_build_answers_the_reading_commands() {
        assert!(matches!(plan("ping", &[]).expect("plans")[..], [Step::Perform(Action::Ping)]));
        assert!(matches!(plan("status", &[]).expect("plans")[..], [Step::Perform(Action::Status)]));
        let steps = plan("wait", &["120ms".to_string()]).expect("plans");
        assert!(matches!(steps[..], [Step::Sleep(pause)] if pause == Duration::from_millis(120)));
    }

    #[test]
    fn a_wait_without_a_readable_duration_is_refused() {
        assert!(plan("wait", &[]).is_err());
        assert!(plan("wait", &["soon".to_string()]).is_err());
    }

    #[test]
    fn an_unknown_command_says_so() {
        let error = plan("fly", &[]).expect_err("no such command");
        assert!(error.contains("fly"), "{error}");
    }

    /// The vocabulary the usage text lists is the vocabulary the planner
    /// answers: a command added to one and not the other would be either
    /// undocumented or unusable.
    #[test]
    fn every_listed_command_is_one_the_planner_knows() {
        for command in COMMANDS {
            let error = plan(command.name, &[]).err().unwrap_or_default();
            assert!(
                !error.starts_with("no such command"),
                "{} is listed but not planned: {error}",
                command.name
            );
        }
    }
}

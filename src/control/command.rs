//! The vocabulary the socket answers, and what each word turns into.
//!
//! One request becomes a list of [`Step`]s the connection runs in order.
//! A step is either something for the window to do, a pause, or an answer
//! the socket produces on its own. Spelling a request out this way is what
//! lets `send-keys m 50ms n` be one request and still pause between the
//! two presses, and it makes the vocabulary testable without a window.
//!
//! Command names are written with dashes and read with either: a Ruby
//! script that reaches for `send_keys` gets the same command as a shell
//! line that types `send-keys`.

use std::time::Duration;

use crate::control::Action;

/// One entry of the vocabulary, for the usage text and for `help`.
pub struct Command {
    pub name: &'static str,
    pub args: &'static str,
    pub help: &'static str,
}

/// What every build answers.
pub const COMMANDS: &[Command] = &[
    Command { name: "ping", args: "", help: "answer `pong` once the window is up" },
    Command { name: "status", args: "", help: "what the window is showing, as JSON" },
    Command { name: "wait", args: "<duration>", help: "pause the script (`120ms`, `2s`)" },
    Command { name: "help", args: "", help: "list the commands this build answers" },
    Command { name: "mcp", args: "<json>", help: "one JSON-RPC message for the MCP server" },
];

/// What a demo build adds. Named here whatever the build, so a release
/// binary can say which build takes them, where a binary that had never
/// heard the words could only say they are not commands.
pub const DEMO_COMMANDS: &[Command] = &[
    Command {
        name: "send-keys",
        args: "<key|duration>...",
        help: "press keys in order, pausing where a duration appears",
    },
    Command {
        name: "send-keys-overlay",
        args: "<key|duration>...",
        help: "the same, with each press drawn on screen",
    },
    Command {
        name: "send-keys-quiet",
        args: "<key|duration>...",
        help: "the same, with nothing drawn, whatever `overlay` last said",
    },
    Command { name: "type", args: "<text>", help: "type text as fast as the window takes it" },
    Command {
        name: "type-natural",
        args: "<text> [wpm <n>]",
        help: "type text at a hand's rhythm, 160 words a minute unless told otherwise",
    },
    Command {
        name: "type-natural-overlay",
        args: "<text> [wpm <n>]",
        help: "the same, drawn on screen",
    },
    Command { name: "click", args: "<x> <y>", help: "click at a point in the window" },
    Command { name: "click-overlay", args: "<x> <y>", help: "the same, with the point marked" },
    Command { name: "move", args: "<x> <y>", help: "move the pointer without clicking" },
    Command { name: "scroll", args: "<dx> <dy>", help: "scroll the pane under the pointer" },
    Command { name: "screenshot", args: "<path>", help: "write the next frame to a PNG file" },
    Command {
        name: "video",
        args: "start <path> [fps <n>] | stop",
        help: "record the window to a file (30 fps unless told otherwise)",
    },
    Command {
        name: "overlay",
        args: "on|off",
        help: "whether presses and clicks are drawn unless an action says",
    },
];

/// Every command this build answers.
pub fn commands() -> Vec<&'static Command> {
    let mut all: Vec<&'static Command> = COMMANDS.iter().collect();
    if cfg!(demo) {
        all.extend(DEMO_COMMANDS.iter());
    }
    all
}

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

/// Spells a command name one way: `send_keys`, `send-keys` and `SEND-KEYS`
/// are the same command.
pub fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace('_', "-")
}

/// Reads a pause that names its unit: `50ms`, `1.5s`, `2m`.
///
/// The unit is required, because a key line is durations and keys side by
/// side and the digits are keys: in `send-keys m f 3` the `3` colours the
/// flag the two presses before it set, and reading it as three
/// milliseconds would swallow the press.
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

/// The same, for a word that is nothing but a pause. `wait 250` has no key
/// beside it to be confused with, so the unit a script spends its time in
/// can be left off.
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
        _ => demo_plan(&name, args),
    }
}

fn help_json() -> serde_json::Value {
    serde_json::Value::Array(
        commands()
            .into_iter()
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

/// What a command name that is none of the above means.
///
/// A release build knows the demo vocabulary by name, so a script run
/// against the wrong binary is told which binary it wanted, instead of
/// being told the command does not exist.
#[cfg(not(demo))]
fn demo_plan(name: &str, _args: &[String]) -> Result<Vec<Step>, String> {
    if DEMO_COMMANDS.iter().any(|command| command.name == name) {
        return Err(format!(
            "`{name}` works the window, which only a demo build does; build one with `task demo:build`"
        ));
    }
    Err(format!("no such command: {name}"))
}

#[cfg(demo)]
fn demo_plan(name: &str, args: &[String]) -> Result<Vec<Step>, String> {
    use crate::control::demo::{
        DemoAction, KeySpec, NATURAL_WPM, NamedKey, Overlay, typing_pause,
    };

    fn perform(action: DemoAction) -> Step {
        Step::Perform(Action::Demo(action))
    }

    fn point(name: &str, args: &[String]) -> Result<(f64, f64), String> {
        let [x, y] = args else {
            return Err(format!("{name} takes an x and a y, e.g. `{name} 420 180`"));
        };
        let read = |word: &String| {
            word.parse::<f64>().map_err(|_| format!("`{word}` is not a number"))
        };
        Ok((read(x)?, read(y)?))
    }

    // A key line is keys and pauses mixed: `m 50ms n` is two presses with
    // a rest between them. Only a word with a unit on it is a rest, so the
    // digit keys stay keys.
    fn keys(args: &[String], overlay: Overlay) -> Result<Vec<Step>, String> {
        if args.is_empty() {
            return Err("send-keys takes at least one key".to_string());
        }
        let mut steps = Vec::new();
        let mut presses: Vec<(KeySpec, Duration)> = Vec::new();
        for word in args {
            match parse_duration(word) {
                // A rest belongs to the press it follows, so the window
                // takes it without the socket coming back between the two.
                Some(pause) => match presses.last_mut() {
                    Some((_, rest)) => *rest += pause,
                    // A rest before the first press has no press to belong
                    // to, and is the connection's to take.
                    None => steps.push(Step::Sleep(pause)),
                },
                None => presses.push((KeySpec::parse(word)?, Duration::ZERO)),
            }
        }
        if !presses.is_empty() {
            steps.push(perform(DemoAction::Run { presses, overlay }));
        }
        Ok(steps)
    }

    // Text arrives as one quoted argument most of the time, but a line
    // written without quotes has been split on spaces by the shell and the
    // spaces are what is missing.
    fn typed(args: &[String], overlay: Overlay, natural: bool) -> Result<Vec<Step>, String> {
        let (args, wpm) = if natural { speed(args)? } else { (args, NATURAL_WPM) };
        let text = args.join(" ");
        if text.is_empty() {
            return Err("type takes the text to type".to_string());
        }
        let mut presses = Vec::new();
        for (index, c) in text.chars().enumerate() {
            let spec = match c {
                '\n' => KeySpec::named(NamedKey::Enter),
                '\t' => KeySpec::named(NamedKey::Tab),
                ' ' => KeySpec::named(NamedKey::Space),
                c => KeySpec::character(c),
            };
            let rest = if natural { typing_pause(c, index, wpm) } else { Duration::ZERO };
            presses.push((spec, rest));
        }
        Ok(vec![perform(DemoAction::Run { presses, overlay })])
    }

    // `type-natural "..." wpm 240` names the speed that line is typed at.
    // The two words come off the end, so a text of its own ending in the
    // word `wpm` and a number is the one line that has to be typed another
    // way; nothing else is taken for a speed.
    fn speed(args: &[String]) -> Result<(&[String], f64), String> {
        let Some(split) = args.len().checked_sub(2) else {
            return Ok((args, NATURAL_WPM));
        };
        let (head, tail) = args.split_at(split);
        if !tail[0].eq_ignore_ascii_case("wpm") {
            return Ok((args, NATURAL_WPM));
        }
        let wpm: f64 = tail[1].parse().map_err(|_| {
            format!("wpm takes a number of words a minute; `{}` is not one", tail[1])
        })?;
        if !(wpm.is_finite() && wpm > 0.0) {
            return Err("wpm must be above zero".to_string());
        }
        Ok((head, wpm))
    }

    fn video(args: &[String]) -> Result<Vec<Step>, String> {
        match args.first().map(String::as_str) {
            Some("stop") => Ok(vec![perform(DemoAction::RecordStop)]),
            Some("start") => {
                let path = args
                    .get(1)
                    .ok_or("video start takes the file to write, e.g. `video start demo.mp4`")?;
                let mut fps = 30_u32;
                let mut rest = &args[2..];
                while let Some(word) = rest.first() {
                    let word = word.trim_start_matches('-');
                    if word == "fps" {
                        let value = rest
                            .get(1)
                            .ok_or("`fps` takes a number of frames per second")?;
                        fps = value
                            .parse()
                            .map_err(|_| format!("`{value}` is not a frame rate"))?;
                        rest = &rest[2..];
                        continue;
                    }
                    // `video start demo.mp4 60` reads as a frame rate too.
                    match word.parse::<u32>() {
                        Ok(value) => {
                            fps = value;
                            rest = &rest[1..];
                        }
                        Err(_) => return Err(format!("video start does not take `{word}`")),
                    }
                }
                if !(1..=240).contains(&fps) {
                    return Err(format!("{fps} frames per second is outside 1 to 240"));
                }
                Ok(vec![perform(DemoAction::RecordStart { path: path.into(), fps })])
            }
            _ => Err("video takes `start <path> [fps <n>]` or `stop`".to_string()),
        }
    }

    match name {
        "send-keys" => keys(args, Overlay::Default),
        "send-keys-overlay" => keys(args, Overlay::On),
        // The one spelling that answers for itself. `send-keys` follows
        // whatever `overlay` last said, which is what a script wants until
        // the moment it wants the opposite: a folder name typed into a
        // picker is one press per letter, and marking those buries the
        // window under plates.
        "send-keys-quiet" => keys(args, Overlay::Off),
        "type" => typed(args, Overlay::Off, false),
        "type-natural" => typed(args, Overlay::Off, true),
        "type-natural-overlay" => typed(args, Overlay::On, true),
        "click" | "click-overlay" => {
            let (x, y) = point(name, args)?;
            let overlay = if name == "click" { Overlay::Default } else { Overlay::On };
            Ok(vec![perform(DemoAction::Click { x, y, overlay })])
        }
        "move" => {
            let (x, y) = point(name, args)?;
            Ok(vec![perform(DemoAction::Move { x, y })])
        }
        "scroll" => {
            let (dx, dy) = point(name, args)?;
            Ok(vec![perform(DemoAction::Scroll { dx, dy })])
        }
        "screenshot" => {
            let [path] = args else {
                return Err("screenshot takes the file to write".to_string());
            };
            Ok(vec![perform(DemoAction::Screenshot { path: path.into() })])
        }
        "video" => video(args),
        "overlay" => match args.first().map(String::as_str) {
            Some("on") => Ok(vec![perform(DemoAction::SetOverlay(true))]),
            Some("off") => Ok(vec![perform(DemoAction::SetOverlay(false))]),
            _ => Err("overlay takes `on` or `off`".to_string()),
        },
        _ => Err(format!("no such command: {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_name_is_read_with_dashes_or_underscores() {
        assert_eq!(normalize("send_keys"), normalize("send-keys"));
        assert_eq!(normalize(" SEND_KEYS "), "send-keys");
    }

    #[test]
    fn a_duration_reads_its_unit() {
        assert_eq!(parse_duration("50ms"), Some(Duration::from_millis(50)));
        assert_eq!(parse_duration("1.5s"), Some(Duration::from_millis(1500)));
        assert_eq!(parse_duration("2m"), Some(Duration::from_secs(120)));
        assert_eq!(parse_duration("later"), None);
        assert_eq!(parse_duration("-5ms"), None);
        // A bare number beside keys is a key.
        assert_eq!(parse_duration("250"), None);
        // Standing alone it is the unit a script spends its time in.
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
        for command in commands() {
            let error = plan(command.name, &[]).err().unwrap_or_default();
            assert!(
                !error.starts_with("no such command"),
                "{} is listed but not planned: {error}",
                command.name
            );
        }
    }

    #[cfg(not(demo))]
    #[test]
    fn a_release_build_names_the_build_that_works_the_window() {
        let error = plan("send_keys", &["m".to_string()]).expect_err("refused");
        assert!(error.contains("demo"), "{error}");
    }

    #[cfg(demo)]
    mod demo {
        use super::*;
        use crate::control::demo::{DemoAction, KeySpec, Overlay};

        fn actions(steps: &[Step]) -> Vec<&DemoAction> {
            steps
                .iter()
                .filter_map(|step| match step {
                    Step::Perform(Action::Demo(action)) => Some(action),
                    _ => None,
                })
                .collect()
        }

        fn pauses(steps: &[Step]) -> Vec<Duration> {
            steps
                .iter()
                .filter_map(|step| match step {
                    Step::Sleep(pause) => Some(*pause),
                    _ => None,
                })
                .collect()
        }

        fn words(line: &[&str]) -> Vec<String> {
            line.iter().map(|word| word.to_string()).collect()
        }

        // The presses of the one run a key or type line plans, each with
        // the rest the window takes after it.
        fn presses(steps: &[Step]) -> &[(KeySpec, Duration)] {
            match actions(steps).first().copied() {
                Some(DemoAction::Run { presses, .. }) => presses,
                other => panic!("a key line plans one run, not {other:?}"),
            }
        }

        fn rests(steps: &[Step]) -> Vec<Duration> {
            presses(steps).iter().map(|(_, rest)| *rest).collect()
        }

        fn overlay_of(steps: &[Step]) -> Overlay {
            match actions(steps).first().copied() {
                Some(DemoAction::Run { overlay, .. }) => *overlay,
                other => panic!("a key line plans one run, not {other:?}"),
            }
        }

        // One line is one run: the presses and the rests between them go
        // to the window together, so it works through them on its own
        // clock instead of being asked for one press at a time.
        #[test]
        fn a_key_line_mixes_presses_with_the_rests_between_them() {
            let steps = plan("send_keys", &words(&["m", "50ms", "n"])).expect("plans");
            assert_eq!(steps.len(), 1);
            assert_eq!(rests(&steps), [Duration::from_millis(50), Duration::ZERO]);
            assert!(pauses(&steps).is_empty(), "the connection takes no rest of its own");
        }

        // A rest written before the first press has no press to belong to.
        #[test]
        fn a_rest_ahead_of_the_first_press_is_the_connection_s() {
            let steps = plan("send_keys", &words(&["50ms", "m"])).expect("plans");
            assert_eq!(pauses(&steps), [Duration::from_millis(50)]);
            assert_eq!(presses(&steps).len(), 1);
        }

        /// A digit on a key line is the key with that digit on it. `m f 3`
        /// flags a message and colours the flag; read as a pause the `3`
        /// would leave the flag its default colour.
        #[test]
        fn a_digit_on_a_key_line_is_a_key() {
            let steps = plan("send_keys", &words(&["m", "f", "3"])).expect("plans");
            assert_eq!(presses(&steps).len(), 3);
            assert!(rests(&steps).iter().all(|rest| rest.is_zero()));
        }

        #[test]
        fn the_overlay_spelling_of_a_command_marks_what_it_does() {
            use crate::control::demo::Overlay;
            let plain = plan("send_keys", &words(&["m"])).expect("plans");
            let shown = plan("send_keys_overlay", &words(&["m"])).expect("plans");
            let quiet = plan("send_keys_quiet", &words(&["m"])).expect("plans");
            assert_eq!(overlay_of(&plain), Overlay::Default);
            assert_eq!(overlay_of(&shown), Overlay::On);
            assert_eq!(overlay_of(&quiet), Overlay::Off);
        }

        /// The quiet spelling is the only one that answers for itself:
        /// `overlay on` reaches the default spelling and not this one.
        #[test]
        fn a_quiet_press_stays_undrawn_under_a_standing_overlay() {
            let plain = plan("send_keys", &words(&["m"])).expect("plans");
            let quiet = plan("send_keys_quiet", &words(&["m"])).expect("plans");
            assert!(overlay_of(&plain).shown(true));
            assert!(!overlay_of(&quiet).shown(true));
        }

        #[test]
        fn typing_naturally_rests_between_characters_and_typing_plainly_does_not() {
            let natural = plan("type_natural", &words(&["hi"])).expect("plans");
            assert_eq!(presses(&natural).len(), 2);
            assert!(rests(&natural).iter().all(|rest| !rest.is_zero()));

            let plain = plan("type", &words(&["hi"])).expect("plans");
            assert_eq!(presses(&plain).len(), 2);
            assert!(rests(&plain).iter().all(|rest| rest.is_zero()));
        }

        #[test]
        fn a_natural_line_is_typed_at_the_speed_it_names() {
            let quoted = plan("type_natural", &words(&["hello there"])).expect("plans");
            let quick = plan("type_natural", &words(&["hello there", "wpm", "320"])).expect("plans");
            // The speed is not typed: both lines press the same keys.
            assert_eq!(presses(&quoted).len(), presses(&quick).len());
            let total = |steps: &[Step]| rests(steps).iter().sum::<Duration>();
            assert!(
                total(&quick) < total(&quoted),
                "{:?} against {:?}",
                total(&quick),
                total(&quoted)
            );
        }

        #[test]
        fn a_speed_that_is_not_a_number_is_refused_by_name() {
            let error = plan("type_natural", &words(&["hi", "wpm", "quickly"])).expect_err("refused");
            assert!(error.contains("quickly"), "{error}");
            assert!(plan("type_natural", &words(&["hi", "wpm", "0"])).is_err());
        }

        // Only the two words at the end are a speed. A line that ends in
        // the word `wpm` alone is text like any other.
        #[test]
        fn text_that_names_no_speed_is_typed_whole() {
            let steps = plan("type_natural", &words(&["read the wpm"])).expect("plans");
            assert_eq!(presses(&steps).len(), "read the wpm".chars().count());
        }

        #[test]
        fn typed_words_split_by_the_shell_keep_the_spaces_between_them() {
            let steps = plan("type", &words(&["you@example.com", "please"])).expect("plans");
            assert_eq!(presses(&steps).len(), "you@example.com please".chars().count());
        }

        #[test]
        fn a_recording_takes_its_frame_rate_however_it_is_written() {
            for line in [
                words(&["start", "demo.mp4", "fps", "60"]),
                words(&["start", "demo.mp4", "--fps", "60"]),
                words(&["start", "demo.mp4", "60"]),
            ] {
                let steps = plan("video", &line).expect("plans");
                assert!(matches!(
                    actions(&steps)[0],
                    DemoAction::RecordStart { fps: 60, .. }
                ));
            }
            // Left unsaid, a recording runs at the rate a demo is watched at.
            let steps = plan("video", &words(&["start", "demo.mp4"])).expect("plans");
            assert!(matches!(actions(&steps)[0], DemoAction::RecordStart { fps: 30, .. }));
            assert!(plan("video", &words(&["start", "demo.mp4", "fps", "900"])).is_err());
        }

        #[test]
        fn a_click_needs_both_of_its_numbers() {
            let steps = plan("click", &words(&["420", "180.5"])).expect("plans");
            assert!(matches!(actions(&steps)[0], DemoAction::Click { x: 420.0, y: 180.5, .. }));
            assert!(plan("click", &words(&["420"])).is_err());
            assert!(plan("click", &words(&["left", "180"])).is_err());
        }
    }
}

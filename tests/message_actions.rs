//! Message actions end to end: a program reads the message on stdin and
//! answers with the buttons to offer.
//!
//! The programs here are shell scripts written into a temporary directory,
//! so nothing has to be built and no environment variable is changed. The
//! runner takes the actions directory as an argument, which is what makes
//! that possible.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use inboxctl::rules::message_actions::{
    run_actions, ActionRequest, Address, Attachment, MessageActions, Span,
};

/// A directory of action programs, removed when the test ends.
struct Actions {
    dir: PathBuf,
}

impl Actions {
    fn new(name: &str) -> Actions {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-actions-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("actions directory");
        Actions { dir }
    }

    /// Writes a runnable program, or one left without its exec bit when
    /// `executable` is false.
    fn program(&self, name: &str, script: &str, executable: bool) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("write program");
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        path
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn never() -> impl Fn() -> bool + Sync {
    || false
}

fn request() -> ActionRequest {
    ActionRequest {
        id: 48213,
        from: Address {
            name: Some("GitHub".to_string()),
            addr: "notifications@github.com".to_string(),
        },
        to: vec![Address { name: None, addr: "me@example.com".to_string() }],
        cc: Vec::new(),
        subject: "Run failed: Coverage - main".to_string(),
        date: "2026-09-07T17:00:07+02:00".to_string(),
        account: "Fastmail".to_string(),
        folder: Some("Fastmail/Github".to_string()),
        tags: vec!["ci".to_string()],
        flags: vec!["seen".to_string()],
        headers: [("list-id".to_string(), "github".to_string())].into_iter().collect(),
        body_text: "actions/runs/34135296307".to_string(),
        attachments: vec![Attachment {
            name: "log.txt".to_string(),
            mime_type: "text/plain".to_string(),
            size: 4211,
        }],
    }
}

fn ran(names: &[&str], actions: &Actions) -> MessageActions {
    let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    run_actions(&names, actions.path(), &request(), &never())
}

#[test]
fn the_program_reads_the_message_and_its_answer_becomes_the_buttons() {
    let actions = Actions::new("round-trip");
    let seen = actions.path().join("seen.json");
    actions.program(
        "github-ci",
        &format!(
            "cat > {}\n\
             echo '{{\"buttons\":[{{\"label\":\"Retry\",\"command\":\"gh run rerun 341\"}}],\
             \"body\":[\"coverage failed\"]}}'",
            seen.display()
        ),
        true,
    );

    let out = ran(&["github-ci"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert_eq!(out.buttons.len(), 1);
    assert_eq!(out.buttons[0].label, "Retry");
    assert_eq!(out.buttons[0].command, "gh run rerun 341");
    assert_eq!(out.body.len(), 1);
    assert_eq!(out.body[0].text(), "coverage failed");

    // The other direction: what the program was handed.
    let written = std::fs::read_to_string(&seen).expect("the program read stdin");
    let sent: serde_json::Value = serde_json::from_str(&written).expect("valid JSON reached it");
    assert_eq!(sent["id"], 48213);
    assert_eq!(sent["from"]["addr"], "notifications@github.com");
    assert_eq!(sent["subject"], "Run failed: Coverage - main");
    assert_eq!(sent["folder"], "Fastmail/Github");
    assert_eq!(sent["tags"][0], "ci");
    assert_eq!(sent["headers"]["list-id"], "github");
    assert_eq!(sent["attachments"][0]["name"], "log.txt");
    assert_eq!(sent["attachments"][0]["size"], 4211);
    assert!(sent["body_text"].as_str().unwrap().contains("34135296307"));
}

#[test]
fn a_program_named_by_an_absolute_path_runs_from_anywhere() {
    let actions = Actions::new("absolute");
    let program = actions.program("triage", "echo '{\"body\":[\"reached\"]}'", true);

    // Asked against a directory the program does not live in.
    let names = vec![program.to_string_lossy().to_string()];
    let out = run_actions(&names, Path::new("/"), &request(), &never());
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert_eq!(out.body[0].text(), "reached");
}

#[test]
fn a_failing_program_says_why_and_leaves_the_others_working() {
    let actions = Actions::new("one-fails");
    actions.program("broken", "echo 'the token expired' >&2; exit 7", true);
    actions.program("working", "echo '{\"buttons\":[{\"label\":\"Open\",\"command\":\"open x\"}]}'", true);

    let out = ran(&["broken", "working"], &actions);
    assert_eq!(out.notes.len(), 1, "{:?}", out.notes);
    assert!(out.notes[0].contains("broken"), "the note names the program: {}", out.notes[0]);
    assert!(
        out.notes[0].contains("the token expired"),
        "the note carries the program's own complaint: {}",
        out.notes[0]
    );
    assert_eq!(out.buttons.len(), 1, "the second program still contributed");
    assert_eq!(out.buttons[0].label, "Open");
}

#[test]
fn an_answer_that_is_not_json_is_reported_rather_than_ignored() {
    let actions = Actions::new("not-json");
    actions.program("chatty", "echo hello there", true);

    let out = ran(&["chatty"], &actions);
    assert!(out.buttons.is_empty());
    assert_eq!(out.notes.len(), 1);
    assert!(out.notes[0].contains("chatty"), "{}", out.notes[0]);
}

#[test]
fn a_missing_program_and_one_left_unrunnable_each_say_so() {
    let actions = Actions::new("unrunnable");
    actions.program("forgot-chmod", "echo '{}'", false);

    let missing = ran(&["no-such-program"], &actions);
    assert_eq!(missing.notes.len(), 1);
    assert!(missing.notes[0].contains("no such program"), "{}", missing.notes[0]);

    let unrunnable = ran(&["forgot-chmod"], &actions);
    assert_eq!(unrunnable.notes.len(), 1);
    assert!(
        unrunnable.notes[0].contains("not executable"),
        "a script saved without chmod +x is the usual mistake: {}",
        unrunnable.notes[0]
    );
}

#[test]
fn a_program_that_offers_nothing_leaves_no_trace() {
    let actions = Actions::new("nothing");
    actions.program("quiet", "echo '{}'", true);
    actions.program("silent", "true", true);

    let out = ran(&["quiet", "silent"], &actions);
    assert!(out.is_empty(), "{out:?}");
}

#[test]
fn several_programs_contribute_in_the_order_the_rules_named_them() {
    let actions = Actions::new("order");
    actions.program("first", "echo '{\"buttons\":[{\"label\":\"A\",\"command\":\"a\"}],\"body\":[\"one\"]}'", true);
    actions.program("second", "echo '{\"buttons\":[{\"label\":\"B\",\"command\":\"b\"}],\"body\":[\"two\"]}'", true);

    let out = ran(&["first", "second"], &actions);
    let labels: Vec<&str> = out.buttons.iter().map(|button| button.label.as_str()).collect();
    assert_eq!(labels, vec!["A", "B"]);
    let whole: String = out.body.iter().map(Span::text).collect();
    assert_eq!(whole, "onetwo");
}

#[test]
fn a_program_that_hangs_is_given_up_on_when_the_reader_moves() {
    let actions = Actions::new("cancel");
    actions.program("slow", "sleep 60", true);

    let started = std::time::Instant::now();
    let names = vec!["slow".to_string()];
    let cancel = || true;
    let out = run_actions(&names, actions.path(), &request(), &cancel);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "waited {:?}",
        started.elapsed()
    );
    assert!(out.buttons.is_empty());
}

#[test]
fn a_block_is_a_flat_stream_of_runs_and_its_newlines_are_the_lines() {
    let actions = Actions::new("colored");
    actions.program(
        "styled",
        // %s so the shell hands the backslash-n to the JSON rather than
        // turning it into a real newline inside the string.
        "printf '%s\\n' '{\"body\":[\"a plain line\\n\",\
         {\"text\":\"hello\",\"color\":\"red\"},\
         \" \",\
         {\"text\":\"world\",\"color\":\"blue\",\"bold\":true}]}'",
        true,
    );

    let out = ran(&["styled"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    let whole: String = out.body.iter().map(Span::text).collect();
    assert_eq!(whole, "a plain line\nhello world", "the runs join into the block");

    assert_eq!(out.body.len(), 4, "one run per piece, whatever line it lands on");
    assert_eq!(out.body[0].color(), None);
    assert!(out.body[1].color().is_some());
    assert_eq!(out.body[2].text(), " ");
    assert_eq!(out.body[2].color(), None, "a bare string asks for nothing");
    assert!(out.body[3].bold());
    assert_ne!(out.body[1].color(), out.body[3].color(), "two colors on one line");
}

#[test]
fn a_program_may_color_by_printing_escapes_instead_of_building_objects() {
    let actions = Actions::new("escapes");
    // The program writes the escape as JSON; printing a real one works
    // the same, which is what a tool run behind a button does.
    actions.program(
        "ansi",
        "printf '%s\\n' '{\"body\":\"\\u001b[31mFAIL\\u001b[0m test_foo\"}'",
        true,
    );

    let out = ran(&["ansi"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    let whole: String = out.body.iter().map(Span::text).collect();
    assert_eq!(whole, "FAIL test_foo", "the escapes are read, never drawn");
    assert!(out.body[0].color().is_some());
    assert_eq!(out.body[1].color(), None);
}

#[test]
fn a_nested_list_is_refused_because_the_block_has_one_level() {
    let actions = Actions::new("nested");
    actions.program("nested", "echo '{\"body\":[[\"x\"]]}'", true);

    let out = ran(&["nested"], &actions);
    assert!(out.body.is_empty());
    assert_eq!(out.notes.len(), 1);
    assert!(out.notes[0].contains("a run is a string or an object"), "{}", out.notes[0]);
}

#[test]
fn a_program_may_answer_with_the_block_as_one_string() {
    let actions = Actions::new("one-string");
    // %s so the shell hands the backslash-n to the JSON, rather than
    // printf turning it into a real newline inside the string.
    actions.program("chatty", "printf '%s\\n' '{\"body\":\"first\\nsecond\"}'", true);

    let out = ran(&["chatty"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    let whole: String = out.body.iter().map(Span::text).collect();
    assert_eq!(whole, "first\nsecond", "the newline makes the second line");
}

/// The example program shipped in `dev/actions/` has to answer something
/// this release can read, or it teaches the shape wrong.
#[test]
fn the_shipped_example_answers_something_this_release_understands() {
    let program = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dev/actions/github-ci");
    if !program.is_file() {
        return;
    }
    let mut message = request();
    message.body_text =
        "see https://github.com/example/widgets-api-go/actions/runs/34135296307\n\
         Measure and record coverage failed"
            .to_string();
    let names = vec![program.to_string_lossy().to_string()];
    let out = run_actions(&names, std::path::Path::new("/"), &message, &never());

    assert!(out.notes.is_empty(), "the example parses: {:?}", out.notes);
    assert_eq!(out.buttons.len(), 3);
    assert!(out.buttons[0].command.contains("34135296307"));
    assert!(!out.body.is_empty());
    assert!(
        out.body.iter().any(Span::bold),
        "the example shows a bold run"
    );
}

// ------------------------------------------------------- codes

#[test]
fn a_program_may_answer_with_the_code_it_read_out_of_the_message() {
    let actions = Actions::new("code");
    actions.program("otp", "echo '{\"code\":\"481923\"}'", true);

    let out = ran(&["otp"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert_eq!(out.codes.len(), 1);
    assert_eq!(out.codes[0].value, "481923");
    assert_eq!(out.codes[0].domain, None, "unbound unless the program says otherwise");
    assert!(out.buttons.is_empty(), "a code is not a button");
}

#[test]
fn a_code_may_name_the_site_it_signs_into() {
    let actions = Actions::new("code-domain");
    actions.program(
        "otp",
        "echo '{\"code\":{\"value\":\" 481923 \",\"domain\":\"@Example.COM\"}}'",
        true,
    );

    let out = ran(&["otp"], &actions);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert_eq!(out.codes[0].value, "481923", "the surrounding space is not the code");
    assert_eq!(
        out.codes[0].domain.as_deref(),
        Some("example.com"),
        "the site is the one the system matches, however it was written"
    );
}

#[test]
fn a_code_and_a_block_travel_in_one_answer() {
    let actions = Actions::new("code-and-block");
    actions.program("otp", "echo '{\"code\":\"481923\",\"body\":\"code 481923\"}'", true);

    let out = ran(&["otp"], &actions);
    assert_eq!(out.codes.len(), 1);
    let whole: String = out.body.iter().map(Span::text).collect();
    assert_eq!(whole, "code 481923", "the reader who opens it sees it too");
}

#[test]
fn a_program_that_reads_out_more_than_a_code_is_told_so() {
    let actions = Actions::new("code-too-much");
    let sentence = "x".repeat(40);
    actions.program("long", &format!("echo '{{\"code\":\"{sentence}\"}}'"), true);
    actions.program("empty", "echo '{\"code\":\"   \"}'", true);
    actions.program("lines", "printf '{\"code\":\"12\\\\n34\"}\\n'", true);

    let out = ran(&["long", "empty", "lines"], &actions);
    assert!(out.codes.is_empty(), "nothing here is a code: {:?}", out.codes);
    assert_eq!(out.notes.len(), 3, "each program is told what was wrong: {:?}", out.notes);
    assert!(out.notes.iter().all(|note| note.contains("action `")), "{:?}", out.notes);
}

#[test]
fn a_site_that_is_not_one_is_refused_rather_than_offered_everywhere() {
    let actions = Actions::new("code-bad-domain");
    actions.program(
        "otp",
        "echo '{\"code\":{\"value\":\"481923\",\"domain\":\"the bank\"}}'",
        true,
    );

    let out = ran(&["otp"], &actions);
    assert!(out.codes.is_empty(), "a code nobody can bind is not handed over");
    assert_eq!(out.notes.len(), 1, "{:?}", out.notes);
}

#[test]
fn a_code_written_as_the_wrong_shape_is_reported_like_any_other_nonsense() {
    let actions = Actions::new("code-shape");
    actions.program("number", "echo '{\"code\":481923}'", true);
    actions.program("valueless", "echo '{\"code\":{\"domain\":\"example.com\"}}'", true);

    let out = ran(&["number", "valueless"], &actions);
    assert!(out.codes.is_empty());
    assert_eq!(out.notes.len(), 2, "{:?}", out.notes);
}

#[test]
fn the_shipped_code_example_finds_the_code_and_binds_it_to_the_sender() {
    let program =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dev/actions/verification-code");
    if !program.is_file() {
        return;
    }
    let mut message = request();
    message.from.addr = "no-reply@accounts.example.net".to_string();
    message.subject = "Your verification code".to_string();
    message.body_text = "Use code 481923 to sign in. It expires in 10 minutes.".to_string();
    let names = vec![program.to_string_lossy().to_string()];
    let out = run_actions(&names, std::path::Path::new("/"), &message, &never());

    assert!(out.notes.is_empty(), "the example parses: {:?}", out.notes);
    assert_eq!(out.codes.len(), 1);
    assert_eq!(out.codes[0].value, "481923");
    assert_eq!(out.codes[0].domain.as_deref(), Some("accounts.example.net"));
}

#[test]
fn the_shipped_code_example_declines_a_message_with_no_code_in_it() {
    let program =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dev/actions/verification-code");
    if !program.is_file() {
        return;
    }
    let mut message = request();
    message.subject = "Your order".to_string();
    message.body_text = "Thanks for shopping with us.".to_string();
    let names = vec![program.to_string_lossy().to_string()];
    let out = run_actions(&names, std::path::Path::new("/"), &message, &never());

    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert!(out.codes.is_empty(), "nothing to offer a browser");
}

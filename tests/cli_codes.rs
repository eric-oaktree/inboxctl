//! `inboxctl-cli codes` against a store built here: the detector's
//! reading of stored mail, printed without touching the store.

use std::path::{Path, PathBuf};
use std::process::Command;

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("inboxctl-cli-codes-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        Scratch { dir }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("mail.db")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn message(uid: u32, subject: &str, body: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + i64::from(uid),
        from_name: None,
        from_addr: "no-reply@example.com".to_string(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: subject.to_string(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![],
        body: format!("Subject: {subject}\r\n\r\n{body}").into_bytes(),
        body_text: body.to_string(),
        attachments: vec![],
    }
}

/// A store with one sign-in message and one receipt; their ids, in that
/// order.
fn store_at(db: &Path) -> (i64, i64) {
    let mut store = EmailStore::open(db).expect("open store");
    store
        .upsert_messages(&[
            message(1, "Sign in", "Your verification code is 481923."),
            message(2, "Your order", "Order 58812340, total $45.20."),
        ])
        .expect("store messages");
    let rows = store.list_recent(10).expect("rows");
    let id_of = |subject: &str| rows.iter().find(|row| row.subject == subject).expect("row").id;
    (id_of("Sign in"), id_of("Your order"))
}

fn run(scratch: &Scratch, words: &[&str]) -> (String, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_inboxctl-cli"))
        .arg("--db")
        .arg(scratch.db())
        .args(words)
        .env("XDG_CONFIG_HOME", &scratch.dir)
        .env("XDG_DATA_HOME", &scratch.dir)
        .output()
        .expect("run inboxctl-cli");
    (String::from_utf8_lossy(&output.stdout).into_owned(), output.status.success())
}

fn line_for(stdout: &str, id: i64) -> Option<&str> {
    stdout.lines().find(|line| line.split_whitespace().next() == Some(&id.to_string()))
}

#[test]
fn every_message_gets_a_line_saying_what_was_found() {
    let scratch = Scratch::new("all");
    let (signin, receipt) = store_at(&scratch.db());

    let (stdout, ok) = run(&scratch, &["codes"]);
    assert!(ok);
    assert!(line_for(&stdout, signin).expect("sign-in line").contains("481923"));
    // id, date, time, then what was found.
    let receipt_line = line_for(&stdout, receipt).expect("receipt line");
    assert_eq!(receipt_line.split_whitespace().nth(3), Some("-"), "{receipt_line}");
}

#[test]
fn misses_leaves_out_the_messages_a_code_was_found_in() {
    let scratch = Scratch::new("misses");
    let (signin, receipt) = store_at(&scratch.db());

    let (stdout, ok) = run(&scratch, &["codes", "--misses"]);
    assert!(ok);
    assert!(line_for(&stdout, signin).is_none(), "{stdout}");
    assert!(line_for(&stdout, receipt).is_some(), "{stdout}");
}

#[test]
fn explain_on_one_id_lists_its_candidates_with_scores() {
    let scratch = Scratch::new("explain");
    let (signin, receipt) = store_at(&scratch.db());

    let (stdout, ok) = run(&scratch, &["codes", &signin.to_string(), "--explain"]);
    assert!(ok);
    assert!(line_for(&stdout, receipt).is_none(), "only the named message: {stdout}");
    let candidate = stdout
        .lines()
        .skip(1)
        .find(|line| line.trim_start().starts_with("481923"))
        .expect("the code is listed as a candidate");
    let score: i32 = candidate.split_whitespace().nth(1).expect("score").parse().expect("a number");
    assert!(score >= inboxctl::content::code_detect::THRESHOLD, "{candidate}");
}

#[test]
fn the_store_is_left_as_it_was() {
    let scratch = Scratch::new("read-only");
    store_at(&scratch.db());
    let before = std::fs::read(scratch.db()).expect("store bytes");

    let (_, ok) = run(&scratch, &["codes", "--explain"]);
    assert!(ok);
    assert_eq!(std::fs::read(scratch.db()).expect("store bytes"), before);
}

//! Credentials cached on disk are readable only with the installation
//! identifier that wrote them.

use inboxctl::settings::credential_cache::{forget_in, load_from, save_in};
use inboxctl::installation::id_in;
use std::path::PathBuf;

const COMMAND: &str = "security find-generic-password -s inboxctl -w";

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("inboxctl-cred-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn entry_path(dir: &PathBuf) -> PathBuf {
    let entry = std::fs::read_dir(dir)
        .expect("read entries dir")
        .next()
        .expect("one entry")
        .expect("entry");
    entry.path()
}

#[test]
fn a_saved_credential_comes_back_under_the_same_identifier() {
    let dir = temp_dir("roundtrip");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "hunter2 — päss").expect("save");
    assert_eq!(load_from(&entries, &id, COMMAND).as_deref(), Some("hunter2 — päss"));
}

#[test]
fn the_stored_entry_is_not_the_plaintext() {
    let dir = temp_dir("ciphertext");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    let password = "a password longer than one keystream block";
    save_in(&entries, &id, COMMAND, password).expect("save");
    let bytes = std::fs::read(entry_path(&entries)).expect("read entry");
    assert!(
        !bytes.windows(password.len()).any(|window| window == password.as_bytes()),
        "the password is on disk in the clear"
    );
}

#[test]
fn another_installation_identifier_reads_nothing() {
    let dir = temp_dir("other-id");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "hunter2").expect("save");

    let elsewhere = temp_dir("other-id-elsewhere");
    let other = id_in(&elsewhere).expect("identifier");
    assert_ne!(other, id);
    assert_eq!(load_from(&entries, &other, COMMAND), None);
}

#[test]
fn a_credential_saved_for_one_command_is_not_read_for_another() {
    let dir = temp_dir("other-command");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "hunter2").expect("save");
    assert_eq!(load_from(&entries, &id, "pass show mail/work"), None);
}

#[test]
fn an_edited_entry_reads_nothing() {
    let dir = temp_dir("tampered");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "hunter2").expect("save");

    let path = entry_path(&entries);
    let mut bytes = std::fs::read(&path).expect("read entry");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&path, &bytes).expect("write entry");
    assert_eq!(load_from(&entries, &id, COMMAND), None);
}

#[test]
fn a_saved_credential_replaces_the_previous_one() {
    let dir = temp_dir("replace");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "old").expect("save");
    save_in(&entries, &id, COMMAND, "new").expect("save again");
    assert_eq!(load_from(&entries, &id, COMMAND).as_deref(), Some("new"));
}

/// A password the Connection Wizard collected is kept under the connection
/// it logs into: renaming the account leaves it readable, and pointing the
/// account at another host asks again.
#[test]
fn a_stored_password_is_keyed_by_the_connection_it_opens() {
    use inboxctl::content::email::{AuthMethod, ConnectionSecurity, Protocol, ServerConfig};

    let server = ServerConfig {
        protocol: Protocol::Imap,
        host: "imap.example.com".into(),
        port: 993,
        security: ConnectionSecurity::Tls,
        username: "jane@example.com".into(),
        auth: AuthMethod::Password,
    };
    let dir = temp_dir("stored-password");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, &server.stored_password_key(), "hunter2").expect("save");
    assert_eq!(
        load_from(&entries, &id, &server.stored_password_key()).as_deref(),
        Some("hunter2")
    );

    let moved = ServerConfig { host: "imap.example.net".into(), ..server.clone() };
    assert_ne!(moved.stored_password_key(), server.stored_password_key());
    assert_eq!(load_from(&entries, &id, &moved.stored_password_key()), None);

    // The outgoing server of the same account is a connection of its own.
    let outgoing = ServerConfig {
        protocol: Protocol::Smtp,
        port: 587,
        security: ConnectionSecurity::StartTls,
        ..server.clone()
    };
    assert_ne!(outgoing.stored_password_key(), server.stored_password_key());
}
#[test]
fn a_forgotten_credential_is_gone_and_forgetting_it_twice_is_not_an_error() {
    let dir = temp_dir("forget");
    let id = id_in(&dir).expect("identifier");
    let entries = dir.join("credentials");
    save_in(&entries, &id, COMMAND, "hunter2").expect("save");
    assert_eq!(load_from(&entries, &id, COMMAND).as_deref(), Some("hunter2"));
    forget_in(&entries, COMMAND).expect("forget");
    assert_eq!(load_from(&entries, &id, COMMAND), None);
    forget_in(&entries, COMMAND).expect("forgetting what is already gone");
}


//! How a server block is read and what makes one refusable.
//!
//! The shapes an older config file wrote are read here beside the ones this
//! version adds, because the older shapes must keep working: a file nobody
//! has edited since the release before OAuth existed still opens.

use inboxctl::settings::config::Config;
use inboxctl::content::email::{AuthMethod, ConnectionSecurity, Protocol, ServerConfig, ServerRole};

fn server(auth: &str) -> ServerConfig {
    let toml = format!(
        "protocol = \"imap\"\nhost = \"imap.example.com\"\nport = 993\n\
         security = \"tls\"\nusername = \"jane@example.com\"\nauth = {auth}\n"
    );
    toml::from_str(&toml).expect("a server block")
}

fn try_server(toml: &str) -> Result<ServerConfig, toml::de::Error> {
    toml::from_str(toml)
}

#[test]
fn a_stored_password_is_read_as_one() {
    assert_eq!(server("\"password\"").auth, AuthMethod::Password);
}

#[test]
fn a_password_command_is_read_as_one() {
    let auth = server("{ password_command = \"pass show mail\" }").auth;
    assert_eq!(auth, AuthMethod::PasswordCommand("pass show mail".into()));
}

#[test]
fn an_oauth_table_carries_the_client_registration() {
    let auth = server(
        "{ oauth2 = { provider = \"google\", client_id = \"abc\", client_secret = \"shh\" } }",
    )
    .auth;
    let oauth = auth.oauth2().expect("an oauth block");
    assert_eq!(oauth.client_id, "abc");
    assert_eq!(oauth.provider.as_deref(), Some("google"));
    assert_eq!(oauth.client_secret().expect("a secret").as_deref(), Some("shh"));
}

#[test]
fn the_bare_word_oauth2_is_an_oauth_account_too() {
    assert!(server("\"oauth2\"").auth.oauth2().is_some());
}

#[test]
fn an_unknown_key_in_the_oauth_table_is_refused_by_name() {
    let error = try_server(
        "protocol = \"imap\"\nhost = \"h\"\nport = 993\nsecurity = \"tls\"\n\
         username = \"u\"\nauth = { oauth2 = { client_id = \"a\", clientid = \"b\" } }\n",
    )
    .expect_err("a misspelled key");
    assert!(error.to_string().contains("clientid"), "{error}");
}

#[test]
fn an_unknown_auth_table_key_is_refused_by_name() {
    let error = try_server(
        "protocol = \"imap\"\nhost = \"h\"\nport = 993\nsecurity = \"tls\"\n\
         username = \"u\"\nauth = { token_command = \"x\" }\n",
    )
    .expect_err("an unknown key");
    assert!(error.to_string().contains("token_command"), "{error}");
}

#[test]
fn a_working_imap_block_is_accepted() {
    assert_eq!(server("\"password\"").validate(ServerRole::Incoming), Ok(()));
}

#[test]
fn an_outgoing_protocol_on_the_incoming_half_is_refused() {
    let mut config = server("\"password\"");
    config.protocol = Protocol::Smtp;
    let error = config.validate(ServerRole::Incoming).expect_err("smtp does not fetch");
    assert!(error.contains("incoming.protocol"), "{error}");
    assert!(error.contains("imap"), "{error}");
}

#[test]
fn pop3_is_an_incoming_protocol_and_never_an_outgoing_one() {
    let mut config = server("\"password\"");
    config.protocol = Protocol::Pop3;
    config.port = 995;
    assert_eq!(config.validate(ServerRole::Incoming), Ok(()));
    let error = config.validate(ServerRole::Outgoing).expect_err("pop3 does not submit");
    assert!(error.contains("outgoing.protocol"), "{error}");
    assert!(error.contains("smtp"), "{error}");
}

#[test]
fn pop3_is_fetched_over_an_upgraded_connection_as_well_as_a_secured_one() {
    let mut config = server("\"password\"");
    config.protocol = Protocol::Pop3;
    config.port = 110;
    config.security = ConnectionSecurity::StartTls;
    assert_eq!(config.validate(ServerRole::Incoming), Ok(()));
}

#[test]
fn imap_accepts_starttls_but_refuses_plaintext() {
    let mut config = server("\"password\"");
    config.port = 143;
    config.security = ConnectionSecurity::StartTls;
    assert_eq!(config.validate(ServerRole::Incoming), Ok(()));
    config.security = ConnectionSecurity::None;
    let error = config.validate(ServerRole::Incoming).expect_err("plain imap");
    assert!(error.contains("security"), "{error}");
}

#[test]
fn a_port_of_zero_is_refused() {
    let mut config = server("\"password\"");
    config.port = 0;
    assert!(config.validate(ServerRole::Incoming).is_err());
}

#[test]
fn a_password_login_without_a_username_is_refused() {
    let mut config = server("\"password\"");
    config.username = String::new();
    let error = config.validate(ServerRole::Incoming).expect_err("nobody to log in as");
    assert!(error.contains("username"), "{error}");
}

#[test]
fn a_jmap_block_may_leave_the_username_empty_for_a_bearer_token() {
    let mut config = server("{ password_command = \"pass show token\" }");
    config.protocol = Protocol::Jmap;
    config.host = "api.fastmail.com".into();
    config.port = 443;
    config.username = String::new();
    assert_eq!(config.validate(ServerRole::Incoming), Ok(()));
}

#[test]
fn a_mechanism_inboxctl_does_not_speak_is_refused_by_name() {
    let mut config = server("\"password\"");
    config.auth = AuthMethod::Other("gssapi".into());
    let error = config.validate(ServerRole::Incoming).expect_err("no gssapi");
    assert!(error.contains("gssapi"), "{error}");
}

#[test]
fn an_oauth_block_without_a_client_id_is_refused() {
    let error = server("{ oauth2 = { provider = \"google\" } }")
        .validate(ServerRole::Incoming)
        .expect_err("no registration");
    assert!(error.contains("client_id"), "{error}");
    assert!(error.contains("incoming"), "{error}");
}

#[test]
fn an_oauth_block_on_an_unknown_host_needs_its_own_endpoints() {
    let refused = server("{ oauth2 = { client_id = \"abc\" } }");
    assert!(refused.validate(ServerRole::Incoming).is_err());
    let described = server(
        "{ oauth2 = { client_id = \"abc\", auth_url = \"https://a.test/a\", \
         token_url = \"https://a.test/t\", scopes = [\"mail\"] } }",
    );
    assert_eq!(described.validate(ServerRole::Incoming), Ok(()));
}

#[test]
fn a_gmail_oauth_block_needs_nothing_but_the_registration() {
    let mut config = server("{ oauth2 = { client_id = \"abc\" } }");
    config.host = "imap.gmail.com".into();
    assert_eq!(config.validate(ServerRole::Incoming), Ok(()));
}

#[test]
fn a_token_is_not_sent_over_an_unencrypted_submission() {
    let mut config = server("{ oauth2 = { client_id = \"abc\" } }");
    config.protocol = Protocol::Smtp;
    config.host = "smtp.gmail.com".into();
    config.port = 587;
    config.security = ConnectionSecurity::None;
    let error = config.validate(ServerRole::Outgoing).expect_err("cleartext token");
    assert!(error.contains("unencrypted"), "{error}");
    config.security = ConnectionSecurity::StartTls;
    assert_eq!(config.validate(ServerRole::Outgoing), Ok(()));
}

/// The file a reader wrote before any of this existed. It must load
/// unchanged, and it must produce the same account it always did.
const PASSWORD_ACCOUNT: &str = r#"
[[accounts]]
name = "Personal"
email_address = "jane@example.com"

[accounts.incoming]
protocol = "imap"
host = "imap.example.com"
port = 993
security = "tls"
username = "jane@example.com"
auth = { password_command = "pass show mail/example" }

[accounts.outgoing]
protocol = "smtp"
host = "smtp.example.com"
port = 587
security = "start_tls"
username = "jane@example.com"
auth = { password_command = "pass show mail/example" }
"#;

#[test]
fn a_config_written_before_oauth_existed_still_loads() {
    let config = Config::from_user_toml(PASSWORD_ACCOUNT).expect("an older file");
    let account = &config.accounts[0];
    assert_eq!(
        account.incoming.auth,
        AuthMethod::PasswordCommand("pass show mail/example".into())
    );
    assert_eq!(account.validate(), Ok(()));
}

#[test]
fn a_gmail_account_loads_with_oauth_on_both_halves() {
    let file = PASSWORD_ACCOUNT
        .replace("imap.example.com", "imap.gmail.com")
        .replace("smtp.example.com", "smtp.gmail.com")
        .replace(
            "auth = { password_command = \"pass show mail/example\" }",
            "auth = { oauth2 = { client_id = \"abc\" } }",
        );
    let config = Config::from_user_toml(&file).expect("a gmail account");
    let account = &config.accounts[0];
    let incoming = account.incoming.auth.oauth2().expect("oauth incoming");
    let outgoing = account.outgoing.auth.oauth2().expect("oauth outgoing");
    assert_eq!(incoming.provider("imap.gmail.com").map(|p| p.name), Some("google"));
    assert_eq!(outgoing.provider("smtp.gmail.com").map(|p| p.name), Some("google"));
    assert_eq!(account.validate(), Ok(()));
}

#[test]
fn a_broken_connection_option_stops_the_file_from_loading() {
    let file = PASSWORD_ACCOUNT.replace("protocol = \"imap\"", "protocol = \"smtp\"");
    let error = Config::from_user_toml(&file).expect_err("smtp does not fetch");
    assert!(error.to_string().contains("Personal"), "{error}");
}

#[test]
fn a_disabled_account_is_not_held_to_options_it_will_never_use() {
    let file = PASSWORD_ACCOUNT
        .replace("protocol = \"imap\"", "protocol = \"smtp\"")
        .replace("[accounts.incoming]", "enabled = false\n\n[accounts.incoming]");
    assert!(Config::from_user_toml(&file).is_ok());
}

#[test]
fn a_pop3_account_the_wizard_wrote_loads() {
    let file = PASSWORD_ACCOUNT
        .replace("protocol = \"imap\"", "protocol = \"pop3\"")
        .replace("port = 993", "port = 995");
    let config = Config::from_user_toml(&file).expect("a pop3 account");
    // Nothing said about the mailbox means the mailbox is left alone.
    assert!(config.accounts[0].leave_on_server);
}

#[test]
fn a_pop3_account_may_ask_for_its_mail_to_be_removed_after_download() {
    let file = PASSWORD_ACCOUNT
        .replace("protocol = \"imap\"", "protocol = \"pop3\"")
        .replace("port = 993", "port = 995")
        .replace("[accounts.incoming]", "leave_on_server = false\n\n[accounts.incoming]");
    let config = Config::from_user_toml(&file).expect("a pop3 account");
    assert!(!config.accounts[0].leave_on_server);
}

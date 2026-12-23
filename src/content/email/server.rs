//! One server of an account: where it is, how it is secured, and how it is signed in to.

use super::*;

/// Connection settings for a mail server (IMAP/SMTP/…).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerConfig {
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub security: ConnectionSecurity,
    pub username: String,
    pub auth: AuthMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Imap,
    Pop3,
    Smtp,
    Jmap,
}

impl Protocol {
    /// How the protocol is spelled in `config.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Imap => "imap",
            Protocol::Pop3 => "pop3",
            Protocol::Smtp => "smtp",
            Protocol::Jmap => "jmap",
        }
    }
}

impl ConnectionSecurity {
    /// How the setting is spelled in `config.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            ConnectionSecurity::None => "none",
            ConnectionSecurity::StartTls => "start_tls",
            ConnectionSecurity::Tls => "tls",
        }
    }
}

impl ServerConfig {
    /// The name a password this server was given directly is kept under in
    /// [`crate::settings::credential_cache`]. It names the connection, so renaming an
    /// account leaves the password where it is, and moving the account to
    /// another host asks for it again.
    pub fn stored_password_key(&self) -> String {
        format!(
            "server:{}:{}:{}:{}",
            self.protocol.as_str(),
            self.host,
            self.port,
            self.username
        )
    }

    /// Keeps `password` for this server, encrypted under the installation
    /// identifier the way a password command's result is.
    pub fn store_password(&self, password: &str) -> std::io::Result<()> {
        crate::settings::credential_cache::save(&self.stored_password_key(), password)
    }

    /// The password to log in with: the stored one for `auth = "password"`,
    /// and whatever the auth method itself yields otherwise.
    pub fn resolve_password(&self) -> std::io::Result<Option<String>> {
        match self.auth {
            AuthMethod::Password => {
                Ok(crate::settings::credential_cache::load(&self.stored_password_key()))
            }
            _ => self.auth.resolve_password(),
        }
    }

    /// What a session with this server authenticates with, settled before
    /// any socket is opened. `None` where the auth method yields nothing at
    /// all, which only a relay that asks for no login can accept.
    pub fn credential(&self) -> Result<Option<Credential>, Box<dyn std::error::Error>> {
        match &self.auth {
            AuthMethod::OAuth2(oauth) => {
                Ok(Some(Credential::Token(crate::protocol::oauth::access_token(self, oauth)?)))
            }
            _ => Ok(self.resolve_password()?.map(Credential::Password)),
        }
    }
}

/// What a session authenticates with.
pub enum Credential {
    Password(String),
    /// An OAuth access token, spent through a SASL mechanism or a Bearer
    /// header and never as a password.
    Token(String),
}

/// Which half of an account a server block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerRole {
    Incoming,
    Outgoing,
}

impl ServerRole {
    fn key(self) -> &'static str {
        match self {
            ServerRole::Incoming => "incoming",
            ServerRole::Outgoing => "outgoing",
        }
    }

    /// The protocols this half can be spoken in.
    fn protocols(self) -> &'static [Protocol] {
        match self {
            ServerRole::Incoming => &[Protocol::Imap, Protocol::Pop3, Protocol::Jmap],
            ServerRole::Outgoing => &[Protocol::Smtp],
        }
    }
}

impl ServerConfig {
    /// What is wrong with this block, before anything is dialled.
    ///
    /// A combination that cannot connect is worth saying so at load, while
    /// the reader is looking at the file, instead of as a failure inside a
    /// synchronization thread an hour later. Only settled facts are
    /// refused: a protocol this build does not speak, a credential that
    /// cannot be obtained. A host or a port that merely looks unusual
    /// passes.
    pub fn validate(&self, role: ServerRole) -> Result<(), String> {
        let where_ = role.key();
        if !role.protocols().contains(&self.protocol) {
            let expected = role
                .protocols()
                .iter()
                .map(|protocol| format!("{:?}", protocol.as_str()))
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(crate::labels::accounts::protocol_not_protocol_expected(where_, self.protocol.as_str(), &expected));
        }
        if self.port == 0 {
            return Err(crate::labels::accounts::port_not_port(where_));
        }
        if self.host.trim().is_empty() {
            return Err(crate::labels::accounts::host_empty(where_));
        }
        if self.protocol == Protocol::Imap && self.security == ConnectionSecurity::None {
            return Err(crate::labels::accounts::IMAP_SECURITY.into());
        }
        if self.protocol == Protocol::Jmap && self.security != ConnectionSecurity::Tls {
            return Err(crate::labels::accounts::security_fetched_over_tls_only_set(where_, self.protocol.as_str()));
        }
        match &self.auth {
            AuthMethod::Other(name) => {
                return Err(format!(
                    "{where_}.auth: {name:?} is not an authentication method inboxctl \
                     speaks; use \"password\", a password_command table, or an oauth2 table"
                ));
            }
            AuthMethod::OAuth2(oauth) => {
                // A bearer token handed over a link nobody encrypted is a
                // password given away, and unlike a password it opens the
                // account to whoever catches it until it expires.
                if self.security == ConnectionSecurity::None {
                    return Err(format!(
                        "{where_}: OAuth tokens are not sent over an unencrypted \
                         connection; set security = \"tls\" or \"start_tls\""
                    ));
                }
                oauth.validate(&self.host).map_err(|error| format!("{where_}.{error}"))?;
            }
            AuthMethod::Password | AuthMethod::PasswordCommand(_) => {}
        }
        // JMAP names the account in the session it discovers, so a Bearer
        // API token stands on its own there; every other protocol logs in
        // as somebody.
        if self.username.trim().is_empty()
            && self.protocol != Protocol::Jmap
            && !matches!(self.auth, AuthMethod::OAuth2(_))
        {
            return Err(crate::labels::accounts::username_empty(where_));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionSecurity {
    None,
    StartTls,
    Tls,
}

/// How a server is authenticated to.
///
/// The file writes one of four shapes, and the three an older version
/// wrote all still read as themselves:
///
/// ```toml
/// auth = "password"
/// auth = { password_command = "pass show mail/example" }
/// auth = { oauth2 = { provider = "google", client_id = "..." } }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthMethod {
    Password,
    /// Shell command whose trimmed stdout is the password.
    PasswordCommand(String),
    /// A token obtained from the provider, in place of a password typed
    /// into the file. See [`crate::protocol::oauth`]. Boxed because it is by far the
    /// largest of the four, and every account carries two of these.
    OAuth2(Box<crate::protocol::oauth::OAuth2>),
    Other(String),
}

impl<'de> Deserialize<'de> for AuthMethod {
    /// Written by hand, not derived, for two reasons: `"oauth2"` spells
    /// itself the way the provider's own documentation does, where a
    /// derived enum would want `"o_auth2"`; and the bare word and the table
    /// are both an OAuth account, the word being one whose registration is
    /// still missing, which validation then asks for.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Word(String),
            Table(std::collections::BTreeMap<String, toml::Value>),
        }
        let written = Written::deserialize(deserializer)?;
        match written {
            Written::Word(word) => Ok(match word.trim().to_ascii_lowercase().as_str() {
                "password" => AuthMethod::Password,
                "oauth2" | "o_auth2" | "xoauth2" | "oauthbearer" => {
                    AuthMethod::OAuth2(Box::default())
                }
                _ => AuthMethod::Other(word),
            }),
            Written::Table(table) => {
                let (key, value) = table
                    .into_iter()
                    .next()
                    .ok_or_else(|| serde::de::Error::custom(crate::labels::accounts::AUTH_TABLE_EMPTY))?;
                match key.as_str() {
                    "password_command" => Ok(AuthMethod::PasswordCommand(
                        value
                            .as_str()
                            .ok_or_else(|| {
                                serde::de::Error::custom(crate::labels::accounts::AUTH_PASSWORD_COMMAND_NOT_STRING)
                            })?
                            .to_string(),
                    )),
                    "oauth2" | "o_auth2" => value
                        .try_into::<crate::protocol::oauth::OAuth2>()
                        .map(|oauth| AuthMethod::OAuth2(Box::new(oauth)))
                        .map_err(|error| serde::de::Error::custom(crate::labels::accounts::auth_oauth(&error))),
                    "other" => Ok(AuthMethod::Other(
                        value.as_str().unwrap_or_default().to_string(),
                    )),
                    other => Err(serde::de::Error::custom(crate::labels::accounts::auth_unknown_key_expected_password_command(other))),
                }
            }
        }
    }
}

impl AuthMethod {
    /// Resolves the password for `PasswordCommand` by running the command.
    ///
    /// The command runs at most once per process (so agents/keychains prompt
    /// once); the result is cached sealed via [`crate::settings::secret::Sealed`], and
    /// also encrypted into [`crate::settings::credential_cache`] so later starts don't
    /// run it either.
    /// Returns `Ok(None)` for methods that don't produce a password this way.
    pub fn resolve_password(&self) -> std::io::Result<Option<String>> {
        let AuthMethod::PasswordCommand(command) = self else {
            return Ok(None);
        };
        crate::settings::credential_cache::cached_command_output(command).map(Some)
    }

    /// The OAuth block, where this is an OAuth account.
    pub fn oauth2(&self) -> Option<&crate::protocol::oauth::OAuth2> {
        match self {
            AuthMethod::OAuth2(oauth) => Some(oauth),
            _ => None,
        }
    }

    /// How the method is named in a message to the reader.
    pub fn describe(&self) -> String {
        match self {
            AuthMethod::Password => crate::labels::accounts::STORED_PASSWORD.into(),
            AuthMethod::PasswordCommand(_) => crate::labels::accounts::PASSWORD_COMMAND_2.into(),
            AuthMethod::OAuth2(_) => "OAuth 2.0".into(),
            AuthMethod::Other(name) => format!("{name:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    /// Resolution writes the credential to the cache directory; every test
    /// here points that at one temporary directory (the same one, since the
    /// installation identifier is resolved once per process).
    fn redirect_cache() {
        static REDIRECTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        REDIRECTED.get_or_init(|| {
            let cache =
                std::env::temp_dir().join(format!("inboxctl-pw-cache-{}", std::process::id()));
            unsafe { std::env::set_var("XDG_CACHE_HOME", &cache) };
        });
    }

    /// A command appending a line per invocation, then printing the file: a
    /// second run would change the resolved password.
    fn counting_command(name: &str) -> (std::path::PathBuf, String) {
        let marker = std::env::temp_dir()
            .join(format!("inboxctl-pw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let command = format!("echo run >> {p} && cat {p}", p = marker.display());
        (marker, command)
    }

    #[test]
    fn password_command_runs_once_per_process() {
        redirect_cache();
        let (marker, command) = counting_command("once");
        let auth = super::AuthMethod::PasswordCommand(command);
        let first = auth.resolve_password().unwrap();
        let second = auth.resolve_password().unwrap();
        let runs = std::fs::read_to_string(&marker).unwrap();
        let _ = std::fs::remove_file(&marker);
        assert_eq!(first.as_deref(), Some("run"));
        assert_eq!(second.as_deref(), Some("run"));
        assert_eq!(runs, "run\n");
    }

    #[test]
    fn a_credential_cached_by_an_earlier_start_keeps_the_command_from_running() {
        redirect_cache();
        let (marker, command) = counting_command("cached");
        crate::settings::credential_cache::save(&command, "from an earlier start").unwrap();
        let auth = super::AuthMethod::PasswordCommand(command);
        let resolved = auth.resolve_password().unwrap();
        let ran = marker.exists();
        let _ = std::fs::remove_file(&marker);
        assert_eq!(resolved.as_deref(), Some("from an earlier start"));
        assert!(!ran, "the command ran despite the cached credential");
    }
}

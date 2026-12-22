//! OAuth 2.0 for mail accounts: the presets that spare the reader an
//! endpoint table, the browser login that yields a refresh token, and the
//! access token every connection asks for before it authenticates.
//!
//! The split matters. Signing in needs a browser and a person at it, so it
//! happens once, in `inboxctl-cli oauth login`, and what it leaves behind
//! is a refresh token in the credential cache. Everything after that does
//! one thing only: IMAP, SMTP and JMAP, on any thread, with nobody
//! watching, exchange that refresh token for an access token, which is a
//! plain HTTP call that cannot block on a human.
//!
//! Access tokens are held sealed in memory for their lifetime, so a poll
//! loop reconnecting every minute does not ask the provider every minute.

use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::content::email::ServerConfig;
use crate::protocol::net::{host_matches, url_encode};

/// How long a token request may take. A provider that has stopped
/// answering must not hold a synchronization thread open forever.
const TIMEOUT: Duration = Duration::from_secs(30);

/// How long before its stated expiry a cached access token is considered
/// spent. A token that expires while the connection it authenticates is
/// still being opened is no use, and providers round their lifetimes.
const EARLY_EXPIRY: Duration = Duration::from_secs(60);

/// The lifetime assumed when the provider states none.
const DEFAULT_LIFETIME: u64 = 3600;

/// A provider whose endpoints and scopes inboxctl already knows, so the
/// configuration carries only what is the reader's own: the client
/// registration.
pub struct Provider {
    /// The `provider` key's value.
    pub name: &'static str,
    /// Where the browser is sent. `{tenant}` takes the `tenant` key's
    /// value, or `common` when it is unset.
    pub auth_url: &'static str,
    pub token_url: &'static str,
    /// What the login asks for: enough to read and send mail, and a
    /// refresh token to do it again tomorrow.
    pub scopes: &'static [&'static str],
    /// Host suffixes this provider serves, for an `auth = { oauth2 = ... }`
    /// that names no provider.
    pub hosts: &'static [&'static str],
    /// Query parameters the authorization request needs beyond the ones
    /// every provider takes. Google returns a refresh token only when it
    /// is asked in these terms.
    pub auth_params: &'static [(&'static str, &'static str)],
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        name: "google",
        auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
        token_url: "https://oauth2.googleapis.com/token",
        // Google grants IMAP, SMTP and the rest of the mailbox under this
        // one scope; the narrower gmail.readonly scopes do not carry IMAP.
        scopes: &["https://mail.google.com/"],
        hosts: &["gmail.com", "googlemail.com", "google.com"],
        auth_params: &[("access_type", "offline"), ("prompt", "consent")],
    },
    Provider {
        name: "microsoft",
        auth_url: "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize",
        token_url: "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token",
        scopes: &[
            "offline_access",
            "https://outlook.office.com/IMAP.AccessAsUser.All",
            "https://outlook.office.com/SMTP.Send",
        ],
        hosts: &["outlook.office365.com", "outlook.com", "office365.com", "hotmail.com"],
        auth_params: &[],
    },
    Provider {
        name: "yahoo",
        auth_url: "https://api.login.yahoo.com/oauth2/request_auth",
        token_url: "https://api.login.yahoo.com/oauth2/get_token",
        scopes: &["mail-w"],
        hosts: &["yahoo.com"],
        auth_params: &[],
    },
    Provider {
        name: "fastmail",
        auth_url: "https://api.fastmail.com/oauth/authorize",
        token_url: "https://api.fastmail.com/oauth/refresh",
        scopes: &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail"],
        hosts: &["fastmail.com", "messagingengine.com"],
        auth_params: &[],
    },
];

/// What an `auth = { oauth2 = { ... } }` block holds.
///
/// Everything but `client_id` has an answer already: the provider is read
/// from the host when it is not named, and the provider settles the
/// endpoints and the scopes. A provider inboxctl has never heard of works
/// all the same: give it `auth_url`, `token_url` and `scopes`, and nothing
/// else changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuth2 {
    /// A name from [`PROVIDERS`], or unset to read it from the host.
    #[serde(default)]
    pub provider: Option<String>,
    /// The client registration this installation authenticates as. Google
    /// and Microsoft both issue one per application, not per user.
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// A command printing the client secret, for one kept in a password
    /// manager instead of in the configuration file.
    #[serde(default)]
    pub client_secret_command: Option<String>,
    #[serde(default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub token_url: Option<String>,
    /// What to ask for, overriding the provider's own list.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The Microsoft directory the login goes through; `common` unless
    /// the organization has its own.
    #[serde(default)]
    pub tenant: Option<String>,
    /// A command printing a refresh token obtained elsewhere. With this
    /// set nothing is ever read from or written to the credential cache,
    /// and `oauth login` has nothing to do.
    #[serde(default)]
    pub refresh_token_command: Option<String>,
    /// A command printing a ready access token, for a setup where another
    /// program already holds the refresh token and renews it.
    #[serde(default)]
    pub access_token_command: Option<String>,
}

impl OAuth2 {
    /// The preset behind this block: the one it names, or the one whose
    /// hosts cover `host`.
    pub fn provider(&self, host: &str) -> Option<&'static Provider> {
        match self.provider.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => {
                PROVIDERS.iter().find(|provider| provider.name.eq_ignore_ascii_case(name))
            }
            _ => PROVIDERS.iter().find(|provider| {
                provider.hosts.iter().any(|suffix| host_matches(host, suffix))
            }),
        }
    }

    /// Where the browser is sent to sign in.
    pub fn auth_endpoint(&self, host: &str) -> Result<String, String> {
        self.endpoint(host, self.auth_url.as_deref(), |provider| provider.auth_url, "auth_url")
    }

    /// Where a code or a refresh token is exchanged for an access token.
    pub fn token_endpoint(&self, host: &str) -> Result<String, String> {
        self.endpoint(host, self.token_url.as_deref(), |provider| provider.token_url, "token_url")
    }

    fn endpoint(
        &self,
        host: &str,
        configured: Option<&str>,
        preset: fn(&Provider) -> &'static str,
        key: &str,
    ) -> Result<String, String> {
        let url = match configured.map(str::trim) {
            Some(url) if !url.is_empty() => url.to_string(),
            _ => match self.provider(host) {
                Some(provider) => preset(provider).to_string(),
                None => return Err(self.no_provider(host, key)),
            },
        };
        Ok(url.replace("{tenant}", self.tenant()))
    }

    /// What the login asks the provider for.
    pub fn scopes(&self, host: &str) -> Result<Vec<String>, String> {
        if !self.scopes.is_empty() {
            return Ok(self.scopes.clone());
        }
        match self.provider(host) {
            Some(provider) => Ok(provider.scopes.iter().map(|s| s.to_string()).collect()),
            None => Err(self.no_provider(host, "scopes")),
        }
    }

    /// The Microsoft directory, `common` where the key is unset.
    pub fn tenant(&self) -> &str {
        match self.tenant.as_deref().map(str::trim) {
            Some(tenant) if !tenant.is_empty() => tenant,
            _ => "common",
        }
    }

    /// The registered client secret, from the key or the command that
    /// prints it. Public clients (Google desktop apps included) have none.
    pub fn client_secret(&self) -> std::io::Result<Option<String>> {
        if let Some(secret) = self.client_secret.as_deref()
            && !secret.trim().is_empty()
        {
            return Ok(Some(secret.trim().to_string()));
        }
        match self.client_secret_command.as_deref() {
            Some(command) if !command.trim().is_empty() => {
                crate::settings::credential_cache::cached_command_output(command).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// The refresh token a command supplies, where one is configured.
    fn commanded_refresh_token(&self) -> std::io::Result<Option<String>> {
        match self.refresh_token_command.as_deref() {
            Some(command) if !command.trim().is_empty() => {
                crate::settings::credential_cache::cached_command_output(command).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Whether signing in through a browser is this block's business at
    /// all: a token supplied by a command is somebody else's to renew.
    pub fn needs_login(&self) -> bool {
        !has_text(self.access_token_command.as_deref())
            && !has_text(self.refresh_token_command.as_deref())
    }

    /// What is wrong with this block, said in the terms the configuration
    /// file uses. `Ok` means a connection can at least be attempted.
    pub fn validate(&self, host: &str) -> Result<(), String> {
        if has_text(self.access_token_command.as_deref()) {
            return Ok(());
        }
        if self.client_id.trim().is_empty() {
            return Err("auth.oauth2: client_id is required (register the application \
                        with the provider and put its client id here)"
                .into());
        }
        self.token_endpoint(host)?;
        if self.needs_login() {
            self.auth_endpoint(host)?;
            self.scopes(host)?;
        }
        Ok(())
    }

    fn no_provider(&self, host: &str, key: &str) -> String {
        let known =
            PROVIDERS.iter().map(|provider| provider.name).collect::<Vec<_>>().join(", ");
        match self.provider.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => {
                format!("auth.oauth2: unknown provider {name:?} (known: {known}); \
                         name one of those, or give auth_url, token_url and scopes")
            }
            _ => format!(
                "auth.oauth2: no provider is configured and none is known for {host}; \
                 set provider (one of: {known}) or give {key} yourself"
            ),
        }
    }

    /// The key both caches file this account's tokens under. The token
    /// endpoint, the client and the user together are what a token is
    /// good for, so two accounts sharing all three share a token and two
    /// differing in any one of them do not.
    fn cache_key(&self, host: &str, username: &str) -> String {
        let endpoint = self.token_endpoint(host).unwrap_or_else(|_| host.to_string());
        format!("oauth2 refresh token\u{1f}{endpoint}\u{1f}{}\u{1f}{username}", self.client_id)
    }
}

fn has_text(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

/// An access token good for `server`, refreshed if the one in hand has
/// run out.
pub fn access_token(server: &ServerConfig, oauth: &OAuth2) -> Result<String, Box<dyn Error>> {
    if let Some(command) = oauth.access_token_command.as_deref()
        && !command.trim().is_empty()
    {
        // Renewed by whoever wrote the command, so it is not cached here:
        // caching it would outlive a token they replaced.
        return Ok(crate::settings::credential_cache::run_command(command)?);
    }
    let key = oauth.cache_key(&server.host, &server.username);
    if let Some(token) = cached_access_token(&key) {
        return Ok(token);
    }
    let refresh = refresh_token(oauth, &key)?;
    let token_url = oauth.token_endpoint(&server.host)?;
    let secret = oauth.client_secret()?;
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh),
        ("client_id", oauth.client_id.trim()),
    ];
    if let Some(secret) = secret.as_deref() {
        form.push(("client_secret", secret));
    }
    crate::debug_log!("{}", crate::labels::diagnostics::refreshing_access_token_at(&token_url));
    let granted = post_token(&token_url, &form).map_err(|error| {
        format!(
            "{error}; the provider refused the stored refresh token: \
             sign in again with `inboxctl-cli oauth login <account>`"
        )
    })?;
    // A provider that rotates refresh tokens hands the next one back here;
    // losing it would make the following start ask for a browser again.
    if let Some(rotated) = granted.refresh_token.as_deref()
        && oauth.needs_login()
        && rotated != refresh
    {
        let _ = crate::settings::credential_cache::save(&key, rotated);
    }
    remember_access_token(&key, &granted);
    Ok(granted.access_token)
}

/// The refresh token behind this account: the one a command prints, or
/// the one the last login left in the credential cache.
fn refresh_token(oauth: &OAuth2, key: &str) -> Result<String, Box<dyn Error>> {
    if let Some(commanded) = oauth.commanded_refresh_token()? {
        if commanded.trim().is_empty() {
            return Err("refresh_token_command printed nothing".into());
        }
        return Ok(commanded);
    }
    crate::settings::credential_cache::load(key).ok_or_else(|| {
        Box::<dyn Error>::from(
            "this account has never signed in; run `inboxctl-cli oauth login <account>`",
        )
    })
}

/// Access tokens held for their stated lifetime, sealed the way passwords
/// are.
fn token_cache()
-> &'static std::sync::Mutex<std::collections::HashMap<String, (crate::settings::secret::Sealed, Instant)>>
{
    static CACHE: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, (crate::settings::secret::Sealed, Instant)>>,
    > = std::sync::LazyLock::new(std::sync::Mutex::default);
    &CACHE
}

fn cached_access_token(key: &str) -> Option<String> {
    let cache = token_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (sealed, expires) = cache.get(key)?;
    (*expires > Instant::now()).then(|| sealed.reveal())
}

fn remember_access_token(key: &str, granted: &Granted) {
    // A token whose whole life is shorter than the margin is stored as
    // already spent, so the next call refreshes instead of sending one
    // that expires mid-connection.
    let lifetime = Duration::from_secs(granted.expires_in).saturating_sub(EARLY_EXPIRY);
    let expires = Instant::now() + lifetime;
    token_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key.to_string(), (crate::settings::secret::Sealed::seal(&granted.access_token), expires));
}

/// Forgets this account's stored refresh token and any access token held
/// for it, so the next connection needs a fresh login.
pub fn sign_out(server: &ServerConfig, oauth: &OAuth2) -> std::io::Result<()> {
    let key = oauth.cache_key(&server.host, &server.username);
    token_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&key);
    crate::settings::credential_cache::forget(&key)
}

/// Whether a login has left a refresh token for this account.
pub fn is_signed_in(server: &ServerConfig, oauth: &OAuth2) -> bool {
    if !oauth.needs_login() {
        return true;
    }
    crate::settings::credential_cache::load(&oauth.cache_key(&server.host, &server.username)).is_some()
}

/// What a token endpoint answers with.
#[derive(Debug, Clone)]
pub struct Granted {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: u64,
}

/// Reads a token endpoint's JSON answer. Anything but an access token is
/// a failure, however the provider dressed it up.
pub fn parse_granted(body: &Value) -> Result<Granted, String> {
    if let Some(error) = body.get("error") {
        let name = error.as_str().unwrap_or("error");
        let detail = body
            .get("error_description")
            .and_then(Value::as_str)
            .map(|text| format!(": {text}"))
            .unwrap_or_default();
        return Err(format!("OAuth error: {name}{detail}"));
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("the provider's answer carried no access token")?
        .to_string();
    Ok(Granted {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string),
        // Written as a number by every provider that follows the RFC, and
        // as a string by some that do not.
        expires_in: body
            .get("expires_in")
            .and_then(|value| {
                value.as_u64().or_else(|| value.as_str()?.trim().parse().ok())
            })
            .unwrap_or(DEFAULT_LIFETIME),
    })
}

fn post_token(url: &str, form: &[(&str, &str)]) -> Result<Granted, Box<dyn Error>> {
    let agent = crate::protocol::net::http_agent(TIMEOUT)?;
    let body: Value = match agent.post(url).send_form(form) {
        Ok(response) => response.into_json()?,
        // A refusal is the interesting case and its body says why, so it
        // is read as an answer instead of being reported as a status
        // alone.
        Err(ureq::Error::Status(_, response)) => response.into_json()?,
        Err(error) => return Err(error.into()),
    };
    Ok(parse_granted(&body)?)
}

/// A login waiting for the person to finish it in their browser.
pub struct Login {
    /// Where to send them. The caller shows or opens it.
    pub url: String,
    listener: TcpListener,
    redirect_uri: String,
    token_url: String,
    client_id: String,
    client_secret: Option<String>,
    verifier: String,
    state: String,
    cache_key: String,
}

/// Opens the loopback listener the provider will redirect to and builds
/// the authorization URL that points at it.
///
/// The listener takes whatever port the system gives it. Google and
/// Microsoft both accept any port on `127.0.0.1` for a desktop client, so
/// nothing has to be registered per machine.
pub fn begin_login(server: &ServerConfig, oauth: &OAuth2) -> Result<Login, Box<dyn Error>> {
    oauth.validate(&server.host)?;
    if !oauth.needs_login() {
        return Err("This account uses a token command. Update its credentials through that command."
            .into());
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let redirect_uri = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
    let verifier = random_token();
    let challenge = base64_url(sha256(verifier.as_bytes()).as_slice());
    let state = random_token();
    let scopes = oauth.scopes(&server.host)?.join(" ");
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}\
         &code_challenge={}&code_challenge_method=S256",
        oauth.auth_endpoint(&server.host)?,
        url_encode(oauth.client_id.trim()),
        url_encode(&redirect_uri),
        url_encode(&scopes),
        url_encode(&state),
        url_encode(&challenge),
    );
    if !server.username.trim().is_empty() {
        url.push_str(&format!("&login_hint={}", url_encode(server.username.trim())));
    }
    for (name, value) in oauth.provider(&server.host).map_or(&[][..], |p| p.auth_params) {
        url.push_str(&format!("&{}={}", url_encode(name), url_encode(value)));
    }
    Ok(Login {
        url,
        listener,
        redirect_uri,
        token_url: oauth.token_endpoint(&server.host)?,
        client_id: oauth.client_id.trim().to_string(),
        client_secret: oauth.client_secret()?,
        verifier,
        state,
        cache_key: oauth.cache_key(&server.host, &server.username),
    })
}

impl Login {
    /// Waits for the browser to come back, exchanges the code it carries
    /// and stores the refresh token. Gives up after `timeout`.
    pub fn finish(self, timeout: Duration) -> Result<Granted, Box<dyn Error>> {
        let code = self.wait_for_code(timeout)?;
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &self.redirect_uri),
            ("client_id", &self.client_id),
            ("code_verifier", &self.verifier),
        ];
        if let Some(secret) = self.client_secret.as_deref() {
            form.push(("client_secret", secret));
        }
        let granted = post_token(&self.token_url, &form)?;
        if let Some(refresh) = granted.refresh_token.as_deref() {
            crate::settings::credential_cache::save(&self.cache_key, refresh)?;
            remember_access_token(&self.cache_key, &granted);
        }
        Ok(granted)
    }

    /// Accepts one request on the loopback listener and reads the code out
    /// of it. Everything else that knocks is answered and ignored: a
    /// browser asking for a favicon must not end the wait.
    fn wait_for_code(&self, timeout: Duration) -> Result<String, Box<dyn Error>> {
        self.listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match self.listener.accept() {
                Ok((stream, _)) => match self.read_redirect(stream)? {
                    Some(code) => return Ok(code),
                    None => continue,
                },
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err("the browser did not come back in time".into())
    }

    /// Reads one HTTP request, answers it, and hands back the code when
    /// that request was the redirect this login is waiting for.
    fn read_redirect(&self, stream: TcpStream) -> Result<Option<String>, Box<dyn Error>> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        let mut request = String::new();
        BufReader::new(&stream).read_line(&mut request)?;
        let target = request.split_whitespace().nth(1).unwrap_or("/").to_string();
        let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
        let outcome = read_redirect_query(query, &self.state);
        answer(stream, &outcome);
        match outcome {
            Redirect::Code(code) => Ok(Some(code)),
            Redirect::Refused(reason) => Err(reason.into()),
            Redirect::Unrelated => Ok(None),
        }
    }
}

/// What arrived on the loopback listener.
#[derive(Debug, PartialEq, Eq)]
pub enum Redirect {
    /// The authorization code, with the state the login sent out.
    Code(String),
    /// The provider said no, or answered something this login did not ask
    /// for.
    Refused(String),
    /// Not the redirect at all, but the browser fetching something else.
    Unrelated,
}

/// Reads the redirect's query string. The state is checked before the
/// code is: a code arriving under somebody else's state is not this
/// login's to spend.
pub fn read_redirect_query(query: &str, expected_state: &str) -> Redirect {
    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut description = None;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = url_decode(value);
        match name {
            "code" => code = Some(value),
            "state" => state = Some(value),
            "error" => error = Some(value),
            "error_description" => description = Some(value),
            _ => {}
        }
    }
    if let Some(error) = error {
        let detail = description.map(|text| format!(": {text}")).unwrap_or_default();
        return Redirect::Refused(format!("the provider refused the login ({error}{detail})"));
    }
    let Some(code) = code else { return Redirect::Unrelated };
    if state.as_deref() != Some(expected_state) {
        return Redirect::Refused(
            "the redirect carried the wrong state; the login was not the one this started".into(),
        );
    }
    if code.is_empty() {
        return Redirect::Refused("the redirect carried an empty code".into());
    }
    Redirect::Code(code)
}

/// The page the browser is left on. It is the only thing the person sees
/// of the loopback server, so it says which half of the exchange failed.
fn answer(mut stream: TcpStream, outcome: &Redirect) {
    let (status, message) = match outcome {
        Redirect::Code(_) => ("200 OK", "Signed in. You can close this tab.".to_string()),
        Redirect::Refused(reason) => ("400 Bad Request", reason.clone()),
        Redirect::Unrelated => ("404 Not Found", "This page isn't part of the sign-in. Return to inboxctl.".to_string()),
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>inboxctl</title>\
         <body style=\"font:16px system-ui;padding:3rem\">{}</body>",
        html_escape(&message)
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// The SASL XOAUTH2 initial response, before base64. Gmail's own
/// mechanism, and the one Microsoft's IMAP and SMTP take.
pub fn xoauth2(username: &str, access_token: &str) -> String {
    format!("user={username}\u{1}auth=Bearer {access_token}\u{1}\u{1}")
}

/// The SASL OAUTHBEARER initial response (RFC 7628), before base64. The
/// standard mechanism, which providers other than Google increasingly
/// offer instead of XOAUTH2.
pub fn oauthbearer(username: &str, host: &str, port: u16, access_token: &str) -> String {
    format!(
        "n,a={username},\u{1}host={host}\u{1}port={port}\u{1}auth=Bearer {access_token}\u{1}\u{1}"
    )
}

/// The two SASL mechanisms a bearer token is spent through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mechanism {
    XOAuth2,
    OAuthBearer,
}

impl Mechanism {
    /// Both, in the order a client that cannot ask tries them: XOAUTH2
    /// first, because Gmail speaks only that and it is the one most
    /// providers still offer, then the standard.
    pub const ALL: [Mechanism; 2] = [Mechanism::XOAuth2, Mechanism::OAuthBearer];

    /// The name the mechanism goes by on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Mechanism::XOAuth2 => "XOAUTH2",
            Mechanism::OAuthBearer => "OAUTHBEARER",
        }
    }

    /// The initial response that spends `token`, before base64.
    pub fn initial(self, server: &ServerConfig, token: &str) -> String {
        match self {
            Mechanism::XOAuth2 => xoauth2(&server.username, token),
            Mechanism::OAuthBearer => {
                oauthbearer(&server.username, &server.host, server.port, token)
            }
        }
    }

    /// The mechanism for a server that offered `offered`. XOAUTH2 wherever
    /// it is named, and also where neither is: a server that names neither
    /// is more likely to be one of the providers that took XOAUTH2 without
    /// advertising it than one that took the standard in silence.
    pub fn choose<S: AsRef<str>>(offered: &[S]) -> Mechanism {
        let names = |mechanism: Mechanism| {
            offered.iter().any(|word| word.as_ref().eq_ignore_ascii_case(mechanism.name()))
        };
        if names(Mechanism::XOAuth2) || !names(Mechanism::OAuthBearer) {
            Mechanism::XOAuth2
        } else {
            Mechanism::OAuthBearer
        }
    }
}

/// The SASL mechanisms a capability listing names, upper-cased. `keyword`
/// is the word the protocol puts in front of them (`SASL` in a POP3 CAPA
/// reply, `AUTH` in an SMTP EHLO reply). A server may spread them over
/// several lines, so every one of them is read.
pub fn offered_mechanisms(capabilities: &[String], keyword: &str) -> Vec<String> {
    capabilities
        .iter()
        .filter_map(|line| {
            let (word, rest) = line.split_once(' ')?;
            word.eq_ignore_ascii_case(keyword).then_some(rest)
        })
        .flat_map(str::split_whitespace)
        .map(str::to_ascii_uppercase)
        .collect()
}

/// A token the server would not take. Saying which mechanism it went out
/// through, and what to do about it, is the difference between a report and
/// a puzzle: an expired refresh token and a scope the provider never granted
/// both look like this. `mechanism` is `None` where the token went out in a
/// header and not through SASL.
pub fn token_refused(
    error: impl std::fmt::Display,
    mechanism: Option<Mechanism>,
) -> Box<dyn Error> {
    let over = match mechanism {
        Some(mechanism) => format!(" over {}", mechanism.name()),
        None => String::new(),
    };
    format!(
        "{error}; the server refused the OAuth token{over}. \
         Sign in again with `inboxctl-cli oauth login <account>`"
    )
    .into()
}

/// A 256-bit random value in the alphabet a PKCE verifier and a state
/// parameter may both use.
fn random_token() -> String {
    let mut token = String::with_capacity(64);
    for _ in 0..4 {
        token.push_str(&format!("{:016x}", crate::installation::random_u64()));
    }
    token
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

/// base64url without padding, which is the only spelling PKCE accepts.
pub fn base64_url(bytes: &[u8]) -> String {
    crate::content::mime::base64(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// Reads a query-string value back: percent escapes, and the `+` that
/// form encoding writes a space as.
fn url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                match u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google() -> OAuth2 {
        OAuth2 { client_id: "client".into(), ..OAuth2::default() }
    }

    #[test]
    fn the_provider_is_read_from_the_host_when_it_is_not_named() {
        let oauth = google();
        assert_eq!(oauth.provider("imap.gmail.com").map(|p| p.name), Some("google"));
        assert_eq!(oauth.provider("outlook.office365.com").map(|p| p.name), Some("microsoft"));
        assert_eq!(oauth.provider("api.fastmail.com").map(|p| p.name), Some("fastmail"));
        assert!(oauth.provider("mail.example.com").is_none());
    }

    #[test]
    fn a_host_merely_ending_in_a_providers_name_is_not_that_provider() {
        assert!(google().provider("notgmail.com").is_none());
    }

    #[test]
    fn a_named_provider_beats_the_host() {
        let oauth = OAuth2 { provider: Some("microsoft".into()), ..google() };
        assert_eq!(oauth.provider("imap.gmail.com").map(|p| p.name), Some("microsoft"));
    }

    #[test]
    fn the_tenant_fills_in_the_microsoft_endpoints() {
        let oauth = OAuth2 {
            provider: Some("microsoft".into()),
            tenant: Some("contoso.example".into()),
            ..google()
        };
        let url = oauth.token_endpoint("outlook.office365.com").expect("endpoint");
        assert!(url.contains("contoso.example"), "{url}");
        assert!(!url.contains("{tenant}"), "{url}");
        let default = OAuth2 { tenant: None, ..oauth };
        assert!(default.auth_endpoint("outlook.office365.com").expect("endpoint").contains("common"));
    }

    #[test]
    fn configured_endpoints_and_scopes_override_the_preset() {
        let oauth = OAuth2 {
            token_url: Some("https://example.test/token".into()),
            scopes: vec!["mail".into()],
            ..google()
        };
        assert_eq!(oauth.token_endpoint("imap.gmail.com").as_deref(), Ok("https://example.test/token"));
        assert_eq!(oauth.scopes("imap.gmail.com"), Ok(vec!["mail".to_string()]));
    }

    #[test]
    fn an_unknown_host_without_endpoints_is_refused_by_name() {
        let error = google().validate("mail.example.com").expect_err("no provider");
        assert!(error.contains("mail.example.com"), "{error}");
        assert!(error.contains("provider"), "{error}");
    }

    #[test]
    fn an_unknown_provider_name_is_refused() {
        let oauth = OAuth2 { provider: Some("nowhere".into()), ..google() };
        let error = oauth.validate("imap.gmail.com").expect_err("unknown provider");
        assert!(error.contains("nowhere"), "{error}");
    }

    #[test]
    fn a_block_without_a_client_id_is_refused() {
        let error = OAuth2::default().validate("imap.gmail.com").expect_err("no client id");
        assert!(error.contains("client_id"), "{error}");
    }

    #[test]
    fn a_commanded_access_token_needs_no_client_registration() {
        let oauth = OAuth2 {
            access_token_command: Some("print-token".into()),
            ..OAuth2::default()
        };
        assert_eq!(oauth.validate("mail.example.com"), Ok(()));
        assert!(!oauth.needs_login());
    }

    #[test]
    fn a_commanded_refresh_token_needs_no_login_but_needs_a_client() {
        let oauth = OAuth2 {
            refresh_token_command: Some("print-refresh".into()),
            ..google()
        };
        assert!(!oauth.needs_login());
        // Refreshing still goes to a token endpoint, so an unknown host is
        // still refused, but nothing asks for an authorization URL.
        assert!(oauth.validate("imap.gmail.com").is_ok());
        assert!(oauth.validate("mail.example.com").is_err());
    }

    #[test]
    fn accounts_differing_in_user_client_or_endpoint_do_not_share_a_token() {
        let oauth = google();
        let other_client = OAuth2 { client_id: "second".into(), ..google() };
        assert_ne!(
            oauth.cache_key("imap.gmail.com", "jane@example.com"),
            oauth.cache_key("imap.gmail.com", "john@example.com")
        );
        assert_ne!(
            oauth.cache_key("imap.gmail.com", "jane@example.com"),
            other_client.cache_key("imap.gmail.com", "jane@example.com")
        );
        assert_ne!(
            oauth.cache_key("imap.gmail.com", "jane@example.com"),
            oauth.cache_key("outlook.office365.com", "jane@example.com")
        );
    }

    #[test]
    fn the_same_account_reaches_the_same_token_whichever_host_spells_it() {
        let oauth = google();
        assert_eq!(
            oauth.cache_key("imap.gmail.com", "jane@example.com"),
            oauth.cache_key("smtp.gmail.com", "jane@example.com"),
            "IMAP and SMTP on one provider share the login"
        );
    }

    #[test]
    fn the_sasl_responses_carry_the_token_in_the_shape_the_mechanism_names() {
        let xoauth2 = xoauth2("jane@example.com", "tok");
        assert_eq!(xoauth2, "user=jane@example.com\u{1}auth=Bearer tok\u{1}\u{1}");
        let bearer = oauthbearer("jane@example.com", "imap.example.com", 993, "tok");
        assert!(bearer.starts_with("n,a=jane@example.com,\u{1}"), "{bearer:?}");
        assert!(bearer.contains("port=993\u{1}"), "{bearer:?}");
        assert!(bearer.ends_with("auth=Bearer tok\u{1}\u{1}"), "{bearer:?}");
    }

    #[test]
    fn pkce_challenges_are_padding_free_and_url_safe() {
        let challenge = base64_url(&sha256(b"verifier"));
        assert!(!challenge.contains(['=', '+', '/']), "{challenge}");
        assert_eq!(challenge, base64_url(&sha256(b"verifier")), "the digest is stable");
        assert_ne!(challenge, base64_url(&sha256(b"other")));
    }

    #[test]
    fn a_verifier_is_fresh_every_time_and_long_enough_for_pkce() {
        let first = random_token();
        assert!((43..=128).contains(&first.len()), "length {}", first.len());
        assert_ne!(first, random_token());
    }

    #[test]
    fn the_redirect_yields_its_code() {
        assert_eq!(
            read_redirect_query("code=abc&state=xyz", "xyz"),
            Redirect::Code("abc".into())
        );
    }

    #[test]
    fn a_percent_escaped_code_is_read_back_whole() {
        assert_eq!(
            read_redirect_query("state=xyz&code=4%2F0Ab%2Bc", "xyz"),
            Redirect::Code("4/0Ab+c".into())
        );
    }

    #[test]
    fn a_code_under_the_wrong_state_is_refused() {
        let Redirect::Refused(reason) = read_redirect_query("code=abc&state=other", "xyz") else {
            panic!("a mismatched state must be refused");
        };
        assert!(reason.contains("state"), "{reason}");
    }

    #[test]
    fn the_providers_refusal_reaches_the_page() {
        let Redirect::Refused(reason) =
            read_redirect_query("error=access_denied&error_description=User+said+no", "xyz")
        else {
            panic!("a refusal must be reported");
        };
        assert!(reason.contains("access_denied"), "{reason}");
        assert!(reason.contains("User said no"), "{reason}");
    }

    #[test]
    fn another_request_on_the_listener_is_not_the_redirect() {
        assert_eq!(read_redirect_query("", "xyz"), Redirect::Unrelated);
        assert_eq!(read_redirect_query("favicon=1", "xyz"), Redirect::Unrelated);
    }

    #[test]
    fn a_token_answer_is_read_into_its_parts() {
        let granted = parse_granted(&serde_json::json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "expires_in": 120,
        }))
        .expect("granted");
        assert_eq!(granted.access_token, "tok");
        assert_eq!(granted.refresh_token.as_deref(), Some("ref"));
        assert_eq!(granted.expires_in, 120);
    }

    #[test]
    fn a_lifetime_written_as_a_string_is_still_a_lifetime() {
        let granted =
            parse_granted(&serde_json::json!({ "access_token": "tok", "expires_in": "900" }))
                .expect("granted");
        assert_eq!(granted.expires_in, 900);
    }

    #[test]
    fn an_answer_without_a_lifetime_gets_the_default_one() {
        let granted =
            parse_granted(&serde_json::json!({ "access_token": "tok" })).expect("granted");
        assert_eq!(granted.expires_in, DEFAULT_LIFETIME);
        assert!(granted.refresh_token.is_none());
    }

    #[test]
    fn a_refused_exchange_carries_the_providers_own_words() {
        let error = parse_granted(&serde_json::json!({
            "error": "invalid_grant",
            "error_description": "Token has been expired or revoked.",
        }))
        .expect_err("refused");
        assert!(error.contains("invalid_grant"), "{error}");
        assert!(error.contains("revoked"), "{error}");
    }

    #[test]
    fn an_answer_with_neither_token_nor_error_is_refused() {
        assert!(parse_granted(&serde_json::json!({ "scope": "mail" })).is_err());
    }

    #[test]
    fn a_cached_access_token_is_handed_back_until_it_nears_expiry() {
        let key = "test cache: live";
        remember_access_token(
            key,
            &Granted { access_token: "tok".into(), refresh_token: None, expires_in: 3600 },
        );
        assert_eq!(cached_access_token(key).as_deref(), Some("tok"));
    }

    #[test]
    fn a_token_expiring_within_the_margin_is_not_reused() {
        let key = "test cache: spent";
        remember_access_token(
            key,
            &Granted { access_token: "tok".into(), refresh_token: None, expires_in: 1 },
        );
        assert_eq!(cached_access_token(key), None);
    }

    #[test]
    fn a_token_goes_out_over_xoauth2_unless_only_the_standard_is_offered() {
        assert_eq!(Mechanism::choose(&["PLAIN", "XOAUTH2"]), Mechanism::XOAuth2);
        assert_eq!(Mechanism::choose(&["PLAIN", "oauthbearer"]), Mechanism::OAuthBearer);
        assert_eq!(Mechanism::choose(&["XOAUTH2", "OAUTHBEARER"]), Mechanism::XOAuth2);
        // A server that named no mechanism at all, or answered no listing.
        assert_eq!(Mechanism::choose(&["PLAIN", "LOGIN"]), Mechanism::XOAuth2);
        assert_eq!(Mechanism::choose::<&str>(&[]), Mechanism::XOAuth2);
    }

    #[test]
    fn each_mechanism_builds_the_initial_response_that_carries_its_name() {
        let server = ServerConfig {
            protocol: crate::content::email::Protocol::Imap,
            host: "imap.example.com".into(),
            port: 993,
            security: crate::content::email::ConnectionSecurity::Tls,
            username: "jane".into(),
            auth: crate::content::email::AuthMethod::Password,
        };
        assert_eq!(Mechanism::XOAuth2.initial(&server, "tok"), xoauth2("jane", "tok"));
        assert_eq!(
            Mechanism::OAuthBearer.initial(&server, "tok"),
            oauthbearer("jane", "imap.example.com", 993, "tok")
        );
    }

    #[test]
    fn mechanisms_spread_over_several_lines_are_all_read_whatever_their_case() {
        let capa = ["TOP".to_string(), "SASL plain login".to_string(), "sasl OAUTHBEARER".to_string()];
        assert_eq!(offered_mechanisms(&capa, "SASL"), ["PLAIN", "LOGIN", "OAUTHBEARER"]);
        let ehlo = [
            "mail.example".to_string(),
            "AUTH LOGIN".to_string(),
            "AUTH xoauth2".to_string(),
            "SIZE 100".to_string(),
            "AUTHORITY none".to_string(),
        ];
        assert_eq!(offered_mechanisms(&ehlo, "AUTH"), ["LOGIN", "XOAUTH2"]);
    }

    #[test]
    fn a_refused_token_names_the_mechanism_only_where_one_carried_it() {
        let sasl = token_refused("535 no", Some(Mechanism::OAuthBearer)).to_string();
        assert!(sasl.starts_with("535 no; "), "{sasl}");
        assert!(sasl.contains("over OAUTHBEARER."), "{sasl}");
        let header = token_refused("HTTP 401", None).to_string();
        assert!(header.contains("the OAuth token. Sign in again"), "{header}");
    }
}

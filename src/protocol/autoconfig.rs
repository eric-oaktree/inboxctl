//! Server settings from an email address alone.
//!
//! A first run should not ask the reader for hostnames and port numbers
//! their provider has published. Given `jane@example.com`, this asks four
//! sources in turn and stops at the first that answers:
//!
//! 1. The presets below, for the providers inboxctl already carries OAuth
//!    endpoints for, plus iCloud.
//! 2. Mozilla's ISPDB, which covers most of the rest.
//! 3. The domain's own autoconfig files, which is what a hosted domain
//!    publishes.
//! 4. `imap.<domain>` and `smtp.<domain>`, the guess that is right often
//!    enough to be worth offering.
//!
//! Every answer carries the [`Source`] it came from, so the reader is told
//! whether the settings in front of them were looked up or guessed.
//!
//! A DNS SRV lookup (`_imaps._tcp.<domain>`) belongs between steps 3 and 4
//! and is not here: no resolver crate is in the build.

use std::error::Error;
use std::time::Duration;

use crate::content::email::{ConnectionSecurity, Protocol};
use crate::protocol::net::{host_matches, url_encode};

/// How long any one lookup is given, connection and body together. A first
/// run walks four sources, and a domain whose autoconfig host accepts
/// connections and then says nothing must not hold the wizard.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Where a set of settings came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A preset in this file, named by its provider.
    Preset(&'static str),
    /// Mozilla's ISPDB.
    Ispdb,
    /// A file the domain publishes itself, at this URL.
    Domain(String),
    /// `imap.<domain>` and `smtp.<domain>`, with nothing behind it.
    Guess,
}

impl Source {
    /// One line saying where the settings came from.
    pub fn describe(&self) -> String {
        match self {
            Source::Preset(name) => format!("built-in preset for {name}"),
            Source::Ispdb => "the Mozilla ISPDB".to_string(),
            Source::Domain(url) => format!("published by the domain at {url}"),
            Source::Guess => "estimated from the email domain".to_string(),
        }
    }
}

/// One half of an account: what to connect to and as whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub security: ConnectionSecurity,
    /// The username with the placeholders already filled in.
    pub username: String,
    /// The [`crate::protocol::oauth::PROVIDERS`] entry that serves this host, when
    /// there is one. `None` means a password.
    pub oauth_provider: Option<&'static str>,
}

/// What a lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub source: Source,
    pub incoming: Endpoint,
    pub outgoing: Endpoint,
    /// The provider's own name for itself, when a looked-up file gave one.
    pub display_name: Option<String>,
}

/// What fetches a URL. The lookup never opens a socket itself, so tests
/// answer from fixtures and no test dials out.
pub trait Fetcher {
    /// The body at `url`, or why there is none. Any failure — refused,
    /// timed out, not found — is one `Err`: the lookup only ever moves on
    /// to the next source.
    fn get(&self, url: &str) -> Result<String, String>;
}

/// The fetcher the program uses: ureq, with a timeout on every call.
pub struct HttpFetcher {
    agent: ureq::Agent,
}

impl HttpFetcher {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self { agent: crate::protocol::net::http_agent(TIMEOUT)? })
    }
}

impl Fetcher for HttpFetcher {
    fn get(&self, url: &str) -> Result<String, String> {
        crate::debug_log!("{}", crate::labels::diagnostics::autoconfig_asking(url));
        self.agent
            .get(url)
            .call()
            .map_err(|error| error.to_string())?
            .into_string()
            .map_err(|error| error.to_string())
    }
}

/// One half of a preset: where to connect, and under what.
pub struct Server {
    pub protocol: Protocol,
    pub host: &'static str,
    pub port: u16,
    pub security: ConnectionSecurity,
}

/// A provider whose settings are known without asking anyone.
///
/// One table answers two questions. [`discover`] consults it before it
/// opens a socket, and the Connection Wizard's provider row is this list
/// read by `label`, so a provider named there and a provider found from
/// an address bring the same servers.
pub struct Preset {
    /// What the wizard's provider row calls it.
    pub label: &'static str,
    /// The name reported as the source, and the `provider` key's value
    /// when this provider has OAuth endpoints in [`crate::protocol::oauth`].
    pub name: &'static str,
    /// Address domains this preset covers, matched as suffixes.
    pub domains: &'static [&'static str],
    /// Whether `name` is also an OAuth provider inboxctl knows.
    pub oauth: bool,
    /// The page that issues an application password. These providers do
    /// not take the password a person signs into the website with; they
    /// issue a separate one per application, from a page that is different
    /// for every provider and not easy to find. Empty where the provider
    /// issues none.
    pub app_password_url: &'static str,
    /// The one thing about this provider that has to be known before the
    /// password field can be answered.
    pub note: &'static str,
    pub incoming: Server,
    pub outgoing: Server,
}

impl Preset {
    /// Whether this provider is signed in to through a browser.
    pub fn does_oauth(&self) -> bool {
        self.oauth
    }

    /// The name in [`crate::protocol::oauth::PROVIDERS`], and what goes in the
    /// `provider` key. Empty where the provider does no OAuth.
    pub fn oauth_provider(&self) -> &'static str {
        if self.oauth { self.name } else { "" }
    }

    /// Whether there is a page to send someone to for a password.
    pub fn issues_app_passwords(&self) -> bool {
        !self.app_password_url.is_empty()
    }
}

pub const PRESETS: &[Preset] = &[
    Preset {
        label: "Gmail",
        app_password_url: "https://myaccount.google.com/apppasswords",
        note: "Enable 2-Step Verification in your Google account, then create \
               an app password for Gmail.",
        name: "google",
        domains: &["gmail.com", "googlemail.com"],
        oauth: true,
        incoming: Server {
            protocol: Protocol::Imap,
            host: "imap.gmail.com",
            port: 993,
            security: ConnectionSecurity::Tls,
        },
        outgoing: Server {
            protocol: Protocol::Smtp,
            host: "smtp.gmail.com",
            port: 465,
            security: ConnectionSecurity::Tls,
        },
    },
    Preset {
        label: "Outlook",
        app_password_url: "",
        note: "Password sign-in is unavailable for personal Outlook accounts. \
               Work or school accounts require your organization to allow it.",
        name: "microsoft",
        domains: &["outlook.com", "hotmail.com", "live.com", "msn.com", "office365.com"],
        oauth: true,
        incoming: Server {
            protocol: Protocol::Imap,
            host: "outlook.office365.com",
            port: 993,
            security: ConnectionSecurity::Tls,
        },
        outgoing: Server {
            protocol: Protocol::Smtp,
            host: "smtp.office365.com",
            port: 587,
            security: ConnectionSecurity::StartTls,
        },
    },
    Preset {
        label: "Yahoo",
        app_password_url: "https://login.yahoo.com/account/security/app-passwords",
        note: "Create a Yahoo app password.",
        name: "yahoo",
        domains: &["yahoo.com", "ymail.com", "rocketmail.com"],
        oauth: true,
        incoming: Server {
            protocol: Protocol::Imap,
            host: "imap.mail.yahoo.com",
            port: 993,
            security: ConnectionSecurity::Tls,
        },
        outgoing: Server {
            protocol: Protocol::Smtp,
            host: "smtp.mail.yahoo.com",
            port: 465,
            security: ConnectionSecurity::Tls,
        },
    },
    Preset {
        // Fastmail's OAuth scopes are JMAP's, and its IMAP side takes an
        // app password instead of a token, so the preset reads over JMAP.
        label: "Fastmail",
        // The preset reads over JMAP, and Fastmail's JMAP takes an API
        // token, which is a different page from its app passwords.
        app_password_url: "https://app.fastmail.com/settings/security/tokens",
        note: "Use a Fastmail API token with mail access for incoming JMAP. \
               Use an app password for outgoing SMTP.",
        name: "fastmail",
        domains: &["fastmail.com", "fastmail.fm", "messagingengine.com"],
        oauth: true,
        incoming: Server {
            protocol: Protocol::Jmap,
            host: "api.fastmail.com",
            port: 443,
            security: ConnectionSecurity::Tls,
        },
        outgoing: Server {
            protocol: Protocol::Smtp,
            host: "smtp.fastmail.com",
            port: 465,
            security: ConnectionSecurity::Tls,
        },
    },
    // Apple's app-specific passwords, not OAuth: nothing in `oauth.rs`
    // serves these hosts.
    Preset {
        label: "iCloud",
        app_password_url: "https://account.apple.com/account/manage",
        note: "Create an iCloud app-specific password under Sign-In and \
               Security in your Apple Account.",
        name: "icloud",
        domains: &["icloud.com", "me.com", "mac.com"],
        oauth: false,
        incoming: Server {
            protocol: Protocol::Imap,
            host: "imap.mail.me.com",
            port: 993,
            security: ConnectionSecurity::Tls,
        },
        outgoing: Server {
            protocol: Protocol::Smtp,
            host: "smtp.mail.me.com",
            port: 587,
            security: ConnectionSecurity::StartTls,
        },
    },
];

/// The preset covering `domain`, matched on the address domains above and
/// on the host suffixes [`crate::protocol::oauth::PROVIDERS`] already lists.
pub fn for_domain(domain: &str) -> Option<&'static Preset> {
    let domain = domain.trim().trim_start_matches('@');
    PRESETS.iter().find(|preset| {
        preset.domains.iter().any(|suffix| host_matches(domain, suffix))
            || (preset.oauth
                && crate::protocol::oauth::PROVIDERS
                    .iter()
                    .find(|provider| provider.name == preset.name)
                    .is_some_and(|provider| {
                        provider.hosts.iter().any(|suffix| host_matches(domain, suffix))
                    }))
    })
}

/// The preset an address belongs to: the domain half is what decides.
pub fn for_address(address: &str) -> Option<&'static Preset> {
    for_domain(address.rsplit('@').next()?)
}

/// The preset the wizard's provider row is naming.
pub fn labelled(label: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.label == label)
}

/// Splits an address into its local part and its domain.
///
/// The one shape everything below needs: something on each side of a
/// single `@`, and a dot in the domain.
pub fn split_address(address: &str) -> Result<(&str, &str), String> {
    let address = address.trim();
    let mut parts = address.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!("{address:?} is not an email address"));
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') {
        return Err(format!("{address:?} is not an email address"));
    }
    Ok((local, domain))
}

/// The settings for `address`, from the first source that answers.
///
/// Only a malformed address is an error: the last source is a guess, so a
/// well-formed address always comes back with something.
pub fn discover(address: &str) -> Result<Settings, String> {
    let fetcher = HttpFetcher::new().map_err(|error| error.to_string())?;
    discover_with(address, &fetcher)
}

/// [`discover`], with the network handed in.
pub fn discover_with(address: &str, fetcher: &dyn Fetcher) -> Result<Settings, String> {
    let (_, domain) = split_address(address)?;
    if let Some(settings) = from_preset(address, domain) {
        return Ok(settings);
    }
    for url in lookup_urls(address, domain) {
        if let Ok(body) = fetcher.get(&url)
            && let Some(settings) = parse_client_config(&body, address, source_of(&url))
        {
            return Ok(settings);
        }
    }
    Ok(guess(address, domain))
}

/// The URLs asked, in order: the ISPDB, then the domain's own two.
fn lookup_urls(address: &str, domain: &str) -> Vec<String> {
    let escaped = url_encode(address);
    vec![
        format!("https://autoconfig.thunderbird.net/v1.1/{domain}"),
        format!(
            "https://autoconfig.{domain}/mail/config-v1.1.xml?emailaddress={escaped}"
        ),
        format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"),
    ]
}

fn source_of(url: &str) -> Source {
    if url.starts_with("https://autoconfig.thunderbird.net/") {
        Source::Ispdb
    } else {
        Source::Domain(url.to_string())
    }
}

/// The settings of the preset covering `domain`, when one does.
fn from_preset(address: &str, domain: &str) -> Option<Settings> {
    let preset = for_domain(domain)?;
    let endpoint = |server: &Server| Endpoint {
        protocol: server.protocol,
        host: server.host.to_string(),
        port: server.port,
        security: server.security,
        username: address.trim().to_string(),
        oauth_provider: if preset.oauth { Some(preset.name) } else { None },
    };
    Some(Settings {
        source: Source::Preset(preset.name),
        incoming: endpoint(&preset.incoming),
        outgoing: endpoint(&preset.outgoing),
        display_name: None,
    })
}

/// The last resort: the two names most providers answer on, on the ports
/// and security a modern server uses.
fn guess(address: &str, domain: &str) -> Settings {
    let address = address.trim().to_string();
    Settings {
        source: Source::Guess,
        incoming: Endpoint {
            protocol: Protocol::Imap,
            host: format!("imap.{domain}"),
            port: 993,
            security: ConnectionSecurity::Tls,
            username: address.clone(),
            oauth_provider: None,
        },
        outgoing: Endpoint {
            protocol: Protocol::Smtp,
            host: format!("smtp.{domain}"),
            port: 587,
            security: ConnectionSecurity::StartTls,
            username: address,
            oauth_provider: None,
        },
        display_name: None,
    }
}

// ---------------------------------------------------------------------------
// The Thunderbird autoconfig document
// ---------------------------------------------------------------------------

/// Reads a `clientConfig` document into [`Settings`].
///
/// The shape is the one both the ISPDB and a domain's own file use:
/// `incomingServer` and `outgoingServer` elements under `emailProvider`,
/// each with a `type` attribute and `hostname`, `port`, `socketType`,
/// `authentication` and `username` children. A file that names no server
/// this program can speak to is no answer, and the caller moves on.
fn parse_client_config(xml: &str, address: &str, source: Source) -> Option<Settings> {
    let xml = strip_comments(xml);
    let incoming = pick_incoming(&xml, address)?;
    let outgoing = pick_outgoing(&xml, address)?;
    Some(Settings {
        source,
        incoming,
        outgoing,
        display_name: child_text(&xml, "displayName"),
    })
}

/// The incoming half: IMAP if the file offers it, POP3 only if it does
/// not. A file listing both is listing IMAP first for a reason.
fn pick_incoming(xml: &str, address: &str) -> Option<Endpoint> {
    let servers: Vec<Element<'_>> = elements(xml, "incomingServer");
    let chosen = servers
        .iter()
        .find(|server| server.attribute("type").as_deref() == Some("imap"))
        .or_else(|| {
            servers
                .iter()
                .find(|server| server.attribute("type").as_deref() == Some("pop3"))
        })?;
    let protocol = match chosen.attribute("type").as_deref() {
        Some("pop3") => Protocol::Pop3,
        _ => Protocol::Imap,
    };
    endpoint(chosen, protocol, address)
}

fn pick_outgoing(xml: &str, address: &str) -> Option<Endpoint> {
    let servers = elements(xml, "outgoingServer");
    let chosen = servers
        .iter()
        .find(|server| server.attribute("type").as_deref() == Some("smtp"))
        .or_else(|| servers.first())?;
    endpoint(chosen, Protocol::Smtp, address)
}

fn endpoint(server: &Element<'_>, protocol: Protocol, address: &str) -> Option<Endpoint> {
    let host = child_text(server.body, "hostname")?;
    let port: u16 = child_text(server.body, "port")?.parse().ok()?;
    let security = match child_text(server.body, "socketType")?.to_ascii_uppercase().as_str() {
        "SSL" => ConnectionSecurity::Tls,
        "STARTTLS" => ConnectionSecurity::StartTls,
        "PLAIN" | "NONE" => ConnectionSecurity::None,
        // A socketType this program does not know is not a server it can
        // safely open, so the file counts as no answer.
        _ => return None,
    };
    let username = child_text(server.body, "username")
        .map(|template| expand_placeholders(&template, address))
        .unwrap_or_else(|| address.trim().to_string());
    // The file says OAuth2 is available; which provider that is comes from
    // the host, the same way an `auth.oauth2` block with no `provider`
    // resolves one.
    let oauth_provider = child_text(server.body, "authentication")
        .filter(|method| method.eq_ignore_ascii_case("OAuth2"))
        .and_then(|_| {
            crate::protocol::oauth::PROVIDERS
                .iter()
                .find(|provider| {
                    provider.hosts.iter().any(|suffix| host_matches(&host, suffix))
                })
                .map(|provider| provider.name)
        });
    Some(Endpoint { protocol, host, port, security, username, oauth_provider })
}

/// Fills in the placeholders an autoconfig username template uses.
pub fn expand_placeholders(template: &str, address: &str) -> String {
    let address = address.trim();
    let (local, domain) = match split_address(address) {
        Ok(parts) => parts,
        Err(_) => (address, ""),
    };
    template
        .replace("%EMAILADDRESS%", address)
        .replace("%EMAILLOCALPART%", local)
        .replace("%EMAILDOMAIN%", domain)
}

/// One element found in the document: its opening tag's attributes and
/// whatever is between the tags.
struct Element<'a> {
    attributes: &'a str,
    body: &'a str,
}

impl Element<'_> {
    /// An attribute of the opening tag, unquoted and lowercased. Every
    /// attribute this schema uses is a keyword, so case never carries
    /// meaning.
    fn attribute(&self, name: &str) -> Option<String> {
        let mut rest = self.attributes;
        while let Some(at) = rest.find(name) {
            let before_is_boundary =
                at == 0 || rest[..at].ends_with(|c: char| c.is_ascii_whitespace());
            let after = rest[at + name.len()..].trim_start();
            if before_is_boundary
                && let Some(value) = after.strip_prefix('=')
            {
                let value = value.trim_start();
                let quote = value.chars().next()?;
                if quote == '"' || quote == '\'' {
                    let value = &value[1..];
                    let end = value.find(quote)?;
                    return Some(decode(&value[..end]).to_ascii_lowercase());
                }
            }
            rest = &rest[at + name.len()..];
        }
        None
    }
}

/// Every element named `name`, in document order.
///
/// The autoconfig schema never nests an element inside another of the same
/// name, so the first matching close tag is this element's own.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<Element<'a>> {
    let mut found = Vec::new();
    let mut rest = xml;
    let close = format!("</{name}>");
    while let Some(at) = rest.find(&format!("<{name}")) {
        let after_name = &rest[at + name.len() + 1..];
        // `<hostnamex>` is not `<hostname>`.
        let Some(first) = after_name.chars().next() else { break };
        if !first.is_ascii_whitespace() && first != '>' && first != '/' {
            rest = after_name;
            continue;
        }
        let Some(tag_end) = after_name.find('>') else { break };
        let attributes = &after_name[..tag_end];
        let body_start = &after_name[tag_end + 1..];
        if attributes.trim_end().ends_with('/') {
            found.push(Element { attributes: attributes.trim_end_matches('/'), body: "" });
            rest = body_start;
            continue;
        }
        let Some(body_end) = body_start.find(&close) else { break };
        found.push(Element { attributes, body: &body_start[..body_end] });
        rest = &body_start[body_end + close.len()..];
    }
    found
}

fn first_element<'a>(xml: &'a str, name: &str) -> Option<Element<'a>> {
    elements(xml, name).into_iter().next()
}

/// The text of the first `name` child, trimmed and with entities decoded.
fn child_text(xml: &str, name: &str) -> Option<String> {
    let text = decode(first_element(xml, name)?.body);
    if text.is_empty() { None } else { Some(text) }
}

/// XML comments are dropped before anything is looked for, so a commented
/// out server is not read as a live one.
fn strip_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        match rest[at..].find("-->") {
            Some(end) => rest = &rest[at + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The five entities XML defines. Numeric references are not used by
/// anything that publishes one of these files.
fn decode(text: &str) -> String {
    text.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A fetcher answering from fixtures. It records what was asked, in
    /// order, so a test can state which sources were tried and which was
    /// never reached.
    struct Fixtures {
        bodies: HashMap<String, String>,
        asked: RefCell<Vec<String>>,
    }

    impl Fixtures {
        fn new(bodies: &[(&str, &str)]) -> Self {
            Self {
                bodies: bodies
                    .iter()
                    .map(|(url, body)| ((*url).to_string(), (*body).to_string()))
                    .collect(),
                asked: RefCell::new(Vec::new()),
            }
        }

        fn empty() -> Self {
            Self::new(&[])
        }
    }

    impl Fetcher for Fixtures {
        fn get(&self, url: &str) -> Result<String, String> {
            self.asked.borrow_mut().push(url.to_string());
            match self.bodies.get(url) {
                Some(body) => Ok(body.clone()),
                None => Err("not found".to_string()),
            }
        }
    }

    const ISPDB_XML: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1">
  <emailProvider id="example.net">
    <domain>example.net</domain>
    <displayName>Example Mail &amp; Co</displayName>
    <incomingServer type="pop3">
      <hostname>pop.example.net</hostname>
      <port>995</port>
      <socketType>SSL</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILADDRESS%</username>
    </incomingServer>
    <incomingServer type="imap">
      <hostname>mail.example.net</hostname>
      <port>143</port>
      <socketType>STARTTLS</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILLOCALPART%</username>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>send.example.net</hostname>
      <port>587</port>
      <socketType>STARTTLS</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILLOCALPART%@%EMAILDOMAIN%</username>
    </outgoingServer>
  </emailProvider>
</clientConfig>
"#;

    fn ispdb_url(domain: &str) -> String {
        format!("https://autoconfig.thunderbird.net/v1.1/{domain}")
    }

    #[test]
    fn an_address_needs_a_local_part_a_domain_and_a_dot() {
        assert!(split_address("jane@example.com").is_ok());
        assert!(split_address("jane@example").is_err());
        assert!(split_address("@example.com").is_err());
        assert!(split_address("jane@").is_err());
        assert!(split_address("jane@a@b.com").is_err());
    }

    #[test]
    fn a_preset_answers_without_asking_the_network() {
        let fixtures = Fixtures::empty();
        let found = discover_with("jane@gmail.com", &fixtures).unwrap();
        assert_eq!(found.source, Source::Preset("google"));
        assert_eq!(found.incoming.protocol, Protocol::Imap);
        assert_eq!(found.incoming.security, ConnectionSecurity::Tls);
        assert_eq!(found.outgoing.protocol, Protocol::Smtp);
        assert_eq!(found.incoming.username, "jane@gmail.com");
        assert!(fixtures.asked.borrow().is_empty());
    }

    #[test]
    fn a_preset_names_the_oauth_provider_oauth_rs_knows() {
        for (address, expected) in [
            ("a@gmail.com", "google"),
            ("a@hotmail.com", "microsoft"),
            ("a@yahoo.com", "yahoo"),
            ("a@fastmail.com", "fastmail"),
        ] {
            let found = discover_with(address, &Fixtures::empty()).unwrap();
            let provider = found.incoming.oauth_provider.expect("a provider");
            assert_eq!(provider, expected);
            assert!(
                crate::protocol::oauth::PROVIDERS.iter().any(|known| known.name == provider),
                "{provider} is not a provider oauth.rs carries"
            );
        }
    }

    #[test]
    fn icloud_is_a_preset_without_an_oauth_provider() {
        let found = discover_with("jane@me.com", &Fixtures::empty()).unwrap();
        assert_eq!(found.source, Source::Preset("icloud"));
        assert_eq!(found.incoming.oauth_provider, None);
        assert_eq!(found.outgoing.security, ConnectionSecurity::StartTls);
    }

    #[test]
    fn a_preset_matches_a_subdomain_of_a_provider_host() {
        // `messagingengine.com` reaches this only through the preset's own
        // suffix list, and `mail.messagingengine.com` only as a subdomain.
        let found = discover_with("jane@mail.messagingengine.com", &Fixtures::empty()).unwrap();
        assert_eq!(found.source, Source::Preset("fastmail"));
    }

    #[test]
    fn an_unknown_domain_falls_back_to_the_derived_hosts() {
        let fixtures = Fixtures::empty();
        let found = discover_with("jane@nowhere.example", &fixtures).unwrap();
        assert_eq!(found.source, Source::Guess);
        assert_eq!(found.incoming.host, "imap.nowhere.example");
        assert_eq!(found.outgoing.host, "smtp.nowhere.example");
        assert_eq!(found.incoming.username, "jane@nowhere.example");
        // Every network source was asked before the guess was reached.
        assert_eq!(fixtures.asked.borrow().len(), 3);
    }

    #[test]
    fn the_ispdb_is_read_and_stops_the_search() {
        let fixtures = Fixtures::new(&[(ispdb_url("example.net").as_str(), ISPDB_XML)]);
        let found = discover_with("jane@example.net", &fixtures).unwrap();
        assert_eq!(found.source, Source::Ispdb);
        // IMAP is taken over the POP3 block the file lists first.
        assert_eq!(found.incoming.protocol, Protocol::Imap);
        assert_eq!(found.incoming.host, "mail.example.net");
        assert_eq!(found.incoming.port, 143);
        assert_eq!(found.incoming.security, ConnectionSecurity::StartTls);
        assert_eq!(found.incoming.username, "jane");
        assert_eq!(found.outgoing.username, "jane@example.net");
        assert_eq!(found.display_name.as_deref(), Some("Example Mail & Co"));
        assert_eq!(fixtures.asked.borrow().len(), 1);
    }

    #[test]
    fn the_domains_own_file_is_asked_after_the_ispdb() {
        let domain_url =
            "https://autoconfig.example.org/mail/config-v1.1.xml?emailaddress=jane%40example.org";
        let xml = ISPDB_XML.replace("example.net", "example.org");
        let fixtures = Fixtures::new(&[(domain_url, xml.as_str())]);
        let found = discover_with("jane@example.org", &fixtures).unwrap();
        assert_eq!(found.source, Source::Domain(domain_url.to_string()));
        let asked = fixtures.asked.borrow();
        assert_eq!(asked[0], ispdb_url("example.org"));
        assert_eq!(asked[1], domain_url);
        // The well-known URL is never reached once the first one answers.
        assert_eq!(asked.len(), 2);
    }

    #[test]
    fn the_well_known_url_is_the_last_file_asked() {
        let well_known =
            "https://example.org/.well-known/autoconfig/mail/config-v1.1.xml";
        let xml = ISPDB_XML.replace("example.net", "example.org");
        let fixtures = Fixtures::new(&[(well_known, xml.as_str())]);
        let found = discover_with("jane@example.org", &fixtures).unwrap();
        assert_eq!(found.source, Source::Domain(well_known.to_string()));
        assert_eq!(fixtures.asked.borrow().len(), 3);
    }

    #[test]
    fn a_preset_wins_over_a_file_the_ispdb_would_have_given() {
        let fixtures = Fixtures::new(&[(ispdb_url("gmail.com").as_str(), ISPDB_XML)]);
        let found = discover_with("jane@gmail.com", &fixtures).unwrap();
        assert!(matches!(found.source, Source::Preset(_)));
    }

    #[test]
    fn a_file_naming_oauth2_carries_the_provider_its_host_belongs_to() {
        let xml = r#"<clientConfig version="1.1"><emailProvider id="x">
          <incomingServer type="imap">
            <hostname>imap.gmail.com</hostname><port>993</port>
            <socketType>SSL</socketType><authentication>OAuth2</authentication>
            <username>%EMAILADDRESS%</username>
          </incomingServer>
          <outgoingServer type="smtp">
            <hostname>smtp.gmail.com</hostname><port>465</port>
            <socketType>SSL</socketType><authentication>password-cleartext</authentication>
            <username>%EMAILADDRESS%</username>
          </outgoingServer>
        </emailProvider></clientConfig>"#;
        let fixtures = Fixtures::new(&[(ispdb_url("hosted.example").as_str(), xml)]);
        let found = discover_with("jane@hosted.example", &fixtures).unwrap();
        assert_eq!(found.incoming.oauth_provider, Some("google"));
        // A password server carries no provider, even beside one that does.
        assert_eq!(found.outgoing.oauth_provider, None);
    }

    #[test]
    fn a_file_with_no_usable_server_is_no_answer() {
        let xml = r#"<clientConfig version="1.1"><emailProvider id="x">
          <incomingServer type="imap">
            <hostname>imap.broken.example</hostname><port>993</port>
            <socketType>SSL</socketType>
          </incomingServer>
        </emailProvider></clientConfig>"#;
        let fixtures = Fixtures::new(&[(ispdb_url("broken.example").as_str(), xml)]);
        let found = discover_with("jane@broken.example", &fixtures).unwrap();
        assert_eq!(found.source, Source::Guess);
    }

    #[test]
    fn a_socket_type_this_program_cannot_open_is_refused() {
        let xml = ISPDB_XML.replace("<socketType>STARTTLS</socketType>", "<socketType>GSSAPI</socketType>");
        let fixtures = Fixtures::new(&[(ispdb_url("example.net").as_str(), xml.as_str())]);
        let found = discover_with("jane@example.net", &fixtures).unwrap();
        // Both IMAP blocks are unusable, so the POP3 one is not reached
        // either; the file is skipped whole.
        assert_eq!(found.source, Source::Guess);
    }

    #[test]
    fn placeholders_expand_to_the_parts_of_the_address() {
        assert_eq!(expand_placeholders("%EMAILADDRESS%", "jane@example.com"), "jane@example.com");
        assert_eq!(expand_placeholders("%EMAILLOCALPART%", "jane@example.com"), "jane");
        assert_eq!(
            expand_placeholders("%EMAILLOCALPART%@%EMAILDOMAIN%", "jane@example.com"),
            "jane@example.com"
        );
        assert_eq!(expand_placeholders("fixed", "jane@example.com"), "fixed");
    }

    #[test]
    fn a_commented_out_server_is_not_read() {
        let xml = r#"<clientConfig><emailProvider id="x">
          <!-- <incomingServer type="imap"><hostname>old.example</hostname>
               <port>143</port><socketType>PLAIN</socketType></incomingServer> -->
          <incomingServer type="imap">
            <hostname>new.example</hostname><port>993</port>
            <socketType>SSL</socketType>
          </incomingServer>
          <outgoingServer type="smtp">
            <hostname>send.example</hostname><port>465</port>
            <socketType>SSL</socketType>
          </outgoingServer>
        </emailProvider></clientConfig>"#;
        let fixtures = Fixtures::new(&[(ispdb_url("c.example").as_str(), xml)]);
        let found = discover_with("jane@c.example", &fixtures).unwrap();
        assert_eq!(found.incoming.host, "new.example");
        assert_eq!(found.incoming.security, ConnectionSecurity::Tls);
    }

    #[test]
    fn an_address_with_a_reserved_character_is_escaped_into_the_query() {
        let fixtures = Fixtures::empty();
        let _ = discover_with("jane+lists@nowhere.example", &fixtures);
        let asked = fixtures.asked.borrow();
        assert!(asked[1].contains("jane%2Blists%40nowhere.example"), "{}", asked[1]);
    }

    #[test]
    fn a_malformed_address_is_refused_before_anything_is_asked() {
        let fixtures = Fixtures::empty();
        assert!(discover_with("not-an-address", &fixtures).is_err());
        assert!(fixtures.asked.borrow().is_empty());
    }

    #[test]
    fn every_source_says_where_it_came_from() {
        let described = [
            Source::Preset("google"),
            Source::Ispdb,
            Source::Domain("https://example.com/x".into()),
            Source::Guess,
        ]
        .map(|source| source.describe());
        assert!(described.iter().all(|line| !line.trim().is_empty()));
        // Each source reads as a different origin, so the reader can tell a
        // looked-up answer from a guessed one.
        for (index, line) in described.iter().enumerate() {
            assert!(
                described.iter().skip(index + 1).all(|other| other != line),
                "two sources describe themselves the same way"
            );
        }
    }

    #[test]
    fn a_preset_is_found_by_the_label_the_provider_row_shows() {
        for preset in PRESETS {
            assert_eq!(
                labelled(preset.label).map(|found| found.name),
                Some(preset.name)
            );
        }
        assert!(labelled("Other").is_none());
    }

    #[test]
    fn an_address_finds_the_preset_that_serves_its_domain() {
        assert_eq!(for_address("jane@gmail.com").map(|p| p.label), Some("Gmail"));
        assert_eq!(for_address("jane@YAHOO.COM").map(|p| p.label), Some("Yahoo"));
        assert!(for_address("jane@example.org").is_none());
        assert!(for_address("nonsense").is_none());
    }

    #[test]
    fn a_subdomain_of_a_served_domain_is_served_and_a_lookalike_is_not() {
        assert!(for_domain("mail.fastmail.com").is_some());
        // A domain that merely ends in the same letters is somebody else's.
        assert!(for_domain("notgmail.com").is_none());
    }

    /// The login side reads the provider off the server host when the file
    /// names none, so each preset's hosts have to fall under the provider
    /// it claims.
    #[test]
    fn each_preset_host_falls_under_the_login_provider_it_claims() {
        for preset in PRESETS {
            if !preset.does_oauth() {
                assert!(preset.oauth_provider().is_empty(), "{}", preset.label);
                continue;
            }
            let provider = crate::protocol::oauth::PROVIDERS
                .iter()
                .find(|provider| provider.name == preset.oauth_provider())
                .expect("the provider exists");
            for host in [preset.incoming.host, preset.outgoing.host] {
                assert!(
                    provider.hosts.iter().any(|served| host.ends_with(served)),
                    "{}: {host} is not under {}",
                    preset.label,
                    provider.name
                );
            }
        }
    }

    #[test]
    fn each_preset_names_a_reading_protocol_and_a_port_to_read_it_on() {
        for preset in PRESETS {
            assert_ne!(preset.incoming.protocol, Protocol::Smtp, "{}", preset.label);
            assert_eq!(preset.outgoing.protocol, Protocol::Smtp, "{}", preset.label);
            assert!(preset.incoming.port > 0, "{}", preset.label);
            assert!(preset.outgoing.port > 0, "{}", preset.label);
            assert!(!preset.incoming.host.is_empty(), "{}", preset.label);
            assert!(!preset.outgoing.host.is_empty(), "{}", preset.label);
            assert!(!preset.label.is_empty());
            assert!(!preset.domains.is_empty(), "{}", preset.label);
        }
    }
}

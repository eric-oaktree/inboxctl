//! Sidecar CLI for inboxctl — used for development and testing against the
//! mail backend without the GUI.

use std::process::exit;
use std::time::Duration;

use inboxctl::settings::config::Config;
use inboxctl::control;
use inboxctl::content::email::{Account, ServerConfig};
use inboxctl::protocol::imap_client;
use inboxctl::rules::rules_engine;
use inboxctl::store::EmailStore;
use inboxctl::sync;

/// How long `wait-for-start` gives the window before it gives up. A cold
/// start opens a database and a font stack, and a machine that is also
/// building something takes longer over both.
const START_TIMEOUT: Duration = Duration::from_secs(30);

fn main() {
    // `search 'mcp:<passphrase>'` shows what the passphrase gives an agent,
    // as the window's search box does.
    inboxctl::rules::rules_engine::parse::install_passphrase_lookup(inboxctl::control::mcp::passphrases::lookup);
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `--sock` ahead of the command, for the same reason `--db` is: what
    // follows a command belongs to that command.
    let socket = match args.first().map(String::as_str) {
        Some("--sock") => match args.get(1) {
            Some(path) => {
                let path = path.clone();
                args.drain(..2);
                Some(path)
            }
            None => {
                eprintln!("--sock needs a path");
                exit(2);
            }
        },
        Some(first) => match first.strip_prefix("--sock=") {
            Some("") | None => None,
            Some(path) => {
                let path = path.to_string();
                args.remove(0);
                Some(path)
            }
        },
        None => None,
    };
    if let Some(name) = args.first()
        && is_control_command(name)
    {
        match control_command(socket.as_deref(), name.clone(), &args[1..]) {
            Ok(()) => return,
            Err(error) => {
                eprintln!("error: {error}");
                exit(1);
            }
        }
    }
    if socket.is_some() {
        eprintln!("--sock names the control socket, and this command does not use it");
        exit(2);
    }
    // Only ahead of the subcommand, because everything after one is that
    // command's own words — a `search --db` is searching for "--db".
    let selected = match args.first().map(String::as_str) {
        Some("--db") => match args.get(1) {
            Some(path) => {
                let path = path.clone();
                args.drain(..2);
                Some(path)
            }
            None => {
                eprintln!("--db needs a path");
                exit(2);
            }
        },
        Some(first) => match first.strip_prefix("--db=") {
            Some("") | None => None,
            Some(path) => {
                let path = path.to_string();
                args.remove(0);
                Some(path)
            }
        },
        None => None,
    };
    if let Some(path) = selected {
        if let Err(existing) = EmailStore::set_default_path(path.as_str()) {
            eprintln!("{}", inboxctl::labels::cli::store_path_already_fixed_at(existing.display()));
            exit(1);
        }
        // A selected store is a curated one; the GUI stops synchronizing into
        // it and so does this.
        inboxctl::sync::set_offline();
    }
    let result = match args.first().map(String::as_str) {
        Some("sync") => sync(),
        Some("list") => list(&build_query(&args[1..])),
        Some("threaded") => threaded(&build_query(&args[1..])),
        Some("classify") => classify(),
        Some("folders") => folders(),
        Some("tree") => tree(),
        Some("tags") => tags(),
        Some("addresses") => match args.get(1).map(String::as_str) {
            None => addresses(),
            Some("reap") => addresses_reap(),
            Some("color") => match (args.get(2), args.get(3)) {
                (Some(addr), Some(color)) => addresses_color(addr, color),
                _ => {
                    eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_ADDRESSES_COLOR_ADDR);
                    exit(2);
                }
            },
            Some(other) => {
                eprintln!("{}", inboxctl::labels::cli::unknown_addresses_subcommand(other));
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_ADDRESSES_REAP_COLOR);
                exit(2);
            }
        },
        Some("search") => {
            // Each shell argument is one term; an argument with spaces was
            // quoted by the user and becomes a phrase — `search "Meta ads"`
            // just works. Arguments containing query-language syntax
            // (operators, field predicates, quotes) pass through raw, so
            // `search '(from:a or from:b) is:unread'` stays a query.
            let query = args[1..]
                .iter()
                .map(|arg| {
                    let is_plain = !arg.contains(['"', '(', ')', ':', '~', '=', '<', '>']);
                    if arg.contains(char::is_whitespace) && is_plain {
                        format!("\"{arg}\"")
                    } else {
                        arg.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_SEARCH_QUERY);
                exit(2);
            }
            search(&query)
        }
        Some("check") => check(&args[1..]),
        Some("autoconfig") => match args.get(1) {
            Some(address) => autoconfig(address),
            None => {
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_AUTOCONFIG_ADDRESS);
                exit(2);
            }
        },
        Some("oauth") => match args.get(1).map(String::as_str) {
            Some("login") => oauth_login(&args[2..]),
            Some("status") => oauth_status(args.get(2).map(String::as_str)),
            Some("logout") => oauth_logout(&args[2..]),
            other => {
                if let Some(other) = other {
                    eprintln!("{}", inboxctl::labels::cli::unknown_oauth_subcommand(other));
                }
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_OAUTH_LOGIN_STATUS);
                exit(2);
            }
        },
        Some("show") => match args.get(1).and_then(|a| a.parse::<i64>().ok()) {
            Some(id) => show(id),
            None => {
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_SHOW_ID);
                exit(2);
            }
        },
        Some("codes") => match parse_codes_args(&args[1..]) {
            Ok(parsed) => codes(&parsed),
            Err(complaint) => {
                eprintln!("{complaint}");
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_CODES);
                exit(2);
            }
        },
        Some("tag") => match args.get(1).and_then(|a| a.parse::<i64>().ok()) {
            Some(id) if args.len() > 2 => tag(id, &args[2..]),
            _ => {
                eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_TAG_ID_NAME);
                exit(2);
            }
        },
        Some(other) => {
            eprintln!("{}", inboxctl::labels::cli::unknown_command(other));
            usage();
            exit(2);
        }
        None => {
            usage();
            exit(2);
        }
    };
    if let Err(err) = result {
        eprintln!("error: {err}");
        exit(1);
    }
}

/// Whether a command is answered by a running window. The rest are
/// answered by the store on disk.
///
/// The demo vocabulary counts whatever this build is: a release binary
/// that recognises `screenshot` can say which build takes one, where a
/// binary that had never heard the word could only say it is not a
/// command.
fn is_control_command(name: &str) -> bool {
    let name = control::command::normalize(name);
    name == "wait-for-start"
        || control::command::COMMANDS.iter().any(|c| c.name == name)
        || control::command::DEMO_COMMANDS.iter().any(|c| c.name == name)
}

/// Runs one command against the window on the control socket and prints
/// what it said.
fn control_command(
    socket: Option<&str>,
    name: String,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let name = control::command::normalize(&name);
    #[cfg(not(demo))]
    if control::command::DEMO_COMMANDS.iter().any(|c| c.name == name) {
        return Err(inboxctl::labels::cli::works_window_which_only_demo_build(&name)
        .into());
    }
    // Without `--sock`, the window opened the socket the configuration
    // names, so that is the one to knock on.
    let path = match socket {
        Some(socket) => control::socket_path(socket)?,
        None => control::socket_path(&Config::load()?.remote.socket)?,
    };
    if name == "wait-for-start" {
        let timeout = match args.first() {
            Some(word) => control::command::parse_wait(word)
                .ok_or_else(|| inboxctl::labels::cli::not_duration(word))?,
            None => START_TIMEOUT,
        };
        return control::client::wait_for_start(&path, timeout);
    }
    if name == "mcp" && args.is_empty() {
        return mcp_relay(&path);
    }
    let response = control::client::Client::connect(&path)?.send(&name, args)?;
    if !response.ok {
        return Err(response.error.unwrap_or_else(|| inboxctl::labels::cli::WINDOW_REFUSED.to_string()).into());
    }
    match &response.result {
        serde_json::Value::Null => {}
        // A one-word answer reads better as itself than as a quoted string.
        serde_json::Value::String(text) => println!("{text}"),
        value => println!("{}", serde_json::to_string_pretty(value)?),
    }
    Ok(())
}

/// `mcp` with no message: the MCP server on standard input and output, the
/// way an agent's MCP client starts one. The window must be running; each
/// message is carried to it over the control socket.
fn mcp_relay(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut client: Option<control::client::Client> = None;
    let mut send = |line: &str| -> Result<serde_json::Value, String> {
        if client.is_none() {
            client = Some(control::client::Client::connect(path).map_err(|error| {
                inboxctl::labels::cli::mcp_window_not_running(&error)
            })?);
        }
        let sent = client.as_mut().expect("connected above").send("mcp", &[line.to_string()]);
        match sent {
            Ok(response) if response.ok => Ok(response.result),
            Ok(response) => Err(response.error.unwrap_or_else(|| inboxctl::labels::cli::WINDOW_REFUSED.to_string())),
            Err(error) => {
                // The window went away; the next message connects afresh.
                client = None;
                Err(inboxctl::labels::cli::mcp_window_not_running(&error))
            }
        }
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    control::mcp::relay(stdin.lock(), &mut stdout, &mut send)?;
    Ok(())
}

/// One line of the remote command list. A name too long for the column
/// takes the line to itself, so every description stays in line with the
/// rest.
fn remote_line(name: &str, help: &str) {
    const COLUMN: usize = 30;
    if name.len() > COLUMN {
        eprintln!("  {name}");
        eprintln!("  {:<COLUMN$} {help}", "");
    } else {
        eprintln!("  {name:<COLUMN$} {help}");
    }
}

fn usage() {
    eprintln!("{}", inboxctl::labels::cli::USAGE_INBOXCTL_CLI_DB_PATH_COMMAND);
    eprintln!("{}", inboxctl::labels::cli::INBOXCTL_CLI_SOCK_PATH_REMOTE_COMMAND);
    eprintln!();
    eprintln!("  --db <path>       read this store instead of the one under");
    eprintln!("{}", inboxctl::labels::cli::XDG_DATA_HOME_INBOXCTL_NEVER_SYNCHRONIZED);
    eprintln!("  --sock <path>     speak to the window listening on this socket");
    eprintln!("{}", inboxctl::labels::cli::INSTEAD_ONE_REMOTE_SOCKET_NAMES);
    eprintln!();
    eprintln!("commands:");
    eprintln!("{}", inboxctl::labels::cli::SYNC_FETCH_FIRST_ACCOUNT_IMAP_OR);
    eprintln!("{}", inboxctl::labels::cli::LIST_QUERY_LIST_STORED_MESSAGES_NEWEST);
    eprintln!("{}", inboxctl::labels::cli::USES_RULE_QUERY_LANGUAGE_WORDS_PHRASES);
    eprintln!("{}", inboxctl::labels::cli::FIELD_GLOB_FIELD_RE_FOLDER_TAG);
    eprintln!("{}", inboxctl::labels::cli::THREADED_QUERY_SAME_AS_LIST_BUT);
    eprintln!("{}", inboxctl::labels::cli::SHOW_ID_SHOW_STORED_MESSAGE);
    eprintln!("{}", inboxctl::labels::cli::CODES_IDS_OR_QUERY);
    eprintln!("{}", inboxctl::labels::cli::CODES_RUN_DETECTOR_OVER_STORED_MAIL);
    eprintln!("{}", inboxctl::labels::cli::CLASSIFY_RUN_RULES_FILE_OVER_ALL);
    eprintln!("{}", inboxctl::labels::cli::FOLDERS_LIST_FOLDERS_WITH_MESSAGE_COUNTS);
    eprintln!("{}", inboxctl::labels::cli::TREE_SHOW_FOLDER_HIERARCHY_WITH_MESSAGE);
    eprintln!("{}", inboxctl::labels::cli::TAGS_LIST_TAGS_WITH_MESSAGE_COUNTS);
    eprintln!("{}", inboxctl::labels::cli::ADDRESSES_LIST_ADDRESS_BOOK_REAPED_FROM);
    eprintln!("{}", inboxctl::labels::cli::ADDRESSES_REAP_REBUILD_ADDRESS_BOOK_FROM);
    eprintln!("{}", inboxctl::labels::cli::ADDRESSES_COLOR_ADDR_RRGGBB);
    eprintln!("{}", inboxctl::labels::cli::SET_OR_WITH_CLEAR_ADDRESS_S);
    eprintln!("{}", inboxctl::labels::cli::CHECK_ACCOUNT_READ_CONFIGURATION_REPORT_WHAT);
    eprintln!("{}", inboxctl::labels::cli::CONNECTION_OPTIONS_AMOUNT_CONNECT_ALSO_DIALS);
    eprintln!("{}", inboxctl::labels::cli::AUTOCONFIG_ADDRESS);
    eprintln!("{}", inboxctl::labels::cli::LOOK_ADDRESS_S_SERVERS_UP_PRINT);
    eprintln!("{}", inboxctl::labels::cli::BLOCK_PASTE_INTO_CONFIG_TOML);
    eprintln!("{}", inboxctl::labels::cli::OAUTH_LOGIN_ACCOUNT_INCOMING_OUTGOING);
    eprintln!("{}", inboxctl::labels::cli::SIGN_THROUGH_BROWSER_STORE_REFRESH_TOKEN);
    eprintln!("{}", inboxctl::labels::cli::OAUTH_STATUS_ACCOUNT);
    eprintln!("{}", inboxctl::labels::cli::SAY_WHICH_OAUTH_ACCOUNTS_SIGNED);
    eprintln!("{}", inboxctl::labels::cli::OAUTH_LOGOUT_ACCOUNT_INCOMING_OUTGOING);
    eprintln!("{}", inboxctl::labels::cli::FORGET_STORED_REFRESH_TOKEN);
    eprintln!();
    eprintln!("{}", inboxctl::labels::cli::REMOTE_COMMANDS_ANSWERED_BY_RUNNING_WINDOW);
    remote_line("wait-for-start", inboxctl::labels::cli::WAIT_UNTIL_WINDOW_ANSWERS_S_UNLESS);
    for command in control::command::commands() {
        let name = if command.args.is_empty() {
            command.name.to_string()
        } else {
            format!("{} {}", command.name, command.args)
        };
        remote_line(&name, command.help);
    }
    eprintln!();
}

fn tag(id: i64, specs: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (add, remove) =
        inboxctl::store::parse_tag_specs(specs.iter().map(String::as_str))?;
    let mut store = EmailStore::open_default()?;
    if store.get_message(id)?.is_none() {
        return Err(inboxctl::labels::cli::no_message_with_id(id).into());
    }
    store.set_manual_tags(id, &add, &remove)?;
    println!("{}", inboxctl::labels::cli::tags(id, store.tags_of(id)?.join(", ")));
    Ok(())
}

fn first_enabled_account(config: &Config) -> Result<&Account, Box<dyn std::error::Error>> {
    config
        .accounts
        .iter()
        .find(|a| a.enabled)
        .ok_or_else(|| inboxctl::labels::cli::NO_ENABLED_ACCOUNTS_CONFIGURED.into())
}

/// How long the browser is given to come back from the provider. A login
/// is a person reading consent screens, so it is minutes, not seconds.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// The account of that name, or the first enabled one when none is named.
fn account_named<'a>(
    config: &'a Config,
    name: Option<&str>,
) -> Result<&'a Account, Box<dyn std::error::Error>> {
    let Some(name) = name else { return first_enabled_account(config) };
    config
        .accounts
        .iter()
        .find(|account| account.name == name)
        .ok_or_else(|| {
            let known: Vec<&str> =
                config.accounts.iter().map(|account| account.name.as_str()).collect();
            inboxctl::labels::cli::no_account_called_configured(name, known.join(", ")).into()
        })
}

/// The half of an account a command names, or the half that uses OAuth
/// when it names none.
fn server_of<'a>(
    account: &'a Account,
    half: Option<&str>,
) -> Result<(&'static str, &'a ServerConfig), Box<dyn std::error::Error>> {
    match half {
        Some("incoming") => Ok(("incoming", &account.incoming)),
        Some("outgoing") => Ok(("outgoing", &account.outgoing)),
        Some(other) => Err(inboxctl::labels::cli::neither_incoming_nor_outgoing(other).into()),
        None if account.incoming.auth.oauth2().is_some() => Ok(("incoming", &account.incoming)),
        None if account.outgoing.auth.oauth2().is_some() => Ok(("outgoing", &account.outgoing)),
        None => Err(inboxctl::labels::cli::account_authenticates_with_both_halves_not(&account.name, account.incoming.auth.describe())
        .into()),
    }
}

/// Reports what each account's connection options amount to, and, with
/// `--connect`, whether they reach the servers they name.
///
/// The options themselves were already validated when the configuration
/// loaded, so reaching this at all means they hold together; what this
/// adds is saying so in one place, per account, including which OAuth
/// accounts have a login behind them and which are still waiting for one.
fn check(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let connect = args.iter().any(|arg| arg == "--connect");
    let named = args.iter().find(|arg| !arg.starts_with("--")).map(String::as_str);
    let config = Config::load()?;
    if config.accounts.is_empty() {
        return Err(inboxctl::labels::cli::NO_ACCOUNTS_CONFIGURED.into());
    }
    // A misspelled name would otherwise report nothing and look like a
    // clean bill of health.
    if let Some(name) = named {
        account_named(&config, Some(name))?;
    }
    let mut failures = 0;
    for account in &config.accounts {
        let state = if account.enabled { "" } else { " (disabled)" };
        if named.is_some_and(|name| name != account.name) {
            continue;
        }
        println!("{}{state}", account.name);
        for (half, server) in
            [("incoming", &account.incoming), ("outgoing", &account.outgoing)]
        {
            println!(
                "  {half:<8} {}://{}:{} {}, {}",
                server.protocol.as_str(),
                server.host,
                server.port,
                server.security.as_str(),
                server.auth.describe()
            );
            if let Some(oauth) = server.auth.oauth2() {
                match oauth.provider(&server.host) {
                    Some(provider) => println!("           provider {}", provider.name),
                    None => println!("{}", inboxctl::labels::cli::ENDPOINTS_GIVEN_CONFIGURATION),
                }
                println!(
                    "           {}",
                    if !oauth.needs_login() {
                        inboxctl::labels::cli::TOKEN_COMES_FROM_COMMAND.to_string()
                    } else if inboxctl::protocol::oauth::is_signed_in(server, oauth) {
                        inboxctl::labels::cli::SIGNED.to_string()
                    } else {
                        inboxctl::labels::cli::not_signed_run_inboxctl_cli_oauth(&account.name)
                    }
                );
            }
            if connect && account.enabled {
                match dial(account, half) {
                    Ok(note) => println!("           reached: {note}"),
                    Err(error) => {
                        failures += 1;
                        println!("           unreachable: {error}");
                    }
                }
            }
        }
    }
    if failures > 0 {
        return Err(inboxctl::labels::cli::server_s_could_not_reached(failures).into());
    }
    Ok(())
}

/// Looks an address's servers up and prints them as the `[[accounts]]`
/// block they would be written as, so a first run is a paste rather than
/// five hostnames typed from a support page.
fn autoconfig(address: &str) -> Result<(), Box<dyn std::error::Error>> {
    use inboxctl::protocol::autoconfig::{Endpoint, split_address};

    let (_, domain) = split_address(address)?;
    let found = inboxctl::protocol::autoconfig::discover(address)?;
    println!("# {}", found.source.describe());
    if let Some(name) = &found.display_name {
        println!("# {name}");
    }
    println!();
    println!("[[accounts]]");
    println!("name = {}", toml_string(domain));
    println!("email_address = {}", toml_string(address));
    let server = |heading: &str, endpoint: &Endpoint| {
        println!();
        println!("[{heading}]");
        println!("protocol = {}", toml_string(endpoint.protocol.as_str()));
        println!("host = {}", toml_string(&endpoint.host));
        println!("port = {}", endpoint.port);
        println!("security = {}", toml_string(endpoint.security.as_str()));
        println!("username = {}", toml_string(&endpoint.username));
        match endpoint.oauth_provider {
            Some(provider) => {
                println!(
                    "auth = {{ oauth2 = {{ provider = {}, client_id = \"YOUR_CLIENT_ID\" }} }}",
                    toml_string(provider)
                );
                println!("{}", inboxctl::labels::cli::client_id_comment(provider));
            }
            None => println!("{}", inboxctl::labels::cli::AUTH_PASSWORD),
        }
    };
    server("accounts.incoming", &found.incoming);
    server("accounts.outgoing", &found.outgoing);
    Ok(())
}

/// A TOML basic string. Everything printed here is a hostname, an address
/// or a keyword, so the two characters TOML would misread are enough.
fn toml_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Opens one half of an account and closes it again, so a `check
/// --connect` says whether the credentials work without moving any mail.
fn dial(account: &Account, half: &str) -> Result<String, Box<dyn std::error::Error>> {
    use inboxctl::content::email::Protocol;
    match (half, account.incoming.protocol) {
        ("incoming", Protocol::Jmap) => {
            let client = inboxctl::protocol::jmap_client::connect(account)?;
            let mailboxes = client.list_mailboxes()?;
            Ok(inboxctl::labels::cli::mailbox_es(mailboxes.len()))
        }
        ("incoming", Protocol::Pop3) => {
            let mut session = inboxctl::protocol::pop3_client::connect(account)?;
            let entries = session.entries()?;
            // Reading the newest message's headers proves the credentials
            // reach the mail as well as the login, and TOP leaves the mailbox
            // exactly as it was found.
            if let Some(newest) = entries.last() {
                session.top(newest.number, 0)?;
            }
            session.quit()?;
            Ok(inboxctl::labels::count(entries.len(), "message", "messages"))
        }
        ("incoming", _) => {
            let mut session = imap_client::connect(account)?;
            let folders = session.list(None, Some("*"))?.len();
            session.logout()?;
            Ok(inboxctl::labels::count(folders, "folder", "folders"))
        }
        _ => {
            inboxctl::protocol::smtp_client::probe(&account.outgoing, &account.email_address.0)?;
            Ok("authenticated".to_string())
        }
    }
}

/// Signs an account in: prints the URL to open, waits for the browser to
/// come back on the loopback listener, and stores the refresh token.
fn oauth_login(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load()?;
    let account = account_named(&config, args.first().map(String::as_str))?;
    let (half, server) = server_of(account, args.get(1).map(String::as_str))?;
    let oauth = server
        .auth
        .oauth2()
        .ok_or_else(|| inboxctl::labels::cli::s_server_does_not_use_oauth(&account.name, half))?;
    let login = inboxctl::protocol::oauth::begin_login(server, oauth)?;
    println!("{}", inboxctl::labels::cli::open_this_browser_sign_n(&account.name));
    println!("{}\n", login.url);
    println!("{}", inboxctl::labels::cli::WAITING_PROVIDER_SEND_BROWSER_BACK);
    let granted = login.finish(LOGIN_TIMEOUT)?;
    match granted.refresh_token {
        Some(_) => println!("{}", inboxctl::labels::cli::SIGNED_REFRESH_TOKEN_STORED_THIS_WILL),
        // Without one, every start would need this exchange again, which
        // is better said now than at the next launch.
        None => println!(
            "Signed in, but the provider issued no refresh token, so the access token \
             expires in {}s and this login will be needed again. For Google, the client \
             must be a Desktop app client.",
            granted.expires_in
        ),
    }
    Ok(())
}

/// Says which OAuth halves have a login behind them.
fn oauth_status(named: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load()?;
    let mut found = false;
    for account in &config.accounts {
        if named.is_some_and(|name| name != account.name) {
            continue;
        }
        for (half, server) in [("incoming", &account.incoming), ("outgoing", &account.outgoing)]
        {
            let Some(oauth) = server.auth.oauth2() else { continue };
            found = true;
            let state = if !oauth.needs_login() {
                inboxctl::labels::cli::TOKEN_FROM_COMMAND
            } else if inboxctl::protocol::oauth::is_signed_in(server, oauth) {
                inboxctl::labels::cli::SIGNED
            } else {
                inboxctl::labels::cli::NOT_SIGNED
            };
            println!("{:<20} {half:<8} {:<24} {state}", account.name, server.host);
        }
    }
    if !found {
        println!("{}", inboxctl::labels::cli::NO_ACCOUNT_USES_OAUTH);
    }
    Ok(())
}

/// Forgets a stored refresh token. The provider still holds the grant;
/// revoking that is done in the provider's own account settings.
fn oauth_logout(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load()?;
    let account = account_named(&config, args.first().map(String::as_str))?;
    let (half, server) = server_of(account, args.get(1).map(String::as_str))?;
    let oauth = server
        .auth
        .oauth2()
        .ok_or_else(|| inboxctl::labels::cli::s_server_does_not_use_oauth(&account.name, half))?;
    inboxctl::protocol::oauth::sign_out(server, oauth)?;
    println!("{}", inboxctl::labels::cli::forgot_stored_token(&account.name, half));
    Ok(())
}

fn sync() -> Result<(), Box<dyn std::error::Error>> {
    if inboxctl::sync::offline() {
        return Err(inboxctl::labels::cli::STORE_SELECTED_WITH_DB_NOT_SYNCHRONIZED.into());
    }
    let config = Config::load()?;
    let account = first_enabled_account(&config)?;
    let mut store = EmailStore::open_default()?;
    let summary = match account.incoming.protocol {
        inboxctl::content::email::Protocol::Jmap => {
            let client = inboxctl::protocol::jmap_client::connect(account)?;
            inboxctl::sync::jmap::sync_account(&mut store, account, &client, |_| Ok(()))?
        }
        _ => {
            let mut session = imap_client::connect(account)?;
            let summary = sync::sync_all_folders(&mut store, account, &mut session)?;
            session.logout()?;
            summary
        }
    };

    println!("{}", inboxctl::labels::cli::synced_folder_s_missing_message_s(summary.folders, summary.new_messages, summary.refreshed_flags, summary.removed_messages, summary.reaped_addresses, store.message_count()?));
    Ok(())
}

/// Joins CLI arguments into one rule-language query. Each shell argument is
/// one term; an argument with spaces was quoted by the user and becomes a
/// phrase — `list "Meta ads"` just works. Arguments containing query-language
/// syntax (operators, field predicates, quotes) pass through raw, so
/// `list '(from:a or from:b) is:unread'` stays a query.
fn build_query(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            let is_plain = !arg.contains(['"', '(', ')', ':', '~', '=', '<', '>']);
            if arg.contains(char::is_whitespace) && is_plain {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Resolves a query's `addresslist:`/`subjectlist:` references: address
/// lists from their own files under the config directory, subject lists
/// from the rules file, each read only when the query names one. A
/// reference nothing backs is an error.
fn resolve_lists(
    pred: &rules_engine::Pred,
) -> Result<rules_engine::Lists, Box<dyn std::error::Error>> {
    let lists = rules_engine::resolve_lists([pred])?;
    let missing = rules_engine::unknown_list_refs(pred, &lists);
    if !missing.is_empty() {
        return Err(
            inboxctl::labels::cli::query_references_undefined_list_s(missing.join(", ")).into(),
        );
    }
    Ok(lists)
}

/// Runs `query` through the tiered planner (indexed SQL/FTS narrowing, then
/// per-row residual verification), newest first, uncapped. An empty query
/// lists everything. Unlike the GUI's forgiving search box, a query that
/// does not parse is an error here.
fn run_tiered(
    store: &EmailStore,
    query: &str,
) -> Result<Vec<inboxctl::store::ListedRow>, Box<dyn std::error::Error>> {
    let now = chrono::Utc::now().timestamp();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return inboxctl::rules::query::run_query(store, "", u32::MAX, now);
    }
    let pred = rules_engine::parse::parse_query(trimmed)
        .map_err(|err| inboxctl::labels::cli::invalid_query(&err))?;
    let lists = resolve_lists(&pred)?;
    inboxctl::rules::query::run_pred(store, &pred, &lists, u32::MAX, now)
}

fn list(query: &str) -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let rows = run_tiered(&store, query)?;
    if rows.is_empty() {
        if query.trim().is_empty() {
            eprintln!("{}", inboxctl::labels::cli::STORE_EMPTY_RUN_INBOXCTL_CLI_SYNC);
        } else {
            eprintln!("{}", inboxctl::labels::cli::NO_MATCHES);
        }
        return Ok(());
    }
    print_rows(&rows);
    Ok(())
}

fn threaded(query: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::HashMap;

    let store = EmailStore::open_default()?;
    let rows = run_tiered(&store, query)?;
    if rows.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::NO_MATCHES);
        return Ok(());
    }

    // Group by the ingest-time thread id; rows arrive newest first, so
    // first-seen order is already "threads by their newest message".
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let thread_of = store.thread_ids_of(&ids)?;
    let mut order: Vec<i64> = Vec::new();
    let mut threads: HashMap<i64, Vec<&inboxctl::store::ListedRow>> = HashMap::new();
    for row in &rows {
        let tid = thread_of[&row.id];
        threads
            .entry(tid)
            .or_insert_with(|| {
                order.push(tid);
                Vec::new()
            })
            .push(row);
    }

    for tid in &order {
        let members = &threads[tid];
        if let [row] = members.as_slice() {
            print_rows(std::slice::from_ref(*row));
            continue;
        }
        // Oldest first within a thread; the group's last row is the oldest.
        let first = members.last().expect(inboxctl::labels::cli::NON_EMPTY_THREAD);
        println!("● {} ({} messages)", strip_reply_prefix(&first.subject), members.len());
        for row in members.iter().rev() {
            println!(
                "  {:>6}  {:<48}  {}",
                row.id,
                format_from(&row.from_name, &row.from_addr),
                row.subject
            );
        }
    }
    Ok(())
}

/// Drops leading `Re:` / `Fwd:` / `Odp:` chains for thread headings.
fn strip_reply_prefix(subject: &str) -> &str {
    let mut s = subject.trim();
    loop {
        let lower = s.to_lowercase();
        let Some(rest) = ["re:", "fwd:", "fw:", "odp:"]
            .iter()
            .find_map(|p| lower.starts_with(p).then(|| &s[p.len()..]))
        else {
            return s;
        };
        s = rest.trim_start();
    }
}

fn classify() -> Result<(), Box<dyn std::error::Error>> {
    let rules = rules_engine::load_rules_file()?;
    if rules.rules.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::NO_RULES_CONFIGURED_CONFIG_INBOXCTL_RULES);
    } else {
        println!("{}", inboxctl::labels::cli::loaded_rule_s(rules.rules.len()));
    }

    let mut store = EmailStore::open_default()?;
    let now = chrono::Utc::now().timestamp();
    let t_load = std::time::Instant::now();
    inboxctl::rules::query::refresh_thread_keys(&mut store, &rules, now)?;
    store.ensure_threads()?;
    let t_load = t_load.elapsed();

    // The folders the rules name, whether or not anything matches them today.
    let declared = rules_engine::declared_folders(&rules);
    store.declare_folders(&declared)?;
    if !declared.is_empty() {
        println!("{}", inboxctl::labels::cli::declared_folder_s_named_by_file(declared.len()));
    }

    // SQL narrows each rule's candidates; only their union is evaluated
    // in memory, and everything else defaults inside apply_outcomes.
    let t_eval = std::time::Instant::now();
    let outcomes = inboxctl::rules::query::classify_store(&store, &rules, now)?;
    let mut fired_total = 0usize;
    let mut conflict_count = 0usize;
    let mut pending_total = 0usize;
    for (id, outcome) in &outcomes {
        fired_total += outcome.fired;
        pending_total += outcome.pending.len();
        if !outcome.conflicts.is_empty() {
            conflict_count += 1;
            eprintln!("{}", inboxctl::labels::cli::conflict_message(id, outcome.conflicts.join("; ")));
        }
        for warning in &outcome.warnings {
            eprintln!("{}", inboxctl::labels::cli::warning_on_message(id, warning));
        }
    }
    let t_eval = t_eval.elapsed();

    let t_apply = std::time::Instant::now();
    store.apply_outcomes(&outcomes)?;
    store.rank_folders(&rules_engine::folder_rankings(&rules))?;
    // This pass covered every message, so whatever the sync writers queued
    // for a delta run has just been done.
    store.take_reclassify_queue()?;
    let physical = inboxctl::rules::query::physical_moves(&outcomes);
    if !physical.archive.is_empty() {
        let moved = store.archive_except_trash(&physical.archive)?;
        println!("{}", inboxctl::labels::cli::archived_count(moved));
    }
    if !physical.moves.is_empty() {
        let moved = store.move_by_rule(&physical.moves)?;
        println!("{}", inboxctl::labels::cli::moved_count(moved));
    }
    if !physical.delete.is_empty() {
        let deleted = store.delete_by_rule(&physical.delete)?;
        println!("{}", inboxctl::labels::cli::deleted_count(deleted));
    }
    let t_apply = t_apply.elapsed();

    println!("{}", inboxctl::labels::cli::classified_candidate_message_s_rule_firings(outcomes.len(), store.message_count()?, fired_total, conflict_count, pending_total));
    eprintln!("{}", inboxctl::labels::cli::timing_load_eval_apply(t_load, t_eval, t_apply));
    for (path, count) in store.folders_with_counts()? {
        println!("{count:>6}  {path}");
    }
    Ok(())
}

fn folders() -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let folders = store.folders_with_counts()?;
    if folders.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::NO_FOLDERS_RUN_INBOXCTL_CLI_CLASSIFY);
        return Ok(());
    }
    for (path, count) in folders {
        println!("{count:>6}  {path}");
    }
    Ok(())
}

fn tree() -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let folders = store.folders_with_counts()?;
    if folders.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::NO_FOLDERS_RUN_INBOXCTL_CLI_CLASSIFY);
        return Ok(());
    }
    // Paths sort lexicographically, so children directly follow their parent;
    // print each new segment at its depth, count on the folder's own line.
    let mut prev: Vec<&str> = Vec::new();
    for (path, count) in &folders {
        let segments: Vec<&str> = path.split('/').collect();
        let shared = segments
            .iter()
            .zip(&prev)
            .take_while(|(a, b)| a == b)
            .count();
        for (depth, segment) in segments.iter().enumerate().skip(shared) {
            let indent = "  ".repeat(depth);
            if depth == segments.len() - 1 {
                println!("{indent}{segment} ({count})");
            } else {
                println!("{indent}{segment}");
            }
        }
        prev = segments;
    }
    Ok(())
}

fn tags() -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let tags = store.tags_with_counts()?;
    if tags.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::NO_TAGS_RUN_INBOXCTL_CLI_CLASSIFY);
        return Ok(());
    }
    for (tag, count) in tags {
        println!("{count:>6}  {tag}");
    }
    Ok(())
}

fn addresses() -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let entries = store.address_book()?;
    if entries.is_empty() {
        eprintln!("{}", inboxctl::labels::cli::ADDRESS_BOOK_EMPTY_RUN_INBOXCTL_CLI);
        return Ok(());
    }
    println!("{:>6}  {:>6}  {:<40}  {:<30}", "seen", "picked", "address", "name");
    for entry in entries.iter() {
        let name = entry.name.as_deref().unwrap_or("");
        let color = entry.color.as_deref().unwrap_or("");
        println!(
            "{:>6}  {:>6}  {:<40}  {:<30}  {}",
            entry.seen_count, entry.picked_count, entry.addr, name, color
        );
    }
    Ok(())
}

fn addresses_reap() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = EmailStore::open_default()?;
    let count = store.reap_addresses()?;
    println!("{}", inboxctl::labels::cli::reaped_count(count));
    Ok(())
}

fn addresses_color(addr: &str, color: &str) -> Result<(), Box<dyn std::error::Error>> {
    let color = match color {
        "-" => None,
        c => {
            let valid = c.len() == 7
                && c.starts_with('#')
                && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
            if !valid {
                return Err(inboxctl::labels::cli::invalid_color_expected_rrggbb_or(c).into());
            }
            Some(c)
        }
    };
    let mut store = EmailStore::open_default()?;
    store.set_address_color(addr, color)?;
    match color {
        Some(c) => println!("{addr}: color {c}"),
        None => println!("{}", inboxctl::labels::cli::color_cleared(addr)),
    }
    Ok(())
}

/// `search` is a `list` alias kept for muscle memory; both use the tiered
/// planner.
fn search(query: &str) -> Result<(), Box<dyn std::error::Error>> {
    list(query)
}

fn show(id: i64) -> Result<(), Box<dyn std::error::Error>> {
    let store = EmailStore::open_default()?;
    let Some(m) = store.get_message(id)? else {
        eprintln!("{}", inboxctl::labels::cli::no_message_with_id(id));
        exit(1);
    };
    println!("Id:      {}", m.id);
    println!("From:    {}", format_from(&m.from_name, &m.from_addr));
    println!("To:      {}", m.to_addrs);
    if !m.cc_addrs.is_empty() {
        println!("Cc:      {}", m.cc_addrs);
    }
    println!("Subject: {}", m.subject);
    let date = chrono::DateTime::from_timestamp(m.date, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %z").to_string())
        .unwrap_or_else(|| m.date.to_string());
    println!("Date:    {date}");
    if let Some(folder) = m.imap_folder.as_deref().filter(|path| !path.is_empty()) {
        println!("Folder:  {folder}");
    }
    println!();
    match m.body_text {
        Some(text) if !text.is_empty() => println!("{text}"),
        _ => println!("{}", inboxctl::labels::cli::NO_TEXT_BODY_STORED),
    }
    Ok(())
}

/// What `codes` was asked to read, and how to report it.
#[derive(Debug, Default, PartialEq)]
struct CodesArgs {
    /// Messages named by id. Empty means `query` picks them.
    ids: Vec<i64>,
    query: String,
    explain: bool,
    misses: bool,
    limit: Option<usize>,
}

/// Flags may come anywhere, so `codes 80945 --explain` and
/// `codes --explain 80945` are the same. Arguments that are all numbers
/// are ids; anything else is a query, as `list` reads one.
fn parse_codes_args(args: &[String]) -> Result<CodesArgs, String> {
    let mut parsed = CodesArgs::default();
    let mut words = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--explain" => parsed.explain = true,
            "--misses" => parsed.misses = true,
            "--limit" => {
                let limit = rest.next().and_then(|n| n.parse().ok());
                parsed.limit =
                    Some(limit.ok_or(inboxctl::labels::cli::CODES_LIMIT_NEEDS_A_NUMBER)?);
            }
            flag if flag.starts_with("--") => {
                return Err(inboxctl::labels::cli::codes_unknown_flag(flag));
            }
            _ => words.push(arg.clone()),
        }
    }
    let ids: Option<Vec<i64>> = words.iter().map(|word| word.parse().ok()).collect();
    match ids {
        Some(ids) if !ids.is_empty() => parsed.ids = ids,
        _ => parsed.query = build_query(&words),
    }
    Ok(parsed)
}

/// Runs the verification code detector over stored mail and prints what
/// it found, one message per line as it goes. Nothing is written and no
/// notification is posted: this is for reading how the detector reads.
fn codes(args: &CodesArgs) -> Result<(), Box<dyn std::error::Error>> {
    use inboxctl::content::code_detect::{explain, Mail};

    let store = EmailStore::open_read_only(EmailStore::default_path())?;
    let mut ids = if args.ids.is_empty() {
        run_tiered(&store, &args.query)?.into_iter().map(|row| row.id).collect()
    } else {
        args.ids.clone()
    };
    if let Some(limit) = args.limit {
        ids.truncate(limit);
    }

    let (mut read, mut found) = (0usize, 0usize);
    for id in ids {
        let Some(message) = store.get_message(id)? else {
            eprintln!("{}", inboxctl::labels::cli::no_message_with_id(id));
            continue;
        };
        let reading = explain(&Mail {
            subject: &message.subject,
            from_addr: &message.from_addr,
            body_text: message.body_text.as_deref().unwrap_or_default(),
            body_html: message.body_html.as_deref(),
        });
        read += 1;
        if reading.code.is_some() {
            found += 1;
        }
        if args.misses && reading.code.is_some() {
            continue;
        }
        let code = match &reading.code {
            Some(code) => match &code.domain {
                Some(domain) => format!("{} @{domain}", code.value),
                None => code.value.clone(),
            },
            None => "-".to_string(),
        };
        let date = chrono::DateTime::from_timestamp(message.date, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        println!(
            "{:>6}  {date}  {code:<28}  {:<40}  {}",
            message.id,
            format_from(&message.from_name, &message.from_addr),
            message.subject
        );
        if args.explain {
            print_explanation(&reading);
        }
    }
    eprintln!("{}", inboxctl::labels::cli::codes_summary(read, found));
    Ok(())
}

fn print_explanation(reading: &inboxctl::content::code_detect::Explanation) {
    use inboxctl::labels::cli as lb;

    const INDENT: &str = "        ";
    match reading.phrase {
        Some(phrase) => println!("{INDENT}{}", lb::codes_phrase(phrase)),
        None => println!("{INDENT}{}", lb::CODES_NO_PHRASE),
    }
    println!("{INDENT}{}", lb::codes_threshold(inboxctl::content::code_detect::THRESHOLD));
    if reading.candidates.is_empty() {
        println!("{INDENT}{}", lb::CODES_NO_CANDIDATES);
    }
    for candidate in &reading.candidates {
        let reasons = candidate
            .reasons
            .iter()
            .map(|(reason, points)| format!("{} {points:+}", reason_label(*reason, *points)))
            .collect::<Vec<_>>()
            .join(", ");
        println!("{INDENT}{:<10} {:>3}  {reasons}", candidate.value, candidate.score);
    }
    println!();
}

fn reason_label(reason: inboxctl::content::code_detect::Reason, points: i32) -> &'static str {
    use inboxctl::content::code_detect::Reason;
    use inboxctl::labels::cli as lb;

    match reason {
        Reason::Shape if points > 0 => lb::REASON_SIX_DIGITS,
        Reason::Shape => lb::REASON_LETTERS_AND_DIGITS,
        Reason::Phrase => lb::REASON_PHRASE_BEFORE,
        Reason::BareWord => lb::REASON_BARE_WORD_BEFORE,
        Reason::PhraseAfter => lb::REASON_PHRASE_AFTER,
        Reason::Distractor => lb::REASON_DISTRACTOR,
        Reason::Subject => lb::REASON_SUBJECT,
        Reason::OwnLine => lb::REASON_OWN_LINE,
        Reason::Emphasized => lb::REASON_EMPHASIZED,
    }
}

fn format_from(name: &Option<String>, addr: &str) -> String {
    match name {
        Some(name) => format!("{name} <{addr}>"),
        None => addr.to_string(),
    }
}

fn print_rows(rows: &[inboxctl::store::ListedRow]) {
    for row in rows {
        println!(
            "{:>6}  {:<50}  {}",
            row.id,
            format_from(&row.from_name, &row.from_addr),
            row.subject
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn codes_takes_its_flags_before_or_after_the_ids() {
        let after = parse_codes_args(&args(&["80945", "--explain"])).expect("after");
        let before = parse_codes_args(&args(&["--explain", "80945"])).expect("before");
        assert_eq!(after, before);
        assert_eq!(after.ids, vec![80945]);
        assert!(after.explain);
    }

    #[test]
    fn codes_reads_anything_but_numbers_as_a_query() {
        let parsed =
            parse_codes_args(&args(&["subject:/code/", "--misses", "--limit", "50"])).expect("query");
        assert!(parsed.ids.is_empty());
        assert_eq!(parsed.query, "subject:/code/");
        assert!(parsed.misses);
        assert_eq!(parsed.limit, Some(50));
        // A number among words is part of the query, not an id.
        let mixed = parse_codes_args(&args(&["from:bank", "481923"])).expect("mixed");
        assert!(mixed.ids.is_empty());
    }

    #[test]
    fn codes_refuses_a_flag_it_does_not_know_and_a_limit_without_a_number() {
        assert!(parse_codes_args(&args(&["--explian"])).is_err());
        assert!(parse_codes_args(&args(&["--limit"])).is_err());
        assert!(parse_codes_args(&args(&["--limit", "many"])).is_err());
    }
}

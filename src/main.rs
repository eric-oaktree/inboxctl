use std::path::PathBuf;

use inboxctl::store::EmailStore;
use inboxctl::sync;

const USAGE: &str = "\
usage: inboxctl [--db <path>] [--config-home <path>] [--sock <path>] [--online]

  --db <path>           read and write this store instead of the one under
                        $XDG_DATA_HOME/inboxctl; implies --offline
  --config-home <path>  read the configuration, and keep the window's own
                        state, under this directory instead of the usual
                        ones; a whole instance in one place
  --sock <path>         open the control socket here instead of where
                        [remote] socket says, and open it even if [remote]
                        enabled is false
  --no-sock             do not open a control socket
  --no-activate         open the window without making this the active
                        application, for a run driven over the control
                        socket that must not take the desktop's focus
  --online              synchronize configured accounts even with --db
  --offline             do not synchronize
  -h, --help            print this message
";

struct Options {
    db: Option<PathBuf>,
    /// `None` until `--online` or `--offline` says so; `--db` decides the
    /// rest.
    online: Option<bool>,
    /// Where the configuration and the window's own state live, when the
    /// command line moves them.
    config_home: Option<PathBuf>,
    /// `Some(path)` opens the control socket there whatever the file says;
    /// `Some("")` for `--no-sock`, which closes it whatever the file says.
    /// `None` leaves the decision to `[remote]`.
    socket: Option<String>,
    /// False for `--no-activate`: show the window, but leave the active
    /// application where it was.
    activate: bool,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options =
        Options { db: None, online: None, config_home: None, socket: None, activate: true };
    let mut args = args;
    let value = |name: &str, args: &mut dyn Iterator<Item = String>| {
        args.next().ok_or_else(|| format!("{name} needs a path"))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => options.db = Some(PathBuf::from(value("--db", &mut args)?)),
            "--config-home" => {
                options.config_home = Some(PathBuf::from(value("--config-home", &mut args)?));
            }
            "--sock" => options.socket = Some(value("--sock", &mut args)?),
            "--no-sock" => options.socket = Some(String::new()),
            "--no-activate" => options.activate = false,
            "--online" => options.online = Some(true),
            "--offline" => options.online = Some(false),
            "-h" | "--help" => return Err(String::new()),
            other => match joined(other) {
                Some(("--db", path)) => options.db = Some(PathBuf::from(path)),
                Some(("--config-home", path)) => options.config_home = Some(PathBuf::from(path)),
                Some(("--sock", path)) => options.socket = Some(path.to_string()),
                _ => return Err(format!("unknown argument: {other}")),
            },
        }
    }
    Ok(options)
}

/// `--db=path` split into its switch and its value; `None` for anything
/// that is not a switch written that way, or that was written with nothing
/// after the `=`.
fn joined(arg: &str) -> Option<(&str, &str)> {
    let (name, value) = arg.split_once('=')?;
    (!value.is_empty()).then_some((name, value))
}

/// Points the configuration, the state and the cache at `home`.
///
/// A script needs a whole instance somewhere disposable: its own accounts,
/// its own folder tree, its own window geometry. Setting the directories
/// the program already reads is what does that; a second path for every
/// file would be the other way, and a worse one.
fn set_config_home(home: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|error| format!("{}: {error}", home.display()))?;
    let home = home
        .canonicalize()
        .map_err(|error| format!("{}: {error}", home.display()))?;
    // SAFETY: nothing else is running yet. This is the first thing main
    // does, before any worker thread exists and before anything has read
    // an environment variable.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_CACHE_HOME", home.join("cache"));
    }
    Ok(())
}

fn main() {
    // Argument handling comes first so `--help` and a mistyped switch answer
    // without touching the credential cache or the store.
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("inboxctl: {message}");
            }
            eprint!("{USAGE}");
            std::process::exit(if message.is_empty() { 0 } else { 2 });
        }
    };

    // A path written in a message body is read from the home directory,
    // whether the program was started from a terminal or from the Finder.
    // A path on the command line was written against where the command
    // was typed, and is fixed up before the move.
    let mut options = options;
    options.db = options.db.map(|path| std::path::absolute(&path).unwrap_or(path));
    options.config_home =
        options.config_home.map(|path| std::path::absolute(&path).unwrap_or(path));
    if let Some(home) = dirs::home_dir()
        && let Err(error) = std::env::set_current_dir(&home)
    {
        eprintln!("inboxctl: cannot work from {}: {error}", home.display());
    }

    // Before anything reads a path: the store's default location, the
    // configuration and the installation id all come off these.
    if let Some(home) = &options.config_home
        && let Err(error) = set_config_home(home)
    {
        eprintln!("inboxctl: cannot use that configuration home: {error}");
        std::process::exit(1);
    }

    // An editor opened later runs with the login shell's PATH; asking for
    // it now keeps the first one from waiting on the shell.
    inboxctl::shared::login_env::warm();

    // A curated store stays curated: pointing at one turns synchronization
    // off unless the command line insists otherwise.
    let online = options.online.unwrap_or(options.db.is_none());
    if let Some(path) = options.db
        && let Err(existing) = EmailStore::set_default_path(path) {
            eprintln!("inboxctl: store path already fixed at {}", existing.display());
            std::process::exit(1);
        }
    if !online {
        sync::set_offline();
    }

    // Generated on the first start and read from the cache on every later
    // one; it keys the cached credentials the first connection asks for.
    inboxctl::installation::id();

    // `mcp:<passphrase>` in the search box shows the mail that passphrase
    // gives an agent.
    inboxctl::rules::rules_engine::parse::install_passphrase_lookup(inboxctl::control::mcp::passphrases::lookup);
    // A copy of the passphrases in the clear that a crash left behind.
    if let Ok(keeper) = inboxctl::control::mcp::passphrases::Keeper::installed() {
        keeper.discard_working_copy();
    }

    let mut config = match inboxctl::settings::config::Config::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("failed to load configuration: {err}");
            std::process::exit(1);
        }
    };
    // The command line is the louder of the two: a script names its own
    // socket so that it never reaches the window a reader has open.
    if let Some(socket) = options.socket {
        config.remote.enabled = !socket.is_empty();
        config.remote.socket = socket;
    }
    if let Err(err) = inboxctl::gui::run(config, options.activate) {
        eprintln!("inboxctl: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn options(args: &[&str]) -> super::Options {
        parse(args.iter().map(|arg| arg.to_string())).expect("parses")
    }

    #[test]
    fn a_bare_invocation_selects_the_default_store_and_stays_online() {
        let options = options(&[]);
        assert!(options.db.is_none());
        assert!(options.online.unwrap_or(options.db.is_none()));
        // Nothing said about the socket leaves the decision to the file.
        assert!(options.socket.is_none());
        assert!(options.config_home.is_none());
        // A window opened by hand is the one the reader wants in front.
        assert!(options.activate);
    }

    #[test]
    fn no_activate_opens_the_window_without_taking_the_focus() {
        assert!(!options(&["--no-activate"]).activate);
        // It says nothing about the store or the socket.
        let alone = options(&["--no-activate"]);
        assert!(alone.db.is_none());
        assert!(alone.socket.is_none());
    }

    #[test]
    fn a_selected_store_is_offline_unless_the_command_line_insists() {
        let separated = options(&["--db", "/tmp/other.db"]);
        assert_eq!(separated.db.as_deref(), Some(std::path::Path::new("/tmp/other.db")));
        assert!(!separated.online.unwrap_or(separated.db.is_none()));

        let joined = options(&["--db=/tmp/other.db"]);
        assert_eq!(joined.db, separated.db);

        let insisted = options(&["--db", "/tmp/other.db", "--online"]);
        assert!(insisted.online.unwrap_or(insisted.db.is_none()));
    }

    #[test]
    fn offline_applies_without_a_selected_store() {
        let options = options(&["--offline"]);
        assert!(options.db.is_none());
        assert!(!options.online.unwrap_or(options.db.is_none()));
    }

    #[test]
    fn a_named_socket_is_taken_in_either_spelling_and_no_sock_closes_it() {
        assert_eq!(
            options(&["--sock", "/tmp/inboxctl-other.sock"]).socket.as_deref(),
            Some("/tmp/inboxctl-other.sock")
        );
        assert_eq!(
            options(&["--sock=/tmp/inboxctl-other.sock"]).socket.as_deref(),
            Some("/tmp/inboxctl-other.sock")
        );
        // An empty name is how the command line says "none at all", and it
        // is distinct from saying nothing.
        assert_eq!(options(&["--no-sock"]).socket.as_deref(), Some(""));
    }

    #[test]
    fn a_configuration_home_is_taken_in_either_spelling() {
        let separated = options(&["--config-home", "/tmp/inboxctl-other"]);
        assert_eq!(separated.config_home.as_deref(), Some(std::path::Path::new("/tmp/inboxctl-other")));
        let joined = options(&["--config-home=/tmp/inboxctl-other"]);
        assert_eq!(joined.config_home, separated.config_home);
    }

    #[test]
    fn a_switch_missing_its_value_and_an_unknown_argument_are_both_refused() {
        assert!(parse(["--db".to_string()].into_iter()).is_err());
        assert!(parse(["--sock".to_string()].into_iter()).is_err());
        assert!(parse(["--config-home".to_string()].into_iter()).is_err());
        assert!(parse(["--wat".to_string()].into_iter()).is_err());
        assert!(parse(["--db=".to_string()].into_iter()).is_err());
        assert!(parse(["--sock=".to_string()].into_iter()).is_err());
    }
}

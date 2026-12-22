//! The environment of the reader's login shell, for the programs started
//! on their behalf.
//!
//! A program opened from the Finder or the Dock inherits what launchd
//! gives it: a `PATH` of the system directories and little else. An
//! editor run from there cannot find the tools its `%sh{}` blocks and
//! pipes call. The login shell is asked once what it would set, and a
//! child is given that.
//!
//! Started from a terminal, the program already has the shell's
//! environment, and the terminal's own changes to it are kept.

use std::ffi::{OsStr, OsString};
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::mpsc;
use std::time::Duration;

/// Long enough for a shell with a heavy `.zshrc`; a shell that runs past
/// it (one that waits on a terminal it does not have) is given up on.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Written before `env`, so what an interactive shell prints on its own
/// start is not read as a variable.
const MARKER: &str = "__login_env_begins__";

/// Variables that describe the shell that answered, not the reader.
const SHELL_OWN: &[&str] = &["SHLVL", "PWD", "OLDPWD", "_"];

static LOGIN: LazyLock<Vec<(OsString, OsString)>> = LazyLock::new(|| {
    if std::io::stdin().is_terminal() {
        return Vec::new();
    }
    std::env::var_os("SHELL")
        .and_then(|shell| read(Path::new(&shell), TIMEOUT))
        .unwrap_or_default()
});

/// Starts asking the login shell in the background, so the first editor
/// opened does not wait for it.
pub fn warm() {
    let _ = std::thread::Builder::new()
        .name("login-env".to_string())
        .spawn(|| LazyLock::force(&LOGIN));
}

/// Gives `command` what the login shell sets that this process lacks.
/// Waits for the shell the first time, when [`warm`] has not finished.
pub fn apply(command: &mut Command) -> &mut Command {
    command.envs(merge(&LOGIN, |name| std::env::var_os(name)))
}

/// What of `login` a child is given. `PATH` is the login shell's, since the
/// one launchd sets is a subset of it; any other variable only when this
/// process has none, so one set on purpose, like `XDG_CONFIG_HOME` for a
/// demo home, stands.
fn merge(
    login: &[(OsString, OsString)],
    current: impl Fn(&OsStr) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    login
        .iter()
        .filter(|(name, _)| !SHELL_OWN.iter().any(|own| name == own))
        .filter(|(name, _)| name == "PATH" || current(name).is_none())
        .cloned()
        .collect()
}

/// Runs `shell` as a login, interactive shell and reads its environment.
/// `None` when it cannot be run, fails, or does not answer in `timeout`.
#[cfg(unix)]
fn read(shell: &Path, timeout: Duration) -> Option<Vec<(OsString, OsString)>> {
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c"])
        .arg(format!("printf '%s\\0' {MARKER}; env -0"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        let _ = tx.send(output);
    });
    let Ok(output) = rx.recv_timeout(timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !child.wait().ok()?.success() {
        return None;
    }
    Some(parse(&output))
}

#[cfg(not(unix))]
fn read(_shell: &Path, _timeout: Duration) -> Option<Vec<(OsString, OsString)>> {
    None
}

/// The variables after the marker, one `NAME=value` per NUL-ended entry.
fn parse(output: &[u8]) -> Vec<(OsString, OsString)> {
    let start = format!("{MARKER}\0");
    let Some(at) = output
        .windows(start.len())
        .position(|window| window == start.as_bytes())
    else {
        return Vec::new();
    };
    output[at + start.len()..]
        .split(|&byte| byte == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=')?;
            (!name.is_empty()).then(|| (OsString::from(name), OsString::from(value)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(name, value)| (name.into(), value.into())).collect()
    }

    #[test]
    fn what_the_shell_prints_before_the_marker_is_not_a_variable() {
        let output = format!("Welcome=home\n{MARKER}\0PATH=/opt/bin:/usr/bin\0EMPTY=\0");
        assert_eq!(parse(output.as_bytes()), vars(&[("PATH", "/opt/bin:/usr/bin"), ("EMPTY", "")]));
    }

    #[test]
    fn a_value_may_hold_an_equals_sign_and_a_newline() {
        let output = format!("{MARKER}\0OPTS=a=b\nc\0");
        assert_eq!(parse(output.as_bytes()), vars(&[("OPTS", "a=b\nc")]));
    }

    #[test]
    fn output_without_the_marker_gives_nothing() {
        assert!(parse(b"PATH=/usr/bin\0").is_empty());
    }

    #[test]
    fn path_is_the_login_shells_and_a_variable_already_set_stands() {
        let login = vars(&[
            ("PATH", "/opt/homebrew/bin:/usr/bin"),
            ("XDG_CONFIG_HOME", "/Users/r/.config"),
            ("EDITOR", "kak"),
            ("SHLVL", "2"),
        ]);
        let current = |name: &OsStr| match name.to_str() {
            Some("PATH") => Some("/usr/bin".into()),
            Some("XDG_CONFIG_HOME") => Some("/tmp/demo/config".into()),
            _ => None,
        };
        assert_eq!(
            merge(&login, current),
            vars(&[("PATH", "/opt/homebrew/bin:/usr/bin"), ("EDITOR", "kak")])
        );
    }

    #[cfg(unix)]
    fn fake_shell(name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("login-env-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let shell = dir.join("shell");
        std::fs::write(&shell, format!("#!/bin/sh\n{body}\n")).expect("write");
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        shell
    }

    #[cfg(unix)]
    #[test]
    fn a_variable_the_login_shell_sets_is_read_back() {
        // Takes `-l -i -c <script>` the way a real shell does.
        let shell = fake_shell("reads", "echo 'motd'; export LOGIN_ENV_PROBE=found; exec /bin/sh -c \"$4\"");
        let read = read(&shell, TIMEOUT).expect("the shell answered");
        let _ = std::fs::remove_dir_all(shell.parent().unwrap());
        let probe = read.iter().find(|(name, _)| name == "LOGIN_ENV_PROBE");
        assert_eq!(probe.map(|(_, value)| value.as_os_str()), Some(OsStr::new("found")));
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_never_answers_is_given_up_on() {
        let shell = fake_shell("hangs", "exec sleep 30");
        let started = std::time::Instant::now();
        let read = read(&shell, Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(shell.parent().unwrap());
        assert!(read.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

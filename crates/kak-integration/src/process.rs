//! The Kakoune process: started with its pipes in hand, and watched until
//! it ends.

use std::error::Error;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::time::Duration;

/// How often the thread watching the child looks whether it has ended.
const EXIT_POLL: Duration = Duration::from_millis(100);

/// Starts the child with its input and output piped and its errors
/// dropped, and hands back the two pipes.
pub(crate) fn spawn_piped(
    command: &mut Command,
) -> Result<(Child, ChildStdin, ChildStdout), Box<dyn Error>> {
    let mut child = Child(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let stdin = child.0.stdin.take().ok_or("the editor has no stdin")?;
    let stdout = child.0.stdout.take().ok_or("the editor has no stdout")?;
    Ok((child, stdin, stdout))
}

/// Watches the child on a thread of its own, named `name`. When the child
/// ends — by itself, or killed because the sender handed back was used or
/// dropped — `alive` goes false and `on_exit` runs.
pub(crate) fn watch_exit(
    name: &str,
    mut child: Child,
    alive: Arc<AtomicBool>,
    on_exit: impl FnOnce() + Send + 'static,
) -> std::io::Result<Sender<()>> {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            loop {
                match child.0.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => {}
                }
                if !matches!(
                    stop_rx.recv_timeout(EXIT_POLL),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    let _ = child.0.kill();
                    break;
                }
            }
            let _ = child.0.wait();
            alive.store(false, Ordering::Relaxed);
            on_exit();
        })?;
    Ok(stop_tx)
}

/// A child that is killed when dropped, so no path leaves one running.
pub(crate) struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::mpsc::Receiver;

    #[test]
    fn a_child_is_started_with_both_pipes_in_hand() {
        let (_child, mut stdin, stdout) = spawn_piped(&mut Command::new("cat")).expect("cat runs");
        writeln!(stdin, "one line").expect("write");
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("read");
        assert_eq!(line, "one line\n");
    }

    /// What a watch reports through: whether the child lives, and a
    /// channel that hears the exit.
    fn watched(program: &str) -> (Sender<()>, Arc<AtomicBool>, Receiver<()>) {
        let (child, stdin, _stdout) = spawn_piped(&mut Command::new(program)).expect("it runs");
        // `cat` ends when its input does, so the pipe is kept open for as
        // long as the test runs.
        std::mem::forget(stdin);
        let alive = Arc::new(AtomicBool::new(true));
        let (exited_tx, exited_rx) = std::sync::mpsc::channel();
        let stop = watch_exit("test-exit", child, alive.clone(), move || {
            let _ = exited_tx.send(());
        })
        .expect("thread");
        (stop, alive, exited_rx)
    }

    #[test]
    fn a_stopped_child_is_ended_and_reported() {
        let (stop, alive, exited) = watched("cat");
        assert!(alive.load(Ordering::Relaxed));
        stop.send(()).expect("the watch is listening");
        exited
            .recv_timeout(Duration::from_secs(5))
            .expect("an exit");
        assert!(!alive.load(Ordering::Relaxed));
    }

    #[test]
    fn a_dropped_stop_ends_the_child() {
        let (stop, alive, exited) = watched("cat");
        drop(stop);
        exited
            .recv_timeout(Duration::from_secs(5))
            .expect("an exit");
        assert!(!alive.load(Ordering::Relaxed));
    }

    #[test]
    fn a_child_that_ends_by_itself_is_noticed() {
        let (_stop, alive, exited) = watched("true");
        exited
            .recv_timeout(Duration::from_secs(5))
            .expect("an exit");
        assert!(!alive.load(Ordering::Relaxed));
    }
}

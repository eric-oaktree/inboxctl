//! inboxctl-uibench — measures what the interface costs per input event.
//!
//! `inboxctl-bench` answers "how long does the store take"; this answers
//! "how long is the window unresponsive", which is the question a stutter
//! actually raises. It drives the real widgets against a real store and
//! reports every step as the frame it costs, against a 60 Hz budget.
//!
//!   cargo run --release --bin inboxctl-uibench
//!   cargo run --release --bin inboxctl-uibench -- --db /tmp/mail-copy.db
//!   cargo run --release --bin inboxctl-uibench -- --query Brave --folder INBOX
//!
//! The store is opened read-only and no window is created, so this is safe
//! to run beside a live session.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = inboxctl::gui::uibench::main(&args) {
        eprintln!("inboxctl-uibench: {error}");
        std::process::exit(1);
    }
}

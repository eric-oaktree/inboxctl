//! What the window's thread was doing while it was not drawing.
//!
//! `inboxctl-uibench` measures the paths it knows to measure. This catches
//! the ones nobody thought to: it wraps every event the window handles, so a
//! session that freezes leaves behind a line naming what held it and for how
//! long, in the Developer › Debug messages window the reader already has.
//!
//! The cost of the measurement is two clock reads per event, which is
//! nothing beside the event; it is always on, because a stall nobody can
//! reproduce on demand is exactly the one worth recording.

use std::time::{Duration, Instant};

/// A hitch under this is not separable from the scheduler, and logging one
/// per scrolled frame would bury the ones that matter. Above it, the delay
/// between a key and its character is one a person attributes to the
/// program.
const NOTICEABLE: Duration = Duration::from_millis(50);

/// Times one span of main-thread work and reports it if it ran long.
/// Spans nest: an over-budget key press and the paint inside it both
/// report, and the difference between them is the time neither accounts
/// for.
pub struct Watch {
    label: &'static str,
    start: Instant,
}

pub fn watch(label: &'static str) -> Watch {
    Watch { label, start: Instant::now() }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let held = self.start.elapsed();
        if held >= NOTICEABLE {
            crate::debug_log!("{}", crate::labels::diagnostics::stall_held_window_ms(self.label, &held.as_secs_f64() * 1000.0));
        }
    }
}

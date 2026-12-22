use super::*;

/// Wakes the window at each minute boundary so the title bar's clock
/// changes with the minute rather than with the next keystroke — the event
/// loop otherwise waits, and a window nobody touches would keep the minute
/// it opened in. Returns the flag that stops the thread: cleared, the
/// ticker sends nothing more and exits at its next wake.
pub(crate) fn spawn_clock_ticker(proxy: EventLoopProxy<UserEvent>) -> Arc<AtomicBool> {
    let ticking = Arc::new(AtomicBool::new(true));
    let stop = Arc::clone(&ticking);
    thread::Builder::new()
        .name("clock".to_string())
        .spawn(move || {
            while ticking.load(Ordering::Relaxed) {
                thread::sleep(clock::until_next_minute(chrono::Local::now()));
                if !ticking.load(Ordering::Relaxed)
                    || proxy.send_event(UserEvent::ClockTick).is_err()
                {
                    break;
                }
            }
        })
        .expect("spawn clock ticker");
    stop
}

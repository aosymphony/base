//! Wall-clock elapsed timer with on-drop printing.

use std::time::Instant;

/// Wall-clock elapsed timer. Prints `Elapsed: 1.234s` to stderr when
/// dropped, but only if `enabled` was `true` at construction time.
///
/// Construct with [`Timer::start_if(globals.elapsed)`] and bind to a
/// local that lives until the end of `main`. The Drop impl handles
/// printing — no explicit call needed.
pub struct Timer {
    start: Instant,
    enabled: bool,
    reported: std::cell::Cell<bool>,
}

impl Timer {
    /// Construct an active timer.
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
            enabled: true,
            reported: std::cell::Cell::new(false),
        }
    }

    /// Construct a timer that only prints if `enabled` is true.
    /// Use this with the global `--elapsed` flag.
    pub fn start_if(enabled: bool) -> Self {
        Self {
            start: Instant::now(),
            enabled,
            reported: std::cell::Cell::new(false),
        }
    }

    /// Manually report the elapsed time. Subsequent Drop will
    /// not print again — this is a print-once operation. Useful
    /// when `main` wants elapsed output on the successful-exit
    /// path before the timer naturally leaves scope.
    pub fn report(&self) {
        if self.enabled && !self.reported.get() {
            print_elapsed(self.start.elapsed());
            self.reported.set(true);
        }
    }

    /// Print the current elapsed time as a progress tick without
    /// arming the print-once state — i.e. subsequent `progress()`
    /// calls, a final `report()`, and the Drop impl will all
    /// still fire. Gated by `enabled` like [`Timer::report`]. Use
    /// this to surface mid-run timing in long-running commands.
    pub fn progress(&self) {
        if self.enabled {
            print_elapsed(self.start.elapsed());
        }
    }

    /// Elapsed duration since construction.
    pub fn elapsed(&self) -> std::time::Duration {
        self.start.elapsed()
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if self.enabled && !self.reported.get() {
            print_elapsed(self.start.elapsed());
        }
    }
}

fn print_elapsed(d: std::time::Duration) {
    let secs = d.as_secs_f64();
    if secs >= 60.0 {
        let mins = (secs / 60.0).floor();
        let rem = secs - mins * 60.0;
        eprintln!("Elapsed: {}m{:.3}s", mins as u64, rem);
    } else if secs >= 1.0 {
        eprintln!("Elapsed: {secs:.3}s");
    } else {
        eprintln!("Elapsed: {}ms", d.as_millis());
    }
}

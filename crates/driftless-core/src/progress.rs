//! Progress reporting shared by the CLI, the TUI and (later) the GUI.

/// One progress notification. `fraction` is within the current stage, 0.0..=1.0.
#[derive(Clone, Debug)]
pub enum Event {
    Stage(String),
    Fraction(f64),
    Info(String),
    /// A fine probe was measured (analysis or verification), for live plots.
    Probe(crate::analyze::Probe),
}

/// Receiver of progress events. Must be cheap; it is called from worker loops.
pub trait Progress: Sync {
    fn event(&self, e: Event);
    fn stage(&self, s: &str) {
        self.event(Event::Stage(s.to_string()));
    }
    fn fraction(&self, f: f64) {
        self.event(Event::Fraction(f.clamp(0.0, 1.0)));
    }
    fn info(&self, s: &str) {
        self.event(Event::Info(s.to_string()));
    }
    /// Polled by long loops; returning true aborts the operation with [`Cancelled`].
    fn cancelled(&self) -> bool {
        false
    }
    /// Error out if cancellation was requested.
    fn check(&self) -> anyhow::Result<()> {
        if self.cancelled() { Err(Cancelled.into()) } else { Ok(()) }
    }
}

/// Error returned when the user cancelled.
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}
impl std::error::Error for Cancelled {}

/// Discards every event.
pub struct Silent;
impl Progress for Silent {
    fn event(&self, _: Event) {}
}

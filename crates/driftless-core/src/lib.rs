//! driftless core: probe two releases of the same film, find how the donor's audio maps onto the
//! target's timeline (offset + speed, later piecewise), render the donor track onto that timeline,
//! mux it into the target without touching the video, and verify the result.
//!
//! External tools (ffmpeg, ffprobe) run as subprocesses; nothing links against ffmpeg.

/// The version, `YYYY-MM.N` (month and number of the commit within it; see build.rs).
pub const VERSION: &str = env!("DRIFTLESS_VERSION");

pub mod analyze;
pub mod batch;
pub mod cache;
pub mod decode;
pub mod features;
pub mod fit;
pub mod lang;
pub mod mux;
pub mod pipeline;
pub mod plan;
pub mod probe;
pub mod progress;
pub mod rational;
pub mod report;
pub mod session;
pub mod tools;
pub mod verify;
pub mod video;
pub mod xcorr;

pub use analyze::{Analysis, AnalyzeOptions, analyze};
pub use plan::{Codec, Plan, PlanOptions, Speed};
pub use probe::{MediaInfo, probe};
pub use progress::{Event, Progress};
pub use rational::Rational;
pub use tools::Tools;

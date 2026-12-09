//! A mux plan: which donor track, how to stretch it and where to place it on the target timeline.

use crate::Rational;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Playback speed applied to the donor audio. `exact` is set for the known film/video rate
/// conversions so the stretch can be done with integer sample rates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    pub factor: f64,
    pub exact: Option<Rational>,
}

impl Speed {
    pub const ONE: Speed = Speed { factor: 1.0, exact: Some(Rational::ONE) };

    pub fn exact(r: Rational) -> Self {
        Speed { factor: r.to_f64(), exact: Some(r) }
    }

    pub fn is_one(&self) -> bool {
        self.exact == Some(Rational::ONE) || (self.exact.is_none() && (self.factor - 1.0).abs() < 1e-9)
    }

    /// Human description, e.g. `1001/1000 (23.976 -> 24 fps)`.
    pub fn describe(&self) -> String {
        match self.exact {
            Some(r) => match known_label(r) {
                Some(l) => format!("{r} ({l})"),
                None => r.to_string(),
            },
            None => format!("{:.6} (measured)", self.factor),
        }
    }
}

/// Speed factors between the common film/video rates, with a label.
pub fn known_speeds() -> Vec<(Rational, &'static str)> {
    vec![
        (Rational::ONE, "same speed"),
        (Rational::new(1001, 1000), "23.976 -> 24 fps"),
        (Rational::new(1000, 1001), "24 -> 23.976 fps"),
        (Rational::new(25, 24), "24 -> 25 fps (PAL speed-up)"),
        (Rational::new(24, 25), "25 -> 24 fps (PAL slow-down)"),
        (Rational::new(25025, 24000), "23.976 -> 25 fps"),
        (Rational::new(24000, 25025), "25 -> 23.976 fps"),
    ]
}

fn known_label(r: Rational) -> Option<&'static str> {
    known_speeds().into_iter().find(|(k, _)| *k == r).map(|(_, l)| l)
}

/// One stretch of the target timeline fed from the (stretched) donor with a constant offset.
/// `target_time = donor_time / speed + offset`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanSegment {
    /// Start on the target timeline (seconds); the segment runs until the next one starts.
    pub start: f64,
    pub offset: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub target: PathBuf,
    pub donor: PathBuf,
    /// Donor audio track to add (`0:a:N`).
    pub donor_track: usize,
    /// Target audio track used as the verification reference.
    pub target_ref_track: usize,
    pub speed: Speed,
    pub segments: Vec<PlanSegment>,
    /// ISO 639-2/B code for the new track.
    pub language: Option<String>,
    pub title: Option<String>,
    pub output: PathBuf,
}

impl Plan {
    /// Map a target time to the stretched-donor time that plays there.
    pub fn offset_at(&self, target_time: f64) -> f64 {
        let mut off = self.segments.first().map(|s| s.offset).unwrap_or(0.0);
        for s in &self.segments {
            if s.start <= target_time {
                off = s.offset;
            }
        }
        off
    }
}

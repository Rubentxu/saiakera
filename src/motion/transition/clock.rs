//! Sample-clock ownership (SAI-101): the one place that
//! checks sample-clock agreement between a transition
//! spec and its intervals and converts between sample
//! indices and seconds.
//!
//! A stitched track has one sample clock: every interval
//! source must declare the spec's `dt_secs` and
//! `world_origin`. Interval requests still carry their
//! own declarations (the SAI-089 bake requests), but the
//! agreement check and every index-to-seconds conversion
//! on the transition side go through [`SampleClock`], so
//! the simulation/sample clock cannot drift between
//! validation, handoff finite differences, clip end-time
//! queries and stitched sample times. This module does
//! not own physics stepping (SAI-088, inside bake), clip
//! time (SAI-075 `sample(t)`, only read here through the
//! seconds conversion), or montage mapping (SAI-076
//! `sample_mapped` over stored samples, a pure reading
//! API owned by bake).

use super::{INVALID_TRANSITION, IntervalSpec, TransitionError, TransitionSpec};

/// The shared sample clock of one transition spec:
/// timestep in seconds and world origin (the world frame
/// of the first stored sample).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SampleClock {
    dt_secs: f32,
    world_origin: u32,
}

impl SampleClock {
    /// The clock declared by `spec` (agreement with each
    /// interval is checked by `validate_interval`).
    pub(super) fn from_spec(spec: &TransitionSpec) -> Self {
        Self {
            dt_secs: spec.dt_secs,
            world_origin: spec.world_origin,
        }
    }
    /// Sample timestep, seconds (the finite-difference
    /// divisor for kinematic handoff velocities).
    pub(super) fn dt_secs(&self) -> f32 {
        self.dt_secs
    }
    /// Seconds of a global sample index on the stitched
    /// clock (`index * dt`); also the clip time at the
    /// end of an interval of `steps` steps, since every
    /// interval shares this dt.
    pub(super) fn time_seconds(&self, sample_index: u64) -> f64 {
        sample_index as f64 * f64::from(self.dt_secs)
    }
    /// Checks one interval's declared dt and world
    /// origin against this clock. A mismatch is
    /// `invalid_transition` naming the interval: a
    /// stitched track cannot mix sample clocks.
    pub(super) fn validate_interval(
        &self,
        index: usize,
        interval: &IntervalSpec,
    ) -> Result<(), TransitionError> {
        let path = format!("intervals[{index}]");
        if interval.dt_secs() != self.dt_secs {
            return Err(TransitionError::at(
                INVALID_TRANSITION,
                format!(
                    "interval {index} samples at {} s but the spec clock is {} s; \\
                     a stitched track has one sample clock",
                    interval.dt_secs(),
                    self.dt_secs
                ),
                format!("{path}.dt_secs"),
            ));
        }
        if interval.world_origin() != self.world_origin {
            return Err(TransitionError::at(
                INVALID_TRANSITION,
                format!(
                    "interval {index} starts at world origin {} but the spec origin is {}",
                    interval.world_origin(),
                    self.world_origin
                ),
                format!("{path}.world_origin"),
            ));
        }
        Ok(())
    }
}

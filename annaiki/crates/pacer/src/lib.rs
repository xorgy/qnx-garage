//! Just-in-time frame pacing for Vulkan on Wayland, ported from Allegiance.
//!
//! [`pacer::FramePacer`] is pure scheduling logic. With the `vulkan` feature,
//! [`present::Presentation`] drives it from VK_EXT_present_timing (or
//! VK_KHR_present_wait2 / VK_GOOGLE_display_timing) feedback.

pub mod pacer;
#[cfg(feature = "vulkan")]
pub mod present;
#[cfg(feature = "vulkan")]
pub mod vk_ext;

pub use pacer::{FramePacer, RefreshMode, Schedule};

/// When a frame samples time-dependent state. Times are CLOCK_MONOTONIC ns.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTiming {
    pub sampled_ns: u64,
    pub target_present_ns: u64,
}

impl FrameTiming {
    /// The time to evaluate animation at: the predicted display time. An
    /// unavailable or already missed display target falls back to sampling;
    /// projection after stalls is bounded to 100 ms.
    pub fn evaluated_ns(&self) -> u64 {
        let lead = if self.sampled_ns != 0 && self.target_present_ns > self.sampled_ns {
            (self.target_present_ns - self.sampled_ns).min(100_000_000)
        } else {
            0
        };
        self.sampled_ns + lead
    }

    pub fn lead_seconds(&self) -> f64 {
        (self.evaluated_ns() - self.sampled_ns) as f64 * 1e-9
    }
}

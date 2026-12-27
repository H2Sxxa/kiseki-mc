//! Conversion between Minecraft's 20 TPS tick clock and Kiseki's continuous `f64` `SimTime`,
//! plus smooth client-side PLL clock synchronization.

use kiseki_core::SimTime;
use kiseki_ir::TimeInterval;

use crate::error::BridgeError;

/// Canonical Minecraft server tick rate (20 ticks per second).
pub const MC_TICKS_PER_SECOND: f64 = 20.0;

/// Duration of one Minecraft server tick in seconds (`0.05`).
pub const MC_TICK_DURATION_SECS: f64 = 1.0 / MC_TICKS_PER_SECOND;

/// Converts a discrete Minecraft server tick and client `partial_tick` (`[0.0, 1.0]`)
/// into a continuous Kiseki simulation timestamp in seconds.
#[inline]
pub fn mc_tick_to_sim_time(game_tick: i64, partial_tick: f32) -> SimTime {
    let clamped_partial = f64::from(partial_tick.clamp(0.0, 1.0));
    (game_tick as f64 + clamped_partial) * MC_TICK_DURATION_SECS
}

/// Builds a validated continuous [`TimeInterval`] spanning `[prev_tick, curr_tick]`.
pub fn mc_tick_window(prev_tick: i64, curr_tick: i64) -> Result<TimeInterval, BridgeError> {
    let start = mc_tick_to_sim_time(prev_tick, 0.0);
    let end = mc_tick_to_sim_time(curr_tick, 0.0);
    TimeInterval::new(start, end).map_err(|_| BridgeError::InvalidTimeWindow { start, end })
}

/// Smooth client-side clock synchronizer that avoids visual danmaku jitter across
/// network RTT fluctuations while hard-snapping on large desyncs.
#[derive(Clone, Copy, Debug)]
pub struct ClientClockSync {
    synced_time: SimTime,
    target_time: SimTime,
    hard_snap_threshold_secs: f64,
    pll_gain: f64,
    initialized: bool,
}

impl ClientClockSync {
    /// Creates a new client clock synchronizer.
    pub const fn new(hard_snap_threshold_secs: f64, pll_gain: f64) -> Self {
        Self {
            synced_time: 0.0,
            target_time: 0.0,
            hard_snap_threshold_secs,
            pll_gain,
            initialized: false,
        }
    }

    /// Standard Minecraft client synchronizer (`350ms` snap threshold, gentle `2.0/s` dt-scaled PLL).
    pub const fn minecraft_standard() -> Self {
        Self::new(0.35, 2.0)
    }

    /// Ingests an authoritative server timestamp from a `ClockSync` packet.
    pub fn on_server_sync(&mut self, server_time: SimTime) {
        if !server_time.is_finite() {
            return;
        }
        self.target_time = server_time;
        if !self.initialized
            || (server_time - self.synced_time).abs() >= self.hard_snap_threshold_secs
        {
            self.synced_time = server_time;
            self.initialized = true;
        }
    }

    /// Advances the local continuous clock by frame delta `dt_secs` with a 60ms deadband
    /// (eliminating 20 Hz server-tick jitter) and frame-rate-independent exponential PLL pull.
    pub fn advance_frame(&mut self, dt_secs: f64) -> SimTime {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return self.synced_time;
        }
        self.target_time += dt_secs;
        let predicted = self.synced_time + dt_secs;
        let error = self.target_time - predicted;
        const DEADBAND_SECS: f64 = 0.06;
        if error.abs() >= self.hard_snap_threshold_secs {
            self.synced_time = self.target_time;
        } else if error.abs() <= DEADBAND_SECS {
            self.synced_time = predicted;
        } else {
            let excess = error - error.signum() * DEADBAND_SECS;
            let alpha = 1.0 - (-self.pll_gain * dt_secs).exp();
            self.synced_time = predicted + excess * alpha;
        }
        self.synced_time
    }

    /// Returns the current smoothed continuous simulation time.
    #[inline]
    pub const fn current_time(&self) -> SimTime {
        self.synced_time
    }
}

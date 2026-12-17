//! Zero-allocation frame-budget telemetry for GPU rendering observability.

use std::time::Instant;

/// Target frame durations in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBudget {
    Hz120,
    Hz60,
}

impl FrameBudget {
    pub const fn max_us(self) -> u64 {
        match self {
            Self::Hz120 => 8_333,
            Self::Hz60 => 16_667,
        }
    }
}

/// Per-frame pipeline timings recorded without heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameSample {
    pub parse_us: u64,
    pub layout_us: u64,
    /// CPU time from the probe's prepaint to its paint callback. GPU command
    /// submission and presentation happen later and are NOT included.
    pub paint_us: u64,
    /// Wall time since the previous frame's paint callback. While frames run
    /// back to back this includes GPU execution, compositor, and vsync waits
    /// that the CPU stages above never see. It is a backpressure proxy, not
    /// pure GPU time (gpui 0.3.0 exposes no GPU timestamps). `0` means no
    /// previous frame or an idle gap; see [`FrameSample::interval_from`].
    pub interval_us: u64,
    pub visible_lines: usize,
    pub total_lines: usize,
}

impl FrameSample {
    /// Gaps longer than this (4x the 60 Hz budget) are idle time between
    /// redraws, not frame cost, so they must not count as dropped frames.
    pub const IDLE_GAP_US: u64 = 4 * FrameBudget::Hz60.max_us();

    /// Interval between the previous paint and `now`, or `0` when there is no
    /// previous paint or the gap is idle time.
    pub fn interval_from(prev: Option<Instant>, now: Instant) -> u64 {
        let Some(prev) = prev else { return 0 };
        let us = now.saturating_duration_since(prev).as_micros();
        let us = u64::try_from(us).unwrap_or(u64::MAX);
        if us > Self::IDLE_GAP_US {
            0
        } else {
            us
        }
    }

    pub const fn total_us(self) -> u64 {
        self.parse_us
            .saturating_add(self.layout_us)
            .saturating_add(self.paint_us)
    }
}

/// Fixed-capacity ring buffer storing the most recent 120 rendered frames.
#[derive(Debug, Clone)]
pub struct FrameTelemetry {
    ring: [Option<FrameSample>; Self::CAPACITY],
    cursor: usize,
    count: usize,
}

impl Default for FrameTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTelemetry {
    pub const CAPACITY: usize = 120;

    pub const fn new() -> Self {
        Self {
            ring: [None; Self::CAPACITY],
            cursor: 0,
            count: 0,
        }
    }

    pub fn record(&mut self, sample: FrameSample) {
        self.ring[self.cursor] = Some(sample);
        self.cursor = (self.cursor + 1) % Self::CAPACITY;
        if self.count < Self::CAPACITY {
            self.count += 1;
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn latest(&self) -> Option<FrameSample> {
        if self.count == 0 {
            return None;
        }
        let idx = (self.cursor + Self::CAPACITY - 1) % Self::CAPACITY;
        self.ring[idx]
    }

    pub fn avg_total_us(&self) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let sum: u64 = self.samples().map(FrameSample::total_us).sum();
        sum / (self.count as u64)
    }

    pub fn p95_total_us(&self) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let mut totals = [0u64; Self::CAPACITY];
        let n = self.count;
        for (dst, sample) in totals[..n].iter_mut().zip(self.samples()) {
            *dst = sample.total_us();
        }
        totals[..n].sort_unstable();
        let rank = ((n as f64) * 0.95).ceil().max(1.0) as usize;
        totals[rank.min(n) - 1]
    }

    pub fn dropped_frames(&self, budget: FrameBudget) -> usize {
        let max_us = budget.max_us();
        self.samples()
            .filter(|sample| sample.total_us() > max_us)
            .count()
    }

    /// Frames whose paint-to-paint interval blew the budget. Kept separate
    /// from [`Self::dropped_frames`] because the interval overlaps the CPU
    /// stages and adding them would double count.
    pub fn dropped_intervals(&self, budget: FrameBudget) -> usize {
        let max_us = budget.max_us();
        self.samples()
            .filter(|sample| sample.interval_us > max_us)
            .count()
    }

    fn samples(&self) -> impl Iterator<Item = FrameSample> + '_ {
        self.ring.iter().flatten().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_tracks_p95_and_budget_drops() {
        let mut tel = FrameTelemetry::new();
        for i in 1..=150u64 {
            tel.record(FrameSample {
                parse_us: 100,
                layout_us: 200,
                paint_us: if i == 150 { 9_000 } else { 400 },
                interval_us: 0,
                visible_lines: 42,
                total_lines: 5_000,
            });
        }
        assert_eq!(tel.len(), FrameTelemetry::CAPACITY);
        assert_eq!(tel.latest().unwrap().paint_us, 9_000);
        assert_eq!(tel.dropped_frames(FrameBudget::Hz120), 1);
        assert_eq!(tel.dropped_frames(FrameBudget::Hz60), 0);
        assert_eq!(tel.p95_total_us(), 700);
    }

    #[test]
    fn interval_from_ignores_first_frame_and_idle_gaps() {
        use std::time::Duration;
        let t0 = Instant::now();
        assert_eq!(FrameSample::interval_from(None, t0), 0);
        let busy = t0 + Duration::from_micros(8_000);
        assert_eq!(FrameSample::interval_from(Some(t0), busy), 8_000);
        let at_limit = t0 + Duration::from_micros(FrameSample::IDLE_GAP_US);
        assert_eq!(
            FrameSample::interval_from(Some(t0), at_limit),
            FrameSample::IDLE_GAP_US
        );
        let idle = t0 + Duration::from_micros(FrameSample::IDLE_GAP_US + 1);
        assert_eq!(FrameSample::interval_from(Some(t0), idle), 0);
        // Clock going backwards must not panic or wrap.
        assert_eq!(FrameSample::interval_from(Some(busy), t0), 0);
    }

    #[test]
    fn dropped_intervals_counts_only_over_budget_non_zero() {
        let mut tel = FrameTelemetry::new();
        for interval_us in [0, 8_000, 8_334, 20_000, 16_667] {
            tel.record(FrameSample {
                interval_us,
                ..FrameSample::default()
            });
        }
        assert_eq!(tel.dropped_intervals(FrameBudget::Hz120), 3);
        assert_eq!(tel.dropped_intervals(FrameBudget::Hz60), 1);
        // CPU-side drops are unaffected by the interval.
        assert_eq!(tel.dropped_frames(FrameBudget::Hz120), 0);
    }
}

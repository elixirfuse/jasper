//! Zero-allocation frame-budget telemetry for GPU rendering observability.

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
    pub visible_lines: usize,
    pub total_lines: usize,
}

impl FrameSample {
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
}

//! The cook pass times of the last seconds (`cook.meter`, the cook time in the status bar): every
//! pass with its duration and a first-order lag of it, and what they add up to. While GPU timing
//! runs ([`penumbra_gpu::timing`]), the same for the GPU time of each pass, summed over its nodes.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use penumbra_core::NodeId;
use penumbra_gpu::TimingState;
use serde::Serialize;

/// How far back the meter remembers.
pub const WINDOW: Duration = Duration::from_secs(8);
/// Time constant of the smoothed value.
pub const TAU: Duration = Duration::from_secs(1);

/// One cook pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// When the pass started.
    pub at: Instant,
    /// How long it took, in milliseconds.
    pub ms: f64,
    /// The smoothed value after it.
    pub smoothed: f64,
}

/// The passes of the last [`WINDOW`].
#[derive(Clone, Debug, Default)]
pub struct CookMeter {
    samples: VecDeque<Sample>,
    /// The timed passes' GPU time, summed over their nodes; `at` is when timing of the pass began.
    gpu: VecDeque<Sample>,
    /// Each timed pass's GPU time per node, in milliseconds, beside [`CookMeter::gpu`].
    gpu_nodes: VecDeque<Vec<(NodeId, f64)>>,
    /// `None` without a GPU.
    gpu_state: Option<TimingState>,
}

/// The GPU time per pass in the window, in milliseconds. Every number is `None` while no timed
/// pass is in the window: GPU timing is off or unsupported, or the first passes have not arrived.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct GpuSummary {
    /// "on", "off", "unsupported" (the GPU cannot time its work) or "no GPU".
    pub state: &'static str,
    /// Timed passes in the window.
    pub passes: usize,
    pub last_ms: Option<f64>,
    pub smoothed_ms: Option<f64>,
    pub median_ms: Option<f64>,
    pub high_ms: Option<f64>,
    pub max_ms: Option<f64>,
}

/// One more pass for a series: the smoothed value follows with the time constant [`TAU`]; samples
/// older than the window go. Answers how many went.
fn push(series: &mut VecDeque<Sample>, at: Instant, ms: f64) -> usize {
    let smoothed = match series.back() {
        Some(prev) => {
            let dt = at.saturating_duration_since(prev.at).as_secs_f64();
            let k = 1.0 - (-dt / TAU.as_secs_f64()).exp();
            prev.smoothed + k * (ms - prev.smoothed)
        }
        None => ms,
    };
    series.push_back(Sample { at, ms, smoothed });
    let mut dropped = 0;
    while series.front().is_some_and(|s| at.saturating_duration_since(s.at) > WINDOW) {
        series.pop_front();
        dropped += 1;
    }
    dropped
}

/// The values, sorted.
fn sorted(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut v: Vec<f64> = values.collect();
    v.sort_by(f64::total_cmp);
    v
}

/// The nearest rank of the share `p` in sorted values.
fn rank(sorted: &[f64], p: f64) -> Option<f64> {
    sorted.get(((p * sorted.len() as f64).ceil() as usize).saturating_sub(1)).copied()
}

/// What the passes in the window add up to, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    pub passes: usize,
    /// The newest pass.
    pub last_ms: f64,
    /// First-order lag with a time constant of [`TAU`].
    pub smoothed_ms: f64,
    pub median_ms: f64,
    /// The 99th percentile: one pass in a hundred was slower ("1 % high").
    pub high_ms: f64,
    pub max_ms: f64,
    /// Share of the wall time the cook thread spent in passes (1 = no time left over).
    pub busy: f64,
}

impl CookMeter {
    /// Adds a pass that started `at` and took `took`; forgets passes older than the window.
    pub fn add(&mut self, at: Instant, took: Duration) {
        push(&mut self.samples, at, took.as_secs_f64() * 1000.0);
    }

    /// Adds the GPU time of a timed pass that began `at`, by node; forgets passes older than the
    /// window.
    pub fn add_gpu(&mut self, at: Instant, nodes: &[(NodeId, Duration)]) {
        let nodes: Vec<(NodeId, f64)> = nodes.iter().map(|(id, d)| (*id, d.as_secs_f64() * 1000.0)).collect();
        let dropped = push(&mut self.gpu, at, nodes.iter().map(|(_, ms)| ms).sum());
        self.gpu_nodes.push_back(nodes);
        self.gpu_nodes.drain(..dropped.min(self.gpu_nodes.len()));
    }

    /// Whether the GPU times its work now; `None` without a GPU.
    pub fn set_gpu_state(&mut self, state: Option<TimingState>) {
        self.gpu_state = state;
    }

    /// The timed passes' GPU time within the window before `now`, oldest first.
    pub fn gpu_samples(&self, now: Instant) -> impl Iterator<Item = &Sample> {
        self.gpu.iter().filter(move |s| now.saturating_duration_since(s.at) <= WINDOW)
    }

    /// The smoothed GPU time after the newest timed pass, while that pass began at most `within`
    /// before `now`.
    pub fn gpu_smoothed(&self, now: Instant, within: Duration) -> Option<f64> {
        self.gpu.back().filter(|s| now.saturating_duration_since(s.at) <= within).map(|s| s.smoothed)
    }

    /// The GPU time per timed pass within the window before `now`.
    pub fn gpu_summary(&self, now: Instant) -> GpuSummary {
        let state = match self.gpu_state {
            None => "no GPU",
            Some(s) => s.name(),
        };
        let ms = sorted(self.gpu_samples(now).map(|s| s.ms));
        GpuSummary {
            state,
            passes: ms.len(),
            last_ms: self.gpu_samples(now).last().map(|s| s.ms),
            smoothed_ms: self.gpu_smoothed(now, WINDOW),
            median_ms: rank(&ms, 0.5),
            high_ms: rank(&ms, 0.99),
            max_ms: ms.last().copied(),
        }
    }

    /// The `n` nodes with the most GPU time within the window before `now`, the most first, in
    /// milliseconds per timed pass.
    pub fn gpu_top(&self, now: Instant, n: usize) -> Vec<(NodeId, f64)> {
        let mut sums: std::collections::HashMap<NodeId, f64> = Default::default();
        let mut passes = 0usize;
        for (s, nodes) in self.gpu.iter().zip(&self.gpu_nodes) {
            if now.saturating_duration_since(s.at) > WINDOW {
                continue;
            }
            passes += 1;
            for (id, ms) in nodes {
                *sums.entry(*id).or_default() += ms;
            }
        }
        let per_pass = passes.max(1) as f64;
        let mut top: Vec<(NodeId, f64)> = sums.into_iter().map(|(id, ms)| (id, ms / per_pass)).collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        top.truncate(n);
        top
    }

    /// The smoothed value after the newest pass.
    pub fn smoothed(&self) -> Option<f64> {
        self.samples.back().map(|s| s.smoothed)
    }

    /// The passes that started within the window before `now`, oldest first.
    pub fn samples(&self, now: Instant) -> impl Iterator<Item = &Sample> {
        self.samples.iter().filter(move |s| now.saturating_duration_since(s.at) <= WINDOW)
    }

    /// The passes within the window before `now`; all zero without any.
    pub fn summary(&self, now: Instant) -> Summary {
        let ms = sorted(self.samples(now).map(|s| s.ms));
        let (Some(first), Some(last)) = (self.samples(now).next(), self.samples.back()) else {
            return Summary::default();
        };
        let rank = |p: f64| rank(&ms, p);
        let span = now.saturating_duration_since(first.at).as_secs_f64();
        let total: f64 = ms.iter().sum();
        let busy = if span > 0.0 { (total / 1000.0 / span).min(1.0) } else { 0.0 };
        Summary {
            passes: ms.len(),
            last_ms: last.ms,
            smoothed_ms: last.smoothed,
            median_ms: rank(0.5).unwrap_or(0.0),
            high_ms: rank(0.99).unwrap_or(0.0),
            max_ms: ms.last().copied().unwrap_or(0.0),
            busy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: f64) -> Duration {
        Duration::from_secs_f64(v / 1000.0)
    }

    #[test]
    fn the_smoothed_value_follows_a_step_with_the_time_constant() {
        let t0 = Instant::now();
        let mut m = CookMeter::default();
        m.add(t0, ms(2.0));
        assert_eq!(m.smoothed(), Some(2.0));
        // A step to 12 ms at 60 Hz: after one time constant 63 % of the way.
        for i in 1..=60 {
            m.add(t0 + Duration::from_secs_f64(i as f64 / 60.0), ms(12.0));
        }
        let s = m.smoothed().unwrap();
        assert!((s - (2.0 + 10.0 * (1.0 - (-1.0f64).exp()))).abs() < 0.01, "{s}");
    }

    #[test]
    fn the_summary_covers_the_window() {
        let t0 = Instant::now();
        let mut m = CookMeter::default();
        // Ten seconds at 60 Hz: 4 ms, every fiftieth pass 30 ms, a slow pass before the window.
        m.add(t0, ms(100.0));
        for i in 1..600 {
            let v = if i % 50 == 0 { 30.0 } else { 4.0 };
            m.add(t0 + Duration::from_secs_f64(i as f64 / 60.0), ms(v));
        }
        let now = t0 + Duration::from_secs(10);
        let s = m.summary(now);
        assert!((475..=482).contains(&s.passes), "{s:?}");
        assert_eq!(s.median_ms, 4.0);
        assert!((s.high_ms - 30.0).abs() < 1e-9, "{s:?}");
        assert!((s.max_ms - 30.0).abs() < 1e-9, "{s:?}");
        assert!((0.26..0.28).contains(&s.busy), "{s:?}");
        assert_eq!(m.summary(now + Duration::from_secs(20)), Summary::default());
    }

    #[test]
    fn gpu_time_is_none_until_a_timed_pass_arrives() {
        let t0 = Instant::now();
        let mut m = CookMeter::default();
        m.add(t0, ms(1.0));
        let s = m.gpu_summary(t0);
        assert_eq!((s.state, s.passes, s.smoothed_ms, s.high_ms), ("no GPU", 0, None, None));
        m.set_gpu_state(Some(TimingState::Unsupported));
        assert_eq!(m.gpu_summary(t0).state, "unsupported");
        assert_eq!(m.gpu_smoothed(t0, WINDOW), None, "no time is not zero time");
        m.add_gpu(t0, &[(NodeId(1), ms(3.0))]);
        assert_eq!(m.gpu_smoothed(t0 + Duration::from_secs(1), WINDOW), Some(3.0));
        assert_eq!(m.gpu_smoothed(t0 + Duration::from_secs(3), Duration::from_secs(2)), None, "stale");
    }

    #[test]
    fn gpu_time_sums_the_nodes_of_a_pass_and_ranks_them_over_the_window() {
        let t0 = Instant::now();
        let mut m = CookMeter::default();
        m.set_gpu_state(Some(TimingState::On));
        let (a, b) = (NodeId(1), NodeId(2));
        // Old passes, before the window: the slow node then was b.
        for i in 0..60 {
            m.add_gpu(t0 + Duration::from_secs_f64(i as f64 / 60.0), &[(b, ms(50.0))]);
        }
        // Ten seconds later, two seconds of a 12 ms node and a 1 ms node, then a pass without work.
        let t1 = t0 + Duration::from_secs(10);
        for i in 0..120 {
            m.add_gpu(t1 + Duration::from_secs_f64(i as f64 / 60.0), &[(a, ms(12.0)), (b, ms(1.0))]);
        }
        let now = t1 + Duration::from_secs(2);
        m.add_gpu(now, &[]);
        let s = m.gpu_summary(now);
        assert_eq!((s.state, s.passes), ("on", 121));
        assert_eq!(s.last_ms, Some(0.0), "a pass without GPU work took no GPU time");
        assert!((s.median_ms.unwrap() - 13.0).abs() < 1e-9, "{s:?}");
        assert!((s.max_ms.unwrap() - 13.0).abs() < 1e-9, "{s:?}");
        let top = m.gpu_top(now, 5);
        assert_eq!(top.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [a, b], "{top:?}");
        assert!((top[0].1 - 12.0 * 120.0 / 121.0).abs() < 1e-9, "{top:?}");
        assert_eq!(m.gpu_top(now, 1).len(), 1);
        assert_eq!(m.gpu.len(), m.gpu_nodes.len(), "the node lists go with their passes");
        assert_eq!(m.gpu_summary(now + Duration::from_secs(20)).passes, 0);
        assert!(m.gpu_top(now + Duration::from_secs(20), 5).is_empty());
    }
}

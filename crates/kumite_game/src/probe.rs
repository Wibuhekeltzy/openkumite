//! The game step's clock (round 31, Claude reply #14 adapted). The table,
//! counters and report are in `kumite_assets::probe` (that crate has no
//! clock); this module owns the `Instant` reads and the span guard. OFF by
//! default: with the probe off a span is one relaxed load and branch at
//! creation and reads no clock.
//!
//! The clock is `web_time::Instant`, not `std::time::Instant`: the latter
//! panics on wasm, and this crate already depends on `web-time` for exactly
//! that reason (load timing marks).

pub use kumite_assets::probe::{count, enabled, render, Count, Phase, PROBE};

use web_time::Instant;

/// A timed region. `None` when the probe is off, so the off path never reads
/// a clock.
pub struct Span {
    phase: Phase,
    start: Option<Instant>,
}

/// Time `phase` until the guard drops.
#[inline]
pub fn span(phase: Phase) -> Span {
    Span { phase, start: if enabled() { Some(Instant::now()) } else { None } }
}

impl Drop for Span {
    #[inline]
    fn drop(&mut self) {
        if let Some(start) = self.start {
            PROBE.add(self.phase, u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX));
        }
    }
}

pub fn set_enabled(on: bool) {
    kumite_assets::probe::set_enabled(on);
}

/// A game step begins (arcade: `Game::step`; Tag: `TagGame::step`). Counted
/// once per step even though arcade's step is two halves.
#[inline]
pub fn step_begin() {
    if enabled() {
        count(Count::Steps, 1);
        PROBE.new_epoch();
    }
}

/// A draw begins: the draw pose is a different state from the step's, so
/// repeats restart.
#[inline]
pub fn draw_begin() {
    PROBE.new_epoch();
}

/// A tag swap: the bodies follow, so pose keys from before the swap must not
/// match after.
#[inline]
pub fn tag_trade() {
    PROBE.new_epoch();
}

/// The once-a-second report line, if any step ran.
pub fn take_report() -> Option<String> {
    render(&PROBE.take())
}

/// Costs of the profiler itself and of a pose's parts on THIS device, once,
/// when profiling first turns on. These are the numbers the scratch question
/// (Manus audit #2) turns on: if the alloc line is a large share of the
/// synthetic pose, retained scratch pays; otherwise it is refuted.
pub fn baselines() -> String {
    fn clock_read_ns() -> u64 {
        let t = Instant::now();
        for _ in 0..10_000 {
            std::hint::black_box(Instant::now());
        }
        u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX) / 10_000
    }
    fn alloc_ns() -> u64 {
        let t = Instant::now();
        for _ in 0..1_000 {
            let v = vec![glam::Mat4::IDENTITY; 170];
            std::hint::black_box(&v);
        }
        u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX) / 1_000
    }
    fn synthetic_pose_us() -> u64 {
        // 170 nodes of Mat4 composition: the shape of `Character::pose`
        // without the clip reads, so the log can separate composition from
        // allocation.
        let t = Instant::now();
        let mut pose = vec![glam::Mat4::IDENTITY; 170];
        for _ in 0..1_000 {
            for node in 1..170 {
                pose[node] = pose[node - 1] * glam::Mat4::from_translation(glam::Vec3::new(0.01, 0.0, 0.0));
            }
            std::hint::black_box(&pose);
        }
        u64::try_from(t.elapsed().as_micros()).unwrap_or(u64::MAX) / 1_000
    }
    format!("probe baselines: clock read {} ns (a span costs two); Vec<Mat4>(170) alloc+init+free {} ns; synthetic 170-node pose {} us", clock_read_ns(), alloc_ns(), synthetic_pose_us())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_reads_no_clock_when_the_probe_is_off_and_counts_when_on() {
        // The global is shared with other tests in this binary, so only the
        // guard's own state is asserted, never the totals; the previous state
        // is restored so parallel tests see no change they did not make.
        let was = enabled();
        set_enabled(false);
        let off = span(Phase::Sim);
        assert!(off.start.is_none());
        drop(off);
        set_enabled(true);
        let on = span(Phase::Sim);
        assert!(on.start.is_some());
        drop(on);
        set_enabled(was);
    }

    #[test]
    fn baselines_report_the_three_costs() {
        let text = baselines();
        for want in ["probe baselines:", "clock read", "alloc+init+free", "synthetic 170-node pose"] {
            assert!(text.contains(want), "{text}");
        }
    }
}

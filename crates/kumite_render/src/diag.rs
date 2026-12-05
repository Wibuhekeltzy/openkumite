//! On-device diagnostics: per-phase CPU timing and pass toggles for bisecting a slow frame.
//! (Round 12, from Claude's code reply #2.)

use std::fmt::Write as _;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Span {
    name: &'static str,
    total_us: u64,
    max_us: u64,
}

/// Sequential phase timer: `mark("x")` closes the previous phase and opens "x".
/// Time spent in `get_current_texture` is a good GPU/vsync-wait proxy: mark around it.
#[derive(Debug)]
pub struct FrameProfiler {
    spans: Vec<Span>,
    open: Option<(&'static str, u64)>,
    frame_start_us: Option<u64>,
    frame_total_us: u64,
    frame_max_us: u64,
    frames: u32,
    every: u32,
    /// Which CPU the render thread last ran on, per core (round 21: the Bowl per-session lottery
    /// looks like big.LITTLE core placement — a clean 2x — so one sample per frame says where it ran).
    cpu_hist: [u32; 16],
    #[cfg(not(target_arch = "wasm32"))]
    origin: std::time::Instant,
}

impl FrameProfiler {
    pub fn new(every: u32) -> Self {
        Self {
            spans: Vec::new(),
            open: None,
            frame_start_us: None,
            frame_total_us: 0,
            frame_max_us: 0,
            frames: 0,
            every: every.max(1),
            cpu_hist: [0; 16],
            #[cfg(not(target_arch = "wasm32"))]
            origin: std::time::Instant::now(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn now_us(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_micros()).unwrap_or(u64::MAX)
    }
    #[cfg(target_arch = "wasm32")]
    fn now_us(&self) -> u64 {
        0
    }

    pub fn mark(&mut self, name: &'static str) {
        let now = self.now_us();
        self.mark_at(name, now);
    }

    pub fn mark_at(&mut self, name: &'static str, now_us: u64) {
        if self.frame_start_us.is_none() {
            self.frame_start_us = Some(now_us);
        }
        self.close(now_us);
        self.open = Some((name, now_us));
    }

    fn close(&mut self, now_us: u64) {
        let Some((name, start)) = self.open.take() else { return };
        let d = now_us.saturating_sub(start);
        match self.spans.iter_mut().find(|s| s.name == name) {
            Some(s) => {
                s.total_us += d;
                s.max_us = s.max_us.max(d);
            }
            None => self.spans.push(Span { name, total_us: d, max_us: d }),
        }
    }

    /// Call once per frame after present. Returns a report every `every` frames.
    pub fn end_frame(&mut self) -> Option<String> {
        let now = self.now_us();
        self.end_frame_at(now)
    }

    pub fn end_frame_at(&mut self, now_us: u64) -> Option<String> {
        self.close(now_us);
        if let Some(start) = self.frame_start_us.take() {
            let d = now_us.saturating_sub(start);
            self.frame_total_us += d;
            self.frame_max_us = self.frame_max_us.max(d);
        }
        self.frames += 1;
        // (round 21: one core sample per frame — where the render thread ran)
        if let Some(c) = current_thread_cpu() {
            if let Some(slot) = self.cpu_hist.get_mut(c as usize) {
                *slot += 1;
            }
        }
        if self.frames < self.every {
            return None;
        }
        let n = f64::from(self.frames);
        let ms = |us: u64| us as f64 / 1000.0;
        let mut out = String::new();
        for s in &self.spans {
            let _ = writeln!(out, "{}: avg {:.2} ms max {:.2} ms", s.name, ms(s.total_us) / n, ms(s.max_us));
        }
        let avg = ms(self.frame_total_us) / n;
        let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
        let _ = writeln!(out, "frame: avg {avg:.2} ms max {:.2} ms ({fps:.1} fps)", ms(self.frame_max_us));
        let _ = writeln!(out, "render thread cores: {:?}", self.cpu_hist.iter().enumerate().filter(|(_, n)| **n > 0).collect::<Vec<_>>());
        self.cpu_hist = [0; 16];
        self.spans.clear();
        self.frame_total_us = 0;
        self.frame_max_us = 0;
        self.frames = 0;
        Some(out)
    }
}

/// Passes to skip, to bisect a slow frame on device. `true` = skip it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassToggles {
    pub statics: bool,
    pub strips: bool,
    pub glow: bool,
    pub floor_shadow: bool,
    pub fighters: bool,
    pub shadow_picture: bool,
    /// Draw every static even when the camera cannot see it: the culling A/B — what the
    /// `visible` bit bought vs what the passes cost (round 13, from Claude's code reply #3).
    /// Default off; `no_cull` in the skip list turns it on.
    pub no_cull: bool,
}

impl PassToggles {
    /// "statics,glow" or "statics glow"; an unknown word is an error naming it.
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut t = Self::default();
        for word in list.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
            match word.to_ascii_lowercase().as_str() {
                "statics" => t.statics = true,
                "strips" => t.strips = true,
                "glow" => t.glow = true,
                "floor_shadow" => t.floor_shadow = true,
                "fighters" => t.fighters = true,
                "shadow_picture" => t.shadow_picture = true,
                "no_cull" => t.no_cull = true,
                other => return Err(format!("unknown pass {other:?}")),
            }
        }
        Ok(t)
    }

    pub fn from_env() -> Self {
        match std::env::var("KUMITE_SKIP") {
            Ok(s) => Self::parse(&s).unwrap_or_else(|e| {
                log::warn!("KUMITE_SKIP: {e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Android cannot easily set environment variables: read a file you `adb push` instead,
    /// e.g. the app's external files dir. A missing file is the default (nothing skipped).
    pub fn from_file(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| Self::parse(&s).ok()).unwrap_or_default()
    }
}

/// Mark a phase on an optional profiler (a no-op when there is none). A free function so the frame loop can mark
/// the renderer's field without borrowing the whole renderer (which would clash with the live `pipes` borrow).
/// (Round 21: the watchdog's phase is named here too — this free function is called on every
/// frame whether profiling is on or not, while `FrameProfiler::mark` only runs when the profiler
/// exists, so naming it in the method would leave the watchdog blind on a normal device run.
/// The tests use `mark_at`, so they stay side-effect-free.)
pub fn mark(profiler: &mut Option<FrameProfiler>, name: &'static str) {
    crate::watchdog::phase(name);
    if let Some(p) = profiler {
        p.mark(name);
    }
}

/// End a frame on an optional profiler: the report, when a window completed.
pub fn end_frame(profiler: &mut Option<FrameProfiler>) -> Option<String> {
    profiler.as_mut().and_then(FrameProfiler::end_frame)
}

/// The pixel difference between two frames, for the batching A/B (round 14).
#[derive(Debug, Clone, PartialEq)]
pub struct ImageDiff {
    pub pixels: usize,
    pub differing: usize,
    pub max_channel: u8,
    pub mean_abs: f64,
    pub first: Option<(u32, u32)>,
}
impl ImageDiff {
    pub fn summary(&self) -> String {
        format!("image diff: {} of {} pixels differ, max channel delta {}, mean {:.4}, first at {:?}", self.differing, self.pixels, self.max_channel, self.mean_abs, self.first)
    }
}

/// Compares two tightly packed RGBA8 images; a pixel "differs" when any channel is off by more than `tol`.
pub fn diff_rgba(a: &[u8], b: &[u8], width: u32, tol: u8) -> Result<ImageDiff, String> {
    if a.len() != b.len() {
        return Err(format!("sizes differ: {} vs {} bytes", a.len(), b.len()));
    }
    let w = width as usize;
    if w == 0 || a.len() & 3 != 0 || (a.len() / 4).checked_rem(w).unwrap_or(1) != 0 {
        return Err(format!("{} bytes is not a whole number of rows of {width} RGBA pixels", a.len()));
    }
    let (mut differing, mut max_channel, mut sum, mut first) = (0usize, 0u8, 0u64, None);
    for (i, (pa, pb)) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0.iter()).enumerate() {
        let mut worst = 0u8;
        for (x, y) in pa.iter().zip(pb) {
            let d = x.abs_diff(*y);
            worst = worst.max(d);
            sum += u64::from(d);
        }
        max_channel = max_channel.max(worst);
        if worst > tol {
            differing += 1;
            if first.is_none() {
                first = Some((u32::try_from(i % w).unwrap_or(u32::MAX), u32::try_from(i / w).unwrap_or(u32::MAX)));
            }
        }
    }
    let mean_abs = if a.is_empty() { 0.0 } else { sum as f64 / a.len() as f64 };
    Ok(ImageDiff { pixels: a.len() / 4, differing, max_channel, mean_abs, first })
}

/// The verdict of a batching A/B (round 20, from Claude's code reply #5): tolerance 0 only
/// means something if the harness itself is deterministic, so the A/B renders per-mesh
/// twice and compares those two first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbVerdict {
    /// Batched frame equals the per-mesh frame.
    Identical,
    /// Two per-mesh renders differ, so this A/B proves nothing (something moves between frames).
    HarnessNotDeterministic,
    /// The per-mesh renders agree and the batched one does not.
    BatchingChangesPixels,
    /// Zero differing pixels but no fewer draw calls: batching never engaged, so the diff proves nothing.
    /// (Round 21, from Claude's code reply #6: the 0-diff line is trivial when the batched render
    /// quietly used the per-mesh path — the call count is the check that it did not.)
    BatchingNotEngaged,
}

/// One batching A/B: the control (per-mesh rendered twice) and the batched comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct AbReport {
    pub verdict: AbVerdict,
    pub control: ImageDiff,
    pub batched: ImageDiff,
    /// x0, y0, x1, y1 (inclusive) around every pixel where batching changed the picture.
    pub bbox: Option<[u32; 4]>,
}

impl AbReport {
    pub fn summary(&self) -> String {
        format!("batch A/B {:?}: control (per-mesh twice) [{}]; batched [{}]; changed area {:?}", self.verdict, self.control.summary(), self.batched.summary(), self.bbox)
    }
}

/// Smallest box around every pixel where `a` and `b` differ by more than `tol`.
pub fn diff_bbox(a: &[u8], b: &[u8], width: u32, tol: u8) -> Option<[u32; 4]> {
    let w = width as usize;
    if w == 0 || a.len() != b.len() || a.len() & 3 != 0 {
        return None;
    }
    let mut bb: Option<[u32; 4]> = None;
    for (i, (pa, pb)) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).enumerate() {
        if pa.iter().zip(pb).any(|(x, y)| x.abs_diff(*y) > tol) {
            let x = u32::try_from(i % w).unwrap_or(u32::MAX);
            let y = u32::try_from(i / w).unwrap_or(u32::MAX);
            bb = Some(match bb {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            });
        }
    }
    bb
}

/// `per_mesh_1` and `per_mesh_2` are two renders of the same frame without batching; `batched` is the third.
pub fn ab_report(per_mesh_1: &[u8], per_mesh_2: &[u8], batched: &[u8], width: u32, tol: u8) -> Result<AbReport, String> {
    let control = diff_rgba(per_mesh_1, per_mesh_2, width, tol)?;
    let diff = diff_rgba(per_mesh_1, batched, width, tol)?;
    let verdict = if control.differing > 0 {
        AbVerdict::HarnessNotDeterministic
    } else if diff.differing == 0 {
        AbVerdict::Identical
    } else {
        AbVerdict::BatchingChangesPixels
    };
    let bbox = if diff.differing > 0 { diff_bbox(per_mesh_1, batched, width, tol) } else { None };
    Ok(AbReport { verdict, control, batched: diff, bbox })
}

/// One batching A/B with its draw-call counts (round 21, from Claude's code reply #6): the
/// pixel verdict plus whether batching actually drew fewer calls.
#[derive(Debug, Clone, PartialEq)]
pub struct AbCallsReport {
    pub verdict: AbVerdict,
    pub report: AbReport,
    pub calls_per_mesh: u32,
    pub calls_batched: u32,
}

impl AbCallsReport {
    pub fn summary(&self) -> String {
        format!("batch A/B {:?}: draw calls per-mesh {} -> batched {}; {}", self.verdict, self.calls_per_mesh, self.calls_batched, self.report.summary())
    }
}

/// `calls_*` are the draw-call counts of the per-mesh render and of the batched render of the same frame.
pub fn ab_report_with_calls(per_mesh_1: &[u8], per_mesh_2: &[u8], batched: &[u8], width: u32, tol: u8, calls_per_mesh: u32, calls_batched: u32) -> Result<AbCallsReport, String> {
    let report = ab_report(per_mesh_1, per_mesh_2, batched, width, tol)?;
    let verdict = match report.verdict {
        AbVerdict::Identical if calls_per_mesh > 0 && calls_batched >= calls_per_mesh => AbVerdict::BatchingNotEngaged,
        v => v,
    };

    Ok(AbCallsReport { verdict, report, calls_per_mesh, calls_batched })
}

/// Draw calls by pass, to see what a frame's call count is made of (round 21, from Claude's
/// code reply #6). The glow passes never counted in the overlay's `draw_calls` (pre-existing),
/// so `glow` is counted here even though it is not in `total` — `known()` can exceed it and
/// `other` saturates at 0; the per-pass sizes are still the diagnostic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallBreakdown {
    pub main_batches: u32,
    pub main_meshes: u32,
    pub strips: u32,
    pub floor_shadow_batches: u32,
    pub floor_shadow_meshes: u32,
    pub glow: u32,
    pub fighters: u32,
}

impl CallBreakdown {
    pub fn known(&self) -> u32 {
        [self.main_batches, self.main_meshes, self.strips, self.floor_shadow_batches, self.floor_shadow_meshes, self.glow, self.fighters].iter().fold(0u32, |a, b| a.saturating_add(*b))
    }

    /// `total` is the frame's own draw-call counter; whatever the counters here miss shows as "other".
    pub fn summary(&self, total: u32) -> String {
        format!(
            "calls {total}: main batches {} + meshes {}, strips {}, floor-shadow batches {} + meshes {}, glow {}, fighters {}, other {}",
            self.main_batches,
            self.main_meshes,
            self.strips,
            self.floor_shadow_batches,
            self.floor_shadow_meshes,
            self.glow,
            self.fighters,
            total.saturating_sub(self.known())
        )
    }
}

/// CPU a thread last ran on, from a `/proc/<pid>/task/<tid>/stat` line (field 39, "processor").
/// (Round 21, from Claude's code reply #6: the Bowl per-session lottery test.)
pub fn last_cpu_from_stat(stat: &str) -> Option<u32> {
    // the command name sits in parentheses and may itself hold spaces or ')': skip past the last one
    let rest = stat.get(stat.rfind(')')? + 1..)?;
    // fields continue at 3 (state) after the ')', so field 39 is the 37th token
    rest.split_whitespace().nth(36)?.parse().ok()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn current_thread_cpu() -> Option<u32> {
    last_cpu_from_stat(&std::fs::read_to_string("/proc/thread-self/stat").ok()?)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn current_thread_cpu() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiler_averages_and_reports_every_n_frames() {
        let mut p = FrameProfiler::new(2);
        let mut report = String::new();
        for _ in 0..2 {
            p.mark_at("a", 0);
            p.mark_at("b", 1000);
            if let Some(r) = p.end_frame_at(3000) {
                report = r;
            }
        }
        assert!(report.contains("a: avg 1.00 ms max 1.00 ms"), "{report}");
        assert!(report.contains("b: avg 2.00 ms max 2.00 ms"), "{report}");
        assert!(report.contains("frame: avg 3.00 ms"), "{report}");
    }

    #[test]
    fn toggles_parse_words_and_reject_unknown() {
        assert_eq!(PassToggles::parse("statics, GLOW").map(|t| (t.statics, t.glow, t.strips)), Ok((true, true, false)));
        assert!(PassToggles::parse("statics,bogus").is_err());
        assert_eq!(PassToggles::parse(""), Ok(PassToggles::default()));
    }

    #[test]
    fn diff_rgba_counts_and_locates_differences() {
        let a = vec![10u8; 4 * 4 * 2]; // 4x2
        let mut b = a.clone();
        assert_eq!(diff_rgba(&a, &b, 4, 0).map(|d| d.differing), Ok(0));
        b[4 * 5 + 1] = 13; // pixel index 5 = (1, 1), green +3
        let d = diff_rgba(&a, &b, 4, 0).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((d.differing, d.max_channel, d.first), (1, 3, Some((1, 1))));
        assert_eq!(diff_rgba(&a, &b, 4, 3).map(|d| d.differing), Ok(0)); // within tolerance
        assert!(d.summary().contains("1 of 8 pixels"));
    }

    #[test]
    fn diff_rgba_rejects_bad_shapes() {
        assert!(diff_rgba(&[0; 8], &[0; 4], 1, 0).is_err());
        assert!(diff_rgba(&[0; 6], &[0; 6], 1, 0).is_err());
        assert!(diff_rgba(&[0; 12], &[0; 12], 2, 0).is_err()); // 3 pixels, width 2
        assert!(diff_rgba(&[0; 4], &[0; 4], 0, 0).is_err());
    }

    #[test]
    fn ab_report_tells_apart_the_three_outcomes() {
        let a = vec![10u8; 4 * 4 * 4]; // 4x4
        let mut moved = a.clone();
        moved[4 * 5] = 99; // pixel (1, 1)
        let same = ab_report(&a, &a, &a, 4, 0).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((same.verdict, same.bbox), (AbVerdict::Identical, None));
        let changed = ab_report(&a, &a, &moved, 4, 0).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((changed.verdict, changed.bbox), (AbVerdict::BatchingChangesPixels, Some([1, 1, 1, 1])));
        let flaky = ab_report(&a, &moved, &a, 4, 0).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(flaky.verdict, AbVerdict::HarnessNotDeterministic);
        assert!(flaky.summary().contains("HarnessNotDeterministic"));
        assert!(ab_report(&a, &a, &a[..8], 4, 0).is_err());
    }

    #[test]
    fn diff_bbox_spans_all_differences() {
        let a = vec![0u8; 4 * 4 * 3]; // 4x3
        let mut b = a.clone();
        b[0] = 5; // (0, 0)
        b[4 * (2 * 4 + 3)] = 5; // (3, 2)
        assert_eq!(diff_bbox(&a, &b, 4, 0), Some([0, 0, 3, 2]));
        assert_eq!(diff_bbox(&a, &b, 4, 5), None);
        assert_eq!(diff_bbox(&a, &b[..4], 4, 0), None);
    }

    #[test]
    fn identical_pixels_with_no_fewer_calls_means_batching_was_not_engaged() {
        let a = vec![1u8; 16]; // 2x2
        let go = |pm, b| ab_report_with_calls(&a, &a, &a, 2, 0, pm, b).map(|r| r.verdict);
        assert_eq!(go(100, 100), Ok(AbVerdict::BatchingNotEngaged));
        assert_eq!(go(100, 7), Ok(AbVerdict::Identical));
        assert_eq!(go(0, 0), Ok(AbVerdict::Identical)); // nothing visible: not a failure of batching
    }

    #[test]
    fn call_breakdown_reports_what_it_did_not_count_as_other() {
        let c = CallBreakdown { main_meshes: 5, strips: 3, ..Default::default() };
        assert_eq!(c.known(), 8);
        assert!(c.summary(10).contains("other 2"));
        assert!(c.summary(4).contains("other 0")); // never underflows
    }

    #[test]
    fn last_cpu_is_field_39_even_with_odd_command_names() {
        let line = |comm: &str| {
            let mut s = format!("4242 ({comm}) S");
            for n in 4..=52 {
                let _ = write!(s, " {}", if n == 39 { 7 } else { n });
            }
            s
        };
        assert_eq!(last_cpu_from_stat(&line("kumite main")), Some(7));
        assert_eq!(last_cpu_from_stat(&line("a) b (c")), Some(7));
        assert_eq!(last_cpu_from_stat("garbage"), None);
        assert_eq!(last_cpu_from_stat("1 (x) S 1 2"), None);
    }
}

//! Accounting for the stage's per-frame animation work (`Scene::animate`), logged once a second while profiling.
//! (Round 29, Claude reply #12: stage 18's draw-poses is 172 ms and the suspects — channel
//! texture updates with whole-texture mip rebuilds, spin/Track writes — need per-part numbers.)

use std::fmt::Write as _;

/// Microseconds on a clock that starts at its first call. Always 0 on the web, where `Instant` does not exist.
#[cfg(not(target_arch = "wasm32"))]
pub fn clock_us() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    u64::try_from(EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros()).unwrap_or(u64::MAX)
}
#[cfg(target_arch = "wasm32")]
pub fn clock_us() -> u64 {
    0
}

pub fn stamp(on: bool) -> u64 {
    if on {
        clock_us()
    } else {
        0
    }
}
pub fn since(on: bool, t: u64) -> u64 {
    if on {
        clock_us().saturating_sub(t)
    } else {
        0
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub items: u32,
    pub bytes: u64,
    pub us: u64,
}

impl Part {
    pub fn note(&mut self, bytes: u64, us: u64) {
        self.items += 1;
        self.bytes += bytes;
        self.us += us;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AnimFrame {
    /// The fades/places/shears maps (built only when a Track mesh exists): `items` is 1 when built.
    pub maps: Part,
    /// Channel updates that happened this frame.
    pub channels: Part,
    /// Mip rebuilds (one per distinct texture when batched).
    pub mips: Part,
    pub spin: Part,
    pub frames: Part,
    pub track: Part,
    /// How many channels the stage has (the updated count is `channels.items`).
    pub channels_total: u32,
}

impl AnimFrame {
    fn add(&mut self, o: &Self) {
        for (a, b) in [(&mut self.maps, &o.maps), (&mut self.channels, &o.channels), (&mut self.mips, &o.mips), (&mut self.spin, &o.spin), (&mut self.frames, &o.frames), (&mut self.track, &o.track)] {
            a.items += b.items;
            a.bytes += b.bytes;
            a.us += b.us;
        }
        self.channels_total = o.channels_total;
    }
    pub fn total_us(&self) -> u64 {
        self.maps.us + self.channels.us + self.mips.us + self.spin.us + self.frames.us + self.track.us
    }
}

#[derive(Debug, Default)]
pub struct AnimProfile {
    sum: AnimFrame,
    frames: u32,
    window_start: Option<u64>,
}

impl AnimProfile {
    pub fn record(&mut self, f: &AnimFrame) {
        self.sum.add(f);
        self.frames += 1;
    }

    /// A per-frame-average line every `every_us`, with the number of frames it covers; starts a new window.
    pub fn report(&mut self, now_us: u64, every_us: u64) -> Option<(u32, String)> {
        let start = *self.window_start.get_or_insert(now_us);
        if self.frames == 0 || now_us.saturating_sub(start) < every_us {
            return None;
        }
        let n = f64::from(self.frames);
        let ms = |us: u64| us as f64 / 1000.0 / n;
        let per = |x: u32| f64::from(x) / n;
        let kb = |b: u64| b as f64 / 1024.0 / n;
        let s = &self.sum;
        let mut out = String::new();
        let _ = write!(
            out,
            "animate, per frame over {} frames: {:.2} ms = maps {:.2} + channels {:.2} ({:.1} of {} updated, {:.1} KB) + mips {:.2} ({:.1} textures) + spin {:.2} ({:.1} meshes, {:.2} KB) + frames {:.2} ({:.1} meshes) + track {:.2} ({:.1} meshes, {:.1} KB)",
            self.frames,
            ms(s.total_us()),
            ms(s.maps.us),
            ms(s.channels.us),
            per(s.channels.items),
            s.channels_total,
            kb(s.channels.bytes),
            ms(s.mips.us),
            per(s.mips.items),
            ms(s.spin.us),
            per(s.spin.items),
            kb(s.spin.bytes),
            ms(s.frames.us),
            per(s.frames.items),
            ms(s.track.us),
            per(s.track.items),
            kb(s.track.bytes),
        );
        let frames = self.frames;
        *self = Self { window_start: Some(now_us), ..Self::default() };
        Some((frames, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_averages_over_the_window_and_starts_a_new_one() {
        let mut p = AnimProfile::default();
        assert!(p.report(0, 1_000_000).is_none()); // nothing recorded yet; the window starts at 0
        let mut f = AnimFrame::default();
        f.channels.note(1000, 50_000);
        f.channels.note(1000, 50_000);
        f.spin.note(64, 1_000);
        f.channels_total = 5;
        p.record(&f);
        p.record(&f);
        assert!(p.report(999_999, 1_000_000).is_none(), "the window is not over");
        let (frames, text) = p.report(1_000_000, 1_000_000).unwrap_or_default();
        assert_eq!(frames, 2);
        assert!(text.contains("101.00 ms") && text.contains("channels 100.00 (2.0 of 5 updated, 2.0 KB)") && text.contains("spin 1.00 (1.0 meshes"), "{text}");
        assert!(p.report(1_000_001, 1_000_000).is_none(), "the window restarted empty");
    }

    #[test]
    fn stamps_cost_nothing_when_off() {
        assert_eq!(stamp(false), 0);
        assert_eq!(since(false, 123), 0);
    }
}

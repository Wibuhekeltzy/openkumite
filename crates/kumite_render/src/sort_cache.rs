//! Measure how often a `sort_mesh` call would repeat its previous inputs exactly.
//! (Round 24, from Claude's code reply #7: the sort-skip meter. It changes nothing —
//! `sort_mesh` still sorts every frame — it only records whether the inputs were
//! identical to the previous call's, so the next device log says whether skipping a
//! re-sort is worth building. A hit needs bit-identical inputs: -0.0 and 0.0 differ,
//! and no epsilon test is used, because a tolerance would change the draw order.)

use glam::Mat4;

/// Everything `sort_mesh`'s output depends on, compared bit for bit (-0.0 and 0.0 differ: conservative).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortKey {
    view_proj: [u32; 16],
    spin: [u32; 16],
    generation: u64,
    cull: bool,
}

impl SortKey {
    pub fn new(view_proj: Mat4, spin: Mat4, generation: u64, cull: bool) -> Self {
        Self { view_proj: view_proj.to_cols_array().map(f32::to_bits), spin: spin.to_cols_array().map(f32::to_bits), generation, cull }
    }
}

#[derive(Debug, Default)]
pub struct SortSkipMeter {
    last: Option<SortKey>,
    pub same: u64,
    pub changed: u64,
}

impl SortSkipMeter {
    /// Records one sort call; true if its inputs equal the previous call's.
    pub fn observe(&mut self, key: SortKey) -> bool {
        let same = self.last == Some(key);
        self.last = Some(key);
        if same {
            self.same += 1;
        } else {
            self.changed += 1;
        }
        same
    }

    pub fn hit_rate(&self) -> Option<f64> {
        let n = self.same + self.changed;
        (n > 0).then(|| self.same as f64 / n as f64)
    }

    /// The last observed key, if any. The sort-skip round reads this to decide
    /// whether the previous sort's index order is still valid.
    pub fn last_key(&self) -> Option<SortKey> {
        self.last
    }

    /// Forget the last inputs, so the next call sorts and writes (round 28: used when a
    /// recorded sky upload was never submitted, so what the shadow says the GPU holds may
    /// be wrong).
    pub fn forget(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_inputs_are_a_hit_and_any_change_is_a_miss() {
        let mut m = SortSkipMeter::default();
        let k = SortKey::new(Mat4::IDENTITY, Mat4::IDENTITY, 0, true);
        assert!(!m.observe(k));
        assert!(m.observe(k));
        assert!(!m.observe(SortKey::new(Mat4::from_rotation_y(0.001), Mat4::IDENTITY, 0, true)));
        assert!(!m.observe(SortKey::new(Mat4::from_rotation_y(0.001), Mat4::from_rotation_x(0.1), 0, true)));
        assert!(!m.observe(SortKey::new(Mat4::from_rotation_y(0.001), Mat4::from_rotation_x(0.1), 1, true)));
        assert!(!m.observe(SortKey::new(Mat4::from_rotation_y(0.001), Mat4::from_rotation_x(0.1), 1, false)));
        assert_eq!((m.same, m.changed), (1, 5));
        assert_eq!(m.hit_rate(), Some(1.0 / 6.0));
        assert_eq!(SortSkipMeter::default().hit_rate(), None);
    }

    #[test]
    fn last_key_returns_latest_observation_or_none() {
        let mut meter = SortSkipMeter::default();
        assert_eq!(meter.last_key(), None);

        let key = SortKey::new(Mat4::IDENTITY, Mat4::IDENTITY, 0, true);
        meter.observe(key);
        assert_eq!(meter.last_key(), Some(key));
    }

    #[test]
    fn forget_makes_the_next_call_sort_again() {
        let mut meter = SortSkipMeter::default();
        let key = SortKey::new(Mat4::IDENTITY, Mat4::IDENTITY, 0, true);
        meter.observe(key);
        meter.forget();
        assert_eq!(meter.last_key(), None);
        assert!(!meter.observe(key), "the same inputs after a forget are a miss, not a hit");
    }
}

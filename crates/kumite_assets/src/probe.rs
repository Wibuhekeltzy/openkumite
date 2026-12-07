//! Game-step profiling (round 31, Claude reply #14, adapted to the real code):
//! per-phase timers and counts, process-global and OFF by default.
//!
//! Why a global and not a field: the sim's structs feed `state_hash`, rollback
//! copies and serde derives. A field would touch all of them. A global touches
//! none, and nothing in the sim reads it back, so it cannot feed the
//! simulation. It holds integers only.
//!
//! Why here and not in `kumite_game`: `Character::pose` is here, and it is the
//! one place that can count exact pose repeats. The clock lives in
//! `kumite_game::probe`, because this crate has no clock and should not gain one.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Every timed part of a game step, plus overlays. `Role` says how the report
/// adds them up; see `render`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    StepFight,
    StepAfter,
    TagStep,
    AiPrepare,
    AiThink,
    Spheres,
    Sim,
    Follow,
    Faces,
    Heads,
    Hands,
    Springs,
    ArenaTasks,
    Objects,
    Snapshot,
    Dust,
    Sound,
    Camera,
    Chest,
    ArenaStep,
    PoseAnimated,
    PoseLayers,
}

/// How a phase relates to the step total.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// One step's total. Arcade's total is `StepFight + StepAfter` (the real
    /// `Game::step` is exactly those two); Tag's is `TagStep` alone.
    Total,
    /// A part of the step: children sum to the total, plus `other`.
    Child,
    /// Timed inside a child (or, for `StepAfter`, half the arcade total);
    /// shown, never added to the children.
    Overlay,
    /// Outside the step (the app's arena prefix, per step).
    Sibling,
}

pub const PHASES: usize = 22;

impl Phase {
    pub const ALL: [Phase; PHASES] = [
        Phase::StepFight,
        Phase::StepAfter,
        Phase::TagStep,
        Phase::AiPrepare,
        Phase::AiThink,
        Phase::Spheres,
        Phase::Sim,
        Phase::Follow,
        Phase::Faces,
        Phase::Heads,
        Phase::Hands,
        Phase::Springs,
        Phase::ArenaTasks,
        Phase::Objects,
        Phase::Snapshot,
        Phase::Dust,
        Phase::Sound,
        Phase::Camera,
        Phase::Chest,
        Phase::ArenaStep,
        Phase::PoseAnimated,
        Phase::PoseLayers,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::StepFight => "step-fight",
            Self::StepAfter => "step-after",
            Self::TagStep => "step-tag-game",
            Self::AiPrepare => "ai-prepare",
            Self::AiThink => "ai-think",
            Self::Spheres => "spheres",
            Self::Sim => "sim",
            Self::Follow => "follow",
            Self::Faces => "faces",
            Self::Heads => "heads",
            Self::Hands => "hands",
            Self::Springs => "springs",
            Self::ArenaTasks => "arena-tasks",
            Self::Objects => "objects",
            Self::Snapshot => "snapshot",
            Self::Dust => "dust",
            Self::Sound => "sound",
            Self::Camera => "camera",
            Self::Chest => "chest",
            Self::ArenaStep => "arena-step",
            Self::PoseAnimated => "pose-animated",
            Self::PoseLayers => "pose-layers",
        }
    }

    pub fn role(self) -> Role {
        match self {
            Self::StepFight | Self::TagStep => Role::Total,
            Self::StepAfter => Role::Overlay,
            Self::ArenaStep => Role::Sibling,
            Self::PoseAnimated | Self::PoseLayers => Role::Overlay,
            _ => Role::Child,
        }
    }
}

pub const COUNTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Steps,
    PoseCalls,
    PoseRepeats,
    PoseNodes,
    PoseFromCalls,
    PoseFromRepeats,
    GamePoseFull,
    GamePoseAnimated,
    TagPoseFull,
    TagPoseAnimated,
    Volumes,
    /// CPU fighters whose think was skipped because they are dead (round 36,
    /// DeepSeek AI-step audit: cadence vs decisions, without touching the AI).
    AiDeadSkips,
    /// Sounds started by `Game::step_sound` (round 37, DeepSeek sound audit:
    /// events/step beside the sound phase's average and max).
    SoundEvents,
    /// Spring slots stepped by `Game::step_springs` (round 38, DeepSeek
    /// springs/hands audit: only Roger/True Ogre carry springs, so this
    /// names whether the springs phase can matter at all).
    SpringSlots,
    /// Hands whose finger mix was skipped as settled, weight 0 (round 38).
    HandsSettled,
    /// Live effect objects when `Objects::step` ran (round 40, DeepSeek
    /// objects/vfx audit: the objects phase's denominator).
    ObjectsLive,
}

impl Count {
    pub fn name(self) -> &'static str {
        match self {
            Self::Steps => "steps",
            Self::PoseCalls => "PoseCalls",
            Self::PoseRepeats => "PoseRepeats",
            Self::PoseNodes => "PoseNodes",
            Self::PoseFromCalls => "PoseFromCalls",
            Self::PoseFromRepeats => "PoseFromRepeats",
            Self::GamePoseFull => "GamePoseFull",
            Self::GamePoseAnimated => "GamePoseAnimated",
            Self::TagPoseFull => "TagPoseFull",
            Self::TagPoseAnimated => "TagPoseAnimated",
            Self::Volumes => "Volumes",
            Self::AiDeadSkips => "AiDeadSkips",
            Self::SoundEvents => "SoundEvents",
            Self::SpringSlots => "SpringSlots",
            Self::HandsSettled => "HandsSettled",
            Self::ObjectsLive => "ObjectsLive",
        }
    }
}

/// Ring of recent pose keys. 128 entries covers a step's poses several times
/// over; a key older than that is forgotten, which can only undercount
/// repeats, never invent one.
const RING: usize = 128;

pub struct Probe {
    enabled: AtomicBool,
    epoch: AtomicU64,
    us: [AtomicU64; PHASES],
    max_us: [AtomicU64; PHASES],
    hits: [AtomicU64; PHASES],
    counts: [AtomicU64; COUNTS],
    ring: [AtomicU64; RING],
    ring_epoch: [AtomicU64; RING],
    ring_next: AtomicUsize,
}

impl Probe {
    pub const fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            us: [const { AtomicU64::new(0) }; PHASES],
            max_us: [const { AtomicU64::new(0) }; PHASES],
            hits: [const { AtomicU64::new(0) }; PHASES],
            counts: [const { AtomicU64::new(0) }; COUNTS],
            ring: [const { AtomicU64::new(0) }; RING],
            ring_epoch: [const { AtomicU64::new(0) }; RING],
            ring_next: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn enabled(&self) -> bool {
        self.enabled.load(Relaxed)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Relaxed);
    }

    /// A step (or a draw, or a tag swap) begins: pose repeats are counted
    /// within an epoch.
    #[inline]
    pub fn new_epoch(&self) {
        if self.enabled() {
            self.epoch.fetch_add(1, Relaxed);
            self.ring_next.store(0, Relaxed);
        }
    }

    pub fn add(&self, phase: Phase, us: u64) {
        let i = phase.index();
        self.us[i].fetch_add(us, Relaxed);
        self.hits[i].fetch_add(1, Relaxed);
        let mut cur = self.max_us[i].load(Relaxed);
        while us > cur {
            match self.max_us[i].compare_exchange_weak(cur, us, Relaxed, Relaxed) {
                Ok(_) => break,
                Err(now) => cur = now,
            }
        }
    }

    #[inline]
    pub fn count(&self, c: Count, n: u64) {
        if self.enabled() {
            self.counts[c as usize].fetch_add(n, Relaxed);
        }
    }

    /// One `Character::pose`/`pose_from` call: `ids` = owner address, other
    /// address (0 for `pose`), clip, frame; `lock` = `lock_root_xz`. A repeat
    /// is the same key seen earlier in this epoch: that call could have reused
    /// the earlier result bit-for-bit, because `Character::pose` is a pure
    /// function of exactly these inputs.
    #[inline]
    pub fn note_pose(&self, nodes: usize, ids: [usize; 4], lock: bool) {
        if !self.enabled() {
            return;
        }
        let from = ids[1] != 0;
        self.count(if from { Count::PoseFromCalls } else { Count::PoseCalls }, 1);
        self.count(Count::PoseNodes, nodes as u64);
        let key = pose_key(ids, lock);
        let epoch = self.epoch.load(Relaxed);
        let mut repeat = false;
        for i in 0..RING {
            if self.ring_epoch[i].load(Relaxed) == epoch && self.ring[i].load(Relaxed) == key {
                repeat = true;
                break;
            }
        }
        if repeat {
            self.count(if from { Count::PoseFromRepeats } else { Count::PoseRepeats }, 1);
        }
        let slot = self.ring_next.fetch_add(1, Relaxed) % RING;
        self.ring[slot].store(key, Relaxed);
        self.ring_epoch[slot].store(epoch, Relaxed);
    }

    /// Everything since the last call, then back to zero.
    pub fn take(&self) -> Sample {
        Sample {
            us: std::array::from_fn(|i| self.us[i].swap(0, Relaxed)),
            max_us: std::array::from_fn(|i| self.max_us[i].swap(0, Relaxed)),
            hits: std::array::from_fn(|i| self.hits[i].swap(0, Relaxed)),
            counts: std::array::from_fn(|i| self.counts[i].swap(0, Relaxed)),
        }
    }
}

impl Default for Probe {
    fn default() -> Self {
        Self::new()
    }
}

fn pose_key(ids: [usize; 4], lock: bool) -> u64 {
    // FNV-1a over the words, then a final mix. A collision would invent a
    // repeat; at 128 live keys the chance is negligible, and the counts are a
    // diagnostic, not a proof.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for w in ids {
        h ^= w as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h ^= (w as u64) >> 32;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= lock as u64;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    h ^ (h >> 29)
}

pub static PROBE: Probe = Probe::new();

#[inline]
pub fn enabled() -> bool {
    PROBE.enabled()
}

pub fn set_enabled(on: bool) {
    PROBE.set_enabled(on);
}

#[inline]
pub fn count(c: Count, n: u64) {
    PROBE.count(c, n);
}

/// Called from `Character::pose` (other = 0) and `pose_from`.
#[inline]
pub fn note_pose(nodes: usize, owner: usize, other: usize, clip: usize, frame: usize, lock: bool) {
    PROBE.note_pose(nodes, [owner, other, clip, frame], lock);
}

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub us: [u64; PHASES],
    pub max_us: [u64; PHASES],
    pub hits: [u64; PHASES],
    pub counts: [u64; COUNTS],
}

impl Sample {
    pub fn steps(&self) -> u64 {
        self.counts[Count::Steps as usize]
    }
}

/// The once-a-second report, or `None` when no step ran. Children are shown as
/// a share of the total; `other` is whatever the children do not account for,
/// so the split always sums to the total by construction. Overlays are shown
/// after `|`, never added. (Round-31 correction to Claude's draft: the arcade
/// total is `step_fight + step_after`, because the real `Game::step` runs
/// both and the children live in both halves.)
pub fn render(s: &Sample) -> Option<String> {
    let steps = s.steps();
    if steps == 0 {
        return None;
    }
    let tag = s.hits[Phase::TagStep.index()] > 0;
    let total_us = if tag { s.us[Phase::TagStep.index()] as f64 } else { (s.us[Phase::StepFight.index()] + s.us[Phase::StepAfter.index()]) as f64 };
    let per_step_ms = total_us / 1000.0 / steps as f64;
    let kind = if tag { "tag" } else { "arcade" };
    let mut out = format!("game step ({kind}): {per_step_ms:.2} ms/step over {steps} steps; split:");

    // Arcade AI (`Bout::input`) runs outside `step_fight + step_after`, so in
    // an arcade report ai-prepare/ai-think/chest are overlays, not children;
    // in Tag they run inside `TagGame::step` and are children.
    let ai_outside = |p: Phase| !tag && matches!(p, Phase::AiPrepare | Phase::AiThink | Phase::Chest);
    let mut kids: Vec<(Phase, u64)> = Phase::ALL.iter().copied().filter(|p| p.role() == Role::Child && !ai_outside(*p) && s.hits[p.index()] > 0).map(|p| (p, s.us[p.index()])).collect();
    kids.sort_by_key(|&(_, us)| std::cmp::Reverse(us));
    let child_us: u64 = kids.iter().map(|&(_, us)| us).sum();
    for (p, us) in &kids {
        let ms = *us as f64 / 1000.0 / steps as f64;
        let pct = if total_us > 0.0 { *us as f64 * 100.0 / total_us } else { 0.0 };
        out.push_str(&format!(" {} {ms:.2} ms ({pct:.0}%)", p.name()));
    }
    let other_us = (total_us as i64 - child_us as i64).max(0) as u64;
    let other_ms = other_us as f64 / 1000.0 / steps as f64;
    let other_pct = if total_us > 0.0 { other_us as f64 * 100.0 / total_us } else { 0.0 };
    out.push_str(&format!(" other {other_ms:.2} ms ({other_pct:.0}%)"));

    let overlays: Vec<String> = Phase::ALL
        .iter()
        .filter(|p| (p.role() == Role::Overlay || ai_outside(**p)) && s.hits[p.index()] > 0)
        .map(|p| {
            let ms = s.us[p.index()] as f64 / 1000.0 / steps as f64;
            format!("{} {ms:.2} ms", p.name())
        })
        .collect();
    if !overlays.is_empty() {
        out.push_str(&format!(" | {}", overlays.join(", ")));
    }

    let outside: Vec<String> = Phase::ALL
        .iter()
        .filter(|p| p.role() == Role::Sibling && s.hits[p.index()] > 0)
        .map(|p| {
            let ms = s.us[p.index()] as f64 / 1000.0 / steps as f64;
            format!("{} {ms:.2} ms/step", p.name())
        })
        .collect();
    if !outside.is_empty() {
        out.push_str(&format!(" | outside: {}", outside.join(", ")));
    }

    let per_step = |c: Count| s.counts[c as usize] as f64 / steps as f64;
    let pose_calls = s.counts[Count::PoseCalls as usize];
    let pose_repeats = s.counts[Count::PoseRepeats as usize];
    let repeat_pct = if pose_calls > 0 { pose_repeats as f64 * 100.0 / pose_calls as f64 } else { 0.0 };
    out.push_str(&format!(
        " | counts/step: PoseCalls {:.1} (repeats {:.1}, {repeat_pct:.0}%), PoseNodes {:.0}, PoseFromCalls {:.1} (repeats {:.1}), GamePoseFull {:.1}, GamePoseAnimated {:.1}, TagPoseFull {:.1}, TagPoseAnimated {:.1}, Volumes {:.1}",
        per_step(Count::PoseCalls),
        per_step(Count::PoseRepeats),
        per_step(Count::PoseNodes),
        per_step(Count::PoseFromCalls),
        per_step(Count::PoseFromRepeats),
        per_step(Count::GamePoseFull),
        per_step(Count::GamePoseAnimated),
        per_step(Count::TagPoseFull),
        per_step(Count::TagPoseAnimated),
        per_step(Count::Volumes),
    ));
    // AI cadence (round 36): prepare/think calls per step from the phase hits,
    // dead-fighter think skips from the count. Calls >> steps means several
    // CPUs think per step; dead skips name the already-skipped share.
    out.push_str(&format!(
        " | ai/step: prepare {:.1}, think {:.1}, dead-skips {:.1}",
        s.hits[Phase::AiPrepare.index()] as f64 / steps as f64,
        s.hits[Phase::AiThink.index()] as f64 / steps as f64,
        per_step(Count::AiDeadSkips),
    ));
    // Sound cadence + spike (round 37): calls/events per step and the worst
    // single sound step in the window (max_us was tracked but never shown);
    // camera/heads/faces worst steps beside it (Manus camera/heads audit).
    let max_ms = |p: Phase| s.max_us[p.index()] as f64 / 1000.0;
    out.push_str(&format!(
        " | sound/step: calls {:.1}, events {:.1}, max {:.2} ms | step-max: camera {:.2} ms, heads {:.2} ms, faces {:.2} ms",
        s.hits[Phase::Sound.index()] as f64 / steps as f64,
        per_step(Count::SoundEvents),
        max_ms(Phase::Sound),
        max_ms(Phase::Camera),
        max_ms(Phase::Heads),
        max_ms(Phase::Faces),
    ));
    // Springs/hands cadence (round 38): spring slots and settled (skipped)
    // hands per step, with each phase's worst single step.
    out.push_str(&format!(
        " | springs/step: slots {:.1}, max {:.2} ms | hands/step: settled {:.1}, max {:.2} ms",
        per_step(Count::SpringSlots),
        max_ms(Phase::Springs),
        per_step(Count::HandsSettled),
        max_ms(Phase::Hands),
    ));
    // Objects/vfx cadence (round 40): objects-step calls and live effect
    // objects per step with its worst step, and the dust spawn's calls/max.
    out.push_str(&format!(
        " | objects/step: calls {:.1}, live {:.1}, max {:.2} ms | dust/step: calls {:.1}, max {:.2} ms",
        s.hits[Phase::Objects.index()] as f64 / steps as f64,
        per_step(Count::ObjectsLive),
        max_ms(Phase::Objects),
        s.hits[Phase::Dust.index()] as f64 / steps as f64,
        max_ms(Phase::Dust),
    ));
    Some(out.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(steps: u64, f: impl FnOnce(&mut Sample)) -> Sample {
        let mut s = Sample::default();
        s.counts[Count::Steps as usize] = steps;
        f(&mut s);
        s
    }

    fn phase(s: &mut Sample, p: Phase, us: u64) {
        s.us[p.index()] = us;
        s.hits[p.index()] = 1;
    }

    #[test]
    fn the_split_sums_to_the_total_by_construction() {
        let s = sample(10, |s| {
            phase(s, Phase::TagStep, 80_000);
            phase(s, Phase::Sim, 40_000);
            phase(s, Phase::Spheres, 10_000);
            phase(s, Phase::PoseAnimated, 5_000);
        });
        let text = render(&s).unwrap_or_default();
        assert!(text.contains("game step (tag): 8.00 ms/step"), "{text}");
        assert!(text.contains("sim 4.00 ms (50%)"), "{text}");
        assert!(text.contains("spheres 1.00 ms (12%)"), "{text}");
        assert!(text.contains("other 3.00 ms (38%)"), "{text}");
        assert!(text.contains("| pose-animated 0.50 ms"), "{text}");
        assert!(text.contains("ai/step: prepare 0.0, think 0.0, dead-skips 0.0"), "{text}");
        assert!(text.contains("sound/step: calls 0.0, events 0.0, max 0.00 ms"), "{text}");
        assert!(text.contains("step-max: camera 0.00 ms, heads 0.00 ms, faces 0.00 ms"), "{text}");
    }

    #[test]
    fn arcade_total_is_step_fight_plus_step_after() {
        // The real Game::step is step_fight + step_after and the children live
        // in both halves, so the total must be their sum or the split cannot
        // sum to it.
        let s = sample(10, |s| {
            phase(s, Phase::StepFight, 25_000);
            phase(s, Phase::StepAfter, 15_000);
            phase(s, Phase::Sim, 20_000);
            phase(s, Phase::Faces, 10_000);
            phase(s, Phase::ArenaStep, 17_000);
        });
        let text = render(&s).unwrap_or_default();
        assert!(text.contains("game step (arcade): 4.00 ms/step"), "{text}");
        assert!(text.contains("sim 2.00 ms (50%)"), "{text}");
        assert!(text.contains("faces 1.00 ms (25%)"), "{text}");
        assert!(text.contains("other 1.00 ms (25%)"), "{text}");
        assert!(text.contains("step-after 1.50 ms"), "{text}");
        assert!(text.contains("outside: arena-step 1.70 ms/step"), "{text}");
        let over = sample(1, |s| {
            phase(s, Phase::StepFight, 1_000);
            phase(s, Phase::Sim, 2_000);
        });
        assert!(render(&over).unwrap_or_default().contains("other 0.00 ms"));
        assert!(render(&Sample::default()).is_none());
    }

    #[test]
    fn repeats_are_counted_within_an_epoch_only() {
        let p = Probe::new();
        p.set_enabled(true);
        p.new_epoch();
        p.note_pose(170, [1, 0, 0, 0], true);
        p.note_pose(170, [1, 0, 0, 0], true);
        p.note_pose(170, [1, 0, 1, 0], true);
        p.note_pose(170, [1, 2, 0, 0], true);
        p.note_pose(170, [1, 2, 0, 0], true);
        p.new_epoch();
        p.note_pose(170, [1, 0, 0, 0], true);
        let s = p.take();
        assert_eq!((s.counts[Count::PoseCalls as usize], s.counts[Count::PoseRepeats as usize]), (4, 1));
        assert_eq!((s.counts[Count::PoseFromCalls as usize], s.counts[Count::PoseFromRepeats as usize]), (2, 1));
        assert_eq!(s.counts[Count::PoseNodes as usize], 6 * 170);
        p.count(Count::Steps, 3);
        p.note_pose(170, [1, 0, 0, 0], true);
        let s = p.take();
        assert_eq!((s.counts[Count::Steps as usize], s.counts[Count::PoseCalls as usize]), (3, 1));
        // Off means off: nothing is counted.
        p.set_enabled(false);
        p.count(Count::Steps, 1);
        p.note_pose(170, [1, 0, 0, 0], true);
        let s = p.take();
        assert_eq!(s.counts[Count::Steps as usize], 0);
        assert_eq!(s.counts[Count::PoseCalls as usize], 0);
    }

    #[test]
    fn the_ring_forgets_old_keys_rather_than_inventing_repeats() {
        let p = Probe::new();
        p.set_enabled(true);
        p.new_epoch();
        for i in 0..100 {
            p.note_pose(1, [i, 0, 0, 0], true);
        }
        assert_eq!(p.take().counts[Count::PoseCalls as usize], 100);
        p.note_pose(1, [0, 0, 0, 0], true);
        assert_eq!(p.take().counts[Count::PoseRepeats as usize], 1);
    }
}

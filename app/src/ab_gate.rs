//! When the batching pixel A/B arms at a stage load (round 30, Claude reply #13).
//!
//! The A/B costs 0.3–1.1 s of extra offscreen renders at every stage load. Round 29
//! armed it in any diagnostic session — and plain logging is one, so a logging session
//! paid it on every load of every stage (the round-29 log: batch-ab on all 23 loads,
//! armed by `write_probe`). The gate now splits the reasons:
//!
//! - an explicit ask always runs: `kumite_batch_ab.txt` beside the log, a
//!   draw-affecting toggle (the picture under test is not the shipping picture), or
//!   profiling asked for on its own (`KUMITE_PROFILE`, no logging);
//! - plain logging (or `write_probe` alone, which changes no pixel) runs it once per
//!   stage per build, remembered in a ledger file beside the log;
//! - otherwise it does not run.
//!
//! The ledger key carries the crate version plus [`LEDGER_VERSION`], bumped by hand
//! whenever batching changes enough to re-verify: there is no per-build id in the
//! binary (the version string does not change between device builds), so a build that
//! changes batching without bumping this would silently skip re-verification on stages
//! already in the ledger. `kumite_batch_ab.txt` always forces a run regardless.

/// Bump when a round changes batching and the A/B must re-verify every stage once.
pub const LEDGER_VERSION: u32 = 58; // rounds 56-58: particle DrawState + app allocations + early-flag scratch — stages re-verify once

/// What the gate decided for one stage load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Run, and do not record it: an explicit diagnostic ask.
    Always,
    /// Run once, then record the stage in the ledger.
    OncePerBuild,
    /// Do not run.
    Skip,
}

/// The inputs the decision reads, gathered at stage load.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs {
    /// `kumite_batch_ab.txt` exists beside the log or in the save dir.
    pub explicit_file: bool,
    /// A toggle that changes the picture is on (every active toggle but `write_probe`).
    pub draw_toggles: bool,
    /// `write_probe` alone: it perturbs timing, never a pixel.
    pub write_probe: bool,
    pub profiling: bool,
    pub logging: bool,
    /// This stage's key is already in the ledger for this build.
    pub ledger_hit: bool,
}

pub fn decide(inputs: Inputs) -> Decision {
    if inputs.explicit_file || inputs.draw_toggles {
        return Decision::Always;
    }
    // Profiling with no logging and no write_probe can only have come from an
    // explicit ask (KUMITE_PROFILE): the logging button turns both on together,
    // and toggles turn profiling on too — but the only toggle left here is
    // write_probe, which must not arm the A/B by itself.
    if inputs.profiling && !inputs.logging && !inputs.write_probe {
        return Decision::Always;
    }
    if inputs.logging || inputs.profiling || inputs.write_probe {
        return if inputs.ledger_hit { Decision::Skip } else { Decision::OncePerBuild };
    }
    Decision::Skip
}

/// One stage's ledger line: build, stage identity, and the scene's shape, so the
/// same stage number in another game (a Tekken Tag arena vs an arcade stage) or a
/// changed scene does not inherit another scene's verification.
pub fn ledger_key(build: &str, stage: usize, ttt: bool, hidden: bool, practice: bool, statics: usize, sky: usize) -> String {
    format!("{build} stage={stage} ttt={} hidden={} practice={} statics={statics} sky={sky}", u8::from(ttt), u8::from(hidden), u8::from(practice))
}

/// The build half of the key: crate version + ledger version (see the module note
/// on why there is nothing finer to read).
pub fn build_id() -> String {
    format!("{}-ab{LEDGER_VERSION}", env!("CARGO_PKG_VERSION"))
}

/// Whether `key` is a line of the ledger text.
pub fn ledger_contains(text: &str, key: &str) -> bool {
    text.lines().any(|line| line.trim() == key)
}

/// Append `key` to the ledger at `path`, creating it if needed. Best-effort: a
/// ledger that cannot be written only means the A/B runs again next load.
pub fn ledger_record(path: &std::path::Path, key: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{key}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> Inputs {
        Inputs::default()
    }

    #[test]
    fn an_explicit_ask_always_runs() {
        assert_eq!(decide(Inputs { explicit_file: true, ledger_hit: true, ..inputs() }), Decision::Always);
        assert_eq!(decide(Inputs { draw_toggles: true, ledger_hit: true, ..inputs() }), Decision::Always);
        // KUMITE_PROFILE alone: profiling, no logging, no toggles.
        assert_eq!(decide(Inputs { profiling: true, ledger_hit: true, ..inputs() }), Decision::Always);
    }

    #[test]
    fn plain_logging_runs_once_per_stage_per_build() {
        // The logging button: logging and profiling together.
        let logging = Inputs { profiling: true, logging: true, ..inputs() };
        assert_eq!(decide(logging), Decision::OncePerBuild);
        assert_eq!(decide(Inputs { ledger_hit: true, ..logging }), Decision::Skip);
        assert_eq!(decide(Inputs { logging: true, ..inputs() }), Decision::OncePerBuild);
    }

    #[test]
    fn write_probe_alone_does_not_arm_every_load() {
        // Round 29's bug: write_probe (profiling on, logging on) armed all 23 loads.
        let probe = Inputs { write_probe: true, profiling: true, logging: true, ..inputs() };
        assert_eq!(decide(probe), Decision::OncePerBuild);
        assert_eq!(decide(Inputs { ledger_hit: true, ..probe }), Decision::Skip);
        // write_probe without logging still goes through the ledger, not Always.
        assert_eq!(decide(Inputs { write_probe: true, profiling: true, ..inputs() }), Decision::OncePerBuild);
    }

    #[test]
    fn a_plain_session_never_runs_it() {
        assert_eq!(decide(inputs()), Decision::Skip);
        assert_eq!(decide(Inputs { ledger_hit: true, ..inputs() }), Decision::Skip);
    }

    #[test]
    fn the_ledger_key_tells_scenes_apart() {
        let a = ledger_key("0.7.5-ab30", 14, true, false, false, 3000, 200);
        assert_eq!(a, ledger_key("0.7.5-ab30", 14, true, false, false, 3000, 200));
        assert_ne!(a, ledger_key("0.7.5-ab30", 14, false, false, false, 3000, 200), "another game's stage 14");
        assert_ne!(a, ledger_key("0.7.5-ab31", 14, true, false, false, 3000, 200), "a later build re-verifies");
        assert_ne!(a, ledger_key("0.7.5-ab30", 14, true, false, false, 3001, 200), "a changed scene");
        let text = format!("{a}\n{}\n", ledger_key("0.7.5-ab30", 0, true, false, false, 5616, 300));
        assert!(ledger_contains(&text, &a));
        assert!(!ledger_contains(&text, &ledger_key("0.7.5-ab30", 12, true, false, false, 100, 10)));
        assert!(!ledger_contains("", &a));
    }
}

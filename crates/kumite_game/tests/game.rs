//! Integration tests on the real converted assets (`assets/` from convert_all, or `$OPENKUMITE_ASSETS`).
//! They are skipped, with a note, when the assets are not present.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests and tools: a failure stops them

use kumite_assets::Assets;
use kumite_game::{parse_script, Game};
use kumite_sim::data::{Bank, Moveset, MovesetIndex};
use kumite_sim::input::Pad;
use kumite_sim::{RoundState, ONE};
use std::path::PathBuf;

fn assets() -> Option<Assets> {
    let root = std::env::var_os("OPENKUMITE_ASSETS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets"));
    match Assets::new(&root) {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("skipping: {e:#}");
            None
        }
    }
}

// (these tests check this one game's fighters: models 71 and 79 are its characters 0 and 1, the scripts their moves,
// throws, sparks, voices and win poses; 183 its arcade's final boss)
const MODEL_71: usize = 71;
const MODEL_79: usize = 79;
const START_X: f32 = -1000.0;

/// A fight whose P2 is a CPU-style dummy: without the guard input flag (+0xCA) its neutral stance does not
/// block, so P1's attacks land.
fn load_vs_dummy(a: &Assets, models: [usize; 2]) -> Game {
    let mut g = Game::load(a, models).expect("load fight");
    g.fight.fighters[1].guard_input = false;
    g
}

/// Run a P1 script (P2 an idle dummy) and return the game.
fn run(a: &Assets, models: [usize; 2], script: &str, extra_idle: usize) -> Game {
    let mut g = load_vs_dummy(a, models);
    for pad in parse_script(script).expect("script") {
        g.step([pad, Pad::default()]);
    }
    for _ in 0..extra_idle {
        g.step([Pad::default(); 2]);
    }
    g
}

fn hp(g: &Game, i: usize) -> i32 {
    g.fight.fighters[i].health / ONE
}

fn moveset(a: &Assets, file: &str) -> Moveset {
    kumite_sim::data::load(&a.root.join("gamedata/movesets").join(file)).expect("moveset")
}

/// Every fighter but the Force soldiers casts a shadow (shadows.json), its joints all in the skeleton.
#[test]
fn every_fighter_has_its_shadow_mesh() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let shadows: kumite_assets::Shadows = a.gamedata("shadows.json").unwrap();
    for m in &index.models {
        let mesh = shadows.of(m.model_record);
        if (259..=271).contains(&m.model_record) {
            assert!(mesh.is_none(), "soldier {} has a shadow", m.model_record);
            continue;
        }
        let c = a.character(m.model_record).unwrap();
        let (v, i) = mesh.and_then(|s| c.shadow(s)).unwrap_or_else(|| panic!("model {}: no shadow", m.model_record));
        assert!(v.len() >= 70 && i.len() >= 3 * 60 && i.iter().all(|&k| (k as usize) < v.len()), "model {}", m.model_record);
    }
}

#[test]
fn every_character_loads_and_every_move_has_its_animation() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let common = moveset(&a, "common.json");
    // the original 52 models, then any extra fighters (model records 900..)
    assert_eq!(index.models.iter().filter(|m| m.model_record < 900).count(), 52);
    let mut checked = 0;
    for m in &index.models {
        let c = a.character(m.model_record).unwrap_or_else(|e| panic!("model {}: {e:#}", m.model_record));
        assert!(!c.vertices.is_empty() && !c.indices.is_empty() && !c.joints.is_empty(), "{} empty", c.name);
        let own = moveset(&a, &m.moveset_file);
        for mv in own.moves.iter().chain(&common.moves) {
            let clip = c.clip(&mv.anim).unwrap_or_else(|| panic!("{}: animation {} missing", c.name, mv.anim));
            let frames = c.clips[clip].frames as u32;
            assert!(frames == mv.frames || mv.frames == 0, "{}: {} has {frames} frames, move says {}", c.name, mv.anim, mv.frames);
            checked += 1;
        }
    }
    eprintln!("checked {checked} move animations");
}

#[test]
fn every_stage_loads() {
    let Some(a) = assets() else { return };
    for id in 0..20 {
        let s = a.stage(id).unwrap_or_else(|e| panic!("stage {id}: {e:#}"));
        assert!(!s.meshes.is_empty(), "stage {id}: no floor");
        assert!(!s.textures.is_empty(), "stage {id}: no textures");
        match id {
            0..=14 => assert!(!s.sky.is_empty(), "arena {id}: no backdrop"),
            15..=18 => {
                assert!(s.placements.iter().any(|p| p.extras["type"] == "enemy"), "force stage {id}: no enemies");
                assert!(s.item_mesh.is_some(), "force stage {id}: no pickup sprite");
                assert!(s.backdrop_wall && !s.sky.is_empty(), "force stage {id}: no backdrop wall");
            }
            _ => {}
        }
    }
}

#[test]
fn idle_fighters_stay_put_and_take_no_damage() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_71], "", 300);
    let x = g.fight.fighters[0].root().x;
    assert!((x - START_X).abs() < 50.0, "P1 drifted to {x}");
    assert_eq!((hp(&g, 0), hp(&g, 1)), (130, 130));
    assert_eq!(g.fight.state, RoundState::Fighting);
    // the neutral stance is move 0 of the character's own set (alias 3)
    assert_eq!(g.fight.fighters[0].current.bank, Bank::Own);
}

#[test]
fn walking_forward_and_back_moves_the_fighter() {
    let Some(a) = assets() else { return };
    let fwd = run(&a, [MODEL_71, MODEL_79], "f*60", 0).fight.fighters[0].root().x;
    assert!(fwd - START_X > 300.0, "walked forward only to {fwd}");
    let back = run(&a, [MODEL_71, MODEL_79], "b*60", 0).fight.fighters[0].root().x;
    assert!(START_X - back > 200.0, "walked back only to {back}");
}

#[test]
fn close_jab_hits_the_head_for_six_and_the_victim_reacts() {
    let Some(a) = assets() else { return };
    let ms = moveset(&a, "moveset_00.json");
    let reactions: kumite_sim::data::Reactions = kumite_sim::data::load(&a.root.join("gamedata/reactions.json")).unwrap();
    // expected victim move: the jab's reaction entry, front-standing slot, through the victim's alias table
    let jab = &ms.moves[104];
    let alias = reactions.entries[jab.reaction.index].victims[0];
    let want = ms.aliases.as_ref().unwrap()[alias];
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    let mut reacted = false;
    for pad in parse_script("f*40,n*4,1,n*30").unwrap() {
        g.step([pad, Pad::default()]);
        let c = g.fight.fighters[1].current;
        reacted |= hp(&g, 1) < 130 && c.bank == want.bank && Some(c.index) == want.index;
    }
    assert_eq!(hp(&g, 0), 130);
    assert_eq!(hp(&g, 1), 124, "jab = 5 damage x 130% head zone");
    assert!(reacted, "victim should play reaction {:?}", want);
}

#[test]
fn jab_from_the_starting_distance_misses() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_71], "n*4,1,n*40", 0);
    assert_eq!(hp(&g, 1), 130);
}

#[test]
fn down_four_low_kick_hits_a_leg_zone() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_71], "f*40,n*4,d+4,n*60", 0);
    let dmg = 130 - hp(&g, 1);
    // d+4: base 15; leg zones scale 90-125 %
    assert!((13..=18).contains(&dmg), "d+4 did {dmg}");
}

#[test]
fn motion_input_f_n_f_1_2_starts_its_move() {
    let Some(a) = assets() else { return };
    let ms = moveset(&a, "moveset_00.json");
    let mut g = Game::load(&a, [MODEL_71, MODEL_79]).unwrap();
    let mut seen = false;
    for pad in parse_script("f*2,n*2,f+1+2,n*5").unwrap() {
        g.step([pad, Pad::default()]);
        let c = g.fight.fighters[0].current;
        seen |= c.bank == Bank::Own && c.index == 243;
    }
    assert!(seen, "f,n,f+1+2 should start move 243 ({})", ms.moves[243].anim);
}

#[test]
fn holding_down_crouches() {
    let Some(a) = assets() else { return };
    let ms = moveset(&a, "moveset_00.json");
    let g = run(&a, [MODEL_71, MODEL_79], "d*30", 0);
    let c = g.fight.fighters[0].current;
    let mv = if c.bank == Bank::Own { &ms.moves[c.index] } else { &moveset(&a, "common.json").moves[c.index] };
    // posture bit 0x01 = crouching base (kumite_converter's reference engine.md §7.1)
    assert!(mv.posture.base & 1 == 1, "holding d gave {} (posture base {})", mv.anim, mv.posture.base);
}

#[test]
fn repeated_hits_end_in_a_ko() {
    let Some(a) = assets() else { return };
    let mut script = String::from("f*40");
    for _ in 0..40 {
        // pushback moves the victim away after each hit: step back in before the next jab
        script.push_str(",f*40,n*4,1,n*30");
    }
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    for pad in parse_script(&script).unwrap() {
        g.step([pad, Pad::default()]);
        if matches!(g.fight.state, RoundState::Ko { .. }) {
            break;
        }
    }
    assert_eq!(g.fight.state, RoundState::Ko { winner: 0 }, "P2 health {}", hp(&g, 1));
}

#[test]
fn the_clock_runs_out_after_forty_seconds() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_79], "", 40 * 60);
    assert_eq!(g.fight.state, RoundState::TimeUp { winner: None });
}

#[test]
fn identical_inputs_give_identical_fights() {
    let Some(a) = assets() else { return };
    let script = "f*30,n*3,1,n*10,d+4,n*20,b*15,f+2,n*30";
    let snap = |g: &Game| g.fight.fighters.iter().map(|f| (f.root().to_array().map(f32::to_bits), f.health, f.current, f.frame)).collect::<Vec<_>>();
    let (x, y) = (run(&a, [MODEL_71, MODEL_79], script, 60), run(&a, [MODEL_71, MODEL_79], script, 60));
    assert_eq!(snap(&x), snap(&y));
}

#[test]
fn walking_into_the_opponent_does_not_pass_through() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_79], "f*300", 0);
    let (p1, p2) = (g.fight.fighters[0].position, g.fight.fighters[1].position);
    assert!(p1.x < p2.x, "P1 walked through P2: {p1} vs {p2}");
    assert!(p1.distance(p2) >= kumite_sim::PUSH_DISTANCE - 1.0, "fighters overlap: {}", p1.distance(p2));
    assert!(g.fight.fighters[0].root().x < g.fight.fighters[1].root().x, "drawn bodies crossed");
}

#[test]
fn walk_up_then_jab_connects() {
    let Some(a) = assets() else { return };
    // the live-play sequence: hold forward for 2 s, then tap 1 three times
    let g = run(&a, [MODEL_71, MODEL_71], "f*120,n*18,1,n*42,1,n*42,1,n*30", 0);
    assert!(hp(&g, 1) < 130, "no jab connected after walking up (P2 health {})", hp(&g, 1));
}

/// Project a camera sample with the game view (pinhole; Y row scaled by 7122/4096): screen pixels from
/// the centre of the 368x480 picture, and depth.
fn project(v: &kumite_sim::camera::View, p: &kumite_sim::camera::Sample) -> (f64, f64, f64) {
    let a = |u: i64| u as f64 * std::f64::consts::TAU / 4096.0;
    let (yw, pt) = (a(v.yaw), a(v.pitch));
    let (dx, dy, dz) = ((p.x - v.eye[0]) as f64, (p.y - v.eye[1]) as f64, (p.z - v.eye[2]) as f64);
    let hd = -yw.sin() * dx + yw.cos() * dz;
    let x = yw.cos() * dx + yw.sin() * dz;
    let z = pt.cos() * hd + pt.sin() * dy;
    let y = -pt.sin() * hd + pt.cos() * dy;
    let h = v.h as f64;
    (x * h / z, y * h / z * 7122.0 / 4096.0, z)
}

#[test]
fn the_fight_camera_keeps_both_fighters_on_screen() {
    let Some(a) = assets() else { return };
    for script in ["f*300", "b*300", "f*60,n*4,1,n*20,d+4,n*30,b*120,f*60", "u*3,n*60,d*40,f*100"] {
        let mut g = Game::load(&a, [MODEL_71, MODEL_79]).unwrap();
        for (f, pad) in parse_script(script).unwrap().into_iter().enumerate() {
            g.step([pad, Pad::default()]);
            for (i, s) in g.camera_samples().iter().enumerate() {
                let (x, y, z) = project(&g.camera.view, s);
                assert!(z > 1000.0, "{script} frame {f}: P{} behind or at the camera (depth {z})", i + 1);
                assert!(x.abs() < 184.0 && y.abs() < 240.0, "{script} frame {f}: P{} off screen at ({x:.0}, {y:.0})", i + 1);
            }
        }
    }
}

#[test]
fn the_camera_frames_the_start_position_like_the_game() {
    let Some(a) = assets() else { return };
    let g = run(&a, [MODEL_71, MODEL_71], "", 30);
    let v = g.camera.view;
    // fighters 2500 apart: the centre point sits at the framing distance 5517 straight ahead
    assert_eq!((v.pitch, v.yaw, v.h), (0, 0, 500));
    assert!((v.eye[2] + 5517).abs() < 400 && v.eye[0].abs() < 100, "eye {:?}", v.eye);
    let [p1, p2] = g.camera_samples();
    let (x1, x2) = (project(&v, &p1).0, project(&v, &p2).0);
    assert!(x1 < -50.0 && x2 > 50.0 && (x1 + x2).abs() < 30.0, "P1 at {x1:.0}, P2 at {x2:.0}");
}

#[test]
fn the_round_intro_flies_in_and_holds_the_round() {
    let Some(a) = assets() else { return };
    let mut g = Game::load(&a, [MODEL_71, MODEL_79]).unwrap().with_intro(0, true);
    let start = g.camera.view;
    assert!(start.eye[2] < -12000, "intro starts far behind: {:?}", start.eye);
    let mut frames = 1; // the first intro frame is shown on load
    while g.camera.in_intro() {
        g.step([parse_script("f+1").unwrap()[0], Pad::default()]);
        frames += 1;
        assert!(frames <= 120, "intro too long");
    }
    assert_eq!(frames, 120);
    assert_eq!(g.fight.clock, kumite_sim::ROUND_FRAMES, "the clock waits for the intro");
    assert!((g.fight.fighters[0].root().x - START_X).abs() < 50.0, "pads are ignored during the intro");
    let end = g.camera.view;
    assert!((end.eye[2] + 5517).abs() < 400, "ends at the fight framing: {:?}", end.eye);
    g.step([Pad::default(); 2]);
    assert_eq!(g.fight.clock, kumite_sim::ROUND_FRAMES - 1);
}

/// Run with scripts for both players.
fn run2(a: &Assets, p1: &str, p2: &str) -> Game {
    let mut g = load_vs_dummy(a, [MODEL_71, MODEL_79]);
    let (s1, s2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    for f in 0..s1.len().max(s2.len()) {
        g.step([s1.get(f).copied().unwrap_or_default(), s2.get(f).copied().unwrap_or_default()]);
    }
    g
}

/// Played animations of fighter `i` over a run.
fn anims_seen(a: &Assets, p1: &str, p2: &str, i: usize) -> Vec<String> {
    let mut g = load_vs_dummy(a, [MODEL_71, MODEL_79]);
    let (s1, s2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    let mut seen: Vec<String> = Vec::new();
    for f in 0..s1.len().max(s2.len()) {
        g.step([s1.get(f).copied().unwrap_or_default(), s2.get(f).copied().unwrap_or_default()]);
        let anim = g.fight.fighters[i].animation(&g.fight.data).0.to_string();
        if seen.last() != Some(&anim) {
            seen.push(anim);
        }
    }
    seen
}

#[test]
fn tapping_up_or_down_sidesteps_into_or_out_of_the_screen() {
    let Some(a) = assets() else { return };
    // P1: u tap -> sidestep alias 283 (cond 0x3E, start side left), towards the background (−z)
    let ms = moveset(&a, "moveset_00.json");
    let al = ms.aliases.as_ref().unwrap();
    let anim = |alias: usize| ms.moves[al[alias].index.unwrap()].anim.clone();
    assert!(anims_seen(&a, "n*5,u*2,n*40", "", 0).contains(&anim(283)), "u tap should play {}", anim(283));
    assert!(anims_seen(&a, "n*5,d*2,n*40", "", 0).contains(&anim(285)), "d tap should play {}", anim(285));
    let up = run2(&a, "n*5,u*2,n*60", "").fight.fighters[0].root();
    let down = run2(&a, "n*5,d*2,n*60", "").fight.fighters[0].root();
    // (its path follows the facing round the opponent, as on the PS1: toward it)
    assert!(up.z < -500.0 && (0.0..500.0).contains(&(up.x - START_X)), "u sidestep went to {up}");
    assert!(down.z > 500.0 && (0.0..500.0).contains(&(down.x - START_X)), "d sidestep went to {down}");
    // P2 (start side right) uses the mirrored entries and also steps into the background on u
    let p2 = run2(&a, "", "n*5,u*2,n*60").fight.fighters[1].root();
    assert!(p2.z < -500.0, "P2 u sidestep went to {p2}");
}

#[test]
fn holding_up_still_jumps_instead_of_sidestepping() {
    let Some(a) = assets() else { return };
    let seen = anims_seen(&a, "n*5,u*20,n*60", "", 0);
    assert!(!seen.iter().any(|s| s == "motion_006" || s == "motion_008"), "held u sidestepped: {seen:?}");
}

#[test]
fn after_a_sidestep_both_fighters_face_each_other_and_the_camera_turns() {
    let Some(a) = assets() else { return };
    let facing = |yaw: f32| glam::Vec3::new(yaw.sin(), 0.0, yaw.cos());
    // the sidestepper keeps facing the opponent; a fighter standing still does not re-face (neutral keeps its
    // facing, facing_re §0) until it acts: a short walk turns it
    let g = run2(&a, "n*5,u*2,n*60,u*2,n*240", "");
    let [f1, f2] = &g.fight.fighters;
    let axis = f2.root() - f1.root();
    assert!(facing(f1.yaw).dot(axis.normalize()) > 0.99, "P1 yaw {} vs axis {axis}", f1.yaw.to_degrees());
    assert!(facing(f2.yaw).dot(-axis.normalize()) < 0.95, "idle P2 turned: yaw {} vs axis {axis}", f2.yaw.to_degrees());
    let g = run2(&a, "n*5,u*2,n*60,u*2,n*240", "n*200,f*12,n*97");
    let [f1, f2] = &g.fight.fighters;
    let axis = f2.root() - f1.root();
    assert!(facing(f1.yaw).dot(axis.normalize()) > 0.99, "P1 yaw {} vs axis {axis}", f1.yaw.to_degrees());
    assert!(facing(f2.yaw).dot(-axis.normalize()) > 0.99, "P2 yaw {} vs axis {axis}", f2.yaw.to_degrees());
    // camera yaw turns with the P1->P2 axis (game space: z flipped), 4096 units per turn; it lags the swaying stances
    // by up to 11° on the PS1 too, whose yaw it is step for step (kumite_sim's the_yaw_follows_a_sidestep_as_on_the_ps1)
    let [s1, s2] = g.camera_samples();
    let want = ((s2.z - s1.z) as f64).atan2((s2.x - s1.x) as f64).to_degrees();
    let got = g.camera.view.yaw as f64 * 360.0 / 4096.0;
    assert!(want.abs() > 20.0, "the sidesteps should turn the axis ({want:.1}°)");
    assert!(got * want > 0.0 && got.abs() > 20.0, "camera yaw {got:.1}° vs fighters' axis {want:.1}°");
    // and both are still on screen
    for s in [s1, s2] {
        let (x, _, z) = project(&g.camera.view, &s);
        assert!(z > 1000.0 && x.abs() < 184.0, "off screen at {x:.0}");
    }
}

#[test]
fn forward_still_walks_towards_the_opponent_after_the_camera_turned() {
    let Some(a) = assets() else { return };
    let before = run2(&a, "n*5,u*2,n*60,u*2,n*240", "");
    let after = run2(&a, "n*5,u*2,n*60,u*2,n*240,f*60", "");
    let d = |g: &Game| g.fight.fighters[0].root().distance(g.fight.fighters[1].root());
    assert!(d(&after) < d(&before) - 200.0, "walking forward: {:.0} -> {:.0}", d(&before), d(&after));
}

#[test]
fn a_jab_connects_on_a_turned_axis() {
    let Some(a) = assets() else { return };
    // (f*60: held longer, Paul's run shoves the dummy away, 0x80046D34)
    let g = run2(&a, "n*5,u*2,n*60,u*2,n*240,f*60,n*18,1,n*42,1,n*42,1,n*30", "");
    let p = g.fight.fighters[1].position - g.fight.fighters[0].position;
    assert!(p.z.abs() > 500.0, "the axis should be turned: {p}");
    assert!(hp(&g, 1) < 130, "no jab connected (P2 health {})", hp(&g, 1));
}

#[test]
fn recorded_scripts_read_back_to_the_same_pads() {
    let script = "n*5,f*30,d/f+1,u/b*3,1+2+3+4,b+4,d*2,n";
    let pads = parse_script(script).unwrap();
    assert_eq!(kumite_game::format_script(&pads), script);
    assert_eq!(parse_script(&kumite_game::format_script(&pads)).unwrap(), pads);
}

#[test]
fn reset_round_restores_the_start() {
    let Some(a) = assets() else { return };
    let mut g = run(&a, [MODEL_71, MODEL_71], "f*40,n*4,1,n*30,d*20", 0);
    assert!(hp(&g, 1) < 130);
    g.reset_round();
    let fresh = Game::load(&a, [MODEL_71, MODEL_71]).unwrap();
    for i in 0..2 {
        assert_eq!(g.fight.fighters[i].position, fresh.fight.fighters[i].position);
        assert_eq!(g.fight.fighters[i].current, fresh.fight.fighters[i].current);
        assert_eq!(hp(&g, i), 130);
    }
    assert_eq!((g.fight.clock, g.fight.frame), (kumite_sim::ROUND_FRAMES, 0));
    assert_eq!(g.camera.view, fresh.camera.view);
}

#[test]
fn any_move_can_be_played_on_demand() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    for _ in 0..40 {
        g.step([parse_script("f").unwrap()[0], Pad::default()]);
    }
    // force the d+4 low kick (move 139) without its input; it hits like the real thing
    g.fight.fighters[0].play(kumite_sim::Current { bank: Bank::Own, index: 139 });
    let mut hits = Vec::new();
    for _ in 0..60 {
        g.step([Pad::default(); 2]);
        hits.extend(g.fight.hits.iter().cloned());
    }
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].attacker, hits[0].anim.as_str()), (0, moveset(&a, "moveset_00.json").moves[139].anim.as_str()));
    assert_eq!(hits[0].health, hp(&g, 1));
}

/// Run both scripts with P2 a human player (neutral guard on) or a CPU-style dummy; collect every hit event.
fn fight(a: &Assets, p1: &str, p2: &str, p2_human: bool) -> (Game, Vec<kumite_sim::HitEvent>) {
    let mut g = Game::load(a, [MODEL_71, MODEL_71]).expect("load fight");
    g.fight.fighters[1].guard_input = p2_human;
    let (s1, s2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    let mut hits = Vec::new();
    for f in 0..s1.len().max(s2.len()) {
        g.step([s1.get(f).copied().unwrap_or_default(), s2.get(f).copied().unwrap_or_default()]);
        hits.extend(g.fight.hits.iter().cloned());
    }
    (g, hits)
}

const JAB: &str = "f*40,n*4,1,n*40";
const LOW: &str = "f*40,n*4,d+4,n*60";
const MID: &str = "f*40,n*4,d/f+1,n*50";
// P2 starts on the right: "f" (right on the pad) is back for it, "d/f" is down-back
const P2_BACK: &str = "n*44,f*40";
const P2_CROUCH: &str = "d*120";

#[test]
fn standing_still_blocks_a_high_for_a_human_player() {
    let Some(a) = assets() else { return };
    let (g, hits) = fight(&a, JAB, "", true);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(hits[0].blocked && hits[0].damage == 0, "{hits:?}");
    assert_eq!(hp(&g, 1), 130);
    // the blocker played the jab's block reaction (slot 10, standing guard)
    let ms = moveset(&a, "moveset_00.json");
    let reactions: kumite_sim::data::Reactions = kumite_sim::data::load(&a.root.join("gamedata/reactions.json")).unwrap();
    let want = ms.aliases.as_ref().unwrap()[reactions.entries[ms.moves[104].reaction.index].victims[10]];
    let mut g2 = Game::load(&a, [MODEL_71, MODEL_71]).unwrap();
    let mut seen = false;
    for pad in parse_script("f*40,n*4,1,n*12").unwrap() {
        g2.step([pad, Pad::default()]);
        let c = g2.fight.fighters[1].current;
        seen |= c.bank == want.bank && Some(c.index) == want.index;
    }
    assert!(seen, "P2 should play the guard reaction {want:?}");
}

#[test]
fn a_cpu_dummy_only_blocks_while_holding_back() {
    let Some(a) = assets() else { return };
    let (_, idle) = fight(&a, JAB, "", false);
    assert!(idle.len() == 1 && !idle[0].blocked, "idle dummy should be hit: {idle:?}");
    let (g, back) = fight(&a, JAB, P2_BACK, false);
    assert!(back.len() == 1 && back[0].blocked, "holding back should block: {back:?}");
    assert_eq!(hp(&g, 1), 130);
}

#[test]
fn lows_are_blocked_crouching_and_hit_standing() {
    let Some(a) = assets() else { return };
    let (_, standing) = fight(&a, LOW, "", true);
    assert!(standing.len() == 1 && !standing[0].blocked && standing[0].damage >= 13, "{standing:?}");
    let (g, crouching) = fight(&a, LOW, P2_CROUCH, true);
    assert!(crouching.len() == 1 && crouching[0].blocked, "{crouching:?}");
    assert_eq!(hp(&g, 1), 130);
}

#[test]
fn mids_are_blocked_standing_and_hit_crouching() {
    let Some(a) = assets() else { return };
    let (_, standing) = fight(&a, MID, "", true);
    assert!(standing.len() == 1 && standing[0].blocked, "{standing:?}");
    let (g, crouching) = fight(&a, MID, P2_CROUCH, true);
    assert!(crouching.len() == 1 && !crouching[0].blocked, "{crouching:?}");
    assert!(hp(&g, 1) < 130);
}

#[test]
fn highs_whiff_over_a_crouching_opponent() {
    let Some(a) = assets() else { return };
    for human in [true, false] {
        let (g, hits) = fight(&a, JAB, P2_CROUCH, human);
        assert!(hits.is_empty(), "jab should whiff over a crouch: {hits:?}");
        assert_eq!(hp(&g, 1), 130);
    }
}

#[test]
fn a_block_pushes_the_defender_back() {
    let Some(a) = assets() else { return };
    // positions just before the jab connects, then after the guard reaction
    let (before, _) = fight(&a, "f*40,n*4,1,n*5", "", true);
    let (after, hits) = fight(&a, "f*40,n*4,1,n*25", "", true);
    assert!(hits[0].blocked);
    let gap = |g: &Game| g.fight.fighters[0].position.distance(g.fight.fighters[1].position);
    // block curve 90 = 550 units; the guard animation adds its own root motion
    assert!(gap(&after) - gap(&before) > 400.0, "pushback {:.0} -> {:.0}", gap(&before), gap(&after));
}

// ---------------------------------------------------------------- matches and the CPU

use kumite_game::bout::{Announcement, Bout, Phase};

fn bout(a: &Assets, models: [usize; 2], cpu: [Option<(usize, usize)>; 2], intros: bool) -> Bout {
    let mut b = Bout::new(Game::load(a, models).unwrap(), kumite_game::ai_data(a).unwrap(), 2, intros);
    b.set_cpu(0, cpu[0]);
    b.set_cpu(1, cpu[1]);
    b
}

/// Run until the match is over (or a frame limit); returns every announcement with its frame.
fn play_out(b: &mut Bout, limit: u32) -> Vec<(u32, Announcement)> {
    let mut events = Vec::new();
    for f in 0..limit {
        b.step([Pad::default(); 2]);
        events.extend(b.events.iter().map(|e| (f, *e)));
        if b.finished() {
            break;
        }
    }
    events
}

/// Round 1's intros with no button held (0x8002D31C): libc rand() & 1, odd alias 0. The PS1 seeds rand() at boot
/// (0x800B07E4: 0x800B0000 on an emulator) and draws none through the menus, so the first fight's P1 and P2 both
/// take alias 0, as in all five PS1 recordings (PCSX-Redux, rand() traced at 0x8007A318).
#[test]
fn the_first_fights_intros_are_the_ps1s() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [None, Some((0, 0))], true);
    b.step([Pad::default(); 2]);
    assert_eq!(b.game.fight.fighters.each_ref().map(|f| f.alias), [0, 0]);
}

#[test]
fn a_round_starts_with_the_fly_in_and_the_call_and_holds_the_fighters() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [None, None], true);
    assert_eq!(b.phase, Phase::Call, "the fly-in plays inside the round call");
    assert!(b.game.camera.in_intro());
    let mut events = vec![];
    let walk = parse_script("f").unwrap()[0];
    let mut fight_at = None;
    for f in 0..400 {
        b.step([walk, walk]);
        events.extend(b.events.clone());
        if b.phase == Phase::Fight && fight_at.is_none() {
            fight_at = Some(f);
            // nobody moved and the clock did not run before "Fight"
            assert!((b.game.fight.fighters[0].root().x - START_X).abs() < 60.0, "P1 at {} ({:?})", b.game.fight.fighters[0].root(), b.game.fight.fighters[0].animation(&b.game.fight.data));
            assert_eq!(b.game.fight.clock, kumite_sim::ROUND_FRAMES);
        }
    }
    assert!(events.contains(&Announcement::Fight), "{events:?}");
    let f = fight_at.expect("the fight should start");
    assert_eq!(f, kumite_game::bout::CALL_FIRST[2] as usize - 1, "the first round's call is 150 frames");
    assert!(!b.game.camera.in_intro(), "the 120-frame fly-in is over by then");
    assert!(b.game.fight.fighters[0].root().x > START_X + 300.0, "P1 should walk once the fight is on");
}

#[test]
fn a_cpu_match_is_decided_by_knockouts() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], false);
    let events = play_out(&mut b, 60 * 60 * 5);
    assert!(b.finished(), "match did not finish: {:?} wins {:?}", b.phase, b.wins);
    assert!(b.wins.iter().any(|&w| w >= 2));
    assert!(events.iter().any(|e| matches!(e.1, Announcement::Ko | Announcement::Great | Announcement::Perfect)), "{events:?}");
    assert!(events.iter().any(|e| matches!(e.1, Announcement::Wins(_))), "{events:?}");
}

#[test]
fn the_cpu_attacks_blocks_and_strings() {
    let Some(a) = assets() else { return };
    // Character 0 vs character 1, both ways round (one bout can end quickly): counts per character
    let (mut hits, mut blocks, mut strings, mut followups) = ([0; 2], [0; 2], [0; 2], 0);
    for order in [[0, 1], [1, 0]] {
        let models = [[MODEL_71, MODEL_79][order[0]], [MODEL_71, MODEL_79][order[1]]];
        let mut b = bout(&a, models, [Some((2, 9)), Some((2, 9))], false);
        let mut last_hit = [0u64; 2];
        for _ in 0..60 * 60 * 2 {
            b.step([Pad::default(); 2]);
            for h in &b.game.fight.hits {
                let (who, victim) = (order[h.attacker], order[1 - h.attacker]);
                if h.blocked {
                    blocks[victim] += 1;
                } else {
                    hits[who] += 1;
                    // two hits by the same player within 40 frames: a string / combo
                    // (the frame count starts again each round: wrapping, as a release build counts)
                    if b.game.fight.frame.wrapping_sub(last_hit[h.attacker]) < 40 {
                        strings[who] += 1;
                    }
                    last_hit[h.attacker] = b.game.fight.frame;
                }
            }
            if b.finished() {
                break;
            }
        }
        followups += b.cpu.iter().flatten().map(|ai| ai.followups).sum::<u32>();
    }
    eprintln!("hits {hits:?} blocks {blocks:?} strings {strings:?} follow-ups {followups}");
    assert!(hits.iter().all(|&h| h >= 5), "both CPUs should land hits: {hits:?}");
    assert!(blocks.iter().sum::<u32>() >= 3, "the CPUs should block: {blocks:?}");
    // (reaction picks and chain-throw parts: the game's follow-up strings are dead code)
    assert!(followups >= 3, "the CPUs should interrupt and counter: {followups}");
}

#[test]
fn the_cpu_beats_an_idle_player_and_poses() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [None, Some((2, 9))], false);
    let ms = moveset(&a, "moveset_01.json");
    let poses: Vec<_> = kumite_game::bout::WIN_POSES.iter().map(|&p| ms.aliases.as_ref().unwrap()[p]).collect();
    let (mut posed, mut down_after_ko, mut knockouts) = (false, true, 0);
    for _ in 0..60 * 60 * 4 {
        b.step([Pad::default(); 2]);
        let [p1, p2] = &b.game.fight.fighters;
        posed |= poses.iter().any(|r| r.bank == p2.current.bank && r.index == Some(p2.current.index));
        // the KO'd player is knocked down and stays down until the round result ends
        if let Phase::RoundOver { winner: Some(1) } = b.phase {
            if b.phase_frame == 89 && p1.health <= 0 {
                knockouts += 1;
                down_after_ko &= p1.posture(&b.game.fight.data) & kumite_sim::posture::LYING != 0;
            }
        }
        if b.finished() {
            break;
        }
    }
    assert_eq!(b.phase, Phase::MatchOver { winner: Some(1) }, "wins {:?}", b.wins);
    assert!(posed, "the winner should play a win pose");
    // an idle human still blocks highs and mids standing, so rounds can also go to time
    assert!(down_after_ko, "a KO'd player should lie on the floor at the end of the round ({knockouts} KOs)");
}

/// #347: every fighter's every win pose (□ △ × ○ held) plays on its own motion to its last frame, never into its stance,
/// and the result ends there, as the PS1's 0x8003D30C (+0x58 >= the motion's length - 1; PCSX-Redux, Heihachi's
/// motion_137 and motion_136); the Tekken 2 fighters too. The loser never holds it, even with a round won before
/// (+0x48 is the win pose's variant, 0 for the loser; the remake's round_flow `_win_wait`, PCSX-Redux): rounds 0-1, 1-1
/// and 1-2, the last two on time, so the winner of rounds 2 and 3 poses beside a standing loser with a round. Shown
/// as it is: no ease into it or toward the stance in its last 16 frames (round state 6, 0x8003D290; #347's slip).
#[test]
fn every_win_pose_holds_to_its_last_frame_and_ends_the_result() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let mut files = std::collections::BTreeSet::new();
    for m in index.models.iter().filter(|m| files.insert(m.moveset_file.clone())) {
        for pick in 0..4 {
            let other = if m.model_record == MODEL_71 { MODEL_79 } else { MODEL_71 };
            let mut b = Bout::new(Game::load(&a, [other, m.model_record]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false);
            let pad = Pad { buttons: 1 << pick, ..Pad::default() };
            let (mut pose, mut posed, mut left) = (None, 0, 0);
            for _ in 0..60 * 60 * 6 {
                if b.finished() {
                    break;
                }
                if b.phase == Phase::Fight {
                    // fighter 1 (the one under test) takes round 1 by a K.O., then loses round 2 and wins round 3 on
                    // time (the loser stands, on its stance's loop)
                    let fs = &mut b.game.fight.fighters;
                    match b.wins {
                        [0, 0] => fs[0].health = 0,
                        [0, 1] => fs[1].health = 1,
                        _ => fs[0].health = 1,
                    }
                }
                let before = b.phase;
                b.step([pad; 2]);
                let Phase::Result { winner: Some(w) } = before else { continue };
                let f = &b.game.fight.fighters[w];
                let what = format!("model {} pick {pick} wins {:?}: {:?} at {:?}", m.model_record, b.wins, f.animation(&b.game.fight.data), b.phase);
                // (no ease: round state 6 holds the skip count, PCSX-Redux: +0x181C 0 through Law's pose)
                assert!(f.eased().is_none(), "{what}: eased toward its stance");
                if let Phase::Result { .. } = b.phase {
                    assert_eq!(*pose.get_or_insert(f.current), f.current, "{what}: left the pose");
                    left = f.current_move(&b.game.fight.data).frames - f.frame - 1;
                } else {
                    // (a next round has placed the fighters on this step already: the pose's frame one step before)
                    assert_eq!(left, 1, "{what}: the result ends on the pose's last frame");
                    pose = None;
                    posed += 1;
                }
            }
            assert!(b.finished(), "model {}: no result", m.model_record);
            assert_eq!(posed, 3, "model {}: a pose per round", m.model_record);
        }
    }
}

/// #347: START during every fighter's every win pose ends the result on that step (round state 6 -> 9 at once,
/// 0x8003D3C8; the remake's round_flow `_win_wait`), on the pose's own frame, and keys the voices off; nothing runs on.
#[test]
fn start_ends_every_win_pose_at_once() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let mut files = std::collections::BTreeSet::new();
    let start = Pad { start: true, ..Pad::default() };
    for m in index.models.iter().filter(|m| files.insert(m.moveset_file.clone())) {
        for pick in 0..4 {
            let other = if m.model_record == MODEL_71 { MODEL_79 } else { MODEL_71 };
            let mut b = Bout::new(Game::load(&a, [m.model_record, other]).unwrap(), kumite_game::ai_data(&a).unwrap(), 1, false);
            let pad = Pad { buttons: 1 << pick, ..Pad::default() };
            for _ in 0..60 * 60 {
                if b.phase == Phase::Fight {
                    b.game.fight.fighters[1].health = 0;
                }
                if matches!(b.phase, Phase::Result { .. }) && b.phase_frame == 20 {
                    let pose = b.game.fight.fighters[0].current;
                    b.step([start, pad]);
                    let f = &b.game.fight.fighters[0];
                    let what = format!("model {} pick {pick}: {:?}", m.model_record, f.animation(&b.game.fight.data));
                    assert!(b.finished(), "{what}: START did not end the result");
                    assert!(b.start_ended, "{what}: the voices go on");
                    assert_eq!(f.current, pose, "{what}: left the pose");
                    assert!(f.frame + 1 < f.current_move(&b.game.fight.data).frames, "{what}: the pose ran on");
                    break;
                }
                b.step([pad, Pad::default()]);
            }
            assert!(b.finished(), "model {}: no result", m.model_record);
        }
    }
}

/// #307: Xiaoyu's school uniform (costume slot 0x26, model 223) never plays her handstand (0xD67) but 0xD68 + the frame
/// counter % 3 (0x8002D524); her other costumes do.
#[test]
fn xiaoyus_uniform_never_does_the_handstand() {
    let Some(a) = assets() else { return };
    let ms = moveset(&a, "moveset_07.json");
    let poses: Vec<_> = kumite_game::bout::WIN_POSES.iter().map(|&p| ms.aliases.as_ref().unwrap()[p]).collect();
    let square = Pad { buttons: 1, ..Pad::default() };
    let mut seen = std::collections::BTreeSet::new();
    for (model, lead) in [(223, 0), (223, 1), (223, 2), (127, 0)] {
        let mut b = Bout::new(Game::load(&a, [model, MODEL_71]).unwrap(), kumite_game::ai_data(&a).unwrap(), 1, false);
        // (the frame counter moved on: each run another pick)
        b.frames += lead;
        for _ in 0..60 * 60 {
            if b.phase == Phase::Fight {
                b.game.fight.fighters[1].health = 0;
            }
            b.step([square, Pad::default()]);
            if let Phase::Result { winner: Some(0) } = b.phase {
                break;
            }
        }
        let f = &b.game.fight.fighters[0];
        let k = poses.iter().position(|r| r.bank == f.current.bank && r.index == Some(f.current.index));
        assert_eq!(k == Some(0), model == 127, "model {model}: pose {k:?}");
        seen.insert(k);
    }
    assert_eq!(seen.len(), 4, "the uniform's three other poses and the handstand: {seen:?}");
}

/// A CPU that knocks out the human for the match: the loser shot, but in Team Battle and Survival (ctx+0xA) the
/// CPU's win pose (PS1, t3sim45: GON WINS! after Yoshimitsu's K.O. in Team Battle).
#[test]
fn a_cpu_winner_poses_in_team_battle_and_survival() {
    let Some(a) = assets() else { return };
    for cpu_poses in [false, true] {
        let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_79]).unwrap(), kumite_game::ai_data(&a).unwrap(), 1, false);
        b.set_cpu(1, Some((2, 9)));
        b.cpu_poses = cpu_poses;
        let mut shown = None;
        for _ in 0..60 * 60 {
            if b.phase == Phase::Fight {
                b.game.fight.fighters[0].health = 0;
            }
            b.step([Pad::default(); 2]);
            if let Phase::Result { winner: Some(1) } = b.phase {
                shown = Some(b.game.visible);
                break;
            }
        }
        assert_eq!(shown, Some(if cpu_poses { [false, true] } else { [true, false] }), "cpu_poses {cpu_poses}");
    }
}

/// The match's call comes as its result shows (PS1, t3sim46: Survival's YOU WIN with the pose's first frame, not after
/// it); in VS between two humans the winner calls its own name (0xC640 of its bank: Xiaoyu's after her time-up win).
#[test]
fn the_match_call_comes_as_the_result_shows() {
    use kumite_game::bout::Announcement;
    let Some(a) = assets() else { return };
    let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_79]).unwrap(), kumite_game::ai_data(&a).unwrap(), 1, false);
    let mut called = None;
    for _ in 0..60 * 60 {
        if b.phase == Phase::Fight {
            b.game.fight.fighters[1].health = 0;
        }
        b.step([Pad::default(); 2]);
        if b.events.contains(&Announcement::Wins(0)) {
            called = Some(b.phase);
            break;
        }
    }
    assert_eq!(called, Some(Phase::Result { winner: Some(0) }));
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let file = s.winner_voice("m127", 7).map(|v| v.file);
    assert_eq!(file.as_deref(), s.file(0xC640, "m127"));
    assert!(file.is_some());
}

/// WINS follows the winner's own call once its name has ended (PS1 t3sim46 / t3sim47: 0x86DA 73 steps after
/// Xiaoyu's 0xC640, 72 after Jin's, 48 after Gon's).
#[test]
fn wins_follows_the_winners_name_as_on_the_ps1() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    for (bank, steps) in [("m127", 73), ("m143", 72), ("m239", 48)] {
        let (after, wins) = s.winner_voice(bank, 0).and_then(|n| s.wins_after(&n)).unwrap();
        assert_eq!(after, steps, "{bank}");
        assert_eq!(Some(wins.file.as_path()), s.file(0x86DA, ""));
    }
}

/// The round's winner is called after every round, not only the match's (PS1, t3sim47: VS 2P XIAOYU WINS!, JIN WINS!
/// at 1-1, XIAOYU WINS!, each in its own voice; ARCADE's YOU WIN after round 1; 0x8003D7EC); START's skip mutes it.
#[test]
fn the_round_winner_is_called_after_every_round() {
    use kumite_game::bout::Announcement;
    let Some(a) = assets() else { return };
    for (cpu, skip) in [(None, false), (Some((1, 6)), false), (None, true)] {
        let mut b = bout(&a, [MODEL_71, MODEL_79], [None, cpu], false);
        let mut calls = Vec::new();
        for _ in 0..60 * 120 {
            if b.phase == Phase::Fight {
                // P2 loses round 1, P1 round 2
                b.game.fight.fighters[if b.wins == [0, 0] { 1 } else { 0 }].health = 0;
            }
            if skip && matches!(b.phase, Phase::Replay { .. }) {
                b.skip();
            }
            b.step([Pad::default(); 2]);
            calls.extend(b.events.iter().filter(|e| matches!(e, Announcement::Wins(_) | Announcement::Draw)).map(|&e| (b.wins, e)));
            if b.wins == [1, 1] && b.phase == Phase::Fight {
                break;
            }
        }
        let want = if skip { vec![] } else { vec![([1, 0], Announcement::Wins(0)), ([1, 1], Announcement::Wins(1))] };
        assert_eq!(calls, want, "cpu {cpu:?} skip {skip}");
    }
}

#[test]
fn cpu_matches_are_deterministic() {
    let Some(a) = assets() else { return };
    let run = || {
        let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((1, 6)), Some((1, 6))], false);
        for _ in 0..3000 {
            b.step([Pad::default(); 2]);
        }
        (b.wins, b.game.fight.fighters.iter().map(|f| (f.health, f.current, f.position.to_array().map(f32::to_bits))).collect::<Vec<_>>())
    };
    assert_eq!(run(), run());
}

// ---------------------------------------------------------------- sound

#[test]
fn every_sound_code_in_the_table_has_a_sample() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    let mut missing = Vec::new();
    for (i, c) in table["sfx_table"]["codes"].as_array().unwrap().iter().enumerate() {
        let code = c.as_u64().unwrap() as u16;
        if code != 0 && code >> 14 != 3 && s.file(code, "m071").is_none() {
            missing.push(format!("{i:#x}:{code:#06x}"));
        }
    }
    // every system / announcer code resolves (character-bank codes depend on the character)
    assert!(missing.is_empty(), "codes without a sample: {missing:?}");
    // (music by character name: characters 0 and 20, roster.json's)
    let roster: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/roster.json")).unwrap();
    let name = |id: usize| roster["characters"][id]["name"].as_str().unwrap().to_string();
    assert!(s.music_for(&name(0)).is_some_and(|p| p.file.exists()) && s.music_for(&name(20)).is_some());
}

fn sounds_of(a: &Assets, p1: &str, p2_human: bool) -> Vec<String> {
    let s = kumite_game::sound::SoundData::load(a).unwrap();
    let mut b = Bout::new(Game::load(a, [MODEL_71, MODEL_71]).unwrap(), kumite_game::ai_data(a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = p2_human;
    let mut last = kumite_game::sound::SoundState::default();
    let mut out = Vec::new();
    for pad in parse_script(p1).unwrap() {
        b.step([pad, Pad::default()]);
        // (a voice keyed off has no file)
        for snd in s.step(&b, &mut last, ["m071", "m071"], [0, 0]).into_iter().filter(|s| !s.file.as_os_str().is_empty()) {
            assert!(snd.file.exists(), "{}", snd.file.display());
            out.push(snd.file.file_name().unwrap().to_string_lossy().to_string() + "@" + &snd.file.parent().unwrap().file_name().unwrap().to_string_lossy());
        }
    }
    out
}

#[test]
fn hits_and_blocks_make_their_sounds() {
    let Some(a) = assets() else { return };
    // jab: impact index 0x41 -> 0x61A2 (system bank, program 2, tone 2 -> key 62)
    let hit = sounds_of(&a, "f*40,n*4,1,n*30", false);
    assert!(hit.iter().any(|s| s.ends_with("@sys")), "jab hit: {hit:?}");
    // blocked jab: arm block index 0x4D -> 0x60C3 -> system key 63
    let block = sounds_of(&a, "f*40,n*4,1,n*30", true);
    assert!(block.contains(&"04.wav@sys".to_string()), "blocked jab: {block:?}");
    assert_ne!(hit, block);
}

#[test]
fn character_voices_come_from_the_characters_own_bank() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    // each model's voice row is its actor +0x1A (0x8004F2C0: the descriptor's byte 8, `player_1A`), not the
    // Character id: every voice code of that row resolves in the model's own bank (character 14, character 20, character 17, character 18 too)
    let roster: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/roster.json")).unwrap();
    let rows = table["voice_rows"]["rows"].as_array().unwrap();
    let mut resolved = 0;
    for e in roster["selections"]["entries"].as_array().unwrap() {
        let (Some(ch), Some(model), Some(row)) = (e["character"].as_u64(), e["model_record"].as_u64(), e["descriptor"]["player_1A"].as_u64()) else { continue };
        if ch >= 22 {
            continue;
        }
        let bank = format!("m{model:03}");
        for c in rows[row as usize]["codes"].as_array().unwrap() {
            let code = c.as_u64().unwrap() as u16;
            let f = s.file(code, &bank).unwrap_or_else(|| panic!("character {ch} (row {row}): voice {code:#06x} has no sample in {bank}"));
            assert!(f.starts_with(a.root.join("audio/sfx").join(&bank)));
            resolved += 1;
        }
    }
    assert!(resolved > 400, "{resolved}");
}

/// Every attack swings, hit or not: the system whoosh (sound-list entry 0x4A, sys/11) the frame before its first
/// active frame (0x800418F8).
#[test]
fn attacks_swing_before_they_strike() {
    let Some(a) = assets() else { return };
    let whiff = sounds_of(&a, "1,n*30", false);
    assert!(whiff.contains(&"11.wav@sys".to_string()), "a jab at the air: {whiff:?}");
    let hit = sounds_of(&a, "f*40,n*4,1,n*30", false);
    let swing = hit.iter().position(|s| s == "11.wav@sys").expect("the swing");
    assert!(hit.len() > swing + 1, "the impact after the swing: {hit:?}");
}

#[test]
fn the_announcer_calls_rounds_on_the_games_frames_with_the_traced_clips() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let clip = |e: Announcement| s.announce(e, [true, false]).map(|x| x.file.file_name().unwrap().to_string_lossy().to_string());
    assert_eq!(clip(Announcement::Round(1)).as_deref(), Some("14.wav"));
    assert_eq!(clip(Announcement::RoundNumber(1)).as_deref(), Some("15.wav"));
    assert_eq!(clip(Announcement::RoundNumber(2)).as_deref(), Some("16.wav"));
    assert_eq!(clip(Announcement::FinalRound).as_deref(), Some("13.wav"));
    assert_eq!(clip(Announcement::Fight).as_deref(), Some("02.wav"));
    assert_eq!(clip(Announcement::Ko).as_deref(), Some("10.wav"));
    assert_eq!(clip(Announcement::Wins(0)).as_deref(), Some("11.wav"), "a human won: YOU WIN");
    assert_eq!(clip(Announcement::Wins(1)).as_deref(), Some("12.wav"), "the CPU won: YOU LOSE");
    for e in [Announcement::TimeUp, Announcement::Perfect, Announcement::DoubleKo, Announcement::Great, Announcement::Draw] {
        assert!(clip(e).is_some(), "{e:?}");
    }
    for c in [kumite_game::sound::Call::ContinueStart, kumite_game::sound::Call::Count(8), kumite_game::sound::Call::Count(1), kumite_game::sound::Call::ContinueZero] {
        assert!(s.call(c).is_some_and(|x| x.file.exists()), "{c:?}");
    }
    // the calls' frames in the round-call phase
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], true);
    let mut calls: Vec<(u32, u32, Announcement)> = Vec::new();
    for _ in 0..60 * 60 * 6 {
        b.step([Pad::default(); 2]);
        for e in &b.events {
            calls.push((b.round, b.phase_frame, *e));
        }
        if b.finished() {
            break;
        }
    }
    let at = |round: u32, e: Announcement| calls.iter().find(|c| c.0 == round && c.2 == e).map(|c| c.1);
    assert_eq!(at(1, Announcement::Round(1)), Some(61));
    assert_eq!(at(1, Announcement::RoundNumber(1)), Some(100));
    assert!(calls.iter().any(|c| c.0 == 1 && c.2 == Announcement::Fight), "{calls:?}");
    assert_eq!(at(2, Announcement::Round(2)), Some(1));
    assert_eq!(at(2, Announcement::RoundNumber(2)), Some(40));
    if b.round >= 3 {
        assert_eq!(at(3, Announcement::FinalRound), Some(1), "round 3 of a best-of-3 is the final round");
        assert!(at(3, Announcement::RoundNumber(3)).is_none(), "no number after FINAL ROUND");
    }
}

// ---------------------------------------------------------------- throws, counters, directions, juggles

fn common_index(a: &Assets, anim: &str) -> usize {
    moveset(a, "common.json").moves.iter().position(|m| m.anim == anim).unwrap_or_else(|| panic!("{anim}"))
}

#[test]
fn a_hit_on_an_airborne_fighter_juggles_it() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    for pad in parse_script("f*40").unwrap() {
        g.step([pad, Pad::default()]);
    }
    // P2 is launched (the d+4 launch reaction, airborne posture) right in front of P1, who jabs
    let launch = kumite_sim::Current { bank: Bank::Common, index: common_index(&a, "common_162") };
    g.fight.fighters[1].play(launch);
    let mut events = Vec::new();
    let (mut max_y, mut juggled) = (0.0f32, 0);
    for pad in parse_script("n*2,1,n*60").unwrap() {
        g.step([pad, Pad::default()]);
        events.extend(g.fight.hits.iter().cloned());
        let f = &g.fight.fighters[1];
        max_y = max_y.max(f.position.y + f.anim_root_y);
        juggled = juggled.max(f.juggle);
    }
    assert_eq!(events.len(), 1, "{events:?}");
    // first air hit: 80 % of the jab's 5 x zone %
    assert!(events[0].damage <= 5, "juggle damage is scaled: {events:?}");
    assert_eq!(juggled, 1, "the juggle counter counts the air hit");
    assert!(max_y > 400.0, "popped up to at least the target height (440): {max_y}");
    let f = &g.fight.fighters[1];
    assert!(f.air.is_none() && f.position.y == 0.0, "landed again");
}

/// Steps both scripts; returns the game and all hit events.
fn duel(a: &Assets, models: [usize; 2], p1: &str, p2: &str, p2_human: bool, mut each: impl FnMut(usize, &mut Game)) -> (Game, Vec<kumite_sim::HitEvent>) {
    let mut g = Game::load(a, models).unwrap();
    g.fight.fighters[1].guard_input = p2_human;
    let (s1, s2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    let mut hits = Vec::new();
    for f in 0..s1.len().max(s2.len()) {
        each(f, &mut g);
        g.step([s1.get(f).copied().unwrap_or_default(), s2.get(f).copied().unwrap_or_default()]);
        hits.extend(g.fight.hits.iter().cloned());
    }
    (g, hits)
}

#[test]
fn hitting_an_attack_in_its_start_up_is_a_counter_hit() {
    let Some(a) = assets() else { return };
    // P2 starts d+4 (first active frame 14) just after P1's jab (active 8): the jab lands in its start-up
    let (g, hits) = duel(&a, [MODEL_71, MODEL_71], "f*40,n*4,1,n*40", "n*44,d+4,n*42", false, |_, _| {});
    let jab = hits.iter().find(|h| h.attacker == 0).expect("the jab lands");
    assert!(jab.counter, "{hits:?}");
    let zoned = jab.base_damage * g.fight.data.zone_percent.get(jab.zone).copied().unwrap_or(100) / 100;
    assert!(jab.damage > zoned, "counter hits do 12/10 + a bonus: {hits:?}");
    // the same jab on an idle dummy is a normal hit
    let (_, normal) = duel(&a, [MODEL_71, MODEL_71], "f*40,n*4,1,n*40", "", false, |_, _| {});
    assert!(!normal[0].counter, "{normal:?}");
}

#[test]
fn a_hit_from_behind_plays_the_back_reaction_and_cannot_be_blocked() {
    let Some(a) = assets() else { return };
    let ms = moveset(&a, "moveset_00.json");
    let reactions: kumite_sim::data::Reactions = kumite_sim::data::load(&a.root.join("gamedata/reactions.json")).unwrap();
    let back = ms.aliases.as_ref().unwrap()[reactions.entries[ms.moves[104].reaction.index].victims[8]];
    // P2 (human: its stance would block a front jab) turns its back just before the jab lands
    let mut reaction = None;
    let (_, hits) = duel(&a, [MODEL_71, MODEL_71], "f*40,n*4,1,n*20", "", true, |f, g| {
        if f >= 46 && g.fight.fighters[1].hit_flash == 0 && reaction.is_none() {
            g.fight.fighters[1].yaw = std::f32::consts::FRAC_PI_2; // facing +x, away from P1
            g.fight.fighters[1].root_yaw = std::f32::consts::FRAC_PI_2;
        }
        if reaction.is_none() && g.fight.fighters[1].hit_flash > 0 {
            reaction = Some(g.fight.fighters[1].current);
        }
    });
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(!hits[0].blocked, "back hits are never blocked");
    let c = reaction.expect("P2 reacts");
    assert_eq!((c.bank, Some(c.index)), (back.bank, back.index), "back reaction (slot 8)");
}

#[test]
fn a_throw_links_both_fighters_plays_the_victim_part_and_deals_its_damage() {
    let Some(a) = assets() else { return };
    // Character 0's 1+3 against character 1: the victim plays character 0's victim animation (from character 0's set) on character 1's body
    let mut partner_seen = false;
    let (g, hits) = duel(&a, [MODEL_71, MODEL_79], "f*40,n*4,1+3,n*120", "", true, |_, g| {
        partner_seen |= g.fight.fighters[1].current.bank == Bank::Partner;
        if g.fight.link.is_some() {
            let d = g.fight.fighters[0].root().distance(g.fight.fighters[1].root());
            assert!(d < 2000.0, "the pair stays together during the throw: {d}");
            assert!(g.pose(1).0.len() == g.bodies[1].character.nodes.len());
        }
    });
    assert!(partner_seen, "Character 1 should play the thrower's victim move");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].attacker, hits[0].damage), (0, 30), "front throw: 30");
    assert_eq!(hp(&g, 1), 100);
    assert!(g.fight.link.is_none(), "unlinked after the throw");
    assert!(g.fight.fighters[1].posture(&g.fight.data) & kumite_sim::posture::LYING != 0, "thrown to the floor");
}

#[test]
fn pressing_the_right_button_escapes_a_throw() {
    let Some(a) = assets() else { return };
    // the front throw's victim move breaks on button 1 within its window (cond 0x3A, frames 1-15)
    let (g, hits) = duel(&a, [MODEL_71, MODEL_79], "f*40,n*4,1+3,n*120", "n*59,1,n*80", true, |_, _| {});
    assert!(hits.is_empty(), "escaped: no damage {hits:?}");
    assert_eq!(hp(&g, 1), 130);
    // the wrong button does not escape
    let (g, hits) = duel(&a, [MODEL_71, MODEL_79], "f*40,n*4,1+3,n*120", "n*59,2,n*80", true, |_, _| {});
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hp(&g, 1), 100);
}

#[test]
fn throws_whiff_on_a_crouching_opponent() {
    let Some(a) = assets() else { return };
    let (g, hits) = duel(&a, [MODEL_71, MODEL_79], "f*40,n*4,1+3,n*80", "d*130", true, |_, _| {});
    assert!(hits.is_empty() && g.fight.link.is_none(), "{hits:?}");
}

// ---------------------------------------------------------------- effects

use kumite_game::vfx::{Blend, Vfx};

/// Run both scripts with effects; `each` sees the game and the effects after each step.
fn with_vfx(a: &Assets, models: [usize; 2], p1: &str, p2: &str, mut each: impl FnMut(usize, &Game, &Vfx)) {
    let mut g = Game::load(a, models).unwrap();
    // an empty P2 script means a dummy that does not guard; any script, a human (standing guard)
    g.fight.fighters[1].guard_input = !p2.is_empty();
    let mut v = Vfx::new(a);
    let (s1, s2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    for f in 0..s1.len().max(s2.len()) {
        g.step([s1.get(f).copied().unwrap_or_default(), s2.get(f).copied().unwrap_or_default()]);
        v.step(&g);
        each(f, &g, &v);
    }
}

#[test]
fn a_hit_throws_the_red_spark_and_a_block_shows_the_blue_one() {
    let Some(a) = assets() else { return };
    let first = |p1: &str, p2: &str| {
        let mut out = None;
        with_vfx(&a, [MODEL_71, MODEL_71], p1, p2, |_, g, v| {
            if out.is_none() && !g.fight.hits.is_empty() {
                let fx = v.slots.iter().flatten().last().cloned().expect("a hit-spark slot");
                assert!(fx.pos.distance(g.fight.hits[0].point / kumite_game::UNITS).max(0.0) < 0.3, "at the contact point");
                out = Some((fx, g.fight.hits[0].clone()));
            }
        });
        out.expect("a hit")
    };
    let data = Vfx::new(&a).data.expect("effects.json");
    let (hit, _) = first("f*40,n*4,1,n*20", "");
    assert!(std::sync::Arc::ptr_eq(&hit.strip.cells, &hit.strip.cells) && *hit.strip.cells == *data.spark.cells, "the red spark");
    assert!(hit.vel.length() > 0.04, "thrown along the strike: {:?}", hit.vel);
    let (block, h) = first("f*40,n*4,1,n*20", "n*1"); // P2 human: the stance blocks the jab
    assert!(h.blocked && *block.strip.cells == *data.block.cells && block.vel == glam::Vec3::ZERO, "the still block spark");
    // only three hit-spark slots ever
    let mut most = 0;
    with_vfx(&a, [MODEL_71, MODEL_71], "f*40,n*4,1,1,1,1,1,1,1,1,n*40", "", |_, _, v| most = most.max(v.slots.iter().flatten().count()));
    assert!(most <= 3);
}

/// A throw's sparks as on the PS1 (#383): the attempt's contact is a hit without damage, its pink spark (0x800442DC sets
/// +0xCE, 0x8004497C -> 0x80076BD0 index 1: as on the PS1's King 1+3, g1throw f01780); the throw's damage (0x800449B4)
/// is not a hit slot's and shows nothing, not the red spark nor a heavy hit's character spark and light (35 here).
#[test]
fn a_throw_shows_the_pink_spark_at_its_grab_and_none_at_its_damage() {
    let Some(a) = assets() else { return };
    let data = Vfx::new(&a).data.expect("effects.json");
    let (mut grab, mut damage, mut shown) = (false, false, false);
    // (King's 1+3 on Paul: 35 damage on its frame 61)
    with_vfx(&a, [95, MODEL_71], "f*20,1+3,n*120", "", |_, g, v| {
        if g.fight.link.is_some() && !grab {
            grab = v.slots.iter().flatten().any(|s| *s.strip.cells == *data.zero.cells);
        }
        if g.fight.hits.iter().any(|h| h.throw && h.damage >= 21) {
            damage = true;
            shown |= v.slots.iter().flatten().any(|s| s.age == 1) || v.hit_light().is_some();
        }
    });
    assert!(damage, "the throw's damage");
    assert!(grab, "the grab's pink spark");
    assert!(!shown, "the throw's damage showed a spark or lit the fighters");
}

#[test]
fn a_heavy_hit_adds_the_character_spark_its_light_and_flying_sparks() {
    let Some(a) = assets() else { return };
    // Character 0's b+1+2 (100 damage): 21+ damage
    let (mut lit, mut particles, mut charspark) = (None, 0, false);
    let data = Vfx::new(&a).data.expect("effects.json");
    let own = data.characters[&MODEL_71].clone();
    let index = moveset(&a, "moveset_00.json").moves.iter().position(|m| m.anim == "motion_031").unwrap();
    // walk in until it connects
    for walk in (10..80).step_by(5) {
        let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
        let mut v = Vfx::new(&a);
        for pad in parse_script(&format!("f*{walk}")).unwrap() {
            g.step([pad, Pad::default()]);
        }
        g.fight.fighters[0].play(kumite_sim::Current { bank: Bank::Own, index });
        for _ in 0..120 {
            g.step([Pad::default(); 2]);
            v.step(&g);
            if g.fight.hits.iter().any(|h| h.damage >= 21) {
                lit = v.hit_light();
            }
            // (the sim's objects, types 1 and 2, drawn from it)
            let heavy = |o: &&kumite_sim::objects::Object| matches!(o.kind, kumite_sim::objects::Kind::Particle { .. } | kumite_sim::objects::Kind::Streak { .. });
            particles = particles.max(g.fight.objects.list.iter().filter(heavy).count());
            assert!(v.sprites().len() >= g.fight.objects.list.iter().filter(heavy).filter(|o| o.state == 1).count());
            charspark |= v.slots.iter().flatten().any(|s| *s.strip.cells == *own.strip.cells);
        }
        if lit.is_some() {
            break;
        }
    }
    let (colour, strength, _) = lit.expect("the hit lights the fighters");
    assert_eq!((colour, strength), (own.light, 1.0), "character 0's orange");
    assert!(charspark, "Character 0's own spark");
    assert_eq!(particles, 26, "6 + 20 heavy-hit sparks");
}

#[test]
fn a_throw_shakes_the_camera_and_raises_dust() {
    let Some(a) = assets() else { return };
    // Character 1's front throw: shake at frame 78 and a ground impact as character 0 lands: 6 puffs, one every 2 frames
    let (mut shake, mut puffs, mut half) = (0, 0, false);
    with_vfx(&a, [MODEL_71, MODEL_79], "", "b*40,n*4,1+3,n*160", |_, _, v| {
        shake = shake.max(v.shake_pitch().abs());
        for g in v.grounds.iter().flatten() {
            puffs = puffs.max(g.puffs.len());
            half |= g.puffs.iter().all(|p| p.blend == Blend::Half);
        }
    });
    assert!(shake > 0, "the camera shakes");
    assert_eq!(puffs, 6, "a ground impact: 6 dust puffs");
    assert!(half, "the dust is half-transparent");
}

#[test]
fn a_juggled_fighter_raises_dust_where_it_lands() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    let mut v = Vfx::new(&a);
    for pad in parse_script("f*40").unwrap() {
        g.step([pad, Pad::default()]);
    }
    g.fight.fighters[1].play(kumite_sim::Current { bank: Bank::Common, index: common_index(&a, "common_162") });
    let mut dust = false;
    for pad in parse_script("n*2,1,n*80").unwrap() {
        g.step([pad, Pad::default()]);
        v.step(&g);
        dust |= v.grounds.iter().flatten().count() > 0;
    }
    assert!(dust, "the landing raises dust");
}

#[test]
fn the_effect_atlas_has_the_game_palettes() {
    let Some(a) = assets() else { return };
    let mut dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(a.root.join("pictures/effects/atlas.png")).unwrap()));
    dec.set_transformations(png::Transformations::EXPAND);
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    let data = Vfx::new(&a).data.unwrap();
    // the average opaque colour of a cell
    let avg = |cell: u32| {
        let (cx, cy) = ((cell % data.cols) * 32, (cell / data.cols) * 32);
        let mut s = [0u64; 3];
        let mut n = 0;
        for y in 0..32 {
            for x in 0..32 {
                let o = (((cy + y) * info.width + cx + x) * 4) as usize;
                if buf[o + 3] > 0 {
                    for k in 0..3 {
                        s[k] += buf[o + k] as u64;
                    }
                    n += 1;
                }
            }
        }
        s.map(|v| v / n.max(1))
    };
    let red = avg(data.spark.cells[6]);
    assert!(red[0] > 2 * red[1] && red[0] > 2 * red[2], "the hit spark is red: {red:?}");
    let blue = avg(data.block.cells[6]);
    assert!(blue[2] > blue[0], "the block spark is blue: {blue:?}");
    let grey = avg(data.dust.cells[6]);
    assert!(grey[0].abs_diff(grey[2]) < 20, "the dust is grey: {grey:?}");
}

/// The K.O. replay shows the fight's effects as the PS1's does (#384, its effect log 0x8004A468 replayed by 0x8004A6BC):
/// the lethal hit's red spark comes again, a heavy one's character spark, light and particles with it; it had none.
#[test]
fn the_ko_replay_shows_the_hits_effects_again() {
    let Some(a) = assets() else { return };
    let data = Vfx::new(&a).data.expect("effects.json");
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], false);
    let mut v = Vfx::new(&a);
    // (a round won by a strike: a throw's lethal damage shows nothing, #383)
    let (mut lethal, mut red, mut lit, mut particles) = (None, false, false, false);
    for _ in 0..60 * 60 * 20 {
        b.step([Pad::default(); 2]);
        match b.replay_frame() {
            Some(r) => v.replay(&b.game, r),
            None => v.step(&b.game),
        }
        if let Some(h) = b.game.fight.hits.iter().find(|h| h.health <= 0 && !h.blocked).filter(|_| lethal.is_none()) {
            lethal = Some((h.damage, h.throw));
        }
        if matches!(b.phase, Phase::Replay { .. }) {
            red |= v.slots.iter().flatten().any(|s| s.age == 1 && *s.strip.cells == *data.spark.cells);
            lit |= v.hit_light().is_some();
            particles |= v.sprites().len() > v.slots.iter().flatten().count() + v.grounds.iter().flatten().map(|g| g.puffs.len()).sum::<usize>();
        }
        if matches!(b.phase, Phase::Result { .. }) && lethal.is_some_and(|l| !l.1) {
            break;
        }
        if matches!(b.phase, Phase::Call) {
            (lethal, red, lit, particles) = (None, false, false, false);
        }
    }
    let (damage, _) = lethal.expect("a K.O. by a strike");
    assert!(red, "the replay's red sparks");
    assert_eq!((lit, particles), (damage >= 21, damage >= 21), "a heavy lethal hit's light and particles ({damage})");
}

/// After a K.O.: 90 frames, the half-speed replay of at least 150 frames on the replay camera, then the win pose
/// on the winner camera with only the winner drawn; START skips.
#[test]
fn a_knockout_is_replayed_and_the_winner_poses_alone() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], false);
    let (mut ko_frames, mut replay_frames, mut result_frames) = (0, 0, 0);
    let mut views = Vec::new();
    for _ in 0..60 * 60 * 6 {
        b.step([Pad::default(); 2]);
        if b.events.contains(&Announcement::TimeUp) {
            // a time up has no replay: try the next round
            ko_frames = -1000;
        }
        match b.phase {
            Phase::RoundOver { .. } => ko_frames += 1,
            Phase::Replay { .. } => {
                replay_frames += 1;
                assert!(b.game.display.is_some(), "the replay shows recorded frames");
                assert!(matches!(b.game.camera_mode, kumite_game::CameraMode::Replay));
            }
            Phase::Result { winner: Some(w) } => {
                result_frames += 1;
                assert_eq!(b.game.visible, [w == 0, w == 1], "only the winner is drawn");
                assert!(matches!(b.game.camera_mode, kumite_game::CameraMode::End { who, .. } if who == w));
                views.push(b.game.camera.view);
            }
            Phase::Call if ko_frames > 0 => break,
            Phase::Call if ko_frames < 0 => (ko_frames, replay_frames, result_frames) = (0, 0, 0),
            _ => {}
        }
    }
    assert_eq!(ko_frames, 90, "90 frames after the K.O.");
    assert!(replay_frames >= 2 * 150 - 4, "half speed, at least 150 recorded frames: {replay_frames}");
    assert!(result_frames > 10 && result_frames <= 300, "the win pose: {result_frames}");
    assert!(views.windows(2).any(|w| w[0] != w[1]), "the winner camera moves");
    assert!(b.game.visible == [true, true] && b.game.display.is_none(), "the next round shows both again");
    // START skips the next replay and, with rounds to go, the pose
    for _ in 0..60 * 60 * 3 {
        b.step([Pad::default(); 2]);
        if let Phase::Replay { .. } = b.phase {
            b.skip();
            b.step([Pad::default(); 2]);
            assert!(!matches!(b.phase, Phase::Replay { .. } | Phase::Result { .. }) || b.wins.iter().any(|&w| w >= 2), "{:?}", b.phase);
            break;
        }
    }
}

/// Online, START comes in the pads (every computer's same frame): pressed during the replay, it skips it as the
/// local key does; held on, it does not skip again.
#[test]
fn start_in_the_pads_skips_the_replay() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], false);
    // (one round to win: the first replay decides the match, so the win pose follows it)
    b.rounds_to_win = 1;
    let start = Pad { start: true, ..Pad::default() };
    for _ in 0..60 * 60 * 6 {
        b.step([Pad::default(); 2]);
        if b.events.contains(&Announcement::TimeUp) {
            continue;
        }
        if let Phase::Replay { .. } = b.phase {
            b.step([Pad::default(), start]);
            b.step([Pad::default(), start]);
            assert!(!matches!(b.phase, Phase::Replay { .. }), "{:?}", b.phase);
            // held on into the win pose: it is not skipped again (a new press would)
            assert!(matches!(b.phase, Phase::Result { .. }), "the deciding round's win pose: {:?}", b.phase);
            let before = b.phase;
            for _ in 0..5 {
                b.step([Pad::default(), start]);
            }
            assert_eq!(b.phase, before, "held, not pressed again");
            b.step([Pad::default(); 2]);
            b.step([Pad::default(), start]);
            b.step([Pad::default(); 2]);
            assert_ne!(b.phase, before, "pressed again: the pose ends");
            return;
        }
    }
    panic!("no replay");
}

/// The intro variant counter runs on across rounds; the replay and winner cameras' views are finite and look at
/// the fighter.
#[test]
fn end_cameras_aim_at_the_fighter() {
    let Some(a) = assets() else { return };
    let b = bout(&a, [MODEL_71, MODEL_79], [None, None], false);
    let g = &b.game;
    let data = g.camera.data().clone();
    let p = g.subject(0);
    let mut seed = 5i64;
    let mut random = |n: i64| {
        seed = (seed * 1103515245 + 12345) & 0x7FFF_FFFF;
        (seed >> 16) % n.max(1)
    };
    for b_variant in [false, true] {
        let mut cam = kumite_sim::camera::EndCam::winner(&data, &p, b_variant, 0, &mut random);
        let v = cam.step(&data, &p);
        let (eye, fwd, _) = kumite_game::view_camera(&v);
        let root = glam::Vec3::new(p.root[0] as f32, -p.root[1] as f32, -p.root[2] as f32) / kumite_game::UNITS;
        let to = (root - eye).normalize();
        assert!(fwd.dot(to) > 0.9, "winner camera {b_variant}: looks at the fighter ({fwd:?} vs {to:?})");
        let d = ((v.eye[0] - p.root[0]).pow(2) + (v.eye[2] - p.root[2]).pow(2)) as f64;
        assert!(d.sqrt() > 2000.0 && d.sqrt() < 8000.0, "distance {}", d.sqrt());
    }
    let mut over = kumite_sim::camera::EndCam::loser(&data, &p, true, &mut random);
    let v = over.step(&data, &p);
    assert_eq!((v.pitch, v.eye[1]), (0x400, -7853), "the overhead shot looks straight down");
}

/// The render camera keeps the view's pitch sign: 4075 (a little up) is not "straight down", and a view straight
/// down (the loser shot) still has a defined direction.
#[test]
fn render_camera_pitch_wraps() {
    use kumite_sim::camera::View;
    let up = kumite_game::view_camera(&View { eye: [0, -737, -11517], pitch: 4075, yaw: 0, h: 500, roll: 0 }).1;
    assert!(up.y > 0.0 && up.y < 0.1 && up.z < -0.99, "looks ahead and a little up: {up:?}");
    let down = kumite_game::view_camera(&View { eye: [0, -7853, 0], pitch: 0x400, yaw: 0, h: 500, roll: 0 }).1;
    assert!(down.y < -0.99 && down.is_finite(), "straight down: {down:?}");
    let level = kumite_game::view_camera(&View { eye: [0, -1000, -5000], pitch: 0, yaw: 0, h: 500, roll: 0 }).1;
    assert!(level.y.abs() < 1e-6);
}

/// The backdrop drum is a world object 8 x its raw units (stage 0: a 19.2 m box), its base 460 units below the
/// floor, drawn after the floor (stage 11 before it).
#[test]
fn the_backdrop_drum_has_the_games_scale() {
    let Some(a) = assets() else { return };
    let st = a.stage(0).unwrap();
    assert!((st.sky_base_y - 0.46).abs() < 1e-6 && !st.sky_first);
    let xs: Vec<f32> = st.sky.iter().flat_map(|m| m.vertices.iter().map(|v| v.pos[0])).collect();
    let width = xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min);
    assert!((width - 19.2).abs() < 1.0, "drum width {width} m");
    assert!(a.stage(11).unwrap().sky_first);
}

/// Win poses speak: their timed sound script (type 8) plays a whoosh and the character's win voice at the
/// script's frames (character 0's 0xD68: frame 37 whoosh, frame 108 voice category 3).
#[test]
fn win_poses_play_their_sound_scripts() {
    let Some(a) = assets() else { return };
    let sound = kumite_game::sound::SoundData::load(&a).unwrap();
    let mut b = bout(&a, [MODEL_71, MODEL_79], [None, None], false).free_fight();
    for _ in 0..5 {
        b.step([Pad::default(); 2]);
    }
    assert!(b.game.fight.fighters[0].play_alias(0xD68));
    let mut last = kumite_game::sound::SoundState::default();
    let mut heard = Vec::new();
    for f in 0..130 {
        b.step([Pad::default(); 2]);
        for s in sound.step(&b, &mut last, ["m071", "m079"], [0, 1]) {
            heard.push((f, s.file.display().to_string()));
        }
    }
    eprintln!("{heard:?}");
    assert!(heard.iter().any(|(f, p)| (100..115).contains(f) && p.contains("m071")), "Character 0's win voice: {heard:?}");
    assert!(heard.iter().any(|(f, _)| (30..45).contains(f)), "the whoosh: {heard:?}");
}

/// Gun Jack's intro (script 386, PCSX-Redux): his motor hum (0xC010, voice 0) loops from frame 20 until the script's
/// type-0 entry keys it off at frame 100, then the pistons (0x60C4) each cut the last on voice 8.
#[test]
fn gun_jacks_intro_hum_loops_until_keyed_off() {
    let Some(a) = assets() else { return };
    let sound = kumite_game::sound::SoundData::load(&a).unwrap();
    let mut b = bout(&a, [207, MODEL_71], [None, None], true);
    let mut last = kumite_game::sound::SoundState::default();
    let mut heard = Vec::new();
    for f in 0..200 {
        b.step([Pad::default(); 2]);
        heard.extend(sound.step(&b, &mut last, ["m207", "m071"], [17, 0]).into_iter().map(|s| (f, s)));
    }
    let hum: Vec<_> = heard.iter().filter(|(_, s)| s.file.ends_with("m207/16.wav")).collect();
    assert!(hum.len() == 1 && hum[0].1.voice == Some(0) && hum[0].1.loop_at.is_some(), "one looping hum: {hum:?}");
    let off = heard.iter().find(|(_, s)| s.file.as_os_str().is_empty() && s.voice == Some(0)).map(|h| h.0);
    assert_eq!(off.map(|f| f - hum[0].0), Some(80), "keyed off 80 frames on: {heard:?}");
    assert!(heard.iter().filter(|(_, s)| s.file.ends_with("sys/05.wav")).all(|(_, s)| s.voice == Some(8)), "{heard:?}");
}

/// Gun Jack struck rings as metal whoever strikes him (0x80041B70 keys on the victim's row): a Tekken 2 fighter's hit
/// too, as Paul's (sound.json `impact_rules.metal`), not that fighter's own flesh impact (#412; Tekken 2 rings its own
/// Jacks the same way, 0x80073430).
#[test]
fn gun_jack_rings_as_metal_under_a_tekken_2_fighters_hit() {
    let Some(a) = assets() else { return };
    if a.character(900).is_err() {
        return eprintln!("the Tekken 2 pack is not there: skipped");
    }
    let sound = kumite_game::sound::SoundData::load(&a).unwrap();
    // (the system sounds the hit plays: the impact)
    let impact = |attacker: usize, bank: &str, row: usize| {
        let mut b = bout(&a, [attacker, 207], [None, None], false);
        b.game.fight.fighters[1].guard_input = false;
        let mut last = kumite_game::sound::SoundState::default();
        let mut heard = Vec::new();
        for pad in parse_script("n*300,f*25,d/f+2,n*60").unwrap() {
            b.step([pad, Pad::default()]);
            let s = sound.step(&b, &mut last, [bank, "m207"], [row, 17]);
            if b.game.fight.hits.iter().any(|h| h.victim == 1 && !h.blocked) {
                heard.extend(s.into_iter().map(|s| s.file).filter(|f| f.parent().is_some_and(|p| p.ends_with("sys") || p.ends_with(bank))));
            }
        }
        heard
    };
    let (paul, kazuya) = (impact(MODEL_71, "m071", 0), impact(900, "m900", 23));
    let ring = |h: &[std::path::PathBuf]| h.iter().filter(|f| f.parent().is_some_and(|p| p.ends_with("sys"))).cloned().collect::<Vec<_>>();
    assert!(!ring(&paul).is_empty() && ring(&kazuya) == ring(&paul), "Paul's hit: {paul:?}, Kazuya's: {kazuya:?}");
}

/// No hit leaves the victim stuck: every damaging move of two characters lands on a walking opponent, who must
/// get back to its own moves (getting up when it tries to) instead of looping in a reaction - transition 0x1A
/// continues a self-cancelling reaction at the next frame rather than restarting it (0x80030424).
#[test]
fn hit_reactions_always_end() {
    let Some(a) = assets() else { return };
    for (attacker, victim) in [(MODEL_71, MODEL_79), (MODEL_79, MODEL_71)] {
        let mut game = Game::load(&a, [attacker, victim]).unwrap();
        let n = game.fight.fighters[0].moveset.moves.len();
        let fwd = parse_script("b").unwrap()[0]; // P2 walks toward P1 (not guarding)
        let tries = [parse_script("f").unwrap()[0], parse_script("u").unwrap()[0], parse_script("1").unwrap()[0], parse_script("d").unwrap()[0], Pad::default()];
        let mut stuck = Vec::new();
        for idx in 0..n {
            let mv = game.fight.fighters[0].moveset.moves[idx].clone();
            if mv.damage <= 0 || mv.attack.is_none() {
                continue;
            }
            game.reset_round();
            game.fight.fighters[1].position.x = game.fight.fighters[0].position.x + 700.0;
            for _ in 0..3 {
                game.step([Pad::default(), fwd]);
            }
            game.fight.fighters[0].play(kumite_sim::Current { bank: Bank::Own, index: idx });
            let mut hit = false;
            for f in 0..600 {
                // after 150 frames the victim tries to get up: forward, up, a punch, down, nothing (cycling)
                let p2 = if f > 150 { tries[(f / 4) % tries.len()] } else { Pad::default() };
                game.step([Pad::default(), p2]);
                hit |= game.fight.hits.iter().any(|h| h.victim == 1 && !h.blocked);
            }
            let v = &game.fight.fighters[1];
            if hit && v.current.bank != Bank::Own {
                stuck.push((mv.anim.clone(), v.animation(&game.fight.data).0.to_string()));
            }
        }
        assert!(stuck.is_empty(), "model {attacker}: victims stuck after {stuck:?}");
    }
}

#[test]
fn a_cloned_bout_resumes_exactly_where_it_was() {
    // debug rewind and save states restore clones: a clone must carry every bit of fight state (CPU too)
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, MODEL_79], [Some((2, 9)), Some((2, 9))], false);
    for _ in 0..900 {
        b.step([Pad::default(); 2]);
    }
    let saved = b.clone();
    let state = |b: &Bout| {
        let f = &b.game.fight;
        format!("{:?} {:?} {} {:?}", b.phase, b.wins, f.frame, f.fighters.iter().map(|x| (x.health, x.current, x.frame, x.root(), x.yaw)).collect::<Vec<_>>())
    };
    for _ in 0..600 {
        b.step([Pad::default(); 2]);
    }
    let first = state(&b);
    let mut again = saved;
    for _ in 0..600 {
        again.step([Pad::default(); 2]);
    }
    assert_eq!(state(&again), first);
}

#[test]
fn winning_a_round_against_the_final_boss_stops_the_match_for_the_scene_and_it_goes_on_after() {
    let Some(a) = assets() else { return };
    let mut b = bout(&a, [MODEL_71, 183], [None, Some((1, 9))], false);
    b.interlude_check = true;
    let mut ko = false;
    for _ in 0..3000 {
        if b.phase == Phase::Fight && !ko {
            b.game.fight.fighters[1].health = 0;
            ko = true;
        }
        b.step([Pad::default(); 2]);
        if b.phase == Phase::Interlude {
            break;
        }
    }
    assert_eq!((b.phase, b.wins, b.round), (Phase::Interlude, [1, 0], 1));
    // the next round of the same match (character 20 is loaded by the app in between)
    b.resume_match(1, [1, 0]);
    assert_eq!((b.phase, b.wins, b.round), (Phase::Call, [1, 0], 2));
}

#[test]
fn the_boss_change_scene_runs_its_script_and_camera() {
    use kumite_game::scene::{BossChangeData, BossChangeScene, SceneEvent};
    let Some(a) = assets() else { return };
    let data = BossChangeData::load(&a).unwrap();
    // Character 0's player sees character 13's body (costume 0: model 175); a character 13 player sees character 9's (143)
    assert_eq!((data.body_model(0, 0), data.body_model(13, 0), data.body_model(0, 1)), (Some(175), Some(143), Some(179)));
    let game = Game::load(&a, [175, 183]).unwrap();
    let mut s = BossChangeScene::new(game, data, 0);
    let (mut music, mut frames) = (Vec::new(), 0);
    let mut at = std::collections::HashMap::new();
    while !s.done && frames < 400 {
        s.step();
        frames += 1;
        music.extend(s.events.iter().copied());
        at.insert(frames, (s.game.visible, s.stage_visible, s.white, s.camera(), s.game.fight.fighters.each_ref().map(|f| (f.frame, f.root()))));
    }
    // 1 black frame, scene frames 0..=256, 4 white frames
    assert_eq!(frames, 1 + 257 + 4);
    assert_eq!(music, vec![SceneEvent::Music(5)]);
    // scene frame c = step - 2: nobody before c = 10, then move frame c - 9
    assert_eq!(at[&11].0, [false, false]);
    assert_eq!(at[&12].0, [true, true]);
    assert_eq!(at[&12].4[0].0, 1);
    // the fade: grey 4 (c - 192); the stage goes at c = 245; full white at the end
    assert_eq!(at[&(2 + 224)].2, 128);
    assert!(at[&(2 + 244)].1 && !at[&(2 + 245)].1);
    assert_eq!(at[&frames].2, 255);
    // the camera: key 200 looks at (-751, -1783, -438) game units, where the lifted body is
    let (_, target) = at[&(2 + 200)].3;
    assert!((target - glam::Vec3::new(-0.751, 1.783, 0.438)).length() < 0.002, "{target}");
    let body = at[&(2 + 200)].4[0].1;
    assert!((glam::Vec2::new(body.x, body.z) / 1000.0 - glam::Vec2::new(target.x, target.z)).length() < 0.6, "body {body} vs target {target}");
}

#[test]
fn a_reversal_catches_a_jab_and_deals_half_its_damage_plus_25() {
    let Some(a) = assets() else { return };
    // P1 character 0's b+1+3 stance catches the jab of P2 (reversal cond 0x49): the two are paired and the reversal's
    // timed damage is the jab's 5 / 2 + 25
    let mut paired = false;
    let (g, hits) = duel(&a, [MODEL_71, MODEL_71], "f*30,n*14,b+1+3,n*150", "n*44,1,n*150", true, |_, g| {
        paired |= g.fight.link.is_some();
    });
    assert!(paired, "the reversal pairs the fighters");
    assert!(hits.iter().all(|h| h.attacker == 0), "the jab never lands: {hits:?}");
    assert_eq!(g.fight.fighters[1].health / ONE, 130 - 27, "{hits:?}");
}

#[test]
fn law_parries_a_low_kick() {
    let Some(a) = assets() else { return };
    // P1 character 1's low parry (d+1+3, cond 0x48) against character 0's low d+4: no damage, the kicker staggers
    let parried = (0..12).find_map(|d| {
        // the parry stance (common_317), then a parry pair
        let (mut stance, mut paired) = (false, false);
        let (g, hits) = duel(&a, [MODEL_79, MODEL_71], &format!("f*30,n*{},d+1+3,n*80", 10 + d), "n*40,d+4,n*80", true, |_, g| {
            stance |= g.fight.fighters[0].animation(&g.fight.data).0 == "common_317";
            paired |= stance && g.fight.link.is_some();
        });
        let seen = paired;
        (seen && hits.iter().all(|h| h.attacker == 0)).then_some(g.fight.fighters[0].health / ONE)
    });
    assert_eq!(parried, Some(130), "some timing parries the low");
}

#[test]
fn a_juggled_fighter_tech_rolls_with_a_button_on_landing() {
    let Some(a) = assets() else { return };
    // juggle P2 as above, then press 1 (or 3) in the juggle fall's frames 38..40: a side roll instead of lying
    for button in [1u8, 4] {
        let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
        for pad in parse_script("f*40").unwrap() {
            g.step([pad, Pad::default()]);
        }
        g.fight.fighters[1].play(kumite_sim::Current { bank: Bank::Common, index: common_index(&a, "common_178") });
        let launch = kumite_sim::Current { bank: Bank::Common, index: common_index(&a, "common_162") };
        g.fight.fighters[1].play(launch);
        let mut rolled = None;
        let mut fall = Vec::new();
        for pad in parse_script("n*2,1,n*120").unwrap() {
            let f = &g.fight.fighters[1];
            let (anim, frame) = f.animation(&g.fight.data);
            fall.push(format!("{anim}@{frame}"));
            // the fall's move frame 38 = animation frame 37
            let p2 = if anim == "common_178" && frame == 37 { Pad { buttons: button, ..Pad::default() } } else { Pad::default() };
            g.step([pad, p2]);
            let shown = g.fight.fighters[1].animation(&g.fight.data).0.to_string();
            if shown == "common_209" || shown == "common_212" {
                rolled = Some(shown);
            }
        }
        assert!(rolled.is_some(), "button {button}: no tech roll; P2 went {:?}", fall.iter().step_by(4).collect::<Vec<_>>());
    }
}

#[test]
fn jins_move_0x241_spikes_an_airborne_opponent_into_the_floor() {
    let Some(a) = assets() else { return };
    // the air reaction table's spike (alias 0xD61) for the move the code names (character 9, alias 0x241)
    let spike = moveset(&a, "moveset_14.json").aliases.as_ref().unwrap()[0xD61];
    let common = moveset(&a, "common.json");
    let spike_anim = common.moves[spike.index.unwrap()].anim.clone();
    let launch = kumite_sim::Current { bank: Bank::Common, index: common_index(&a, "common_162") };
    let found = (0..24).find_map(|delay| {
        let mut g = load_vs_dummy(&a, [143, MODEL_71]);
        for pad in parse_script("f*40").unwrap() {
            g.step([pad, Pad::default()]);
        }
        g.fight.fighters[0].play_alias(0x241);
        for k in 0..80 {
            if k == delay {
                g.fight.fighters[1].play(launch);
            }
            g.step([Pad::default(); 2]);
            if !g.fight.hits.is_empty() {
                let f = &g.fight.fighters[1];
                let anim = f.animation(&g.fight.data).0.to_string();
                // 400 units a frame straight down
                let height = f.position.y + f.anim_root_y;
                for _ in 0..(height / 400.0).ceil() as usize + 1 {
                    g.step([Pad::default(); 2]);
                }
                return Some((anim, g.fight.fighters[1].air.is_none()));
            }
        }
        None
    });
    let (anim, landed) = found.expect("the move connects for some launch timing");
    assert_eq!(anim, spike_anim, "spiked");
    assert!(landed, "a spike drops 400 units a frame to the floor");
}

#[test]
fn two_throws_on_the_same_frame_go_to_the_frame_parity() {
    let Some(a) = assets() else { return };
    // both Pauls press 1+3 together, close: one throws the other; one frame later the other one wins
    let winner = |wait: usize| {
        let (g, _) = duel(&a, [MODEL_71, MODEL_71], &format!("f*30,n*{wait},1+3,n*200"), &format!("n*30,n*{wait},1+3,n*200"), true, |_, _| {});
        let thrown: Vec<bool> = g.fight.fighters.iter().map(|f| f.health < f.max_health).collect();
        thrown
    };
    let (w1, w2) = (winner(14), winner(15));
    assert!(w1.iter().filter(|&&t| t).count() == 1 && w2.iter().filter(|&&t| t).count() == 1, "one is thrown: {w1:?} {w2:?}");
    assert_ne!(w1, w2, "the parity decides");
}

#[test]
fn a_close_range_sweet_spot_is_a_clean_hit() {
    let Some(a) = assets() else { return };
    // P1 lies face-up (get-up menu 0x9D) with P2 walking up to its feet; its mid get-up kick (4) has a
    // close-range sweet spot (under 1100 units): clean, 1.5x without the zone scaling
    let (_, hits) = duel(&a, [MODEL_71, MODEL_71], "f*20,n*20,4,n*60", "b*45,n*60", false, |f, g| {
        if f == 30 {
            g.fight.fighters[0].play_alias(0x9D);
        }
    });
    let h = hits.iter().find(|h| h.attacker == 0).expect("the get-up kick lands");
    assert!(h.clean && h.damage == h.base_damage * 3 / 2, "{h:?}");
}

#[test]
fn the_attract_embu_follows_its_script() {
    use kumite_game::embu::{EmbuData, EmbuEvent, EmbuScene};
    let Some(a) = assets() else { return };
    let data = std::sync::Arc::new(EmbuData::load(&a).unwrap());
    if !a.root.join("characters").join(&data.variants[0].models["12"]).exists() {
        return; // the embu-only meshes come with the character conversion (--with-embu)
    }
    let mut s = EmbuScene::new(&a, data.clone(), 0).unwrap();
    let (mut steps, mut music, mut impact_at, mut white_end) = (0, None, None, 0);
    let mut seen = std::collections::HashMap::new();
    while !s.done && steps < 4000 {
        s.step();
        steps += 1;
        for e in &s.events {
            match e {
                EmbuEvent::Music(id) => music = Some(*id),
                EmbuEvent::GroundImpact(_) if impact_at.is_none() => impact_at = Some(s.frame()),
                _ => {}
            }
        }
        seen.insert(s.frame(), ([s.pose(0).is_some(), s.pose(1).is_some()], s.models));
        white_end = s.white;
    }
    assert_eq!(music, Some(0), "BGM 0");
    assert_eq!(s.frame(), 3542, "it ends at its last script frame");
    assert_eq!(seen[&0], ([true, false], [12, 0]), "Character 6's solo kata");
    assert_eq!(seen[&760].0, [false, false], "the stage alone between shots");
    assert_eq!(seen[&768], ([true, true], [3, 0]), "Character 1 and character 0 together");
    // move 4 (character 1's part of the pair) hits the floor at its frame 66: script frame 768 + 65
    assert_eq!(impact_at, Some(833));
    assert!(white_end >= 250, "it ends in white: {white_end}");
}

/// The angle (degrees) between fighter `i`'s head +x axis (its face) and the line to the midpoint of the
/// opponent's chest and head, in glTF space (the game's +x maps to +x).
fn head_aim_error(g: &Game, i: usize, animated: bool) -> f32 {
    let at = |k: usize, name: &str| {
        let (pose, place) = if animated { g.pose_animated_for_tests(k) } else { g.pose(k) };
        let n = g.bodies[k].character.nodes.iter().position(|n| n.name == name).unwrap();
        place * pose[n]
    };
    let head = at(i, "head");
    let target = (at(1 - i, "chest").w_axis + at(1 - i, "head").w_axis).truncate() / 2.0;
    let face = head.x_axis.truncate().normalize();
    let to = (target - head.w_axis.truncate()).normalize();
    face.dot(to).clamp(-1.0, 1.0).acos().to_degrees()
}

/// The heads follow the opponent in the stance (0x80039074): the face turned to the opponent (more than the
/// animation has it), looking down at a crouching opponent; off outside the live round.
#[test]
fn heads_follow_the_opponent() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    for _ in 0..120 {
        g.step([Pad::default(); 2]);
    }
    assert!(g.heads[0].angles().is_none(), "not before the round is live");
    g.head_live = true;
    for _ in 0..120 {
        g.step([Pad::default(); 2]);
    }
    let stand = g.heads[0].angles().expect("P1's head follows in the stance");
    for i in 0..2 {
        let (anim, aimed) = (head_aim_error(&g, i, true), head_aim_error(&g, i, false));
        eprintln!("standing P{}: angles {:?}, off the opponent {anim:.1} deg animated, {aimed:.1} deg aimed", i + 1, g.heads[i].angles());
        assert!(aimed < 5.0, "P{} faces the opponent: {aimed}", i + 1);
    }
    let down = Pad { down: true, ..Pad::default() };
    for _ in 0..120 {
        g.step([Pad::default(), down]);
    }
    let crouch = g.heads[0].angles().expect("still following");
    eprintln!("P2 crouching: P1 {crouch:?}, off {:.1} deg", head_aim_error(&g, 0, false));
    assert!(crouch[1] > stand[1] + 0x200, "looks down: {stand:?} -> {crouch:?}");
}

/// Jumps and hops drift along the facing over their jump window (record +0x16, 0x8003F3A8): Character 0's held u/f
/// jump goes 57.6 units a frame forward, u/b 43.2 back, u straight up; a tapped u/f hops forward (the scale of Jin's
/// jump on the PS1, tests/ball.rs).
#[test]
fn jumps_drift_forward_and_back() {
    let Some(a) = assets() else { return };
    let travel = |script: &str| {
        let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
        g.fight.fighters[1].position.x = 3000.0;
        let x0 = g.fight.fighters[0].root().x;
        for pad in parse_script(script).unwrap() {
            g.step([pad, Pad::default()]);
        }
        g.fight.fighters[0].root().x - x0
    };
    let (f, b, u, hop) = (travel("n*60,u/f*40,n*30"), travel("n*60,u/b*40,n*30"), travel("n*60,u*40,n*30"), travel("n*60,u/f*3,n*60"));
    eprintln!("u/f {f}, u/b {b}, u {u}, hop {hop}");
    assert!((1700.0..1850.0).contains(&f), "forward jump {f}");
    assert!((-1420.0..-1280.0).contains(&b), "back jump {b}");
    assert!(u.abs() < 10.0, "neutral jump {u}");
    assert!((950.0..1050.0).contains(&hop), "forward hop {hop}");
}

/// Fighters blink (faces.json, 0x80034100): shut 4 frames at a time, open (rand & 0xFE) + 1 frames.
#[test]
fn fighters_blink() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    assert!(g.face_data.blink.contains_key(&g.model_id(0)), "Character 0 has a blink rectangle");
    let mut shut = Vec::new();
    for k in 0..600 {
        g.step([Pad::default(); 2]);
        if g.faces[0].closed {
            shut.push(k);
        }
    }
    eprintln!("Character 0's eyes shut at {shut:?}");
    assert_eq!(&shut[..4], &[0, 1, 2, 3]);
    assert!(shut.len() >= 8 && shut.len() < 80, "{} frames shut", shut.len());
}

/// Character 17's pupils follow the opponent (0x800397FC): offsets within ±17 once they move.
#[test]
fn gon_pupils_follow() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [239, MODEL_71]);
    let mut seen = Vec::new();
    for k in 0..300 {
        let pad = if k > 100 { Pad { right: true, ..Pad::default() } } else { Pad::default() };
        g.step([Pad::default(), pad]);
        if k % 30 == 0 {
            seen.push(g.faces[0].pupils);
        }
    }
    eprintln!("Character 17's pupils: {seen:?}");
    assert!(g.face_data.pupils.contains_key(&g.model_id(0)));
    assert!(seen.iter().flatten().flatten().all(|v| v.abs() <= 17));
}

/// Step both scripts together and collect every hit event.
fn run_both(g: &mut Game, p1: &str, p2: &str) -> Vec<kumite_sim::HitEvent> {
    let (a, b) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
    let mut hits = Vec::new();
    for k in 0..a.len().max(b.len()) {
        g.step([a.get(k).copied().unwrap_or_default(), b.get(k).copied().unwrap_or_default()]);
        hits.extend(g.fight.hits.iter().cloned());
    }
    hits
}

/// A jab trade (0x8004439C judges both hits before any reaction): both take the jab's damage.
#[test]
fn jab_trade_hurts_both() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    let hits = run_both(&mut g, "n*60,f*30,n*4,1,n*30", "n*60,b*30,n*4,1,n*30");
    eprintln!("{:?}", hits.iter().map(|h| (h.attacker, h.damage, h.anim.clone())).collect::<Vec<_>>());
    let trade: Vec<_> = hits.iter().filter(|h| h.damage > 0).collect();
    assert!(trade.iter().any(|h| h.attacker == 0) && trade.iter().any(|h| h.attacker == 1), "both jabs land: {hits:?}");
}

/// A K.O. jab collapses the victim at once (0xD66, 0x80045420; the main modes), and health stops at 0.
#[test]
fn ko_jab_drops_at_once() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    for _ in 0..60 {
        g.step([Pad::default(); 2]);
    }
    g.fight.fighters[1].health = 3 * ONE;
    let hits = run_both(&mut g, "f*40,n*2,1,n*10", "");
    assert!(hits.iter().any(|h| h.victim == 1 && h.damage > 0), "the jab lands: {hits:?}");
    assert_eq!(g.fight.fighters[1].health, 0);
    let (anim, _) = g.fight.fighters[1].animation(&g.fight.data);
    assert_eq!(anim, "common_219", "the main modes' K.O. collapse (0xD66) at once");
}

/// Every character character 0's jab hits reacts: the reactions a set lacks are borrowed from the opponent's set at match
/// load (0x8002D07C), e.g. Character 1's front hit is character 0's move 280.
#[test]
fn everyone_reacts_to_a_jab() {
    let Some(a) = assets() else { return };
    let roster: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/roster.json")).unwrap();
    let mut victims: Vec<(String, usize)> = Vec::new();
    for e in roster["selections"]["entries"].as_array().unwrap() {
        if let (Some(r), Some(n)) = (e["model_record"].as_u64(), e["name"].as_str()) {
            if e["costume"].as_u64() == Some(0) && !victims.iter().any(|v| v.0 == n) {
                victims.push((n.to_string(), r as usize));
            }
        }
    }
    let mut silent = Vec::new();
    for (name, model) in &victims {
        let mut g = load_vs_dummy(&a, [MODEL_71, *model]);
        let stance = g.fight.fighters[1].animation(&g.fight.data).0.to_string();
        let mut reacted = None;
        for pad in parse_script("n*60,f*40,1,n*20").unwrap() {
            g.step([pad, Pad::default()]);
            if g.fight.hits.iter().any(|h| h.victim == 1 && !h.blocked) {
                g.step([Pad::default(); 2]);
                reacted = Some(g.fight.fighters[1].animation(&g.fight.data).0.to_string());
                break;
            }
        }
        // (a high whiffs over character 17 and character 19: no hit, nothing to react to)
        if let Some(anim) = reacted.filter(|a| *a == stance) {
            silent.push(format!("{name}: {anim}"));
        }
    }
    assert!(silent.is_empty(), "no reaction to the jab: {silent:?}");
}

/// Hurt-sphere radii by character (0x8003F048): Character 11's are larger than character 0's.
#[test]
fn hurt_radii_by_character() {
    let Some(a) = assets() else { return };
    let g = Game::load(&a, [MODEL_71, 159]).expect("load");
    let r = |i: usize| g.bodies[i].hurt.iter().map(|h| h.2).sum::<f32>();
    assert!(r(1) > r(0) * 1.3, "Character 11 {} vs character 0 {}", r(1), r(0));
}

/// An air hit's flight (0x8002F074): the fall clip plays from frame 1 and the pop is stretched so it reaches its
/// hold frame before landing (common_178 holds at 37; the flight lasts at least that).
#[test]
fn juggle_flight_reaches_the_hold_frame() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    let p1 = parse_script("n*60,f*25,n*12,d/f+1,n*100").unwrap();
    let p2 = parse_script("n*80,u*40,n*100").unwrap();
    let (mut air_frames, mut first, mut landed_at) = (0, None, None);
    for (i, pad) in p1.into_iter().enumerate() {
        g.step([pad, p2.get(i).copied().unwrap_or_default()]);
        let f = &g.fight.fighters[1];
        if f.air.is_some() {
            air_frames += 1;
            first.get_or_insert(f.frame);
        } else if air_frames > 0 && landed_at.is_none() {
            landed_at = Some(f.frame);
        }
    }
    eprintln!("air {air_frames} frames, first frame {first:?}, landed at frame {landed_at:?}");
    assert_eq!(first, Some(1), "the fall starts at frame 1");
    assert!(air_frames >= 37, "{air_frames} frames in the air");
}

/// A jump's take-off and a juggle landing make their system sounds (move-sound table entries 0x53 and 0x4F,
/// 0x80041830 / 0x80040DF4): sys/06 and sys/02.
#[test]
fn jump_and_landing_sounds() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_79]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = false;
    let mut last = kumite_game::sound::SoundState::default();
    let (p1, p2) = (parse_script("n*60,f*25,n*12,d/f+1,n*100").unwrap(), parse_script("n*80,u*40,n*100").unwrap());
    let mut out = Vec::new();
    for (k, pad) in p1.into_iter().enumerate() {
        b.step([pad, p2.get(k).copied().unwrap_or_default()]);
        for snd in s.step(&b, &mut last, ["m071", "m079"], [0, 1]).into_iter().filter(|s| !s.file.as_os_str().is_empty()) {
            out.push(snd.file.file_name().unwrap().to_string_lossy().to_string() + "@" + &snd.file.parent().unwrap().file_name().unwrap().to_string_lossy());
        }
    }
    eprintln!("{out:?}");
    assert!(out.contains(&"06.wav@sys".to_string()), "take-off: {out:?}");
    assert!(out.contains(&"02.wav@sys".to_string()), "juggle landing: {out:?}");
}

/// The impact sound follows limb and damage (0x80041CB4): Character 0's jab (5, arm) one of table entries 0x41 / 0x64,
/// his 4 kick (20, leg) entry 0x46.
#[test]
fn impact_sounds_by_limb_and_damage() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    let file = |i: usize| s.file(table["sfx_table"]["codes"][i].as_u64().unwrap() as u16, "m071").unwrap().to_path_buf();
    let impact = |script: &str| {
        let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_71]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
        b.game.fight.fighters[1].guard_input = false;
        let mut last = kumite_game::sound::SoundState::default();
        let mut out = Vec::new();
        for pad in parse_script(script).unwrap() {
            b.step([pad, Pad::default()]);
            let sounds = s.step(&b, &mut last, ["m071", "m071"], [0, 0]);
            if !b.game.fight.hits.is_empty() {
                out.extend(sounds.into_iter().map(|x| x.file));
            }
        }
        out
    };
    let jab = impact("f*40,n*4,1,n*30");
    assert!(jab.contains(&file(0x41)) || jab.contains(&file(0x64)), "{jab:?}");
    assert!(impact("f*40,n*4,4,n*40").contains(&file(0x46)));
}

#[test]
fn extra_fighters_speak_with_their_own_voices() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    for (ch, model) in [(23usize, 900usize), (24, 938)] {
        let Some(row) = table["voice_rows"]["rows"].get(ch).filter(|r| r["character"].as_u64() == Some(ch as u64)) else { continue };
        let bank = format!("m{model:03}");
        for c in row["codes"].as_array().unwrap() {
            let f = s.file(c.as_u64().unwrap() as u16, &bank).unwrap_or_else(|| panic!("{bank}: voice {c} unresolved"));
            assert!(f.starts_with(a.root.join("audio/sfx").join(&bank)));
        }
        // OpenKumite's hurt sounds (0x98 / 0x99: bank 3, notes 74 / 75) find one of its own hit voices
        assert!(s.file(0xE0CE, &bank).is_some(), "{bank}: hurt sound");
    }
    // model 900's move on its motion 97 (30 damage) voices its own attack voice
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let Some(file) = index.models.iter().find(|m| m.model_record == 900).map(|m| m.moveset_file.clone()) else { return };
    let ms = moveset(&a, &file);
    let ewgf = ms.moves.iter().find(|m| m.anim.ends_with("m_097") && m.damage == 30).expect("motion 97's move");
    assert!(ewgf.sounds.iter().flatten().any(|e| e.kind == 2), "a voice entry");
}

/// The extra fighters keep their own game's voice rules: an attack without a voice of its own sometimes cries a
/// random voice of the character's list (0x80073C50), and a throw's script plays its own voices and slams (system
/// bank sounds in the fighter's own bank).
#[test]
fn extra_fighters_attacks_cry_random_voices_and_throws_play_their_scripts() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    if !a.root.join("audio/sfx/m900").exists() {
        return;
    }
    let run = |script: &str| {
        let mut b = Bout::new(Game::load(&a, [900, MODEL_71]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
        let mut state = kumite_game::sound::SoundState::default();
        let mut out = Vec::new();
        for pad in parse_script(script).unwrap() {
            b.step([pad, Pad::default()]);
            for x in s.step(&b, &mut state, ["m900", "m071"], [23, 0]).into_iter().filter(|x| !x.file.as_os_str().is_empty()) {
                out.push(x.file.strip_prefix(a.root.join("audio/sfx")).unwrap().to_string_lossy().to_string());
            }
        }
        out
    };
    // jabs at the air: voices from the random list (m900 program 0), not on every jab
    let jabs = run(&"1,n*25,".repeat(12));
    let voices = jabs.iter().filter(|f| f.starts_with("m900/") && !f.starts_with("m900/s")).count();
    assert!((1..12).contains(&voices), "{voices} voices in 12 jabs: {jabs:?}");
    // a throw up close: its script's system sounds and the victim's cry
    let throw = run("f*40,n*2,1+3,n*150");
    assert!(throw.iter().any(|f| f.starts_with("m900/s")), "throw: {throw:?}");
    assert!(throw.iter().any(|f| f.starts_with("m071/")), "victim's voice: {throw:?}");
}

/// The Tekken 2 fighters' throws (Kazuya's, Jun's) from either side: the victim plays the move of the thrower's
/// install entry (throw_victims, kept in install order: it once played another fighter's alias and was never let go),
/// loses health and is let go. And out of their own walks they throw, guard walking back and sidestep, as out of
/// Tekken 3's.
#[test]
fn extra_fighters_throw_guard_and_sidestep_out_of_a_walk() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    for model in [900, 938].into_iter().filter(|m| index.models.iter().any(|x| x.model_record == *m)) {
        for (seat, throw) in [(0, "1+3"), (1, "1+3"), (0, "2+4"), (1, "2+4")] {
            let mut g = Game::load(&a, if seat == 0 { [model, MODEL_71] } else { [MODEL_71, model] }).unwrap();
            g.fight.fighters[1 - seat].guard_input = false;
            // (in throwing range: 1000 apart)
            let to = g.fight.fighters[1 - seat].position;
            g.fight.fighters[seat].position = to + (g.fight.fighters[seat].position - to).normalize() * 1000.0;
            let (mut linked, hp) = (false, g.fight.fighters[1 - seat].health);
            for pad in parse_script(&format!("n*2,{throw},n*400")).unwrap() {
                let mut pads = [Pad::default(); 2];
                pads[seat] = pad;
                g.step(pads);
                linked |= g.fight.link.is_some();
            }
            let victim = &g.fight.fighters[1 - seat];
            assert!(
                linked && g.fight.link.is_none() && victim.health < hp,
                "model {model} {throw} from P{}: linked {linked}, let go {}, health {} of {hp}",
                seat + 1,
                g.fight.link.is_none(),
                victim.health
            );
        }
        let walk = |script: &str, p2: &str| {
            let mut g = Game::load(&a, [model, MODEL_71]).unwrap();
            let (pads, p2) = (parse_script(script).unwrap(), parse_script(p2).unwrap());
            let mut anims = Vec::new();
            for (k, &pad) in pads.iter().enumerate() {
                g.step([pad, p2.get(k).copied().unwrap_or_default()]);
                anims.push(g.fight.fighters[0].animation(&g.fight.data).0.to_string());
            }
            (g, anims)
        };
        let (g, _) = walk("f*30,b*60", "n*40,1,n*14,1,n*14,1,n*30");
        assert_eq!(g.fight.fighters[0].health, g.fight.fighters[0].max_health, "model {model}: walking back guards");
        let (g, _) = walk("f*30,1+3,n*200", "");
        assert!(g.fight.fighters[1].health < g.fight.fighters[1].max_health, "model {model}: a throw out of the walk");
        let (_, anims) = walk("f*12,u,n*30", "");
        assert!(anims.iter().any(|a| a == "common_313"), "model {model}: a sidestep out of the walk: {anims:?}");
    }
}

/// The extra fighters pose as in Tekken 2: their own win poses (its slots 0x19B..0x19E, Tekken 2 motions), and no
/// intro (a round starts in the stance), not their donor's.
#[test]
fn extra_fighters_win_with_their_own_poses_and_start_in_the_stance() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    for model in [900, 938].into_iter().filter(|m| index.models.iter().any(|x| x.model_record == *m)) {
        let mut g = Game::load(&a, [model, MODEL_71]).unwrap();
        let mut anim = |alias: usize| {
            let f = &mut g.fight.fighters[0];
            assert!(f.play_alias(alias), "model {model}: alias {alias:#x}");
            f.animation(&g.fight.data).0.to_string()
        };
        let stance = anim(3);
        for alias in [0, 1, 2] {
            assert_eq!(anim(alias), stance, "model {model}: intro alias {alias}");
        }
        for alias in kumite_game::bout::WIN_POSES {
            assert!(anim(alias).starts_with("t2m_"), "model {model}: win pose {alias:#x} is Tekken 2's");
        }
    }
}

/// The Tekken 2 fighters (Kazuya's, Jun's) move as Tekken 3's: a dash held on runs into the Ultimate Tackle (it had
/// stopped in a walk), a backdash held back goes on backdashing (it had cut into a walk back), and walking at an
/// opponent who stepped aside turns to face him (it had walked on askew).
#[test]
fn extra_fighters_run_into_the_tackle_backdash_and_face_as_they_walk() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    for model in [900, 938].into_iter().filter(|m| index.models.iter().any(|x| x.model_record == *m)) {
        let run = |p1: &str, p2: &str, apart: f32| {
            let mut g = load_vs_dummy(&a, [model, MODEL_71]);
            let to = g.fight.fighters[1].position;
            g.fight.fighters[0].position = to + (g.fight.fighters[0].position - to).normalize() * apart;
            let (p1, p2) = (parse_script(p1).unwrap(), parse_script(p2).unwrap());
            let mut anims = Vec::new();
            for (k, &pad) in p1.iter().enumerate() {
                g.step([pad, p2.get(k).copied().unwrap_or_default()]);
                anims.push(g.fight.fighters[0].animation(&g.fight.data).0.to_string());
            }
            (g, anims)
        };
        // (common_270: Tekken 3's Ultimate Tackle, as Law's run ends in it; common_231: the walk back)
        let (g, anims) = run("n*2,f,n,f*90", "", 4000.0);
        assert!(anims.iter().any(|x| x == "common_270") && g.fight.fighters[1].health < g.fight.fighters[1].max_health, "model {model}: the run's tackle: {anims:?}");
        let (_, anims) = run("n*2,b,n,b*40", "", 2000.0);
        assert!(!anims.iter().any(|x| x == "common_231"), "model {model}: the held backdash: {anims:?}");
        let (g, _) = run("n*70,f*40", "n*2,u,n*60", 2000.0);
        let (f, o) = (&g.fight.fighters[0], &g.fight.fighters[1]);
        let d = o.root() - f.root();
        let off = (f.yaw - d.x.atan2(d.z)).to_degrees().rem_euclid(360.0);
        assert!(off.min(360.0 - off) < 5.0, "model {model}: {off} degrees off the opponent after walking at him");
    }
}

/// The Tekken 2 fighters' heavy hits (21 or more) show a character spark and light the fighters, as Tekken 3's do:
/// their own (block +4's frames on a picture of their own, Tekken 2's light: Kazuya's and Jun's 0x80056A8C rows,
/// cyan), not their donor's (Jin's, Julia's); the Jacks' are their donor's, as in Tekken Tag's arcade game.
#[test]
fn extra_fighters_heavy_hits_show_a_character_spark_and_its_light() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let data = Vfx::new(&a).data.expect("effects.json");
    if index.models.iter().any(|m| m.model_record == 906) {
        let jack = &data.characters[&906];
        assert!(jack.sheet == 0 && data.characters.values().any(|c| !std::ptr::eq(c, jack) && c.sheet == 0 && *c.strip.cells == *jack.strip.cells), "Jack-2: its donor's spark");
    }
    for m in index.models.iter().filter(|m| [900, 938].contains(&m.model_record)) {
        let spark = data.characters.get(&m.model_record).unwrap_or_else(|| panic!("model {}: no character spark", m.model_record));
        let sheet = data.sheets.get(spark.sheet.wrapping_sub(1)).map(|s| s.0.as_str());
        assert_eq!((sheet, spark.light), (Some(format!("t2_spark_{}.png", m.model_record).as_str()), [0.0, 1.0, 1.0]), "model {}: its own spark and light", m.model_record);
        let ms = moveset(&a, &m.moveset_file);
        let heavy: Vec<usize> = (0..ms.moves.len()).filter(|&i| ms.moves[i].damage >= 21 && ms.moves[i].damage_type != 1 && ms.moves[i].anim.starts_with("t2m_")).collect();
        let mut lit = None;
        'out: for &index in heavy.iter().take(12) {
            for walk in (10..60).step_by(10) {
                let mut g = load_vs_dummy(&a, [m.model_record, MODEL_71]);
                let mut v = Vfx::new(&a);
                for pad in parse_script(&format!("f*{walk}")).unwrap() {
                    g.step([pad, Pad::default()]);
                }
                g.fight.fighters[0].play(kumite_sim::Current { bank: Bank::Own, index });
                for _ in 0..120 {
                    g.step([Pad::default(); 2]);
                    v.step(&g);
                    if g.fight.hits.iter().any(|h| h.attacker == 0 && !h.blocked && h.damage.max(h.base_damage) >= 21) {
                        lit = v.hit_light().map(|l| (l, v.slots.iter().flatten().any(|s| s.sheet == spark.sheet && *s.strip.cells == *spark.strip.cells)));
                        break 'out;
                    }
                }
            }
        }
        let ((colour, _, _), shown) = lit.unwrap_or_else(|| panic!("model {}: no heavy hit lit the fighters", m.model_record));
        assert!(colour == spark.light && shown, "model {}: the character spark and its light", m.model_record);
    }
}

/// Tekken 2 Kuma's Double Hammer (1+2) knocks its victim down as in Tekken 2 (its victim's root rises 46 mm, then
/// falls), not up into the air: it once took a Tekken 3 Kuma launcher's reaction (Paul flew 4.3 m high).
#[test]
fn tekken_2_kumas_double_hammer_knocks_down_without_a_launch() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let Some(m) = index.models.iter().find(|m| m.model_record == 930) else { return };
    let ms = moveset(&a, &m.moveset_file);
    let aliases = ms.aliases.as_ref().unwrap();
    let hammer = (0..aliases.len()).find(|&k| aliases[k].bank == Bank::Own && aliases[k].index.is_some_and(|i| ms.moves[i].anim == "t2m_071")).expect("the Double Hammer");
    // (the victim's clips after the hit, Paul's: the highest their root goes, metres)
    let paul = a.character(MODEL_71).unwrap();
    let (mut hit, mut high) = (false, 0.0f32);
    for walk in (0..60).step_by(5) {
        let mut g = load_vs_dummy(&a, [930, MODEL_71]);
        for pad in parse_script(&format!("n*2,f*{walk}")).unwrap() {
            g.step([pad, Pad::default()]);
        }
        assert!(g.fight.fighters[0].play_alias(hammer));
        for _ in 0..150 {
            g.step([Pad::default(); 2]);
            hit |= g.fight.hits.iter().any(|h| h.attacker == 0 && !h.blocked);
            if let Some(c) = paul.clip(g.fight.fighters[1].animation(&g.fight.data).0).filter(|_| hit) {
                high = paul.clips[c].translations.iter().flatten().flatten().fold(high, |h, t| h.max(t.y));
            }
        }
        if hit {
            break;
        }
    }
    assert!(hit, "the Double Hammer hits");
    assert!(high < 1.5, "the victim flew {high} m high");
}

/// Tekken 2's Hong Kong (Lei's stage, 65 here) animates its floor's lights: three CLUT animations as texture channels.
#[test]
fn the_tekken_2_hong_kong_floor_lights_animate() {
    let Some(a) = assets() else { return };
    let Ok(stage) = a.stage(65) else { return eprintln!("skipping: no Tekken 2 pack") };
    assert_eq!(stage.channels.len(), 3);
    // (#352) and they light the fighters: light 3 from above goes red to green and back with the neon (0x80070F74),
    // over the stage's light 1 (0x800709A4: 200 grey towards angles 0xB00, 0xB00)
    let stages: serde_json::Value = serde_json::from_slice(&std::fs::read(a.root.join("gamedata/stages.json")).unwrap()).unwrap();
    let hk = stages["stages"].as_array().unwrap().iter().find(|s| s["id"] == 65).unwrap();
    let l = &hk["light"];
    assert_eq!(
        (&l["fill_pulse"], &l["key_color_rgb"], &l["fill_rgb"]),
        (&serde_json::json!({"from": [255, 0, 0], "to": [0, 255, 0], "step": 17}), &serde_json::json!([200, 200, 200]), &serde_json::json!([100, 100, 100]))
    );
}

/// Tekken 2's floors lit per vertex as its floor routines colour them (0x8008364C, 0x80082E60): Yoshimitsu's stage
/// (67) a spotlight on the fighters' midpoint on 2000-unit tiles (min(0xC0, 0x7A120000 / d²)), Heihachi's (66) one
/// on each fighter (0x8000000 / d²), Lei's (65) the far fade from the depth 10000, rounded toward 0.
#[test]
fn tekken_2_floors_lit_per_vertex_as_tekken_2() {
    let Some(a) = assets() else { return };
    let Ok(stage) = a.stage(67) else { return eprintln!("skipping: no Tekken 2 pack") };
    let l = stage.floor_shading.expect("Yoshimitsu's floor light");
    let roots = [[-1000, 300], [1000, -300]];
    let (centre, s) = kumite_game::floor::shades(&l, roots, [0, -5000], |_, _| 0, false, false, None);
    assert_eq!((l.mode, l.tile, centre), (2, 2000, [0, 0]));
    // (x, z, colour): the midpoint (0, 0); 2000² → 512 → 192; (4000, 2000): 0x7A120000 / 2e7 = 102
    for (x, z, c) in [(0, 0, 192), (4000, 2000, 102), (-6000, 0, 56), (10000, 10000, 10)] {
        assert_eq!(s[((z / 2000 + 5) * 11 + x / 2000 + 5) as usize], c, "at {x}, {z}");
    }
    let l = a.stage(66).unwrap().floor_shading.expect("Heihachi's floor light");
    let (_, s) = kumite_game::floor::shades(&l, roots, [0, -5000], |_, _| 0, false, false, None);
    // (2000, 0): 0x8000000 / (1000² + 300²) + 0x8000000 / (3000² + 300²) = 123 + 14
    assert_eq!((l.mode, s[5 * 11 + 6]), (1, 137));
    let l = a.stage(65).unwrap().floor_shading.expect("Lei's floor light");
    let (_, s) = kumite_game::floor::shades(&l, roots, [0, -5000], |_, _| 0xFFFF, false, false, None);
    // (the far fade's last entry 127 x -64 / 128 = -63.5: -63)
    assert_eq!((l.mode, l.shade, l.fade_near, s[0]), (0, -64, Some(10000), 65));
}

/// Every Tekken 2 fighter's every throw (the 1+3 / 2+4 attempts and the command throws, each link of their lists:
/// front, back, the sides, a held direction's variant) against Tekken 3's Paul and another Tekken 2 fighter: on the
/// link frame the victim plays the thrower's victim move, and it loses health before it is let go. (Against another
/// Tekken 2 fighter the victim once played its own set's alias of that number, free; the command throws struck.)
#[test]
fn extra_fighters_every_throw_links_its_victim() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let mut models: Vec<(usize, String)> = Vec::new();
    for m in index.models.iter().filter(|m| m.moveset_file.starts_with("moveset_t2_")) {
        if !models.iter().any(|x| x.1 == m.moveset_file) {
            models.push((m.model_record, m.moveset_file.clone()));
        }
    }
    let (mut checked, mut failed) = (0, Vec::new());
    for (model, file) in &models {
        let ms = moveset(&a, file);
        let aliases = ms.aliases.as_ref().unwrap();
        let own = |alias: usize| aliases.get(alias).filter(|r| r.bank == Bank::Own).and_then(|r| r.index);
        // the attempts (grabs, damage type 1) and their links to Tekken 2 throws
        let mut links = Vec::new();
        for (alias, i) in (0..aliases.len()).filter_map(|k| own(k).map(|i| (k, i))) {
            let m = &ms.moves[i];
            if m.damage_type != 1 || links.iter().any(|l: &(usize, usize, u32, u32, usize)| l.1 == i) {
                continue;
            }
            for c in ms.cancels[m.cancel_start..].iter().take_while(|c| c.kind != kumite_sim::data::CancelKind::End) {
                if c.transition == kumite_sim::TRANSITION_LINK && (2..=5).contains(&c.cond) && own(c.dest).is_some_and(|t| ms.moves[t].anim.starts_with("t2")) {
                    links.push((alias, i, c.cond, c.cmd, c.dest));
                }
            }
        }
        let other = if *model == 900 { 938 } else { 900 };
        for (k, &(attempt, _, cond, cmd, thrower)) in links.iter().enumerate() {
            let (opp, seat) = [(MODEL_71, 0), (other, 1), (MODEL_71, 1), (other, 0)][k % 4];
            // (Tekken 3's throw codes: 2 front, 3 back, 4 / 5 the sides)
            let turns: &[f32] = match cond {
                2 => &[0.0],
                3 => &[std::f32::consts::PI],
                _ => &[std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2],
            };
            // a held direction picks a variant (the pad's: P2 faces left)
            let mut dirs = ["d/b", "d", "d/f", "b", "n", "f", "u/b", "u", "u/f"];
            if seat == 1 {
                dirs = ["d/f", "d", "d/b", "f", "n", "b", "u/f", "u", "u/b"];
            }
            let dir = (5..14).find(|b| cmd >> b & 1 != 0).map_or("n", |b| dirs[b - 5]);
            let mut outcome = String::from("no link");
            for &turn in turns {
                let mut g = Game::load(&a, if seat == 0 { [*model, opp] } else { [opp, *model] }).unwrap();
                let v = 1 - seat;
                g.fight.fighters[v].guard_input = false;
                let to = g.fight.fighters[v].position;
                g.fight.fighters[seat].position = to + (g.fight.fighters[seat].position - to).normalize() * 800.0;
                let f = &mut g.fight.fighters[v];
                (f.yaw, f.root_yaw) = (f.yaw + turn, f.root_yaw + turn);
                let hp = g.fight.fighters[v].health;
                g.step([Pad::default(); 2]);
                assert!(g.fight.fighters[seat].play_alias(attempt));
                let mut pads = [Pad::default(); 2];
                pads[seat] = parse_script(dir).unwrap()[0];
                let (mut linked, mut victim) = (false, None);
                for _ in 0..400 {
                    g.step(pads);
                    if !linked && g.fight.link.is_some() {
                        linked = true;
                        let (t, vf, gd) = (&g.fight.fighters[seat], &g.fight.fighters[v], &g.fight.data);
                        if t.current.index != own(thrower).unwrap() {
                            break;
                        }
                        let entry = gd.reactions.throw_victims.entries[ms.moves[t.current.index].reaction.index];
                        let want = kumite_sim::Current { bank: Bank::Partner, index: own(entry).unwrap() };
                        victim = Some(vf.current == want);
                    }
                    if linked && g.fight.link.is_none() {
                        break;
                    }
                }
                let hurt = g.fight.fighters[v].health < hp;
                outcome = format!("victim move {victim:?}, hurt {hurt}, let go {}", g.fight.link.is_none());
                if victim == Some(true) && hurt && g.fight.link.is_none() {
                    break;
                }
            }
            checked += 1;
            if !outcome.starts_with("victim move Some(true), hurt true, let go true") {
                failed.push(format!("{file} alias {attempt:#x} cond {cond} {dir} (P{} vs {opp}): {outcome}", seat + 1));
            }
        }
    }
    eprintln!("{checked} throws checked");
    assert!(failed.is_empty(), "{} of {checked}:\n{}", failed.len(), failed.join("\n"));
}

/// An extra level's walls hold the fighters: walking back stops at the wall (a blocked column 3 m behind
/// P1 here), and the arena's own walk grid keeps its stage-40 fight spot free.
#[test]
fn arena_walls_stop_the_fighters() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    // a 40 x 40 m grid, cells of 0.5 m, blocked for x < -3 m
    let (cell, n) = (0.5f32, 80usize);
    let row: Vec<u8> = (0..n.div_ceil(8)).map(|b| (0..8).fold(0u8, |acc, k| acc | (u8::from(-20.0 + (b * 8 + k) as f32 * cell < -3.0) << k))).collect();
    g.fight.walls = Some(std::sync::Arc::new(kumite_sim::Walls { origin: [-20.0, -20.0], cell, size: [n, n], rows: vec![row; n] }));
    for pad in parse_script("b*600").unwrap() {
        g.step([pad, Pad::default()]);
    }
    let x = g.fight.fighters[0].root().x;
    assert!((-3000.0..-2000.0).contains(&x), "stopped at {x}");
    // the next round keeps them
    g.reset_round();
    assert!(g.fight.walls.is_some());
    // the installed level: its grid frees the fight spot and the start marks
    if let Ok(st) = kumite_assets::Stage::load(&a.root.join("stages/stage_40.glb")) {
        let w = st.walls.expect("walk grid");
        let w = kumite_sim::Walls { origin: w.origin, cell: w.cell, size: w.size, rows: w.rows };
        for x in [-1000.0, 0.0, 1000.0] {
            assert!(!w.blocked(glam::Vec3::new(x, 0.0, 0.0)), "{x}");
        }
        assert!(w.blocked(glam::Vec3::new(0.0, 0.0, 100_000.0)));
        assert!(st.extra_level.as_deref().is_some_and(|n| !n.is_empty()), "the level's name");
        assert!(st.filtered.iter().all(|f| *f));
    }
}

/// After a K.O. the winner keeps control (it can still hit the falling loser, as in the original); the loser's pad
/// does nothing.
#[test]
fn the_winner_can_still_attack_after_the_ko() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    for _ in 0..10 {
        g.step([Pad::default(); 2]);
    }
    g.fight.state = RoundState::Ko { winner: 0 };
    let before = [g.fight.fighters[0].current, g.fight.fighters[1].current];
    let jab = parse_script("1").unwrap()[0];
    g.step([jab, jab]);
    for _ in 0..3 {
        g.step([Pad::default(); 2]);
    }
    assert_ne!(g.fight.fighters[0].current, before[0], "the winner's jab");
    assert_eq!(g.fight.fighters[1].current, before[1], "the loser stands");
}

/// With no one to fight (Force's soldiers all down) the player turns to the idle target: the way on.
#[test]
fn with_no_one_left_the_player_faces_the_way_on() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    g.fight.fighters[1].inactive = true;
    g.fight.fighters[1].position = glam::Vec3::new(-5000.0, 0.0, 0.0);
    let f = &mut g.fight.fighters[0];
    (f.yaw, f.root_yaw) = (-std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2);
    g.fight.idle_target = Some(glam::Vec3::new(100_000.0, 0.0, 0.0));
    for _ in 0..20 {
        g.step([Pad::default(); 2]);
    }
    let yaw = g.fight.fighters[0].yaw.rem_euclid(std::f32::consts::TAU);
    assert!((yaw - std::f32::consts::FRAC_PI_2).abs() < 0.2, "turned to +x: yaw {yaw}");
    // walking to +x on the screen (this test's fight camera may have +x on the left) takes it on
    let x0 = g.fight.fighters[0].root().x;
    let on = if g.fight.screen_right.x > 0.0 { "f" } else { "b" };
    for pad in parse_script(&format!("{on}*60,n*20")).unwrap() {
        g.step([pad, Pad::default()]);
    }
    assert!(g.fight.fighters[0].root().x > x0 + 300.0, "walked on to +x: {} -> {}", x0, g.fight.fighters[0].root().x);
    assert!(g.fight.facing_right(0) == (g.fight.screen_right.x > 0.0), "forward on the pad is the way on");
}

/// Forward is toward the opponent on the screen (0x80046234: the sides are the pelvises' screen places, +0x1278):
/// with the opponent got past P1's back, P1's forward is the pad's left.
#[test]
fn forward_follows_the_opponent_on_the_screen() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    for _ in 0..5 {
        g.step([Pad::default(); 2]);
    }
    assert!(g.fight.facing_right(0) && !g.fight.facing_right(1));
    // the opponent behind P1's back
    g.fight.fighters[1].position = g.fight.fighters[0].position - glam::Vec3::new(800.0, 0.0, 0.0);
    g.step([Pad::default(); 2]);
    g.step([Pad::default(); 2]);
    assert!(!g.fight.facing_right(0) && g.fight.facing_right(1), "sides follow the screen");
}

/// The pads' vibration from a fight (0x800759D4): a jab that lands shakes the victim's small motor (pattern
/// 0x11) and the attacker's both (0x05: large 207 first); the K.O. the loser's (0x16: large 143) and the winner's
/// (0x0B: large 255).
#[test]
fn hits_and_the_ko_rumble_both_pads() {
    let Some(a) = assets() else { return };
    let data = kumite_game::rumble::RumbleData::load(&a);
    assert!(data.is_some(), "rumble.json");
    let mut r = kumite_game::rumble::Rumble::new(data);
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_71]);
    let step = |g: &mut Game, r: &mut kumite_game::rumble::Rumble, pad: Pad| {
        g.step([pad, Pad::default()]);
        let f = &g.fight;
        r.fight(f, &f.data, &[(&f.fighters[0], 0, 1), (&f.fighters[1], 1, 0)]);
        r.tick()
    };
    let mut first_hit = None;
    for pad in parse_script("f*40,n*4,1,n*30").unwrap() {
        let out = step(&mut g, &mut r, pad);
        if first_hit.is_none() && !g.fight.hits.is_empty() {
            first_hit = Some(out);
        }
    }
    let out = first_hit.expect("the jab lands");
    assert_eq!(out[0], (0.75, 207), "attacker: pattern 0x05 (small 0x3F: 6 ticks of 8)");
    assert_eq!(out[1], (1.0, 0), "victim: pattern 0x11, small motor only (0xFF)");
    // the K.O.
    g.fight.fighters[1].health = ONE;
    let mut script = String::new();
    for _ in 0..10 {
        script.push_str("f*40,n*4,1,n*30,");
    }
    let mut ko = None;
    for pad in parse_script(script.trim_end_matches(',')).unwrap() {
        let out = step(&mut g, &mut r, pad);
        if ko.is_none() && g.fight.fighters[1].health <= 0 {
            ko = Some(out);
            break;
        }
    }
    let out = ko.expect("a K.O.");
    assert_eq!(out[1].1, 143, "loser: pattern 0x16");
    assert_eq!(out[0].1, 255, "winner: pattern 0x0B");
}

/// After character 0's throw over the shoulder (1+3, motion_123) character 1 lies on character 0's other side: the pad's direction
/// toward character 1 on the screen is character 0's forward (0x80046234), and the camera does not swing round to put character 0 back on
/// the left (its framing axis follows the screen order).
#[test]
fn after_a_throw_over_the_shoulder_forward_is_toward_the_opponent() {
    let Some(a) = assets() else { return };
    let mut g = load_vs_dummy(&a, [MODEL_71, MODEL_79]);
    for pad in parse_script("f*45,n*2,1+3,n*150").unwrap() {
        g.step([pad, Pad::default()]);
    }
    let on_right = |g: &Game, i: usize| g.fight.fighters[i].side > g.fight.fighters[1 - i].side;
    assert!(on_right(&g, 0), "Character 0 now right of character 1 on the screen");
    assert!(!g.fight.facing_right(0), "Character 0's forward is the pad's left");
    // walking forward (the pad's left) brings character 0 to character 1
    let gap = |g: &Game| (g.fight.fighters[0].root() - g.fight.fighters[1].root()).length();
    let before = gap(&g);
    for _ in 0..40 {
        g.step([Pad { left: true, ..Pad::default() }, Pad::default()]);
    }
    assert!(gap(&g) < before, "closer: {before} -> {}", gap(&g));
}

/// The original's own voices (0x80041600 / 0x80041734 / 0x80040F0C): struck cleanly, a fighter groans (its row's hurt
/// list); attacking, now and then it shouts (the attack list, 1 in 4); K.O.'d, it screams (category 2).
#[test]
fn fighters_groan_shout_and_scream() {
    let Some(a) = assets() else { return };
    let mut script = String::from("f*40");
    for _ in 0..12 {
        script.push_str(",f*20,n*4,1,n*30");
    }
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_71]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = false;
    let mut state = kumite_game::sound::SoundState::default();
    let mut voices = 0;
    let mut ko = false;
    for pad in parse_script(&script).unwrap() {
        if b.game.fight.fighters[1].health <= 20 * ONE && !ko {
            b.game.fight.fighters[1].health = 2 * ONE;
        }
        b.step([pad, Pad::default()]);
        let out: Vec<_> = s.step(&b, &mut state, ["m071", "m071"], [0, 0]).into_iter().filter(|x| !x.file.as_os_str().is_empty()).collect();
        voices += out.iter().filter(|x| x.file.parent().unwrap().ends_with("m071")).count();
        if b.game.fight.fighters[1].health <= 0 && !ko {
            ko = true;
            assert!(out.iter().any(|x| x.file.parent().unwrap().ends_with("m071")), "a K.O. scream: {out:?}");
        }
    }
    assert!(voices >= 3, "groans and shouts: {voices}");
}

/// An extra fighter's attack sounds are its own (0x80073390 / 0x800733B0): model 935's f+2 swings with its bank's
/// sound 9 on the first active frame and lands with its sound 0.
#[test]
fn an_extra_fighter_swings_and_lands_with_its_own_sounds() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    // (the extra fighters only when converted)
    if !a.root.join("audio/sfx/m935").exists() {
        return;
    }
    // (its voice row: roster.json's)
    let roster: serde_json::Value = serde_json::from_slice(&std::fs::read(a.root.join("gamedata/roster.json")).unwrap()).unwrap();
    let row = roster["selections"]["entries"].as_array().unwrap().iter().find(|e| e["model_record"] == 935).unwrap()["voice_row"].as_u64().unwrap() as usize;
    let mut b = Bout::new(Game::load(&a, [935, MODEL_71]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = false;
    let mut state = kumite_game::sound::SoundState::default();
    let mut heard = Vec::new();
    for pad in parse_script("f*40,n*4,f+2,n*40").unwrap() {
        b.step([pad, Pad::default()]);
        for x in s.step(&b, &mut state, ["m935", "m071"], [row, 0]).into_iter().filter(|x| !x.file.as_os_str().is_empty()) {
            heard.push(x.file.strip_prefix(a.root.join("audio/sfx")).unwrap().display().to_string());
        }
    }
    assert!(heard.iter().any(|f| f == "m935/s09.wav"), "the swing: {heard:?}");
    assert!(heard.iter().any(|f| f == "m935/s00.wav"), "the hit: {heard:?}");
}

/// SePlay names a program's tone by its index (SsUtKeyOnV 0x800885D8), not by key range: system code 0x6198
/// (program 1, tone 8) is sample 24, which the key range would have taken for 23.
#[test]
fn sounds_pick_the_programs_tone_by_index() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let f = s.file(0x6198, "").expect("a sample");
    assert!(f.ends_with("sys/24.wav"), "{}", f.display());
}

/// The K.O. sound plays once with or without impact entries (0x80040EA0: 0x7044 an arm, 0x7048 a leg): a throw's
/// K.O. sounds too.
#[test]
fn a_throws_ko_has_its_ko_sound() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    let code = |i: usize| table["sfx_table"]["codes"][i].as_u64().unwrap() as u16;
    let ko: Vec<std::path::PathBuf> = [0x44, 0x48].iter().filter_map(|&i| s.file(code(i), "m071").map(|p| p.to_path_buf())).collect();
    let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_79]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = false;
    b.game.fight.fighters[1].health = ONE;
    let mut state = kumite_game::sound::SoundState::default();
    let mut heard = false;
    for pad in parse_script("f*45,n*2,1+3,n*150").unwrap() {
        b.step([pad, Pad::default()]);
        let out = s.step(&b, &mut state, ["m071", "m079"], [0, 1]);
        heard |= out.iter().any(|x| ko.contains(&x.file));
    }
    assert!(b.game.fight.fighters[1].health <= 0, "the throw K.O.s");
    assert!(heard, "the K.O. sound");
}

/// A wooden character 15 (picked with down held, 0x800954A8): a clean hit on it sounds one of five wood knocks
/// (0x80041C40: sound-list entries 0x9A..0x9E) instead of the impact.
#[test]
fn a_wooden_fighter_knocks_as_wood() {
    let Some(a) = assets() else { return };
    let s = kumite_game::sound::SoundData::load(&a).unwrap();
    let table: serde_json::Value = kumite_sim::data::load(&a.root.join("gamedata/sound.json")).unwrap();
    const MODEL_191: usize = 191;
    let bank = format!("m{MODEL_191:03}");
    let wood: Vec<std::path::PathBuf> = (0x9A..=0x9E).filter_map(|i| s.file(table["sfx_table"]["codes"][i].as_u64().unwrap() as u16, &bank).map(|p| p.to_path_buf())).collect();
    assert!(!wood.is_empty());
    let mut b = Bout::new(Game::load(&a, [MODEL_71, MODEL_191]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false).free_fight();
    b.game.fight.fighters[1].guard_input = false;
    let mut state = kumite_game::sound::SoundState { wooden: vec![false, true], ..Default::default() };
    let mut heard = false;
    for pad in parse_script("f*40,n*4,1,n*30").unwrap() {
        b.step([pad, Pad::default()]);
        heard |= s.step(&b, &mut state, ["m071", &bank], [0, 16]).iter().any(|x| wood.contains(&x.file));
    }
    assert!(heard, "a wood knock");
}

/// Character 15 copies (0x8004F2DC): every round it has one of fifteen fighters' movesets, never its own, each move's
/// clip on its own skeleton; its stick (`bone_21`) is drawn only as the sword fighter (0x8003615C: moveset 4).
#[test]
fn the_copying_character_takes_a_fighter_each_round() {
    let Some(a) = assets() else { return };
    const MODEL_191: usize = 191;
    let mut game = Game::load(&a, [MODEL_191, MODEL_71]).unwrap();
    let own_nodes = game.bodies[0].character.nodes.len();
    let stick = game.bodies[0].character.nodes.iter().position(|n| n.name == "bone_21").expect("the stick");
    assert_eq!(game.fight.fighters[0].moveset.moveset_id, Some(9), "the setup's fighter before the first round");
    assert!(game.copiers[0].is_some() && game.copiers[1].is_none());
    let pool = game.copiers[0].as_ref().unwrap().pool.clone();
    assert_eq!(pool.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16]);
    for (k, &(id, _)) in pool.iter().enumerate() {
        game.copy_as(0, k);
        game.reset_round();
        let (f, body) = (&game.fight.fighters[0], &game.bodies[0]);
        assert_eq!((f.moveset.moveset_id, f.character, body.model_record), (Some(id), Some(15), MODEL_191));
        assert_eq!(body.character.nodes.len(), own_nodes);
        for m in &f.moveset.moves {
            assert!(m.anim.is_empty() || !m.anim.starts_with("motion_") || body.character.clip(&m.anim).is_some(), "moveset {id}: no clip {}", m.anim);
        }
        let (pose, _) = game.pose(0);
        assert!(pose.iter().all(|m| m.is_finite()));
        let shown = pose[stick].x_axis.length() > 0.5;
        assert_eq!(shown, id == 4, "moveset {id}: the stick");
    }
    // a bout draws for every round, the same from the same start
    let picks = || {
        let mut b = Bout::new(Game::load(&a, [MODEL_191, MODEL_191]).unwrap(), kumite_game::ai_data(&a).unwrap(), 2, false);
        b.step([Pad::default(); 2]);
        [0, 1].map(|i| b.game.fight.fighters[i].moveset.moveset_id)
    };
    let first = picks();
    assert!(first.iter().all(|id| id.is_some_and(|id| pool.iter().any(|p| p.0 == id))), "{first:?}");
    assert_eq!(first, picks());
}

/// A huge count is an error, not terabytes asked for (found by fuzzing).
#[test]
fn a_script_too_long_is_an_error() {
    assert!(parse_script("f*99999999999").is_err());
    assert!(parse_script(&format!("n*{},f", kumite_game::MAX_SCRIPT_FRAMES)).is_err());
    assert_eq!(parse_script(&format!("n*{}", kumite_game::MAX_SCRIPT_FRAMES)).map(|p| p.len()).ok(), Some(kumite_game::MAX_SCRIPT_FRAMES));
}

#[test]
fn a_move_reference_past_the_moves_is_a_load_error() {
    let Some(a) = assets() else { return };
    let dir = a.root.join("gamedata/movesets");
    let common = kumite_sim::data::load::<Moveset>(&dir.join("common.json")).unwrap().moves.len();
    let mut checked = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let path = e.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with("moveset_") {
            kumite_sim::data::load::<Moveset>(&path).unwrap().check(common).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
            checked += 1;
        }
    }
    assert!(checked > 0);
    let ms: Moveset = kumite_sim::data::load(&dir.join("moveset_00.json")).unwrap();
    let broken = |bank: Bank, index: usize| {
        let mut ms = ms.clone();
        let r = ms.aliases.as_mut().unwrap().iter_mut().find(|r| r.bank == bank).unwrap();
        r.index = Some(index);
        ms.check(common).is_err()
    };
    assert!(broken(Bank::Own, ms.moves.len()) && !broken(Bank::Own, ms.moves.len() - 1));
    assert!(broken(Bank::Common, common) && !broken(Bank::Common, common - 1));
    let mut empty = ms.clone();
    empty.moves.clear();
    assert!(empty.check(common).is_err());
}

/// The rules the code keeps for particular moves and Ball's sounds, read from the conversion, are the original's
/// (0x80044310, 0x8002EE94, record 8's 0x800B068C / 0x800B16F4 and its SePlay calls).
#[test]
fn the_rules_of_particular_moves_are_the_originals() {
    let Some(a) = assets() else { return };
    let g = Game::load(&a, [MODEL_71, MODEL_79]).expect("load fight");
    let (m, b) = (&g.fight.data.moves, &g.fight.data.ball);
    assert_eq!(m.long_hitstop, Some((0x898, 30)));
    let spikes: Vec<_> = m.air_spikes.iter().map(|s| (s.moveset, s.alias, s.unless_queued.clone())).collect();
    assert_eq!(spikes, [(9, 0x241, vec![]), (16, 0x14A, vec![0x848, 0x849])]);
    let pushes: Vec<_> = b.pushes.iter().map(|p| (p.aliases.clone(), p.push, p.frames, p.cancel)).collect();
    assert_eq!(pushes, [(vec![0x18, 0x1A], 30.0, [3, 9], 0), (vec![0x1E, 0x20], 150.0, [5, 12], 18), (vec![0x1F, 0x21], 0.0, [0, 0], 18)]);
    assert_eq!((b.end(0x1E), b.end(0x21), b.end(0x18)), (Some(18), Some(18), None));
    assert_eq!(b.self_charge, Some((4, 0x181)));
    let s = &b.sounds;
    assert_eq!([s.serve, s.drop, s.bounce, s.pop, s.smash, s.hit[0], s.hit[1], s.guarded, s.bump], [0x4CE8, 0x4CE9, 0x4E6E, 0x7082, 0x4DAF, 0x4DAF, 0x4E6D, 0x7043, 0x704E]);
}

/// Tekken 2's King (model 910): over a clip change his tail goes over to the new clip's swing on his hips, not where
/// the last clip's hips were (the body snaps; before, the tail was blended in the body's space and hung in the air).
#[test]
fn a_tekken_2_tail_stays_on_the_hips_over_a_clip_change() {
    let Some(a) = assets() else { return };
    let Ok(g) = Game::load(&a, [910, MODEL_71]) else { return eprintln!("the Tekken 2 pack is not there: skipped") };
    let c = &g.bodies[0].character;
    let node = |name: &str| c.nodes.iter().position(|n| n.name == name).unwrap();
    let (pelvis, tail) = (node("pelvis"), node("chain0_0"));
    let at = |clip: usize, frame: usize| c.pose(clip, frame, true);
    let end = at(0, c.clips[0].frames.saturating_sub(1));
    // the clip whose first pose has the hips farthest from the stance's last
    let moved = |clip: usize| at(clip, 0)[pelvis].w_axis.distance(end[pelvis].w_axis);
    let b = (1..c.clips.len()).max_by(|&x, &y| moved(x).total_cmp(&moved(y))).unwrap();
    assert!(moved(b) > 0.3, "the hips move between the clips");
    let mut blend = kumite_game::SecondaryBlend::default();
    blend.apply(c, Some((0, false)), 1, &mut end.clone());
    for f in 0..kumite_game::SECONDARY_BLEND as usize {
        let mut p = at(b, f);
        blend.apply(c, Some((b, false)), 2 + f as u64, &mut p);
        let off = p[tail].w_axis.distance(at(b, f)[tail].w_axis);
        assert!(off < 0.01, "frame {f}: the tail's root {off} m off the hips");
    }
}

/// Tekken 2's Roger (model 944): through the K.O. replay his tail swings with the replay's clips, not held where the
/// fight left it (#437: the app's go-over between clips ran on the fight's frame, which stands from the K.O. on, so
/// one started by the K.O. never ended). The go-over runs on the bout's frames, the clock the swaying nodes take.
#[test]
fn a_tekken_2_tail_swings_through_the_ko_replay() {
    let Some(a) = assets() else { return };
    let Ok(g) = Game::load(&a, [944, MODEL_71]) else { return eprintln!("the Tekken 2 pack is not there: skipped") };
    let tail = g.bodies[0].character.nodes.iter().position(|n| n.name == "chain0_0").unwrap();
    let mut b = bout(&a, [944, MODEL_71], [Some((2, 9)), Some((2, 9))], false);
    // (each clock's blend: the bout's frames, the fight's; the frames past a go-over the tail is held off its clip)
    let mut blends = [kumite_game::SecondaryBlend::default(), kumite_game::SecondaryBlend::default()];
    let (mut held, mut replayed, mut since) = ([0; 2], 0, 0);
    let mut clip = None;
    for _ in 0..60 * 60 * 20 {
        b.step([Pad::default(); 2]);
        let shown = b.game.shown_clip(0);
        since = if shown == clip { since + 1 } else { 0 };
        clip = shown;
        let (raw, _) = b.game.pose(0);
        for (k, clock) in [b.frames, b.game.fight.frame].into_iter().enumerate() {
            let mut p = raw.clone();
            blends[k].apply(&b.game.bodies[0].character, shown, clock, &mut p);
            if matches!(b.phase, Phase::Replay { .. }) && since > kumite_game::SECONDARY_BLEND {
                held[k] += usize::from(p[tail].w_axis.distance(raw[tail].w_axis) > 0.01);
            }
        }
        replayed += usize::from(matches!(b.phase, Phase::Replay { .. }));
        if replayed > 0 && matches!(b.phase, Phase::Result { .. }) {
            break;
        }
    }
    eprintln!("replay frames {replayed}, held off its clip: bout's clock {}, fight's {}", held[0], held[1]);
    assert!(replayed > 100 && held[0] == 0, "the tail held off its clip in the replay ({held:?} of {replayed})");
}

/// Tekken 2's P.Jack (model 922): his flight win pose (slot 0x19B, Tekken 3's 0xD67) raises the dust at his feet as he
/// takes off, Tekken 2's timed property op 5 at bones 14 and 17 every 10 frames from frame 155 (#413: the win poses
/// kept none of their properties; ok_tekken2_converter INSTALL 15).
#[test]
fn p_jacks_flight_win_pose_raises_dust_at_his_feet() {
    let Some(a) = assets() else { return };
    let Ok(mut g) = Game::load(&a, [922, MODEL_71]) else { return eprintln!("the Tekken 2 pack is not there: skipped") };
    let data = Vfx::new(&a).data.expect("effects.json");
    let mut v = Vfx::new(&a);
    assert!(g.fight.fighters[0].play_alias(kumite_game::bout::WIN_POSES[0]));
    let mut puffs = Vec::new();
    for f in 1..=240 {
        g.step([Pad::default(); 2]);
        v.step(&g);
        if v.slots.iter().flatten().any(|s| s.age == 1 && *s.strip.cells == *data.dust.cells) {
            puffs.push(f);
        }
    }
    assert!(puffs.len() >= 8 && puffs.iter().all(|&f| f >= 150), "the dust's frames: {puffs:?}");
}

/// Tekken 2's Devil (model 934): his first win pose (slot 0x19B, Tekken 3's 0xD67) fires the beam from his head, its
/// active frames 118-250 after the first (0x8007570C): 200 a frame straight up for 9 frames, then swaying, fading as
/// it goes (#411: no beam; ok_tekken2_converter INSTALL 17).
#[test]
fn devils_win_pose_fires_the_beam_from_his_head() {
    let Some(a) = assets() else { return };
    let Ok(mut g) = Game::load(&a, [934, MODEL_71]) else { return eprintln!("the Tekken 2 pack is not there: skipped") };
    let mut v = Vfx::new(&a);
    assert!(g.fight.fighters[0].play_alias(kumite_game::bout::WIN_POSES[0]));
    let mut beams = Vec::new();
    for _ in 0..260 {
        g.step([Pad::default(); 2]);
        v.step(&g);
        let f = &g.fight.fighters[0];
        beams.extend(v.ribbons.iter().map(|r| (f.frame, (r.to - r.from) * 1000.0, r.level)));
    }
    let frames: Vec<u32> = beams.iter().map(|b| b.0).collect();
    assert_eq!(frames, (119..=250).collect::<Vec<_>>(), "the beam's frames");
    assert_eq!(beams[0].1.y.round(), 200.0, "its first frame");
    assert!(beams[8..].iter().all(|b| b.1.y.round() == 1800.0), "9 frames up, then as long");
    assert!(beams[20].1.x != 0.0 || beams[20].1.z != 0.0, "swaying from its 10th frame");
    assert!(beams[0].2 > 0.99 && beams[131].2 < 0.2, "fading: {} .. {}", beams[0].2, beams[131].2);
}

/// Nina's f+1+2 knocks Paul back into common_189, an airborne state with a jump window (1..33) and no ground impact of
/// its own: its last frame lands with the juggle landing's dust (0x8004033C -> 0x80040880), as the PS1 does
/// (PCSX-Redux: 0x8004AC84 on P2's reaction frame 33).
#[test]
fn a_knockback_raises_dust_where_it_lands() {
    let Some(a) = assets() else { return };
    let index = moveset(&a, "moveset_05.json").moves.iter().position(|m| m.anim == "motion_070").unwrap();
    let mut g = load_vs_dummy(&a, [111, MODEL_71]);
    let mut v = Vfx::new(&a);
    for pad in parse_script("f*10").unwrap() {
        g.step([pad, Pad::default()]);
    }
    g.fight.fighters[0].play(kumite_sim::Current { bank: Bank::Own, index });
    let mut dust = None;
    for _ in 0..120 {
        g.step([Pad::default(); 2]);
        v.step(&g);
        let f = &g.fight.fighters[1];
        if dust.is_none() && v.grounds.iter().flatten().count() > 0 {
            dust = Some((f.current_move(&g.fight.data).anim.clone(), f.frame, f.landing));
        }
    }
    assert_eq!(dust, Some(("common_189".to_string(), 33, 1)), "the knockback lands with dust and the landing sound");
}

/// The Tekken 2 fighters' b / n / f+3+4 (#424): Tekken 2's shared list has them under cond 0x35 (+0xBC == 0, a
/// timer that is 0 but after a few moves), which the install had left out, so they played other moves. Jun's three
/// are one Tekken 2 move (they were her 4); P.Jack's n+3+4 is the Giant Foot Stomp, unblockable, its 3+4, 3+4
/// going on into the next two (60 each).
#[test]
fn extra_fighters_3_4_plays_their_tekken_2_move() {
    let Some(a) = assets() else { return };
    if !a.root.join("gamedata/movesets/moveset_t2_pjack.json").exists() {
        return eprintln!("the Tekken 2 pack is not there: skipped");
    }
    // the moves the script went through: (anim, damage, attack level)
    let play = |model: usize, script: &str| {
        let mut g = load_vs_dummy(&a, [model, MODEL_71]);
        let mut seen: Vec<(String, i32, u32)> = Vec::new();
        for pad in parse_script(script).unwrap() {
            g.step([pad, Pad::default()]);
            let m = g.fight.fighters[0].current_move(&g.fight.data);
            if seen.last().is_none_or(|s| s.0 != m.anim) {
                seen.push((m.anim.clone(), m.damage, m.attack_mask.level));
            }
        }
        seen.into_iter().skip(1).collect::<Vec<_>>()
    };
    let jun: Vec<_> = ["b", "n", "f"].map(|d| play(938, &format!("n*20,{d}+3+4,n*20")).first().cloned()).into();
    // (Tekken 2's move 208; it had been her 4, t2m_118)
    assert!(jun.iter().all(|m| m.as_ref().is_some_and(|m| m.0 == "t2m_126")), "Jun's b / n / f+3+4: {jun:?}");
    let stomps = play(922, "n*20,3+4,n*70,3+4,n*28,3+4,n*90");
    let anims: std::collections::BTreeSet<_> = stomps.iter().take(3).map(|m| m.0.as_str()).collect();
    assert!(anims.len() == 3 && anims.iter().all(|a| a.starts_with("t2m_")), "P.Jack's three stomps: {stomps:?}");
    assert!(stomps.iter().take(3).all(|m| (m.1, m.2) == (60, 6)), "P.Jack's stomps: 60, unblockable: {stomps:?}");
}

/// Tekken 2 Lei looks back (#402): his 3,3 and 3,4 end turned away, and Tekken 2 goes on at their END to the moves
/// that turn him round (slots 1692 / 1686: own moves 256 / 244), not straight to the stance.
#[test]
fn extra_fighters_lei_turns_round_after_3_3_and_3_4() {
    let Some(a) = assets() else { return };
    if !a.root.join("gamedata/movesets/moveset_t2_lei.json").exists() {
        return eprintln!("the Tekken 2 pack is not there: skipped");
    }
    for (script, kick, turn) in [("n*20,3,n*6,3,n*90", "t2m_148", "t2m_149"), ("n*20,3,n*2,4,n*90", "t2m_138", "t2m_139")] {
        let mut g = load_vs_dummy(&a, [936, MODEL_71]);
        let mut seen: Vec<String> = Vec::new();
        for pad in parse_script(script).unwrap() {
            g.step([pad, Pad::default()]);
            let m = &g.fight.fighters[0].current_move(&g.fight.data).anim;
            if seen.last() != Some(m) {
                seen.push(m.clone());
            }
        }
        let k = seen.iter().position(|m| m == kick).unwrap_or_else(|| panic!("{script}: no {kick}: {seen:?}"));
        assert_eq!(seen.get(k + 1).map(String::as_str), Some(turn), "{script}: {seen:?}");
    }
}

/// P.Jack's Giant Foot Stomp comes down as Tekken 3's Gun Jack's (#424): the same move (133 frames, active 94-100, air
/// 40-100), entered in Tekken 2 by links 0x12 / 0x13, which only track (0x80069BCC / 0x80069C50; the jump toward the
/// opponent, 0x80064180, is links 0x15..0x18's), so it goes as far as its motion. From the round's start (2000 apart)
/// it flies over the opponent and strikes him from behind, as Gun Jack does on the PS1 (PCSX-Redux: 254 past him at
/// the hit); 400 nearer it misses behind him, 400 farther it strikes in front.
#[test]
fn extra_fighters_stomp_lands_as_gun_jacks() {
    let Some(a) = assets() else { return };
    if !a.root.join("gamedata/movesets/moveset_t2_pjack.json").exists() {
        return eprintln!("the Tekken 2 pack is not there: skipped");
    }
    // (how far past the opponent the stomp came down on him, the step before the hit: positive behind him)
    let past = |model: usize, gap: f32| {
        let mut g = load_vs_dummy(&a, [model, MODEL_71]);
        g.fight.fighters[1].position.x += gap;
        let hp = g.fight.fighters[1].health;
        for pad in parse_script("n*20,3+4,n*130").unwrap() {
            let d = g.fight.fighters[0].root().x - g.fight.fighters[1].root().x;
            g.step([pad, Pad::default()]);
            if g.fight.fighters[1].health < hp {
                return Some(d);
            }
        }
        None
    };
    for (gap, behind) in [(-400.0, None), (0.0, Some(true)), (400.0, Some(false))] {
        let (p, j) = (past(922, gap), past(207, gap));
        let side = |x: Option<f32>| x.map(|x| x > 0.0);
        assert!(side(p) == behind && side(j) == behind, "{gap}: P.Jack {p:?}, Gun Jack {j:?}");
    }
}

/// Angel and Alex play Devil's and Roger's Tekken 2 moves (#378: one set on the disc, its character gates testing the
/// select slot, 0x800949B8; Angel had 86 of Devil's 103, Alex 116 of Roger's 118): the same moves and commands, only
/// their voices, strike paths and throw victims their own.
#[test]
fn second_slot_costumes_play_the_first_ones_moves() {
    let Some(a) = assets() else { return };
    if !a.root.join("gamedata/movesets/moveset_t2_angel.json").exists() {
        return eprintln!("the Tekken 2 pack is not there: skipped");
    }
    for (first, second) in [("devil", "angel"), ("roger", "alex")] {
        let (f, s) = (moveset(&a, &format!("moveset_t2_{first}.json")), moveset(&a, &format!("moveset_t2_{second}.json")));
        let anims = |m: &Moveset| m.moves.iter().map(|m| m.anim.clone()).collect::<Vec<_>>();
        assert_eq!(anims(&f), anims(&s), "{second}'s moves are {first}'s");
        let cancels = |m: &Moveset| m.cancels.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>();
        assert_eq!(cancels(&f), cancels(&s), "{second}'s commands are {first}'s");
    }
}

/// The Tekken 2 fighters play none of their Tekken 3 donor's own moves (#302: Ganryu, on King's system, did King's
/// chain throws): no button of any list (the set's, the common set's, the shared ones) enters a donor move (the set's
/// moves before its first Tekken 2 one) playing one of the donor's own motions, and no throw links into the donor's own
/// throws; the victims' moves stay. Standing up out of a crouch, f+1 is Tekken 2's (it was the donor's).
#[test]
fn extra_fighters_play_no_move_of_their_donor() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let Some(g) = index.models.iter().find(|m| m.moveset_file == "moveset_t2_ganryu.json").map(|m| Game::load(&a, [m.model_record, MODEL_71]).unwrap()) else { return };
    let gd = &g.fight.data;
    // (where the common moves go on, and the throw victims' and hit reactions' moves)
    let getups: Vec<usize> =
        gd.common.moves.iter().map(|m| m.next.alias).chain(gd.reactions.throw_victims.entries.iter().copied()).chain(gd.reactions.entries.iter().flat_map(|e| e.victims.iter().copied())).collect();
    let mut files: Vec<&str> = index.models.iter().map(|m| m.moveset_file.as_str()).filter(|f| f.starts_with("moveset_t2_")).collect();
    files.sort();
    files.dedup();
    assert_eq!(files.len(), 25);
    let mut found = Vec::new();
    for file in files {
        let ms = moveset(&a, file);
        let aliases = ms.aliases.as_ref().unwrap();
        // (the stance, a donor move, plays Tekken 2's motion)
        let stance = aliases[3].index;
        let n_donor = (0..ms.moves.len()).find(|&i| ms.moves[i].anim.starts_with("t2") && Some(i) != stance).unwrap();
        for c in ms.cancels.iter().chain(&gd.common.cancels).chain(&gd.shared.shared_cancels.entries) {
            if !matches!(c.kind, kumite_sim::data::CancelKind::Command | kumite_sim::data::CancelKind::Sequence) || getups.contains(&c.dest) {
                continue;
            }
            let Some(m) = aliases.get(c.dest).filter(|r| r.bank == Bank::Own).and_then(|r| r.index).filter(|&m| m < n_donor) else { continue };
            let mv = &ms.moves[m];
            let button = c.cmd & 0xC000 == 0 && c.cmd & 0xF != 0;
            let own_motion = mv.anim.starts_with("motion_");
            if own_motion && (button || c.transition & 0x7F == kumite_sim::TRANSITION_LINK) {
                found.push(format!("{file}: alias {} ({})", c.dest, mv.anim));
            }
        }
    }
    found.dedup();
    let sets: std::collections::BTreeSet<&str> = found.iter().filter_map(|x| x.split(':').next()).collect();
    assert!(found.is_empty(), "{} donor moves in {} sets, e.g. {:?}", found.len(), sets.len(), &found[..found.len().min(8)]);
    for file in ["moveset_t2_ganryu.json", "moveset_t2_jun.json"] {
        let model = index.models.iter().find(|m| m.moveset_file == file).unwrap().model_record;
        let ms = moveset(&a, file);
        let stance = &ms.moves[ms.aliases.as_ref().unwrap()[3].index.unwrap()].anim;
        let mut g = load_vs_dummy(&a, [model, MODEL_71]);
        let mut anims = Vec::new();
        for pad in parse_script("d*20,n,f+1,n*40").unwrap() {
            g.step([pad, Pad::default()]);
            let anim = g.fight.fighters[0].animation(&g.fight.data).0.to_string();
            if anims.last() != Some(&anim) {
                anims.push(anim);
            }
        }
        assert!(anims.iter().any(|x| x.starts_with("t2") && x != stance), "{file}: f+1 standing up: {anims:?}");
    }
}

/// Every Tekken 2 fighter's basic inputs (each direction with 1, 2, 3, 4, 1+2, 3+4) from every stance (standing, a
/// full crouch, standing up, the run, back turned, lying) start a move, unless the system does nothing there (for its
/// Tekken 3 donor or most Tekken 3 fighters), and none is the donor's own (#302's fix left a full crouch's d+2, King's
/// crouching 2 before, doing nothing).
#[test]
fn extra_fighters_have_no_dead_input() {
    let Some(a) = assets() else { return };
    let index: MovesetIndex = kumite_sim::data::load(&a.root.join("gamedata/movesets/index.json")).unwrap();
    let mut files: Vec<&str> = index.models.iter().map(|m| m.moveset_file.as_str()).collect();
    files.sort();
    files.dedup();
    let model = |file: &str| index.models.iter().find(|m| m.moveset_file == file).unwrap().model_record;
    if !files.iter().any(|f| f.starts_with("moveset_t2_")) {
        return;
    }
    let sets: Vec<(&str, Moveset)> = files.iter().map(|f| (*f, moveset(&a, f))).collect();
    let dirs = ["d/b", "d", "d/f", "b", "n", "f", "u/b", "u", "u/f"];
    let buttons = ["1", "2", "3", "4", "1+2", "3+4"];
    // (the way in, turned round, lying)
    let stances = [
        ("stand", "n*40", false, false),
        ("crouch", "d*40", false, false),
        ("standing up", "d*40,n*2", false, false),
        ("run", "n*2,f,n,f*20", false, false),
        ("back turned", "n*40", true, false),
        ("lying", "n*10", false, true),
    ];
    // the inputs from which nothing starts, and those that start one of `own`
    let probe = |model: usize, own: &dyn Fn(kumite_sim::Current) -> bool| {
        let (mut none, mut owns) = (std::collections::BTreeSet::new(), Vec::new());
        for (name, way, back, lying) in stances {
            let mut g = load_vs_dummy(&a, [model, MODEL_71]);
            // (4 m apart: a run near the opponent ends)
            let to = g.fight.fighters[1].position;
            g.fight.fighters[0].position = to + (g.fight.fighters[0].position - to).normalize() * 4000.0;
            for pad in parse_script(way).unwrap() {
                g.step([pad, Pad::default()]);
            }
            if lying {
                assert!(g.fight.fighters[0].play_alias(167), "model {model}: no face-up down");
                for _ in 0..40 {
                    g.step([Pad::default(); 2]);
                }
            }
            for d in dirs {
                for b in buttons {
                    let run = |pads: &str| {
                        let mut g = g.clone();
                        let mut seen = Vec::new();
                        for pad in parse_script(pads).unwrap() {
                            if back {
                                g.fight.fighters[0].yaw = g.fight.fighters[1].yaw;
                            }
                            g.step([pad, Pad::default()]);
                            seen.push(g.fight.fighters[0].current);
                        }
                        seen
                    };
                    let (idle, pressed) = (run(&format!("{d}*8")), run(&format!("{d}+{b},{d}*7")));
                    match pressed.iter().find(|c| !idle.contains(c)) {
                        None => _ = none.insert(format!("{name} {d}+{b}")),
                        Some(&c) if own(c) => owns.push(format!("{name} {d}+{b}")),
                        _ => {}
                    }
                }
            }
        }
        (none, owns)
    };
    // (where the system does nothing: for the donor, or for half the Tekken 3 fighters or more)
    let t3: Vec<&(&str, Moveset)> = sets.iter().filter(|s| s.0.len() == "moveset_00.json".len()).collect();
    let nones: Vec<_> = t3.iter().map(|s| probe(model(s.0), &|_| false).0).collect();
    let mut counts = std::collections::BTreeMap::new();
    for x in nones.iter().flatten() {
        *counts.entry(x).or_insert(0) += 1;
    }
    let mut found = Vec::new();
    for (file, ms) in sets.iter().filter(|s| s.0.starts_with("moveset_t2_")) {
        // (the donor: the Tekken 3 set the Tekken 2 one starts with)
        let same = |d: &Moveset| d.moves.len() < ms.moves.len() && d.moves.iter().zip(&ms.moves).filter(|(x, y)| x.anim == y.anim).count() * 10 > d.moves.len() * 9;
        let donor = t3.iter().position(|(_, d)| same(d)).unwrap_or_else(|| panic!("{file}: no donor"));
        let n_donor = t3[donor].1.moves.len();
        let (none, owns) = probe(model(file), &|c| c.bank == Bank::Own && c.index < n_donor && ms.moves[c.index].anim.starts_with("motion_"));
        let system = |x: &String| nones[donor].contains(x) || counts.get(x).is_some_and(|n| n * 2 >= t3.len());
        found.extend(none.iter().filter(|x| !system(x)).map(|x| format!("{file} {x}: nothing")));
        found.extend(owns.iter().map(|x| format!("{file} {x}: the donor's own move")));
    }
    assert!(found.is_empty(), "{} dead inputs:\n{}", found.len(), found.join("\n"));
}

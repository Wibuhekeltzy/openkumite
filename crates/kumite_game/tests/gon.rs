//! Gon's fire (1+2) and gas (b+4): their objects start, travel and strike as the game's (kumite_sim::objects); the
//! struck fighter takes the move's damage and reaction. Needs Tekken 3's game data (OPENKUMITE_ASSETS); skips without.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use kumite_assets::Assets;
use kumite_game::vfx::{Blend, Sprite, Vfx};
use kumite_game::{parse_script, Game};
use kumite_sim::input::Pad;
use kumite_sim::objects::{Kind, BREATH, FIRE, GAS};
use std::path::PathBuf;

const GON: usize = 239;
const PAUL: usize = 71;
const TRUE_OGRE: usize = 199;

fn assets() -> Option<Assets> {
    let root = std::env::var_os("OPENKUMITE_ASSETS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets"));
    Assets::new(&root).map_err(|e| eprintln!("skipping: {e:#}")).ok()
}

/// What Gon's move did: the hits on P2 (frame, damage, limb), the most objects seen, the farthest a fire went from
/// Gon (units), P2's moves after the hit and before it.
#[derive(Debug, Default)]
pub struct Seen {
    hits: Vec<(usize, i32, u32)>,
    objects: usize,
    reach: f32,
    reactions: Vec<String>,
    stance: String,
    /// The pictures drawn (kumite_game::vfx): the frames with gas puffs and the most at once (each half-blended at
    /// half alpha, 0.5 m), the frames with fire burning on P2 (within a metre of its root).
    gas_frames: usize,
    gas_most: usize,
    burn_frames: usize,
    /// The struck one's burns (object 0xB) burning on it: on its body (within 0.4 m of a hurt sphere's centre), elsewhere.
    burns_on: usize,
    burns_off: usize,
}

/// Gon (P1) plays `script` against an idle Paul standing `gap` units apart (the fight starts them 2000 apart).
fn gon(a: &Assets, script: &str, gap: f32) -> Seen {
    duel(a, GON, script, gap)
}

/// Model `model` (P1) plays `script` against an idle Paul standing `gap` units apart.
fn duel(a: &Assets, model: usize, script: &str, gap: f32) -> Seen {
    duel_with(a, [model, PAUL], script, gap)
}

/// `models[0]` (P1) plays `script` against an idle `models[1]` standing `gap` units apart.
fn duel_with(a: &Assets, [model, victim]: [usize; 2], script: &str, gap: f32) -> Seen {
    let mut g = Game::load(a, [model, victim]).unwrap();
    let mut vfx = Vfx::new(a);
    let fx = vfx.data.clone().expect("effects.json");
    g.fight.fighters[1].guard_input = false;
    g.fight.fighters[1].position.x = g.fight.fighters[0].position.x + gap;
    let mut s = Seen { stance: g.fight.fighters[1].current_move(&g.fight.data).anim.clone(), ..Seen::default() };
    for (k, pad) in parse_script(script).unwrap().into_iter().enumerate() {
        g.step([pad, Pad::default()]);
        vfx.step(&g);
        let drawn = vfx.sprites();
        let gas: Vec<_> = drawn.iter().filter(|p| p.blend == Blend::Half && fx.gas.cells.contains(&p.cell)).collect();
        assert!(gas.iter().all(|p| p.color == [1.0, 1.0, 1.0, 0.5] && p.size == 0.5 && p.sheet == fx.objects_sheet), "{gas:?}");
        (s.gas_frames, s.gas_most) = (s.gas_frames + usize::from(!gas.is_empty()), s.gas_most.max(gas.len()));
        let victim = g.fight.fighters[1].root() / 1000.0;
        let fire = |p: &&Sprite| p.blend == Blend::Add && (fx.fire.cells.contains(&p.cell) || fx.fire_end.cells.contains(&p.cell));
        s.burn_frames += usize::from(drawn.iter().filter(fire).any(|p| p.pos.distance(victim) < 1.0));
        let f = &g.fight;
        let body = g.spheres()[1].hurt.clone();
        for o in f.objects.list.iter().filter(|o| matches!(o.kind, Kind::Burn { victim: 1, .. }) && o.state == 1) {
            let at = glam::Vec3::new(o.at[0] as f32, -o.at[1] as f32, -o.at[2] as f32);
            *(if body.iter().any(|h| h.centre.distance(at) < 400.0) { &mut s.burns_on } else { &mut s.burns_off }) += 1;
        }
        s.objects = s.objects.max(f.objects.list.len());
        for o in f.objects.list.iter().filter(|o| matches!(o.kind, Kind::Fire | Kind::Breath)) {
            s.reach = s.reach.max((o.pos - f.fighters[0].root()).length());
        }
        s.hits.extend(f.hits.iter().filter(|h| h.victim == 1).map(|h| (k, h.damage, h.limb)));
        if !s.hits.is_empty() && s.reactions.len() < 3 {
            s.reactions.push(f.fighters[1].current_move(&f.data).anim.clone());
        }
    }
    eprintln!("{script} at {gap}: {s:?}");
    s
}

/// 1+2: the fire leaves Gon's mouth on frame 46 and strikes Paul 1.5 m away (unblockable); 4 m away it ends short
/// of him, after more than 2 m.
#[test]
fn gons_fire_strikes_at_range_and_ends() {
    let Some(a) = assets() else { return };
    let near = gon(&a, "1+2,n*160", 1500.0);
    assert!(near.objects >= 1 && near.hits.len() == 1 && near.hits[0].2 == FIRE && near.hits[0].1 > 0, "{near:?}");
    assert!(near.hits[0].0 >= 45 && near.reactions[0] != near.stance, "from the active frame on, a reaction");
    // Paul burns: object 0xB's fires on his bones for 60-75 frames (drawn, not only struck)
    assert!(near.burn_frames >= 60, "{near:?}");
    let far = gon(&a, "1+2,n*100", 4000.0);
    assert!(far.hits.is_empty() && far.reach > 2000.0 && far.reach < 4000.0, "{far:?}");
}

/// True Ogre's 1+2 (move 168, descriptor byte 0x18): his breath streams from his mouth through the active frames
/// 58-126 and strikes Paul 2 m away (each flame some 5 m out at most: 7 frames at 160, then 256 a frame); 8 m away
/// nothing reaches him.
#[test]
fn true_ogres_breath_strikes() {
    let Some(a) = assets() else { return };
    let near = duel(&a, TRUE_OGRE, "1+2,n*160", 2000.0);
    assert!(near.objects > 10 && near.hits.first().is_some_and(|h| h.2 == BREATH && h.1 > 0 && h.0 >= 57), "{near:?}");
    let far = duel(&a, TRUE_OGRE, "1+2,n*160", 8000.0);
    assert!(far.hits.is_empty() && far.reach > 2000.0, "{far:?}");
}

/// True Ogre's breath sets a Tekken 2 fighter (Jun) burning on her bones, as it does Paul, not at the stage's centre
/// (#425: a body without Tekken 3's joint slots had no joints, its burns stayed at the origin).
#[test]
fn true_ogres_breath_burns_a_tekken_2_fighter_on_her_bones() {
    let Some(a) = assets() else { return };
    if a.character(938).is_err() {
        return eprintln!("skipping: no Tekken 2 pack");
    }
    let s = duel_with(&a, [TRUE_OGRE, 938], "1+2,n*160", 2000.0);
    assert!(s.hits.first().is_some_and(|h| h.2 == BREATH) && s.burns_on > 0 && s.burns_off == 0, "{s:?}");
}

/// b+4: Gon turns his back, the gas's puffs come out at Paul and strike him close by; 2.5 m off, nothing.
#[test]
fn gons_gas_strikes_close_by() {
    let Some(a) = assets() else { return };
    let near = gon(&a, "b+4,n*100", 700.0);
    assert!(near.objects >= 8 && near.hits.len() == 1 && near.hits[0].2 == GAS && near.hits[0].1 > 0, "{near:?}");
    assert!(near.reactions[0] != near.stance, "a reaction");
    // the puffs drawn: all eight at once, the cloud lingering past a puff's 54 frames
    assert!(near.gas_most >= 8 && near.gas_frames > kumite_sim::objects::PUFF_LIFE as usize, "{near:?}");
    let far = gon(&a, "b+4,n*100", 2500.0);
    assert!(far.hits.is_empty() && far.objects >= 8, "{far:?}");
}

/// Gon's kicks strike from his feet: each kick's strike (Tekken 3's path, baked at his 45 %) ends where the PS1's does
/// from the drawn foot of its slot (14 foot_A, 17 foot_B), and lands on Paul in front of him. (The feet are the PS1's
/// slots, its pose solver bending his short legs on its own full-size ones, so f+4's path reaches past the foot:
/// PCSX-Redux, audit39's gonkick, the strike end P+0x1B8 less slot P+0x8F4 + 0x44 s at 0x8003F098, f+4 58 ahead.)
#[test]
fn gons_kicks_strike_from_his_feet() {
    let Some(a) = assets() else { return };
    // (the PS1's case: Gon's and Paul's second costumes, the kicks 82 and 81 frames apart, each eased from the last
    // move as there; the PS1's strike end less its slot in our axes, x ahead, y up)
    let mut want = [("foot_A", [58.0, 9.0, 3.0]), ("foot_B", [2.0, 0.0, 9.0]), ("foot_B", [7.0, 0.0, 5.0])].into_iter();
    let mut g = Game::load(&a, [243, 75]).unwrap();
    g.fight.fighters[1].position.x += 3000.0;
    for pad in parse_script("n*22,f+4*2,n*80,3*2,n*79,d+3*2,n*60").unwrap() {
        g.step([pad, Pad::default()]);
        let Some(&(_, end)) = g.fight.fighters[0].attack_segments(&g.fight.data).last() else { continue };
        let (foot, ps1) = want.next().expect("three strikes");
        let (pose, place) = g.pose(0);
        let node = g.bodies[0].character.nodes.iter().position(|n| n.name == foot).unwrap();
        let at = place.transform_point3(pose[node].w_axis.truncate()) * 1000.0;
        assert!((end - at).distance(ps1.into()) < 5.0, "strike end {end} vs {foot} {at}, the PS1's {ps1:?} off");
    }
    assert!(want.next().is_none(), "a kick did not strike");
    for script in ["f+4,n*60", "3,n*60", "d+3,n*60"] {
        let near = gon(&a, script, 900.0);
        assert!(near.hits.len() == 1 && near.hits[0].1 > 0, "{script}: {near:?}");
    }
}

/// His tail (d+4: the slam down, its strike ending at slot 21, the tail's tip, past his body) reaches past his kicks:
/// it lands with 1.55 m between the two, where his hop kick (3) does not.
#[test]
fn gons_tail_reaches_past_his_kicks() {
    let Some(a) = assets() else { return };
    let tail = gon(&a, "d+4,n*60", 1550.0);
    assert!(tail.hits.len() == 1 && tail.reactions[0] != tail.stance, "{tail:?}");
    assert!(gon(&a, "3,n*60", 1550.0).hits.is_empty());
}

/// Walking into a normal-sized fighter, Gon's body stays off his: their roots no nearer than the push's floor
/// (kumite_sim::PUSH_DISTANCE) and nearer than two normal fighters' bodies keep.
#[test]
fn gon_and_paul_push_apart() {
    let Some(a) = assets() else { return };
    let gap = |m: [usize; 2]| {
        let mut g = Game::load(&a, m).unwrap();
        for pad in parse_script("f*150").unwrap() {
            g.step([pad, pad]);
        }
        let f = &g.fight.fighters;
        let d = f[0].root() - f[1].root();
        (d.x * d.x + d.z * d.z).sqrt()
    };
    let (gon, paul) = (gap([GON, PAUL]), gap([PAUL, 79]));
    eprintln!("walked in: Gon and Paul {gon}, Paul and Law {paul}");
    assert!(gon >= kumite_sim::PUSH_DISTANCE - 1.0 && gon < paul, "{gon} vs {paul}");
}

/// Tekken Ball: Gon's fire (1+2) hits the ball as his kicks do (0x80047D98 strikes with the move's effect object):
/// the ball resting on the floor 1.5 m before him, by the net, becomes his, sent at Paul.
#[test]
fn gons_fire_hits_the_ball() {
    let Some(a) = assets() else { return };
    let mut g = Game::load(&a, [GON, PAUL]).unwrap();
    let data = std::sync::Arc::new(kumite_sim::data::load(&a.root.join("gamedata/ball.json")).unwrap());
    g.ball = Some(kumite_game::BallSetup { data, kind: 0, server: 1, rounds: 0 });
    let mut b = kumite_game::bout::Bout::new(g, kumite_game::ai_data(&a).unwrap(), 2, false);
    while b.phase != kumite_game::bout::Phase::Fight {
        b.step([Pad::default(); 2]);
    }
    let g = &mut b.game;
    // (in the net's zone, where a ball on the floor scores no point)
    g.fight.fighters[0].position.x = -3500.0;
    let x = g.fight.fighters[0].root().x as i32 + 1500;
    let b = g.fight.ball.as_mut().unwrap();
    (b.state, b.pos, b.vel, b.timer) = (2, [x, -384, 0], [0; 3], 0);
    assert_eq!((b.owner, b.receiver), (1, 0));
    for pad in parse_script("1+2,n*100").unwrap() {
        g.step([pad, Pad::default()]);
        if g.fight.ball.as_ref().unwrap().owner == 0 {
            break;
        }
    }
    let b = g.fight.ball.as_ref().unwrap();
    assert_eq!((b.owner, b.receiver), (0, 1), "the fire did not reach the ball at {:?}", b.pos);
}

//! OpenKumite: application shell (window, 60 Hz loop, input, screens, drawing).
//!
//! The engine loads only converted assets in standard formats (glTF, PNG, JSON, WAV/FLAC, AVI), produced once
//! from your own disc by kumite_converter; where they are looked for: `assetdir.rs`.
//!
//! The game starts at the title: ARCADE (1P against ten CPU opponents), VS MODE (two players), WATCH CPU
//! and PRACTICE; then character select (the original 7x3 grid; the button you pick with chooses the costume)
//! and stage select; then the fight with the HUD; Esc pauses.
//!
//! Controls, one player: arrows or WASD to move/crouch/jump (tap up/down to sidestep), U I J K = buttons
//! 1 2 3 4 (left punch, right punch, left kick, right kick), Enter = start.
//! Two players (VS MODE): P1 = WASD + F G V B, P2 = arrows + ; ' . / (or numpad 4 5 1 2).
//! Gamepads (first = P1, second = P2): Square / Triangle / Cross / Circle = 1 / 2 / 3 / 4, d-pad or stick,
//! Start = start / pause, Select = back.
//! Blocking: standing still or holding back guards highs and mids, crouching (down / down-back) guards lows.
//!
//! Sandbox (straight into a free fight, no rounds): `--fight` or any of `--models A,B`, `--stage N`,
//! `--p1/--p2 SCRIPT`, `--shot`; `--no-intro` / `--intro V` for the camera fly-in.
//! Start a move at a fight step (testing): `--play "40:2:common_162"` (step:player:animation).
//! Scripted run in the window: `--keys "30:start,60:b1,400:shot" --quit-after 600` (menu keys / screenshots
//! at drawn frames). Headless check: `openkumite --shot out.png --frames N [--p1 "f*30,n*5,1,n*40"]`;
//! `--screen title|menu|options|select|vs|practice|practice-fight|versus|versus-vs|versus-practice|hud` renders a menu screen (after N frames) or a
//! match with its HUD; `--keys` apply at their step.
//!
//! `--help` lists the command line.
//!
//! Debug and testing (see `debug.rs`): F1 debug panel (FPS, timings, fighter/camera state, hit log, move
//! browser, fight setup), F2 pause, F3 step a frame, F4 hit volumes, F5 reset round, F6 record P1, F7 P2
//! mode (idle / mirror / replay recording / hold back / hold down-back), F8 free camera, F9 infinite health,
//! F12 screenshot, F10 video statistics (also `--stats`), - / = speed, M sound on/off. Options: `--mute`, `--debug` (panel open), `--paused`, `--speed X`, scripts as
//! `@file`, `--draw hurt,push,attack,skeleton,samples|all` and `--ui` (panel) for headless shots.

/// Tests: the converted assets, from OPENKUMITE_ASSETS (default: the repository's assets/).
#[cfg(test)]
fn test_assets() -> std::path::PathBuf {
    std::env::var_os("OPENKUMITE_ASSETS").map_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets"), Into::into)
}

mod ab_gate;
#[cfg(target_os = "android")]
mod android;
mod anim_profile;
mod art;
#[cfg(not(target_arch = "wasm32"))]
mod assetdir;
#[cfg(not(target_arch = "wasm32"))]
mod audio;
#[cfg(target_arch = "wasm32")]
#[path = "audio_web.rs"]
mod audio;
mod ballview;
mod blobshadow;
mod commands;
mod controls;
#[cfg(not(target_os = "android"))]
mod datascreen;
#[cfg(not(target_arch = "wasm32"))]
mod dataui;
mod debug;
mod demo;
#[cfg(not(target_arch = "wasm32"))]
mod direct;
// (the log file is Android/desktop only — nothing calls this module on the
// web, so its items would warn as dead there, as `mod touchpad`)
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod filelog;
mod files;
mod forcerun;
mod gamedata;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
mod gamepad;
#[cfg(target_arch = "wasm32")]
#[path = "gamepad_web.rs"]
mod gamepad;
#[cfg(target_os = "android")]
#[path = "gamepad_android.rs"]
mod gamepad;
mod graphics;
mod grid;
mod hud;
mod keyconfig;
mod launch;
mod menu;
mod modes;
mod movie;
mod netlink;
mod netplay;
mod online;
mod onlinemenu;
#[cfg(not(target_arch = "wasm32"))]
mod packs;
mod practice;
// (round 20: staged, unwired — the select-stutter wiring waits on the device profiler
// numbers, so nothing calls it yet; the allow keeps the staged module warning-free)
#[allow(dead_code)]
mod preload;
mod records;
mod replay;
mod replay_view;
mod room;
#[cfg(target_os = "macos")]
mod rumble_mac;
mod save;
mod tagrun;
mod theater;
mod ttt;
// (its layout's tests run everywhere)
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod touchpad;
#[cfg(not(target_arch = "wasm32"))]
mod video;
#[cfg(not(target_arch = "wasm32"))]
mod video_export;
#[cfg(target_os = "macos")]
mod video_mac;

use anyhow::{Context, Result};
use art::Art;
use debug::{Action, Catalog, Debug, EguiLayer};
use hud::{Hud, HudInfo};
use kumite_assets::Assets;
use kumite_game::bout::{Bout, Phase};
use kumite_game::Game;
use kumite_render::{off_screen, Camera, Renderer, SkinVertex, SkinnedModel, StaticMesh, StaticVertex};
use kumite_sim::input::Pad;
use menu::{FightSetup, Key, Mode, Outcome, Roster, Screen};
use preload::{default_workers, evict_over_cap, Preloader, WaitGate};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use web_time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

/// A tag brawl is over for its replay this many steps into its end (`step_tag`'s wait before the next screen).
const TAG_SAVED_AFTER: u32 = 150;

/// The game logic runs at a fixed 60 steps per second (one step per NTSC field, kumite_converter's reference engine.md
/// §2.3).
const STEP: Duration = Duration::from_nanos(16_666_667);

/// Where a hand-placed config file (`kumite_skip.txt` and friends) is looked for,
/// in order: beside the diagnostic log first (the external files dir on Android —
/// where the user actually puts it, next to `openkumite-log.txt`), then the save
/// dir (the internal data path, where round 28 read it from and the user's file
/// never was). Round 29: the write-probe never ran because of exactly that split.
#[cfg(not(target_arch = "wasm32"))]
fn config_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = vec![filelog::log_dir(), save::save_dir()];
    dirs.dedup();
    dirs
}

/// The first `name` found in `dirs`, with its path (for the startup log line).
#[cfg(not(target_arch = "wasm32"))]
fn read_config_in(dirs: &[std::path::PathBuf], name: &str) -> Option<(std::path::PathBuf, String)> {
    dirs.iter().find_map(|d| {
        let path = d.join(name);
        std::fs::read_to_string(&path).ok().map(|text| (path, text))
    })
}

/// `read_config_in` over [`config_dirs`].
#[cfg(not(target_arch = "wasm32"))]
fn read_config_file(name: &str) -> Option<(std::path::PathBuf, String)> {
    read_config_in(&config_dirs(), name)
}

/// The first existing `name` in [`config_dirs`], for flag files whose contents do not matter.
#[cfg(not(target_arch = "wasm32"))]
fn config_file_path(name: &str) -> Option<std::path::PathBuf> {
    config_dirs().iter().map(|d| d.join(name)).find(|path| path.exists())
}

/// GPU resources for a loaded fight.
struct Scene {
    /// Canonical sky mesh storage; frames borrow `MeshList` views instead of keeping
    /// self-references into this growable vector.
    sky: Vec<StaticMesh>,
    /// The `sky` meshes that move (an arcade stage's carousel, helicopter and flames), and the 60 Hz steps
    /// since the stage was loaded.
    moving: Vec<Moving>,
    /// Tekken Tag's looping texture channels: each one, its texture, its frames' texels and the frame it shows.
    channels: Vec<(kumite_assets::TextureChannel, Arc<kumite_render::Texture>, Vec<kumite_assets::Image>, Option<usize>)>,
    /// Per-part `animate` accounting (round 29), made on the first profiled frame.
    anim_profile: Option<anim_profile::AnimProfile>,
    frame: u64,
    /// The step the round ended on (K.O. or time up), until the next round: what an arcade stage's helicopter flies
    /// from (its objects `ko_flight_K`).
    ko: Option<u64>,
    /// The way K the helicopter goes after this round, picked when the round started.
    way: Option<u64>,
    /// The floor map's repeat period (m), when the floor follows the fighters.
    floor_period: Option<[f32; 2]>,
    /// The drum's base below the floor (m), its view-space Y scale, drawn before the floor (stages.json `drum_first`).
    sky_base_y: f32,
    sky_y_scale: f32,
    sky_first: bool,
    /// Force: the sky is the backdrop wall, standing at this z (m).
    wall_z: Option<f32>,
    /// An arcade stage: the sky is its model (`sky_cull`: its back faces not drawn), before the 2D panorama
    /// `sky_picture` (how it follows the camera, its texture and size, a white texture for its plain colours).
    sky_model: bool,
    sky_cull: bool,
    /// Tekken Tag's arena (`drum_depth: "floor"`): drawn on the frame's sRGB bytes, as the GS does.
    sky_floor_depth: bool,
    /// ... and its scenery is cut before the fighters in a fight (0x341E0C: every arena but 12).
    z_guard: bool,
    sky_picture: Option<(kumite_assets::SkyPicture, Arc<kumite_render::Texture>, [f32; 2], Arc<kumite_render::Texture>)>,
    /// The full-screen fill behind the stage (sRGB; one stage's sky blue, black elsewhere).
    background: [u8; 3],
    /// Ball's sky strip (it is the `sky` mesh then): its bottom distance ahead and height (game units, y
    /// down) and its height in screen pixels.
    strip: Option<[f32; 3]>,
    /// An extra stage: the sky drum follows the camera; the floor patch (tile size, tiles a side).
    camera_drum: bool,
    floor_patch: Option<[f32; 2]>,
    floor_shading: Option<kumite_assets::FloorShading>,
    floor_levels: Option<kumite_assets::FloorLevels>,
    fog: Option<([f32; 3], [f32; 2])>,
    /// Canonical static mesh storage, viewed directly by each frame without a reference-vector cache.
    statics: Vec<StaticMesh>,
    /// The stage's merged statics, when batching is on (round 13: `KUMITE_BATCH` or
    /// `kumite_batch.txt` at stage load): drawn per blend bucket instead of per-mesh.
    /// None: every static draws per-mesh. Lives and dies with the scene.
    batched: Option<kumite_render::batched_statics::BatchedStatics>,
    /// The strips pass's list (round 25, DeepSeek reply #2 §3): the (base, is_sky, index)
    /// entries the frame draws, built once at stage load by `rebuild_strips` and read by
    /// every frame — it depends only on the meshes' `blend`/`late` flags, which are fixed
    /// at stage load, so the frame no longer rebuilds it from 5616 meshes. `strips_statics`
    /// is how many of the entries are statics (the first chains, before the sky's): the
    /// frame passes that prefix when the sky is hidden. Lives and dies with the scene.
    strips: Vec<(usize, bool, usize)>,
    strips_statics: usize,
    /// The batching pixel A/B (round 14): `kumite_batch_ab.txt` existed at stage load —
    /// render one frame twice (per-mesh, then batched) and log the pixel diff.
    /// `batch_ab_done` marks it run, once per stage. Lives and dies with the scene.
    batch_ab: bool,
    batch_ab_done: bool,
    /// The statics in batch-plan order (round 30): batched members first, in the
    /// order their batches draw them, then every other static in scene order. The
    /// A/B isolation chain's C0 render draws per-mesh in this order. Empty when
    /// batching is off. A permutation of `0..statics.len()`.
    batch_order: Vec<usize>,
    /// Where to record this stage in the A/B ledger once the A/B has run with a
    /// verdict (round 30, `ab_gate`): the ledger path beside the log and this
    /// stage's key. None when the gate armed the A/B as an explicit ask (always
    /// runs, never recorded) or did not arm it.
    batch_ab_record: Option<(std::path::PathBuf, String)>,
    models: Vec<SkinnedModel>,
    /// Force: the actors' GPU models by (actor, model record), made as bodies come in.
    force_models: Option<std::collections::HashMap<(usize, usize), SkinnedModel>>,
    /// Tekken Tag's tag battle: the benched partners' GPU models, and which member each side's `models` shows.
    bench: Vec<SkinnedModel>,
    bench_active: [usize; 2],
    /// ... and the side whose partner the loser's place shows (the win pose, `Game::posing_partner`).
    bench_posing: Option<usize>,
    /// The effect atlas (hit-spark sheets + generated cells), if the converted sheets are there.
    effects: Option<Arc<kumite_render::Texture>>,
    /// What each fighter's texture shows of its face animation (eyes shut, the moving pupils' offsets), per GPU model.
    faces_shown: [(usize, kumite_game::face::Face); 2],
    /// An extra level's walk grid (the fight keeps its fighters on it).
    walls: Option<Arc<kumite_sim::Walls>>,
    /// And the free floor its camera stays over.
    camera_walls: Option<Arc<kumite_sim::Walls>>,
    /// Cut away what stands between the camera and the fighters (a level without its walk grid: Force's
    /// extra stages).
    cutaway: bool,
    /// A level laid along a route: its surfaces above the floor beyond this z (the camera's side) are not drawn.
    near_cut: Option<f32>,
    /// The stage's light for the fighters (the original's table; None: the plain light).
    light: Option<kumite_render::StageLight>,
    /// The fighters' shadows (the stage's shadow angles; None: no shadows).
    shadow: Option<kumite_render::Shadow>,
    /// Force's blob shadows instead, in this colour (the light table's +0x18).
    blob: Option<[u8; 3]>,
    /// Tekken Tag's arenas' background characters (stages.json `people`).
    people: Vec<Person>,
    /// Round 35: the retained pose/skin vectors `place_people` reuses for every
    /// background person every frame (was two fresh Vec<Mat4> per posed person).
    pose_scratch: kumite_assets::PoseScratch,
    /// And its lens flare (stages.json `flare`).
    flare: Option<Flare>,
    /// And its weather (stages.json `weather`: smoke, steam, wisps, beacons), a frame on each 60 Hz step.
    weather: Option<kumite_game::weather::Weather>,
    /// The eye as it was last drawn (m, in the arena's axes: what the stage's objects that face the camera turn to),
    /// and its projection of the arena's axes; where the arena was drawn (it follows the fighters).
    eye: glam::Vec3,
    view_proj: glam::Mat4,
    arena: glam::Vec3,
    /// The arena's objects its code moves by the camera and by chance (stages.json `objects`).
    objects: Option<kumite_game::arena_motion::ArenaMotion>,
}

/// What a step moves of the arena (its clock, where it stands, weather, objects and people) and the fighters'
/// swaying nodes: a replay's seek copies them with the match.
#[derive(Clone)]
pub(crate) struct ArenaCopy {
    frame: u64,
    arena: glam::Vec3,
    weather: Option<kumite_game::weather::Weather>,
    objects: Option<kumite_game::arena_motion::ArenaMotion>,
    walkers: Vec<kumite_game::crowd::Walker>,
    cloth: Vec<kumite_game::Cloth>,
}

/// A Tekken Tag fight's game takes its arena's weather and people, which it runs on its rand() (the scene keeps a copy
/// to draw, `App::mirror_arena`).
fn hand_arena(scene: &Scene, game: &mut Game) {
    if game.fight.data.tag_moves {
        game.weather = scene.weather.clone();
        game.people = scene.people.iter().map(|p| p.walker.clone()).collect();
    }
}

/// A TAG BRAWL step's effects: the four actors' hits and move effects, the effect objects.
fn tag_vfx(v: &mut kumite_game::vfx::Vfx, g: &kumite_game::tag::TagGame) {
    let (eye, _, _) = kumite_game::view_camera(&g.camera.view);
    let models: Vec<usize> = g.bodies.iter().map(|b| b.model_record).collect();
    let actors: Vec<(&kumite_sim::Fighter, usize, usize)> = (0..4).map(|i| (&g.melee.actors[i], i, g.melee.facing(i))).collect();
    // (each actor's pose once a step, as the arcade path's: the node lookups showed it once per node)
    let poses: Vec<(Vec<glam::Mat4>, glam::Mat4)> = (0..4).map(|i| g.pose(i)).collect();
    let at = |i: usize, node: usize| {
        let (pose, place) = poses.get(i)?;
        Some(place.transform_point3(pose.get(node)?.w_axis.truncate()))
    };
    let node = |i: usize, name: &str| g.bodies[i].character.nodes.iter().position(|n| n.name == name);
    v.step_actors(&g.melee.hits, &models, &actors, eye, &at, &node, false);
    v.objects(&g.melee.objects, &models);
}

/// Tekken Tag's lens flare (0x3A1C78): its sun (m, the arena's axes), its strength, its nine discs (picture, size,
/// brightness of 128).
struct Flare {
    sun: glam::Vec3,
    strength: f32,
    discs: Vec<(usize, f32, f32)>,
}

impl Flare {
    /// The discs as 0x3A1C78 lays them for the eye `eye` and the projection `view_proj` on a screen `aspect` wide: each
    /// one's picture, its centre and half size as fractions of the screen, and its brightness (1 = the texture's).
    /// The PS2's screen is 640 x 448 (GS units of 1/16 pixel from its centre, y down); the discs lie on the line from
    /// the sun through the centre, a sixteenth of 1.5 x the sun's distance from the centre apart (disc 4 at the
    /// centre); none past 8000 units, fading from 6000; bigger by up to half within 2000 of the centre's height; dimmed
    /// while one of `blockers` (m) is within 500 mm of the line from the eye to the sun.
    fn quads(&self, view_proj: glam::Mat4, aspect: f32, eye: glam::Vec3, blockers: &[glam::Vec3]) -> Vec<(usize, [f32; 4], f32)> {
        let c = view_proj * self.sun.extend(1.0);
        if c.w <= 0.0 {
            return vec![];
        }
        // (the centre less the sun)
        let (dx, dy) = (-c.x / c.w * 240.0 * aspect * 16.0, c.y / c.w * 224.0 * 16.0);
        let reach = (dx * dx + dy * dy).sqrt() * 1.5;
        if reach > 8000.0 {
            return vec![];
        }
        let mut level = if reach >= 6000.0 { (8000.0 - reach) / 2000.0 } else { 1.0 };
        let grow = if dy.abs() <= 2000.0 { 1.0 + (2000.0 - dy.abs()) * 0.00025 } else { 1.0 };
        let toward = (self.sun - eye).normalize_or_zero();
        let near = blockers.iter().map(|p| ((*p - eye) * 1000.0).reject_from_normalized(toward).length_squared()).fold(1e10f32, f32::min);
        if near < 250_000.0 {
            level *= (near / 250_000.0).powi(2);
        }
        (self.discs.iter().enumerate())
            .map(|(k, &(pic, size, bright))| {
                let along = (k as f32 - 4.0) * 0.1875;
                // (GS units to fractions of the screen: 480 x aspect units of 16 across, 448 down)
                let half = 1024.0 * size * grow / 16.0;
                let at = [0.5 + along * dx / 16.0 / (480.0 * aspect), 0.5 + along * dy / 16.0 / 448.0];
                (pic, [at[0], at[1], half / (480.0 * aspect), half / 448.0], bright * level * self.strength / 128.0)
            })
            .collect()
    }
}

/// An arena's background character: its model, where it stands, the clips it plays in turn from frame `start`.
struct Person {
    /// Each model it may show (its own and its script's steps'): the model's number, character, GPU model, clip of
    /// each motion it may play and box (its vertices' least and most corner, m).
    bodies: Vec<(usize, Arc<kumite_assets::Character>, SkinnedModel, HashMap<usize, usize>, [glam::Vec3; 2])>,
    /// Its script as it runs.
    walker: kumite_game::crowd::Walker,
    /// Not drawn this frame: its box wholly nearer than the fighters (`place_people`).
    hidden: std::cell::Cell<bool>,
}

impl Person {
    /// The body it shows now.
    fn body(&self) -> Option<&(usize, Arc<kumite_assets::Character>, SkinnedModel, HashMap<usize, usize>, [glam::Vec3; 2])> {
        let m = self.walker.model();
        self.bodies.iter().find(|b| b.0 == m)
    }
}

/// The frame's primary models, represented by their owning source rather than a per-frame
/// `Vec<&SkinnedModel>`. Each variant reproduces one of the old ordered collection paths.
enum FrameModelSource<'a, T> {
    Empty,
    Direct(&'a [T]),
    Select { shown: &'a [ttt::Poser], models: &'a HashMap<usize, T> },
    Pair([Option<&'a T>; 2]),
    Force { game: &'a Game, models: &'a HashMap<(usize, usize), T> },
}

impl<'a, T> FrameModelSource<'a, T> {
    fn iter(&self) -> FramePrimaryIter<'a, T> {
        match self {
            Self::Empty => FramePrimaryIter::Empty,
            Self::Direct(models) => FramePrimaryIter::Direct(models.iter()),
            Self::Select { shown, models } => FramePrimaryIter::Select(ModelMapIter { keys: PoserRecords { shown: shown.iter() }, models }),
            Self::Pair(models) => FramePrimaryIter::Pair((*models).into_iter()),
            Self::Force { game, models } => FramePrimaryIter::Force(ModelPairMapIter { keys: ForceRecords { game, actors: 0..game.fight.actor_count() }, models }),
        }
    }
}

struct PoserRecords<'a> {
    shown: std::slice::Iter<'a, ttt::Poser>,
}

impl Iterator for PoserRecords<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<Self::Item> {
        self.shown.next().map(|poser| poser.record)
    }
}

struct ModelMapIter<'a, I, T> {
    keys: I,
    models: &'a HashMap<usize, T>,
}

impl<'a, I, T> Iterator for ModelMapIter<'a, I, T>
where
    I: Iterator<Item = usize>,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        self.keys.find_map(|key| self.models.get(&key))
    }
}

struct ForceRecords<'a> {
    game: &'a Game,
    actors: std::ops::Range<usize>,
}

impl Iterator for ForceRecords<'_> {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        next_actor_model(&mut self.actors, |actor| self.game.body_of(actor).map(|body| body.model_record))
    }
}

fn next_actor_model<I, F>(actors: &mut I, mut record_of: F) -> Option<(usize, usize)>
where
    I: Iterator<Item = usize>,
    F: FnMut(usize) -> Option<usize>,
{
    actors.find_map(|actor| record_of(actor).map(|record| (actor, record)))
}

struct ModelPairMapIter<'a, I, T> {
    keys: I,
    models: &'a HashMap<(usize, usize), T>,
}

impl<'a, I, T> Iterator for ModelPairMapIter<'a, I, T>
where
    I: Iterator<Item = (usize, usize)>,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        self.keys.find_map(|key| self.models.get(&key))
    }
}

enum FramePrimaryIter<'a, T> {
    Empty,
    Direct(std::slice::Iter<'a, T>),
    Select(ModelMapIter<'a, PoserRecords<'a>, T>),
    Pair(std::array::IntoIter<Option<&'a T>, 2>),
    Force(ModelPairMapIter<'a, ForceRecords<'a>, T>),
}

impl<'a, T> Iterator for FramePrimaryIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Empty => None,
            Self::Direct(models) => models.next(),
            Self::Select(models) => models.next(),
            Self::Pair(models) => models.find_map(std::convert::identity),
            Self::Force(models) => models.next(),
        }
    }
}

/// Repeatable view of the full model sequence for one frame. People follow primary models
/// only when the caller explicitly attaches them (the original statics-visible condition).
struct FrameModelList<'a> {
    primary: FrameModelSource<'a, SkinnedModel>,
    people: Option<&'a [Person]>,
}

fn eligible_person_model<'a, T: ?Sized, W, H, M>(has_walker: W, hidden: H, model: M) -> Option<&'a T>
where
    W: FnOnce() -> bool,
    H: FnOnce() -> bool,
    M: FnOnce() -> Option<&'a T>,
{
    if has_walker() && !hidden() {
        model()
    } else {
        None
    }
}

impl<'a> FrameModelList<'a> {
    fn empty() -> Self {
        Self { primary: FrameModelSource::Empty, people: None }
    }

    fn direct(models: &'a [SkinnedModel]) -> Self {
        Self { primary: FrameModelSource::Direct(models), people: None }
    }

    fn select(shown: &'a [ttt::Poser], models: &'a HashMap<usize, SkinnedModel>) -> Self {
        Self { primary: FrameModelSource::Select { shown, models }, people: None }
    }

    fn pair(models: [Option<&'a SkinnedModel>; 2]) -> Self {
        Self { primary: FrameModelSource::Pair(models), people: None }
    }

    fn force(game: &'a Game, models: &'a HashMap<(usize, usize), SkinnedModel>) -> Self {
        Self { primary: FrameModelSource::Force { game, models }, people: None }
    }

    fn with_people(mut self, people: &'a [Person]) -> Self {
        self.people = Some(people);
        self
    }

    fn iter(&self) -> FrameModelIter<'a> {
        FrameModelIter { primary: self.primary.iter(), people: self.people.map(<[Person]>::iter) }
    }
}

struct FrameModelIter<'a> {
    primary: FramePrimaryIter<'a, SkinnedModel>,
    people: Option<std::slice::Iter<'a, Person>>,
}

impl<'a> Iterator for FrameModelIter<'a> {
    type Item = &'a SkinnedModel;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(model) = self.primary.next() {
            return Some(model);
        }
        let people = self.people.as_mut()?;
        people.find_map(|person| eligible_person_model(|| person.walker.now().is_some(), || person.hidden.get(), || person.body().map(|body| &body.2)))
    }
}
/// A short-lived, stack-first list of arena positions. The normal fight shape fits inline;
/// the spill preserves correctness if a future mode supplies more positions.
struct InlinePositions<const N: usize> {
    inline: [glam::Vec3; N],
    len: usize,
    spill: Vec<glam::Vec3>,
}

impl<const N: usize> InlinePositions<N> {
    fn new() -> Self {
        Self { inline: [glam::Vec3::ZERO; N], len: 0, spill: Vec::new() }
    }

    fn push(&mut self, position: glam::Vec3) {
        if !self.spill.is_empty() {
            self.spill.push(position);
        } else if self.len < N {
            self.inline[self.len] = position;
            self.len += 1;
        } else {
            self.spill.extend_from_slice(&self.inline[..self.len]);
            self.spill.push(position);
        }
    }

    fn as_slice(&self) -> &[glam::Vec3] {
        if self.spill.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.spill
        }
    }
}

struct InlineTargetMarks {
    inline: [(usize, glam::Vec3, bool); 4],
    len: usize,
    spill: Vec<(usize, glam::Vec3, bool)>,
}

impl InlineTargetMarks {
    fn new() -> Self {
        Self { inline: [(0, glam::Vec3::ZERO, false); 4], len: 0, spill: Vec::new() }
    }

    fn push(&mut self, mark: (usize, glam::Vec3, bool)) {
        if !self.spill.is_empty() {
            self.spill.push(mark);
        } else if self.len < self.inline.len() {
            self.inline[self.len] = mark;
            self.len += 1;
        } else {
            self.spill.extend_from_slice(&self.inline[..self.len]);
            self.spill.push(mark);
        }
    }

    fn as_slice(&self) -> &[(usize, glam::Vec3, bool)] {
        if self.spill.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.spill
        }
    }
}

fn tag_window_title(health: [i32; 4], clock: u32, phase: &kumite_game::tag::TagPhase) -> String {
    format!("OpenKumite — TAG BRAWL — {} {} | {:>2}s | {} {}  {:?}", health[0], health[1], clock / 60, health[2], health[3], phase)
}

/// Advance the arena's scene-owned walkers in their existing order (Tag-owned copies are stepped by the game).
fn step_owned_walkers<'a>(walkers: impl Iterator<Item = &'a mut kumite_game::crowd::Walker>, own: bool) {
    if own {
        for walker in walkers {
            walker.step();
        }
    }
}

/// The attract embu running: the scene and, per slot, a GPU mesh for every cast model.
struct EmbuRun {
    scene: kumite_game::embu::EmbuScene,
    models: [HashMap<usize, SkinnedModel>; 2],
}

/// Tekken Tag's ending playing: the staff roll (an arcade clear's: alone, then over the scene), the scene with a GPU
/// model per cast member (none: Unknown's, a movie), then the front end's page.
struct EndingRun {
    scene: Option<kumite_game::ending::EndingScene>,
    models: Vec<SkinnedModel>,
    /// The staff roll's frame (None: none, or skipped).
    roll: Option<u32>,
    /// START was pressed.
    skip: bool,
    back: ttt::Page,
    /// Per cast member: its texture shows the mark (Jin's, [`kumite_assets::Character::mark`]).
    marks: Vec<bool>,
    /// Op 25's props: the object, its meshes in the stage's `sky` with their vertices as made.
    props: Vec<(usize, Vec<(usize, Vec<StaticVertex>)>)>,
}

/// Tekken Bowl running: its scene, the bowlers' GPU models, the ball's and each pin's meshes (indices into the stage's
/// `sky`) with their vertices as made, START pressed since the last step.
struct BowlRun {
    scene: kumite_game::bowl::BowlScene,
    models: Vec<SkinnedModel>,
    /// Each player's partner's (the strike's pose).
    partners: Vec<Option<SkinnedModel>>,
    ball: Vec<(usize, Vec<StaticVertex>)>,
    pins: Vec<Vec<(usize, Vec<StaticVertex>)>>,
    start: bool,
    /// SELECT (BACK) pressed: the hand switched (0x3EAE28).
    select: bool,
    /// Each player's model record (its voices).
    records: Vec<usize>,
    /// Each player's team's bodies (the bowler, its partner), whose faces the results and TOP 5 BOWLERS show (PCSX2: Kuma's costume 1 PANDA's).
    bodies: Vec<[usize; 2]>,
    /// The pause menu (state 9, START in the throw: Tekken Tag's with Bowl's entries): its cursor and player, RESET?
    /// open (YES chosen), TOP BOWLERS or BOWLING OPTIONS open (its cursor).
    pause: Option<(usize, usize)>,
    reset: Option<bool>,
    page: Option<BowlPage>,
    /// The teams it started with (RESET starts them again).
    started: Vec<ttt::Team>,
    /// The game over: TOP 5 BOWLERS with its players placed (0x3F1408), each one's place.
    top: Option<(Vec<kumite_game::bowl::Record>, Vec<Option<usize>>)>,
    /// The game's frame it ended on (the results' fade, 0x3F1370).
    over_at: u64,
    /// The steps bowled, their inputs (a replay's: the pad of the player bowling), and a replay's to play.
    steps: usize,
    tape: kumite_game::bout::Tape,
    play: Option<Arc<[kumite_game::bout::StepInput]>>,
}

impl BowlRun {
    /// The game over: its players placed among TOP 5 BOWLERS (0x3F1408 -> 0x3F2128), each new one's name to enter.
    fn place(&mut self) {
        if self.scene.bowl.phase != kumite_sim::bowl::Phase::Over || self.top.is_some() {
            return;
        }
        let sc = &self.scene;
        let mut top = ttt::progress().bowlers.unwrap_or_else(|| sc.records.defaults.clone());
        let mut from = 0;
        let placed = (sc.bowl.cards.iter().zip(&self.bodies))
            .map(|(card, team)| {
                let place = sc.records.insert(&mut top, from, kumite_game::bowl::Record { name: String::new(), bodies: *team, score: card.total(), card: card.clone() });
                from = place.map_or(from, |p| p + 1);
                place
            })
            .collect();
        self.top = Some((top, placed));
        self.over_at = self.scene.bowl.frame;
    }
}

/// The Bowl pause's own pages, and the whole score card TRIANGLE shows in the throw's first step (state 9 with
/// gp-0x6042, any face button closes it).
#[derive(Clone, Copy)]
enum BowlPage {
    /// TOP 5 BOWLERS from the pause, the row under the cursor and whether its SCORE SHEET is open.
    Top(usize, bool),
    Options(usize),
    Card,
    /// After the results: THE KING OF IRONBOWL, a placed player's name being entered (the player, the letter under
    /// the cursor).
    Records(Option<(usize, usize)>),
}

/// The attract loop's state: its step (0x80097F3E), the embu variant last shown (0x80097F20), the demo list
/// index (0x80097F13).
#[derive(Default)]
struct Attract {
    step: u8,
    variant: usize,
    demo: usize,
}

/// A cut-scene inside an arcade match (the boss-change scene): its own two fighters and their GPU models.
struct Cutscene {
    scene: kumite_game::scene::BossChangeScene,
    models: Vec<SkinnedModel>,
    /// START was pressed: straight to the swap.
    skip: bool,
}

/// The skinned GPU meshes of a game's two fighters.
fn skinned_models(r: &Renderer, game: &Game) -> Vec<SkinnedModel> {
    game.bodies.iter().map(|b| skinned_body(r, b)).collect()
}

fn skinned_body(r: &Renderer, b: &kumite_game::Body) -> SkinnedModel {
    skinned_character(r, &b.character, b.model_record, true)
}

/// The fighters' shadow meshes (gamedata/shadows.json), loaded at the start.
static SHADOWS: std::sync::OnceLock<kumite_assets::Shadows> = std::sync::OnceLock::new();

/// A character's GPU model, with the shadow mesh its model record casts; a `fighter` its game has none for (Tekken
/// 3's Gon and Doctor B. in Tekken Tag) casts its own model's opaque faces: every fighter casts a shadow.
fn skinned_character(r: &Renderer, c: &kumite_assets::Character, record: usize, fighter: bool) -> SkinnedModel {
    let verts: Vec<SkinVertex> = c.vertices.iter().map(|v| SkinVertex { pos: v.pos, uv: v.uv, joints: v.joints, weights: v.weights, normal: v.normal, look: v.look }).collect();
    let texture = if c.filtered { r.texture_smooth(c.texture.width, c.texture.height, &c.texture.rgba) } else { r.texture(c.texture.width, c.texture.height, &c.texture.rgba) };
    let mut model = r.skinned(&verts, &c.indices, c.blend_from, c.layers, texture);
    if let Some((v, i)) = SHADOWS.get().and_then(|s| s.of(record)).and_then(|m| c.shadow(m)) {
        let v: Vec<SkinVertex> = v.iter().map(|v| SkinVertex { pos: v.pos, uv: v.uv, joints: v.joints, weights: v.weights, normal: v.normal, look: v.look }).collect();
        r.set_shadow(&mut model, &v, &i);
    } else if fighter {
        r.set_shadow(&mut model, &verts, c.indices.get(..c.blend_from).unwrap_or(&c.indices));
    }
    model
}

/// Copy the face animation's rectangles into a fighter's texture where `face` differs from what it shows (`shown`): the
/// blink's closed or original eyes, the moving pupils' eye strips shifted by their offsets (from the texels as loaded).
fn apply_face(r: &Renderer, model: &SkinnedModel, atlas: &kumite_assets::Image, data: &kumite_game::face::FaceData, id: usize, face: &kumite_game::face::Face, shown: &mut kumite_game::face::Face) {
    let copy = |src: [u32; 2], dest: [u32; 4]| copy_texels(r, model, atlas, src, dest);
    if let Some(b) = data.blink.get(&id) {
        if face.closed != shown.closed {
            copy(if face.closed { b.closed } else { [b.dest[0], b.dest[1]] }, b.dest);
            shown.closed = face.closed;
        }
    }
    if let Some(eyes) = data.pupils.get(&id) {
        for (k, e) in eyes.iter().enumerate() {
            if let (Some(v), true) = (face.pupils[k], face.pupils[k] != shown.pupils[k]) {
                if let Ok(sy) = u32::try_from(i64::from(e.source_y) + i64::from(v)) {
                    copy([e.x, sy], [e.x, e.dest_y, e.w, e.h]);
                }
                shown.pupils[k] = face.pupils[k];
            }
        }
    }
}

/// Copy the texels of `atlas` at `src` (as loaded) into `model`'s texture at rectangle `dest` (x, y, w, h).
fn copy_texels(r: &Renderer, model: &SkinnedModel, atlas: &kumite_assets::Image, src: [u32; 2], dest: [u32; 4]) {
    // (u64: sizes from the conversion cannot wrap; a rectangle outside the texels is skipped)
    let ([x, y, w, h], [sx, sy], aw, ah) = (dest.map(u64::from), src.map(u64::from), u64::from(atlas.width), u64::from(atlas.height));
    if sx + w > aw || sy + h > ah || x + w > aw || y + h > ah {
        return;
    }
    let mut px = Vec::new();
    let byte = |texel: u64| usize::try_from(texel.checked_mul(4)?).ok();
    for row in sy..sy + h {
        let at = row * aw + sx;
        let Some(line) = byte(at).zip(byte(at + w)).and_then(|(a, b)| atlas.rgba.get(a..b)) else { return };
        px.extend_from_slice(line);
    }
    r.update_texture(model.texture(), dest, &px);
}

/// What made a match being recorded as a replay (`replay.rs`).
struct ReplayRec {
    game: replay::Match,
    online: bool,
}

/// The fight being played.
struct Fight {
    bout: Bout,
    setup: Option<FightSetup>,
    /// Arcade: the ladder of opponent character ids.
    ladder: Vec<usize>,
    names: [String; 2],
    /// What the HUD shows for this fight.
    info: HudInfo,
    /// Pause menu: (cursor, player who paused).
    pause: Option<(usize, usize)>,
    /// Ball's rules card is open (the pause menu's RULES).
    rules: bool,
    /// Tekken Tag's RESET? window is open: YES chosen.
    reset: Option<bool>,
    /// Tekken Tag's COMMAND LIST is open (the pause's): each side's.
    commands: Option<[ttt::CommandList; 2]>,
    /// Tekken 3's command list: open (the pause's COMMAND or Practice's COMMAND LIST), each side's place in it (kept
    /// through the fight, 0x800A3618).
    command_list: bool,
    scrolls: [commands::Scroll; 2],
    /// Practice mode: its menu, dummy and attack data.
    practice: Option<practice::Practice>,
    /// Tekken Tag's practice: its menu and dummy.
    ttt_practice: Option<ttt::Practice>,
    /// The fight's sounds' log (a replay's seek copies keep it).
    heard: Heard,
    /// WINS after the winner's own call: the steps until it plays.
    wins: Option<(u32, kumite_game::sound::Sound)>,
    /// Character ids of the two fighters.
    characters: [usize; 2],
    /// The boss-change scene, while it runs.
    cutscene: Option<Cutscene>,
    /// The hanging / flapping joints' go-over between clips (drawing).
    secondary: std::cell::RefCell<[kumite_game::SecondaryBlend; 2]>,
    /// Each drawn model's swaying nodes (Tekken Tag's).
    cloth: std::cell::RefCell<Vec<kumite_game::Cloth>>,
    /// Ball 2 ON 2: who plays each actor (0, 1 the sides' first, 2 the other side's partner, 3 P1's side's).
    seats: Option<[Option<usize>; 4]>,
    /// A NEW CHALLENGER: the frames since a player joined, whether the fight stands still yet, and the side joined.
    challenger: Option<(u32, bool, usize)>,
}

/// The sounds of each recorded frame (aligned with the game's replay record), replayed with it; the fight step picks
/// them ([`kumite_game::Game::sound`]).
#[derive(Clone, Default)]
pub(crate) struct Heard {
    log: std::collections::VecDeque<Vec<kumite_game::sound::Sound>>,
    /// Record frames logged so far this round.
    logged: u64,
}

impl Fight {
    /// Fighter `i`'s swaying nodes in `pose` (Tekken Tag's: [`kumite_game::Cloth`]), moved once a game frame.
    fn sway(&self, i: usize, pose: &mut [glam::Mat4], place: glam::Mat4) {
        let game = self.cutscene.as_ref().map_or(&self.bout.game, |c| &c.scene.game);
        let mut cloth = self.cloth.borrow_mut();
        if cloth.len() <= i {
            cloth.resize_with(i + 1, Default::default);
        }
        // (0x34D258 moves them each drawn frame, the K.O. replay's too: its poses are shown while the fight stands)
        let frame = self.cutscene.as_ref().map_or(self.bout.frames, |c| c.scene.game.fight.frame);
        // (Tekken 2's chains and wings on that clock too: the fight's frame stands through the replay, #437)
        if let (Some(s), Some(body)) = (self.secondary.borrow_mut().get_mut(i), game.bodies.get(i)) {
            s.apply(&body.character, game.shown_clip(i), frame, pose);
        }
        if let (Some(c), Some(body)) = (cloth.get_mut(i), game.bodies.get(i)) {
            c.apply(&body.character, frame, place, pose);
        }
    }

    /// The fighters' sounds of the step just made (see [`Heard::step`]).
    fn step_sounds(&mut self) -> Vec<kumite_game::sound::Sound> {
        self.heard.step(&self.bout)
    }
}

impl Heard {
    /// The fighters' sounds of the step `bout` just made, logged with the frame the game recorded; in the game's
    /// replay of a K.O., the ones logged with its frames.
    fn step(&mut self, bout: &Bout) -> Vec<kumite_game::sound::Sound> {
        let game = &bout.game;
        // the replay plays the sounds recorded with its frames, on each new frame (even half-frames)
        if let Some((k, new)) = bout.replay_frame() {
            let first = game.recorded_total - game.recorded.len() as u64;
            let log_first = self.logged - self.log.len() as u64;
            let at = (first + k as u64).checked_sub(log_first);
            let replayed: Vec<_> = if new { at.and_then(|i| self.log.get(i as usize)).cloned().unwrap_or_default() } else { Vec::new() };
            if !replayed.is_empty() {
                log::debug!("replay frame {k}: {} sounds", replayed.len());
            }
            return replayed;
        }
        let sounds = game.sound.as_ref().map(|s| s.heard.clone()).unwrap_or_default();
        // log them with the frame the game just recorded (a new round starts the record again)
        if game.recorded_total < self.logged {
            self.log.clear();
            self.logged = 0;
        }
        if game.recorded_total > self.logged {
            while self.logged + 1 < game.recorded_total {
                self.log.push_back(Vec::new());
                self.logged += 1;
            }
            self.log.push_back(sounds.clone());
            self.logged += 1;
            while self.log.len() > game.recorded.len() {
                self.log.pop_front();
            }
        }
        sounds
    }
}

/// Round 30: what `draw-scene` handled, summed over a one-second window and
/// logged once a second while profiling (the select-step counts model). The
/// sub-phase marks (`scene-place`, `scene-lists`, ...) split the old
/// `draw-scene` span; their sum is the old total, so rounds stay comparable.
/// Counts are only accumulated while profiling, so the cost otherwise is one
/// boolean read a frame.
/// Round 31: what `place_people` did with each background person, as an
/// exact partition: `total == no_walker_body + hidden + no_clip + posed` and
/// `posed == skipped + queued + direct` (the bone-write outcome). Logged
/// once a second as `draw-people counts` beside the draw-scene counts, so
/// the scene-place cost can be read against how many people were actually
/// posed and how their bone writes went out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PlacePeopleStats {
    total: u64,
    no_walker_body: u64,
    hidden: u64,
    no_clip: u64,
    posed: u64,
    skipped: u64,
    queued: u64,
    direct: u64,
    /// Round 35: retained-scratch capacity (pose+skin) and growth events this frame.
    scratch_cap: usize,
    scratch_grew: u32,
}

impl PlacePeopleStats {
    fn partitions(&self) -> bool {
        self.total == self.no_walker_body + self.hidden + self.no_clip + self.posed && self.posed == self.skipped + self.queued + self.direct
    }
}

#[derive(Default)]
struct DrawSceneCounts {
    since: Option<Instant>,
    mode: &'static str,
    frames: u64,
    sky: u64,
    statics: u64,
    models: u64,
    strips: u64,
    people: u64,
    /// Round 31: the place_people partition (see `PlacePeopleStats`).
    people_total: u64,
    people_no_walker_body: u64,
    people_hidden: u64,
    people_no_clip: u64,
    people_posed: u64,
    people_skipped: u64,
    people_queued: u64,
    people_direct: u64,
    people_scratch_grew: u64,
    flare: u64,
    backdrop: u64,
    grass: u64,
}

struct App {
    assets: Assets,
    models: [usize; 2],
    /// The sandbox's tag partners (`--models A,B,C,D`: a tag battle, Tekken Tag's).
    tag_models: Option<[usize; 2]>,
    /// Tekken Tag's front end: the run whose fight this is.
    ttt_run: Option<ttt::Run>,
    stage: usize,
    /// Round-start camera fly-in variant for the sandbox, or None to skip it.
    intro: Option<usize>,
    /// Start in the sandbox (free fight) instead of the title.
    sandbox: bool,
    window: Option<Arc<Window>>,
    /// The graphics settings in use (the save's, over them the command line's).
    graphics: graphics::Graphics,
    /// What the display and the GPU allow (the graphics settings are fitted to it).
    display: graphics::Display,
    /// `--graphics recommended|default`: the settings start from these (made once the screen and the GPU are
    /// known), the command line's other graphics options over them (`graphics_args`).
    graphics_preset: Option<graphics::Preset>,
    graphics_args: Vec<String>,
    /// In a browser: full screen asked for, waiting for the player's input (a browser enters it only on one).
    #[cfg(target_arch = "wasm32")]
    fullscreen_pending: bool,
    /// In a browser: the page's view last seen (CSS pixels), and whether the player made the browser itself full
    /// screen (F11, its menu): the canvas then fills it, the chosen size back when it leaves.
    #[cfg(target_arch = "wasm32")]
    page_view: [u32; 2],
    #[cfg(target_arch = "wasm32")]
    page_fullscreen: bool,
    /// (an element of the page full screen, last seen)
    #[cfg(target_arch = "wasm32")]
    page_api: bool,
    renderer: Option<Renderer>,
    scene: Option<Scene>,
    fight: Option<Fight>,
    /// Menus (title, select, continue, ending); None while fighting.
    screen: Option<Screen>,
    roster: Roster,
    art: Option<Art>,
    hud: Hud,
    /// VS MODE fights so far ("FIGHT n" on the VS screen).
    vs_fights: u32,
    /// VS MODE's win tally of this session.
    vs_record: grid::VsRecord,
    /// The Team Battle / Time Attack / Survival run in progress.
    run: Option<modes::Run>,
    /// The best times and the survival top ten (the save).
    records: save::Records,
    /// Ball: which sides the CPU plays, and how often each character was drawn as its opponent
    /// (ctx+0x44 + 2c, the least drawn come first).
    ball_cpu: [bool; 2],
    ball_counts: Vec<u32>,
    /// Arcade: which sides the CPU plays (its select's: a side nobody plays; a challenger in, neither; after the
    /// challenge, the loser's).
    arcade_cpu: [bool; 2],
    /// Force: the run in progress and its data (force.json).
    force: Option<forcerun::ForceRun>,
    /// Testing (`--ko-boss`): a Force boss goes down as soon as it is in.
    force_ko_boss: bool,
    force_data: Option<Arc<kumite_game::force::ForceData>>,
    /// TAG BRAWL's match in progress (OpenKumite's own mode).
    tag: Option<tagrun::TagRun>,
    seed: u32,
    keys: HashSet<KeyCode>,
    /// Keys pressed since the last step, so a tap shorter than one 60 Hz frame is not lost.
    tapped: HashSet<KeyCode>,
    /// Online: START pressed by this computer's players (0, 1) for the next frame's pads (it skips a replay or a win
    /// pose on every computer's same frame).
    net_start: [bool; 2],
    /// Online: a match over here, its session polled a while more ([`App::linger_net`], [`LINGER`]).
    net_linger: Option<Linger>,
    script: Vec<Pad>,
    p2_script: Vec<Pad>,
    debug: Debug,
    /// The diagnostic log's menu open (the LOG button on the touchpad;
    /// round 22, Job 0). Android-only (the menu is Android-only); the
    /// `allow` keeps the non-Android build warning-free, as `mod touchpad`.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    log_menu_open: bool,
    /// The draw-scene counts window (round 30).
    scene_counts: DrawSceneCounts,
    /// Round 35: the retained skin vector every per-frame draw site reuses
    /// (fighters, select, ending, embu, Bowl — was a fresh Vec<Mat4> each).
    skin_scratch: kumite_assets::PoseScratch,
    /// The log menu's last export result (shown until the next export).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    log_export_msg: Option<String>,
    egui: Option<EguiLayer>,
    catalog: Catalog,
    ai: Arc<kumite_sim::ai::AiData>,
    sound: Option<Arc<kumite_game::sound::SoundData>>,
    /// The boss-change scene's data (scenes.json).
    boss_change: Option<kumite_game::scene::BossChangeData>,
    /// The attract loop: its state, the embu's data and the one running, the demo fight's P1 list (character ids).
    attract: Attract,
    /// The records screen comes next (after a result screen or the staff roll) after these black frames, and its
    /// music (a new record's BGM 2).
    open_records: Option<u32>,
    records_music: Option<usize>,
    /// EXIT was chosen: steps left until the game closes (its sound plays out first).
    quit_in: Option<u32>,
    /// The Theater's music player: the BGM id and column playing.
    theater_music: Option<(usize, usize)>,
    /// The staff roll's BGM once started.
    roll_music: Option<usize>,
    /// The character id of a lost 1P session under CONTINUE? (counted as played at GAME OVER).
    continue_player: Option<usize>,
    /// Arcade cleared or a Team Battle match over: the frames the last picture still holds before what follows (round
    /// state 9, [`load_hold`]).
    ending_hold: u32,
    embu_data: Option<Arc<kumite_game::embu::EmbuData>>,
    embu: Option<EmbuRun>,
    /// Tekken Tag's ending playing.
    ttt_ending: Option<EndingRun>,
    /// Tekken Bowl, while it plays.
    bowl: Option<BowlRun>,
    /// Tekken Tag's select: its 3D characters, and their GPU models by model record.
    posers: ttt::Posers,
    poser_models: HashMap<usize, SkinnedModel>,
    attract_demo_list: Vec<usize>,
    /// The attract demo's CPU level (attract.json `demo_fight.ai_level`).
    attract_demo_level: usize,
    /// The attract loop's steps (attract.json `cycle.steps`).
    attract_steps: Vec<serde_json::Value>,
    /// In a browser the renderer is created asynchronously and lands here.
    #[cfg(target_arch = "wasm32")]
    pending_renderer: std::rc::Rc<std::cell::RefCell<Option<Renderer>>>,
    /// Hit sparks, dust, shakes, the hit light.
    vfx: Option<kumite_game::vfx::Vfx>,
    /// Tekken Tag's characters' effect sheets as loaded, by file (none: not readable).
    effect_sheets: HashMap<String, Option<Arc<kumite_render::Texture>>>,
    /// The pads' vibration (the original's patterns, gamedata/rumble.json), and whether a fight was on last step
    /// (leaving it stops everything, as 0x80028F5C at a mode change).
    rumble: kumite_game::rumble::Rumble,
    rumble_fight: bool,
    /// The tag brawl's stage when a headless check names one (`--screen tag --stage N`).
    tag_stage: Option<usize>,
    /// `--hash-log N`: the fight's state hash logged every N fight steps (the determinism check).
    hash_every: Option<u64>,
    /// Each stage's light for the fighters (stages.json `light`: the original's table 0x80096C78).
    stage_lights: std::collections::HashMap<usize, (Option<kumite_render::StageLight>, Option<kumite_render::Shadow>, Option<[u8; 3]>)>,
    /// Tekken Tag's scenes' lights by arena and the characters' greys ([`scene_lights`]).
    scene_lights: (std::collections::HashMap<usize, kumite_render::StageLight>, Vec<f32>),
    /// Testing: the round's clock (seconds) and the rounds to win, for every fight.
    round_time: Option<u32>,
    rounds: Option<u32>,
    /// `--ai`: the seats the AI plays offline (1P..4P), every match (shortcut: one started from the menus too,
    /// for the program's run; a demo or test starts with `--mode`).
    ai_seats: [Option<replay::AiSeat>; 4],
    hash_steps: u64,
    hash_detail: bool,
    /// `--net-delay`, `--net-jitter`, `--net-loss`: a room's matches over a bad connection (testing).
    #[cfg(not(target_arch = "wasm32"))]
    net_bad: (std::time::Duration, std::time::Duration, f32),
    /// Online play (rollback over UDP; the sync test): the fight's frames come from its session.
    net: Option<netplay::NetPlay>,
    /// `--online ROOM`: the room, until the other player is there.
    /// Online: the room (its computers, the host's keys and matches), and the mode it plays now.
    room: Option<room::Room>,
    online_mode: Option<room::OnlineMode>,
    /// Online: the frames left on the setup screen (shown everywhere; the host's running out finishes it).
    setup_clock: Option<u32>,
    /// Force's bosses as loaded (by model record).
    actor_cache: std::cell::RefCell<HashMap<usize, kumite_game::Actor>>,
    /// The fight preload (round 24, Design 2): the next fight's fighters, parsed on the
    /// workers from the VS screen on, so the loading screen does not pay the 4-7 s
    /// `Actor::load` cost. The results drain into `actor_cache` on the main thread (the
    /// RefCell never crosses threads); `load_inner` uses the cache and falls back to a
    /// synchronous load for fighters that are not ready yet. Two workers (round 25), so
    /// the active pair finishes at ~2 s and the bench follows — the active pair is
    /// requested first, the bench second.
    fighter_preload: Preloader<usize, anyhow::Result<kumite_game::Actor>>,
    /// The loading screen's deadline for the fight preload (round 25, Claude reply #8
    /// §1b): the screen waits while any fight record is pending, but a dead or failed
    /// worker must not hang the fight forever — after 20 s the fight loads synchronously.
    preload_gate: preload::WaitGate,
    /// The App's epoch (round 25): the `WaitGate`'s clock — `started.elapsed()` is the
    /// `now` it is asked about. `last` is a per-frame clock, not an epoch, so it cannot
    /// serve here.
    started: Instant,
    /// Fight records whose preload failed or panicked (round 25, Claude reply #8 §1):
    /// never re-requested — a permanently failed record would otherwise be re-queued
    /// every fight. The synchronous fallback in `load_actor` still loads it, so a stale
    /// entry only costs a missed preload (cleared by restarting the app).
    failed: HashSet<usize>,
    /// The signalling server for rooms (`--signal`, else the default).
    signal: String,
    /// ONLINE's screen as it was when the match began: where the match (or a disconnect) comes back to.
    online_back: Option<Box<onlinemenu::OnlineMenu>>,
    /// Online: the other player met (the link, this side's player, both nicknames, the tally); the VS character
    /// select and the matches run over it until one leaves.
    /// `--mode`: what to start once the renderer is there.
    pending_launch: Option<launch::LaunchSpec>,
    /// `--replay ID|latest`: a replay to watch once the renderer is there.
    pending_replay: Option<String>,
    /// A fight (or a tag match) waiting for its files to arrive (a browser), started once they have.
    waiting: Option<Waiting>,
    gamepads: Option<gamepad::Gamepads>,
    audio: Option<audio::Audio>,
    /// Android: the app in the background, its window's surface gone (nothing drawn or stepped).
    suspended: bool,
    /// The Game data screen asked for (its button on the title and the main menu; a browser's is the page's).
    game_data: bool,
    /// What the Game data screen says when it opens (a fight that did not load).
    data_message: Option<String>,
    /// Free-camera drag: last cursor position while the left button is held.
    drag: Option<(f64, f64)>,
    cursor: (f64, f64),
    /// The free-camera drag pans (right button) instead of orbiting.
    drag_pan: bool,
    last: Instant,
    lag: Duration,
    /// Frames stepped, for the once-a-second status log.
    steps: u64,
    /// Catch-up statistics of the fixed-step loop (round 28, Claude reply #11 §4): only
    /// the step loop itself is timed, recorded and logged once a second while profiling.
    step_stats: kumite_render::diag::StepStats,
    step_stats_log: Option<Instant>,
    /// Round 31: the game-step probe baselines logged once, when profiling first turns on.
    probe_baselines_logged: bool,
    /// Scripted menu keys by frame (`--keys "30:start,60:b1"`), and the frame to quit at (`--quit-after`).
    key_script: Vec<(u64, usize, Option<Key>)>,
    quit_after: Option<u64>,
    /// `--play "40:2:common_162"`: start a move (by animation name) for a player at a fight step.
    play_script: Vec<(u64, usize, String)>,
    frames: u64,
    /// Logic steps since launch (the demo clock).
    logic_steps: u64,
    /// The session recorded as a demo (`--debug` / `--record-demo`), where `--record-demo` saves it, and a demo
    /// being played (`--demo`).
    demo_rec: Option<demo::DemoFile>,
    /// The match being recorded as a replay (its inputs are its bout's tape): what made it.
    replay_rec: Option<ReplayRec>,
    /// A replay about to load: `load` builds its match from the replay's parameters, not the mode's.
    replay_next: Option<Box<(replay::Entry, Arc<[kumite_game::bout::StepInput]>)>>,
    /// A replay being watched.
    replay_view: Option<Box<replay_view::View>>,
    /// The camera counters before the replay about to load (put back after it).
    replay_counters_before: Option<[usize; 3]>,
    /// A Force replay's players joining (the step before which, who), and the next one to come.
    replay_joins: Vec<(u64, u8)>,
    replay_join_next: usize,
    /// Joins replayed out of sight (the run-through, a seek): without their sound.
    replay_quiet: bool,
    /// The tag stage before a tag brawl's replay set its own (put back after it).
    replay_tag_stage: Option<Option<usize>>,
    /// The replays, open over the main menu.
    replays: Option<replay_view::Browser>,
    /// Keys are the game's again from then (a system dialog closed with one).
    keys_after: Option<Instant>,
    /// A replay to make a video of: its options being asked, and the export running (or just done).
    #[cfg(not(target_arch = "wasm32"))]
    video_dialog: Option<video_export::Dialog>,
    #[cfg(not(target_arch = "wasm32"))]
    video_export: Option<video_export::Export>,
    demo_out: Option<std::path::PathBuf>,
    demo_play: Option<demo::Playback>,
    /// Rewind buffer: the fight after each step (`--debug`), newest last; and the quick-saved fight.
    history: std::collections::VecDeque<Bout>,
    saved: Option<(Bout, [String; 2])>,
}

/// Fight states kept for rewinding (20 s).
const REWIND_FRAMES: usize = 1200;

/// A mesh of a stage that moves: its place in the scene's `sky`.
struct Moving {
    mesh: usize,
    kind: MovingKind,
}

enum MovingKind {
    /// Turned about `pivot` along `axis`, `rate` radians a frame, from the vertices as they were made — the
    /// turn now lives in the shader ([`Renderer::spin_mesh`]), so no vertex list is kept here.
    Spin { pivot: glam::Vec3, axis: glam::Vec3, rate: f32, period: Option<u32> },
    /// Its pictures, each shown for `step` frames.
    Frames { textures: Vec<Arc<kumite_render::Texture>>, step: u32 },
    /// Placed by its chain of joints (from its own axes, `vertices`), then by `place` (the stage's placement).
    /// `hidden`: the buffer already holds the zeroed vertices (round 29: a hidden Track
    /// mesh is zeroed once, not re-written every frame; `anim_per_mesh` restores that).
    Track { vertices: Vec<StaticVertex>, chain: Vec<kumite_assets::Joint>, place: glam::Mat4, hidden: std::cell::Cell<bool> },
}

/// A Spin mesh's turn as one matrix: the rotation about `pivot` along `axis` by `rate` radians a frame, at
/// `frame` (modulo `period`), as the shader turns its vertices by — the same turn the CPU used to bake into
/// the vertices (a turn's remainder, so the angle stays small).
fn spin_matrix(pivot: glam::Vec3, axis: glam::Vec3, rate: f32, frame: u64, period: Option<u32>) -> glam::Mat4 {
    let frame = period.map_or(frame, |p| frame % u64::from(p));
    let turn = glam::Quat::from_axis_angle(axis, (f64::from(rate) * frame as f64).rem_euclid(std::f64::consts::TAU) as f32);
    glam::Mat4::from_translation(pivot) * glam::Mat4::from_quat(turn) * glam::Mat4::from_translation(-pivot)
}

/// The stage-load animation census (round 29, Claude reply #12): how many sky meshes
/// move, of which kind, and how many texture channels on how many distinct textures —
/// the counts that size `animate`'s per-frame work, so the next log can convict a suspect.
fn log_animation_census(moving: &[Moving], channels: &[(kumite_assets::TextureChannel, Arc<kumite_render::Texture>, Vec<kumite_assets::Image>, Option<usize>)], sky: usize) {
    let (spin, frames, track) = moving.iter().fold((0usize, 0usize, 0usize), |(s, f, t), m| match m.kind {
        MovingKind::Spin { .. } => (s + 1, f, t),
        MovingKind::Frames { .. } => (s, f + 1, t),
        MovingKind::Track { .. } => (s, f, t + 1),
    });
    let mut seen: Vec<*const kumite_render::Texture> = Vec::new();
    let mut texels = 0u64;
    for (_, t, _, _) in channels {
        let ptr = Arc::as_ptr(t);
        if !seen.contains(&ptr) {
            seen.push(ptr);
            let [w, h] = t.dimensions();
            texels += u64::from(w) * u64::from(h);
        }
    }
    log::info!(
        "stage animation: {} of {sky} sky meshes move (spin {spin}, frames {frames}, track {track}); {} texture channels on {} distinct textures ({} Mtexels in all)",
        moving.len(),
        channels.len(),
        seen.len(),
        texels / 1_000_000
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageMeshVisibility {
    Full,
    Hidden,
    StaticsOnly,
}

/// Choose a borrowed stage-mesh view for the three list states used by the frame selection:
/// ordinary full stage, hidden stage, and Force's final round (statics without sky).
fn frame_mesh_lists<'a, T, M>(sky: &'a [T], statics: &'a [T], visibility: StageMeshVisibility, models: M) -> (kumite_render::MeshList<'a, T>, kumite_render::MeshList<'a, T>, M) {
    let (sky, statics) = match visibility {
        StageMeshVisibility::Full => (kumite_render::MeshList::slice(sky), kumite_render::MeshList::slice(statics)),
        StageMeshVisibility::Hidden => (kumite_render::MeshList::slice(&[]), kumite_render::MeshList::slice(&[])),
        StageMeshVisibility::StaticsOnly => (kumite_render::MeshList::slice(&[]), kumite_render::MeshList::slice(statics)),
    };
    (sky, statics, models)
}

impl Scene {
    /// Rebuild the strips list from the stage's statics and sky (round 25, DeepSeek reply
    /// #2 §3): call it once the two Vecs are final — at the end of `stage_scene_with`,
    /// and after any later push to `sky` (`scene_props`, the Bowl's ball/pins/deck).
    /// Batching never invalidates it: `build_batches` keeps separate batch buffers and
    /// does not touch these Vecs or any `blend`/`late` flag.
    fn rebuild_strips(&mut self) {
        self.strips_statics = kumite_render::build_strips(&self.statics, &self.sky, &mut self.strips);
    }

    /// The stage's moving meshes as they are now.
    /// shortcut: by the game's steps since the stage was loaded (held through a pause), not the fight's frames: they
    /// do not follow a replay's seeking; upgrade: the fight's frame counter.
    fn animate(&mut self, r: &Renderer) {
        let frame = self.frame;
        // (round 29: per-part accounting while profiling — which part of animate eats
        // the frame; the residual draw-poses minus animate is faces/swaps/props)
        let prof = r.profiling();
        let mut f = anim_profile::AnimFrame { channels_total: u32::try_from(self.channels.len()).unwrap_or(u32::MAX), ..Default::default() };
        let legacy = r.anim_per_mesh();
        // (only the Track meshes read these: the places from the arena's objects, their fades and
        // shears — three HashMaps built every frame before, even on stages with no Track mesh)
        let has_track = self.moving.iter().any(|m| matches!(m.kind, MovingKind::Track { .. }));
        let t = anim_profile::stamp(prof);
        let (fades, over, shears): (HashMap<String, f32>, HashMap<String, glam::Mat4>, HashMap<String, glam::Vec3>) = if has_track {
            // (the camera's turn about y: what King's clouds turn from)
            let inv = self.view_proj.inverse();
            let to = inv.project_point3(glam::Vec3::Z) - inv.project_point3(glam::Vec3::ZERO);
            let places = self.objects.as_ref().map(|m| m.places(to.x.atan2(to.z))).unwrap_or_default();
            (
                places.iter().map(|(n, _, f)| (n.clone(), *f)).collect(),
                places.into_iter().map(|(n, m, _)| (n, m)).collect(),
                self.objects.as_ref().map(|m| m.shears().into_iter().collect()).unwrap_or_default(),
            )
        } else {
            (HashMap::new(), HashMap::new(), HashMap::new())
        };
        if has_track {
            f.maps.note(0, anim_profile::since(prof, t));
        }
        // (Tekken Tag's texture channels: the frame's texels into their texture's rectangle when it changes.
        // Round 29: one mip rebuild per texture per frame, after every rectangle is in its texels —
        // the same final mips as rebuilding after each; `mips_each` restores the old way. At the
        // 10-step cap nearly every channel changes every draw, so the rebuilds fed the slowdown.)
        let t = anim_profile::stamp(prof);
        let each = r.mips_each();
        let mut mip_pending: Vec<Arc<kumite_render::Texture>> = Vec::new();
        for (c, texture, frames, shown) in &mut self.channels {
            let k = match c.channel {
                // (a still one: as the arena's task (the weather) sets it)
                Some(n) => self.weather.as_ref().and_then(|w| w.channel_frame(n)).unwrap_or(c.start as usize),
                None => kumite_assets::channel_frame(c.frames as u32, c.speed, c.start, frame),
            };
            if let (false, Some(img)) = (*shown == Some(k), frames.get(k)) {
                if each {
                    r.update_texture(texture, c.rect, &img.rgba);
                } else if r.update_texture_rect(texture, c.rect, &img.rgba) && !mip_pending.iter().any(|pending| Arc::ptr_eq(pending, texture)) {
                    mip_pending.push(Arc::clone(texture));
                }
                f.channels.items += 1;
                f.channels.bytes += img.rgba.len() as u64;
                *shown = Some(k);
            }
        }
        f.channels.us = anim_profile::since(prof, t);
        let t = anim_profile::stamp(prof);
        for pending in &mip_pending {
            r.rebuild_mips(pending);
            f.mips.items += 1;
        }
        f.mips.us = anim_profile::since(prof, t);
        // (one scratch for the moved vertices, reused for every moving mesh: a fresh Vec per mesh per
        // frame before, plus move_mesh's own fresh positions Vec)
        let mut moved: Vec<StaticVertex> = Vec::new();
        for m in &self.moving {
            let Some(mesh) = self.sky.get_mut(m.mesh) else { continue };
            match &m.kind {
                MovingKind::Spin { pivot, axis, rate, period } => {
                    let t = anim_profile::stamp(prof);
                    // (the turn as one matrix: the shader turns the mesh's vertices by it, and the sort turns
                    // its positions by it — the vertices themselves are never rewritten now)
                    r.spin_mesh(mesh, spin_matrix(*pivot, *axis, *rate, frame, *period));
                    f.spin.note(64, anim_profile::since(prof, t));
                }
                MovingKind::Frames { textures, step } => {
                    let t = anim_profile::stamp(prof);
                    if let Some(tex) = textures.get((frame / u64::from(*step)) as usize % textures.len().max(1)) {
                        mesh.set_texture(tex.clone());
                    }
                    f.frames.note(0, anim_profile::since(prof, t));
                }
                MovingKind::Track { vertices, chain, place, hidden } => {
                    let t = anim_profile::stamp(prof);
                    // (an arcade stage's helicopter, `ko_flight_K`: neither drawn nor moved until the round is over
                    // (0x801E2A2C), then the way K picked when the round started, from its first key, held on its last)
                    let way = chain.first().and_then(|j| j.name.strip_prefix("ko_flight_")).and_then(|k| k.parse::<u64>().ok());
                    let frame = match (way, self.ko) {
                        (None, _) => frame,
                        (Some(k), Some(ko)) if Some(k) == self.way => (frame - ko).min(chain[0].translations.len().saturating_sub(2) as u64),
                        _ => {
                            // hidden: after the first such frame the buffer already holds zeros,
                            // and nothing moved it since (round 29; skipping also stops the
                            // generation bumps, so the sort-skip can fire for this mesh)
                            if hidden.get() && !legacy {
                                f.track.note(0, anim_profile::since(prof, t));
                                continue;
                            }
                            moved.clear();
                            moved.extend(vertices.iter().map(|v| StaticVertex { pos: [0.0; 3], ..*v }));
                            r.move_mesh(mesh, &moved);
                            hidden.set(true);
                            f.track.note((moved.len() * std::mem::size_of::<StaticVertex>()) as u64, anim_profile::since(prof, t));
                            continue;
                        }
                    };
                    let m = kumite_assets::Joint::chain_with(chain, frame, *place, self.eye, &|name| over.get(name).copied());
                    // (a fading object: its colours times its brightness)
                    let k = chain.last().and_then(|j| fades.get(&j.name)).copied().unwrap_or(1.0);
                    // (a swaying lantern: sheared in its own axes by its height)
                    let shear = chain.last().and_then(|j| shears.get(&j.name)).copied().unwrap_or(glam::Vec3::ZERO);
                    moved.clear();
                    moved.extend(vertices.iter().map(|v| {
                        let p = glam::Vec3::from(v.pos);
                        StaticVertex { pos: m.transform_point3(p + shear * p.y).to_array(), color: v.color.map(|c| c * k), ..*v }
                    }));
                    r.move_mesh(mesh, &moved);
                    hidden.set(false);
                    f.track.note((moved.len() * std::mem::size_of::<StaticVertex>()) as u64, anim_profile::since(prof, t));
                }
            }
        }
        if prof {
            let profile = self.anim_profile.get_or_insert_with(Default::default);
            profile.record(&f);
            if let Some((frames, text)) = profile.report(anim_profile::clock_us(), 1_000_000) {
                log::info!("{text}; {}", r.take_write_counters().summary(frames));
            }
        }
    }

    /// The background characters where their scripts have them, moved with the arena by `arena` (m, its drawn
    /// place: the arena follows the fighters, and its people with it, as PCSX2 shows them far out). Those farther than
    /// `hud`'s depth (eye, forward, metres) are drawn behind the HUD, the others over it. In a fight (`cut`: the eye,
    /// the way it looks and [`kumite_game::people_cut`]) one whose box's corners are all nearer than the cut is hidden
    /// (0x34B3F8 on its eight corners from 0x3D9BE8).
    fn place_people(&mut self, r: &Renderer, arena: glam::Vec3, hud: Option<(glam::Vec3, glam::Vec3, f32)>, cut: Option<(glam::Vec3, glam::Vec3, f32)>) -> PlacePeopleStats {
        let mut stats = PlacePeopleStats::default();
        for p in &self.people {
            stats.total += 1;
            let (Some((motion, f, at, heading)), Some((_, ch, model, clips, [lo, hi]))) = (p.walker.now(), p.body()) else {
                stats.no_walker_body += 1;
                continue;
            };
            // shortcut: a person is behind or before the HUD as a whole, by its root (the PS2 tests each pixel), upgrade
            // with a depth-tested 2D
            model.set_early(hud.is_none_or(|(eye, forward, d)| (at + arena - eye).dot(forward) > d));
            let Some(&clip) = clips.get(&motion) else {
                stats.no_clip += 1;
                continue;
            };
            let place = glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_y(heading.to_radians()), at + arena);
            let corners = (0..8).map(|k| glam::Vec3::select(glam::BVec3::new(k & 1 != 0, k & 2 != 0, k & 4 != 0), *hi, *lo));
            // (and one the camera cannot see is not posed, skinned or drawn: its bind-pose box dilated by half a
            // metre, a limb's swing past it, through the arena's view — the view here is the frame's, set just
            // before this call; the smooth camera lags it by at most a frame's move, inside the half metre)
            let seen = {
                let m = glam::Vec3::splat(0.5);
                let arena_place = glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_y(heading.to_radians()), at);
                !off_screen([*lo - m, *hi + m], arena_place, self.view_proj)
            };
            p.hidden.set(!seen || cut.is_some_and(|(eye, forward, d)| corners.map(|c| place.transform_point3(c)).all(|c| (c - eye).dot(forward) < d)));
            if p.hidden.get() {
                stats.hidden += 1;
                continue;
            }
            // (0x3D9AA8: the root's motion times the model's scale; round 35: into
            // the scene's retained scratch, bit-identical matrices)
            self.pose_scratch.pose(ch, clip, f, false);
            let root = ch.nodes.iter().position(|n| n.parent.is_none()).and_then(|k| self.pose_scratch.pose.get(k)).map_or(glam::Vec3::ZERO, |m| m.w_axis.truncate());
            let shift = glam::Mat4::from_translation(root * (p.walker.scale() - 1.0));
            for m in &mut self.pose_scratch.pose {
                *m = shift * *m;
            }
            stats.posed += 1;
            self.pose_scratch.skin(ch, place);
            match r.update_bones_queued(model, &self.pose_scratch.skin) {
                kumite_render::BoneWrite::Skipped => stats.skipped += 1,
                kumite_render::BoneWrite::Queued { .. } => stats.queued += 1,
                kumite_render::BoneWrite::Direct { .. } => stats.direct += 1,
            }
        }
        stats.scratch_cap = self.pose_scratch.pose.capacity() + self.pose_scratch.skin.capacity();
        stats.scratch_grew = self.pose_scratch.take_grew();
        debug_assert!(stats.partitions());
        stats
    }
}

impl App {
    fn game(&self) -> Option<&Game> {
        self.fight.as_ref().map(|f| &f.bout.game)
    }

    /// Load characters + stage and build the bout (sandbox when `setup` is None).
    /// Load the fight (after the VS screen) — the VS→fight transition, where the ~10 s ANR stall
    /// sits. The whole load runs inside a named watchdog phase; the sub-steps below name their
    /// own phases, so logcat says which one the main thread was in. (Round 21.)
    fn load(&mut self, r: &Renderer, setup: Option<FightSetup>, ladder: Vec<usize>) -> Result<()> {
        kumite_render::watchdog::scope("load-fight", || self.load_inner(r, setup, ladder))
    }

    fn load_inner(&mut self, r: &Renderer, setup: Option<FightSetup>, ladder: Vec<usize>) -> Result<()> {
        self.history.clear();
        let setup_partners = setup.as_ref().and_then(|s| s.partners);
        let (models, stage) = match &setup {
            Some(s) => {
                let m = |k: usize| {
                    let (c, costume) = s.players[k];
                    let ch = &self.roster.characters[c];
                    ch.costumes[costume.min(ch.costumes.len() - 1)]
                };
                ([m(0), m(1)], s.stage)
            }
            None => (self.models, self.stage),
        };
        let t = Instant::now();
        // (round 24, Design 2: the fighters the worker finished go in preloaded; the rest
        // load synchronously, as before — `load_fight` already waited for the pending ones,
        // so a synchronous load here is only a fighter that failed or was never requested)
        let preloaded = [self.cached_actor(models[0]), self.cached_actor(models[1])];
        let mut game = kumite_render::watchdog::scope("load-fighters", || Game::load_with(&self.assets, models, preloaded))?;
        // (an arcade arena or Tekken Ball's court in Tekken Tag: the camera row and floor sounds of the arena it stands in)
        let court = self.roster.ttt.as_ref().is_some_and(|d| d.ball == Some(stage));
        let arena = if self.ttt_arcade(stage).is_some() || court { ttt::ARCADE_STAND_IN } else { stage };
        game.set_arena(arena);
        // (Tekken Ball there: Tekken 3's camera, as the slice brings it; an older slice keeps Tekken Tag's)
        let ball_camera = self.assets.root.join("gamedata/ball_camera.json");
        if court && kumite_fs::exists(&ball_camera) {
            game.load_camera(&ball_camera)?;
        }
        game.handicap = setup.as_ref().map_or([100; 2], |s| s.handicap);
        if let Some(s) = setup.as_ref().filter(|s| s.mode == Mode::Versus) {
            game.max_health = s.handicap.map(|h| self.roster.vs_max_health(h));
        }
        if setup.is_none() {
            if let Some(v) = self.intro {
                game = game.with_intro(v, true);
            }
            if let Some(p) = self.tag_models {
                game.start_tag([self.load_actor(p[0])?, self.load_actor(p[1])?]);
            }
        }
        // Tekken Tag's front end: the run's tag partners, its rules (OPTIONS' FIGHT COUNT and ROUND TIME), the health
        // carried (Team Battle, Survival)
        let ttt = self.ttt_run.clone().filter(|_| setup.is_some());
        let mut ttt_rounds = None;
        if let (Some(run), Some(d)) = (&ttt, self.roster.ttt.as_ref()) {
            let model = |(c, k): (usize, usize)| self.roster.characters.get(c).and_then(|ch| ch.costumes.get(k).or(ch.costumes.first())).copied().unwrap_or(0);
            if let Some(b) = run.bench() {
                (game.tag_carry, game.solo) = (run.carry, run.solo());
                game.start_tag([self.load_actor(model(b[0]))?, self.load_actor(model(b[1]))?]);
            }
            let (r, clock) = run.rules(&d.round_frames);
            game.round_frames = clock.unwrap_or(u32::MAX / 2);
            game.start_health = run.health;
            (game.guard_damage, game.fight.guard_damage) = (run.guard_damage, run.guard_damage);
            ttt_rounds = Some(r);
        }
        // Mokujin at home (the second side's fighter is the host): the arcade ROM set's hidden arena, which the
        // arcade game gives no one. Only what is drawn: the fight's stage stays his.
        // shortcut: the second side's fighter is taken as the host, so Team Battle and the demo (the first side's
        // home) may show the arena for Yoshimitsu's forest, and the tag brawl never does; upgrade: setups name their host
        let hidden = setup.as_ref().is_some_and(|s| {
            let id = self.roster.characters[s.players[1].0].id;
            id as i64 == kumite_game::COPIER && s.stage == self.roster.home_stage(id, s.players[1].1)
        });
        let practice = self.roster.ttt.is_some() && setup.as_ref().is_some_and(|s| s.mode == Mode::Practice);
        let mut scene = kumite_render::watchdog::scope("stage-load", || self.stage_scene_with(r, stage, hidden, practice, &|p| p));
        game.fight.walls = scene.walls.clone();
        // (round 21: the skinned models are built inside the named phase, but the binding is
        // `skinned`, not `models` — `models` is the [usize; 2] record ids the roster lookups
        // and HudInfo below need, and rebinding it to the Vec<SkinnedModel> broke them)
        let (skinned, bench) = kumite_render::watchdog::scope("skinned-models", || (skinned_models(r, &game), game.tag_bench.iter().flatten().map(|a| skinned_body(r, &a.body)).collect::<Vec<_>>()));
        scene.models = skinned;
        scene.bench = bench;
        // Ball 2 ON 2: the four drawn as Force's actors (a GPU model per actor's body)
        if setup.as_ref().is_some_and(|s| s.partners.is_some()) {
            scene.models.clear();
            scene.force_models = Some(Default::default());
        }
        let names: [String; 2] = std::array::from_fn(|i| match &setup {
            Some(s) => self.roster.characters[s.players[i].0].name.clone(),
            // (a model without a name, Tekken Tag's: the roster's)
            None => match game.bodies[i].character.name.split(" (").next().filter(|n| !n.is_empty()) {
                Some(n) => n.to_string(),
                None => self.roster.characters.iter().find(|c| c.costumes.contains(&models[i])).map_or("?".into(), |c| c.name.clone()),
            },
        });
        // the run's rules: rounds, clock, full health, the health carried over (0x800516CC, rec10 0x800DA910)
        let mut rounds = ttt_rounds.unwrap_or(self.roster.modes.rounds_to_win);
        // Tekken 3's OPTION: FIGHT COUNT and ROUND TIME, which the mode's start copies into the fight (0x800DAF2C;
        // over 4, no limit: the timer does not count); Arcade's and VS's rounds, their clock and Team Battle's (the
        // modes with rules of their own set theirs below). Not online (each computer has its own options) nor in the
        // attract demo (its own)
        let options = self.roster.ttt.is_none() && self.room.is_none() && self.net.is_none();
        if options && setup.as_ref().is_some_and(|s| matches!(s.mode, Mode::Arcade | Mode::Versus | Mode::TeamBattle)) {
            let [count, time] = menu::rules();
            rounds = count as u32 + 1;
            game.round_frames = if time < 5 { (time as u32 + 2) * 600 } else { u32::MAX / 2 };
        }
        let run = self.run.as_ref().filter(|r| setup.as_ref().is_some_and(|s| s.mode == r.mode()));
        if let Some(run) = run {
            let (r, clock, max) = run.rules(&self.roster.modes);
            rounds = r;
            game.max_health = [Some(max); 2];
            game.start_health = run.start_health;
            if let Some(c) = clock {
                game.round_frames = c;
            }
        }
        // Ball: the ball, the clock off (round time option 5), 130 health
        if let (Some(s), Some(data)) = (setup.as_ref().filter(|s| s.mode == Mode::Ball), self.roster.ball.clone()) {
            let (kind, server) = s.ball.unwrap_or((0, 0));
            game.ball = Some(kumite_game::BallSetup { data, kind, server, rounds: 0 });
            game.round_frames = u32::MAX / 2;
            // (Tekken Tag: Tekken 3's health, which the ball's damage is made for)
            if self.roster.ttt.is_some() {
                game.max_health = [self.roster.ball_health; 2];
            }
            // (Tekken Tag has no effect atlas: the ball's untextured triangles take a white texel)
            if scene.effects.is_none() {
                scene.effects = Some(r.texture(1, 1, &[255; 4]));
            }
            // 2 ON 2: each side's partner (actor 3 beside P1, actor 2 beside P2), on the court every round
            if let Some(partners) = s.partners {
                let record = |p: (usize, usize)| {
                    let ch = &self.roster.characters[p.0.min(self.roster.characters.len() - 1)];
                    ch.costumes[p.1.min(ch.costumes.len() - 1)]
                };
                let partner = self.load_actor(record(partners.partners[0]))?;
                let extra = self.load_actor(record(partners.partners[1]))?;
                game.ball_team = Some([partner, extra]);
                game.ball_team_human = [partners.seats[3].is_some(), partners.seats[2].is_some()];
            }
        }
        // the K.O. collapse (ctx+0xB): set by Arcade, VS, Team, Time Attack and Survival; practice, the demo and
        // Ball fall through the air table
        game.ko_collapse = !matches!(setup.as_ref().map(|s| s.mode), Some(Mode::Practice | Mode::Watch | Mode::Ball));
        game.fight.ko_collapse = game.ko_collapse;
        // testing: `--round-time SECONDS`, `--rounds N` (not in an online room: each computer has its own command
        // line, and the match must be the same match on all)
        let testing = self.room.is_none();
        if let Some(t) = self.round_time.filter(|_| testing) {
            game.round_frames = t * 60;
        }
        let mut rounds = self.rounds.filter(|_| testing).unwrap_or(rounds);
        // a replay: the match as it was recorded (its parameters, not the mode's now), the camera counters as then
        let replaying = self.replay_next.as_ref().and_then(|n| match &n.0.file.game {
            replay::Match::Fight { params, .. } => Some(*params),
            _ => None,
        });
        if let Some(p) = replaying {
            (rounds, game.round_frames, game.max_health, game.start_health) = (p.rounds, p.round_frames, p.max_health, p.start_health);
            kumite_game::bout::set_counters(p.counters);
        }
        game.copy_seed = replaying.map_or(self.seed, |p| p.copy_seed);
        let (counters, round_frames, max_health, start_health, copy_seed) = (kumite_game::bout::counters(), game.round_frames, game.max_health, game.start_health, game.copy_seed);
        let mut bout = Bout::new(game, self.ai.clone(), rounds, setup.is_some());
        bout.team_lose = ttt.as_ref().is_some_and(|r| r.continues());
        bout.cpu_poses = setup.as_ref().is_some_and(|s| matches!(s.mode, Mode::TeamBattle | Mode::Survival));
        // (not in the attract demo, 0x3B5328's callers)
        bout.team_intro = self.roster.ttt.is_some() && setup.as_ref().is_none_or(|s| s.mode != Mode::Watch);
        match setup.as_ref().map(|s| s.mode) {
            // a game without its menus yet (Tekken Tag: no screens.json) plays its fight as a match
            None if self.roster.screens.is_null() => {}
            None => bout = bout.free_fight(),
            Some(Mode::Arcade) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                for k in (0..2).filter(|&k| self.arcade_cpu[k]) {
                    bout.set_cpu(k, Some((s.difficulty, s.level)));
                }
                // the last stage's boss turns into the one it becomes after the human's first round win (0x80051204;
                // one human, no challenger in)
                // shortcut: 1P's side only; a 2P who won a challenge meets the boss without its scene
                bout.interlude_check = self.arcade_cpu == [false, true]
                    && self.boss_change.as_ref().is_some_and(|d| s.level == d.trigger.stage_index && self.roster.characters.get(s.players[1].0).is_some_and(|c| c.id != d.becomes));
            }
            Some(Mode::Versus) => {}
            Some(Mode::ExtraLevels) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                bout.set_cpu(1, Some((s.difficulty, s.level)));
            }
            Some(Mode::TimeAttack | Mode::Survival) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                bout.set_cpu(1, Some((s.difficulty, s.level)));
                bout.interlude_check = s.mode == Mode::TimeAttack
                    && self.boss_change.as_ref().is_some_and(|d| s.level == d.trigger.stage_index && self.roster.characters.get(s.players[1].0).is_some_and(|c| c.id != d.becomes));
            }
            Some(Mode::Force) => {}
            Some(Mode::Ball) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                for (k, &cpu) in self.ball_cpu.iter().enumerate() {
                    if cpu {
                        bout.set_cpu(k, Some((s.difficulty, s.level)));
                    }
                }
                // 2 ON 2: a partner nobody plays is the CPU's
                if let Some(d) = s.partners {
                    bout.partner_cpu = d.seats[3].is_none().then(|| kumite_sim::ai::Ai::new(s.difficulty, s.level, 0));
                    bout.extra_cpu = d.seats[2].is_none().then(|| kumite_sim::ai::Ai::new(s.difficulty, s.level, 1));
                }
            }
            Some(Mode::TeamBattle) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                let humans = self.run.as_ref().map_or([true, false], |r| r.humans());
                for (k, human) in humans.iter().enumerate() {
                    if !human {
                        bout.set_cpu(k, Some((s.difficulty, s.level)));
                    }
                }
            }
            Some(Mode::Watch) => {
                let Some(s) = setup.as_ref() else { anyhow::bail!("the mode's setup is missing") };
                bout.set_cpu(0, Some((s.difficulty, s.level)));
                bout.set_cpu(1, Some((s.difficulty, s.level)));
            }
            Some(Mode::Practice) => {
                // (Tekken Tag's practice starts as a fight does, team intro, TAG BATTLE and READY!, as PCSX2 shows it;
                // then it never ends)
                if self.roster.ttt.is_some() {
                    (bout.free, bout.rounds_to_win) = (true, 1);
                } else {
                    bout = bout.free_fight();
                }
            }
        }
        // Tekken Tag: the CPU plays the sides no player picked for
        if let (Some(run), Some(s)) = (&ttt, setup.as_ref()) {
            for k in 0..2 {
                bout.set_cpu(k, run.cpu(k).then_some((s.difficulty, s.level)));
            }
        }
        if let (Some(p), Some(s)) = (replaying, setup.as_ref()) {
            for (k, &cpu) in p.cpu.iter().enumerate() {
                bout.set_cpu(k, cpu.then_some((s.difficulty, s.level)));
            }
            bout.interlude_check = p.interlude_check;
        }
        // the AI's seats (`--ai`, or the replay's): 1P, 2P, Ball 2 ON 2's partners (3P beside 1P, 4P beside 2P)
        if !matches!(setup.as_ref().map(|s| s.mode), None | Some(Mode::Watch | Mode::Practice)) {
            let seats = self.ai_seats();
            for (k, a) in seats.iter().take(2).enumerate() {
                if let Some(a) = a {
                    bout.set_cpu(k, Some((a.difficulty, a.level)));
                    bout.cpu[k] = Some(a.ai(k));
                }
            }
            if setup.as_ref().is_some_and(|s| s.partners.is_some()) {
                bout.partner_cpu = seats[2].map(|a| a.ai(0)).or(bout.partner_cpu.take());
                bout.extra_cpu = seats[3].map(|a| a.ai(1)).or(bout.extra_cpu.take());
            }
        }
        // every match of a mode with rounds is recorded (its inputs on the bout's tape), saved as a replay at its end
        // (a Tekken Tag match with its run: both teams)
        let recordable = matches!(setup.as_ref().map(|s| s.mode), Some(Mode::Arcade | Mode::Versus | Mode::TeamBattle | Mode::TimeAttack | Mode::Survival | Mode::Ball | Mode::ExtraLevels));
        self.replay_rec = None;
        if let (None, true, Some(s)) = (replaying, recordable, setup.as_ref()) {
            bout.tape = Some(Default::default());
            let params =
                replay::MatchParams { rounds, round_frames, max_health, start_health, cpu: [bout.cpu[0].is_some(), bout.cpu[1].is_some()], interlude_check: bout.interlude_check, counters, copy_seed };
            let game = replay::Match::Fight { setup: s.clone(), params, ladder: ladder.clone(), ttt: ttt.clone() };
            self.replay_rec = Some(ReplayRec { game, online: self.net.is_some() || self.room.is_some() });
        }
        log::info!("{:?} fight {} vs {} on stage {stage} loaded in {:.0} ms", setup.as_ref().map(|s| s.mode), names[0], names[1], t.elapsed().as_secs_f32() * 1000.0);
        let banks = models.map(|m| format!("m{m:03}"));
        let characters = models.map(|m| self.roster.characters.iter().find(|c| c.costumes.contains(&m)).map_or(0, |c| c.id));
        let voices = std::array::from_fn(|i| self.roster.voice_of.get(&models[i]).copied().unwrap_or(characters[i]));
        // fight music follows the character (BGM ids 7..27): the opponent's; the attract demo plays P1's
        let watch = setup.as_ref().is_some_and(|s| s.mode == Mode::Watch);
        // Team Battle: the music of the side whose member came in
        let incoming = match self.run.as_ref().map(|r| &r.kind) {
            Some(modes::Kind::Team(t)) => t.incoming,
            _ => 1,
        };
        // (the selection's BGM id: its descriptor's, 0x8004F2C0)
        let arcade = self.ttt_arcade(stage).and(ttt::arcade_bgm(stage));
        if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
            let k = if watch { 0 } else { incoming };
            let bgm = self.roster.bgm_of.get(&models[k]).or(self.roster.bgm_of.get(&models[0])).copied();
            // (Tekken Tag: the arena's)
            let arcade = arcade.and_then(|b| sound.music(b));
            // (Tekken Ball's court in Tekken Tag: Tekken 3 plays the opponent's theme, which Tekken Tag's fighters have
            // none of; the theme of the arena it stands in)
            // shortcut: Tekken Tag's music, not Tekken 3's; upgrade: the install brings Tekken 3's themes (440 MB)
            let track = sound.arena_music(stage).or(arcade).or_else(|| bgm.and_then(|b| sound.music(b))).or_else(|| sound.music_for(&names[k])).or_else(|| sound.arena_music(arena));
            audio.music(track);
        }
        if watch {
            // the attract demo's fighters have 125 health (0x800516CC)
            for f in &mut bout.game.fight.fighters {
                f.max_health = 125 * kumite_sim::ONE;
                f.health = 125 * kumite_sim::ONE;
            }
        }
        self.debug.infinite_health = setup.as_ref().is_some_and(|s| s.mode == Mode::Practice) || (setup.is_none() && self.debug.infinite_health);
        hand_arena(&scene, &mut bout.game);
        self.scene = Some(scene);
        let mut vfx = kumite_game::vfx::Vfx::new(&self.assets);
        vfx.set_stage(stage);
        bout.game.dust = vfx.tag_dust().filter(|_| bout.game.fight.data.tag_moves);
        self.vfx = Some(vfx);
        let mode = setup.as_ref().map(|s| s.mode);
        let info = HudInfo {
            models,
            costumes: models.map(|m| self.roster.costume_of.get(&m).copied().unwrap_or(0)),
            names: names.clone(),
            humans: [bout.cpu[0].is_none() && mode != Some(Mode::Watch), bout.cpu[1].is_none() && mode != Some(Mode::Practice)],
            demo: mode == Some(Mode::Watch),
            hidden: mode == Some(Mode::Practice),
            stage: (mode == Some(Mode::Arcade)).then(|| setup.as_ref().map_or(1, |s| s.level as u32 + 1)),
            partners: self.tag_models.filter(|_| setup.is_none()).map(|p| p.map(|m| self.roster.characters.iter().find(|c| c.costumes.contains(&m)).map_or("?".into(), |c| c.name.clone()))),
            ..Default::default()
        };
        let mut info = info;
        // arcade with 2P in it: a challenger's match shows no stage (WINNER and LOSER at its end, 0x8003E408); 2P's
        // run shows it over its own bar, PUSH START over the CPU's
        if mode == Some(Mode::Arcade) && self.roster.ttt.is_none() && self.arcade_cpu != [false, true] {
            info.under = if self.arcade_cpu == [true, false] { [hud::Under::Push, hud::Under::Stage(info.stage.unwrap_or(1))] } else { Default::default() };
            info.winner_labels = self.arcade_cpu == [false, false];
            info.stage = None;
        }
        info.ttt = self.roster.ttt.clone();
        info.ball_partners = setup.as_ref().and_then(|s| s.partners).map(|d| {
            d.partners.map(|(c, k)| {
                let m = self.roster.characters.get(c).and_then(|ch| ch.costumes.get(k).or(ch.costumes.last())).copied().unwrap_or(0);
                (m, self.roster.costume_of.get(&m).copied().unwrap_or(0))
            })
        });
        if let Some(run) = &ttt {
            info.stage = run.stage_number();
            info.time_base = run.timed().then_some(run.frames);
            info.partners = run.bench().map(|b| b.map(|p| self.roster.characters.get(p.0).map_or_else(String::new, |c| c.name.clone())));
        }
        if let Some(run) = self.run.as_ref().filter(|r| mode == Some(r.mode())) {
            self.mode_hud(&mut info, run);
        }
        if mode == Some(Mode::Ball) {
            // BALL on the human's side, the challenger invite on the CPU's (0x800B4D4C)
            let label = hud::Under::Label(self.roster.modes.ball_label.clone(), self.roster.modes.label_colour);
            info.under = match self.ball_cpu {
                [false, false] => [label, hud::Under::None],
                [false, true] => [label, hud::Under::Push],
                [true, false] => [hud::Under::Push, label],
                _ => Default::default(),
            };
        }
        self.hud.reset(&info);
        // (Tekken Tag's practice: a free fight, its menus not done)
        let practice = (mode == Some(Mode::Practice) && self.roster.ttt.is_none()).then(|| practice::Practice::new(practice::PracticeData::load(&self.roster.screens)));
        // the copying character (its voice row: sound.json's) picked with down held as the fight loads is wooden
        // (0x8002AA3C: pad bit 0x4000)
        let copy_row = self.sound.as_ref().and_then(|s| s.copy_row());
        let state = kumite_game::sound::SoundState { wooden: (0..2).map(|i| Some(voices[i]) == copy_row && self.down_held(i)).collect(), arena, ..Default::default() };
        if state.wooden.iter().any(|&w| w) {
            log::info!("a wooden copying character");
        }
        bout.game.sound = self.sound.clone().map(|d| Box::new(kumite_game::sound::FightSound::new(d, banks, voices, state)));
        self.fight = Some(Fight {
            bout,
            setup,
            ladder,
            names,
            info,
            pause: None,
            rules: false,
            reset: None,
            commands: None,
            command_list: false,
            scrolls: Default::default(),
            practice,
            ttt_practice: (mode == Some(Mode::Practice)).then(|| self.roster.ttt.as_deref().map(ttt::Practice::new)).flatten(),
            heard: Heard::default(),
            wins: None,
            characters,
            cutscene: None,
            seats: None,
            challenger: None,
            secondary: Default::default(),
            cloth: Default::default(),
        });
        // Ball 2 ON 2: the partners' voices
        if let (Some(f), Some(partners)) = (self.fight.as_mut(), setup_partners) {
            let voice = |p: (usize, usize)| {
                let c = &self.roster.characters[p.0.min(self.roster.characters.len() - 1)];
                let model = c.costumes[p.1.min(c.costumes.len() - 1)];
                (format!("m{model:03}"), self.roster.voice_of.get(&model).copied().unwrap_or(c.id))
            };
            if let Some(s) = f.bout.game.sound.as_mut() {
                (s.partner, s.extra) = (Some(voice(partners.partners[0])), Some(voice(partners.partners[1])));
            }
            f.seats = Some(partners.seats);
        }
        self.begin_replay();
        self.screen = None;
        Ok(())
    }

    /// A replay's match just loaded (a fight, a tag brawl, a Force stage): its inputs play it, and it is run
    /// through once first (the seek copies, the rounds, the check).
    fn begin_replay(&mut self) {
        let Some(next) = self.replay_next.take() else { return };
        let (entry, inputs) = *next;
        if let Some(t) = self.tag.as_mut() {
            t.game.play(inputs);
        } else if let Some(f) = self.fight.as_mut() {
            f.bout.play(inputs);
        } else if let Some(b) = self.bowl.as_mut() {
            b.play = Some(inputs);
        } else {
            return;
        }
        let before = self.replay_counters_before.take().unwrap_or_else(kumite_game::bout::counters);
        self.replay_view = Some(Box::new(replay_view::View::new(entry, before)));
        self.replay_join_next = 0;
        let t = Instant::now();
        self.replay_prepare();
        log::info!("replay run through in {:.0} ms", t.elapsed().as_secs_f32() * 1000.0);
    }

    /// The match being recorded was changed by a cheat or a debug tool: its inputs no longer make it, so it is not
    /// saved as a replay.
    fn spoil_replay(&mut self, why: &str) {
        if self.replay_rec.take().is_some() {
            log::info!("this match is not saved as a replay: {why}");
        }
    }

    /// The AI's seats of the match loading: a replay's, or `--ai`'s (offline).
    fn ai_seats(&self) -> [Option<replay::AiSeat>; 4] {
        match &self.replay_next {
            Some(next) => next.0.file.ai,
            None if self.room.is_none() && self.net.is_none() => self.ai_seats,
            None => [None; 4],
        }
    }

    /// A replay at its end: it stops there (paused), checked once against the recorded state.
    fn replay_ended(&mut self) {
        let hash = self.match_hash();
        if let Some(v) = self.replay_view.as_mut() {
            if !v.ended {
                v.ended = true;
                v.watched_ok = Some(hash == v.file.hash);
                log::info!("replay {}: watched to its end, the state as recorded: {:?}", v.id, v.watched_ok);
            }
        }
        self.debug.paused = true;
    }

    /// The replay's match as it is now, and the arena about it (a seek's copy).
    fn replay_snapshot(&self) -> Option<replay_view::Snapshot> {
        use replay_view::Match as M;
        let arena = self.scene.as_ref().map(|s| {
            let cloth = self.fight.as_ref().map(|f| f.cloth.borrow().clone()).or_else(|| self.tag.as_ref().map(|t| t.cloth.borrow().clone())).unwrap_or_default();
            Box::new(ArenaCopy { frame: s.frame, arena: s.arena, weather: s.weather.clone(), objects: s.objects.clone(), walkers: s.people.iter().map(|p| p.walker.clone()).collect(), cloth })
        });
        let game = if let Some(t) = self.tag.as_ref() {
            M::Tag(Box::new(t.game.clone()), Box::new(t.hud.clone()))
        } else if let Some(b) = self.bowl.as_ref() {
            M::Bowl(Box::new(b.scene.clone()), b.steps)
        } else {
            let f = self.fight.as_ref()?;
            let force = self.force.as_ref().filter(|_| self.force_fight()).map(|run| Box::new(run.clone()));
            M::Fight { bout: Box::new(f.bout.clone()), force, hud: Box::new(self.hud.state.clone()), heard: Box::new(f.heard.clone()) }
        };
        Some(replay_view::Snapshot { game, arena, vfx_seed: self.vfx.as_ref().map_or(1, |v| v.seed) })
    }

    fn replay_restore(&mut self, snap: replay_view::Snapshot) {
        use replay_view::Match as M;
        match snap.game {
            M::Tag(g, hud) => {
                if let Some(t) = self.tag.as_mut() {
                    (t.game, t.hud) = (*g, *hud);
                }
            }
            M::Fight { bout, force, hud, heard } => {
                if let Some(f) = self.fight.as_mut() {
                    (f.bout, f.heard) = (*bout, *heard);
                }
                if let Some(run) = force {
                    self.force = Some(*run);
                }
                self.hud.state = *hud;
            }
            M::Bowl(scene, steps) => {
                if let Some(b) = self.bowl.as_mut() {
                    // (the game over's places: taken again as it ends)
                    (b.scene, b.steps, b.top) = (*scene, steps, None);
                }
            }
        }
        if let (Some(a), Some(s)) = (snap.arena, self.scene.as_mut()) {
            let a = *a;
            (s.frame, s.arena, s.weather, s.objects) = (a.frame, a.arena, a.weather, a.objects);
            for (p, w) in s.people.iter_mut().zip(a.walkers) {
                p.walker = w;
            }
            if let Some(f) = self.fight.as_ref() {
                *f.cloth.borrow_mut() = a.cloth;
            } else if let Some(t) = self.tag.as_ref() {
                *t.cloth.borrow_mut() = a.cloth;
            }
        }
        if let Some(v) = self.vfx.as_mut() {
            v.seed = snap.vfx_seed;
        }
        // (the joins still to come: from this step on)
        let at = self.replay_played() as u64;
        self.replay_join_next = replay::joins_to_come(&self.replay_joins, at);
    }

    /// The steps the replay has played.
    fn replay_played(&self) -> usize {
        match (self.tag.as_ref(), self.fight.as_ref()) {
            (Some(t), _) => t.game.played(),
            (None, Some(f)) => f.bout.played(),
            _ => self.bowl.as_ref().map_or(0, |b| b.steps),
        }
    }

    /// The replay's match is at its end (where it was recorded to).
    fn replay_finished(&self) -> bool {
        match (self.tag.as_ref(), self.fight.as_ref()) {
            (Some(t), _) => t.game.finished() && t.game.phase_frame >= TAG_SAVED_AFTER,
            (None, Some(f)) => f.bout.finished(),
            _ => self.bowl.as_ref().is_none_or(|b| b.play.as_ref().is_none_or(|p| b.steps >= p.len())),
        }
    }

    /// The state hash a replay is checked by: the bout's, the tag brawl's, Tekken Bowl's.
    fn match_hash(&self) -> u64 {
        match (self.tag.as_ref(), self.fight.as_ref(), self.bowl.as_ref()) {
            (Some(t), _, _) => t.game.state_hash(),
            (None, Some(f), _) => f.bout.game.state_hash(),
            (None, None, Some(b)) => b.scene.bowl.hash(),
            _ => 0,
        }
    }

    /// The round on: the bout's, the tag brawl's.
    fn match_round(&self) -> u32 {
        match (self.tag.as_ref(), self.fight.as_ref()) {
            (Some(t), _) => t.game.round,
            (None, Some(f)) => f.bout.round,
            _ => 0,
        }
    }

    /// A Force replay's players joining before this step.
    fn replay_joins_due(&mut self) {
        let at = self.replay_played() as u64;
        while let Some(&(step, who)) = self.replay_joins.get(self.replay_join_next) {
            if !replay::join_due((step, who), at) {
                break;
            }
            self.replay_join_next += 1;
            match who {
                1 => self.join_force_partner(),
                p => self.join_force_player(usize::from(p)),
            }
        }
    }

    /// One step of the replay's match, its sounds not played (the run-through, a seek): the fight's or the tag
    /// brawl's, a Force stage's logic after it, then the HUD's (and the sounds' log) and the effects' (cleared after,
    /// for the rand state they leave).
    fn replay_sim_step(&mut self) {
        // (the arena as playing it moves it: its first step comes with the match's second, the match loaded in the
        // step after the arena's)
        if self.replay_played() > 0 {
            let _ = self.step_arena(false);
        }
        if self.bowl.is_some() {
            return self.bowl_step(Pad::default());
        }
        if let Some(t) = self.tag.as_mut() {
            t.game.step([Pad::default(); 4]);
            t.hud.step(&t.game, self.roster.ttt.as_deref().map_or(self.hud.data.bar_w(), ttt::bar_w));
            if let Some(v) = self.vfx.as_mut() {
                tag_vfx(v, &t.game);
            }
            return;
        }
        self.replay_quiet = true;
        self.replay_joins_due();
        self.replay_quiet = false;
        let Some(f) = self.fight.as_mut() else { return };
        f.bout.step([Pad::default(); 2]);
        if self.force_fight() {
            let (Some(run), Some(f)) = (self.force.as_mut(), self.fight.as_mut()) else { return };
            let ctx = ForceCtx::of(run);
            if let Some(st) = run.stage.as_mut() {
                let _ = force_sim(&self.roster, &self.assets, &self.actor_cache, &ctx, &mut f.bout, st, false);
            }
        }
        if let Some(f) = self.fight.as_mut() {
            f.step_sounds();
            self.hud.step(&f.bout);
            if let Some(v) = self.vfx.as_mut() {
                match f.bout.replay_frame() {
                    Some(r) => v.replay(&f.bout.game, r),
                    None => v.step(&f.bout.game),
                }
            }
        }
    }

    /// The run-through: the match played to its end once, a copy kept every so often and the rounds' starts
    /// noted, its end checked against the recorded state; then back to its start.
    fn replay_prepare(&mut self) {
        let Some(total) = self.replay_view.as_ref().map(|v| v.total) else { return };
        let Some(start) = self.replay_snapshot() else { return };
        let (mut snaps, mut rounds, mut round) = (vec![(0, start.clone())], Vec::new(), 0);
        for step in 0..total {
            if step > 0 && step % replay_view::SNAPSHOT_EVERY == 0 {
                if let Some(s) = self.replay_snapshot() {
                    snaps.push((step, s));
                }
            }
            self.replay_sim_step();
            let r = self.match_round();
            if r != round {
                round = r;
                rounds.push((step, r));
            }
        }
        let verified = self.replay_view.as_ref().is_some_and(|v| self.match_hash() == v.file.hash);
        if !verified {
            log::warn!("the replay's run-through ended in another state than recorded");
        }
        self.replay_restore(start);
        if let Some(v) = self.vfx.as_mut() {
            v.clear();
        }
        if let Some(v) = self.replay_view.as_mut() {
            (v.snapshots, v.rounds, v.verified) = (snaps, rounds, verified);
        }
    }

    /// Tekken Tag's arcade arena `stage`: the arcade pack's file of it (Tekken 3's stage ids are its own).
    fn ttt_arcade(&self, stage: usize) -> Option<String> {
        self.roster.ttt.as_ref().and_then(|_| ttt::arcade_file(stage))
    }

    /// Whether a stage mesh of `blend` with these converted vertices goes into the batcher, and
    /// whether it is a floor-cell mesh. Only blend 0 (opaque) and 4 (cut-out) batch
    /// (`static_batch::batchable`); a floor-cell mesh (any vertex's `cell.w > 0.5`) batches too.
    /// Round 23: every stage mesh on device has `cell.w > 0.5`, so excluding floor-cell meshes
    /// emptied the batcher entirely (0 meshes in, 0 batches out, on every stage) while the stage
    /// held thousands of meshes. Round 27: a floor-cell batch is no longer never culled — the
    /// main pass drops it when the frame's cell cull says every member is off-screen; only the
    /// floor-shadow pass keeps cell batches outright, because it renders to the shadow picture
    /// rather than the screen.
    fn batch_cells(blend: u8, vertices: &[kumite_render::StaticVertex]) -> Option<bool> {
        if !kumite_render::static_batch::batchable(blend, false, false, false) {
            return None;
        }
        Some(vertices.iter().any(|v| v.cell[3] > 0.5))
    }

    /// The batch grid cell size for a stage load (round 27, Claude reply #10): tiles by cell
    /// centre, ~reach/2 wide, so a batch's meshes sit in one cell window and the CPU cell cull
    /// can drop whole batches. With a floor reach, the tile is `reach * cfg.reach_tile`, never
    /// finer than the 1024-tile grid and clamped to 2..512 m; without one — or with
    /// `reach_tile` 0 (`noreach`), which turns the reach path off — the size comes from the
    /// stage's extent and the tile target, as before. The round-24 one-tile rule for
    /// all-floor-cell stages is gone: it made one batch per material key, which the cell cull
    /// could never drop (and its "at most two cells per key" claim was wrong — the plan tiles
    /// in 3D, so a key can straddle up to 8 cells).
    fn batch_cell_size(reach: Option<f32>, cfg: &kumite_render::static_batch::BatchConfig, bounds: &[[glam::Vec3; 2]]) -> f32 {
        kumite_render::static_batch::reach_tile_size(reach, cfg.reach_tile, kumite_render::static_batch::auto_cell_size(bounds, kumite_render::static_batch::MAX_REACH_TILES))
            .unwrap_or_else(|| kumite_render::static_batch::auto_cell_size(bounds, cfg.tiles))
    }

    /// A stage's meshes and the effect atlas (no fighters yet).
    fn stage_scene(&self, r: &Renderer, stage: usize) -> Scene {
        self.stage_scene_with(r, stage, false, false, &|p| p)
    }

    /// A Tag ending/embu scene supplies its own people after constructing the
    /// arena (round 35, Manus load audit): do not load and upload the arena's
    /// default crowd only to discard it in `ttt_scene`.
    fn stage_scene_without_default_people(&self, r: &Renderer, stage: usize) -> Scene {
        self.stage_scene_config(r, stage, false, false, true, &|p| p)
    }

    /// The stage's scene, its points placed by `place` (metres; Force's extra stages lay a level along their
    /// route).
    /// `hidden`: the arcade pack's hidden arena drawn in the stage's place (where the pack has it and the arcade
    /// stages are asked for). `practice`: Tekken Tag's practice, whose arena 8 shows its paintings blank.
    fn stage_scene_with(&self, r: &Renderer, stage: usize, hidden: bool, practice: bool, place: &dyn Fn(glam::Vec3) -> glam::Vec3) -> Scene {
        self.stage_scene_config(r, stage, hidden, practice, false, place)
    }

    /// `people_overridden`: the caller replaces `Scene.people` itself (a Tag
    /// ending/embu), so the arena's default crowd is not loaded at all.
    fn stage_scene_config(&self, r: &Renderer, stage: usize, hidden: bool, practice: bool, people_overridden: bool, place: &dyn Fn(glam::Vec3) -> glam::Vec3) -> Scene {
        // (round 30: stage-load is 0.63-1.26 s with only the batch build timed inside
        // it — split it, so the next log names the remainder before anything is
        // cached. One line per load; the marks are load-time only.)
        r.clear_strip_batches();
        let t_load = Instant::now();
        // (round 31: split people/prelude — effects atlas + scene init, the
        // arcade stage file, people, flare/weather — so the next log names
        // which part of the median 359 ms remains after the caches below)
        let (t_init, t_arcade): (Option<Instant>, Option<Instant>);
        let mut t_people_done: Option<Instant> = None;
        let (t_people, t_stage): (Option<Instant>, Option<Instant>);
        let (mut t_tex, mut t_sky, mut t_statics, mut t_batches, mut t_stats) = (None, None, None, None, None);
        // (Tekken Tag's fighters and actors lit by the scenes' table, 0x353E60 as the arena loads: in a fight
        // too, both sides' blocks hold its entry, not 0x416288's (PCSX2, arenas 0, 3, 10 and 14))
        let light = self.scene_lights.0.get(&stage).copied().or_else(|| self.stage_lights.get(&stage).and_then(|l| l.0));
        // every arena's fighters cast their shadows, in the game's look: one without its own (Tekken Tag's arcade
        // arenas) along the light they are lit by, Tekken Tag's darkening its most arenas' (0x46B280: 0x40 of 0x80)
        let shadow = self.stage_lights.get(&stage).and_then(|l| l.1).unwrap_or(kumite_render::Shadow {
            toward: light.map_or(kumite_render::DEFAULT_LIGHT, |l| l.toward),
            floor: 0.0,
            colour: glam::Vec3::ZERO,
            alpha: self.roster.ttt.is_some().then_some(0.5),
            around: None,
        });
        let mut scene = Scene {
            sky: vec![],
            moving: vec![],
            channels: vec![],
            anim_profile: None,
            frame: 0,
            ko: None,
            way: None,
            sky_base_y: 0.0,
            sky_y_scale: 1.0,
            sky_first: false,
            wall_z: None,
            sky_model: false,
            sky_cull: false,
            sky_floor_depth: false,
            z_guard: false,
            sky_picture: None,
            background: [0; 3],
            strip: None,
            camera_drum: false,
            floor_patch: None,
            floor_shading: None,
            floor_levels: None,
            fog: None,
            floor_period: None,
            statics: vec![],
            batched: None,
            strips: Vec::new(),
            strips_statics: 0,
            batch_ab: false,
            batch_ab_done: false,
            batch_order: Vec::new(),
            batch_ab_record: None,
            models: vec![],
            force_models: None,
            bench: vec![],
            bench_active: [0; 2],
            bench_posing: None,
            effects: effect_atlas(r, &self.assets.root.join("pictures/effects/atlas.png"), false),
            faces_shown: Default::default(),
            walls: None,
            camera_walls: None,
            cutaway: false,
            near_cut: None,
            light,
            shadow: Some(shadow),
            blob: None,
            people: vec![],
            pose_scratch: kumite_assets::PoseScratch::default(),
            flare: None,
            weather: None,
            eye: glam::Vec3::ZERO,
            view_proj: glam::Mat4::IDENTITY,
            arena: glam::Vec3::ZERO,
            objects: None,
        };
        t_init = Some(Instant::now());
        // the arcade game's stage in its place, when the arcade pack has one and the setting asks for it
        let hidden_asked = hidden;
        let hidden = hidden.then(|| self.assets.arcade_hidden()).flatten();
        // (Tekken Tag: the arcade stages are not its arenas' stand-ins, but arenas of their own)
        let arcade = (self.graphics.arcade_stages && self.roster.ttt.is_none()).then(|| hidden.or_else(|| self.assets.arcade_stage(stage))).flatten();
        let arcade = self.ttt_arcade(stage).map(|f| kumite_assets::Stage::load(&self.assets.root.join(f))).or(arcade);
        let arcade_none = arcade.is_none();
        t_arcade = Some(Instant::now());
        // (the arena's own model: its background characters stand in it)
        if arcade.is_none() {
            if should_load_default_people(people_overridden) {
                scene.people = self.people(r, stage, None);
            }
            t_people_done = Some(Instant::now());
            scene.flare = self.flare(stage);
            scene.weather = self.stage_json(stage).and_then(|s| kumite_game::weather::Weather::new(&s["weather"]));
        }
        t_people = Some(Instant::now());
        let loaded = arcade.unwrap_or_else(|| self.assets.stage(stage));
        t_stage = Some(Instant::now());
        match loaded {
            Ok(st) => {
                let tex: Vec<_> = st
                    .textures
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        // shortcut: a picture wider than this GPU's textures (an arcade sky on a GPU of 4096) is left
                        // out, a white texel in its place; upgrade: the converter's sky in slices
                        if t.width.max(t.height) > r.max_texture() {
                            log::warn!("stage {stage}: a {} x {} texture is more than this GPU takes ({}): left out", t.width, t.height, r.max_texture());
                            return r.texture(1, 1, &[255; 4]);
                        }
                        if st.filtered.get(i).copied().unwrap_or(false) {
                            r.texture_filtered(t.width, t.height, &t.rgba)
                        } else if st.clamped.get(i).copied().unwrap_or(false) {
                            r.texture_smooth_clamped(t.width, t.height, &t.rgba)
                        } else if st.smooth.get(i).copied().unwrap_or(false) {
                            r.texture_smooth_tiled(t.width, t.height, &t.rgba)
                        } else if st.tiled.get(i).copied().unwrap_or(false) {
                            r.texture_tiled(t.width, t.height, &t.rgba)
                        } else {
                            r.texture(t.width, t.height, &t.rgba)
                        }
                    })
                    .collect();
                t_tex = Some(Instant::now());
                let walls = |w: &kumite_assets::StageWalls| Arc::new(kumite_sim::Walls { origin: w.origin, cell: w.cell, size: w.size, rows: w.rows.clone() });
                (scene.walls, scene.camera_walls) = (st.walls.as_ref().map(walls), st.camera_walls.as_ref().map(walls));
                let conv = |m: &kumite_assets::Mesh| -> Vec<StaticVertex> {
                    m.vertices.iter().map(|v| StaticVertex { pos: place(glam::Vec3::from(v.pos)).to_array(), uv: v.uv, color: v.color, cell: v.cell, normal: v.normal }).collect()
                };
                // Tekken Tag's arena 8 in practice: its paintings (the 1024 x 256 added and shading strips) blank, as
                // PCSX2 shows them there (painted in a fight)
                // shortcut: picked by the pictures' size, the cause (practice's uploads over their texels) not traced;
                // upgrade: the converter marks what practice's uploads overwrite
                let blank = |m: &kumite_assets::Mesh| practice && stage == 8 && m.blend > 0 && st.textures.get(m.texture).is_some_and(|t| (t.width, t.height) == (1024, 256));
                // (an arcade stage's helicopter, `ko_flight_K`, behind the floor and the stage)
                let heli = |m: &kumite_assets::Mesh| matches!(&m.motion, Some(kumite_assets::Motion::Track(c)) if c.first().is_some_and(|j| j.name.starts_with("ko_flight_")));
                scene.sky = (st.sky.iter()).map(|m| r.sorted_mesh(&conv(m), if blank(m) { &[0, 0, 0] } else { &m.indices }, tex[m.texture].clone()).blended(m.blend).first(heli(m))).collect();
                let moving = |(mesh, m): (usize, &kumite_assets::Mesh)| {
                    let kind = match m.motion.clone()? {
                        kumite_assets::Motion::Spin { pivot, axis, rate, period } => {
                            MovingKind::Spin { pivot: place(pivot), axis: (place(pivot + axis) - place(pivot)).normalize_or_zero(), rate, period }
                        }
                        kumite_assets::Motion::Frames { frames, step } => MovingKind::Frames { textures: tex.get(m.texture..m.texture + frames)?.to_vec(), step },
                        kumite_assets::Motion::Track(chain) => {
                            // (the placement as an affine map: its origin and axes)
                            let o = place(glam::Vec3::ZERO);
                            let place = glam::Mat4::from_cols((place(glam::Vec3::X) - o).extend(0.0), (place(glam::Vec3::Y) - o).extend(0.0), (place(glam::Vec3::Z) - o).extend(0.0), o.extend(1.0));
                            let vertices = m.vertices.iter().map(|v| StaticVertex { pos: v.pos, uv: v.uv, color: v.color, cell: v.cell, normal: v.normal }).collect();
                            MovingKind::Track { vertices, chain, place, hidden: std::cell::Cell::new(false) }
                        }
                    };
                    Some(Moving { mesh, kind })
                };
                scene.moving = st.sky.iter().enumerate().filter_map(moving).collect();
                scene.channels = (st.channels.iter()).filter_map(|c| Some((c.clone(), tex.get(c.image)?.clone(), st.textures.get(c.first..c.first + c.frames)?.to_vec(), None))).collect();
                if let Some(w) = scene.weather.as_mut() {
                    for c in &st.channels {
                        w.sign_frames(c.channel.unwrap_or(usize::MAX), c.frames);
                    }
                }
                // (the moved objects' places in their parents as the stage stands)
                let rest = |name: &str| {
                    let mut chains = scene.moving.iter().filter_map(|m| if let MovingKind::Track { chain, .. } = &m.kind { Some(chain) } else { None });
                    let chain = chains.find(|c| c.last().is_some_and(|j| j.name == name))?;
                    Some(kumite_assets::Joint::chain(chain, 0, glam::Mat4::IDENTITY, glam::Vec3::ZERO))
                };
                scene.objects = arcade_none.then(|| self.stage_json(stage)).flatten().and_then(|j| kumite_game::arena_motion::ArenaMotion::new(&j, rest));
                (scene.sky_base_y, scene.sky_y_scale, scene.sky_first, scene.floor_period) = (st.sky_base_y, st.sky_y_scale, st.sky_first, st.floor_period);
                // (a mesh carries the glb's whole vertex list: its own are the ones its indices name)
                scene.wall_z = st.sky.first().and_then(|m| m.vertices.get(*m.indices.first()? as usize)).filter(|_| st.backdrop_wall).map(|v| place(glam::Vec3::from(v.pos)).z);
                (scene.sky_model, scene.sky_cull, scene.sky_floor_depth) = (st.sky_model, st.sky_cull, st.sky_floor_depth);
                scene.z_guard = st.sky_floor_depth && stage != 12;
                scene.sky_picture = st
                    .sky_picture
                    .filter(|p| st.textures.get(p.image).is_some_and(|t| t.width.max(t.height) <= r.max_texture()))
                    // (a sky held at max_y has its top never shown in the arcade: above it here the top row's colour)
                    .map(|mut p| {
                        if let (Some(_), Some(t)) = (p.max_y, st.textures.get(p.image)) {
                            let row = t.rgba.as_chunks::<4>().0.iter().take(t.width as usize);
                            let n = row.len().max(1) as u32;
                            let sum = row.fold([0u32; 3], |a, x| [a[0] + u32::from(x[0]), a[1] + u32::from(x[1]), a[2] + u32::from(x[2])]);
                            p.top = Some(sum.map(|c| (c / n) as u8));
                        }
                        p
                    })
                    .and_then(|p| Some((p, tex.get(p.image)?.clone(), st.textures.get(p.image).map(|t| [t.width as f32, t.height as f32])?, r.texture(1, 1, &[255; 4]))));
                scene.background = st.background;
                (scene.camera_drum, scene.floor_patch, scene.floor_levels, scene.fog) = (st.camera_drum, st.floor_patch, st.floor_levels, st.fog);
                scene.floor_shading = st.floor_shading.clone();
                if let Some((m, at)) = st.strip.as_ref().filter(|(m, _)| !m.indices.is_empty()) {
                    // the strip flat on the screen, as the original's sprites: x in its texels, y 0..1 its height
                    // (the stage's fill above it); `stage_view` places it. Four turns: two as the original repeats
                    // them, one mirrored on each side for a window wider than 4:3 (the picture's ends do not meet)
                    let w = st.textures.get(m.texture).map_or(1024.0, |t| t.width as f32);
                    let template = m.vertices.first().map(|v| StaticVertex { pos: [0.0; 3], uv: [0.0; 2], color: v.color, cell: v.cell, normal: v.normal });
                    let quad: Vec<StaticVertex> =
                        template.into_iter().flat_map(|t| STRIP_TURNS.into_iter().flat_map(move |(x, u)| [0.0, 1.0].map(|y| StaticVertex { pos: [x * w, y, 0.0], uv: [u, 1.0 - y], ..t }))).collect();
                    let indices: Vec<u32> = (0..4).flat_map(|i| [0, 2, 1, 2, 3, 1].map(|k| 2 * i + k)).collect();
                    scene.sky = vec![r.sorted_mesh(&quad, &indices, tex[m.texture].clone())];
                    // above it the original's fill (record 8 0x800B59AC)
                    scene.background = [0x21, 0x3A, 0x94];
                    scene.moving.clear();
                    scene.strip = Some(*at);
                }
                log_animation_census(&scene.moving, &scene.channels, scene.sky.len());
                // (the converted vertices, kept alive for the batching inputs below: the
                // inputs borrow them, and the batches copy them into GPU buffers)
                t_sky = Some(Instant::now());
                let convs: Vec<Vec<StaticVertex>> = st.meshes.iter().map(conv).collect();
                scene.statics = st.meshes.iter().zip(&convs).map(|(m, v)| r.static_mesh(v, &m.indices, tex[m.texture].clone()).blended(m.blend)).collect();
                let strip_indices: Vec<&[u32]> = st.meshes.iter().map(|m| m.indices.as_slice()).collect();
                let strip_stats = r.build_strip_batches(&scene.statics, &scene.sky, &convs, &strip_indices);
                log::info!(
                    "stage {stage}: ordered strips {} source draws in {} compatible runs; up to {} draw calls saved per frame when every run member is visible",
                    strip_stats.source_draws,
                    strip_stats.merged_runs,
                    strip_stats.max_saved_draws
                );
                t_statics = Some(Instant::now());
                // (round 13: gated static batching. The batches replace the per-mesh draw
                // for blend 0/4 statics in the main, floor-shadow and glow-depth passes;
                // the glow colour pass and the strips still draw each mesh individually
                // from its own buffers)
                // (Android cannot set environment variables: a kumite_batch.txt in the save
                // dir configures it there. Wasm has no save dir: env only. Round 14: the
                // flag's VALUE is the config — `tiles=256 maxverts=30000 nohazards`, or
                // `on`/empty for the defaults; an invalid value warns and leaves batching
                // off, so a typo cannot silently enable the defaults. Round 18: batching
                // is ON by default — the device verdict (beach 7320 calls, harbor 3883)
                // is call-bound and the user cannot set the flag on Android — so no flag
                // means the empty config, which parses to the defaults with batching on;
                // `off` in the flag is the escape hatch back to per-mesh drawing.)
                #[cfg(not(target_arch = "wasm32"))]
                let batch_text = std::env::var("KUMITE_BATCH").ok().or_else(|| read_config_file("kumite_batch.txt").map(|(_, text)| text));
                #[cfg(target_arch = "wasm32")]
                let batch_text = std::env::var("KUMITE_BATCH").ok();
                if let Some(text) = batch_text.or_else(|| Some(String::new())) {
                    match kumite_render::static_batch::BatchConfig::parse(&text) {
                        Ok(cfg) if cfg.enabled => {
                            let mut inputs = Vec::new();
                            let mut input_statics: Vec<usize> = Vec::new();
                            for (i, ((m, v), s)) in st.meshes.iter().zip(&convs).zip(&scene.statics).enumerate() {
                                // statics only: static_mesh sets sorted=None, spin=None, late=false,
                                // first=false by construction (sky meshes use sorted_mesh, and only
                                // they ever move) — so only blend decides here. A floor-cell mesh
                                // batches too (round 23: every stage mesh on device has cell.w > 0.5,
                                // so excluding them emptied the batcher entirely); its batch carries
                                // the meshes' cell span, and the main pass culls it when the frame's
                                // cell cull says every member is off-screen (round 27). Flat is fine:
                                // it only gates the glow colour pass, which never sees blend 0/4.
                                let Some(cells) = Self::batch_cells(m.blend, v) else { continue };
                                inputs.push(kumite_render::batched_statics::BatchInput {
                                    texture: &tex[m.texture],
                                    blend: m.blend,
                                    flags: 0,
                                    cells,
                                    bounds: s.bounds(),
                                    vertices: v,
                                    indices: Some(&m.indices),
                                });
                                input_statics.push(i);
                            }
                            let bounds: Vec<[glam::Vec3; 2]> = inputs.iter().map(|i| i.bounds).collect();
                            let limits = cfg.limits(Self::batch_cell_size(scene.floor_levels.as_ref().map(|l| l.reach), &cfg, &bounds));
                            // (the build runs on the phone CPU during a load screen: time it, so a
                            // slow hazard sweep shows up in logcat; wasm has no Instant)
                            #[cfg(not(target_arch = "wasm32"))]
                            let t0 = std::time::Instant::now();
                            match kumite_render::watchdog::scope("build-batches", || r.build_batches(&inputs, limits, cfg.hazards, r.toggles().ordered, &input_statics, scene.statics.len())) {
                                Ok(bs) => {
                                    for (k, &si) in input_statics.iter().enumerate() {
                                        if bs.batched[k] {
                                            scene.statics[si].set_batched(true);
                                        }
                                    }
                                    // (round 30: the C0 order — batch members in plan order,
                                    // mapped input -> static, then every other static in
                                    // scene order, so the isolation render's per-mesh
                                    // buckets draw in the batches' order; the renderer
                                    // re-buckets by blend, so one global order serves
                                    // every pass. A permutation: members are distinct
                                    // inputs, the rest fills the gaps.)
                                    let mut seen = vec![false; scene.statics.len()];
                                    let mut order: Vec<usize> = Vec::with_capacity(scene.statics.len());
                                    for &k in &bs.member_order {
                                        if let Some(&si) = input_statics.get(k) {
                                            if !seen[si] {
                                                seen[si] = true;
                                                order.push(si);
                                            }
                                        }
                                    }
                                    order.extend((0..scene.statics.len()).filter(|&i| !seen[i]));
                                    scene.batch_order = order;
                                    scene.batched = Some(bs);
                                }
                                Err(e) => log::warn!("stage {stage}: static batching failed ({e:?}): drawing per-mesh"),
                            }
                            #[cfg(not(target_arch = "wasm32"))]
                            log::info!("static batching: built in {:.1} ms (tiles {}, maxverts {}, hazards {})", t0.elapsed().as_secs_f64() * 1e3, cfg.tiles, cfg.max_vertices, cfg.hazards);
                        }
                        // (off in the flag: per-mesh drawing, nothing to build)
                        Ok(_) => {}
                        Err(e) => log::warn!("kumite_batch: {e}; batching stays off"),
                    }
                }
                t_batches = Some(Instant::now());
                // (round 14: the batching pixel A/B — kumite_batch_ab.txt renders one frame
                // twice (per-mesh, then batched) and logs the pixel diff; it needs batching
                // on, or there is nothing to compare. Round 29 gated it to diagnostic
                // sessions, but plain logging is one, so a logging session still paid
                // 288-1065 ms on every load (round-29 log: all 23 loads, armed by
                // write_probe). Round 30, `ab_gate`: an explicit ask (the flag file, a
                // draw-affecting toggle, profiling on its own) always runs; plain
                // logging or write_probe alone runs once per stage per build, recorded
                // in a ledger beside the log after a verdict. The picture path is
                // identical either way.)
                #[cfg(not(target_arch = "wasm32"))]
                let ab_file = config_file_path("kumite_batch_ab.txt");
                #[cfg(target_arch = "wasm32")]
                let ab_file: Option<std::path::PathBuf> = None;
                #[cfg(not(target_arch = "wasm32"))]
                let ledger_path = config_dirs().first().map(|d| d.join("kumite_ab_ledger.txt"));
                #[cfg(target_arch = "wasm32")]
                let ledger_path: Option<std::path::PathBuf> = None;
                let ledger_key = ab_gate::ledger_key(&ab_gate::build_id(), stage, self.roster.ttt.is_some(), hidden_asked, practice, scene.statics.len(), scene.sky.len());
                let ledger_hit = ledger_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|text| ab_gate::ledger_contains(&text, &ledger_key));
                let toggles = r.toggles();
                let decision = ab_gate::decide(ab_gate::Inputs {
                    explicit_file: ab_file.is_some(),
                    draw_toggles: toggles.active_names().iter().any(|n| *n != "write_probe"),
                    write_probe: toggles.write_probe,
                    profiling: r.profiling(),
                    logging: filelog::is_enabled(),
                    ledger_hit,
                });
                scene.batch_ab = scene.batched.is_some() && decision != ab_gate::Decision::Skip;
                if scene.batch_ab && decision == ab_gate::Decision::OncePerBuild {
                    scene.batch_ab_record = ledger_path.clone().map(|p| (p, ledger_key.clone()));
                }
                if ab_file.is_some() && scene.batched.is_none() {
                    log::warn!("kumite_batch_ab.txt exists but batching is off; the pixel A/B needs batching on too");
                } else if scene.batch_ab {
                    let why = if let Some(path) = &ab_file {
                        format!("kumite_batch_ab.txt at {}", path.display())
                    } else if decision == ab_gate::Decision::OncePerBuild {
                        format!("once per stage per build, ledger {ledger_key}")
                    } else if !toggles.active_names().is_empty() {
                        format!("toggles {}", toggles.active_names().join(" "))
                    } else {
                        "profiling on".to_string()
                    };
                    log::info!("batch A/B armed ({why})");
                } else if scene.batched.is_some() && ledger_hit {
                    log::info!("batch A/B skipped (already verified this build: {ledger_key}; kumite_batch_ab.txt beside the log forces it)");
                } else if scene.batched.is_some() {
                    log::info!("batch A/B skipped (not a diagnostic session; kumite_batch_ab.txt beside the log forces it)");
                }
                // (round 21: whether the live frame gets the batches — the stage-load line
                // that decides the batching-engagement question)
                log::info!("stage {stage}: live frames batched: {}", scene.batched.is_some());
                // (round 14: the vertex ranges for the packing question — the normal meshes
                // and the floor-cell meshes separately, so the cell cost does not hide in
                // the first set. StaticVertex's fields are the analyser's inputs, verbatim.)
                let (normal, cells): (Vec<_>, Vec<_>) = convs.iter().partition(|v| !v.iter().any(|x| x.cell[3] > 0.5));
                log::info!(
                    "stage {stage}: {}",
                    kumite_render::watchdog::scope("vertex-stats", || kumite_render::vertex_stats::analyze(normal.iter().flat_map(|v| v.iter()).map(|v| kumite_render::vertex_stats::VertexRef {
                        pos: v.pos,
                        uv: v.uv,
                        color: v.color,
                        cell: v.cell,
                        normal: v.normal
                    })))
                    .summary()
                );
                log::info!(
                    "stage {stage}: cells: {}",
                    kumite_render::watchdog::scope("vertex-stats", || kumite_render::vertex_stats::analyze(cells.iter().flat_map(|v| v.iter()).map(|v| kumite_render::vertex_stats::VertexRef {
                        pos: v.pos,
                        uv: v.uv,
                        color: v.color,
                        cell: v.cell,
                        normal: v.normal
                    })))
                    .summary()
                );
                // (round 12: the material histogram for the batching question — if a stage shows thousands of
                // distinct keys, batching will not help until textures are atlased)
                let hist = kumite_render::static_batch::key_histogram(st.meshes.iter().map(|m| (m.texture as u64) << 8 | u64::from(m.blend)));
                log::info!("stage {stage}: {} meshes, {} material keys; top: {:?}", st.meshes.len(), hist.len(), &hist[..hist.len().min(8)]);
                log::info!("stage {stage}: {}", st.name);
                t_stats = Some(Instant::now());
            }
            Err(e) => {
                log::warn!("stage: {e:#}; using a checker floor");
                scene.statics.push(checker_floor(r));
            }
        }
        // (round 25: the strips list is built once here — the statics and sky are final,
        // so the frame reads it instead of rebuilding it from 5616 meshes.)
        scene.rebuild_strips();
        // (round 53: the new stage's statics must not inherit the old all-cells verdict.)
        r.invalidate_visible_cache();
        {
            let ms = |a: Option<Instant>, b: Option<Instant>| match (a, b) {
                (Some(a), Some(b)) => b.duration_since(a).as_secs_f64() * 1e3,
                _ => 0.0,
            };
            let now = Instant::now();
            log::info!(
                "stage-load split stage {stage}: people/prelude {:.1} ms, stage file {:.1}, textures {:.1}, sky/moving {:.1}, statics {:.1}, batches {:.1}, gate/stats {:.1}, strips {:.1}, total {:.1}",
                ms(Some(t_load), t_people),
                ms(t_people, t_stage),
                ms(t_stage, t_tex),
                ms(t_tex, t_sky),
                ms(t_sky, t_statics),
                ms(t_statics, t_batches),
                ms(t_batches, t_stats),
                ms(t_stats.or(t_stage), Some(now)),
                ms(Some(t_load), Some(now)),
            );
            log::info!(
                "stage-load prelude split stage {stage}: effects/init {:.1} ms, arcade file {:.1}, people {:.1}, flare/weather {:.1}",
                ms(Some(t_load), t_init),
                ms(t_init, t_arcade),
                ms(t_arcade, t_people_done),
                ms(t_people_done, t_people),
            );
        }
        scene
    }

    /// Stage `stage`'s background characters (stages.json `people`, Tekken Tag's 0x114FC8), or those of `set` (an
    /// ending's: `people` and `walk` as stages.json's): each one's model `stages/stage_NN_pK.glb` with the clips of
    /// `stage_NN_mK.glb` it plays, run by its script (`kumite_game::crowd`). One whose files are missing or bad is left
    /// out (logged).
    fn people(&self, r: &Renderer, stage: usize, set: Option<&serde_json::Value>) -> Vec<Person> {
        let Some(mut json) = self.stage_json(stage) else { return vec![] };
        if let Some(set) = set {
            (json["people"], json["walk"]) = (set["people"].clone(), set["walk"].clone());
        }
        let Some(list) = json["people"].as_array() else { return vec![] };
        // each person's models: its own and its steps' (0x3D87A8)
        let wears = |q: &serde_json::Value| -> Vec<u64> {
            let base = q["model"].as_u64().unwrap_or(0);
            let steps = q["script"].as_array().into_iter().flatten().map(|s| s["model"].as_i64().unwrap_or(0));
            let mut out: Vec<u64> = std::iter::once(0).chain(steps).filter_map(|d| base.checked_add_signed(d)).collect();
            out.sort_unstable();
            out.dedup();
            out
        };
        let mut models: std::collections::BTreeMap<u64, Option<Arc<kumite_assets::Character>>> = Default::default();
        let mut out = vec![];
        for p in list {
            let Some(motions) = p["motions"].as_array() else { continue };
            let motions: Vec<u64> = motions.iter().filter_map(serde_json::Value::as_u64).collect();
            let mut bodies = vec![];
            for k in wears(p) {
                let ch = models.entry(k).or_insert_with(|| {
                    // the model with every clip of its arena's people who may wear it
                    let used: std::collections::BTreeSet<u64> =
                        (list.iter().filter(|q| wears(q).contains(&k))).flat_map(|q| q["motions"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_u64)).collect();
                    // (round 31: cache the built character process-wide, keyed
                    // by its model file and motion files — it was re-parsed
                    // from glb on every stage load, inside people/prelude.
                    // The character is immutable once built (`add_motions`
                    // runs only here), so sharing the `Arc` across loads is
                    // safe; a failed load is cached as `None` and warned once.)
                    let model_file = self.assets.root.join(format!("stages/stage_{stage:02}_p{k}.glb"));
                    let motion_files: Vec<std::path::PathBuf> = used.iter().map(|m| self.assets.root.join(format!("stages/stage_{stage:02}_m{m}.glb"))).collect();
                    people_character(&model_file, &motion_files, stage, k)
                });
                let Some(ch) = ch.clone() else { continue };
                let clips: HashMap<usize, usize> = motions.iter().filter_map(|&m| Some((m as usize, ch.clip(&format!("stage_{stage:02}_m{m}"))?))).collect();
                if clips.is_empty() {
                    continue;
                }
                let verts: Vec<SkinVertex> = ch.vertices.iter().map(|v| SkinVertex { pos: v.pos, uv: v.uv, joints: v.joints, weights: v.weights, normal: v.normal, look: v.look }).collect();
                let model = r.skinned(&verts, &ch.indices, ch.blend_from, ch.layers, r.texture(ch.texture.width, ch.texture.height, &ch.texture.rgba));
                let corner = |f: fn(glam::Vec3, glam::Vec3) -> glam::Vec3| ch.vertices.iter().map(|v| glam::Vec3::from(v.pos)).reduce(f).unwrap_or_default();
                let bounds = [corner(glam::Vec3::min), corner(glam::Vec3::max)];
                bodies.push((k as usize, ch, model, clips, bounds));
            }
            if bodies.is_empty() {
                continue;
            }
            // (each its own random numbers, the same each time the arena loads)
            let mut walker = kumite_game::crowd::Walker::new(p, &json["walk"], &json["scales"], out.len() as u32 + 1);
            for (k, ch, _, clips, _) in &bodies {
                walker.frames.extend(clips.iter().map(|(&m, &c)| ((*k, m), ch.clips.get(c).map_or(1, |c| c.frames.max(1) as i32))));
            }
            out.push(Person { bodies, walker, hidden: Default::default() });
        }
        out
    }

    /// Stage `stage`'s entry of stages.json, when it has one.
    ///
    /// Round 31: the whole file was read and parsed on every call — people,
    /// flare, weather and arena-motion each called this, up to four parses
    /// per stage load, inside the median 359 ms people/prelude. The parsed
    /// file is now cached process-wide keyed by its path (the GameData cache
    /// precedent); each call clones only its stage's entry, which callers
    /// may mutate as before. Every production caller goes through here, so
    /// every load path hits the cache.
    fn stage_json(&self, stage: usize) -> Option<serde_json::Value> {
        use std::sync::{Arc, Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<std::collections::HashMap<std::path::PathBuf, Option<Arc<serde_json::Value>>>>> = OnceLock::new();
        let path = self.assets.root.join("gamedata/stages.json");
        let json = {
            let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
            let mut guard = cache.lock().ok()?;
            guard.entry(path.clone()).or_insert_with(|| kumite_fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).map(Arc::new)).clone()?
        };
        json["stages"].as_array()?.iter().find(|s| s["id"].as_u64() == Some(stage as u64)).cloned()
    }

    /// Stage `stage`'s lens flare (stages.json `flare`), when it has one.
    fn flare(&self, stage: usize) -> Option<Flare> {
        let f = &self.stage_json(stage)?["flare"];
        let n = |v: &serde_json::Value| v.as_f64().map(|x| x as f32);
        let discs = f["discs"].as_array()?.iter().filter_map(|d| Some((d[0].as_u64()? as usize, n(&d[1])?, n(&d[2])?))).collect();
        Some(Flare { sun: glam::Vec3::new(n(&f["sun"][0])?, n(&f["sun"][1])?, n(&f["sun"][2])?), strength: n(&f["strength"])?, discs })
    }

    /// A menu is open (a screen, a pause, practice's menu, a match's end): the keys move its cursor, not a fighter.
    fn in_menu(&self) -> bool {
        // (a replay playing and the replays' list: their controls are the menu keys)
        self.screen.is_some()
            || self.replays.is_some()
            || self.replay_view.is_some()
            || self.tag.as_ref().is_some_and(|t| t.pause.is_some())
            || self
                .fight
                .as_ref()
                .is_some_and(|f| f.pause.is_some() || f.practice.as_ref().is_some_and(|p| p.open) || f.ttt_practice.as_ref().is_some_and(|p| p.open) || matches!(f.bout.phase, Phase::MatchOver { .. }))
    }

    /// A pause (the pause menu, practice's menu, Bowl's pause pages): the whole game holds its frame, the arena's
    /// motion and weather with the fighters.
    fn game_paused(&self) -> bool {
        self.tag.as_ref().is_some_and(|t| t.pause.is_some())
            || self.bowl.as_ref().is_some_and(|b| b.pause.is_some() || b.page.is_some())
            || self.fight.as_ref().is_some_and(|f| f.pause.is_some() || f.practice.as_ref().is_some_and(|p| p.open) || f.ttt_practice.as_ref().is_some_and(|p| p.open))
    }

    /// The soft reset (0x8005101C): START held with SELECT pressed (nothing else held but L1 / R1) leaves a fight,
    /// a select screen or OPTION for the main menu, the music and sounds stopped. True when it did.
    fn soft_reset(&mut self) -> bool {
        let here = self.fight.is_some()
            || self.tag.is_some()
            || matches!(self.screen, Some(Screen::Select(_) | Screen::Grid(_) | Screen::Tag(_) | Screen::Options { .. } | Screen::Graphics(_) | Screen::KeyConfig(_) | Screen::Keyboard(_)));
        if !here {
            return false;
        }
        // online: a reset leaves the room (the others are told; the room would otherwise go on without this one)
        if self.room.is_some() {
            self.leave_online("");
            return true;
        }
        let difficulty = match (self.fight.as_ref().and_then(|f| f.setup.as_ref()), self.screen.as_ref()) {
            (Some(s), _) => s.difficulty,
            (None, Some(Screen::Select(s))) => s.difficulty,
            (None, Some(Screen::Grid(g))) => g.difficulty,
            (None, Some(Screen::Options { difficulty, .. })) => *difficulty,
            (None, Some(Screen::Graphics(g))) => g.difficulty,
            (None, Some(Screen::KeyConfig(k))) => k.difficulty,
            (None, Some(Screen::Keyboard(k))) => k.difficulty,
            _ => 1,
        };
        log::info!("soft reset: the main menu");
        self.ttt_run = None;
        // (a session without a room, `--net-local`: over too)
        self.net = None;
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        self.fight = None;
        self.tag = None;
        self.scene = None;
        self.run = None;
        self.rumble.stop();
        self.screen = Some(Screen::menu(difficulty));
        true
    }

    /// Player `p` holds down now: a key of its keyboard layout (one player alone: either), or its gamepad's d-pad.
    fn down_held(&self, p: usize) -> bool {
        let layouts: &[usize] = if p == 0 { &[0, 1] } else { &[1] };
        let keys = layouts.iter().any(|&l| self.records.controls.keyboard[l].keys_of(controls::Command::Down).iter().any(|k| self.keys.contains(k)));
        let pad = self.gamepads.as_ref().and_then(|g| g.held()[p].clone()).is_some_and(|h| h.contains(&controls::PadButton::Down));
        keys || pad
    }

    /// The pads' vibration, a 60 Hz tick (0x800291D8, before the pads are read): each player's motors to their
    /// gamepad, when that side is a human's (0x800AE1F8) and its VIBRATION is on (+0x29); in the menus only
    /// KEY CONFIGURATION's test plays.
    fn rumble_tick(&mut self) {
        let fight = self.fight.is_some() || self.tag.is_some();
        if self.rumble_fight && !fight {
            self.rumble.stop();
        }
        self.rumble_fight = fight;
        let humans = match self.fight.as_ref() {
            Some(f) => {
                let mode = f.setup.as_ref().map(|s| s.mode);
                [f.bout.cpu[0].is_none() && mode != Some(Mode::Watch), f.bout.cpu[1].is_none() && !matches!(mode, Some(Mode::Practice | Mode::Watch))]
            }
            None => [true, true],
        };
        let out = self.rumble.tick();
        let Some(g) = self.gamepads.as_mut() else { return };
        for p in 0..2 {
            let on = humans[p] && self.records.controls.pads[p].vibration;
            let (small, large) = if on { out[p] } else { (0.0, 0) };
            g.rumble(p, large, small);
        }
    }

    /// Tekken Tag's SELECT (COMMAND CAPTURE): Backspace or the first gamepad's SELECT held.
    fn select_held(&self) -> bool {
        self.keys.contains(&KeyCode::Backspace) || self.gamepads.as_ref().and_then(|g| g.held()[0].clone()).is_some_and(|h| h.contains(&controls::PadButton::Select))
    }

    /// The keyboard's pads (KEY CONFIG's layouts): one player alone has both, two players one each.
    fn keyboard_pads(&self, two_players: bool) -> [Pad; 2] {
        self.records.controls.keyboard_pads(two_players, |k| self.keys.contains(&k) || self.tapped.contains(&k))
    }

    /// The players' pads: keyboard (VS uses the two-player layouts) merged with their gamepads (players 3 and 4:
    /// gamepads 3 and 4).
    fn pads(&mut self) -> [Pad; 4] {
        let coop = self.fight.as_ref().is_some_and(|f| f.bout.game.fight.partner.is_some());
        // (online: two players at this computer split the keyboard too)
        let two_here = self.room.as_ref().is_some_and(|r| r.mine().len() > 1);
        let two_bowl = self.bowl.as_ref().is_some_and(|b| b.scene.bowl.players.len() > 1);
        let versus = coop || two_here || two_bowl || self.arcade_keys().1 || self.fight.as_ref().and_then(|f| f.setup.as_ref()).is_some_and(|s| s.mode == Mode::Versus);
        let kb = self.keyboard_pads(versus);
        let pads = self.gamepads.as_mut().map_or([None; 4], |g| g.pads4(&self.records.controls));
        std::array::from_fn(|i| {
            let k = kb.get(i).copied().unwrap_or_default();
            pads[i].map_or(k, |p| controls::merge(k, p))
        })
    }

    /// A Tekken Tag fight's arena weather and people as its game runs them, into the scene that draws them.
    fn mirror_arena(&mut self) {
        let (Some(f), Some(s)) = (self.fight.as_ref(), self.scene.as_mut()) else { return };
        let g = &f.bout.game;
        if g.fight.data.tag_moves {
            s.weather.clone_from(&g.weather);
            for (p, w) in s.people.iter_mut().zip(&g.people) {
                p.walker.clone_from(w);
            }
        }
    }

    /// The fighters' swaying nodes and the arena's step (its clock, weather, objects and people), before the match's
    /// (`paused`: the arena held); the thunder it started. What a replay's seek runs too.
    fn step_arena(&mut self, paused: bool) -> Vec<u16> {
        // (the swaying nodes move each frame, drawn or not: a frame not drawn would hold them)
        if let Some(fight) = self.fight.as_ref() {
            let game = fight.cutscene.as_ref().map_or(&fight.bout.game, |c| &c.scene.game);
            for i in 0..game.bodies.len() {
                let (mut pose, place) = game.pose(i);
                fight.sway(i, &mut pose, place);
            }
        }
        if let Some(t) = self.tag.as_ref() {
            for i in 0..t.game.bodies.len() {
                let (mut pose, place) = t.game.pose(i);
                t.sway(i, &mut pose, place);
            }
        }
        // (the fighters and the last frame's landings, for the arena's leaves)
        // A Fight has two primary fighters; Tag has four actors. Keep the old Fight-first
        // precedence and sequence, with a spill path for any future larger mode.
        let mut fighters = InlinePositions::<4>::new();
        if let Some(fight) = self.fight.as_ref() {
            for actor in &fight.bout.game.fight.fighters {
                fighters.push(actor.root() / kumite_game::UNITS);
            }
        } else if let Some(tag) = self.tag.as_ref() {
            for actor in &tag.game.melee.actors {
                fighters.push(actor.root() / kumite_game::UNITS);
            }
        }
        // (the landings the effects take from the same move effects, `Vfx::step_actors`)
        let landed = |a: &kumite_sim::Fighter| a.effects.iter().any(|e| matches!(e, kumite_sim::MoveEffect::GroundImpact | kumite_sim::MoveEffect::LandingImpact));
        let mut landings = InlinePositions::<4>::new();
        if let Some(fight) = self.fight.as_ref() {
            let state = &fight.bout.game.fight;
            for actor in state.fighters.iter().chain(state.partner.as_deref()) {
                if landed(actor) {
                    landings.push(actor.root() / kumite_game::UNITS);
                }
            }
        } else if let Some(tag) = self.tag.as_ref() {
            for actor in &tag.game.melee.actors {
                if landed(actor) {
                    landings.push(actor.root() / kumite_game::UNITS);
                }
            }
        }
        // (and where the arena is drawn: about what the camera frames, `stage_view`)
        let arena = match (self.fight.as_ref(), self.tag.as_ref()) {
            (Some(fight), _) => {
                let g = &fight.bout.game;
                let shown = |i: usize| g.display.map_or(g.fight.fighters[i].root(), |d| d[i].root);
                Some((shown(0) + shown(1)) / 2.0)
            }
            (None, Some(t)) => Some(t.game.framing_points().iter().sum::<glam::Vec3>() / 2.0),
            _ => None,
        };
        // (and the fight camera, what the arena's objects see by when nothing is drawn between steps)
        let view = match (self.fight.as_ref(), self.tag.as_ref(), self.ttt_ending.as_ref().and_then(|e| e.scene.as_ref())) {
            (Some(fight), _, _) => Some(kumite_game::view_camera(&fight.bout.game.camera.view)),
            (None, Some(t), _) => Some(kumite_game::view_camera(&t.game.camera.view)),
            (None, None, Some(e)) => Some(e.camera()).map(|(eye, target, fov)| (eye, (target - eye).normalize_or_zero(), fov)),
            _ => None,
        };
        let mut thunder = vec![];
        let over = self.fight.as_ref().map(|f| !matches!(f.bout.phase, Phase::Intro | Phase::TeamIntro { .. } | Phase::Call | Phase::Fight));
        let held = self.fight.as_ref().map_or(0, |f| f.bout.last_pads[0].buttons & 0xF);
        if let Some(s) = self.scene.as_mut().filter(|_| !paused) {
            s.frame += 1;
            // (the round's set-up, 0x801E3DE0: the first player's attack button held, 1-4 in that order, picks way
            // 0-3, else the frame counter's low bits: here the stage's steps, the arcade's VSync count from power-on)
            if over == Some(false) && (s.way.is_none() || s.ko.is_some()) {
                s.way = Some(if held != 0 { u64::from(held.trailing_zeros()) } else { s.frame & 3 });
            }
            s.ko = match over {
                Some(true) => s.ko.or(Some(s.frame)),
                _ => None,
            };
            if let Some(mid) = arena {
                s.arena = glam::Vec3::new(mid.x, 0.0, mid.z) / kumite_game::UNITS;
            }
            if let Some((eye, forward, fov)) = view {
                let look = glam::camera::rh::view::look_at_mat4(eye, eye + forward, glam::Vec3::Y);
                let proj = glam::camera::rh::proj::directx::perspective(fov, 640.0 / 448.0, 0.05, 400.0) * look;
                (s.eye, s.view_proj) = (eye - s.arena, proj * glam::Mat4::from_translation(s.arena));
            }
            // (a Tekken Tag fight runs its arena's weather and people itself, `hand_arena`: the thunder its last step
            // started)
            let game = self.fight.as_ref().map(|f| &f.bout.game).filter(|g| g.fight.data.tag_moves);
            let own = game.is_none();
            if let Some(w) = game.and_then(|g| g.weather.as_ref()) {
                thunder.clone_from(&w.sounds);
            }
            if let Some(w) = s.weather.as_mut().filter(|_| own) {
                w.step();
                w.flash(s.view_proj);
                thunder = std::mem::take(&mut w.sounds);
            }
            if let Some(m) = s.objects.as_mut() {
                m.step(s.eye, s.view_proj, fighters.as_slice(), landings.as_slice());
            }
            step_owned_walkers(s.people.iter_mut().map(|p| &mut p.walker), own);
        }
        thunder
    }

    /// One fixed 60 Hz logic step.
    fn step(&mut self) {
        // (the profiler's "step" phase: the logic work before the draw — the
        // swaying nodes' poses, the arena, the HUD — no-op unless profiling)
        if let Some(r) = self.renderer.as_mut() {
            r.mark_phase("step");
        }
        let thunder = {
            // (round 31: the arena prefix is additive to the Tag split — the
            // profile's `step` span in Tag frames — so the probe times it as a
            // sibling of the game step, Claude reply #14's correction)
            let _arena = kumite_game::probe::span(kumite_game::probe::Phase::ArenaStep);
            self.step_arena(self.game_paused() || self.ending_hold > 0)
        };
        // (arena 4's thunder, 0x374D30)
        if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
            for s in thunder.into_iter().filter_map(|code| sound.tag_entry(code, 0, 4)) {
                audio.sfx(&s.file, s.volume, s.speed);
            }
        }
        // a save that failed (a full disk, the browser's storage full): the player is told, once each time
        if let Some(why) = save::take_failure() {
            self.debug.say(why);
        }
        // (round 24, Design 2: the fight preload, drained every frame — a finished fighter
        // goes into `actor_cache` on the main thread, a failed one is logged and the fight
        // falls back to a synchronous load for it, so a bad job never blocks the load)
        self.drain_fighter_preload();
        // a fight whose files were still arriving: started once all are here
        if let Some(w) = self.waiting.take() {
            match w {
                Waiting::Fight(setup, ladder) => self.load_fight(*setup, ladder),
                Waiting::Tag(setup) => self.start_tag(*setup),
            }
        }
        // online: meeting the other player, then the link: the VS select's keys, the match's start, leaving
        if self.renderer.is_some() {
            self.step_online();
        }
        if self.renderer.is_some() {
            if let Some(id) = self.pending_replay.take() {
                let all = replay::list();
                match all.into_iter().find(|e| e.id == id || id == "latest") {
                    Some(e) => self.play_replay(e),
                    None => log::error!("--replay {id}: no such replay"),
                }
            }
            if let Some(spec) = self.pending_launch.take() {
                self.launch(spec);
            }
        }
        if let Some(n) = self.quit_in.as_mut() {
            *n = n.saturating_sub(1);
        }
        self.rumble_tick();
        let step_no = self.logic_steps;
        self.logic_steps += 1;
        // a Force replay: its players joining before this step
        if self.replay_view.is_some() && self.force_fight() {
            self.replay_joins_due();
        }
        // a demo: the keys and cheats recorded before this step
        if let Some(pb) = self.demo_play.as_mut() {
            let events = pb.events(step_no);
            let done = pb.finished(step_no);
            for e in events {
                self.apply_event(e);
            }
            if done {
                self.demo_play = None;
                self.debug.say("demo finished: the controls are yours");
            }
        }
        self.debug.demo_status = match (&self.demo_play, &self.demo_rec) {
            (Some(pb), _) => format!("playing demo: step {step_no} / {}", pb.file.len()),
            (None, Some(d)) => format!("recording: {} steps", d.len()),
            (None, None) => "demo: not recording".into(),
        };
        // Tekken Tag's BGM / SE VOLUME and SPEAKER OUT on OpenKumite's levels
        if let (Some((bgm, se, mono)), Some(audio)) = (self.roster.ttt.as_deref().and_then(|d| ttt::volumes(d, &ttt::progress())), self.audio.as_mut()) {
            (audio.music_volume, audio.sfx_volume, audio.mono) = (0.55 * bgm, 0.9 * se, mono);
            // (paused: the music to half and back over 120 frames, 0x36E0F0)
            audio.pause_level = (0.5, 120);
        }
        // a fight's pause or practice menu: the music quieter (one call a step: the fade goes on after it)
        let ducked = self.game_paused() && self.bowl.is_none();
        let fighting = self.fight.is_some() || self.tag.is_some();
        // Tekken Bowl's game over with nobody among TOP 5 BOWLERS: the music out over 240 frames (0x3F1764)
        let faded = self.bowl.as_ref().is_some_and(|b| b.top.as_ref().is_some_and(|(_, placed)| placed.iter().all(Option::is_none)));
        // Tekken 3's match call fades the music out over 180 frames (0x8003E060 -> 0x8006B6C8), YOU LOSE's only where
        // the fights go on (ctx+0xA: Team Battle, Survival; PS1 t3sim52: not in Arcade nor Time Attack)
        let called = self.fight.as_ref().is_some_and(|f| {
            let b = &f.bout;
            let you_lose = |w: usize| b.cpu[w].is_some() && b.cpu[1 - w].is_none() && f.setup.as_ref().is_none_or(|s| !matches!(s.mode, Mode::TeamBattle | Mode::Survival));
            b.game.rounds.is_none() && b.decided() && matches!(b.phase, Phase::Result { winner } | Phase::MatchOver { winner } if !winner.is_some_and(you_lose))
        });
        let joined = self.fight.as_ref().is_some_and(|f| f.challenger.is_some());
        if let Some(audio) = self.audio.as_mut() {
            // Tekken 3's voices keyed off in a pause and out of a fight (0x8004B688)
            if ducked || !fighting {
                audio.voices_off(fighting);
            }
            let pause = audio.pause_level;
            if faded || called {
                audio.pause_level = (0.0, if faded { 240 } else { 180 });
            }
            // A NEW CHALLENGER: the music out (Tekken 3: over 30 frames; Tekken Tag: stopped, 0x35B170)
            if joined {
                audio.pause_level = (0.0, if self.roster.ttt.is_some() { 1 } else { 30 });
            }
            audio.duck(ducked || faded || called || joined);
            audio.pause_level = pause;
        }
        // the menus' sounds queued since the last step
        for code in menu::sfx::take() {
            if let (Some(sound), Some(audio)) = (self.sound.as_ref(), self.audio.as_mut()) {
                if let Some(s) = sound.system(code) {
                    audio.sfx(&s.file, s.volume, s.speed);
                }
            }
        }
        // the records' name entry: left / right held (either pad) for the letter's auto-repeat
        let held = if matches!(self.screen, Some(Screen::Records(_))) {
            let p = self.pads();
            [p[0].left || p[1].left, p[0].right || p[1].right]
        } else {
            [false; 2]
        };
        // Tekken 3's command list: each human's held direction repeats, the lists ease (0x80078550)
        if self.fight.as_ref().is_some_and(|f| f.command_list || f.practice.as_ref().is_some_and(|p| p.commands)) {
            let p = self.pads();
            let dir = |p: Pad| [(p.down, Key::Down), (p.up, Key::Up), (p.right, Key::Right), (p.left, Key::Left)].into_iter().find_map(|(on, k)| on.then_some(k));
            let d = &self.roster.screens["hud"]["commands"];
            let repeat = [0, 1].map(|k| self.roster.screens["records"]["entry"]["repeat"][k].as_u64().unwrap_or(1) as u32);
            if let Some(f) = self.fight.as_mut() {
                for k in 0..2 {
                    // (Practice: the player's list only)
                    let human = if f.practice.is_some() { k == 0 } else { f.bout.cpu[k].is_none() };
                    if f.scrolls[k].step(d, f.bout.game.bodies[k].model_record, dir(p[k]).filter(|_| human), repeat) {
                        menu::sfx::play(menu::sfx::cursor());
                    }
                }
            }
        }
        // Team Battle's select: each side's held direction for the pad's auto-repeat
        if matches!(self.screen, Some(Screen::Grid(_))) {
            let p = self.pads();
            let dir = |p: Pad| [(p.left, Key::Left), (p.right, Key::Right), (p.up, Key::Up), (p.down, Key::Down)].into_iter().find_map(|(on, k)| on.then_some(k));
            if let Some(Screen::Grid(g)) = &mut self.screen {
                g.hold([dir(p[0]), dir(p[1])], &self.roster);
            }
        }
        if let Some(screen) = &mut self.screen {
            // the continue countdown is spoken: "continue?", the seconds, then the end
            if let (Screen::Continue { countdown, .. }, Some(sound), Some(audio)) = (&*screen, self.sound.as_ref(), self.audio.as_mut()) {
                let call = menu::continue_call(*countdown);
                if let Some(s) = call.and_then(|c| sound.call(c)) {
                    audio.sfx(&s.file, s.volume, s.speed);
                }
            }
            // the result screens: a tick per row / count, the final line, then the records
            if let Screen::Results(r) = screen {
                match r.tick() {
                    modes::ResultEvent::None => {}
                    modes::ResultEvent::Tick => menu::sfx::play(self.roster.modes.result_sfx.0),
                    modes::ResultEvent::Banner | modes::ResultEvent::Voice => menu::sfx::play(self.roster.modes.result_sfx.1),
                    modes::ResultEvent::Done => {
                        self.run = None;
                        self.open_records = Some(records::RESULTS_LOAD);
                    }
                }
            }
            if let Screen::Records(r) = screen {
                match r.tick(&mut self.records, &self.roster, held) {
                    records::Event::None => {}
                    records::Event::FadeMusic(_) => self.records_music = None,
                    records::Event::Done => {
                        self.records.save();
                        self.records_music = None;
                        self.request_title();
                        return;
                    }
                    records::Event::Menu => {
                        self.records.save();
                        self.records_music = None;
                        self.scene = None;
                        menu::sfx::play(menu::sfx::start());
                        self.screen = Some(Screen::menu(menu::difficulty()));
                        return;
                    }
                }
            }
            if let Screen::StaffRoll(r) = screen {
                match r.tick() {
                    theater::RollEvent::None => {}
                    theater::RollEvent::Sfx(code) => {
                        if let (Some(sound), Some(audio)) = (self.sound.as_ref(), self.audio.as_mut()) {
                            if let Some(f) = sound.file(code, "r301") {
                                audio.sfx(f, 1.0, 1.0);
                            }
                        }
                    }
                    theater::RollEvent::Music(id) => self.roll_music = Some(id),
                    theater::RollEvent::Done => {
                        self.roll_music = None;
                        self.open_records = Some(0);
                    }
                }
            }
            if let Some(wait) = self.open_records.take() {
                self.start_records();
                if let Some(Screen::Records(r)) = self.screen.as_mut() {
                    r.wait = wait;
                }
                return;
            }
            let Some(screen) = &mut self.screen else { return };
            if let Screen::ForceResults(r) = screen {
                let (sfx, done) = r.tick(self.roster.modes.force_result_sfx);
                if let Some(code) = sfx {
                    menu::sfx::play(code);
                }
                // then the records (result.ovl goes to the ranking, state 16, as the other results do; Tekken Tag's:
                // its RECORDS, as after its GAME OVER)
                if done {
                    match self.roster.ttt {
                        Some(_) => *screen = Screen::Ttt(Box::new(ttt::Front { page: ttt::Page::Records { page: 0, scroll: 0, attract: true }, frame: 0 })),
                        None => self.open_records = Some(records::RESULTS_LOAD),
                    }
                }
            }
            // an arcade select: the CPU plays the sides nobody plays on it (a challenger's: neither)
            if let Screen::Select(s) = &*screen {
                if s.mode == Mode::Arcade {
                    self.arcade_cpu = s.sides.map(|x| x.state == menu::SideState::Off);
                }
            }
            let was_playing = matches!(screen, Screen::Movie(m, _) if m.playing);
            // (the main menu waits while the replays are open over it: no idle return to the title)
            let outcome = if self.replays.is_some() && matches!(screen, Screen::Menu(_) | Screen::Ttt(_)) { Outcome::None } else { screen.tick(&self.roster, &mut self.seed) };
            // Tekken Tag's select: its 3D characters follow it (their bodies dropped once it is left)
            match (&*screen, self.roster.ttt.as_deref()) {
                (Screen::Ttt(f), Some(d)) if matches!(f.page, ttt::Page::Select(_)) => {
                    if let ttt::Page::Select(s) = &f.page {
                        // (the profiler's "select-load" phase: the select
                        // characters' synchronous load — model + motion GLB
                        // parses, lift sweep, room — no-op unless profiling)
                        if let Some(r) = self.renderer.as_mut() {
                            r.mark_phase("select-load");
                        }
                        // (round 22: the watchdog names this phase too — the select
                        // stutter's Phase 1 (model + motion GLB parses, lift sweep,
                        // room) is synchronous here, and the scope logs it when it
                        // costs 100 ms+, the same evidence the select-gpu scope gives
                        // for Phase 2. The mark above stays: the profiler's phase.)
                        kumite_render::watchdog::scope("select-load", || self.posers.step(&self.assets, d, &self.roster, s));
                        if let Some(r) = self.renderer.as_mut() {
                            r.mark_phase("step");
                        }
                    }
                }
                _ if !self.posers.shown.is_empty() => {
                    self.posers = Default::default();
                    self.poser_models.clear();
                }
                _ => {}
            }
            // a movie's soundtrack starts with its pictures (once enough of it has arrived)
            if let (Screen::Movie(m, _), false, Some(audio)) = (&*screen, was_playing, self.audio.as_mut()) {
                if m.playing {
                    audio.music(m.audio.as_deref().map(|p| kumite_game::sound::Track::plain(p, m.looped)).as_ref());
                }
            }
            // a lost Force run: GAME OVER, then the ranking after its load (PS1: as after the result)
            if matches!(screen, Screen::GameOver { frames, records: true } if *frames >= menu::GAME_OVER_FRAMES) {
                self.open_records = Some(records::RESULTS_LOAD);
            }
            if matches!(screen, Screen::GameOver { .. }) {
                if let Some(id) = self.continue_player.take() {
                    self.records.played(id);
                    self.records.save();
                }
            }
            // the VS session's tally goes with the fight the grid select starts
            if let Screen::Grid(g) = &*screen {
                self.vs_record = g.record;
            }
            // CONTINUE? and GAME OVER show over the loser shot, which keeps running; other screens end the fight
            if matches!(screen, Screen::Continue { .. } | Screen::GameOver { .. }) || screen.ttt_over_fight() || screen.ttt_over_arena() {
                if let Some(f) = self.fight.as_mut() {
                    f.bout.step([Pad::default(); 2]);
                    if matches!(screen, Screen::Continue { .. } | Screen::GameOver { .. }) {
                        self.hud.step(&f.bout); // (its blinks go on)
                    }
                }
            } else if self.fight.is_some() || self.tag.is_some() {
                self.fight = None;
                self.tag = None;
                self.scene = None;
            }
            self.tapped.clear();
            // menu music (traced): none on the title, the main menu and OPTION (record 10 starts no BGM, and its
            // load stops what played: the attract demo's BGM 0), the select screen BGM 1 (0x80110034; Tekken Tag's
            // select's, BGM 0: its BGM 1 is the EMBU's)
            if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                let select = self.roster.ttt.as_deref().map_or(Some(1), ttt::select_bgm);
                let id = match screen {
                    Screen::Select(_) | Screen::Grid(_) | Screen::Tag(_) => select,
                    Screen::Results(r) => Some(r.music()),
                    Screen::ForceResults(_) => Some(6),
                    _ => None,
                };
                match screen {
                    // a movie's own soundtrack, once (a looping ending's, over and over)
                    Screen::Movie(m, _) => audio.music(m.audio.as_deref().filter(|_| m.playing).map(|p| kumite_game::sound::Track::plain(p, m.looped)).as_ref()),
                    // the Theater's music player (the menu itself is silent)
                    Screen::Theater(_) => audio.music(self.theater_music.and_then(|(id, col)| sound.music_column(id, col))),
                    // the staff roll's music once it started
                    Screen::StaffRoll(_) => audio.music(self.roll_music.and_then(|id| sound.music(id))),
                    // Tekken Tag's music player
                    Screen::Ttt(f) => {
                        audio.music(f.music(self.roster.ttt.as_deref()).and_then(|id| sound.music(id)));
                    }
                    // the records: a new record's BGM 2 until its fade; else whatever played goes on
                    Screen::Records(r) => {
                        if r.entry.is_some() || self.records_music.is_some() {
                            audio.music(self.records_music.and_then(|i| sound.music(i)));
                        }
                    }
                    _ => audio.music(id.and_then(|i| sound.music(i))),
                }
            }
            self.outcome(outcome);
            return;
        }
        if self.embu.is_some() {
            self.tapped.clear();
            self.step_embu();
            return;
        }
        if self.ttt_ending.is_some() {
            self.tapped.clear();
            self.step_ttt_ending();
            return;
        }
        if self.bowl.is_some() {
            self.step_bowl();
            return;
        }
        if self.fight.as_ref().is_some_and(|f| f.bout.phase == Phase::Interlude) {
            self.tapped.clear();
            self.step_cutscene();
            return;
        }
        if self.tag.is_some() {
            self.step_tag();
            return;
        }
        let [kb1, kb2, kb3, kb4] = self.pads();
        // (the scripts' pads go to fight steps only: none is lost while the fight is still loading)
        let fighting = self.fight.is_some();
        let p1 = if self.script.is_empty() || !fighting { kb1 } else { self.script.remove(0) };
        let p2_script = (!self.p2_script.is_empty() && fighting).then(|| self.p2_script.remove(0));
        self.tapped.clear();
        let select = self.select_held();
        // the arcade cleared, a Team Battle match over: the picture holds while what follows loads
        if self.ending_hold > 0 {
            self.ending_hold -= 1;
            if self.ending_hold == 0 {
                self.save_replay();
                self.match_over();
            }
            return;
        }
        let Some(fight) = self.fight.as_mut() else { return };
        if fight.pause.is_some() {
            return;
        }
        // Tekken Tag's practice: its menu pauses the fight
        if fight.ttt_practice.as_ref().is_some_and(|p| p.open) {
            return;
        }
        // practice: its menu pauses the fight (and opens by itself on the first fighting frame)
        if let Some(p) = fight.practice.as_mut() {
            p.step(fight.bout.phase == Phase::Fight);
            if p.open {
                return;
            }
        }
        let mode = fight.setup.as_ref().map(|s| s.mode);
        // P2: the second keyboard player in VS, a script, the debug dummy modes (sandbox / practice), or the CPU
        let p2_human = mode == Some(Mode::Versus) || (matches!(mode, Some(Mode::TeamBattle | Mode::Ball | Mode::Arcade)) && fight.bout.cpu[1].is_none());
        let mut pads = self.debug.pads(p1, p2_script.or(p2_human.then_some(kb2)));
        if mode == Some(Mode::Practice) {
            fight.bout.game.fight.clock = kumite_sim::ROUND_FRAMES;
        }
        if matches!(mode, Some(Mode::Watch | Mode::TimeAttack | Mode::Survival | Mode::Force | Mode::ExtraLevels)) && p2_script.is_none() {
            pads[1] = Pad::default(); // the CPU decides
        }
        if matches!(mode, Some(Mode::TeamBattle | Mode::Ball | Mode::Arcade)) && fight.bout.cpu[1].is_some() && p2_script.is_none() {
            pads[1] = Pad::default();
        }
        // (arcade: 2P won a challenge, the CPU plays 1P's side)
        if mode == Some(Mode::Arcade) && fight.bout.cpu[0].is_some() {
            pads[0] = Pad::default();
        }
        // A NEW CHALLENGER (Tekken 3: 0x80050710's sub-states 13-14, 66 frames; Tekken Tag: 0x35A6A0's 14-15, 82):
        // the fight runs on until it stands still, once past its round call or 16 frames in; then the select
        if let Some((n, still, side)) = fight.challenger {
            fight.challenger = Some((n + 1, still || fight.bout.phase != Phase::Call || n >= 16, side));
            if n + 1 >= if self.roster.ttt.is_some() { 0x52 } else { 0x4A - 8 } {
                self.challenge();
                return;
            }
            if still {
                return;
            }
        }
        // Tekken Tag's practice dummy: its TRAINING DUMMY, the second pad (CONTROLLER), or VS CPU's CPU
        if let (Some(p), Some(d), None) = (fight.ttt_practice.as_ref(), self.roster.ttt.as_deref(), p2_script) {
            let dummy = p.dummy(d);
            // (AUTO GUARD and CONTROLLER guard without the input, 0x37AF30's +0x12C; VS CPU's CPU as set_cpu has it)
            if p.mode != 1 {
                fight.bout.game.fight.fighters[1].guard_input = matches!(dummy, 5 | 11);
            }
            let f = &fight.bout.game.fight;
            pads[1] = match dummy {
                _ if p.mode == 1 => Pad::default(),
                11 => kb2,
                dummy => ttt::practice_pad(dummy, f, 1),
            };
        }
        // FREESTYLE's COMMAND CAPTURE: SELECT (Backspace, a gamepad's SELECT) with the player's pad; what it plays is
        // the dummy's pad
        if let (Some(p), Some(d), None) = (fight.ttt_practice.as_mut(), self.roster.ttt.as_deref(), p2_script) {
            let f = &fight.bout.game.fight;
            if let Some(pad) = p.capture_step(d, select, pads[0], f.facing_right(0), f.facing_right(1)) {
                pads[1] = pad;
            }
            // COMBO TRAINING's demo: SELECT; the player stands still while a side plays the combo
            let play = p.combo_step(d, select, f);
            if p.demo_on() {
                pads[0] = Pad::default();
            }
            if let Some((k, pad)) = play {
                pads[k] = pad;
            }
            if let Some((k, distance)) = p.put_back(d) {
                fight.bout.game.put_apart(k, distance);
            }
        }
        // the practice dummy: its TRAINING DUMMY action, the second pad (CONTROLLER) or the CPU (VS CPU)
        if let (Some(p), None) = (fight.practice.as_ref(), p2_script) {
            let f = &fight.bout.game.fight;
            let low = f.fighters[0].current_move(&f.data).attack_mask.mask == 0x10F;
            let d = &f.fighters[1];
            let down = p.data.inactive_moveset.is_none_or(|m| d.moveset.moveset_id != Some(m)) && d.next_is_lying(&f.data);
            pads[1] = if p.dummy_on_pad2() {
                kb2
            } else if p.cpu().is_some() {
                Pad::default()
            } else {
                p.dummy_pad(f.facing_right(1), low, down)
            };
        }
        // Force's co-op partner: the second player's pad (or the P2 script); 3P and 4P theirs
        if fight.bout.game.fight.partner.is_some() {
            fight.bout.partner_pad = p2_script.unwrap_or(kb2);
        }
        if mode == Some(Mode::Force) {
            for (k, pad) in [kb3, kb4].into_iter().enumerate() {
                let joined = fight.bout.game.more_body.get(k).is_some_and(Option::is_some);
                if let Some(slot) = fight.bout.more_human.get_mut(k) {
                    *slot = joined.then_some(pad);
                }
            }
        }
        // Ball 2 ON 2: each actor its player's pad (none: the CPU's)
        if let Some(seats) = fight.seats {
            let by = |p: Option<usize>| p.map(|p| [p1, p2_script.unwrap_or(kb2), kb3, kb4][p.min(3)]);
            pads = [by(seats[0]).unwrap_or_default(), by(seats[1]).unwrap_or_default()];
            fight.bout.partner_pad = by(seats[3]).unwrap_or_default();
            fight.bout.extra_human = by(seats[2]);
        }
        if let Some(pb) = self.demo_play.as_mut() {
            pads = pb.pads(step_no);
        }
        if let Some(d) = self.demo_rec.as_mut() {
            d.push_pads(step_no, pads);
        }
        let t = Instant::now();
        // online: the session's frames (none while connecting or waiting; several after a rollback: only a new
        // frame goes on to the sounds and effects below)
        // (Force online: the stage's events for the eyes and ears, from the frame shown)
        let mut force_shown = Vec::new();
        if let (Some(net), Some(room)) = (self.net.as_mut(), self.room.as_mut()) {
            netplay_ready(net, room);
        }
        if let Some(net) = self.net.as_mut() {
            // this computer's players' pads in (its first's, its second's); every player's out, to the fight's places
            // (BALL 2 ON 2: by its seats)
            // (a START press stays until a frame has run with it: a tick that waits would lose it; held longer, the
            // fight still takes it once)
            let start = self.net_start;
            let locals = [Pad { start: start[0], ..p1 }, Pad { start: start[1], ..kb2 }];
            let seats = fight.seats;
            let mut step = |bout: &mut Bout, all: &[Pad]| {
                // any player's START skips (BALL 2 ON 2's partner seats too): on the first side's pad, the same
                // on every computer
                let start = all.iter().any(|p| p.start);
                let by = |p: Option<usize>| p.and_then(|p| all.get(p).copied());
                let first = |p: Pad| Pad { start, ..p };
                match seats {
                    Some(s) => {
                        bout.partner_pad = by(s[3]).unwrap_or_default();
                        bout.extra_human = by(s[2]);
                        bout.step([first(by(s[0]).unwrap_or_default()), by(s[1]).unwrap_or_default()]);
                    }
                    None => bout.step([first(by(Some(0)).unwrap_or_default()), by(Some(1)).unwrap_or_default()]),
                }
            };
            let requests = net.tick(&locals[..net.local.len().min(2)]);
            let (advanced, fresh) = match (mode, self.force.as_mut().and_then(|r| r.stage.take().map(|st| (ForceCtx::of(r), st)))) {
                // Force: the fight and its stage together (P1 the player, P2 the partner, 3P and 4P), the
                // stage's events (the bosses) inside the rollback
                (Some(Mode::Force), Some((ctx, st))) => {
                    let mut state = netplay::ForceState(fight.bout.clone(), st);
                    let (roster, assets, cache) = (&self.roster, &self.assets, &self.actor_cache);
                    let mut last = Vec::new();
                    let r = netplay::apply(net, &mut state, requests, &mut |s: &mut netplay::ForceState, all: &[Pad]| {
                        let at = |p: usize| all.get(p).copied().unwrap_or_default();
                        s.0.partner_pad = at(1);
                        for k in 0..2 {
                            if let Some(slot) = s.0.more_human.get_mut(k) {
                                *slot = Some(at(2 + k));
                            }
                        }
                        // (the partner's START skips too: the step's second pad, START alone)
                        s.0.step([at(0), Pad { start: at(1).start, ..Pad::default() }]);
                        last = force_sim(roster, assets, cache, &ctx, &mut s.0, &mut s.1, false);
                    });
                    fight.bout = state.0;
                    if let Some(run) = self.force.as_mut() {
                        run.stage = Some(state.1);
                        if r.0 > 0 && r.1 {
                            run.step_hud(&fight.bout.game);
                        }
                    }
                    if r.0 > 0 && r.1 {
                        force_shown = last;
                    }
                    r
                }
                (_, back) => {
                    if let (Some(run), Some((_, st))) = (self.force.as_mut(), back) {
                        run.stage = Some(st);
                    }
                    netplay::apply(net, &mut fight.bout, requests, &mut step)
                }
            };
            // the match is over (a player left, the connection was lost, ...): why, for 3 seconds, then the room saying
            // so
            if net.gone.is_some_and(|g| g >= 180) {
                if let Some(room) = self.room.as_ref() {
                    let why = room.why_over(&net.status);
                    self.online_room(Some(why));
                } else {
                    self.net = None;
                }
                return;
            }
            if advanced > 0 {
                self.net_start = [false; 2];
            }
            if advanced == 0 || !fresh {
                return;
            }
        } else {
            fight.bout.step(pads);
        }
        self.debug.step_ms = t.elapsed().as_secs_f32() * 1000.0;
        // the run's clock: fighting frames only (0x8003CCEC)
        if fight.bout.phase == Phase::Fight {
            if let Some(r) = self.run.as_mut() {
                r.frames += 1;
            }
        }
        if mode == Some(Mode::Force) {
            if self.net.is_some() {
                self.force_shown(force_shown);
            } else {
                self.step_force();
            }
        }
        let Some(fight) = self.fight.as_mut() else { return };
        // Survival lost: GAME OVER over the human's bar
        if mode == Some(Mode::Survival) && matches!(fight.bout.phase, Phase::Result { winner } | Phase::MatchOver { winner } if winner != Some(0)) {
            let (t, c, dx) = self.roster.modes.game_over.clone();
            fight.info.under[0] = hud::Under::GameOver(t, c, dx);
        }
        // arcade lost: GAME OVER over the CPU's bar from the K.O. that decides it (record 5 0x800B1CA8, ctx+0x12); a
        // challenger's match: over the loser's (PCSX-Redux)
        if mode == Some(Mode::Arcade) && fight.bout.decided() {
            let b = &fight.bout;
            let lost = (0..2).find(|&k| !self.arcade_cpu[k] && b.wins[k] < b.rounds_to_win);
            if let Some(k) = lost {
                let (t, c, dx) = self.roster.modes.game_over.clone();
                let over = if self.arcade_cpu.contains(&true) { 1 - k } else { k };
                fight.info.under[over] = hud::Under::GameOver(t, c, dx);
            }
        }
        // scripted moves (--play): own set first, then the common set (not online: one computer's fight only)
        while self.net.is_none() && self.play_script.first().is_some_and(|p| p.0 <= self.steps + 1) {
            let (_, player, anim) = self.play_script.remove(0);
            let g = &mut fight.bout.game.fight;
            let f = &g.fighters[player];
            let own = f.moveset.moves.iter().position(|m| m.anim == anim).map(|index| kumite_sim::Current { bank: kumite_sim::data::Bank::Own, index });
            let to = own.or_else(|| g.data.common.moves.iter().position(|m| m.anim == anim).map(|index| kumite_sim::Current { bank: kumite_sim::data::Bank::Common, index }));
            match to {
                Some(to) => g.fighters[player].play(to),
                None => log::warn!("--play: no move with animation {anim}"),
            }
        }
        // (the debug's god mode and infinite health: not online, one computer's fight only)
        if self.net.is_none() {
            self.debug.after_step(&mut fight.bout.game);
        }
        if let Some(n) = self.hash_every.filter(|&n| n > 0) {
            self.hash_steps += 1;
            if self.hash_steps.is_multiple_of(n) {
                log::info!("HASH {} {:016x}", self.hash_steps, fight.bout.game.state_hash());
                // (--hash-detail: what goes into it, to find the first field that differs)
                if self.hash_detail {
                    for (k, x) in fight.bout.game.fight.fighters.iter().enumerate() {
                        let b = |v: f32| v.to_bits();
                        log::info!(
                            "HASHD {} P{k} pos {:08x} {:08x} {:08x} yaw {:08x} root {:08x} off {:08x} {:08x} {:08x} hp {} move {:?} f {} rooty {:08x} stun {} juggle {} clock {} round {:?} fframe {}",
                            self.hash_steps,
                            b(x.position.x),
                            b(x.position.y),
                            b(x.position.z),
                            b(x.yaw),
                            b(x.root_yaw),
                            b(x.offset.x),
                            b(x.offset.y),
                            b(x.offset.z),
                            x.health,
                            x.current,
                            x.frame,
                            b(x.anim_root_y),
                            x.stun,
                            x.juggle,
                            fight.bout.game.fight.clock,
                            fight.bout.game.fight.state,
                            fight.bout.game.fight.frame
                        );
                    }
                }
            }
        }
        if self.debug.enabled {
            self.history.push_back(fight.bout.clone());
            if self.history.len() > REWIND_FRAMES {
                self.history.pop_front();
            }
            self.debug.history_len = self.history.len();
        }
        self.hud.step(&fight.bout);
        if let (Some(p), Some(d)) = (fight.ttt_practice.as_mut(), self.roster.ttt.as_deref()) {
            p.hits(&fight.bout.game.fight.hits);
            p.chain_step(d, ttt::command_body(&fight.bout, 0), fight.bout.game.fight.fighters[0].alias);
        }
        if let Some(p) = fight.practice.as_mut() {
            // a side acts on its own again (its own moves, not a reaction) once its combo is over
            let neutral = std::array::from_fn(|i| fight.bout.game.fight.fighters[i].current.bank == kumite_sim::data::Bank::Own);
            p.hits(&fight.bout.game.fight.hits, neutral);
        }
        if let Some(v) = self.vfx.as_mut() {
            match fight.bout.replay_frame() {
                Some(r) => v.replay(&fight.bout.game, r),
                None => v.step(&fight.bout.game),
            }
        }
        // the pads' vibration: not in a replay or the attract demo (0x800954A4, battle type 6)
        if fight.bout.replay_frame().is_none() && mode != Some(Mode::Watch) {
            let g = &fight.bout.game.fight;
            self.rumble.fight(g, &g.data, &[(&g.fighters[0], 0, 1), (&g.fighters[1], 1, 0)]);
        }
        if let Some(sound) = &self.sound {
            // a new round, the K.O. replay and START ending the win pose key the voices off (0x8004B688)
            let reset = fight.bout.game.recorded_total < fight.heard.logged || matches!(fight.bout.replay_frame(), Some((0, true))) || fight.bout.start_ended;
            let mut sounds = fight.step_sounds();
            // WINS after the winner's own call, once the name has played (0x8006F1D4's task)
            match fight.wins.take() {
                Some((n, s)) if n > 1 => fight.wins = Some((n - 1, s)),
                Some((_, s)) => sounds.push(s),
                None => {}
            }
            // the announcer: round calls, results, the match winner (YOU WIN if a human won)
            let humans = [fight.bout.cpu[0].is_none(), fight.bout.cpu[1].is_none()];
            // (Team Battle and Survival call no round, only FIGHT: 0x8003DA8C's battle types 2 and 4 enter at 0x8003DBA0)
            use kumite_game::bout::Announcement as A;
            let call = !matches!(mode, Some(Mode::TeamBattle | Mode::Survival));
            // (Tekken 3's attract demo calls nothing: no 0x80040C00 in it, PCSX-Redux)
            let demo = mode == Some(Mode::Watch) && self.roster.ttt.is_none();
            let events = fight.bout.events.iter().filter(|e| !demo && (call || !matches!(e, A::Round(_) | A::RoundNumber(_) | A::FinalRound)));
            // the match's winner in Team Battle or between two humans: its own call (0x8003E060 -> 0x800757A8), but
            // YOU WIN for Tiger (selection 34)
            let own = self.roster.ttt.is_none() && (humans == [true; 2] || mode == Some(Mode::TeamBattle));
            let call = |w: usize| {
                let fs = fight.bout.game.sound.as_ref()?;
                let player = fight.setup.as_ref().and_then(|s| s.players.get(w)).copied();
                let tiger = player.is_some_and(|(i, c)| self.roster.characters.get(i).is_some_and(|ch| ch.id * 4 + c == 34));
                // (an extra fighter's bank has no name in it, its program 0 a grunt: its Tekken 3 namesake's call, or none)
                let (bank, row) = match player.and_then(|(i, _)| self.roster.characters.get(i)).filter(|ch| !ch.prefix.is_empty()) {
                    Some(ch) => {
                        let m = namesake(&self.roster, ch)?;
                        (format!("m{m:03}"), self.roster.voice_of.get(&m).copied().unwrap_or(0))
                    }
                    None => (fs.banks.get(w)?.clone(), *fs.voices.get(w)?),
                };
                (!tiger).then(|| sound.winner_voice(&bank, row)).flatten()
            };
            let mut wins = None;
            sounds.extend(events.filter_map(|&e| match e {
                A::Wins(w) if own => match call(w) {
                    Some(name) => {
                        wins = sound.wins_after(&name);
                        Some(name)
                    }
                    None => sound.announce(e, [true; 2]),
                },
                _ => sound.announce(e, humans),
            }));
            fight.wins = wins.or(fight.wins.take());
            if let Some(audio) = self.audio.as_mut() {
                if reset {
                    audio.voices_off(false);
                }
                for s in sounds {
                    audio.sound(&s);
                }
            }
        }
        self.steps += 1;
        let f = &fight.bout.game.fight;
        let hp = |i: usize| f.fighters[i].health / kumite_sim::ONE;
        let status = format!("P1 {} | {:>2}s | {} P2  {:?}", hp(0), f.clock / 60, hp(1), fight.bout.phase);
        if let Some(w) = &self.window {
            let paused = if self.debug.paused { " [paused]" } else { "" };
            w.set_title(&format!("OpenKumite — {} vs {} — {status} — {:.0} fps{paused}", fight.names[0], fight.names[1], self.debug.fps()));
        }
        if self.steps.is_multiple_of(60) {
            let (a, fr) = f.fighters[0].animation(&f.data);
            log::info!("{status}; P1 {a}@{fr} at {:.0}", f.fighters[0].root().x);
        }
        // the attract demo ends 90 frames after round 1's K.O. or time-up: no replay, no win pose (0x80050924);
        // the records screens are not done, so the attract loop goes on
        let demo_over = fight.setup.as_ref().is_some_and(|s| s.mode == Mode::Watch) && matches!(fight.bout.phase, Phase::Replay { .. } | Phase::Result { .. } | Phase::MatchOver { .. });
        if demo_over {
            if let Some(a) = self.audio.as_mut() {
                a.music(None);
            }
            // the records screen (mode 16), unless the demo's step (the one before) skips them (attract.json
            // `records_after_demo`, 0x80050E6C)
            let n = self.attract_steps.len().max(1);
            let before = self.attract_steps.get((self.attract.step as usize + n - 1) % n);
            if before.is_none_or(|s| s["records_after_demo"] != false) {
                self.start_records();
            } else {
                self.request_title();
            }
            return;
        }
        if fight.bout.finished() {
            // a replay ends on its last frame (the viewer stays); a match played is saved as one, then goes on
            if self.replay_view.is_some() {
                self.replay_ended();
                return;
            }
            // (the sides the players play, not the AI's seats: `--ai 1` holds as a player would)
            let cpu = if fight.setup.as_ref().is_some_and(|s| s.mode == Mode::Arcade) { self.arcade_cpu } else { [false, true] };
            let hold = load_hold(fight.setup.as_ref(), fight.ladder.len(), fight.bout.phase, cpu);
            if hold > 0 {
                self.ending_hold = hold;
                return;
            }
            self.save_replay();
            self.match_over();
        }
    }

    /// The match just over, saved as a replay (its tape and what made it): a fight, a tag brawl, a Force stage.
    fn save_replay(&mut self) {
        let Some(rec) = self.replay_rec.take() else { return };
        // (a costume's own name: Panda, not "Kuma / Panda")
        let name = |(c, k): (usize, usize)| self.roster.characters.get(c).and_then(|c| c.costumes.get(k)).map_or_else(|| "?".to_string(), |&m| self.roster.model_name(m));
        let (tape, title, result) = if let Some(t) = self.tag.as_mut() {
            let Some(tape) = t.game.tape.take() else { return };
            let s = t.setup.match_slots();
            let names: Vec<String> = s.iter().map(|p| name((p.character, p.costume))).collect();
            let title = if t.game.teams == [0, 0, 1, 1] { format!("TAG BRAWL · {} & {} vs {} & {}", names[0], names[1], names[2], names[3]) } else { format!("TAG BRAWL · {}", names.join(", ")) };
            let winner = match t.game.phase {
                kumite_game::tag::TagPhase::MatchOver { winner } => winner,
                _ => None,
            };
            let score = t.game.wins.iter().map(u32::to_string).collect::<Vec<_>>().join("–");
            let result = winner.map_or_else(|| format!("DRAW {score}"), |w| format!("TEAM {} WINS {score}", w + 1));
            (tape, title, result)
        } else if let Some(f) = self.fight.as_mut() {
            let Some(tape) = f.bout.tape.take() else { return };
            let winner = match f.bout.phase {
                Phase::MatchOver { winner } => winner,
                _ => None,
            };
            match &rec.game {
                replay::Match::Force { start, .. } => {
                    let number = self.force.as_ref().and_then(|r| r.card().0);
                    let stage = number.map_or_else(|| "FINAL STAGE".to_string(), |n| format!("STAGE {}", n + 1));
                    // (a round won on the clock is the clock run out: GAME OVER)
                    let cleared = winner == Some(0) && self.force.as_ref().and_then(|r| r.stage.as_ref()).is_some_and(|s| force_cleared(s.state, s.tally_done));
                    (tape, format!("FORCE · {} · {}", name(start.player), stage), if cleared { "STAGE CLEAR".into() } else { "GAME OVER".into() })
                }
                replay::Match::Fight { setup, ttt, .. } => {
                    let mode = match setup.mode {
                        Mode::Arcade => "ARCADE",
                        Mode::Versus => "VS",
                        Mode::TeamBattle => "TEAM BATTLE",
                        Mode::TimeAttack => "TIME ATTACK",
                        Mode::Survival => "SURVIVAL",
                        Mode::Ball => "BALL",
                        Mode::ExtraLevels => "EXTRA LEVELS",
                        _ => "MATCH",
                    };
                    let online = if rec.online { "ONLINE " } else { "" };
                    let score = format!("{}–{}", f.bout.wins[0], f.bout.wins[1]);
                    let names = setup.players.map(name);
                    let result = winner.map_or_else(|| format!("DRAW {score}"), |w| format!("{} WINS {score}", names[w.min(1)]));
                    // (a Tekken Tag tag battle: each side's pair)
                    let bench = ttt.as_ref().and_then(ttt::Run::bench);
                    let side = |k: usize| bench.map_or_else(|| names[k].clone(), |b| format!("{} & {}", names[k], name(b[k])));
                    (tape, format!("{online}{mode} · {} vs {}", side(0), side(1)), result)
                }
                replay::Match::Tag { .. } | replay::Match::Bowl { .. } => return,
            }
        } else if let Some(b) = self.bowl.as_ref() {
            let names: Vec<String> = b.records.iter().map(|&m| self.roster.model_name(m)).collect();
            let result = match b.scene.bowl.winner() {
                Some(w) if names.len() > 1 => format!("{} WINS {}", names.get(w).map_or("?", String::as_str), b.scene.bowl.cards.get(w).map_or(0, |c| c.total())),
                _ => b.scene.bowl.cards.iter().map(|c| c.total().to_string()).collect::<Vec<_>>().join("–"),
            };
            (b.tape.clone(), format!("BOWL · {}", names.join(" vs ")), result)
        } else {
            return;
        };
        let inputs = tape.to_vec();
        let file = replay::ReplayFile {
            version: replay::VERSION,
            engine: env!("CARGO_PKG_VERSION").into(),
            data: self.assets.fingerprint(),
            recorded: replay::now(),
            title,
            result,
            online: rec.online,
            kept: false,
            game: rec.game,
            steps: inputs.len() as u64,
            hash: self.match_hash(),
            inputs: replay::encode(&inputs),
            ai: if rec.online { [None; 4] } else { self.ai_seats },
        };
        match replay::save(&file) {
            Ok(id) => log::info!("replay {id} saved: {} ({} steps)", file.title, file.steps),
            Err(e) => log::warn!("the replay was not saved: {e:#}"),
        }
    }

    /// Watch a replay: its match loaded from what made it (a fight, a tag brawl, a Force stage), its inputs playing
    /// it.
    fn play_replay(&mut self, entry: replay::Entry) {
        // (checked here, whatever asked: the list, `--replay`, a video)
        let why = if !entry.file.plays_on(&self.assets.fingerprint()) {
            Some("it was recorded on other game data or another version")
        } else if !entry.file.sane(&self.roster) {
            Some("the file is damaged")
        } else {
            None
        };
        if let Some(why) = why {
            let said = format!("This replay cannot play here: {why}.");
            log::warn!("replay {}: {said}", entry.id);
            match self.replays.as_mut() {
                Some(b) => b.message = Some(said),
                None => self.debug.say(said),
            }
            return;
        }
        let inputs: Arc<[kumite_game::bout::StepInput]> = replay::decode(&entry.file.inputs).into();
        let game = entry.file.game.clone();
        self.replays = None;
        self.replay_counters_before = Some(kumite_game::bout::counters());
        self.replay_next = Some(Box::new((entry, inputs)));
        (self.debug.paused, self.debug.speed, self.debug.free_cam) = (false, 1.0, None);
        self.replay_joins.clear();
        match game {
            replay::Match::Fight { setup, ladder, ttt, .. } => {
                self.ttt_run = ttt;
                self.load_fight(setup, ladder);
            }
            replay::Match::Tag { setup, stage, .. } => {
                self.replay_tag_stage = Some(self.tag_stage);
                self.tag_stage = Some(stage);
                self.start_tag(setup);
            }
            replay::Match::Force { setup, start, joins } => {
                let Some(data) = self.force_data.clone() else {
                    self.replay_next = None;
                    self.debug.say("this game data has no Force");
                    return;
                };
                self.force = Some(forcerun::ForceRun::from_start(data, &start));
                self.replay_joins = joins;
                self.load_fight(setup, Vec::new());
            }
            replay::Match::Bowl { teams, seed } => {
                self.seed = seed;
                if let Err(e) = self.start_bowl(&teams) {
                    self.replay_next = None;
                    self.debug.say(format!("Tekken Bowl: {e:#}"));
                }
            }
        }
    }

    /// What the replays' list asked for.
    fn browser_action(&mut self, action: Option<replay_view::BrowserAction>) {
        use replay_view::BrowserAction as A;
        // (after a system dialog: the key that closed it, and its release, stay out of the game)
        match action {
            Some(A::Play(e)) => self.play_replay(*e),
            Some(A::Close) => self.replays = None,
            Some(A::Export(e)) => {
                let saved = replay::to_bytes(&e.file).and_then(|b| files::save(&replay::file_name(&e.file), &files::REPLAY, &b));
                self.keys_after = Some(Instant::now() + Duration::from_millis(400));
                let said = match saved {
                    Ok(Some(to)) => format!("Exported: {to}"),
                    Ok(None) => return,
                    Err(err) => format!("Not exported: {err:#}"),
                };
                if let Some(b) = self.replays.as_mut() {
                    b.message = Some(said);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Some(A::Video(e)) => self.video_dialog = Some(video_export::Dialog::new(*e, true, None)),
            #[cfg(target_arch = "wasm32")]
            Some(A::Video(_)) => {}
            Some(A::Import) => {
                let opened = files::open(&files::REPLAY);
                self.keys_after = Some(Instant::now() + Duration::from_millis(400));
                if !opened.is_empty() {
                    self.import_replays(opened);
                }
            }
            None => {}
        }
    }

    /// The video's options answered (save it: where, then the export), and its panel's buttons.
    #[cfg(not(target_arch = "wasm32"))]
    fn video_actions(&mut self, dialog: Option<video_export::DialogAction>, status: Option<video_export::StatusAction>) {
        match dialog {
            Some(video_export::DialogAction::Export) => {
                let Some(d) = self.video_dialog.take() else { return };
                if self.video_export.as_ref().is_some_and(video_export::Export::running) {
                    self.debug.say("a video is being made: one at a time");
                    return;
                }
                let name = replay::file_name(&d.entry.file).replace(".okreplay", ".mp4");
                let out = files::save_path(&name, &files::VIDEO);
                self.keys_after = Some(Instant::now() + Duration::from_millis(400));
                let Some(out) = out else { return };
                match video_export::Export::start(&d, out, &self.assets.root) {
                    Ok(x) => self.video_export = Some(x),
                    Err(e) => self.debug.say(format!("the video could not start: {e:#}")),
                }
            }
            Some(video_export::DialogAction::Cancel) => self.video_dialog = None,
            None => {}
        }
        match status {
            Some(video_export::StatusAction::Cancel) => {
                if let Some(mut x) = self.video_export.take() {
                    x.cancel();
                }
            }
            Some(video_export::StatusAction::Show) => {
                if let Some(x) = self.video_export.as_ref() {
                    x.show();
                }
            }
            Some(video_export::StatusAction::Close) => self.video_export = None,
            None => {}
        }
    }

    /// Replay files someone shared (opened, or dropped on the window): imported, the list open with the last.
    fn import_replays(&mut self, opened: Vec<(String, Vec<u8>)>) {
        let (mut last, mut said) = (None, Vec::new());
        for (name, bytes) in opened {
            match replay::import(&bytes) {
                Ok(id) => {
                    said.push(format!("Imported {name}"));
                    last = Some(id);
                }
                Err(e) => said.push(format!("{name}: {e:#}")),
            }
        }
        if self.replays.is_none() && self.replay_view.is_none() && (self.screen.is_some() || self.fight.is_none()) {
            self.replays = Some(replay_view::Browser::new(self.assets.fingerprint(), None));
        }
        if let Some(b) = self.replays.as_mut() {
            b.reload(last.as_deref(), said.join(" · "));
        } else {
            self.debug.say(said.join(" · "));
        }
    }

    /// Leave the replay: back to the replays over the main menu.
    fn exit_replay(&mut self) {
        let Some(v) = self.replay_view.take() else { return };
        kumite_game::bout::set_counters(v.counters_before);
        (self.debug.paused, self.debug.speed, self.debug.free_cam) = (false, 1.0, None);
        (self.fight, self.scene, self.tag, self.force, self.ttt_run, self.bowl) = (None, None, None, None, None, None);
        if let Some(stage) = self.replay_tag_stage.take() {
            self.tag_stage = stage;
        }
        self.replay_joins.clear();
        if let Some(vfx) = self.vfx.as_mut() {
            vfx.clear();
        }
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        self.screen = Some(if self.roster.ttt.is_some() { Screen::Ttt(Box::new(ttt::Front::menu_on(&self.roster, ttt::REPLAYS))) } else { Screen::menu(menu::difficulty()) });
        self.replays = Some(replay_view::Browser::new(self.assets.fingerprint(), Some(&v.id)));
    }

    /// Seek the replay to `step`: from the copy before it, run on to it (the sounds and effects of the steps
    /// passed are not played).
    fn replay_seek(&mut self, step: usize) {
        let at = self.replay_played();
        let Some(v) = self.replay_view.as_mut() else { return };
        let step = step.min(v.total);
        if step < v.total {
            v.ended = false;
        }
        let from = (step < at || step - at > replay_view::SNAPSHOT_EVERY).then(|| v.snapshot_before(step).map(|s| s.1.clone())).flatten();
        if let Some(snap) = from {
            self.replay_restore(snap);
        }
        while self.replay_played() < step && !self.replay_finished() {
            self.replay_sim_step();
        }
        if let Some(vfx) = self.vfx.as_mut() {
            vfx.clear();
        }
        self.lag = Duration::ZERO;
    }

    /// What the replay viewer asked for this frame.
    fn replay_requests(&mut self) {
        let Some(v) = self.replay_view.as_mut() else { return };
        for r in std::mem::take(&mut v.requests) {
            match r {
                replay_view::Request::Seek(s) => self.replay_seek(s),
                replay_view::Request::TogglePause => {
                    // at the end: from the start again
                    if self.replay_finished() {
                        self.replay_seek(0);
                        self.debug.paused = false;
                    } else {
                        self.debug.paused = !self.debug.paused;
                    }
                }
                replay_view::Request::Step => {
                    self.debug.paused = true;
                    self.debug.step_frames += 1;
                }
                replay_view::Request::Speed(x) => self.debug.speed = x,
                replay_view::Request::FreeCam => {
                    let from = self.game().map(|g| -kumite_game::view_camera(&g.camera.view).1);
                    self.debug.toggle_free_cam(from);
                }
                replay_view::Request::Keep(kept) => {
                    if let Some(v) = self.replay_view.as_mut() {
                        match replay::set_kept(&v.id, kept) {
                            Ok(()) => v.file.kept = kept,
                            Err(e) => log::warn!("keeping the replay: {e:#}"),
                        }
                    }
                }
                replay_view::Request::Video =>
                {
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(v) = self.replay_view.as_ref() {
                        self.debug.paused = true;
                        let entry = replay::Entry { id: v.id.clone(), file: v.file.clone() };
                        self.video_dialog = Some(video_export::Dialog::new(entry, v.hud, self.debug.free_cam));
                    }
                }
                replay_view::Request::Exit => {
                    self.exit_replay();
                    return;
                }
            }
        }
    }

    /// A key while a replay plays (keyboard or pad): START pauses, BACK leaves, left / right seek 5 s, up / down the
    /// speed, button 1 a step.
    fn replay_key(&mut self, key: Key) {
        let at = self.replay_played();
        let Some(v) = self.replay_view.as_mut() else { return };
        let speed = self.debug.speed;
        let next_speed = |up: bool| {
            let i = replay_view::SPEEDS.iter().position(|s| (s - speed).abs() < 1e-3).unwrap_or(3);
            replay_view::SPEEDS[if up { (i + 1).min(replay_view::SPEEDS.len() - 1) } else { i.saturating_sub(1) }]
        };
        let r = match key {
            Key::Start => replay_view::Request::TogglePause,
            Key::Back => replay_view::Request::Exit,
            Key::Left => replay_view::Request::Seek(at.saturating_sub(300)),
            Key::Right => replay_view::Request::Seek(at + 300),
            Key::Up => replay_view::Request::Speed(next_speed(true)),
            Key::Down => replay_view::Request::Speed(next_speed(false)),
            Key::Button(0) => replay_view::Request::Step,
            Key::Button(1) => replay_view::Request::FreeCam,
            Key::Button(2) => {
                v.hud = !v.hud;
                return;
            }
            Key::Button(_) => {
                v.inputs = !v.inputs;
                return;
            }
        };
        v.requests.push(r);
    }

    /// Online: the room's messages and events, each frame.
    fn step_online(&mut self) {
        let Some(room) = self.room.as_mut() else { return };
        let mut events = room.poll();
        // the setup's clock: nobody keeps the others waiting (the host's running out finishes the setup everywhere)
        let on_setup = matches!(self.screen, Some(Screen::Grid(_) | Screen::Tag(_) | Screen::Ttt(_))) && self.fight.is_none() && self.tag.is_none();
        if !on_setup {
            self.setup_clock = None;
        } else {
            // (Tekken Tag: its select's own timer, which it shows)
            let full = self.roster.ttt.as_deref().and_then(ttt::select_frames).filter(|_| matches!(self.screen, Some(Screen::Ttt(_))));
            let left = self.setup_clock.get_or_insert(full.unwrap_or(room::SETUP_SECONDS * 60));
            *left = left.saturating_sub(1);
            if *left == 0 && room.host() {
                self.setup_clock = Some(u32::MAX);
                room.time_up(&mut events);
            }
        }
        self.room_events(events);
        if let (Some(room), Some(Screen::Room(rs))) = (self.room.as_ref(), self.screen.as_mut()) {
            rs.update(room);
        }
    }

    /// What happened in the room: keys on the room's screens (every computer applies them alike), the host's
    /// matches, the room changing or ending.
    fn room_events(&mut self, events: Vec<room::RoomEvent>) {
        let mut queue: std::collections::VecDeque<room::RoomEvent> = events.into();
        while let Some(e) = queue.pop_front() {
            let Some(room) = self.room.as_mut() else { return };
            match e {
                room::RoomEvent::Key { player, key } => {
                    let players = room.players();
                    let outcome = match self.screen.as_mut() {
                        Some(Screen::Room(rs)) => {
                            if let Some(mode) = rs.key(player, key, players) {
                                self.online_setup(mode);
                            }
                            None
                        }
                        // the two-player select: player k is side k
                        Some(Screen::Grid(g)) if player < 2 => Some(g.key(player, key, &self.roster)),
                        Some(Screen::Tag(t)) => Some(t.key(player, key, &self.roster)),
                        Some(Screen::Ttt(f)) if player < 2 => Some(f.key(player, key, &self.roster, &mut self.seed)),
                        _ => None,
                    };
                    match outcome {
                        Some(Outcome::Quit) => self.online_room(None),
                        o => queue.extend(self.host_start(o)),
                    }
                }
                room::RoomEvent::TimeUp => {
                    let outcome = match self.screen.as_mut() {
                        Some(Screen::Grid(g)) => {
                            g.finish(&self.roster);
                            None
                        }
                        Some(Screen::Tag(t)) => Some(t.finish(&self.roster)),
                        Some(Screen::Ttt(f)) => f.finish(&self.roster),
                        _ => None,
                    };
                    queue.extend(self.host_start(outcome));
                }
                room::RoomEvent::Start { setup, seed, session } if setup.valid(&self.roster) => self.start_room_match(setup, seed, session),
                room::RoomEvent::Start { .. } => {
                    self.leave_online("THE HOST'S MATCH IS NOT VALID");
                    return;
                }
                room::RoomEvent::Members => {
                    // the room's mode cursor back to the top on every computer (the host's list and the keys come in
                    // one order): one seated just now starts there, so every room screen moves alike
                    if let Some(Screen::Room(rs)) = self.screen.as_mut() {
                        rs.cursor = 0;
                    }
                    // a player of the match on left: the match ends, back to the room
                    let players = room.players();
                    if let Some(n) = self.net.as_ref() {
                        if n.players != players {
                            self.online_room(Some("A PLAYER LEFT".into()));
                        }
                    } else if !matches!(self.screen, Some(Screen::Room(_))) && room.members.len() > 1 && self.online_mode.is_some_and(|m| !m.fits(players)) {
                        self.online_room(Some("A PLAYER LEFT".into()));
                    }
                }
                // the host went back to the room: a match this one still plays (alone) is over
                // (a match already over shows its own reason out first; the events after this one still apply)
                room::RoomEvent::Back => {
                    // (also a computer that finished its match first, on the setup screen: the host is in the room)
                    let over_here = self.net.as_ref().is_some_and(|n| n.gone.is_some());
                    if !over_here && !matches!(self.screen, Some(Screen::Room(_))) {
                        self.online_room(Some("THE HOST WENT BACK TO THE ROOM".into()));
                    }
                }
                room::RoomEvent::Left(why) => {
                    self.leave_online(&why);
                    return;
                }
            }
        }
    }

    /// A match over here (not cut short): for [`LINGER`] more its session is polled, no frame run, and its last
    /// inputs are sent again every 100 ms (ggrs's own resend waits for a quiet the others' resends keep breaking: a
    /// lost last packet held them short of the match's end).
    fn linger_net(&mut self) {
        if let Some(n) = self.net.take().filter(|n| n.gone.is_none()) {
            let session = self.room.as_ref().map(|r| r.matches);
            self.net_linger = Some(Linger { net: n, session, since: Instant::now(), sent: None });
        }
    }

    /// Online: the room's screen (after leaving a setup, or a match cut short: `note` why); the host lets players in.
    fn online_room(&mut self, note: Option<String>) {
        self.net = None;
        self.waiting = None;
        self.fight = None;
        self.tag = None;
        self.ttt_run = None;
        self.scene = None;
        self.online_mode = None;
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        let Some(room) = self.room.as_mut() else {
            // (a session without a room, `--net-local`: its match over, the title)
            self.screen = Some(Screen::title());
            return;
        };
        room.open = true;
        // the guests still in a match (one that went on alone: TAG ARCADE's next pair) come back too
        if room.host() {
            room.back();
        }
        let mut rs = room::RoomScreen { note, modes: room::OnlineMode::list(self.roster.ttt.as_deref()), ..Default::default() };
        rs.update(room);
        self.screen = Some(Screen::Room(Box::new(rs)));
    }

    /// Online: back to the mode's setup after a run (Force).
    fn online_room_setup(&mut self) {
        self.linger_net();
        self.fight = None;
        self.scene = None;
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        match self.online_mode {
            Some(mode) => self.online_setup(mode),
            None => self.online_room(None),
        }
    }

    /// Online: the mode's setup screen, on every computer alike (the room closes to newcomers).
    fn online_setup(&mut self, mode: room::OnlineMode) {
        let Some(room) = self.room.as_mut() else { return };
        room.open = false;
        self.online_mode = Some(mode);
        let seed = room.seed;
        let record = room.record;
        self.screen = Some(mode.screen(&self.roster, seed, record));
    }

    /// Online: a setup screen's match, started by the host (its events, for every computer alike).
    fn host_start(&mut self, outcome: Option<Outcome>) -> Vec<room::RoomEvent> {
        let setup = match outcome {
            Some(Outcome::Fight(f, _)) => room::MatchSetup::Fight(f),
            Some(Outcome::StartTag(t)) => room::MatchSetup::Tag(t),
            Some(Outcome::TttFight(r)) => room::MatchSetup::Ttt(r),
            _ => return Vec::new(),
        };
        let mut out = Vec::new();
        if let Some(room) = self.room.as_mut().filter(|r| r.host()) {
            room.start(setup, &self.roster, &mut out);
        }
        out
    }

    /// Online: the match the host started: every computer loads it and joins its rollback session (a player per
    /// room player: this computer's own are local, the others at their computers' seats).
    fn start_room_match(&mut self, setup: room::MatchSetup, seed: u32, session: u32) {
        let Some(room) = self.room.as_mut() else { return };
        // (not seated yet: not in this match)
        if room.seat().is_none() {
            return;
        }
        // (the host's number: a guest seated late counts from it)
        room.matches = session;
        self.net_start = [false; 2];
        kumite_game::bout::reset_camera_counters();
        room.link.borrow_mut().seats = room.members.iter().map(|m| m.token).collect();
        let players = room.players();
        log::info!("online: match {session} ({players} players), seed {seed}");
        self.seed = seed;
        self.screen = None;
        // (a seat or slot given to a player the room no longer has, or never had: the CPU's, alike everywhere)
        let here = |p: Option<usize>| p.filter(|&p| p < players);
        match setup {
            room::MatchSetup::Fight(mut setup) => {
                if let Some(d) = setup.partners.as_mut() {
                    d.seats = d.seats.map(here);
                }
                // BALL: a side nobody plays is the CPU's, the same pick on every computer (from the seed)
                if setup.mode == Mode::Ball {
                    let n = self.roster.characters.len().max(1);
                    self.ball_cpu = match setup.partners {
                        Some(d) => [d.seats[0].is_none(), d.seats[1].is_none()],
                        None => setup.players.map(|p| p.0 == menu::CPU_SIDE),
                    };
                    for (k, p) in setup.players.iter_mut().enumerate() {
                        if p.0 == menu::CPU_SIDE {
                            *p = ((seed as usize >> (4 * k)) % n, 0);
                        }
                    }
                }
                self.load_fight(setup, Vec::new());
            }
            // (Tekken Tag's VS BATTLE: its run's pairs and rules, as a run's fight loads)
            room::MatchSetup::Ttt(run) => {
                if let Some(d) = self.roster.ttt.clone() {
                    let setup = run.setup(&d);
                    // (TEKKEN BALL: both sides played, 2 ON 2's partners the CPU's)
                    self.ball_cpu = [false; 2];
                    self.ttt_run = Some(*run);
                    self.load_fight(setup, Vec::new());
                }
            }
            room::MatchSetup::Tag(mut setup) => {
                for s in &mut setup.slots {
                    s.player = here(s.player);
                }
                if setup.mode == tagrun::TagMode::Force {
                    self.start_force_setup(&setup);
                } else {
                    self.start_tag(setup);
                }
            }
        }
        // (the match did not load: the room is left, no session for it)
        self.open_room_session();
    }

    /// A Force run from TAG BRAWL's setup in its Force mode (online's, or offline once 3P or 4P joined): 1P's
    /// fighter plays the player, 2P's the partner, 3P's and 4P's beside them (all from the first stage); a player in
    /// no slot stays out.
    fn start_force_setup(&mut self, setup: &tagrun::TagSetup) {
        let pick = |p: usize| setup.slots.iter().find(|s| s.player == Some(p)).map(|s| (s.character, s.costume));
        let p1 = pick(0).unwrap_or((setup.slots[0].character, setup.slots[0].costume));
        self.new_force_run(p1, setup.difficulty);
        let costume_num = |p: (usize, usize)| {
            let c = &self.roster.characters[p.0];
            let model = c.costumes[p.1.min(c.costumes.len() - 1)];
            self.roster.costume_of.get(&model).copied().unwrap_or(0)
        };
        let partner = pick(1);
        let more: [Option<(usize, usize, usize)>; 2] = std::array::from_fn(|j| pick(2 + j).map(|p| (p.0, p.1, costume_num(p))));
        if let Some(run) = self.force.as_mut() {
            run.partner = partner;
            run.more_players = more;
        }
        self.start_force_stage();
    }

    /// Online: a new rollback session for the next match of a run (TAG ARCADE's next pair), on every computer at the
    /// same point of the match before.
    fn room_session(&mut self) {
        let Some(room) = self.room.as_mut() else { return };
        room.matches = room.matches.wrapping_add(1);
        self.open_room_session();
    }

    /// Online: the rollback session of the room's current match (`room.matches`), a player a room player (this
    /// computer's own local, the others at their computers' seats).
    fn open_room_session(&mut self) {
        let Some(room) = self.room.as_mut() else { return };
        let me = room.seat();
        let players: Vec<Option<netplay::NetAddr>> = (0..room.players()).map(|p| room.owner(p).filter(|&s| Some(s) != me).map(|s| netplay::NetAddr::Seat(s as u8))).collect();
        let socket = netlink::LinkSocket::open(room.link.clone(), room.matches);
        #[cfg(not(target_arch = "wasm32"))]
        let session =
            if self.net_bad == Default::default() { netplay::NetPlay::p2p(socket, &players) } else { netplay::NetPlay::p2p(netplay::LossySocket::new(socket, self.net_bad, room.matches), &players) };
        #[cfg(target_arch = "wasm32")]
        let session = netplay::NetPlay::p2p(socket, &players);
        match session {
            Ok(n) => self.net = Some(n),
            // (no session: the match would run alone here, unchecked; the room is left, saying why)
            // (the host: back to the room, the guests called back; a guest: out of the room, the others told)
            Err(e) => {
                log::error!("online: {e:#}");
                if self.room.as_ref().is_some_and(|r| r.host()) {
                    self.online_room(Some("THE MATCH COULD NOT START".into()));
                } else {
                    self.leave_online("THE MATCH COULD NOT START");
                }
            }
        }
    }

    /// Online: leave the room (BACK on its screen, or the room ended): ONLINE's screen with `why`.
    fn leave_online(&mut self, why: &str) {
        self.net_linger = None;
        if let Some(mut r) = self.room.take() {
            r.leave();
        }
        self.net = None;
        self.waiting = None;
        self.fight = None;
        self.tag = None;
        self.ttt_run = None;
        self.scene = None;
        self.online_mode = None;
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        self.screen = Some(match self.online_back.take() {
            Some(mut o) => {
                o.waiting = (!why.is_empty()).then(|| why.to_string());
                Screen::Online(o)
            }
            None => Screen::menu(menu::difficulty()),
        });
    }

    /// ONLINE's START: into a room (create or join one by its code, host or join by IP).
    fn start_online(&mut self, setup: onlinemenu::OnlineSetup) {
        self.records.online_name = setup.name.clone();
        self.records.save();
        let link: anyhow::Result<netlink::Link> = match setup.method {
            onlinemenu::Method::CreateRoom => Ok(online::room_link(&self.signal, &setup.code, &setup.name, setup.locals, true)),
            onlinemenu::Method::JoinRoom => Ok(online::room_link(&self.signal, &setup.code, &setup.name, setup.locals, false)),
            #[cfg(not(target_arch = "wasm32"))]
            onlinemenu::Method::HostIp => direct::host(direct::DEFAULT_PORT, &setup.name, setup.locals),
            #[cfg(not(target_arch = "wasm32"))]
            onlinemenu::Method::JoinIp => direct::join(&setup.code, &setup.name, setup.locals),
            #[cfg(target_arch = "wasm32")]
            _ => Err(anyhow::anyhow!("no IP play in a browser")),
        };
        match link {
            Ok(l) => self.enter_room(l),
            Err(e) => {
                if let Some(Screen::Online(o)) = self.screen.as_mut() {
                    o.waiting = Some(format!("{e:#}").to_uppercase());
                }
            }
        }
    }

    /// Into the room over `link`: its screen (ONLINE's comes back when the room ends).
    fn enter_room(&mut self, mut link: netlink::Link) {
        link.assets = self.assets.fingerprint();
        if let Some(Screen::Online(o)) = self.screen.take() {
            let mut o = o;
            o.waiting = None;
            self.online_back = Some(o);
        }
        // (from the command line: ONLINE's screen to come back to all the same)
        if self.online_back.is_none() {
            self.online_back = Some(Box::new(onlinemenu::OnlineMenu::new(self.seed, 1)));
        }
        // (files without a fingerprint cannot be told apart from another computer's: not online)
        if link.assets.is_empty() {
            self.leave_online("RECONVERT THE GAME FILES (KUMITE_CONVERT)");
            return;
        }
        let seed = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos() | 1);
        self.room = Some(room::Room::new(link, seed));
        self.online_room(None);
    }

    /// The match is over: next arcade stage, continue, ending, or back to select.
    fn match_over(&mut self) {
        // online Force: a cleared stage waits for its tally (300 frames), then the next stage in a session of
        // its own; the run over (lost or done), back to its setup
        if self.room.is_some() && self.net.is_some() && self.force_fight() {
            let winner = self.fight.as_ref().and_then(|f| match f.bout.phase {
                Phase::MatchOver { winner } => winner,
                _ => None,
            });
            let Some(run) = self.force.as_mut() else { return };
            if winner == Some(0) {
                run.clear_frames += 1;
                if !(run.stage.as_ref().is_some_and(|s| s.tally_done) && run.clear_frames >= 300) {
                    return;
                }
                if let Some(f) = self.fight.as_ref() {
                    run.clock = f.bout.game.fight.clock;
                }
                let more = run.next();
                self.fight = None;
                self.scene = None;
                self.linger_net();
                if more {
                    // (online: the next stage's bout counts its cameras alike on every computer)
                    if self.room.is_some() {
                        kumite_game::bout::reset_camera_counters();
                    }
                    self.start_force_stage();
                    self.room_session();
                    return;
                }
            }
            self.force = None;
            self.online_room_setup();
            return;
        }
        // online: the tally, then back to the mode's setup (the room stays)
        if self.net.is_some() {
            self.linger_net();
            let winner = self.fight.as_ref().and_then(|f| match f.bout.phase {
                Phase::MatchOver { winner } => winner,
                _ => None,
            });
            if let (Some(r), Some(room::OnlineMode::Versus)) = (self.room.as_mut(), self.online_mode) {
                match winner {
                    Some(w) => r.record.wins[w] += 1,
                    None => r.record.draws += 1,
                }
            }
            if let Some(a) = self.audio.as_mut() {
                a.music(None);
            }
            let setup = self.fight.as_ref().and_then(|f| f.setup.clone());
            self.fight = None;
            self.scene = None;
            self.ttt_run = None;
            match (self.online_mode, setup) {
                // BALL 2 ON 2: its four-slot setup again, the same seats
                (Some(room::OnlineMode::Ball2), Some(s)) => self.screen = Some(Screen::Tag(Box::new(tagrun::TagSelect::ball_again(&self.roster, &s)))),
                (Some(mode), _) => self.online_setup(mode),
                _ => self.online_room(None),
            }
            return;
        }
        if self.force.is_some() && self.fight.as_ref().is_some_and(|f| f.setup.as_ref().is_some_and(|s| s.mode == Mode::Force)) {
            let winner = self.fight.as_ref().and_then(|f| match f.bout.phase {
                Phase::MatchOver { winner } => winner,
                _ => None,
            });
            let start = self.tapped.contains(&KeyCode::Enter);
            self.force_over(winner, start);
            return;
        }
        let Some(fight) = self.fight.take() else { return };
        let winner = match fight.bout.phase {
            Phase::MatchOver { winner } => winner,
            _ => None,
        };
        let Some(setup) = fight.setup.clone() else {
            self.fight = Some(fight); // sandbox: keep going
            return;
        };
        // Tekken Tag's front end: its run decides (the next fight, CONTINUE?, the results); the unlocks are saved
        if let (Some(run), Some(d)) = (self.ttt_run.take(), self.roster.ttt.clone()) {
            let f = &fight.bout.game.fight;
            let (health, max) = (f.fighters.each_ref().map(|x| x.health), f.fighters.each_ref().map(|x| x.max_health));
            // (a tag battle's members in their run order, the fighting one's health its fighter's)
            let tag = f.teams.as_deref().map(|t| {
                std::array::from_fn(|k| {
                    std::array::from_fn(|m| {
                        let x = &t[k].members[m];
                        (if m == t[k].active { f.fighters[k].health } else { x.health }, x.cap, x.max_health)
                    })
                })
            });
            let mut progress = ttt::progress();
            let next = run.after(&d, &self.roster, &mut progress, winner, health, max, tag, self.hud.run_frames(), &mut self.seed);
            ttt::set_progress(progress.clone());
            self.records.ttt = progress;
            self.records.save();
            // (CONTINUE? over the fight's scene and HUD, which keep running)
            let over_fight = matches!(next, ttt::Next::Screen(ttt::Page::Continue { .. } | ttt::Page::NameEntry { .. } | ttt::Page::SurvivalResults { .. }));
            if over_fight {
                self.fight = Some(fight);
            } else {
                self.scene = None;
            }
            match next {
                ttt::Next::Fight(r) => self.outcome(Outcome::TttFight(r)),
                ttt::Next::Screen(page) => self.screen = Some(Screen::Ttt(Box::new(ttt::Front { page, frame: 0 }))),
                ttt::Next::Ending(e, costume, page) => self.start_ttt_ending(e, costume, true, page),
            }
            return;
        }
        // a lost arcade match keeps its scene: CONTINUE? shows over the loser shot
        // (arcade: the side its player plays; a challenger's match: None)
        let human = match self.arcade_cpu {
            [false, true] => Some(0),
            [true, false] => Some(1),
            _ => None,
        }
        .filter(|_| setup.mode == Mode::Arcade);
        let continues = (setup.mode == Mode::TimeAttack && winner != Some(0)) || human.is_some_and(|h| winner != Some(h));
        if !continues {
            self.scene = None;
        }
        let id_of = |roster: &Roster, k: usize| roster.characters.get(k).map_or(0, |c| c.id);
        let ids = [id_of(&self.roster, setup.players[0].0), id_of(&self.roster, setup.players[1].0)];
        if let Some(mut run) = self.run.take().filter(|r| r.mode() == setup.mode) {
            // Team Battle between two players: each match counts for both (0x800B1328 / 0x800B13AC)
            if setup.mode == Mode::TeamBattle && run.humans() == [true, true] {
                self.records.two_player(ids, winner);
            }
            let f = &fight.bout.game.fight;
            let health = [f.fighters[0].health, f.fighters[1].health];
            let max = [f.fighters[0].max_health, f.fighters[1].max_health];
            match run.after(&setup, winner, health, max, &self.roster.modes, &mut self.records, &self.roster) {
                modes::Next::Fight => {
                    let next = run.setup(&self.roster, &self.roster.modes, &mut self.seed, self.frames as u32);
                    self.run = Some(run);
                    self.start_fight(next, Vec::new());
                }
                modes::Next::Continue(s) => {
                    self.continue_player = Some(ids[0]);
                    self.run = Some(run);
                    self.screen = Some(Screen::Continue { setup: s, ladder: Vec::new(), countdown: menu::CONTINUE_FRAMES });
                    self.fight = Some(fight);
                }
                modes::Next::Results(r) => {
                    // the session's character(s) played (TA / Survival: the player; Team: the human sides' leaders)
                    self.continue_player = None;
                    match &r.kind {
                        modes::ResultKind::Team { run: t } => {
                            for team in t.teams.iter().filter(|t| t.human) {
                                if let Some(m) = team.members.first() {
                                    self.records.played(id_of(&self.roster, m.0));
                                }
                            }
                        }
                        _ => self.records.played(ids[0]),
                    }
                    self.records.save();
                    self.screen = Some(Screen::Results(r));
                }
            }
            return;
        }
        let h = human.unwrap_or(0);
        // the run's next fight: its player on its side against the ladder's (the CPU yields in a mirror match)
        let ladder_fight = |roster: &Roster, h: usize, level: usize| {
            let mut next = menu::arcade_setup(roster, setup.players[h], setup.difficulty, &fight.ladder, level);
            menu::distinct_models(roster, &mut next);
            if h == 1 {
                next.players.swap(0, 1);
            }
            next
        };
        match setup.mode {
            // a challenger's match (0x800B134C, two players): the loser drops out, the winner goes on with the
            // run's fight
            Mode::Arcade if human.is_none() => {
                self.records.two_player(ids, winner);
                self.records.save();
                if let Some(w) = winner {
                    self.arcade_cpu[1 - w] = true;
                }
                log::info!("arcade: a challenger's match won by {winner:?}");
                let next = match winner {
                    Some(w) => ladder_fight(&self.roster, w, setup.level),
                    None => setup,
                };
                self.start_fight(next, fight.ladder);
            }
            Mode::Arcade if winner == Some(h) && setup.level + 1 >= fight.ladder.len() => {
                self.continue_player = None;
                self.records.played(ids[h]);
                self.records.save();
                // the champion's ending movie, then the ending screen
                // the ending flags (0x800B1E88), then the champion's ending movie (0x800FEFD4) and the staff roll
                let id = fight.characters[h];
                let costume = self.roster.costume_of.get(&fight.bout.game.bodies[h].model_record).copied().unwrap_or(0);
                self.screen = Some(match self.roster.theater.clone() {
                    Some(t) => {
                        t.clear(id, costume, &mut self.records.endings, &mut self.records.alternate);
                        if let Some(b) = t.extra_bit(id, costume) {
                            self.records.endings_extra |= 1 << b.min(31);
                        }
                        self.records.save();
                        let m = t
                            .ending(id, costume, self.records.alternate)
                            .and_then(|p| t.params(p))
                            .and_then(|p| movie::Movie::with(&self.assets.root, &p).map_err(|e| log::warn!("ending movie: {e:#}")).ok());
                        match m {
                            Some(mut m) => {
                                m.wait = menu::ENDING_BLACK;
                                Screen::Movie(Box::new(m), menu::AfterMovie::Credits)
                            }
                            None => Screen::StaffRoll(Box::new(theater::StaffRoll::new(t))),
                        }
                    }
                    None => Screen::title(),
                });
            }
            Mode::Arcade if winner == Some(h) => {
                let next = ladder_fight(&self.roster, h, setup.level + 1);
                self.start_fight(next, fight.ladder);
            }
            Mode::Arcade => {
                self.continue_player = Some(ids[h]);
                // the loser shot keeps running under CONTINUE?
                self.screen = Some(Screen::Continue { setup, ladder: fight.ladder.clone(), countdown: menu::CONTINUE_FRAMES });
                self.fight = Some(fight);
            }
            // the title's demo goes back to the title
            Mode::Watch => self.screen = Some(Screen::title()),
            // the extra levels: back to its list
            Mode::ExtraLevels => {
                self.records.played(ids[0]);
                self.records.save();
                self.screen = Some(Screen::extra_levels(&self.roster, setup.stage, setup.difficulty));
            }
            // Ball: always back to its select, the ball as chosen (0x800B4860)
            Mode::Ball => {
                for k in (0..2).filter(|&k| fight.bout.cpu[k].is_none()) {
                    self.records.played(ids[k]);
                }
                self.records.save();
                let kind = setup.ball.map_or(0, |b| b.0);
                self.screen = Some(if setup.partners.is_some() {
                    Screen::Tag(Box::new(tagrun::TagSelect::ball_again(&self.roster, &setup)))
                } else {
                    Screen::Grid(Box::new(grid::GridSelect::ball(&self.roster, setup.difficulty, kind)))
                });
            }
            // straight into select for the same mode
            // VS MODE: the tally grows and both pick again on the grid
            Mode::Versus => {
                match winner {
                    Some(w) => self.vs_record.wins[w] += 1,
                    None => self.vs_record.draws += 1,
                }
                // the winner's play (0x800B11B0), the win and the loss, or the draw
                if let Some(w) = winner {
                    self.records.played(ids[w]);
                }
                self.records.two_player(ids, winner);
                self.records.save();
                self.screen = Some(Screen::Grid(Box::new(grid::GridSelect::new(self.roster.grid.clone(), setup.difficulty, self.vs_record))));
            }
            mode => self.screen = Some(Screen::Select(Box::new(menu::Select::new(mode, setup.difficulty, &self.roster, self.seed)))),
        }
    }

    /// A NEW CHALLENGER's text over: the select, where the challenger picks and the run's player keeps its fighter
    /// (Tekken 3: sub-state 0, 0x800AE484 kept; Tekken Tag: 0x35B254's sub-state 0).
    fn challenge(&mut self) {
        let Some(fight) = self.fight.take() else { return };
        self.scene = None;
        let side = fight.challenger.map_or(1, |c| c.2);
        if let (Some(run), Some(d)) = (self.ttt_run.take(), self.roster.ttt.clone()) {
            self.screen = Some(Screen::Ttt(Box::new(ttt::Front { page: run.challenger(&d, side, &mut self.seed), frame: 0 })));
            return;
        }
        let Some(setup) = fight.setup else { return };
        self.screen = Some(Screen::Select(Box::new(menu::Select::challenger(&self.roster, &setup, fight.ladder, side, self.seed))));
    }

    /// The boss-change scene: started when the bout stops for it, one frame per step, then the swap.
    fn step_cutscene(&mut self) {
        if self.fight.as_ref().is_some_and(|f| f.cutscene.is_none()) {
            if let Err(e) = self.start_cutscene() {
                log::error!("the boss-change scene: {e:#}");
                self.finish_cutscene();
            }
            return;
        }
        let Some(cs) = self.fight.as_mut().and_then(|f| f.cutscene.as_mut()) else { return };
        cs.scene.step();
        for e in &cs.scene.events {
            match *e {
                kumite_game::scene::SceneEvent::Music(id) => {
                    if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                        audio.music(sound.music(id));
                    }
                }
            }
        }
        if cs.scene.done || cs.skip {
            self.finish_cutscene();
        }
    }

    /// Init (0x800B3CA0): the human's slot shows the second-to-last stage's boss's body, the other stays the last
    /// stage's boss.
    fn start_cutscene(&mut self) -> Result<()> {
        let data = self.boss_change.clone().context("no scenes.json")?;
        let f = self.fight.as_ref().context("no fight")?;
        let human = (0..2).find(|&i| f.bout.cpu[i].is_none()).unwrap_or(0);
        // in the second-to-last stage's boss's costume: 1 when the player's isn't 0 (PS1, t3sim47: Heihachi's suit)
        let costume = f.setup.as_ref().and_then(|s| s.players.get(human)).map_or(0, |p| usize::from(p.1 != 0));
        let body = data.body_model(f.characters[human], costume).context("no body model")?;
        let mut models = [0; 2];
        models[human] = body;
        models[1 - human] = f.bout.game.bodies[1 - human].model_record;
        let game = Game::load(&self.assets, models)?;
        let r = self.renderer.as_ref().context("no renderer")?;
        let gpu = skinned_models(r, &game);
        if let Some(v) = self.vfx.as_mut() {
            v.clear();
        }
        let scene = kumite_game::scene::BossChangeScene::new(game, data, human);
        log::info!("boss-change scene at step {}: models {models:?}", self.logic_steps);
        if let Some(f) = self.fight.as_mut() {
            f.cutscene = Some(Cutscene { scene, models: gpu, skip: false });
        }
        Ok(())
    }

    /// After the scene (0x800B2870, 0x800B08F8): the opponent becomes the one scenes.json names, in the same costume,
    /// stage and AI level; both fighters load again without a VS screen and the match goes on from the next round.
    fn finish_cutscene(&mut self) {
        let Some(fight) = self.fight.take() else { return };
        let (Some(setup), Some(data)) = (fight.setup.clone(), self.boss_change.clone()) else { return };
        let Some(idx) = self.roster.characters.iter().position(|c| c.id == data.becomes) else {
            log::error!("the scene's character {} is not in the roster", data.becomes);
            return;
        };
        let (round, wins) = (fight.bout.round, fight.bout.wins);
        let mut ladder = fight.ladder.clone();
        if let Some(l) = ladder.get_mut(setup.level) {
            *l = data.becomes; // a continue retries the one it became
        }
        let mut next = setup.clone();
        next.players[1] = (idx, setup.players[1].1);
        self.load_fight(next, ladder);
        if let Some(f) = self.fight.as_mut() {
            f.bout.resume_match(round, wins);
        }
    }

    /// A menu key from the player (keyboard, gamepad, `--keys`): ignored while a demo plays, recorded otherwise.
    fn input_key(&mut self, player: usize, key: Key) -> bool {
        if self.demo_play.is_some() {
            return true;
        }
        // (a browser page cannot close itself: Back where the game would quit does nothing there)
        self.apply_event(demo::Event::Key(player, key)) || cfg!(target_arch = "wasm32")
    }

    /// Apply a menu key or a debug cheat, and record it in the demo.
    fn apply_event(&mut self, e: demo::Event) -> bool {
        if let Some(d) = self.demo_rec.as_mut() {
            d.push_event(self.logic_steps, &e);
        }
        match e {
            demo::Event::Key(player, key) => self.menu_key(player, key),
            demo::Event::Cheat(c) => {
                self.spoil_replay("a cheat changed the match");
                self.cheat(c);
                true
            }
        }
    }

    fn cheat(&mut self, c: demo::Cheat) {
        use demo::Cheat;
        match c {
            Cheat::Ko(p) => match self.fight.as_mut() {
                Some(f) => {
                    f.bout.game.fight.fighters[p].health = 0;
                    self.debug.say(format!("K.O. P{}", p + 1));
                }
                None => self.debug.say("no fight"),
            },
            Cheat::WinMatch => match self.fight.as_mut() {
                Some(f) => {
                    let b = &mut f.bout;
                    b.wins[0] = b.wins[0].max(b.rounds_to_win.saturating_sub(1));
                    b.game.fight.fighters[1].health = 0;
                    self.debug.say("P1 wins the match");
                }
                None => self.debug.say("no fight"),
            },
            Cheat::ArcadeStage(n) => self.arcade_from(n, None, None),
            Cheat::Health(m) => {
                (self.debug.god_mode, self.debug.infinite_health) = (m == 1, m == 2);
                self.debug.say(["god mode off (F9)", "god mode: P1 (F9)", "god mode: both fighters (F9)"][m.min(2) as usize]);
            }
        }
    }

    /// Arcade from ladder stage `level` (0..9): the running arcade's ladder and player, or a new ladder for
    /// `player` (roster index, costume) / the current P1.
    fn arcade_from(&mut self, level: usize, player: Option<(usize, usize)>, difficulty: Option<usize>) {
        let current = self.fight.as_ref().and_then(|f| f.setup.clone().map(|s| (s, f.ladder.clone())));
        let (player, difficulty, ladder) = match current {
            Some((s, l)) if s.mode == Mode::Arcade && !l.is_empty() && player.is_none() => (s.players[0], difficulty.unwrap_or(s.difficulty), l),
            current => {
                let player = player.or(current.as_ref().map(|c| c.0.players[0])).unwrap_or_else(|| {
                    let m = self.models[0];
                    let idx = self.roster.characters.iter().position(|c| c.costumes.contains(&m)).unwrap_or(0);
                    (idx, self.roster.characters[idx].costumes.iter().position(|&x| x == m).unwrap_or(0))
                });
                let id = self.roster.characters[player.0].id;
                let difficulty = difficulty.or(current.map(|c| c.0.difficulty)).unwrap_or(1);
                (player, difficulty, menu::arcade_ladder(&self.roster, id, &mut self.seed))
            }
        };
        let level = level.min(ladder.len().saturating_sub(1));
        let setup = menu::arcade_setup(&self.roster, player, difficulty, &ladder, level);
        let opponent = self.roster.characters.get(setup.players[1].0).map_or("?", |c| c.name.as_str());
        self.debug.say(format!("arcade stage {} against {opponent}", level + 1));
        self.fight = None;
        self.scene = None;
        self.arcade_cpu = [false, true];
        self.start_fight(setup, ladder);
    }

    /// One fight step back (the rewind buffer).
    fn rewind(&mut self) -> bool {
        let Some(f) = self.fight.as_mut() else { return false };
        if self.history.len() < 2 {
            return false;
        }
        self.history.pop_back();
        f.bout = self.history.back().cloned().unwrap_or_else(|| f.bout.clone());
        self.debug.history_len = self.history.len();
        if let Some(v) = self.vfx.as_mut() {
            v.clear();
        }
        self.stop_demo_recording("the fight was rewound");
        true
    }

    /// A rewind or a state load cannot be replayed: the demo recording ends.
    fn stop_demo_recording(&mut self, why: &str) {
        if self.demo_rec.take().is_some() {
            self.debug.say(format!("demo recording stopped: {why}"));
        }
    }

    /// What a menu screen asked for.
    /// New graphics settings (OPTION > GRAPHICS): the window (full screen, size) and the renderer change at once,
    /// and the save keeps them.
    fn set_graphics(&mut self, g: graphics::Graphics) {
        let g = self.display.fit(g);
        self.apply_graphics(&g);
        self.records.graphics = g.clone();
        self.records.save();
        self.graphics = g;
    }

    /// A Force run for a player.
    fn new_force_run(&mut self, player: (usize, usize), difficulty: usize) {
        let Some(data) = self.force_data.clone() else { return };
        let c = &self.roster.characters[player.0];
        let model = c.costumes[player.1.min(c.costumes.len() - 1)];
        // (Tekken Tag's selections: body x 8 + costume, as the slice's boss routes are)
        let stride = if self.roster.ttt.is_some() { 8 } else { 4 };
        let selection = c.id * stride + self.roster.costume_of.get(&model).copied().unwrap_or(0);
        let drb = false;
        let (keys, hiscore) = self.force_best();
        self.force = Some(forcerun::ForceRun::new(data, player, selection, c.id, difficulty, keys, hiscore, drb));
    }

    /// Tekken Force's keys and hi-score: Tekken 3's records', or under Tekken Tag its save's (apart).
    fn force_best(&self) -> (u32, u32) {
        match self.roster.ttt {
            Some(_) => {
                let p = ttt::progress();
                (p.force_keys, p.force_hiscore)
            }
            None => (self.records.force_keys, self.records.force_hiscore),
        }
    }

    /// A Force run's keys and score kept (the best of them), saved; and (Tekken 3) its character played. The
    /// hi-score now.
    fn keep_force(&mut self, keys: u32, score: u32, played: Option<usize>) -> u32 {
        let (k, h) = self.force_best();
        let (keys, hiscore) = (k.max(keys), h.max(score));
        if self.roster.ttt.is_some() {
            ttt::set_progress(ttt::Progress { force_keys: keys, force_hiscore: hiscore, ..ttt::progress() });
            self.records.ttt = ttt::progress();
        } else {
            (self.records.force_keys, self.records.force_hiscore) = (keys, hiscore);
            if let Some(c) = played {
                self.records.played(c);
            }
        }
        self.records.save();
        hiscore
    }

    /// `--mode`: start a mode straight away, past its menus (debugging; see `launch.rs`).
    fn launch(&mut self, spec: launch::LaunchSpec) {
        use launch::LaunchMode as L;
        let roster = &self.roster;
        let [p1, p2, p3, p4] = spec.players;
        let id = |p: (usize, usize)| roster.characters.get(p.0).map_or(0, |c| c.id);
        log::info!("--mode {:?}: {:?}", spec.mode, spec.players.iter().map(|&p| (roster.characters[p.0].name.as_str(), p.1 + 1)).collect::<Vec<_>>());
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        (self.fight, self.tag, self.force, self.run, self.scene, self.embu, self.screen) = (None, None, None, None, None, None, None);
        self.bowl = None;
        // the AI's seats (`random`: a style from the game's seed, as the menus draw)
        for k in 0..4 {
            self.ai_seats[k] = spec.ai[k].then(|| {
                let style = spec.ai_style[k].unwrap_or_else(|| {
                    self.seed = self.seed.wrapping_mul(0x41C6_4E6D).wrapping_add(12345);
                    let all = kumite_sim::ai::Style::ALL;
                    all[((self.seed >> 16) & 0x7FFF) as usize % all.len()]
                });
                replay::AiSeat { style, difficulty: spec.ai_difficulty, level: spec.ai_level }
            });
        }
        // VS `--p2-cpu`: 2P the game's CPU, an AI seat like the others (so its replay has it)
        if matches!(spec.mode, L::Versus | L::TttVersus) && spec.p2_cpu && self.ai_seats[1].is_none() {
            self.ai_seats[1] = Some(replay::AiSeat { style: kumite_sim::ai::Style::Classic, difficulty: spec.difficulty, level: 5 });
        }
        log::info!("--ai: {:?}", self.ai_seats);
        let fight = |mode: Mode, stage: usize, ball| FightSetup {
            mode,
            players: [p1, p2],
            stage: spec.stage.unwrap_or(stage),
            difficulty: spec.difficulty,
            level: 5,
            handicap: [100; 2],
            ball,
            partners: None,
        };
        match spec.mode {
            L::Arcade => {
                let mut ladder = menu::arcade_ladder(roster, id(p1), &mut self.seed);
                let level = spec.level.min(ladder.len().saturating_sub(1));
                if let (true, Some(l)) = (spec.given[1], ladder.get_mut(level)) {
                    *l = id(p2);
                }
                let mut setup = menu::arcade_setup(roster, p1, spec.difficulty, &ladder, level);
                if spec.given[1] {
                    setup.players[1] = p2;
                }
                if let Some(s) = spec.stage {
                    setup.stage = s;
                }
                self.arcade_cpu = [false, true];
                self.load_fight(setup, ladder);
            }
            L::Versus | L::Practice | L::Ball => {
                let mode = match spec.mode {
                    L::Versus => Mode::Versus,
                    L::Practice => Mode::Practice,
                    _ => Mode::Ball,
                };
                let ball = (mode == Mode::Ball).then_some((0, 0));
                self.ball_cpu = [spec.ai[0], spec.p2_cpu || spec.ai[1]];
                // Ball 2 ON 2: --fighters A,B,C,D (C beside A, D beside B)
                if mode == Mode::Ball && spec.given[2] && spec.given[3] {
                    let mut setup = fight(mode, roster.ball_stage, ball);
                    let seats = [(!self.ball_cpu[0]).then_some(0), (!self.ball_cpu[1]).then_some(1), None, None];
                    setup.partners = Some(menu::Doubles { partners: [p3, p4], seats });
                    self.load_fight(setup, Vec::new());
                    return;
                }
                // Ball is played on its own stage (0x8004F71C), as the select screen does
                let stage = if mode == Mode::Ball { roster.ball_stage } else { roster.home_stage(id(p2), p2.1) };
                self.load_fight(fight(mode, stage, ball), Vec::new());
            }
            L::ExtraLevels => {
                let Some(stage) = spec.stage.or(roster.extra_levels.first().map(|l| l.0)) else {
                    log::error!("--mode levels: no levels installed (stages.json)");
                    return;
                };
                self.load_fight(fight(Mode::ExtraLevels, stage, None), Vec::new());
            }
            L::TimeAttack | L::Survival => {
                let mut run = if spec.mode == L::TimeAttack { modes::Run::time_attack(roster, p1, &mut self.seed) } else { modes::Run::survival(p1) };
                match &mut run.kind {
                    modes::Kind::TimeAttack(t) => {
                        t.stage = spec.level.min(t.ladder.len().saturating_sub(1));
                        if spec.given[1] {
                            t.ladder[t.stage] = id(p2);
                        }
                    }
                    // (the wins so far: over the first pool, as if each was beaten in turn; the count is their sum)
                    modes::Kind::Survival(s) => {
                        s.wins = spec.level as u32;
                        let pool = self.roster.modes.pools.first().map(|p| p.1.clone()).unwrap_or_default();
                        for k in 0..spec.level {
                            if let Some(b) = pool.get(k % pool.len().max(1)).and_then(|&c| s.beaten.get_mut(c)) {
                                *b += 1;
                            }
                        }
                    }
                    modes::Kind::Team(_) => {}
                }
                let mut setup = run.setup(&self.roster, &self.roster.modes, &mut self.seed, self.frames as u32);
                if spec.given[1] && spec.mode == L::Survival {
                    setup.players[1] = p2;
                    setup.stage = self.roster.home_stage(id(p2), p2.1);
                }
                if let Some(s) = spec.stage {
                    setup.stage = s;
                }
                setup.difficulty = spec.difficulty;
                self.run = Some(run);
                self.load_fight(setup, Vec::new());
            }
            L::Force => {
                self.new_force_run(p1, spec.difficulty);
                let Some(run) = self.force.as_mut() else {
                    log::error!("--mode force: no force.json");
                    return;
                };
                let (extras, last) = (run.data.extra_stages.len(), run.data.final_index());
                (run.index, run.extra) = match spec.force_stage {
                    Some(s) if s < last => (s, None),
                    Some(s) if s - last < extras => (last.saturating_sub(1), Some(s - last)),
                    Some(s) => {
                        log::warn!("--force-stage {}: only {} extra stages; the final stage", s + 1, extras);
                        (last, None)
                    }
                    None => (last, None),
                };
                run.keys = spec.force_keys.min(last.saturating_sub(1) as u32);
                if spec.force_coop {
                    let n = self.roster.characters[p1.0].costumes.len().max(1);
                    run.partner = Some(if spec.given[1] { p2 } else { (p1.0, (p1.1 + 1) % n) });
                    // (--fighters' third and fourth: 3P and 4P)
                    for j in 0..2 {
                        run.more_players[j] = spec.given[2 + j].then_some((spec.players[2 + j].0, spec.players[2 + j].1, 0));
                    }
                }
                let setup = FightSetup {
                    mode: Mode::Force,
                    players: [p1, p1],
                    stage: run.stage_id(),
                    difficulty: spec.difficulty,
                    level: run.data.ai_level(run.index),
                    handicap: [100; 2],
                    ball: None,
                    partners: None,
                };
                self.load_fight(setup, Vec::new());
                if spec.force_boss || spec.force_keys != 0 {
                    self.spoil_replay("--boss / --force-keys changed the stage");
                }
                if let Some(st) = self.force.as_mut().and_then(|r| r.stage.as_mut()) {
                    st.keys = spec.force_keys;
                    if spec.force_boss {
                        if let Some(f) = self.fight.as_mut() {
                            st.skip_to_boss(&mut f.bout.game);
                        }
                    }
                }
            }
            L::TagFree | L::TagTeams | L::TagArcade => {
                let mode = match spec.mode {
                    L::TagFree => tagrun::TagMode::Free,
                    L::TagTeams => tagrun::TagMode::Teams,
                    _ => tagrun::TagMode::Arcade,
                };
                let mut slots = tagrun::TagSelect::new(roster, spec.difficulty, self.seed, mode).slots;
                for (k, p) in [p1, p2, p3, p4].into_iter().enumerate() {
                    if spec.given[k] {
                        (slots[k].character, slots[k].costume) = p;
                    }
                    slots[k].player = match k {
                        _ if spec.ai[k] => None,
                        0 => Some(0),
                        1 if !spec.p2_cpu => Some(1),
                        _ => None,
                    };
                }
                let mut setup = tagrun::TagSetup { slots, difficulty: spec.difficulty, mode, arcade: None };
                if mode == tagrun::TagMode::Arcade {
                    let pick = |k: usize| (slots[k].character, slots[k].costume);
                    let mut a = tagrun::TagArcade::new(roster, [pick(0), pick(1)], &mut self.seed);
                    a.level = spec.level.min(a.ladder.len().saturating_sub(1));
                    setup.arcade = Some(a);
                }
                self.tag_stage = spec.stage;
                self.start_tag(setup);
                self.tag_stage = None;
            }
            L::TttVersus | L::TttArcade => {
                // Tekken Tag's VS as its select starts it: --fighters' four a tag battle (A & C vs B & D), else 1 ON 1;
                // its ARCADE: --player and --opponent the pair, from fight --level
                let Some(d) = roster.ttt.clone() else {
                    log::error!("--mode ttt-vs / ttt-arcade: not Tekken Tag's game data");
                    return;
                };
                let tag = spec.given[2] && spec.given[3];
                let (mode, teams) = match spec.mode {
                    L::TttArcade => (ttt::ARCADE, [vec![p1, p2], vec![]]),
                    _ if tag => (ttt::VS, [vec![p1, p3], vec![p2, p4]]),
                    _ => (ttt::ONE_VS, [vec![p1], vec![p2]]),
                };
                let mut run = ttt::Run::new(&d, roster, &ttt::progress(), mode, teams, &mut self.seed);
                run.stage = spec.stage.unwrap_or(run.stage);
                // (--level: the arcade from that fight, 8 Unknown's)
                run.fight = spec.level.min(run.ladder.len().saturating_sub(1));
                self.outcome(Outcome::TttFight(Box::new(run)));
            }
        }
    }

    fn outcome(&mut self, o: Outcome) {
        match o {
            Outcome::None | Outcome::Quit | Outcome::Exit | Outcome::TagBrawl | Outcome::TttOnline => {}
            // online: both picked on the VS select; player 1 decides the match and sends it
            // online: the host's select decides (its match goes to every computer); the others wait for it
            Outcome::Fight(setup, _) if self.room.is_some() => {
                let mut out = Vec::new();
                if let Some(room) = self.room.as_mut().filter(|r| r.host() && self.fight.is_none() && self.net.is_none()) {
                    room.start(room::MatchSetup::Fight(setup), &self.roster, &mut out);
                }
                self.room_events(out);
            }
            Outcome::StartTag(setup) if self.room.is_some() => {
                let mut out = Vec::new();
                if let Some(room) = self.room.as_mut().filter(|r| r.host() && self.tag.is_none() && self.net.is_none()) {
                    room.start(room::MatchSetup::Tag(setup), &self.roster, &mut out);
                }
                self.room_events(out);
            }
            Outcome::TttFight(run) if self.room.is_some() => {
                let mut out = Vec::new();
                if let Some(room) = self.room.as_mut().filter(|r| r.host() && self.fight.is_none() && self.net.is_none()) {
                    room.start(room::MatchSetup::Ttt(run), &self.roster, &mut out);
                }
                self.room_events(out);
            }
            Outcome::Fight(setup, ladder) => self.start_fight(setup, ladder),
            Outcome::TttFight(run) if run.mode == ttt::BOWL => {
                if let Err(e) = self.start_bowl(&run.teams) {
                    self.load_failed("Tekken Bowl", &e);
                }
            }
            Outcome::TttFight(run) => {
                // (Tekken Tag's front end runs only with its data)
                let Some(d) = self.roster.ttt.clone() else { return };
                let setup = run.setup(&d);
                self.ttt_run = Some(*run);
                self.start_fight(setup, Vec::new());
            }
            Outcome::TttEnding(e, costume, cursor) => self.start_ttt_ending(e, costume, false, ttt::Page::Theater { cursor }),
            Outcome::TttMovie(file, back) => self.start_ttt_movie(file, menu::AfterMovie::Ttt(back)),
            Outcome::TttRoll(back) => self.start_ttt_roll(*back),
            Outcome::TttEmbu(cast, cursor) => self.start_ttt_embu(cast, ttt::Page::Theater { cursor }),
            Outcome::TttSaved => {
                self.records.ttt = ttt::progress();
                self.records.save();
            }
            Outcome::StartTag(setup) if setup.mode == tagrun::TagMode::Force => self.start_force_setup(&setup),
            Outcome::StartTag(setup) => self.start_tag(setup),
            Outcome::StartOnline(setup) => self.start_online(*setup),
            Outcome::CancelOnline => {
                self.net_linger = None;
                if let Some(mut r) = self.room.take() {
                    r.leave();
                }
            }
            Outcome::StartForce(player, difficulty, partner) => {
                self.new_force_run(player, difficulty);
                // (co-op: 2P's pick)
                if let Some(run) = self.force.as_mut() {
                    run.partner = partner;
                }
                self.start_force_stage();
            }
            Outcome::Run(run) => {
                let mut run = *run;
                let setup = run.setup(&self.roster, &self.roster.modes, &mut self.seed, self.frames as u32);
                self.run = Some(run);
                self.start_fight(setup, Vec::new());
            }
            Outcome::Load(setup, ladder) => self.load_fight(setup, ladder),
            Outcome::Demo => {
                self.attract.step = ((self.attract.step as usize + 1) % self.attract_steps.len().max(1)) as u8;
                self.start_demo();
            }
            Outcome::Attract => self.request_title(),
            Outcome::OpenTheater => {
                if let Some(t) = self.roster.theater.clone() {
                    self.screen =
                        Some(Screen::Theater(Box::new(theater::Theater::new(t.clone(), theater::TheaterData::locks(self.records.endings, self.records.endings_extra), self.records.alternate))));
                }
            }
            Outcome::Theater(e) => self.theater_event(e),
            Outcome::OpenReplays => self.replays = Some(replay_view::Browser::new(self.assets.fingerprint(), None)),
            Outcome::OpenGraphics(difficulty) => {
                self.refit();
                log::info!("display: {:?}", self.display);
                self.screen = Some(Screen::Graphics(Box::new(menu::GraphicsMenu::new(self.graphics.clone(), self.display.clone(), difficulty))));
            }
            Outcome::Graphics(g) => self.set_graphics(g),
            Outcome::OpenKeyConfig(difficulty) => {
                self.screen = Some(Screen::KeyConfig(Box::new(keyconfig::KeyConfig::new(self.records.controls.clone(), difficulty))));
            }
            Outcome::OpenKeyboard(difficulty) => {
                self.screen = Some(Screen::Keyboard(Box::new(keyconfig::KeyboardConfig::new(self.records.controls.clone(), difficulty))));
            }
            Outcome::Difficulty(d) => {
                menu::set_difficulty(d);
                self.records.difficulty = d;
                self.records.save();
            }
            Outcome::Rules(r) => {
                self.records.rules = Some(r);
                self.records.save();
            }
            Outcome::Controls(c) => {
                // VIBRATION switched on: the test shake (record 10, 0x800DED60: pattern 0x0D)
                for p in 0..2 {
                    if c.pads[p].vibration && !self.records.controls.pads[p].vibration {
                        self.rumble.request_test(p);
                    }
                }
                self.records.controls = c;
                self.records.save();
            }
            Outcome::TitleStart => self.attract.step = ((self.attract.step as usize + 1) % self.attract_steps.len().max(1)) as u8,
            Outcome::AttractNext(menu::AttractNext::Embu) => {
                if let Err(e) = self.start_embu() {
                    log::warn!("the embu: {e:#}");
                    self.screen = Some(Screen::Title { frame: menu::WHITE_HOLD, difficulty: menu::difficulty() });
                }
            }
            // the opening or the prologue, then the title
            Outcome::AttractNext(menu::AttractNext::Movie(index)) => {
                self.screen = Some(match movie::Movie::load(&self.assets.root, index) {
                    Ok(m) => Screen::Movie(Box::new(m), menu::AfterMovie::Title),
                    Err(e) => {
                        log::warn!("attract movie {index}: {e:#}");
                        Screen::Title { frame: menu::WHITE_HOLD, difficulty: menu::difficulty() }
                    }
                });
            }
        }
    }

    /// The attract loop's next step (`request_scene(3)`, 0x8004F8F8): the PRESENTS screen and the opening movie (step
    /// 0), the embu (1) or the prologue movie (2), then the title; or the title fading in from white (3). The
    /// embu's cast variant moves on each time it plays, up to what the unlocks allow.
    fn request_title(&mut self) {
        self.fight = None;
        self.embu = None;
        self.scene = None;
        let step = self.attract.step;
        // (attract.json `cycle`: the step's movie, video/NN.avi, else the embu)
        let s = self.attract_steps.get(step as usize).cloned().unwrap_or_default();
        if s["embu"] == true {
            let unlocked: Vec<usize> = self.roster.characters.iter().map(|c| c.id).collect();
            let max = self.embu_data.as_ref().map_or(0, |d| d.max_variant(&unlocked));
            self.attract.variant = if self.attract.variant + 1 > max { 0 } else { self.attract.variant + 1 };
        }
        let movie = s["movie"].as_str().and_then(|f| std::path::Path::new(f).file_stem()?.to_str()?.parse().ok());
        self.screen = Some(if s["presents"] == true { Screen::Presents { frame: 0, next: movie.map_or(menu::AttractNext::Embu, menu::AttractNext::Movie) } } else { Screen::title() });
    }

    /// What the Theater asked for: a movie (the Theater comes back after it), the music player's track, the exit.
    fn theater_event(&mut self, e: theater::Event) {
        let Some(Screen::Theater(t)) = self.screen.as_ref() else { return };
        match e {
            theater::Event::None => {}
            theater::Event::Movie(p) => {
                let m = t.data.params(p).map(|p| movie::Movie::with(&self.assets.root, &p));
                match m {
                    Some(Ok(m)) => {
                        let back = menu::AfterMovie::Theater(t.clone());
                        self.theater_music = None;
                        self.screen = Some(Screen::Movie(Box::new(m), back));
                    }
                    Some(Err(e)) => log::warn!("theater movie {p}: {e:#}"),
                    None => {}
                }
            }
            theater::Event::Music(track) => self.theater_music = track,
            theater::Event::Exit => {
                self.theater_music = None;
                self.screen = Some(Screen::menu(menu::difficulty()));
            }
        }
    }

    /// The records screen (mode 16 → 17): its page over the next stage of the rotor, the camera circling it; a
    /// new record's name entry with BGM 2.
    fn start_records(&mut self) {
        self.fight = None;
        self.embu = None;
        let screen = records::RecordsScreen::new(&self.roster.screens["records"], &mut self.records);
        self.records_music = (!self.records.new.is_empty()).then(|| self.roster.screens["records"]["timing"]["record_bgm"].as_u64()).flatten().map(|b| b as usize);
        self.scene = self.renderer.take().map(|r| {
            let mut stage = self.stage_scene(&r, screen.stage);
            stage.models.clear();
            self.renderer = Some(r);
            stage
        });
        self.screen = Some(Screen::Records(Box::new(screen)));
    }

    /// The embu (record 0 mode 6): its stage and the variant's cast; the title follows it.
    fn start_embu(&mut self) -> Result<()> {
        let data = self.embu_data.clone().context("no attract.json embu")?;
        let r = self.renderer.take().context("no renderer")?;
        let result = (|| -> Result<()> {
            let scene = kumite_game::embu::EmbuScene::new(&self.assets, data.clone(), self.attract.variant)?;
            let mut stage = self.stage_scene(&r, data.stage);
            stage.models.clear();
            // each slot gets its own GPU copy of every cast mesh (both slots may show one model)
            let mut models: [HashMap<usize, SkinnedModel>; 2] = Default::default();
            for slot in &mut models {
                for (&m, ch) in &scene.characters {
                    slot.insert(m, skinned_character(&r, ch, kumite_game::embu::record(m), false));
                }
            }
            if let Some(v) = self.vfx.as_mut() {
                v.clear();
            } else {
                self.vfx = Some(kumite_game::vfx::Vfx::new(&self.assets));
            }
            log::info!("embu variant {}: {} characters", self.attract.variant, scene.characters.len());
            self.scene = Some(stage);
            self.embu = Some(EmbuRun { scene, models });
            self.screen = None;
            self.fight = None;
            Ok(())
        })();
        self.renderer = Some(r);
        result
    }

    /// One embu frame; at its end the title (picture under fading white).
    fn step_embu(&mut self) {
        let Some(run) = self.embu.as_mut() else { return };
        run.scene.step();
        let eye = run.scene.camera().0;
        let events = run.scene.events.clone();
        let models = run.scene.models;
        for e in events {
            match e {
                kumite_game::embu::EmbuEvent::Music(id) => {
                    if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                        audio.music(sound.music(id));
                    }
                }
                kumite_game::embu::EmbuEvent::GroundImpact(p) => {
                    if let Some(v) = self.vfx.as_mut() {
                        v.ground_at(p);
                    }
                }
                kumite_game::embu::EmbuEvent::Effect { op, pos, model } => {
                    let record = kumite_game::embu::record;
                    let other = models.iter().copied().find(|&m| m != model).unwrap_or(model);
                    if let Some(v) = self.vfx.as_mut() {
                        v.effect_at(op, pos, record(model), record(other), eye);
                    }
                }
            }
        }
        if let Some(v) = self.vfx.as_mut() {
            v.tick();
        }
        if run.scene.done {
            self.embu = None;
            self.scene = None;
            self.screen = Some(Screen::Title { frame: menu::WHITE_HOLD, difficulty: menu::difficulty() });
        }
    }

    /// Tekken Tag's movie `file` (video/NN.avi), then `after`; where it does not load, the front end stays.
    fn start_ttt_movie(&mut self, file: usize, after: menu::AfterMovie) {
        match movie::Movie::load(&self.assets.root, file) {
            Ok(m) => {
                self.theater_music = None;
                self.screen = Some(Screen::Movie(Box::new(m), after));
            }
            Err(e) => log::warn!("movie {file}: {e:#}"),
        }
    }

    /// Tekken Tag's staff roll alone (BGM 6), then the page `back`.
    fn start_ttt_roll(&mut self, back: ttt::Page) {
        let Some(data) = self.roster.ttt.as_ref().and_then(|d| d.endings.clone()) else { return };
        if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
            audio.music(sound.music(data.raw["staff_roll"]["bgm"].as_u64().unwrap_or(6) as usize));
        }
        (self.screen, self.fight) = (None, None);
        self.ttt_ending = Some(EndingRun { scene: None, models: Vec::new(), roll: Some(0), skip: false, back, marks: Vec::new(), props: Vec::new() });
    }

    /// Tekken Tag's ending `e`, the player's costume `costume` (0x3AA8A8): its arena and cast on its camera path; an
    /// arcade clear `roll`s the staff first (BGM 6), Theater plays BGM 7; then the page `back`. Unknown's is a movie
    /// (then the staff roll, from an arcade clear).
    fn start_ttt_ending(&mut self, e: usize, costume: usize, roll: bool, back: ttt::Page) {
        let Some(data) = self.roster.ttt.as_ref().and_then(|d| d.endings.clone()) else {
            self.screen = Some(Screen::Ttt(Box::new(ttt::Front { page: back, frame: 0 })));
            return;
        };
        let movie = data.raw["playback"]["unknown"].as_u64() == Some(e as u64);
        if let (true, Some(file)) = (movie, data.raw["playback"]["unknown_movie"].as_u64()) {
            let after = if roll { menu::AfterMovie::TttRoll(Box::new(back.clone())) } else { menu::AfterMovie::Ttt(Box::new(back.clone())) };
            self.start_ttt_movie(file as usize, after);
            if matches!(self.screen, Some(Screen::Movie(..))) {
                return;
            }
        }
        let shown = if movie { None } else { self.ttt_scene(kumite_game::ending::EndingScene::new(&self.assets, &data, e, costume)) };
        let props = shown.as_ref().map(|(s, _)| self.scene_props(s)).unwrap_or_default();
        // (Unknown's movie not there: the staff roll alone)
        if shown.is_none() && !roll {
            self.screen = Some(Screen::Ttt(Box::new(ttt::Front { page: back, frame: 0 })));
            return;
        }
        let bgm = if roll { data.raw["staff_roll"]["bgm"].as_u64().unwrap_or(6) } else { data.raw["playback"]["ending_bgm"].as_u64().unwrap_or(7) };
        if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
            audio.music(sound.music(bgm as usize));
        }
        let (scene, models) = shown.map_or((None, Vec::new()), |(s, m)| (Some(s), m));
        (self.screen, self.fight) = (None, None);
        self.ttt_ending = Some(EndingRun { scene, models, roll: roll.then_some(0), skip: false, back, marks: Vec::new(), props });
    }

    /// A Tekken Tag scene (an ending, the EMBU) on its arena, with its cast's GPU models; None (and a log line) where it
    /// does not load.
    fn ttt_scene(&mut self, s: Result<kumite_game::ending::EndingScene>) -> Option<(kumite_game::ending::EndingScene, Vec<SkinnedModel>)> {
        let s = s.map_err(|e| log::warn!("the scene: {e:#}")).ok()?;
        let r = self.renderer.take()?;
        let mut stage = self.stage_scene_without_default_people(&r, s.arena);
        stage.models.clear();
        if let (None, Some(w)) = (s.ending, stage.weather.as_mut()) {
            w.without_lightning();
        }
        // (the people the scene shows instead of the arena's, 0x3D85D8)
        stage.people = s.people.as_ref().map_or_else(Vec::new, |p| self.people(&r, s.arena, Some(p)));
        let models = s.characters.iter().zip(&s.records).map(|(c, &record)| skinned_character(&r, c, record, false)).collect();
        (self.scene, self.renderer) = (Some(stage), Some(r));
        let mut vfx = kumite_game::vfx::Vfx::new(&self.assets);
        vfx.set_stage(s.arena);
        self.vfx = Some(vfx);
        Some((s, models))
    }

    /// The props a scene holds (op 25), their meshes joined to the stage's (each its texture); a missing one (an older
    /// pack) is left out.
    fn scene_props(&mut self, s: &kumite_game::ending::EndingScene) -> Vec<(usize, Vec<(usize, Vec<StaticVertex>)>)> {
        let (Some(r), Some(stage)) = (self.renderer.as_ref(), self.scene.as_mut()) else { return Vec::new() };
        let mut out = Vec::new();
        for (k, file) in s.prop_files() {
            let Ok(st) = kumite_assets::Stage::load(&self.assets.root.join(&file)).map_err(|e| log::warn!("{file}: {e:#}")) else { continue };
            let tex: Vec<_> = st.textures.iter().map(|t| r.texture(t.width, t.height, &t.rgba)).collect();
            let meshes = st.sky.iter().filter_map(|m| {
                let v: Vec<StaticVertex> = m.vertices.iter().map(|v| StaticVertex { pos: v.pos, uv: v.uv, color: v.color, cell: v.cell, normal: v.normal }).collect();
                stage.sky.push(r.sorted_mesh(&v, &m.indices, tex.get(m.texture)?.clone()).blended(m.blend));
                Some((stage.sky.len() - 1, v))
            });
            out.push((k, meshes.collect()));
        }
        // (round 25: the ending's props went onto the scene's sky after stage load — the
        // strips list is rebuilt, so the frame draws them.)
        if let Some(stage) = self.scene.as_mut() {
            stage.rebuild_strips();
        }
        out
    }

    /// Tekken Tag's EMBU with cast `cast` (Theater's EMBU, 0x3A97B0), then the page `back`.
    fn start_ttt_embu(&mut self, cast: usize, back: ttt::Page) {
        let Some(data) = self.roster.ttt.as_ref().and_then(|d| d.endings.clone()) else { return };
        if let Some((s, models)) = self.ttt_scene(kumite_game::ending::EndingScene::embu(&self.assets, &data, cast)) {
            if let Some(a) = self.audio.as_mut() {
                a.music(None);
            }
            (self.screen, self.fight) = (None, None);
            self.ttt_ending = Some(EndingRun { scene: Some(s), models, roll: None, skip: false, back, marks: Vec::new(), props: Vec::new() });
        }
    }

    /// One frame of Tekken Tag's ending: the staff roll alone for its first 77 s (START skips it), then the scene under
    /// it (START ends it), then the roll to its end (START); then its page.
    fn step_ttt_ending(&mut self) {
        let Some(data) = self.roster.ttt.as_ref().and_then(|d| d.endings.clone()) else { return };
        let Some(run) = self.ttt_ending.as_mut() else { return };
        let alone = data.raw["staff_roll"]["frames"].as_u64().unwrap_or(4620) as u32;
        let skip = std::mem::take(&mut run.skip);
        let over = match (run.roll, run.scene.as_mut()) {
            // START: the music jumps to BGM 7 (the same stream further on, 0x3AA8A8)
            (Some(f), Some(_)) if f < alone && skip => {
                run.roll = None;
                if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                    audio.music(sound.music(data.raw["playback"]["ending_bgm"].as_u64().unwrap_or(7) as usize));
                }
                false
            }
            (Some(f), _) if f < alone && !skip => {
                run.roll = Some(f + 1);
                false
            }
            (_, Some(s)) if !s.done && !skip => {
                s.step();
                if let Some(v) = self.vfx.as_mut() {
                    v.tick();
                    for b in &s.bursts {
                        match b.kind {
                            4 => v.effect_at(6, b.pos, b.model, 0, glam::Vec3::ZERO),
                            _ => v.burst_at(b.kind, b.pos, b.dir, b.high, b.spin),
                        }
                    }
                    // op 16's beams at their full width (0x378600 in a scene); on their first frame the start alone
                    for k in 0..2 {
                        match s.beams.iter().find(|b| b.0 == k) {
                            Some(&(_, model, kind, line, eyes)) => {
                                let (p, q) = line.unwrap_or((eyes, eyes));
                                v.laser(8 + k, model, p, q, eyes, 1.0, kind != 1);
                            }
                            None => v.laser_off(8 + k),
                        }
                    }
                }
                // (the EMBU starts its music from its script)
                if let (Some(bgm), Some(audio), Some(sound)) = (s.music.take(), self.audio.as_mut(), self.sound.as_ref()) {
                    audio.music(sound.music(bgm));
                }
                run.roll = run.roll.map(|f| f + 1);
                false
            }
            (Some(f), _) if f < ttt::roll_frames(&data) && !skip => {
                run.roll = Some(f + 1);
                false
            }
            _ => true,
        };
        if over {
            if let Some(run) = self.ttt_ending.take() {
                self.scene = None;
                if let Some(a) = self.audio.as_mut() {
                    a.music(None);
                }
                self.screen = Some(Screen::Ttt(Box::new(ttt::Front { page: run.back, frame: 0 })));
            }
        }
    }

    /// Tekken Bowl (mode 8, 0x3F0C00): the bowling hall, each player's bowler, the ball and the ten pins
    /// (`stages/bowl_*.glb`, moved with the hall's model), the pin deck's machinery, its music.
    fn start_bowl(&mut self, started: &[ttt::Team]) -> Result<()> {
        let teams = started;
        let pick = |&(i, costume): &(usize, usize)| {
            let c = self.roster.characters.get(i)?;
            Some((*c.costumes.get(costume).or(c.costumes.first())?, c.id))
        };
        let players: Vec<(usize, usize)> = teams.iter().filter_map(|t| t.first()).filter_map(pick).collect();
        let partners: Vec<Option<(usize, usize)>> = teams.iter().filter(|t| !t.is_empty()).map(|t| t.get(1).and_then(pick)).collect();
        let r = self.renderer.take().context("no renderer")?;
        let result = (|| -> Result<()> {
            let scene = kumite_game::bowl::BowlScene::new(&self.assets, &players, &partners, self.seed)?;
            let mut stage = self.stage_scene(&r, kumite_game::bowl::ARENA);
            stage.models.clear();
            let models = scene.characters.iter().zip(&players).map(|(ch, p)| skinned_character(&r, ch, p.0, false)).collect();
            let mates = scene.partners.iter().zip(&partners).map(|(m, p)| Some(skinned_character(&r, &m.as_ref()?.0, p.as_ref()?.0, false))).collect();
            // a model's meshes join the hall's (each its texture), with their vertices as made (cell.w -1: an object,
            // not the scenery the throw's z guard cuts), drawn after the hall's strips as the PS2's objects
            let add = |file: &str, stage: &mut Scene| -> Result<Vec<(usize, Vec<StaticVertex>)>> {
                let st = kumite_assets::Stage::load(&self.assets.root.join(file))?;
                let tex: Vec<_> = st.textures.iter().map(|t| r.texture(t.width, t.height, &t.rgba)).collect();
                let meshes = st.sky.iter().filter_map(|m| {
                    let v: Vec<StaticVertex> = m.vertices.iter().map(|v| StaticVertex { pos: v.pos, uv: v.uv, color: v.color, cell: [0.0, 0.0, 0.0, -1.0], normal: v.normal }).collect();
                    stage.sky.push(r.sorted_mesh(&v, &m.indices, tex.get(m.texture)?.clone()).blended(m.blend).late());
                    Some((stage.sky.len() - 1, v))
                });
                Ok(meshes.collect())
            };
            let ball = add(&scene.ball_model, &mut stage)?;
            let pins = (0..10).map(|_| add(&scene.pin_model, &mut stage)).collect::<Result<_>>()?;
            // the pin deck's machinery, where the arena's object table puts it (an older pack has none)
            let _ = add(&scene.deck_model, &mut stage);
            if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                // (the JUKEBOX's track, else the hall's)
                let juke = self.roster.ttt.as_deref().and_then(ttt::jukebox).and_then(|id| sound.music(id));
                audio.music(juke.or(sound.arena_music(kumite_game::bowl::ARENA)));
            }
            log::info!("Tekken Bowl: {} player(s)", players.len());
            // (round 25: the ball, pins and deck went onto the stage's sky after stage
            // load — the strips list is rebuilt, so the frame draws them.)
            stage.rebuild_strips();
            self.scene = Some(stage);
            // (the effects' atlas, for the hall's smoke and SPECIAL EFFECTS' burst)
            self.vfx = Some(kumite_game::vfx::Vfx::new(&self.assets));
            let body = |(model, id): (usize, usize)| self.roster.ttt.as_ref().map_or(id, |d| d.body(model, id));
            let bodies = players.iter().zip(&partners).map(|(&p, m)| [body(p), body(m.unwrap_or(p))]).collect();
            self.bowl = Some(BowlRun {
                scene,
                models,
                partners: mates,
                ball,
                pins,
                start: false,
                select: false,
                records: players.iter().map(|p| p.0).collect(),
                bodies,
                pause: None,
                reset: None,
                page: None,
                started: started.to_vec(),
                top: None,
                over_at: 0,
                steps: 0,
                tape: Default::default(),
                play: None,
            });
            self.screen = None;
            self.fight = None;
            Ok(())
        })();
        self.renderer = Some(r);
        // (recorded as a replay, or a replay's to play)
        self.replay_rec = (result.is_ok() && self.replay_next.is_none()).then(|| ReplayRec { game: replay::Match::Bowl { teams: started.to_vec(), seed: self.seed }, online: false });
        if result.is_ok() {
            self.begin_replay();
        }
        result
    }

    /// One Tekken Bowl frame with the pad of the player bowling, and its sounds.
    fn step_bowl(&mut self) {
        let pads = self.pads();
        self.tapped.clear();
        let Some(run) = self.bowl.as_mut().filter(|r| r.pause.is_none() && r.page.is_none()) else { return };
        let who = run.scene.bowl.current;
        let (start, select) = (std::mem::take(&mut run.start), std::mem::take(&mut run.select));
        let pad = pads[who.min(1)];
        self.bowl_step(Pad { start, buttons: pad.buttons | if select { kumite_sim::bowl::SELECT } else { 0 }, ..pad });
        if let Some(n) = self.hash_every.filter(|&n| n > 0 && self.bowl.is_some()) {
            self.hash_steps += 1;
            if self.hash_steps.is_multiple_of(n) {
                log::info!("HASH {} {:016x}", self.hash_steps, self.match_hash());
            }
        }
        if self.replay_view.is_some() && self.replay_finished() {
            self.replay_ended();
        }
        let Some(run) = self.bowl.as_ref() else { return };
        let Some(audio) = self.audio.as_mut() else { return };
        for e in &run.scene.bowl.events {
            let (code, player) = match *e {
                kumite_sim::bowl::Event::Sound(code) => (code, who),
                kumite_sim::bowl::Event::Voice { player, id } => (id, player),
            };
            let record = run.records.get(player).copied().unwrap_or(0);
            if let Some(s) = self.sound.as_ref().and_then(|d| d.tag_entry(code, record, kumite_game::bowl::ARENA)) {
                audio.sfx(&s.file, s.volume, s.speed);
            }
        }
    }

    /// One Tekken Bowl step with `pad` (a replay's: its input), recorded; the hall's burst, the spectators the ball hit;
    /// the game over, saved as a replay.
    fn bowl_step(&mut self, pad: Pad) {
        let Some(run) = self.bowl.as_mut() else { return };
        let pad = match run.play.as_ref() {
            Some(inputs) => inputs.get(run.steps).map_or_else(Pad::default, |s| s.pads[0]),
            None => pad,
        };
        if run.play.is_none() {
            run.tape.push(kumite_game::bout::StepInput { pads: [pad, Pad::default()], ..Default::default() });
        }
        run.steps += 1;
        // (BOWLING OPTIONS' SPECIAL EFFECTS, as set now: a run-through's and a seek's steps too)
        run.scene.bowl.effects = !ttt::progress().bowl_off[1];
        let over = run.scene.bowl.phase == kumite_sim::bowl::Phase::Over;
        run.scene.step(pad);
        if let (Some(at), Some(w)) = (run.scene.burst.take(), self.scene.as_mut().and_then(|s| s.weather.as_mut())) {
            w.burst(at);
        }
        run.place();
        // the game over with a player placed among TOP 5 BOWLERS: BGM 5, the name entry's (0x3F1754)
        if !over && run.top.as_ref().is_some_and(|(_, placed)| placed.iter().any(Option::is_some)) {
            if let (Some(a), Some(s)) = (self.audio.as_mut(), self.sound.as_ref()) {
                a.music(s.music(5));
            }
        }
        // (a spectator the ball hit leaves the hall)
        if let Some(s) = self.scene.as_mut() {
            for q in run.scene.bowl.knocked.iter().filter_map(|&k| run.scene.bowl.people.get(k)) {
                let near = |p: &&mut Person| (p.walker.home().x * kumite_game::UNITS - q[0]).abs() < 1.0 && (p.walker.home().z * kumite_game::UNITS - q[1]).abs() < 1.0;
                s.people.iter_mut().filter(near).for_each(|p| p.walker.leave());
            }
        }
        if !over && run.scene.bowl.phase == kumite_sim::bowl::Phase::Over && run.play.is_none() {
            self.save_replay();
        }
    }

    /// Tekken Bowl over or left: a finished game's TOP 5 BOWLERS kept (its players placed and named) with the bonuses a
    /// placed game keeps (0x3F1570: 200 or more the JUKEBOX's, 300 the perfect's, with the announcer's 0x1058), then
    /// THANKS FOR PLAYING MISHIMA LANE! and the main menu.
    fn end_bowl(&mut self) {
        let Some(run) = self.bowl.take() else { return };
        self.scene = None;
        if let Some(a) = self.audio.as_mut() {
            a.music(None);
        }
        let sc = &run.scene;
        let mut perfect = false;
        if let Some((mut top, placed)) = run.top {
            let mut progress = ttt::progress();
            let bonus = &sc.records.bonus;
            for ((card, place), &model) in sc.bowl.cards.iter().zip(&placed).zip(&run.records) {
                let Some(r) = place.and_then(|k| top.get_mut(k)) else { continue };
                // (a name left unentered: the bowler's three letters, its costume's: PAN for Panda)
                if r.name.is_empty() {
                    r.name = self.roster.model_name(model).to_uppercase().chars().take(3).collect();
                }
                progress.bowl_bonus[0] |= card.total() >= bonus.jukebox;
                perfect |= card.total() >= bonus.perfect;
            }
            progress.bowl_bonus[1] |= perfect;
            progress.bowlers = Some(top);
            ttt::set_progress(progress);
            self.records.ttt = ttt::progress();
            self.records.save();
        }
        if let (true, Some(audio), Some(s)) = (perfect, self.audio.as_mut(), self.sound.as_ref().and_then(|d| d.tag_entry(0x1058, 0, kumite_game::bowl::ARENA))) {
            audio.sfx(&s.file, s.volume, s.speed);
        }
        let lines = vec![sc.text("thanks", "THANKS FOR PLAYING MISHIMA LANE!")];
        self.screen =
            Some(Screen::Ttt(Box::new(ttt::Front { page: ttt::Page::Message { lines, frame: 0, then: Box::new(ttt::Page::Menu { cursor: 0, scroll: 0, idle: 0 }), music: None }, frame: 0 })));
    }

    /// The attract demo fight (battle type 6, 0x800D2E3C): P1 the next of the demo list (unlocked only), P2 picked
    /// from the frame counter, never the same; P1's stage and music, AI level 4, 125 health; one round.
    fn start_demo(&mut self) {
        let list = demo_list(&self.roster, &self.attract_demo_list);
        let n = list.len();
        if n < 2 {
            return self.request_title();
        }
        self.attract.demo = (self.attract.demo + 1) % n;
        let i1 = self.attract.demo;
        let i2 = ((self.frames as usize & 0xFFF) % (n - 1) + i1 + 1) % n;
        let (a, b) = (list[i1], list[i2]);
        let stage = self.roster.home_stage(self.roster.characters[a].id, 0);
        let level = self.attract_demo_level;
        self.start_fight(FightSetup { mode: Mode::Watch, players: [(a, 0), (b, 0)], stage, difficulty: 1, level, handicap: [100; 2], ball: None, partners: None }, Vec::new());
    }

    /// The VS screen, then the fight.
    fn start_fight(&mut self, mut setup: FightSetup, ladder: Vec<usize>) {
        if setup.mode == Mode::Versus {
            self.vs_fights += 1;
        }
        if setup.mode == Mode::Ball {
            self.ball_cpu = setup.players.map(|p| p.0 == menu::CPU_SIDE);
            for k in 0..2 {
                if self.ball_cpu[k] {
                    setup.players[k] = self.ball_opponent();
                }
            }
            // 2 ON 2: the four were picked on its setup; who plays them as seated there
            if let Some(d) = setup.partners {
                self.ball_cpu = [d.seats[0].is_none(), d.seats[1].is_none()];
            }
        }
        // no model twice on screen (the CPU's picks: Survival's, the demo's); Ball's opponent may be the player's
        // own (0x800B4DC8: the PS1's first Ball match of a Gon is against Gon)
        if setup.mode != Mode::Ball {
            menu::distinct_models(&self.roster, &mut setup);
        }
        // (a browser: the fight's files arrive while the VS screen shows)
        kumite_fs::prefetch(&self.fight_files(&setup));
        let run = self.run.as_ref().filter(|r| r.mode() == setup.mode);
        let number = run.map_or(self.vs_fights, |r| r.number());
        let humans = match setup.mode {
            Mode::Versus => 2,
            Mode::Watch => 0,
            Mode::Arcade => self.ttt_run.as_ref().map_or(self.arcade_cpu, |r| r.humans.map(|h| !h)).iter().filter(|c| !**c).count(),
            _ => run.map_or(1, |r| r.humans().iter().filter(|h| **h).count()),
        };
        let teams = match run.map(|r| &r.kind) {
            Some(modes::Kind::Team(t)) => Some(t.teams.clone()),
            _ => None,
        };
        let force = (setup.mode == Mode::Force).then(|| self.force.as_ref().map(|r| r.card())).flatten();
        let bench = self.ttt_run.as_ref().and_then(|r| r.bench());
        let stage = self.ttt_run.as_ref().map(|r| r.card());
        let extra = Box::new(menu::VsExtra { humans, teams, force, bench, stage });
        self.screen = Some(Screen::Versus { setup: setup.clone(), ladder, frame: 0, number, extra });
        // (round 24, Design 2: the fight's fighters, parsed on the workers from the VS
        // screen on, so the loading screen does not pay the 4-7 s `Actor::load` cost. The
        // active pair is requested first, the bench second — two workers (round 25) run
        // them in parallel, and the VS screen is 240 frames, so the active pair is the
        // one that must finish. `request_fighters` also drops any pending job whose
        // record is not wanted, so an abandoned fight does not clog the queue.)
        let records = self.fight_records(&setup);
        self.request_fighters(&records);
    }

    /// The model records a fight will load (round 24, Design 2): the active pair from
    /// the setup plus the run's tag bench, if any. The record mapping is `load_inner`'s,
    /// for every valid pick (the select and the run guarantee costume < costumes.len(),
    /// so the clamp and the or-first agree). Ball's partners (round 25, Claude reply #8
    /// §1): `load_inner` loads them synchronously inside `load-fight`, ~2 s each, so
    /// they are requested here too — the same condition as `load_inner` (Ball mode,
    /// ball data present, partners set). `tag_models` is NOT here: it is used only when
    /// the setup is None (the sandbox/attract path, no VS screen and no `start_fight`),
    /// so there is no fight to request it for.
    fn fight_records(&self, setup: &FightSetup) -> Vec<usize> {
        let model = |(c, k): (usize, usize)| self.roster.characters.get(c).and_then(|ch| ch.costumes.get(k).or(ch.costumes.first())).copied().unwrap_or(0);
        let mut records = vec![model(setup.players[0]), model(setup.players[1])];
        if let Some(b) = self.ttt_run.as_ref().and_then(|r| r.bench()) {
            records.push(model(b[0]));
            records.push(model(b[1]));
        }
        if setup.mode == Mode::Ball && self.roster.ball.is_some() {
            if let Some(p) = setup.partners.as_ref() {
                records.push(model(p.partners[0]));
                records.push(model(p.partners[1]));
            }
        }
        if setup.mode == Mode::Force {
            // (round 27, Manus Job 3: this stage's two soldier kinds, and the final
            // stage's boss — preloaded like the fighters, so the Force load stops
            // re-parsing them synchronously. The run may not exist yet on the VS screen,
            // in which case the arm is a no-op and `load_fight` requests them instead.)
            if let Some(run) = self.force.as_ref() {
                let data = &run.data;
                let i = run.index.min(data.final_index());
                let costumes = data.soldier_costumes.get(i).copied().unwrap_or([0, 1]);
                for costume in costumes {
                    if let Some(record) = self.roster.by_selection.get(&(data.soldier_selection_base + costume.min(3))).map(|s| s.1) {
                        records.push(record);
                    }
                }
                if i == data.final_index() {
                    let boss = data.constants.last.character;
                    if let Some(record) = self.roster.by_id(boss).and_then(|c| c.costumes.first().copied()) {
                        records.push(record);
                    }
                }
            }
        }
        records
    }

    /// Request only `wanted` (round 25, Claude reply #8 §1a, adapted): drop any pending
    /// job whose record is not wanted, then queue the rest. The caller's list must
    /// already be in priority order (the active pair first, the bench second) — the
    /// Preloader's jobs cannot be reordered. On wasm this is a no-op: `poll_one` runs
    /// jobs synchronously there, so requesting here would run all four `Actor::load`s
    /// in one frame on the VS screen; the fight loads synchronously on the loading
    /// screen instead, which is the right place.
    fn request_fighters(&mut self, wanted: &[usize]) {
        if cfg!(target_arch = "wasm32") {
            return;
        }
        self.fighter_preload.retain(|k| wanted.contains(k));
        for &record in wanted {
            self.request_fighter(record);
        }
    }

    /// Request one fighter's `Actor::load` on the worker (round 24, Design 2): a no-op
    /// if the record is already in `actor_cache` or already requested. `Assets` is cheaply
    /// Cloneable, so the worker owns its own copy; the `Actor` comes back over the channel
    /// and is inserted into the cache on the main thread (the RefCell never crosses threads).
    /// A record that failed before is not re-requested (round 25): `load_actor`'s
    /// synchronous fallback still loads it.
    fn request_fighter(&mut self, record: usize) {
        if self.failed.contains(&record) || self.actor_cache.borrow().contains_key(&record) || self.fighter_preload.is_pending(&record) {
            return;
        }
        let assets = self.assets.clone();
        self.fighter_preload.request(record, move || kumite_game::Actor::load(&assets, record));
    }

    /// Drain the finished fight preloads into `actor_cache` (round 24, Design 2): every
    /// frame, on the VS and loading screens. A job that panicked or errored is logged and
    /// dropped — the fight loads that fighter synchronously instead, so a bad job never
    /// blocks the load — and its record goes into `failed`, so it is not re-requested
    /// every fight (round 25).
    fn drain_fighter_preload(&mut self) {
        Self::drain_preload(&mut self.fighter_preload, &self.actor_cache, &mut self.failed);
    }

    /// The drain itself (round 27, Manus Job 3): the fields are passed in because
    /// `start_tag_inner` holds `roster: &self.roster` while it loads, so a `&mut self`
    /// call there would not compile — the borrow checker only allows the three fields.
    fn drain_preload(preload: &mut Preloader<usize, anyhow::Result<kumite_game::Actor>>, cache: &std::cell::RefCell<HashMap<usize, kumite_game::Actor>>, failed: &mut HashSet<usize>) {
        while let Some((record, result)) = preload.poll_one() {
            match result {
                Some(Ok(actor)) => {
                    cache.borrow_mut().insert(record, actor);
                }
                Some(Err(e)) => {
                    log::warn!("fighter preload: record {record} failed: {e:#}");
                    failed.insert(record);
                }
                None => {
                    log::warn!("fighter preload: record {record}'s job panicked");
                    failed.insert(record);
                }
            }
        }
    }

    /// A fighter already parsed on the worker (round 24, Design 2): cloned out of
    /// `actor_cache`, so the cache keeps it for later fights too.
    fn cached_actor(&self, record: usize) -> Option<kumite_game::Actor> {
        self.actor_cache.borrow().get(&record).cloned()
    }

    /// A fighter, preloaded if the worker finished it, else loaded synchronously
    /// (round 24, Design 2): the fallback for a fighter that was not requested, not
    /// ready yet, or whose job failed.
    fn load_actor(&self, record: usize) -> Result<kumite_game::Actor> {
        match self.cached_actor(record) {
            Some(actor) => Ok(actor),
            None => kumite_game::Actor::load(&self.assets, record),
        }
    }

    /// Ball's CPU opponent (0x800B4DC8): from ball.json's pool, the least drawn first (up to 4 more draws
    /// than the least); the very first Ball match is against its first one.
    fn ball_opponent(&mut self) -> (usize, usize) {
        let roster = &self.roster;
        if let Some(first) = roster.ball_first.filter(|&c| !self.records.ball_played && roster.by_id(c).is_some()) {
            self.records.ball_played = true;
            self.records.save();
            // (a character id: the save's tally of the opponents met, grown as needed)
            if first < 1024 && self.ball_counts.len() <= first {
                self.ball_counts.resize(first + 1, 0);
            }
            if let Some(n) = self.ball_counts.get_mut(first) {
                *n += 1;
            }
            return (roster.index_of(first).unwrap_or(0), 0);
        }
        let mut list: Vec<(usize, u32)> = roster.ball_pool.iter().copied().filter(|&c| roster.by_id(c).is_some()).map(|c| (c, self.ball_counts.get(c).copied().unwrap_or(0))).collect();
        list.sort_by_key(|e| e.1);
        let least = list.first().map_or(0, |e| e.1);
        let n = list.iter().filter(|e| e.1 <= least + roster.ball_spread).count().max(1);
        self.seed = self.seed.wrapping_mul(0x41C6_4E6D).wrapping_add(12345);
        let c = list.get(((self.seed >> 16) & 0x7FFF) as usize % n).map_or(0, |e| e.0);
        if c < 1024 && self.ball_counts.len() <= c {
            self.ball_counts.resize(c + 1, 0);
        }
        if let Some(n) = self.ball_counts.get_mut(c) {
            *n += 1;
        }
        let idx = roster.index_of(c).unwrap_or(0);
        let costume = (self.frames as usize & 1).min(roster.characters[idx].costumes.len() - 1);
        (idx, costume)
    }

    /// Force: the stage card (the VS screen's slot), then the stage.
    fn start_force_stage(&mut self) {
        let Some(run) = self.force.as_ref() else { return };
        let setup = FightSetup {
            mode: Mode::Force,
            players: [run.player, (run.player.0, run.player.1)],
            stage: run.stage_id(),
            difficulty: run.difficulty,
            level: run.data.ai_level(run.index),
            handicap: [100; 2],
            ball: None,
            partners: None,
        };
        self.start_fight(setup, Vec::new());
    }

    /// Load a Force stage (0x8002A508): the player, the stage's two soldier kinds in the two enemy slots
    /// (out of play until spawned), the stage logic; the final stage brings its character in at once.
    /// Load a Force stage — the VS→fight transition for Force, where the ~10 s ANR stall sits
    /// too. Same watchdog phases as [`App::load`]. (Round 21.)
    fn load_force(&mut self, r: &Renderer, setup: FightSetup) -> Result<()> {
        kumite_render::watchdog::scope("load-force", || self.load_force_inner(r, setup))
    }

    fn load_force_inner(&mut self, r: &Renderer, setup: FightSetup) -> Result<()> {
        let seats = self.ai_seats();
        let run = self.force.as_mut().context("no Force run")?;
        // (the run as this stage begins: a replay of the stage starts from it)
        let start = run.start();
        let data = run.data.clone();
        let i = run.index.min(data.final_index());
        let c = &self.roster.characters[run.player.0];
        let player_model = c.costumes[run.player.1.min(c.costumes.len() - 1)];
        let costumes = data.soldier_costumes.get(i).copied().unwrap_or([0, 1]);
        // the soldiers: selections soldier_selection_base + costume (force.json)
        let soldier_of = |k: usize| self.roster.by_selection.get(&(data.soldier_selection_base + costumes[k].min(3))).copied().context("no soldier in roster.json");
        // (round 27, Manus Job 3: the soldiers come from the cache when the worker
        // finished them, else load synchronously — exactly `load_actor`'s rule, inlined
        // field by field because `run` holds `self.force` mutably here, so a
        // `self.load_actor` call would not compile. Without the cache the preloaded
        // soldiers would be parsed twice and the Force load would not drop.)
        let soldier = |k: usize| {
            let record = soldier_of(k)?.1;
            match self.actor_cache.borrow().get(&record).cloned() {
                Some(actor) => Ok(actor),
                None => kumite_game::Actor::load(&self.assets, record),
            }
        };
        let soldiers = [soldier(0)?, soldier(1)?];
        let (soldier_char, soldier_record) = soldier_of(0)?;
        // (round 27, Manus Job 3: the player and the first soldier preloaded — a job
        // that finished during the wait is drained into the cache by `load_fight` just
        // before this runs, so this is the load that used to re-parse them.)
        let preloaded = [self.actor_cache.borrow().get(&player_model).cloned(), self.actor_cache.borrow().get(&soldier_record).cloned()];
        let mut game = kumite_render::watchdog::scope("load-fighters", || Game::load_with(&self.assets, [player_model, soldier_record], preloaded))?;
        game.round_frames = run.clock;
        // Force co-op's balance (the game's own numbers for one player)
        if run.partner.is_some() {
            game.handicap[0] = kumite_game::force::COOP_PLAYER_HEALTH;
        }
        (game.ko_collapse, game.fight.ko_collapse) = (false, false);
        let mut bout = Bout::new(game, self.ai.clone(), 1, false);
        bout.force = true;
        let level = data.ai_level(i);
        bout.set_cpu(1, Some((setup.difficulty, level)));
        bout.extra_cpu = Some(kumite_sim::ai::Ai::new(setup.difficulty, level, 1));
        // the AI's seats: the player, the co-op partner
        if let Some(a) = seats[0] {
            bout.set_cpu(0, Some((a.difficulty, a.level)));
            bout.cpu[0] = Some(a.ai(0));
        }
        bout.partner_cpu = seats[1].map(|a| a.ai(0));
        let mut st = kumite_game::force::ForceStage::new(data.clone(), i, soldiers, run.selection, run.player_char, run.keys, run.score, run.hiscore, run.kills);
        st.player_scores = run.player_scores;
        if let Some(e) = run.extra {
            st = st.extra_stage(e);
        }
        let route = st.route().cloned();
        let number = run.card().0;
        st.setup(&mut bout.game);
        if i == data.final_index() {
            // the final stage: Force's final character, waiting
            let boss = data.constants.last.character;
            let model = self.roster.by_id(boss).and_then(|c| c.costumes.first().copied()).with_context(|| format!("no character {boss}: the final stage's boss"))?;
            // (round 27, Manus Job 3: the boss from the cache when preloaded — the
            // `load_actor` rule inlined, because `run` still holds `self.force` here.)
            let actor = match self.actor_cache.borrow().get(&model).cloned() {
                Some(actor) => actor,
                None => kumite_game::Actor::load(&self.assets, model)?,
            };
            st.final_start(&mut bout.game, &actor, (boss, 0));
        }
        run.stage = Some(st);
        run.clear_frames = 0;
        let player_char = run.player_char;
        // an extra stage: its level laid along the route (the walk and camera grids are the extra levels' fight's:
        // off); walls between the camera and the fighters cut away
        let mut scene = match &route {
            Some(route) => {
                let mut scene = kumite_render::watchdog::scope("stage-load", || self.stage_scene_with(r, setup.stage, false, false, &|p| route.local(p)));
                (scene.walls, scene.camera_walls, scene.cutaway) = (None, None, true);
                // the walls on the camera's side of the route: gone, so they never stand before the fight
                scene.near_cut = Some(route.half_width + 0.5);
                scene
            }
            None => kumite_render::watchdog::scope("stage-load", || self.stage_scene(r, setup.stage)),
        };
        scene.force_models = Some(Default::default());
        // Force casts no model shadows (0x8003AFCC skips them): blobs instead (0x800793B8), in the stage's
        // colour (an extra stage, without a table of its own: BACKSTREETS')
        scene.shadow = None;
        scene.blob = self.stage_lights.get(&setup.stage).and_then(|l| l.2).or_else(|| data.stages.first().and_then(|s| self.stage_lights.get(&s.stage)).and_then(|l| l.2));
        let name = c.name.clone();
        // the player's music; the final stage its own
        if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
            let own = self.roster.music_of(c.id, 0).and_then(|b| sound.music(b)).or_else(|| ttt::theme(self.roster.ttt.as_deref(), sound, &name));
            audio.music(if i == data.final_index() { sound.music(data.constants.last.bgm) } else { own.or_else(|| sound.music_for(&name)) });
        }
        let models = [player_model, bout.game.bodies[1].model_record];
        let names = [name.clone(), self.roster.by_id(soldier_char).map(|c| c.name.clone()).unwrap_or_default()];
        // STAGE n or FINAL STAGE (screens.json hud.intro.force)
        let t = &self.roster.screens["hud"]["intro"]["force"][if number.is_some() { "stage" } else { "final" }];
        let num = |k: &str| t[k].as_f64().unwrap_or(0.0);
        let text = art::printf(t["text"].as_str().unwrap_or_default(), &[number.map_or(0, |n| n as u32 + 1)]);
        let intro = (text, num("font") as usize, num("colour") as u32, num("x") as f32, num("y") as f32);
        // (Tekken Tag: the run's HUD in its pictures, forcerun's)
        let info = HudInfo { models, names: names.clone(), humans: [true, false], hidden: true, intro: Some(intro), no_result: true, ttt: self.roster.ttt.clone(), ..Default::default() };
        self.hud.reset(&info);
        hand_arena(&scene, &mut bout.game);
        self.scene = Some(scene);
        let vfx = kumite_game::vfx::Vfx::new(&self.assets);
        bout.game.dust = vfx.tag_dust().filter(|_| bout.game.fight.data.tag_moves);
        self.vfx = Some(vfx);
        let banks = models.map(|m| format!("m{m:03}"));
        let characters = [player_char, soldier_char];
        // (the soldiers' voice row: their +0x1A)
        let voices = [self.roster.voice_of.get(&player_model).copied().unwrap_or(player_char), self.roster.voice_of.get(&soldier_record).copied().unwrap_or(soldier_char)];
        bout.game.sound = self.sound.clone().map(|d| Box::new(kumite_game::sound::FightSound::new(d, banks, voices, Default::default())));
        self.fight = Some(Fight {
            bout,
            setup: Some(setup),
            ladder: Vec::new(),
            names,
            info,
            pause: None,
            rules: false,
            reset: None,
            commands: None,
            command_list: false,
            scrolls: Default::default(),
            practice: None,
            ttt_practice: None,
            heard: Heard::default(),
            wins: None,
            characters,
            cutscene: None,
            seats: None,
            challenger: None,
            secondary: Default::default(),
            cloth: Default::default(),
        });
        self.screen = None;
        // a co-op partner goes on with the run (and 3P, 4P)
        if self.force.as_ref().is_some_and(|r| r.partner.is_some()) {
            self.join_force_partner();
        }
        for p in 2..4 {
            if self.force.as_ref().is_some_and(|r| r.more_players[p - 2].is_some()) {
                self.join_force_player(p);
            }
        }
        // every stage is recorded (from here: the players carried over have joined), saved as a replay at its end;
        // or a replay plays
        self.replay_rec = None;
        // (`--ko-boss`: the stage's logic changed, not recorded)
        if self.replay_next.is_none() && !self.force_ko_boss {
            if let Some(f) = self.fight.as_mut() {
                f.bout.tape = Some(Default::default());
                let game = replay::Match::Force { setup: f.setup.clone().context("the stage's setup")?, start, joins: Vec::new() };
                self.replay_rec = Some(ReplayRec { game, online: self.net.is_some() || self.room.is_some() });
            }
        }
        self.begin_replay();
        Ok(())
    }

    /// Force or Ball 2 ON 2 for more than two (OpenKumite's own): TAG BRAWL's setup in `mode`, `player` (3P, 4P)
    /// seated.
    fn tag_setup(&mut self, difficulty: usize, player: usize, mode: tagrun::TagMode) {
        let mut t = tagrun::TagSelect::new(&self.roster, difficulty, self.seed, mode);
        t.key(player, Key::Start, &self.roster);
        self.screen = Some(Screen::Tag(Box::new(t)));
    }

    /// A player joining a Force stage being recorded (1 the co-op partner, 2 and 3 for 3P and 4P): noted with the
    /// step it comes before.
    fn note_force_join(&mut self, who: u8) {
        let at = self.fight.as_ref().and_then(|f| f.bout.tape.as_ref()).map_or(0, kumite_game::bout::Tape::len) as u64;
        if let Some(ReplayRec { game: replay::Match::Force { joins, .. }, .. }) = self.replay_rec.as_mut() {
            joins.push((at, who));
        }
    }

    /// Force for more than two: the soldiers' places and their CPUs for every player (two a player); 3P's and
    /// 4P's AI seats (`--ai 3,4`, a replay's).
    fn widen_force(&mut self) {
        let seats = self.ai_seats();
        let (Some(run), Some(fight)) = (self.force.as_mut(), self.fight.as_mut()) else { return };
        let Some(st) = run.stage.as_mut() else { return };
        st.widen(&mut fight.bout.game);
        let n = fight.bout.game.fight.more.len();
        let (d, l) = (run.difficulty, run.data.ai_level(run.index));
        if fight.bout.more_cpu.len() < n {
            let cpu = |k: usize| if kumite_sim::Fight::is_player(k) { seats[k - 2].map(|a| a.ai(0)) } else { Some(kumite_sim::ai::Ai::new(d, l, 1)) };
            fight.bout.more_cpu = (4..4 + n).map(cpu).collect();
            fight.bout.more_human = vec![None; n];
        }
    }

    /// Force (OpenKumite's own): 3P or 4P (`p` 2, 3) comes in beside the player, as another character (the
    /// run's own pick again on later stages), at full health; the soldiers come two a player from then.
    fn join_force_player(&mut self, p: usize) {
        self.note_force_join(p as u8);
        self.widen_force();
        let (Some(run), Some(fight)) = (self.force.as_mut(), self.fight.as_mut()) else { return };
        let (ch, cos) = run.more_players[p - 2].map_or_else(|| run.other_pick(p, self.roster.characters.len()), |(c, k, _)| (c, k));
        let c = &self.roster.characters[ch];
        let model = c.costumes[cos.min(c.costumes.len() - 1)];
        match kumite_game::Actor::load(&self.assets, model) {
            Ok(actor) => {
                fight.bout.game.join_player(p, &actor);
                // (an AI 3P / 4P guards with guard moves, as a CPU does)
                if let (Some(Some(_)), Some(f)) = (fight.bout.more_cpu.get(p - 2), fight.bout.game.fight.actor_mut(2 + p)) {
                    f.guard_input = false;
                }
                run.more_players[p - 2] = Some((ch, cos, self.roster.costume_of.get(&model).copied().unwrap_or(0)));
                if let Some(s) = fight.bout.game.sound.as_mut() {
                    s.more[p - 2] = Some((format!("m{model:03}"), self.roster.voice_of.get(&model).copied().unwrap_or(c.id)));
                }
                if !self.replay_quiet {
                    menu::sfx::play(menu::sfx::start());
                }
                log::info!("Force: {}P joins as {} ({model})", p + 1, c.name);
            }
            Err(e) => log::warn!("Force {}P {model}: {e:#}", p + 1),
        }
    }

    /// TARGET's markers (more than two on the stage, while the round is fought): each human player (0..3), the point
    /// over the head of the foe it fights (metres), and whether it is locked on.
    fn target_marks(&self) -> InlineTargetMarks {
        // (at a fixed height over the floor: steady through jumps, throws and bows)
        let over = |f: &kumite_sim::Fighter| (!f.inactive && f.health > 0).then(|| glam::Vec3::new(f.root().x / kumite_game::UNITS, 2.0, f.root().z / kumite_game::UNITS));
        let mut marks = InlineTargetMarks::new();
        if let Some(t) = self.tag.as_ref().filter(|t| t.game.phase == kumite_game::tag::TagPhase::Fight) {
            let (m, slots) = (&t.game.melee, t.setup.match_slots());
            for i in 0..m.actors.len() {
                if let Some(player) = slots.get(i).and_then(|s| s.player) {
                    if let Some(point) = over(&m.actors[m.facing(i)]) {
                        marks.push((player, point, m.locked[i]));
                    }
                }
            }
            return marks;
        }
        let Some(f) = self.fight.as_ref().filter(|f| f.bout.phase == Phase::Fight) else { return marks };
        let (b, g) = (&f.bout, &f.bout.game.fight);
        // (actor, player): Ball 2 ON 2's by their four seats; Force's active players are
        // exactly actors 0, 3, 4, 5, in Game::players() order.
        let human = |k: usize| match k {
            0 | 1 => b.cpu[k].is_none(),
            2 => b.extra_cpu.is_none(),
            3 => b.partner_cpu.is_none(),
            _ => b.more_cpu.get(k - 4).is_some_and(Option::is_none),
        };
        let lone = self.force.as_ref().and_then(|r| r.stage.as_ref()).is_some_and(|s| s.locked);
        let mut add_player = |k: usize, player: usize| {
            if !human(k) {
                return;
            }
            // (no co-op melee: Force's one player, its target in position 1)
            let (opponent, locked) = match &g.coop {
                Some(m) => (m.facing(k), m.locked.get(k).copied().unwrap_or(false)),
                None if k == 0 && self.force_fight() => (1, lone),
                None => return,
            };
            if let Some(point) = g.actor(opponent).and_then(over) {
                marks.push((player, point, locked));
            }
        };
        match f.seats {
            Some(seats) => {
                for (actor, player) in seats.into_iter().enumerate() {
                    if let Some(player) = player {
                        add_player(actor, player);
                    }
                }
            }
            None if self.force_fight() => {
                // Exact equivalent of Game::players(): actor 0 always, then actor 3
                // when its partner body and fighter exist, then actors 4 and 5.
                add_player(0, 0);
                if b.game.partner_body.is_some() && g.partner.is_some() {
                    add_player(3, 1);
                }
                for (offset, actor) in [4, 5].into_iter().enumerate() {
                    if b.game.more_body.get(offset).is_some_and(Option::is_some) {
                        add_player(actor, offset + 2);
                    }
                }
            }
            None => {}
        }
        marks
    }

    /// The fight on is a Force stage.
    fn force_fight(&self) -> bool {
        self.force.is_some() && self.fight.as_ref().is_some_and(|f| f.setup.as_ref().is_some_and(|s| s.mode == Mode::Force))
    }

    /// An arcade fight or its select: the second keyboard layout's START is 2P's (a challenger's), and with 2P in
    /// the run each layout plays its own player.
    fn arcade_keys(&self) -> (bool, bool) {
        let fight = self.fight.as_ref().is_some_and(|f| f.setup.as_ref().is_some_and(|s| s.mode == Mode::Arcade));
        let select = matches!(&self.screen, Some(Screen::Select(s)) if s.mode == Mode::Arcade);
        let two = match &self.ttt_run {
            Some(r) => r.humans != [true, false],
            None => self.arcade_cpu != [false, true],
        };
        (fight || select, fight && two)
    }

    /// Force's co-op (OpenKumite's own): the second player comes in beside the player, as the player's
    /// Character in the next costume (or the run's partner again), at full health; the keyboard splits into the
    /// two VS layouts.
    fn join_force_partner(&mut self) {
        self.note_force_join(1);
        let (Some(run), Some(fight)) = (self.force.as_mut(), self.fight.as_mut()) else { return };
        let (ch, cos) = run.partner.unwrap_or_else(|| {
            let n = self.roster.characters[run.player.0].costumes.len().max(1);
            (run.player.0, (run.player.1 + 1) % n)
        });
        let c = &self.roster.characters[ch];
        let model = c.costumes[cos.min(c.costumes.len() - 1)];
        match kumite_game::Actor::load(&self.assets, model) {
            Ok(actor) => {
                fight.bout.game.join_partner(&actor);
                // (an AI partner guards with guard moves, as a CPU does)
                if let (Some(_), Some(p)) = (fight.bout.partner_cpu.as_ref(), fight.bout.game.fight.partner.as_mut()) {
                    p.guard_input = false;
                }
                run.partner = Some((ch, cos));
                run.partner_costume = self.roster.costume_of.get(&model).copied().unwrap_or(0);
                if let Some(s) = fight.bout.game.sound.as_mut() {
                    s.partner = Some((format!("m{model:03}"), self.roster.voice_of.get(&model).copied().unwrap_or(c.id)));
                }
                if !self.replay_quiet {
                    menu::sfx::play(menu::sfx::start());
                }
                log::info!("Force: 2P joins as {} ({model})", c.name);
                self.widen_force();
            }
            Err(e) => log::warn!("the co-op partner {model}: {e:#}"),
        }
    }

    /// Force's stage logic after the fight's step, and its events.
    fn step_force(&mut self) {
        let (Some(run), Some(fight)) = (self.force.as_mut(), self.fight.as_mut()) else { return };
        let ctx = ForceCtx::of(run);
        let Some(st) = run.stage.as_mut() else { return };
        let shown = force_sim(&self.roster, &self.assets, &self.actor_cache, &ctx, &mut fight.bout, st, self.force_ko_boss);
        run.step_hud(&fight.bout.game);
        self.force_shown(shown);
    }

    /// Force's events for the eyes and ears: sounds, the music's fade, the boss's music.
    fn force_shown(&mut self, events: Vec<kumite_game::force::ForceEvent>) {
        for e in events {
            match e {
                kumite_game::force::ForceEvent::Sound(code) => menu::sfx::play(code),
                kumite_game::force::ForceEvent::MusicFade(_) => {
                    if let Some(a) = self.audio.as_mut() {
                        a.music(None);
                    }
                }
                kumite_game::force::ForceEvent::Boss(ch, _) => {
                    if let (Some(audio), Some(sound), Some(c)) = (self.audio.as_mut(), self.sound.as_ref(), self.roster.by_id(ch)) {
                        audio.music(self.roster.music_of(ch, 0).and_then(|b| sound.music(b)).or_else(|| ttt::theme(self.roster.ttt.as_deref(), sound, &c.name)).or_else(|| sound.music_for(&c.name)));
                    }
                }
                _ => {}
            }
        }
    }

    /// Force's match end (0x800B5CF0): a cleared stage waits for its tally (300 frames, or START once
    /// it is done), then the next stage or the results; a lost one is GAME OVER.
    fn force_over(&mut self, winner: Option<usize>, start: bool) {
        let Some(run) = self.force.as_mut() else { return };
        if winner == Some(0) && run.stage.as_ref().is_some_and(|s| force_cleared(s.state, s.tally_done)) {
            run.clear_frames += 1;
            let done = run.stage.as_ref().is_some_and(|s| s.tally_done);
            if !(done && (run.clear_frames >= 300 || start)) {
                return;
            }
            if let Some(f) = self.fight.as_ref() {
                run.clock = f.bout.game.fight.clock;
            }
            let more = run.next();
            let (keys, score, player) = (run.keys, run.score, run.player_char);
            let new = !more && score > self.force_best().1;
            let hiscore = self.keep_force(keys, if more { 0 } else { score }, (!more).then_some(player));
            let Some(run) = self.force.as_mut() else { return };
            run.new_hiscore |= new;
            self.fight = None;
            self.scene = None;
            if more {
                self.start_force_stage();
            } else {
                let r = forcerun::ForceResults {
                    score: run.score,
                    hiscore,
                    new_hiscore: run.new_hiscore,
                    flags: run.flags,
                    bosses: run.bosses.clone(),
                    kills: run.kills,
                    t: 0,
                    frame: 0,
                    fade: 0,
                    leaving: false,
                    players: run.shares(run.player_scores),
                };
                self.force = None;
                // (Tekken Tag without Tekken 3's HUD in its extras: its message page, the run's score, the players')
                self.screen = Some(match (&self.roster.ttt, self.art.as_ref().is_some_and(|a| a.t3.is_some())) {
                    (Some(_), false) => force_message("TEKKEN FORCE", r.score, &r.players),
                    _ => Screen::ForceResults(Box::new(r)),
                });
            }
            return;
        }
        // lost: the hi-score is kept, GAME OVER
        let (score, player) = (run.stage.as_ref().map_or(run.score, |s| s.score), run.player_char);
        log::info!("Force: GAME OVER ({}), score {score}", if winner == Some(0) { "the clock ran out" } else { "all players down" });
        let players = run.shares(run.stage.as_ref().map_or(run.player_scores, |s| s.player_scores));
        self.keep_force(0, score, Some(player));
        self.force = None;
        self.fight = None;
        self.scene = None;
        self.screen = Some(match self.roster.ttt {
            Some(_) => force_message("GAME OVER", score, &players),
            None => Screen::GameOver { frames: 0, records: true },
        });
    }

    /// The HUD of a run's fight: the under-bar kinds per side, the intro text, the team icons.
    fn mode_hud(&self, info: &mut HudInfo, run: &modes::Run) {
        let d = &self.roster.modes;
        let label = |k: usize| hud::Under::Label(d.labels[k].clone(), d.label_colour);
        match &run.kind {
            modes::Kind::TimeAttack(t) => {
                info.under = [hud::Under::Stage(t.stage as u32 + 1), label(1)];
                info.time_base = Some(t.total + t.carried);
            }
            modes::Kind::Survival(sv) => {
                let rank = d.ranks.get(sv.rank as usize).cloned().unwrap_or_default();
                let total = sv.total().min(9999);
                let digits = total.max(1).to_string().len();
                let fmt = d.wins.get(if total <= 1 { 0 } else { digits.min(4) }).cloned().unwrap_or_default();
                let wins = fmt.replace("%1d", &format!("{total:1}")).replace("%2d", &format!("{total:2}")).replace("%3d", &format!("{total:3}")).replace("%4d", &format!("{total:4}"));
                info.under = [hud::Under::Survival(rank, d.rank_colour, wins, d.wins_colour, d.wins_dx), label(2)];
                let t = &d.survival_intro;
                info.intro = Some((t.text.clone(), t.font, t.colour, t.x, t.y));
            }
            modes::Kind::Team(t) => {
                info.under = match (t.teams[0].human, t.teams[1].human) {
                    (true, true) => [label(0), hud::Under::None],
                    (true, false) => [label(0), hud::Under::Push],
                    _ => [hud::Under::Push, label(0)],
                };
                let it = &d.team_intro;
                info.intro = Some((it.text.clone(), it.font, it.colour, it.x, it.y));
                info.team = Some([0, 1].map(|k| (t.teams[k].members.len(), t.teams[k].current)));
            }
        }
    }

    /// The files a fight reads beyond the shared game data (what a browser fetches ahead): both fighters' models
    /// and movesets, the stage; Force's soldiers.
    fn fight_files(&self, setup: &FightSetup) -> Vec<std::path::PathBuf> {
        let mut records: Vec<usize> = setup
            .players
            .iter()
            .filter(|p| p.0 < self.roster.characters.len())
            .map(|&(c, costume)| {
                let ch = &self.roster.characters[c];
                ch.costumes[costume.min(ch.costumes.len() - 1)]
            })
            .collect();
        if let (Mode::Force, Some(data)) = (setup.mode, self.force_data.as_ref()) {
            records.extend((0..4).filter_map(|k| self.roster.by_selection.get(&(data.soldier_selection_base + k))).map(|s| s.1));
            // the stage's bosses for up to four players (they load in the middle of the stage, online inside the
            // rollback step: a browser must have them by then)
            if let Some(run) = self.force.as_ref().filter(|r| r.extra.is_none()) {
                let first = data.boss(run.selection, run.player_char, run.index.min(data.final_index()));
                let model_of = |(c, k): (usize, usize)| self.roster.by_id(c).and_then(|r| r.costumes.get(k.min(r.costumes.len().saturating_sub(1))).copied());
                records.extend(std::iter::once(first).chain(force_boss_picks(&self.roster, data, &ForceCtx::of(run), first, 4)).filter_map(model_of));
            }
        }
        for &(c, costume) in setup.partners.iter().flat_map(|d| d.partners.iter()).filter(|p| p.0 < self.roster.characters.len()) {
            let ch = &self.roster.characters[c];
            records.push(ch.costumes[costume.min(ch.costumes.len() - 1)]);
        }
        let mut files: Vec<std::path::PathBuf> = records.iter().flat_map(|&r| kumite_game::model_files(&self.assets, r)).collect();
        // the HUD's name plates
        files.extend(records.iter().map(|r| self.assets.root.join(format!("pictures/names/model_{r:03}_index.png"))));
        files.push(self.assets.root.join(self.ttt_arcade(setup.stage).unwrap_or_else(|| format!("stages/stage_{:02}.glb", setup.stage))));
        files
    }

    /// TAG BRAWL: load the four fighters and the stage (team 2's first member's home), start the match.
    /// Load a Tag Brawl — the VS→fight transition for Tag Brawl, where the ~10 s ANR stall sits
    /// too. Same watchdog phases as [`App::load`]. (Round 21.)
    fn start_tag(&mut self, setup: tagrun::TagSetup) {
        // (round 24, Design 2: the brawl's four fighters, parsed on the worker from here on,
        // so the loading screen does not pay the 6-7 s `Actor::load` cost. `start_tag_inner`
        // waits on the loading screen while any is still pending, and falls back to a
        // synchronous load for fighters that failed.)
        let records: Vec<usize> = {
            let roster = &self.roster;
            setup
                .match_slots()
                .iter()
                .map(|s| {
                    let c = &roster.characters[s.character];
                    c.costumes[s.costume.min(c.costumes.len() - 1)]
                })
                .collect()
        };
        // (round 25: `request_fighters` — see `start_fight` — drops any pending job whose
        // record is not wanted, so an abandoned brawl does not clog the queue.)
        self.request_fighters(&records);
        kumite_render::watchdog::scope("load-tag", || self.start_tag_inner(setup))
    }

    fn start_tag_inner(&mut self, setup: tagrun::TagSetup) {
        let roster = &self.roster;
        let model = |s: &tagrun::SlotPick| {
            let c = &roster.characters[s.character];
            c.costumes[s.costume.min(c.costumes.len() - 1)]
        };
        // (a browser: once the four and the stage have arrived)
        let home = setup.match_slots()[2];
        let stage = self.tag_stage.unwrap_or_else(|| roster.home_stage(roster.characters[home.character].id, home.costume));
        let mut files: Vec<std::path::PathBuf> = setup.match_slots().iter().flat_map(|s| kumite_game::model_files(&self.assets, model(s))).collect();
        files.push(self.assets.root.join(format!("stages/stage_{stage:02}.glb")));
        if !kumite_fs::ready(&files) {
            kumite_fs::prefetch(&files);
            self.waiting = Some(Waiting::Tag(Box::new(setup)));
            return;
        }
        // (round 24, Design 2: the brawl's four fighters are still being parsed on the
        // workers — wait on the loading screen instead of blocking the main thread for
        // them. Round 25: the wait has a 20 s deadline — a dead or failed worker must not
        // hang the brawl forever. On give-up the pending records are cancelled, so the
        // gate re-arms, and the brawl loads synchronously. A record that is not pending
        // is either cached, failed, or never requested.)
        let records: Vec<usize> = setup.match_slots().iter().map(&model).collect();
        let pending = records.iter().any(|r| self.fighter_preload.is_pending(r));
        if self.preload_gate.should_wait(self.started.elapsed(), pending) {
            self.waiting = Some(Waiting::Tag(Box::new(setup)));
            return;
        }
        if pending {
            log::warn!("fighter preload: gave up waiting, loading synchronously");
            for r in &records {
                self.fighter_preload.cancel(r);
            }
        }
        // (round 27, Manus Job 3: drain the jobs that finished during the wait, so
        // `load_with` below finds them in the cache instead of re-parsing them. The
        // field form — `roster` is borrowed above, so a `&mut self` call would not
        // compile here.)
        Self::drain_preload(&mut self.fighter_preload, &self.actor_cache, &mut self.failed);
        let Some(r) = self.renderer.take() else { return };
        let level = tagrun::TagRun::cpu_level(setup.difficulty);
        let picks = setup.match_slots();
        // (the AI's seats: their own level, then their style)
        let seats = self.ai_seats();
        let slots: [_; 4] = std::array::from_fn(|k| kumite_game::tag::Slot { record: model(&picks[k]), cpu: seats[k].map(|a| (a.difficulty, a.level)).or(picks[k].player.is_none().then_some(level)) });
        // each round's clock: a replay's as recorded; Tekken Tag's ROUND TIME (online: the default), as its fights'
        // (0x36D640 at every round, whatever the mode); `--round-time` (testing, offline)
        let recorded = self.replay_next.as_ref().and_then(|n| match &n.0.file.game {
            replay::Match::Tag { round_frames, .. } => Some(round_frames.unwrap_or(kumite_sim::ROUND_FRAMES)),
            _ => None,
        });
        let option = roster.ttt.as_deref().map(|d| {
            let options = if self.room.is_some() { ttt::Progress::online().options(d) } else { ttt::progress().options(d) };
            d.round_frames.get(options[2]).copied().unwrap_or(u32::MAX / 2)
        });
        let testing = self.round_time.filter(|_| self.room.is_none()).map(|t| t * 60);
        let round_frames = recorded.or(testing).or(option).unwrap_or(kumite_sim::ROUND_FRAMES);
        // (round 24, Design 2: the fighters the worker finished go in preloaded; the rest load
        // synchronously, as before — `start_tag` already waited for the pending ones, so a
        // synchronous load here is only a fighter that failed or was never requested)
        let preloaded: [Option<kumite_game::Actor>; 4] = std::array::from_fn(|k| self.cached_actor(slots[k].record));
        match kumite_render::watchdog::scope("load-fighters", || {
            kumite_game::tag::TagGame::load_with(&self.assets, slots, setup.mode.teams(), self.ai.clone(), self.roster.modes.rounds_to_win, preloaded)
        }) {
            Ok(game) => {
                let mut game = game.with_round_frames(round_frames);
                for (k, a) in seats.iter().enumerate() {
                    if let Some(a) = a {
                        game.cpu[k] = Some(a.ai(usize::from(k >= 2)));
                    }
                }
                let home = &picks[2];
                // (`--stage N` with `--screen tag`: a test's stage)
                let stage = self.tag_stage.unwrap_or_else(|| roster.home_stage(roster.characters[home.character].id, home.costume));
                // (Tekken Tag: the camera row of the arena, an arcade arena's stand-in's)
                if roster.ttt.is_some() {
                    game.set_arena(if self.ttt_arcade(stage).is_some() { ttt::ARCADE_STAND_IN } else { stage });
                }
                let mut scene = kumite_render::watchdog::scope("stage-load", || self.stage_scene(&r, stage));
                scene.models = kumite_render::watchdog::scope("skinned-models", || game.bodies.iter().map(|b| skinned_body(&r, b)).collect::<Vec<_>>());
                self.scene = Some(scene);
                self.vfx = Some(kumite_game::vfx::Vfx::new(&self.assets));
                if let (Some(audio), Some(sound)) = (self.audio.as_mut(), self.sound.as_ref()) {
                    let c = &roster.characters[home.character];
                    // (Tekken Tag: the arena's)
                    let arena = roster.ttt.as_ref().and_then(|_| sound.arena_music(stage));
                    audio.music(arena.or_else(|| roster.music_of(c.id, home.costume).and_then(|b| sound.music(b))).or_else(|| sound.music_for(&c.name)));
                }
                // every brawl is recorded (its inputs on the game's tape), saved as a replay at its end; or a replay plays
                self.replay_rec = None;
                if self.replay_next.is_none() {
                    game.tape = Some(Default::default());
                    self.replay_rec = Some(ReplayRec { game: replay::Match::Tag { setup: setup.clone(), stage, round_frames: Some(round_frames) }, online: self.net.is_some() || self.room.is_some() });
                }
                let mut run = tagrun::TagRun::new(game, setup, &self.roster);
                run.sound.arena = stage;
                self.tag = Some(run);
                self.fight = None;
                self.screen = None;
                self.begin_replay();
                // (round 25: the cache is capped at 10 after a brawl loads, keeping the
                // brawl's four — the same bound as `load_fight`, whose `fight_records`
                // list does not cover a TagSetup.)
                let keep: [usize; 4] = std::array::from_fn(|k| slots[k].record);
                evict_over_cap(&mut self.actor_cache.borrow_mut(), &keep, 10);
            }
            Err(e) => self.load_failed("the tag brawl", &e),
        }
        self.renderer = Some(r);
    }

    /// TAG BRAWL is over (or left from the pause menu): back to its setup with the same picks.
    fn leave_tag(&mut self) {
        let Some(mut t) = self.tag.take() else { return };
        t.setup.arcade = None;
        self.scene = None;
        self.linger_net();
        if let Some(v) = self.vfx.as_mut() {
            v.clear();
        }
        if let Some(a) = self.audio.as_mut() {
            a.duck(false);
            a.music(None);
        }
        self.screen = Some(Screen::Tag(Box::new(tagrun::TagSelect::with(t.setup, &self.roster))));
    }

    /// One TAG BRAWL step: four pads (the keyboard's layouts and the gamepads by player), the match, the HUD,
    /// effects and sounds.
    fn step_tag(&mut self) {
        // (round 30: Tag Brawl's step is 30.15 ms a frame, half its frame, with no
        // split inside it — sub-mark input / game / hud+vfx / sound / rest. Their
        // sum is the old "step" span for Tag frames. Profiling only.)
        let tag_profiling = self.renderer.as_ref().is_some_and(|r| r.profiling());
        if tag_profiling {
            if let Some(r) = self.renderer.as_mut() {
                r.mark_phase("step-tag-input");
            }
        }
        // a replay at its end stays there
        if self.replay_view.is_some() && self.tag.as_ref().is_some_and(|t| t.game.finished() && t.game.phase_frame >= TAG_SAVED_AFTER) {
            self.replay_ended();
            return;
        }
        let Some(t) = self.tag.as_ref() else { return };
        let players: Vec<usize> = t.setup.slots.iter().filter_map(|s| s.player).collect();
        // (online: this computer's two players split the keyboard)
        let two_here = self.room.as_ref().is_some_and(|r| r.mine().len() > 1);
        let kb = self.keyboard_pads(players.contains(&1) || two_here);
        let gp = self.gamepads.as_mut().map_or([None; 4], |g| g.pads4(&self.records.controls));
        let mut by_player: [Pad; 4] = std::array::from_fn(|p| {
            let k = kb.get(p).copied().unwrap_or_default();
            gp[p].map_or(k, |g| controls::merge(k, g))
        });
        // (`--p1`: player 1's script)
        if !self.script.is_empty() && t.phase_is_fight() {
            by_player[0] = self.script.remove(0);
        }
        self.tapped.clear();
        let Some(t) = self.tag.as_mut() else { return };
        if t.pause.is_some() {
            return;
        }
        let pads = t.setup.pads(by_player);
        if tag_profiling {
            if let Some(r) = self.renderer.as_mut() {
                r.mark_phase("step-tag-game");
            }
        }
        if let (Some(net), Some(room)) = (self.net.as_mut(), self.room.as_mut()) {
            netplay_ready(net, room);
        }
        match self.net.as_mut() {
            // online: this computer's players' pads in, every player's to the slots' players (rolled back and run
            // again as the others' arrive)
            Some(net) => {
                let slots = t.setup.slots;
                let locals = [by_player[0], by_player[1]];
                let requests = net.tick(&locals[..net.local.len().min(2)]);
                let (advanced, fresh) = netplay::apply(net, &mut t.game, requests, &mut |g, all| g.step(slots.map(|s| s.player.and_then(|p| all.get(p).copied()).unwrap_or_default())));
                if net.gone.is_some_and(|g| g >= 180) {
                    let why = self.room.as_ref().map_or_else(|| net.status.clone(), |r| r.why_over(&net.status));
                    self.online_room(Some(why));
                    return;
                }
                if advanced == 0 || !fresh {
                    return;
                }
            }
            None => t.game.step(pads),
        }
        if tag_profiling {
            if let Some(r) = self.renderer.as_mut() {
                r.mark_phase("step-tag-hud-vfx");
            }
        }
        if let Some(n) = self.hash_every.filter(|&n| n > 0) {
            self.hash_steps += 1;
            if self.hash_steps.is_multiple_of(n) {
                log::info!("HASH {} {:016x}", self.hash_steps, t.game.state_hash());
            }
        }
        t.hud.step(&t.game, self.roster.ttt.as_deref().map_or(self.hud.data.bar_w(), ttt::bar_w));
        let g = &t.game;
        if let Some(v) = self.vfx.as_mut() {
            tag_vfx(v, g);
        }
        if tag_profiling {
            if let Some(r) = self.renderer.as_mut() {
                r.mark_phase("step-tag-sound");
            }
        }
        if let Some(sound) = &self.sound {
            let banks = t.banks.each_ref().map(String::as_str);
            let models: [usize; 4] = std::array::from_fn(|i| g.bodies[i].model_record);
            let mut sounds = sound.step_melee(&g.melee, &models, &mut t.sound, &banks, &t.characters);
            sounds.extend(g.events.iter().filter_map(|&e| {
                let (e, humans) = t.announcement(e);
                sound.announce(e, humans)
            }));
            // TAG ARCADE's continue count is spoken: "continue?", the seconds, then the end
            if let Some(c) = t.cont {
                let call = menu::continue_call(c);
                sounds.extend(call.and_then(|c| sound.call(c)));
            }
            if let Some(audio) = self.audio.as_mut() {
                for s in sounds {
                    audio.sound(&s);
                }
            }
        }
        if tag_profiling {
            if let Some(r) = self.renderer.as_mut() {
                r.mark_phase("step-tag-rest");
            }
        }
        self.steps += 1;
        if let Some(w) = &self.window {
            let hp = std::array::from_fn(|i| g.melee.actors[i].health / kumite_sim::ONE);
            w.set_title(&tag_window_title(hp, g.melee.clock, &g.phase));
        }
        // TAG ARCADE: the continue count, then GAME OVER, then the setup
        if let Some(c) = t.cont.as_mut() {
            *c -= 1;
            if *c == 0 {
                t.cont = None;
                t.game_over = Some(0);
            }
        }
        if let Some(f) = t.game_over.as_mut() {
            *f += 1;
            if *f >= 120 {
                self.leave_tag();
            }
            return;
        }
        if t.retry {
            let setup = t.setup.clone();
            self.restart_tag(setup);
            return;
        }
        if g.finished() && g.phase_frame >= TAG_SAVED_AFTER && t.cont.is_none() {
            // the brawl over: saved as a replay (a replay stops here, on its last frame)
            if self.replay_view.is_some() {
                self.replay_ended();
                return;
            }
            self.save_replay();
            let Some(t) = self.tag.as_mut() else { return };
            // online: the arcade's next pair in a session of its own; lost or cleared, back to the setup
            if self.room.is_some() {
                match t.next() {
                    tagrun::TagNext::Next(setup) => {
                        self.linger_net();
                        self.restart_tag(*setup);
                        self.room_session();
                    }
                    _ => self.leave_tag(),
                }
                return;
            }
            match t.next() {
                tagrun::TagNext::Setup => self.leave_tag(),
                tagrun::TagNext::Continue => t.cont = Some(menu::CONTINUE_FRAMES),
                tagrun::TagNext::Next(setup) => self.restart_tag(*setup),
                // all ten pairs beaten: the staff roll, then the title
                tagrun::TagNext::Cleared => {
                    self.leave_tag();
                    if let Some(th) = self.roster.theater.clone() {
                        self.screen = Some(Screen::StaffRoll(Box::new(theater::StaffRoll::new(th))));
                    }
                }
            }
        }
    }

    /// The next (or the same) TAG ARCADE match: this one's stage and effects go, the next loads.
    fn restart_tag(&mut self, setup: tagrun::TagSetup) {
        self.tag = None;
        self.scene = None;
        if let Some(v) = self.vfx.as_mut() {
            v.clear();
        }
        self.start_tag(setup);
    }

    /// Load the fight (after the VS screen).
    fn load_fight(&mut self, setup: FightSetup, ladder: Vec<usize>) {
        // (a browser: once its files have arrived; meanwhile the screen stays, NOW LOADING over it)
        let files = self.fight_files(&setup);
        if !kumite_fs::ready(&files) {
            kumite_fs::prefetch(&files);
            self.waiting = Some(Waiting::Fight(Box::new(setup), ladder));
            return;
        }
        // (round 24, Design 2: the fight's fighters are still being parsed on the workers —
        // wait on the loading screen instead of blocking the main thread for them. Round 25:
        // the wait has a 20 s deadline — a dead or failed worker must not hang the fight
        // forever. On give-up the pending records are cancelled, so the gate re-arms, and
        // the fight loads synchronously. A record that is not pending is either cached,
        // failed (logged by the drain, and the fight falls back to a synchronous load for
        // it), or never requested. Round 27: Force's fighters are preloaded too, so Force
        // waits here as well.)
        let records = self.fight_records(&setup);
        let pending = records.iter().any(|r| self.fighter_preload.is_pending(r));
        if self.preload_gate.should_wait(self.started.elapsed(), pending) {
            self.waiting = Some(Waiting::Fight(Box::new(setup), ladder));
            return;
        }
        if pending {
            log::warn!("fighter preload: gave up waiting, loading synchronously");
            for r in &records {
                self.fighter_preload.cancel(r);
            }
        }
        // (round 27, Manus Job 3: drain the jobs that finished during the wait — the
        // last one used to finish ~25 ms before this load and get re-parsed
        // synchronously. `load_force`/`load` read the cache right after this.)
        self.drain_fighter_preload();
        let is_force = setup.mode == Mode::Force;
        let Some(r) = self.renderer.take() else { return };
        let result = if is_force { self.load_force(&r, setup) } else { self.load(&r, Some(setup), ladder) };
        if result.is_ok() && !is_force {
            // (round 25: the cache is capped at 10 after a fight loads — a long session's
            // cached fighters would otherwise grow without bound. Force is skipped: it uses
            // the cache as a working set. The cap is picked without data; the next device
            // log's memory numbers will size it.)
            evict_over_cap(&mut self.actor_cache.borrow_mut(), &records, 10);
        }
        if let Err(e) = result {
            self.load_failed("the fight", &e);
        }
        self.renderer = Some(r);
    }

    /// A match did not load: said; back to the title and the Game data screen, where the game can be converted again,
    /// or online out of the room (the others would wait for this computer's session for good).
    fn load_failed(&mut self, what: &str, e: &anyhow::Error) {
        log::error!("loading {what}: {e:#}");
        self.debug.say(format!("loading failed: {e:#}"));
        if self.room.is_some() {
            self.leave_online("THE MATCH DID NOT LOAD");
        } else {
            self.screen = Some(Screen::title());
            self.data_message = Some(format!("The fight did not load ({e:#}): its game data is incomplete. Choose the game and CONVERT AGAIN."));
            self.game_data = true;
        }
    }

    /// A menu key on a menu screen or the pause menu.
    fn menu_key(&mut self, player: usize, key: Key) -> bool {
        // the video's options: BACK closes them, the rest is the mouse's
        #[cfg(not(target_arch = "wasm32"))]
        if self.video_dialog.is_some() {
            if key == Key::Back {
                self.video_dialog = None;
            }
            return true;
        }
        // the replays' list over the main menu, and a replay playing, take the keys
        if let Some(b) = self.replays.as_mut() {
            let action = b.key(key);
            self.browser_action(action);
            return true;
        }
        if self.replay_view.is_some() && self.screen.is_none() {
            self.replay_key(key);
            return true;
        }
        // players 3 and 4 (gamepads 3 and 4): the setups that seat four take their keys, and Force their
        // START (they join the run, or get up again); nothing else does
        if player >= 2 {
            // (online: a computer has two players at most; a third pad's key would change this computer's screen only)
            if self.room.is_some() {
                return true;
            }
            match self.screen.as_mut() {
                Some(Screen::Tag(t)) => {
                    t.key(player, key, &self.roster);
                }
                // Force's select: 3P's or 4P's START goes on to TAG BRAWL's setup in its Force mode, where each
                // player picks a fighter (1P's slot first, 3P or 4P seated)
                Some(Screen::Select(s)) if key == Key::Start && s.mode == Mode::Force => {
                    let d = s.difficulty;
                    self.tag_setup(d, player, tagrun::TagMode::Force);
                }
                // (TEKKEN FORCE's and TEKKEN BALL's select alike: Ball's setup is its 2 ON 2)
                Some(Screen::Ttt(f)) if key == Key::Start => {
                    if let (ttt::Page::Select(s), Some(d)) = (&f.page, self.roster.ttt.as_deref()) {
                        let mode = match s.mode {
                            ttt::FORCE => Some(tagrun::TagMode::Force),
                            ttt::BALL => Some(tagrun::TagMode::Ball),
                            _ => None,
                        };
                        if let Some(mode) = mode.filter(|_| s.online.is_none()) {
                            let difficulty = ttt::progress().options(d)[0].min(2);
                            self.tag_setup(difficulty, player, mode);
                        }
                    }
                }
                _ => {}
            }
            // a Force stage: START drops in (one life a stage: a player down stays down until the next)
            if key == Key::Start && self.screen.is_none() && self.force_fight() && self.net.is_none() {
                let Some(fight) = self.fight.as_ref() else { return true };
                let out = !fight.bout.game.players().contains(&(2 + player.min(3)));
                if out && fight.pause.is_none() && fight.bout.phase == Phase::Fight {
                    self.join_force_player(player.min(3));
                }
            }
            return true;
        }
        let player = player.min(1);
        // online: any of this side's controllers moves its own cursor on the VS select
        // online: this computer's players' keys go through the room (BACK on its screen leaves it)
        if let Some(room) = self.room.as_mut() {
            if matches!(self.screen, Some(Screen::Room(_))) && key == Key::Back {
                self.leave_online("");
                return true;
            }
            if self.screen.is_some() && !matches!(self.screen, Some(Screen::Online(_))) {
                let mut out = Vec::new();
                room.key(player, key, &mut out);
                self.room_events(out);
                return true;
            }
        }
        if let Some(screen) = &mut self.screen {
            match screen.key(player, key, &self.roster, &mut self.seed) {
                Outcome::Quit => {
                    if matches!(screen, Screen::Title { .. } | Screen::Presents { .. }) {
                        return false;
                    }
                    self.screen = Some(Screen::title());
                    // (round 25, Claude reply #8 §1a: leaving a fight for the menu abandons
                    // its preload jobs — cancel them all, so the next fight does not wait
                    // behind a queue of stale fighters. A no-op when nothing is pending.)
                    self.fighter_preload.retain(|_| false);
                }
                // EXIT: the confirm sound plays out (sys/08, 0.77 s), then the game closes
                Outcome::Exit => self.quit_in = Some(48),
                o => self.outcome(o),
            }
            return true;
        }
        if let Some(run) = self.ttt_ending.as_mut() {
            run.skip |= key == Key::Start;
            return true;
        }
        // Tekken Bowl: START skips a strike's pose or a replay and ends a finished game; in the throw it pauses
        // (state 9: Tekken Tag's pause with TOP BOWLERS and BOWLING OPTIONS; RESET starts the game again); BACK
        // (SELECT) switches the hand of those who can in the position step (0x3EAE08), else leaves for the main menu
        if let (Some(b), Some(d)) = (self.bowl.as_mut(), self.roster.ttt.clone()) {
            use kumite_sim::bowl::Phase as P;
            let item = b.pause.and_then(|(c, _)| ttt::BOWL_PAUSE_ITEMS.get(c).copied());
            match (b.page.as_mut(), key) {
                // (0x3F3118: up and down move the cursor round the five, a button opens the row's SCORE SHEET and
                // closes it, START leaves)
                (Some(BowlPage::Top(c, false)), Key::Up | Key::Down) => {
                    menu::sfx::play(menu::sfx::cursor());
                    *c = (*c + if key == Key::Up { 4 } else { 1 }) % 5;
                }
                (Some(BowlPage::Top(_, open)), Key::Button(_)) => {
                    if !*open {
                        menu::sfx::play(menu::sfx::pick());
                    }
                    *open = !*open;
                }
                (Some(BowlPage::Top(..)), Key::Start) | (Some(BowlPage::Card), Key::Button(_)) => b.page = None,
                (Some(BowlPage::Top(..)), _) => {}
                (Some(BowlPage::Card), _) => {}
                // the name entry (0x3F2EB8, Tekken Tag's letters: 0x3D0450): the letters go round, a button takes the
                // one under the cursor ("<" the last back, "=" ends), three end it; then the next placed player's
                (Some(BowlPage::Records(Some((p, letter)))), _) => {
                    let letters = ttt::record_letters(&d);
                    let n = letters.len().max(1);
                    let Some((top, placed)) = b.top.as_mut() else { return true };
                    let Some(r) = placed.get(*p).copied().flatten().and_then(|k| top.get_mut(k)) else { return true };
                    let mut done = key == Key::Start;
                    match (key, letters.get(*letter)) {
                        (Key::Left | Key::Right | Key::Up | Key::Down, _) => {
                            menu::sfx::play(menu::sfx::cursor());
                            *letter = (*letter + if matches!(key, Key::Left | Key::Down) { n - 1 } else { 1 }) % n;
                        }
                        (Key::Button(_), Some('<')) | (Key::Back, _) => {
                            r.name.pop();
                        }
                        (Key::Button(_), Some('=')) => done = true,
                        (Key::Button(_), Some(&c)) => {
                            menu::sfx::play(menu::sfx::pick());
                            r.name.push(c);
                            done = r.name.chars().count() >= 3;
                        }
                        _ => {}
                    }
                    if done {
                        let next = (*p + 1..placed.len()).find(|&k| placed[k].is_some());
                        b.page = Some(BowlPage::Records(next.map(|k| (k, 0))));
                    }
                }
                (Some(BowlPage::Records(None)), Key::Start | Key::Button(_) | Key::Back) => self.end_bowl(),
                (Some(BowlPage::Records(None)), _) => {}
                (Some(BowlPage::Options(c)), _) => {
                    let before = ttt::jukebox(&d);
                    if ttt::bowl_options_key(&d, c, key) {
                        b.page = None;
                    }
                    // (the JUKEBOX's track plays at once)
                    let now = ttt::jukebox(&d);
                    if let (true, Some(audio), Some(sound)) = (now != before, self.audio.as_mut(), self.sound.as_ref()) {
                        audio.music(now.and_then(|id| sound.music(id)).or(sound.arena_music(kumite_game::bowl::ARENA)));
                    }
                }
                (None, Key::Button(_)) if b.reset.is_none() && matches!(item, Some(4 | 5)) => {
                    menu::sfx::play(menu::sfx::pick());
                    b.page = Some(if item == Some(4) { BowlPage::Top(0, false) } else { BowlPage::Options(0) });
                }
                (None, _) if b.pause.is_some() => {
                    if ttt::pause_key(&d, &ttt::BOWL_PAUSE_ITEMS, &mut b.pause, &mut b.reset, key) {
                        let teams = b.started.clone();
                        self.bowl = None;
                        if let Err(e) = self.start_bowl(&teams) {
                            log::error!("Tekken Bowl: {e:#}");
                        }
                    }
                }
                (None, Key::Back) if b.scene.bowl.phase == P::Position && b.scene.bowl.players.get(b.scene.bowl.current).is_some_and(|p| p.switches()) => b.select = true,
                (None, Key::Back) => self.end_bowl(),
                (None, Key::Start) if b.scene.bowl.phase == P::Over => {
                    let first = b.top.as_ref().and_then(|t| t.1.iter().position(Option::is_some));
                    b.page = Some(BowlPage::Records(first.map(|k| (k, 0))));
                }
                (None, Key::Button(1)) if b.scene.bowl.phase == P::Position => {
                    menu::sfx::play(menu::sfx::pick());
                    b.page = Some(BowlPage::Card);
                }
                (None, Key::Start) if matches!(b.scene.bowl.phase, P::Position | P::Aim | P::Power) => {
                    menu::sfx::play(menu::sfx::pick());
                    b.pause = Some((0, b.scene.bowl.current));
                }
                (None, Key::Start) => b.start = true,
                _ => {}
            }
            return true;
        }
        // START during the embu: the main menu (no sound), and the attract loop moves on a step
        if self.embu.is_some() {
            if key == Key::Start {
                self.embu = None;
                self.scene = None;
                self.attract.step = ((self.attract.step as usize + 1) % self.attract_steps.len().max(1)) as u8;
                if let Some(a) = self.audio.as_mut() {
                    a.music(None);
                }
                self.screen = Some(Screen::menu(menu::difficulty()));
            } else if key == Key::Back {
                return false;
            }
            return true;
        }
        // the tag brawl's pause: RESET is the soft reset (to the main menu); none online (the others play on)
        if let Some(t) = self.tag.as_mut() {
            if self.net.is_some() {
                return true;
            }
            if t.key(player, key) {
                if let Some(v) = self.vfx.as_mut() {
                    v.clear();
                }
                if let Some(a) = self.audio.as_mut() {
                    a.duck(false);
                }
                self.soft_reset();
            }
            return true;
        }
        let select = self.select_held();
        let Some(fight) = self.fight.as_mut() else { return true };
        // START skips the boss-change scene
        if let Some(cs) = fight.cutscene.as_mut() {
            if key == Key::Start {
                cs.skip = true;
            }
            return true;
        }
        // the attract demo: START (only) goes to the main menu, without a sound (0x800510D4)
        if fight.setup.as_ref().is_some_and(|s| s.mode == Mode::Watch) {
            if key == Key::Start {
                self.fight = None;
                self.scene = None;
                if let Some(a) = self.audio.as_mut() {
                    a.music(None);
                }
                self.screen = Some(Screen::menu(menu::difficulty()));
            } else if key == Key::Back {
                return false;
            }
            return true;
        }
        // Tekken Tag's practice: START (or Esc) opens its menu, which takes the keys while open
        if let (Some(p), Some(d)) = (fight.ttt_practice.as_mut(), self.roster.ttt.clone()) {
            // its COMMAND LIST: START or a face button back to the menu (0x379AA8)
            if let Some(list) = p.commands.as_mut() {
                match key {
                    Key::Start | Key::Button(_) | Key::Back => p.commands = None,
                    _ => list.key(&d, ttt::command_body(&fight.bout, 0), key),
                }
                return true;
            }
            if !p.open {
                if p.chain_key(key) || p.demo_key(key) {
                    return true;
                }
                // (SELECT is COMMAND CAPTURE's, not the menu's)
                if key == Key::Start || (key == Key::Back && !select) {
                    p.open(&d);
                }
                return true;
            }
            match p.key(&d, key) {
                ttt::PracticeAction::None => {}
                // (VS CPU: the CPU plays the dummy at CPU LEVEL)
                ttt::PracticeAction::Close => {
                    let cpu = p.cpu(&d).filter(|_| p.mode == 1).map(|l| (l, 7));
                    fight.bout.set_cpu(1, cpu);
                }
                ttt::PracticeAction::Reset => {
                    self.soft_reset();
                }
                ttt::PracticeAction::Select => {
                    self.fight = None;
                    self.scene = None;
                    self.screen = Some(Screen::Ttt(Box::new(ttt::Front::practice_select(&d))));
                }
            }
            return true;
        }
        // practice: START (or Esc) opens its menu; the menu takes the keys while open
        if let Some(p) = fight.practice.as_mut() {
            if !p.open {
                if matches!(key, Key::Start | Key::Back) {
                    p.open_menu();
                }
                return true;
            }
            // its COMMAND LIST: the player's pad scrolls it
            if p.commands && player == 0 && fight.scrolls[0].key(&self.roster.screens["hud"]["commands"], fight.bout.game.bodies[0].model_record, key) {
                menu::sfx::play(menu::sfx::cursor());
                return true;
            }
            match p.key(key) {
                practice::Action::None => {}
                practice::Action::Closed => {
                    let cpu = p.cpu();
                    fight.bout.set_cpu(1, cpu);
                }
                // RESET leaves practice for the main menu (the soft reset)
                practice::Action::Reset => {
                    self.soft_reset();
                }
                practice::Action::PlayerSelect => {
                    let difficulty = fight.setup.as_ref().map_or(1, |s| s.difficulty);
                    self.fight = None;
                    self.scene = None;
                    self.screen = Some(Screen::Select(Box::new(menu::Select::new(Mode::Practice, difficulty, &self.roster, self.seed))));
                }
            }
            return true;
        }
        // (online: a key outside the pads changes one computer's fight only, a desync: skipping goes through the pads,
        // joining is not done)
        let online = self.net.is_some();
        // arcade: START from a player who is not playing is A NEW CHALLENGER (Tekken 3: 0x80051244, from a round's 8th
        // frame on, sound 0x49A1; Tekken Tag: 0x3B1200 in the fight, sounds 0x41 and 0x42 at 0x35B178)
        let arcade = fight.setup.as_ref().is_some_and(|s| s.mode == Mode::Arcade) || self.ttt_run.as_ref().is_some_and(|r| r.mode == ttt::ARCADE);
        let side = player.min(1);
        if key == Key::Start && arcade && !online && fight.bout.cpu[side].is_some() {
            let ttt = self.roster.ttt.is_some();
            let early = !ttt && fight.bout.phase == Phase::Call && fight.bout.phase_frame < 8;
            if fight.challenger.is_none() && fight.pause.is_none() && !early && !matches!(fight.bout.phase, Phase::MatchOver { .. } | Phase::Interlude | Phase::TeamIntro { .. }) {
                fight.challenger = Some((0, false, side));
                let codes = if ttt { vec![0x41, 0x42] } else { vec![menu::sfx::join()] };
                codes.into_iter().for_each(menu::sfx::play);
            }
            return true;
        }
        // START skips the replay (and with rounds to go the win pose) or ends the win pose
        if matches!(fight.bout.phase, Phase::Replay { .. } | Phase::Result { .. }) {
            if key == Key::Start {
                if online {
                    // (online: through the pads, on every computer's same frame)
                    self.net_start[player.min(1)] = true;
                } else {
                    fight.bout.skip();
                }
            }
            return true;
        }
        // Force: the second player's START joins the run (one life a stage: down, 2P stays down until the next)
        if player == 1 && key == Key::Start && fight.pause.is_none() && fight.setup.as_ref().is_some_and(|s| s.mode == Mode::Force) {
            if online {
                return true;
            }
            let out = !fight.bout.game.players().contains(&3);
            if out && fight.bout.phase == Phase::Fight {
                self.join_force_partner();
            }
            return true;
        }
        // the game's pause menu: CANCEL, COMMAND (the command list), RESET (the soft reset: the main menu), in Ball RULES
        let ball = fight.bout.game.ball.is_some();
        let shown = pause_items(&self.roster.screens);
        let options = shown.len() + usize::from(ball);
        // the rules card: START or a face button closes it, back to the list on CANCEL (record 8 0x800B3BC0)
        if fight.rules {
            if matches!(key, Key::Start | Key::Button(_)) {
                menu::sfx::play(menu::sfx::pick());
                fight.rules = false;
                if let Some(p) = fight.pause.as_mut() {
                    p.0 = 0;
                }
            }
            return true;
        }
        // Tekken Tag's pause menu (0x3B7B98): its entries and RESET?
        if let Some(d) = self.roster.ttt.as_deref().filter(|_| fight.pause.is_some() && !ball) {
            // COMMAND LIST (0x3B7F74): each side's list its keys; START or a button closes them, back to the entries
            if let Some(lists) = fight.commands.as_mut() {
                match key {
                    Key::Start | Key::Button(_) | Key::Back => fight.commands = None,
                    _ => lists[player.min(1)].key(d, ttt::command_body(&fight.bout, player.min(1)), key),
                }
                return true;
            }
            if matches!(key, Key::Button(_)) && fight.pause.is_some_and(|(c, _)| ttt::PAUSE_ITEMS.get(c) == Some(&2)) {
                menu::sfx::play(ttt::sound(d, "decide"));
                fight.commands = Some(Default::default());
                return true;
            }
            if ttt::pause_key(d, &ttt::PAUSE_ITEMS, &mut fight.pause, &mut fight.reset, key) {
                if let Some(a) = self.audio.as_mut() {
                    a.duck(false);
                }
                self.soft_reset();
            }
            return true;
        }
        // the command list (0x80078DF8): each human's pad its own list; the pauser's START or a button back to the
        // menu, on CANCEL
        if let (true, Some((c, pauser))) = (fight.command_list, fight.pause.as_mut()) {
            if player == *pauser && matches!(key, Key::Start | Key::Button(_) | Key::Back) {
                menu::sfx::play(menu::sfx::pick());
                fight.command_list = false;
                *c = 0;
            } else if let Some(s) = fight.scrolls.get_mut(player).filter(|_| fight.bout.cpu.get(player).is_some_and(Option::is_none)) {
                let record = fight.bout.game.bodies.get(player).map_or(0, |b| b.model_record);
                if s.key(&self.roster.screens["hud"]["commands"], record, key) {
                    menu::sfx::play(menu::sfx::cursor());
                }
            }
            return true;
        }
        // (online: no pause, the other side's fight goes on; only while the round is fought: Tekken 3's 0x8002B9EC at
        // round state 1, Tekken Tag's 0x36E020 at gp-0x7268 1, not in the call nor after the K.O.)
        let online = self.net.is_some();
        match (&mut fight.pause, key) {
            (None, Key::Back | Key::Start) if online || fight.bout.phase != Phase::Fight => {}
            (None, Key::Back | Key::Start) => {
                menu::sfx::play(menu::sfx::pick());
                fight.pause = Some((0, player));
            }
            (Some(_), Key::Back) => fight.pause = None,
            (Some((c, _)), Key::Up) => {
                menu::sfx::play(menu::sfx::cursor());
                *c = (*c + options - 1) % options;
            }
            (Some((c, _)), Key::Down) => {
                menu::sfx::play(menu::sfx::cursor());
                *c = (*c + 1) % options;
            }
            (Some((c, _)), Key::Start | Key::Button(_)) => {
                menu::sfx::play(menu::sfx::pick());
                let choice = shown.get(*c).copied().unwrap_or(3);
                if choice == 3 {
                    fight.rules = true;
                    return true;
                }
                if choice == 1 {
                    fight.command_list = true;
                    return true;
                }
                fight.pause = None;
                // RESET: the soft reset, to the main menu (0x8005101C with 0x80098A41 = 3)
                if choice == 2 {
                    if let Some(a) = self.audio.as_mut() {
                        a.duck(false);
                    }
                    self.soft_reset();
                }
            }
            _ => {}
        }
        true
    }

    fn draw(&mut self) {
        kumite_game::probe::draw_begin();
        self.debug.frame_tick();
        self.mirror_arena();
        let page_full = self.page_full_screen();
        let held = self.debug.paused || self.game_paused();
        // (TARGET with more than two on the stage: TAG BRAWL, Ball 2 ON 2, Force: the touch pads' button; its markers)
        #[cfg(any(target_arch = "wasm32", target_os = "android"))]
        let multi = self.tag.is_some() || self.fight.as_ref().is_some_and(|f| f.bout.game.fight.coop.is_some()) || self.force_fight();
        let marks = self.target_marks();
        // Tekken Force's stage (its floor's light)
        let force_last = self.force_fight().then(|| self.force.as_ref().and_then(|r| r.stage.as_ref()));
        // ... its final stage (0x800B6C10 set): no backdrop, a black fill over the far floor ([`force_final_floor_z`])
        let force_final = force_last.flatten().is_some_and(|st| st.index == st.data.final_index());
        let Some(r) = self.renderer.as_mut() else { return };
        // (round 28: the app-side draw work before the renderer's "prep", split so the
        // next log names it — draw-poses: swaps, faces, Force models, `animate` (the
        // moving meshes' spin/move writes), Bowl/ending props, select-gpu; draw-camera:
        // the camera match (poses' bone uploads, floor shades, stage view, scenery cut);
        // draw-scene: the sky/statics/models lists, people, flare, backdrop, grass;
        // draw-fx: effect sprites and particles; draw-overlay: the A/B renders once,
        // then the egui HUD build up to the render call, whose own marks take over.
        // The old single "draw" span is the sum of these. No-op unless profiling.)
        r.mark_phase("draw-poses");
        // (paused: the step itself)
        let k = if held { 1.0 } else { self.lag.as_secs_f32() / STEP.as_secs_f32() };
        r.set_motion(self.logic_steps, k);
        // a tag battle's swap: the side shows its other member's GPU model; the win pose: the loser's place the winner's
        // partner's (the old pose put back first, the new one after the swaps: a frame drawn once, a --shot, has both)
        if let (Some(fight), Some(scene)) = (self.fight.as_ref(), self.scene.as_mut()) {
            let posing = fight.bout.game.posing_partner;
            let pose = |scene: &mut Scene, w: Option<usize>| {
                if let Some((m, b)) = w.and_then(|w| scene.models.get_mut(1 - w.min(1)).zip(scene.bench.get_mut(w))) {
                    std::mem::swap(m, b);
                }
            };
            let changed = posing != scene.bench_posing;
            if changed {
                pose(scene, scene.bench_posing);
            }
            if let Some(t) = fight.bout.game.fight.teams.as_ref() {
                for i in 0..2 {
                    if t[i].active != scene.bench_active[i] && i < scene.bench.len() && i < scene.models.len() {
                        std::mem::swap(&mut scene.models[i], &mut scene.bench[i]);
                        scene.bench_active[i] = t[i].active;
                    }
                }
            }
            if changed {
                pose(scene, posing);
                scene.bench_posing = posing;
            }
        }
        // the face animation: the blink and the moving pupils copied into each fighter's texture when they change
        if let (Some(fight), Some(scene)) = (self.fight.as_ref(), self.scene.as_mut()) {
            let g = &fight.bout.game;
            for k in 0..2 {
                let model = match scene.force_models.as_ref() {
                    Some(cache) => cache.get(&(k, g.bodies[k].model_record)),
                    None => scene.models.get(k),
                };
                if let Some(model) = model {
                    let key = std::ptr::addr_of!(*model) as usize;
                    let shown = &mut scene.faces_shown[k];
                    if shown.0 != key {
                        *shown = (key, Default::default());
                    }
                    apply_face(r, model, &g.bodies[k].character.texture, &g.face_data, g.model_id(k), &g.faces[k], &mut shown.1);
                }
            }
        }
        // TAG BRAWL's four faces
        if let (Some(t), Some(scene)) = (self.tag.as_mut(), self.scene.as_ref()) {
            let g = &t.game;
            for (k, model) in scene.models.iter().enumerate().take(4) {
                let key = std::ptr::addr_of!(*model) as usize;
                let shown = &mut t.faces_shown[k];
                if shown.0 != key {
                    *shown = (key, Default::default());
                }
                apply_face(r, model, &g.bodies[k].character.texture, &g.face_data, g.model_id(k), &g.faces[k], &mut shown.1);
            }
        }
        // Force: a GPU model for every actor's body, made when it comes in
        if let (Some(fight), Some(scene)) = (self.fight.as_ref(), self.scene.as_mut()) {
            if let Some(cache) = scene.force_models.as_mut() {
                let g = &fight.bout.game;
                for (k, b) in (0..g.fight.actor_count()).filter_map(|k| g.body_of(k).map(|b| (k, b))) {
                    cache.entry((k, b.model_record)).or_insert_with(|| skinned_body(r, b));
                }
            }
        }
        // Force's blob shadows, shown when the camera allows
        let mut blobs = Vec::new();
        // ---- the 3D fight (or nothing behind the menus)
        if let Some(s) = self.scene.as_mut() {
            s.animate(r);
        }
        // Tekken Bowl: the ball and the pins where they are (gone: folded away under the floor)
        if let (Some(b), Some(s)) = (self.bowl.as_ref(), self.scene.as_mut()) {
            let pins = b.scene.pins();
            let placed = std::iter::once((b.scene.ball(), &b.ball)).chain(b.pins.iter().enumerate().map(|(k, m)| (pins.get(k).copied().flatten(), m)));
            for (at, meshes) in placed {
                let (base, rot) = at.unwrap_or((glam::Vec3::new(0.0, -10.0, 0.0), glam::Mat3::ZERO));
                // (one matrix, not a fresh vertex list per frame: the shader turns the mesh by it)
                let matrix = glam::Mat4::from_translation(base) * glam::Mat4::from_mat3(rot);
                for (i, _) in meshes {
                    if let Some(m) = s.sky.get_mut(*i) {
                        r.spin_mesh(m, matrix);
                    }
                }
            }
        }
        // Tekken Tag's ending: op 25's props where the actors hold them (gone: folded away under the floor), in the
        // sky's place
        if let (Some((run, held)), Some(s)) = (self.ttt_ending.as_ref().and_then(|e| Some((e, e.scene.as_ref()?.props()))), self.scene.as_mut()) {
            for (k, meshes) in &run.props {
                let gone = glam::Mat4::from_cols(glam::Vec4::ZERO, glam::Vec4::ZERO, glam::Vec4::ZERO, glam::Vec4::new(0.0, -10.0, 0.0, 1.0));
                let m = glam::Mat4::from_translation(glam::Vec3::new(0.0, s.sky_base_y, 0.0)) * held.iter().find(|h| h.0 == *k).map_or(gone, |h| h.1);
                // (one matrix, not a fresh vertex list per frame: the shader turns the mesh by it)
                for (i, _) in meshes {
                    if let Some(mesh) = s.sky.get_mut(*i) {
                        r.spin_mesh(mesh, m);
                    }
                }
            }
        }
        // Tekken Tag's select: a GPU model for each 3D character, made when it comes
        // (the profiler's "select-gpu" phase: the first draw's vertex/index buffer
        // + texture upload for a new character — no-op unless profiling)
        if !self.posers.shown.is_empty() {
            r.mark_phase("select-gpu");
            // (round 21: the watchdog names this phase too — the first draw's GPU upload for a
            // new character is a select-stutter suspect, and the scope logs it when it costs 100 ms+)
            kumite_render::watchdog::scope("select-gpu", || {
                for p in &self.posers.shown {
                    self.poser_models.entry(p.record).or_insert_with(|| skinned_character(r, &p.character, p.record, false));
                }
            });
            r.mark_phase("draw-poses");
        }
        r.mark_phase("draw-camera");
        // (the depth nearer than which the arena's people are hidden, in a fight)
        let mut people_cut = None;
        // (the lens flare's blockers, from the poses this draw already computed: its root and head, before the
        // sway — the flare reads the same two points from a fresh pose, so the stashed ones are identical;
        // the fallback below still computes them when no pose was stashed for a fighter)
        let points = |(pose, place): (&[glam::Mat4], glam::Mat4), ch: &kumite_assets::Character| -> Vec<glam::Vec3> {
            let head = ch.nodes.iter().position(|n| n.name == "head").unwrap_or(0);
            [0, head].iter().filter_map(|&k| pose.get(k)).map(|m| place.transform_point3(m.w_axis.truncate())).collect()
        };
        let mut flare_points: Vec<Vec<glam::Vec3>> = Vec::new();
        let (cam, lines) = match (self.fight.as_ref(), self.scene.as_ref()) {
            // Tekken Tag's select: its characters on its camera
            (None, None) if !self.posers.shown.is_empty() => {
                let (Some(d), Some(Screen::Ttt(f))) = (self.roster.ttt.as_deref(), self.screen.as_ref()) else { return };
                let ttt::Page::Select(s) = &f.page else { return };
                for (p, (pose, place)) in self.posers.shown.iter().zip(self.posers.poses(d, s.mode)) {
                    if let Some(model) = self.poser_models.get(&p.record) {
                        self.skin_scratch.skin_from(&p.character, &pose, place);
                        r.update_bones(model, &self.skin_scratch.skin);
                    }
                }
                let (eye, forward, fov_y, light) = ttt::select_camera(d);
                let mut cam = Camera::new(eye, eye + forward, fov_y);
                cam.light = light.and_then(|a| self.stage_lights.get(&a)).and_then(|l| l.0);
                (cam, Vec::new())
            }
            (Some(fight), Some(scene)) => {
                let cutscene = fight.cutscene.as_ref();
                let (game, gpu_models) = match cutscene {
                    Some(cs) => (&cs.scene.game, &cs.models),
                    None => (&fight.bout.game, &scene.models),
                };
                // Tekken Tag's ranking (screen 7) over the arena: the fighters gone, its own orbit
                let ranking = match (self.roster.ttt.as_deref(), self.screen.as_ref()) {
                    (Some(d), Some(Screen::Ttt(f))) if matches!(f.page, ttt::Page::NameEntry { .. } | ttt::Page::Records { attract: true, .. }) => ttt::ranking_view(d, f.frame),
                    _ => None,
                };
                for (i, model) in gpu_models.iter().enumerate() {
                    let (mut pose, mut place) = game.pose(i);
                    if cutscene.is_none() {
                        flare_points.push(points((&pose, place), &game.bodies[i].character));
                    }
                    fight.sway(i, &mut pose, place);
                    if !game.visible[i] || ranking.is_some() {
                        // not drawn (the win pose shows the winner only, the loser shot the loser)
                        place = glam::Mat4::from_scale(glam::Vec3::ZERO);
                    }
                    self.skin_scratch.skin_from(&game.bodies[i].character, &pose, place);
                    r.update_bones(model, &self.skin_scratch.skin);
                }
                // Force: the player, the target and the other soldier (hidden out of play, blinking dying)
                if let (Some(cache), None) = (scene.force_models.as_ref(), cutscene) {
                    let st = self.force.as_ref().and_then(|f| f.stage.as_ref());
                    let shown = |pos: usize| st.is_none_or(|s| (0..s.slots.len()).any(|k| s.slot_actor(k) == pos && s.visible(k)) || s.boss_phase && pos == 1);
                    // (a player down lies out of play, still drawn; a place nobody plays is not)
                    let players = game.players();
                    for k in 0..game.fight.actor_count() {
                        let out = game.fight.actor(k).is_none_or(|f| f.inactive);
                        let (Some(body), Some((pose, mut place))) = (game.body_of(k), game.pose_actor(k)) else { continue };
                        let foe = !kumite_sim::Fight::is_player(k);
                        if (foe && (out || !shown(k))) || (out && !players.contains(&k)) {
                            place = glam::Mat4::from_scale(glam::Vec3::ZERO);
                        }
                        if let Some(model) = cache.get(&(k, body.model_record)) {
                            self.skin_scratch.skin_from(&body.character, &pose, place);
                            r.update_bones(model, &self.skin_scratch.skin);
                        }
                        // the blob under each one drawn (bone slots 14 and 17, the feet; 2, the head)
                        if let (Some(colour), false) = (scene.blob, place.x_axis.length() == 0.0) {
                            let ch = &body.character;
                            let at = |name: &str| {
                                let node = ch.nodes.iter().position(|n| n.name == name)?;
                                let p = place.transform_point3(pose[node].w_axis.truncate()) * kumite_game::UNITS;
                                Some([p.x.round() as i32, -p.y.round() as i32, -p.z.round() as i32])
                            };
                            let lying = game.fight.actor(k).is_some_and(|f| f.current_move(&game.fight.data).posture.raw & 0x204 != 0);
                            if let (Some(a), Some(b), Some(h)) = (at("foot_A"), at("foot_B"), at("head")) {
                                blobs.extend(blobshadow::blob(a, b, h, lying, colour));
                            }
                        }
                    }
                }
                // the game's fight camera (kumite_sim::camera), stepped with the fight, plus the move's screen shake;
                // or the debug orbit camera
                let mut view = ranking.unwrap_or(game.camera.view);
                view.pitch += self.vfx.as_ref().map_or(0, |v| v.shake_pitch()) as i64;
                let (eye, forward, fov_y) = kumite_game::view_camera(&view);
                let mut cam = match self.debug.free_cam {
                    Some(fc) => {
                        let f = &game.fight.fighters;
                        let target = (f[0].root() + f[1].root()) / (2.0 * kumite_game::UNITS) + glam::Vec3::Y * 1.0 + fc.pan;
                        let dir = glam::Vec3::new(fc.yaw.sin() * fc.pitch.cos(), fc.pitch.sin(), fc.yaw.cos() * fc.pitch.cos());
                        Camera::new(target + dir * fc.distance, target, fov_y)
                    }
                    None => match cutscene {
                        // the scene's scripted camera
                        Some(cs) => {
                            let (e, t) = cs.scene.camera();
                            Camera::new(e, t, fov_y)
                        }
                        None => Camera { roll: view.roll as f32 * std::f32::consts::TAU / 4096.0, ..Camera::new(eye, eye + forward, fov_y) },
                    },
                };
                // Tekken 3's PS1 projects about x 192 (OFX, read in PCSX-Redux) of the 368 it shows: 8 pixels right
                if game.camera.data().director.is_none() {
                    cam.x_shift = 8.0 / 184.0;
                }
                // the stage around what the camera frames: the fighters as shown (the replay's)
                // (the ranking's: both at 0, 0x3B77B8)
                let shown = |i: usize| match ranking {
                    Some(_) => glam::Vec3::ZERO,
                    None => game.display.map_or(game.fight.fighters[i].root(), |d| d[i].root),
                };
                stage_view(&mut cam, scene, [shown(0), shown(1)].map(|p| p / kumite_game::UNITS), self.debug.free_cam.is_some());
                if force_final {
                    cam.floor_clip = Some([-1e6, 1e6, -(force_final_floor_z(&view) as f32) / kumite_game::UNITS, 1e6]);
                }
                // the floor: its vertices' colours as the game works them out each frame, on the game's camera
                cam.floor_shades = scene.floor_shading.as_ref().map(|l| {
                    let u = kumite_game::UNITS;
                    let xz = |p: glam::Vec3| [p.x.round() as i32, -p.z.round() as i32];
                    let depth = |x: i32, z: i32| ((glam::Vec3::new(x as f32, 0.0, -z as f32) / u - eye).dot(forward) * u).round() as i32;
                    let ogre = game.fight.fighters.iter().any(|f| f.character == Some(20));
                    let force = force_last.map(|last| last.is_some_and(|st| st.index == st.data.final_index()));
                    let (centre, shades) = kumite_game::floor::shades(l, [xz(shown(0)), xz(shown(1))], xz(eye * u), depth, ogre && force.is_none(), fight.bout.decided(), force);
                    kumite_render::FloorShades { centre: [centre[0] as f32 / u, -centre[1] as f32 / u], tile: l.tile as f32 / u, shades }
                });
                // Tekken Tag's fight: nothing of the arena's scenery stands before the fighters (its z guard)
                if scene.z_guard && cutscene.is_none() {
                    cam.scenery_cut = kumite_game::scenery_cut(cam.eye, cam.target - cam.eye, [shown(0), shown(1)].map(|p| p / kumite_game::UNITS));
                }
                // ... nor of its people (gp-0x6128: every arena)
                if cutscene.is_none() {
                    let forward = (cam.target - cam.eye).normalize_or_zero();
                    people_cut = Some((cam.eye, forward, kumite_game::people_cut(cam.eye, forward, [shown(0), shown(1)].map(|p| p / kumite_game::UNITS))));
                }
                // the hit light on the fighters (the scene has none)
                if cutscene.is_none() {
                    cam.hit_light = self.vfx.as_ref().and_then(|v| v.hit_light()).map(|(c, k, p)| (c.map(|x| x * k), p));
                }
                (cam, self.debug.lines(game))
            }
            // TAG BRAWL: the four fighters on the fight camera
            (None, Some(scene)) if self.tag.is_some() => {
                let Some(t) = self.tag.as_ref() else { return };
                let game = &t.game;
                for (i, model) in scene.models.iter().enumerate().take(4) {
                    let (mut pose, mut place) = game.pose(i);
                    flare_points.push(points((&pose, place), &game.bodies[i].character));
                    t.sway(i, &mut pose, place);
                    if !game.visible[i] {
                        place = glam::Mat4::from_scale(glam::Vec3::ZERO);
                    }
                    self.skin_scratch.skin_from(&game.bodies[i].character, &pose, place);
                    r.update_bones(model, &self.skin_scratch.skin);
                }
                let mut view = game.camera.view;
                view.pitch += self.vfx.as_ref().map_or(0, |v| v.shake_pitch()) as i64;
                let (eye, forward, fov_y) = kumite_game::view_camera(&view);
                let actors = &game.melee.actors;
                let mid = actors.iter().map(|f| f.root()).sum::<glam::Vec3>() / (actors.len() as f32 * kumite_game::UNITS);
                let mut cam = match self.debug.free_cam {
                    Some(fc) => {
                        let target = mid + glam::Vec3::Y * 1.0 + fc.pan;
                        let dir = glam::Vec3::new(fc.yaw.sin() * fc.pitch.cos(), fc.pitch.sin(), fc.yaw.cos() * fc.pitch.cos());
                        Camera::new(target + dir * fc.distance, target, fov_y)
                    }
                    None => Camera::new(eye, eye + forward, fov_y),
                };
                // the stage around what the camera frames (its two framing points, as a fight's two fighters)
                stage_view(&mut cam, scene, game.framing_points().map(|p| p / kumite_game::UNITS), self.debug.free_cam.is_some());
                // Tekken Tag: nothing of the arena's scenery before the nearest of the four (its z guard)
                if scene.z_guard {
                    let root = |i: usize| actors[i].root() / kumite_game::UNITS;
                    let cut = |a: usize, b: usize| kumite_game::scenery_cut(cam.eye, cam.target - cam.eye, [root(a), root(b)]);
                    cam.scenery_cut = cut(0, 1).min(cut(2, 3));
                }
                cam.hit_light = self.vfx.as_ref().and_then(|v| v.hit_light()).map(|(c, k, p)| (c.map(|x| x * k), p));
                (cam, Vec::new())
            }
            // Tekken Tag's ending: its two slots on its camera path
            (None, Some(scene)) if self.ttt_ending.as_ref().is_some_and(|e| e.scene.is_some()) => {
                let Some(run) = self.ttt_ending.as_mut() else { return };
                let Some(s) = run.scene.as_ref() else { return };
                run.marks.resize(s.characters.len(), false);
                for k in 0..2 {
                    if let Some((m, pose, place)) = s.pose(k) {
                        if let (Some(model), Some(ch)) = (run.models.get(m), s.characters.get(m)) {
                            self.skin_scratch.skin_from(ch, &pose, place);
                            r.update_bones(model, &self.skin_scratch.skin);
                            // (light 2 turned to the face near the eye, 0x353448)
                            let more = scene.light.and_then(|l| Some((l.toward, l.more?[1])));
                            r.set_fill(model, more.and_then(|(t, (c2, t2))| s.fill(k, t, (t2, c2), &self.scene_lights.1)));
                            // (op 12: the slot's texture channel frame, Jin's mark: below)
                            if let (Some([x, y, w, h, sx, sy]), Some(shown)) = (ch.mark, run.marks.get_mut(m)) {
                                if *shown != s.marks[k] {
                                    copy_texels(r, model, &ch.texture, if s.marks[k] { [sx, sy] } else { [x, y] }, [x, y, w, h]);
                                    *shown = s.marks[k];
                                }
                            }
                        }
                    }
                }
                let (e, t, fov_y) = s.camera();
                let mut cam = Camera::new(e, t, fov_y);
                cam.sky = glam::Mat4::from_translation(glam::Vec3::new(0.0, -scene.sky_base_y, 0.0));
                cam.sky_y_scale = scene.sky_y_scale;
                cam.sky_first = scene.sky_first;
                cam.sky_cull = !scene.sky_model || scene.sky_cull;
                cam.sky_depth = scene.sky_model;
                cam.sky_scene = scene.sky_model && !scene.sky_floor_depth;
                cam.background = Some(scene.background);
                scene_lighting(&mut cam, scene);
                // op 10's effect and op 16's beam light the actors too (0x3531F0 from 0x3A2BC0 / 0x3A8C50; PCSX2's
                // ending 28: Jin red in his lightning)
                cam.hit_light = self.vfx.as_ref().and_then(|v| v.hit_light()).map(|(c, k, p)| (c.map(|x| x * k), p));
                (cam, Vec::new())
            }
            // the attract embu: its two slots on the scripted camera
            (None, Some(scene)) if self.embu.is_some() => {
                let Some(run) = self.embu.as_ref() else { return };
                for s in 0..2 {
                    if let (Some((pose, place)), Some(model)) = (run.scene.pose(s), run.models[s].get(&run.scene.models[s])) {
                        let ch = &run.scene.characters[&run.scene.models[s]];
                        self.skin_scratch.skin_from(ch, &pose, place);
                        r.update_bones(model, &self.skin_scratch.skin);
                    }
                }
                let fov_y = kumite_game::view_camera(&kumite_sim::camera::View { h: 500, ..Default::default() }).2;
                let (e, t) = run.scene.camera();
                let mut cam = Camera::new(e, t, fov_y);
                cam.sky = glam::Mat4::from_translation(glam::Vec3::new(0.0, -scene.sky_base_y, 0.0));
                cam.sky_y_scale = scene.sky_y_scale;
                cam.sky_first = scene.sky_first;
                // (an arcade stage's model: both sides of its faces)
                cam.sky_cull = !scene.sky_model || scene.sky_cull;
                cam.sky_depth = scene.sky_model;
                cam.sky_scene = scene.sky_model && !scene.sky_floor_depth;
                cam.background = Some(scene.background);
                scene_lighting(&mut cam, scene);
                (cam, Vec::new())
            }
            // Tekken Bowl: its bowler, the hall's model as it stands (not following anyone), its camera
            (None, Some(scene)) if self.bowl.is_some() => {
                let Some(run) = self.bowl.as_ref() else { return };
                if let (Some((ch, pose, place)), Some(model)) = (run.scene.pose(), run.models.get(run.scene.bowl.current)) {
                    self.skin_scratch.skin_from(ch, &pose, place);
                    r.update_bones(model, &self.skin_scratch.skin);
                }
                if let (Some((ch, pose, place)), Some(Some(model))) = (run.scene.partner_pose(), run.partners.get(run.scene.bowl.current)) {
                    self.skin_scratch.skin_from(ch, &pose, place);
                    r.update_bones(model, &self.skin_scratch.skin);
                }
                // (the PS2's projection 0x4334C0 in the Bowl, read in PCSX2: 768.75 a unit across, a fight's)
                let fov_y = kumite_game::view_camera(&kumite_sim::camera::View { h: 442, ..Default::default() }).2;
                let (e, t) = run.scene.camera();
                // (or the debug orbit camera about its target)
                let mut cam = match self.debug.free_cam {
                    Some(fc) => {
                        let dir = glam::Vec3::new(fc.yaw.sin() * fc.pitch.cos(), fc.pitch.sin(), fc.yaw.cos() * fc.pitch.cos());
                        Camera::new(t + fc.pan + dir * fc.distance, t + fc.pan, fov_y)
                    }
                    None => Camera::new(e, t, fov_y),
                };
                (cam.sky_y_scale, cam.sky_cull, cam.sky_depth, cam.background) = (1.0, false, true, Some(scene.background));
                // in the throw the hall's scenery has a z guard of 2 x 7000 / z(7000) on 0x433440's projection
                // (0x341EEC), which its own (0x433480's z) meets 5297 mm from the eye: the light cones before the lane
                // are not drawn
                cam.scenery_cut = if run.scene.bowl.throwing() { 5.297 } else { 0.0 };
                scene_lighting(&mut cam, scene);
                (cam, Vec::new())
            }
            // the records screen: the stage alone, the eye circling its centre
            (None, Some(scene)) if matches!(self.screen, Some(Screen::Records(_))) => {
                let Some(Screen::Records(rs)) = self.screen.as_ref() else { unreachable!() };
                let (e, t) = rs.eye();
                let to_m = |p: [f32; 3]| glam::Vec3::new(p[0], -p[1], -p[2]) / kumite_game::UNITS;
                let fov_y = kumite_game::view_camera(&kumite_sim::camera::View { h: 500, ..Default::default() }).2;
                let mut cam = Camera::new(to_m(e), to_m(t), fov_y);
                cam.sky = glam::Mat4::from_translation(glam::Vec3::new(0.0, -scene.sky_base_y, 0.0));
                cam.sky_y_scale = scene.sky_y_scale;
                cam.sky_first = scene.sky_first;
                // (an arcade stage's model: both sides of its faces)
                cam.sky_cull = !scene.sky_model || scene.sky_cull;
                cam.sky_depth = scene.sky_model;
                cam.sky_scene = scene.sky_model && !scene.sky_floor_depth;
                cam.background = Some(scene.background);
                (cam, Vec::new())
            }
            _ => (Camera::new(glam::Vec3::Z, glam::Vec3::ZERO, 0.8), Vec::new()),
        };
        r.mark_phase("draw-scene");
        // (round 30: draw-scene was 14-29 ms on stages 0-arcade/3/10/13 and ~0 on
        // half the stages, with no sub-marks — split every piece of it. The
        // scene-* spans sum to the old draw-scene total. Sub-marks only while
        // profiling, so a normal frame pays one boolean read; the watchdog phase
        // stays "draw-scene" either way.)
        let scene_profiling = r.profiling();
        if scene_profiling {
            r.mark_phase("scene-place");
        }
        // Tekken Tag's 3D: square pixels on the PS2's 640 x 448 (0x38DA28: x and y both H x 1.25), shown 4:3 (fitted to
        // two EMBU shots in PCSX2)
        let mut cam = cam;
        if self.roster.ttt.is_some() {
            cam.y_stretch = 480.0 / 448.0;
        }
        // the HUD's depth: 1 m behind the farther fighter (0x3C0098)
        let forward = (cam.target - cam.eye).normalize_or_zero();
        let hud = self.fight.as_ref().map(|f| &f.bout.game).map(|g| {
            let root = |i: usize| g.display.map_or(g.fight.fighters[i].root(), |d| d[i].root) / kumite_game::UNITS;
            (cam.eye, forward, (root(0) - cam.eye).dot(forward).max((root(1) - cam.eye).dot(forward)) + 1.0)
        });
        let mut people_stats = PlacePeopleStats::default();
        if let Some(s) = self.scene.as_mut() {
            s.arena = glam::Vec3::new(cam.sky.w_axis.x, 0.0, cam.sky.w_axis.z);
            s.eye = cam.eye - s.arena;
            s.view_proj = cam.projection(r.aspect()) * cam.view() * glam::Mat4::from_translation(s.arena);
            people_stats = s.place_people(r, s.arena, hud, people_cut);
        }
        if scene_profiling {
            r.mark_phase("scene-lists");
        }
        let (sky, statics, models): (kumite_render::MeshList<'_, kumite_render::StaticMesh>, kumite_render::MeshList<'_, kumite_render::StaticMesh>, FrameModelList<'_>) =
            match (&self.scene, &self.fight) {
                (None, None) => (kumite_render::MeshList::slice(&[]), kumite_render::MeshList::slice(&[]), FrameModelList::select(&self.posers.shown, &self.poser_models)),
                (Some(s), None) if matches!(self.screen, Some(Screen::Records(_))) => frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::empty()),
                (Some(s), None) if self.tag.is_some() => frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::direct(&s.models)),
                (Some(s), None) if self.ttt_ending.as_ref().is_some_and(|e| e.scene.is_some()) => {
                    let Some((run, scene)) = self.ttt_ending.as_ref().and_then(|e| Some((e, e.scene.as_ref()?))) else { return };
                    let shown = std::array::from_fn(|k| scene.pose(k).and_then(|p| run.models.get(p.0)));
                    frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::pair(shown))
                }
                (Some(s), None) if self.bowl.is_some() => {
                    let Some(run) = self.bowl.as_ref() else { return };
                    let k = run.scene.bowl.current;
                    let mate = run.scene.partner_pose().and(run.partners.get(k)).and_then(Option::as_ref);
                    frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::pair([run.models.get(k), mate]))
                }
                (Some(s), None) if self.embu.is_some() => {
                    let Some(run) = self.embu.as_ref() else { return };
                    let shown = std::array::from_fn(|k| run.scene.pose(k).and_then(|_| run.models[k].get(&run.scene.models[k])));
                    frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::pair(shown))
                }
                (Some(s), Some(f)) => match &f.cutscene {
                    Some(cs) if cs.scene.stage_visible => frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::direct(&cs.models)),
                    Some(cs) => frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Hidden, FrameModelList::direct(&cs.models)),
                    None if s.force_models.is_some() => {
                        let g = &f.bout.game;
                        let Some(cache) = s.force_models.as_ref() else { return };
                        frame_mesh_lists(&s.sky, &s.statics, if force_final { StageMeshVisibility::StaticsOnly } else { StageMeshVisibility::Full }, FrameModelList::force(g, cache))
                    }
                    None => frame_mesh_lists(&s.sky, &s.statics, StageMeshVisibility::Full, FrameModelList::direct(&s.models)),
                },
                _ => (kumite_render::MeshList::slice(&[]), kumite_render::MeshList::slice(&[]), FrameModelList::empty()),
            };
        if scene_profiling {
            r.mark_phase("scene-strips");
        }
        // (round 14: the batching pixel A/B — read the flags before `batched` borrows
        // the scene, so the done flag can be set after the frame below)
        let (ab_armed, ab_done) = self.scene.as_ref().map(|s| (s.batch_ab, s.batch_ab_done)).unwrap_or((false, false));
        let batched = self.scene.as_ref().and_then(|s| s.batched.as_ref());
        // (round 25: the strips list is built once at stage load and cached on the scene —
        // it depends only on the meshes' blend/late flags, fixed at stage load — so the
        // frame no longer rebuilds it from 5616 meshes. The frame passes a subset when
        // the cutscene hides the stage (empty) or Force's final hides the sky (the statics
        // part is a prefix of the cached list, chains 1-2 before the sky's chains 3-5).)
        let strips: &[(usize, bool, usize)] = match self.scene.as_ref() {
            Some(_) if statics.is_empty() => &[],
            Some(s) if sky.is_empty() => &s.strips[..s.strips_statics],
            Some(s) => &s.strips,
            None => &[],
        };
        if scene_profiling {
            r.mark_phase("scene-people");
        }
        // the arena's background characters wherever it is drawn
        let models_before_people = if scene_profiling { models.iter().count() } else { 0 };
        let models = match (self.scene.as_ref(), statics.is_empty()) {
            (Some(s), false) => models.with_people(&s.people),
            _ => models,
        };
        let models_after_people = if scene_profiling { models.iter().count() } else { 0 };
        let model_view = kumite_render::ModelListView::new(move || models.iter());
        if scene_profiling {
            r.mark_phase("scene-flare");
        }
        // ... and its lens flare, dimmed by the fighters before the sun
        // (player +0x590 and +0x11A0: the world places of its skeleton's nodes 0 and 5, the root and the head, measured
        // in PCSX2; node k's block is +0xDB0 + 0xC0 k, its place at +0x30)
        let flare = self.scene.as_ref().filter(|_| !statics.is_empty()).and_then(|s| s.flare.as_ref()).map_or_else(Vec::new, |f| {
            let blockers: Vec<glam::Vec3> = match (self.fight.as_ref(), self.tag.as_ref()) {
                (Some(fight), _) => {
                    let g = &fight.bout.game;
                    (0..g.bodies.len().min(2))
                        .filter(|&i| g.visible[i])
                        .flat_map(|i| match flare_points.get(i) {
                            Some(p) => p.clone(),
                            None => {
                                let (pose, place) = g.pose(i);
                                points((&pose, place), &g.bodies[i].character)
                            }
                        })
                        .collect()
                }
                (None, Some(t)) => {
                    let g = &t.game;
                    (0..g.bodies.len().min(4))
                        .filter(|&i| g.visible[i])
                        .flat_map(|i| match flare_points.get(i) {
                            Some(p) => p.clone(),
                            None => {
                                let (pose, place) = g.pose(i);
                                points((&pose, place), &g.bodies[i].character)
                            }
                        })
                        .collect()
                }
                _ => vec![],
            };
            let proj = cam.projection(r.aspect());
            // (the sun in the arena's axes, the arena where it follows the fighters)
            let arena = glam::Vec3::new(cam.sky.w_axis.x, 0.0, cam.sky.w_axis.z);
            let blockers: Vec<glam::Vec3> = blockers.iter().map(|b| *b - arena).collect();
            f.quads(proj * cam.view() * glam::Mat4::from_translation(arena), r.aspect(), cam.eye - arena, &blockers)
        });
        if scene_profiling {
            r.mark_phase("scene-negative");
        }
        // Tekken Tag's ending: op 24's negative over the scene
        r.negative = self
            .ttt_ending
            .as_ref()
            .and_then(|e| e.scene.as_ref())
            .filter(|s| !s.done)
            .and_then(|s| s.overlays().into_iter().find_map(|o| if let kumite_game::ending::Overlay::Negative(c) = o { Some(c.map(|v| v as f32 / 255.0)) } else { None }));
        if scene_profiling {
            r.mark_phase("scene-backdrop");
        }
        // an arcade stage's sky, behind everything
        r.backdrop = self.scene.as_ref().filter(|_| !sky.is_empty()).map_or_else(Vec::new, |s| sky_backdrop(&cam, s));
        if scene_profiling {
            r.mark_phase("scene-grass");
        }
        // Eddy's grass: its lattice over the floor's window
        if let (Some(l), Some(m)) = (cam.floor_levels, self.scene.as_ref().and_then(|s| s.objects.as_ref())) {
            cam.grass = m.grass(l.centre, l.cell, l.window).filter(|g| !g.2.is_empty()).map(|(first, size, corners)| {
                let mut moves = [[0.0; 4]; kumite_render::GRASS];
                for (m, c) in moves.iter_mut().zip(&corners) {
                    *m = *c;
                }
                let row = (l.window[0].max(1.0) as u32).min(16) + 1;
                kumite_render::Grass { first, cell: l.cell, row, rows: corners.len() as u32 / row, size, moves }
            });
        }
        r.mark_phase("draw-fx");
        // (round 30: the draw-scene counts, once a second while profiling — what
        // each sub-phase handled, by mode, so a 29 ms scene-place on stage 0
        // arcade vs 2 ms in Tag Brawl can be read against the counts. After the
        // draw-fx mark, so counting itself is not inside the scene total.)
        if scene_profiling {
            let mode = if self.tag.is_some() {
                "tag"
            } else if self.bowl.is_some() {
                "bowl"
            } else if self.ttt_ending.as_ref().is_some_and(|e| e.scene.is_some()) {
                "ending"
            } else if self.embu.is_some() {
                "embu"
            } else if matches!(self.screen, Some(Screen::Records(_))) {
                "records"
            } else if self.fight.as_ref().is_some_and(|f| f.cutscene.is_some()) {
                "cutscene"
            } else if self.fight.is_some() {
                "fight"
            } else if !self.posers.shown.is_empty() {
                "select"
            } else {
                "other"
            };
            let counts = &mut self.scene_counts;
            let now = Instant::now();
            let flush = counts.frames > 0 && (counts.mode != mode || counts.since.is_some_and(|t| now.duration_since(t) >= Duration::from_secs(1)));
            if flush {
                let n = counts.frames.max(1) as f64;
                log::info!(
                    "draw-scene counts {} per frame over {} frames: sky {:.1}, statics {:.1}, models {:.1}, strips {:.1}, people {:.1}, flare quads {:.1}, backdrop {:.1}, grass corners {:.1}",
                    counts.mode,
                    counts.frames,
                    counts.sky as f64 / n,
                    counts.statics as f64 / n,
                    counts.models as f64 / n,
                    counts.strips as f64 / n,
                    counts.people as f64 / n,
                    counts.flare as f64 / n,
                    counts.backdrop as f64 / n,
                    counts.grass as f64 / n,
                );
                log::info!(
                    "draw-people counts {} per frame over {} frames: total {:.1}, no-walker-body {:.1}, hidden {:.1}, no-clip {:.1}, posed {:.1} (skipped {:.1}, queued {:.1}, direct {:.1})",
                    counts.mode,
                    counts.frames,
                    counts.people_total as f64 / n,
                    counts.people_no_walker_body as f64 / n,
                    counts.people_hidden as f64 / n,
                    counts.people_no_clip as f64 / n,
                    counts.people_posed as f64 / n,
                    counts.people_skipped as f64 / n,
                    counts.people_queued as f64 / n,
                    counts.people_direct as f64 / n,
                );
                // (round 35: retained-scratch growth — steady state grown 0)
                log::info!(
                    "pose-scratch {} over {} frames: people cap {}, people grown {}, draw-skin cap {}, draw-skin grown {}",
                    counts.mode,
                    counts.frames,
                    people_stats.scratch_cap,
                    counts.people_scratch_grew,
                    self.skin_scratch.skin.capacity(),
                    self.skin_scratch.take_grew(),
                );
                *counts = DrawSceneCounts::default();
            }
            if counts.frames == 0 {
                counts.since = Some(now);
                counts.mode = mode;
            }
            counts.frames += 1;
            counts.sky += sky.len() as u64;
            counts.statics += statics.len() as u64;
            counts.models += models_before_people as u64;
            counts.strips += strips.len() as u64;
            counts.people += models_after_people.saturating_sub(models_before_people) as u64;
            counts.people_total += people_stats.total;
            counts.people_no_walker_body += people_stats.no_walker_body;
            counts.people_hidden += people_stats.hidden;
            counts.people_no_clip += people_stats.no_clip;
            counts.people_posed += people_stats.posed;
            counts.people_skipped += people_stats.skipped;
            counts.people_queued += people_stats.queued;
            counts.people_direct += people_stats.direct;
            counts.people_scratch_grew += people_stats.scratch_grew as u64;
            counts.flare += flare.len() as u64;
            counts.backdrop += r.backdrop.len() as u64;
            counts.grass += cam.grass.map_or(0, |g| u64::from(g.rows) * u64::from(g.row));
        }
        // effect sprites, as quads facing the camera
        let (mut p_alpha, mut p_add, mut soft_alpha, mut soft_add, mut sheets) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if let (Some(v), true) =
            (self.vfx.as_ref(), self.fight.is_some() || self.embu.is_some() || self.tag.is_some() || self.bowl.is_some() || self.ttt_ending.as_ref().is_some_and(|e| e.scene.is_some()))
        {
            // (Tekken Tag's dust: blended at its texture's alpha, as the arenas' soft particles)
            let (atlas, mut others): (Vec<_>, Vec<_>) = v.sprites().into_iter().partition(|s| s.sheet == 0);
            effect_quads(&atlas, v.atlas(), &cam, &mut p_alpha, &mut p_add, &mut soft_alpha);
            // (Tekken Tag's characters' own sheets, filtered as the PS2 does; Tekken 2's sparks' as the PS1's cells)
            let smooth = self.roster.ttt.is_some();
            others.sort_by_key(|s| s.sheet);
            let mut ids: Vec<usize> = others.iter().map(|s| s.sheet).chain(v.ribbons.iter().map(|b| b.sheet)).collect();
            ids.sort_unstable();
            ids.dedup();
            for id in ids {
                let Some((file, cols, rows)) = v.data.as_ref().and_then(|d| d.sheets.get(id.wrapping_sub(1))) else { continue };
                let root = &self.assets.root;
                let Some(t) = self.effect_sheets.entry(file.clone()).or_insert_with(|| effect_atlas(r, &root.join("pictures/effects").join(file), smooth)).clone() else { continue };
                let (mut a, mut b) = (Vec::new(), Vec::new());
                let group: Vec<_> = others.iter().filter(|s| s.sheet == id).copied().collect();
                // (Tekken 3's half-blended gas on Tekken 3's sheet: at its colour's alpha, a half)
                let mut half = Vec::new();
                effect_quads(&group, (*cols, *rows), &cam, &mut half, &mut b, &mut a);
                a.extend(half);
                ribbon_quads(v.ribbons.iter().filter(|b| b.sheet == id), (*cols, *rows), &cam, &mut b);
                sheets.push((t, a, b));
            }
            // (the arena's weather where its stage is drawn)
            // (0x346830 / 0x345A00: none nearer the eye than the farther fighter, player +0x620)
            if let Some(w) = self.scene.as_ref().filter(|_| !statics.is_empty()).and_then(|s| s.weather.as_ref()) {
                let forward = (cam.target - cam.eye).normalize_or_zero();
                let ending = self.ttt_ending.as_ref().and_then(|e| e.scene.as_ref()).filter(|s| s.particles_cut());
                let roots: Vec<glam::Vec3> = match (self.fight.as_ref(), self.tag.as_ref(), ending) {
                    (Some(fight), _, _) => fight.bout.game.fight.fighters.iter().map(|a| a.root()).collect(),
                    (None, Some(t), _) => t.game.melee.actors.iter().map(|a| a.root()).collect(),
                    (None, None, Some(s)) => (0..2).filter_map(|k| s.root(k)).map(|p| p * kumite_game::UNITS).collect(),
                    _ => vec![],
                };
                let far = roots.iter().map(|p| (*p / kumite_game::UNITS - cam.eye).dot(forward)).fold(f32::MIN, f32::max);
                // (drawn with the arena where it follows the fighters: 0x346A24's arena view)
                let arena = glam::Vec3::new(cam.sky.w_axis.x, 0.0, cam.sky.w_axis.z);
                let moved = w.sprites().into_iter().map(|s| kumite_game::vfx::Sprite { pos: s.pos + arena, ..s });
                let mut behind: Vec<_> = moved.filter(|s| (s.pos - cam.eye).dot(forward) >= far).collect();
                // (the snow: its own VU1 program, in front of the fighters too)
                behind.extend(w.snow(cam.eye, forward));
                effect_quads(&behind, v.atlas(), &cam, &mut soft_alpha, &mut soft_add, &mut Vec::new());
            }
        }
        // the projection the renderer uses, for texts at 3D positions
        {
            let proj = cam.projection(r.aspect());
            let view = cam.view();
            self.hud.view_proj = Some(proj * view);
        }
        if self.debug.no_shadows {
            (cam.shadow, blobs) = (None, Vec::new());
        }
        if !blobs.is_empty() && shadows_shown(&cam) {
            r.set_blob_shadows(blobs);
        }
        let (mut flat_alpha, mut flat_add) = (Vec::new(), Vec::new());
        // (in a replay, the ball as it was)
        let ball = self.fight.as_ref().and_then(|f| if f.bout.game.display.is_some() { f.bout.game.display_ball.as_ref() } else { f.bout.game.fight.ball.as_ref() });
        if let (Some(b), Some(data)) = (ball, self.roster.ball.as_deref()) {
            // its shadow in the stage's shadow colour (the beach's: black)
            let shade = self.scene.as_ref().and_then(|s| s.shadow).map(|s| s.colour);
            let frame = self.fight.as_ref().map_or(0, |f| f.bout.game.fight.frame);
            ballview::draw(b, data, &self.roster.ball_hud["court_lines"], &cam, frame, shade, &mut flat_alpha, &mut flat_add);
        }
        let effects_tex = self.scene.as_ref().and_then(|s| s.effects.clone());
        let particles = effects_tex.as_deref().map(|texture| kumite_render::Particles {
            texture,
            alpha: &p_alpha,
            additive: &p_add,
            flat_alpha: &flat_alpha,
            flat_add: &flat_add,
            soft_alpha: &soft_alpha,
            soft_add: &soft_add,
            sheets: &sheets,
        });
        let t = Instant::now();
        let size = r.size();
        // what the replays' list asked for (a click), and the video's options and panel
        let mut browser_action = None;
        #[cfg(not(target_arch = "wasm32"))]
        let (mut dialog_action, mut status_action) = (None, None);
        // Android: the on-screen pad over it all (or its editor, the panel's changes to it); the Game data and Touch
        // controls buttons on the title and the main menu, Touch controls in a fight's pause; TAG with Tekken Tag
        #[cfg(target_arch = "wasm32")]
        gamepad::show_target(multi);
        #[cfg(target_os = "android")]
        if let Some(g) = self.gamepads.as_mut() {
            g.touch.tag = self.roster.ttt.is_some();
            g.touch.target = multi;
        }
        #[cfg(target_os = "android")]
        let mut touch = self.gamepads.as_ref().map(|g| g.touch.clone()).filter(|t| t.shown || t.edit.is_some());
        // (round 22, Job 0: a tap on the LOG button toggles the diagnostic log's menu)
        #[cfg(target_os = "android")]
        if self.gamepads.as_mut().map(|g| g.touch.take_log_tap()).unwrap_or(false) {
            self.log_menu_open = !self.log_menu_open;
        }
        // (Tekken Tag Tournament's title and main menu too: the way back to the MAIN GAME row)
        let at_title = match &self.screen {
            Some(Screen::Title { .. } | Screen::Menu(_)) => true,
            Some(Screen::Ttt(f)) => matches!(f.page, ttt::Page::Title | ttt::Page::Menu { .. }),
            _ => false,
        };
        // desktops and browsers: the Game data button on the title and the main menu
        #[cfg(not(target_os = "android"))]
        let mut game_data = false;
        #[cfg(target_os = "android")]
        let in_pause = self.fight.as_ref().is_some_and(|f| f.pause.is_some()) || self.tag.as_ref().is_some_and(|t| t.pause.is_some());
        #[cfg(target_os = "android")]
        let (mut top, mut panel, mut chosen_size) = (None, None, None);
        r.mark_phase("draw-overlay");
        // (round 14: the batching pixel A/B — when the stage asked for it and it has not
        // run yet, render this frame twice (per-mesh, then batched) and log the pixel
        // diff, before the normal frame below. Round 18: one attempt per stage, whatever
        // the outcome — a failed capture used to leave it armed and re-render twice every
        // frame — and the result is shown on screen, so the user can report it. The
        // profiler's frame holds three renders instead of one, acceptable for a debug
        // run; batching on is now what arms it, the file is only an extra trigger.)
        let mut ab_ran = false;
        let mut ab_msg: Option<(String, bool)> = None;
        if ab_armed && !ab_done {
            // (one attempt: marked done below even when there is nothing to compare)
            ab_ran = true;
            if let Some(bs) = batched {
                // (round 30: the statics in batch-plan order for the isolation
                // chain's C0 render — only when this frame draws the whole scene's
                // statics, so the permutation indexes the same list)
                let ordered = match self.scene.as_ref() {
                    Some(s) if s.batch_order.len() == statics.len() && s.statics.len() == statics.len() => kumite_render::MeshList::ordered(&s.statics, &s.batch_order).unwrap_or(statics),
                    _ => statics,
                };
                ab_msg = Some(kumite_render::watchdog::scope("batch-ab", || batch_ab_once(r, &cam, sky, statics, ordered, strips, bs, &model_view, particles.as_ref(), &lines)));
            }
        }
        let result = match self.egui.as_mut() {
            Some(egui) => {
                if self.art.is_none() {
                    self.art = Some(Art::load(&egui.ctx, &self.assets.root));
                }
                let (debug, hud, roster, catalog, frames) = (&mut self.debug, &self.hud, &self.roster, &self.catalog, self.frames);
                // (round 22, Job 0: the diagnostic log's menu, toggled by the LOG button)
                #[cfg(target_os = "android")]
                let (log_menu_open, log_export_msg) = (&mut self.log_menu_open, &mut self.log_export_msg);
                let net_status = self.net.as_ref().filter(|_| self.fight.is_some() || self.tag.is_some()).map(|n| n.status.clone());
                // online on the VS select: who is who
                // a fight's files still arriving (a browser): NOW LOADING and how much
                let loading = self.waiting.is_some().then(kumite_fs::progress);
                let names_line =
                    self.room.as_ref().filter(|r| r.players() >= 2 && matches!(self.screen, Some(Screen::Grid(_) | Screen::Ttt(_)))).map(|r| format!("{}  VS  {}", r.name_of(0), r.name_of(1)));
                // online: the setup's seconds left (Tekken Tag's select shows its own)
                let setup_secs = self.setup_clock.filter(|&f| f != u32::MAX && self.room.is_some() && !matches!(self.screen, Some(Screen::Ttt(_)))).map(|f| f.div_ceil(60));
                let Some(art) = self.art.as_ref() else { return };
                // (Tekken Tag: the online lines in Tekken 3's font, from its extras)
                let net_art = roster.ttt.as_ref().and(art.t3.as_deref()).unwrap_or(art);
                let (screen, fight) = (self.screen.as_ref(), self.fight.as_ref());
                let (mut replays, mut replay_view) = (self.replays.as_mut(), self.replay_view.as_deref_mut().filter(|_| self.screen.is_none()));
                #[cfg(not(target_arch = "wasm32"))]
                let (mut video_dialog, mut video_export) = (self.video_dialog.as_mut(), self.video_export.as_mut());
                let (paused, speed) = (debug.paused, debug.speed);
                let force = self.force.as_ref().filter(|_| fight.is_some_and(|f| f.setup.as_ref().is_some_and(|s| s.mode == Mode::Force)));
                let tag = self.tag.as_ref();
                let bowl = self.bowl.as_ref();
                let embu_white = self.embu.as_ref().map_or(0, |e| e.scene.white);
                // Tekken Tag's ending: the staff roll, the fades (black until the scene, and after it)
                let ending = self
                    .ttt_ending
                    .as_ref()
                    .map(|e| (e.roll, e.scene.as_ref().filter(|s| !s.done).map_or((255, 0), |s| s.fades()), e.scene.as_ref().filter(|s| !s.done).map_or_else(Vec::new, |s| s.overlays())));
                let adapter = r.adapter_name().to_string();
                let video = self.graphics.stats.then(|| {
                    let g = &self.graphics;
                    let scene = [((size[0] as f32 * g.scale).round() as u32).min(r.max_texture()), ((size[1] as f32 * g.scale).round() as u32).min(r.max_texture())];
                    debug::VideoInfo {
                        frame: size,
                        scene,
                        scale: g.scale,
                        display: if page_full { "BROWSER FULLSCREEN" } else { g.display.label() },
                        refresh: self.window.as_ref().and_then(|w| w.current_monitor()).and_then(|m| m.refresh_rate_millihertz()).map(|mhz| mhz as f32 / 1000.0),
                        vsync: if cfg!(target_arch = "wasm32") {
                            "browser"
                        } else if g.vsync {
                            "on"
                        } else {
                            "off"
                        },
                        textures: if g.enhance.mipmaps {
                            "filtered"
                        } else if g.smooth_textures {
                            "smooth"
                        } else {
                            "sharp"
                        },
                        // (a browser does not tell the GPU's name)
                        adapter: if adapter.starts_with(" (") { format!("hidden by the browser{}", adapter) } else { adapter.clone() },
                        gpu: format!("{:?}", r.device_type()),
                        max_texture: r.max_texture(),
                    }
                });
                let wide_hud = self.graphics.enhance.wide_hud;
                let mut frame = egui.run(self.window.as_deref(), size, |ctx| {
                    if !flare.is_empty() {
                        // the lens flare's discs, added over the picture and the fighters, under the menus
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("flare")));
                        let w = ctx.content_rect();
                        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                        for &(pic, [x, y, hw, hh], level) in &flare {
                            if let Some((tex, _)) = art.pic_linear(&format!("effects/flare_{pic}.png")) {
                                let rect = egui::Rect::from_center_size(w.lerp_inside(egui::vec2(x, y)), egui::vec2(2.0 * hw * w.width(), 2.0 * hh * w.height()));
                                // shortcut: a brightness past 1 (the GS's FIX up to 2) is drawn at 1; upgrade: draw it twice
                                painter.image(tex.id(), rect, uv, art::additive(egui::Color32::from_gray((level * 255.0).clamp(0.0, 255.0) as u8)));
                            }
                        }
                    }
                    if embu_white > 0 {
                        // the embu's additive white
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("embu_fade")));
                        Art::fade(&painter, art::additive(egui::Color32::from_gray(embu_white)));
                    }
                    if let (Some((roll, (black, white), overlays)), Some(d)) = (&ending, roster.ttt.as_deref()) {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("ttt_ending")));
                        ttt::draw_ending(&painter, &view, art, d, *roll, *black, *white, overlays);
                    }
                    if let Some(screen) = screen {
                        if let Some(f) = fight.filter(|_| screen.ttt_over_fight()) {
                            // (the player's side asks for START)
                            let mut info = f.info.clone();
                            info.under = std::array::from_fn(|i| if info.humans[i] { hud::Under::Push } else { hud::Under::None });
                            hud.draw_with(ctx, art, &f.bout, &info, wide_hud, &|_, _| {});
                        } else if let Some(f) = fight.filter(|_| matches!(screen, Screen::Continue { .. } | Screen::GameOver { .. })) {
                            // Tekken 3's CONTINUE? and GAME OVER keep the HUD and its YOU LOSE (PS1, t3sim47); the
                            // player's side asks for START instead of the stage and time (0x800AE1F8 cleared)
                            let mut info = f.info.clone();
                            (info.stage, info.under[0]) = (None, hud::Under::Push);
                            hud.draw_with(ctx, art, &f.bout, &info, wide_hud, &|_, _| {});
                        }
                        screen.draw(ctx, art, roster);
                    } else if let Some(cs) = fight.and_then(|f| f.cutscene.as_ref()) {
                        // the scene has no HUD; its white fade adds over the picture
                        if cs.scene.white > 0 {
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("scene_fade")));
                            Art::fade(&painter, art::additive(egui::Color32::from_gray(cs.scene.white)));
                        }
                    } else if let (Some(b), Some(d)) = (bowl, roster.ttt.as_deref()) {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("bowl_hud")));
                        // (state 9, the pause or the score card, draws no HUD of the throw's; the game over its results)
                        match (&b.top, b.page) {
                            (Some((_, placed)), None) => ttt::bowl_results(&painter, &view, art, d, &b.scene, &b.bodies, placed, (frames, b.scene.bowl.frame.saturating_sub(b.over_at))),
                            (_, None) if b.pause.is_none() => ttt::bowl_hud(&painter, &view, art, d, &b.scene, frames),
                            _ => {}
                        }
                        match (b.page, b.pause) {
                            (Some(BowlPage::Top(c, open)), _) => {
                                let top = ttt::progress().bowlers.unwrap_or_else(|| b.scene.records.defaults.clone());
                                ttt::bowl_pause_top(&painter, &view, art, d, &b.scene, &top, c, open.then_some(frames));
                            }
                            (Some(BowlPage::Options(c)), _) => ttt::draw_bowl_options(&painter, &view, art, d, &b.scene, c),
                            (Some(BowlPage::Card), _) => ttt::bowl_pause_card(&painter, &view, art, d, &b.scene, frames),
                            (Some(BowlPage::Records(entry)), _) => {
                                if let Some((top, placed)) = &b.top {
                                    let new = entry.and_then(|(p, _)| placed.get(p).copied().flatten());
                                    ttt::bowl_records(&painter, &view, art, d, &b.scene, top, new, entry.map(|e| e.1), frames);
                                }
                            }
                            (None, Some((c, player))) => ttt::draw_pause(&painter, &view, art, d, &ttt::BOWL_PAUSE_ITEMS, c, player, b.reset, frames as u32),
                            _ => {}
                        }
                    } else if let Some(t) = tag {
                        match (replay_view.as_ref().is_none_or(|v| v.hud), roster.ttt.as_deref()) {
                            (false, _) => {}
                            // (Tekken Tag's pieces)
                            (true, Some(d)) => {
                                let v = if wide_hud { art::Screen::fit_wide(ctx.content_rect()) } else { art::Screen::fit(ctx.content_rect()) };
                                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("hud"))).with_clip_rect(v.clip());
                                ttt::tag_brawl_hud(&painter, &v, art, d, &t.game, &t.info, std::array::from_fn(|i| t.hud.bar(i)), t.hud.ko());
                            }
                            (true, None) => t.hud.draw(ctx, art, &hud.data, &t.game, &t.info, wide_hud),
                        }
                        if replay_view.as_ref().is_none_or(|v| v.hud) {
                            draw_target_marks(ctx, &cam, size, marks.as_slice());
                        }
                        if let Some((c, player)) = t.pause {
                            draw_pause(ctx, art, &hud.data.pause_items, &[0, 2], c, player, frames, false);
                        }
                        // TAG ARCADE lost: "CONTINUE? n", then GAME OVER, in the big font (as the arcade's)
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("tag_continue")));
                        if let Some(c) = t.cont {
                            Art::shade(&painter, &view, [0.0, 0.0, art::SCREEN_W, art::SCREEN_H], [egui::Color32::from_black_alpha(140); 4]);
                            art.text(&painter, &view, 2, 9, 63.0, 200.0, &roster.ui.continue_text.replace("%d", &c.div_ceil(menu::CONTINUE_STEP).to_string()), egui::Color32::WHITE);
                        } else if t.game_over.is_some() {
                            Art::shade(&painter, &view, [0.0, 0.0, art::SCREEN_W, art::SCREEN_H], [egui::Color32::from_black_alpha(140); 4]);
                            art.text(&painter, &view, 2, 1, 85.0, 200.0, &roster.ui.game_over, egui::Color32::WHITE);
                        }
                    } else if let Some(f) = fight {
                        // Force's chickens behind the fighters (not while paused): the game's GTE place
                        let pickups = |painter: &egui::Painter, view: &art::Screen| {
                            if let (Some(run), None) = (force, f.pause) {
                                let window = ctx.content_rect();
                                let forward = (cam.target - cam.eye).normalize_or_zero();
                                let place = |p: glam::Vec3| {
                                    let m = p / kumite_game::UNITS;
                                    let (sx, sy) = project_point(&cam, size, window, view, m)?;
                                    Some((sx, sy, (m - cam.eye).dot(forward) * kumite_game::UNITS / 4.0))
                                };
                                run.draw_pickups(painter, view, art, &place);
                            }
                        };
                        if replay_view.as_ref().is_none_or(|v| v.hud) {
                            let quiet = f.challenger.map(|_| HudInfo { quiet: true, ..f.info.clone() });
                            hud.draw_with(ctx, art, &f.bout, quiet.as_ref().unwrap_or(&f.info), wide_hud, &pickups);
                            draw_target_marks(ctx, &cam, size, marks.as_slice());
                        }
                        // A NEW CHALLENGER, blinking with the count (its step's: Tekken 3's from 8 up, colour 7 in the
                        // big font at (8, 288), a line of 42 (0x80022710); Tekken Tag's from 82 down, 0x35B228)
                        if let Some((n, ..)) = f.challenger {
                            let view = art::Screen::fit(ctx.content_rect());
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("challenger"))).with_clip_rect(view.rect);
                            match roster.ttt.as_deref() {
                                Some(d) if (0x53 - n) & 0x18 != 0 => ttt::draw_challenger(&painter, &view, art, d),
                                None if (7 + n) & 0x18 != 0 => {
                                    art.text(&painter, &view, 2, 7, 8.0, 288.0, "A NEW CHALLENGER", egui::Color32::WHITE);
                                    art.text(&painter, &view, 2, 7, 8.0, 330.0, "     ENTERS!!", egui::Color32::WHITE);
                                }
                                _ => {}
                            }
                        }
                        if let Some(run) = force {
                            let view = art::Screen::fit(ctx.content_rect());
                            let window = ctx.content_rect();
                            let project = |m: glam::Vec3| project_point(&cam, size, window, &view, m);
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("force_hud"))).with_clip_rect(view.rect);
                            run.draw(&painter, &view, art, hud, roster, &f.bout, f.bout.game.fight.frame, &project);
                        }
                        if let Some(p) = &f.practice {
                            let view = art::Screen::fit(ctx.content_rect());
                            let window = ctx.content_rect();
                            let project = |m: glam::Vec3| project_point(&cam, size, window, &view, m);
                            p.draw(ctx, art, f.bout.phase == Phase::Intro, &project);
                            // its COMMAND LIST: the player's
                            if p.commands {
                                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("commands"))).with_clip_rect(view.rect);
                                commands::draw(&painter, &view, art, f.scrolls[0], 0, f.bout.game.bodies[0].model_record, f.characters[0]);
                                commands::draw_footer(&painter, &view, art, 0);
                            }
                        }
                        if let (Some(p), Some(d)) = (f.ttt_practice.as_ref(), roster.ttt.as_deref()) {
                            let view = art::Screen::fit(ctx.content_rect());
                            let hud_view = if wide_hud { art::Screen::fit_wide(ctx.content_rect()) } else { view };
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("practice"))).with_clip_rect(hud_view.clip());
                            let name = f.setup.as_ref().and_then(|s| roster.characters.get(s.players[0].0)).map_or("", |c| c.name.as_str());
                            if let Some(list) = p.commands.as_ref() {
                                ttt::draw_command_list(&painter, &view, art, d, list, 0, ttt::command_body(&f.bout, 0), true);
                            } else if p.open {
                                ttt::draw_practice(&painter, &view, art, d, p);
                            } else if !matches!(f.bout.phase, Phase::TeamIntro { .. }) {
                                // (none over the team intro, as PCSX2 shows it; CHAIN TRAINING's result backdrop
                                // under the HUD, as PCSX2 shows it)
                                ttt::draw_chain(&painter, &view, art, d, p, ttt::command_body(&f.bout, 0), name);
                                ttt::draw_practice_hud(&painter, &hud_view, art, d, p);
                            }
                        }
                        if let (Some(_), true) = (f.pause, f.rules) {
                            draw_rules(ctx, art);
                        } else if let (Some((c, player)), Some(d), None) = (f.pause, roster.ttt.as_deref(), f.bout.game.ball.as_ref()) {
                            let view = art::Screen::fit(ctx.content_rect());
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("pause"))).with_clip_rect(view.rect);
                            if let Some(lists) = f.commands.as_ref() {
                                // (each side a player plays: 0x3DD098)
                                for k in (0..2).filter(|&k| k == 0 || f.bout.cpu[1].is_none()) {
                                    ttt::draw_command_list(&painter, &view, art, d, &lists[k], k, ttt::command_body(&f.bout, k), false);
                                }
                            } else {
                                ttt::draw_pause(&painter, &view, art, d, &ttt::PAUSE_ITEMS, c, player, f.reset, frames as u32);
                            }
                        } else if let (Some((_, player)), true) = (f.pause, f.command_list) {
                            // the command list: each human's, "PUSH BUTTON TO EXIT" on the pauser's side
                            let view = art::Screen::fit(ctx.content_rect());
                            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("commands"))).with_clip_rect(view.rect);
                            for k in (0..2).filter(|&k| f.bout.cpu[k].is_none()) {
                                commands::draw(&painter, &view, art, f.scrolls[k], k, f.bout.game.bodies[k].model_record, f.characters[k]);
                            }
                            commands::draw_footer(&painter, &view, art, player);
                        } else if let Some((c, player)) = f.pause {
                            let ball = f.bout.game.ball.is_some();
                            // (no ball_items: the usual items)
                            let items = if ball && !hud.data.pause_ball_items.is_empty() { &hud.data.pause_ball_items } else { &hud.data.pause_items };
                            draw_pause(ctx, art, items, pause_items(&roster.screens), c, player, frames, ball);
                        }
                        debug.ui(ctx, &f.bout.game, catalog, &adapter, size);
                    }
                    // a replay's controls, over a fight or a tag brawl: the steps played, each player's inputs
                    if let Some(v) = replay_view.as_deref_mut() {
                        let (at, inputs): (usize, Vec<(String, &kumite_sim::input::InputState)>) = match (tag, fight) {
                            (Some(t), _) => (t.game.played(), t.game.melee.actors.iter().enumerate().map(|(i, a)| (format!("{}P", i + 1), &a.input)).collect()),
                            (None, Some(f)) => (f.bout.played(), f.bout.game.fight.fighters.iter().take(2).enumerate().map(|(i, a)| (format!("P{}", i + 1), &a.input)).collect()),
                            _ => (bowl.map_or(0, |b| b.steps), Vec::new()),
                        };
                        v.ui(ctx, at, &inputs, paused, speed, debug.free_cam.is_some());
                    }
                    if let Some(b) = replays.as_deref_mut() {
                        browser_action = b.ui(ctx);
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        if let Some(d) = video_dialog.as_deref_mut() {
                            dialog_action = d.ui(ctx);
                        }
                        if let Some(x) = video_export.as_deref_mut() {
                            status_action = x.ui(ctx);
                        }
                    }
                    if let Some(v) = &video {
                        debug.video_stats(ctx, v);
                    }
                    if let Some((got, total, _)) = loading {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("loading")));
                        // bottom right of the 368 x 480 screen
                        art.text(&painter, &view, 0, 6, 352.0 - art.text_w(0, "NOW LOADING"), 436.0, "NOW LOADING", egui::Color32::WHITE);
                        if total > 0 {
                            let w = 100.0 * (got as f32 / total as f32).clamp(0.0, 1.0);
                            Art::shade(&painter, &view, [252.0, 454.0, 100.0, 3.0], [egui::Color32::from_gray(48); 4]);
                            Art::shade(&painter, &view, [252.0, 454.0, w, 3.0], [egui::Color32::from_gray(200); 4]);
                        }
                    }
                    if let Some(secs) = setup_secs {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("setup_clock")));
                        let t = format!("{secs:02}");
                        Art::shade(&painter, &view, [160.0, 0.0, 48.0, 30.0], [egui::Color32::from_black_alpha(170); 4]);
                        art.text(&painter, &view, 1, if secs <= 5 && frames & 0x10 != 0 { 2 } else { 6 }, crate::art::CENTRE - art.text_w(1, &t) / 2.0, 4.0, &t, egui::Color32::WHITE);
                    }
                    // online: the connection's line (CONNECTING, the ping, a desync) under the timer
                    if let Some(t) = &names_line {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("net_names")));
                        Art::shade(&painter, &view, [0.0, 452.0, art::SCREEN_W, 22.0], [egui::Color32::from_black_alpha(170); 4]);
                        net_art.text(&painter, &view, 0, 6, crate::art::CENTRE - net_art.text_w(0, t) / 2.0, 456.0, t, egui::Color32::WHITE);
                    }
                    if let Some(t) = &net_status {
                        let view = art::Screen::fit(ctx.content_rect());
                        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("net_status")));
                        // small, over the timer (its digits start at y 22)
                        let scale = 0.75;
                        net_art.text_scaled(
                            &painter,
                            &view,
                            0,
                            if t.starts_with("PING") { 6 } else { 1 },
                            crate::art::CENTRE - net_art.text_w(0, t) * scale / 2.0,
                            7.0,
                            scale,
                            t,
                            egui::Color32::WHITE,
                        );
                    }
                    debug.toasts(ctx);
                    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                    if at_title && !debug.enabled {
                        game_data = datascreen::game_data_button(ctx);
                    }
                    // (a browser's button is the page's: asked there, taken on the title)
                    #[cfg(target_arch = "wasm32")]
                    if crate::gamedata::web::open_asked() && at_title {
                        game_data = true;
                    }
                    #[cfg(target_os = "android")]
                    {
                        if let Some(t) = touch.as_mut() {
                            t.draw(ctx, size[0] as f32, size[1] as f32);
                            if t.edit.is_some() {
                                panel = touchpad::panel(ctx, t, &mut chosen_size);
                            }
                        }
                        if touch.as_ref().is_none_or(|t| t.edit.is_none()) && (at_title || in_pause) {
                            top = android::top_buttons(ctx, at_title);
                        }
                        // (round 22, Job 0: the diagnostic log's menu, from the LOG button)
                        if *log_menu_open {
                            log_menu(ctx, log_menu_open, log_export_msg, &mut *r);
                        }
                    }
                });
                #[cfg(target_os = "android")]
                {
                    let dp = self.window.as_ref().map_or(1.0, |w| w.scale_factor() as f32);
                    android::touch_ui(self.gamepads.as_mut(), &mut self.game_data, &mut self.debug, android::TouchFrame { touch, top, panel, chosen_size, size: [size[0] as f32, size[1] as f32], dp });
                }
                #[cfg(not(target_os = "android"))]
                {
                    self.game_data |= game_data;
                }
                self.debug.ui_ms = t.elapsed().as_secs_f32() * 1000.0;
                r.render_with_mesh_lists_and_models(&cam, sky, statics, strips, batched, &model_view, particles.as_ref(), &lines, Some(&mut frame))
            }
            None => r.render_with_mesh_lists_and_models(&cam, sky, statics, strips, batched, &model_view, particles.as_ref(), &lines, None),
        };
        if ab_ran {
            if let Some(s) = self.scene.as_mut() {
                s.batch_ab_done = true;
                // (round 30: a once-per-build A/B that reached a verdict records the
                // stage in the ledger, so plain logging does not re-arm it next load)
                if ab_msg.as_ref().is_some_and(|(_, recordable)| *recordable) {
                    if let Some((path, key)) = s.batch_ab_record.take() {
                        match ab_gate::ledger_record(&path, &key) {
                            Ok(()) => log::info!("batch A/B ledger: recorded {key} in {}", path.display()),
                            Err(e) => log::warn!("batch A/B ledger: cannot write {}: {e}", path.display()),
                        }
                    }
                }
            }
            if let Some((m, _)) = ab_msg {
                self.debug.say(m);
            }
        }
        match result {
            Ok(stats) => {
                let skipped = self.debug.stats.skipped + stats.skipped;
                self.debug.stats = RenderStatsExt::with_skipped(stats, skipped);
            }
            Err(e) => log::error!("render: {e:#}"),
        }
        self.debug.render_ms = t.elapsed().as_secs_f32() * 1000.0 - self.debug.ui_ms;
        if let Some(img) = r.take_capture() {
            match img.and_then(|img| save_screenshot(&img)) {
                Ok(path) => self.debug.say(format!("screenshot: {}", path.display())),
                Err(e) => self.debug.say(format!("screenshot failed: {e:#}")),
            }
        }
        self.apply_actions();
        self.browser_action(browser_action);
        #[cfg(not(target_arch = "wasm32"))]
        self.video_actions(dialog_action, status_action);
        // (a browser's picker: the replay files it has read)
        let opened = files::take_opened();
        if !opened.is_empty() {
            self.import_replays(opened);
        }
        self.replay_requests();
    }

    /// Apply what the debug panel asked for.
    fn apply_actions(&mut self) {
        // (online: the debug panel changes nothing but the picture: a change of one computer's fight is a desync)
        let online = self.net.is_some();
        for action in std::mem::take(&mut self.debug.actions) {
            if online && !matches!(action, Action::Screenshot) {
                continue;
            }
            if !matches!(action, Action::Screenshot) {
                self.spoil_replay("the debug panel changed the match");
            }
            let game = self.fight.as_mut().map(|f| &mut f.bout.game);
            match action {
                Action::ResetRound => {
                    if let Some(g) = game {
                        g.reset_round();
                        self.debug.say("round reset");
                    }
                }
                Action::StepFrames(n) => {
                    for _ in 0..n {
                        self.step();
                    }
                }
                Action::SetGuardInput { player, on } => {
                    if let Some(g) = game {
                        g.fight.fighters[player].guard_input = on;
                    }
                }
                Action::PlayMove { player, to } => {
                    if let Some(g) = game {
                        g.fight.fighters[player].play(to);
                    }
                }
                Action::Reload { models, stage } => {
                    let Some(r) = self.renderer.take() else { continue };
                    let (old_models, old_stage) = (self.models, self.stage);
                    (self.models, self.stage) = (models, stage);
                    if let Err(e) = self.load(&r, None, Vec::new()) {
                        self.debug.say(format!("loading failed: {e:#}"));
                        (self.models, self.stage) = (old_models, old_stage);
                        let _ = self.load(&r, None, Vec::new());
                    } else {
                        self.debug.say(format!("loaded models {models:?} on stage {stage}"));
                    }
                    self.renderer = Some(r);
                }
                #[cfg(target_arch = "wasm32")]
                Action::Screenshot => self.debug.say("screenshots: not in a browser"),
                #[cfg(not(target_arch = "wasm32"))]
                Action::Screenshot => {
                    if let Some(r) = self.renderer.as_mut() {
                        r.request_capture();
                    }
                }
                Action::Cheat(c) => {
                    self.apply_event(demo::Event::Cheat(c));
                }
                Action::SaveState => match self.fight.as_ref() {
                    Some(f) => {
                        self.saved = Some((f.bout.clone(), f.names.clone()));
                        self.debug.say(format!("state saved at fight frame {} (6 loads it)", f.bout.game.fight.frame));
                    }
                    None => self.debug.say("no fight to save"),
                },
                Action::LoadState => match (self.fight.as_mut(), &self.saved) {
                    (Some(f), Some((b, names))) if f.names == *names => {
                        f.bout = b.clone();
                        self.history.clear();
                        if let Some(v) = self.vfx.as_mut() {
                            v.clear();
                        }
                        self.debug.say("state loaded");
                        self.stop_demo_recording("a state was loaded");
                    }
                    (Some(_), Some(_)) => self.debug.say("the saved state is from another fight"),
                    _ => self.debug.say("no saved state"),
                },
                Action::SaveDemo => match &self.demo_rec {
                    Some(d) => {
                        let path = Path::new("openkumite_demos").join(format!("demo_{}.json", unix_time()));
                        match d.save(&path) {
                            Ok(()) => self.debug.say(format!("saved {} ({} steps; play: openkumite --demo {})", path.display(), d.len(), path.display())),
                            Err(e) => self.debug.say(format!("saving the demo failed: {e:#}")),
                        }
                    }
                    None => self.debug.say("no demo is being recorded (a rewind or a state load ends it)"),
                },
                Action::SaveRecording => {
                    let dir = Path::new("openkumite_recordings");
                    let path = dir.join(format!("rec_{}.txt", unix_time()));
                    let result = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, kumite_game::format_script(&self.debug.record)));
                    match result {
                        Ok(()) => self.debug.say(format!("saved {} (play with --p1 @{})", path.display(), path.display())),
                        Err(e) => self.debug.say(format!("saving failed: {e}")),
                    }
                }
            }
        }
    }

    /// Debug hotkeys (function keys and - / =). Returns true when the key was one of them.
    /// The replay viewer's keys besides the menu keys: Space plays / pauses, `.` a step, Home the start, Page Up /
    /// Down the previous / next round, C the free camera, H the HUD, I the inputs, K keep.
    fn replay_hotkey(&mut self, code: KeyCode, repeat: bool) -> bool {
        if self.screen.is_some() {
            return false;
        }
        let at = self.replay_played();
        let Some(v) = self.replay_view.as_mut() else { return false };
        use replay_view::Request as R;
        let r = match code {
            KeyCode::Space if !repeat => R::TogglePause,
            KeyCode::Period => R::Step,
            KeyCode::Home => R::Seek(0),
            KeyCode::PageUp => R::Seek(v.rounds.iter().rev().map(|r| r.0).find(|&s| s + 30 < at).unwrap_or(0)),
            KeyCode::PageDown => match v.rounds.iter().map(|r| r.0).find(|&s| s > at) {
                Some(s) => R::Seek(s),
                None => return true,
            },
            KeyCode::KeyC if !repeat => R::FreeCam,
            KeyCode::KeyK if !repeat => R::Keep(!v.file.kept),
            KeyCode::KeyV if !repeat => R::Video,
            KeyCode::KeyH if !repeat => {
                v.hud = !v.hud;
                return true;
            }
            KeyCode::KeyI if !repeat => {
                v.inputs = !v.inputs;
                return true;
            }
            _ => return false,
        };
        v.requests.push(r);
        true
    }

    fn hotkey(&mut self, code: KeyCode) -> bool {
        use demo::{Cheat, Event};
        match code {
            KeyCode::F12 => {
                self.debug.actions.push(Action::Screenshot);
                return true;
            }
            // F10: the video statistics on / off (kept, as OPTION > GRAPHICS > STATS)
            KeyCode::F10 => {
                let mut g = self.graphics.clone();
                g.stats = !g.stats;
                self.set_graphics(g.clone());
                if let Some(Screen::Graphics(m)) = self.screen.as_mut() {
                    m.settings = g;
                }
                return true;
            }
            KeyCode::KeyM => {
                if let Some(a) = self.audio.as_mut() {
                    let muted = a.toggle_mute();
                    self.debug.say(if muted { "sound off (M)" } else { "sound on (M)" });
                }
                return true;
            }
            _ if !self.debug.enabled => return false,
            // (online: no debug hotkey changes the fight, a desync)
            _ if self.net.is_some() => return false,
            KeyCode::Digit1 => {
                self.apply_event(Event::Cheat(Cheat::Ko(1)));
                return true;
            }
            KeyCode::Digit2 => {
                self.apply_event(Event::Cheat(Cheat::Ko(0)));
                return true;
            }
            KeyCode::Digit3 => {
                self.apply_event(Event::Cheat(Cheat::WinMatch));
                return true;
            }
            KeyCode::BracketLeft | KeyCode::BracketRight => {
                let level = self.fight.as_ref().and_then(|f| f.setup.as_ref()).filter(|s| s.mode == Mode::Arcade).map(|s| s.level);
                let next = match (level, code == KeyCode::BracketRight) {
                    (Some(l), true) => (l + 1).min(9),
                    (Some(l), false) => l.saturating_sub(1),
                    (None, _) => 0,
                };
                self.apply_event(Event::Cheat(Cheat::ArcadeStage(next)));
                return true;
            }
            KeyCode::Digit5 => {
                self.debug.actions.push(Action::SaveState);
                return true;
            }
            KeyCode::Digit6 => {
                self.debug.actions.push(Action::LoadState);
                return true;
            }
            KeyCode::F11 => {
                self.debug.actions.push(Action::SaveDemo);
                return true;
            }
            KeyCode::F9 => {
                let mode = if self.debug.infinite_health {
                    0
                } else if self.debug.god_mode {
                    2
                } else {
                    1
                };
                self.apply_event(Event::Cheat(Cheat::Health(mode)));
                return true;
            }
            KeyCode::F8 => {
                let from = self.game().map(|g| -kumite_game::view_camera(&g.camera.view).1);
                self.debug.toggle_free_cam(from);
                // the free camera looks at a stopped fight; leaving it runs the fight again
                self.debug.paused = self.debug.free_cam.is_some();
                return true;
            }
            _ => {}
        }
        let d = &mut self.debug;
        match code {
            KeyCode::F1 => d.show_ui = !d.show_ui,
            KeyCode::F2 => {
                d.paused = !d.paused;
                d.say(if d.paused { "paused (F3 steps a frame)" } else { "running" });
            }
            KeyCode::F3 => {
                d.paused = true;
                d.actions.push(Action::StepFrames(1));
            }
            KeyCode::F4 => d.toggle_hit_volumes(),
            KeyCode::F5 => d.actions.push(Action::ResetRound),
            KeyCode::F6 => d.toggle_recording(),
            KeyCode::F7 => d.cycle_p2(),
            KeyCode::Minus => {
                d.speed = (d.speed * 0.5).max(0.05);
                d.say(format!("speed {:.2}x", d.speed));
            }
            KeyCode::Equal => {
                d.speed = (d.speed * 2.0).min(4.0);
                d.say(format!("speed {:.2}x", d.speed));
            }
            _ => return false,
        }
        true
    }
}

/// Keeps the count of skipped (hidden-window) frames across frames.
trait RenderStatsExt {
    fn with_skipped(self, skipped: u32) -> Self;
}
impl RenderStatsExt for kumite_render::RenderStats {
    fn with_skipped(mut self, skipped: u32) -> Self {
        self.skipped = skipped;
        self
    }
}

/// A world point (metres) on the original 368x480 screen, as the 3D view shows it (same projection as the
/// renderer: right-handed look-at, the window's aspect).
fn project_point(cam: &Camera, size: [u32; 2], window: egui::Rect, view: &art::Screen, p: glam::Vec3) -> Option<(f32, f32)> {
    let aspect = size[0] as f32 / size[1].max(1) as f32;
    let proj = cam.projection(aspect);
    let look = cam.view();
    let c = proj * look * p.extend(1.0);
    if c.w <= 0.0 {
        return None;
    }
    let (nx, ny) = (c.x / c.w, c.y / c.w);
    let px = window.left() + (nx + 1.0) / 2.0 * window.width();
    let py = window.top() + (1.0 - ny) / 2.0 * window.height();
    Some(((px - view.rect.left()) / view.rect.width() * art::SCREEN_W, (py - view.rect.top()) / view.rect.height() * art::SCREEN_H))
}

/// TARGET's markers (OpenKumite's own, more than two on the stage): a small triangle pointing down over each human
/// player's foe in the player's colour, filled when locked on, an outline when the game picked it; several over one
/// foe side by side.
/// The batching pixel A/B (round 14): render one frame twice — per-mesh, then
/// batched — read both back and log the pixel diff. The two renders use the
/// same camera, scene and models (computed once by the caller), so draw order
/// is the only difference between them; zero differing pixels on a stage proves
/// default-on batching is safe for that frame. Returns the message to show on
/// screen (the caller marks the run done after one attempt, whatever the
/// outcome — a failed capture must not re-render twice every frame).
/// (Round 18: the renders go to the offscreen target (`frame: None`), so the
/// capture reads them back with [`Renderer::capture`] — the round-14 code used
/// `request_capture`/`take_capture`, which only work on a presented window
/// frame and so could never capture here; every A/B silently reported "no
/// capture". The offscreen renders present nothing, so there is no flicker.)
/// (Round 27, Manus Job 4: the round-18 claim was wrong — `render_with` presents to the
/// window surface, so at scale 1x the 3D draws went straight into the presented frame and
/// `capture()` read an offscreen texture the renders never touched; every A/B reported a
/// vacuous 0 diff. The renders now go through `render_offscreen_with`, which draws into
/// the offscreen texture `capture()` reads — so a 0 diff now means the two renders really
/// produced the same pixels. It still does NOT prove the centroid safe: the centroid only
/// changes the sort key, and a key change that leaves this frame's pixels identical is
/// still a different key.)
fn batch_ab_once<'a, F, I>(
    r: &mut kumite_render::Renderer,
    cam: &kumite_render::Camera,
    sky: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    statics: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    ordered: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    strips: &[(usize, bool, usize)],
    batched: &kumite_render::batched_statics::BatchedStatics,
    models: &kumite_render::ModelListView<F, I>,
    particles: Option<&kumite_render::Particles>,
    lines: &[kumite_render::LineVertex],
) -> (String, bool)
where
    F: Fn() -> I,
    I: Iterator<Item = &'a kumite_render::SkinnedModel>,
{
    // (round 20: three captures — per-mesh twice, then batched. The control (the two per-mesh
    // renders) says whether the harness is deterministic; without it a 0 diff could be luck and
    // a non-zero diff a false alarm. One more offscreen render at stage load; the A/B renders
    // offscreen, so nothing flickers on screen.)
    // (round 21: the draw-call counts of the A and B renders — the 0-diff line is trivial when
    // the batched render quietly used the per-mesh path, so the verdict now says whether
    // batching actually drew fewer calls.)
    let calls_per_mesh = r.render_offscreen_with_mesh_lists_and_models(cam, sky, statics, strips, None, models, particles, lines).map(|s| s.draw_calls).unwrap_or(0);
    let a1 = r.capture();
    let _ = r.render_offscreen_with_mesh_lists_and_models(cam, sky, statics, strips, None, models, particles, lines);
    let a2 = r.capture();
    let calls_batched = r.render_offscreen_with_mesh_lists_and_models(cam, sky, statics, strips, Some(batched), models, particles, lines).map(|s| s.draw_calls).unwrap_or(0);
    let b = r.capture();
    let (a1, a2, b) = match (a1, a2, b) {
        (Ok(a1), Ok(a2), Ok(b)) if a1.width == b.width && a1.height == b.height && a2.width == b.width && a2.height == b.height => (a1, a2, b),
        (Ok(a1), Ok(a2), Ok(b)) => {
            let m = format!("batch A/B: size mismatch {}x{} vs {}x{} vs {}x{}", a1.width, a1.height, a2.width, a2.height, b.width, b.height);
            log::warn!("{m}");
            return (m, false);
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            let m = format!("batch A/B: capture failed: {e:#}");
            log::warn!("{m}");
            return (m, false);
        }
    };
    let report = match kumite_render::diag::ab_report_with_calls(&a1.rgba, &a2.rgba, &b.rgba, a1.width, 0, calls_per_mesh, calls_batched) {
        Ok(report) => report,
        Err(e) => {
            let m = format!("batch A/B: diff failed: {e}");
            log::warn!("{m}");
            return (m, false);
        }
    };
    let mut m = report.summary();
    // (round 30, Claude reply #13: when batching changes pixels, isolate why in the
    // same load instead of spending a session per toggle. The chain renders without
    // strips, so the strips pass is the residual suspect: A0 per-mesh in scene
    // order, C0 per-mesh in batch-plan order (draw order), D0 batched with the cell
    // cull off (the keep predicates + packing), E0 batched as-is (the cell cull).
    // If the predicate step is nonzero, a pair with `no_shadow_cull` on both sides
    // tests the floor-shadow predicate; if a residual survives that, a glow-off
    // pair tests the glow passes. 4-8 extra renders, only on a real diff in a
    // diagnostic session. Toggles are restored after every render, error or not.)
    if report.verdict == kumite_render::diag::AbVerdict::BatchingChangesPixels && ordered.len() == statics.len() && !statics.is_empty() {
        m.push_str(&ab_isolation(r, cam, sky, statics, ordered, batched, models, particles, lines, report.report.batched.differing));
    }
    if report.verdict == kumite_render::diag::AbVerdict::Identical {
        log::info!("{m}");
    } else {
        log::warn!("{m}");
    }
    // (a verdict worth recording in the ledger: the harness proved deterministic
    // and batching really engaged — Identical, or a real diff the isolation chain
    // just explained or named. A flaky harness or a not-engaged batcher proves
    // nothing, so the stage stays unverified and the A/B runs again next load.)
    let recordable = matches!(report.verdict, kumite_render::diag::AbVerdict::Identical | kumite_render::diag::AbVerdict::BatchingChangesPixels);
    (m, recordable)
}

/// One isolation render: set `toggles`, render offscreen without strips, capture,
/// and restore the renderer's toggles on every path. `batched` None is per-mesh.
#[allow(clippy::too_many_arguments)]
fn ab_render<'a, F, I>(
    r: &mut kumite_render::Renderer,
    cam: &kumite_render::Camera,
    sky: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    statics: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    batched: Option<&kumite_render::batched_statics::BatchedStatics>,
    models: &kumite_render::ModelListView<F, I>,
    particles: Option<&kumite_render::Particles>,
    lines: &[kumite_render::LineVertex],
    toggles: kumite_render::diag::PassToggles,
) -> Option<kumite_render::Image>
where
    F: Fn() -> I,
    I: Iterator<Item = &'a kumite_render::SkinnedModel>,
{
    let saved = r.toggles();
    r.set_toggles(toggles);
    let rendered = r.render_offscreen_with_mesh_lists_and_models(cam, sky, statics, &[], batched, models, particles, lines);
    let captured = rendered.ok().and_then(|_| r.capture().ok());
    r.set_toggles(saved);
    captured
}

/// The round-30 isolation chain (see `batch_ab_once`): returns the culprit summary
/// to append to the A/B log line. `original` is the with-strips diff that armed it.
#[allow(clippy::too_many_arguments)]
fn ab_isolation<'a, F, I>(
    r: &mut kumite_render::Renderer,
    cam: &kumite_render::Camera,
    sky: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    statics: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    ordered: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
    batched: &kumite_render::batched_statics::BatchedStatics,
    models: &kumite_render::ModelListView<F, I>,
    particles: Option<&kumite_render::Particles>,
    lines: &[kumite_render::LineVertex],
    original: usize,
) -> String
where
    F: Fn() -> I,
    I: Iterator<Item = &'a kumite_render::SkinnedModel>,
{
    use kumite_render::diag::PassToggles;
    let base = r.toggles();
    let shot = |r: &mut kumite_render::Renderer,
                statics: kumite_render::MeshList<'_, kumite_render::StaticMesh>,
                batched: Option<&kumite_render::batched_statics::BatchedStatics>,
                toggles: PassToggles| { ab_render(r, cam, sky, statics, batched, models, particles, lines, toggles) };
    let (Some(a0), Some(c0), Some(d0), Some(e0)) =
        (shot(r, statics, None, base), shot(r, ordered, None, base), shot(r, statics, Some(batched), PassToggles { no_cell_cull: true, ..base }), shot(r, statics, Some(batched), base))
    else {
        return "; isolation: a render failed, no culprit named".to_string();
    };
    let diff = |x: &kumite_render::Image, y: &kumite_render::Image| kumite_render::diag::diff_rgba(&x.rgba, &y.rgba, x.width, 0).map_or(usize::MAX, |d| d.differing);
    let (order, predicate, cull, chain) = (diff(&a0, &c0), diff(&c0, &d0), diff(&d0, &e0), diff(&a0, &e0));
    let mut culprits: Vec<&str> = Vec::new();
    if order > 0 {
        culprits.push("draw order");
    }
    if cull > 0 {
        culprits.push("cell cull");
    }
    // (the predicate step: test the floor-shadow keep test first — a cell batch is
    // kept outright where its meshes are dropped off-picture — then the glow)
    let mut residual = predicate;
    let mut shadow_note = String::new();
    if predicate > 0 {
        let pair = (shot(r, ordered, None, PassToggles { no_shadow_cull: true, ..base }), shot(r, statics, Some(batched), PassToggles { no_cell_cull: true, no_shadow_cull: true, ..base }));
        if let (Some(p0), Some(dp)) = pair {
            residual = diff(&p0, &dp);
            shadow_note = format!(", after no_shadow_cull {residual}");
            if residual < predicate {
                culprits.push("floor-shadow predicate");
            }
        }
    }
    let mut glow_note = String::new();
    if residual > 0 {
        // (keep no_shadow_cull on both sides when it was tested, so the glow pair
        // isolates glow from whatever the shadow pair already removed)
        let shadow = predicate > 0;
        let pair = (
            shot(r, ordered, None, PassToggles { glow: true, no_shadow_cull: shadow, ..base }),
            shot(r, statics, Some(batched), PassToggles { glow: true, no_cell_cull: true, no_shadow_cull: shadow, ..base }),
        );
        if let (Some(g0), Some(dg)) = pair {
            let after = diff(&g0, &dg);
            glow_note = format!(", after glow off {after}");
            if after < residual {
                culprits.push("glow");
            }
            residual = after;
        }
    }
    if residual > 0 {
        culprits.push("unexplained predicate/packing");
    }
    if chain == 0 && original > 0 {
        culprits.push("strips (chain without strips is clean)");
    }
    if culprits.is_empty() {
        culprits.push("none in chain");
    }
    format!("; isolation (no strips): order {order} px, predicate {predicate}{shadow_note}{glow_note}, cell cull {cull}, chain total {chain} vs original {original}; culprit: {}", culprits.join(" + "))
}

fn draw_target_marks(ctx: &egui::Context, cam: &Camera, size: [u32; 2], marks: &[(usize, glam::Vec3, bool)]) {
    let view = art::Screen::fit(ctx.content_rect());
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("target_marks"))).with_clip_rect(view.rect);
    for (k, &(p, at, locked)) in marks.iter().enumerate() {
        let Some((x, y)) = project_point(cam, size, ctx.content_rect(), &view, at) else { continue };
        let (j, n) = (marks[..k].iter().filter(|m| m.1 == at).count(), marks.iter().filter(|m| m.1 == at).count());
        let x = x + 12.0 * (j as f32 - (n - 1) as f32 / 2.0);
        // (below the bars and names: a close camera puts a foe's head up among them)
        let y = y.max(125.0);
        let c = tagrun::PLAYER_COLOURS[p.min(3)];
        let tri = vec![view.pos(x - 5.0, y - 10.0), view.pos(x + 5.0, y - 10.0), view.pos(x, y)];
        let (fill, edge) = if locked { (c, egui::Color32::BLACK) } else { (egui::Color32::TRANSPARENT, c) };
        painter.add(egui::Shape::convex_polygon(tri, fill, egui::Stroke::new(1.5, edge)));
    }
}

/// What a Force stage's step needs of its run (the same on every computer online).
struct ForceCtx {
    difficulty: usize,
    index: usize,
    selection: usize,
    player_char: usize,
    player: (usize, usize),
    met: Vec<usize>,
    /// Co-op's other players (roster indices).
    others: Vec<usize>,
}

impl ForceCtx {
    fn of(run: &forcerun::ForceRun) -> Self {
        let others = run.partner.iter().map(|p| p.0).chain(run.more_players.iter().flatten().map(|p| p.0)).collect();
        Self { difficulty: run.difficulty, index: run.index, selection: run.selection, player_char: run.player_char, player: run.player, met: run.met.clone(), others }
    }
}

/// A Force stage's bosses for `players` (`first`, the stage's own by the PS1's table; more players: a boss each).
/// No boss of an earlier stage of the run comes again (OpenKumite's own: co-op and Tekken Tag; Tekken 3 alone keeps the
/// PS1's table, which has a few, e.g. Nina's Anna twice); the others are none of the later stages' own, from Force's
/// bosses (Tekken Tag: its roster); in co-op none is a player's own character. For fewer players, the first of those
/// for more.
fn force_boss_picks(roster: &Roster, data: &kumite_game::force::ForceData, ctx: &ForceCtx, first: (usize, usize), players: usize) -> Vec<(usize, usize)> {
    let n = data.final_index();
    let pool: Vec<usize> = match roster.ttt {
        Some(_) => roster.characters.iter().map(|c| c.id).filter(|&c| c != data.constants.last.character).collect(),
        None => data.boss_characters(),
    };
    let later: Vec<usize> = (ctx.index + 1..n).map(|i| data.boss(ctx.selection, ctx.player_char, i).0).collect();
    let fresh = roster.ttt.is_some() || players > 1;
    let own: Vec<usize> = if !ctx.others.is_empty() { std::iter::once(ctx.player_char).chain(ctx.others.iter().filter_map(|&i| roster.characters.get(i).map(|c| c.id))).collect() } else { Vec::new() };
    let mut picks = Vec::new();
    if !(fresh && ctx.met.contains(&first.0)) && !own.contains(&first.0) {
        picks.push(first);
    }
    while picks.len() < players {
        let new = |c: &usize| !ctx.met.contains(c) && !own.contains(c) && picks.iter().all(|&(p, _)| p != *c);
        let from = ctx.index * 3 + picks.len();
        let order = || (0..pool.len()).map(|o| pool[(from + o) % pool.len()]);
        // (Tekken 3's bosses all met or played: the roster's others)
        let rest = || roster.characters.iter().map(|c| c.id).filter(|&c| c != data.constants.last.character);
        let pick = order().find(|c| new(c) && !later.contains(c)).or_else(|| order().find(new)).or_else(|| rest().find(new)).map(|c| (c, usize::from(c == ctx.player_char))).unwrap_or_else(|| {
            // (every one met: the stage's own again, in another costume)
            let k = picks.iter().filter(|&&(c, _)| c == first.0).count();
            (first.0, first.1 + k)
        });
        picks.push(pick);
    }
    picks
}

/// A Force stage won (its tally, 7; the final stage's end, 10): a round won before that is the clock run out, and
/// the run is over as after a K.O. (it used to wait for a tally that never comes).
fn force_cleared(state: u8, tally_done: bool) -> bool {
    state == 7 || state == 10 || tally_done
}

/// A character's actor, loaded once (Force's bosses: a rollback runs a frame again, the load comes from here).
fn cached_actor(assets: &Assets, cache: &std::cell::RefCell<HashMap<usize, kumite_game::Actor>>, model: usize) -> Option<kumite_game::Actor> {
    if let Some(a) = cache.borrow().get(&model) {
        return Some(a.clone());
    }
    let a = kumite_game::Actor::load(assets, model).map_err(|e| log::warn!("Force actor {model}: {e:#}")).ok()?;
    cache.borrow_mut().insert(model, a.clone());
    Some(a)
}

/// Force's stage logic after the fight's step, and the events that change the fight (the bosses come in,
/// the soldiers trade places): the same on every computer for the same fight and stage (online it runs inside the
/// rollback). Returns the events for the eyes and ears.
fn force_sim(
    roster: &Roster,
    assets: &Assets,
    cache: &std::cell::RefCell<HashMap<usize, kumite_game::Actor>>,
    ctx: &ForceCtx,
    bout: &mut Bout,
    st: &mut kumite_game::force::ForceStage,
    ko_boss: bool,
) -> Vec<kumite_game::force::ForceEvent> {
    use kumite_game::force::ForceEvent;
    let fighting = bout.phase == Phase::Fight;
    // (won by a K.O.: the clock run out, the boss still standing, is no clear)
    let won = matches!(bout.phase, Phase::RoundOver { winner: Some(0) } | Phase::MatchOver { winner: Some(0) }) && !matches!(bout.game.fight.state, kumite_sim::RoundState::TimeUp { .. });
    if ko_boss && st.boss_phase && fighting {
        bout.game.fight.fighters[1].health = 0;
    }
    st.target_held = fighting && bout.cpu[0].is_none() && bout.last_pads[0].buttons & kumite_sim::input::TARGET != 0;
    st.step(&mut bout.game, fighting, won);
    let model_of = |c: usize, k: usize| roster.by_id(c).and_then(|r| r.costumes.get(k.min(r.costumes.len().saturating_sub(1))).copied());
    let (d, l) = (ctx.difficulty, st.data.ai_level(ctx.index));
    let mut shown = Vec::new();
    let mut events = std::mem::take(&mut st.events);
    while !events.is_empty() {
        for e in std::mem::take(&mut events) {
            match e {
                ForceEvent::Swapped => bout.swap_cpus(),
                ForceEvent::LoadBoss(ch, cos) => {
                    // more players (OpenKumite's own): a boss each, none met at an earlier stage
                    let picks = force_boss_picks(roster, &st.data, ctx, (ch, cos), bout.game.players().len());
                    let actors: Vec<kumite_game::Actor> = picks.iter().filter_map(|&(c, k)| cached_actor(assets, cache, model_of(c, k)?)).collect();
                    if actors.len() == picks.len() {
                        if actors.len() == 1 {
                            st.set_boss(&mut bout.game, &actors[0], picks[0]);
                        } else {
                            st.set_bosses(&mut bout.game, &actors, &picks);
                            bout.extra_cpu = Some(kumite_sim::ai::Ai::new(d, l, 1));
                        }
                        bout.set_cpu(1, Some((d, l)));
                        events.extend(std::mem::take(&mut st.events));
                        log::info!("Force: bosses {picks:?}");
                    } else {
                        log::warn!("the Force bosses {picks:?} did not all load");
                    }
                }
                // an extra stage: bosses drawn from its pool (the roster's, none twice, never the player's model),
                // by the stage's own random numbers
                // shortcut: not known ahead, so not fetched ahead (`fight_files`): in a browser, online, the first
                // load of each is a read inside the rollback step; extra stages come from players' own data
                ForceEvent::LoadBosses { pool, n } => {
                    let n = n.max(bout.game.players().len());
                    let pool: Vec<usize> = pool.iter().copied().filter(|&c| roster.by_id(c).is_some()).collect();
                    // (none met at an earlier stage, while the pool has enough others)
                    let fresh: Vec<usize> = pool.iter().copied().filter(|c| !ctx.met.contains(c)).collect();
                    let mut pool = if fresh.len() >= n { fresh } else { pool };
                    let mut picks = Vec::new();
                    while picks.len() < n && !pool.is_empty() {
                        st.rng = st.rng.wrapping_mul(0x41C6_4E6D).wrapping_add(12345);
                        let ch = pool.remove(((st.rng >> 16) & 0x7FFF) as usize % pool.len());
                        let c = roster.by_id(ch).map_or(1, |c| c.costumes.len());
                        let mine = roster.characters[ctx.player.0].id == ch;
                        let cos = if mine { menu::free_costume(c, 0, |k| k == ctx.player.1).unwrap_or(0) } else { 0 };
                        picks.push((ch, cos));
                    }
                    let actors: Vec<kumite_game::Actor> = picks.iter().filter_map(|&(c, k)| cached_actor(assets, cache, model_of(c, k)?)).collect();
                    if actors.len() == picks.len() && !actors.is_empty() {
                        st.set_bosses(&mut bout.game, &actors, &picks);
                        bout.set_cpu(1, Some((d, l)));
                        bout.extra_cpu = Some(kumite_sim::ai::Ai::new(d, l, 1));
                        events.extend(std::mem::take(&mut st.events));
                        log::info!("Force: bosses {picks:?}");
                    }
                }
                e => shown.push(e),
            }
        }
    }
    shown
}

/// Each stage's light from stages.json (the original's per-stage table 0x80096C78, as the GTE takes it): the
/// background colour (each channel the ambient >> 4, of 256), the key light's colour (of 256) and its direction (the
/// light matrix's row is the decoded direction negated: towards the light, y up, z flipped into the metres' axes),
/// the material colour (128 = 1).
///
/// The shadows (0x80035F2C): the light the shadow falls from is RotMatrix(0, -A, -B) applied to x, A and B the
/// table's angles at +0x16 and +0x14 (4096 a turn): (cos A cos B, -sin B, sin A cos B) in the game's axes; their
/// colour the table's +0x10 (opaque flat polygons).
fn stage_lights(gd: &Path) -> std::collections::HashMap<usize, (Option<kumite_render::StageLight>, Option<kumite_render::Shadow>, Option<[u8; 3]>)> {
    let json: serde_json::Value = kumite_fs::read(&gd.join("stages.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let f = art::num;
    let rgb = |v: &serde_json::Value| glam::Vec3::new(f(&v[0]), f(&v[1]), f(&v[2])) / 255.0;
    json["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["id"].as_u64()? as usize;
            // the stage's own shadow entry (towards the light, y up), if any: Tekken Tag's, Tekken 2's
            let own = s.get("shadow").map(|sh| {
                let t = &sh["toward"];
                let toward = glam::Vec3::new(f(&t[0]), f(&t[1]), f(&t[2])).normalize_or_zero();
                // (Tekken Tag's: the floor darkened by its `alpha`; arena 14's 0 (the PS2 skips its shadow pass,
                // 0x342A38) taken as its other arenas' 0x40: every arena shows its fighters' shadows)
                let alpha = sh["alpha"].as_f64().map(|a| if a > 0.0 { a.min(1.0) as f32 } else { 0.5 });
                kumite_render::Shadow { toward, floor: 0.0, colour: rgb(&sh["colour"]), alpha, around: None }
            });
            let Some(l) = s.get("light") else {
                return Some((id, (ttt_light(&s["lights"]), own, None)));
            };
            let amb = (l["ambient"].as_u64()? >> 4) as f32 / 256.0;
            let v3 = |v: &serde_json::Value| glam::Vec3::new(f(&v[0]), f(&v[1]), f(&v[2]));
            let kd = &l["key_direction_raw"];
            let toward = glam::Vec3::new(-f(&kd[0]), f(&kd[1]), f(&kd[2])).normalize_or_zero();
            let key = v3(&l["key_color_rgb"]) / 256.0;
            // (light 3 from above: Tekken 2's own colour (0x800709A4), pulsing on Hong Kong; Tekken 3's half the key)
            let bytes = |v: &serde_json::Value| [0, 1, 2].map(|k| v[k].as_u64().unwrap_or(0).min(255) as u8);
            let pulse = l.get("fill_pulse").map(|p| (bytes(&p["from"]), bytes(&p["to"]), p["step"].as_u64().unwrap_or(0) as u32));
            let fill = l.get("fill_rgb").map_or(key * 0.5, |c| v3(c) / 256.0);
            let light = kumite_render::StageLight { ambient: glam::Vec3::splat(amb), key, toward, material: v3(&l["material_rgbc"]) / 128.0, fill, pulse, more: None };
            let sa = &l["shadow_angles"];
            let turn = |v: f32| v * std::f32::consts::TAU / 4096.0;
            let (b, a) = (turn(f(&sa[0])), turn(f(&sa[1])));
            // (the game's axes to the metres': y up, z flipped)
            let shadow = kumite_render::Shadow { toward: glam::Vec3::new(a.cos() * b.cos(), b.sin(), -(a.sin() * b.cos())), floor: 0.0, colour: rgb(&l["unknown_10"]), alpha: None, around: None };
            let blob = l.get("unknown_18").map(|b| [0, 1, 2].map(|k| b[k].as_u64().unwrap_or(0) as u8));
            Some((id, (Some(light), Some(own.unwrap_or(shadow)), blob)))
        })
        .collect()
}

/// Tekken Tag's `lights` (stages.json): towards each of three, their colours and the ambient, 128 = 1.
fn ttt_light(ls: &serde_json::Value) -> Option<kumite_render::StageLight> {
    let v = |a: &serde_json::Value| glam::Vec3::new(art::num(&a[0]), art::num(&a[1]), art::num(&a[2]));
    let lit = |k: usize| (v(&ls["colour"][k]) / 128.0, v(&ls["toward"][k]));
    ls.is_object().then(|| kumite_render::StageLight {
        ambient: v(&ls["ambient"]) / 128.0,
        key: lit(0).0,
        toward: lit(0).1,
        material: glam::Vec3::ONE,
        fill: glam::Vec3::ZERO,
        pulse: None,
        more: Some([lit(1), lit(2)]),
    })
}

/// Tekken Tag's scenes' lights by arena (stages.json `scene_lights`, 0x455170: a fight's fighters and an ending's
/// actors are lit with them, 0x353E60) and each character's grey for light 2 (`fill`, 0x4550C0); none in an older pack.
fn scene_lights(gd: &Path) -> (std::collections::HashMap<usize, kumite_render::StageLight>, Vec<f32>) {
    let json: serde_json::Value = kumite_fs::read(&gd.join("stages.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let lights = json["stages"].as_array().into_iter().flatten().filter_map(|s| Some((s["id"].as_u64()? as usize, ttt_light(&s["scene_lights"])?))).collect();
    (lights, json["fill"].as_array().into_iter().flatten().map(art::num).collect())
}

/// Tekken Force's end on Tekken Tag's message page: `head`, the run's score, each co-op player's; then its RECORDS
/// (the PS1's Force result and GAME OVER go to the ranking; Tekken Tag's GAME OVER to its RECORDS).
fn force_message(head: &str, score: u32, players: &[(usize, u32)]) -> Screen {
    let lines = [head.to_string(), format!("SCORE {score}")].into_iter().chain(players.iter().map(|(n, p)| format!("{n}P {p}"))).collect();
    let then = Box::new(ttt::Page::Records { page: 0, scroll: 0, attract: true });
    Screen::Ttt(Box::new(ttt::Front { page: ttt::Page::Message { lines, frame: 0, then, music: None }, frame: 0 }))
}

/// The stage's light and the fighters' shadows on a camera.
/// Tekken 2's Hong Kong: light 3 goes from colour `a` to `b` and back with the floor's neon on `frame` (0x80070F74,
/// 0x80082664): f = (cos p + 0x1000) / 8 of 1024, p = `step` a frame; each byte a + ((b - a) f + 0x200) / 1024, cut
/// toward 0.
fn pulse_colour(a: [u8; 3], b: [u8; 3], step: u32, frame: u64) -> [u8; 3] {
    let f = (kumite_sim::ball::cos12(((u64::from(step) * frame) & 0xFFF) as i32) + 0x1000) / 8;
    std::array::from_fn(|k| (i32::from(a[k]) + ((i32::from(b[k]) - i32::from(a[k])) * f + 0x200) / 1024).clamp(0, 255) as u8)
}

fn scene_lighting(cam: &mut Camera, scene: &Scene) {
    cam.light = scene.light;
    if let Some(l) = cam.light.as_mut() {
        if let Some((a, b, step)) = l.pulse {
            l.fill = glam::Vec3::from(pulse_colour(a, b, step, scene.frame).map(|c| f32::from(c) / 256.0));
        }
    }
    // (a bolt of arena 4's lightning near the screen's centre: lights 0 and 1 with x and z negated, 0x353758)
    if let (Some(l), true) = (cam.light.as_mut(), scene.weather.as_ref().is_some_and(|w| w.lit())) {
        let flip = |v: glam::Vec3| glam::Vec3::new(-v.x, v.y, -v.z);
        l.toward = flip(l.toward);
        if let Some(m) = l.more.as_mut() {
            m[0].1 = flip(m[0].1);
        }
    }
    // (Tekken Tag's arenas, one z-buffer with the floor: their fog, and drawn on the frame's sRGB bytes as the GS does)
    cam.fog = scene.fog;
    cam.gamma = scene.sky_floor_depth;
    cam.shadow = scene.shadow.filter(|_| shadows_shown(cam));
}

/// Ball's strip's turns: its x and u at each turn's edge (turns of the picture's width). The middle two
/// repeat as the original's; the outer ones mirror them, so a window wider than 4:3 shows no join of the picture's ends.
const STRIP_TURNS: [(f32, f32); 5] = [(-1.0, 1.0), (0.0, 0.0), (1.0, 1.0), (2.0, 2.0), (3.0, 1.0)];

/// Where Ball's strip's x 0 goes, in texels from the screen's middle, for the texel scroll: the 4:3 picture's left
/// edge (184 texels left of the middle) shows texel scroll + 64 in the first repeated turn, or in the second when the
/// join of the turns lies outside the picture nearer its right edge than its left (the mirrored turn on that side).
fn strip_x(scroll: f32) -> f32 {
    let left = (scroll + 64.0).rem_euclid(1024.0);
    let turn = if (328.0..=656.0).contains(&left) { 1024.0 } else { 0.0 };
    -(left + turn + 184.0)
}

/// Force's final stage: the far edge (game z) of the floor its black fill leaves (0x800B4A60, OT 0x3F0 over the
/// floor): rows 20 to 4 above the screen row Y of the floor point 2500 ahead of the eye (0x80082758; H 500, OFY 240,
/// the view's Y row 7122 / 4096), so the floor shows from row Y + 4, where it lies at this z.
fn force_final_floor_z(v: &kumite_sim::camera::View) -> f64 {
    let p = v.pitch as f64 * std::f64::consts::TAU / 4096.0;
    let (s, c, ys, dy) = (p.sin(), p.cos(), 7122.0 / 4096.0, -v.eye[1] as f64);
    let row = |d: f64| 240.0 + 500.0 * ys * (c * dy - s * d) / (s * dy + c * d);
    let q = ((row(2500.0 - v.eye[2] as f64).floor() + 4.0) - 240.0) / 500.0;
    v.eye[2] as f64 + dy * (ys * c - q * s) / (ys * s + q * c)
}

/// The shadows are drawn only while the camera looks no more than 0xEF (21 degrees) up (0x80048E9C's flag
/// 0x800ADFD0: sin(pitch + 0xEF) > 0).
fn shadows_shown(cam: &Camera) -> bool {
    let down = -(cam.target - cam.eye).normalize_or_zero().y.clamp(-1.0, 1.0).asin();
    (down + 0xEF as f32 * std::f32::consts::TAU / 4096.0).sin() > 0.0
}

/// The stage's view for a camera framing two points `pair` (metres; a fight's two fighters, the tag brawl's framing
/// extremes): the backdrop drum (or Ball's strip, an extra stage's drum around the camera) and the floor
/// around their midpoint, the floor's light and patch, an arena's walls (the camera kept over free floor, what
/// stands before the fighters cut away).
fn stage_view(cam: &mut Camera, scene: &Scene, pair: [glam::Vec3; 2], free_cam: bool) {
    // the backdrop drum follows the midpoint, its base below the floor
    let mid = (pair[0] + pair[1]) / 2.0;
    cam.sky = glam::Mat4::from_translation(glam::Vec3::new(mid.x, -scene.sky_base_y, mid.z));
    cam.sky_y_scale = scene.sky_y_scale;
    cam.sky_first = scene.sky_first;
    cam.background = Some(scene.background);
    // Ball's 2D sky strip (0x800B5A48): flat on the screen, `px` rows tall, its bottom on the point `ahead` from the
    // court's middle along the view at the strip's height (the original adds the eye unshifted to the 4096-scaled
    // offset: the point ignores where the eye stands); its left edge at texel scroll + 64, scroll = the eye across
    // the view / 96 less half the yaw. Over the floor (its OT 1008, the floor's further)
    if let Some([ahead, y, px]) = scene.strip {
        let f = glam::Vec2::new(cam.target.x - cam.eye.x, cam.target.z - cam.eye.z).normalize_or_zero();
        let view = cam.view();
        let p = view.transform_point3(glam::Vec3::new(f.x * ahead, -y, f.y * ahead) / kumite_game::UNITS);
        let d = (-p.z).max(0.1);
        // shortcut: the yaw taken from 0, the original's from the round's start (0 on the court)
        let yaw = (-f.x).atan2(-f.y) * 4096.0 / std::f32::consts::TAU;
        let scroll = ((cam.eye.z * f.x - cam.eye.x * f.y) * kumite_game::UNITS / 96.0 - yaw / 2.0).rem_euclid(1024.0);
        let t = (cam.fov_y * 0.5).tan();
        let (kx, ky) = (d * t * 4.0 / 3.0 / 184.0, px * d * t / 240.0);
        let place = glam::Mat4::from_translation(glam::Vec3::new(strip_x(scroll) * kx, p.y, -d)) * glam::Mat4::from_scale(glam::Vec3::new(kx, ky, 1.0));
        cam.sky = view.inverse() * place;
        // (no cut of the floor: the strip covers it far off, and the PS1 shows sand to the screen's foot from the
        // round's far opening shot)
        (cam.sky_y_scale, cam.sky_first, cam.sky_cull) = (1.0, false, false);
    }
    // an arcade stage: its model around the fighters' midpoint (x, z; 0x801D9118 of the arcade program), drawn after
    // the floor, hidden where the floor lies nearer (the helipad's tower below its deck, as the arcade shows it), its
    // ground over the floor (`Camera::sky_scene`)
    if scene.sky_model {
        cam.sky = glam::Mat4::from_translation(glam::Vec3::new(mid.x, 0.0, mid.z));
        (cam.sky_y_scale, cam.sky_first, cam.sky_cull, cam.sky_depth) = (1.0, false, scene.sky_cull, true);
        cam.sky_scene = !scene.sky_floor_depth;
    }
    // Force's backdrop wall, the original's 2D strip (0x800B4914): drawn first, the floor over it up to the wall; not
    // turned by the camera's roll but stepped up along the screen (its posts stay upright)
    if let Some(z) = scene.wall_z {
        let level = glam::camera::rh::view::look_at_mat4(cam.eye, cam.target, glam::Vec3::Y);
        // (x and y scaled so its foot stays on the turned floor's far edge)
        let (sin, cos) = cam.roll.sin_cos();
        let shear = glam::Mat4::from_cols(glam::Vec4::new(cos, sin, 0.0, 0.0), glam::Vec4::new(0.0, 1.0 / cos, 0.0, 0.0), glam::Vec4::Z, glam::Vec4::W);
        cam.sky = cam.view().inverse() * shear * level;
        (cam.sky_y_scale, cam.sky_first, cam.sky_cull) = (1.0, true, false);
        cam.floor_clip = Some([-1e6, 1e6, z, 1e6]);
    }
    // an extra stage (0x80084560): the panorama drum around the camera, drawn first; the floor only on
    // the 10 x 10 tile patch around the midpoint snapped to whole tiles (0x80082E60 / 0x8008364C)
    if scene.camera_drum {
        cam.sky = drum_place(cam);
        (cam.sky_y_scale, cam.sky_first, cam.sky_cull, cam.sky_rows) = (1.0, true, false, true);
    }
    // an arena with walls: the camera stays over the free floor. From the fighters' midpoint towards the eye,
    // the free run h (to 0.3 m short of the first blocked cell); when the eye's distance D does not fit, it
    // rises keeping D (so both fighters stay framed) until it stands over the free floor, looking at the
    // midpoint chest high
    if let (Some(w), false) = (scene.camera_walls.as_ref(), free_cam) {
        let centre = glam::Vec3::new(mid.x, 1.0, mid.z);
        let flat = glam::Vec3::new(cam.eye.x - mid.x, 0.0, cam.eye.z - mid.z);
        let (len, dir) = (flat.length(), flat.normalize_or_zero());
        let mut h = 0.0;
        while h + 0.1 <= len && !w.blocked((mid + dir * (h + 0.1)) * kumite_game::UNITS) {
            h += 0.1;
        }
        if h + 0.1 <= len {
            let room = (h - 0.3).max(0.0);
            let d = (cam.eye - centre).length();
            let up = (room / d).clamp(0.0, 1.0).acos();
            cam.eye = centre + dir * (d * up.cos()) + glam::Vec3::Y * (d * up.sin());
            cam.target = centre;
            cam.cutaway_all = true;
        }
    }
    // an arena with walls: cut away what stands between the camera and the fighters
    cam.near_cut = scene.near_cut;
    scene_lighting(cam, scene);
    if let Some(s) = cam.shadow.as_mut() {
        s.around = Some(pair);
    }
    if scene.walls.is_some() || scene.cutaway {
        let at = |i: usize| glam::Vec3::new(pair[i].x, 0.0, pair[i].z);
        cam.cutaway = Some(([at(0), at(1)], 0.5));
    }
    if let Some([tile, n]) = scene.floor_patch {
        let (cx, cz) = ((mid.x / tile).round() * tile, (mid.z / tile).round() * tile);
        let h = n * tile / 2.0;
        cam.floor_clip = Some([cx - h, cx + h, cz - h, cz + h]);
    }
    cam.floor_levels =
        scene.floor_levels.map(|l| kumite_render::FloorLevels { limits: l.limits, half: l.half, cell: l.cell, window: l.window.unwrap_or([0.0; 2]), reach: l.reach, centre: [mid.x, mid.z] });
    // the floor is laid around the midpoint (0x8004994C), so the arena never ends
    if let Some([px, pz]) = scene.floor_period {
        let snap = |v: f32, p: f32| (v / p).round() * p;
        cam.floor = glam::Mat4::from_translation(glam::Vec3::new(snap(mid.x, px), 0.0, snap(mid.z, pz)));
    }
}

/// An extra stage's drum around the camera, drawn in screen space as the original does (0x80084560): turned by the
/// yaw alone, its rows straight (`Camera::sky_rows`), moved down the screen by 597 tan(pitch) (s5) as the camera
/// looks up (Gun Jack's flight, #353), not turned with the pitch.
fn drum_place(cam: &Camera) -> glam::Mat4 {
    let f = cam.target - cam.eye;
    let flat = glam::Vec3::new(f.x, 0.0, f.z);
    if flat.length() < 1e-3 {
        return glam::Mat4::from_translation(cam.eye);
    }
    // (view space: y moved by tan(pitch) a unit of depth)
    let shift = glam::Mat4::from_cols(glam::Vec4::X, glam::Vec4::Y, glam::Vec4::new(0.0, f.y / flat.length(), 1.0, 0.0), glam::Vec4::W);
    let level = glam::camera::rh::view::look_at_mat4(glam::Vec3::ZERO, flat, glam::Vec3::Y);
    cam.view().inverse() * glam::Mat4::from_rotation_z(cam.roll) * shift * level
}

/// An arcade sky picture's top row on the 480-row screen for a camera pitch (4096 a turn, down positive):
/// `SkyPicture`'s, not held at `max_y` (the arcade's cameras never look up so far, the PS1's win poses do, Gun Jack's
/// flight, #353: the picture follows the pitch, its top row's colour above it, `stage_scene_with`).
fn sky_row(p: &kumite_assets::SkyPicture, pitch: f32) -> f32 {
    let y = -pitch * p.pitchmul / 256.0 + p.ybase;
    p.min_y.map_or(y, |m| y.max(m))
}

/// Round state 9 on the PS1: the fight's last picture holds, still, while what follows loads (vsyncs from the result's
/// end): the arcade cleared 164 (the ending), a Team Battle match 70 (the next member or the results, #347), the next
/// Survival, Arcade or Time Attack opponent as long (the same VS screen's load); 0: none. `cpu`: the sides the CPU
/// plays.
fn load_hold(setup: Option<&menu::FightSetup>, ladder: usize, phase: Phase, cpu: [bool; 2]) -> u32 {
    match (setup, phase) {
        (Some(s), Phase::MatchOver { winner: Some(w) }) if !cpu[w] && cpu[1 - w] && s.mode == Mode::Arcade && s.level + 1 >= ladder => menu::ENDING_HOLD,
        (Some(s), Phase::MatchOver { .. }) if s.mode == Mode::TeamBattle => menu::LOAD_HOLD,
        (Some(s), Phase::MatchOver { winner: Some(w) }) if !cpu[w] && matches!(s.mode, Mode::Arcade | Mode::TimeAttack | Mode::Survival) => menu::LOAD_HOLD,
        _ => 0,
    }
}

/// The pause items shown: screens.json hud.pause.items' CANCEL, COMMAND and RESET (COMMAND only with a pack that has
/// the command lists, format 20); Ball adds ball_items' RULES.
fn pause_items(screens: &serde_json::Value) -> &'static [usize] {
    if screens["hud"]["commands"]["lists"].is_object() {
        &[0, 1, 2]
    } else {
        &[0, 2]
    }
}

/// The game's pause box (0x800780BC): a grey-edged navy box with the items in font 0 (the selected one red),
/// and "nP PAUSE" blinking in font 1 on the side of the player who paused.
/// Ball's rules card (0x800B3BC0): a black shadow, a white border and the card (record 55's picture).
fn draw_rules(ctx: &egui::Context, art: &Art) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("rules")));
    let v = art::Screen::fit(ctx.content_rect());
    let painter = painter.with_clip_rect(v.rect);
    Art::shade(&painter, &v, [60.0, 132.0, 264.0, 220.0], [egui::Color32::BLACK; 4]);
    Art::shade(&painter, &v, [52.0, 120.0, 264.0, 220.0], [egui::Color32::WHITE; 4]);
    if let Some((tex, [w, h])) = art.pic("r055_raw/000.png") {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(tex.id(), v.rect(56.0, 128.0, w as f32, h as f32), uv, egui::Color32::WHITE);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pause(ctx: &egui::Context, art: &Art, items: &[String], shown: &[usize], cursor: usize, player: usize, frame: u64, ball: bool) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("pause")));
    let v = art::Screen::fit(ctx.content_rect());
    let painter = painter.with_clip_rect(v.rect);
    let mut shown: Vec<&str> = shown.iter().map(|&k| items.get(k).map_or("", String::as_str)).collect();
    if ball {
        shown.push(items.get(3).map_or("RULES", String::as_str));
    }
    let n = shown.len() as f32;
    Art::shade(&painter, &v, [147.0, 98.0, 74.0, 9.0 + 20.0 * n], [egui::Color32::from_gray(0xE0); 4]);
    Art::shade(&painter, &v, [148.0, 100.0, 72.0, 5.0 + 20.0 * n], [egui::Color32::from_rgb(0, 0x10, 0x30); 4]);
    for (k, item) in shown.iter().enumerate() {
        // (a game without the fonts' tables, Tekken Tag: OpenKumite's words in egui's font)
        if art.fonts.is_empty() {
            let c = if k == cursor { egui::Color32::from_rgb(255, 80, 60) } else { egui::Color32::WHITE };
            painter.text(v.pos(crate::art::CENTRE, 104.0 + 20.0 * k as f32), egui::Align2::CENTER_TOP, ["CONTINUE", "QUIT", "RULES"][k.min(2)], egui::FontId::proportional(v.rect.height() / 30.0), c);
            continue;
        }
        let colour = if k == cursor { 2 } else { 6 };
        art.text(&painter, &v, 0, colour, crate::art::CENTRE - (9 * item.len() / 2) as f32, 104.0 + 20.0 * k as f32, item, egui::Color32::WHITE);
    }
    if frame & 0x20 != 0 {
        let x = if player == 0 { 32.0 } else { 232.0 };
        let header = art::printf(art.screens["hud"]["pause"]["header"].as_str().unwrap_or_default(), &[player as u32 + 1]);
        art.text(&painter, &v, 1, 5, x, 120.0, &header, egui::Color32::WHITE);
    }
}

/// `--keys`' SELECT (Backspace held for a step; headless only).
const SELECT_KEY: usize = usize::MAX;

/// `--keys "30:start,60:b1,90:shot"`: menu keys (up down left right start back b1..b5) or a screenshot
/// (`shot`) at drawn-frame numbers.
/// `--keys "30:down,40:p3:start"`: frame:key (1P's), or frame:pN:key (player N's).
fn parse_keys(s: &str) -> Result<Vec<(u64, usize, Option<Key>)>> {
    let mut out = Vec::new();
    for item in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let (f, k) = item.split_once(':').with_context(|| format!("--keys item {item:?}: frame:key"))?;
        let (player, k) = match k.split_once(':') {
            Some((p, k)) if p.starts_with('p') => (p[1..].parse::<usize>().context("--keys pN: player 1..4")?.clamp(1, 4) - 1, k),
            _ => (0, k),
        };
        let key = match k {
            "up" => Some(Key::Up),
            "down" => Some(Key::Down),
            "left" => Some(Key::Left),
            "right" => Some(Key::Right),
            "start" => Some(Key::Start),
            "back" => Some(Key::Back),
            "b1" | "b2" | "b3" | "b4" | "b5" => Some(Key::Button(k[1..].parse::<usize>()? - 1)),
            "shot" => None,
            // (SELECT held for one step, headless: a shot's None for the player SELECT_KEY)
            "select" => {
                out.push((f.parse()?, SELECT_KEY, None));
                continue;
            }
            other => anyhow::bail!("--keys: unknown key {other:?}"),
        };
        out.push((f.parse()?, player, key));
    }
    out.sort_by_key(|k| k.0);
    Ok(out)
}

/// `--play "40:2:common_162,90:1:motion_020"`: fight step, player (1/2), animation name of the move to start.
fn parse_play(s: &str) -> Result<Vec<(u64, usize, String)>> {
    let mut out = Vec::new();
    for item in s.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let mut parts = item.splitn(3, ':');
        let (Some(f), Some(p), Some(anim)) = (parts.next(), parts.next(), parts.next()) else { anyhow::bail!("--play item {item:?}: step:player:anim") };
        let player: usize = p.parse()?;
        anyhow::ensure!((1..=2).contains(&player), "--play: player 1 or 2");
        out.push((f.parse()?, player - 1, anim.to_string()));
    }
    out.sort_by_key(|p| p.0);
    Ok(out)
}

/// A background person's built character, cached process-wide by its model
/// and motion files (round 31). Immutable once built; `None` (a missing or
/// bad file) is cached too and warned once, where before every stage load
/// re-parsed the glb and re-warned.
fn people_character(model_file: &Path, motion_files: &[std::path::PathBuf], stage: usize, k: u64) -> Option<Arc<kumite_assets::Character>> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<std::collections::HashMap<(std::path::PathBuf, Vec<std::path::PathBuf>), Option<Arc<kumite_assets::Character>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let key = (model_file.to_path_buf(), motion_files.to_vec());
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return hit.clone();
        }
    }
    let built = kumite_assets::Character::load(model_file).map_err(|e| log::warn!("stage {stage}'s person {k}: {e:#}")).ok().map(|mut ch| {
        for file in motion_files {
            if let Err(e) = kumite_fs::read(file).map_err(anyhow::Error::from).and_then(|b| ch.add_motions(&b)) {
                log::warn!("stage {stage}'s motion {}: {e:#}", file.display());
            }
        }
        Arc::new(ch)
    });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, built.clone());
    }
    built
}

/// Whether a caller that will replace `Scene.people` still needs the arena's
/// default crowd loaded (round 35, Manus load audit).
fn should_load_default_people(people_overridden: bool) -> bool {
    !people_overridden
}

/// The effect atlas from the converted hit-spark sheets' index maps (EXE pictures 007 / 008); `smooth`: filtered, as
/// the PS2 draws Tekken Tag's characters' sheets (PCSX2's Devil's eye flare shows no texel steps).
fn effect_atlas(r: &Renderer, file: &Path, smooth: bool) -> Option<Arc<kumite_render::Texture>> {
    // the effect cells in the game's palettes (export_effects)
    let mut dec = png::Decoder::new(std::io::Cursor::new(kumite_fs::read(file).ok()?));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = &buf[..(info.width * info.height * 4) as usize];
    (info.color_type == png::ColorType::Rgba).then(|| if smooth { r.texture_smooth(info.width, info.height, rgba) } else { r.texture(info.width, info.height, rgba) })
}

/// An arcade stage's sky for the camera (`SkyPicture`): the panorama scrolled by the yaw and moved by the pitch, the
/// plain colours above and below it, as the renderer's backdrop (the 4:3 picture's space; rows of its 480, columns
/// of its 512).
fn sky_backdrop(cam: &Camera, scene: &Scene) -> Vec<(Arc<kumite_render::Texture>, Vec<StaticVertex>)> {
    let Some((p, picture, [w, h], white)) = scene.sky_picture.as_ref() else { return Vec::new() };
    let f = (cam.target - cam.eye).normalize_or_zero();
    let turn = 4096.0 / std::f32::consts::TAU;
    let (yaw, pitch) = (f.x.atan2(-f.z) * turn, -f.y.clamp(-1.0, 1.0).asin() * turn);
    // a full turn in columns: 512 a `fov`; a picture of a whole number of tiles just short of that (two of the
    // arcade game's, where its sky jumps as the yaw wraps) is turned once a turn instead: no jump, 2 % slower at most
    let turn = 512.0 * 360.0 / p.fov;
    let scroll = yaw / 4096.0 * if (turn - w).abs() < 64.0 { *w } else { turn };
    let y = sky_row(p, pitch);
    // (x to either side of the picture: a window up to four times as wide)
    const SIDE: f32 = 4.0;
    let quad = |rows: [f32; 2], u: [f32; 2], v: [f32; 2], colour: [f32; 3]| -> Vec<StaticVertex> {
        let at = |x: f32, k: usize| StaticVertex {
            pos: [x, 1.0 - rows[k] / 240.0, 0.0],
            uv: [if x < 0.0 { u[0] } else { u[1] }, v[k]],
            color: [colour[0], colour[1], colour[2], 1.0],
            cell: [0.0; 4],
            normal: [0.0; 4],
        };
        vec![at(-SIDE, 0), at(-SIDE, 1), at(SIDE, 0), at(SIDE, 0), at(-SIDE, 1), at(SIDE, 1)]
    };
    // (a colour of the game's, as the textures' are: to the linear light the picture is drawn in)
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let plain = |c: [u8; 3]| c.map(|x| lin(x as f32 / 255.0));
    let mut out = Vec::new();
    let column = |x: f32| (scroll + (x + 1.0) * 256.0) / w;
    if let (Some(c), true) = (p.top, y > 0.0) {
        out.push((white.clone(), quad([0.0, y], [0.5; 2], [0.5; 2], plain(c))));
    }
    out.push((picture.clone(), quad([y, y + h], [column(-SIDE), column(SIDE)], [0.0, 1.0], [1.0; 3])));
    // (to the screen's foot: the floor below row 360 is off the screen when the camera looks up)
    if let (Some(c), true) = (p.bottom, y + h < 480.0) {
        out.push((white.clone(), quad([(y + h).max(0.0), 480.0], [0.5; 2], [0.5; 2], plain(c))));
    }
    out
}

/// Effect sprites as triangles: camera-facing quads, or quads flat on the floor (turned by their angle).
fn effect_quads(sprites: &[kumite_game::vfx::Sprite], (cols, rows): (u32, u32), cam: &Camera, alpha: &mut Vec<StaticVertex>, add: &mut Vec<StaticVertex>, blend: &mut Vec<StaticVertex>) {
    use kumite_game::vfx::Blend;
    let forward = (cam.target - cam.eye).normalize_or_zero();
    let right = forward.cross(glam::Vec3::Y).normalize_or_zero();
    let up = right.cross(forward).normalize_or_zero();
    // (2D sprites: upright on the screen whatever the camera's roll)
    let (sin, cos) = cam.roll.sin_cos();
    let (right, up) = (right * cos - up * sin, right * sin + up * cos);
    for s in sprites {
        // drawn `nearer` the camera along the line of sight, scaled to keep its place and size on screen
        let depth = (s.pos - cam.eye).dot(forward);
        let k = if depth > s.nearer + 0.1 { (depth - s.nearer) / depth } else { 1.0 };
        let pos = cam.eye + (s.pos - cam.eye) * k;
        let h = s.size * 0.5 * k;
        let (cx, cy) = ((s.cell % cols) as f32, (s.cell / cols) as f32);
        let (mut u0, v0) = (cx / cols as f32, cy / rows as f32);
        let (mut u1, v1) = (u0 + 1.0 / cols as f32, v0 + 1.0 / rows as f32);
        if s.mirror {
            std::mem::swap(&mut u0, &mut u1);
        }
        let corner = |dx: f32, dy: f32, u: f32, v: f32| StaticVertex { pos: (pos + right * dx * h + up * dy * h).to_array(), uv: [u, v], color: s.color, cell: [0.0; 4], normal: [0.0; 4] };
        let quad = [corner(-1.0, 1.0, u0, v0), corner(1.0, 1.0, u1, v0), corner(-1.0, -1.0, u0, v1), corner(1.0, -1.0, u1, v1)];
        let out = match s.blend {
            Blend::Add => &mut *add,
            Blend::Half => &mut *alpha,
            Blend::Alpha => &mut *blend,
        };
        out.extend([quad[0], quad[2], quad[1], quad[1], quad[2], quad[3]]);
    }
}

/// Strips along segments (Devil's beam), as wide across the picture as their half width each side, added.
fn ribbon_quads<'a>(ribbons: impl Iterator<Item = &'a kumite_game::vfx::Ribbon>, (cols, rows): (u32, u32), cam: &Camera, add: &mut Vec<StaticVertex>) {
    for b in ribbons {
        // across the segment as the eye sees it
        let side = (b.to - b.from).cross(cam.eye - (b.from + b.to) * 0.5).normalize_or_zero() * b.half;
        let (u0, v0) = ((b.cell % cols) as f32 / cols as f32, (b.cell / cols) as f32 / rows as f32);
        let (u1, v1) = (u0 + 1.0 / cols as f32, v0 + 1.0 / rows as f32);
        let corner = |p: glam::Vec3, u: f32, v: f32| StaticVertex { pos: p.to_array(), uv: [u, v], color: [b.level, b.level, b.level, 1.0], cell: [0.0; 4], normal: [0.0; 4] };
        let q = [corner(b.from - side, u0, v0), corner(b.to - side, u1, v0), corner(b.from + side, u0, v1), corner(b.to + side, u1, v1)];
        add.extend([q[0], q[2], q[1], q[1], q[2], q[3]]);
    }
}

fn unix_time() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Save a captured frame as `openkumite_screenshots/shot_<time>_<n>.png`.
fn save_screenshot(img: &kumite_render::Image) -> Result<std::path::PathBuf> {
    let dir = Path::new("openkumite_screenshots");
    std::fs::create_dir_all(dir)?;
    let mut n = 0;
    let path = loop {
        let p = dir.join(format!("shot_{}_{n}.png", unix_time()));
        if !p.exists() {
            break p;
        }
        n += 1;
    };
    write_png(&path, img)?;
    Ok(path)
}

fn write_png(path: &Path, img: &kumite_render::Image) -> Result<()> {
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&img.rgba)?;
    Ok(())
}

impl App {
    /// The window and renderer are ready: the overlay, the sandbox fight, the clock.
    fn start(&mut self, event_loop: &ActiveEventLoop, window: Arc<Window>, mut renderer: Renderer) {
        // (in a browser the canvas may have been resized while the GPU was being set up)
        let size = window.inner_size();
        renderer.resize(size.width, size.height);
        self.egui = Some(EguiLayer::new(renderer.device(), renderer.overlay_format(), Some(&window)));
        if self.sandbox {
            if let Err(e) = self.load(&renderer, None, Vec::new()) {
                log::error!("loading the fight: {e:#}");
                event_loop.exit();
            }
        }
        self.renderer = Some(renderer);
        self.window = Some(window);
        self.last = Instant::now();
        self.refit();
        // (applied: later refits keep what the player chooses)
        self.graphics_preset = None;
    }

    /// The Game data screen's window taken over (made at that screen's size, windowed): the settings' size, full
    /// screen and rendering put on it, as a window of the game's own is made with them.
    pub(crate) fn take_window(&mut self) {
        if let Some(w) = &self.window {
            self.graphics.apply(w);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.fullscreen_pending = self.graphics.display != graphics::DisplayMode::Window;
        }
        if let Some(r) = self.renderer.as_mut() {
            r.set_settings(self.graphics.render());
        }
    }

    /// The display and the GPU as they are now (the window may have moved to another screen, the page resized).
    fn query_display(&mut self) {
        let monitor = self.window.as_ref().and_then(|w| w.current_monitor().or_else(|| w.primary_monitor()));
        let max = self.renderer.as_ref().map_or(u32::MAX, Renderer::max_texture);
        self.display = graphics::Display::query(monitor, max);
        self.display.gpu = self.renderer.as_ref().map_or(graphics::Gpu::Unknown, |r| graphics::Gpu::of(r.device_type()));
    }

    /// `--graphics recommended|default` for the display as now known, the command line's other options over it.
    fn preset_graphics(&self) -> Option<graphics::Graphics> {
        let base = self.display.preset_over(self.graphics_preset?, &self.graphics);
        let args = &self.graphics_args;
        let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        let g = base.clone().with_args(arg, |name| args.iter().any(|a| a == name)).unwrap_or(base);
        Some(self.display.fit(g))
    }

    /// Settings the display and the GPU can show, applied (not saved: the save keeps what was chosen).
    fn refit(&mut self) {
        self.query_display();
        let g = self.preset_graphics().unwrap_or_else(|| self.display.fit(self.graphics.clone()));
        if g != self.graphics {
            log::info!("graphics fitted to the display: {g:?}");
            self.apply_graphics(&g);
            self.graphics = g;
        }
    }

    /// In a browser: full screen asked for before, now on the player's input (the browser allows it then).
    #[cfg(target_arch = "wasm32")]
    fn enter_pending_fullscreen(&mut self) {
        if let (true, Some(w)) = (self.fullscreen_pending, self.window.as_ref()) {
            if w.fullscreen().is_none() && self.graphics.display != graphics::DisplayMode::Window {
                w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
            }
        }
    }

    /// The browser made full screen by the player (not by the game).
    fn page_full_screen(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self.page_fullscreen && self.graphics.display == graphics::DisplayMode::Window;
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    /// In a browser: the page's view changed (the browser window resized, made full screen by the player or back):
    /// the resolutions offered follow it; the browser full screen, the canvas fills it.
    #[cfg(target_arch = "wasm32")]
    fn watch_page(&mut self) {
        let Some(w) = web_sys::window() else { return };
        let num = |v: Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>| v.ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
        let view = [num(w.inner_width()), num(w.inner_height())];
        let api = w.document().is_some_and(|d| d.fullscreen_element().is_some());
        if (view == self.page_view && api == self.page_api) || view[0] == 0 || view[1] == 0 {
            return;
        }
        self.page_view = view;
        self.page_api = api;
        self.query_display();
        // full screen by the browser (F11, its menu): its display mode, or its window covering the screen (both in
        // device-independent pixels, whatever the page's zoom), or an element other than our canvas full screen
        let mode = w.match_media("(display-mode: fullscreen)").ok().flatten().is_some_and(|m| m.matches());
        let covers = w.screen().ok().is_some_and(|sc| {
            let (sw, sh) = (sc.width().unwrap_or(i32::MAX), sc.height().unwrap_or(i32::MAX));
            num(w.outer_width()) as i32 >= sw && num(w.outer_height()) as i32 >= sh
        });
        let ours = self.window.as_ref().is_some_and(|w| w.fullscreen().is_some());
        let full = !ours && (mode || covers || api);
        if full != self.page_fullscreen {
            log::info!("browser full screen: {full} (page {}x{})", view[0], view[1]);
        }
        self.page_fullscreen = full;
        if self.graphics.display != graphics::DisplayMode::Window {
            return;
        }
        let g = self.display.fit(self.graphics.clone());
        self.size_canvas(&g);
        if g != self.graphics {
            if let Some(r) = self.renderer.as_mut() {
                r.set_settings(g.render());
            }
            self.graphics = g;
        }
    }

    /// In a browser, a window: the canvas at the chosen size, or filling the browser's full screen.
    #[cfg(target_arch = "wasm32")]
    fn size_canvas(&self, g: &graphics::Graphics) {
        let Some(w) = self.window.as_ref() else { return };
        let [cw, ch] = if self.page_fullscreen { self.page_view } else { g.resolution };
        let _ = w.request_inner_size(winit::dpi::LogicalSize::new(cw as f64, ch as f64));
    }

    /// Put settings into effect: the window (full screen, size), the renderer.
    fn apply_graphics(&mut self, g: &graphics::Graphics) {
        let window_changed = g.display != self.graphics.display || g.resolution != self.graphics.resolution;
        if let (true, Some(w)) = (window_changed, self.window.as_ref()) {
            g.apply(w);
            // (the browser full screen by the player: the canvas keeps filling it)
            #[cfg(target_arch = "wasm32")]
            if g.display == graphics::DisplayMode::Window && self.page_fullscreen {
                self.size_canvas(g);
            }
            // a browser enters full screen only on the player's input: asked again on the next one
            #[cfg(target_arch = "wasm32")]
            {
                self.fullscreen_pending = g.display != graphics::DisplayMode::Window;
            }
        }
        if let Some(r) = self.renderer.as_mut() {
            r.set_settings(g.render());
        }
    }
}

impl App {
    /// The window, and the renderer (in a browser it arrives later, `about_to_wait`).
    fn on_resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            // Android, back from the background: the window is new, its surface made again
            #[cfg(target_os = "android")]
            if let (true, Some(w)) = (std::mem::take(&mut self.suspended), self.window.clone()) {
                let size = w.inner_size();
                if let Err(e) = self.renderer.as_mut().map_or(Ok(()), |r| r.set_surface(Some(w.into()), size.width, size.height)) {
                    log::error!("the window's surface could not be made again: {e:#}");
                    event_loop.exit();
                }
                if let Some(a) = &self.audio {
                    a.pause(false);
                }
            }
            return;
        }
        // the settings fitted to the screen the window opens on (the GPU's limit follows with the renderer)
        let monitor = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next());
        self.display = graphics::Display::query(monitor.clone(), u32::MAX);
        self.graphics = self.preset_graphics().unwrap_or_else(|| self.display.fit(self.graphics.clone()));
        #[cfg(target_arch = "wasm32")]
        {
            self.fullscreen_pending = self.graphics.display != graphics::DisplayMode::Window;
        }
        let attrs = self.graphics.window_attributes(Window::default_attributes().with_title("OpenKumite"), monitor);
        // Windows: the title bar's and the taskbar's icon, the .exe's own (app/openkumite.rc)
        #[cfg(windows)]
        let attrs = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            match winit::window::Icon::from_resource(1, None) {
                Ok(icon) => attrs.with_window_icon(Some(icon.clone())).with_taskbar_icon(Some(icon)),
                Err(e) => {
                    log::warn!("no window icon: {e}");
                    attrs
                }
            }
        };
        // in a browser: a canvas added to the page
        #[cfg(target_arch = "wasm32")]
        let attrs = winit::platform::web::WindowAttributesExtWebSys::with_append(attrs, true);
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("no window: {e}");
                eprintln!("OpenKumite: no window could be opened ({e})");
                #[cfg(target_arch = "wasm32")]
                page_error(&format!("The game did not start: no canvas could be made ({e})"));
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut renderer = match Renderer::new(window.clone(), size.width, size.height) {
                Ok(r) => r,
                Err(e) => {
                    log::error!("no renderer: {e:#}");
                    eprintln!("OpenKumite: the graphics could not start ({e:#})");
                    event_loop.exit();
                    return;
                }
            };
            renderer.set_settings(self.graphics.render());
            // (a device bisect run: the passes to skip and the per-phase timings, from KUMITE_SKIP or a
            // kumite_skip.txt beside the log or in the save dir — Android cannot set environment
            // variables, and the user puts the file beside the log they extract (round 29: reading
            // only the internal save dir meant the round-28 write-probe never ran). The startup log
            // line names the file and words, or the paths checked when none was found. Nothing is
            // skipped and nothing is profiled by default; KUMITE_PROFILE alone profiles with no skips.)
            let toggles = {
                let from_env = kumite_render::diag::PassToggles::from_env();
                if from_env != kumite_render::diag::PassToggles::default() {
                    log::info!("kumite toggles from KUMITE_SKIP: {}", from_env.active_names().join(" "));
                    from_env
                } else if let Some((path, text)) = read_config_file("kumite_skip.txt") {
                    match kumite_render::diag::PassToggles::parse(&text) {
                        Ok(parsed) => {
                            log::info!("kumite toggles from {}: {}", path.display(), if parsed.active_names().is_empty() { "(none)".to_string() } else { parsed.active_names().join(" ") });
                            parsed
                        }
                        Err(e) => {
                            log::warn!("kumite toggles from {}: {e}; nothing skipped", path.display());
                            kumite_render::diag::PassToggles::default()
                        }
                    }
                } else {
                    let checked: Vec<String> = config_dirs().iter().map(|d| d.join("kumite_skip.txt").display().to_string()).collect();
                    log::info!("kumite toggles: no kumite_skip.txt found (checked {})", checked.join(", "));
                    kumite_render::diag::PassToggles::default()
                }
            };
            renderer.set_toggles(toggles);
            // (the diagnostic log turns the profiler on too: the
            // CallBreakdown, the core histogram and the select-load/select-gpu
            // lines only print when profiling, and Android cannot set
            // KUMITE_PROFILE — logging on means profiling on; round 22, Job 0)
            if toggles != kumite_render::diag::PassToggles::default() || std::env::var("KUMITE_PROFILE").is_ok() || crate::filelog::is_enabled() {
                renderer.set_profiler(60);
            }
            self.start(event_loop, window, renderer);
        }
        // a browser cannot wait for the GPU: the renderer arrives later (`about_to_wait`)
        #[cfg(target_arch = "wasm32")]
        {
            let slot = self.pending_renderer.clone();
            let render = self.graphics.render();
            let w = window.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match Renderer::new_async(w, size.width.max(1), size.height.max(1)).await {
                    Ok(mut r) => {
                        r.set_settings(render);
                        *slot.borrow_mut() = Some(r)
                    }
                    Err(e) => {
                        log::error!("renderer: {e:#}");
                        page_error(&format!("The graphics could not start (WebGPU or WebGL 2 is needed): {e:#}"));
                    }
                }
            });
            self.window = Some(window);
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.guarded(|app| app.on_resumed(event_loop));
        // (a panic before the window was kept: nothing to go back to)
        if self.window.is_none() {
            event_loop.exit();
        }
    }
    /// Android: the app sent to the background, its window gone: the surface dropped, the music held, nothing drawn
    /// or stepped until `resumed`.
    #[cfg(target_os = "android")]
    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        self.suspended = true;
        if let Some(r) = self.renderer.as_mut() {
            let _ = r.set_surface(None, 0, 0);
        }
        if let Some(a) = &self.audio {
            a.pause(true);
        }
        if let Some(g) = self.gamepads.as_mut() {
            g.lift_fingers();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // (a bug here does not end the game: back to the main menu)
        self.guarded(|app| app.on_window_event(event_loop, event));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let (Some(d), Some(path)) = (&self.demo_rec, &self.demo_out) {
            match d.save(path) {
                Ok(()) => log::info!("demo saved: {} ({} steps)", path.display(), d.len()),
                Err(e) => log::error!("saving the demo: {e:#}"),
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.guarded(|app| app.on_about_to_wait(event_loop));
    }
}

impl App {
    fn on_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        // Android: a gamepad's buttons and d-pad come as keys, the pad's own (gamepad_android.rs), not the keyboard's
        // (Android's back, the gesture or the button: the game's back, as Esc)
        #[cfg(target_os = "android")]
        if let WindowEvent::KeyboardInput { device_id, event: KeyEvent { physical_key, state, repeat, .. }, .. } = &event {
            if *physical_key == android::BACK {
                // (the touch controls' editor open: back closes it)
                if let Some(g) = self.gamepads.as_mut().filter(|g| g.touch.edit.is_some()) {
                    if *state == ElementState::Pressed {
                        android::close_touch_editor(g, &mut self.debug);
                    }
                } else if *state == ElementState::Pressed && !repeat && !self.input_key(0, Key::Back) {
                    event_loop.exit();
                }
                return;
            }
            if self.gamepads.as_mut().is_some_and(|g| g.key(*device_id, *physical_key, *state == ElementState::Pressed, *repeat)) {
                return;
            }
        }
        // Android: a finger on the on-screen pad is the pad's; on the game's own buttons (Game data, a replay list), theirs
        #[cfg(target_os = "android")]
        if let (WindowEvent::Touch(t), Some(w), Some(g)) = (&event, self.window.as_ref(), self.gamepads.as_mut()) {
            let (size, dp, x, y) = (w.inner_size(), w.scale_factor() as f32, t.location.x as f32, t.location.y as f32);
            // (egui's root layer, the background, is under every point: the buttons' areas are above it)
            let area = self.egui.as_ref().and_then(|e| e.ctx.layer_id_at(egui::pos2(x / dp, y / dp)));
            let on_ui = t.phase == winit::event::TouchPhase::Started && area.is_some_and(|l| l.order != egui::Order::Background);
            if !on_ui && g.finger(t.id, t.phase, x, y, size.width as f32, size.height as f32, dp) {
                return;
            }
        }
        let consumed = match (&mut self.egui, &self.window) {
            (Some(e), Some(w)) => e.on_event(w, &event),
            _ => false,
        };
        let ui_keyboard = self.egui.as_ref().is_some_and(|e| e.wants_keyboard());
        let ui_pointer = self.egui.as_ref().is_some_and(|e| e.wants_pointer());
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(s) => {
                if let Some(r) = self.renderer.as_mut() {
                    r.resize(s.width, s.height);
                }
                // in a browser: full screen entered, or left by the browser (Esc): the setting follows
                #[cfg(target_arch = "wasm32")]
                if let Some(w) = &self.window {
                    let full = w.fullscreen().is_some();
                    if full {
                        self.fullscreen_pending = false;
                    } else if !self.fullscreen_pending && self.graphics.display != graphics::DisplayMode::Window {
                        let mut g = self.graphics.clone();
                        g.display = graphics::DisplayMode::Window;
                        self.set_graphics(g.clone());
                        if let Some(Screen::Graphics(m)) = self.screen.as_mut() {
                            m.settings = g;
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key: PhysicalKey::Code(code), state, repeat, ref text, .. }, .. } => {
                // (a system dialog just closed: the key that closed it is not the game's)
                if self.keys_after.is_some_and(|t| Instant::now() < t) {
                    return;
                }
                // ONLINE's code / address being typed: the letters and digits go there, not to the controls
                if let Some(Screen::Online(o)) = self.screen.as_mut() {
                    if o.typing() && state == ElementState::Pressed {
                        if code == KeyCode::Backspace {
                            o.type_char('\u{8}');
                            return;
                        }
                        if let Some(c) = text.as_ref().and_then(|t| t.chars().next()).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':')) {
                            o.type_char(c);
                            return;
                        }
                    }
                }
                #[cfg(target_arch = "wasm32")]
                if state == ElementState::Pressed {
                    self.enter_pending_fullscreen();
                }
                // R (with --debug): held, the fight runs backwards; a tap while paused goes one frame back
                if code == KeyCode::KeyR && self.debug.enabled && !ui_keyboard && self.net.is_none() {
                    self.debug.rewinding = state == ElementState::Pressed;
                    if state == ElementState::Pressed && !repeat && self.debug.paused && !self.rewind() {
                        self.debug.say("nothing to rewind");
                    }
                    return;
                }
                // the soft reset on the keyboard: a START key held (Enter, the layouts' START) and Esc / Backspace
                if state == ElementState::Pressed && !repeat && matches!(code, KeyCode::Escape | KeyCode::Backspace) {
                    let starts = self.records.controls.keyboard.iter().flat_map(|l| l.keys_of(controls::Command::Start).to_vec()).chain([KeyCode::Enter]);
                    if starts.into_iter().any(|k| self.keys.contains(&k)) && self.soft_reset() {
                        return;
                    }
                }
                // KEY CONFIG waiting for a key: the key itself, before any layout
                if state == ElementState::Pressed && !repeat {
                    if let Some(Screen::Keyboard(k)) = self.screen.as_mut().filter(|s| matches!(s, Screen::Keyboard(k) if k.waiting)) {
                        if let Some(o) = k.capture(code) {
                            self.outcome(o);
                        }
                        return;
                    }
                }
                if state == ElementState::Pressed && !ui_keyboard && self.replay_hotkey(code, repeat) {
                    return;
                }
                if state == ElementState::Pressed && !repeat && !ui_keyboard && self.hotkey(code) {
                    return;
                }
                if (consumed || ui_keyboard) && state == ElementState::Pressed {
                    return; // typing into the debug panel
                }
                // menus (and the pause menu): Esc / Enter always; the other keys only outside the fight
                let in_menu = self.in_menu();
                if state == ElementState::Pressed && !repeat {
                    // Force: P2's START key (right Shift / numpad Enter) is the second player's (the co-op join)
                    let p2_start = (self.force_fight() || self.arcade_keys().0) && self.records.controls.keyboard[1].commands_of(code).any(|c| c == controls::Command::Start);
                    let mapped = self.records.controls.menu_key(code);
                    if let Some(k) = if p2_start { Some(Key::Start) } else { mapped.map(|m| m.1) } {
                        // on the VS select screen the second keyboard layout moves P2's cursor
                        // (KEY CONFIGURATION: each layout drives its player's panel)
                        let versus = matches!(&self.screen, Some(Screen::Select(s)) if s.mode == Mode::Versus || s.joined.is_some())
                            || matches!(&self.screen, Some(Screen::Ttt(f)) if matches!(&f.page, ttt::Page::Select(s) if s.sides[1].player == Some(1)))
                            || matches!(&self.screen, Some(Screen::Grid(_) | Screen::KeyConfig(_)));
                        let player = usize::from(versus && mapped.is_some_and(|m| m.0 == 1) || p2_start);
                        if (in_menu || matches!(k, Key::Back | Key::Start)) && !self.input_key(player, k) {
                            event_loop.exit();
                        }
                    }
                }
                match state {
                    ElementState::Pressed => {
                        self.keys.insert(code);
                        self.tapped.insert(code);
                    }
                    ElementState::Released => {
                        self.keys.remove(&code);
                    }
                }
            }
            // replay files dropped on the window: imported
            WindowEvent::DroppedFile(path) if path.extension().is_some_and(|e| e == files::REPLAY.ext) => {
                if let Ok(bytes) = std::fs::read(&path) {
                    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    self.import_replays(vec![(name, bytes)]);
                }
            }
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.debug.rewinding = false;
            }
            WindowEvent::MouseInput { state, button: button @ (MouseButton::Left | MouseButton::Right), .. } => {
                #[cfg(target_arch = "wasm32")]
                if state == ElementState::Pressed {
                    self.enter_pending_fullscreen();
                }
                self.drag = (state == ElementState::Pressed && !ui_pointer && self.debug.free_cam.is_some()).then_some(self.cursor);
                self.drag_pan = button == MouseButton::Right;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
                if let (Some((x, y)), Some(fc)) = (self.drag, self.debug.free_cam.as_mut()) {
                    let (dx, dy) = ((position.x - x) as f32, (position.y - y) as f32);
                    if self.drag_pan {
                        // right drag moves the orbit centre in the view plane
                        let right = glam::Vec3::new(fc.yaw.cos(), 0.0, -fc.yaw.sin());
                        fc.pan += (-right * dx + glam::Vec3::Y * dy) * fc.distance * 0.0015;
                    } else {
                        fc.yaw -= dx * 0.008;
                        // drag up raises the camera; it stays above the floor
                        fc.pitch = (fc.pitch - dy * 0.008).clamp(0.03, 1.5);
                    }
                    self.drag = Some(self.cursor);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if !ui_pointer => {
                if let Some(fc) = self.debug.free_cam.as_mut() {
                    let d = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y,
                        MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                    };
                    fc.distance = (fc.distance * (1.0 - d * 0.1)).clamp(1.0, 40.0);
                }
            }
            WindowEvent::RedrawRequested if self.suspended => {}
            WindowEvent::RedrawRequested => {
                // the frame at the window's size: a mode change can come without its Resized (leaving an exclusive
                // full screen, a window made at another size), and the frame would stay stretched at the old one
                if let (Some(r), Some(w)) = (self.renderer.as_mut(), &self.window) {
                    let (s, max) = (w.inner_size(), r.max_texture());
                    if r.size() != [s.width.min(max), s.height.min(max)] {
                        r.resize(s.width, s.height);
                    }
                }
                // gamepad buttons drive the menus like the keyboard; so do scripted keys (--keys)
                let pressed = self.gamepads.as_mut().map(|g| g.poll(&self.records.controls)).unwrap_or_default();
                // (Tekken Tag's select: a shoulder button is the fifth, costume 4's: 0x3CA428)
                let ttt_select = matches!(&self.screen, Some(Screen::Ttt(f)) if matches!(f.page, ttt::Page::Select(_)));
                let shoulder = |b: controls::PadButton| {
                    use controls::PadButton as B;
                    (ttt_select && matches!(b, B::L1 | B::R1 | B::L2 | B::R2)).then_some(Key::Button(4))
                };
                let mut keys: Vec<(usize, Key)> = pressed.iter().filter_map(|&(p, b, k)| Some((p, k.or_else(|| shoulder(b))?))).filter(|(p, _)| *p < 4).collect();
                // the soft reset: START held, SELECT pressed (L1 / R1 may be held too)
                if pressed.iter().any(|&(p, b, _)| {
                    b == controls::PadButton::Select
                        && self.gamepads.as_ref().and_then(|g| g.held()[p].clone()).is_some_and(|held| {
                            use controls::PadButton as B;
                            held.contains(&B::Start) && held.iter().all(|b| matches!(b, B::Start | B::Select | B::L1 | B::R1))
                        })
                }) && self.soft_reset()
                {
                    keys.clear();
                }
                // KEY CONFIGURATION: the buttons each player's pad holds open their lists
                if let Some(Screen::KeyConfig(k)) = self.screen.as_mut() {
                    let held = self.gamepads.as_ref().map(|g| g.held()).unwrap_or_default();
                    k.hold([held[0].as_deref(), held[1].as_deref()]);
                    // (a pad's face buttons on SETTING hold, they do not pick)
                    let on_setting = [k.on_setting(0), k.on_setting(1)];
                    keys.retain(|(p, key)| !(matches!(key, Key::Button(_)) && on_setting[(*p).min(1)]));
                }
                self.frames += 1;
                while self.key_script.first().is_some_and(|(f, _, _)| *f <= self.frames) {
                    match self.key_script.remove(0) {
                        (_, p, Some(k)) => keys.push((p, k)),
                        (_, SELECT_KEY, None) => {}
                        (_, _, None) => self.debug.actions.push(Action::Screenshot),
                    }
                }
                if self.quit_in == Some(0) {
                    event_loop.exit();
                }
                if self.quit_after.is_some_and(|q| self.frames >= q) {
                    let fight = self.fight.as_ref().map(|f| (f.bout.phase, f.bout.game.fight.frame, f.bout.wins));
                    log::info!("quitting after {} drawn frames, {} fight steps; fight {fight:?}; occluded frames {}", self.frames, self.steps, self.debug.stats.skipped);
                    event_loop.exit();
                }
                for (player, k) in keys {
                    let in_menu = self.in_menu();
                    if (in_menu || matches!(k, Key::Back | Key::Start)) && !self.input_key(player, k) {
                        event_loop.exit();
                    }
                }
                let now = Instant::now();
                // (online: no debug pause or speed: the others run at 60 a second)
                if self.net.is_some() {
                    (self.debug.paused, self.debug.speed, self.debug.rewinding) = (false, 1.0, false);
                }
                // a match over here: its session a while more, its last inputs sent again
                if let Some(l) = self.net_linger.as_mut() {
                    l.net.poll();
                    if let (Some(room), Some(session)) = (self.room.as_ref(), l.session) {
                        if l.sent.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
                            room.link.borrow_mut().resend_inputs(session);
                            l.sent = Some(Instant::now());
                        }
                    }
                    if l.since.elapsed() >= LINGER {
                        self.net_linger = None;
                    }
                }
                let steps = self.debug.steps_for(&mut self.lag, now - self.last, STEP);
                // (Android, the touch controls' editor open: the game waits; online the others play on)
                #[cfg(target_os = "android")]
                let steps = if self.net.is_none() && self.gamepads.as_ref().is_some_and(|g| g.touch.edit.is_some()) { 0 } else { steps };
                self.last = now;
                // (round 28: time only the step loop — the profiler's `step` span runs to
                // the next mark, so it overstates the per-step cost the catch-up loop
                // amplifies. Recorded and logged only while profiling, with the frame
                // profile; `animate` runs in `draw`, once a frame, not inside a step.)
                let profiling = self.renderer.as_ref().is_some_and(|r| r.profiling());
                // (round 31: the game-step probe follows the frame profiler —
                // off by default, no clock reads when off)
                kumite_game::probe::set_enabled(profiling);
                if profiling && !self.probe_baselines_logged {
                    self.probe_baselines_logged = true;
                    log::info!("{}", kumite_game::probe::baselines());
                }
                let step_start = Instant::now();
                for _ in 0..steps {
                    if self.debug.rewinding {
                        self.rewind();
                    } else {
                        self.step();
                    }
                }
                if profiling {
                    let us = u64::try_from(step_start.elapsed().as_micros()).unwrap_or(u64::MAX);
                    self.step_stats.record(steps, 10, us);
                    if self.step_stats_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                        self.step_stats_log = Some(Instant::now());
                        if let Some(summary) = self.step_stats.summary(STEP.as_secs_f64() * 1000.0) {
                            log::info!("{summary}");
                        }
                        if let Some(line) = kumite_game::probe::take_report() {
                            log::info!("{line}");
                        }
                        self.step_stats.reset();
                    }
                } else {
                    self.step_stats.reset();
                    self.step_stats_log = None;
                }
                self.draw();
            }
            _ => {}
        }
    }

    fn on_about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // (in the background: asleep until the window is back)
        if self.suspended {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        event_loop.set_control_flow(ControlFlow::Poll);
        #[cfg(target_arch = "wasm32")]
        if self.renderer.is_none() {
            let ready = self.pending_renderer.borrow_mut().take();
            if let (Some(r), Some(w)) = (ready, self.window.clone()) {
                self.start(event_loop, w, r);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(a) = &mut self.audio {
            a.resume();
        }
        #[cfg(target_arch = "wasm32")]
        if self.renderer.is_some() {
            self.watch_page();
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Run `f`; should the game's code panic in it (a bug), the game goes on: whatever was being played is
    /// dropped (the fight, the room, the run), the renderer made again if it was out, and the main menu comes back
    /// with a note. (Native: a browser build aborts on a panic.)
    fn guarded(&mut self, f: impl FnOnce(&mut App)) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        if let Err(e) = result {
            let what = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_else(|| "?".into());
            log::error!("the game hit an error and goes back to the main menu: {what}");
            self.recover(&what);
        }
    }

    /// After a caught panic: back to a state that works.
    fn recover(&mut self, what: &str) {
        if let Some(mut r) = self.room.take() {
            r.leave();
        }
        (self.net, self.fight, self.tag, self.scene, self.force, self.run, self.embu, self.waiting) = (None, None, None, None, None, None, None, None);
        self.ttt_ending = None;
        self.bowl = None;
        // (a lingering session too: its poll may be what panicked, and it belongs to the room just dropped)
        self.net_linger = None;
        self.online_mode = None;
        if let Some(a) = self.audio.as_mut() {
            a.duck(false);
            a.music(None);
        }
        // (a load in progress had the renderer out)
        #[cfg(not(target_arch = "wasm32"))]
        if self.renderer.is_none() {
            if let Some(w) = self.window.clone() {
                let size = w.inner_size();
                match Renderer::new(w.clone(), size.width, size.height) {
                    Ok(mut r) => {
                        r.set_settings(self.graphics.render());
                        // (the overlay's textures belonged to the old device: made again, the pictures reloaded)
                        self.egui = Some(EguiLayer::new(r.device(), r.overlay_format(), Some(&w)));
                        self.art = None;
                        self.renderer = Some(r);
                    }
                    Err(e) => log::error!("the renderer could not be made again: {e:#}"),
                }
            }
        }
        self.screen = Some(Screen::menu(menu::difficulty()));
        self.debug.say(format!("ERROR: {what} (back to the main menu)"));
    }
}

/// `--export-video ID|latest --out FILE.mp4 [--size WxH] [--no-hud] [--free-cam YAW,PITCH,DIST,X,Y,Z]`: the replay
/// made a video, off-screen, a frame each game step (and a second more on its last), its sounds mixed (video.rs).
/// Prints `PROGRESS done total` as it goes (the game shows it), then `DONE`.
#[cfg(not(target_arch = "wasm32"))]
fn export_video(app: &mut App, id: &str, frames: u64, out: &Path, (width, height): (u32, u32), hud: bool, free_cam: Option<debug::FreeCam>) -> Result<()> {
    // `--export-video fight --frames N`: the sandbox's fight as the command line sets it (Tekken Tag's has no replays)
    let entry = if id == "fight" { None } else { Some(replay::list().into_iter().find(|e| e.id == id || id == "latest").with_context(|| format!("no replay {id}"))?) };
    let total = entry.as_ref().map_or(frames, |e| e.file.steps);
    let mut r = Renderer::headless(width, height)?;
    // (the picture at the video's size: the 3D at 1x, whatever the window's scale)
    r.set_settings(kumite_render::RenderSettings { scale: 1.0, ..app.graphics.render() });
    app.egui = Some(EguiLayer::new(r.device(), r.overlay_format(), None));
    app.audio = Some(audio::Audio::capture());
    let Some(entry) = entry else {
        app.load(&r, None, Vec::new())?;
        app.renderer = Some(r);
        return record_video(app, total, out, width, height, free_cam);
    };
    app.renderer = Some(r);
    app.play_replay(entry);
    let v = app.replay_view.as_mut().context("the replay did not load (its game data, or its files)")?;
    (v.hud, v.bar) = (hud, false);
    record_video(app, total, out, width, height, free_cam)
}

/// [`export_video`]'s steps, pictures and sound, the match loaded.
#[cfg(not(target_arch = "wasm32"))]
fn record_video(app: &mut App, total: u64, out: &Path, width: u32, height: u32, free_cam: Option<debug::FreeCam>) -> Result<()> {
    use std::io::Write;
    app.debug.free_cam = free_cam;
    let mut writer = video::Writer::new(out, width, height)?;
    let all = total + video::FPS;
    // the progress: frames encoded (the rendering runs ahead of them), a few times a second until the end
    let (encoded, stop) = (writer.encoded(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let reporter = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut stdout = std::io::stdout();
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = writeln!(stdout, "PROGRESS {} {all}", encoded.load(std::sync::atomic::Ordering::Relaxed));
                let _ = stdout.flush();
                std::thread::sleep(Duration::from_millis(250));
            }
        })
    };
    for step in 0..all {
        if step < total {
            if let Some(c) = app.audio.as_mut().and_then(|a| a.capture.as_mut()) {
                c.step = step;
            }
            app.step();
        }
        // (no message on the picture: this process's own, such as the save being another window's)
        app.debug.hush();
        app.draw();
        let img = app.renderer.as_ref().context("renderer")?.capture()?;
        writer.frame(img.rgba)?;
    }
    let (events, music) = app.audio.as_ref().map_or((Vec::new(), 0.55), |a| (a.capture.as_ref().map_or_else(Vec::new, |c| c.events.clone()), a.music_volume));
    let finished = writer.finish(&video::mix(&events, all, music));
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = reporter.join();
    finished?;
    let mut stdout = std::io::stdout();
    let sounds = events.iter().filter(|e| matches!(e.1, audio::Event::Sfx(..))).count();
    let tracks = events.iter().filter(|e| matches!(e.1, audio::Event::Music(_))).count();
    log::info!("{}: {all} frames ({}), {sounds} sounds, {tracks} music changes", out.display(), replay::duration(all));
    let _ = writeln!(stdout, "DONE");
    Ok(())
}

/// `--shot out.png [--frames N] [--p1 script] [--draw ...] [--ui] [--screen
/// title|menu|options|select|vs|practice|hud]`: run headless and save a PNG. `--screen hud` plays an arcade match (P1
/// by script, P2 the CPU) for N frames.
#[cfg(not(target_arch = "wasm32"))]
fn screenshot(app: &mut App, path: &str, frames: u64, ui: bool, screen: Option<&str>) -> Result<()> {
    #[allow(unused_mut)]
    // (`--size WxH`: another size than 960 x 720)
    let size = std::env::args().skip_while(|a| a != "--size").nth(1).and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
    let (w, h) = size.unwrap_or((960, 720));
    let mut r = Renderer::headless(w, h)?;
    r.set_settings(app.graphics.render());
    app.egui = Some(EguiLayer::new(r.device(), r.overlay_format(), None));
    app.debug.show_ui = ui;
    app.debug.no_shadows = std::env::args().any(|a| a == "--no-shadows");
    // --sound-log: what the game asks to play, noted by step (nothing plays; RUST_LOG=sound=debug logs it)
    if std::env::args().any(|a| a == "--sound-log") {
        app.audio = Some(audio::Audio::capture());
    }
    // who the previews show (screens.json `previews`: character ids)
    let pv = app.roster.screens["previews"].clone();
    let id = |v: &serde_json::Value| v.as_u64().map_or(0, |i| i as usize);
    let previewed = app.roster.index_of(id(&pv["player"])).unwrap_or(0);
    match screen {
        Some("title") => app.screen = Some(Screen::title()),
        Some("presents") => app.screen = Some(Screen::Presents { frame: 0, next: menu::AttractNext::Embu }),
        // the main menu itself (--keys move its cursor)
        Some("main-menu") => app.screen = Some(Screen::menu(menu::difficulty())),
        Some("menu") => {
            let mut s = Screen::title();
            for _ in 0..2 {
                let _ = s.key(0, Key::Start, &app.roster, &mut app.seed);
            }
            app.screen = Some(s);
        }
        Some("options") => app.screen = Some(Screen::Options { frame: 0, cursor: 0, difficulty: 1 }),
        Some("keyconfig") => app.screen = Some(Screen::KeyConfig(Box::new(keyconfig::KeyConfig::new(app.records.controls.clone(), 1)))),
        Some("keyboard") => app.screen = Some(Screen::Keyboard(Box::new(keyconfig::KeyboardConfig::new(app.records.controls.clone(), 1)))),
        // Force stage --variant N (the stages, the final one, then OpenKumite's extra stages) with the previews'
        // player; --boss: straight to the boss
        Some("force") => {
            let index = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0usize);
            let player = (previewed, 0);
            app.outcome(Outcome::StartForce(player, 1, None));
            let mut stage = 0;
            if let Some(run) = app.force.as_mut() {
                let last = run.data.final_index();
                (run.index, run.extra) = if index > last { (last.saturating_sub(1), Some(index - last - 1)) } else { (index, None) };
                stage = run.stage_id();
            }
            app.screen = None;
            let setup = FightSetup { mode: Mode::Force, players: [player, player], stage, difficulty: 1, level: 0, handicap: [100; 2], ball: None, partners: None };
            app.load_force(&r, setup)?;
            if std::env::args().any(|a| a == "--coop") {
                app.join_force_partner();
            }
            // --chicken: a chicken 1500 ahead of the player and one nearer the camera behind; and the three keys
            if std::env::args().any(|a| a == "--chicken") {
                if let Some(st) = app.force.as_mut().and_then(|r| r.stage.as_mut()) {
                    st.keys = 3;
                    st.drop_chicken(1500, 0);
                    st.drop_chicken(-1200, -1500);
                }
            }
            if std::env::args().any(|a| a == "--boss") {
                if let (Some(run), Some(fight)) = (app.force.as_mut(), app.fight.as_mut()) {
                    if let Some(st) = run.stage.as_mut() {
                        st.skip_to_boss(&mut fight.bout.game);
                    }
                }
            }
            // --tally: the stage cleared, its tally (with bonus time)
            if std::env::args().any(|a| a == "--tally") {
                if let Some(st) = app.force.as_mut().and_then(|r| r.stage.as_mut()) {
                    st.bonus_time = 1234;
                    st.start_tally();
                }
            }
        }
        // Force's results: --variant the run's flags (keys 1 / 2 / 4, the final character saved 8, unlocked before 16)
        Some("force-results") => {
            let flags = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(7u32);
            let stages = app.force_data.as_ref().map_or(0, |d| d.final_index());
            let bosses = (0..stages).map(|k| pv["force_bosses"].get(k).map(|b| (id(&b[0]), id(&b[1])))).collect();
            let players = if std::env::args().any(|a| a == "--coop") { vec![(1, 43_210), (2, 30_000), (3, 25_120), (4, 25_120)] } else { Vec::new() };
            let r = forcerun::ForceResults { score: 123_450, hiscore: 123_450, new_hiscore: true, flags, bosses, kills: 99, t: 0, frame: 0, fade: 0, leaving: false, players };
            app.screen = Some(Screen::ForceResults(Box::new(r)));
        }
        // the records screen: --variant 0 / 1 / 2 the page; records-entry: a new Time Attack record's name entry (the
        // previews' player, --variant typed letters as keys after the slide), records-survival: a new Survival record
        Some(m @ ("records" | "records-entry" | "records-survival")) => {
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0u8);
            if app.records.usage.is_empty() {
                // a spread of plays for the CHARACTERS page
                for u in pv["usage"].as_array().into_iter().flatten() {
                    for _ in 0..id(&u[1]).min(99) {
                        app.records.played(id(&u[0]));
                    }
                }
            }
            match m {
                "records-entry" => {
                    app.records.time_attack(id(&pv["player"]), 2 * 3600 + 13 * 60 + 41);
                }
                "records-survival" => {
                    app.records.survival(id(&pv["survival"]), 25);
                }
                _ => app.records.page = variant % 3,
            }
            app.renderer = Some(r);
            app.start_records();
            r = app.renderer.take().context("renderer")?;
        }
        // THEATER MODE: --variant 0 a fresh save, 1 a few endings seen, 2 everything (the music player's button);
        // theater-music: the music player; staff-roll: the credits N frames in; ending: movie parameters
        // --variant P as the Theater plays it (its captions, letterbox)
        Some(m @ ("theater" | "theater-music")) => {
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(1u8);
            app.records.endings_extra = if variant == 2 { u32::MAX } else { 0 };
            // (screens.json `previews.theater`: the endings seen as character ids, those of everyone and the alternates)
            let bits = |v: &serde_json::Value| v.as_array().into_iter().flatten().filter_map(|b| b.as_u64()).filter(|&b| b < 32).fold(0u32, |a, b| a | 1 << b);
            let th = &pv["theater"];
            (app.records.endings, app.records.alternate) = match (m, variant) {
                ("theater-music", _) | (_, 2) => (bits(&th["all"]), bits(&th["alternates"])),
                (_, 1) => (bits(&th["some"]), 0),
                _ => (0, 0),
            };
            app.outcome(Outcome::OpenTheater);
            if let Some(Screen::Theater(t)) = app.screen.as_mut() {
                if m == "theater-music" {
                    t.key(Key::Down);
                    t.key(Key::Down);
                    t.key(Key::Down);
                    t.key(Key::Down);
                    t.key(Key::Start);
                }
            }
        }
        Some("staff-roll") => {
            if let Some(t) = app.roster.theater.clone() {
                app.screen = Some(Screen::StaffRoll(Box::new(theater::StaffRoll::new(t))));
            }
        }
        Some("ending") => {
            let p = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(10usize);
            let t = app.roster.theater.clone().context("no theater.json")?;
            let params = t.params(p).context("no such movie")?;
            app.screen = Some(Screen::Movie(Box::new(movie::Movie::with(&app.assets.root, &params)?), menu::AfterMovie::Credits));
        }
        // Force's stage card (--variant N: the stage, then the final one, then the extra stages)
        Some("force-card") => {
            let index = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0usize);
            app.outcome(Outcome::StartForce((previewed, 0), 1, None));
            if let Some(run) = app.force.as_mut() {
                let last = run.data.final_index();
                (run.index, run.extra) = if index > last { (last.saturating_sub(1), Some(index - last - 1)) } else { (index, None) };
            }
            app.start_force_stage();
        }
        // a movie (--variant N, default the attract cycle's first), N frames in
        Some("movie") => {
            let first = app.attract_steps.iter().find_map(|s| s["movie"].as_str().and_then(|f| Path::new(f).file_stem()?.to_str()?.parse().ok()));
            let index = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).or(first).unwrap_or(0);
            app.screen = Some(Screen::Movie(Box::new(movie::Movie::load(&app.assets.root, index)?), menu::AfterMovie::Title));
        }
        // a mode's result screen after a scripted run: Time Attack cleared, a Survival streak, a Team Battle
        Some(m @ ("results-ta" | "results-survival" | "results-team")) => {
            let roster = &app.roster;
            let data = roster.modes.clone();
            let mut seed = 7;
            let player = (previewed, 0);
            let mut records = save::Records::load(&data.ta_defaults, &data.survival_defaults);
            let mut run = match m {
                "results-ta" => modes::Run::time_attack(roster, player, &mut seed),
                "results-survival" => modes::Run::survival(player),
                _ => {
                    let team = |ids: &[usize], human| modes::Team { members: ids.iter().filter_map(|&i| roster.index_of(i)).map(|i| (i, 0)).collect(), current: 0, picked: ids.len(), human };
                    let ids = |k: usize| pv["teams"][k].as_array().into_iter().flatten().map(id).collect::<Vec<_>>();
                    modes::Run::team([team(&ids(0), true), team(&ids(1), false)], 1)
                }
            };
            let results = (0..40).find_map(|k| {
                let setup = run.setup(roster, &data, &mut seed, k);
                run.frames = 1500 + 37 * k;
                let winner = match m {
                    "results-survival" if k == 12 => Some(1),
                    "results-team" => Some([0, 1, 0, 0, 1, 0][k as usize % 6]),
                    _ => Some(0),
                };
                match run.after(&setup, winner, [40 * kumite_sim::ONE; 2], [140; 2], &data, &mut records, roster) {
                    modes::Next::Results(r) => Some(r),
                    _ => None,
                }
            });
            app.screen = results.map(Screen::Results);
        }
        Some(m @ ("select" | "vs" | "practice" | "force-select")) => {
            let mode = match m {
                "vs" => Mode::Versus,
                "practice" => Mode::Practice,
                "force-select" => Mode::Force,
                _ => Mode::Arcade,
            };
            app.screen = Some(Screen::Select(Box::new(menu::Select::new(mode, 1, &app.roster, app.seed))));
        }
        Some(m @ ("versus" | "versus-vs" | "versus-practice")) => {
            let mode = match m {
                "versus-vs" => Mode::Versus,
                "versus-practice" => Mode::Practice,
                _ => Mode::Arcade,
            };
            let at = |k: usize| app.roster.index_of(id(&pv["versus"][k])).unwrap_or(0);
            let (a, b) = (at(0), at(1));
            app.screen = Some(Screen::Versus {
                setup: FightSetup { mode, players: [(a, 0), (b, 1)], stage: 0, difficulty: 1, level: 0, handicap: [100; 2], ball: None, partners: None },
                ladder: Vec::new(),
                frame: 0,
                number: 1,
                extra: Box::new(menu::VsExtra { humans: 1, ..Default::default() }),
            });
        }
        Some("winpose") => {
            // CPU against CPU (--models, --stage) until the first win pose, then --frames more steps
            let idx = |m: usize| app.roster.characters.iter().position(|c| c.costumes.contains(&m)).unwrap_or(0);
            let cos = |m: usize| app.roster.characters[idx(m)].costumes.iter().position(|&x| x == m).unwrap_or(0);
            let players = [(idx(app.models[0]), cos(app.models[0])), (idx(app.models[1]), cos(app.models[1]))];
            app.load(&r, Some(FightSetup { mode: Mode::Watch, players, stage: app.stage, difficulty: 2, level: 9, handicap: [100; 2], ball: None, partners: None }), Vec::new())?;
            app.renderer = Some(r);
            for _ in 0..60 * 60 * 6 {
                app.step();
                if app.fight.as_ref().is_some_and(|f| matches!(f.bout.phase, Phase::Result { winner: Some(_) })) {
                    break;
                }
            }
            let r = app.renderer.take().context("renderer")?;
            app.renderer = Some(r);
            for _ in 0..frames {
                app.step();
            }
            for _ in 0..13 {
                app.draw();
            }
            let r = app.renderer.take().context("renderer")?;
            write_png(Path::new(path), &r.capture()?)?;
            if let Some(f) = &app.fight {
                let w = match f.bout.phase {
                    Phase::Result { winner: Some(w) } => w,
                    _ => 0,
                };
                let fi = &f.bout.game.fight.fighters[w];
                log::info!("winpose: winner P{} {:?} pos {:?} camera {:?}", w + 1, fi.animation(&f.bout.game.fight.data), fi.position, f.bout.game.camera.view);
            }
            return Ok(());
        }
        // Tekken Tag's main menu (--keys go on from it)
        Some("ttt-menu") => app.screen = Some(Screen::Ttt(Box::new(ttt::Front::menu()))),
        // Tekken Tag's ending (--variant E, --costume N; --roll: the staff roll first), or its EMBU (--variant: the
        // cast), N frames in
        Some(which @ ("ttt-ending" | "ttt-embu")) => {
            let arg = |k: &str| std::env::args().skip_while(|a| a != k).nth(1).and_then(|v| v.parse().ok());
            app.renderer = Some(r);
            if which == "ttt-embu" {
                app.start_ttt_embu(arg("--variant").unwrap_or(0), ttt::Page::Title);
            } else {
                app.start_ttt_ending(arg("--variant").unwrap_or(1), arg("--costume").unwrap_or(0), std::env::args().any(|a| a == "--roll"), ttt::Page::Title);
            }
            for _ in 0..frames {
                app.step();
            }
            for _ in 0..13 {
                app.draw();
            }
            let r = app.renderer.take().context("renderer")?;
            write_png(Path::new(path), &r.capture()?)?;
            if let Some(s) = app.ttt_ending.as_ref().and_then(|e| e.scene.as_ref()) {
                log::info!("ending {:?} frame {}: camera {:?}, slots {:?}", s.ending, s.frame(), s.camera(), (0..2).map(|k| s.pose(k).map(|p| (p.0, p.1[0].w_axis))).collect::<Vec<_>>());
            }
            return Ok(());
        }
        // Tekken Tag's ranking naming a new record (--variant 1: SURVIVAL's, 4 wins; 2: GAME OVER's CHARACTER USAGE,
        // Xiaoyu 3 picks and Eddy 1; 3: SURVIVAL RESULTS of 4 wins; 4: of none; else TIME ATTACK's, 6'00"00), over the
        // fight's arena (--stage)
        Some("ttt-name") => {
            app.load(&r, None, Vec::new())?;
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1);
            let survival = matches!(variant.as_deref(), Some("1" | "3"));
            let score = match variant.as_deref() {
                Some("4") => 0,
                _ if survival => 4,
                _ => 21600,
            };
            let record = ttt::Record { score, members: vec![7, 4], name: String::new() };
            let page = match variant.as_deref() {
                Some("2") => {
                    ttt::set_progress(ttt::Progress { usage: vec![0, 0, 0, 0, 0, 0, 0, 3, 1], ..ttt::progress() });
                    ttt::Page::Records { page: 0, scroll: 0, attract: true }
                }
                Some("3" | "4") => {
                    let d = app.roster.ttt.clone().context("no Tekken Tag data")?;
                    let place = ttt::progress().survival_place(&d, &record);
                    ttt::Page::SurvivalResults { record, place, out: None, then: Box::new(ttt::Page::Title) }
                }
                _ => ttt::Page::NameEntry { survival, record, letter: 0, then: Box::new(ttt::Page::Title) },
            };
            app.screen = Some(Screen::Ttt(Box::new(ttt::Front { page, frame: 0 })));
        }
        // Tekken Tag's THEATER (--variant: the endings seen, a bit each)
        Some("ttt-theater") => {
            let seen = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
            ttt::set_progress(ttt::Progress { seen, ..ttt::progress() });
            app.screen = Some(Screen::Ttt(Box::new(ttt::Front { page: ttt::Page::Theater { cursor: [0, 0] }, frame: 0 })));
        }
        Some("bowl") => {
            // Tekken Bowl (`--variant 2`: two players, the previews' player and the next character; `3`: one, the
            // next character its partner), each throw scripted: steps until the hand is a little right of the
            // middle, a small turn left, CROSS for the spin and near the power meter's top; N frames in
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1);
            let next = (previewed + 1) % app.roster.characters.len().max(1);
            let teams: Vec<ttt::Team> = match variant.as_deref() {
                Some("2") => vec![vec![(previewed, 0)], vec![(next, 0)]],
                Some("3") => vec![vec![(previewed, 0), (next, 0)]],
                _ => vec![vec![(previewed, 0)]],
            };
            app.renderer = Some(r);
            app.start_bowl(&teams)?;
            for f in 0..frames {
                let Some(b) = app.bowl.as_mut() else { break };
                let g = &b.scene.bowl;
                let press = |go: bool| if go && f % 2 == 0 { kumite_sim::bowl::CROSS } else { 0 };
                let spot = 100.0 - g.players.get(g.current).map_or(0.0, |p| p.hand.x);
                let pad = match g.phase {
                    kumite_sim::bowl::Phase::Position => Pad { left: g.x > spot, buttons: press(g.x <= spot), ..Pad::default() },
                    kumite_sim::bowl::Phase::Aim => Pad { left: g.angle > -0x20, buttons: press(g.angle <= -0x20), ..Pad::default() },
                    kumite_sim::bowl::Phase::Power => Pad { buttons: press(g.power >= 90.0), ..Pad::default() },
                    _ => Pad::default(),
                };
                // (as played: recorded, SPECIAL EFFECTS' burst; and the hall's smoke)
                app.bowl_step(pad);
                if let Some(w) = app.scene.as_mut().and_then(|s| s.weather.as_mut()) {
                    w.step();
                }
            }
            if let Some(b) = app.bowl.as_mut() {
                b.place();
            }
            // (`--page pause|top|options`: the pause, TOP 5 BOWLERS or BOWLING OPTIONS open)
            if let (Some(b), Some(page)) = (app.bowl.as_mut(), std::env::args().skip_while(|a| a != "--page").nth(1)) {
                b.pause = matches!(page.as_str(), "pause" | "top" | "options").then_some((0, 0));
                b.page = match page.as_str() {
                    "top" => Some(BowlPage::Top(1, false)),
                    "sheet" => Some(BowlPage::Top(0, true)),
                    "options" => Some(BowlPage::Options(0)),
                    "card" => Some(BowlPage::Card),
                    "records" => Some(BowlPage::Records(Some((0, 3)))),
                    _ => None,
                };
            }
            for _ in 0..13 {
                app.draw();
            }
            let r = app.renderer.take().context("renderer")?;
            write_png(Path::new(path), &r.capture()?)?;
            if let Some(b) = &app.bowl {
                let g = &b.scene.bowl;
                log::info!(
                    "bowl frame {}: {:?}, player {}, ball {:?}, standing {}, replay {}/{}, cards {:?}",
                    g.frame,
                    g.phase,
                    g.current,
                    g.ball.pos,
                    g.standing(),
                    g.replay.on,
                    g.replay.left,
                    g.cards
                );
            }
            return Ok(());
        }
        Some("embu") => {
            // the attract embu (`--variant N`), N frames in
            app.attract.variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            app.renderer = Some(r);
            app.start_embu()?;
            for _ in 0..frames {
                app.step();
            }
            for _ in 0..13 {
                app.draw();
            }
            let r = app.renderer.take().context("renderer")?;
            write_png(Path::new(path), &r.capture()?)?;
            if let Some(e) = &app.embu {
                log::info!("embu frame {}: models {:?}", e.scene.frame(), e.scene.models);
            }
            return Ok(());
        }
        // TAG BRAWL: its modes; a mode's setup (--variant 0 free for all, 1 two on two, 2 tag arcade, 3 Ball 2 ON 2); tag: a match
        // of four CPUs (--variant 1: slot 1 is 1P; 2: free for all; 3: tag arcade, --level N its pair)
        // ONLINE's screen (--variant N: the way, --code: the room code or address)
        Some("online") => {
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0usize);
            let code = std::env::args().skip_while(|a| a != "--code").nth(1);
            let mut o = onlinemenu::OnlineMenu::new(3, 1);
            o.preset(variant, code);
            app.screen = Some(Screen::Online(Box::new(o)));
        }
        Some("tag-modes") => app.screen = Some(Screen::TagModes { frame: 20, cursor: 0, difficulty: 1 }),
        Some("ball-modes") => app.screen = Some(Screen::BallModes { frame: 20, cursor: 0, difficulty: 1 }),
        Some("tag-setup") => {
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(1usize);
            let mode = [tagrun::TagMode::Free, tagrun::TagMode::Teams, tagrun::TagMode::Arcade, tagrun::TagMode::Ball][variant.min(3)];
            app.screen = Some(Screen::Tag(Box::new(tagrun::TagSelect::new(&app.roster, 1, 1, mode))));
        }
        Some("tag") => {
            let variant = std::env::args().skip_while(|a| a != "--variant").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0u8);
            let mode = match variant {
                2 => tagrun::TagMode::Free,
                3 => tagrun::TagMode::Arcade,
                _ => tagrun::TagMode::Teams,
            };
            let slots = tagrun::TagSelect::new(&app.roster, 2, 1, mode).slots;
            let mut setup = tagrun::TagSetup { slots, difficulty: 2, mode, arcade: None };
            if mode == tagrun::TagMode::Arcade {
                let mut seed = 1;
                let mut a = tagrun::TagArcade::new(&app.roster, [(slots[0].character, slots[0].costume), (slots[1].character, slots[1].costume)], &mut seed);
                a.level = std::env::args().skip_while(|a| a != "--level").nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                setup.arcade = Some(a);
            }
            app.tag_stage = std::env::args().skip_while(|a| a != "--stage").nth(1).and_then(|v| v.parse().ok());
            for (k, s) in setup.slots.iter_mut().enumerate() {
                s.player = (variant == 1 && k == 0).then_some(0);
            }
            app.renderer = Some(r);
            app.start_tag(setup);
            r = app.renderer.take().context("renderer")?;
        }
        Some("grid") => {
            let record = grid::VsRecord { wins: [3, 5], draws: 1 };
            app.screen = Some(Screen::Grid(Box::new(grid::GridSelect::new(app.roster.grid.clone(), 1, record))));
        }
        Some("practice-fight") => {
            let at = |k: usize| app.roster.index_of(id(&pv["practice"][k])).unwrap_or(0);
            let (a, b) = (at(0), at(1));
            let stage = app.roster.home_stage(app.roster.characters[b].id, 0);
            app.load(&r, Some(FightSetup { mode: Mode::Practice, players: [(a, 0), (b, 0)], stage, difficulty: 1, level: 5, handicap: [100; 2], ball: None, partners: None }), Vec::new())?;
        }
        Some("hud") => {
            let roster = &app.roster;
            let mut s = Screen::Select(Box::new(menu::Select::new(Mode::Arcade, 1, roster, app.seed)));
            let _ = s.key(0, Key::Button(0), roster, &mut app.seed);
            let fight = (0..200).find_map(|_| match s.tick(roster, &mut app.seed) {
                Outcome::Fight(setup, ladder) => Some((setup, ladder)),
                _ => None,
            });
            let Some((setup, ladder)) = fight else { anyhow::bail!("arcade did not start") };
            app.load(&r, Some(setup), ladder)?;
        }
        // --arcade: its VS screen, then the fight; --mode: started at the first step
        None if matches!(app.screen, Some(Screen::Versus { .. })) || app.pending_launch.is_some() || app.room.is_some() => {}
        _ => app.load(&r, None, Vec::new())?,
    }
    app.renderer = Some(r);
    // fights and menu screens alike run N steps (menus animate: blinking, the scrolling wall, the timer);
    // --keys apply at their step here
    for i in 0..frames {
        app.keys.remove(&KeyCode::Backspace);
        while app.key_script.first().is_some_and(|(f, _, _)| *f <= i) {
            match app.key_script.remove(0) {
                (_, p, Some(k)) => {
                    app.input_key(p, k);
                }
                (_, SELECT_KEY, None) => {
                    app.keys.insert(KeyCode::Backspace);
                }
                _ => {}
            }
        }
        // (a replay's seeks: at once, as each drawn frame does)
        app.replay_requests();
        if let Some(c) = app.audio.as_mut().and_then(|a| a.capture.as_mut()) {
            c.step = i;
        }
        app.step();
        // (online: at the 60 Hz the other computers run at)
        if app.room.is_some() {
            std::thread::sleep(Duration::from_micros(16_667));
        }
    }
    // egui lays windows out on the first frame and fades them in over a few more
    for _ in 0..13 {
        app.draw();
    }
    let r = app.renderer.take().context("renderer")?;
    write_png(Path::new(path), &r.capture()?)?;
    // where each fighter's shadow lies in the picture (pixels): the floor under its hips and where the light carries
    // them onto the floor (the shadow test measures what darkens there against the same shot --no-shadows)
    if let (Some(fight), Some(vp)) = (&app.fight, app.hud.view_proj) {
        let [w, h] = r.size().map(|v| v as f32);
        let px = |p: glam::Vec3| {
            let s = vp.project_point3(p);
            [(s.x + 1.0) * w / 2.0, (1.0 - s.y) * h / 2.0]
        };
        let t = app.scene.as_ref().and_then(|s| s.shadow).map_or(glam::Vec3::Y, |s| s.toward);
        let g = &fight.bout.game;
        let spots: Vec<[[f32; 2]; 2]> = (0..2)
            .map(|i| {
                let (pose, place) = g.pose(i);
                let hips = place.transform_point3(pose.get(g.bodies[i].root).map_or(glam::Vec3::ZERO, |m| m.w_axis.truncate()));
                [px(hips.with_y(0.0)), px(hips - t * (hips.y / t.y.max(0.01)))]
            })
            .collect();
        log::info!("shadow spots {spots:?}");
    }
    if let Some(fight) = &app.fight {
        let g = &fight.bout.game;
        let f = &g.fight;
        let hp = |i: usize| f.fighters[i].health / kumite_sim::ONE;
        let (a0, f0) = f.fighters[0].animation(&f.data);
        let (a1, f1) = f.fighters[1].animation(&f.data);
        log::info!("after {frames} frames: P1 {a0}@{f0} hp {} | P2 {a1}@{f1} hp {} | {:?} | {:?} wins {:?}", hp(0), hp(1), f.state, fight.bout.phase, fight.bout.wins);
        log::info!("camera {:?} (intro {}); samples {:?}", g.camera.view, g.camera.in_intro(), g.camera_samples());
    }
    // a replay: where it is, and what shows (the seek's integration test compares these)
    if app.replay_view.is_some() {
        let hud = app.tag.as_ref().map_or_else(|| format!("{:?}", app.hud.state), |t| format!("{:?}", t.hud));
        log::info!("replay at step {}, state {:016x}, HUD {hud}", app.replay_played(), app.match_hash());
    }
    if let Some(t) = &app.tag {
        let g = &t.game;
        let hp: Vec<i32> = g.melee.actors.iter().map(|f| f.health / kumite_sim::ONE).collect();
        log::info!("tag after {frames} frames: hp {hp:?} targets {:?} {:?} wins {:?} round {}", g.melee.target, g.phase, g.wins, g.round);
    }
    log::info!("wrote {path}");
    if let (Some(d), Some(out)) = (&app.demo_rec, &app.demo_out) {
        d.save(out)?;
        log::info!("demo saved: {} ({} steps)", out.display(), d.len());
    }
    Ok(())
}

/// Placeholder floor when no converted stage is available: 1.8 m checker tiles.
fn checker_floor(r: &Renderer) -> StaticMesh {
    let tex = r.texture(2, 1, &[90, 90, 100, 255, 140, 140, 150, 255]);
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let (n, t) = (16i32, 1.8f32);
    for z in -n..n {
        for x in -n..n {
            let b = v.len() as u32;
            let u = if (x + z) & 1 == 0 { 0.25 } else { 0.75 };
            for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                v.push(StaticVertex { pos: [(x + dx) as f32 * t, 0.0, (z + dz) as f32 * t], uv: [u, 0.5], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] });
            }
            i.extend([b, b + 2, b + 1, b + 1, b + 2, b + 3]);
        }
    }
    r.static_mesh(&v, &i, tex)
}

/// How long a finished match's session lingers ([`App::linger_net`]): past the others' stall at the prediction
/// window, so its last inputs reach them.
const LINGER: Duration = Duration::from_secs(3);

/// A finished match's session, still polled: since when, its number, when its last inputs were last sent again.
struct Linger {
    net: netplay::NetPlay,
    session: Option<u32>,
    since: Instant,
    sent: Option<Instant>,
}

/// Online, each tick of a loaded match: this computer says once that it has loaded it, and the session learns
/// whether every computer has (its clocks wait until then: a browser may still be downloading).
fn netplay_ready(net: &mut netplay::NetPlay, room: &mut room::Room) {
    if !net.ready_said {
        room.ready();
        net.ready_said = true;
    }
    net.peers_loading = !room.all_ready();
}

/// The diagnostic log's menu (round 22, Job 0; Android only): the LOG
/// button's panel. Logging on/off, the log file's path, and "Save to
/// Downloads" (MediaStore). Turning logging on also turns the profiler on,
/// so the CallBreakdown, the core histogram and the select-load/select-gpu
/// lines land in the file — Android cannot set KUMITE_PROFILE, so logging on
/// means profiling on. The on/off choice is persisted in the flag file
/// (`kumite_log.txt` in the save dir: `off` means off; absent means on).
#[cfg(target_os = "android")]
fn log_menu(ctx: &egui::Context, open: &mut bool, export_msg: &mut Option<String>, renderer: &mut Renderer) {
    egui::Area::new(egui::Id::unique("diagnostic_log_menu")).anchor(egui::Align2::LEFT_TOP, [8.0, 76.0]).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(420.0);
            ui.vertical_centered(|ui| {
                ui.strong("Diagnostic log");
            });
            let on = crate::filelog::is_enabled();
            ui.label(if on { "Logging: ON" } else { "Logging: OFF" });
            ui.label(format!("Log file: {}", crate::filelog::log_path().display()));
            if ui.button(if on { "Turn logging off" } else { "Turn logging on" }).clicked() {
                if on {
                    crate::filelog::disable();
                    let _ = std::fs::write(crate::filelog::flag_path(), "off\n");
                } else {
                    let _ = std::fs::remove_file(crate::filelog::flag_path());
                    if let Err(e) = crate::filelog::enable() {
                        *export_msg = Some(format!("could not open the log file: {e}"));
                    } else {
                        renderer.set_profiler(60);
                        *export_msg = None;
                    }
                }
            }
            if ui.button("Save to Downloads").clicked() {
                crate::filelog::flush();
                *export_msg = Some(match std::fs::read(crate::filelog::log_path()) {
                    Ok(bytes) => match crate::android::save_to_downloads(crate::filelog::LOG_FILE, &bytes) {
                        Some(path) => {
                            // (round 27: a successful save used to write no log line — only a UI
                            // label — so a tap that succeeded was invisible in the file. Log it,
                            // so the next device log proves the save happened.)
                            log::info!("log export: saved to Downloads ({path})");
                            format!("saved to {path}")
                        }
                        None => {
                            // (round 23: the save's failure used to leave nothing in the log file —
                            // the JNI error above names the cause, but nothing tied it to this tap.
                            // Log the tap, so the next failure is diagnosable from the file.)
                            log::error!("log export: save to Downloads failed (see the JNI error above, if any); the log is at {}", crate::filelog::log_path().display());
                            format!("could not save to Downloads — the log is at {}", crate::filelog::log_path().display())
                        }
                    },
                    Err(e) => format!("no log file yet ({e}) — turn logging on first"),
                });
            }
            if let Some(msg) = export_msg.as_deref() {
                ui.label(msg);
            }
            ui.label("Turn logging on before a fight to capture the stage lines.");
            if ui.button("Close").clicked() {
                *open = false;
            }
        });
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub fn main() -> Result<()> {
    // (the diagnostic log file: the tee logger, then the file in the save
    // dir; Android takes the same path through android_main; round 22, Job 0)
    filelog::init();
    filelog::start(&save::save_dir());
    let args: Vec<String> = std::env::args().collect();
    // (--help needs no assets)
    let help = args.iter().skip(1).any(|a| a == "--help" || a == "-h");
    if help {
        return run(Default::default(), Default::default(), args);
    }
    let env = |k: &str| std::env::var_os(k);
    let found = assetdir::find(&args, &env, std::env::current_exe().ok().as_deref(), std::env::consts::OS);
    // a command line that does its work and ends (a screenshot, a video, a scripted run) takes the game data as it is;
    // otherwise the Game data screen converts it when there is none (in the per-user place, unless a folder was given),
    // or the packs need installing (Tekken Tag Tournament's extras too, when it is the main game)
    let batch = ["--shot", "--export-video", "--quit-after", "--record-reads", "--hash-log"].iter().any(|f| args.iter().any(|a| a == f));
    let given = args.iter().any(|a| a == "--assets") || env("OPENKUMITE_ASSETS").is_some_and(|v| !v.is_empty());
    let root = match found {
        Ok(root) => root,
        Err(e) if batch || given => return Err(e),
        Err(e) => assetdir::user_place(&env, std::env::consts::OS).ok_or(e)?,
    };
    let state = packs::activate(&root);
    if !state.installed {
        log::warn!("the packs in {} are not installed: Tekken 3 alone", root.display());
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    if !batch && (!state.ready() || args.iter().any(|a| a == "--game-data")) {
        EventLoop::new()?.run_app(&mut datascreen::Root::data(root, args))?;
        return Ok(());
    }
    let game_root = packs::game_root(&root, state.game);
    anyhow::ensure!(game_root.is_dir(), "{}: its pack has no {}", gamedata::NOT_YET, game_root.display());
    run(root, game_root, args)
}

/// The attract demo's fighters (roster indexes): the demo list's (character ids) there are, then the extra fighters,
/// whom the original's list cannot name.
fn demo_list(roster: &Roster, ids: &[usize]) -> Vec<usize> {
    let extras = roster.characters.iter().filter(|c| !c.prefix.is_empty()).map(|c| c.id);
    ids.iter().copied().chain(extras).filter_map(|id| roster.index_of(id)).collect()
}

/// An extra fighter's Tekken 3 namesake (Tekken 2's Paul: Tekken 3's): its first model.
fn namesake(roster: &Roster, extra: &menu::Character) -> Option<usize> {
    roster.characters.iter().find(|c| c.prefix.is_empty() && c.name == extra.name)?.costumes.first().copied()
}

/// `--help`: the command line.
const HELP: &str = "\
OpenKumite, a 3D fighting game engine that plays the data converted from your own game discs. Usage: openkumite [OPTIONS]
The game data (converted in the game from your own copies: its Game data screen) comes from the first of: --assets DIR;
OPENKUMITE_ASSETS; assets/ next to
the executable; macOS: the .app's Contents/Resources/assets, ~/Library/Application Support/OpenKumite/assets;
Windows: %APPDATA%\\OpenKumite\\assets; Linux: $XDG_DATA_HOME/openkumite/assets (~/.local/share), then
$XDG_DATA_DIRS' (/usr/local/share, /usr/share); the repository's assets/. Settings and records are kept in
openkumite_save.json in the system's folder for application data (macOS: ~/Library/Application Support/OpenKumite;
Windows: %APPDATA%\\OpenKumite; Linux: ~/.local/share/openkumite; OPENKUMITE_SAVE_DIR overrides it);
graphics options given here apply over the saved ones for this run.

  --assets DIR                 the converted assets' folder

Graphics (also OPTION > GRAPHICS):
  --fullscreen                 full screen at --resolution (the monitor's video mode)
  --borderless                 a window covering the screen
  --windowed                   a window
  --resolution WxH             the window's size or the full-screen mode (only what the screen can show)
  --render-scale S             the 3D scene's resolution over the window's: 0.25..2 (or 150%)
  --vsync on|off
  --textures sharp|smooth|filtered
                               the original's nearest texels, linear, or mipmapped (trilinear, anisotropic)
  --look original|enhanced     the original's picture, or OpenKumite's improvements (the rows below)
  --aa off|2x|4x               anti-aliasing
  --hud 4:3|wide               the fight's HUD in the original's 4:3 picture, or out to a wider window's edges
  --shadows original|soft      Tekken Tag's shadows as the PS2's, or finer with soft edges
  --glow on|off                the added lights (sparks, flames, lamps) glow
  --motion original|smooth     the fighters and the camera drawn between the 60 Hz steps (a faster display)
  --stages arcade|ps           the arcade game's stages (where the Game data has them), or the PlayStation game's
  --graphics recommended|default
                               start from the settings chosen for the screen and the GPU, or the defaults
  --stats                      video statistics (FPS, frame times, resolutions, GPU); F10 in the game

Game:
  --arcade N                   arcade from stage N (1..)
  --player NAME|ID             ... with this character
  --costume C                  ... in this costume
  --difficulty 0..2            ... at this difficulty
  --ttt-unlocks all|original   Tekken Tag: every character, mode and extra open (default: Tekken Bowl, Theater's
                               endings and EMBU2, the JUKEBOX...), or unlocked over play as on the PS2 (the save
                               keeps only what was earned, either way)
  --mute                       no sound (M toggles it in the game)

Straight into a mode (debugging; past the menus):
  --mode NAME                  arcade, vs, practice, time-attack, survival, ball, force, tag-free, tag-teams,
                               tag-arcade, levels; ttt-vs: Tekken Tag's VS (--fighters A,B,C,D: A & C vs B & D);
                               ttt-arcade: Tekken Tag's ARCADE (--player & --opponent the pair)
  --player NAME|ID[:C]         P1 (a name as the roster has it, any case; PREFIX:NAME for one of the same name
  --opponent NAME|ID[:C]       with the roster's prefix; :C the costume 1..); P2: the opponent, Practice's dummy,
                               Force's 2P
  --costume C, --costume2 C    P1's, P2's costume (1..)
  --fighters A,B,C,D           the fighters in order (the tag brawl's four slots; --mode ball: 2 ON 2, C and D
                               beside A and B)
  --stage ID                   the stage (stages.json id; default: the mode's own)
  --difficulty easy|medium|hard
  --level N                    arcade / Time Attack stage, Tag Arcade pair (1..10); Survival: the wins so far
  --p2-cpu, --p2-human         VS and Tag Arcade: P2 the CPU (default human); Ball, the tag brawl: P2 human
  --force-stage N|final        Force's stage (1..; past the game's own, the extra stages)
  --boss                       ... straight to the boss
  --coop                       ... with 2P (--opponent, or the player's next costume); --fighters' 3rd, 4th: 3P, 4P
  --force-keys N               ... the keys held (all of them at the last stage earn the final stage)
  --ai SEATS                   the AI plays these seats (1,2; 1..4 in the tag brawl and Ball 2 ON 2; Force: 1,
                               1..4 with --coop); offline only; the save is not written
  --ai-style S | 1:S,2:S       classic, rushdown, defensive, counter, thrower, evasive, juggler, mixed, or random
  --ai-difficulty D            easy|medium|hard (default hard)
  --ai-level N                 0..9 (default 9)

Sandbox (straight into a free fight):
  --fight                      a free fight
  --models A,B                 the two fighters' model records
  --stage N                    the stage
  --p1 SCRIPT, --p2 SCRIPT     scripted pads (e.g. \"f*30,n*5,1,n*40\"; @file reads one)
  --play STEP:PLAYER:ANIM,...  start moves at fight steps
  --intro V | --no-intro       the round's camera fly-in variant, or none

Debug and testing:
  --debug                      the debug tools (F1 panel, F2 pause, F3 step, F4 hit volumes, F5 reset round,
                               F6/F7 recording and P2 modes, F8 free camera, F9 god mode, F11 save demo)
  --paused                     start paused
  --speed X                    game speed 0.05..4
  --free-cam YAW,PITCH,DIST[,X,Y,Z]
                               start with the free camera
  --draw hurt,push,attack,skeleton,samples|all
                               debug overlays
  --record-demo FILE           record the session's inputs; --demo FILE replays one
  --replay ID|latest           watch a replay (REPLAYS lists them; ID: its file's name)
  --keys \"FRAME:KEY,...\"       scripted menu keys (up down left right start back b1..b5, select, shot)
  --quit-after N               quit after N drawn frames
  --seed N                     the game's random seed
  --round-time SECONDS, --rounds N
                               every fight's round clock and the rounds to win (testing)
  --hash-log N                 log the fight's (or tag brawl's) state hash every N steps (determinism, replays)
  --net-synctest N             rollback check: every frame goes back N frames and runs them again (--mode vs)
  --net-local PORT --net-peer HOST:PORT --net-player 0|1
                               online VS over UDP (two windows: ports 7000/7001, players 0/1; same --mode args)
  --online ROOM                online: into the room of that code (WebRTC; --signal ws://HOST:PORT, default a
                               local matchbox_server; --host-room: this one creates it), then the room's screen
                               (Tekken Tag's data: its VS BATTLE, TAG BRAWL, Ball and Force there)
  --host [PORT]                online by IP, no server: host a room on a UDP port (default 7000; over the internet
                               it must be forwarded to this computer)
  --join HOST[:PORT]           ... join a host's room
  --name NICK, --locals 1|2    online: the nickname, and the players at this computer (one or two)
  --net-delay MS, --net-jitter MS, --net-loss PCT
                               ... over a bad connection (simulated on the packets received)
  --ko-boss                    the boss falls at once (testing)

Headless (no window; the save is not written):
  --shot FILE.png              render to a PNG and quit
  --frames N                   ... after N frames
  --sound-log                  ... and log the music and sounds asked for, by step
  --screen NAME                ... of a screen: title, main-menu, options, keyconfig, keyboard, select, vs,
                               practice, versus, hud, tag, grid, force (--tally), force-results, presents, ending,
                               staff-roll, movie, embu, ttt-ending, ttt-theater, force-select, ...
  --ui                         ... with the debug panel
  --size WxH                   ... of this size (default 960x720)
  --no-shadows                 ... without the fighters' shadows (the shadow test's reference)
  --variant N, --coop, --chicken, --boss
                               ... the screen's variant (some screens)

  --game-data                  open the Game data screen (convert, add or remove games) first
  -h, --help                   this help

In a browser the options go in the page's query: http://127.0.0.1:8770/?--stats&--arcade&10
";

/// In a browser: the assets are served next to the page (`assets/`); the page's query string gives the options
/// (`?--debug&--arcade&10`).
#[cfg(target_arch = "wasm32")]
pub fn main() {
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);
    let query = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
    let mut args = vec!["openkumite".to_string()];
    args.extend(query.trim_start_matches('?').split('&').filter(|a| !a.is_empty()).map(|a| a.replace("%20", " ")));
    // (no game data in this browser yet: the Game data screen first)
    if gamedata::web::no_data() {
        use winit::platform::web::EventLoopExtWebSys;
        match EventLoop::new() {
            Ok(l) => l.spawn_app(datascreen::Root::data("assets".into(), args)),
            Err(e) => page_error(&format!("The game did not start: {e}")),
        }
        return;
    }
    if let Err(e) = run("assets".into(), "assets".into(), args) {
        log::error!("{e:#}");
        page_error(&format!("The game did not start: {e:#}"));
    }
}

/// In a browser: a failure the game cannot go on from, shown on the page (`#error`, web/index.html), not only in the
/// console (else the page stays black).
#[cfg(target_arch = "wasm32")]
fn page_error(message: &str) {
    if let Some(e) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("error")) {
        e.set_text_content(Some(&format!("{}{message}\n", e.text_content().unwrap_or_default())));
    }
}

/// What waits for its files to arrive (a browser).
enum Waiting {
    Fight(Box<FightSetup>, Vec<usize>),
    Tag(Box<tagrun::TagSetup>),
}

/// Writes the files read when dropped (`--record-reads`).
struct RecordReads(std::path::PathBuf, std::path::PathBuf);

impl Drop for RecordReads {
    fn drop(&mut self) {
        let list: Vec<(String, u64)> = kumite_fs::recorded()
            .iter()
            .filter_map(|p| {
                let rel = p.strip_prefix(&self.1).ok()?;
                let size = std::fs::metadata(p).ok()?.len();
                Some((format!("assets/{}", rel.to_string_lossy().replace('\\', "/")), size))
            })
            .collect();
        if let Err(e) = std::fs::write(&self.0, serde_json::to_vec(&list).unwrap_or_default()) {
            log::error!("{}: {e}", self.0.display());
        }
    }
}

/// The game for the assets in `root` and the command line `args`; None when the command line did its work already
/// (`--help`, `--shot`, `--export-video`).
fn new_app(root: std::path::PathBuf, args: Vec<String>) -> Result<Option<App>> {
    if args.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        #[cfg(not(target_arch = "wasm32"))]
        print!("{HELP}");
        #[cfg(target_arch = "wasm32")]
        log::info!("{HELP}");
        return Ok(None);
    }
    log::info!("assets: {}", root.display());
    // `--record-reads FILE`: the files read until the end, as [path under the assets, size] (web/make_preload.sh)
    let _record = args.iter().position(|a| a == "--record-reads").and_then(|i| args.get(i + 1)).map(|f| {
        kumite_fs::record();
        RecordReads(std::path::PathBuf::from(f), root.clone())
    });
    let mut args = args;
    // `--demo FILE` replays a recorded session: its launch arguments come first, then the ones given now
    let value_of = |args: &[String], name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let without = |args: &[String], names: &[&str]| -> Vec<String> {
        let mut out = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if names.contains(&a.as_str()) {
                it.next();
            } else {
                out.push(a.clone());
            }
        }
        out
    };
    let mut playback = None;
    if let Some(path) = value_of(&args, "--demo") {
        let file = demo::DemoFile::load(Path::new(&path))?;
        log::info!("playing demo {path}: {} steps, args {:?}", file.len(), file.args);
        let mut a = vec![args[0].clone()];
        a.extend(file.args.iter().cloned());
        a.extend(without(&args[1..], &["--demo"]));
        args = a;
        playback = Some(demo::Playback::new(file));
    }
    // tool options stay out of a demo (keys given by --keys are recorded as keys)
    let demo_args: Vec<String> =
        without(&args[1..], &["--assets", "--demo", "--record-demo", "--shot", "--frames", "--screen", "--keys", "--quit-after"]).into_iter().filter(|a| a != "--ui").collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    // a script argument can be the script itself or @file
    let script = |name: &str| -> Result<Vec<Pad>> {
        match arg(name) {
            Some(s) if s.starts_with('@') => {
                let text = kumite_fs::read_to_string(Path::new(&s[1..])).with_context(|| format!("reading {}", &s[1..]))?;
                kumite_game::parse_script(&text)
            }
            Some(s) => kumite_game::parse_script(&s),
            None => Ok(Vec::new()),
        }
    };
    let flag = |name: &str| args.iter().any(|a| a == name);
    let assets = Assets::new(root)?;
    // (online, the hello says the assets' fingerprint: a browser fetches it early)
    kumite_fs::prefetch(&[assets.root.join("manifest.json")]);
    let gd = assets.root.join("gamedata");
    let _ = SHADOWS.set(assets.gamedata("shadows.json").unwrap_or_default());
    let sandbox = !flag("--mode") && !flag("--online") && !flag("--host") && !flag("--join") && ["--fight", "--models", "--stage", "--p1", "--p2", "--intro", "--no-intro"].iter().any(|f| flag(f));
    let mut roster = Roster::load(&gd);
    if let Some(d) = roster.ttt.as_mut().and_then(Arc::get_mut) {
        d.original_unlocks = arg("--ttt-unlocks").as_deref() == Some("original");
    }
    // (by default the roster's first two characters' first costumes)
    let first = |k: usize| roster.characters.get(k).and_then(|c| c.costumes.first().copied()).unwrap_or(0);
    let models = match arg("--models") {
        Some(m) => {
            let v: Vec<usize> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            [v.first().copied().unwrap_or_else(|| first(0)), v.get(1).copied().unwrap_or_else(|| first(1))]
        }
        None => [first(0), first(1)],
    };
    // four models: a tag battle, P1 and P2 with the third and the fourth as partners
    let tag_models = arg("--models").and_then(|m| {
        let v: Vec<usize> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        Some([*v.get(2)?, *v.get(3)?])
    });
    let stage = arg("--stage").and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut debug = Debug::new(flag("--debug"), models, stage);
    debug.paused = flag("--paused");
    // `--free-cam yaw,pitch,distance[,pan x,y,z]`: start with the debug orbit camera (radians, metres; the pan moves
    // its centre from the fighters' midpoint 1 m up)
    if let Some(v) = arg("--free-cam") {
        let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        anyhow::ensure!(n.len() == 3 || n.len() == 6, "--free-cam yaw,pitch,distance[,x,y,z]");
        let pan = if n.len() == 6 { glam::Vec3::new(n[3], n[4], n[5]) } else { glam::Vec3::ZERO };
        debug.free_cam = Some(debug::FreeCam { yaw: n[0], pitch: n[1], distance: n[2], pan });
    }
    debug.speed = arg("--speed").and_then(|s| s.parse().ok()).unwrap_or(1.0f32).clamp(0.05, 4.0);
    if let Some(d) = arg("--draw") {
        for part in d.split(',') {
            let all = part == "all";
            debug.draw_hurt |= all || part == "hurt";
            debug.draw_push |= all || part == "push";
            debug.draw_attack |= all || part == "attack";
            debug.draw_skeleton |= all || part == "skeleton";
            debug.draw_samples |= all || part == "samples";
        }
    }
    let attract: serde_json::Value = kumite_sim::data::load(&gd.join("attract.json")).unwrap_or_default();
    let mut hud_data = hud::HudData::load(&roster.screens, &roster.ball_hud);
    // the extra fighters (roster.json selections with a "source"): their HUD names
    if let Ok(b) = kumite_fs::read(&gd.join("roster.json")) {
        let r: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
        for e in r["selections"]["entries"].as_array().into_iter().flatten().filter(|e| e["source"].is_string()) {
            if let (Some(m), Some(n)) = (e["model_record"].as_u64(), e["name"].as_str()) {
                hud_data.extra_names.insert(m as usize, n.to_string());
            }
        }
    }
    let mut hud = Hud::new(hud_data);
    // Tekken Tag with Tekken 3's HUD in its extras (Tekken Force, Tekken Ball): its layout, every fighter's name on its
    // plates in its font (Tekken 3 has no name pictures of Tekken Tag's fighters)
    let t3_screens: Option<serde_json::Value> = roster.ttt.as_ref().and_then(|_| serde_json::from_slice(&kumite_fs::read(&assets.root.join("t3/gamedata/screens.json")).ok()?).ok());
    // (and its TEKKEN BALL over the human's bar: Tekken Tag's screens have none)
    if let Some(m) = t3_screens.as_ref().map(modes::ModeData::load) {
        (roster.modes.ball_label, roster.modes.label_colour) = (m.ball_label, m.label_colour);
    }
    hud.t3 = t3_screens.map(|s| {
        let mut d = hud::HudData::load(&s, &roster.ball_hud);
        let r: serde_json::Value = assets.gamedata("roster.json").unwrap_or_default();
        for e in r["selections"]["entries"].as_array().into_iter().flatten() {
            if let (Some(m), Some(n)) = (e["model_record"].as_u64(), e["name"].as_str()) {
                // (the costume's own name, the PS2's: PANDA, not "KUMA / PANDA")
                let n = roster.ttt.as_ref().and_then(|t| t.name(m as usize)).unwrap_or_else(|| n.to_uppercase());
                d.extra_names.insert(m as usize, n);
            }
        }
        d
    });
    // (and the AI's matches: what it wins is not the player's)
    if arg("--shot").is_some() || flag("--ai") {
        save::set_read_only();
    }
    #[cfg(not(target_arch = "wasm32"))]
    log::info!("save: {}", save::save_dir().join(save::file()).display());
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(m) = save::lock() {
        debug.say(m);
    }
    let records = save::Records::load(&roster.modes.ta_defaults, &roster.modes.survival_defaults);
    menu::set_difficulty(records.difficulty);
    menu::set_rules(records.rules.unwrap_or(menu::RULES));
    ttt::set_progress(records.ttt.clone());
    let graphics = records.graphics.clone().with_args(|n| arg(n), |n| flag(n))?;
    let graphics_preset = arg("--graphics").map(|p| graphics::Preset::parse(&p)).transpose()?;
    let mut app = App {
        catalog: Catalog::load(&gd),
        roster,
        ai: kumite_game::ai_data(&assets)?,
        sound: kumite_game::sound::SoundData::load(&assets).map_err(|e| log::warn!("no sound data: {e:#}")).ok().map(Arc::new),
        boss_change: kumite_game::scene::BossChangeData::load(&assets).map_err(|e| log::warn!("no scenes.json: {e:#}")).ok(),
        attract: Attract::default(),
        open_records: None,
        records_music: None,
        quit_in: None,
        continue_player: None,
        ending_hold: 0,
        theater_music: None,
        roll_music: None,
        embu_data: kumite_game::embu::EmbuData::load(&assets).map(Arc::new).map_err(|e| log::warn!("no attract.json embu: {e:#}")).ok(),
        embu: None,
        ttt_ending: None,
        bowl: None,
        posers: Default::default(),
        poser_models: HashMap::new(),
        attract_demo_list: attract["demo_fight"]["p1_list"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as usize).collect()).unwrap_or_default(),
        attract_demo_level: attract["demo_fight"]["ai_level"].as_u64().unwrap_or(0) as usize,
        attract_steps: attract["cycle"]["steps"].as_array().cloned().unwrap_or_default(),
        vfx: None,
        effect_sheets: HashMap::new(),
        rumble: kumite_game::rumble::Rumble::new(None),
        rumble_fight: false,
        tag_stage: None,
        pending_launch: None,
        pending_replay: None,
        waiting: None,
        net: None,
        room: None,
        online_mode: None,
        setup_clock: None,
        actor_cache: Default::default(),
        fighter_preload: Preloader::with_workers(default_workers()),
        preload_gate: WaitGate::new(Duration::from_secs(20)),
        started: Instant::now(),
        failed: HashSet::new(),
        signal: online::DEFAULT_SIGNAL.to_string(),
        online_back: None,
        hash_every: None,
        round_time: None,
        ai_seats: [None; 4],
        stage_lights: stage_lights(&gd),
        scene_lights: scene_lights(&gd),
        rounds: None,
        hash_steps: 0,
        hash_detail: false,
        #[cfg(not(target_arch = "wasm32"))]
        net_bad: netplay::NetPlay::bad_from_args(&args),
        gamepads: None,
        audio: None,
        suspended: false,
        game_data: false,
        log_menu_open: false,
        scene_counts: DrawSceneCounts::default(),
        skin_scratch: kumite_assets::PoseScratch::default(),
        log_export_msg: None,
        data_message: None,
        assets,
        models,
        tag_models,
        ttt_run: None,
        stage,
        intro: if flag("--no-intro") { None } else { Some(arg("--intro").and_then(|v| v.parse().ok()).unwrap_or(0)) },
        sandbox,
        window: None,
        graphics,
        display: graphics::Display::unknown(),
        graphics_preset,
        graphics_args: args.clone(),
        #[cfg(target_arch = "wasm32")]
        fullscreen_pending: false,
        #[cfg(target_arch = "wasm32")]
        page_view: [0, 0],
        #[cfg(target_arch = "wasm32")]
        page_fullscreen: false,
        #[cfg(target_arch = "wasm32")]
        page_api: false,
        renderer: None,
        scene: None,
        fight: None,
        screen: (!sandbox).then(Screen::title),
        art: None,
        hud,
        vs_fights: 0,
        vs_record: Default::default(),
        run: None,
        ball_cpu: [false; 2],
        arcade_cpu: [false, true],
        ball_counts: Vec::new(),
        force: None,
        force_ko_boss: flag("--ko-boss"),
        tag: None,
        force_data: kumite_sim::data::load::<kumite_game::force::ForceData>(&gd.join("force.json")).map(Arc::new).map_err(|e| log::warn!("no force.json: {e:#}")).ok(),
        seed: unix_time() as u32,
        keys: HashSet::new(),
        tapped: HashSet::new(),
        net_start: [false; 2],
        net_linger: None,
        script: script("--p1")?,
        p2_script: script("--p2")?,
        debug,
        egui: None,
        drag: None,
        drag_pan: false,
        cursor: (0.0, 0.0),
        last: Instant::now(),
        lag: Duration::ZERO,
        steps: 0,
        step_stats: Default::default(),
        step_stats_log: None,
        probe_baselines_logged: false,
        records,
        key_script: arg("--keys").map(|k| parse_keys(&k)).transpose()?.unwrap_or_default(),
        quit_after: arg("--quit-after").and_then(|v| v.parse().ok()),
        play_script: arg("--play").map(|s| parse_play(&s)).transpose()?.unwrap_or_default(),
        frames: 0,
        logic_steps: 0,
        demo_rec: None,
        replay_rec: None,
        replay_next: None,
        replay_view: None,
        replay_counters_before: None,
        replay_joins: Vec::new(),
        replay_join_next: 0,
        replay_quiet: false,
        replay_tag_stage: None,
        replays: None,
        keys_after: None,
        #[cfg(not(target_arch = "wasm32"))]
        video_dialog: None,
        #[cfg(not(target_arch = "wasm32"))]
        video_export: None,
        demo_out: None,
        demo_play: None,
        history: Default::default(),
        saved: None,
        #[cfg(target_arch = "wasm32")]
        pending_renderer: Default::default(),
    };
    // the demo: played (its seed), and recorded with --debug (F11 saves it) or --record-demo FILE (saved on exit)
    if let Some(pb) = &playback {
        app.seed = pb.file.seed;
    }
    app.demo_out = arg("--record-demo").map(Into::into);
    if (flag("--debug") && playback.is_none()) || app.demo_out.is_some() {
        app.demo_rec = Some(demo::DemoFile::new(app.seed, demo_args));
    }
    app.demo_play = playback;
    // `--arcade N [--player name|id] [--costume C] [--difficulty D]`: arcade from stage N (1.., within the ladder)
    if let Some(n) = arg("--arcade") {
        let level: usize = n.parse().context("--arcade N: a stage number from 1")?;
        let player = match arg("--player") {
            Some(p) => {
                let idx = app.roster.characters.iter().position(|c| p.parse::<usize>().ok() == Some(c.id) || c.name.eq_ignore_ascii_case(&p));
                let idx = idx.with_context(|| format!("--player {p}: no such character (names: {})", app.roster.characters.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")))?;
                Some((idx, arg("--costume").and_then(|c| c.parse().ok()).unwrap_or(0)))
            }
            None => None,
        };
        let difficulty = arg("--difficulty").and_then(|d| d.parse().ok());
        app.screen = None;
        app.arcade_from(level.max(1) - 1, player, difficulty);
    }
    app.hash_every = arg("--hash-log").and_then(|n| n.parse().ok());
    app.round_time = arg("--round-time").and_then(|n| n.parse().ok());
    app.rounds = arg("--rounds").and_then(|n| n.parse().ok());
    if let Some(s) = arg("--signal") {
        app.signal = s;
    }
    {
        app.net = netplay::NetPlay::from_args(&args)?;
        // `--online ROOM` / `--host [PORT]` / `--join HOST[:PORT]` with `--name NICK`: meet, then the VS select
        // (the same letters the menu's nickname row takes)
        onlinemenu::set_default_name(&arg("--name").unwrap_or_else(|| app.records.online_name.clone()).to_uppercase());
        let name = onlinemenu::default_name();
        // (`--locals 2`: two players at this computer; `--host-room`: this one creates the room)
        let locals: u8 = arg("--locals").and_then(|n| n.parse().ok()).unwrap_or(1).clamp(1, 2);
        if let Some(room) = arg("--online") {
            let link = online::room_link(&app.signal, &room.to_uppercase(), &name, locals, flag("--host-room"));
            app.enter_room(link);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if flag("--host") || arg("--join").is_some() {
            let link = match arg("--join") {
                Some(addr) => direct::join(&addr, &name, locals)?,
                None => direct::host(arg("--host").and_then(|p| p.parse().ok()).unwrap_or(direct::DEFAULT_PORT), &name, locals)?,
            };
            app.enter_room(link);
        }
    }
    app.hash_detail = flag("--hash-detail");
    if let Some(seed) = arg("--seed").and_then(|n| n.parse().ok()) {
        app.seed = seed;
    }
    // `--screen online` in a window (testing ONLINE: --variant N the way, --code the room code or address)
    if arg("--shot").is_none() && arg("--screen").as_deref() == Some("online") {
        let mut o = onlinemenu::OnlineMenu::new(app.seed, 1);
        o.preset(arg("--variant").and_then(|v| v.parse().ok()).unwrap_or(0), arg("--code"));
        app.screen = Some(Screen::Online(Box::new(o)));
    }
    // `--mode NAME ...`: that mode straight away (debugging)
    app.pending_launch = launch::from_args(&args, &app.roster)?;
    app.pending_replay = arg("--replay");
    if app.pending_launch.is_some() {
        app.screen = None;
    }
    // the attract loop from its first step (boot: request_scene(3))
    if !sandbox && arg("--arcade").is_none() && arg("--shot").is_none() && app.pending_launch.is_none() && arg("--online").is_none() && !flag("--host") && !flag("--join") && arg("--screen").is_none()
    {
        app.request_title();
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(id) = arg("--export-video") {
        let out = arg("--out").context("--export-video ID --out FILE.mp4")?;
        let size = arg("--size").map_or(Ok((1920, 1080)), |s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).context("--size WIDTHxHEIGHT"))?;
        let free_cam = app.debug.free_cam;
        let frames = arg("--frames").and_then(|f| f.parse().ok()).unwrap_or(600);
        return export_video(&mut app, &id, frames, Path::new(&out), size, !flag("--no-hud"), free_cam).map(|()| None);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = arg("--shot") {
        let frames = arg("--frames").and_then(|f| f.parse().ok()).unwrap_or(0);
        // (the same picture each run: the seed 1, but --seed's)
        app.seed = arg("--seed").and_then(|n| n.parse().ok()).unwrap_or(1);
        let screen = arg("--screen");
        return screenshot(&mut app, &path, frames, flag("--ui"), screen.as_deref()).map(|()| None);
    }
    if !flag("--mute") {
        app.audio = audio::Audio::new();
    }
    app.gamepads = Some(gamepad::Gamepads::new());
    app.rumble = kumite_game::rumble::Rumble::new(kumite_game::rumble::RumbleData::load(&app.assets));
    Ok(Some(app))
}

/// `data`: the game data's folder (the Game data screen's); `root`: the main game's (Tekken Tag Tournament's is its pack's).
#[cfg_attr(target_os = "android", allow(unused_variables))] // (Android's own screen keeps its data)
fn run(data: std::path::PathBuf, root: std::path::PathBuf, args: Vec<String>) -> Result<()> {
    #[allow(unused_mut)] // (a browser's event loop takes it)
    let Some(mut app) = new_app(root, args.clone())?
    else {
        return Ok(());
    };
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    EventLoop::new()?.run_app(&mut datascreen::Root::game(data, args, app))?;
    #[cfg(target_os = "android")]
    EventLoop::new()?.run_app(&mut app)?;
    #[cfg(target_arch = "wasm32")]
    {
        use winit::platform::web::EventLoopExtWebSys;
        EventLoop::new()?.spawn_app(datascreen::Root::game(data, args, app));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn inline_arena_positions_match_collect_order_with_and_without_spill() {
        let values = [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z, glam::Vec3::ONE, glam::Vec3::splat(2.0)];
        let collected: Vec<_> = values.to_vec();
        let mut inline = super::InlinePositions::<4>::new();
        for value in values[..4].iter().copied() {
            inline.push(value);
        }
        assert_eq!(inline.as_slice(), &collected[..4]);
        assert!(inline.spill.is_empty(), "the ordinary four-actor case stays on stack");
        inline.push(values[4]);
        assert_eq!(inline.as_slice(), collected);
        assert_eq!(inline.as_slice().last(), Some(&values[4]));
    }

    #[test]
    fn inline_target_marks_match_collect_order_with_and_without_spill() {
        let marks = [(0, glam::Vec3::X, true), (2, glam::Vec3::Y, false), (3, glam::Vec3::Z, true), (1, glam::Vec3::ONE, false), (0, glam::Vec3::splat(2.0), true)];
        let collected: Vec<_> = marks.to_vec();
        let mut inline = super::InlineTargetMarks::new();
        for mark in marks[..4].iter().copied() {
            inline.push(mark);
        }
        assert_eq!(inline.as_slice(), &collected[..4]);
        assert!(inline.spill.is_empty(), "all supported marker lists fit on stack");
        inline.push(marks[4]);
        assert_eq!(inline.as_slice(), collected);
    }

    #[test]
    fn tag_title_matches_the_previous_health_string_joins() {
        let health = [1, 20, -3, 400];
        let legacy_hp: Vec<String> = health.iter().map(i32::to_string).collect();
        let phase = kumite_game::tag::TagPhase::Fight;
        let expected = format!("OpenKumite — TAG BRAWL — {} | {:>2}s | {}  {:?}", legacy_hp[..2].join(" "), 61, legacy_hp[2..].join(" "), phase);
        assert_eq!(super::tag_window_title(health, 61 * 60 + 59, &phase), expected);
    }

    #[test]
    fn frame_stage_mesh_visibility_matches_full_hidden_and_force_final_cases() {
        let sky = ["sky-a", "sky-b"];
        let statics = ["static-a", "static-b", "static-c"];

        let (visible_sky, visible_statics, models) = super::frame_mesh_lists(&sky, &statics, super::StageMeshVisibility::Full, 7);
        assert_eq!(visible_sky.iter().copied().collect::<Vec<_>>(), sky);
        assert_eq!(visible_statics.iter().copied().collect::<Vec<_>>(), statics);
        assert_eq!(models, 7);

        let (hidden_sky, hidden_statics, _) = super::frame_mesh_lists(&sky, &statics, super::StageMeshVisibility::Hidden, ());
        assert!(hidden_sky.is_empty());
        assert!(hidden_statics.is_empty());

        let (final_sky, final_statics, _) = super::frame_mesh_lists(&sky, &statics, super::StageMeshVisibility::StaticsOnly, ());
        assert!(final_sky.is_empty());
        assert_eq!(final_statics.iter().copied().collect::<Vec<_>>(), statics);
    }

    /// The scene advances its own walkers once; Tag's game-owned copies are advanced elsewhere.
    #[test]
    fn arena_walker_stepping_respects_scene_ownership() {
        let walker = || {
            let mut walker =
                kumite_game::crowd::Walker::new(&serde_json::json!({"motions": [0], "wait": [0, 0], "start": [0, 0]}), &serde_json::json!({"0": [1.0, 0.0, 0.0]}), &serde_json::json!([1.0]), 1);
            walker.frames.insert((0, 0), 10);
            walker
        };

        let mut owned = [walker(), walker()];
        super::step_owned_walkers(owned.iter_mut(), true);
        assert!(owned.iter().all(|walker| walker.now().is_some_and(|(_, frame, _, _)| frame == 1)));

        let mut game_owned = [walker(), walker()];
        super::step_owned_walkers(game_owned.iter_mut(), false);
        assert!(game_owned.iter().all(|walker| walker.now().is_some_and(|(_, frame, _, _)| frame == 0)));
    }

    /// Round 35 (Manus load audit): only a caller replacing the people skips
    /// the arena's default crowd.
    #[test]
    fn stage_load_skips_default_people_only_when_replaced() {
        assert!(super::should_load_default_people(false));
        assert!(!super::should_load_default_people(true));
    }

    /// #416: the attract demo brings the extra fighters (Tekken 2's) too, after the original's list.
    #[test]
    fn the_demo_fights_bring_the_extra_fighters() {
        let roster = super::Roster::load(&crate::test_assets().join("gamedata"));
        if roster.characters.is_empty() {
            return;
        }
        let ids = [1, 8, 0];
        let list: Vec<usize> = super::demo_list(&roster, &ids).into_iter().map(|i| roster.characters[i].id).collect();
        assert!(list.starts_with(&ids), "the original's first: {list:?}");
        assert!(roster.characters.iter().filter(|c| !c.prefix.is_empty()).all(|c| list.contains(&c.id)), "{list:?}");
    }

    /// #420: a Tekken 2 fighter winning is called by its Tekken 3 namesake's name (Paul's model 71); one without a
    /// namesake (Kazuya) by none (its bank has no name: YOU WIN instead of a grunt).
    #[test]
    fn tekken_2_winners_take_their_tekken_3_namesakes_call() {
        let roster = super::Roster::load(&crate::test_assets().join("gamedata"));
        let extra = |name: &str| roster.characters.iter().find(|c| !c.prefix.is_empty() && c.name == name);
        let (Some(paul), Some(kazuya)) = (extra("Paul"), extra("Kazuya")) else { return };
        assert_eq!(super::namesake(&roster, paul), Some(71));
        assert_eq!(super::namesake(&roster, kazuya), None);
    }

    /// #352: Hong Kong's light 3 from green (cos 1, p 0) through yellow to red (p 0x800) and back, as 0x80082664
    /// blends it (p 0x400: f 512, 255 - 127).
    #[test]
    fn hong_kong_light_pulses_red_and_green() {
        let at = |frame| super::pulse_colour([255, 0, 0], [0, 255, 0], 0x11, frame);
        // (17 x 241 = 4097: p 1 again)
        assert_eq!([at(0), at(241)], [[1, 255, 0], [1, 255, 0]]);
        assert_eq!(super::pulse_colour([255, 0, 0], [0, 255, 0], 0x400, 1), [128, 128, 0]);
        assert_eq!(super::pulse_colour([255, 0, 0], [0, 255, 0], 0x400, 2), [255, 0, 0]);
    }

    /// #353, Gun Jack's flight looking up: an extra stage's drum is moved down the screen by tan(pitch) as the
    /// original's screen-space rows (not turned with the camera, which bends and tilts them); an arcade sky goes down
    /// past its `max_y`.
    #[test]
    fn the_backdrops_follow_a_camera_looking_up() {
        use super::{drum_place, sky_row, Camera};
        let eye = glam::Vec3::new(1.0, 2.0, 3.0);
        let (mut up, mut level) = (Camera::new(eye, eye + glam::Vec3::new(0.5, 1.0, -1.0), 0.8), Camera::new(eye, eye + glam::Vec3::new(0.5, 0.0, -1.0), 0.8));
        (up.roll, level.roll) = (0.1, 0.1);
        // the drum's points (vertex at angle a looks along (-sin a, y, -cos a)) about the view's yaw, -0.46
        let screen = |c: &Camera, a: f32, y: f32| (c.projection(4.0 / 3.0) * c.view() * drum_place(c)).project_point3(glam::Vec3::new(-a.sin(), y, -a.cos())).truncate();
        // (tan(pitch) 1 / sqrt(1.25) down the view, turned by the roll, then projected)
        let proj = up.projection(4.0 / 3.0);
        let down = glam::Mat2::from_angle(0.1) * glam::Vec2::new(0.0, -1.0 / 1.25f32.sqrt()) * glam::Vec2::new(proj.x_axis.x, proj.y_axis.y);
        for (a, y) in [(-0.46, 0.0), (-0.1, 0.3), (-0.8, 0.6), (-0.46, -0.2)] {
            let (p, q) = (screen(&up, a, y), screen(&level, a, y) + down);
            assert!(p.distance(q) < 1e-4, "{a} {y}: {p} {q}");
        }
        // a row straight across the screen with the height times the depth (vs_sky, sky_rows); without, it bows
        let m = up.projection(4.0 / 3.0) * up.view() * drum_place(&up);
        let row = |a: f32, y: f32| {
            let w = (m * glam::Vec4::new(-a.sin(), 0.0, -a.cos(), 1.0)).w;
            let c = m * glam::Vec4::new(-a.sin(), y * w, -a.cos(), 1.0);
            glam::Vec2::new(c.x, c.y) / c.w
        };
        for y in [0.6, 0.2, -0.2] {
            let (l, mid, r) = (row(-0.46 - 0.5, y), row(-0.46, y), row(-0.46 + 0.5, y));
            assert!((mid - l).perp_dot((r - l).normalize()).abs() < 1e-5, "row {y}: {l} {mid} {r}");
        }
        let p = kumite_assets::SkyPicture { image: 0, fov: 48.0, ybase: -32.0, pitchmul: 288.0, top: None, bottom: None, max_y: Some(0.0), min_y: Some(-64.0) };
        assert_eq!(sky_row(&p, -400.0), 418.0);
        assert_eq!(sky_row(&p, 400.0), -64.0);
    }

    /// Round state 9's hold: the arcade's last stage won (the ending), any Team Battle match over (the next member or
    /// the results; #347: the win pose's last picture, not the next screen at once), the next Survival or ladder
    /// opponent; none in VS or after a ladder lost.
    #[test]
    fn the_last_picture_holds_while_what_follows_loads() {
        use super::{load_hold, menu, Mode, Phase};
        let setup = |mode, level| menu::FightSetup { mode, players: [(0, 0); 2], stage: 0, difficulty: 0, level, handicap: [100; 2], ball: None, partners: None };
        let over = |w| Phase::MatchOver { winner: w };
        assert_eq!(load_hold(Some(&setup(Mode::Arcade, 9)), 10, over(Some(0)), [false, true]), menu::ENDING_HOLD);
        assert_eq!(load_hold(Some(&setup(Mode::Arcade, 3)), 10, over(Some(0)), [false, true]), menu::LOAD_HOLD);
        assert_eq!(load_hold(Some(&setup(Mode::Arcade, 3)), 10, over(Some(1)), [false, true]), 0);
        assert_eq!(load_hold(Some(&setup(Mode::Survival, 0)), 0, over(Some(0)), [false, true]), menu::LOAD_HOLD);
        assert_eq!(load_hold(Some(&setup(Mode::TeamBattle, 0)), 0, over(Some(0)), [false, true]), menu::LOAD_HOLD);
        assert_eq!(load_hold(Some(&setup(Mode::TeamBattle, 0)), 0, over(Some(1)), [false, true]), menu::LOAD_HOLD);
        assert_eq!(load_hold(Some(&setup(Mode::Versus, 0)), 0, over(Some(0)), [false, true]), 0);
        assert_eq!(load_hold(None, 0, over(Some(0)), [false, true]), 0);
        // (2P's run, won from a challenger)
        assert_eq!(load_hold(Some(&setup(Mode::Arcade, 3)), 10, over(Some(1)), [true, false]), menu::LOAD_HOLD);
    }

    /// Force's final stage at its start (eye (0, -3500, -7000), pitch 170): the floor from row 324, as the PS1 shows
    /// it (PCSX-Redux, vsync 1080).
    #[test]
    fn force_finals_floor_ends_where_the_ps1s_fill_does() {
        let v = kumite_sim::camera::View { eye: [0, -3500, -7000], pitch: 170, yaw: 0, h: 500, roll: 0 };
        let z = super::force_final_floor_z(&v);
        let p = 170.0 * std::f64::consts::TAU / 4096.0;
        let (dy, d) = (3500.0, z + 7000.0);
        let row = 240.0 + 500.0 * 7122.0 / 4096.0 * (p.cos() * dy - p.sin() * d) / (p.sin() * dy + p.cos() * d);
        assert!((row - 324.0).abs() < 1e-6, "row {row}, z {z}");
        assert!((2300.0..2400.0).contains(&z), "z {z}");
    }

    /// Ball's strip in a 4:3 window shows the PS1's texels; beside it, out to 21:9, no join of the picture's ends.
    #[test]
    fn balls_strip_is_the_originals_in_4_3_and_has_no_join_beside_it() {
        // the texel (0..1024) shown x texels right of the screen's middle
        let texel = |scroll: f32, x: f32| {
            let at = (x - super::strip_x(scroll)) / 1024.0;
            let w = super::STRIP_TURNS.windows(2).find(|w| (w[0].0..=w[1].0).contains(&at)).expect("the strip covers the screen");
            (w[0].1 + (w[1].1 - w[0].1) * (at - w[0].0)) * 1024.0
        };
        for scroll in (0..4096).map(|s| s as f32 / 4.0) {
            // in the 4:3 picture as the PS1's sprites: texel scroll + 64 at its left edge, the turns repeating
            for x in -184..184 {
                let d = (texel(scroll, x as f32).rem_euclid(1024.0) - (x as f32 + 184.0 + scroll + 64.0).rem_euclid(1024.0)).abs();
                assert!(d < 0.01 || d > 1023.99, "scroll {scroll} x {x}");
            }
            // beside it in 21:9, no join of the picture's ends (a mirrored turn comes back to the texels it left)
            for x in (-322..-185).chain(184..322) {
                let turn = |x: f32| (texel(scroll, x + 0.3) / 1024.0).floor();
                assert_eq!(turn(x as f32), turn(x as f32 + 1.0), "scroll {scroll} x {x}");
            }
        }
    }

    /// The lens flare's discs lie through the centre, the first three quarters of the way to the sun; none once the sun
    /// is 333 pixels from the centre; a fighter on the line to the sun puts them out.
    #[test]
    fn the_flare_lies_through_the_centre_towards_the_sun() {
        let f = super::Flare { sun: glam::Vec3::new(0.0, 0.0, -10.0), strength: 0.5, discs: vec![(0, 1.0, 128.0); 9] };
        let (eye, aspect) = (glam::Vec3::ZERO, 4.0 / 3.0);
        // the sun 100 pixels right of the centre (x 1 is 320 pixels)
        let q = f.quads(glam::Mat4::from_translation(glam::Vec3::new(100.0 / 320.0, 0.0, 0.0)), aspect, eye, &[]);
        assert_eq!(q.len(), 9);
        let x = |k: usize| (q[k].1[0] - 0.5) * 640.0;
        assert!(x(4).abs() < 1e-3 && (x(0) - 75.0).abs() < 1e-3 && (x(8) + 75.0).abs() < 1e-3);
        // (at the centre's height: half again as big; a brightness of 128 x 0.5)
        assert!((q[0].1[3] * 448.0 - 96.0).abs() < 1e-3 && (q[0].2 - 0.5).abs() < 1e-6);
        assert!(f.quads(glam::Mat4::from_translation(glam::Vec3::new(340.0 / 320.0, 0.0, 0.0)), aspect, eye, &[]).is_empty());
        let shaded = f.quads(glam::Mat4::IDENTITY, aspect, eye, &[glam::Vec3::new(0.0, 0.0, -2.0)]);
        assert!(shaded.iter().all(|d| d.2 == 0.0));
    }

    /// A Force round won while the stage still runs (soldiers 0, 1; the boss 6; the final stage's fight 9) is the
    /// clock run out: GAME OVER; only a stage at its tally (7, or the final stage's 10) is cleared.
    #[test]
    fn a_force_round_won_before_the_stage_is_clear_is_the_clock_run_out() {
        for state in [0, 1, 3, 4, 5, 6, 8, 9] {
            assert!(!super::force_cleared(state, false), "state {state}: time up, not a clear");
        }
        assert!(super::force_cleared(7, false) && super::force_cleared(10, false) && super::force_cleared(6, true));
    }

    use super::*;

    /// Force's bosses over a run, for every character and 1, 2 and 4 players: Tekken 3 alone has the PS1's table's
    /// (0x800B685C), else no boss of an earlier stage comes again and none twice in a stage, in co-op none a player's own;
    /// Tekken 3 and Tekken Tag (its slice's force.json and roster). Fewer players get the first of the picks for more.
    #[test]
    fn force_bosses_never_come_again_in_a_run() {
        let t3 = Assets::new(test_assets()).map_err(|e| eprintln!("skipping Tekken 3: {e:#}")).ok();
        for a in [t3, crate::netplay::tests::ttt_slice_assets()].into_iter().flatten() {
            let roster = menu::Roster::load(&a.root.join("gamedata"));
            let data: kumite_game::force::ForceData = a.gamedata("force.json").unwrap();
            let stride = if roster.ttt.is_some() { 8 } else { 4 };
            for (k, c) in roster.characters.iter().enumerate() {
                let selection = c.id * stride + roster.costume_of.get(&c.costumes[0]).copied().unwrap_or(0);
                for players in [1, 2, 4] {
                    let mut met = Vec::new();
                    for index in 0..data.final_index() {
                        let others: Vec<usize> = (1..players).map(|j| (k + 3 * j + 1) % roster.characters.len()).collect();
                        let own: Vec<usize> = std::iter::once(c.id).chain(others.iter().map(|&i| roster.characters[i].id)).collect();
                        let ctx = ForceCtx { difficulty: 0, index, selection, player_char: c.id, player: (k, 0), met: met.clone(), others };
                        let first = data.boss(selection, c.id, index);
                        let picks = force_boss_picks(&roster, &data, &ctx, first, players);
                        let say = format!("{} stage {index}, {players} players: {picks:?} after {met:?}", c.name);
                        assert_eq!(picks.len(), players, "{say}");
                        if players > 1 {
                            assert_eq!(force_boss_picks(&roster, &data, &ctx, first, 4)[..players], picks[..], "{say}");
                        }
                        if roster.ttt.is_none() && players == 1 {
                            assert_eq!(picks, [first], "{say}: the PS1's");
                        } else {
                            assert!(picks.iter().enumerate().all(|(j, p)| !met.contains(&p.0) && picks[..j].iter().all(|q| q.0 != p.0)), "{say}");
                        }
                        if players > 1 {
                            assert!(picks.iter().all(|p| !own.contains(&p.0)), "{say}: a player's own {own:?}");
                        }
                        met.extend(picks.iter().map(|p| p.0));
                    }
                }
            }
        }
    }

    /// A CPU-vs-CPU match on the test assets, with its HUD and the sound data (None: no test assets).
    fn cpu_match() -> Option<(Bout, hud::Hud)> {
        let assets = Assets::new(test_assets()).map_err(|e| eprintln!("skipping: {e:#}")).ok()?;
        let roster = menu::Roster::load(&assets.root.join("gamedata"));
        let mut bout = Bout::new(Game::load(&assets, [131, 71]).ok()?, kumite_game::ai_data(&assets).ok()?, 2, true);
        bout.set_cpu(0, Some((1, 0)));
        bout.set_cpu(1, Some((1, 0)));
        let hud = hud::Hud::new(hud::HudData::load(&roster.screens, &roster.ball_hud));
        let sound = Arc::new(kumite_game::sound::SoundData::load(&assets).ok()?);
        bout.game.sound = Some(Box::new(kumite_game::sound::FightSound::new(sound, ["m131".into(), "m071".into()], [0, 1], Default::default())));
        Some((bout, hud))
    }

    /// A step of the match, its HUD and its sounds, as a replay plays it (and as its run-through and seeks do).
    fn step(bout: &mut Bout, hud: &mut hud::Hud, heard: &mut Heard) -> Vec<kumite_game::sound::Sound> {
        bout.step([Pad::default(); 2]);
        hud.step(bout);
        heard.step(bout)
    }

    /// A seek starts from a copy of the match: the HUD and the sounds' log go on from it as when played straight (the
    /// health bars as full as they were, the run's time on; the K.O.'s replay with the sounds of its frames).
    #[test]
    fn a_seek_copy_goes_on_as_the_match_played_straight() {
        let Some((mut bout, mut hud)) = cpu_match() else { return };
        let mut heard = Heard::default();
        let mut copy = None;
        let mut straight = Vec::new();
        let mut replayed_sounds = 0;
        for n in 0..60 * 60 * 5 {
            if n == 1200 {
                copy = Some((bout.clone(), hud.state.clone(), heard.clone()));
            }
            let s = step(&mut bout, &mut hud, &mut heard);
            replayed_sounds += if bout.replay_frame().is_some() { s.len() } else { 0 };
            if n >= 1200 {
                straight.push((s, format!("{:?}", hud.state)));
            }
            if bout.finished() {
                break;
            }
        }
        assert!(bout.finished(), "the match ends");
        assert!(replayed_sounds > 0, "a K.O.'s replay plays the sounds logged with its frames");
        let (mut bout, state, mut heard) = copy.expect("a copy");
        hud.state = state;
        for (k, (sounds, hud_then)) in straight.iter().enumerate() {
            let s = step(&mut bout, &mut hud, &mut heard);
            assert_eq!(&s, sounds, "the sounds {k} steps after the copy");
            assert_eq!(&format!("{:?}", hud.state), hud_then, "the HUD {k} steps after the copy");
        }
    }

    /// The HUD a seek starts from is the copy's, not a new round's: the bars full, the K.O. text and the run's time
    /// kept.
    /// A Spin mesh's turn as one matrix is the turn the CPU used to bake into its vertices: the rotation
    /// about its pivot, by the frame's angle (modulo its period), for a vertical and a diagonal axis — so
    /// the shader-side turn draws the same vertices, within float precision.
    #[test]
    fn a_spin_turns_about_its_pivot() {
        let close = |a: glam::Vec3, b: glam::Vec3| (a - b).length() < 1e-4;
        for (pivot, axis, rate, period) in [
            (glam::Vec3::new(1.0, 2.0, 3.0), glam::Vec3::Y, 0.1, None),
            (glam::Vec3::new(-2.0, 0.5, 1.0), glam::Vec3::new(1.0, 1.0, 0.0).normalize(), 0.03, Some(120)),
            (glam::Vec3::ZERO, glam::Vec3::X, 0.5, Some(7)),
        ] {
            for frame in [0, 1, 7, 60, 121] {
                let m = super::spin_matrix(pivot, axis, rate, frame, period);
                let f = period.map_or(frame, |p| frame % u64::from(p));
                let turn = glam::Quat::from_axis_angle(axis, (f64::from(rate) * f as f64).rem_euclid(std::f64::consts::TAU) as f32);
                for v in [pivot, pivot + glam::Vec3::new(1.0, 0.0, 0.0), pivot + glam::Vec3::new(0.3, -0.7, 1.1), glam::Vec3::new(-4.0, 2.0, 0.0)] {
                    let (a, b) = (m.transform_point3(v), pivot + turn * (v - pivot));
                    assert!(close(a, b), "frame {frame} v {v:?}: matrix {a:?} != quat {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_seek_copy_keeps_the_bars_shown() {
        let Some((mut bout, mut hud)) = cpu_match() else { return };
        for _ in 0..600 {
            bout.step([Pad::default(); 2]);
            hud.step(&bout);
        }
        let copy = hud.state.clone();
        let mut fresh = hud::Hud::new(hud.data.clone());
        fresh.state = copy;
        let mut reset = hud::Hud::new(hud.data.clone());
        reset.reset(&hud::HudInfo::default());
        bout.step([Pad::default(); 2]);
        for h in [&mut hud, &mut fresh, &mut reset] {
            h.step(&bout);
        }
        assert_eq!(format!("{:?}", fresh.state), format!("{:?}", hud.state));
        assert_ne!(format!("{:?}", reset.state), format!("{:?}", hud.state), "a reset HUD shows other bars");
    }

    /// Round 23: a floor-cell mesh batches (and its batch is never culled). Every stage mesh
    /// on device has `cell.w > 0.5`, so the old filter (which excluded floor-cell meshes)
    /// gave the batcher 0 meshes on every stage — this test fails if that exclusion comes
    /// back. Blend 1/2/3/5 never batch; blend 0/4 do, floor-cell or not.
    #[test]
    fn floor_cell_meshes_batch() {
        let v = |w: f32| vec![kumite_render::StaticVertex { pos: [0.0; 3], uv: [0.0; 2], color: [1.0; 4], cell: [0.0, 0.0, 0.0, w], normal: [0.0, 0.0, 1.0, 0.0] }];
        // a floor-cell mesh (cell.w = 1) batches, and is marked as one
        assert_eq!(super::App::batch_cells(0, &v(1.0)), Some(true), "blend 0 + floor-cell batches");
        assert_eq!(super::App::batch_cells(4, &v(1.0)), Some(true), "blend 4 + floor-cell batches");
        // a plain mesh batches too, and is not marked as floor-cell
        assert_eq!(super::App::batch_cells(0, &v(0.0)), Some(false), "blend 0 + plain batches");
        assert_eq!(super::App::batch_cells(4, &v(0.0)), Some(false), "blend 4 + plain batches");
        // the blended kinds never batch, floor-cell or not
        for blend in [1, 2, 3, 5] {
            assert_eq!(super::App::batch_cells(blend, &v(1.0)), None, "blend {blend} never batches");
            assert_eq!(super::App::batch_cells(blend, &v(0.0)), None, "blend {blend} never batches");
        }
        // no vertices: not a floor-cell mesh (no vertex has cell.w > 0.5)
        assert_eq!(super::App::batch_cells(0, &[]), Some(false), "no vertices: not floor-cell");
    }

    /// Round 27, Claude reply #10: the batch grid follows the floor reach — a tile is
    /// `reach * reach_tile` (~reach/2 by default), never finer than the 1024-tile grid.
    /// Without a reach, or with `noreach`, the size comes from the stage's extent and the
    /// tile target, as before. (The old one-tile rule for all-floor-cell stages is gone:
    /// it made one batch per material key, which the cell cull could never drop.)
    #[test]
    fn batch_cell_size_follows_the_floor_reach() {
        use glam::Vec3;
        use kumite_render::static_batch::BatchConfig;
        let b = |x: f32| [Vec3::new(x, 0.0, 0.0), Vec3::new(x, 0.0, 0.0)];
        let bounds = [b(-17.0), b(17.0)];
        let cfg = BatchConfig::default();
        // reach 80, default reach_tile 0.5: a 40 m tile
        assert_eq!(super::App::batch_cell_size(Some(80.0), &cfg, &bounds), 40.0, "reach * reach_tile");
        // no reach: the extent-sized grid (34 m across, 128 tiles -> the 2 m clamp)
        let sized = super::App::batch_cell_size(None, &cfg, &bounds);
        assert!((sized - kumite_render::static_batch::auto_cell_size(&bounds, cfg.tiles)).abs() < f32::EPSILON, "no reach: the extent-sized grid");
        // `noreach` turns the reach path off even when a reach is given
        let noreach = BatchConfig::parse("noreach").unwrap();
        assert_eq!(super::App::batch_cell_size(Some(80.0), &noreach, &bounds), sized, "noreach: the extent-sized grid");
        // a tiny reach never goes finer than the 1024-tile grid
        assert_eq!(
            super::App::batch_cell_size(Some(1.0), &cfg, &bounds),
            kumite_render::static_batch::auto_cell_size(&bounds, kumite_render::static_batch::MAX_REACH_TILES),
            "tiny reach: the finest grid"
        );
    }

    #[test]
    fn a_config_file_beside_the_log_wins_over_the_save_dir() {
        // Round 29: kumite_skip.txt is read beside the log first, then the save dir.
        let base = std::env::temp_dir().join(format!("openkumite-config-test-{}", std::process::id()));
        let (beside, save) = (base.join("beside"), base.join("save"));
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("kumite_skip.txt"), "statics").unwrap();
        let dirs = vec![beside.clone(), save.clone()];
        let (path, text) = read_config_in(&dirs, "kumite_skip.txt").unwrap();
        assert_eq!((path, text.as_str()), (save.join("kumite_skip.txt"), "statics"), "save dir is the fallback");
        std::fs::write(beside.join("kumite_skip.txt"), "write_probe").unwrap();
        let (path, text) = read_config_in(&dirs, "kumite_skip.txt").unwrap();
        assert_eq!((path, text.as_str()), (beside.join("kumite_skip.txt"), "write_probe"), "beside the log wins");
        assert!(read_config_in(&dirs, "kumite_missing.txt").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Round 31: the place_people partition is exact, and a miscount breaks it.
    #[test]
    fn place_people_stats_partition_exactly() {
        let ok = super::PlacePeopleStats { total: 10, no_walker_body: 2, hidden: 3, no_clip: 1, posed: 4, skipped: 1, queued: 2, direct: 1, ..Default::default() };
        assert!(ok.partitions());
        assert!(super::PlacePeopleStats::default().partitions());
        let mut bad = ok;
        bad.posed += 1;
        assert!(!bad.partitions(), "posed must be accounted in total and in outcomes");
        let mut bad2 = ok;
        bad2.queued += 1;
        assert!(!bad2.partitions());
    }
}

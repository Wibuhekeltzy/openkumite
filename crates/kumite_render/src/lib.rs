//! wgpu renderer for OpenKumite.
//!
//! Everything is in the converted assets' space: glTF metres, right-handed, y up.
//!
//! Draw kinds:
//! - [`SkinnedModel`]: characters, standard 4-joint linear blend skinning (the converter turned the engine's
//!   seam welding into skin weights). Skinning matrices are uploaded per frame with [`Renderer::update_bones`].
//! - [`StaticMesh`]: stage floor and props (unlit, texture × vertex colour, like the original hardware stage code).
//! - Sky meshes: the backdrop drum, drawn first, rotation-only, centred on the camera, without depth.
//! - Debug lines ([`LineVertex`]): drawn last, on top of everything.
//!
//! An [`Overlay`] (the debug UI) can draw into the frame after the scene, before it is presented.

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub use wgpu;

/// Debug line vertex: world position (metres), RGBA colour. Pairs of vertices form lines.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LineVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

/// Something drawn over the finished scene (e.g. a debug UI), into the same frame.
pub trait Overlay {
    /// 2D drawn behind the characters: after the sky and the stage, before the fighters (the original hardware game's
    /// HUD list B, linked behind the 3D characters). It goes into the 3D scene's target: `scale` is that target's size
    /// over the window's (the render scale).
    fn draw_under(&mut self, _device: &wgpu::Device, _queue: &wgpu::Queue, _encoder: &mut wgpu::CommandEncoder, _target: &wgpu::TextureView, _size: [u32; 2], _scale: f32) {}
    fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, size: [u32; 2]);
}

/// Per-frame numbers for the debug UI.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    /// The frame was not drawn (window hidden / surface lost).
    pub skipped: u32,
    pub draw_calls: u32,
    pub triangles: u32,
    pub lines: u32,
}

/// Effect particles for one frame: camera-facing (or floor) quads as triangles, textured from an atlas whose
/// alpha is the sprite's brightness. `alpha` quads are blended over, `additive` ones add light.
pub struct Particles<'a> {
    pub texture: &'a Texture,
    pub alpha: &'a [StaticVertex],
    pub additive: &'a [StaticVertex],
    /// Untextured triangles in their vertex colours, blended over / added (drawn first, in the order given:
    /// sort them back to front).
    pub flat_alpha: &'a [StaticVertex],
    pub flat_add: &'a [StaticVertex],
    /// Textured quads as the PS2's GS draws them (Tekken Tag's arenas' particles): blended by the texture's alpha
    /// times the colour's / adding the texture times the colour, nothing cut away (drawn last).
    pub soft_alpha: &'a [StaticVertex],
    pub soft_add: &'a [StaticVertex],
    /// More pictures' soft quads (Tekken Tag's characters' sheets): each texture's blended and added ones.
    pub sheets: &'a [(Arc<Texture>, Vec<StaticVertex>, Vec<StaticVertex>)],
}

/// A captured frame: tightly packed RGBA8.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Vertex of a skinned character mesh (see the crate docs).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SkinVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
    /// Bind-pose normal (zero: lit by the face's own normal).
    pub normal: [f32; 3],
    /// Tekken Tag's fighters' depth bias, lighting and its two values (`kumite_assets::SkinVertex::look`).
    pub look: [f32; 4],
}

/// Towards the fighters' light where the stage has none (metres' axes, y up; not normalised).
pub const DEFAULT_LIGHT: Vec3 = Vec3::new(0.35, 0.8, 0.5);

/// The fighters' shadows (0x8003AFCC): each fighter's shadow mesh moved along the light onto the floor, drawn in
/// one opaque colour after the stage, before the fighters; or (Tekken Tag's, 0x340E28) the floor under it darkened.
#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    /// Towards the light (metres' axes, y up): the shadow falls the other way.
    pub toward: Vec3,
    /// The floor's height (metres).
    pub floor: f32,
    /// sRGB.
    pub colour: Vec3,
    /// Tekken Tag's: the floor darkened by this much (0-1, of its displayed colour) once under each fighter's
    /// shadow, however its triangles overlap (the game draws the silhouette into a picture first); None: opaque.
    pub alpha: Option<f32>,
    /// The two fighters (metres) the shadow picture lies about (the PS2 draws one about each, 0x3424A8); None:
    /// about what the camera looks at.
    pub around: Option<[Vec3; 2]>,
}

/// A stage's light for the fighters (the original's per-stage table 0x80096C78, NCCS): the ambient, the key light's
/// colour and the direction towards it (metres' axes), the material colour (128 = 1); a fill straight from above in
/// `fill` (Tekken 3's: half the key colour).
#[derive(Clone, Copy, Debug)]
pub struct StageLight {
    pub ambient: Vec3,
    pub key: Vec3,
    pub toward: Vec3,
    pub material: Vec3,
    pub fill: Vec3,
    /// Tekken 2's Hong Kong: the fill's colour goes from the first to the second and back, its phase on a 4096 turn
    /// stepped by the third a frame (0x80070F74).
    pub pulse: Option<([u8; 3], [u8; 3], u32)>,
    /// Tekken Tag's: its two other lights (colour, towards each), and no fill from above.
    pub more: Option<[(Vec3, Vec3); 2]>,
}

/// Vertex of a static (stage) mesh: world position, atlas UV, RGBA modulation colour.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct StaticVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    /// Tekken Tag's floor cell: its centre (x, z, metres, moved with the floor), its level of detail (0: every
    /// level) and the floor's count of levels; zeros elsewhere
    pub cell: [f32; 4],
    /// Tekken Tag's arena: the normal and (w) how the microcode makes the texture coordinates from it (shader.wgsl
    /// `env_uv`; 0: as stored)
    pub normal: [f32; 4],
}

/// Camera in metre space (y up), like the web viewer.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub fov_y: f32,
    /// The picture stretched up and down by so much (Tekken Tag: the PS2 projects as square pixels onto its 640 x 448
    /// screen, which a 4:3 television shows 480 / 448 as high).
    pub y_stretch: f32,
    /// The picture's middle moved right, in halves of the original's 4:3 width (Tekken 3's PS1 projects about x
    /// 192, OFX, of the 368 it shows).
    pub x_shift: f32,
    /// The picture turned anticlockwise about the line of sight (radians).
    pub roll: f32,
    /// The backdrop drum's placement (world, metres) and its view-space Y scale.
    pub sky: Mat4,
    pub sky_y_scale: f32,
    /// Draw the drum before the stage meshes (the stage stages.json names) instead of after them.
    pub sky_first: bool,
    /// The drum's panels seen from behind are not drawn (the original hardware's NCLIP: one of the original's drums,
    /// which the camera can stand outside of); off for a drum around the camera (an extra stage's, Ball's strip).
    pub sky_cull: bool,
    /// The drum is a model drawn with depth (an arcade stage's, Tekken Tag's arenas): one depth buffer for it, the
    /// floor and the fighters, so the floor hides what of the model lies under it (the arcade's helipad tower below
    /// the deck) and the model the fighters behind it. The arcade game sorts its faces instead, and so do the
    /// original's drums here; sorted by triangle, a model's large faces come out in the wrong order.
    pub sky_depth: bool,
    /// The drum is an arcade stage's scene, which the arcade draws after its floor (OT 1010, the floor's tiles 1018 to
    /// 1021, 0x801D8FD0 / 0x801A96DC): its faces on the floor's level (the ground, 5 cm under it) over the floor, and
    /// its colours scaling its texels' bytes, 128 = 1, as the GPU does.
    pub sky_scene: bool,
    /// The drum's rows kept straight across the screen, as a panorama drawn in screen space (Tekken 2's, 0x80084560):
    /// a vertex's height over its depth, not over its distance (a drum of unit radius around the eye).
    pub sky_rows: bool,
    /// The stage's fill behind everything (sRGB 0..255), else the renderer's clear colour.
    pub background: Option<[u8; 3]>,
    /// The stage meshes' placement (the floor follows the fighters by whole map periods).
    pub floor: Mat4,
    /// The hit light on the fighters: colour × strength and its position (metres).
    pub hit_light: Option<([f32; 3], Vec3)>,
    /// Tekken Tag's floor cells: their levels of detail and their window.
    pub floor_levels: Option<FloorLevels>,
    /// Tekken Tag's arena fog: FOGCOL (sRGB 0..1) and the coefficient's line (255 + slope x depth in mm).
    pub fog: Option<([f32; 3], [f32; 2])>,
    /// Eddy's grass: the floor cells' vertices moved by a lattice ([`Grass`]).
    pub grass: Option<Grass>,
    /// Tekken Tag's: the 3D pass drawn on the frame's sRGB bytes (textures, colours, blending and fog as the PS2's GS
    /// has them), where the frame has a plain view; else in its linear colour.
    pub gamma: bool,
    /// The stage meshes cut to x0..x1, z0..z1 (metres): the original's finite floor patch, where it shows.
    pub floor_clip: Option<[f32; 4]>,
    /// Tekken 3's floor colours per vertex ([`FloorShades`]).
    pub floor_shades: Option<FloorShades>,
    /// An arena with walls (the extra levels): both fighters (metres) and a margin; stage surfaces above
    /// the floor in a tube from the camera to either fighter, nearer the camera than that fighter by more than the
    /// margin, are cut away, so walls and props between the camera and the fight do not hide it.
    pub cutaway: Option<([Vec3; 2], f32)>,
    /// With the cutaway: cut everything above the floor nearer the camera than the nearer fighter (less the margin),
    /// not just the tubes (the camera was raised over the walls).
    pub cutaway_all: bool,
    /// Stage surfaces above the floor beyond this z (metres; the camera's side of a route) are not drawn.
    pub near_cut: Option<f32>,
    /// Tekken Tag's arena scenery (not its floor, nor a mesh whose vertices' `cell.w` is negative): a triangle with a
    /// corner nearer than this depth (metres; 0: none) is not drawn, as the microcode's z guard (VU1 block row
    /// 10.w, gp-0x67B0) drops it.
    pub scenery_cut: f32,
    /// The stage's light for the fighters (None: a plain key light).
    pub light: Option<StageLight>,
    /// The fighters' shadows on the floor (None: none).
    pub shadow: Option<Shadow>,
}

/// Tekken Tag's floor cells (metres): a cell shows the level of detail its square's mean depth picks (0x340408: the
/// square `half` each way from its centre; past `limits[k]` level k + 2 when the floor has it); with a `window` of
/// cells of size `cell` (0: none), each cell is moved by whole windows into the window on `centre` (0x341218), and
/// not drawn further than `reach` from it.
#[derive(Clone, Copy, Debug)]
pub struct FloorLevels {
    pub limits: [f32; 4],
    pub half: [f32; 2],
    pub cell: [f32; 2],
    pub window: [f32; 2],
    pub reach: f32,
    pub centre: [f32; 2],
}

/// Tekken 3's floor colours (128 = as drawn) at the vertices of its 11 x 11 grid round `centre` (x, z, metres): rows
/// of 11 from the least x, the rows from the greatest z, `tile` (m) apart; the floor beyond takes the nearest edge's.
#[derive(Clone, Copy, Debug)]
pub struct FloorShades {
    pub centre: [f32; 2],
    pub tile: f32,
    pub shades: [u8; 121],
}

impl Camera {
    /// A camera with the backdrop at the origin.
    pub fn new(eye: Vec3, target: Vec3, fov_y: f32) -> Self {
        Self {
            eye,
            target,
            fov_y,
            y_stretch: 1.0,
            x_shift: 0.0,
            roll: 0.0,
            sky: Mat4::IDENTITY,
            sky_y_scale: 1.0,
            sky_first: false,
            sky_cull: true,
            sky_depth: false,
            sky_scene: false,
            sky_rows: false,
            background: None,
            floor: Mat4::IDENTITY,
            hit_light: None,
            floor_clip: None,
            floor_levels: None,
            fog: None,
            gamma: false,
            grass: None,
            floor_shades: None,
            cutaway: None,
            cutaway_all: false,
            near_cut: None,
            scenery_cut: 0.0,
            light: None,
            shadow: None,
        }
    }

    /// The projection for a picture of `aspect` (width / height).
    pub fn projection(&self, aspect: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(self.x_shift * 4.0 / 3.0 / aspect, 0.0, 0.0))
            * Mat4::from_scale(Vec3::new(1.0, self.y_stretch, 1.0))
            * glam::camera::rh::proj::directx::perspective(self.fov_y, aspect, 0.05, 400.0)
    }

    /// The view matrix: a right-handed look-at, y up, then the roll.
    pub fn view(&self) -> Mat4 {
        Mat4::from_rotation_z(self.roll) * glam::camera::rh::view::look_at_mat4(self.eye, self.target, Vec3::Y)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],     // proj · view
    sky_view_proj: [[f32; 4]; 4], // proj · drum Y scale · view · drum placement
    floor: [[f32; 4]; 4],         // stage mesh placement
    light_dir: [f32; 4],
    hit_colour: [f32; 4],
    hit_pos: [f32; 4],
    floor_clip: [f32; 4],
    eye: [f32; 4],
    forward: [f32; 4],
    cutaway: [f32; 4],   // x, y, z (metres) of fighter 1, margin (0 = off)
    cutaway2: [f32; 4],  // x, y, z of fighter 2, 1 = cut all nearer than the nearer fighter
    near_cut: [f32; 4],  // z beyond which stage surfaces above the floor go, 1 = on; Camera::scenery_cut
    key_color: [f32; 4], // the stage light's key colour, w = 1 when there is one
    ambient: [f32; 4],
    material: [f32; 4],
    fill: [f32; 4],
    shadow: [f32; 4], // the light's x / y and z / y, the floor's height, 1 = on
    shadow_colour: [f32; 4],
    // Tekken Tag's shadow picture: its centre's x, z (metres), 1 / its half size, the darkening (0: none)
    shadow_map: [f32; 4],
    // Tekken Tag's floor cells: the depth limits; the half size of a cell's square (x, z), 1 = on, the reach; the
    // window (cells x, z) and the cell's size; the window's centre (x, z), the picture's aspect
    floor_levels: [f32; 4],
    floor_cell: [f32; 4],
    floor_window: [f32; 4],
    floor_centre: [f32; 4],
    // Tekken Tag's two other lights: towards each, its colour
    lights: [[f32; 4]; 4],
    // Tekken Tag's arena: the eye in the drum's placement (metres), the camera's x and y axes (world)
    sky_eye: [f32; 4],
    view_x: [f32; 4],
    view_y: [f32; 4],
    // Tekken Tag's arena fog: its colour (linear), the coefficient's line (w = 1 when on)
    fog_colour: [f32; 4],
    fog_line: [f32; 4],
    // x 1: the 3D pass on the frame's sRGB bytes (Camera::gamma); y 1: an arcade scene (Camera::sky_scene)
    gamma: [f32; 4],
    // Eddy's grass: the first corner (x, z), a cell (x, z); corners a row, rows, the lattice's height (m), 1 when on;
    // each corner's move (m)
    grass_grid: [f32; 4],
    grass_info: [f32; 4],
    grass: [[f32; 4]; GRASS],
    // OpenKumite's enhancements: x 1 soft shadows
    enhance: [f32; 4],
    // Tekken 3's floor colours: the grid's centre (x, z), its tile, the PS1's line in pixels (0: off); the colours
    // (Camera::floor_shades)
    floor_grid: [f32; 4],
    floor_shades: [[f32; 4]; 31],
}

/// Eddy's grass lattice's corners at most (17 x 17).
pub const GRASS: usize = 289;

/// Eddy's grass (0x3D43A8, 0x3E13C8): the floor cells drawn through a lattice of x, z cells and y 0..`size` (m), a
/// top corner at each corner of the cells from `first` (x, z) by `cell`, `row` a row in `rows`, its move `moves` (m); a vertex
/// moves by its cell's top corners' moves (bilinearly) x its height / `size`.
#[derive(Clone, Copy, Debug)]
pub struct Grass {
    pub first: [f32; 2],
    pub cell: [f32; 2],
    pub row: u32,
    pub rows: u32,
    pub size: f32,
    pub moves: [[f32; 4]; GRASS],
}

/// The 3D pass's pipelines for one colour target format.
struct Pipes {
    skinned_pipeline: wgpu::RenderPipeline,
    /// A character's blended primitives (Tekken Tag's) by kind: multiplying, additive (GS ALPHA 0x89, 0x48), ordinary;
    /// each first its texels of As >= 0x80 with their depth, then the others without.
    skinned_blend_pipelines: [wgpu::RenderPipeline; 6],
    /// The fighters' shadows.
    shadow_pipeline: wgpu::RenderPipeline,
    floor_shadow_pipeline: wgpu::RenderPipeline,
    /// Force's blob shadows: the floor darkened (the original hardware's subtraction).
    blob_pipeline: wgpu::RenderPipeline,
    static_pipeline: wgpu::RenderPipeline,
    static_z_pipeline: wgpu::RenderPipeline,
    static_fringe_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    /// The drum with depth (`Camera::sky_depth`).
    sky_depth_pipeline: wgpu::RenderPipeline,
    /// The stage's added and multiplying strips: on the floor (vs_static) and on the model (vs_sky), each kind.
    stage_blends: Vec<wgpu::RenderPipeline>,
    backdrop_pipeline: wgpu::RenderPipeline,
    negative_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    particle_alpha: wgpu::RenderPipeline,
    particle_add: wgpu::RenderPipeline,
    soft_alpha: wgpu::RenderPipeline,
    soft_add: wgpu::RenderPipeline,
    /// Anti-aliased: the resolved picture drawn back into the samples (after the HUD under the fighters).
    reload: wgpu::RenderPipeline,
}

/// RGBA texture with its bind group.
pub struct Texture {
    bind_group: wgpu::BindGroup,
    /// The same texture through the smooth (linear) sampler, for [`RenderSettings::smooth_textures`].
    bind_group_smooth: wgpu::BindGroup,
    /// Through its mipmaps, trilinear and anisotropic, for [`RenderSettings::mipmaps`].
    bind_group_filtered: wgpu::BindGroup,
    texture: wgpu::Texture,
    /// With mipmaps: its texels (the face animation's copies make the levels again).
    texels: Option<std::sync::Mutex<Vec<u8>>>,
}

impl Texture {
    /// Its bind group for the texture filter (0 sharp, 1 smooth, 2 filtered).
    fn group(&self, filter: usize) -> &wgpu::BindGroup {
        match filter {
            0 => &self.bind_group,
            1 => &self.bind_group_smooth,
            _ => &self.bind_group_filtered,
        }
    }
}

/// How frames are drawn (the OPTION menu's GRAPHICS, or the command line).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    /// The 3D scene's resolution over the window's (0.25 .. 2: below 1 coarser, above 1 supersampled).
    pub scale: f32,
    /// Wait for the display's refresh.
    pub vsync: bool,
    /// Textures filtered (linear) instead of the original hardware's sharp texels.
    pub smooth_textures: bool,
    /// Anti-aliasing: the 3D scene's samples a pixel (1: none; 2 or 4, as the GPU has them).
    pub msaa: u32,
    /// Textures made from now on have mipmaps (3 levels), drawn trilinear and 16x anisotropic.
    pub mipmaps: bool,
    /// Tekken Tag's shadows soft: their picture finer, its edge averaged over 3 cm.
    pub soft_shadows: bool,
    /// The added lights (sparks, flames, the stages' lamps) glow: blurred and added again.
    pub glow: bool,
    /// The fighters and the camera drawn between the game's 60 Hz steps ([`Renderer::set_motion`]).
    pub smooth_motion: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { scale: 1.0, vsync: true, smooth_textures: false, msaa: 1, mipmaps: false, soft_shadows: false, glow: false, smooth_motion: false }
    }
}

/// The 3D scene's own target when the render scale is not 1 or it is anti-aliased: colour (with a non-sRGB view for
/// the HUD drawn under the fighters), depth, and the bind group the final pass samples it through.
/// The glow's targets at half the scene's size: its picture and the blur's (and their bind groups), the depth.
struct Glow {
    size: [u32; 2],
    views: [wgpu::TextureView; 2],
    groups: [wgpu::BindGroup; 2],
    depth: wgpu::TextureView,
}

struct SceneTarget {
    size: [u32; 2],
    colour: wgpu::Texture,
    depth: wgpu::TextureView,
    group: wgpu::BindGroup,
    /// Anti-aliased: the samples' colour and depth (their count, the pass's format), resolved into `colour`; and
    /// `colour` as the reload reads it, through either view.
    msaa: Option<(u32, wgpu::TextureFormat, wgpu::TextureView, wgpu::TextureView)>,
    reload: [wgpu::BindGroup; 2],
}

pub struct SkinnedModel {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    /// The indices from here to `count` are drawn blended, after every model's others: multiplying ones to
    /// `layers[0]`, additive ones to `layers[1]`, then ordinary ones.
    blend_from: u32,
    layers: [u32; 2],
    bones: wgpu::Buffer,
    bones_group: wgpu::BindGroup,
    texture: Arc<Texture>,
    /// The shadow mesh (vertices, indices, count), on the same bones.
    shadow: Option<(wgpu::Buffer, wgpu::Buffer, u32)>,
    /// Smooth motion: the step of its last skinning matrices, the step's before and its own.
    motion: std::sync::Mutex<(u64, Vec<Mat4>, Vec<Mat4>)>,
    /// Drawn with the stage, before the overlay's under part (Tekken Tag's arenas' people farther than the HUD's
    /// depth, 1 m behind the farther fighter, 0x3C0098: the HUD covers them).
    early: std::sync::atomic::AtomicBool,
}

impl SkinnedModel {
    /// Draw the model before the overlay's under part, or with the characters (`early`).
    pub fn set_early(&self, on: bool) {
        self.early.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// The model's texture (its own: the face animation writes into it).
    pub fn texture(&self) -> &Texture {
        &self.texture
    }
}

pub struct StaticMesh {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    texture: Arc<Texture>,
    /// Drawn without depth, sorted far to near each frame as the original hardware's ordering table does (the backdrop
    /// drum): its positions and triangles.
    sorted: Option<(Vec<Vec3>, Vec<[u32; 3]>)>,
    /// 0 drawn over what is behind it; 1 added to it, 2 multiplying it, 3 blended over it (Tekken Tag's lights and
    /// gloss, its painted shadows, its fades: drawn after the stage, depth-tested, never written); 4 its texels of full
    /// alpha drawn with the stage, the others blended with the strips (Tekken Tag's grass).
    blend: u8,
    /// A sky mesh drawn after the stage's strips, as the PS2 draws an arena's objects after the arena (0x3D10D0
    /// after 0x3DE6C0): its painted shadows do not darken them.
    late: bool,
    /// A sky mesh drawn before the floor and the stage, without depth: an arcade stage's helicopter, whose own
    /// ordering table the game links behind the floor's (0x801E2B28: entry 1022).
    first: bool,
    /// Level (its height under a hundredth of its width): an added one is light cast on a floor, not a lamp, and
    /// does not glow.
    flat: bool,
    /// Its points' lowest and highest corners: the floor shadow skips a mesh wholly off the shadow picture.
    bounds: [Vec3; 2],
    /// A floor-cell mesh (a vertex's `cell.w`, the floor's count of levels, over a half): the shader moves its
    /// vertices by whole windows into the window, so its bounds do not say where it is drawn — never culled.
    cells: bool,
    /// Its floor-cell vertices summarised (round 25, [`cell_cull::CellSpan`]): `None` if no
    /// vertex is a floor cell. The CPU cell cull (measure-first only, for now) reads this;
    /// `cells` is `cell_span.is_some()`.
    cell_span: Option<cell_cull::CellSpan>,
    /// A sky mesh moved each frame by one rigid transform (a stage's turning part, the Bowl's ball and pins,
    /// an ending's held props): the transform, and the uniform buffer + bind group carrying it to `vs_sky`.
    /// None: the mesh never moves, and the shader turns its vertices by the identity.
    spin: Option<Spin>,
    /// How many times [`Renderer::move_mesh`] rewrote this mesh's positions (round 24): the
    /// sort-skip meter's generation — a Track mesh's positions change, so a sort that
    /// reuses the previous order must know. A Spin mesh's positions never change (only its
    /// matrix does), so its generation stays 0.
    generation: u64,
    /// The sort-skip meter (round 24): how often `sort_mesh` is called with inputs identical
    /// to the previous call's. A `RefCell` because `sort_mesh` takes the mesh by shared
    /// reference; the render thread is the only reader, so no lock is needed.
    sort_meter: std::cell::RefCell<crate::sort_cache::SortSkipMeter>,
    /// Per-triangle vertex sums, cached by generation (round 26): the centroid depth key
    /// needs `p_a + p_b + p_c` per triangle, computed once per generation instead of once
    /// per frame. `None` until the first cull-off sort.
    centroids: std::cell::RefCell<Option<(u64, Vec<Vec3>)>>,
    /// What `ibuf` holds (round 26): the last index list written, so the write is skipped
    /// when the order is unchanged.
    last_indices: std::cell::RefCell<Vec<u32>>,
    /// How many `sort_mesh` calls left the index order unchanged (write skipped) / rewrote
    /// it (round 26): logged once a second with the sort-skip line.
    order_same: std::cell::Cell<u64>,
    order_changed: std::cell::Cell<u64>,
    /// Drawn by a [`batched_statics::BatchedStatics`] batch instead of the per-mesh loop (round 13):
    /// set at stage load for batchable meshes, when batching is enabled. The mesh's own buffers
    /// stay — the floor-shadow and glow passes still draw it individually.
    batched: bool,
}

/// A sky mesh's rigid transform for this frame: the matrix, and the uniform buffer + bind group carrying it
/// to `vs_sky` (made on the first [`Renderer::spin_mesh`] call, so a mesh that never moves has none).
struct Spin {
    matrix: Mat4,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// The points' lowest and highest corners.
fn bounds(vertices: &[StaticVertex]) -> [Vec3; 2] {
    vertices.iter().fold([Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)], |[lo, hi], v| [lo.min(Vec3::from(v.pos)), hi.max(Vec3::from(v.pos))])
}

/// Whether a mesh within `bounds` lies wholly off the shadow picture: the shader's `shadow_picture_at` of its corners
/// (through the floor's transform) all past one edge, a little past for the soft shadows' taps.
/// `off_shadow_picture` with the per-frame part (the light's basis and origin) worked out once and
/// no heap allocation per mesh. Same result for every input, NaN included (a NaN corner never
/// culls). (Round 20, from Claude's code reply #5: the old function builds a Vec per call and
/// recomputes a normalize, a cross and an across vector every time — up to 5616 calls a frame
/// on stage 0, in the floor-shadow loop.)
#[derive(Clone, Copy)]
struct ShadowPictureCull {
    floor: Mat4,
    a: Vec3,
    b: Vec3,
    o: Vec3,
    scale: f32,
}

impl ShadowPictureCull {
    fn new(floor: Mat4, shadow: [f32; 4], shadow_map: [f32; 4]) -> Self {
        let l = Vec3::new(shadow[0], 1.0, shadow[1]).normalize();
        let across = Vec3::new(l.z, 0.0, -l.x);
        let a = if across.length_squared() > 1e-12 { across.normalize() } else { Vec3::X };
        Self { floor, a, b: l.cross(a), o: Vec3::new(shadow_map[0], shadow[2], shadow_map[1]), scale: shadow_map[2] }
    }

    fn off(&self, [lo, hi]: [Vec3; 2]) -> bool {
        // still true while every corner so far is past that edge: [a high, a low, b high, b low]
        let mut past = [true; 4];
        for i in 0..8u32 {
            let corner = Vec3::new(if i & 1 != 0 { hi.x } else { lo.x }, if i & 2 != 0 { hi.y } else { lo.y }, if i & 4 != 0 { hi.z } else { lo.z });
            let d = self.floor.transform_point3(corner) - self.o;
            let (pa, pb) = (d.dot(self.a) * self.scale, d.dot(self.b) * self.scale);
            past[0] &= pa > 1.05;
            past[1] &= pa < -1.05;
            past[2] &= pb > 1.05;
            past[3] &= pb < -1.05;
            if !past.iter().any(|&p| p) {
                return false; // a corner on the picture's side of every edge: visible
            }
        }
        true
    }
}

#[cfg(test)]
fn off_shadow_picture([lo, hi]: [Vec3; 2], floor: Mat4, shadow: [f32; 4], shadow_map: [f32; 4]) -> bool {
    let l = Vec3::new(shadow[0], 1.0, shadow[1]).normalize();
    let across = Vec3::new(l.z, 0.0, -l.x);
    let a = if across.length_squared() > 1e-12 { across.normalize() } else { Vec3::X };
    let (b, o) = (l.cross(a), Vec3::new(shadow_map[0], shadow[2], shadow_map[1]));
    let at: Vec<[f32; 2]> =
        (0..8).map(|i| floor.transform_point3(Vec3::select(glam::BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0), hi, lo)) - o).map(|d| [d.dot(a) * shadow_map[2], d.dot(b) * shadow_map[2]]).collect();
    (0..2).any(|j| at.iter().all(|p| p[j] > 1.05) || at.iter().all(|p| p[j] < -1.05))
}

/// A mesh is culled only when it is outside the picture by more than this fraction of w, so
/// rounding in the vertex shader can never drop a mesh that touches an edge.
pub const CULL_GUARD: f32 = 1.001;

/// Whether a mesh within `bounds` lies wholly off the screen: its corners (through `place`) all
/// behind the camera, or all past one edge of the picture. The picture's clip space is the DirectX one (x and y in
/// -w..w, z in 0..w), as `Camera::projection` makes it; a corner behind the camera flips its clip, so a mesh
/// straddling the camera's plane is kept. (Round 11: the eight corners live on the stack — no heap
/// allocation per call, about 10-15k a frame at stage 0 — and a 0.1% guard in the safe direction
/// keeps a mesh a float error from the edge. The z tests stay: no static is pushed to z == w, and
/// the drum is never culled, so they are legitimate culls.)
pub fn off_screen(bounds: [Vec3; 2], place: Mat4, view_proj: Mat4) -> bool {
    off_screen_guarded(bounds, place, view_proj, CULL_GUARD)
}

/// As `off_screen`, with `guard` >= 1.0 widening the picture (1.0 + pad in NDC units).
pub fn off_screen_guarded([lo, hi]: [Vec3; 2], place: Mat4, view_proj: Mat4, guard: f32) -> bool {
    if !(lo.is_finite() && hi.is_finite() && place.is_finite() && view_proj.is_finite()) {
        return false;
    }
    let guard = if guard.is_finite() && guard >= 1.0 { guard } else { CULL_GUARD };
    let m = view_proj * place;
    // bit 0/1: left/right of the picture, bit 2/3: below/above, bit 4: before the near plane, bit 5:
    // past the far one (z lives in 0..w). A corner proves "outside" only when w > 0; a corner at
    // w <= 0 clears every bit (the mesh straddles or is behind the camera). The guard widens the
    // x/y sides and the near plane by the same 0.1% of w, so a mesh a float error from a plane is
    // kept — but the far test stays strict: a perspective projection compresses the whole region
    // past the far plane into at most near/(far-near) past w (0.1% for a 0.1/100 camera, 0.0125%
    // for the game's 0.05/400), so any relative guard there would swallow the far cull entirely
    // (round 12: a 0.1% far guard failed `far_geometry_is_culled` — a box at z = 500 sits at
    // ndc_z = 1.001, inside the guard). The strict far test is safe: no static sits at z == w,
    // and the drum is never culled (round 10).
    let mut all_out = 0b11_1111u8;
    let mut all_behind = true;
    for i in 0..8u32 {
        let corner = Vec3::new(if i & 1 != 0 { hi.x } else { lo.x }, if i & 2 != 0 { hi.y } else { lo.y }, if i & 4 != 0 { hi.z } else { lo.z });
        let c = m * corner.extend(1.0);
        if c.w <= 0.0 {
            all_out = 0;
        } else {
            // NaN falls through to here: no bit set, so the mesh is kept
            all_behind = false;
            let w = c.w * guard;
            let mut code = 0u8;
            if c.x < -w {
                code |= 1;
            }
            if c.x > w {
                code |= 2;
            }
            if c.y < -w {
                code |= 4;
            }
            if c.y > w {
                code |= 8;
            }
            if c.z < -c.w * (guard - 1.0) {
                code |= 16;
            }
            // (strict: see the comment above — a relative guard here would eat the far cull)
            if c.z > c.w {
                code |= 32;
            }
            all_out &= code;
        }
        if all_out == 0 && !all_behind {
            return false; // visible meshes leave after a few corners
        }
    }
    all_behind || all_out != 0
}

/// Whether each static is drawn this frame: its floor-cell exemption, or its bounds on screen.
/// The predicate the main, strips, floor-shadow and glow passes all share (each tests the same
/// bounds through the same `floor` and `view_proj`), computed once per frame into `out` — one
/// `off_screen` per static per frame instead of one per pass (round 13: 3-4 evaluations per
/// static per frame before — the main loop, the floor shadow, and the glow depth/colour passes
/// when glow is on). `out` is reused across frames (grown as needed); entries are in the
/// statics list's order, so a pass reads `out[i]` for `statics[i]` — never for a sky mesh.
fn statics_visible<'a>(meshes: impl Iterator<Item = (&'a [Vec3; 2], bool)>, floor: Mat4, view_proj: Mat4, out: &mut Vec<bool>) {
    out.clear();
    out.extend(meshes.map(|(bounds, cells)| cells || !off_screen(*bounds, floor, view_proj)));
}

/// The strips pass's list (round 25, DeepSeek reply #2 §3): the stage's added, multiplying
/// and blended strips, in draw order — (the pipeline's base, whether the mesh is one of the
/// sky's, its index in its list). The exact chain the frame built per frame before, kept
/// verbatim: the statics' non-4 blends then 4s, then the sky's, then the late meshes,
/// opaque with the stage's depth, then their own strips. The first filter is deliberately
/// `blend != 4 && matches!(blend, 1..=4)` (blend 0 is excluded by both halves, so the
/// chain is blends 1-3 then 4 — do not simplify it). Built once at stage load and cached
/// on the scene; the frame passes a subset when the sky is hidden. Returns how many of
/// the entries are statics (the first chains, before the sky's): the frame passes that
/// prefix when the sky is hidden, and the whole list otherwise.
pub fn build_strips(statics: &[StaticMesh], sky: &[StaticMesh], strips: &mut Vec<(usize, bool, usize)>) -> usize {
    strips.clear();
    strips.extend(
        statics
            .iter()
            .enumerate()
            .filter(|(_, m)| m.blend != 4 && matches!(m.blend, 1..=4) && !m.late)
            .map(|(i, _)| (0, false, i))
            .chain(statics.iter().enumerate().filter(|(_, m)| m.blend == 4 && !m.late).map(|(i, _)| (0, false, i)))
            .chain(sky.iter().enumerate().filter(|(_, m)| matches!(m.blend, 1..=4) && !m.late).map(|(i, _)| (3, true, i)))
            .chain(sky.iter().enumerate().filter(|(_, m)| m.late && matches!(m.blend, 0 | 4)).map(|(i, _)| (usize::MAX, true, i)))
            .chain(sky.iter().enumerate().filter(|(_, m)| m.late && matches!(m.blend, 1..=3)).map(|(i, _)| (3, true, i))),
    );
    // the statics part is a prefix (chains 1-2, all `false`): the first sky entry's index
    strips.iter().position(|(_, is_sky, _)| *is_sky).unwrap_or(strips.len())
}

/// Whether a static mesh's strip is off-screen under the CPU cell cull (round 26,
/// DeepSeek reply #2, MEASURE-FIRST): the same predicate the would-cull count uses, run
/// per strip inside the strips pass. The cull itself is gated behind `STRIP_CELL_CULL`
/// below — `false` until the device log shows a material count, so this is a probe only.
fn strip_cell_culled(m: &StaticMesh, win: &cell_cull::CellWindow, floor: Mat4, view_proj: Mat4) -> bool {
    cell_cull::cell_mesh_off(m.bounds, m.cell_span, win, floor, view_proj)
}

/// Measure-first. Flip to `true` only after the probe log shows a material count.
const STRIP_CELL_CULL: bool = false;

/// Whether the points lie level ([`StaticMesh::flat`]).
fn level(vertices: &[StaticVertex]) -> bool {
    let [lo, hi] = bounds(vertices);
    hi.y - lo.y <= 0.01 * (hi.x - lo.x).max(hi.z - lo.z)
}

impl StaticMesh {
    /// The mesh as one added to (1) or multiplying (2) what is behind it.
    pub fn blended(self, blend: u8) -> Self {
        Self { blend, ..self }
    }

    /// The mesh drawn after the stage's strips (`late`).
    pub fn late(self) -> Self {
        Self { late: true, ..self }
    }

    /// The mesh drawn before the stage, or not (`first`).
    pub fn first(self, first: bool) -> Self {
        Self { first, ..self }
    }

    /// Another texture on the mesh (a stage's flame: its next picture).
    pub fn set_texture(&mut self, texture: Arc<Texture>) {
        self.texture = texture;
    }

    /// Its points' lowest and highest corners — the same bounds [`Renderer::static_mesh`] computed
    /// from its vertices (what the batching inputs and the cull read).
    pub fn bounds(&self) -> [Vec3; 2] {
        self.bounds
    }

    /// Drawn by a batch instead of the per-mesh loop (set at stage load, when batching is on).
    pub fn set_batched(&mut self, batched: bool) {
        self.batched = batched;
    }
}

/// Tekken Tag's fighters with swaying nodes skin on up to 160 (Law's sleeves: nodes 134-147; Lei's coat: 159), and
/// the last one is the model's light 2; 10 KB of uniforms, within WebGL2's 16 KB. The shader's `bones` array is as long.
pub const MAX_BONES: usize = 161;

/// The scratch pool's buffers are rewritten in place via `queue.write_buffer` when a slot is
/// reused (round 19): without COPY_DST wgpu validation fails — "Usage flags
/// BufferUsages(VERTEX) of Buffer with '' label do not contain required usage flags
/// BufferUsages(COPY_DST)" — and the default uncaptured-error handler panics on it, which is
/// the device's Bowl / Force / Tag Brawl / arcade-loading error (back to the main menu, or a
/// force close when the panic lands outside the guarded step/draw).
const SCRATCH_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX.union(wgpu::BufferUsages::COPY_DST);

/// The final pass: the scene's target stretched over the window (a full-screen triangle).
const BLIT_WGSL: &str = "
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}
@fragment fn fs(i: Out) -> @location(0) vec4<f32> { return textureSample(tex, samp, i.uv); }
// the glow (OpenKumite's): the added light past a quarter (not a floor's faint gloss) blurred along x, then y (9 taps
// 1.5 texels apart, gaussian), then added to the scene
fn blur(uv: vec2<f32>, dir: vec2<f32>, cut: f32) -> vec4<f32> {
    let px = 1.5 * dir / vec2<f32>(textureDimensions(tex));
    let w = array(0.227, 0.194, 0.121, 0.054, 0.016);
    var c = max(textureSample(tex, samp, uv) - cut, vec4(0.0)) * w[0];
    for (var k = 1; k < 5; k++) {
        c += (max(textureSample(tex, samp, uv + px * f32(k)) - cut, vec4(0.0)) + max(textureSample(tex, samp, uv - px * f32(k)) - cut, vec4(0.0))) * w[k];
    }
    return c;
}
@fragment fn fs_blur_x(i: Out) -> @location(0) vec4<f32> { return blur(i.uv, vec2(1.0, 0.0), 0.25); }
@fragment fn fs_blur_y(i: Out) -> @location(0) vec4<f32> { return blur(i.uv, vec2(0.0, 1.0), 0.0); }
@fragment fn fs_glow(i: Out) -> @location(0) vec4<f32> { return vec4(textureSample(tex, samp, i.uv).rgb * 0.8, 0.0); }
";
/// The glow's picture (its half-resolution targets).
const GLOW: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Tekken Tag's shadow picture: its texels a side, and its half size across the light (metres: 0x342128's scale
/// 1 / gp-0x67A4, 5800 mm a side).
const SHADOW_MAP: u32 = 1024;
/// ... with soft shadows ([`RenderSettings::soft_shadows`]).
const SHADOW_MAP_SOFT: u32 = 2048;
const SHADOW_HALF: f32 = 2.9;

/// Tekken Tag's shadow picture side: half on an integrated GPU, where the picture's fill is the fight's
/// cost (the picture is 1024x1024 whatever the render scale, so it dwarfs a 0.25x scene); full on a
/// discrete GPU. Soft shadows keep their 2048. The picture is sampled by world-space UV, so halving its
/// texels only softens the shadow.
fn shadow_side(device_type: wgpu::DeviceType, soft: bool) -> u32 {
    if soft {
        SHADOW_MAP_SOFT
    } else if device_type == wgpu::DeviceType::IntegratedGpu {
        SHADOW_MAP / 2
    } else {
        SHADOW_MAP
    }
}

/// The group-2 spin layout's entries (round 11): the shader's `spin` uniform (group 2 binding 1,
/// `shader.wgsl`) is one entry here, built once and shared — `Renderer::new` builds the layout from
/// it, and the WGSL test asserts it matches the shader's binding table, so a layout edit without a
/// shader edit (or the reverse) fails the test instead of a device. (The skinned meshes' `bones`
/// are binding 0 of the same group in their own layout — the two never share a pipeline, so the
/// bindings do not collide.)
fn spin_bind_group_layout_entries() -> [wgpu::BindGroupLayoutEntry; 1] {
    [wgpu::BindGroupLayoutEntry {
        binding: 1,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }]
}
/// Mipmapped textures' levels: the texels and three halvings (more would blend an atlas's parts together).
const MIPS: u32 = 4;

pub struct Renderer {
    /// What the window surfaces are made with (Android makes its window again after the background).
    instance: wgpu::Instance,
    /// Window surface, or `None` when rendering offscreen (tests, screenshots).
    surface: Option<wgpu::Surface<'static>>,
    /// Offscreen colour target, always kept at the window size (headless mode renders into it;
    /// a windowed renderer keeps it too, so an offscreen render — the batch A/B — can be read
    /// back with [`Renderer::capture`]).
    offscreen: Option<wgpu::Texture>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// What the scene is drawn as: the surface's format, or its sRGB view when it has no sRGB format.
    frame_format: wgpu::TextureFormat,
    depth: wgpu::TextureView,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    bones_layout: wgpu::BindGroupLayout,
    /// A sky mesh's rigid transform for this frame ([`StaticMesh::spin`], group 2 binding 1): its layout,
    /// and the shared identity bind group bound for a mesh that never moves (its buffer lives in the group).
    spin_layout: wgpu::BindGroupLayout,
    spin_identity_group: wgpu::BindGroup,
    sampler: wgpu::Sampler,
    /// Linear, mipmapped, tiling both ways: textures that ask for it (the extra levels').
    sampler_filtered: wgpu::Sampler,
    /// Linear, the atlas's addressing: the smooth textures setting.
    sampler_smooth: wgpu::Sampler,
    /// Sharp texels tiling both ways, and the same filtered.
    sampler_tiled: [wgpu::Sampler; 2],
    /// Trilinear, 16x anisotropic: the atlas's addressing, and tiling both ways.
    sampler_aniso: [wgpu::Sampler; 2],
    /// Linear, and trilinear 16x anisotropic, both clamped both ways: Tekken Tag's pictures the GS clamps.
    sampler_clamped: [wgpu::Sampler; 2],
    /// The scene's upscale (nearest: a lower resolution shows its pixels) and downscale (linear) to the window.
    blit_nearest: wgpu::Sampler,
    blit_linear: wgpu::Sampler,
    blit_pipeline: wgpu::RenderPipeline,
    /// The glow ([`RenderSettings::glow`]): its blurs (x, y), its adding into the scene (the frame's format, its
    /// plain one), the 3D pass's pipelines for its picture (made when first wanted), its targets.
    glow_blur: [wgpu::RenderPipeline; 2],
    glow_add: [wgpu::RenderPipeline; 2],
    glow_pipes: Option<Pipes>,
    glow: Option<Glow>,
    settings: RenderSettings,
    /// Diagnostics for a device bisect run (round 12): passes to skip ([`diag::PassToggles`]) and
    /// per-phase timings ([`diag::FrameProfiler`]). Default: nothing skipped, no profiler — the
    /// frame loop is unchanged.
    toggles: diag::PassToggles,
    profiler: Option<diag::FrameProfiler>,
    /// The heartbeat watchdog (round 21): a side thread that names the phase the main thread
    /// is stuck in, so a ~10 s stall shows up in logcat even if Android kills the app. Started
    /// in [`Renderer::init`]; lives as long as the renderer. Wasm: a no-op stub.
    /// Never read — the field's job is ownership: dropping it stops the thread, so its
    /// presence is the use (the same keep-alive pattern as the staged `preload` module).
    #[allow(dead_code)]
    watchdog: watchdog::Watchdog,
    /// This frame's draw calls by pass ([`diag::CallBreakdown`], round 21): what the frame's
    /// call count is made of. Logged with the profiler report; the overlay's `draw_calls`
    /// is unchanged (the glow passes never counted in it — see the breakdown's `glow`).
    last_calls: diag::CallBreakdown,
    /// How many of this frame's statics the CPU cell cull WOULD have culled (round 25,
    /// measure-first only): (culled, total). Logged with the profiler report; the cull
    /// itself is not enabled, so the frame still draws them all.
    last_would_cull: (u32, u32),
    scene: Option<SceneTarget>,
    /// The 3D pass's pipelines: drawing in the frame's linear colour, and (Tekken Tag's) in its sRGB bytes, so that
    /// blending and modulation happen on them as on the PS2's GS ([`Camera::gamma`]).
    pipes: [Pipes; 2],
    /// Makes [`Renderer::pipes`] for a format and a sample count.
    make_pipes: Box<dyn Fn(wgpu::TextureFormat, u32) -> Pipes>,
    /// The sample counts the scene can be drawn with (1, and 2 or 4 where the GPU has them).
    msaa_ok: Vec<u32>,
    /// Smooth motion ([`Renderer::set_motion`]): the game's step and the share of the next gone; the camera's step,
    /// the step before's camera and its own.
    motion: (u64, f32),
    motion_camera: Option<(u64, Camera, Camera)>,
    /// Tekken Tag's shadows (0x340E28): each fighter's silhouette along the light into a channel of a picture of the
    /// floor's plane around the camera's target, then the floor drawn again darkened where the picture covers it.
    shadow_map: wgpu::Texture,
    shadow_map_group: wgpu::BindGroup,
    shadow_map_pipelines: Vec<wgpu::RenderPipeline>,
    /// This frame's blob shadows ([`Renderer::set_blob_shadows`]).
    blobs: Vec<StaticVertex>,
    /// Scratch for [`Renderer::sort_mesh`] (round 26, [`sort_order::SortScratch`]: reused
    /// across frames, grown as needed): a sky mesh's clip positions, its far-to-near
    /// triangle order, and the radix sort's temporary pairs.
    sort_scratch: crate::sort_order::SortScratch,
    sort_indices: Vec<u32>,
    /// When the sort-skip hit rate was last logged (round 24; native only — wasm has no
    /// wall clock here, so the meter still accumulates there but nothing logs it).
    #[cfg(not(target_arch = "wasm32"))]
    sort_skip_log: Option<std::time::Instant>,
    /// Scratch for the statics the camera can see this frame (reused across frames, grown as
    /// needed): one entry per static, in the statics list's order — `cells || !off_screen(...)`,
    /// the predicate the main, strips, floor-shadow and glow passes all share, computed once in
    /// `render_with` instead of once per pass (round 13: 3-4 evaluations per static per frame
    /// before). Indexed by the statics list's position, never by a sky mesh's.
    visible: Vec<bool>,
    /// The frame's transient vertices (lines, blob shadows, particles, backdrop, the negative triangle):
    /// one buffer per list, reused across frames and grown as needed, instead of a fresh buffer each
    /// frame. The slots are handed out in order within a frame (the second half, reset at the top of
    /// `render_with`), so no two live lists share one; `queue.write_buffer` on the same queue runs
    /// before the pass that reads it.
    scratch: std::sync::Mutex<(Vec<(wgpu::Buffer, u64)>, usize)>,
    /// 2D pictures behind everything in the next frames, drawn first in this order (an arcade stage's sky): triangles
    /// in the original's 4:3 picture's own space (x and y -1..1 across it, y up; a wider window shows more of x),
    /// each with its texture.
    pub backdrop: Vec<(Arc<Texture>, Vec<StaticVertex>)>,
    /// A colour the picture is taken from, over the scene (Tekken Tag's ending op 24: ALPHA (Cs - Cd) x Ad).
    pub negative: Option<[f32; 3]>,
    /// A white texel for the untextured particles.
    white: Option<Arc<Texture>>,
    /// The frame before: the 4:3 middle of what the 3D was drawn in, for a mesh that shows it (blend 5: Tekken 2's
    /// Devil stage's window, which shows the other frame buffer), and its bind group.
    previous: Option<(wgpu::Texture, wgpu::BindGroup)>,
    adapter_name: String,
    /// The GPU's kind (discrete, integrated, software; a browser does not tell).
    device_type: wgpu::DeviceType,
    /// Copy the next presented window frame back to memory (see [`Renderer::request_capture`]).
    capture_next: bool,
    captured: Option<Result<Image>>,
    pub clear: wgpu::Color,
}

/// Remembers which group-2 bind group is bound, so static meshes (all sharing the identity
/// group) bind it once instead of once per draw — about 5600 redundant binds a frame at stage 0.
/// Pointer compare only: nothing is dereferenced, so no lifetime ties it to the pass. Reset after
/// every `set_pipeline`, because a pipeline switch can drop the binding. (Round 11: only worth
/// it where one pipeline draws many meshes — the first-sky loop and the order loop. The strips
/// and glow loops switch pipeline per mesh, so there is nothing to dedup there.)
struct SpinBinder {
    last: *const wgpu::BindGroup,
}
impl SpinBinder {
    fn new() -> Self {
        Self { last: std::ptr::null() }
    }
    /// Call after every `set_pipeline`.
    fn reset(&mut self) {
        self.last = std::ptr::null();
    }
    fn needs(&mut self, group: &wgpu::BindGroup) -> bool {
        let p: *const wgpu::BindGroup = group;
        if std::ptr::eq(self.last, p) {
            false
        } else {
            self.last = p;
            true
        }
    }
}

impl Renderer {
    /// Create the renderer for a window (anything wgpu can make a surface from).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(target: impl Into<wgpu::SurfaceTarget<'static>>, width: u32, height: u32) -> Result<Self> {
        pollster::block_on(Self::new_async(target, width, height))
    }

    /// The same, waiting for the GPU without blocking (a browser cannot block).
    pub async fn new_async(target: impl Into<wgpu::SurfaceTarget<'static>>, width: u32, height: u32) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance.create_surface(target)?;
        Self::init(instance, Some(surface), width, height).await
    }

    /// Create an offscreen renderer of a fixed size; read frames back with [`Renderer::capture`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn headless(width: u32, height: u32) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        pollster::block_on(Self::init(instance, None, width, height))
    }

    async fn init(instance: wgpu::Instance, surface: Option<wgpu::Surface<'static>>, width: u32, height: u32) -> Result<Self> {
        // (round 21: the heartbeat watchdog — start it first, so even a slow adapter request or
        // pipeline compile shows up as a named phase in logcat. It lives in the renderer.)
        let watchdog = watchdog::start(std::time::Duration::from_secs(2), |m| log::error!("watchdog: {m}"));
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
            .context("no GPU adapter")?;
        let info = adapter.get_info();
        log::info!("GPU: {info:?}");
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        // (in a browser, WebGL2's limits so it runs on either WebGPU or WebGL2)
        let base = if cfg!(target_arch = "wasm32") { wgpu::Limits::downlevel_webgl2_defaults() } else { wgpu::Limits::downlevel_defaults() };
        // (2x anti-aliasing, where the adapter has it, needs its own formats' features)
        let required_features = adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let (device, queue) =
            adapter.request_device(&wgpu::DeviceDescriptor { label: Some("openkumite"), required_features, required_limits: base.using_resolution(adapter.limits()), ..Default::default() }).await?;
        let max = device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        let config = match &surface {
            Some(surface) => {
                let mut c = surface.get_default_config(&adapter, width, height).context("surface not supported by the adapter")?;
                c.present_mode = wgpu::PresentMode::AutoVsync;
                // allow copying window frames back (screenshots), when the surface supports it
                if surface.get_capabilities(&adapter).usages.contains(wgpu::TextureUsages::COPY_SRC) {
                    c.usage |= wgpu::TextureUsages::COPY_SRC;
                }
                // overlays (egui) blend in gamma space: they draw through a non-sRGB view of the frame, where the
                // device allows other view formats (WebGL 2 does not: there they draw into the frame as it is)
                let views = adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
                if views && c.format.remove_srgb_suffix() != c.format {
                    c.view_formats.push(c.format.remove_srgb_suffix());
                }
                // a surface without an sRGB format (a WebGPU canvas: bgra8unorm): the frame is drawn through an
                // sRGB view of it, so its linear colours are encoded as everywhere else
                if views && !c.format.is_srgb() && c.format.add_srgb_suffix() != c.format {
                    c.view_formats.push(c.format.add_srgb_suffix());
                }
                surface.configure(&device, &c);
                c
            }
            None => wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                color_space: Default::default(),
                width,
                height,
                present_mode: wgpu::PresentMode::AutoVsync,
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![wgpu::TextureFormat::Rgba8Unorm],
            },
        };
        // (round 18: always kept, not only headless — the batch A/B renders offscreen on a
        // windowed renderer and reads the frame back; one window-size texture, ~3 MB at 720p)
        let offscreen = Some(make_offscreen(&device, &config));
        let srgb = config.format.add_srgb_suffix();
        let frame_format = if config.view_formats.contains(&srgb) { srgb } else { config.format };
        let depth = make_depth(&device, &config);

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let bones_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bones"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        // (group 2 binding 1 in the shader: the skinned meshes' bones are binding 0 of the same group, in
        // their own layout — the two never share a pipeline, so the bindings do not collide)
        let spin_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("spin"), entries: &spin_bind_group_layout_entries() });
        let spin_identity_group = {
            let spin_identity =
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("spin identity"), contents: bytemuck::bytes_of(&Mat4::IDENTITY), usage: wgpu::BufferUsages::UNIFORM });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spin identity"),
                layout: &spin_layout,
                entries: &[wgpu::BindGroupEntry { binding: 1, resource: spin_identity.as_entire_binding() }],
            })
        };
        // original-hardware look: nearest filtering, clamped atlas.
        let sampler =
            device.create_sampler(&wgpu::SamplerDescriptor { label: Some("nearest"), address_mode_u: wgpu::AddressMode::Repeat, address_mode_v: wgpu::AddressMode::ClampToEdge, ..Default::default() });

        let sampler_filtered = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("filtered"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let sampler_smooth = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("smooth"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let tiled = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("tiled"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        let sampler_tiled = [tiled(wgpu::FilterMode::Nearest), tiled(wgpu::FilterMode::Linear)];
        let sampler_aniso = [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat].map(|v| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("aniso"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: v,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 16,
                ..Default::default()
            })
        });
        let sampler_clamped = [(wgpu::MipmapFilterMode::Nearest, 1), (wgpu::MipmapFilterMode::Linear, 16)].map(|(mipmap_filter, anisotropy_clamp)| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("clamped"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter,
                anisotropy_clamp,
                ..Default::default()
            })
        });
        let blit_nearest = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("blit nearest"), ..Default::default() });
        let blit_linear =
            device.create_sampler(&wgpu::SamplerDescriptor { label: Some("blit linear"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("blit"), source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()) });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("blit"), bind_group_layouts: &[Some(&texture_layout)], immediate_size: 0 });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blit"),
            layout: Some(&blit_layout),
            vertex: wgpu::VertexState { module: &blit_shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: frame_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // (the glow's passes: the blit's triangle)
        let post = |fs: &str, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&blit_layout),
                vertex: wgpu::VertexState { module: &blit_shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &blit_shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let glow_blur = ["fs_blur_x", "fs_blur_y"].map(|fs| post(fs, GLOW, None));
        // shortcut: WebGL 2 (GLSL ES 3.0) has no noperspective, so there Tekken 3's floor shade is interpolated with
        // perspective; the w trick (shade * w and w, divided per pixel) would match it, if WebGL ever needs it exact
        let source = include_str!("shader.wgsl");
        let source = if cfg!(target_arch = "wasm32") && info.backend == wgpu::Backend::Gl { source.replace("@interpolate(linear) ", "").into() } else { source.into() };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("openkumite"), source: wgpu::ShaderSource::Wgsl(source) });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 });
        let skinned_layout = layout(&[Some(&globals_layout), Some(&texture_layout), Some(&bones_layout)]);
        // (round 20, the layout split: only `vs_sky` reads the spin group (shader.wgsl:478, 494) —
        // every other static entry point never references group 2, so they take a two-group layout
        // [globals, texture] and can never fail on a group-2 binding. A sky draw binds its mesh's
        // own spin group, or the shared identity, at group 2 — and the bones group a skinned draw
        // leaves there cannot touch a pipeline whose layout does not declare the index. This
        // replaces round 14's `bind_spin_identity` calls (and round 20's two more): the class of
        // error Force and Ball hit on build 63b6b000e — a bones group still bound where a
        // static-layout pipeline expects spin — is gone by construction, not by rebinding.)
        let static_layout = layout(&[Some(&globals_layout), Some(&texture_layout)]);
        let sky_layout = layout(&[Some(&globals_layout), Some(&texture_layout), Some(&spin_layout)]);

        let skin_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint16x4, 3 => Float32x4, 4 => Float32x3, 5 => Float32x4];
        let static_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        use wgpu::CompareFunction::{Always, Less, LessEqual};
        let skin_vb = [wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<SkinVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &skin_attrs }];
        let line_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let line_layout = layout(&[Some(&globals_layout)]);
        let tri = wgpu::PrimitiveTopology::TriangleList;
        // Tekken Tag's: a fighter a channel (its triangles cover it once, however they overlap: the highest kept), no
        // depth
        let (shadow_map, shadow_map_group) = shadow_picture(&device, &texture_layout, &sampler_smooth, shadow_side(info.device_type, false));
        let highest = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Max };
        let shadow_map_pipelines = [wgpu::ColorWrites::RED, wgpu::ColorWrites::GREEN, wgpu::ColorWrites::BLUE, wgpu::ColorWrites::ALPHA]
            .map(|write_mask| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("shadow picture"),
                    layout: Some(&skinned_layout),
                    vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_shadow_map"), compilation_options: Default::default(), buffers: &[Some(skin_vb[0].clone())] },
                    primitive: wgpu::PrimitiveState { topology: tri, cull_mode: None, ..Default::default() },
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_shadow_map"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba8Unorm, blend: Some(wgpu::BlendState { color: highest, alpha: highest }), write_mask })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
            .to_vec();
        // the 3D pass's pipelines for a colour target format and a sample count (kept: anti-aliasing changes it)
        let (dev, reload_layout, blit_shader) = (device.clone(), blit_layout.clone(), blit_shader.clone());
        let make_pipes = move |format: wgpu::TextureFormat, samples: u32| -> Pipes {
            let device = &dev;
            let skin_vb = [wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<SkinVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &skin_attrs }];
            let static_vb = [wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<StaticVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &static_attrs }];
            let line_vb = [wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<LineVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &line_attrs }];
            let make = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[wgpu::VertexBufferLayout],
                        depth_write: bool,
                        depth_compare: wgpu::CompareFunction,
                        topology: wgpu::PrimitiveTopology,
                        blend: Option<wgpu::BlendState>| {
                // anti-aliased, the cut-outs' edges as coverage (the alpha itself not written); not the backdrops'
                // (fs_unlit: their half-transparent texels' edges would show as lines)
                let coverage = samples > 1 && matches!(fs, "fs_lit" | "fs_static");
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers: &buffers.iter().cloned().map(Some).collect::<Vec<_>>() },
                    primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(depth_compare),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState { count: samples, alpha_to_coverage_enabled: coverage, ..Default::default() },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: wgpu::PipelineCompilationOptions { constants: if coverage { &[("coverage", 1.0)] } else { &[] }, ..Default::default() },
                        targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: if coverage { wgpu::ColorWrites::COLOR } else { wgpu::ColorWrites::ALL } })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
            let skinned_pipeline = make("skinned", &skinned_layout, "vs_skinned", "fs_lit", &skin_vb, true, Less, tri, None);
            let keep_alpha = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            let times_alpha = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
            let add_colour = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            // a character's blended primitive (Tekken Tag's): over what is drawn by its texture's alpha, depth written by
            // its texels of As >= 0x80 only (TEST_2 0x5180B); its overlays lie on the opaque layer, which the GS's ZTST
            // GEQUAL lets them cover
            let layer = |label, fs, z, color| make(label, &skinned_layout, "vs_skinned", fs, &skin_vb, z, LessEqual, tri, Some(wgpu::BlendState { color, alpha: keep_alpha }));
            let blend = wgpu::BlendState::ALPHA_BLENDING;
            let skinned_blend_pipelines = [
                layer("skinned shade z", "fs_lit_shade_z", true, times_alpha),
                layer("skinned shade", "fs_lit_shade", false, times_alpha),
                layer("skinned add z", "fs_lit_add_z", true, add_colour),
                layer("skinned add", "fs_lit_add", false, add_colour),
                make("skinned blend z", &skinned_layout, "vs_skinned", "fs_lit_blend_z", &skin_vb, true, LessEqual, tri, Some(blend)),
                make("skinned blend", &skinned_layout, "vs_skinned", "fs_lit_blend", &skin_vb, false, LessEqual, tri, Some(blend)),
            ];
            let static_pipeline = make("static", &static_layout, "vs_static", "fs_static", &static_vb, true, Less, tri, None);
            // Tekken Tag's grass: its full texels with depth, then the rest blended over them (`blend` 4)
            let static_z_pipeline = make("static z", &static_layout, "vs_static", "fs_static_z", &static_vb, true, Less, tri, None);
            let static_fringe_pipeline =
                make("static fringe", &static_layout, "vs_static", "fs_static_fringe", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: blend.color, alpha: keep_alpha }));
            let sky_pipeline = make("sky", &sky_layout, "vs_sky", "fs_unlit", &static_vb, false, Always, tri, None);
            let sky_depth_pipeline = make("sky depth", &sky_layout, "vs_sky", "fs_unlit", &static_vb, true, Less, tri, None);
            // (what is drawn kept as it is: the blends' alpha)
            let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            let backdrop_pipeline = make("backdrop", &static_layout, "vs_backdrop", "fs_unlit", &static_vb, false, Always, tri, None);
            let sub = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Subtract };
            let negative_pipeline = make("negative", &static_layout, "vs_backdrop", "fs_unlit", &static_vb, false, Always, tri, Some(wgpu::BlendState { color: sub, alpha: keep }));
            let line_pipeline = make("lines", &line_layout, "vs_line", "fs_line", &line_vb, false, Always, wgpu::PrimitiveTopology::LineList, None);
            // particles: depth-tested against the scene, never written
            let particle_alpha = make("particles alpha", &static_layout, "vs_particle", "fs_particle_alpha", &static_vb, false, Less, tri, Some(wgpu::BlendState::ALPHA_BLENDING));
            let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            let particle_add = make("particles add", &static_layout, "vs_particle", "fs_particle_add", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: add, alpha: keep }));
            let soft_alpha = make("particles soft alpha", &static_layout, "vs_particle", "fs_particle_soft_alpha", &static_vb, false, Less, tri, Some(wgpu::BlendState::ALPHA_BLENDING));
            let soft_add = make("particles soft add", &static_layout, "vs_particle", "fs_particle_soft_add", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: add, alpha: keep }));
            // shadows: opaque, depth-tested against the stage (the original sorts them behind what stands nearer), never
            // written
            let shade = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Dst, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
            // the strips lie on the faces they light or shade (Hwoarang's floor: its stone added over the same quads), so
            // they pass where the depth is equal
            let stage_blends = ["vs_static", "vs_sky"]
                .into_iter()
                .flat_map(|vs| {
                    [("fs_stage_add", add), ("fs_stage_shade", shade), ("fs_stage_blend", wgpu::BlendState::ALPHA_BLENDING.color)]
                        // (round 20: the layout split — the `vs_sky` strips keep the three-group
                        // layout, the `vs_static` ones take the two-group one)
                        .map(|(fs, c)| {
                            make("stage strips", if vs == "vs_sky" { &sky_layout } else { &static_layout }, vs, fs, &static_vb, false, LessEqual, tri, Some(wgpu::BlendState { color: c, alpha: keep }))
                        })
                })
                .collect();
            let shadow_pipeline = make("shadows", &skinned_layout, "vs_shadow", "fs_shadow", &skin_vb, false, Less, tri, None);
            // the frame times a fragment's factor (the floor's shadow, the blobs)
            let times = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
            // the floor again over itself (a hair nearer), its depth written: a strip on the same face (Jin-A's gloss,
            // the wall's reflection in the floor) does not take the factor again, the floor darkened once
            // (x 1 - alpha) as on the PS2
            let floor_shadow_pipeline = make("floor shadow", &static_layout, "vs_floor_shadow", "fs_floor_shadow", &static_vb, true, Less, tri, Some(wgpu::BlendState { color: times, alpha: keep }));
            // blobs: the frame times the fragment's factor
            let blob_pipeline = make("blob shadows", &static_layout, "vs_world", "fs_blob", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: times, alpha: keep }));
            // anti-aliased: the picture so far (with the HUD drawn under the fighters) back into the samples
            let reload = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("reload"),
                layout: Some(&reload_layout),
                vertex: wgpu::VertexState { module: &blit_shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(false), depth_compare: Some(Always), stencil: Default::default(), bias: Default::default() }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &blit_shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            });
            Pipes {
                skinned_pipeline,
                skinned_blend_pipelines,
                shadow_pipeline,
                floor_shadow_pipeline,
                blob_pipeline,
                static_pipeline,
                static_z_pipeline,
                static_fringe_pipeline,
                sky_pipeline,
                sky_depth_pipeline,
                stage_blends,
                backdrop_pipeline,
                negative_pipeline,
                line_pipeline,
                particle_alpha,
                particle_add,
                soft_alpha,
                soft_add,
                reload,
            }
        };
        // (the frame's linear colour; its sRGB bytes where it has a plain view, else the same)
        let plain = config.format.remove_srgb_suffix();
        let gamma = if plain == config.format || config.view_formats.contains(&plain) { plain } else { frame_format };
        // (round 21: the pipeline compile is a constant-cost ANR candidate — a large WGSL module
        // across dozens of pipelines is slow on a Mali driver — so it runs inside a named phase)
        let pipes = watchdog::scope("make-pipes", || [make_pipes(frame_format, 1), make_pipes(gamma, 1)]);
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let glow_add = [frame_format, gamma].map(|f| post("fs_glow", f, Some(wgpu::BlendState { color: add, alpha: keep })));
        // the anti-aliasing the scene's formats can have (and resolve)
        let samples_ok = |n: u32| {
            let ok = |f: wgpu::TextureFormat, resolve: bool| {
                let fl = adapter.get_texture_format_features(f).flags;
                fl.sample_count_supported(n) && (!resolve || fl.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE))
            };
            (n == 4 || device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)) && ok(frame_format, true) && ok(gamma, true) && ok(DEPTH, false)
        };
        let msaa_ok = [1, 2, 4].into_iter().filter(|&n| n == 1 || samples_ok(n)).collect();
        Ok(Self {
            instance,
            surface,
            offscreen,
            device,
            queue,
            config,
            frame_format,
            depth,
            globals,
            globals_group,
            texture_layout,
            bones_layout,
            spin_layout,
            spin_identity_group,
            sampler,
            sampler_filtered,
            sampler_smooth,
            sampler_tiled,
            sampler_aniso,
            sampler_clamped,
            blit_nearest,
            blit_linear,
            blit_pipeline,
            glow_blur,
            glow_add,
            glow_pipes: None,
            glow: None,
            settings: RenderSettings::default(),
            toggles: Default::default(),
            profiler: None,
            watchdog,
            last_calls: diag::CallBreakdown::default(),
            last_would_cull: (0, 0),
            scene: None,
            pipes,
            make_pipes: Box::new(make_pipes),
            msaa_ok,
            motion: (0, 1.0),
            motion_camera: None,
            shadow_map,
            shadow_map_group,
            shadow_map_pipelines,
            blobs: Vec::new(),
            sort_scratch: Default::default(),
            sort_indices: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            sort_skip_log: None,
            visible: Vec::new(),
            scratch: Default::default(),
            backdrop: Vec::new(),
            negative: None,
            previous: None,
            white: None,
            adapter_name,
            device_type: info.device_type,
            capture_next: false,
            captured: None,
            clear: wgpu::Color { r: 0.06, g: 0.067, b: 0.085, a: 1.0 },
        }
        .with_white())
    }

    fn with_white(mut self) -> Self {
        self.white = Some(self.texture(1, 1, &[255; 4]));
        self
    }

    fn bind(&self, view: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.texture_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
        })
    }

    /// Change how frames are drawn: the render scale, vsync (the surface reconfigured), the texture filter.
    pub fn set_settings(&mut self, s: RenderSettings) {
        let msaa = self.msaa_ok.iter().copied().filter(|&n| n <= s.msaa).max().unwrap_or(1);
        let s = RenderSettings { scale: s.scale.clamp(0.1, 4.0), msaa, ..s };
        if s.msaa != self.settings.msaa {
            self.pipes = [(self.make_pipes)(self.frame_format, msaa), (self.make_pipes)(self.overlay_format(), msaa)];
        }
        if s.soft_shadows != self.settings.soft_shadows {
            let side = shadow_side(self.device_type, s.soft_shadows);
            (self.shadow_map, self.shadow_map_group) = shadow_picture(&self.device, &self.texture_layout, &self.sampler_smooth, side);
        }
        if s.vsync != self.settings.vsync {
            self.config.present_mode = if s.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
        }
        self.settings = s;
    }

    /// Passes to skip for a device bisect run ([`diag::PassToggles`]): default skips nothing.
    pub fn set_toggles(&mut self, toggles: diag::PassToggles) {
        self.toggles = toggles;
    }

    /// Merge a stage's batchable statics into per-material, per-tile batches (round 13, from
    /// Claude's code reply #3). Only pass meshes for which [`static_batch::batchable`] is true
    /// — and never a floor-cell mesh (its vertices are moved by whole windows, so a batch's
    /// bounds would misjudge it). The returned batches own their GPU buffers; the per-mesh
    /// [`StaticMesh`]es stay for the floor-shadow and glow passes. An error (a bad limit, a
    /// misaligned mesh) means: draw per-mesh, the stage still loads.
    pub fn build_batches(
        &self,
        inputs: &[batched_statics::BatchInput<'_>],
        limits: static_batch::BatchLimits,
        check_hazards: bool,
    ) -> Result<batched_statics::BatchedStatics, static_batch::BatchError> {
        batched_statics::BatchedStatics::build(&self.device, inputs, limits, check_hazards)
    }

    /// Per-phase timings for a device bisect run, reported every `every` frames
    /// ([`diag::FrameProfiler`]).
    pub fn set_profiler(&mut self, every: u32) {
        self.profiler = Some(diag::FrameProfiler::new(every));
    }

    /// A phase mark for a device bisect run (no-op unless the profiler is on).
    /// The app marks its own phases ("step", "draw") around the renderer's
    /// ("prep", "stage", ...), so a report splits the frame into logic work
    /// and render work; a phase never marked simply does not appear.
    pub fn mark_phase(&mut self, name: &'static str) {
        diag::mark(&mut self.profiler, name);
    }

    /// The scene's target for the render scale and the anti-aliasing drawn in `format` (None at 1 without: the frame
    /// itself), made or remade for its size.
    fn scene_target(&mut self, format: wgpu::TextureFormat) -> Option<&SceneTarget> {
        let (scale, samples) = (self.settings.scale, self.settings.msaa);
        if (scale - 1.0).abs() < 1e-3 && samples == 1 {
            self.scene = None;
            return None;
        }
        let max = self.max_texture();
        let size = [((self.config.width as f32 * scale).round() as u32).clamp(1, max), ((self.config.height as f32 * scale).round() as u32).clamp(1, max)];
        if self.scene.as_ref().is_none_or(|t| t.size != size) {
            let overlay = [self.overlay_format()];
            let views: &[wgpu::TextureFormat] = if overlay[0] != self.frame_format { &overlay } else { &[] };
            let colour = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("scene"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.frame_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: views,
            });
            let depth = self
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("scene depth"),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            // a lower resolution shows its pixels (nearest); a higher one is averaged down (linear)
            let sampler = if scale <= 1.0 { &self.blit_nearest } else { &self.blit_linear };
            let group = self.bind(&colour.create_view(&Default::default()), sampler);
            let reload = [colour.create_view(&Default::default()), colour.create_view(&wgpu::TextureViewDescriptor { format: Some(overlay[0]), ..Default::default() })]
                .map(|v| self.bind(&v, &self.blit_nearest));
            self.scene = Some(SceneTarget { size, colour, depth, group, msaa: None, reload });
        }
        let t = self.scene.as_mut()?;
        if samples == 1 {
            t.msaa = None;
        } else if t.msaa.as_ref().is_none_or(|m| m.0 != samples || m.1 != format) {
            let make = |label, format| {
                self.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: t.size[0], height: t.size[1], depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: samples,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            t.msaa = Some((samples, format, make("scene samples", format), make("scene samples depth", DEPTH)));
        }
        self.scene.as_ref()
    }

    /// The glow's pipelines and targets, made or remade for its size.
    fn glow_target(&mut self, size: [u32; 2]) {
        if self.glow_pipes.is_none() {
            // (round 21: the glow's pipelines compile on the first glow frame — a named phase)
            self.glow_pipes = Some(watchdog::scope("make-pipes-glow", || (self.make_pipes)(GLOW, 1)));
        }
        if self.glow.as_ref().is_some_and(|g| g.size == size) {
            return;
        }
        let make = |format, usage| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("glow"),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let views = [(); 2].map(|_| make(GLOW, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING));
        let groups = [0, 1].map(|k| self.bind(&views[k], &self.blit_linear));
        let depth = make(DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT);
        self.glow = Some(Glow { size, views, groups, depth });
    }

    /// The GPU's largest texture side: frames and the 3D scene's target are at most this.
    pub fn max_texture(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        // (a window larger than the GPU's textures: the frame at the limit, stretched)
        let (width, height) = (width.min(self.max_texture()), height.min(self.max_texture()));
        self.config.width = width;
        self.config.height = height;
        if let Some(s) = &self.surface {
            s.configure(&self.device, &self.config);
        }
        // (round 18: kept at the window size even with a surface — see the field's doc)
        self.offscreen = Some(make_offscreen(&self.device, &self.config));
        self.depth = make_depth(&self.device, &self.config);
    }

    /// The window's surface dropped (None: Android took the window away, the app in the background; draw nothing
    /// meanwhile) or made again for its new window, at its size. The GPU's resources stay.
    pub fn set_surface(&mut self, target: Option<wgpu::SurfaceTarget<'static>>, width: u32, height: u32) -> Result<()> {
        self.surface = None;
        if let Some(t) = target {
            self.surface = Some(self.instance.create_surface(t)?);
            self.resize(width, height);
        }
        Ok(())
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Colour format an [`Overlay`] renders into: the frame's format without sRGB encoding (UI libraries
    /// such as egui blend in gamma space).
    pub fn overlay_format(&self) -> wgpu::TextureFormat {
        let plain = self.config.format.remove_srgb_suffix();
        if plain == self.config.format || self.config.view_formats.contains(&plain) {
            plain
        } else {
            self.config.format
        }
    }

    pub fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }

    /// GPU name and backend.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// The GPU's kind (discrete, integrated, software; `Other` in a browser).
    pub fn device_type(&self) -> wgpu::DeviceType {
        self.device_type
    }

    /// Copy the next window frame back; collect it with [`Renderer::take_capture`].
    pub fn request_capture(&mut self) {
        self.capture_next = true;
    }

    pub fn take_capture(&mut self) -> Option<Result<Image>> {
        self.captured.take()
    }

    pub fn aspect(&self) -> f32 {
        self.config.width as f32 / self.config.height as f32
    }

    /// Upload an RGBA8 texture (sRGB colours, alpha 0 = transparent texel).
    pub fn texture(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        self.upload(width, height, rgba, [&self.sampler, &self.sampler_smooth, &self.sampler_aniso[0]])
    }

    /// Upload an RGBA8 texture whose texels are filtered (linear, no mipmaps) whatever the setting, but the enhanced
    /// look's: as the PS2 draws Tekken Tag's fighters.
    pub fn texture_smooth(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        self.upload(width, height, rgba, [&self.sampler_smooth, &self.sampler_smooth, &self.sampler_aniso[0]])
    }

    /// Upload an RGBA8 texture that tiles both ways, its texels filtered (linear, no mipmaps) whatever the setting, but
    /// the enhanced look's: as the PS2 draws Tekken Tag's arenas.
    pub fn texture_smooth_tiled(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        self.upload(width, height, rgba, [&self.sampler_tiled[1], &self.sampler_tiled[1], &self.sampler_aniso[1]])
    }

    /// Upload an RGBA8 texture clamped both ways, its texels filtered (linear, no mipmaps) whatever the setting, but
    /// the enhanced look's: Tekken Tag's arena pictures the GS clamps (CLAMP REGION_CLAMP).
    pub fn texture_smooth_clamped(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        self.upload(width, height, rgba, [&self.sampler_clamped[0], &self.sampler_clamped[0], &self.sampler_clamped[1]])
    }

    /// Upload an RGBA8 texture that tiles both ways, its texels sharp (or smooth by the setting).
    pub fn texture_tiled(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        self.upload(width, height, rgba, [&self.sampler_tiled[0], &self.sampler_tiled[1], &self.sampler_aniso[1]])
    }

    fn upload(&self, width: u32, height: u32, rgba: &[u8], [sharp, smooth, filtered]: [&wgpu::Sampler; 3]) -> Arc<Texture> {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        // (the levels by the setting when it is made; one for a texel)
        let levels = if self.settings.mipmaps { MIPS.min(32 - width.max(height).leading_zeros()) } else { 1 };
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: Default::default(), aspect: Default::default() },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(height) },
            size,
        );
        // (sharp and smooth: the texels alone, as the original's)
        let view = tex.create_view(&wgpu::TextureViewDescriptor { mip_level_count: Some(1), ..Default::default() });
        let bind_group = self.bind(&view, sharp);
        let bind_group_smooth = self.bind(&view, smooth);
        let bind_group_filtered = self.bind(&tex.create_view(&Default::default()), filtered);
        let texels = (levels > 1).then(|| std::sync::Mutex::new(rgba.to_vec()));
        let texture = Texture { bind_group, bind_group_smooth, bind_group_filtered, texture: tex, texels };
        self.write_mips(&texture, rgba);
        Arc::new(texture)
    }

    /// A mipmapped texture's levels from its texels ([`halve`]).
    fn write_mips(&self, texture: &Texture, rgba: &[u8]) {
        let (mut w, mut h) = (texture.texture.width(), texture.texture.height());
        let mut px = rgba.to_vec();
        for level in 1..texture.texture.mip_level_count() {
            let Some((nw, nh, out)) = halve(w, h, &px) else { return };
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture.texture, mip_level: level, origin: Default::default(), aspect: Default::default() },
                &out,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * nw), rows_per_image: Some(nh) },
                wgpu::Extent3d { width: nw, height: nh, depth_or_array_layers: 1 },
            );
            (w, h, px) = (nw, nh, out);
        }
    }

    /// Upload an RGBA8 texture for linear filtering with mipmaps (box-filtered on the CPU), tiling both ways.
    /// Transparent texels keep their alpha; the mip levels average the opaque texels' colours so cut-outs do not
    /// darken at their edges.
    pub fn texture_filtered(&self, width: u32, height: u32, rgba: &[u8]) -> Arc<Texture> {
        let mut levels = vec![(width, height, rgba.to_vec())];
        while let Some((w, h, px)) = levels.last().filter(|l| l.0 > 1 || l.1 > 1) {
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let mut out = vec![0u8; (nw * nh * 4) as usize];
            for y in 0..nh {
                for x in 0..nw {
                    let (mut c, mut a, mut n) = ([0u32; 3], 0u32, 0u32);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = ((2 * x + dx).min(w - 1), (2 * y + dy).min(h - 1));
                        let i = ((sy * w + sx) * 4) as usize;
                        a += px[i + 3] as u32;
                        if px[i + 3] >= 128 {
                            n += 1;
                            for k in 0..3 {
                                c[k] += px[i + k] as u32;
                            }
                        }
                    }
                    let o = ((y * nw + x) * 4) as usize;
                    for k in 0..3 {
                        out[o + k] = c[k].checked_div(n).unwrap_or(0) as u8;
                    }
                    out[o + 3] = (a / 4) as u8;
                }
            }
            levels.push((nw, nh, out));
        }
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (w, h, px)) in levels.iter().enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: level as u32, origin: Default::default(), aspect: Default::default() },
                px,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(*h) },
                wgpu::Extent3d { width: *w, height: *h, depth_or_array_layers: 1 },
            );
        }
        let view = tex.create_view(&Default::default());
        let bind_group = self.bind(&view, &self.sampler_filtered);
        let bind_group_smooth = self.bind(&view, &self.sampler_filtered);
        let bind_group_filtered = self.bind(&view, &self.sampler_filtered);
        Arc::new(Texture { bind_group, bind_group_smooth, bind_group_filtered, texture: tex, texels: None })
    }

    /// Replace the texels of rectangle (x, y, w, h) of `texture` with `rgba` (RGBA8 rows): the face animation's
    /// copies.
    pub fn update_texture(&self, texture: &Texture, [x, y, w, h]: [u32; 4], rgba: &[u8]) {
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture.texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: Default::default() },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        // mipmapped: the rectangle into its texels, the levels made again
        let Some(Ok(mut texels)) = texture.texels.as_ref().map(|t| t.lock()) else { return };
        let tw = texture.texture.width() as usize;
        for (row, line) in rgba.chunks_exact(4 * w as usize).take(h as usize).enumerate() {
            let at = ((y as usize + row) * tw + x as usize) * 4;
            if let Some(dest) = texels.get_mut(at..at + line.len()) {
                dest.copy_from_slice(line);
            }
        }
        self.write_mips(texture, &texels);
    }

    /// A character's GPU model: `indices` from `blend_from` on are its blended primitives': multiplying ones to
    /// `layers[0]`, additive ones to `layers[1]`, then ordinary ones (`kumite_assets::Character::layers`).
    pub fn skinned(&self, vertices: &[SkinVertex], indices: &[u32], blend_from: usize, layers: [usize; 2], texture: Arc<Texture>) -> SkinnedModel {
        let vbuf = self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX);
        let ibuf = self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX);
        let bones = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bones"),
            size: (MAX_BONES * 64) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bones_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bones"),
            layout: &self.bones_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: bones.as_entire_binding() }],
        });
        let count = indices.len() as u32;
        let blend_from = (blend_from as u32).min(count);
        let layers = layers.map(|l| (l as u32).clamp(blend_from, count));
        SkinnedModel { vbuf, ibuf, count, blend_from, layers: [layers[0], layers[1].max(layers[0])], bones, bones_group, texture, shadow: None, motion: Default::default(), early: Default::default() }
    }

    /// Give a model its shadow mesh (skinned to the model's joints).
    pub fn set_shadow(&self, model: &mut SkinnedModel, vertices: &[SkinVertex], indices: &[u32]) {
        let v = self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX);
        let i = self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX);
        model.shadow = (!indices.is_empty()).then_some((v, i, indices.len() as u32));
    }

    /// The next frame's blob shadows (Force, 0x800793B8): triangles on the floor (metres), each vertex's
    /// colour the amount (of 1) taken off the floor's displayed colour.
    pub fn set_blob_shadows(&mut self, vertices: Vec<StaticVertex>) {
        self.blobs = vertices;
    }

    /// A Tekken Tag model's own light 2 (towards it, its colour, 128 = 1), or the camera's: kept in its last bone.
    pub fn set_fill(&self, model: &SkinnedModel, fill: Option<(Vec3, Vec3)>) {
        let m = fill.map_or(Mat4::ZERO, |(toward, colour)| Mat4::from_cols(toward.extend(0.0), colour.extend(1.0), glam::Vec4::ZERO, glam::Vec4::ZERO));
        self.queue.write_buffer(&model.bones, ((MAX_BONES - 1) * 64) as u64, bytemuck::bytes_of(&m));
    }

    /// Skinning matrices (joint world × inverse bind, including the fighter's placement), index = joint (the last
    /// bone kept for [`Self::set_fill`]).
    pub fn update_bones(&self, model: &SkinnedModel, bones: &[Mat4]) {
        let n = bones.len().min(MAX_BONES - 1);
        let (step, k) = self.motion;
        if let (true, Ok(mut m)) = (self.settings.smooth_motion, model.motion.lock()) {
            // smooth motion: between the last step's matrices and these, by the time since this step
            if m.0 != step || m.2.len() != n {
                let first = m.2.len() != n;
                m.0 = step;
                m.1 = if first { bones[..n].to_vec() } else { std::mem::take(&mut m.2) };
            }
            m.2 = bones[..n].to_vec();
            let blended: Vec<Mat4> = m.1.iter().zip(&m.2).map(|(a, b)| *a + (*b - *a) * k).collect();
            self.queue.write_buffer(&model.bones, 0, bytemuck::cast_slice(&blended));
            return;
        }
        self.queue.write_buffer(&model.bones, 0, bytemuck::cast_slice(&bones[..n]));
    }

    /// Smooth motion: the game's step now and the share of the next one gone (0..1); the fighters and the camera
    /// are drawn that far from the step before to this one.
    pub fn set_motion(&mut self, step: u64, k: f32) {
        self.motion = (step, k.clamp(0.0, 1.0));
    }

    /// The camera between the step before's and `cam` (smooth motion), else `cam`.
    fn smooth_camera(&mut self, cam: &Camera) -> Camera {
        let (step, k) = self.motion;
        if !self.settings.smooth_motion {
            return *cam;
        }
        let (at, before, now) = self.motion_camera.get_or_insert((step, *cam, *cam));
        if *at != step {
            (*at, *before) = (step, *now);
        }
        *now = *cam;
        let b = *before;
        Camera { eye: b.eye.lerp(cam.eye, k), target: b.target.lerp(cam.target, k), fov_y: b.fov_y + (cam.fov_y - b.fov_y) * k, roll: b.roll + (cam.roll - b.roll) * k, ..*cam }
    }

    pub fn static_mesh(&self, vertices: &[StaticVertex], indices: &[u32], texture: Arc<Texture>) -> StaticMesh {
        StaticMesh {
            vbuf: self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX),
            ibuf: self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX),
            count: indices.len() as u32,
            texture,
            sorted: None,
            blend: 0,
            late: false,
            first: false,
            flat: level(vertices),
            bounds: bounds(vertices),
            cells: vertices.iter().any(|v| v.cell[3] > 0.5),
            cell_span: cell_cull::CellSpan::of(vertices.iter().map(|v| v.cell)),
            spin: None,
            generation: 0,
            sort_meter: std::cell::RefCell::new(crate::sort_cache::SortSkipMeter::default()),
            centroids: Default::default(),
            last_indices: Default::default(),
            order_same: Default::default(),
            order_changed: Default::default(),
            batched: false,
        }
    }

    /// A mesh drawn without depth whose triangles are put in order each frame, the farthest first (the original
    /// hardware's ordering table, by each polygon's average depth): the backdrop drum, whose panels overlap.
    pub fn sorted_mesh(&self, vertices: &[StaticVertex], indices: &[u32], texture: Arc<Texture>) -> StaticMesh {
        let positions = vertices.iter().map(|v| Vec3::from_array(v.pos)).collect();
        let tris = indices.as_chunks::<3>().0.to_vec();
        StaticMesh {
            vbuf: self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
            ibuf: self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST),
            count: indices.len() as u32,
            texture,
            sorted: Some((positions, tris)),
            blend: 0,
            late: false,
            first: false,
            flat: level(vertices),
            bounds: bounds(vertices),
            cells: vertices.iter().any(|v| v.cell[3] > 0.5),
            cell_span: cell_cull::CellSpan::of(vertices.iter().map(|v| v.cell)),
            spin: None,
            generation: 0,
            sort_meter: std::cell::RefCell::new(crate::sort_cache::SortSkipMeter::default()),
            centroids: Default::default(),
            last_indices: Default::default(),
            order_same: Default::default(),
            order_changed: Default::default(),
            batched: false,
        }
    }

    /// A sorted mesh's vertices moved (as many as it was made with: a stage's turning part).
    pub fn move_mesh(&self, m: &mut StaticMesh, vertices: &[StaticVertex]) {
        let Some((positions, _)) = m.sorted.as_mut().filter(|s| s.0.len() == vertices.len()) else { return };
        // (the mesh's own positions, reused: a fresh Vec per moving mesh per frame before)
        positions.clear();
        positions.extend(vertices.iter().map(|v| Vec3::from_array(v.pos)));
        // (round 24: the sort-skip meter's generation — the positions changed, so a sort
        // that reuses the previous order must not treat this call as identical. This also
        // settles Claude's question: `move_mesh` DOES update the CPU-side `m.sorted`
        // positions, so sorting a Track mesh never uses stale positions.)
        m.generation = m.generation.wrapping_add(1);
        self.queue.write_buffer(&m.vbuf, 0, bytemuck::cast_slice(vertices));
    }

    /// A sky mesh's rigid transform for this frame (a stage's turning part, the Bowl's ball and pins, an
    /// ending's held props): the matrix `vs_sky` turns its vertices by, and `sort_mesh` turns its positions
    /// by — so its vertex buffer is never rewritten, only the 64-byte matrix is uploaded. The uniform buffer
    /// + bind group are made on the first call; the mesh's positions stay as made.
    ///
    /// A mesh whose vertices genuinely deform — a Track mesh, whose colours change too — still uses
    /// [`Self::move_mesh`].
    pub fn spin_mesh(&self, m: &mut StaticMesh, matrix: Mat4) {
        let spin = m.spin.get_or_insert_with(|| {
            let buffer =
                self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("spin"), size: 64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spin"),
                layout: &self.spin_layout,
                entries: &[wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() }],
            });
            Spin { matrix: Mat4::IDENTITY, buffer, group }
        });
        spin.matrix = matrix;
        self.queue.write_buffer(&spin.buffer, 0, bytemuck::bytes_of(&matrix));
    }

    /// A sky mesh's spin bind group (its own, or the shared identity one when it never moves): `vs_sky`
    /// turns its vertices by it.
    fn spin_group<'a>(&'a self, m: &'a StaticMesh) -> &'a wgpu::BindGroup {
        m.spin.as_ref().map(|s| &s.group).unwrap_or(&self.spin_identity_group)
    }

    /// A sorted mesh's triangles far to near under `view_proj` (stable: ties keep their order).
    /// The index buffer is rewritten only when the order changed.
    fn sort_mesh(&mut self, m: &StaticMesh, view_proj: Mat4, cull: bool) {
        /// Per-triangle vertex sums give the depth key with one dot product when no facing test is needed.
        /// Not bit-equal to the per-vertex keys (reassociated sums): set to `false` for the exact old keys.
        const CENTROID_DEPTH: bool = true;
        let Some((pos, tris)) = &m.sorted else { return };
        // (round 26, Manus Job 3: the sort-skip — when this call's inputs repeat the previous
        // call's exactly, the previous sort's index order is still valid, so return without
        // re-sorting or rewriting the index buffer. The meter still observes the key, so a
        // skipped sort counts as `same`. This is a Bowl/static-camera win only: during active
        // fighting the camera moves every frame and the skip never fires.)
        // (round 24: the sort-skip meter — record whether this call's inputs repeat the
        // previous call's exactly. The key is the view-projection matrix, the mesh's spin
        // matrix (identity when it never moves), the generation `move_mesh` bumps on a vertex
        // rewrite, and the cull flag.)
        let key = crate::sort_cache::SortKey::new(view_proj, m.spin.as_ref().map_or(Mat4::IDENTITY, |s| s.matrix), m.generation, cull);
        let same = {
            let mut meter = m.sort_meter.borrow_mut();
            let same = meter.last_key() == Some(key);
            meter.observe(key);
            same
        };
        if same {
            return;
        }
        // (a turning part's positions as made, turned by its frame's matrix here: the same transform the
        // shader applies to its vertices, so the order is the turned mesh's — one matrix multiply, not one
        // per vertex)
        let view = m.spin.as_ref().map_or(view_proj, |s| view_proj * s.matrix);
        let use_sums = CENTROID_DEPTH && !cull;
        let mut cache = m.centroids.borrow_mut();
        if use_sums && !cache.as_ref().is_some_and(|(g, v)| *g == m.generation && v.len() == tris.len()) {
            *cache = Some((m.generation, crate::sort_order::centroid_sums(pos, tris)));
        }
        let sums = cache.as_ref().filter(|_| use_sums).map(|(_, v)| v.as_slice());
        crate::sort_order::triangle_order(pos, tris, sums, view, cull, &mut self.sort_scratch, &mut self.sort_indices);
        let indices = &mut self.sort_indices;
        // (culled ones: degenerate triangles in their places)
        indices.resize(m.count as usize, 0);
        if !crate::sort_order::needs_write(&mut m.last_indices.borrow_mut(), indices.as_slice()) {
            m.order_same.set(m.order_same.get() + 1);
            return;
        }
        m.order_changed.set(m.order_changed.get() + 1);
        self.queue.write_buffer(&m.ibuf, 0, bytemuck::cast_slice(indices));
    }

    fn buffer(&self, data: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: data, usage })
    }

    /// A vertex buffer holding `data`, reused across frames: the next slot's buffer, grown when the data
    /// outgrows it, else rewritten in place via `queue.write_buffer` — so the buffers carry
    /// COPY_DST (round 19: VERTEX-only failed validation on the reuse path). Callers get a cloned
    /// handle, so no borrow of the renderer is held across the passes. (A poisoned lock falls back
    /// to a fresh buffer: the old behaviour.)
    fn stage(&self, data: &[u8]) -> wgpu::Buffer {
        let Ok(mut scratch) = self.scratch.lock() else { return self.buffer(data, wgpu::BufferUsages::VERTEX) };
        let (bufs, next) = &mut *scratch;
        let slot = *next;
        *next += 1;
        if slot >= bufs.len() {
            bufs.push((self.buffer(data, SCRATCH_USAGE), data.len() as u64));
            return bufs[slot].0.clone();
        }
        let (buf, cap) = &mut bufs[slot];
        if data.len() as u64 > *cap {
            *buf = self.buffer(data, SCRATCH_USAGE);
            *cap = data.len() as u64;
        } else {
            self.queue.write_buffer(buf, 0, data);
        }
        buf.clone()
    }

    /// Draw one frame: sky meshes first (camera-centred, no depth), then static meshes, the overlay's "under"
    /// part, then characters, particles and the debug `lines`; then the `overlay`, and present.
    #[allow(clippy::too_many_arguments)] // one frame's independent parts
    pub fn render_with(
        &mut self,
        cam: &Camera,
        sky: &[&StaticMesh],
        statics: &[&StaticMesh],
        // the stage's strips, built once at stage load and cached on the scene (round 25):
        // (the pipeline's base, whether the mesh is one of the sky's, its index in its list)
        strips: &[(usize, bool, usize)],
        // the stage's merged statics, when batching is on (None: every static draws per-mesh)
        batched: Option<&batched_statics::BatchedStatics>,
        models: &[&SkinnedModel],
        particles: Option<&Particles>,
        lines: &[LineVertex],
        mut overlay: Option<&mut dyn Overlay>,
    ) -> Result<RenderStats> {
        let mut stats = RenderStats::default();
        // (round 21: the per-pass draw-call breakdown — what the frame's call count is made of.
        // Stored in `self.last_calls` at the end of the frame and logged with the profiler report.)
        let mut calls = crate::diag::CallBreakdown::default();
        // (a device bisect run: the passes to skip, read once; the profiler, inert unless enabled)
        let tog = self.toggles;
        diag::mark(&mut self.profiler, "prep");
        // (the transient vertex buffers start over each frame)
        if let Ok(mut scratch) = self.scratch.lock() {
            scratch.1 = 0;
        }
        let cam = &self.smooth_camera(cam);
        let proj = cam.projection(self.aspect());
        let view = cam.view();
        let view_proj = proj * view;
        let sky_view_proj = proj * Mat4::from_scale(Vec3::new(1.0, cam.sky_y_scale, 1.0)) * view * cam.sky;
        // (round 23: prep is the slow phase on device — 45.7 ms of a 98.9 ms frame on the
        // 10 fps arcade fight — so it is split here: the sort, the strips list, and the
        // visible cull each get their own span, and the next log names the culprit.)
        diag::mark(&mut self.profiler, "prep-sort");
        // the drum's panels in the order the game's ordering table draws them: far first
        for m in sky {
            self.sort_mesh(m, sky_view_proj, cam.sky_cull);
        }
        // (round 24: the sort-skip hit rate, once a second — the meters are cumulative
        // since the stage loaded, so the rate converges on how often a re-sort repeats
        // its previous inputs exactly. Near 0, skipping is useless and the fix is a
        // cheaper sort; high, skipping works for static-camera scenes.)
        #[cfg(not(target_arch = "wasm32"))]
        {
            let now = std::time::Instant::now();
            if self.sort_skip_log.is_none_or(|t| now.duration_since(t).as_secs() >= 1) {
                self.sort_skip_log = Some(now);
                let (same, changed) = sky.iter().map(|m| m.sort_meter.borrow()).fold((0u64, 0u64), |(s, c), meter| (s + meter.same, c + meter.changed));
                let n = same + changed;
                if n > 0 {
                    log::info!("sort-skip: {same} of {n} sort_mesh calls repeated their inputs exactly ({:.1}% hit rate)", 100.0 * same as f64 / n as f64);
                }
                // (round 26: the order log — how often a sort left the index order unchanged,
                // so the index buffer was not rewritten, and the per-frame sky cost)
                let (kept, rewritten) = sky.iter().fold((0u64, 0u64), |(s, c), m| (s + m.order_same.get(), c + m.order_changed.get()));
                let (tris, bytes) = sky.iter().filter_map(|m| m.sorted.as_ref().map(|(_, t)| (t.len(), u64::from(m.count) * 4))).fold((0usize, 0u64), |(a, b), (t, y)| (a + t, b + y));
                log::info!(
                    "sort-order: {kept} of {} sort_mesh calls left the index order unchanged (write skipped); sky triangles {tris}, index bytes {bytes} per frame, cull-off meshes {}",
                    kept + rewritten,
                    sky.iter().filter(|_| !cam.sky_cull).count()
                );
            }
        }
        // (round 25: the strips list arrives prebuilt — `build_strips` at stage load, cached on
        // the scene — so the frame no longer rebuilds it from 5616 meshes. The mark stays: the
        // profiler's prep-strips phase now reads ~0, which is the point.)
        diag::mark(&mut self.profiler, "prep-strips");
        // (the statics the camera can see, once per frame: the main, strips, floor-shadow and glow
        // passes all test the same bounds through the same floor and view_proj — one off_screen per
        // static per frame instead of one per pass; `no_cull` marks every static visible, so the
        // passes all draw it — the culling A/B)
        diag::mark(&mut self.profiler, "prep-visible");
        if tog.no_cull {
            self.visible.clear();
            self.visible.resize(statics.len(), true);
        } else {
            statics_visible(statics.iter().map(|m| (&m.bounds, m.cells)), cam.floor, view_proj, &mut self.visible);
        }
        // Tekken Tag's shadows: their darkening, when there are some to draw
        let map_shadow = cam.shadow.filter(|s| s.toward.y > 0.01).and_then(|s| s.alpha);
        // (its picture about the fighters, reaching its half size past each, as the PS2's one about each fighter)
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
        let (centre, half) = cam.shadow.and_then(|s| s.around).map_or((cam.target, SHADOW_HALF), |[a, b]| ((a + b) / 2.0, SHADOW_HALF + flat(a - b).length() / 2.0));
        // (Tekken Tag's: in the frame's sRGB bytes, where it has a plain view)
        let gamma = cam.gamma && !self.overlay_format().is_srgb();
        let g = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            sky_view_proj: sky_view_proj.to_cols_array_2d(),
            floor: cam.floor.to_cols_array_2d(),
            hit_colour: cam.hit_light.map_or([0.0; 4], |(c, _)| [c[0], c[1], c[2], 0.0]),
            hit_pos: cam.hit_light.map_or([0.0; 4], |(_, p)| [p.x, p.y, p.z, 1.0]),
            light_dir: cam.light.map_or(DEFAULT_LIGHT, |l| l.toward).normalize().extend(0.0).to_array(),
            floor_clip: cam.floor_clip.unwrap_or([0.0; 4]),
            eye: cam.eye.extend(1.0).to_array(),
            forward: (cam.target - cam.eye).normalize_or_zero().extend(0.0).to_array(),
            cutaway: cam.cutaway.map_or([0.0; 4], |(p, m)| [p[0].x, p[0].y, p[0].z, m]),
            cutaway2: cam.cutaway.map_or([0.0; 4], |(p, _)| [p[1].x, p[1].y, p[1].z, f32::from(u8::from(cam.cutaway_all))]),
            near_cut: [cam.near_cut.unwrap_or(0.0), f32::from(u8::from(cam.near_cut.is_some())), cam.scenery_cut, 0.0],
            key_color: cam.light.map_or([0.0; 4], |l| [l.key.x, l.key.y, l.key.z, if l.more.is_some() { 2.0 } else { 1.0 }]),
            ambient: cam.light.map_or([0.0; 4], |l| l.ambient.extend(0.0).to_array()),
            material: cam.light.map_or([0.0; 4], |l| l.material.extend(0.0).to_array()),
            fill: cam.light.map_or([0.0; 4], |l| l.fill.extend(0.0).to_array()),
            shadow: cam.shadow.filter(|s| s.toward.y > 0.01).map_or([0.0; 4], |s| [s.toward.x / s.toward.y, s.toward.z / s.toward.y, s.floor, 1.0]),
            shadow_map: map_shadow.map_or([0.0; 4], |a| [centre.x, centre.z, 1.0 / half, a]),
            floor_levels: cam.floor_levels.map_or([0.0; 4], |l| l.limits),
            floor_cell: cam.floor_levels.map_or([0.0; 4], |l| [l.half[0], l.half[1], 1.0, l.reach]),
            floor_window: cam.floor_levels.map_or([0.0; 4], |l| [l.window[0], l.window[1], l.cell[0], l.cell[1]]),
            floor_centre: cam.floor_levels.map_or([0.0; 4], |l| [l.centre[0], l.centre[1], proj.y_axis.y / proj.x_axis.x, 0.0]),
            shadow_colour: cam.shadow.map_or([0.0; 4], |s| {
                // sRGB to the frame's linear colour (as it is on its sRGB bytes)
                let lin = |v: f32| {
                    if gamma {
                        v
                    } else if v <= 0.04045 {
                        v / 12.92
                    } else {
                        ((v + 0.055) / 1.055).powf(2.4)
                    }
                };
                [lin(s.colour.x), lin(s.colour.y), lin(s.colour.z), 1.0]
            }),
            lights: cam.light.and_then(|l| l.more).map_or([[0.0; 4]; 4], |[(c1, l1), (c2, l2)]| {
                [l1.normalize_or_zero().extend(0.0).to_array(), c1.extend(0.0).to_array(), l2.normalize_or_zero().extend(0.0).to_array(), c2.extend(0.0).to_array()]
            }),
            sky_eye: cam.sky.inverse().transform_point3(cam.eye).extend(f32::from(u8::from(cam.sky_rows))).to_array(),
            view_x: view.row(0).to_array(),
            view_y: view.row(1).to_array(),
            fog_colour: cam.fog.map_or([0.0; 4], |(c, _)| {
                let lin = |v: f32| {
                    if gamma || v <= 0.04045 {
                        if gamma {
                            v
                        } else {
                            v / 12.92
                        }
                    } else {
                        ((v + 0.055) / 1.055).powf(2.4)
                    }
                };
                [lin(c[0]), lin(c[1]), lin(c[2]), 1.0]
            }),
            gamma: [f32::from(u8::from(gamma)), f32::from(u8::from(cam.sky_scene)), 0.0, 0.0],
            grass_grid: cam.grass.map_or([0.0; 4], |l| [l.first[0], l.first[1], l.cell[0], l.cell[1]]),
            grass_info: cam.grass.map_or([0.0; 4], |l| [l.row as f32, l.rows as f32, l.size, 1.0]),
            grass: cam.grass.map_or([[0.0; 4]; GRASS], |l| l.moves),
            fog_line: cam.fog.map_or([0.0; 4], |(_, l)| [l[0], l[1], 0.0, 1.0]),
            enhance: [f32::from(u8::from(self.settings.soft_shadows)), 0.0, 0.0, 0.0],
            floor_grid: cam.floor_shades.map_or([0.0; 4], |f| [f.centre[0], f.centre[1], f.tile, (self.config.height as f32 * self.settings.scale).round().max(1.0) / 480.0]),
            floor_shades: std::array::from_fn(|i| std::array::from_fn(|k| cam.floor_shades.and_then(|f| f.shades.get(4 * i + k).copied()).map_or(0.0, f32::from))),
        };
        // (round 25: the CPU cell cull, MEASURE-FIRST ONLY — count how many statics it
        // would cull, and log the count with the profiler report, but keep the old
        // behaviour (the mesh stays visible). The window is built from the same vectors
        // the Globals above are built from. The grass pad is per mesh: the lattice's
        // largest vector plus the mesh's own max height — `grass_move` moves a vertex by
        // a lattice vector (at most L) and down by up to its own height (its second term
        // is `y * (1 - h)`, `h` in [0,1]), so L + max(hi.y, 0) bounds it; when there is
        // no grass the pad is exactly 0. `cam.floor` is a pure translation (the app sets
        // it from one, the default is the identity), so the local pad maps 1:1 to world
        // space. The shader's cell-LEVEL drop is not modelled — it only drops more, so
        // ignoring it keeps the count conservative. Runs only while profiling, so the
        // measurement costs nothing when logging is off.)
        if self.profiler.is_some() {
            let grass_lattice = cam.grass.map(|g| g.moves.iter().map(|m| (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt()).fold(0.0, f32::max));
            let win = cell_cull::CellWindow::from_globals(g.floor_cell, g.floor_window, g.floor_centre, 0.0);
            let mut would_cull = 0u32;
            for m in statics {
                let mut w = win;
                w.grass_pad = grass_lattice.map_or(0.0, |l| l + m.bounds[1].y.max(0.0));
                if cell_cull::cell_mesh_off(m.bounds, m.cell_span, &w, cam.floor, view_proj) {
                    would_cull += 1;
                }
            }
            self.last_would_cull = (would_cull, statics.len() as u32);
        }
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));

        diag::mark(&mut self.profiler, "surface");
        let frame = match &self.surface {
            Some(surface) => match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => Some(f),
                wgpu::CurrentSurfaceTexture::Occluded => return Ok(RenderStats { skipped: 1, ..stats }), // window hidden: skip the frame
                other => {
                    log::warn!("surface: {other:?}; reconfiguring");
                    surface.configure(&self.device, &self.config);
                    return Ok(stats);
                }
            },
            None => None,
        };
        let frame_view = match &frame {
            Some(f) => f.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(self.frame_format), ..Default::default() }),
            None => self.offscreen.as_ref().context("no render target")?.create_view(&Default::default()),
        };
        // the 3D (and the HUD under the fighters) into the scene's target at the render scale, or the frame
        let overlay_format = self.overlay_format();
        // (the texture filter: 0 sharp, 1 smooth, 2 filtered)
        let smooth = if self.settings.mipmaps { 2 } else { usize::from(self.settings.smooth_textures) };
        let scene = self.scene_target(if gamma { overlay_format } else { self.frame_format }).map(|t| {
            let ov = wgpu::TextureViewDescriptor { format: Some(overlay_format), ..Default::default() };
            (t.colour.create_view(&Default::default()), t.colour.create_view(&ov), t.depth.clone(), t.size)
        });
        // the frame before, wanted by a mesh: what the 3D is drawn in, its 4:3 middle (the original's picture) copied
        // after it
        let source = match (&self.scene, &frame) {
            (Some(t), _) if scene.is_some() => Some(t.colour.clone()),
            (_, Some(f)) => self.config.usage.contains(wgpu::TextureUsages::COPY_SRC).then(|| f.texture.clone()),
            (_, None) => self.offscreen.clone(),
        }
        .filter(|_| sky.iter().any(|m| m.blend == 5));
        let rect = source.as_ref().map(|s| {
            let (w, h) = (s.width(), s.height());
            let (cw, ch) = if w * 3 > h * 4 { (h * 4 / 3, h) } else { (w, w * 3 / 4) };
            (wgpu::Origin3d { x: (w - cw) / 2, y: (h - ch) / 2, z: 0 }, wgpu::Extent3d { width: cw.max(1), height: ch.max(1), depth_or_array_layers: 1 })
        });
        if let (Some(s), Some((_, size))) = (&source, rect) {
            if self.previous.as_ref().is_none_or(|p| p.0.size() != size || p.0.format() != s.format()) {
                let (format, srgb) = (s.format(), s.format().add_srgb_suffix());
                let views = [srgb];
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("previous frame"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: if srgb != format { &views } else { &[] },
                });
                // (sampled through its sRGB view: its bytes are the frame's)
                let group = self.bind(&texture.create_view(&wgpu::TextureViewDescriptor { format: Some(srgb), ..Default::default() }), &self.sampler);
                self.previous = Some((texture, group));
            }
        }
        // anti-aliased: the passes draw into the samples, resolved into the scene's target
        let msaa = self.scene.as_ref().and_then(|t| t.msaa.as_ref().map(|m| (m.2.clone(), m.3.clone(), t.reload[usize::from(gamma)].clone())));
        // the glow's pipelines and targets, wanted with something added to glow
        let glows = !tog.glow
            && self.settings.glow
            && (particles.is_some_and(|p| !p.additive.is_empty() || !p.soft_add.is_empty() || !p.flat_add.is_empty() || p.sheets.iter().any(|s| !s.2.is_empty()))
                || statics.iter().chain(sky).any(|m| m.blend == 1 && !m.flat));
        if glows {
            let size = scene.as_ref().map_or([self.config.width, self.config.height], |s| s.3).map(|d| (d / 2).max(1));
            self.glow_target(size);
        }
        let pipes = &self.pipes[usize::from(gamma)];
        let view_tex = match &scene {
            Some(s) if gamma => s.1.clone(),
            Some(s) => s.0.clone(),
            None if gamma => {
                let desc = wgpu::TextureViewDescriptor { format: Some(overlay_format), ..Default::default() };
                match &frame {
                    Some(f) => f.texture.create_view(&desc),
                    None => self.offscreen.as_ref().context("no render target")?.create_view(&desc),
                }
            }
            None => frame_view.clone(),
        };
        let depth_view = scene.as_ref().map_or_else(|| self.depth.clone(), |s| s.2.clone());
        let (resolved, view_tex, depth_view) = match &msaa {
            Some((c, d, _)) => (Some(view_tex), c.clone(), d.clone()),
            None => (None, view_tex, depth_view),
        };
        let line_buf = (!lines.is_empty()).then(|| self.stage(bytemuck::cast_slice(lines)));
        let blobs = std::mem::take(&mut self.blobs);
        let blob_buf = (!blobs.is_empty()).then(|| (self.stage(bytemuck::cast_slice(&blobs)), blobs.len() as u32));
        let flat_bufs: Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)> = particles
            .map(|p| {
                [(&pipes.particle_alpha, p.flat_alpha), (&pipes.particle_add, p.flat_add)]
                    .into_iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(pipe, v)| (pipe, self.stage(bytemuck::cast_slice(v)), v.len() as u32))
                    .collect()
            })
            .unwrap_or_default();
        let bufs = |list: Vec<(&'static str, &[StaticVertex])>| -> Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)> {
            let pipe = |k: &str| match k {
                "alpha" => &pipes.particle_alpha,
                "add" => &pipes.particle_add,
                "soft_alpha" => &pipes.soft_alpha,
                _ => &pipes.soft_add,
            };
            list.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (pipe(k), self.stage(bytemuck::cast_slice(v)), v.len() as u32)).collect()
        };
        // the atlas's, then each sheet's
        let particle_bufs: Vec<(&Texture, Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)>)> = particles
            .map(|p| {
                let mut out = vec![(p.texture, bufs(vec![("alpha", p.alpha), ("add", p.additive), ("soft_alpha", p.soft_alpha), ("soft_add", p.soft_add)]))];
                out.extend(p.sheets.iter().map(|(t, a, b)| (&**t, bufs(vec![("soft_alpha", a), ("soft_add", b)]))));
                out
            })
            .unwrap_or_default();
        // (hoisted out of the closure below, so it captures only `offscreen`: a whole-`self` borrow here would
        // clash with the profiler marks further down)
        let overlay_format = self.overlay_format();
        let overlay_view = || -> Result<wgpu::TextureView> {
            let desc = wgpu::TextureViewDescriptor { format: Some(overlay_format), ..Default::default() };
            Ok(match &frame {
                Some(f) => f.texture.create_view(&desc),
                None => self.offscreen.as_ref().context("no render target")?.create_view(&desc),
            })
        };
        let mut enc = self.device.create_command_encoder(&Default::default());
        // the stage's fill (sRGB) in the frame's linear colour, else the default
        let fill = cam.background.map_or(self.clear, |c| {
            let lin = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let byte = |v: u8| v as f64 / 255.0;
            if gamma {
                return wgpu::Color { r: byte(c[0]), g: byte(c[1]), b: byte(c[2]), a: 1.0 };
            }
            wgpu::Color { r: lin(c[0]), g: lin(c[1]), b: lin(c[2]), a: 1.0 }
        });
        let pass_desc = |label, clear: bool| {
            let colour = if clear { wgpu::LoadOp::Clear(fill) } else { wgpu::LoadOp::Load };
            let depth = if clear { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load };
            (label, colour, depth)
        };
        let begin = |enc: &mut wgpu::CommandEncoder, (label, colour, depth): (&'static str, wgpu::LoadOp<wgpu::Color>, wgpu::LoadOp<f32>)| {
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: colour, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations { load: depth, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime()
        };
        // the samples resolved into the scene's target
        let resolve = |enc: &mut wgpu::CommandEncoder| {
            let Some(target) = &resolved else { return };
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: Some(target),
                    // (round 14: the MSAA surface is never read after the resolve — the next
                    // frame clears it, and the glow add and blit read the resolved target —
                    // so its contents are discarded, not stored)
                    ops: pass_ops::load_color_discard(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        };
        // (a drum drawn first is no model over the floor: a wall, a drum around the camera)
        let sky_depth = cam.sky_depth && !cam.sky_first;
        // (the frame's visibility, read by every pass below: a shared borrow of one field — the
        // passes only read it, and the last read is the glow colour pass, so the borrow ends
        // before `capture_next` is written at the end of the frame)
        let visible = &self.visible;
        diag::mark(&mut self.profiler, "stage");
        {
            let mut pass = begin(&mut enc, pass_desc("stage", true));
            pass.set_bind_group(0, &self.globals_group, &[]);
            // the 2D pictures behind everything, their 4:3 picture's x brought to the window's
            let squeeze = (4.0 / 3.0) / self.aspect();
            for (texture, vertices) in &self.backdrop {
                let vertices: Vec<StaticVertex> = vertices.iter().map(|v| StaticVertex { pos: [v.pos[0] * squeeze, v.pos[1], 0.0], ..*v }).collect();
                let vbuf = self.stage(bytemuck::cast_slice(&vertices));
                pass.set_pipeline(&pipes.backdrop_pipeline);
                pass.set_bind_group(1, texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.draw(0..vertices.len() as u32, 0..1);
                stats.draw_calls += 1;
            }
            pass.set_pipeline(&pipes.sky_pipeline);
            let mut binder = SpinBinder::new();
            for m in sky.iter().filter(|m| m.first) {
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                let g = self.spin_group(m);
                if binder.needs(g) {
                    pass.set_bind_group(2, g, &[]);
                }
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
            // the drum goes after the floor without depth (the game's OT 1010 vs 1021), or first on the stage
            // stages.json names; a model with depth after the floor, against its depth
            let drum = if sky_depth { &pipes.sky_depth_pipeline } else { &pipes.sky_pipeline };
            let order = if cam.sky_first { [(drum, sky), (&pipes.static_pipeline, statics)] } else { [(&pipes.static_pipeline, statics), (drum, sky)] };
            let mut binder = SpinBinder::new();
            for (pipeline, meshes) in order {
                // (the grass's full texels: a sky mesh's cut as the drum's)
                let full = if std::ptr::eq(pipeline, &pipes.static_pipeline) { &pipes.static_z_pipeline } else { pipeline };
                // (a stage mesh the camera cannot see is not drawn: its bounds through the floor — never a
                // floor-cell mesh, whose vertices the shader moves by whole windows, and never the drum's
                // meshes, which are placed by the sky, not the floor)
                let is_statics = std::ptr::eq(pipeline, &pipes.static_pipeline);
                for (blend, pipeline) in [(0, pipeline), (5, pipeline), (4, full)] {
                    pass.set_pipeline(pipeline);
                    binder.reset();
                    // (batched statics: one draw per batch, right after the bucket's pipeline is
                    // set — the batch's shader is the bucket's (opaque for 0, cut-out for 4), its
                    // texture group is the batch's; the per-mesh loop below skips batched meshes.
                    // Blend 5 stays per-mesh: its group is the previous draw's, not a texture's.
                    // `tog.statics` skips the whole stage, batches included)
                    if is_statics && matches!(blend, 0 | 4) && !tog.statics {
                        if let Some(bs) = batched {
                            // (round 20: the layout split — the static pipeline's layout is the
                            // two-group one now, so no group-2 binding is passed)
                            let c = bs.draw(&mut pass, blend, view_proj, !tog.no_cull, None, |t| t.group(smooth));
                            stats.draw_calls += c.drawn;
                            calls.main_batches += c.drawn;
                        }
                    }
                    for (_, m) in meshes.iter().enumerate().filter(|(i, m)| m.blend == blend && !m.late && !m.first && !m.batched && (!tog.statics || !is_statics) && (!is_statics || visible[*i])) {
                        // (sky meshes are never culled, so the `visible` index is only ever read for
                        // a static — the `!is_statics` short-circuit keeps it from touching the bitset
                        // for a sky index)
                        let group = match (m.blend, &self.previous) {
                            (5, Some(p)) => &p.1,
                            (5, None) => continue,
                            _ => m.texture.group(smooth),
                        };
                        pass.set_bind_group(1, group, &[]);
                        // (a sky mesh's turn: its own matrix, or the identity when it never moves)
                        if !is_statics {
                            let g = self.spin_group(m);
                            if binder.needs(g) {
                                pass.set_bind_group(2, g, &[]);
                            }
                        }
                        pass.set_vertex_buffer(0, m.vbuf.slice(..));
                        pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.count, 0, 0..1);
                        stats.draw_calls += 1;
                        calls.main_meshes += 1;
                        stats.triangles += m.count / 3;
                    }
                }
            }
        }
        // the stage's added, multiplying and blended strips (Tekken Tag's), over the stage it lights, shades or fades
        // (the grass's blended texels after the floor's strips: the PS2 draws every cell's ground, its overlay and its
        // painted shadow (ALPHA 0x89) before any cell's grass)
        diag::mark(&mut self.profiler, "strips");
        if !tog.strips && !strips.is_empty() {
            // (round 26, DeepSeek reply #2: the strip-cell-cull probe, MEASURE-FIRST ONLY — count
            // how many static strips the CPU cell cull would drop, and log the count, but keep the
            // old behaviour (`STRIP_CELL_CULL` is false, so nothing is skipped). The window is
            // built from the same Globals vectors as the round-25 would-cull count, and the grass
            // pad is per mesh like that count (lattice + the mesh's own max height) — a pad of 0
            // would over-count grass strips whose displaced vertices are still on screen. Enable
            // only after the device log shows a material count.)
            let cell_window = cell_cull::CellWindow::from_globals(g.floor_cell, g.floor_window, g.floor_centre, 0.0);
            let grass_lattice = cam.grass.map(|gr| gr.moves.iter().map(|mv| (mv[0] * mv[0] + mv[1] * mv[1] + mv[2] * mv[2]).sqrt()).fold(0.0, f32::max));
            let mut strip_cull_probe = (0usize, 0usize); // (would_cull, static_strips)
            let mut pass = begin(&mut enc, ("stage strips", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
            pass.set_bind_group(0, &self.globals_group, &[]);
            // (round 14: the strips repeat pipelines — a stage_blends entry is shared by
            // every strip of one blend — so the pipeline is set only when it changes.
            // The groups are still set raw every strip, so the state's group cache is
            // never consulted; only its pipeline cache is used.)
            let mut state = crate::draw_state::DrawState::default();
            for &(base, is_sky, i) in strips.iter() {
                let m = if is_sky { &sky[i] } else { &statics[i] };
                // (a stage strip the camera cannot see is not drawn either: base 0 is the stage's meshes,
                // and `visible[i]` is that mesh's bit — base 0 is always a static, so `i` is its index)
                if base == 0 && !visible[i] {
                    continue;
                }
                // (round 26, DeepSeek reply #2: the probe — `visible[i]` only guards statics
                // (base == 0), so the count below is the static strips only; sky blend-4 strips
                // are skipped by the pipeline match below and are never passed here.)
                if base == 0 {
                    strip_cull_probe.1 += 1;
                    let mut w = cell_window;
                    w.grass_pad = grass_lattice.map_or(0.0, |l| l + m.bounds[1].y.max(0.0));
                    if strip_cell_culled(m, &w, cam.floor, view_proj) {
                        strip_cull_probe.0 += 1;
                        if STRIP_CELL_CULL {
                            continue;
                        }
                    }
                }
                let opaque = if sky_depth { &pipes.sky_depth_pipeline } else { &pipes.sky_pipeline };
                let pipeline = match (base, m.blend) {
                    (usize::MAX, _) => Some(opaque),
                    // the grass's other texels (a sky mesh's were cut with the drum)
                    (0, 4) => Some(&pipes.static_fringe_pipeline),
                    (_, 4) => None,
                    _ => pipes.stage_blends.get(base + usize::from(m.blend) - 1),
                };
                let Some(pipeline) = pipeline else { continue };
                state.pipeline(&mut pass, pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                // (a sky strip's turn: its own matrix, or the identity when it never moves)
                if is_sky {
                    pass.set_bind_group(2, self.spin_group(m), &[]);
                }
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                calls.strips += 1;
                stats.triangles += m.count / 3;
            }
            // (round 26, DeepSeek reply #2: the probe line — logged at info level, because the
            // Android tee logger's max level is Info (`app/src/filelog.rs:81`) and a debug line
            // would be filtered out and invisible on device. Only when at least one static
            // strip would be culled, so a silent log means the count is zero.)
            if strip_cull_probe.0 > 0 {
                log::info!("strip-cell-cull: {} of {} static strips would be culled", strip_cull_probe.0, strip_cull_probe.1);
            }
        }
        // the characters' opaque primitives, then their blended layers
        let draw_skinned = |pass: &mut wgpu::RenderPass<'static>, models: &[&SkinnedModel], stats: &mut RenderStats, calls: &mut crate::diag::CallBreakdown| {
            pass.set_pipeline(&pipes.skinned_pipeline);
            for m in models {
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_bind_group(2, &m.bones_group, &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.blend_from, 0, 0..1);
                stats.draw_calls += 1;
                calls.fighters += 1;
                stats.triangles += m.count / 3;
            }
            // (Law's satin: the environment-mapped opaque layer, multiplied by the next one's alpha, the third added)
            for (k, pipe) in pipes.skinned_blend_pipelines.iter().enumerate() {
                pass.set_pipeline(pipe);
                for m in models {
                    let range = [m.blend_from, m.layers[0], m.layers[1], m.count];
                    let (Some(&from), Some(&to)) = (range.get(k / 2), range.get(k / 2 + 1)) else { continue };
                    if from >= to {
                        continue;
                    }
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_bind_group(2, &m.bones_group, &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(from..to, 0, 0..1);
                    stats.draw_calls += 1;
                    calls.fighters += 1;
                }
            }
        };
        let (early, front): (Vec<&SkinnedModel>, Vec<&SkinnedModel>) = models.iter().partition(|m| m.early.load(std::sync::atomic::Ordering::Relaxed));
        diag::mark(&mut self.profiler, "characters");
        if !tog.fighters && !early.is_empty() {
            let mut pass = begin(&mut enc, ("early models", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
            pass.set_bind_group(0, &self.globals_group, &[]);
            draw_skinned(&mut pass, &early, &mut stats, &mut calls);
        }
        // the 2D drawn behind the fighters, then the fighters over it
        if let Some(o) = overlay.as_deref_mut() {
            resolve(&mut enc);
            match &scene {
                Some((_, ov, _, size)) => o.draw_under(&self.device, &self.queue, &mut enc, ov, *size, size[0] as f32 / self.config.width as f32),
                None => o.draw_under(&self.device, &self.queue, &mut enc, &overlay_view()?, [self.config.width, self.config.height], 1.0),
            }
            if let Some((_, _, group)) = &msaa {
                let mut pass = begin(&mut enc, ("reload", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
                pass.set_pipeline(&pipes.reload);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        diag::mark(&mut self.profiler, "shadow_picture");
        if !tog.shadow_picture && map_shadow.is_some() {
            let view = self.shadow_map.create_view(&Default::default());
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_group, &[]);
            // (four fighters at most: the tag brawl's)
            for (m, pipeline) in models.iter().filter(|m| m.shadow.is_some()).zip(&self.shadow_map_pipelines) {
                let Some((vbuf, ibuf, count)) = &m.shadow else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_bind_group(2, &m.bones_group, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..*count, 0, 0..1);
                stats.draw_calls += 1;
            }
        }
        {
            let mut pass = begin(&mut enc, pass_desc("characters", false));
            pass.set_bind_group(0, &self.globals_group, &[]);
            // the shadows first, on the floor under the fighters (Tekken Tag's after them, below)
            if !tog.fighters && map_shadow.is_none() && cam.shadow.is_some_and(|s| s.toward.y > 0.01) {
                pass.set_pipeline(&pipes.shadow_pipeline);
                for m in models {
                    let Some((vbuf, ibuf, count)) = &m.shadow else { continue };
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_bind_group(2, &m.bones_group, &[]);
                    pass.set_vertex_buffer(0, vbuf.slice(..));
                    pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*count, 0, 0..1);
                    stats.draw_calls += 1;
                }
            }
            if let (Some((buf, n)), Some(white)) = (&blob_buf, self.white.as_ref()) {
                pass.set_pipeline(&pipes.blob_pipeline);
                pass.set_bind_group(1, &white.bind_group, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*n, 0..1);
                stats.draw_calls += 1;
            }
            if !tog.fighters {
                draw_skinned(&mut pass, &front, &mut stats, &mut calls);
            }
            // Tekken Tag's: the floor darkened under the shadow picture, after the fighters: its depth, a hair nearer
            // than the floor's, would hide their feet where they meet it
            if !tog.floor_shadow && map_shadow.is_some() {
                pass.set_pipeline(&pipes.floor_shadow_pipeline);
                // (round 20: the cull's per-frame part, worked out once — the old call
                // recomputed the light basis and allocated a Vec per mesh)
                let shadow_cull = ShadowPictureCull::new(cam.floor, g.shadow, g.shadow_map);
                pass.set_bind_group(1, &self.shadow_map_group, &[]);
                // (round 14: the batched statics replace their per-mesh floor-shadow draws
                // too — the loop's keep test is exactly `!shadow_cull.off(...) &&
                // visible[i]`, a pure cull on the mesh bounds (verified: the body uses
                // nothing else of the mesh), so the same test on the batch bounds is a
                // superset. No texture group here: group 1 is the shadow map, and the
                // pipeline's two-group layout declares no group 2 (round 20), so the bones
                // group the skinned draws left there cannot touch it. The loop draws every
                // blend, so both batchable blends (0 and 4) are covered. It does not honour
                // tog.statics — pre-existing; the batched draw mirrors it.)
                if let Some(bs) = batched {
                    let c = bs.draw_with(&mut pass, |b| b == 0 || b == 4, |b| !shadow_cull.off(b.bounds) && (tog.no_cull || !off_screen(b.bounds, Mat4::IDENTITY, view_proj)), None);
                    stats.draw_calls += c.drawn;
                    calls.floor_shadow_batches += c.drawn;
                }
                // (a mesh wholly off the picture would only be multiplied by 1: #418, 5616 meshes on stage 0;
                // and one the camera cannot see darkens nothing on screen — its `visible` bit)
                for (_, m) in statics.iter().enumerate().filter(|(i, m)| !m.batched && !shadow_cull.off(m.bounds) && visible[*i]) {
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
                    calls.floor_shadow_meshes += 1;
                }
            }
            if let (false, Some(white)) = (flat_bufs.is_empty(), self.white.as_ref()) {
                pass.set_bind_group(1, &white.bind_group, &[]);
                for (pipe, buf, n) in &flat_bufs {
                    pass.set_pipeline(pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..*n, 0..1);
                    stats.draw_calls += 1;
                    stats.triangles += n / 3;
                }
            }
            for (texture, bufs) in &particle_bufs {
                pass.set_bind_group(1, &texture.bind_group, &[]);
                for (pipe, buf, n) in bufs {
                    pass.set_pipeline(pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..*n, 0..1);
                    stats.draw_calls += 1;
                    stats.triangles += n / 3;
                }
            }
            if let (Some(c), Some(white)) = (self.negative, self.white.as_ref()) {
                let v = |x: f32, y: f32| StaticVertex { pos: [x, y, 0.0], uv: [0.0; 2], color: [c[0], c[1], c[2], 1.0], cell: [0.0; 4], normal: [0.0; 4] };
                let vbuf = self.stage(bytemuck::cast_slice(&[v(-1.0, -1.0), v(3.0, -1.0), v(-1.0, 3.0)]));
                pass.set_pipeline(&pipes.negative_pipeline);
                pass.set_bind_group(1, &white.bind_group, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            if let Some(buf) = &line_buf {
                pass.set_pipeline(&pipes.line_pipeline);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..lines.len() as u32, 0..1);
                stats.draw_calls += 1;
                stats.lines = lines.len() as u32 / 2;
            }
        }
        resolve(&mut enc);
        // the glow: the added lights drawn again into its picture at half size (behind the stage and the fighters,
        // drawn first), blurred, added to the scene
        diag::mark(&mut self.profiler, "glow");
        if let (true, Some(gp), Some(gl)) = (glows, self.glow_pipes.as_ref(), self.glow.as_ref()) {
            // (round 14: the glow passes share one `target` closure, but their attachments
            // have different lifetimes — the depth pass's colour is cleared again before
            // anything reads it, and the colour pass's depth is never read after it — so
            // the caller passes full ops, and the provably-dead stores are Discard)
            let target = |enc: &mut wgpu::CommandEncoder, label, view: &wgpu::TextureView, depth: Option<wgpu::Operations<f32>>, colour: wgpu::Operations<wgpu::Color>| {
                enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: colour })],
                    depth_stencil_attachment: depth.map(|ops| wgpu::RenderPassDepthStencilAttachment { view: &gl.depth, depth_ops: Some(ops), stencil_ops: None }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime()
            };
            {
                // (the depth pass's colour is discarded: the colour pass clears the same
                // view first, so nothing ever reads it. Its depth is stored: the colour
                // pass Loads it for the glow fragments' depth test.)
                let mut pass = target(&mut enc, "glow depth", &gl.views[0], Some(pass_ops::clear_depth_store()), pass_ops::clear_color_discard(wgpu::Color::BLACK));
                pass.set_bind_group(0, &self.globals_group, &[]);
                pass.set_pipeline(&gp.static_pipeline);
                // (a mesh the camera cannot see writes depth no on-screen glow fragment tests
                // against: its triangles cover no on-screen pixel, and the blur after the colour
                // pass does no depth test — so the depth pass culls like the main pass, floor-cell
                // meshes exempt as there, whose vertices the shader moves by whole windows)
                // (round 14: the batched statics replace their per-mesh glow-depth draws too —
                // the same `visible` keep test, on the batch bounds. The pipeline's two-group
                // layout declares no group 2 (round 20), so draw_with need not bind one.)
                // (round 21: the batched glow-depth draws never counted in `stats.draw_calls`
                // (pre-existing — the glow passes don't increment it), but the breakdown counts
                // them, so an engaged batcher does not make `glow` read 0.)
                if let Some(bs) = batched {
                    calls.glow += bs.draw_with(&mut pass, |b| b == 0 || b == 4, |b| tog.no_cull || !off_screen(b.bounds, Mat4::IDENTITY, view_proj), Some(&|t: &Texture| t.group(smooth))).drawn;
                }
                for (_, m) in statics.iter().enumerate().filter(|(i, m)| !m.batched && matches!(m.blend, 0 | 4) && visible[*i]) {
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    calls.glow += 1;
                }
                pass.set_pipeline(&gp.skinned_pipeline);
                for m in models {
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_bind_group(2, &m.bones_group, &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.blend_from, 0, 0..1);
                    calls.glow += 1;
                }
            }
            {
                // (the colour pass's depth is discarded: the blur and the add have no depth
                // attachment, so nothing reads it after this pass. Its colour is stored:
                // the blur reads it.)
                let mut pass = target(&mut enc, "glow", &gl.views[0], Some(pass_ops::load_depth_discard()), pass_ops::clear_color_store(wgpu::Color::BLACK));
                pass.set_bind_group(0, &self.globals_group, &[]);
                // (round 20: the layout split — the colour pass's statics draw under `gp.stage_blends`,
                // the `vs_static` ones on the two-group layout and the sky ones on the three-group
                // one; a sky item binds its own spin group at index 2, the particles after them
                // draw on two-group pipelines and need none)
                // (round 14: the colour pass draws every blend-1 static first (base 0), then
                // every blend-1 sky mesh (base 3) — two pipelines, stage_blends[0] and
                // stage_blends[3] — so all but two set_pipeline calls are repeats. The groups
                // are still set raw every mesh, so only the pipeline cache is used.)
                let mut state = crate::draw_state::DrawState::default();
                for (base, m) in
                    statics.iter().enumerate().filter(|(i, m)| m.blend == 1 && !m.flat && visible[*i]).map(|(_, m)| (0, *m)).chain(sky.iter().filter(|m| m.blend == 1 && !m.flat).map(|m| (3, *m)))
                {
                    // (a blend-1 mesh the camera cannot see draws no fragment for the blur to
                    // spread — vs_static moves no vertex past its bounds — so the colour pass
                    // culls its statics like the main pass, by the same `visible` bit; sky meshes
                    // stay exempt, as there, since vs_sky turns them about a pivot past their
                    // static bounds)
                    let Some(pipeline) = gp.stage_blends.get(base) else { continue };
                    state.pipeline(&mut pass, pipeline);
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    // (a sky strip's turn in the glow, as in the stage strips)
                    if base == 3 {
                        pass.set_bind_group(2, self.spin_group(m), &[]);
                    }
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    calls.glow += 1;
                }
                // (the particles' added kinds, in the glow's pipelines)
                let added = |pipe: &wgpu::RenderPipeline| [(&pipes.particle_add, &gp.particle_add), (&pipes.soft_add, &gp.soft_add)].into_iter().find(|(p, _)| std::ptr::eq(*p, pipe)).map(|(_, g)| g);
                if let Some(white) = self.white.as_ref() {
                    pass.set_bind_group(1, &white.bind_group, &[]);
                    for (pipe, buf, n) in &flat_bufs {
                        let Some(g) = added(pipe) else { continue };
                        pass.set_pipeline(g);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..*n, 0..1);
                        calls.glow += 1;
                    }
                }
                for (texture, bufs) in &particle_bufs {
                    pass.set_bind_group(1, &texture.bind_group, &[]);
                    for (pipe, buf, n) in bufs {
                        let Some(g) = added(pipe) else { continue };
                        pass.set_pipeline(g);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..*n, 0..1);
                        calls.glow += 1;
                    }
                }
            }
            for (k, pipeline) in self.glow_blur.iter().enumerate() {
                let mut pass = target(&mut enc, "glow blur", &gl.views[1 - k], None, pass_ops::clear_color_store(wgpu::Color::BLACK));
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &gl.groups[k], &[]);
                pass.draw(0..3, 0..1);
            }
            let mut pass = target(&mut enc, "glow add", resolved.as_ref().unwrap_or(&view_tex), None, pass_ops::load_color_store());
            pass.set_pipeline(&self.glow_add[usize::from(gamma)]);
            pass.set_bind_group(0, &gl.groups[0], &[]);
            pass.draw(0..3, 0..1);
        }
        if let (Some(s), Some((at, size)), Some(p)) = (&source, rect, &self.previous) {
            enc.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo { texture: s, mip_level: 0, origin: at, aspect: Default::default() },
                wgpu::TexelCopyTextureInfo { texture: &p.0, mip_level: 0, origin: Default::default(), aspect: Default::default() },
                size,
            );
        }
        // the scene to the window
        diag::mark(&mut self.profiler, "blit");
        if let (Some(t), Some(_)) = (self.scene.as_ref(), &scene) {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(self.clear), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(0, &t.group, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(o) = overlay {
            o.draw(&self.device, &self.queue, &mut enc, &overlay_view()?, [self.config.width, self.config.height]);
        }
        let readback = match (&frame, self.capture_next) {
            (Some(f), true) if self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) => Some(self.copy_out(&mut enc, &f.texture)),
            (Some(_), true) => {
                self.captured = Some(Err(anyhow::anyhow!("this window's frames cannot be read back")));
                None
            }
            _ => None,
        };
        self.capture_next = false;
        diag::mark(&mut self.profiler, "submit");
        self.queue.submit([enc.finish()]);
        // (shown before the readback: a failed capture does not drop the frame)
        if let Some(f) = frame {
            self.queue.present(f);
        }
        // (a device bisect run: the per-phase timings, every 60 frames by default; the
        // per-pass call breakdown alongside it, so a frame's call count is explained)
        self.last_calls = calls;
        if let Some(report) = diag::end_frame(&mut self.profiler) {
            log::info!("frame profile:\n{report}");
            log::info!("{}", self.last_calls.summary(stats.draw_calls));
            let (culled, total) = self.last_would_cull;
            log::info!("would cull {culled} of {total} statics (cell cull, measure only — the cull is not enabled)");
        }
        if let Some((buf, padded)) = readback {
            self.captured = Some(self.read_back(&buf, padded));
        }
        Ok(stats)
    }

    /// Queue a copy of `tex` into a mappable buffer (rows padded to 256 bytes).
    fn copy_out(&self, enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture) -> (wgpu::Buffer, u32) {
        let (w, h) = (self.config.width, self.config.height);
        let padded = (4 * w).div_ceil(256) * 256; // rows must be 256-byte aligned for copies
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: Default::default(), aspect: Default::default() },
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        (buf, padded)
    }

    /// Map a buffer from [`Renderer::copy_out`] and unpack it to RGBA8 (BGRA surfaces are swizzled).
    fn read_back(&self, buf: &wgpu::Buffer, padded: u32) -> Result<Image> {
        let (w, h) = (self.config.width, self.config.height);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let data = slice.get_mapped_range().map_err(|e| anyhow::anyhow!("map: {e:?}"))?;
        let mut rgba = Vec::with_capacity((4 * w * h) as usize);
        for row in 0..h as usize {
            rgba.extend_from_slice(&data[row * padded as usize..row * padded as usize + 4 * w as usize]);
        }
        if matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
            for px in rgba.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Ok(Image { width: w, height: h, rgba })
    }

    /// Read back the last offscreen frame as tightly packed RGBA8 (headless mode, or after an
    /// offscreen render on a windowed renderer — the batch A/B's capture. A window frame is
    /// never read back this way: after a normal window frame, this still holds the last
    /// offscreen render, not the window's frame).
    pub fn capture(&self) -> Result<Image> {
        let tex = self.offscreen.as_ref().context("capture needs a headless renderer")?;
        let mut enc = self.device.create_command_encoder(&Default::default());
        let (buf, padded) = self.copy_out(&mut enc, tex);
        self.queue.submit([enc.finish()]);
        self.read_back(&buf, padded)
    }
}

/// The next mip level of RGBA8 texels (None: fewer texels than `w` x `h`): each texel the four above it, their
/// colours weighted by their alpha (a cut-out's transparent texels do not darken its edges), the alpha averaged.
fn halve(w: u32, h: u32, px: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for (i, o) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % nw, i as u32 / nw);
        let (mut c, mut a, mut k) = ([0u32; 3], 0u32, 0u32);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let at = (((2 * y + dy).min(h - 1) * w + (2 * x + dx).min(w - 1)) * 4) as usize;
            let t = px.get(at..at + 4)?;
            // (+1: a block all transparent keeps its colours' average)
            let weight = u32::from(t[3]) + 1;
            (a, k) = (a + u32::from(t[3]), k + weight);
            for (c, t) in c.iter_mut().zip(t) {
                *c += u32::from(*t) * weight;
            }
        }
        for (o, c) in o.iter_mut().zip(c) {
            *o = (c / k) as u8;
        }
        o[3] = (a / 4) as u8;
    }
    Some((nw, nh, out))
}

/// Tekken Tag's shadow picture of `side` texels a side, and its bind group.
fn shadow_picture(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, side: u32) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow picture"),
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
    });
    (texture, group)
}

fn make_offscreen(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen"),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &config.view_formats,
    })
}

fn make_depth(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

pub mod batched_statics;
pub mod cell_cull;
pub mod diag;
pub mod draw_state;
pub mod pass_ops;
pub mod sort_cache;
pub mod sort_order;
pub mod static_batch;
pub mod vertex_stats;
pub mod watchdog;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod test_gpu;

#[cfg(test)]
mod tests {
    use super::*;

    /// Law-A's floor light (an added plane 360 m wide) is level, its lanterns' glow (51 m high) not: only those glow.
    #[test]
    fn the_floor_shadow_skips_only_meshes_off_its_picture() {
        // (light straight down, the picture 2.9 m about the origin: its half size's inverse)
        let (shadow, map) = ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0 / 2.9, 0.5]);
        let off = |lo: [f32; 3], hi: [f32; 3]| super::off_shadow_picture([Vec3::from(lo), Vec3::from(hi)], Mat4::IDENTITY, shadow, map);
        assert!(!off([-10.0, 0.0, -10.0], [10.0, 0.0, 10.0]), "the floor under the fighters");
        assert!(!off([2.5, 0.0, 2.5], [4.0, 3.0, 4.0]), "across the picture's corner");
        assert!(off([4.0, 0.0, -1.0], [6.0, 5.0, 1.0]), "a wall past its edge");
        assert!(off([-1.0, 0.0, -9.0], [1.0, 0.0, -4.0]), "the floor behind");
        // (the picture moved with the fighters)
        assert!(!super::off_shadow_picture([Vec3::new(4.0, 0.0, -1.0), Vec3::new(6.0, 5.0, 1.0)], Mat4::IDENTITY, shadow, [5.0, 0.0, 1.0 / 2.9, 0.5]));
    }

    /// `ShadowPictureCull` agrees with the reference `off_shadow_picture` on 2000 random
    /// cases — the light basis precomputed once, the corners checked one at a time with an
    /// early exit, and no allocation per mesh. (Round 20, from Claude's code reply #5.)
    #[test]
    fn shadow_picture_cull_matches_the_reference() {
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (s >> 40) as f32 / (1u64 << 24) as f32 // 0..1
        };
        let mut culled = 0;
        for _ in 0..2000 {
            let shadow = [next() * 2.0 - 1.0, next() * 2.0 - 1.0, next() * 10.0, 0.0];
            let shadow_map = [next() * 20.0 - 10.0, next() * 20.0 - 10.0, 0.01 + next() * 0.2, 0.0];
            let floor = Mat4::from_translation(Vec3::new(next() * 10.0, 0.0, next() * 10.0)) * Mat4::from_rotation_y(next() * std::f32::consts::TAU);
            let c = Vec3::new(next() * 100.0 - 50.0, next() * 20.0, next() * 100.0 - 50.0);
            let h = Vec3::new(next() * 10.0, next() * 10.0, next() * 10.0);
            let bounds = [c - h, c + h];
            let want = super::off_shadow_picture(bounds, floor, shadow, shadow_map);
            assert_eq!(want, super::ShadowPictureCull::new(floor, shadow, shadow_map).off(bounds));
            culled += usize::from(want);
        }
        assert!(culled > 0 && culled < 2000, "the random cases must hit both outcomes ({culled} culled)");
    }

    /// A mesh the camera cannot see is off the screen: wholly behind it, past one edge, nearer than the
    /// near plane, or past the far one — but one straddling the camera's plane or an edge is kept.
    #[test]
    fn a_mesh_off_the_screen_is_culled() {
        let cam = Camera::new(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 0.0), 0.8);
        let view_proj = cam.projection(1.0) * cam.view();
        let off = |lo: [f32; 3], hi: [f32; 3]| super::off_screen([Vec3::from(lo), Vec3::from(hi)], Mat4::IDENTITY, view_proj);
        assert!(!off([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]), "the fight in front of the camera");
        assert!(!off([1.0, 0.0, -1.0], [3.0, 2.0, 1.0]), "straddling the right edge");
        assert!(off([10.0, 0.0, -1.0], [12.0, 2.0, 1.0]), "a wall far to the right");
        assert!(off([-12.0, 0.0, -1.0], [-10.0, 2.0, 1.0]), "a wall far to the left");
        assert!(off([0.0, 10.0, -1.0], [1.0, 12.0, 1.0]), "above the picture");
        assert!(off([0.0, 0.0, 6.0], [1.0, 2.0, 8.0]), "behind the camera");
        assert!(!off([0.0, 0.0, 4.0], [1.0, 2.0, 6.0]), "straddling the camera's plane");
        assert!(off([0.0, 0.0, 4.97], [1.0, 2.0, 4.99]), "nearer than the near plane");
        assert!(off([0.0, 0.0, -500.0], [1.0, 2.0, -450.0]), "past the far plane");
        // (the floor moved with the fighters: a mesh's bounds go through it)
        let floor = Mat4::from_translation(Vec3::new(11.0, 0.0, 0.0));
        assert!(super::off_screen([Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)], floor, view_proj), "shifted past the right edge");
        assert!(!super::off_screen([Vec3::new(-11.0, 0.0, -1.0), Vec3::new(-9.0, 2.0, 1.0)], floor, view_proj), "shifted into the picture");
    }

    /// Regression (round 19): the scratch pool's buffers are rewritten in place via
    /// `queue.write_buffer` when a slot is reused, so they need COPY_DST as well as VERTEX.
    /// Without it the device raised "Usage flags BufferUsages(VERTEX) ... do not contain
    /// required usage flags BufferUsages(COPY_DST)" and panicked in wgpu's default
    /// uncaptured-error handler (Bowl / Force / Tag Brawl / arcade loading + START).
    #[test]
    fn the_scratch_buffers_allow_queue_writes() {
        assert!(super::SCRATCH_USAGE.contains(wgpu::BufferUsages::COPY_DST), "the scratch pool is rewritten via queue.write_buffer");
        assert!(super::SCRATCH_USAGE.contains(wgpu::BufferUsages::VERTEX), "the scratch pool holds vertex data");
    }

    /// The cull's cases in a fixed camera (round 11, from Claude's code reply, adapted: the z
    /// tests are kept, so far geometry is culled, and there is no Culler or shadow_reach here).
    /// The repo's own right-handed helpers, as `Camera::projection`/`view` use them: DirectX clip
    /// space (z in 0..w), eye 5 behind the origin, looking at it.
    fn cull_cam() -> Mat4 {
        glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 1.0, 0.1, 100.0) * glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::Y)
    }
    fn cull_boxed(c: Vec3, h: f32) -> [Vec3; 2] {
        [c - Vec3::splat(h), c + Vec3::splat(h)]
    }
    fn cull_off(c: Vec3, h: f32) -> bool {
        super::off_screen(cull_boxed(c, h), Mat4::IDENTITY, cull_cam())
    }

    #[test]
    fn visible_boxes_are_kept() {
        assert!(!cull_off(Vec3::ZERO, 1.0));
        assert!(!cull_off(Vec3::new(-3.0, 0.0, 0.0), 1.0)); // straddles the left edge
        assert!(!cull_off(Vec3::new(3.0, 0.0, 0.0), 1.0));
        assert!(!cull_off(Vec3::new(0.0, 3.0, 0.0), 1.0));
        assert!(!cull_off(Vec3::new(0.0, -3.0, 0.0), 1.0));
    }

    #[test]
    fn boxes_past_one_edge_are_culled() {
        assert!(cull_off(Vec3::new(-50.0, 0.0, 0.0), 1.0));
        assert!(cull_off(Vec3::new(50.0, 0.0, 0.0), 1.0));
        assert!(cull_off(Vec3::new(0.0, 50.0, 0.0), 1.0));
        assert!(cull_off(Vec3::new(0.0, -50.0, 0.0), 1.0));
    }

    #[test]
    fn behind_camera_is_culled_straddling_is_kept() {
        assert!(cull_off(Vec3::new(0.0, 0.0, -20.0), 1.0));
        assert!(!cull_off(Vec3::new(0.0, 0.0, -5.0), 1.0)); // the camera plane cuts it
        assert!(!cull_off(Vec3::ZERO, 1000.0)); // swallows the camera
    }

    #[test]
    fn bad_numbers_are_kept() {
        assert!(!super::off_screen([Vec3::NAN; 2], Mat4::IDENTITY, cull_cam()));
        assert!(!super::off_screen([Vec3::splat(f32::NEG_INFINITY), Vec3::splat(f32::INFINITY)], Mat4::IDENTITY, cull_cam()));
        assert!(!super::off_screen(cull_boxed(Vec3::ZERO, 1.0), Mat4::IDENTITY, Mat4::from_cols_array(&[f32::NAN; 16])));
    }

    #[test]
    fn guard_widens_the_picture() {
        let b = cull_boxed(Vec3::new(-50.0, 0.0, 0.0), 1.0);
        assert!(super::off_screen_guarded(b, Mat4::IDENTITY, cull_cam(), 1.001));
        assert!(!super::off_screen_guarded(b, Mat4::IDENTITY, cull_cam(), 30.0));
    }

    #[test]
    fn the_visible_bit_matches_the_predicate() {
        // (round 13: the bit is computed once per frame instead of once per pass, so a flipped
        // polarity here would draw nothing or everything — the expectations are hand-computed
        // from the cull tests above, not from the expression itself)
        let cases: [([Vec3; 2], bool); 5] = [
            (cull_boxed(Vec3::ZERO, 1.0), false),                 // on screen
            (cull_boxed(Vec3::new(50.0, 0.0, 0.0), 1.0), false),  // wholly past the right edge
            (cull_boxed(Vec3::new(50.0, 0.0, 0.0), 1.0), true),   // a floor-cell mesh, off screen
            ([Vec3::NAN; 2], false),                              // bad numbers are kept
            (cull_boxed(Vec3::new(0.0, 0.0, -20.0), 1.0), false), // behind the camera
        ];
        let mut out = vec![false; 99]; // a longer buffer is truncated, not kept
        super::statics_visible(cases.iter().map(|(b, c)| (b, *c)), Mat4::IDENTITY, cull_cam(), &mut out);
        assert_eq!(out, vec![true, false, true, true, false]);
    }

    #[test]
    fn far_geometry_is_culled() {
        // (the z tests are kept — round 10 refuted the sky-dome risk — so geometry past the
        // far plane is culled, not kept as Claude's no-z version had it)
        assert!(cull_off(Vec3::new(0.0, 0.0, 500.0), 1.0));
    }

    #[test]
    fn geometry_before_the_near_plane_is_culled() {
        // (the camera sits at z = -5, the near plane at z = -4.9: a box wholly nearer than that
        // is past the near plane)
        assert!(cull_off(Vec3::new(0.0, 0.0, -4.95), 0.01));
    }

    #[test]
    fn the_z_guard_keeps_a_box_on_the_near_plane() {
        // (identity view_proj: w = 1, so clip z is the world's z and the near guard's margin is
        // 0.001 — round 12: the near test was unguarded before, so a mesh a float error from the
        // plane was culled. The far test stays strict: a box wholly just past the far plane is
        // culled even though it sits inside a 0.1% guard — a relative far guard would swallow the
        // far cull entirely, since the whole region past the far plane is at most near/(far-near)
        // past w.)
        let at = |lo: [f32; 3], hi: [f32; 3]| super::off_screen([Vec3::from(lo), Vec3::from(hi)], Mat4::IDENTITY, Mat4::IDENTITY);
        assert!(!at([-0.5, -0.5, 0.0], [0.5, 0.5, 0.5]), "near face exactly on z = 0");
        assert!(!at([-0.5, -0.5, -0.0005], [0.5, 0.5, -0.0001]), "wholly before the near plane but inside the margin: kept");
        assert!(at([-0.5, -0.5, -0.01], [0.5, 0.5, -0.005]), "wholly before the plane, past the margin");
        assert!(!at([-0.5, -0.5, 0.5], [0.5, 0.5, 1.0005]), "far face 0.05% past the plane, straddling: kept");
        assert!(at([-0.5, -0.5, 1.0001], [0.5, 0.5, 1.0005]), "wholly past the far plane, inside a 0.1% guard: culled (the far test is strict)");
        assert!(at([-0.5, -0.5, 1.002], [0.5, 0.5, 1.5]), "wholly past the far plane, past the margin");
    }

    #[test]
    fn a_floors_added_light_is_level() {
        let v = |pos: [f32; 3]| StaticVertex { pos, uv: [0.0; 2], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] };
        assert!(level(&[v([-151.7, -1.0, -211.4]), v([211.4, -1.0, 59.7]), v([0.0, -1.0, 0.0])]));
        assert!(!level(&[v([28.8, -0.26, -124.8]), v([142.7, 51.0, -14.3])]));
    }

    /// A mip level keeps a cut-out's colour at its edge (the transparent texels' black does not bleed in).
    #[test]
    fn mips_weigh_by_alpha() {
        let px = [200, 100, 50, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(halve(2, 2, &px), Some((1, 1, vec![197, 98, 49, 63])));
        assert_eq!(halve(2, 2, &px[..8]), None);
    }

    /// The game's shader parses and validates: wgpu only validates it at runtime on a GPU, and
    /// this VM has none, so `cargo test` is the check now — a typo in a binding or a type error
    /// fails here instead of on the device. It reads the same `include_str!` the renderer uses.
    #[test]
    fn the_shader_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("shader.wgsl")).expect("shader.wgsl parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).expect("shader.wgsl validates");
        // The spin channel (round 2): group 2 binding 1 must be a mat4x4<f32> uniform, next to the
        // bones at binding 0 — a wrong binding number would otherwise only fail on a device.
        let spin = module.global_variables.iter().find_map(|(_, v)| v.binding.as_ref().filter(|b| b.group == 2 && b.binding == 1).map(|_| v.ty));
        let spin = spin.expect("group 2 binding 1 (spin) exists");
        assert!(
            matches!(
                &module.types[spin].inner,
                naga::TypeInner::Matrix { columns: naga::VectorSize::Quad, rows: naga::VectorSize::Quad, scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 } }
            ),
            "spin is a mat4x4<f32>"
        );
        assert!(module.entry_points.iter().any(|e| e.name == "vs_sky"), "vs_sky exists");
        // The bones channel (round 11): group 2 binding 0 must be an array of 161 mat4x4<f32>
        // uniforms — the count is the skinned meshes' bone count, and a mismatch with the Rust
        // side would only fail on a device.
        let bones = module.global_variables.iter().find_map(|(_, v)| v.binding.as_ref().filter(|b| b.group == 2 && b.binding == 0).map(|_| v.ty));
        let bones = bones.expect("group 2 binding 0 (bones) exists");
        let naga::TypeInner::Array { base, size, stride: _ } = &module.types[bones].inner else { panic!("bones is an array") };
        assert!(matches!(size, naga::ArraySize::Constant(c) if c.get() == 161), "bones has 161 entries");
        assert!(
            matches!(
                &module.types[*base].inner,
                naga::TypeInner::Matrix { columns: naga::VectorSize::Quad, rows: naga::VectorSize::Quad, scalar: naga::Scalar { kind: naga::ScalarKind::Float, width: 4 } }
            ),
            "bones are mat4x4<f32>"
        );
        // The full binding table (round 11): every global with a binding, so any shader edit
        // that adds, removes or moves a binding fails here until the table — and the Rust
        // layout — is updated with it.
        let mut table: Vec<(u32, u32, &str)> = module
            .global_variables
            .iter()
            .filter_map(|(_, v)| {
                let b = v.binding.as_ref()?;
                let kind = match &module.types[v.ty].inner {
                    naga::TypeInner::Struct { .. } => "uniform struct",
                    naga::TypeInner::Image { .. } => "texture",
                    naga::TypeInner::Sampler { .. } => "sampler",
                    naga::TypeInner::Array { .. } => "uniform array",
                    naga::TypeInner::Matrix { .. } => "uniform matrix",
                    _ => "other",
                };
                Some((b.group, b.binding, kind))
            })
            .collect();
        table.sort();
        assert_eq!(table, vec![(0, 0, "uniform struct"), (1, 0, "texture"), (1, 1, "sampler"), (2, 0, "uniform array"), (2, 1, "uniform matrix")], "the shader's binding table");
        // The Rust side's group-2 spin layout (round 11): the same entries the renderer builds,
        // so a layout edit without a shader edit — or the reverse — fails here.
        let entries = spin_bind_group_layout_entries();
        assert_eq!(entries.len(), 1, "one spin entry");
        assert_eq!(entries[0].binding, 1, "spin is binding 1");
        assert_eq!(entries[0].visibility, wgpu::ShaderStages::VERTEX, "spin is vertex-visible");
        assert!(matches!(entries[0].ty, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }), "spin is a uniform buffer");
        assert!(entries[0].count.is_none(), "spin has no count");
    }

    /// vs_sky turns the normal by the spin, as it turns the position: only the spun normal may
    /// reach env_uv. (Round 11: Claude's token-count version of this test was wrong for this
    /// body — `fog_of(normal, ...)` also reads the raw normal, legitimately, because only its
    /// w component is used and rotation leaves w alone — so this asserts the shape instead of
    /// counting the token.)
    #[test]
    fn vs_sky_uses_only_the_spun_normal() {
        let src = include_str!("shader.wgsl");
        let start = src.find("fn vs_sky").expect("vs_sky exists");
        let body_start = start + src[start..].find('{').expect("vs_sky has a body");
        let rest = &src[body_start..];
        let end = ["\nfn ", "\n@vertex", "\n@fragment"].iter().filter_map(|m| rest.find(m)).min().unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(body.contains("spin3 * normal.xyz"), "the normal is turned by the spin");
        assert!(!body.contains("env_uv(uv, normal,"), "no raw normal reaches env_uv");
        assert!(body.contains("fog_of(normal,"), "fog_of still reads the raw normal's w");
    }

    /// A roll turns the picture anticlockwise: what is to the right of the target goes up.
    #[test]
    fn roll_raises_the_right() {
        let cam = Camera { roll: 0.2, ..Camera::new(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 0.0), 0.8) };
        let p = cam.view().transform_point3(Vec3::new(1.0, 1.0, 0.0));
        assert!(p.x > 0.9 && p.y > 0.15 && (p.z + 5.0).abs() < 1e-5, "{p:?}");
    }
}

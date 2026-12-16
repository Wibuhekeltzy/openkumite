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

pub mod console;
mod reflection;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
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
    /// More pictures' soft quads (Tekken Tag's characters' sheets): each texture's blended, added and taken-off ones
    /// (the frame less the texture times the colour: Tekken 4's footprints).
    pub sheets: &'a [(Arc<Texture>, Vec<StaticVertex>, Vec<StaticVertex>, Vec<StaticVertex>)],
    /// Soft quads blended before the fighters, over whatever the arena drew (Tekken 4's floor mist beyond the fighters:
    /// the PS2's Z of its sprites is past the arena's): each texture's.
    pub under: &'a [(Arc<Texture>, Vec<StaticVertex>)],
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
    /// Lighting 5 (VF4): z is ambient share, w the blended depth alpha threshold (0 uses the default).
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
    /// `env_uv`; 0: as stored). Bit 4 enables fog; bit 5 enables VF4's camera-distance fence alpha.
    pub normal: [f32; 4],
}

/// Camera in metre space (y up), like the web viewer.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Horizontal reflection plane; only meshes with blend 16 receive it.
    pub reflection: Option<f32>,
    /// Capture geometry below the water plane for refractive receivers.
    pub refraction: bool,
    pub eye: Vec3,
    pub target: Vec3,
    pub fov_y: f32,
    /// The picture stretched up and down by so much (Tekken Tag: the PS2 projects as square pixels onto its 640 x 448
    /// screen, which a 4:3 television shows 480 / 448 as high).
    pub y_stretch: f32,
    /// The picture's middle moved right, in halves of the original's 4:3 width (Tekken 3's PS1 projects about x
    /// 192, OFX, of the 368 it shows).
    pub x_shift: f32,
    /// The picture's middle moved up, in halves of its height (Virtua Fighter 4's PS2 projects to line 240 of the 448
    /// it shows).
    pub y_shift: f32,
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
    /// The stage's blended strips write depth too, as the PS2's (Dead or Alive 2: ZBUF ZMSK 0 until its shadows, which
    /// test against the floor's): written before the fighters, their colour as drawn.
    pub strips_depth: bool,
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
    /// Tekken Tag's arena fog: FOGCOL (sRGB 0..1) and the coefficient's line (255 + slope x depth in mm) and its
    /// floor (Tekken Tag 0, Virtua Fighter 4 its fog's 255 x (1 - density)).
    pub fog: Option<([f32; 3], [f32; 3])>,
    /// Dead or Alive 2's fog (0x2A5268, 0x2A5328): with `fog`, its line is A + B / depth in metres, clamped between the
    /// line's floor and this.
    pub fog_inverse: Option<f32>,
    /// Eddy's grass: the floor cells' vertices moved by a lattice ([`Grass`]).
    pub grass: Option<Grass>,
    /// Tekken Tag's: the 3D pass drawn on the frame's sRGB bytes (textures, colours, blending and fog as the PS2's GS
    /// has them), where the frame has a plain view; else in its linear colour.
    pub gamma: bool,
    /// The stage meshes cut to x0..x1, z0..z1 (metres): the original's finite floor patch, where it shows.
    pub floor_clip: Option<[f32; 4]>,
    /// Tekken 3's floor colours per vertex ([`FloorShades`]).
    pub floor_shades: Option<FloorShades>,
    /// An arena with walls (the extra levels): both fighters (metres; on the floor they stand on) and a margin; stage
    /// surfaces above the lower one's floor in a tube from the camera to either fighter, nearer the camera than that fighter by more than the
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
    /// A Tekken 4 arena's turn about y in its place (radians): its reflections' ways are turned back by it (None: not
    /// a Tekken 4 arena).
    pub env_turn: Option<f32>,
    /// The near and far clip distances (None: 0.05 and 400; Virtua Fighter 4's nlPerspective 0.1 and 1000).
    pub clip: Option<(f32, f32)>,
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
            reflection: None,
            refraction: false,
            eye,
            target,
            fov_y,
            y_stretch: 1.0,
            x_shift: 0.0,
            y_shift: 0.0,
            roll: 0.0,
            sky: Mat4::IDENTITY,
            sky_y_scale: 1.0,
            sky_first: false,
            sky_cull: true,
            sky_depth: false,
            strips_depth: false,
            sky_scene: false,
            sky_rows: false,
            background: None,
            floor: Mat4::IDENTITY,
            hit_light: None,
            floor_clip: None,
            floor_levels: None,
            fog: None,
            fog_inverse: None,
            gamma: false,
            grass: None,
            floor_shades: None,
            cutaway: None,
            cutaway_all: false,
            near_cut: None,
            scenery_cut: 0.0,
            light: None,
            shadow: None,
            env_turn: None,
            clip: None,
        }
    }

    /// The projection for a picture of `aspect` (width / height).
    pub fn projection(&self, aspect: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(self.x_shift * 4.0 / 3.0 / aspect, self.y_shift, 0.0)) * Mat4::from_scale(Vec3::new(1.0, self.y_stretch, 1.0)) * {
            let (near, far) = self.clip.unwrap_or((0.05, 400.0));
            glam::camera::rh::proj::directx::perspective(self.fov_y, aspect, near, far)
        }
    }

    /// The view matrix: a right-handed look-at, y up, then the roll.
    pub fn view(&self) -> Mat4 {
        Mat4::from_rotation_z(self.roll) * glam::camera::rh::view::look_at_mat4(self.eye, self.target, Vec3::Y)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    reflection_clip: [f32; 4],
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
    // Tekken Tag's arena fog: its colour (linear), the coefficient's line (w = 1 when on; 2 Dead or Alive 2's, fog_colour.w
    // its ceiling)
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
    // a Tekken 4 arena's turn in its place: cos, sin (Camera::env_turn); 1 on one; the picture's aspect
    env_turn: [f32; 4],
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
    reflection: wgpu::RenderPipeline,
    refraction: wgpu::RenderPipeline,
    skinned_pipeline: wgpu::RenderPipeline,
    /// A character's blended primitives (Tekken Tag's) by kind: multiplying, additive (GS ALPHA 0x89, 0x48), ordinary;
    /// each first its texels of As >= 0x80 with their depth, then the others without.
    skinned_blend_pipelines: [wgpu::RenderPipeline; 6],
    /// The fighters' shadows.
    shadow_pipeline: wgpu::RenderPipeline,
    floor_shadow_pipeline: wgpu::RenderPipeline,
    /// [`Self::floor_shadow_pipeline`] without writing depth: a Tekken 4 arena's blended floors (`shadowed`, 9).
    blended_shadow_pipeline: wgpu::RenderPipeline,
    /// Force's blob shadows: the floor darkened (the original hardware's subtraction).
    blob_pipeline: wgpu::RenderPipeline,
    static_pipeline: wgpu::RenderPipeline,
    static_z_pipeline: wgpu::RenderPipeline,
    static_fringe_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    /// The drum with depth (`Camera::sky_depth`).
    sky_depth_pipeline: wgpu::RenderPipeline,
    /// ... a hair nearer where it slopes away (a Tekken 4 effect node's opaque layer, blend 12).
    sky_depth_biased: wgpu::RenderPipeline,
    /// The stage's added and multiplying strips: on the floor (vs_static) and on the model (vs_sky), each kind.
    stage_blends: Vec<wgpu::RenderPipeline>,
    backdrop_pipeline: wgpu::RenderPipeline,
    negative_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    /// Dead or Alive 2's shadow chunks (0x2A2410), each in turn: its triangles facing the screen mark (stencil 1) the
    /// pixels they are nearer than, the others unmark them, then the marked ones are darkened and done (0x80; the
    /// PS2's alpha 0x5E, FBA); drawn after the fighters, not on their pixels (0x80). None without stencil bits.
    doa2_shadow: Option<[wgpu::RenderPipeline; 3]>,
    /// [`Camera::strips_depth`]: a strip's depth only.
    strips_depth: wgpu::RenderPipeline,
    /// [`StaticMesh::in_order`]: the stage's added, multiplying and blended strips (vs_static) writing depth.
    strips_in_order: Vec<wgpu::RenderPipeline>,
    particle_alpha: wgpu::RenderPipeline,
    particle_add: wgpu::RenderPipeline,
    soft_alpha: wgpu::RenderPipeline,
    soft_add: wgpu::RenderPipeline,
    soft_sub: wgpu::RenderPipeline,
    soft_under: wgpu::RenderPipeline,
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
    light: wgpu::Buffer,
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
    hidden: bool,
    mirror_plane: Option<Vec4>,
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    texture: Arc<Texture>,
    /// Drawn without depth, sorted far to near each frame as the original hardware's ordering table does (the backdrop
    /// drum): its positions and triangles.
    sorted: Option<(Vec<Vec3>, Vec<[u32; 3]>)>,
    /// 0 drawn over what is behind it; 1 added to it, 2 multiplying it, 3 blended over it (Tekken Tag's lights and
    /// gloss, its painted shadows, its fades: drawn after the stage, depth-tested, never written); 4 its texels of full
    /// alpha drawn with the stage, the others blended with the strips (Tekken Tag's grass); 6 only the shadows'
    /// darkening (`shadowed`), 9 the same, its depth not written; 7 drawn first, without depth (a Tekken 4 underlay), 21-23
    /// 1-3 among them (a Tekken 4 batch at Z 0); 10 only its alpha into the frame's,
    /// 11 added by the frame's alpha (a Tekken 4 mask and the pass reading it: after all the strips, in their order);
    /// 12 drawn over, a hair nearer (a Tekken 4 effect node's opaque layer);
    /// 14 alpha blended after fighters, 15 additive beams (both depth-tested and sorted).
    /// 16 receives the floor reflection; 17 underwater refraction;
    /// 18 water reflection after fighters; 19 authored planar glass.
    blend: u8,
    /// A sky mesh drawn after the stage's strips, as the PS2 draws an arena's objects after the arena (0x3D10D0
    /// after 0x3DE6C0): its painted shadows do not darken them.
    late: bool,
    /// A sky mesh drawn before the floor and the stage, without depth: an arcade stage's helicopter, whose own
    /// ordering table the game links behind the floor's (0x801E2B28: entry 1022).
    first: bool,
    /// A sky mesh the fighters' shadow picture darkens, as the floor (a Tekken 4 arena's floors, blend 6: drawn only
    /// so).
    shadowed: bool,
    /// A Tekken 4 arena's: its strips drawn with a depth bias (passes over the faces they cover), its triangles in
    /// their own order (as t4conv's gallery draws a mesh; sorted, near-coplanar layers swap places as the camera moves).
    t4: bool,
    /// Level (its height under a hundredth of its width): an added one is light cast on a floor, not a lamp, and
    /// does not glow.
    flat: bool,
    /// Its points' lowest and highest corners: the floor shadow skips a mesh wholly off the shadow picture.
    bounds: [Vec3; 2],
    /// A Dead or Alive 2 draw code's part (blend 0..3): drawn after the stage's other opaque meshes in the statics'
    /// order, a blended one writing depth too (ZBUF ZMSK 0 for the whole stage): it hides what the code draws behind it
    /// later (stage 44's water the pit's parts under it).
    in_order: bool,
}

/// The points' lowest and highest corners.
fn bounds(vertices: &[StaticVertex]) -> [Vec3; 2] {
    vertices.iter().fold([Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)], |[lo, hi], v| [lo.min(Vec3::from(v.pos)), hi.max(Vec3::from(v.pos))])
}

/// Conservative side planes for a Tekken 4 arena. The sky shader can override depth,
/// so only reject geometry outside a single horizontal or vertical clip plane.
fn arena_planes(view_proj: Mat4) -> [Vec4; 4] {
    let [x, y, w] = [0, 1, 3].map(|i| view_proj.row(i));
    [w + x, w - x, w + y, w - y]
}

fn outside_arena_view([lo, hi]: [Vec3; 2], planes: &[Vec4; 4]) -> bool {
    // The box corner furthest inside the plane also has to be outside. Leave a
    // margin for the different evaluation order in the GPU's clip transform.
    planes.iter().any(|p| {
        let n = p.truncate();
        let corner = Vec3::select(n.cmpge(Vec3::ZERO), hi, lo);
        n.dot(corner) + p.w < -0.001 * (1.0 + p.w.abs() + n.abs().dot(corner.abs()))
    })
}

/// Whether a mesh within `bounds` lies wholly off the shadow picture: the shader's `shadow_picture_at` of its corners
/// (through the floor's transform) all past one edge, a little past for the soft shadows' taps.
fn off_shadow_picture([lo, hi]: [Vec3; 2], floor: Mat4, shadow: [f32; 4], shadow_map: [f32; 4]) -> bool {
    let l = Vec3::new(shadow[0], 1.0, shadow[1]).normalize();
    let across = Vec3::new(l.z, 0.0, -l.x);
    let a = if across.length_squared() > 1e-12 { across.normalize() } else { Vec3::X };
    let (b, o) = (l.cross(a), Vec3::new(shadow_map[0], shadow[2], shadow_map[1]));
    let at: Vec<[f32; 2]> =
        (0..8).map(|i| floor.transform_point3(Vec3::select(glam::BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0), hi, lo)) - o).map(|d| [d.dot(a) * shadow_map[2], d.dot(b) * shadow_map[2]]).collect();
    (0..2).any(|j| at.iter().all(|p| p[j] > 1.05) || at.iter().all(|p| p[j] < -1.05))
}

/// Whether the points lie level ([`StaticMesh::flat`]).
fn level(vertices: &[StaticVertex]) -> bool {
    let [lo, hi] = bounds(vertices);
    hi.y - lo.y <= 0.01 * (hi.x - lo.x).max(hi.z - lo.z)
}

impl StaticMesh {
    /// Skip an inactive sky mesh in every pass. Moving the mesh makes
    /// it visible again, without a round trip through zeroed vertices.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// A planar scene reflection for an authored glass receiver.
    pub fn reflecting(mut self, plane: Vec4) -> Self {
        let length = plane.truncate().length();
        if plane.is_finite() && length > 0.00001 {
            self.mirror_plane = Some(plane / length);
            self.blend = 19;
        }
        self
    }

    /// The mesh as one added to (1) or multiplying (2) what is behind it.
    pub fn blended(self, blend: u8) -> Self {
        Self { blend, ..self }
    }

    /// The mesh darkened by the fighters' shadow picture (`shadowed`).
    pub fn shadowed(self, shadowed: bool) -> Self {
        Self { shadowed, ..self }
    }

    /// A Tekken 4 arena's mesh (`t4`).
    pub fn t4(self, t4: bool) -> Self {
        Self { t4, ..self }
    }

    /// The mesh drawn in the statics' order (`in_order`).
    pub fn in_order(self) -> Self {
        Self { in_order: true, ..self }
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
}

/// Tekken Tag's fighters with swaying nodes skin on up to 160 (Law's sleeves: nodes 134-147; Lei's coat: 159), and
/// the last one is the model's light 2; 10 KB of uniforms, within WebGL2's 16 KB. The shader's `bones` array is as long.
pub const MAX_BONES: usize = 161;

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
/// The depth buffer's format: 32-bit float depth, with 8 stencil bits where the device has them (Dead or Alive 2's
/// shadows mark their pixels in them as the PS2 does in the frame's alpha).
fn depth_format(device: &wgpu::Device) -> wgpu::TextureFormat {
    if device.features().contains(wgpu::Features::DEPTH32FLOAT_STENCIL8) {
        wgpu::TextureFormat::Depth32FloatStencil8
    } else {
        wgpu::TextureFormat::Depth32Float
    }
}
/// Tekken Tag's shadow picture: its texels a side, and its half size across the light (metres: 0x342128's scale
/// 1 / gp-0x67A4, 5800 mm a side).
const SHADOW_MAP: u32 = 1024;
/// ... with soft shadows ([`RenderSettings::soft_shadows`]).
const SHADOW_MAP_SOFT: u32 = 2048;
const SHADOW_HALF: f32 = 2.9;
/// Mipmapped textures' levels: the texels and three halvings (more would blend an atlas's parts together).
const MIPS: u32 = 4;

pub struct Renderer {
    reflection: Option<reflection::Target>,
    refraction: Option<reflection::Target>,
    mirrors: Vec<(Vec4, reflection::Target)>,
    globals_layout: wgpu::BindGroupLayout,
    /// What the window surfaces are made with (Android makes its window again after the background).
    instance: wgpu::Instance,
    /// Window surface, or `None` when rendering offscreen (tests, screenshots).
    surface: Option<wgpu::Surface<'static>>,
    /// Offscreen colour target (headless mode).
    offscreen: Option<wgpu::Texture>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// What the scene is drawn as: the surface's format, or its sRGB view when it has no sRGB format.
    frame_format: wgpu::TextureFormat,
    /// Native gamma-space format, when the surface supports it. Used for console blending.
    console_format: wgpu::TextureFormat,
    /// Gamma-space 3D target. Android Vulkan allows alternate texture views
    /// even when its surface does not; that path uses an intermediate image.
    gamma_format: wgpu::TextureFormat,
    depth: wgpu::TextureView,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    bones_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Linear, mipmapped, tiling both ways: textures that ask for it (the extra levels').
    sampler_filtered: wgpu::Sampler,
    /// Linear, the atlas's addressing: the smooth textures setting.
    sampler_smooth: wgpu::Sampler,
    /// Sharp texels tiling both ways, and the same filtered.
    sampler_tiled: [wgpu::Sampler; 2],
    sampler_u_clamped: [[wgpu::Sampler; 3]; 2],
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
    /// This frame's Dead or Alive 2 shadow chunks ([`Renderer::set_doa2_shadows`]).
    doa2_shadows: Vec<Vec<LineVertex>>,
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

// GLSL ES lacks the noperspective qualifier. The scene shader is
// compiled at startup even on the Game data screen, before a stage is loaded.
// As in WebGL, interpolate the floor shade with perspective on GLES.
fn scene_shader(backend: wgpu::Backend) -> std::borrow::Cow<'static, str> {
    let source = include_str!("shader.wgsl");
    if backend == wgpu::Backend::Gl {
        source.replace("@interpolate(linear) ", "").into()
    } else {
        source.into()
    }
}

// Keep the original shader source and entry point on every other device.
fn scene_program(backend: wgpu::Backend, android: bool, name: &str) -> (std::borrow::Cow<'static, str>, &'static str) {
    let mut shader = scene_shader(backend);
    if android && name.to_ascii_lowercase().contains("adreno") {
        shader.to_mut().push_str(concat!("\n", include_str!("adreno.wgsl")));
        (shader, "vs_particle_adreno")
    } else {
        (shader, "vs_particle")
    }
}

#[cfg(any(target_os = "android", test))]
fn android_backends(allowed: wgpu::Backends) -> impl Iterator<Item = wgpu::Backends> {
    use wgpu::Backends;
    [Backends::VULKAN, Backends::GL].into_iter().filter(move |&b| allowed.contains(b))
}

impl Renderer {
    /// Create the renderer for a window (anything wgpu can make a surface from).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub fn new(target: impl Into<wgpu::SurfaceTarget<'static>>, width: u32, height: u32) -> Result<Self> {
        pollster::block_on(Self::new_async(target, width, height))
    }

    /// Try Vulkan first. On a recoverable setup failure use a fresh
    /// instance and surface for GLES. Some Adreno drivers terminate
    /// the process inside GLES setup, preventing a retry (#474).
    #[cfg(target_os = "android")]
    pub fn new(target: impl Into<wgpu::SurfaceTarget<'static>> + Clone, width: u32, height: u32) -> Result<Self> {
        let allowed = wgpu::InstanceDescriptor::new_without_display_handle_from_env().backends;
        let mut errors = Vec::new();
        for backend in android_backends(allowed) {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
            desc.backends = backend;
            let instance = wgpu::Instance::new(desc);
            let attempt = || -> Result<Self> {
                let surface = instance.create_surface(target.clone())?;
                let adapter = pollster::block_on(Self::adapter(&instance, Some(&surface)))?;
                pollster::block_on(Self::with_adapter(instance, Some(surface), adapter, width, height))
            };
            match attempt() {
                Ok(renderer) => return Ok(renderer),
                Err(e) => {
                    log::warn!("Android graphics setup on {backend:?} failed: {e:#}");
                    errors.push(format!("{backend:?} {e:#}"));
                }
            }
        }
        anyhow::bail!("no Android renderer for {allowed:?}: {}", errors.join(", "))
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
        let adapter = Self::adapter(&instance, surface.as_ref()).await?;
        Self::with_adapter(instance, surface, adapter, width, height).await
    }

    async fn adapter(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'static>>) -> Result<wgpu::Adapter> {
        instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface,
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
            .context("no GPU adapter")
    }

    async fn with_adapter(instance: wgpu::Instance, surface: Option<wgpu::Surface<'static>>, adapter: wgpu::Adapter, width: u32, height: u32) -> Result<Self> {
        let info = adapter.get_info();
        log::info!("GPU: {info:?}");
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        // (in a browser, WebGL2's limits so it runs on either WebGPU or WebGL2)
        let base = if cfg!(target_arch = "wasm32") || (cfg!(target_os = "android") && info.backend == wgpu::Backend::Gl) {
            wgpu::Limits::downlevel_webgl2_defaults()
        } else {
            wgpu::Limits::downlevel_defaults()
        };
        // (2x anti-aliasing, where the adapter has it, needs its own formats' features)
        let required_features = adapter.features() & (wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES | wgpu::Features::DEPTH32FLOAT_STENCIL8 | wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) =
            adapter.request_device(&wgpu::DeviceDescriptor { label: Some("openkumite"), required_features, required_limits: base.using_resolution(adapter.limits()), ..Default::default() }).await?;
        let max = device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        let mut console_format = wgpu::TextureFormat::Bgra8Unorm;
        let config = match &surface {
            Some(surface) => {
                let mut c = surface.get_default_config(&adapter, width, height).context("surface not supported by the adapter")?;
                c.present_mode = wgpu::PresentMode::AutoVsync;
                let caps = surface.get_capabilities(&adapter);
                console_format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(c.format);
                // Screenshots and effects which retain the previous frame.
                c.usage |= caps.usages & (wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST);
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
        let offscreen = surface.is_none().then(|| make_offscreen(&device, &config));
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
            entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }),
        });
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
        let sampler_u_clamped = [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat].map(|v| {
            [0, 1, 2]
                .map(|mode| wgpu::SamplerDescriptor {
                    label: Some("independent texture axes"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: v,
                    mag_filter: if mode == 0 { wgpu::FilterMode::Nearest } else { wgpu::FilterMode::Linear },
                    min_filter: if mode == 0 { wgpu::FilterMode::Nearest } else { wgpu::FilterMode::Linear },
                    mipmap_filter: if mode == 2 { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
                    anisotropy_clamp: if mode == 2 { 16 } else { 1 },
                    ..Default::default()
                })
                .map(|descriptor| device.create_sampler(&descriptor))
        });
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
        let (source, particle_vs) = scene_program(info.backend, cfg!(target_os = "android"), &info.name);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("openkumite"), source: wgpu::ShaderSource::Wgsl(source) });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 });
        let skinned_layout = layout(&[Some(&globals_layout), Some(&texture_layout), Some(&bones_layout)]);
        let static_layout = layout(&[Some(&globals_layout), Some(&texture_layout)]);

        let skin_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint16x4, 3 => Float32x4, 4 => Float32x3, 5 => Float32x4];
        let static_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        use wgpu::CompareFunction::{Always, Equal, Less, LessEqual};
        let skin_vb = [wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<SkinVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &skin_attrs }];
        let line_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let line_layout = layout(&[Some(&globals_layout)]);
        let tri = wgpu::PrimitiveTopology::TriangleList;
        // Tekken Tag's: a fighter a channel (its triangles cover it once, however they overlap: the highest kept), no
        // depth
        let (shadow_map, shadow_map_group) = shadow_picture(&device, &texture_layout, &sampler_smooth, SHADOW_MAP);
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
            let make_with = |label: &str,
                             layout: &wgpu::PipelineLayout,
                             vs: &str,
                             fs: &str,
                             buffers: &[wgpu::VertexBufferLayout],
                             depth_write: bool,
                             depth_compare: wgpu::CompareFunction,
                             topology: wgpu::PrimitiveTopology,
                             blend: Option<wgpu::BlendState>,
                             bias: wgpu::DepthBiasState| {
                // anti-aliased, the cut-outs' edges as coverage (the alpha itself not written); not the backdrops'
                // (fs_unlit: their half-transparent texels' edges would show as lines)
                let coverage = samples > 1 && matches!(fs, "fs_lit" | "fs_static");
                // (the fighters' pixels marked 0x80, as the GS's FBA 1 under FBMSK 0x7F000000 sets their alpha's top bit:
                // Dead or Alive 2's shadows (DATE) skip them)
                let fighter = wgpu::StencilFaceState { compare: wgpu::CompareFunction::Always, pass_op: wgpu::StencilOperation::Replace, ..Default::default() };
                let stencil = if vs == "vs_skinned" && depth_format(device).has_stencil_aspect() {
                    wgpu::StencilState { front: fighter, back: fighter, read_mask: 0, write_mask: 0x80 }
                } else {
                    Default::default()
                };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers: &buffers.iter().cloned().map(Some).collect::<Vec<_>>() },
                    primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                    depth_stencil: Some(wgpu::DepthStencilState { format: depth_format(device), depth_write_enabled: Some(depth_write), depth_compare: Some(depth_compare), stencil, bias }),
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
            let make = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[wgpu::VertexBufferLayout],
                        depth_write: bool,
                        depth_compare: wgpu::CompareFunction,
                        topology: wgpu::PrimitiveTopology,
                        blend: Option<wgpu::BlendState>| make_with(label, layout, vs, fs, buffers, depth_write, depth_compare, topology, blend, Default::default());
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
            let sky_pipeline = make("sky", &static_layout, "vs_sky", "fs_unlit", &static_vb, false, Always, tri, None);
            let sky_depth_pipeline = make("sky depth", &static_layout, "vs_sky", "fs_unlit", &static_vb, true, Less, tri, None);
            let sky_depth_biased =
                make_with("sky depth", &static_layout, "vs_sky", "fs_unlit", &static_vb, true, Less, tri, None, wgpu::DepthBiasState { constant: 0, slope_scale: -0.25, clamp: 0.0 });
            // (what is drawn kept as it is: the blends' alpha)
            let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            let backdrop_pipeline = make("backdrop", &static_layout, "vs_backdrop", "fs_unlit", &static_vb, false, Always, tri, None);
            let sub = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Subtract };
            let negative_pipeline = make("negative", &static_layout, "vs_backdrop", "fs_unlit", &static_vb, false, Always, tri, Some(wgpu::BlendState { color: sub, alpha: keep }));
            let line_pipeline = make("lines", &line_layout, "vs_line", "fs_line", &line_vb, false, Always, wgpu::PrimitiveTopology::LineList, None);
            let strips_depth = make("strips depth", &static_layout, "vs_static", "fs_static", &static_vb, true, LessEqual, tri, Some(wgpu::BlendState { color: keep, alpha: keep }));
            let doa2_shadow = depth_format(device).has_stencil_aspect().then(|| {
                // (TEST 0x74000: not where done (DATE), nearer than the depth, depth not written; then the sprite:
                // where marked, the frame x the vertices' colour, done)
                let times = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
                let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
                [
                    ("doa2 shadow mark", Some(wgpu::Face::Back), Less, Equal, 0x80, wgpu::StencilOperation::Replace, 0x01, wgpu::ColorWrites::empty()),
                    ("doa2 shadow unmark", Some(wgpu::Face::Front), Less, Equal, 0x80, wgpu::StencilOperation::Zero, 0x01, wgpu::ColorWrites::empty()),
                    ("doa2 shadow", None, Always, Equal, 0x81, wgpu::StencilOperation::Invert, 0x80, wgpu::ColorWrites::ALL),
                ]
                .map(|(label, cull_mode, depth, compare, read_mask, pass_op, write_mask, colour)| {
                    let face = wgpu::StencilFaceState { compare, fail_op: wgpu::StencilOperation::Keep, depth_fail_op: wgpu::StencilOperation::Keep, pass_op };
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&line_layout),
                        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_line"), compilation_options: Default::default(), buffers: &[Some(line_vb[0].clone())] },
                        primitive: wgpu::PrimitiveState { topology: tri, cull_mode, ..Default::default() },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: depth_format(device),
                            depth_write_enabled: Some(false),
                            depth_compare: Some(depth),
                            stencil: wgpu::StencilState { front: face, back: face, read_mask, write_mask },
                            bias: Default::default(),
                        }),
                        multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                        fragment: Some(wgpu::FragmentState {
                            module: &shader,
                            entry_point: Some("fs_line"),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: times, alpha: keep }), write_mask: colour })],
                        }),
                        multiview_mask: None,
                        cache: None,
                    })
                })
            });
            // particles: depth-tested against the scene, never written
            let particle_alpha = make("particles alpha", &static_layout, particle_vs, "fs_particle_alpha", &static_vb, false, Less, tri, Some(wgpu::BlendState::ALPHA_BLENDING));
            let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
            let particle_add = make("particles add", &static_layout, particle_vs, "fs_particle_add", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: add, alpha: keep }));
            let soft_alpha = make("particles soft alpha", &static_layout, particle_vs, "fs_particle_soft_alpha", &static_vb, false, Less, tri, Some(wgpu::BlendState::ALPHA_BLENDING));
            let soft_add = make("particles soft add", &static_layout, particle_vs, "fs_particle_soft_add", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: add, alpha: keep }));
            let taken = wgpu::BlendComponent { operation: wgpu::BlendOperation::ReverseSubtract, ..add };
            let soft_sub = make("particles soft sub", &static_layout, particle_vs, "fs_particle_soft_add", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: taken, alpha: keep }));
            let soft_under = make("particles soft under", &static_layout, particle_vs, "fs_particle_soft_alpha", &static_vb, false, Always, tri, Some(wgpu::BlendState::ALPHA_BLENDING));
            // shadows: opaque, depth-tested against the stage (the original sorts them behind what stands nearer), never
            // written
            let shade = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Dst, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
            // the strips lie on the faces they light or shade (Hwoarang's floor: its stone added over the same quads), so
            // they pass where the depth is equal
            let strips_in_order = [("fs_stage_add", add), ("fs_stage_shade", shade), ("fs_stage_blend", wgpu::BlendState::ALPHA_BLENDING.color)]
                .map(|(fs, c)| make("stage strips in order", &static_layout, "vs_static", fs, &static_vb, true, LessEqual, tri, Some(wgpu::BlendState { color: c, alpha: keep })))
                .into();
            let stage_blends = ["vs_static", "vs_sky"]
                .into_iter()
                .flat_map(|vs| {
                    [("fs_stage_add", add), ("fs_stage_shade", shade), ("fs_stage_blend", wgpu::BlendState::ALPHA_BLENDING.color)]
                        .map(|(fs, c)| make("stage strips", &static_layout, vs, fs, &static_vb, false, LessEqual, tri, Some(wgpu::BlendState { color: c, alpha: keep })))
                })
                .chain(
                    // (a Tekken 4 mask: only its alpha into the frame's; then the pass weighted by it, Cs x Ad + Cd)
                    // (then the mask's alpha back to 1)
                    [
                        ("fs_stage_blend", wgpu::BlendFactor::Zero, wgpu::BlendFactor::One, wgpu::BlendComponent::REPLACE),
                        ("fs_stage_blend", wgpu::BlendFactor::DstAlpha, wgpu::BlendFactor::One, keep),
                        ("fs_alpha_one", wgpu::BlendFactor::Zero, wgpu::BlendFactor::One, wgpu::BlendComponent::REPLACE),
                    ]
                    .map(|(fs, src, dst, alpha)| {
                        let color = wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation: wgpu::BlendOperation::Add };
                        make("stage masks", &static_layout, "vs_sky", fs, &static_vb, false, LessEqual, tri, Some(wgpu::BlendState { color, alpha }))
                    }),
                )
                .chain(
                    // (a Tekken 4 arena's passes nearer by a hair where they slope away, as the gallery's polygon offset:
                    // layers t4conv laid apart by fractions of a mm, of other triangles than the face under them, do not
                    // fight it; a quarter of the slope, so a frame 1 mm before a pass still covers it (Mall's screens))
                    [("fs_stage_add", add), ("fs_stage_shade", shade), ("fs_stage_blend", wgpu::BlendState::ALPHA_BLENDING.color)].map(|(fs, c)| {
                        let bias = wgpu::DepthBiasState { constant: 0, slope_scale: -0.25, clamp: 0.0 };
                        make_with("stage strips", &static_layout, "vs_sky", fs, &static_vb, false, LessEqual, tri, Some(wgpu::BlendState { color: c, alpha: keep }), bias)
                    }),
                )
                .chain(std::iter::once({
                    // (a Tekken 4 alpha pass blended by the masks' alpha: Cs x Ad + Cd x (1 - Ad))
                    let color = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::DstAlpha, dst_factor: wgpu::BlendFactor::OneMinusDstAlpha, operation: wgpu::BlendOperation::Add };
                    make("stage masks", &static_layout, "vs_sky", "fs_stage_blend", &static_vb, false, LessEqual, tri, Some(wgpu::BlendState { color, alpha: keep }))
                }))
                .collect();
            let shadow_pipeline = make("shadows", &skinned_layout, "vs_shadow", "fs_shadow", &skin_vb, false, Less, tri, None);
            // the frame times a fragment's factor (the floor's shadow, the blobs)
            let times = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
            // the floor again over itself (a hair nearer), its depth written: a strip on the same face (Jin-A's gloss,
            // the wall's reflection in the floor) does not take the factor again, the floor darkened once
            // (x 1 - alpha) as on the PS2
            let floor_shadow_pipeline = make("floor shadow", &static_layout, "vs_floor_shadow", "fs_floor_shadow", &static_vb, true, Less, tri, Some(wgpu::BlendState { color: times, alpha: keep }));
            let blended_shadow_pipeline =
                make("blended floor shadow", &static_layout, "vs_floor_shadow", "fs_floor_shadow", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: times, alpha: keep }));
            // blobs: the frame times the fragment's factor
            let blob_pipeline = make("blob shadows", &static_layout, "vs_world", "fs_blob", &static_vb, false, Less, tri, Some(wgpu::BlendState { color: times, alpha: keep }));
            // anti-aliased: the picture so far (with the HUD drawn under the fighters) back into the samples
            let reload = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("reload"),
                layout: Some(&reload_layout),
                vertex: wgpu::VertexState { module: &blit_shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format(device),
                    depth_write_enabled: Some(false),
                    depth_compare: Some(Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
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
                refraction: make("refractive surface", &static_layout, "vs_static", "fs_refraction", &static_vb, false, LessEqual, tri, None),
                reflection: make("reflection surface", &static_layout, "vs_static", "fs_reflection", &static_vb, false, LessEqual, tri, Some(blend)),
                skinned_pipeline,
                skinned_blend_pipelines,
                shadow_pipeline,
                floor_shadow_pipeline,
                blended_shadow_pipeline,
                blob_pipeline,
                static_pipeline,
                static_z_pipeline,
                static_fringe_pipeline,
                sky_pipeline,
                sky_depth_pipeline,
                sky_depth_biased,
                stage_blends,
                backdrop_pipeline,
                negative_pipeline,
                line_pipeline,
                doa2_shadow,
                strips_depth,
                strips_in_order,
                particle_alpha,
                particle_add,
                soft_alpha,
                soft_add,
                soft_sub,
                soft_under,
                reload,
            }
        };
        // (the frame's linear colour; its sRGB bytes where it has a plain view, else the same)
        let plain = config.format.remove_srgb_suffix();
        let texture_views = adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let gamma = if plain == config.format || config.view_formats.contains(&plain) || texture_views { plain } else { frame_format };
        let pipes = [make_pipes(frame_format, 1), make_pipes(gamma, 1)];
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let glow_add = [frame_format, gamma].map(|f| post("fs_glow", f, Some(wgpu::BlendState { color: add, alpha: keep })));
        // the anti-aliasing the scene's formats can have (and resolve)
        let samples_ok = |n: u32| {
            let ok = |f: wgpu::TextureFormat, resolve: bool| {
                let fl = adapter.get_texture_format_features(f).flags;
                fl.sample_count_supported(n) && (!resolve || fl.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE))
            };
            (n == 4 || device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)) && ok(frame_format, true) && ok(gamma, true) && ok(depth_format(&device), false)
        };
        let msaa_ok = [1, 2, 4].into_iter().filter(|&n| n == 1 || samples_ok(n)).collect();
        Ok(Self {
            reflection: None,
            refraction: None,
            mirrors: Vec::new(),
            globals_layout,
            instance,
            surface,
            offscreen,
            device,
            queue,
            config,
            frame_format,
            console_format,
            gamma_format: gamma,
            depth,
            globals,
            globals_group,
            texture_layout,
            bones_layout,
            sampler,
            sampler_filtered,
            sampler_smooth,
            sampler_tiled,
            sampler_u_clamped,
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
            doa2_shadows: Vec::new(),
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
            self.pipes = [(self.make_pipes)(self.frame_format, msaa), (self.make_pipes)(self.gamma_format, msaa)];
        }
        if s.soft_shadows != self.settings.soft_shadows {
            let side = if s.soft_shadows { SHADOW_MAP_SOFT } else { SHADOW_MAP };
            (self.shadow_map, self.shadow_map_group) = shadow_picture(&self.device, &self.texture_layout, &self.sampler_smooth, side);
        }
        self.set_vsync(s.vsync);
        self.settings = s;
    }

    /// The scene's target for the render scale and the anti-aliasing drawn in `format` (None at 1 without: the frame
    /// itself), made or remade for its size.
    fn scene_target(&mut self, format: wgpu::TextureFormat) -> Option<&SceneTarget> {
        let (scale, samples) = (self.settings.scale, self.settings.msaa);
        // A plain 3D view unavailable on the surface must render through an
        // internal texture, including at native resolution without MSAA.
        let surface_format = format == self.frame_format || format == self.overlay_format();
        if (scale - 1.0).abs() < 1e-3 && samples == 1 && surface_format {
            self.scene = None;
            return None;
        }
        let max = self.max_texture();
        let size = [((self.config.width as f32 * scale).round() as u32).clamp(1, max), ((self.config.height as f32 * scale).round() as u32).clamp(1, max)];
        if self.scene.as_ref().is_none_or(|t| t.size != size) {
            let overlay = [self.gamma_format];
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
                    format: depth_format(&self.device),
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
            t.msaa = Some((samples, format, make("scene samples", format), make("scene samples depth", depth_format(&self.device))));
        }
        self.scene.as_ref()
    }

    /// The glow's pipelines and targets, made or remade for its size.
    fn glow_target(&mut self, size: [u32; 2]) {
        if self.glow_pipes.is_none() {
            self.glow_pipes = Some((self.make_pipes)(GLOW, 1));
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
        let depth = make(depth_format(&self.device), wgpu::TextureUsages::RENDER_ATTACHMENT);
        self.glow = Some(Glow { size, views, groups, depth });
    }

    fn set_vsync(&mut self, on: bool) {
        let mode = if on { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.configure_surface();
        }
    }

    fn configure_surface(&self) {
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    /// All passes use the same swap chain. Flush writes on skipped frames so staging allocations retire.
    fn acquire_surface(&self) -> std::result::Result<wgpu::SurfaceTexture, &'static str> {
        use wgpu::CurrentSurfaceTexture::*;
        let surface = self.surface.as_ref().ok_or("suspended")?;
        let failure = match surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => return Ok(frame),
            Outdated => "outdated",
            Lost => "lost",
            Timeout => "timeout",
            Validation => "validation error",
            Occluded => "occluded",
        };
        self.queue.submit([]);
        if matches!(failure, "lost" | "outdated" | "validation error") {
            self.configure_surface();
        }
        Err(failure)
    }

    fn present(&self, frame: wgpu::SurfaceTexture) {
        self.queue.present(frame);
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
        match &self.surface {
            Some(s) => s.configure(&self.device, &self.config),
            None => self.offscreen = Some(make_offscreen(&self.device, &self.config)),
        }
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

    /// Preserve each authored texture address axis independently.
    pub fn texture_addressed(&self, width: u32, height: u32, rgba: &[u8], repeat: [bool; 2]) -> Arc<Texture> {
        if repeat[0] {
            if repeat[1] {
                self.texture_tiled(width, height, rgba)
            } else {
                self.texture(width, height, rgba)
            }
        } else {
            let s = &self.sampler_u_clamped[usize::from(repeat[1])];
            self.upload(width, height, rgba, [&s[0], &s[1], &s[2]])
        }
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
        let vbuf = self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST);
        let ibuf = self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX);
        let bones = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bones"),
            size: (MAX_BONES * 64) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light = self.buffer(bytemuck::cast_slice(&[[0.0f32; 4]; 8]), wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
        let bones_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bones"),
            layout: &self.bones_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: bones.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: light.as_entire_binding() }],
        });
        let count = indices.len() as u32;
        let blend_from = (blend_from as u32).min(count);
        let layers = layers.map(|l| (l as u32).clamp(blend_from, count));
        SkinnedModel {
            vbuf,
            ibuf,
            count,
            blend_from,
            layers: [layers[0], layers[1].max(layers[0])],
            bones,
            light,
            bones_group,
            texture,
            shadow: None,
            motion: Default::default(),
            early: Default::default(),
        }
    }

    /// VF4's per-fighter lighting environment. None restores the stage's lights.
    /// Kept separately from joints so facial deformation and motion smoothing cannot overwrite it.
    pub fn set_model_light(&self, model: &SkinnedModel, light: Option<StageLight>) {
        let mut values = [[0.0f32; 4]; 7];
        if let Some(light) = light {
            values[0] = light.ambient.extend(1.0).to_array();
            let more = light.more.unwrap_or([(Vec3::ZERO, Vec3::Y); 2]);
            for (i, (color, toward)) in [(light.key, light.toward), more[0], more[1]].into_iter().enumerate() {
                values[1 + i * 2] = toward.extend(0.0).to_array();
                values[2 + i * 2] = color.extend(0.0).to_array();
            }
        }
        self.queue.write_buffer(&model.light, 0, bytemuck::cast_slice(&values));
    }

    /// Dead or Alive 2's part's VU1 lighting (`kumite_assets::Character::part_lights`, lighting 7): its colour scale
    /// (with the alpha), its highlight's colour (128 = 1), the highlight's and the lights' scales and the highlight's power
    /// by the variant (L043: 4 and 6 none, 8 squared, 10 twice, 12 three times), by its program (character.md 12: 4,
    /// L328, no highlight and the lights' scale 1; 6, L3C8, the colour scale unlit).
    pub fn set_model_doa2(&self, model: &SkinnedModel, l: [f32; 11]) {
        let power = 2f32.powf(((l[9] - 6.0) * 0.5).max(0.0));
        let (z, w) = if l[10] == 4.0 { (0.0, 1.0) } else { (l[0], l[1]) };
        let unlit = if l[10] == 6.0 { 1.0 } else { 0.0 };
        let values = [[l[2], l[3], l[4], l[5]].map(|x| x / 128.0), [l[6] / 128.0, l[7] / 128.0, l[8] / 128.0, 0.0], [z, w, power, unlit]];
        self.queue.write_buffer(&model.light, 0, bytemuck::cast_slice(&values));
    }

    /// Dead or Alive 2's fighters' lights 0 and 1 (each towards the light, its colour) when they are not the stage's: 0x2D3308
    /// turns them after the stage's draw (an intro's or a win's camera light). None: the stage's.
    pub fn set_model_doa2_lights(&self, model: &SkinnedModel, lights: Option<[(Vec3, Vec3); 2]>) {
        let values = lights.map_or([[0.0; 4]; 4], |[a, b]| [a.0.extend(1.0), a.1.extend(0.0), b.0.extend(0.0), b.1.extend(0.0)].map(|v| v.to_array()));
        self.queue.write_buffer(&model.light, 3 * 16, bytemuck::cast_slice(&values));
    }

    /// The model's own shadow direction, toward its source. The floor and
    /// shadow atlas remain shared, so shadows from both fighters overlap normally.
    pub fn set_model_shadow(&self, model: &SkinnedModel, toward: Option<Vec3>) {
        let value = toward.filter(|v| v.is_finite() && v.y.abs() > 0.0001).map_or([0.0; 4], |v| [v.x / v.y, v.z / v.y, 0.0, 1.0]);
        self.queue.write_buffer(&model.light, 7 * 16, bytemuck::bytes_of(&value));
    }

    /// Give a model its shadow mesh (skinned to the model's joints).
    pub fn set_shadow(&self, model: &mut SkinnedModel, vertices: &[SkinVertex], indices: &[u32]) {
        let v = self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST);
        let i = self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX);
        model.shadow = (!indices.is_empty()).then_some((v, i, indices.len() as u32));
    }

    /// Update a deforming part within an existing combined shadow mesh.
    pub fn update_shadow_vertices(&self, model: &SkinnedModel, first: usize, vertices: &[SkinVertex]) {
        if let Some((buffer, _, _)) = &model.shadow {
            let at = (first * std::mem::size_of::<SkinVertex>()) as u64;
            let bytes = bytemuck::cast_slice(vertices);
            if at + bytes.len() as u64 <= buffer.size() {
                self.queue.write_buffer(buffer, at, bytes);
            }
        }
    }

    /// The next frame's blob shadows (Force, 0x800793B8): triangles on the floor (metres), each vertex's
    /// colour the amount (of 1) taken off the floor's displayed colour.
    pub fn set_blob_shadows(&mut self, vertices: Vec<StaticVertex>) {
        self.blobs = vertices;
    }

    /// The next frame's Dead or Alive 2 shadow chunks (0x2A2410), drawn in turn before the fighters: each its
    /// triangles in the world (closed, wound outward), every vertex's colour the frame's factor where it is inside.
    pub fn set_doa2_shadows(&mut self, chunks: Vec<Vec<LineVertex>>) {
        self.doa2_shadows = chunks;
    }

    /// A Tekken Tag model's own light 2 (towards it, its colour, 128 = 1), or the camera's: kept in its last bone.
    pub fn set_fill(&self, model: &SkinnedModel, fill: Option<(Vec3, Vec3)>) {
        let m = fill.map_or(Mat4::ZERO, |(toward, colour)| Mat4::from_cols(toward.extend(0.0), colour.extend(1.0), glam::Vec4::ZERO, glam::Vec4::ZERO));
        self.queue.write_buffer(&model.bones, ((MAX_BONES - 1) * 64) as u64, bytemuck::bytes_of(&m));
    }

    /// A skinned model's vertices from `first` on replaced (a Tekken 4 cloth's, moved each step); past its end: none.
    pub fn update_vertices(&self, model: &SkinnedModel, first: usize, vertices: &[SkinVertex]) {
        let (at, size) = ((first * std::mem::size_of::<SkinVertex>()) as u64, std::mem::size_of_val(vertices) as u64);
        if at + size <= model.vbuf.size() {
            self.queue.write_buffer(&model.vbuf, at, bytemuck::cast_slice(vertices));
        }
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
        self.make_mesh(vertices, indices, texture, wgpu::BufferUsages::VERTEX)
    }

    fn make_mesh(&self, vertices: &[StaticVertex], indices: &[u32], texture: Arc<Texture>, usage: wgpu::BufferUsages) -> StaticMesh {
        StaticMesh {
            hidden: false,
            mirror_plane: None,
            vbuf: self.buffer(bytemuck::cast_slice(vertices), usage),
            ibuf: self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX),
            count: indices.len() as u32,
            texture,
            sorted: None,
            blend: 0,
            late: false,
            first: false,
            shadowed: false,
            t4: false,
            flat: level(vertices),
            bounds: bounds(vertices),
            in_order: false,
        }
    }

    /// A world mesh with a reusable vertex buffer, for animated stage effects.
    pub fn dynamic_mesh(&self, vertices: &[StaticVertex], indices: &[u32], texture: Arc<Texture>) -> StaticMesh {
        self.make_mesh(vertices, indices, texture, wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST)
    }

    pub fn update_mesh(&self, mesh: &mut StaticMesh, vertices: &[StaticVertex]) {
        let bytes = bytemuck::cast_slice(vertices);
        if mesh.vbuf.size() != bytes.len() as u64 || !mesh.vbuf.usage().contains(wgpu::BufferUsages::COPY_DST) {
            return;
        }
        self.queue.write_buffer(&mesh.vbuf, 0, bytes);
        mesh.bounds = bounds(vertices);
        mesh.flat = level(vertices);
    }

    /// A mesh drawn without depth whose triangles are put in order each frame, the farthest first (the original
    /// hardware's ordering table, by each polygon's average depth): the backdrop drum, whose panels overlap.
    pub fn sorted_mesh(&self, vertices: &[StaticVertex], indices: &[u32], texture: Arc<Texture>) -> StaticMesh {
        let positions = vertices.iter().map(|v| Vec3::from_array(v.pos)).collect();
        let tris = indices.as_chunks::<3>().0.to_vec();
        StaticMesh {
            hidden: false,
            mirror_plane: None,
            vbuf: self.buffer(bytemuck::cast_slice(vertices), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
            ibuf: self.buffer(bytemuck::cast_slice(indices), wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST),
            count: indices.len() as u32,
            texture,
            sorted: Some((positions, tris)),
            blend: 0,
            late: false,
            first: false,
            shadowed: false,
            t4: false,
            flat: level(vertices),
            bounds: bounds(vertices),
            in_order: false,
        }
    }

    /// A sorted mesh's vertices moved (as many as it was made with: a stage's turning part).
    pub fn move_mesh(&self, m: &mut StaticMesh, vertices: &[StaticVertex]) {
        let Some((positions, _)) = m.sorted.as_mut().filter(|s| s.0.len() == vertices.len()) else { return };
        m.hidden = false;
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for (p, v) in positions.iter_mut().zip(vertices) {
            *p = Vec3::from_array(v.pos);
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        m.bounds = [lo, hi];
        self.queue.write_buffer(&m.vbuf, 0, bytemuck::cast_slice(vertices));
    }

    /// A sorted mesh's triangles far to near under `view_proj` (stable: ties keep their order).
    fn sort_mesh(&self, m: &StaticMesh, view_proj: Mat4, cull: bool, eye: Vec3) {
        let Some((pos, tris)) = &m.sorted else { return };
        // Tekken 4 preserves strip order. Test the eye against the face
        // in world space, including triangles that cross the near plane.
        if m.t4 {
            let mut indices = Vec::with_capacity(m.count as usize);
            for t in tris {
                let [a, b, c] = t.map(|i| pos[i as usize]);
                if !cull || (b - a).cross(c - a).dot(eye - a) >= 0.0 {
                    indices.extend_from_slice(t);
                }
            }
            indices.resize(m.count as usize, 0);
            self.queue.write_buffer(&m.ibuf, 0, bytemuck::cast_slice(&indices));
            return;
        }
        let clip: Vec<glam::Vec4> = pos.iter().map(|p| view_proj * p.extend(1.0)).collect();
        // the original hardware's NCLIP: a panel seen from behind (reversed on screen) is not drawn, so from outside
        // the drum its near side does not cover the far one
        let facing = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| clip[i as usize]);
            if !cull || a.w <= 0.0 || b.w <= 0.0 || c.w <= 0.0 {
                return true;
            }
            let (a, b, c) = (a.truncate().truncate() / a.w, b.truncate().truncate() / b.w, c.truncate().truncate() / c.w);
            (b - a).perp_dot(c - a) >= 0.0
        };
        let mut order: Vec<(f32, [u32; 3])> = tris.iter().filter(|t| facing(t)).map(|t| (t.iter().map(|&i| clip[i as usize].w).sum::<f32>(), *t)).collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut indices: Vec<u32> = order.into_iter().flat_map(|(_, t)| t).collect();
        // (culled ones: degenerate triangles in their places)
        indices.resize(m.count as usize, 0);
        self.queue.write_buffer(&m.ibuf, 0, bytemuck::cast_slice(&indices));
    }

    fn buffer(&self, data: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: data, usage })
    }

    /// Draw one frame: sky meshes first (camera-centred, no depth), then static meshes, the overlay's "under"
    /// part, then characters, particles and the debug `lines`; then the `overlay`, and present.
    #[allow(clippy::too_many_arguments)] // one frame's independent parts
    pub fn render_with(
        &mut self,
        cam: &Camera,
        sky: &[&StaticMesh],
        statics: &[&StaticMesh],
        models: &[&SkinnedModel],
        particles: Option<&Particles>,
        lines: &[LineVertex],
        mut overlay: Option<&mut dyn Overlay>,
    ) -> Result<RenderStats> {
        let mut stats = RenderStats::default();
        let frame = if self.surface.is_some() {
            match self.acquire_surface() {
                Ok(frame) => Some(frame),
                Err(_) => return Ok(RenderStats { skipped: 1, ..stats }),
            }
        } else {
            None
        };
        let cam = &self.smooth_camera(cam);
        let proj = cam.projection(self.aspect());
        let view = cam.view();
        let sky_view_proj = proj * Mat4::from_scale(Vec3::new(1.0, cam.sky_y_scale, 1.0)) * view * cam.sky;
        // Skip off-screen Tekken 4 meshes before sorting and uploading their triangle lists.
        // Keep the original order, shadow receivers, frame copies and nonlinear drum rows.
        let planes = arena_planes(sky_view_proj);
        let paints_glow = sky.iter().any(|m| !m.hidden && m.blend == 1 && !m.flat);
        let active;
        let sky = if sky.iter().any(|m| m.hidden || m.t4) {
            active = sky.iter().copied().filter(|m| !m.hidden && (!m.t4 || cam.sky_rows || m.shadowed || m.blend == 5 || !outside_arena_view(m.bounds, &planes))).collect::<Vec<_>>();
            active.as_slice()
        } else {
            sky
        };
        let sky_eye = cam.sky.inverse().transform_point3(cam.eye);
        for m in sky {
            self.sort_mesh(m, sky_view_proj, cam.sky_cull, sky_eye);
        }
        // Tekken Tag's shadows: their darkening, when there are some to draw
        let map_shadow = cam.shadow.filter(|s| s.toward.y > 0.01).and_then(|s| s.alpha);
        // (its picture about the fighters, reaching its half size past each, as the PS2's one about each fighter)
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
        let (centre, half) = cam.shadow.and_then(|s| s.around).map_or((cam.target, SHADOW_HALF), |[a, b]| ((a + b) / 2.0, SHADOW_HALF + flat(a - b).length() / 2.0));
        // VF4/TTT modulation and blending use the displayed colour bytes.
        // A surface without a plain view uses the internal gamma target.
        let gamma = cam.gamma && !self.gamma_format.is_srgb();
        let g = Globals {
            reflection_clip: [0.0; 4],
            view_proj: (proj * view).to_cols_array_2d(),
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
            sky_eye: sky_eye.extend(f32::from(u8::from(cam.sky_rows))).to_array(),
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
                [lin(c[0]), lin(c[1]), lin(c[2]), cam.fog_inverse.unwrap_or(1.0)]
            }),
            gamma: [f32::from(u8::from(gamma)), f32::from(u8::from(cam.sky_scene)), 0.0, 0.0],
            grass_grid: cam.grass.map_or([0.0; 4], |l| [l.first[0], l.first[1], l.cell[0], l.cell[1]]),
            grass_info: cam.grass.map_or([0.0; 4], |l| [l.row as f32, l.rows as f32, l.size, 1.0]),
            grass: cam.grass.map_or([[0.0; 4]; GRASS], |l| l.moves),
            fog_line: cam.fog.map_or([0.0; 4], |(_, l)| [l[0], l[1], l[2], if cam.fog_inverse.is_some() { 2.0 } else { 1.0 }]),
            enhance: [f32::from(u8::from(self.settings.soft_shadows)), 0.0, 0.0, 0.0],
            floor_grid: cam.floor_shades.map_or([0.0; 4], |f| [f.centre[0], f.centre[1], f.tile, (self.config.height as f32 * self.settings.scale).round().max(1.0) / 480.0]),
            floor_shades: std::array::from_fn(|i| std::array::from_fn(|k| cam.floor_shades.and_then(|f| f.shades.get(4 * i + k).copied()).map_or(0.0, f32::from))),
            env_turn: cam.env_turn.map_or([1.0, 0.0, 0.0, 0.0], |t| [t.cos(), t.sin(), 1.0, proj.y_axis.y / proj.x_axis.x]),
        };
        self.reflect(cam, &g, statics, models);
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));

        let frame_view = match &frame {
            Some(f) => f.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(self.frame_format), ..Default::default() }),
            None => self.offscreen.as_ref().context("no render target")?.create_view(&Default::default()),
        };
        // the 3D (and the HUD under the fighters) into the scene's target at the render scale, or the frame
        let overlay_format = self.overlay_format();
        // (the texture filter: 0 sharp, 1 smooth, 2 filtered)
        let smooth = if self.settings.mipmaps { 2 } else { usize::from(self.settings.smooth_textures) };
        let gamma_format = self.gamma_format;
        let scene = self.scene_target(if gamma { gamma_format } else { self.frame_format }).map(|t| {
            let ov = wgpu::TextureViewDescriptor { format: Some(gamma_format), ..Default::default() };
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
        if let (Some(s), Some((_, size))) = (&source, rect)
            && self.previous.as_ref().is_none_or(|p| p.0.size() != size || p.0.format() != s.format())
        {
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
        // anti-aliased: the passes draw into the samples, resolved into the scene's target
        let msaa = self.scene.as_ref().and_then(|t| t.msaa.as_ref().map(|m| (m.2.clone(), m.3.clone(), t.reload[usize::from(gamma)].clone())));
        // the glow's pipelines and targets, wanted with something added to glow
        let glows = self.settings.glow
            && (particles.is_some_and(|p| !p.additive.is_empty() || !p.soft_add.is_empty() || !p.flat_add.is_empty() || p.sheets.iter().any(|s| !s.2.is_empty()))
                || paints_glow
                || statics.iter().any(|m| m.blend == 1 && !m.flat));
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
        let line_buf = (!lines.is_empty()).then(|| self.buffer(bytemuck::cast_slice(lines), wgpu::BufferUsages::VERTEX));
        let blobs = std::mem::take(&mut self.blobs);
        let blob_buf = (!blobs.is_empty()).then(|| (self.buffer(bytemuck::cast_slice(&blobs), wgpu::BufferUsages::VERTEX), blobs.len() as u32));
        let chunks = std::mem::take(&mut self.doa2_shadows);
        let doa2_shadow_buf = (!chunks.is_empty()).then(|| {
            let ranges: Vec<std::ops::Range<u32>> = chunks
                .iter()
                .scan(0u32, |at, c| {
                    let r = *at..*at + c.len() as u32;
                    *at = r.end;
                    Some(r)
                })
                .collect();
            (self.buffer(bytemuck::cast_slice(&chunks.concat()), wgpu::BufferUsages::VERTEX), ranges)
        });
        let stencil = depth_format(&self.device).has_stencil_aspect();
        let flat_bufs: Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)> = particles
            .map(|p| {
                [(&pipes.particle_alpha, p.flat_alpha), (&pipes.particle_add, p.flat_add)]
                    .into_iter()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(pipe, v)| (pipe, self.buffer(bytemuck::cast_slice(v), wgpu::BufferUsages::VERTEX), v.len() as u32))
                    .collect()
            })
            .unwrap_or_default();
        let bufs = |list: Vec<(&'static str, &[StaticVertex])>| -> Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)> {
            let pipe = |k: &str| match k {
                "alpha" => &pipes.particle_alpha,
                "add" => &pipes.particle_add,
                "soft_alpha" => &pipes.soft_alpha,
                "soft_sub" => &pipes.soft_sub,
                _ => &pipes.soft_add,
            };
            list.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (pipe(k), self.buffer(bytemuck::cast_slice(v), wgpu::BufferUsages::VERTEX), v.len() as u32)).collect()
        };
        // the atlas's, then each sheet's
        let particle_bufs: Vec<(&Texture, Vec<(&wgpu::RenderPipeline, wgpu::Buffer, u32)>)> = particles
            .map(|p| {
                let mut out = vec![(p.texture, bufs(vec![("alpha", p.alpha), ("add", p.additive), ("soft_alpha", p.soft_alpha), ("soft_add", p.soft_add)]))];
                out.extend(p.sheets.iter().map(|(t, a, b, c)| (&**t, bufs(vec![("soft_alpha", a), ("soft_add", b), ("soft_sub", c)]))));
                out
            })
            .unwrap_or_default();
        let under_bufs: Vec<(&Texture, wgpu::Buffer, u32)> = particles
            .map(|p| p.under.iter().filter(|(_, v)| !v.is_empty()).map(|(t, v)| (&**t, self.buffer(bytemuck::cast_slice(v), wgpu::BufferUsages::VERTEX), v.len() as u32)).collect())
            .unwrap_or_default();
        let overlay_view = || -> Result<wgpu::TextureView> {
            let desc = wgpu::TextureViewDescriptor { format: Some(self.overlay_format()), ..Default::default() };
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
                    stencil_ops: stencil.then_some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Discard }),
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
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        };
        // (a drum drawn first is no model over the floor: a wall, a drum around the camera)
        let sky_depth = cam.sky_depth && !cam.sky_first;
        {
            let mut pass = begin(&mut enc, pass_desc("stage", true));
            pass.set_bind_group(0, &self.globals_group, &[]);
            // the 2D pictures behind everything, their 4:3 picture's x brought to the window's
            let squeeze = (4.0 / 3.0) / self.aspect();
            for (texture, vertices) in &self.backdrop {
                let vertices: Vec<StaticVertex> = vertices.iter().map(|v| StaticVertex { pos: [v.pos[0] * squeeze, v.pos[1], 0.0], ..*v }).collect();
                let vbuf = self.buffer(bytemuck::cast_slice(&vertices), wgpu::BufferUsages::VERTEX);
                pass.set_pipeline(&pipes.backdrop_pipeline);
                pass.set_bind_group(1, texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.draw(0..vertices.len() as u32, 0..1);
                stats.draw_calls += 1;
            }
            pass.set_pipeline(&pipes.sky_pipeline);
            for m in sky.iter().filter(|m| m.first) {
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
            // the drum goes after the floor without depth (the game's OT 1010 vs 1021), or first on the stage
            // stages.json names; a model with depth after the floor, against its depth
            // (a Tekken 4 underlay first, without depth: the floors drawn after cover it; its batches at Z 0 with it,
            // in their order: the GS's GEQUAL passes them only under what has depth)
            for m in sky.iter().filter(|m| matches!(m.blend, 7 | 21..=23)) {
                let pipeline = if m.blend == 7 { Some(&pipes.sky_pipeline) } else { pipes.stage_blends.get(usize::from(m.blend) - 12) };
                let Some(pipeline) = pipeline else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
            }
            let drum = if sky_depth { &pipes.sky_depth_pipeline } else { &pipes.sky_pipeline };
            let order = if cam.sky_first { [(drum, sky), (&pipes.static_pipeline, statics)] } else { [(&pipes.static_pipeline, statics), (drum, sky)] };
            for (pipeline, meshes) in order {
                // (the grass's full texels: a sky mesh's cut as the drum's)
                let full = if std::ptr::eq(pipeline, &pipes.static_pipeline) { &pipes.static_z_pipeline } else { pipeline };
                for (blend, pipeline) in [(0, pipeline), (5, pipeline), (4, full), (12, &pipes.sky_depth_biased)] {
                    pass.set_pipeline(pipeline);
                    for m in meshes.iter().filter(|m| m.blend == blend && !m.late && !m.first && !m.in_order) {
                        let group = match (m.blend, &self.previous) {
                            (5, Some(p)) => &p.1,
                            (5, None) => continue,
                            _ => m.texture.group(smooth),
                        };
                        pass.set_bind_group(1, group, &[]);
                        pass.set_vertex_buffer(0, m.vbuf.slice(..));
                        pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.count, 0, 0..1);
                        stats.draw_calls += 1;
                        stats.triangles += m.count / 3;
                    }
                }
            }
            for m in statics.iter().filter(|m| m.in_order && m.blend <= 3 && !m.late && !m.first) {
                let Some(pipeline) = (if m.blend == 0 { Some(&pipes.static_pipeline) } else { pipes.strips_in_order.get(usize::from(m.blend) - 1) }) else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
        }
        // the stage's added, multiplying and blended strips (Tekken Tag's), over the stage it lights, shades or fades
        // (the grass's blended texels after the floor's strips: the PS2 draws every cell's ground, its overlay and its
        // painted shadow (ALPHA 0x89) before any cell's grass)
        let statics_in_order = statics.iter().filter(|m| m.blend != 4).chain(statics.iter().filter(|m| m.blend == 4));
        let strips: Vec<(usize, &StaticMesh)> = statics_in_order.map(|m| (0, *m)).chain(sky.iter().map(|m| (3, *m))).filter(|(_, m)| matches!(m.blend, 1..=4) && !m.late && !m.in_order).collect();
        // (then the late meshes: opaque with the stage's depth, then their own strips)
        let late = sky.iter().filter(|m| m.late);
        let late = late.clone().filter(|m| matches!(m.blend, 0 | 4)).map(|m| (usize::MAX, *m)).chain(late.filter(|m| matches!(m.blend, 1..=3)).map(|m| (3, *m)));
        // (then a Tekken 4 arena's masks and the passes reading them, in their order)
        let masked = sky.iter().filter(|m| matches!(m.blend, 10 | 11 | 13)).map(|m| (3, *m));
        // (and the frame's alpha under the masks 1 again: what draws later reads it)
        let masked = masked.chain(sky.iter().filter(|m| m.blend == 10).map(|m| (9, *m)));
        let strips: Vec<(usize, &StaticMesh)> = strips.into_iter().chain(late).chain(masked).collect();
        // (a Tekken 4 arena's strips after the fighters: the PS2 draws the fighters first, then the arena over them by
        // depth, Jungle's stream over the feet in it, GS dump t4fx23)
        let (t4_strips, strips): (Vec<(usize, &StaticMesh)>, Vec<(usize, &StaticMesh)>) = strips.into_iter().partition(|(_, m)| m.t4);
        let draw_strips = |pass: &mut wgpu::RenderPass<'static>, strips: &[(usize, &StaticMesh)], stats: &mut RenderStats| {
            for &(base, m) in strips {
                let opaque = if sky_depth { &pipes.sky_depth_pipeline } else { &pipes.sky_pipeline };
                let pipeline = match (base, m.blend) {
                    (usize::MAX, _) => Some(opaque),
                    // the grass's other texels (a sky mesh's were cut with the drum)
                    (0, 4) => Some(&pipes.static_fringe_pipeline),
                    (_, 4) => None,
                    (9, _) => pipes.stage_blends.get(8),
                    (3, 1..=3) if m.t4 => pipes.stage_blends.get(8 + usize::from(m.blend)),
                    (_, 10 | 11) => pipes.stage_blends.get(usize::from(m.blend) - 4),
                    (_, 13) => pipes.stage_blends.get(12),
                    _ => pipes.stage_blends.get(base + usize::from(m.blend) - 1),
                };
                let Some(pipeline) = pipeline else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
        };
        if !strips.is_empty() {
            let mut pass = begin(&mut enc, ("stage strips", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
            pass.set_bind_group(0, &self.globals_group, &[]);
            draw_strips(&mut pass, &strips, &mut stats);
        }
        if let Some(reflection) = self.reflection.as_ref().filter(|_| cam.reflection.is_some()) {
            let mut pass = begin(&mut enc, ("reflection surfaces", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
            pass.set_pipeline(&pipes.reflection);
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(1, &reflection.group, &[]);
            for m in statics.iter().filter(|m| m.blend == 16) {
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
        }
        // the characters' opaque primitives, then their blended layers
        let draw_skinned = |pass: &mut wgpu::RenderPass<'static>, models: &[&SkinnedModel], stats: &mut RenderStats| {
            pass.set_pipeline(&pipes.skinned_pipeline);
            for m in models {
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_bind_group(2, &m.bones_group, &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.blend_from, 0, 0..1);
                stats.draw_calls += 1;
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
                }
            }
        };
        let (early, front): (Vec<&SkinnedModel>, Vec<&SkinnedModel>) = models.iter().partition(|m| m.early.load(std::sync::atomic::Ordering::Relaxed));
        if !early.is_empty() {
            let mut pass = begin(&mut enc, ("early models", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
            pass.set_bind_group(0, &self.globals_group, &[]);
            draw_skinned(&mut pass, &early, &mut stats);
        }
        // the 2D drawn behind the fighters, then the fighters over it
        let mut under = |enc: &mut wgpu::CommandEncoder| -> Result<()> {
            let Some(o) = overlay.as_deref_mut() else { return Ok(()) };
            resolve(enc);
            match &scene {
                Some((_, ov, _, size)) => o.draw_under(&self.device, &self.queue, enc, ov, *size, size[0] as f32 / self.config.width as f32),
                None => o.draw_under(&self.device, &self.queue, enc, &overlay_view()?, [self.config.width, self.config.height], 1.0),
            }
            if let Some((_, _, group)) = &msaa {
                let mut pass = begin(enc, ("reload", wgpu::LoadOp::Load, wgpu::LoadOp::Load));
                pass.set_pipeline(&pipes.reload);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            Ok(())
        };
        // (a Tekken 4 arena's: after its strips, below)
        if t4_strips.is_empty() {
            under(&mut enc)?;
        }
        if map_shadow.is_some() {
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
            if map_shadow.is_none() && cam.shadow.is_some_and(|s| s.toward.y > 0.01) {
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
            if cam.strips_depth {
                pass.set_pipeline(&pipes.strips_depth);
                for m in statics.iter().filter(|m| matches!(m.blend, 1..=3) && !m.late && !m.in_order) {
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
                }
            }
            pass.set_pipeline(&pipes.soft_under);
            for (texture, buf, n) in &under_bufs {
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..*n, 0..1);
                stats.draw_calls += 1;
                stats.triangles += n / 3;
            }
            pass.set_stencil_reference(0x80);
            draw_skinned(&mut pass, &front, &mut stats);
            draw_strips(&mut pass, &t4_strips, &mut stats);
            // Dead or Alive 2's shadows after the fighters, as the GS draws them (M12): not on the fighters' marked pixels
            if let (Some(pipelines), Some((buf, ranges))) = (&pipes.doa2_shadow, &doa2_shadow_buf) {
                pass.set_stencil_reference(1);
                pass.set_vertex_buffer(0, buf.slice(..));
                for r in ranges {
                    for p in pipelines {
                        pass.set_pipeline(p);
                        pass.draw(r.clone(), 0..1);
                        stats.draw_calls += 1;
                    }
                }
            }
            // a Tekken 4 arena's strips (trees, fences, lights) would cover the 2D behind the fighters: it goes over them
            // shortcut: the fighters no longer cover that 2D on these arenas; upgrade: a depth-tested 2D (ttt.rs's HUD)
            if !t4_strips.is_empty() {
                drop(pass);
                under(&mut enc)?;
                pass = begin(&mut enc, pass_desc("characters", false));
                pass.set_bind_group(0, &self.globals_group, &[]);
            }
            // Dead or Alive 2's stage's listed batches (0x250008's 0x2AA4F0) after the fighters and the shadows, in the
            // statics' order: stage 38's water no longer takes the shadows (they fall on the pit's floor, outside their slab)
            for m in statics.iter().filter(|m| m.in_order && m.late && m.blend <= 3) {
                let Some(pipeline) = (if m.blend == 0 { Some(&pipes.static_pipeline) } else { pipes.strips_in_order.get(usize::from(m.blend) - 1) }) else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, m.texture.group(smooth), &[]);
                pass.set_vertex_buffer(0, m.vbuf.slice(..));
                pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..m.count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += m.count / 3;
            }
            // Water composites after the bodies: submerged limbs come from
            // the underwater capture, above-water geometry keeps its depth.
            for (blend, target, pipeline) in [(17, &self.refraction, &pipes.refraction), (18, &self.reflection, &pipes.reflection)] {
                if let Some(target) = target {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, &target.group, &[]);
                    for m in statics.iter().filter(|m| m.blend == blend) {
                        pass.set_vertex_buffer(0, m.vbuf.slice(..));
                        pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.count, 0, 0..1);
                        stats.draw_calls += 1;
                        stats.triangles += m.count / 3;
                    }
                }
            }
            for (plane, target) in &self.mirrors {
                pass.set_pipeline(&pipes.reflection);
                pass.set_bind_group(1, &target.group, &[]);
                for m in statics.iter().filter(|m| m.mirror_plane.is_some_and(|p| (p - *plane).abs().max_element() < 0.01)) {
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
                    stats.triangles += m.count / 3;
                }
            }
            // Fences must blend with the fighters as well as the background.
            // Drawing them with the early stage strips would put even a far
            // foreground rail behind a fighter, regardless of its opacity.
            let forward = (cam.target - cam.eye).normalize_or_zero();
            let mut fences: Vec<_> = statics.iter().filter(|m| matches!(m.blend, 14 | 15)).collect();
            let depth = |m: &&&StaticMesh| ((m.bounds[0] + m.bounds[1]) * 0.5 - cam.eye).dot(forward);
            fences.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
            if let Some(pipeline) = pipes.stage_blends.get(2).filter(|_| !fences.is_empty()) {
                pass.set_pipeline(pipeline);
                for m in fences {
                    pass.set_pipeline(if m.blend == 15 { &pipes.stage_blends[0] } else { pipeline });
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
                    stats.triangles += m.count / 3;
                }
            }
            // Tekken Tag's: the floor darkened under the shadow picture, after the fighters: its depth, a hair nearer
            // than the floor's, would hide their feet where they meet it
            if map_shadow.is_some() {
                pass.set_pipeline(&pipes.floor_shadow_pipeline);
                pass.set_bind_group(1, &self.shadow_map_group, &[]);
                // (a mesh wholly off the picture would only be multiplied by 1: #418, 5616 meshes on stage 0)
                // (and a Tekken 4 arena's floors, `shadowed`: the solid ones' overlapping layers darkened once, by the
                // depth; the blended ones (9) after, their depth not written)
                for m in
                    statics.iter().filter(|m| !matches!(m.blend, 15..=19) && !off_shadow_picture(m.bounds, cam.floor, g.shadow, g.shadow_map)).chain(sky.iter().filter(|m| m.shadowed && m.blend != 9))
                {
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
                }
                pass.set_pipeline(&pipes.blended_shadow_pipeline);
                for m in sky.iter().filter(|m| m.shadowed && m.blend == 9) {
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                    stats.draw_calls += 1;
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
                let vbuf = self.buffer(bytemuck::cast_slice(&[v(-1.0, -1.0), v(3.0, -1.0), v(-1.0, 3.0)]), wgpu::BufferUsages::VERTEX);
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
        if let (true, Some(gp), Some(gl)) = (glows, self.glow_pipes.as_ref(), self.glow.as_ref()) {
            let target = |enc: &mut wgpu::CommandEncoder, label, view: &wgpu::TextureView, depth: Option<wgpu::LoadOp<f32>>, colour: wgpu::LoadOp<wgpu::Color>| {
                enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: colour, store: wgpu::StoreOp::Store } })],
                    depth_stencil_attachment: depth.map(|load| wgpu::RenderPassDepthStencilAttachment {
                        view: &gl.depth,
                        depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }),
                        stencil_ops: depth_format(&self.device).has_stencil_aspect().then_some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Discard }),
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime()
            };
            let black = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
            {
                let mut pass = target(&mut enc, "glow depth", &gl.views[0], Some(wgpu::LoadOp::Clear(1.0)), black);
                pass.set_bind_group(0, &self.globals_group, &[]);
                pass.set_pipeline(&gp.static_pipeline);
                for m in statics.iter().filter(|m| matches!(m.blend, 0 | 4)) {
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
                }
                pass.set_pipeline(&gp.skinned_pipeline);
                for m in models {
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_bind_group(2, &m.bones_group, &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.blend_from, 0, 0..1);
                }
            }
            {
                let mut pass = target(&mut enc, "glow", &gl.views[0], Some(wgpu::LoadOp::Load), black);
                pass.set_bind_group(0, &self.globals_group, &[]);
                for (base, m) in statics.iter().map(|m| (0, *m)).chain(sky.iter().map(|m| (3, *m))).filter(|(_, m)| m.blend == 1 && !m.flat) {
                    let Some(pipeline) = gp.stage_blends.get(base) else { continue };
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, m.texture.group(smooth), &[]);
                    pass.set_vertex_buffer(0, m.vbuf.slice(..));
                    pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.count, 0, 0..1);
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
                    }
                }
                for (texture, bufs) in &particle_bufs {
                    pass.set_bind_group(1, &texture.bind_group, &[]);
                    for (pipe, buf, n) in bufs {
                        let Some(g) = added(pipe) else { continue };
                        pass.set_pipeline(g);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..*n, 0..1);
                    }
                }
            }
            for (k, pipeline) in self.glow_blur.iter().enumerate() {
                let mut pass = target(&mut enc, "glow blur", &gl.views[1 - k], None, black);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &gl.groups[k], &[]);
                pass.draw(0..3, 0..1);
            }
            let mut pass = target(&mut enc, "glow add", resolved.as_ref().unwrap_or(&view_tex), None, wgpu::LoadOp::Load);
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
        self.queue.submit([enc.finish()]);
        // (shown before the readback: a failed capture does not drop the frame)
        if let Some(f) = frame {
            self.present(f);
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

    /// Read back the last offscreen frame as tightly packed RGBA8 (headless mode only).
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
            format: depth_format(device),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tekken4_arena_culling_keeps_straddling_and_depth_overridden_meshes() {
        let planes = arena_planes(glam::camera::rh::proj::directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 100.0));
        let outside = |p, q| super::outside_arena_view([p, q], &planes);
        for dir in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y] {
            let p = dir * 4.0 - Vec3::Z * 2.0;
            assert!(outside(p - Vec3::splat(0.5), p + Vec3::splat(0.5)));
            let q = dir * 2.0 - Vec3::Z * 2.0;
            assert!(!outside(q - Vec3::ONE, q + Vec3::ONE));
        }
        assert!(outside(Vec3::new(-0.1, -0.1, 1.0), Vec3::ONE));
        assert!(!outside(-Vec3::ONE, Vec3::ONE));
        assert!(!outside(-Vec3::Z * 201.0, -Vec3::Z * 200.0));
        assert!(!outside(Vec3::new(-50.0, -1.0, -4.0), Vec3::new(50.0, 1.0, -2.0)));
    }

    #[test]
    fn gles_startup_shader_avoids_unsupported_interpolation() {
        assert!(!super::scene_shader(wgpu::Backend::Gl).contains("@interpolate(linear)"));
        assert!(super::scene_shader(wgpu::Backend::Vulkan).contains("@interpolate(linear)"));
    }

    #[test]
    fn android_backend_order_respects_explicit_restrictions() {
        use wgpu::Backends as B;
        let order = |allowed| android_backends(allowed).collect::<Vec<_>>();
        assert_eq!(order(B::all()), [B::VULKAN, B::GL]);
        assert_eq!(order(B::VULKAN), [B::VULKAN]);
        assert_eq!(order(B::GL), [B::GL]);
        assert!(order(B::empty()).is_empty());
    }

    #[test]
    fn particle_workaround_is_specific_to_android_adreno() {
        for backend in [wgpu::Backend::Gl, wgpu::Backend::Vulkan, wgpu::Backend::Metal, wgpu::Backend::BrowserWebGpu] {
            for (android, name) in [(true, "Mali-G78"), (true, "PowerVR"), (true, "Android Emulator OpenGL ES Translator"), (false, "Adreno (TM) 640")] {
                assert_eq!(scene_program(backend, android, name), (scene_shader(backend), "vs_particle"));
            }
        }
        for backend in [wgpu::Backend::Vulkan, wgpu::Backend::Gl] {
            for name in ["Adreno (TM) 619", "QUALCOMM ADRENO 730"] {
                let (shader, entry) = scene_program(backend, true, name);
                assert_eq!(entry, "vs_particle_adreno");
                assert!(shader.contains("fn vs_particle_adreno("));
                assert_eq!(shader.contains("@interpolate(linear)"), backend != wgpu::Backend::Gl);
            }
        }
    }

    use super::*;

    #[test]
    fn inactive_stage_copies_skip_draws_and_return_when_moved() {
        let Ok(mut renderer) = Renderer::headless(32, 32) else { return };
        let vertices = [[-2.0, -2.0], [2.0, -2.0], [0.0, 2.0]].map(|[x, y]| StaticVertex { pos: [x, y, -2.0], uv: [0.0; 2], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] });
        let mut mesh = renderer.sorted_mesh(&vertices, &[0, 1, 2], renderer.texture(1, 1, &[255; 4])).t4(true);
        let camera = Camera::new(Vec3::ZERO, -Vec3::Z, 45f32.to_radians());
        let draw = |r: &mut Renderer, sky: &[&StaticMesh]| {
            let stats = r.render_with(&camera, sky, &[], &[], None, &[], None).unwrap();
            (stats.draw_calls, r.capture().unwrap().rgba)
        };
        let empty = draw(&mut renderer, &[]);
        let shown = draw(&mut renderer, &[&mesh]);
        assert!(shown.0 > empty.0 && shown.1 != empty.1);
        mesh.set_hidden(true);
        assert_eq!(draw(&mut renderer, &[&mesh]), empty);
        mesh.set_hidden(false);
        assert_eq!(draw(&mut renderer, &[&mesh]), shown);
        mesh.set_hidden(true);
        renderer.move_mesh(&mut mesh, &vertices);
        assert_eq!(draw(&mut renderer, &[&mesh]), shown);
        let mut offscreen = vertices;
        for v in &mut offscreen {
            v.pos[0] += 50.0;
        }
        renderer.move_mesh(&mut mesh, &offscreen);
        assert_eq!(draw(&mut renderer, &[&mesh]), empty);
        renderer.move_mesh(&mut mesh, &vertices);
        assert_eq!(draw(&mut renderer, &[&mesh]), shown);
    }

    #[test]
    fn gamma_lighting_survives_a_surface_without_alternate_views() {
        let Ok(mut renderer) = Renderer::headless(32, 32) else { return };
        if renderer.gamma_format.is_srgb() {
            return; // This backend also lacks alternate internal texture views.
        }
        let vertices = [[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]].map(|[x, y]| StaticVertex {
            pos: [x, y, -2.0],
            uv: [0.0; 2],
            color: [0.5, 0.5, 0.5, 1.0],
            cell: [0.0; 4],
            normal: [0.0, 0.0, 0.0, 16.0],
        });
        let mesh = renderer.static_mesh(&vertices, &[0, 1, 2, 0, 2, 3], renderer.texture(1, 1, &[128, 128, 128, 255]));
        let views = renderer.config.view_formats.clone();
        for (scale, msaa) in [(1.0, 1), (1.5, 1), (1.0, 4)] {
            renderer.set_settings(RenderSettings { scale, msaa, ..Default::default() });
            for gamma in [false, true] {
                let mut camera = Camera::new(Vec3::ZERO, -Vec3::Z, 45f32.to_radians());
                camera.gamma = gamma;
                let mut values = Vec::new();
                for fallback in [false, true] {
                    renderer.config.view_formats = if fallback { Vec::new() } else { views.clone() };
                    renderer.scene = None;
                    renderer.render_with(&camera, &[], &[&mesh], &[], None, &[], None).unwrap();
                    values.push(renderer.capture().unwrap().rgba[(16 * 32 + 16) * 4]);
                    if fallback && gamma {
                        assert!(renderer.scene.is_some(), "gamma fallback needs an intermediate colour target");
                    }
                }
                assert!(values[0].abs_diff(values[1]) <= 1, "scale {scale}, msaa {msaa}, gamma {gamma}: {values:?}");
                if gamma {
                    assert!(values[1].abs_diff(64) <= 1, "128 * 0.5 must remain 64 in the displayed colour space: {values:?}");
                }
            }
        }
    }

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

    /// A roll turns the picture anticlockwise: what is to the right of the target goes up.
    #[test]
    fn roll_raises_the_right() {
        let cam = Camera { roll: 0.2, ..Camera::new(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 0.0), 0.8) };
        let p = cam.view().transform_point3(Vec3::new(1.0, 1.0, 0.0));
        assert!(p.x > 0.9 && p.y > 0.15 && (p.z + 5.0).abs() < 1e-5, "{p:?}");
    }
}

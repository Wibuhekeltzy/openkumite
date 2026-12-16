// OpenKumite shaders. Positions are in the converted assets' space (metres, y up).

struct Globals {
    reflection_clip: vec4<f32>,
    view_proj: mat4x4<f32>,
    sky_view_proj: mat4x4<f32>,
    floor: mat4x4<f32>,
    light_dir: vec4<f32>,
    // the hit light (0x80039F0C): colour × strength, and where it is (metres)
    hit_colour: vec4<f32>,
    hit_pos: vec4<f32>,
    // the stage meshes kept inside x0..x1, z0..z1 (metres) when x0 < x1: the floor's finite patch
    floor_clip: vec4<f32>,
    eye: vec4<f32>,
    forward: vec4<f32>,
    // an arena with walls: the fighter nearer the camera (xyz, metres) and the margin (w; 0 = off)
    cutaway: vec4<f32>,
    cutaway2: vec4<f32>,
    // a level laid along a route (Force's extra stages): above the floor, nothing beyond z = x (the camera's
    // side) is drawn (y = 1: on); z: Tekken Tag's scenery not drawn nearer (Camera::scenery_cut)
    near_cut: vec4<f32>,
    // the stage's light for the fighters (w = 1 when there is one): key colour, ambient, material (128 = 1), the fill
    // from above
    key_color: vec4<f32>,
    ambient: vec4<f32>,
    material: vec4<f32>,
    fill: vec4<f32>,
    // the fighters' shadows: the light's x / y and z / y, the floor's height, w = 1 when on; their colour (a: alpha)
    shadow: vec4<f32>,
    shadow_colour: vec4<f32>,
    // Tekken Tag's shadow picture: its centre's x, z (metres), 1 / its half size (in the light's axes), the darkening
    // (0: none)
    shadow_map: vec4<f32>,
    // Tekken Tag's floor cells: the depth limits (metres); the half size of a cell's square (x, z), 1 when on, the
    // reach; the window (cells x, z; 0: none) and the cell's size; the window's centre (x, z), the picture's aspect
    floor_levels: vec4<f32>,
    floor_cell: vec4<f32>,
    floor_window: vec4<f32>,
    floor_centre: vec4<f32>,
    // Tekken Tag's two other lights: towards light 1, its colour, towards light 2, its colour
    lights: array<vec4<f32>, 4>,
    // Tekken Tag's arena: the eye in the drum's placement (metres; w 1: the drum's rows straight, Camera::sky_rows),
    // the camera's x and y axes
    sky_eye: vec4<f32>,
    view_x: vec4<f32>,
    view_y: vec4<f32>,
    // Tekken Tag's arena fog: its colour (linear), the coefficient's line (255 + slope x depth in mm; w = 1 when on)
    fog_colour: vec4<f32>,
    fog_line: vec4<f32>,
    // x 1: the 3D pass on the frame's sRGB bytes (Tekken Tag's: the PS2's GS modulates and blends them)
    gamma: vec4<f32>,
    // Eddy's grass: the first corner (x, z), a cell; corners a row, rows, the lattice's height, 1 when on; the moves
    grass_grid: vec4<f32>,
    grass_info: vec4<f32>,
    grass: array<vec4<f32>, 289>,
    // OpenKumite's enhancements: x 1 soft shadows
    enhance: vec4<f32>,
    // Tekken 3's floor colours: the grid's centre (x, z, metres), its tile, w the PS1's line in pixels (0: off); the
    // colours (128 = 1), a row
    // of 11 from the least x, the rows from the greatest z
    floor_grid: vec4<f32>,
    floor_shades: array<vec4<f32>, 31>,
    // a Tekken 4 arena's turn in its place: cos, sin; z 1 on a Tekken 4 arena, w the picture's aspect
    env_turn: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
@group(2) @binding(0) var<uniform> bones: array<mat4x4<f32>, 161>;
struct ModelLight {
    ambient: vec4<f32>, // w: override enabled
    lights: array<vec4<f32>, 6>, // toward, colour for each light
    shadow: vec4<f32>, // projected x/y, z/y; w: override enabled
};
@group(2) @binding(1) var<uniform> model_light: ModelLight;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    // (anti-aliased: at a covered sample, so an edge's pixels do not read past its texture's part of the atlas)
    @location(0) @interpolate(perspective, centroid) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal: vec3<f32>,
    // Tekken Tag's arena: above 0 on a triangle the PS2 does not draw (a corner outside its guard band, below)
    @location(4) dropped: f32,
    // Tekken Tag's arena: how much of the fog colour (0: none)
    @location(5) fog: f32,
    // Tekken Tag's fighter's environment map: its coordinates (repeating) and its size in the texture (zw 0: none)
    @location(6) env: vec4<f32>,
    // Tekken 3's floor: its colour (1 = as drawn), across the screen as the PS1's Gouraud shading
    @location(7) @interpolate(linear) shade: f32,
    // A skinned material's minimum alpha for writing depth in its blended pass.
    @location(8) @interpolate(flat) alpha_depth: f32,
    @location(9) @interpolate(flat) single_sided: u32,
};

// Standard 4-joint linear blend skinning. Tekken Tag's fighters (its three lights) lit per vertex as its VU0
// programs light them (0x3439B0), and their depth pushed back by their bias.
@vertex
fn vs_skinned(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>,
              @location(2) joints: vec4<u32>, @location(3) weights: vec4<f32>, @location(4) normal: vec3<f32>,
              @location(5) look: vec4<f32>) -> VsOut {
    let skin = weights.x * bones[joints.x] + weights.y * bones[joints.y]
             + weights.z * bones[joints.z] + weights.w * bones[joints.w];
    let p = (skin * vec4(pos, 1.0)).xyz;
    var o: VsOut;
    o.clip = g.view_proj * vec4(p, 1.0);
    o.uv = uv;
    o.color = vec4(1.0);
    o.world = p;
    o.normal = (skin * vec4(normal, 0.0)).xyz;
    if (look.y > 5.5 && look.y < 6.5) {
        // VF4's cmd_prim_mater enables hemisphere texgen for material
        // bits 4/8. set_rob_disp_env cancels the view transform and swaps
        // Y/Z (matXY2XZ), so its coordinates come from the world normal.
        // The stored mesh UVs are not used for Dural's chrome surface.
        o.uv = 0.5 * (vec2(1.0) + normalize(o.normal).xz);
    }
    // (VF4's cloth, Dead or Alive 2's culled batches)
    if (look.y > 4.5 && look.x < 0.0) { o.single_sided = select(1u, 2u, determinant(g.view_proj) > 0.0); }
    if (look.y > 4.5 && look.w > 0.0) { o.alpha_depth = look.w; }
    if (g.key_color.w > 1.5) {
        o.color = vec4(ttt_light(o, look), select(1.0, model_light.ambient.a, look.y > 6.5));
        // (Dead or Alive 2's fighters: every strip fogged as the stage's (FGE; M10 GS dump, F 225 at the near clamp))
        if (look.y > 6.5) { o.fog = fog_of(vec4(0.0, 0.0, 0.0, 16.0), o.clip.w); }
        if (look.y > 1.5 && look.y < 2.5) {
            o.env = vec4(ttt_env(o.normal), look.zw);
        }
        // (the programs divide the depth by w less the bias: the vertex's depth as if it lay that many mm farther along the
        // view's axis, w being its distance along it)
        if (look.x > 0.0) {
            let b = g.view_proj * vec4(p + g.forward.xyz * look.x, 1.0);
            o.clip.z = b.z / b.w * o.clip.w;
        }
    }
    return o;
}

// The way to the eye from the fighter's root (VU0 word 11: the eye less player +0x590, normalised).
fn ttt_to_eye() -> vec3<f32> {
    return normalize(g.eye.xyz - bones[0][3].xyz);
}

// A Tekken Tag fighter's vertex colour (128 = 1), by its lighting `look.y`: 0 the ambient and three lights on its
// summed normal (program 0x000, not normalised), 1 and 2 none (the GS's decal), 3 those on the normalised normal and
// light 0's highlight added to light 0 (0x04A), 4 the highlight alone (0x0EA): (R . L0)^(2^n) x strength, R the
// way to the eye reflected about the normal, 5 Virtua Fighter 4's, 7 Dead or Alive 2's; the hit light as in Tekken 3's.
// Saturating at 255.
fn ttt_light(o: VsOut, look: vec4<f32>) -> vec3<f32> {
    let mode = look.y;
    if (mode > 6.5) { return doa2_light(o.normal); }
    if (mode > 0.5 && mode < 2.5) { return vec3(1.0); }
    var n = o.normal;
    var s = 0.0;
    if (mode > 2.5) {
        n = normalize(n);
        let v = ttt_to_eye();
        s = dot(2.0 * n * dot(n, v) - v, g.light_dir.xyz);
        for (var k = 0; k < min(i32(look.w), 32); k++) { s = s * s; }
        s = s * look.z;
    }
    let cap = vec3(255.0 / 128.0);
    if (mode > 4.5) {
        // Virtua Fighter 4's (El3D, GL's terms): the global ambient by the material's ambient share (look.z) and each
        // infinite light on the normalised normal
        let m = normalize(n);
        if (model_light.ambient.w > 0.5) {
            var light = model_light.ambient.rgb * look.z;
            for (var i = 0u; i < 3u; i++) {
                light += model_light.lights[i * 2u + 1u].rgb * max(0.0, dot(m, model_light.lights[i * 2u].xyz));
            }
            return min(light, cap);
        }
        return min(g.ambient.rgb * look.z + g.key_color.rgb * max(0.0, dot(m, g.light_dir.xyz)) + g.lights[1].rgb * max(0.0, dot(m, g.lights[0].xyz)) + g.lights[3].rgb * max(0.0, dot(m, g.lights[2].xyz)), cap);
    }
    if (mode > 3.5) { return min(g.key_color.rgb * s, cap); }
    let hit = g.hit_colour.rgb * max(0.0, dot(n, normalize(g.hit_pos.xyz - o.world + vec3(0.0, 0.0001, 0.0))));
    // (light 2 the model's own when its last bone's y.w is set: an ending's actor, 0x353448)
    var l2 = mat2x4<f32>(g.lights[2], g.lights[3]);
    if (bones[160][1].w > 0.5) { l2 = mat2x4<f32>(bones[160][0], bones[160][1]); }
    let l = g.ambient.rgb + g.key_color.rgb * (max(0.0, dot(n, g.light_dir.xyz)) + s)
        + g.lights[1].rgb * max(0.0, dot(n, g.lights[0].xyz)) + l2[1].rgb * max(0.0, dot(n, l2[0].xyz));
    return min(l, cap) + hit;
}

// A Dead or Alive 2 fighter's vertex colour (128 = 1), as its VU1 program's loop (L011..L0CC) makes it: per light
// (0..2: towards each, its colour) d = max(0, n . L x the lights' scale) and s = max(0, R . E)^power x the highlight's scale,
// R = 2 (n . L) n - L, E the way to the eye from the target (0x5330B0); the colour scale x (ambient + sum of colour x
// d) + the highlight's colour x sum of colour x s, at most 255. The part's values in model_light (set_model_doa2).
// Lights 0 and 1 the model's own when set (set_model_doa2_lights: 0x2D3308's for the fighters). (program 6, L3C8:
// the colour scale unlit)
fn doa2_light(n: vec3<f32>) -> vec3<f32> {
    if (model_light.lights[1].w > 0.5) { return min(model_light.ambient.rgb, vec3(255.0 / 128.0)); }
    var l = mat4x4<f32>(g.light_dir, g.key_color, g.lights[0], g.lights[1]);
    if (model_light.lights[2].w > 0.5) { l = mat4x4<f32>(model_light.lights[2], model_light.lights[3], model_light.lights[4], model_light.lights[5]); }
    return doa2_lit(n, model_light.lights[1].xyz, model_light.ambient.rgb, model_light.lights[0].rgb, l);
}

// `doa2_light` by the values given: the highlight's and the lights' scales and its power, the colour scale, the highlight's
// colour, lights 0 and 1 (towards each, its colour; light 2 the stage's).
fn doa2_lit(n: vec3<f32>, scale: vec3<f32>, colour: vec3<f32>, highlight: vec3<f32>, l01: mat4x4<f32>) -> vec3<f32> {
    let e = -g.forward.xyz;
    var d = vec3(0.0);
    var s = vec3(0.0);
    for (var i = 0; i < 3; i++) {
        var l = g.lights[2].xyz;
        var c = g.lights[3].rgb;
        if (i < 2) { l = l01[i * 2].xyz; c = l01[i * 2 + 1].rgb; }
        let k = dot(n, l);
        d += c * max(0.0, k * scale.y);
        s += c * pow(max(0.0, dot(2.0 * k * n - l, e)), scale.z) * scale.x;
    }
    return min(colour * (g.ambient.rgb + d) + highlight * s, vec3(255.0 / 128.0));
}

// A Dead or Alive 2 stage's lit batch's vertex colour (normal.w 128 more): its colour scale in the colour, the
// highlight's colour times its scale and the lights' scale in the cell; lit as the fighters' parts (character.md 12:
// 0x2A5C70 turns the lights for an unmoved chunk as 0x2A6180 for a fighter).
fn doa2_stage(color: vec4<f32>, cell: vec4<f32>, normal: vec4<f32>) -> vec4<f32> {
    return vec4(doa2_lit(normal.xyz, vec3(1.0, cell.w, 1.0), color.rgb, cell.rgb, mat4x4<f32>(g.light_dir, g.key_color, g.lights[0], g.lights[1])), color.a);
}

// A Tekken Tag fighter's environment map's coordinates (program 0x186): half of one plus the camera's x and y (down)
// of the way to the eye plus the normalised normal.
fn ttt_env(normal: vec3<f32>) -> vec2<f32> {
    let h = ttt_to_eye() + normalize(normal);
    return 0.5 * (1.0 + vec2(dot(h, g.view_x.xyz), -dot(h, g.view_y.xyz)));
}

// A fighter's shadow (0x80035F2C's matrix): each vertex moved along the light onto the floor.
@vertex
fn vs_shadow(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>,
             @location(2) joints: vec4<u32>, @location(3) weights: vec4<f32>, @location(4) normal: vec3<f32>) -> VsOut {
    return shadow_vertex(pos, uv, joints, weights);
}

// A shadow mesh's vertex skinned and moved along the light onto the floor's plane.
fn shadow_vertex(pos: vec3<f32>, uv: vec2<f32>, joints: vec4<u32>, weights: vec4<f32>) -> VsOut {
    let skin = weights.x * bones[joints.x] + weights.y * bones[joints.y]
             + weights.z * bones[joints.z] + weights.w * bones[joints.w];
    var p = (skin * vec4(pos, 1.0)).xyz;
    let h = p.y - g.shadow.z;
    let shadow = select(g.shadow.xy, model_light.shadow.xy, model_light.shadow.w > 0.5);
    p = vec3(p.x - h * shadow.x, g.shadow.z + 0.003, p.z - h * shadow.y);
    var o: VsOut;
    o.clip = g.view_proj * vec4(p, 1.0);
    o.uv = uv;
    // (its height over the floor's plane, for the shadow picture)
    o.color = vec4(h);
    o.world = p;
    o.normal = vec3(0.0);
    return o;
}

// Tekken Tag's shadow picture (0x342390): a fighter's silhouette moved along the light onto the floor's plane,
// seen along the light; each texel the fighter's highest point on that line (`shadow_height`), so a floor lower
// than it takes the shadow (steps, a lower level) and a face higher (a wall above it, a raised floor nearer the
// light) does not.
@vertex
fn vs_shadow_map(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>,
                 @location(2) joints: vec4<u32>, @location(3) weights: vec4<f32>, @location(4) normal: vec3<f32>) -> VsOut {
    var o = shadow_vertex(pos, uv, joints, weights);
    let q = shadow_picture_at(o.world);
    o.clip = vec4(q.x, -q.y, 0.5, 1.0);
    return o;
}

// Where a point lies in the shadow picture (-1..1 across it), as the floor's point along the light from it:
// 0x342128's projection, the light's axes (0x34A5D0: across it (z, 0, -x), then the light x that) about the
// picture's centre, x 1 / its half size. Its square lies across the light, so on the floor it reaches 1 / the light's
// sine further along the shadow than across: a low light's long shadow is not cut short (Jin-A's, at the wall's
// reflection in the floor).
fn shadow_picture_at(p: vec3<f32>) -> vec2<f32> {
    let l = normalize(vec3(g.shadow.x, 1.0, g.shadow.y));
    let across = vec3(l.z, 0.0, -l.x);
    let a = select(vec3(1.0, 0.0, 0.0), normalize(across), dot(across, across) > 1e-12);
    let d = p - vec3(g.shadow_map.x, g.shadow.z, g.shadow_map.y);
    return vec2(dot(d, a), dot(d, cross(l, a))) * g.shadow_map.z;
}

@fragment
fn fs_shadow_map(i: VsOut) -> @location(0) vec4<f32> {
    return vec4((clamp(i.color.x, -0.9, 4.0) + 1.0) / 5.0);
}

// A shadow picture texel's height (m over the floor's plane; below -1: no fighter there).
fn shadow_height(v: f32) -> f32 {
    return select(-1000.0, v * 5.0 - 1.0, v > 0.0);
}

// The floor drawn again over itself (0x342128: the game draws it with the shadow picture projected along the light),
// a hair nearer, so it passes where the floor shows.
@vertex
fn vs_floor_shadow(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>,
                   @location(3) cell: vec4<f32>, @location(4) normal: vec4<f32>) -> VsOut {
    var o = static_vertex(pos, uv, color, cell, normal, g.floor);
    o.clip.z = o.clip.z - 0.00002 * o.clip.w;
    // (not Eddy's grass, its levels past the ground: 0x3415D4 lays its cells without 0x341218's shadow flags,
    // +0x148, read by 0x340E28's shadow pass; the ground under it takes the shadows)
    if (g.grass_info.w > 0.5 && cell.w > 0.5 && cell.z > 0.5) { o.dropped = 1.0; }
    return o;
}

// Each fighter's picture where this floor point's line along the light meets the plane: the floor times (1 - the
// darkening) under each (ALPHA 0x46: Cd - Cd x As, As the arena's TA1), in the displayed colours.
@fragment
fn fs_floor_shadow(i: VsOut) -> @location(0) vec4<f32> {
    // (a face standing up (a wall) above a step's half metre takes none)
    let n = cross(dpdx(i.world), dpdy(i.world));
    let h = i.world.y - g.shadow.z;
    if (i.dropped > 0.0 || (n.y * n.y < 0.25 * dot(n, n) && h > 0.5)) { discard; }
    let uv = 0.5 + 0.5 * shadow_picture_at(i.world);
    var f = shadow_at(uv, h);
    if (g.enhance.x > 0.5) {
        // (OpenKumite's soft shadows: the factor averaged over four filtered taps 3 cm apart)
        let d = 0.5 * 0.015 * g.shadow_map.z;
        f = 0.25 * (shadow_at(uv + vec2(-d, -d), h) + shadow_at(uv + vec2(d, -d), h) + shadow_at(uv + vec2(-d, d), h) + shadow_at(uv + vec2(d, d), h));
    }
    return vec4(select(srgb_to_linear(vec3(f)), vec3(f), g.gamma.x > 0.5), 1.0);
}

// The darkening at `uv` of a point `h` over the floor's plane: each fighter's where it rises above the point along
// the light (a picture step, 2 cm, over it), its four texels about `uv` blended as a linear filter blends them.
fn shadow_at(uv: vec2<f32>, h: f32) -> f32 {
    let size = vec2<f32>(textureDimensions(tex));
    let t = clamp(uv, vec2(0.0), vec2(1.0)) * size - 0.5;
    let w = t - floor(t);
    var c = vec4(0.0);
    for (var k = 0; k < 4; k++) {
        let o = vec2(f32(k & 1), f32(k >> 1u));
        let at = clamp(vec2<i32>(floor(t) + o), vec2(0), vec2<i32>(size) - 1);
        let s = textureLoad(tex, at, 0);
        let above = vec4<f32>(vec4(shadow_height(s.r), shadow_height(s.g), shadow_height(s.b), shadow_height(s.a)) > vec4(h + 0.02));
        c += mix(1.0 - w.x, w.x, o.x) * mix(1.0 - w.y, w.y, o.y) * above;
    }
    let a = g.shadow_map.w * f32(all(uv >= vec2(0.0)) && all(uv <= vec2(1.0)));
    return (1.0 - a * c.r) * (1.0 - a * c.g) * (1.0 - a * c.b) * (1.0 - a * c.a);
}

@fragment
fn fs_shadow(i: VsOut) -> @location(0) vec4<f32> {
    return g.shadow_colour;
}

// World-space triangles (metres), not moved with the floor.
@vertex
fn vs_world(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>) -> VsOut {
    var o: VsOut;
    o.clip = g.view_proj * vec4(pos, 1.0);
    o.uv = uv;
    o.color = color;
    o.world = pos;
    o.normal = vec3(0.0);
    return o;
}

// A texel as the pass draws: the frame's linear colour, or (g.gamma) its sRGB bytes
fn texel(uv: vec2<f32>) -> vec4<f32> {
    let t = textureSample(tex, samp, uv);
    if (g.gamma.x < 0.5) { return t; }
    return vec4(linear_to_srgb(t.rgb), t.a);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

// Anti-aliased (alpha to coverage): a cut-out's edge as the coverage, sharpened to a pixel's width; else (the
// original's) cut at half
override coverage: bool = false;
fn cut(a: f32) -> f32 {
    if (coverage) {
        let k = clamp((a - 0.5) / max(fwidth(a), 0.0001) + 0.5, 0.0, 1.0);
        if (k <= 0.0) { discard; }
        return k;
    }
    if (a < 0.5) { discard; }
    return 1.0;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// A blob shadow: the original hardware takes the amount off the displayed colour (subtraction in gamma space). The frame here
// is linear and its colour unknown to the shader, so the factor is that subtraction's for a mid-grey floor,
// multiplied in.
@fragment
fn fs_blob(i: VsOut) -> @location(0) vec4<f32> {
    let grey = 0.5;
    let k = srgb_to_linear(max(vec3(grey) - i.color.rgb, vec3(0.0))) / srgb_to_linear(vec3(grey));
    return vec4(k, 1.0);
}

@vertex
fn vs_static(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>,
             @location(3) cell: vec4<f32>, @location(4) normal: vec4<f32>) -> VsOut {
    return static_vertex(pos, uv, color, cell, normal, g.floor);
}

// The effects' quads: at their world places, not moved with the floor's whole map periods (#426)
@vertex
fn vs_particle(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>,
               @location(3) cell: vec4<f32>, @location(4) normal: vec4<f32>) -> VsOut {
    // Minimal particle vertex, slimmer than the #619 version (which still
    // force-closes on Adreno in v0.9.3): no env_uv / fog_of / cut_near
    // calls. No fs_particle* reads fog or dropped, and
    // fs_particle_soft_alpha reads only uv (plain), color, env.w (the
    // fresnel switch), normal and world — so exactly those are written.
    // (env_uv's flag-driven uv rewrite and the near-cut drop are therefore
    // not applied to particles; that is the trade that launched on Adreno
    // in the fork's V4 isolation build.)
    var o: VsOut;
    o.clip = g.view_proj * vec4(pos, 1.0);
    o.uv = uv;
    o.color = color;
    o.world = pos;
    o.normal = normal.xyz;
    o.env = cell;
    return o;
}

// Tekken Tag's arena: the texture coordinates its VU1 microcode makes (n.w, the batch's flags): 1 (0x16E) and 2
// (0x195) the normal in the camera's axes (x right, y down) x 0.25 (VU1 constant 0.25), + 0.5 or the stored ones;
// 8 (0x128) the reflection of the way to the eye, its height first x 3 (vf31.w), as ((x + 1) / 2, (z + 1) / 2); 4
// (0x1BC, flags 4 and 0x400) that reflection unscaled as a panorama: its bearing atan2(z, x) / 2 pi + 0.5 (EATANxz /
// EATANxy and the signs), -(y / 2 + 0.5)
fn env_uv(uv: vec2<f32>, normal: vec4<f32>, p: vec3<f32>, eye: vec3<f32>) -> vec2<f32> {
    // (16 more on a fogged strip)
    let n = vec4(normal.xyz, normal.w % 16.0);
    if (n.w < 0.5) { return uv; }
    if (n.w > 3.0 && n.w < 5.0) {
        let v = normalize(eye - p);
        let r = 2.0 * n.xyz * dot(v, n.xyz) - v;
        return vec2(atan2(r.z, r.x) / 6.2831853 + 0.5, -(r.y * 0.5 + 0.5));
    }
    // (Tekken 4's (VU1 micro 0xF0 and 0x140, PCSX2 save states): R the way to the eye reflected, in the arena's own
    // axes (turned back by its place's turn), about the normal as its node scales it (2 (w.n) n - w, not normalised);
    // 6 its ps2_envmode 1, the plane, the way's height first x 3 (vf2.w):
    // ((x + 1) / 2, (z + 1) / 2); 7 its mode 7, the cylinder, unscaled: 0.75 - atan2(x, z) / 2 pi, -(y + 1) / 2)
    if (n.w > 5.5 && n.w < 7.5) {
        let e = eye - p;
        let w = reflect(-normalize(vec3(e.x, select(1.0, 3.0, n.w < 6.5) * e.y, e.z)), n.xyz);
        let t = g.env_turn.xy;
        let r = vec3(t.x * w.x - t.y * w.z, w.y, t.y * w.x + t.x * w.z);
        if (n.w < 6.5) { return (r.xz + 1.0) * 0.5; }
        return vec2(0.75 - atan2(r.x, r.z) / 6.2831853, -0.5 * r.y - 0.5);
    }
    if (n.w > 4.0) {
        let e = eye - p;
        let v = normalize(vec3(e.x, 3.0 * e.y, e.z));
        // (about the normal mirrored in x: the Bowl's ST in a PCSX2 GS dump, a sawtooth across each board as its
        // bevels turn, match only so; unmirrored the tilts cancel the view's and each board shows one texel column)
        let m = vec3(-n.x, n.y, n.z);
        let r = 2.0 * m * dot(v, m) - v;
        return (r.xz + 1.0) * 0.5;
    }
    let s = 0.25 * vec2(dot(n.xyz, g.view_x.xyz), -dot(n.xyz, g.view_y.xyz));
    return s + select(vec2(0.5), uv, n.w > 1.5);
}

// Tekken Tag's arena: a fogged strip's (normal.w 16 or more; its PRIM's FGE) share of the fog colour, the GS's
// 1 - f / 255 for the VU1 block's f = 255 + slope x w (mm), clamped (Virtua Fighter 4's at its floor: STAGE_FOG's
// density)
fn fog_of(normal: vec4<f32>, w: f32) -> f32 {
    if (g.fog_line.w < 0.5 || normal.w % 64.0 < 15.5) { return 0.0; }
    // (Dead or Alive 2's (fog_line.w 2): A + B / depth, clamped between the line's floor and fog_colour.w)
    if (g.fog_line.w > 1.5) { return 1.0 - clamp(g.fog_line.x + g.fog_line.y / max(w, 0.001), g.fog_line.z, g.fog_colour.w) / 255.0; }
    return 1.0 - clamp(g.fog_line.x + g.fog_line.y * w * 1000.0, g.fog_line.z, 255.0) / 255.0;
}

// Tekken Tag's floor cell's level of detail (0x340408): the mean depth of its square's corners in front of the camera
// (none: 65.535 m); past limit k it is level k + 2 when the floor has that level (from the last down), else level 1.
fn cell_level(cell: vec4<f32>, shift: vec2<f32>) -> f32 {
    let c = (g.floor * vec4(cell.x + shift.x, 0.0, cell.y + shift.y, 1.0)).xyz;
    let h = g.floor_cell.xy;
    var sum = 0.0;
    var n = 0.0;
    for (var k = 0; k < 4; k++) {
        let s = vec2(select(-1.0, 1.0, (k & 1) == 1), select(-1.0, 1.0, (k & 2) == 2));
        let w = (g.view_proj * vec4(c.x + s.x * h.x, c.y, c.z + s.y * h.y, 1.0)).w;
        if (w > 0.0) { sum += w; n += 1.0; }
    }
    let d = select(65.535, sum / max(n, 1.0), n > 0.0);
    let last = cell.w - 1.0;
    if (last >= 5.0 && d > g.floor_levels.w) { return 5.0; }
    if (last >= 4.0 && d > g.floor_levels.z) { return 4.0; }
    if (last >= 3.0 && d > g.floor_levels.y) { return 3.0; }
    if (last >= 2.0 && d > g.floor_levels.x) { return 2.0; }
    return 1.0;
}

// A Tekken Tag floor cell's move into the window (0x341218): by whole windows, to the copy nearest the window's
// centre (its edges lie past the reach).
fn cell_shift(cell: vec4<f32>) -> vec2<f32> {
    let span = g.floor_window.xy * g.floor_window.zw;
    if (span.x <= 0.0) { return vec2(0.0); }
    return floor((g.floor_centre.xy - cell.xy) / span + 0.5) * span;
}

// Eddy's grass: the lattice's height x 10/3 - d / 3 (0x3418C4: gp-0x7D5C, -0x7D58), d the cell's distance (m) from
// the window's centre: whole within 7 m, flat at 10
fn grass_scale(d: f32) -> f32 {
    return clamp(10.0 / 3.0 - d / 3.0, 0.0, 1.0);
}

// Eddy's grass (0x3D43A8, 0x3E13C8): a floor vertex's move, its cell's top corners' moves (bilinearly) x its
// height in the lattice
fn grass_move(p: vec3<f32>, y: f32, d: f32) -> vec3<f32> {
    let info = g.grass_info;
    if (info.w < 0.5 || y <= 0.0) { return vec3(0.0); }
    let u = clamp((p.xz - g.grass_grid.xy) / g.grass_grid.zw, vec2(0.0), info.xy - vec2(1.001));
    let c = vec2<u32>(floor(u));
    let f = u - floor(u);
    let row = u32(info.x);
    let k = c.y * row + c.x;
    let m = mix(mix(g.grass[k].xyz, g.grass[k + 1u].xyz, f.x), mix(g.grass[k + row].xyz, g.grass[k + row + 1u].xyz, f.x), f.y);
    let h = grass_scale(d);
    return m * min(y * h / info.z, 1.0) - vec3(0.0, y * (1.0 - h), 0.0);
}

// Tekken Tag's arena scenery's z guard (Camera::scenery_cut): a corner nearer than the cut drops its triangle
fn cut_near(depth: f32, cell: vec4<f32>) -> bool {
    return g.near_cut.z > 0.0 && abs(cell.w) < 0.5 && depth < g.near_cut.z;
}

// A stage mesh's vertex, moved with the floor; a floor cell's vertex of another level than its cell's, or of a cell
// beyond the reach, goes off the picture (its triangle with it).
fn static_vertex(pos: vec3<f32>, uv: vec2<f32>, color: vec4<f32>, cell: vec4<f32>, normal: vec4<f32>, place: mat4x4<f32>) -> VsOut {
    var o: VsOut;
    let on = g.floor_cell.z > 0.5 && cell.w > 0.5;
    let shift = select(vec2(0.0), cell_shift(cell), on);
    var p = (place * vec4(pos.x + shift.x, pos.y, pos.z + shift.y, 1.0)).xyz;
    let d = distance(cell.xy + shift, g.floor_centre.xy);
    if (on) { p += grass_move(p, pos.y, d); }
    o.clip = g.view_proj * vec4(p, 1.0);
    let away = d > g.floor_cell.w;
    if (on && (away || (cell.z > 0.5 && cell.z != cell_level(cell, shift)))) {
        o.clip = vec4(0.0, 0.0, 2.0, 1.0);
    }
    // Tekken Tag's arena microcode does not clip: CLIPw on each corner (GS x, y in 0..4094 about the 2048 centre, 224
    // the half height; z before 1 mm), FCAND 0x3FFFF over the triangle's three, and the ADC bit drops the triangle
    // with a corner outside
    let s = o.clip.xy / o.clip.w * vec2(g.floor_centre.z, 1.0);
    let outside = o.clip.w < 0.001 || abs(s.x) > 2047.0 / 224.0 || abs(s.y) > 2047.0 / 224.0;
    o.dropped = select(0.0, 1.0, (g.floor_cell.z > 0.5 && outside) || cut_near(o.clip.w, cell));
    o.uv = env_uv(uv, normal, p, g.eye.xyz);
    o.fog = fog_of(normal, o.clip.w);
    // (a grass cell's vertices (its levels past the ground) reach the GS as colour 128 and alpha 128 x the lattice's
    // scale: GS dumps, the scale's constants written)
    o.color = select(color, vec4(1.0, 1.0, 1.0, grass_scale(d)), on && g.grass_info.w > 0.5 && cell.z > 0.5);
    // VF4's fence alpha light: global alpha -1, material ambient alpha
    // -As, point ambient alpha 1 at the eye, attenuation (1, 0, 0.1).
    // Evaluate per vertex, as El3D's material-light pass does.
    if ((u32(normal.w) & 32u) != 0u) {
        let delta = p - g.eye.xyz;
        o.color.a *= 1.0 - 1.0 / (1.0 + 0.1 * dot(delta, delta));
    }
    o.world = p;
    o.normal = normal.xyz;
    o.env = cell;
    if (normal.w > 127.5) {
        o.color = doa2_stage(color, cell, normal);
        o.env = vec4(0.0);
    }
    // Tekken 3's floor: the colour of its grid's vertex here (the nearest edge's beyond the grid)
    let k = clamp(vec2<i32>(round(vec2(p.x - g.floor_grid.x, g.floor_grid.y - p.z) / max(g.floor_grid.z, 0.001))) + 5, vec2(0), vec2(10));
    let n = u32(k.y * 11 + k.x);
    o.shade = g.floor_shades[n / 4u][n % 4u] / 128.0;
    return o;
}

// A 2D picture behind everything (an arcade stage's sky): its vertices are the screen's own (clip space), no depth.
@vertex
fn vs_backdrop(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>) -> VsOut {
    var o: VsOut;
    o.clip = vec4(pos.xy, 0.0, 1.0);
    o.uv = uv;
    o.color = color;
    o.world = vec3(0.0);
    o.normal = vec3(0.0);
    return o;
}

// The backdrop drum: rotation-only view, so it stays centred on the camera; drawn first, no depth.
@vertex
fn vs_sky(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>,
          @location(3) cell: vec4<f32>, @location(4) normal: vec4<f32>) -> VsOut {
    var o: VsOut;
    o.clip = g.sky_view_proj * vec4(pos, 1.0);
    // (a unit drum around the eye: w is the depth, its height not changing it; y times it keeps a row at one height)
    if (g.sky_eye.w > 0.5) { o.clip = g.sky_view_proj * vec4(pos.x, pos.y * o.clip.w, pos.z, 1.0); }
    // (an arcade scene's ground, 5 cm under the floor, drawn over it: its depth where the eye's ray to it crosses a
    // centimetre over the floor)
    let e = g.sky_eye.xyz;
    if (g.gamma.y > 0.5 && pos.y < 0.0 && pos.y > -0.06 && e.y > 0.01) {
        let r = g.sky_view_proj * vec4(e + (pos - e) * (e.y - 0.01) / (e.y - pos.y), 1.0);
        o.clip.z = r.z / r.w * o.clip.w;
    }
    o.dropped = select(0.0, 1.0, cut_near(o.clip.w, cell));
    // (a Tekken 4 arena's planar reflection (VU1 mode 1, env 6) is not clipped: CLIP flags each corner behind the eye or
    // outside the GS's 4096-pixel window about the picture's centre (320 + 686.24 X / Z, 224 + 640.49 Y / Z: 240 x the
    // aspect and 224 a unit of NDC) and the ADC bit drops its triangle (GS dump of Beach: node 303's plane under the sand
    // drawn only beyond the fighters; Airport's other floors near the eye are drawn whole)
    let s = o.clip.xy / o.clip.w * vec2(240.0 * g.env_turn.w, 224.0);
    let reflection = abs(normal.w % 16.0 - 6.0) < 0.5;
    if (g.env_turn.z > 0.5 && reflection && (o.clip.w <= 0.0 || max(abs(s.x), abs(s.y)) > 2048.0)) { o.dropped = 1.0; }
    // (a Tekken 4 batch at Z 0 (normal.w 64 more): the GS's GEQUAL passes it only where nothing with depth lies yet)
    if (normal.w > 63.5 && normal.w < 127.5) { o.clip.z = o.clip.w; }
    o.uv = env_uv(uv, normal, pos, g.sky_eye.xyz);
    o.fog = fog_of(normal, o.clip.w);
    o.color = select(color, doa2_stage(color, cell, normal), normal.w > 127.5);
    // (where it lies, in the sky's place: a Tekken 4 arena's and the Force wall's are the world's; a drum's, none)
    o.world = select(pos, vec3(0.0), g.sky_eye.w > 0.5);
    o.normal = vec3(0.0);
    return o;
}

@fragment
fn fs_unlit(i: VsOut) -> @location(0) vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    // (an arena with walls, all of it sky: cut away as the stage's meshes)
    if (cut_away(i.world)) { discard; }
    let t = texel(i.uv);
    let a = cut(t.a);
    let rgb = select(t.rgb * i.color.rgb, srgb_to_linear(linear_to_srgb(t.rgb) * i.color.rgb), g.gamma.y > 0.5);
    return vec4(mix(rgb, g.fog_colour.rgb, i.fog), a);
}

// Stage meshes: unlit, cut to the floor patch when one is set.
@fragment
fn fs_static(i: VsOut) -> @location(0) vec4<f32> {
    let t = static_texel(i);
    return vec4(t.rgb, cut(t.a));
}

// Tekken Tag's grass (ALPHA 0x44, TEST 0x5180B: As >= 0x80 passes, the rest AFAIL FB_ONLY): its texels of full alpha
// (times the vertex's) with their depth (drawn with the stage), the others over the picture by their alpha, depth
// unwritten (with the strips)
@fragment
fn fs_static_z(i: VsOut) -> @location(0) vec4<f32> {
    let t = static_texel(i);
    if (t.a * i.color.a < 254.5 / 255.0) { discard; }
    return vec4(t.rgb, 1.0);
}

@fragment
fn fs_static_fringe(i: VsOut) -> @location(0) vec4<f32> {
    let t = static_texel(i);
    let a = t.a * i.color.a;
    if (a >= 254.5 / 255.0) { discard; }
    return vec4(t.rgb, a);
}

fn static_texel(i: VsOut) -> vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    let c = g.floor_clip;
    if (c.x < c.y && (i.world.x < c.x || i.world.x > c.y || i.world.z < c.z || i.world.z > c.w)) { discard; }
    if (cut_away(i.world)) { discard; }
    if (g.near_cut.y > 0.5 && i.world.y > 0.05 && i.world.z > g.near_cut.x) { discard; }
    let t = texel(i.uv);
    var rgb = t.rgb * i.color.rgb;
    // Tekken 3's floor as the PS1's GPU draws it: the texel's bytes times its colour (an integer) >> 7, at most 255,
    // dithered to 5 bits by its ordered matrix on its own pixels (480 lines, 368 across the 4:3 picture)
    if (g.floor_grid.w > 0.0) {
        let r8 = min(floor(round(linear_to_srgb(rgb) * 255.0) * floor(i.shade * 128.0 + 0.001) / 128.0), vec3(255.0));
        var dither = array<f32, 16>(-4.0, 0.0, -3.0, 1.0, 2.0, -2.0, 3.0, -1.0, -3.0, 1.0, -4.0, 0.0, 3.0, -1.0, 2.0, -2.0);
        let q = vec2<u32>(i.clip.xy / (g.floor_grid.w * vec2(640.0 / 368.0, 1.0)));
        let d = dither[(q.y & 3u) * 4u + (q.x & 3u)];
        rgb = srgb_to_linear(floor(clamp(r8 + d, vec3(0.0), vec3(255.0)) / 8.0) * 8.0 / 255.0);
    }
    return vec4(mix(rgb, g.fog_colour.rgb, i.fog), t.a);
}

// Walls between the camera and the fight are cut away: above the floor (the lower fighter's), inside a 2 m tube around the line from the
// camera to either fighter's chest, and nearer the camera than that fighter by more than the margin
fn cut_away(p: vec3<f32>) -> bool {
    if (dot(g.reflection_clip.xyz, g.reflection_clip.xyz) > 0.5 && dot(vec4(p, 1.0), g.reflection_clip) < 0.0) { return true; }
    if (g.cutaway.w <= 0.0 || p.y <= min(g.cutaway.y, g.cutaway2.y) + 0.05) { return false; }
    if (in_tube(p, g.cutaway.xyz, g.cutaway.w) || in_tube(p, g.cutaway2.xyz, g.cutaway.w)) { return true; }
    // the camera raised over the walls: everything nearer than the nearer fighter goes
    let f = g.forward.xyz;
    let near = min(dot(g.cutaway.xyz - g.eye.xyz, f), dot(g.cutaway2.xyz - g.eye.xyz, f));
    return g.cutaway2.w > 0.5 && dot(p - g.eye.xyz, f) < near - g.cutaway.w;
}

fn in_tube(p: vec3<f32>, fighter: vec3<f32>, margin: f32) -> bool {
    let d = fighter + vec3(0.0, 1.0, 0.0) - g.eye.xyz;
    let v = p - g.eye.xyz;
    let len = length(d);
    let t = dot(v, d) / (len * len);
    return t < 1.0 - margin / len && length(v - t * d) < 2.0;
}

// Characters: flat per-face normal from screen derivatives, one key light plus ambient
// (the engine lights per vertex with NCCS/NCCT; this is a stand-in until normals are ported).
@fragment
fn fs_lit(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let t = fighter_texel(i);
    cloth_face(i, front);
    let a = cut(t.a);
    return vec4(lit(i, t.rgb), a);
}

// A character's blended primitive (Tekken Tag's): lit the same, over the picture by the texture's alpha.
fn blended(i: VsOut, z: bool) -> vec4<f32> {
    let t = alpha_test(fighter_texel(i), z, i.alpha_depth);
    return vec4(lit(i, t.rgb), t.a);
}

// Tekken Tag's fighters' other blendings: Cd x As (GS ALPHA 0x89) and Cs x As + Cd (0x48).
fn shaded(i: VsOut, z: bool) -> vec4<f32> {
    return vec4(0.0, 0.0, 0.0, alpha_test(fighter_texel(i), z, i.alpha_depth).a);
}

fn added(i: VsOut, z: bool) -> vec4<f32> {
    let t = alpha_test(fighter_texel(i), z, i.alpha_depth);
    return vec4(lit(i, t.rgb) * t.a, 0.0);
}

// TEST_2 0x5180B (0x521CE0): texels of As >= 0x80 (255 here) pass and write their depth (the `_z` pipelines, drawn
// first), the others only their colour (AFAIL FB_ONLY). VF4 Evolution's
// set_rob_alpha_mode uses TEST_1 0x5140B instead: As >= 0x40 (128 here).
fn alpha_test(t: vec4<f32>, z: bool, threshold: f32) -> vec4<f32> {
    let writes_depth = select(t.a > 254.5 / 255.0, t.a >= threshold, threshold > 0.0);
    if (writes_depth != z) { discard; }
    return t;
}

@fragment
fn fs_lit_blend(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = blended(i, false); cloth_face(i, front); return value; }
@fragment
fn fs_lit_blend_z(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = blended(i, true); cloth_face(i, front); return value; }
@fragment
fn fs_lit_shade(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = shaded(i, false); cloth_face(i, front); return value; }
@fragment
fn fs_lit_shade_z(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = shaded(i, true); cloth_face(i, front); return value; }
@fragment
fn fs_lit_add(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = added(i, false); cloth_face(i, front); return value; }
@fragment
fn fs_lit_add_z(i: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> { let value = added(i, true); cloth_face(i, front); return value; }

// VF4's two material sides of one fabric must not compete for depth.
fn cloth_face(i: VsOut, front: bool) {
    // Mirrored projection reverses winding; refraction only clips and does not.
    let reflected = i.single_sided == 2u;
    if (i.single_sided != 0u && front == reflected) { discard; }
}

// A character's texel; an environment map's repeating over its part of the texture.
// (one sample, outside any branch: browsers reject textureSample in non-uniform control flow)
fn fighter_texel(i: VsOut) -> vec4<f32> {
    // (its alpha by the vertex's: Dead or Alive 2's colour scale; 1 elsewhere)
    let t = texel(i.uv + select(vec2(0.0), fract(i.env.xy) * i.env.zw, i.env.z > 0.0)) * vec4(1.0, 1.0, 1.0, i.color.a);
    if (dot(g.reflection_clip.xyz, g.reflection_clip.xyz) > 0.5 && dot(vec4(i.world, 1.0), g.reflection_clip) < 0.0) { discard; }
    return t;
}

fn lit(i: VsOut, t: vec3<f32>) -> vec3<f32> {
    let flat = normalize(cross(dpdx(i.world), dpdy(i.world)));
    // the hit light: a second light at the hit, in the attacker's colour, fading over 48 frames
    let to_hit = normalize(g.hit_pos.xyz - i.world + vec3(0.0, 0.0001, 0.0));
    if (g.key_color.w > 0.5) {
        // the stage's light (NCCS): ambient + key × max(0, n·L) + a fill from above; times the
        // material (128 = 1) and the texture
        var n = flat;
        if (dot(i.normal, i.normal) > 1e-8) {
            n = normalize(i.normal);
        }
        let hit = g.hit_colour.rgb * max(0.0, dot(n, to_hit));
        if (g.key_color.w > 1.5) {
            // Tekken Tag's three lights (each side's light block, 0x353918), per vertex (vs_skinned), the GS's
            // modulation saturating at 255
            return mix(min(t * i.color.rgb, vec3(1.0)), g.fog_colour.rgb, i.fog);
        }
        let lum = g.ambient.rgb + g.key_color.rgb * max(0.0, dot(n, g.light_dir.xyz)) + g.fill.rgb * max(0.0, n.y);
        return min(t * (g.material.rgb * lum + hit), vec3(1.0));
    }
    let l = abs(dot(flat, g.light_dir.xyz));
    let h = abs(dot(flat, to_hit));
    return t * (0.55 + 0.6 * l + g.hit_colour.rgb * h);
}

// Debug lines (hit volumes, skeleton, attack paths): world-space, vertex colour, drawn on top.
struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(@location(0) pos: vec3<f32>, @location(1) color: vec4<f32>) -> LineOut {
    var o: LineOut;
    o.clip = g.view_proj * vec4(pos, 1.0);
    o.color = color;
    return o;
}

@fragment
fn fs_line(i: LineOut) -> @location(0) vec4<f32> {
    return i.color;
}

// Effect sprites, coloured in the game's palettes (index 0 transparent). Additive: texture × colour added;
// half: texture × colour over the picture at the colour's alpha (the dust's 50 %).
@fragment
fn fs_particle_add(i: VsOut) -> @location(0) vec4<f32> {
    let t = texel(i.uv);
    if (t.a < 0.5) { discard; }
    return vec4(t.rgb * i.color.rgb, 0.0);
}

@fragment
fn fs_particle_alpha(i: VsOut) -> @location(0) vec4<f32> {
    let t = texel(i.uv);
    if (t.a < 0.5) { discard; }
    return vec4(t.rgb * i.color.rgb, i.color.a);
}

// Tekken Tag's arenas' particles as the GS draws them (texture x vertex colour, ALPHA 0x44 by its alpha, or added)
@fragment
fn fs_particle_soft_alpha(i: VsOut) -> @location(0) vec4<f32> {
    let t = texel(i.uv);
    var alpha = i.color.a;
    if (i.env.w < -0.5) {
        let facing = abs(dot(normalize(i.normal), normalize(g.eye.xyz - i.world)));
        alpha *= 0.04 + 0.96 * pow(1.0 - facing, 5.0);
    }
    return vec4(t.rgb * i.color.rgb, t.a * alpha);
}

// (the GS's modulate clamps the texel x colour before the blend's FIX: the colour's alpha, 1 but for Tekken 4's)
@fragment
fn fs_particle_soft_add(i: VsOut) -> @location(0) vec4<f32> {
    let t = texel(i.uv);
    return vec4(min(t.rgb * i.color.rgb, vec3(1.0)) * i.color.a, 0.0);
}

// Tekken Tag's stage strips (the GS's ALPHA 0x48 and 0x89): lights and gloss add Cs x As; painted shadows and dirt
// multiply what is behind by As (vertex alpha x texture alpha, 0x80 = 1).
@fragment
fn fs_stage_add(i: VsOut) -> @location(0) vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    if (cut_away(i.world)) { discard; }
    let t = texel(i.uv);
    return vec4(mix(t.rgb * i.color.rgb, g.fog_colour.rgb, i.fog) * t.a * i.color.a, 0.0);
}

// Tekken Tag's ordinary blend (ALPHA 0x44): the texel over the frame by its alpha times the vertex's
@fragment
fn fs_stage_blend(i: VsOut) -> @location(0) vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    if (cut_away(i.world)) { discard; }
    let t = texel(i.uv);
    return vec4(mix(t.rgb * i.color.rgb, g.fog_colour.rgb, i.fog), t.a * i.color.a);
}

// A Tekken 4 mask's place: the frame's alpha 1 again (the colour kept by the blend)
@fragment
fn fs_alpha_one(i: VsOut) -> @location(0) vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    return vec4(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_stage_shade(i: VsOut) -> @location(0) vec4<f32> {
    if (i.dropped > 0.0) { discard; }
    if (cut_away(i.world)) { discard; }
    let t = texel(i.uv);
    // the frame times As (ALPHA 0x89), which reaches ~2: the blend adds the frame times the part past 1 (rgb)
    let a = t.a * i.color.a;
    return vec4(vec3(max(a - 1.0, 0.0)), min(a, 1.0));
}

// Projective coordinates preserve the reflected camera under perspective and
// window resizing. The receiver's mesh limits the reflection to the surface.
@fragment
fn fs_reflection(i: VsOut) -> @location(0) vec4<f32> {
    var p = i.world;
    if (i.env.w > 0.5) {
        let n = normalize(i.normal);
        p += vec3(n.x, 0.0, n.z) * max(i.world.y - i.env.y, 0.0) * 2.0;
    }
    let clip = g.view_proj * vec4(p, 1.0);
    let uv = clip.xy / clip.w * vec2(0.5, -0.5) + vec2(0.5);
    let t = textureSample(tex, samp, uv);
    var alpha = i.color.a;
    if (i.env.w < -0.5) {
        let facing = abs(dot(normalize(i.normal), normalize(g.eye.xyz - i.world)));
        alpha *= 0.04 + 0.96 * pow(1.0 - facing, 5.0);
    }
    return vec4(t.rgb * i.color.rgb, t.a * alpha);
}

// A bounded underwater capture, projected through the current wave normal.
@fragment
fn fs_refraction(i: VsOut) -> @location(0) vec4<f32> {
    let incident = normalize(i.world - g.eye.xyz);
    let ray = refract(incident, normalize(i.normal), i.env.z);
    let t = max(i.world.y - i.env.y, 0.0) / max(-ray.y, 0.05);
    let p = i.world + ray * t;
    let clip = g.view_proj * vec4(p, 1.0);
    let uv = clamp(clip.xy / clip.w * vec2(0.5, -0.5) + vec2(0.5), vec2(0.001), vec2(0.999));
    let texel = textureSample(tex, samp, uv);
    return vec4(texel.rgb, 1.0);
}

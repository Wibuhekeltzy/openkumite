// Android Adreno only (#474). Keep stage UV, fog and near-cut calculations
// out of startup particle pipelines. The soft-alpha path still uses the
// Fresnel flag, surface normal and position.
@vertex
fn vs_particle_adreno(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>,
               @location(3) cell: vec4<f32>, @location(4) normal: vec4<f32>) -> VsOut {
    var o: VsOut;
    o.clip = g.view_proj * vec4(pos, 1.0);
    o.uv = uv;
    o.color = color;
    o.world = pos;
    o.normal = normal.xyz;
    o.env = cell;
    return o;
}

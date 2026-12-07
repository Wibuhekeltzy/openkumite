//! An off-screen stage mesh is not drawn in the glow passes either: the glow depth pass's occluders and the
//! glow colour pass's sources are culled like the main pass (round 12 — the glow passes were the last unculled
//! per-mesh loops in the frame; upstream never culled them). On a GPU; skipped without one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use glam::Vec3;
use kumite_render::{Camera, RenderSettings, Renderer, StaticVertex};

#[test]
fn off_screen_meshes_add_no_draw_calls_with_glow_on() {
    let Ok(mut r) = Renderer::headless(64, 48).map_err(|e| eprintln!("skipping: {e:#}")) else { return };
    r.set_settings(RenderSettings { glow: true, ..RenderSettings::default() });
    let white = r.texture(1, 1, &[255; 4]);
    let quad = |c: [[f32; 3]; 4]| -> Vec<StaticVertex> { c.map(|pos| StaticVertex { pos, uv: [0.0; 2], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] }).to_vec() };
    let idx = [0, 1, 2, 0, 2, 3];
    // a wall in front of the camera (opaque) and a lamp beside it (blend 1, a glow source)
    let wall = r.static_mesh(&quad([[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 2.0, -1.0], [-1.0, 2.0, -1.0]]), &idx, white.clone());
    let lamp = r.static_mesh(&quad([[2.0, 0.0, -1.0], [3.0, 0.0, -1.0], [3.0, 2.0, -1.0], [2.0, 2.0, -1.0]]), &idx, white.clone()).blended(1);
    // the same two meshes far to the right, wholly off-screen
    let far_wall = r.static_mesh(&quad([[50.0, 0.0, -1.0], [52.0, 0.0, -1.0], [52.0, 2.0, -1.0], [50.0, 2.0, -1.0]]), &idx, white.clone());
    let far_lamp = r.static_mesh(&quad([[53.0, 0.0, -1.0], [54.0, 0.0, -1.0], [54.0, 2.0, -1.0], [53.0, 2.0, -1.0]]), &idx, white.clone()).blended(1);
    let cam = Camera::new(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 0.0), 0.8);
    // (round 25: the strips the frame used to build per frame — the lamp is the statics'
    // index 1, blend 1, so it is chain 1's (0, false, 1); the far lamp is index 3. The
    // test's point is that the off-screen meshes add no draws in ANY pass, so the strips
    // are passed explicitly instead of left empty.)
    let near = r.render_with(&cam, &[], &[&wall, &lamp], &[(0, false, 1)], None, &[], None, &[], None).unwrap();
    let far = r.render_with(&cam, &[], &[&wall, &lamp, &far_wall, &far_lamp], &[(0, false, 1), (0, false, 3)], None, &[], None, &[], None).unwrap();
    assert!(near.draw_calls > 0, "the on-screen meshes are drawn");
    assert_eq!(near.draw_calls, far.draw_calls, "off-screen meshes must add no draws (main, strips, glow depth, glow colour)");
}

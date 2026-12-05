//! A static the camera cannot see adds no draws anywhere — not even in the floor-shadow pass,
//! where the shadow picture alone would keep it: the mesh below is off-screen (past the right
//! edge) but inside the shadow picture (within 2.9 m of the target), so only the per-frame
//! `visible` bit culls it there (round 13 — the bit is computed once per frame instead of once
//! per pass; the glow test's far meshes are off-picture too, so they cannot pin this site).
//! On a GPU; skipped without one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use glam::Vec3;
use kumite_render::{Camera, Renderer, Shadow, StaticVertex};

#[test]
fn off_screen_but_on_picture_meshes_add_no_draw_calls_with_shadows() {
    let Ok(mut r) = Renderer::headless(64, 48).map_err(|e| eprintln!("skipping: {e:#}")) else { return };
    let white = r.texture(1, 1, &[255; 4]);
    let quad = |c: [[f32; 3]; 4]| -> Vec<StaticVertex> { c.map(|pos| StaticVertex { pos, uv: [0.0; 2], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] }).to_vec() };
    let idx = [0, 1, 2, 0, 2, 3];
    // a wall in front of the camera, inside the shadow picture
    let wall = r.static_mesh(&quad([[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 2.0, -1.0], [-1.0, 2.0, -1.0]]), &idx, white.clone());
    // past the right edge (its nearest corner is 32 degrees off-axis against a 29-degree
    // half-field) but inside the picture (x, z within 2.9 m of the target, under a straight-down
    // light): only the `visible` bit can cull it from the floor-shadow pass
    let edge = r.static_mesh(&quad([[2.2, 0.0, 1.5], [2.7, 0.0, 1.5], [2.7, 1.0, 2.0], [2.2, 1.0, 2.0]]), &idx, white.clone());
    let mut cam = Camera::new(Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 0.0), 0.8);
    cam.shadow = Some(Shadow { toward: Vec3::new(0.0, 1.0, 0.0), floor: 0.0, colour: Vec3::ZERO, alpha: Some(0.5), around: None });
    let near = r.render_with(&cam, &[], &[&wall], &[], None, &[], None, &[], None).unwrap();
    let far = r.render_with(&cam, &[], &[&wall, &edge], &[], None, &[], None, &[], None).unwrap();
    assert!(near.draw_calls > 0, "the on-screen wall is drawn");
    assert_eq!(near.draw_calls, far.draw_calls, "the off-screen mesh must add no draws (main or floor-shadow)");
}

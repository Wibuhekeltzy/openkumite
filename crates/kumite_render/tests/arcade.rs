//! An arcade stage's model is drawn against the floor's depth: what of it lies under the floor is hidden (the
//! helipad's tower below its deck), as the arcade shows it. On a GPU; skipped without one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use glam::Vec3;
use kumite_render::{Camera, Renderer, StaticVertex};

#[test]
fn the_floor_hides_the_model_under_it() {
    let Ok(mut r) = Renderer::headless(64, 48).map_err(|e| eprintln!("skipping: {e:#}")) else { return };
    let white = r.texture(1, 1, &[255; 4]);
    let quad = |c: [[f32; 3]; 4], color: [f32; 4]| -> Vec<StaticVertex> { c.map(|pos| StaticVertex { pos, uv: [0.0; 2], color, cell: [0.0; 4], normal: [0.0; 4] }).to_vec() };
    let idx = [0, 1, 2, 0, 2, 3];
    // a green floor at y 0, and a red wall of the model 10 m away, all of it under the floor
    let floor = r.static_mesh(&quad([[-50.0, 0.0, -50.0], [50.0, 0.0, -50.0], [50.0, 0.0, 50.0], [-50.0, 0.0, 50.0]], [0.0, 1.0, 0.0, 1.0]), &idx, white.clone());
    let wall = r.sorted_mesh(&quad([[-20.0, -30.0, -10.0], [20.0, -30.0, -10.0], [20.0, -0.5, -10.0], [-20.0, -0.5, -10.0]], [1.0, 0.0, 0.0, 1.0]), &idx, white);
    // looking down through the floor at the wall
    let mut cam = Camera::new(Vec3::new(0.0, 2.0, 5.0), Vec3::new(0.0, -1.0, -10.0), 0.8);
    (cam.sky_cull, cam.sky_depth) = (false, true);
    r.render_with(&cam, &[&wall], &[&floor], &[], None, &[], None, &[], None).unwrap();
    let img = r.capture().unwrap();
    let p = &img.rgba[((img.height / 2 * img.width + img.width / 2) * 4) as usize..][..4];
    assert!(p[1] > p[0], "the wall over the floor: {p:?}");
}

/// The arcade draws its scene after its floor: the model's ground, 5 cm under the floor, shows over it (the
/// schoolyard's beyond 10 m), with the tower still hidden; its colours scale the texels' bytes (128 = 1).
#[test]
fn the_scenes_ground_shows_over_the_floor() {
    let Ok(mut r) = Renderer::headless(64, 48).map_err(|e| eprintln!("skipping: {e:#}")) else { return };
    let white = r.texture(1, 1, &[255; 4]);
    let quad = |c: [[f32; 3]; 4], color: [f32; 4]| -> Vec<StaticVertex> { c.map(|pos| StaticVertex { pos, uv: [0.0; 2], color, cell: [0.0; 4], normal: [0.0; 4] }).to_vec() };
    let idx = [0, 1, 2, 0, 2, 3];
    let floor = r.static_mesh(&quad([[-50.0, 0.0, -50.0], [50.0, 0.0, -50.0], [50.0, 0.0, 50.0], [-50.0, 0.0, 50.0]], [0.0, 1.0, 0.0, 1.0]), &idx, white.clone());
    // the ground: red at half
    let ground = r.sorted_mesh(&quad([[-50.0, -0.05, -50.0], [50.0, -0.05, -50.0], [50.0, -0.05, 50.0], [-50.0, -0.05, 50.0]], [0.5, 0.0, 0.0, 1.0]), &idx, white);
    let mut cam = Camera::new(Vec3::new(0.0, 2.0, 5.0), Vec3::new(0.0, -1.0, -10.0), 0.8);
    (cam.sky_cull, cam.sky_depth, cam.sky_scene) = (false, true, true);
    r.render_with(&cam, &[&ground], &[&floor], &[], None, &[], None, &[], None).unwrap();
    let img = r.capture().unwrap();
    let p = &img.rgba[((img.height / 2 * img.width + img.width / 2) * 4) as usize..][..4];
    assert!(p[0] > p[1] && (126..=129).contains(&p[0]), "the ground over the floor, its red at half: {p:?}");
}

/// An effect stays where it is in the world when the floor follows the fighters by whole map periods (#426: the
/// effects were moved with the floor, 25 m off once the fighters were 12.5 m from the stage's centre).
#[test]
fn an_effect_is_not_moved_with_the_floor() {
    let Ok(mut r) = Renderer::headless(64, 48).map_err(|e| eprintln!("skipping: {e:#}")) else { return };
    let white = r.texture(1, 1, &[255; 4]);
    let v = |pos: [f32; 3]| StaticVertex { pos, uv: [0.5; 2], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] };
    // a 1 m square spark 30 m along x, the camera on it, the floor laid a period (25 m) along
    let s = [v([29.5, 0.5, 0.0]), v([30.5, 0.5, 0.0]), v([30.5, 1.5, 0.0]), v([29.5, 1.5, 0.0])];
    let spark = [s[0], s[1], s[2], s[0], s[2], s[3]];
    let mut cam = Camera::new(Vec3::new(30.0, 1.0, 5.0), Vec3::new(30.0, 1.0, 0.0), 0.8);
    cam.floor = glam::Mat4::from_translation(Vec3::new(25.0, 0.0, 0.0));
    let particles = kumite_render::Particles { texture: &white, alpha: &[], additive: &spark, flat_alpha: &[], flat_add: &[], soft_alpha: &[], soft_add: &[], sheets: &[] };
    r.render_with(&cam, &[], &[], &[], None, &[], Some(&particles), &[], None).unwrap();
    let img = r.capture().unwrap();
    let p = &img.rgba[((img.height / 2 * img.width + img.width / 2) * 4) as usize..][..4];
    assert!(p[..3].iter().all(|&c| c > 200), "the spark at the centre: {p:?}");
}

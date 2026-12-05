//! Headless GPU tests: pipeline creation on a real device.
//!
//! The unit tests in `lib.rs` only parse and validate the shader; they cannot tell whether the
//! pipelines in `Renderer::init` are created with matching bind group layouts, vertex buffers
//! and formats. These tests create a real renderer headlessly (no window, no adapter on this
//! VM — they skip there) and fail if `wgpu` reports a validation error while it draws.
//! (Round 11, from Claude's code reply, adapted to wgpu 30 as installed: `Instance::new` takes
//! the descriptor by value but `InstanceDescriptor` has no `Default` — the repo's
//! `new_without_display_handle_from_env()` is used, as `Renderer::headless` does;
//! `request_adapter` returns a `Result`, `request_device` takes a single argument and returns a
//! `Result`, `on_uncaptured_error` takes an `Arc`, `device.poll` takes a `PollType` (not
//! `Maintain`), `get_mapped_range` returns a `Result`, and `pollster` needs no dev-dependency —
//! it is already a normal dependency of this crate. Round 12: the error log is registered on the
//! renderer's own device — the old version registered its channel on a second, throwaway device,
//! so a renderer's validation error could never reach it — and errors are collected, not
//! panicked on inside the handler.)

use wgpu::{BufferUsages, Device, Queue};

/// Validation errors collected from a device, asserted at the end of the test instead of
/// panicking inside the handler (a panic there can abort on some backends — round 12, from
/// Claude's code reply).
#[derive(Clone, Default)]
pub struct ErrorLog(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl ErrorLog {
    pub fn push(&self, s: String) {
        if let Ok(mut v) = self.0.lock() {
            v.push(s);
        }
    }
    pub fn take(&self) -> Vec<String> {
        self.0.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
    }
}

/// A 16-byte device buffer, to try mapping: if the buffer maps, the queue really runs.
async fn map_buffer(device: &Device, queue: &Queue) -> bool {
    let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("test_gpu_map"), size: 16, usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST, mapped_at_creation: false });
    let res = device.create_buffer(&wgpu::BufferDescriptor { label: Some("test_gpu_src"), size: 16, usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC, mapped_at_creation: true });
    let Ok(mut mapped) = res.slice(..).get_mapped_range_mut() else { return false };
    let mut bytes = [0u8; 16];
    bytes[..4].copy_from_slice(&1u32.to_le_bytes());
    mapped.copy_from_slice(&bytes);
    res.unmap();
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test_gpu_copy") });
    enc.copy_buffer_to_buffer(&res, 0, &buf, 0, 16);
    queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let Ok(Ok(())) = rx.recv_timeout(std::time::Duration::from_secs(5)) else {
        return false;
    };
    let Ok(data) = buf.slice(..).get_mapped_range() else { return false };
    data[..4] == 1u32.to_le_bytes()
}

/// A real renderer on a headless device, with validation errors collected: `Some(renderer, log)`
/// when a device exists, `None` (skip) when there is no adapter. The log is registered on the
/// renderer's own device, so errors from the operations the test runs on it — the trivial frame,
/// the buffer round-trip — are collected and asserted by the test. Construction-time layout
/// mismatches are pinned statically by `spin_layout_matches_the_shader` and the WGSL validation
/// test instead: the handler can only be registered once the device exists, so an error raised
/// while the pipelines are created reaches the default handler, not this log.
async fn capture_validation() -> Option<(crate::Renderer, ErrorLog)> {
    let log = ErrorLog::default();
    let renderer = crate::Renderer::headless(64, 64).ok()?;
    let sink = log.clone();
    renderer.device().on_uncaptured_error(std::sync::Arc::new(move |e: wgpu::Error| sink.push(format!("{e}"))));
    Some((renderer, log))
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    /// `Renderer::headless` builds on a real device and a trivial frame draws without a
    /// validation error. (Skips with no adapter — this VM has none — and expects a software
    /// adapter on CI.)
    #[test]
    fn headless_renderer_creates_all_pipelines() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the headless pipeline test");
            return;
        };
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        let rendered = renderer.render_with(&cam, &[], &[], &[], None, &[], None, &[], None).is_ok();
        assert!(rendered, "a trivial frame renders on the headless device");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        assert!(pollster::block_on(map_buffer(device, &renderer.queue)), "a buffer round-trip works on the device");
        drop(renderer);
    }

    /// The statics toggle really skips the stage's meshes: one on-screen static mesh draws with
    /// the toggles off and draws nothing with `statics` on. (Skips with no adapter.)
    #[test]
    fn statics_toggle_skips_the_stage_meshes() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the statics toggle test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let mesh = renderer.static_mesh(&quad, &[0, 1, 2, 0, 2, 3], tex);
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        let statics = [&mesh];
        let off = renderer.render_with(&cam, &[], &statics, &[], None, &[], None, &[], None);
        assert!(off.is_ok(), "a frame with one static mesh renders");
        assert_eq!(off.map_or(0, |s| s.draw_calls), 1, "the on-screen mesh draws once with the toggles off");
        renderer.set_toggles(crate::diag::PassToggles { statics: true, ..Default::default() });
        let on = renderer.render_with(&cam, &[], &statics, &[], None, &[], None, &[], None);
        assert!(on.is_ok(), "a frame with statics skipped renders");
        assert_eq!(on.map_or(0, |s| s.draw_calls), 0, "the mesh draws nothing with statics skipped");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// The `no_cull` toggle really disables culling: an off-screen static mesh draws nothing
    /// with the toggles off and draws once with `no_cull` on. (Skips with no adapter.)
    #[test]
    fn no_cull_toggle_disables_culling() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the no_cull toggle test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        // past the right edge: at 5 m ahead the half-width is 5 * tan(0.4) = 2.11 m
        let quad = [
            crate::StaticVertex { pos: [4.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [6.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [6.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [4.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let mesh = renderer.static_mesh(&quad, &[0, 1, 2, 0, 2, 3], tex);
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        let statics = [&mesh];
        let off = renderer.render_with(&cam, &[], &statics, &[], None, &[], None, &[], None);
        assert!(off.is_ok(), "a frame with one off-screen mesh renders");
        assert_eq!(off.map_or(0, |s| s.draw_calls), 0, "the off-screen mesh draws nothing with culling on");
        renderer.set_toggles(crate::diag::PassToggles { no_cull: true, ..Default::default() });
        let on = renderer.render_with(&cam, &[], &statics, &[], None, &[], None, &[], None);
        assert!(on.is_ok(), "a frame with culling off renders");
        assert_eq!(on.map_or(0, |s| s.draw_calls), 1, "the off-screen mesh draws once with no_cull");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// Batched statics draw once per batch: two same-material quads merge into one batch (one
    /// draw call) and the per-mesh loop skips them; without the batches they draw twice.
    /// (Skips with no adapter.) This is the wiring test for `BatchedStatics::build` + the
    /// `batched` flag + the bucket-0/4 batch draw in `render_with`.
    #[test]
    fn batched_statics_draw_once_per_batch() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the batched statics test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = |x0: f32, x1: f32| {
            [
                crate::StaticVertex { pos: [x0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x1, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x1, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            ]
        };
        let (qa, qb) = (quad(0.0, 1.0), quad(1.0, 2.0));
        let idx = [0, 1, 2, 0, 2, 3];
        let mut ma = renderer.static_mesh(&qa, &idx, tex.clone());
        let mut mb = renderer.static_mesh(&qb, &idx, tex.clone());
        let inputs = [
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: false, bounds: ma.bounds(), vertices: &qa, indices: Some(&idx) },
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: false, bounds: mb.bounds(), vertices: &qb, indices: Some(&idx) },
        ];
        let limits = crate::static_batch::BatchLimits { cell_size: 10.0, max_vertices: 65_535, max_indices: 600_000 };
        let bs = renderer.build_batches(&inputs, limits, true).expect("two same-material quads batch");
        assert_eq!(bs.stats.batches, 1, "the two quads merge into one batch");
        assert_eq!(bs.batched, vec![true, true], "both meshes are drawn by the batch");
        assert_eq!(bs.hazards.as_ref().map_or(0, |h| h.total), 0, "adjacent quads in plan order are no hazard");
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        let statics = [&ma, &mb];
        // per-mesh first, before the `batched` flags are set: the two quads draw twice
        let plain = renderer.render_with(&cam, &[], &statics, &[], None, &[], None, &[], None);
        assert!(plain.is_ok(), "a frame without the batches renders");
        assert_eq!(plain.map_or(0, |s| s.draw_calls), 2, "the two quads draw twice per-mesh");
        ma.set_batched(bs.batched[0]);
        mb.set_batched(bs.batched[1]);
        let statics = [&ma, &mb];
        let batched = renderer.render_with(&cam, &[], &statics, &[], Some(&bs), &[], None, &[], None);
        assert!(batched.is_ok(), "a frame with batched statics renders");
        assert_eq!(batched.map_or(0, |s| s.draw_calls), 1, "the two quads draw once as one batch");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// Regression (round 23): floor-cell statics batch, and their batch is never culled. Every
    /// stage mesh on device has `cell.w > 0.5`, so the old input filter (which excluded
    /// floor-cell meshes) gave the batcher 0 meshes and 0 batches on every stage while the
    /// stage held thousands of meshes — the "batching never engaged" the device log proved.
    /// Two off-screen floor-cell quads merge into one batch (marked `cells`), and the batch
    /// still draws when its bounds are off-screen (the shader moves its vertices by whole
    /// windows, so its bounds do not say where it is drawn — the per-mesh `cells` flag's
    /// treatment); the same quads as non-floor-cell batch into a batch that IS culled
    /// off-screen. (Skips with no adapter.)
    #[test]
    fn floor_cell_statics_batch_and_are_never_culled() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the floor-cell batch test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        // past the right edge, as the no_cull test: at 5 m ahead the half-width is 2.11 m
        let quad = |x0: f32, x1: f32, w: f32| {
            [
                crate::StaticVertex { pos: [x0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0, 0.0, 0.0, w], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x1, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0, 0.0, 0.0, w], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x1, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0, 0.0, 0.0, w], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [x0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0, 0.0, 0.0, w], normal: [0.0, 0.0, 1.0, 0.0] },
            ]
        };
        let idx = [0, 1, 2, 0, 2, 3];
        let limits = crate::static_batch::BatchLimits { cell_size: 10.0, max_vertices: 65_535, max_indices: 600_000 };
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        // floor-cell (cell.w = 1): they batch, the batch is marked cells, and it draws off-screen
        let (qa, qb) = (quad(4.0, 5.0, 1.0), quad(5.0, 6.0, 1.0));
        let mut ma = renderer.static_mesh(&qa, &idx, tex.clone());
        let mut mb = renderer.static_mesh(&qb, &idx, tex.clone());
        let inputs = [
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: true, bounds: ma.bounds(), vertices: &qa, indices: Some(&idx) },
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: true, bounds: mb.bounds(), vertices: &qb, indices: Some(&idx) },
        ];
        let bs = renderer.build_batches(&inputs, limits, true).expect("two floor-cell quads batch");
        assert_eq!(bs.stats.batches, 1, "the two floor-cell quads merge into one batch");
        assert_eq!(bs.batched, vec![true, true], "both floor-cell meshes are drawn by the batch");
        assert_eq!(bs.batches.len(), 1, "one batch");
        assert!(bs.batches[0].cells, "the batch holding floor-cell meshes is marked cells");
        ma.set_batched(bs.batched[0]);
        mb.set_batched(bs.batched[1]);
        let statics = [&ma, &mb];
        let drawn = renderer.render_with(&cam, &[], &statics, &[], Some(&bs), &[], None, &[], None);
        assert!(drawn.is_ok(), "a frame with the floor-cell batch renders");
        assert_eq!(drawn.map_or(0, |s| s.draw_calls), 1, "the off-screen floor-cell batch still draws (never culled)");
        // the control: the same quads as non-floor-cell batch, but the batch IS culled off-screen
        let (qc, qd) = (quad(4.0, 5.0, 0.0), quad(5.0, 6.0, 0.0));
        let mut mc = renderer.static_mesh(&qc, &idx, tex.clone());
        let mut md = renderer.static_mesh(&qd, &idx, tex.clone());
        let inputs = [
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: false, bounds: mc.bounds(), vertices: &qc, indices: Some(&idx) },
            crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: false, bounds: md.bounds(), vertices: &qd, indices: Some(&idx) },
        ];
        let plain = renderer.build_batches(&inputs, limits, true).expect("two plain quads batch");
        assert_eq!(plain.stats.batches, 1, "the two plain quads merge into one batch");
        assert!(!plain.batches[0].cells, "the plain batch is not marked cells");
        mc.set_batched(plain.batched[0]);
        md.set_batched(plain.batched[1]);
        let statics = [&mc, &md];
        let culled = renderer.render_with(&cam, &[], &statics, &[], Some(&plain), &[], None, &[], None);
        assert!(culled.is_ok(), "a frame with the plain batch renders");
        assert_eq!(culled.map_or(0, |s| s.draw_calls), 0, "the off-screen plain batch is culled");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// Regression (round 14): a static draw under the 'static' pipeline must have bind group 2
    /// bound. `static_layout` declares the spin group, and wgpu requires a group at every index
    /// the pipeline's layout declares even when the shader never reads it — before the fix the
    /// device froze at match start ("The current set RenderPipeline with 'static' label expects
    /// a BindGroup to be set at index 2"), while the title/select screens never drew with
    /// 'static' and so worked. `sky_first = false` is the failing order: the statics draw
    /// before any sky mesh binds group 2. (Skips with no adapter.)
    #[test]
    fn static_draws_bind_the_spin_group() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the static bind-group test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let mesh = renderer.static_mesh(&quad, &[0, 1, 2, 0, 2, 3], tex.clone());
        let sky_mesh = renderer.sorted_mesh(&quad, &[0, 1, 2, 0, 2, 3], tex);
        let mut cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        cam.sky_first = false;
        let statics = [&mesh];
        let sky = [&sky_mesh];
        let rendered = renderer.render_with(&cam, &sky, &statics, &[], None, &[], None, &[], None);
        assert!(rendered.is_ok(), "a frame with a static and a sky mesh renders");
        assert_eq!(rendered.map_or(0, |s| s.draw_calls), 2, "the static and the sky mesh each draw once");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// Regression (round 20, from Claude's reply #5): one frame covering every draw class —
    /// a static, a sky mesh, a skinned fighter, a blob shadow, flat particles and a backdrop —
    /// renders with no validation error. Before the layout split the Force/Ball fault lived
    /// here: the skinned draws bind the bones group at index 2, and the floor-shadow block
    /// only rebinds the identity spin group when the stage has a shadow picture — Force and
    /// the Ball court have none, so on build 63b6b000e the flat court lines (Ball, every
    /// frame) and the hit sparks (Force, on contact) raised "'bones' ... is not compatible
    /// with the corresponding bindGroupLayout with 'spin' label" and kicked back to the
    /// title. After the split no static pipeline declares group 2 at all (only `vs_sky`
    /// does, and it binds its own spin group), so no stale bones group can reach a static
    /// draw. The camera has no shadow (so no shadow picture) — exactly Force
    /// (scene.shadow = None) and the Ball court. (Skips with no adapter.)
    #[test]
    fn a_frame_with_every_draw_class_renders_clean() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the every-draw-class test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let indices = [0u32, 1, 2, 0, 2, 3];
        let mesh = renderer.static_mesh(&quad, &indices, tex.clone());
        let sky_mesh = renderer.sorted_mesh(&quad, &indices, tex.clone());
        // one skinned quad: every vertex on joint 0, full weight there
        let verts = [
            crate::SkinVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], look: [0.0; 4] },
            crate::SkinVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], look: [0.0; 4] },
            crate::SkinVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], look: [0.0; 4] },
            crate::SkinVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], look: [0.0; 4] },
        ];
        let model = renderer.skinned(&verts, &indices, indices.len(), [indices.len(), indices.len()], tex.clone());
        // the Ball court's lines: flat (untextured) triangles, drawn every frame
        let flat = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.1, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let particles = crate::Particles { texture: &tex, alpha: &[], additive: &[], flat_alpha: &[], flat_add: &flat, soft_alpha: &[], soft_add: &[], sheets: &[] };
        // a blob shadow and a backdrop picture, as Force and the arcade fight have
        renderer.set_blob_shadows(flat.to_vec());
        renderer.backdrop = vec![(tex.clone(), quad.to_vec())];
        // no shadow on the camera: no shadow picture, so the floor-shadow block never runs —
        // exactly Force (scene.shadow = None) and the Ball court
        let mut cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        cam.sky_first = false;
        let sky = [&sky_mesh];
        let statics = [&mesh];
        let models = [&model];
        let rendered = renderer.render_with(&cam, &sky, &statics, &[], None, &models, Some(&particles), &[], None);
        assert!(rendered.is_ok(), "a frame with every draw class renders");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// The batching pixel A/B (round 18): one quad rendered per-mesh and as a batch
    /// captures to the same pixels — the offscreen capture the A/B relies on works,
    /// and batching does not change the picture. (Skips with no adapter.)
    #[test]
    fn batched_and_per_mesh_renders_match() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the batch A/B test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let indices = [0u32, 1, 2, 0, 2, 3];
        let mut mesh = renderer.static_mesh(&quad, &indices, tex.clone());
        let sky_mesh = renderer.sorted_mesh(&quad, &indices, tex.clone());
        let cfg = crate::static_batch::BatchConfig::default();
        let bounds = [glam::Vec3::new(-1.0, 0.0, 0.0), glam::Vec3::new(1.0, 2.0, 0.0)];
        let batched = renderer
            .build_batches(
                &[crate::batched_statics::BatchInput { texture: &tex, blend: 0, flags: 0, cells: false, bounds, vertices: &quad, indices: Some(&indices) }],
                cfg.limits(crate::static_batch::auto_cell_size(&[bounds], cfg.tiles)),
                cfg.hazards,
            )
            .expect("the quad builds into a batch");
        let mut cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        cam.sky_first = false;
        let sky = [&sky_mesh];
        // (the same two renders the A/B does: per-mesh, then batched)
        let per_mesh = [&mesh];
        let rendered = renderer.render_with(&cam, &sky, &per_mesh, &[], None, &[], None, &[], None);
        assert!(rendered.is_ok(), "the per-mesh frame renders");
        let a = renderer.capture().expect("the per-mesh frame reads back");
        mesh.set_batched(true);
        let batched_statics = [&mesh];
        let rendered = renderer.render_with(&cam, &sky, &batched_statics, &[], Some(&batched), &[], None, &[], None);
        assert!(rendered.is_ok(), "the batched frame renders");
        let b = renderer.capture().expect("the batched frame reads back");
        assert!(a.width > 0 && a.height > 0 && b.width == a.width && b.height == a.height, "both captures are the headless frame size");
        let d = crate::diag::diff_rgba(&a.rgba, &b.rgba, a.width, 0).expect("the two captures diff");
        assert_eq!(d.differing, 0, "batched and per-mesh renders differ: {}", d.summary());
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// Regression (round 19): the scratch pool's buffers are rewritten in place via
    /// `queue.write_buffer` when a slot is reused, so they need COPY_DST. Before the fix the
    /// second frame's backdrop rewrite raised "Usage flags BufferUsages(VERTEX) ... do not
    /// contain required usage flags BufferUsages(COPY_DST)" — on the device wgpu's default
    /// uncaptured-error handler panics on it, which is the Bowl / Force / Tag Brawl /
    /// arcade-loading error (back to the main menu, or a force close). Two frames with the
    /// same backdrop, then a smaller one: the equal-length reuse and the shrink both rewrite
    /// in place. (Skips with no adapter.)
    #[test]
    fn scratch_buffers_rewrite_in_place_across_frames() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the scratch buffer test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let tri = |y0: f32, y1: f32| {
            [
                crate::StaticVertex { pos: [-1.0, y0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [1.0, y0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [1.0, y1, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [1.0, y1, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [-1.0, y1, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
                crate::StaticVertex { pos: [-1.0, y0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            ]
        };
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        // two backdrop pictures, then one: the second frame reuses both slots at the same
        // length, the third reuses the first slot with a smaller list
        renderer.backdrop = vec![(tex.clone(), tri(0.0, 1.0).to_vec()), (tex.clone(), tri(1.0, 2.0).to_vec())];
        let first = renderer.render_with(&cam, &[], &[], &[], None, &[], None, &[], None);
        assert!(first.is_ok(), "the first frame with a backdrop renders");
        let second = renderer.render_with(&cam, &[], &[], &[], None, &[], None, &[], None);
        assert!(second.is_ok(), "the second frame with the same backdrop renders");
        renderer.backdrop = vec![(tex.clone(), tri(0.0, 1.0).to_vec())];
        let third = renderer.render_with(&cam, &[], &[], &[], None, &[], None, &[], None);
        assert!(third.is_ok(), "a frame with a smaller backdrop renders");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// The spin layout the shader declares (group 2, binding 1, a 4x4 matrix) is the layout the
    /// renderer binds: the shared entries and the shader's table agree.
    #[test]
    fn spin_layout_matches_the_shader() {
        let entries = crate::spin_bind_group_layout_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].binding, 1);
        assert!(matches!(entries[0].visibility, wgpu::ShaderStages::VERTEX));
        assert!(matches!(entries[0].ty, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }));
    }

    /// The cached strips list is the per-frame list (round 25, DeepSeek reply #2 §3): a
    /// stage-like spread of blends and late flags, built once by `build_strips`, equals the
    /// chain the frame used to build every frame — statics' blends 1-3 then 4, the sky's,
    /// the late meshes opaque then their strips — and the statics prefix is its first
    /// chains. (Skips with no adapter: the meshes need a real renderer.)
    #[test]
    fn build_strips_matches_the_per_frame_list() {
        let Some((renderer, _)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the strips cache test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let idx = [0, 1, 2, 0, 2, 3];
        let statics = vec![
            renderer.static_mesh(&quad, &idx, tex.clone()),
            renderer.static_mesh(&quad, &idx, tex.clone()).blended(1),
            renderer.static_mesh(&quad, &idx, tex.clone()).blended(2),
            renderer.static_mesh(&quad, &idx, tex.clone()).blended(3),
            renderer.static_mesh(&quad, &idx, tex.clone()).blended(4),
            renderer.static_mesh(&quad, &idx, tex.clone()).blended(4).late(),
        ];
        let sky = vec![
            renderer.sorted_mesh(&quad, &idx, tex.clone()),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(1),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(2),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(3),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(4),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).late(),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(4).late(),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(1).late(),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(2).late(),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(3).late(),
        ];
        let mut strips = Vec::new();
        let statics_len = crate::build_strips(&statics, &sky, &mut strips);
        assert_eq!(statics_len, 4, "the statics part is chains 1-2 (blends 1, 2, 3, 4)");
        assert_eq!(
            strips,
            vec![
                (0, false, 1),
                (0, false, 2),
                (0, false, 3),
                (0, false, 4),
                (3, true, 1),
                (3, true, 2),
                (3, true, 3),
                (3, true, 4),
                (usize::MAX, true, 5),
                (usize::MAX, true, 6),
                (3, true, 7),
                (3, true, 8),
                (3, true, 9),
            ],
            "the cached list is the per-frame chain, in order (blend 0 and the late static are in no chain)"
        );
        drop(renderer);
    }

    /// A frame drawn with the cached strips draws the strips (round 25): one blend-1
    /// static, one blend-4 static (main + fringe), one blend-2 sky mesh, one late blend-4
    /// sky mesh (opaque) and one late blend-1 sky mesh — six draws, no validation error.
    /// (Skips with no adapter.)
    #[test]
    fn a_frame_with_the_cached_strips_draws_them() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the cached strips frame test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let idx = [0, 1, 2, 0, 2, 3];
        let statics = vec![renderer.static_mesh(&quad, &idx, tex.clone()).blended(1), renderer.static_mesh(&quad, &idx, tex.clone()).blended(4)];
        let sky = vec![
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(2),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(4).late(),
            renderer.sorted_mesh(&quad, &idx, tex.clone()).blended(1).late(),
        ];
        let mut strips = Vec::new();
        assert_eq!(crate::build_strips(&statics, &sky, &mut strips), 2);
        let cam = crate::Camera::new(glam::Vec3::new(0.0, 1.0, 5.0), glam::Vec3::new(0.0, 1.0, 0.0), 0.8);
        let sky_refs: Vec<_> = sky.iter().collect();
        let statics_refs: Vec<_> = statics.iter().collect();
        let rendered = renderer.render_with(&cam, &sky_refs, &statics_refs, &strips, None, &[], None, &[], None);
        assert!(rendered.is_ok(), "a frame with the cached strips renders");
        assert_eq!(rendered.map_or(0, |s| s.draw_calls), 6, "one main draw (the blend-4 static) plus five strips");
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// The sort-skip meter's counts for a mesh (round 26): a plain function, not a closure,
    /// so it does not hold an immutable borrow of the mesh across a `move_mesh` call.
    fn sort_meter_counts(mesh: &crate::StaticMesh) -> (u64, u64) {
        let m = mesh.sort_meter.borrow();
        (m.same, m.changed)
    }

    /// The sort-skip (round 26, Manus Job 3): a mesh sorted twice with identical inputs
    /// skips the second sort entirely — the meter's `same` count rises, the index order is
    /// not recomputed and the index buffer is not rewritten (`order_changed` stays put) —
    /// and any input change (view, cull flag, or a `move_mesh` generation bump) re-sorts.
    /// (Skips with no adapter: `sort_mesh` writes to a real index buffer.)
    #[test]
    fn a_second_sort_with_identical_inputs_skips_the_sort() {
        let Some((mut renderer, log)) = pollster::block_on(capture_validation()) else {
            eprintln!("no adapter: skipping the sort-skip test");
            return;
        };
        let tex = renderer.texture(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255]);
        let quad = [
            crate::StaticVertex { pos: [-1.0, 0.0, 0.0], uv: [0.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 0.0, 0.0], uv: [1.0, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [1.0, 2.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
            crate::StaticVertex { pos: [-1.0, 2.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0, 0.0, 1.0, 0.0] },
        ];
        let mut mesh = renderer.sorted_mesh(&quad, &[0, 1, 2, 0, 2, 3], tex);
        let view = glam::Mat4::IDENTITY;
        // First sort: a real sort, and the first write of the index buffer.
        renderer.sort_mesh(&mesh, view, true);
        assert_eq!(sort_meter_counts(&mesh), (0, 1), "the first sort counts as changed");
        assert_eq!(mesh.order_changed.get(), 1, "the first sort writes the index buffer");
        assert_eq!(mesh.order_same.get(), 0);
        // Identical inputs: the skip returns early — no re-sort, no write.
        renderer.sort_mesh(&mesh, view, true);
        assert_eq!(sort_meter_counts(&mesh), (1, 1), "the identical second sort counts as same");
        assert_eq!(mesh.order_changed.get(), 1, "the skipped sort must not reach the write check");
        assert_eq!(mesh.order_same.get(), 0, "the skipped sort must not reach the write check either");
        // A changed view re-sorts (through the sort path, not the early return).
        renderer.sort_mesh(&mesh, glam::Mat4::from_rotation_y(0.1), true);
        assert_eq!(sort_meter_counts(&mesh), (1, 2));
        assert_eq!(mesh.order_same.get() + mesh.order_changed.get(), 2, "a changed input goes through the sort");
        // The cull flag is part of the key too.
        renderer.sort_mesh(&mesh, view, false);
        assert_eq!(sort_meter_counts(&mesh), (1, 3));
        // A move bumps the generation, so the same view re-sorts again.
        renderer.move_mesh(&mut mesh, &quad);
        renderer.sort_mesh(&mesh, view, true);
        assert_eq!(sort_meter_counts(&mesh), (1, 4));
        let device = renderer.device();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let errors = log.take();
        assert!(errors.is_empty(), "validation errors on the headless device: {errors:?}");
        drop(renderer);
    }

    /// `build_strips` clears before it builds (round 26, DeepSeek reply #2): a stale list
    /// is replaced, and empty inputs give an empty list with a zero statics prefix.
    #[test]
    fn build_strips_clears_and_handles_empty() {
        let mut strips = vec![(0, false, 0), (3, true, 0)];
        assert_eq!(crate::build_strips(&[], &[], &mut strips), 0);
        assert!(strips.is_empty(), "build_strips must clear the old list");
    }

    /// An unbounded cell span is never culled (round 26, DeepSeek reply #2): the probe's
    /// predicate only drops a strip when the mesh has a finite span (a real floor cell) and
    /// the window is active; a mesh with no floor-cell window survives.
    #[test]
    fn unbounded_cell_span_is_never_culled() {
        use crate::cell_cull::{cell_mesh_off, CellSpan, CellWindow};
        let win = CellWindow { active: true, span: [10.0, 10.0], centre: [0.0, 0.0], reach: 0.0, grass_pad: 0.0 };
        assert!(!cell_mesh_off([glam::Vec3::ZERO, glam::Vec3::ONE], Some(CellSpan::UNBOUNDED), &win, glam::Mat4::IDENTITY, glam::Mat4::IDENTITY));
        assert!(!cell_mesh_off([glam::Vec3::ZERO, glam::Vec3::ONE], None, &win, glam::Mat4::IDENTITY, glam::Mat4::IDENTITY));
    }
}

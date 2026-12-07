//! State dedupe for the draw loops: skip a `set_*` call when the same state is already set.
//! (Round 12, from Claude's code reply #2. Generalises `SpinBinder`; used where consecutive
//! draws can repeat state, including the stage-strip texture group.)
//!
//! Identity is the address of the borrowed resource, so it is only valid while the resources
//! stay put for the pass (owned by long-lived meshes, never cloned between draws).

use std::ops::Range;

/// Remembers the last value set and says whether a new one differs.
#[derive(Clone, Copy, Debug)]
pub struct Latest<T: PartialEq + Copy>(Option<T>);

impl<T: PartialEq + Copy> Default for Latest<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: PartialEq + Copy> Latest<T> {
    pub fn changed(&mut self, v: T) -> bool {
        if self.0 == Some(v) {
            false
        } else {
            self.0 = Some(v);
            true
        }
    }
    pub fn forget(&mut self) {
        self.0 = None;
    }
}

/// Identity is the address of the borrowed resource, so it is only valid while the resources
/// stay put for the pass (owned by long-lived meshes, never cloned between draws).
#[derive(Default)]
pub struct DrawState {
    pipeline: Latest<usize>,
    groups: [Latest<usize>; 4],
    vertex0: Latest<(usize, u64, u64)>,
    index: Latest<(usize, u64, u64, bool)>,
}

impl DrawState {
    fn forget_groups(&mut self) {
        for g in &mut self.groups {
            g.forget();
        }
    }

    fn group_changed(&mut self, index: u32, key: usize) -> bool {
        self.groups.get_mut(index as usize).is_none_or(|latest| latest.changed(key))
    }

    fn pipeline_changed(&mut self, key: usize) -> bool {
        if self.pipeline.changed(key) {
            self.forget_groups();
            true
        } else {
            false
        }
    }

    /// Forget bindings changed by a draw helper with its own DrawState (round 54:
    /// BatchedStatics::draw). The pipeline remains the caller's current pipeline.
    pub fn forget_bindings(&mut self) {
        self.forget_groups();
        self.vertex0.forget();
        self.index.forget();
    }

    pub fn pipeline(&mut self, pass: &mut wgpu::RenderPass<'_>, p: &wgpu::RenderPipeline) {
        if self.pipeline_changed(std::ptr::from_ref(p) as usize) {
            pass.set_pipeline(p);
        }
    }

    fn pipeline_same_layout_changed(&mut self, key: usize) -> bool {
        self.pipeline.changed(key)
    }

    /// Set a pipeline whose layout is the exact same `PipelineLayout` object as the
    /// currently tracked pipeline (round 55, ChatGPT: the four shadow-picture mask
    /// pipelines share `skinned_layout`), preserving cached bind groups — wgpu
    /// guarantees resources need not be rebound across same-layout pipelines.
    /// Unlike `pipeline()`, this does not invalidate group state. Only use where
    /// the shared layout is proven at pipeline creation.
    pub fn pipeline_same_layout(&mut self, pass: &mut wgpu::RenderPass<'_>, p: &wgpu::RenderPipeline) {
        if self.pipeline_same_layout_changed(std::ptr::from_ref(p) as usize) {
            pass.set_pipeline(p);
        }
    }

    pub fn group(&mut self, pass: &mut wgpu::RenderPass<'_>, index: u32, g: &wgpu::BindGroup) {
        let addr = std::ptr::from_ref(g) as usize;
        if self.group_changed(index, addr) {
            pass.set_bind_group(index, g, &[]);
        }
    }

    pub fn vertex0(&mut self, pass: &mut wgpu::RenderPass<'_>, buffer: &wgpu::Buffer, range: Range<u64>) {
        if self.vertex0.changed((std::ptr::from_ref(buffer) as usize, range.start, range.end)) {
            pass.set_vertex_buffer(0, buffer.slice(range));
        }
    }

    pub fn index(&mut self, pass: &mut wgpu::RenderPass<'_>, buffer: &wgpu::Buffer, range: Range<u64>, format: wgpu::IndexFormat) {
        let is32 = matches!(format, wgpu::IndexFormat::Uint32);
        if self.index.changed((std::ptr::from_ref(buffer) as usize, range.start, range.end, is32)) {
            pass.set_index_buffer(buffer.slice(range), format);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_reports_only_changes_and_forget_resets() {
        let mut l = Latest::<u32>::default();
        assert!(l.changed(1));
        assert!(!l.changed(1));
        assert!(l.changed(2));
        l.forget();
        assert!(l.changed(2));
    }

    #[test]
    fn group_cache_skips_repeats_and_tracks_resource_changes() {
        let mut state = DrawState::default();
        assert!(state.group_changed(1, 10));
        assert!(!state.group_changed(1, 10));
        assert!(state.group_changed(1, 11));
        assert!(!state.group_changed(1, 11));
    }

    #[test]
    fn pipeline_change_invalidates_group_cache() {
        let mut state = DrawState::default();
        assert!(state.pipeline_changed(20));
        assert!(state.group_changed(1, 10));
        assert!(!state.group_changed(1, 10));

        // A repeated pipeline does not invalidate the cache, but switching pipelines does
        // because the new pipeline may have a different bind-group layout.
        assert!(!state.pipeline_changed(20));
        assert!(!state.group_changed(1, 10));
        assert!(state.pipeline_changed(21));
        assert!(state.group_changed(1, 10));
        assert!(!state.group_changed(1, 10));
    }

    #[test]
    fn group_two_skips_repeated_spin_group_and_rebinds_after_pipeline_change() {
        // (round 54: the strips pass now binds the sky spin group through this cache)
        let mut state = DrawState::default();
        assert!(state.pipeline_changed(10));
        assert!(state.group_changed(2, 100));
        assert!(!state.group_changed(2, 100));
        assert!(!state.group_changed(2, 100));
        assert!(state.pipeline_changed(11), "pipeline change invalidates group caches");
        assert!(state.group_changed(2, 100));
        assert!(state.group_changed(2, 200), "a different spin group must bind");
        assert!(!state.group_changed(2, 200));
    }

    #[test]
    fn forget_bindings_preserves_pipeline_and_forgets_resources() {
        let mut state = DrawState::default();
        assert!(state.pipeline_changed(10));
        assert!(state.group_changed(1, 20));
        assert!(state.group_changed(2, 30));
        assert!(state.vertex0.changed((40, 0, 64)));
        assert!(state.index.changed((50, 0, 128, true)));
        state.forget_bindings();
        assert!(!state.pipeline_changed(10));
        assert!(state.group_changed(1, 20));
        assert!(state.group_changed(2, 30));
        assert!(state.vertex0.changed((40, 0, 64)));
        assert!(state.index.changed((50, 0, 128, true)));
    }

    #[test]
    fn repeated_buffer_bindings_are_deduplicated() {
        let mut state = DrawState::default();
        assert!(state.vertex0.changed((10, 0, 64)));
        assert!(!state.vertex0.changed((10, 0, 64)));
        assert!(state.index.changed((20, 0, 128, true)));
        assert!(!state.index.changed((20, 0, 128, true)));
        assert!(state.vertex0.changed((10, 0, 32)));
        assert!(state.index.changed((20, 0, 64, true)));
    }

    #[test]
    fn each_render_pass_starts_with_empty_group_cache() {
        let mut first_pass = DrawState::default();
        assert!(first_pass.group_changed(1, 10));
        assert!(!first_pass.group_changed(1, 10));

        let mut next_pass = DrawState::default();
        assert!(next_pass.group_changed(1, 10));
    }

    #[test]
    fn same_layout_pipeline_switch_preserves_group_cache() {
        let mut state = DrawState::default();
        assert!(state.pipeline_same_layout_changed(10));
        assert!(state.group_changed(1, 20));
        assert!(state.group_changed(2, 30));
        assert!(state.pipeline_same_layout_changed(11));
        assert!(!state.group_changed(1, 20));
        assert!(!state.group_changed(2, 30));
        assert!(!state.pipeline_same_layout_changed(11));
        assert!(state.group_changed(1, 21));
        assert!(!state.group_changed(2, 30));
    }

    #[test]
    fn particle_family_sequence_dedupes_adjacent_only() {
        // (round 56: flat alpha/add on white, textured soft on a sheet, negative on
        // white again — same-layout switches keep the group cache, nonadjacent
        // repeats rebind)
        let mut state = DrawState::default();
        assert!(state.group_changed(1, 20)); // white
        assert!(state.pipeline_same_layout_changed(10)); // particle alpha
        assert!(state.pipeline_same_layout_changed(11)); // particle add
        assert!(!state.group_changed(1, 20));
        assert!(state.group_changed(1, 21)); // sheet texture
        assert!(state.pipeline_same_layout_changed(12)); // soft alpha
        assert!(!state.pipeline_same_layout_changed(12));
        assert!(state.pipeline_same_layout_changed(13)); // negative
        assert!(state.group_changed(1, 20)); // white again: nonadjacent, rebinds
    }

    #[test]
    fn ordinary_pipeline_switch_still_invalidates_groups_after_compatible_switch() {
        let mut state = DrawState::default();
        assert!(state.pipeline_same_layout_changed(10));
        assert!(state.group_changed(1, 20));
        assert!(state.group_changed(2, 30));
        assert!(state.pipeline_changed(99));
        assert!(state.group_changed(1, 20));
        assert!(state.group_changed(2, 30));
    }
}

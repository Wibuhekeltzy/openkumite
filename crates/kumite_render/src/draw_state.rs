//! State dedupe for the draw loops: skip a `set_*` call when the same state is already set.
//! (Round 12, from Claude's code reply #2. Generalises `SpinBinder`. Not wired into any draw
//! loop yet: no current loop provably re-sets identical state consecutively — the batched pass
//! will be sorted by key, so consecutive draws share pipeline and texture group by
//! construction, and that is where this belongs.)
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
    pub fn pipeline(&mut self, pass: &mut wgpu::RenderPass<'_>, p: &wgpu::RenderPipeline) {
        if self.pipeline.changed(std::ptr::from_ref(p) as usize) {
            pass.set_pipeline(p);
            // a new pipeline may have a different layout: rebind groups after it
            for g in &mut self.groups {
                g.forget();
            }
        }
    }

    pub fn group(&mut self, pass: &mut wgpu::RenderPass<'_>, index: u32, g: &wgpu::BindGroup) {
        let addr = std::ptr::from_ref(g) as usize;
        if self.groups.get_mut(index as usize).is_none_or(|l| l.changed(addr)) {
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
}

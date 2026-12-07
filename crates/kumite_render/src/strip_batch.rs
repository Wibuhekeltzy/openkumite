//! Stable, compatibility-checked batching for adjacent static stage strips.
//!
//! Sky strips deliberately remain individual: their sorted index order and per-mesh spin
//! binding are meaningful. Static runs merge only adjacent strips with identical blend
//! pipeline and texture, preserving triangle/index order. A run is used at draw time only
//! when every member passes the original per-mesh culls.

use crate::{MeshList, StaticMesh, StaticVertex, Texture};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt as _;

const MAX_VERTICES: usize = 65_536;
const MAX_INDICES: usize = 196_608;

pub struct StripBatch {
    pub start: usize,
    pub len: usize,
    pub members: Vec<usize>,
    pub blend: u8,
    pub texture_key: usize,
    pub mesh_keys: Vec<usize>,
    pub vbuf: wgpu::Buffer,
    pub ibuf: wgpu::Buffer,
    pub index_count: u32,
}

impl StripBatch {
    /// The descriptors still identify this exact consecutive list after the sky prefix grows
    /// (e.g. an ending adds late props). Refuse stale runs rather than risk drawing wrong data.
    pub fn matches(&self, strips: &[(usize, bool, usize)], statics: &[&StaticMesh]) -> bool {
        self.matches_view(strips, MeshList::refs(statics))
    }

    /// Same matching predicate as `matches`, without requiring a temporary reference slice.
    pub(crate) fn matches_view(&self, strips: &[(usize, bool, usize)], statics: MeshList<'_, StaticMesh>) -> bool {
        let Some(entries) = strips.get(self.start..self.start.saturating_add(self.len)) else { return false };
        if entries.len() != self.len || self.members.len() != self.len || self.mesh_keys.len() != self.len {
            return false;
        }
        entries.iter().zip(&self.members).zip(&self.mesh_keys).all(|((&(base, is_sky, index), &member), &mesh_key)| {
            let Some(mesh) = statics.get(member) else { return false };
            base == 0
                && !is_sky
                && index == member
                && mesh.blend == self.blend
                && Arc::as_ptr(&mesh.texture) as usize == self.texture_key
                && std::ptr::from_ref(&mesh.vbuf) as usize == mesh_key
                && mesh.sorted.is_none()
                && mesh.spin.is_none()
                && !mesh.late
                && !mesh.first
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StripBatchStats {
    pub source_draws: usize,
    pub merged_runs: usize,
    /// Maximum draw calls removed when every source strip in a run survives culling.
    pub max_saved_draws: usize,
}

struct CompactMesh {
    vertices: Vec<StaticVertex>,
    indices: Vec<u32>,
}

struct PendingRun {
    start: usize,
    blend: u8,
    texture: Arc<Texture>,
    members: Vec<usize>,
    mesh_keys: Vec<usize>,
    vertices: Vec<StaticVertex>,
    indices: Vec<u32>,
}

fn compact_mesh(vertices: &[StaticVertex], indices: &[u32]) -> Option<CompactMesh> {
    // Combining index streams is equivalent only when each source finishes a whole triangle.
    if indices.is_empty() || !indices.len().is_multiple_of(3) || indices.len() > MAX_INDICES {
        return None;
    }
    let mut remap = HashMap::<u32, u32>::new();
    let mut compact_vertices = Vec::new();
    let mut compact_indices = Vec::with_capacity(indices.len());
    for &old in indices {
        let source = vertices.get(old as usize)?;
        let new = if let Some(&new) = remap.get(&old) {
            new
        } else {
            if compact_vertices.len() >= MAX_VERTICES {
                return None;
            }
            let new = u32::try_from(compact_vertices.len()).ok()?;
            compact_vertices.push(*source);
            remap.insert(old, new);
            new
        };
        compact_indices.push(new);
    }
    Some(CompactMesh { vertices: compact_vertices, indices: compact_indices })
}

fn flush(device: &wgpu::Device, pending: &mut Option<PendingRun>, batches: &mut Vec<StripBatch>, stats: &mut StripBatchStats) {
    let Some(run) = pending.take() else { return };
    if run.members.len() < 2 || run.indices.is_empty() {
        return;
    }
    let Ok(index_count) = u32::try_from(run.indices.len()) else { return };
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ordered stage-strip run vertices"),
        contents: bytemuck::cast_slice(&run.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf =
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("ordered stage-strip run indices"), contents: bytemuck::cast_slice(&run.indices), usage: wgpu::BufferUsages::INDEX });
    stats.source_draws += run.members.len();
    stats.merged_runs += 1;
    stats.max_saved_draws += run.members.len() - 1;
    batches.push(StripBatch {
        start: run.start,
        len: run.members.len(),
        members: run.members,
        blend: run.blend,
        texture_key: Arc::as_ptr(&run.texture) as usize,
        mesh_keys: run.mesh_keys,
        vbuf,
        ibuf,
        index_count,
    });
}

/// Build GPU runs from the same canonical stage strip list used by `render_with`. Source
/// arrays line up with `statics`; failures are conservative (the legacy per-mesh draws win).
pub fn build(device: &wgpu::Device, statics: &[StaticMesh], sky: &[StaticMesh], source_vertices: &[Vec<StaticVertex>], source_indices: &[&[u32]]) -> (Vec<StripBatch>, StripBatchStats) {
    let mut strips = Vec::new();
    crate::build_strips(statics, sky, &mut strips);
    let mut batches = Vec::new();
    let mut stats = StripBatchStats::default();
    let mut pending: Option<PendingRun> = None;

    for (strip_index, &(base, is_sky, mesh_index)) in strips.iter().enumerate() {
        let candidate =
            if base == 0 && !is_sky { statics.get(mesh_index).filter(|mesh| (1..=4).contains(&mesh.blend) && mesh.sorted.is_none() && mesh.spin.is_none() && !mesh.late && !mesh.first) } else { None };
        let Some(mesh) = candidate else {
            flush(device, &mut pending, &mut batches, &mut stats);
            continue;
        };
        let Some((vertices, indices)) = source_vertices.get(mesh_index).zip(source_indices.get(mesh_index)) else {
            flush(device, &mut pending, &mut batches, &mut stats);
            continue;
        };
        if indices.len() != mesh.count as usize {
            flush(device, &mut pending, &mut batches, &mut stats);
            continue;
        }
        let Some(compact) = compact_mesh(vertices, indices) else {
            flush(device, &mut pending, &mut batches, &mut stats);
            continue;
        };

        let same_key = pending.as_ref().is_some_and(|run| run.blend == mesh.blend && Arc::ptr_eq(&run.texture, &mesh.texture));
        if pending.is_some() && !same_key {
            flush(device, &mut pending, &mut batches, &mut stats);
        }
        let would_exceed = pending.as_ref().is_some_and(|run| run.vertices.len() + compact.vertices.len() > MAX_VERTICES || run.indices.len() + compact.indices.len() > MAX_INDICES);
        if would_exceed {
            flush(device, &mut pending, &mut batches, &mut stats);
        }
        let run = pending.get_or_insert_with(|| PendingRun {
            start: strip_index,
            blend: mesh.blend,
            texture: Arc::clone(&mesh.texture),
            members: Vec::new(),
            mesh_keys: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
        });
        let base_vertex = match u32::try_from(run.vertices.len()) {
            Ok(base) => base,
            Err(_) => {
                flush(device, &mut pending, &mut batches, &mut stats);
                continue;
            }
        };
        let Some(remapped) = compact.indices.iter().map(|&index| base_vertex.checked_add(index)).collect::<Option<Vec<_>>>() else {
            flush(device, &mut pending, &mut batches, &mut stats);
            continue;
        };
        run.vertices.extend(compact.vertices);
        run.indices.extend(remapped);
        run.members.push(mesh_index);
        run.mesh_keys.push(std::ptr::from_ref(&mesh.vbuf) as usize);
    }
    flush(device, &mut pending, &mut batches, &mut stats);
    (batches, stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32) -> StaticVertex {
        StaticVertex { pos: [x, 0.0, 0.0], uv: [x, 0.0], color: [1.0; 4], cell: [0.0; 4], normal: [0.0; 4] }
    }

    #[test]
    fn compaction_keeps_indexed_triangle_sequence_and_vertex_values() {
        let vertices = [vertex(0.0), vertex(1.0), vertex(2.0), vertex(3.0)];
        let compact = compact_mesh(&vertices, &[2, 1, 0, 2, 0, 3]).expect("valid triangle indices compact");
        assert_eq!(compact.indices, [0, 1, 2, 0, 2, 3]);
        assert_eq!(compact.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(), [vertices[2].pos, vertices[1].pos, vertices[0].pos, vertices[3].pos]);
    }

    #[test]
    fn compaction_rejects_partial_triangles_and_invalid_indices() {
        let vertices = [vertex(0.0), vertex(1.0), vertex(2.0)];
        assert!(compact_mesh(&vertices, &[0, 1, 2, 0]).is_none());
        assert!(compact_mesh(&vertices, &[0, 1, 3]).is_none());
    }
}

//! Merge static meshes that share a material into per-grid-cell batches, so a stage of
//! thousands of one-draw meshes becomes tens of draws that can be culled as a group.
//! (Round 12, from Claude's code reply #2. Round 13 wired it behind a runtime flag — see
//! `batched_statics` — so the plan runs on a device build when KUMITE_BATCH (or
//! kumite_batch.txt) asks for it; the key histogram for stage 0 still has to come from a
//! device log run first — see `key_histogram`.)
//!
//! ASSUMPTIONS (check against the repo): every mesh uses one vertex layout of `stride` bytes,
//! vertices are already in world space, draws are opaque, depth-tested triangle lists, and
//! draw order between meshes does not matter. Equal `key` must imply the same pipeline, the
//! same bind groups and the same per-mesh uniform values.

use crate::cell_cull::CellSpan;
use glam::{IVec3, Mat4, Vec3};
use std::collections::BTreeMap;

pub struct MeshSrc<'a> {
    pub key: u64,
    pub bounds: [Vec3; 2],
    pub vertices: &'a [u8],
    /// `None` = unindexed triangle list.
    pub indices: Option<&'a [u32]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub key: u64,
    pub cell: IVec3,
    /// Union of the members' bounds (may exceed the cell).
    pub bounds: [Vec3; 2],
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    /// Indices into the input slice, ascending.
    pub members: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchLimits {
    pub cell_size: f32,
    pub max_vertices: u32,
    pub max_indices: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BatchError {
    ZeroStride,
    BadLimits,
    Misaligned { mesh: usize },
    IndexOutOfRange { mesh: usize },
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub batches: Vec<Batch>,
    /// Meshes to draw on their own: non-finite bounds, or larger than a batch may be.
    pub loose: Vec<usize>,
}

pub fn plan(meshes: &[MeshSrc<'_>], stride: usize, limits: BatchLimits) -> Result<Plan, BatchError> {
    if stride == 0 {
        return Err(BatchError::ZeroStride);
    }
    if !(limits.cell_size.is_finite() && limits.cell_size > 0.0) {
        return Err(BatchError::BadLimits);
    }
    let mut loose = Vec::new();
    let mut order: Vec<(u64, [i32; 3], usize)> = Vec::with_capacity(meshes.len());
    for (i, m) in meshes.iter().enumerate() {
        if m.vertices.len() % stride != 0 {
            return Err(BatchError::Misaligned { mesh: i });
        }
        let n = m.vertices.len() / stride;
        if let Some(idx) = m.indices {
            if idx.iter().any(|&v| v as usize >= n) {
                return Err(BatchError::IndexOutOfRange { mesh: i });
            }
        }
        let count = m.indices.map_or(n, <[u32]>::len);
        if n == 0 || count == 0 {
            continue; // draws nothing
        }
        let [lo, hi] = m.bounds;
        let too_big = n > limits.max_vertices as usize || count > limits.max_indices as usize;
        if !(lo.is_finite() && hi.is_finite()) || too_big {
            loose.push(i);
            continue;
        }
        let c = ((lo + hi) * 0.5 / limits.cell_size).floor().as_ivec3();
        order.push((m.key, [c.x, c.y, c.z], i));
    }
    order.sort_unstable();

    let mut batches: Vec<Batch> = Vec::new();
    let mut current: Option<Batch> = None;
    for (key, cell, i) in order {
        let m = &meshes[i];
        let n = m.vertices.len() / stride;
        let count = m.indices.map_or(n, <[u32]>::len);
        let cell = IVec3::from_array(cell);
        let fits =
            current.as_ref().is_some_and(|b| b.key == key && b.cell == cell && b.vertices.len() / stride + n <= limits.max_vertices as usize && b.indices.len() + count <= limits.max_indices as usize);
        if !fits {
            if let Some(b) = current.take() {
                batches.push(b);
            }
            current = Some(Batch { key, cell, bounds: m.bounds, vertices: Vec::new(), indices: Vec::new(), members: Vec::new() });
        }
        let Some(b) = current.as_mut() else { continue };
        let base = u32::try_from(b.vertices.len() / stride).unwrap_or(u32::MAX);
        b.vertices.extend_from_slice(m.vertices);
        match m.indices {
            Some(idx) => b.indices.extend(idx.iter().map(|&v| base + v)),
            None => b.indices.extend(base..base + u32::try_from(n).unwrap_or(u32::MAX)),
        }
        b.bounds = [b.bounds[0].min(m.bounds[0]), b.bounds[1].max(m.bounds[1])];
        b.members.push(i);
    }
    if let Some(b) = current {
        batches.push(b);
    }
    Ok(Plan { batches, loose })
}

/// What a draw list holds after `plan_runs`, in draw order.
/// (Round 21, from Claude's code reply #6. HELD: not wired into the live path — Claude said
/// hold it until the CallBreakdown says blended meshes matter. Functions + tests only.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawItem {
    Batch(usize),
    Loose(usize),
}

/// Draw order of a plan: batches (by their first member) and loose meshes, sorted by original index.
pub fn draw_order(plan: &Plan) -> Vec<DrawItem> {
    let mut items: Vec<(usize, DrawItem)> =
        plan.batches.iter().enumerate().filter_map(|(b, batch)| batch.members.first().map(|&m| (m, DrawItem::Batch(b)))).chain(plan.loose.iter().map(|&l| (l, DrawItem::Loose(l)))).collect();
    items.sort_by_key(|(m, _)| *m);
    items.into_iter().map(|(_, d)| d).collect()
}

/// Order-preserving batching: merges only meshes that are neighbours in draw order and share
/// `key`, so drawing `draw_order(&plan)` equals drawing the input in order. A run ends at a limit,
/// at a loose mesh, or when its bounds would grow past `max_extent` on any axis (keeps culling useful).
pub fn plan_runs(meshes: &[MeshSrc<'_>], stride: usize, limits: BatchLimits, max_extent: f32) -> Result<Plan, BatchError> {
    if stride == 0 {
        return Err(BatchError::ZeroStride);
    }
    let mut plan = Plan::default();
    let mut current: Option<Batch> = None;
    for (i, m) in meshes.iter().enumerate() {
        if m.vertices.len() % stride != 0 {
            return Err(BatchError::Misaligned { mesh: i });
        }
        let n = m.vertices.len() / stride;
        if let Some(idx) = m.indices {
            if idx.iter().any(|&v| v as usize >= n) {
                return Err(BatchError::IndexOutOfRange { mesh: i });
            }
        }
        let count = m.indices.map_or(n, <[u32]>::len);
        if n == 0 || count == 0 {
            continue; // draws nothing, so it does not break a run
        }
        let [lo, hi] = m.bounds;
        let too_big = n > limits.max_vertices as usize || count > limits.max_indices as usize;
        if !(lo.is_finite() && hi.is_finite()) || too_big {
            if let Some(b) = current.take() {
                plan.batches.push(b);
            }
            plan.loose.push(i);
            continue;
        }
        let fits = current.as_ref().is_some_and(|b| {
            let extent = b.bounds[1].max(hi) - b.bounds[0].min(lo);
            b.key == m.key && b.vertices.len() / stride + n <= limits.max_vertices as usize && b.indices.len() + count <= limits.max_indices as usize && extent.max_element() <= max_extent
            // false for NaN: such a mesh starts its own run
        });
        if !fits {
            if let Some(b) = current.take() {
                plan.batches.push(b);
            }
            current = Some(Batch { key: m.key, cell: glam::IVec3::ZERO, bounds: m.bounds, vertices: Vec::new(), indices: Vec::new(), members: Vec::new() });
        }
        let Some(b) = current.as_mut() else { continue };
        let base = u32::try_from(b.vertices.len() / stride).unwrap_or(u32::MAX);
        b.vertices.extend_from_slice(m.vertices);
        match m.indices {
            Some(idx) => b.indices.extend(idx.iter().map(|&v| base + v)),
            None => b.indices.extend(base..base + u32::try_from(n).unwrap_or(u32::MAX)),
        }
        b.bounds = [b.bounds[0].min(lo), b.bounds[1].max(hi)];
        b.members.push(i);
    }
    if let Some(b) = current {
        plan.batches.push(b);
    }
    Ok(plan)
}

/// Indices of the batches that are on screen, in batch order (key, then cell, so batches that
/// share state stay adjacent). Reuses `out`'s allocation.
pub fn visible(batches: &[Batch], view_proj: Mat4, out: &mut Vec<usize>) {
    out.clear();
    for (i, b) in batches.iter().enumerate() {
        if !crate::off_screen(b.bounds, Mat4::IDENTITY, view_proj) {
            out.push(i);
        }
    }
}

/// How many meshes share each material key, biggest first. Log this at stage load: if it shows
/// thousands of distinct keys, batching will not help until textures are atlased.
pub fn key_histogram(keys: impl IntoIterator<Item = u64>) -> Vec<(u64, usize)> {
    let mut map: BTreeMap<u64, usize> = BTreeMap::new();
    for k in keys {
        *map.entry(k).or_insert(0) += 1;
    }
    let mut v: Vec<(u64, usize)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Key layout: texture id in bits 16.., flags in bits 8..16, blend in bits 0..8.
pub fn pack_key(texture_id: u32, flags: u8, blend: u8) -> u64 {
    (u64::from(texture_id) << 16) | (u64::from(flags) << 8) | u64::from(blend)
}
pub fn blend_of(key: u64) -> u8 {
    key.to_le_bytes()[0]
}
pub fn flags_of(key: u64) -> u8 {
    key.to_le_bytes()[1]
}
pub fn texture_of(key: u64) -> u64 {
    key >> 16
}

/// Opaque (0) and cut-out (4) meshes draw in any order under the depth test, barring coplanar
/// surfaces (see `reorder_hazards`). Everything else keeps its own draw.
pub fn batchable(blend: u8, sorted: bool, moves: bool, spins: bool) -> bool {
    matches!(blend, 0 | 4) && !sorted && !moves && !spins
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Indices {
    U16(Vec<u16>),
    U32(Vec<u32>),
}

impl Indices {
    pub fn len(&self) -> usize {
        match self {
            Self::U16(v) => v.len(),
            Self::U32(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::U16(v) => bytemuck::cast_slice(v),
            Self::U32(v) => bytemuck::cast_slice(v),
        }
    }
}

/// 16-bit indices when every index fits, which halves index traffic on the phone.
/// (The caller is `plan()`'s output: its indices are all below the batch's vertex count, so
/// when the count fits in u16 so does every index — a value that does not fit can only come
/// from a caller who bypassed `plan()`, and is clamped, never invented.)
pub fn pack_indices(idx: &[u32], vertex_count: usize) -> Indices {
    if vertex_count <= 1 << 16 {
        Indices::U16(idx.iter().map(|&i| u16::try_from(i).unwrap_or(u16::MAX)).collect())
    } else {
        Indices::U32(idx.to_vec())
    }
}

/// A grid cell size giving roughly `target_tiles` tiles over the stage's horizontal extent.
/// World units: the clamp assumes metres. Fewer, larger tiles mean fewer draws but coarser
/// culling; Mali shades every vertex of a drawn batch, so do not go huge.
pub fn auto_cell_size(bounds: &[[Vec3; 2]], target_tiles: f32) -> f32 {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for [a, b] in bounds {
        let c = (*a + *b) * 0.5;
        if c.is_finite() {
            lo = lo.min(c);
            hi = hi.max(c);
        }
    }
    if lo.x > hi.x {
        return 16.0;
    }
    let span = hi - lo;
    let area = span.x.max(1.0) * span.z.max(1.0);
    (area / target_tiles.max(1.0)).sqrt().clamp(2.0, 512.0)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanStats {
    pub meshes: usize,
    pub empty: usize,
    pub loose: usize,
    pub batches: usize,
    pub batched_meshes: usize,
    pub vertices: usize,
    pub largest_batch_vertices: usize,
}

pub fn stats(plan: &Plan, meshes: usize, stride: usize) -> PlanStats {
    let per = |b: &Batch| b.vertices.len().checked_div(stride).unwrap_or(0);
    let batched_meshes: usize = plan.batches.iter().map(|b| b.members.len()).sum();
    PlanStats {
        meshes,
        empty: meshes.saturating_sub(batched_meshes + plan.loose.len()),
        loose: plan.loose.len(),
        batches: plan.batches.len(),
        batched_meshes,
        vertices: plan.batches.iter().map(per).sum(),
        largest_batch_vertices: plan.batches.iter().map(per).max().unwrap_or(0),
    }
}

impl PlanStats {
    pub fn summary(&self, stride: usize) -> String {
        format!(
            "static batching: {} meshes -> {} batches ({} meshes) + {} loose, {} empty; {:.1} MB of batch vertices, largest batch {} vertices",
            self.meshes,
            self.batches,
            self.batched_meshes,
            self.loose,
            self.empty,
            (self.vertices * stride) as f64 / 1e6,
            self.largest_batch_vertices
        )
    }
}

fn overlap(a: &[Vec3; 2], b: &[Vec3; 2], pad: f32) -> bool {
    a[0].x <= b[1].x + pad && b[0].x <= a[1].x + pad && a[0].y <= b[1].y + pad && b[0].y <= a[1].y + pad && a[0].z <= b[1].z + pad && b[0].z <= a[1].z + pad
}

/// Pairs of meshes (original order i < j, same blend bucket, bounds within `pad` of each other)
/// that the plan would draw in the opposite order. Batch members draw in plan order; loose
/// meshes draw after every batch, in their original order. Returns the total and a sample.
pub fn reorder_hazards(bounds: &[[Vec3; 2]], blends: &[u8], plan: &Plan, pad: f32, max_sample: usize) -> (usize, Vec<(usize, usize)>) {
    let mut rank: Vec<Option<usize>> = vec![None; bounds.len()];
    let mut next = 0usize;
    for b in &plan.batches {
        for &m in &b.members {
            if let Some(r) = rank.get_mut(m) {
                *r = Some(next);
            }
            next += 1;
        }
    }
    let mut loose = plan.loose.clone();
    loose.sort_unstable();
    for m in loose {
        if let Some(r) = rank.get_mut(m) {
            *r = Some(next);
        }
        next += 1;
    }
    let mut order: Vec<usize> = (0..bounds.len()).filter(|&i| rank.get(i).copied().flatten().is_some()).collect();
    order.sort_by(|&a, &b| bounds[a][0].x.total_cmp(&bounds[b][0].x));
    let (mut total, mut sample) = (0usize, Vec::new());
    for (k, &a) in order.iter().enumerate() {
        for &b in &order[k + 1..] {
            if bounds[b][0].x > bounds[a][1].x + pad {
                break; // sorted by lo.x: nothing further can overlap on x
            }
            let (i, j) = if a < b { (a, b) } else { (b, a) };
            if blends.get(i) != blends.get(j) || !overlap(&bounds[i], &bounds[j], pad) {
                continue;
            }
            if rank[i] > rank[j] {
                total += 1;
                if sample.len() < max_sample {
                    sample.push((i, j));
                }
            }
        }
    }
    (total, sample)
}

/// FNV-1a over identity words (pipeline address, bind group addresses, ...).
pub fn material_key(parts: &[usize]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in parts {
        for byte in p.to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// Runtime tuning for the batching experiment, read from KUMITE_BATCH or kumite_batch.txt:
/// words such as `tiles=256 maxverts=30000 nohazards`. Empty text means every default.
/// (Round 14, from Claude's code reply #4: one device build becomes a tile sweep —
/// `tiles=64/128/256/512` in four runs. Round 18: batching is ON by default — the device
/// verdict (beach 7320 calls, harbor 3883) is call-bound and the user cannot set the flag
/// on Android — so `enabled` defaults to true and `off` is the escape hatch.)
/// (Round 27: `reachtile=` is the tile width as a fraction of the stage's floor reach —
/// 0.5 by default, so a tile is the unit the shader's reach test drops — and `noreach`
/// turns that path off, falling back to the `tiles=` count.)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchConfig {
    pub enabled: bool,
    pub tiles: f32,
    pub max_vertices: u32,
    pub hazards: bool,
    /// Tile width as a fraction of the floor reach (0: the reach path is off).
    pub reach_tile: f32,
}
impl Default for BatchConfig {
    fn default() -> Self {
        Self { enabled: true, tiles: 128.0, max_vertices: 65_535, hazards: true, reach_tile: 0.5 }
    }
}
impl BatchConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut c = Self::default();
        for word in text.split(|ch: char| ch == ',' || ch.is_whitespace()).filter(|w| !w.is_empty()) {
            if let Some(v) = word.strip_prefix("tiles=") {
                let t: f32 = v.parse().map_err(|_| format!("bad tiles value {v:?}"))?;
                if !t.is_finite() {
                    return Err(format!("bad tiles value {v:?}"));
                }
                c.tiles = t.clamp(4.0, 4096.0);
            } else if let Some(v) = word.strip_prefix("maxverts=") {
                let n: u32 = v.parse().map_err(|_| format!("bad maxverts value {v:?}"))?;
                c.max_vertices = n.clamp(3, 65_535);
            } else if let Some(v) = word.strip_prefix("reachtile=") {
                let f: f32 = v.parse().map_err(|_| format!("bad reachtile value {v:?}"))?;
                if !f.is_finite() {
                    return Err(format!("bad reachtile value {v:?}"));
                }
                c.reach_tile = f.clamp(0.05, 4.0);
            } else {
                match word.to_ascii_lowercase().as_str() {
                    "on" => c.enabled = true,
                    "off" => c.enabled = false,
                    "hazards" => c.hazards = true,
                    "nohazards" => c.hazards = false,
                    "noreach" => c.reach_tile = 0.0,
                    _ => return Err(format!("unknown batching option {word:?}")),
                }
            }
        }
        Ok(c)
    }
    pub fn limits(&self, cell_size: f32) -> BatchLimits {
        BatchLimits { cell_size, max_vertices: self.max_vertices, max_indices: self.max_vertices.saturating_mul(10) }
    }
}

/// How fine reach-sized tiles may get: at most about this many tiles over the stage's extent.
pub const MAX_REACH_TILES: f32 = 1024.0;

/// What `plan` tiles a mesh by: the centre of its floor-cell anchors (what the shader's wrap and
/// reach test use), else the centre of its bounds, as a degenerate box at y = 0 so tiles are a flat
/// x/z grid. Non-finite bounds are returned unchanged, so `plan` sets the mesh aside as loose.
pub fn tile_anchor(bounds: [Vec3; 2], span: Option<CellSpan>) -> [Vec3; 2] {
    if !(bounds[0].is_finite() && bounds[1].is_finite()) {
        return bounds;
    }
    let centre = match span {
        Some(s) if s.lo.iter().chain(&s.hi).all(|v| v.is_finite()) => [(s.lo[0] + s.hi[0]) * 0.5, (s.lo[1] + s.hi[1]) * 0.5],
        _ => [(bounds[0].x + bounds[1].x) * 0.5, (bounds[0].z + bounds[1].z) * 0.5],
    };
    let p = Vec3::new(centre[0], 0.0, centre[1]);
    [p, p]
}

/// Tile width for a stage with floor levels: `fraction` of the reach (a tile is the unit the reach cull
/// drops), never finer than `finest`, clamped to 2..512. None when the reach path does not apply
/// (no floor levels, a bad reach, or `fraction` of 0 or less), so the caller uses the `tiles` path.
pub fn reach_tile_size(reach: Option<f32>, fraction: f32, finest: f32) -> Option<f32> {
    let reach = reach.filter(|r| r.is_finite() && *r > 0.0)?;
    (fraction.is_finite() && fraction > 0.0).then(|| (reach * fraction).max(finest).clamp(2.0, 512.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIM: BatchLimits = BatchLimits { cell_size: 10.0, max_vertices: 1000, max_indices: 3000 };

    fn mesh<'a>(key: u64, at: f32, verts: &'a [u8], idx: Option<&'a [u32]>) -> MeshSrc<'a> {
        MeshSrc { key, bounds: [Vec3::new(at, 0.0, 0.0), Vec3::new(at + 1.0, 1.0, 1.0)], vertices: verts, indices: idx }
    }

    #[test]
    fn same_key_same_cell_merge_and_rebase_indices() {
        let (va, vb) = ([1u8; 12], [2u8; 12]); // stride 4, 3 vertices each
        let (ia, ib) = ([0u32, 1, 2], [0u32, 2, 1]);
        let meshes = [mesh(7, 0.0, &va, Some(&ia)), mesh(7, 2.0, &vb, Some(&ib))];
        let p = plan(&meshes, 4, LIM).unwrap_or_default();
        assert_eq!(p.batches.len(), 1);
        let b = &p.batches[0];
        assert_eq!(b.indices, vec![0, 1, 2, 3, 5, 4]);
        assert_eq!(b.vertices.len(), 24);
        assert_eq!(&b.vertices[..12], &[1u8; 12]);
        assert_eq!(&b.vertices[12..], &[2u8; 12]);
        assert_eq!(b.members, vec![0, 1]);
        assert_eq!(b.bounds, [Vec3::new(0.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0)]);
    }

    #[test]
    fn different_key_or_cell_never_merge() {
        let v = [0u8; 12];
        let by_key = [mesh(1, 0.0, &v, None), mesh(2, 0.0, &v, None)];
        assert_eq!(plan(&by_key, 4, LIM).unwrap_or_default().batches.len(), 2);
        let by_cell = [mesh(1, 0.0, &v, None), mesh(1, 100.0, &v, None)];
        assert_eq!(plan(&by_cell, 4, LIM).unwrap_or_default().batches.len(), 2);
    }

    /// Round 24, from Claude's reply #7: a huge cell size is one tile — same-key meshes
    /// across the whole stage merge into one batch (split only by the vertex cap), where
    /// the tiled grid keeps them apart. (A key whose meshes straddle 0 still splits in
    /// two — floor(-ε) is -1 — so "one tile" is at most two cells per key.)
    #[test]
    fn a_huge_cell_size_is_one_tile() {
        let one_tile = BatchLimits { cell_size: 1.0e9, ..LIM };
        let v = [0u8; 12];
        let far = [mesh(7, 5.0, &v, None), mesh(7, 17.0, &v, None)];
        assert_eq!(plan(&far, 4, LIM).unwrap_or_default().batches.len(), 2, "the tiled grid keeps distant same-key meshes apart");
        assert_eq!(plan(&far, 4, one_tile).unwrap_or_default().batches.len(), 1, "one tile merges them");
        let neg = [mesh(7, -17.0, &v, None), mesh(7, -5.0, &v, None)];
        assert_eq!(plan(&neg, 4, one_tile).unwrap_or_default().batches.len(), 1, "one tile merges the negative side too");
        let straddle = [mesh(7, -17.0, &v, None), mesh(7, 17.0, &v, None)];
        assert_eq!(plan(&straddle, 4, one_tile).unwrap_or_default().batches.len(), 2, "straddling 0 is the one split a huge cell cannot remove");
    }

    #[test]
    fn unindexed_meshes_get_a_sequential_index() {
        let v = [0u8; 24]; // 6 vertices
        let p = plan(&[mesh(1, 0.0, &v, None)], 4, LIM).unwrap_or_default();
        assert_eq!(p.batches[0].indices, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_batch_never_exceeds_the_limits() {
        let v = [0u8; 12];
        let lim = BatchLimits { max_vertices: 4, ..LIM };
        let p = plan(&[mesh(1, 0.0, &v, None), mesh(1, 1.0, &v, None)], 4, lim).unwrap_or_default();
        assert_eq!(p.batches.len(), 2);
        assert!(p.batches.iter().all(|b| b.vertices.len() / 4 <= 4));
    }

    #[test]
    fn oversized_and_non_finite_meshes_are_loose() {
        let big = [0u8; 20]; // 5 vertices
        let small = [0u8; 12];
        let lim = BatchLimits { max_vertices: 4, ..LIM };
        let mut nan = mesh(1, 0.0, &small, None);
        nan.bounds = [Vec3::NAN, Vec3::NAN];
        let p = plan(&[mesh(1, 0.0, &big, None), nan, mesh(1, 0.0, &small, None)], 4, lim).unwrap_or_default();
        assert_eq!(p.loose, vec![0, 1]);
        assert_eq!(p.batches.len(), 1);
    }

    #[test]
    fn bad_input_is_an_error() {
        let ok = [0u8; 12];
        assert_eq!(plan(&[mesh(1, 0.0, &ok, None)], 0, LIM), Err(BatchError::ZeroStride));
        assert_eq!(plan(&[mesh(1, 0.0, &[0u8; 5], None)], 4, LIM), Err(BatchError::Misaligned { mesh: 0 }));
        assert_eq!(plan(&[mesh(1, 0.0, &ok, Some(&[0, 1, 3]))], 4, LIM), Err(BatchError::IndexOutOfRange { mesh: 0 }));
        let bad = BatchLimits { cell_size: 0.0, ..LIM };
        assert_eq!(plan(&[], 4, bad), Err(BatchError::BadLimits));
    }

    #[test]
    fn runs_merge_only_neighbours_and_never_reorder() {
        let v = [0u8; 12];
        let m = [mesh(1, 0.0, &v, None), mesh(1, 1.0, &v, None), mesh(2, 2.0, &v, None), mesh(1, 3.0, &v, None)];
        let p = plan_runs(&m, 4, LIM, 100.0).unwrap_or_default();
        assert_eq!(p.batches.iter().map(|b| b.members.clone()).collect::<Vec<_>>(), vec![vec![0, 1], vec![2], vec![3]]);
        assert_eq!(draw_order(&p), vec![DrawItem::Batch(0), DrawItem::Batch(1), DrawItem::Batch(2)]);
    }

    #[test]
    fn a_loose_mesh_breaks_a_run_and_keeps_its_place() {
        let (small, big) = ([0u8; 12], [0u8; 28]); // 3 and 7 vertices
        let lim = BatchLimits { max_vertices: 6, ..LIM };
        let m = [mesh(1, 0.0, &small, None), mesh(1, 1.0, &big, None), mesh(1, 2.0, &small, None)];
        let p = plan_runs(&m, 4, lim, 100.0).unwrap_or_default();
        assert_eq!(p.loose, vec![1]);
        assert_eq!(draw_order(&p), vec![DrawItem::Batch(0), DrawItem::Loose(1), DrawItem::Batch(1)]);
    }

    #[test]
    fn runs_split_when_their_bounds_grow_too_large() {
        let v = [0u8; 12];
        let m = [mesh(1, 0.0, &v, None), mesh(1, 50.0, &v, None)];
        assert_eq!(plan_runs(&m, 4, LIM, 10.0).unwrap_or_default().batches.len(), 2);
        assert_eq!(plan_runs(&m, 4, LIM, 100.0).unwrap_or_default().batches.len(), 1);
        assert_eq!(plan_runs(&m, 4, LIM, f32::NAN).unwrap_or_default().batches.len(), 2);
    }

    #[test]
    fn plan_runs_rejects_bad_input() {
        let ok = [0u8; 12];
        assert_eq!(plan_runs(&[mesh(1, 0.0, &ok, None)], 0, LIM, 10.0), Err(BatchError::ZeroStride));
        assert_eq!(plan_runs(&[mesh(1, 0.0, &[0u8; 5], None)], 4, LIM, 10.0), Err(BatchError::Misaligned { mesh: 0 }));
    }

    #[test]
    fn visible_skips_batches_off_the_picture() {
        // identity view_proj: w = 1, so the picture is x,y in -1..1 and z in 0..1
        let near = Batch { key: 0, cell: IVec3::ZERO, bounds: [Vec3::new(-0.5, -0.5, 0.2), Vec3::new(0.5, 0.5, 0.8)], vertices: vec![], indices: vec![], members: vec![] };
        let far = Batch { bounds: [Vec3::new(5.0, 0.0, 0.2), Vec3::new(6.0, 1.0, 0.8)], ..near.clone() };
        let mut out = vec![99];
        visible(&[near, far], Mat4::IDENTITY, &mut out);
        assert_eq!(out, vec![0]);
    }

    #[test]
    fn histogram_counts_and_orders() {
        assert_eq!(key_histogram([5, 9, 5, 5, 9, 1]), vec![(5, 3), (9, 2), (1, 1)]);
        assert_ne!(material_key(&[1, 2]), material_key(&[2, 1]));
    }

    #[test]
    fn key_round_trips() {
        let k = pack_key(7, 3, 4);
        assert_eq!((texture_of(k), blend_of(k)), (7, 4));
        assert_eq!(flags_of(k), 3);
        assert!(batchable(0, false, false, false) && batchable(4, false, false, false));
        assert!(!batchable(3, false, false, false) && !batchable(0, true, false, false) && !batchable(0, false, true, false) && !batchable(0, false, false, true));
    }

    #[test]
    fn indices_pack_to_u16_only_when_they_fit() {
        assert_eq!(pack_indices(&[0, 1, 2], 3), Indices::U16(vec![0, 1, 2]));
        assert_eq!(pack_indices(&[0, 69_999], 70_000), Indices::U32(vec![0, 69_999]));
        assert_eq!(pack_indices(&[0, 65_535], 65_536), Indices::U16(vec![0, 65_535]));
        assert_eq!(pack_indices(&[1, 2], 3).bytes().len(), 4);
    }

    #[test]
    fn auto_cell_size_scales_with_the_extent() {
        let b = |x: f32, z: f32| [Vec3::new(x, 0.0, z), Vec3::new(x, 0.0, z)];
        assert!((auto_cell_size(&[b(0.0, 0.0), b(100.0, 100.0)], 100.0) - 10.0).abs() < 1e-3);
        assert_eq!(auto_cell_size(&[], 100.0), 16.0);
        assert_eq!(auto_cell_size(&[[Vec3::NAN; 2]], 100.0), 16.0);
    }

    #[test]
    fn stats_account_for_every_mesh() {
        let v = [0u8; 12];
        let meshes = [mesh(1, 0.0, &v, None), mesh(1, 1.0, &v, None), mesh(2, 0.0, &[], None)];
        let p = plan(&meshes, 4, LIM).unwrap_or_default();
        let s = stats(&p, 3, 4);
        assert_eq!((s.meshes, s.batches, s.batched_meshes, s.loose, s.empty, s.vertices), (3, 1, 2, 0, 1, 6));
        assert!(s.summary(4).contains("3 meshes -> 1 batches"));
    }

    #[test]
    fn flipped_overlapping_meshes_are_hazards_and_the_rest_are_not() {
        let v = [0u8; 12];
        // mesh 0 has the larger key, so the plan draws mesh 1 first: the original order flipped
        let m = [mesh(2, 0.0, &v, None), mesh(1, 0.5, &v, None)];
        let p = plan(&m, 4, LIM).unwrap_or_default();
        let bounds: Vec<[Vec3; 2]> = m.iter().map(|x| x.bounds).collect();
        assert_eq!(reorder_hazards(&bounds, &[0, 0], &p, 0.0, 8), (1, vec![(0, 1)]));
        // different blend buckets never interact
        assert_eq!(reorder_hazards(&bounds, &[0, 4], &p, 0.0, 8).0, 0);
        // same order as the plan: no hazard
        let same = [mesh(1, 0.0, &v, None), mesh(2, 0.5, &v, None)];
        let p2 = plan(&same, 4, LIM).unwrap_or_default();
        let b2: Vec<[Vec3; 2]> = same.iter().map(|x| x.bounds).collect();
        assert_eq!(reorder_hazards(&b2, &[0, 0], &p2, 0.0, 8).0, 0);
        // far apart: no hazard even though flipped
        let apart = [mesh(2, 0.0, &v, None), mesh(1, 50.0, &v, None)];
        let p3 = plan(&apart, 4, LIM).unwrap_or_default();
        let b3: Vec<[Vec3; 2]> = apart.iter().map(|x| x.bounds).collect();
        assert_eq!(reorder_hazards(&b3, &[0, 0], &p3, 0.0, 8).0, 0);
    }

    #[test]
    fn batch_config_parses_words_and_clamps() {
        assert_eq!(BatchConfig::parse(""), Ok(BatchConfig::default()));
        assert_eq!(BatchConfig::parse("on"), Ok(BatchConfig::default()));
        let c = BatchConfig::parse("tiles=256, maxverts=30000 nohazards").unwrap_or_default();
        assert_eq!((c.tiles, c.max_vertices, c.hazards), (256.0, 30_000, false));
        assert_eq!(BatchConfig::parse("tiles=1").map(|c| c.tiles), Ok(4.0));
        assert_eq!(BatchConfig::parse("maxverts=999999").map(|c| c.max_vertices), Ok(65_535));
        assert!(BatchConfig::parse("tiles=nan").is_err());
        assert!(BatchConfig::parse("tiles=abc").is_err());
        assert!(BatchConfig::parse("bogus").is_err());
        assert_eq!(BatchConfig::default().limits(8.0).max_indices, 655_350);
        // (round 18: batching is on by default; "off" is the escape hatch, "on" re-enables it)
        assert!(BatchConfig::default().enabled);
        assert_eq!(BatchConfig::parse("off").map(|c| c.enabled), Ok(false));
        assert_eq!(BatchConfig::parse("off tiles=256").map(|c| (c.enabled, c.tiles)), Ok((false, 256.0)));
        assert_eq!(BatchConfig::parse("off on").map(|c| c.enabled), Ok(true));
    }

    // (Round 27, Claude reply #10: tiles by cell centre, reach-sized from the floor levels.)
    #[test]
    fn tile_anchor_prefers_the_cell_span_and_falls_back_to_bounds() {
        let bounds = [Vec3::new(100.0, 5.0, 200.0), Vec3::new(104.0, 9.0, 204.0)];
        let span = CellSpan { lo: [10.0, 20.0], hi: [14.0, 28.0], plain: false };
        assert_eq!(tile_anchor(bounds, Some(span)), [Vec3::new(12.0, 0.0, 24.0); 2]);
        assert_eq!(tile_anchor(bounds, None), [Vec3::new(102.0, 0.0, 202.0); 2]);
        assert_eq!(tile_anchor(bounds, Some(CellSpan::UNBOUNDED)), [Vec3::new(102.0, 0.0, 202.0); 2]);
        assert!(!tile_anchor([Vec3::NAN; 2], Some(span))[0].is_finite());
    }

    #[test]
    fn reach_tiles_follow_the_reach_and_bail_out_on_bad_input() {
        assert_eq!(reach_tile_size(Some(80.0), 0.5, 2.0), Some(40.0));
        assert_eq!(reach_tile_size(Some(80.0), 0.5, 60.0), Some(60.0));
        assert_eq!(reach_tile_size(Some(1.0), 0.5, 0.0), Some(2.0));
        assert_eq!(reach_tile_size(Some(5000.0), 0.5, 0.0), Some(512.0));
        assert_eq!(reach_tile_size(None, 0.5, 2.0), None);
        assert_eq!(reach_tile_size(Some(f32::NAN), 0.5, 2.0), None);
        assert_eq!(reach_tile_size(Some(0.0), 0.5, 2.0), None);
        assert_eq!(reach_tile_size(Some(80.0), 0.0, 2.0), None);
    }

    #[test]
    fn anchored_tiles_split_by_cell_centre_not_by_bounds_or_height() {
        let v = [0u8; 12];
        let spans = [CellSpan { lo: [0.0, 0.0], hi: [4.0, 4.0], plain: false }, CellSpan { lo: [6.0, 0.0], hi: [8.0, 4.0], plain: false }, CellSpan { lo: [90.0, 0.0], hi: [94.0, 4.0], plain: false }];
        // real bounds that disagree with the anchors: other heights, one far from its cell
        let real = [[Vec3::new(500.0, -50.0, 0.0), Vec3::new(501.0, -40.0, 1.0)], [Vec3::new(0.0, 30.0, 0.0), Vec3::new(1.0, 40.0, 1.0)], [Vec3::new(2.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0)]];
        let srcs: Vec<MeshSrc<'_>> = real.iter().zip(&spans).map(|(b, s)| MeshSrc { key: 1, bounds: tile_anchor(*b, Some(*s)), vertices: &v, indices: None }).collect();
        let p = plan(&srcs, 4, BatchLimits { cell_size: 50.0, ..LIM }).unwrap_or_default();
        let mut members: Vec<Vec<usize>> = p.batches.iter().map(|b| b.members.clone()).collect();
        members.sort();
        assert_eq!(members, vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn batch_config_reach_tile_words() {
        assert_eq!(BatchConfig::default().reach_tile, 0.5);
        assert_eq!(BatchConfig::parse("reachtile=0.25").map(|c| c.reach_tile), Ok(0.25));
        assert_eq!(BatchConfig::parse("noreach").map(|c| c.reach_tile), Ok(0.0));
        assert_eq!(BatchConfig::parse("reachtile=100").map(|c| c.reach_tile), Ok(4.0));
        assert!(BatchConfig::parse("reachtile=abc").is_err());
        assert!(BatchConfig::parse("reachtile=nan").is_err());
    }

    // (round 32, DeepSeek ordered-planner job: the ordered plan's shape)
    fn ordered_src(key: u64) -> MeshSrc<'static> {
        static VERT: [u8; 32] = [0; 32];
        MeshSrc { key, bounds: [Vec3::ZERO, Vec3::ONE], vertices: &VERT, indices: None }
    }

    #[test]
    fn plan_runs_merges_contiguous_same_key_into_one_run() {
        let srcs: Vec<MeshSrc<'static>> = (0..6).map(|_| ordered_src(7)).collect();
        let limits = BatchLimits { cell_size: 8.0, max_vertices: 1024, max_indices: 1024 };
        let plan = plan_runs(&srcs, 8, limits, 100.0).expect("plan_runs");
        assert_eq!(plan.batches.len(), 1);
        assert_eq!(plan.batches[0].members, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(draw_order(&plan), vec![DrawItem::Batch(0)]);
    }

    #[test]
    fn plan_runs_splits_at_key_boundaries_in_index_order() {
        let srcs: Vec<MeshSrc<'static>> = (0..4).map(|i| ordered_src((i % 2) as u64)).collect();
        let limits = BatchLimits { cell_size: 8.0, max_vertices: 1024, max_indices: 1024 };
        let plan = plan_runs(&srcs, 8, limits, 100.0).expect("plan_runs");
        assert_eq!(plan.batches.len(), 4);
        assert_eq!(draw_order(&plan), vec![DrawItem::Batch(0), DrawItem::Batch(1), DrawItem::Batch(2), DrawItem::Batch(3)]);
    }

    #[test]
    fn plan_runs_loose_mesh_breaks_a_run() {
        let mut srcs: Vec<MeshSrc<'static>> = (0..4).map(|_| ordered_src(3)).collect();
        srcs[2].bounds = [Vec3::NAN, Vec3::NAN];
        let limits = BatchLimits { cell_size: 8.0, max_vertices: 1024, max_indices: 1024 };
        let plan = plan_runs(&srcs, 8, limits, 100.0).expect("plan_runs");
        assert_eq!(plan.batches.len(), 2);
        assert_eq!(plan.loose, vec![2]);
        assert_eq!(draw_order(&plan), vec![DrawItem::Batch(0), DrawItem::Loose(2), DrawItem::Batch(1)]);
    }

    #[test]
    fn plan_runs_respects_max_extent() {
        let mut srcs: Vec<MeshSrc<'static>> = (0..3).map(|_| ordered_src(1)).collect();
        for (i, src) in srcs.iter_mut().enumerate() {
            let x = i as f32 * 100.0;
            src.bounds = [Vec3::new(x, 0.0, 0.0), Vec3::new(x + 0.1, 0.1, 0.1)];
        }
        let limits = BatchLimits { cell_size: 8.0, max_vertices: 1024, max_indices: 1024 };
        let plan = plan_runs(&srcs, 8, limits, 100.0).expect("plan_runs");
        assert!(plan.batches.len() >= 2, "max_extent must split the run");
    }
}

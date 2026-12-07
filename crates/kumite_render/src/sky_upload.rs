//! One frame's sky index-range writes, gathered into one staging blob plus a list of GPU copies.
//! (Round 28, Claude reply #11: `Queue::write_buffer` allocates a fresh staging buffer per call,
//! and the round-27 log shows ~14 changed sky ranges a frame costing milliseconds each under
//! load. Gathering the frame's ranges into one blob makes it one `write_buffer` into a persistent
//! staging buffer plus one `copy_buffer_to_buffer` per changed mesh in the frame's encoder — the
//! same bytes land in each index buffer, only the transport changes. Pure bookkeeping, no wgpu,
//! so the deferred-vs-direct equivalence is testable without a GPU.)

/// `len` bytes at `src` in the blob go to `dst_offset` (bytes) of `dst`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCopy<D> {
    pub dst: D,
    pub dst_offset: u64,
    pub src: u64,
    pub len: u64,
}

#[derive(Debug)]
pub struct SkyUploads<D> {
    blob: Vec<u8>,
    copies: Vec<PendingCopy<D>>,
}

impl<D> Default for SkyUploads<D> {
    fn default() -> Self {
        Self { blob: Vec::new(), copies: Vec::new() }
    }
}

impl<D> SkyUploads<D> {
    /// Queue `indices` to land at `dst_offset` bytes of `dst`. Offsets stay multiples of 4.
    pub fn push(&mut self, dst: D, dst_offset: u64, indices: &[u32]) {
        if indices.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(indices);
        let src = self.blob.len() as u64;
        self.blob.extend_from_slice(bytes);
        self.copies.push(PendingCopy { dst, dst_offset, src, len: bytes.len() as u64 });
    }

    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.blob.len()
    }

    pub fn count(&self) -> usize {
        self.copies.len()
    }

    pub fn blob(&self) -> &[u8] {
        &self.blob
    }

    pub fn copies(&self) -> &[PendingCopy<D>] {
        &self.copies
    }

    /// Keeps both allocations, so a steady frame allocates nothing here.
    pub fn clear(&mut self) {
        self.blob.clear();
        self.copies.clear();
    }
}

impl<D> SkyUploads<D> {
    /// `push` for bytes that are not indices (a matrix, a vertex list): a whole number of 4-byte words.
    pub fn push_bytes(&mut self, dst: D, dst_offset: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        debug_assert!(bytes.len() & 3 == 0 && dst_offset & 3 == 0);
        let src = self.blob.len() as u64;
        self.blob.extend_from_slice(bytes);
        self.copies.push(PendingCopy { dst, dst_offset, src, len: bytes.len() as u64 });
    }
}

impl<D: Clone> SkyUploads<D> {
    /// Append `other`'s writes after this one's, in order.
    pub fn extend_from(&mut self, other: &Self) {
        let base = self.blob.len() as u64;
        self.blob.extend_from_slice(&other.blob);
        self.copies.extend(other.copies.iter().map(|c| PendingCopy { dst: c.dst.clone(), dst_offset: c.dst_offset, src: base + c.src, len: c.len }));
    }
}

/// Exact equality of two matrices by bits (-0.0 and 0.0 differ, so "same" never hides a change).
pub fn same_bits(a: &glam::Mat4, b: &glam::Mat4) -> bool {
    a.to_cols_array().map(f32::to_bits) == b.to_cols_array().map(f32::to_bits)
}

/// Writes gathered before the frame's encoder exists. The last frame's copies are kept until its
/// submit is known, so an encoder dropped without one is replayed instead of lost.
pub struct AnimQueue<D> {
    pending: SkyUploads<D>,
    inflight: SkyUploads<D>,
}

impl<D> Default for AnimQueue<D> {
    fn default() -> Self {
        Self { pending: SkyUploads::default(), inflight: SkyUploads::default() }
    }
}

impl<D: Clone> AnimQueue<D> {
    pub fn push(&mut self, dst: D, dst_offset: u64, bytes: &[u8]) {
        self.pending.push_bytes(dst, dst_offset, bytes);
    }

    pub fn pending_bytes(&self) -> usize {
        self.pending.bytes()
    }

    /// Hands every queued write back, oldest first (a lost frame's `inflight` before `pending`):
    /// the caller applies them directly. Draining only `pending` would break last-write-wins —
    /// the newer bytes would land now and the lost frame's older copies would replay over them
    /// in a later encoder.
    pub fn take_all(&mut self) -> SkyUploads<D> {
        let mut all = SkyUploads::default();
        all.extend_from(&self.inflight);
        all.extend_from(&self.pending);
        self.inflight.clear();
        self.pending.clear();
        all
    }

    /// What the frame's encoder must copy: a previous frame's copies that never reached a submit
    /// (oldest first), then this frame's. Call `recorded` once they are in the encoder.
    pub fn for_encoder(&mut self) -> &SkyUploads<D> {
        if !self.inflight.is_empty() {
            let mut all = SkyUploads::default();
            all.extend_from(&self.inflight);
            all.extend_from(&self.pending);
            self.pending = all;
            self.inflight.clear();
        }
        &self.pending
    }

    /// The encoder now holds `for_encoder`'s copies.
    pub fn recorded(&mut self) {
        std::mem::swap(&mut self.pending, &mut self.inflight);
        self.pending.clear();
    }

    /// The encoder was submitted: nothing to replay.
    pub fn submitted(&mut self) {
        self.inflight.clear();
    }
}

/// Staging buffer size for `need` bytes: a power of two, at least 64 KiB, growing at least twofold.
pub fn staging_capacity(need: u64, have: u64) -> u64 {
    need.max(have.saturating_mul(2)).max(64 << 10).next_power_of_two()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sort_order::changed_range;
    use std::collections::HashMap;

    struct Rng(u64);
    impl Rng {
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 32) as u32
        }
    }

    fn apply(up: &SkyUploads<u32>, gpu: &mut HashMap<u32, Vec<u32>>) {
        for c in up.copies() {
            let bytes = &up.blob()[c.src as usize..(c.src + c.len) as usize];
            let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_ne_bytes(*b)).collect();
            let at = (c.dst_offset / 4) as usize;
            gpu.entry(c.dst).or_default()[at..at + words.len()].copy_from_slice(&words);
        }
    }

    #[test]
    fn deferred_copies_leave_the_gpu_exactly_where_direct_writes_would() {
        let lens = [30usize, 3, 300, 99, 6, 600];
        let made: Vec<Vec<u32>> = lens.iter().map(|&n| (0..n as u32).collect()).collect();
        let start: HashMap<u32, Vec<u32>> = made.iter().enumerate().map(|(m, v)| (m as u32, v.clone())).collect();
        let (mut direct, mut deferred) = (start.clone(), start);
        let mut last: Vec<Vec<u32>> = vec![Vec::new(); lens.len()]; // the shadow starts empty, the buffers hold the as-made indices
        let mut up = SkyUploads::<u32>::default();
        let mut rng = Rng(0xC0FFEE);
        for frame in 0..300 {
            for m in 0..lens.len() {
                let mut now = if last[m].is_empty() { made[m].clone() } else { last[m].clone() };
                match rng.next_u32() % 8 {
                    0 => {} // the same order again
                    1 => {
                        for i in (1..now.len()).rev() {
                            now.swap(i, rng.next_u32() as usize % (i + 1));
                        }
                    }
                    _ => {
                        for _ in 0..1 + rng.next_u32() % 4 {
                            let (a, b) = (rng.next_u32() as usize % now.len(), rng.next_u32() as usize % now.len());
                            now.swap(a, b);
                        }
                    }
                }
                if let Some(range) = changed_range(&mut last[m], &now) {
                    if let Some(g) = direct.get_mut(&(m as u32)) {
                        g[range.clone()].copy_from_slice(&now[range.clone()]);
                    }
                    up.push(m as u32, (range.start * 4) as u64, &now[range]);
                }
            }
            if frame % 7 == 3 {
                continue; // a frame that never reaches its encoder: the pending copies carry over
            }
            apply(&up, &mut deferred);
            up.clear();
            assert_eq!(deferred, direct, "frame {frame}");
        }
        apply(&up, &mut deferred);
        assert_eq!(deferred, direct);
        for m in 0..lens.len() {
            assert_eq!(deferred[&(m as u32)], last[m], "mesh {m}: the GPU holds exactly what the shadow says");
        }
    }

    #[test]
    fn offsets_stay_aligned_and_empty_pushes_add_nothing() {
        let mut up = SkyUploads::<u32>::default();
        up.push(1, 8, &[]);
        assert!(up.is_empty());
        up.push(1, 8, &[1, 2, 3]);
        up.push(2, 0, &[4]);
        assert_eq!((up.count(), up.bytes()), (2, 16));
        assert!(up.copies().iter().all(|c| c.src % 4 == 0 && c.len % 4 == 0 && c.dst_offset % 4 == 0));
        assert_eq!(up.copies()[1], PendingCopy { dst: 2, dst_offset: 0, src: 12, len: 4 });
        up.clear();
        assert!(up.is_empty() && up.bytes() == 0);
    }

    #[test]
    fn staging_grows_in_powers_of_two_and_never_below_the_need() {
        assert_eq!(staging_capacity(1, 0), 64 << 10);
        assert_eq!(staging_capacity(100_000, 0), 131_072);
        assert_eq!(staging_capacity(70_000, 65_536), 131_072);
        assert_eq!(staging_capacity(10, 262_144), 524_288); // asked to grow: at least twice what it had
        assert!(staging_capacity(1 << 40, 0) >= 1 << 40);
    }

    #[test]
    fn extend_from_keeps_order_and_offsets() {
        let mut gpu: HashMap<u32, Vec<u32>> = HashMap::from([(1, vec![0; 4]), (2, vec![0; 4])]);
        let mut lost = SkyUploads::<u32>::default();
        lost.push_bytes(1, 0, bytemuck::cast_slice(&[10u32, 11]));
        lost.push_bytes(2, 4, bytemuck::cast_slice(&[20u32]));
        let mut fresh = SkyUploads::<u32>::default();
        fresh.push_bytes(1, 4, bytemuck::cast_slice(&[12u32])); // overwrites the lost frame's word
        fresh.push_bytes(2, 4, bytemuck::cast_slice(&[21u32]));
        let mut all = SkyUploads::<u32>::default();
        all.extend_from(&lost);
        all.extend_from(&fresh);
        apply(&all, &mut gpu);
        assert_eq!(gpu[&1], vec![10, 12, 0, 0]);
        assert_eq!(gpu[&2], vec![0, 21, 0, 0]);
        assert_eq!((all.count(), all.bytes()), (4, 20)); // 8 + 4 lost, 4 + 4 fresh
        assert!(all.copies().iter().all(|c| c.src & 3 == 0 && (c.src + c.len) as usize <= all.blob().len()));
    }

    #[test]
    fn matrices_and_vertex_lists_are_whole_words_and_land_exactly() {
        let m = glam::Mat4::from_rotation_y(0.5);
        let mut up = SkyUploads::<u32>::default();
        up.push_bytes(7, 0, bytemuck::bytes_of(&m));
        up.push_bytes(8, 0, &[1u8; 68]); // a StaticVertex is 68 bytes
        up.push_bytes(9, 0, &[]);
        assert_eq!((up.count(), up.bytes()), (2, 132));
        assert!(up.copies().iter().all(|c| c.src & 3 == 0 && c.len & 3 == 0));
        assert_eq!(&up.blob()[..64], bytemuck::bytes_of(&m));
    }

    #[test]
    fn matrix_equality_is_by_bits() {
        let a = glam::Mat4::from_rotation_y(0.3);
        let b = glam::Mat4::from_rotation_y(0.3);
        assert!(same_bits(&a, &b));
        let mut z = glam::Mat4::IDENTITY;
        z.x_axis.y = -0.0; // equal as floats, different as bits: never skipped
        assert!(!same_bits(&glam::Mat4::IDENTITY, &z));
        assert!(!same_bits(&a, &glam::Mat4::from_rotation_y(0.3001)));
    }

    #[test]
    fn a_frame_that_never_reached_a_submit_is_replayed_before_the_next_one() {
        let mut gpu: HashMap<u32, Vec<u32>> = HashMap::from([(1, vec![0; 2]), (2, vec![0; 2])]);
        let mut q = AnimQueue::<u32>::default();
        q.push(1, 0, bytemuck::cast_slice(&[5u32]));
        q.push(2, 0, bytemuck::cast_slice(&[6u32])); // buffer 2 is never written again: a part that stopped
        assert_eq!(q.for_encoder().count(), 2);
        q.recorded(); // the encoder was dropped: no apply, no submitted()
        q.push(1, 4, bytemuck::cast_slice(&[7u32]));
        apply(q.for_encoder(), &mut gpu);
        q.recorded();
        q.submitted();
        assert_eq!(gpu[&1], vec![5, 7]);
        assert_eq!(gpu[&2], vec![6, 0], "the stopped part still got its last matrix");
        assert!(q.for_encoder().is_empty(), "nothing to send after a submit");
    }

    #[test]
    fn a_cap_drain_flushes_a_lost_frame_before_the_newer_writes() {
        // The size-cap path applies queued writes directly; it must take the lost frame's
        // inflight copies first, or they would replay later over the newer bytes.
        let mut gpu: HashMap<u32, Vec<u32>> = HashMap::from([(1, vec![0; 2])]);
        let mut q = AnimQueue::<u32>::default();
        q.push(1, 0, bytemuck::cast_slice(&[5u32]));
        assert_eq!(q.for_encoder().count(), 1);
        q.recorded(); // encoder dropped: [5] is inflight, never submitted
        q.push(1, 0, bytemuck::cast_slice(&[9u32])); // newer write to the same word
        let drained = q.take_all();
        apply(&drained, &mut gpu);
        assert_eq!(gpu[&1], vec![9, 0], "oldest first, so the newer write wins");
        assert!(q.for_encoder().is_empty(), "nothing left to replay over the drained writes");
    }

    #[test]
    fn deferred_animation_writes_match_direct_writes_across_lost_and_idle_frames() {
        let mut rng = Rng(0xA11CE);
        let bufs = 6u32;
        let start: HashMap<u32, Vec<u32>> = (0..bufs).map(|b| (b, vec![0; 16])).collect();
        let (mut direct, mut gpu) = (start.clone(), start);
        let mut q = AnimQueue::<u32>::default();
        for frame in 0..400 {
            for _ in 0..rng.next_u32() % 6 {
                let b = rng.next_u32() % bufs;
                let at = (rng.next_u32() % 12) as usize;
                let words = [rng.next_u32() | 1, rng.next_u32() | 1, rng.next_u32() | 1, rng.next_u32() | 1];
                q.push(b, (at * 4) as u64, bytemuck::cast_slice(&words));
                direct.entry(b).or_default()[at..at + 4].copy_from_slice(&words);
            }
            let lost = frame % 5 == 2; // an encoder that never reaches a submit
            let up = q.for_encoder();
            if !lost {
                apply(up, &mut gpu);
            }
            q.recorded();
            if !lost {
                q.submitted();
                assert_eq!(gpu, direct, "frame {frame}");
            }
        }
        let drained = q.take_all();
        assert!(drained.is_empty());
    }
}

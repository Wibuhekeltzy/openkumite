//! Triangle depth order for the sorted (sky) meshes: far to near, stable, in O(n).

use glam::{Mat4, Vec3, Vec4};

/// Below this many triangles a comparison sort beats four counting passes.
const RADIX_MIN: usize = 192;

/// A key whose ascending unsigned order is the DESCENDING `f32::total_cmp` order of `depth`
/// (so sorting ascending by it, stably, is `sort_by(|a, b| b.total_cmp(a))`).
pub fn far_to_near_key(depth: f32) -> u32 {
    let bits = depth.to_bits();
    let ascending = if bits & 0x8000_0000 != 0 { !bits } else { bits | 0x8000_0000 };
    !ascending
}

/// Stable ascending sort of `(key, payload)` by `key`: LSD radix, four 8-bit passes, identity passes skipped.
/// Same result as `v.sort_by_key(|p| p.0)`. `tmp` is scratch (its contents are not meaningful afterwards).
pub fn radix_sort_pairs(v: &mut Vec<(u32, u32)>, tmp: &mut Vec<(u32, u32)>) {
    let n = v.len();
    if n < 2 {
        return;
    }
    if n < RADIX_MIN {
        v.sort_by_key(|p| p.0); // stable
        return;
    }
    tmp.clear();
    tmp.resize(n, (0, 0));
    let mut counts = [[0u32; 256]; 4];
    for &(k, _) in v.iter() {
        for (byte, c) in counts.iter_mut().enumerate() {
            c[((k >> (8 * byte)) & 0xFF) as usize] += 1;
        }
    }
    let mut in_tmp = false;
    for (byte, c) in counts.iter_mut().enumerate() {
        if c.iter().any(|&x| x as usize == n) {
            continue; // every key shares this byte: the pass would change nothing
        }
        let mut sum = 0u32;
        for slot in c.iter_mut() {
            let here = *slot;
            *slot = sum;
            sum += here;
        }
        let (src, dst): (&Vec<(u32, u32)>, &mut Vec<(u32, u32)>) = if in_tmp { (&*tmp, &mut *v) } else { (&*v, &mut *tmp) };
        for &p in src.iter() {
            let slot = &mut c[((p.0 >> (8 * byte)) & 0xFF) as usize];
            dst[*slot as usize] = p;
            *slot += 1;
        }
        in_tmp = !in_tmp;
    }
    if in_tmp {
        std::mem::swap(v, tmp);
    }
}

/// `p_a + p_b + p_c` per triangle, for the depth key of a mesh that is not filtered by facing.
pub fn centroid_sums(pos: &[Vec3], tris: &[[u32; 3]]) -> Vec<Vec3> {
    tris.iter().map(|t| pos[t[0] as usize] + pos[t[1] as usize] + pos[t[2] as usize]).collect()
}

/// Reusable buffers for `triangle_order`.
#[derive(Default)]
pub struct SortScratch {
    clip: Vec<Vec4>,
    keys: Vec<(u32, u32)>,
    tmp: Vec<(u32, u32)>,
}

/// The triangles of `tris` far to near under `view`, as a flat index list in `out` (ties keep their order).
/// With `cull`, back-facing triangles and ones with a corner behind the camera plane are tested as `sort_mesh`
/// always did; those triangles whose corners are all in front and wound backwards are dropped.
/// `centroids` (from `centroid_sums`, same length as `tris`) is used only when `!cull`: the depth key is then
/// one dot product per triangle instead of three vertex transforms. Its keys equal the per-vertex ones
/// mathematically but not bit for bit.
pub fn triangle_order(pos: &[Vec3], tris: &[[u32; 3]], centroids: Option<&[Vec3]>, view: Mat4, cull: bool, scratch: &mut SortScratch, out: &mut Vec<u32>) {
    let SortScratch { clip, keys, tmp } = scratch;
    keys.clear();
    match centroids.filter(|c| !cull && c.len() == tris.len()) {
        Some(sums) => {
            let (rx, ry, rz, rw) = (view.x_axis.w, view.y_axis.w, view.z_axis.w, view.w_axis.w);
            keys.extend(sums.iter().enumerate().map(|(i, s)| (far_to_near_key(rx * s.x + ry * s.y + rz * s.z + 3.0 * rw), i as u32)));
        }
        None => {
            clip.clear();
            clip.extend(pos.iter().map(|p| view * p.extend(1.0)));
            let facing = |t: &[u32; 3]| {
                let [a, b, c] = t.map(|i| clip[i as usize]);
                if !cull || a.w <= 0.0 || b.w <= 0.0 || c.w <= 0.0 {
                    return true;
                }
                let (a, b, c) = (a.truncate().truncate() / a.w, b.truncate().truncate() / b.w, c.truncate().truncate() / c.w);
                (b - a).perp_dot(c - a) >= 0.0
            };
            keys.extend(tris.iter().enumerate().filter(|(_, t)| facing(t)).map(|(i, t)| (far_to_near_key(t.iter().map(|&v| clip[v as usize].w).sum::<f32>()), i as u32)));
        }
    }
    radix_sort_pairs(keys, tmp);
    out.clear();
    out.extend(keys.iter().flat_map(|&(_, i)| tris[i as usize]));
}

/// Pad the sorted order to the mesh's GPU-buffer length with degenerate triangles, returning
/// the index count before padding — the kept triangles, which is all a draw needs to submit
/// (round 28, Manus sky-draw shrink: the culled tail used to be drawn as degenerate triangles
/// every frame). The buffer contents are unchanged; only the draw count shrinks.
pub fn pad_indices(indices: &mut Vec<u32>, count: u32) -> u32 {
    let kept = indices.len() as u32;
    indices.resize(count as usize, 0);
    kept
}

/// The index range that differs from `last`, or `None` when `now` is bit-identical to `last`.
/// Exact `u32` comparison, no epsilon. Updates `last` to `now` when the result is `Some`.
/// (Round 27, DeepSeek reply #3: extends the exact write-skip from "no change" to "partial
/// change", so a one-index swap re-uploads only the changed range instead of the whole buffer.
/// `rposition` already returns the index from the start — do NOT mirror it, or the range
/// comes out backwards and the caller slices `lo..hi` with `lo > hi`.)
pub fn changed_range(last: &mut Vec<u32>, now: &[u32]) -> Option<core::ops::Range<usize>> {
    if last.as_slice() == now {
        return None;
    }
    let range = if last.len() != now.len() {
        // Length changed: the tail is new, write the whole thing.
        0..now.len()
    } else {
        let lo = last.iter().zip(now.iter()).position(|(a, b)| a != b).unwrap_or(0);
        let hi = last.iter().zip(now.iter()).rposition(|(a, b)| a != b).unwrap_or(lo);
        lo..hi + 1
    };
    last.clear();
    last.extend_from_slice(now);
    Some(range)
}

/// True if `now` differs from `last` (what the GPU index buffer holds); then `last` takes `now`.
/// The comparison is exact: a changed order, a changed length, or a first write (empty `last`) all write.
pub fn needs_write(last: &mut Vec<u32>, now: &[u32]) -> bool {
    changed_range(last, now).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 32) as u32
        }
        fn unit(&mut self) -> f32 {
            (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
        }
    }

    /// clip.w = -z, so the key of a point is its distance along -z; x, y, z pass through.
    fn depth_view() -> Mat4 {
        Mat4::from_cols(Vec4::new(1.0, 0.0, 0.0, 0.0), Vec4::new(0.0, 1.0, 0.0, 0.0), Vec4::new(0.0, 0.0, 1.0, -1.0), Vec4::ZERO)
    }

    #[test]
    fn padded_index_count_tracks_kept_triangles() {
        // (the same three points twice; the second triangle's winding is reversed, so with
        // culling exactly one of the two is kept — the test passes for that reason, not
        // because both happen to face the same way)
        let pos = [Vec3::new(-0.5, -0.5, -1.0), Vec3::new(0.5, -0.5, -1.0), Vec3::new(0.0, 0.5, -1.0), Vec3::new(-0.5, -0.5, -1.0), Vec3::new(0.5, -0.5, -1.0), Vec3::new(0.0, 0.5, -1.0)];
        let tris = [[0, 1, 2], [5, 4, 3]];
        let (mut scratch, mut indices) = (SortScratch::default(), Vec::new());

        triangle_order(&pos, &tris, None, depth_view(), true, &mut scratch, &mut indices);
        assert_eq!(indices, [0, 1, 2], "the front-facing triangle is kept, the reversed one culled");
        assert_eq!(pad_indices(&mut indices, 6), 3);
        assert_eq!(indices.len(), 6);
        assert_eq!(&indices[3..], &[0, 0, 0]);

        triangle_order(&pos, &tris, None, depth_view(), false, &mut scratch, &mut indices);
        assert_eq!(pad_indices(&mut indices, 6), 6);
        assert_eq!(indices.len(), 6);
    }
    fn test_view() -> Mat4 {
        depth_view() * Mat4::from_rotation_y(0.4) * Mat4::from_translation(Vec3::new(0.3, -0.2, -2.0))
    }
    /// No rotation: w stays an exact integer, so triangle depths tie often.
    fn tie_view() -> Mat4 {
        depth_view() * Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0))
    }

    fn random_mesh(rng: &mut Rng, verts: usize, tris: usize) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let pos = (0..verts).map(|_| Vec3::new(rng.unit() * 6.0 - 3.0, rng.unit() * 6.0 - 3.0, rng.unit() * 6.0 - 3.0)).collect();
        let t = (0..tris).map(|_| [rng.next_u32() % verts as u32, rng.next_u32() % verts as u32, rng.next_u32() % verts as u32]).collect();
        (pos, t)
    }
    fn lattice_mesh(rng: &mut Rng, tris: usize) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let pos: Vec<Vec3> = (0..125).map(|i| Vec3::new((i % 5) as f32, ((i / 5) % 5) as f32, (i / 25) as f32)).collect();
        let t = (0..tris).map(|_| [rng.next_u32() % 125, rng.next_u32() % 125, rng.next_u32() % 125]).collect();
        (pos, t)
    }

    /// `sort_mesh` as it was before this change (lib.rs:2054-2091), on plain inputs.
    fn reference_order(pos: &[Vec3], tris: &[[u32; 3]], view: Mat4, cull: bool) -> Vec<u32> {
        let clip: Vec<Vec4> = pos.iter().map(|p| view * p.extend(1.0)).collect();
        let facing = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| clip[i as usize]);
            if !cull || a.w <= 0.0 || b.w <= 0.0 || c.w <= 0.0 {
                return true;
            }
            let (a, b, c) = (a.truncate().truncate() / a.w, b.truncate().truncate() / b.w, c.truncate().truncate() / c.w);
            (b - a).perp_dot(c - a) >= 0.0
        };
        let mut order: Vec<(f32, [u32; 3])> = tris.iter().filter(|t| facing(t)).map(|t| (t.iter().map(|&i| clip[i as usize].w).sum::<f32>(), *t)).collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        order.iter().flat_map(|(_, t)| t.iter().copied()).collect()
    }

    #[test]
    fn far_to_near_key_follows_total_cmp_descending() {
        let vals = [f32::NEG_INFINITY, -1.0e30, -2.0, -1.0, -f32::MIN_POSITIVE, -1.0e-45, -0.0, 0.0, 1.0e-45, f32::MIN_POSITIVE, 1.0, 2.0, 1.0e30, f32::INFINITY, f32::NAN, -f32::NAN];
        for &a in &vals {
            for &b in &vals {
                assert_eq!(far_to_near_key(a).cmp(&far_to_near_key(b)), b.total_cmp(&a), "{a} vs {b}");
            }
        }
    }

    #[test]
    fn radix_sort_pairs_equals_a_stable_comparison_sort() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut tmp = Vec::new();
        for n in [0usize, 1, 2, 10, RADIX_MIN - 1, RADIX_MIN, RADIX_MIN + 1, 1000, 5000] {
            let mut v: Vec<(u32, u32)> = (0..n as u32)
                .map(|i| {
                    let r = rng.next_u32();
                    (
                        if r % 10 < 7 {
                            r % 7
                        } else if r % 10 < 9 {
                            r
                        } else {
                            r << 16
                        },
                        i,
                    )
                })
                .collect();
            let mut want = v.clone();
            want.sort_by_key(|p| p.0);
            radix_sort_pairs(&mut v, &mut tmp);
            assert_eq!(v, want, "n = {n}");
        }
    }

    #[test]
    fn per_vertex_keys_give_the_exact_order_of_the_old_sort() {
        let mut rng = Rng(7);
        let mut scratch = SortScratch::default();
        let mut out = Vec::new();
        for round in 0..6 {
            let (pos, tris, view) = if round % 2 == 0 {
                let (p, t) = random_mesh(&mut rng, 300, 600);
                (p, t, test_view())
            } else {
                let (p, t) = lattice_mesh(&mut rng, 600);
                (p, t, tie_view())
            };
            for cull in [true, false] {
                triangle_order(&pos, &tris, None, view, cull, &mut scratch, &mut out);
                assert_eq!(out, reference_order(&pos, &tris, view, cull), "round {round}, cull {cull}");
            }
        }
    }

    #[test]
    fn centroid_keys_give_the_same_order_when_depths_are_clearly_apart() {
        let n = 400usize;
        let (mut pos, mut tris) = (Vec::new(), Vec::new());
        for t in 0..n {
            let depth = 1.0 + 1.1 * ((t * 137) % n) as f32;
            let base = pos.len() as u32;
            pos.push(Vec3::new(0.0, 0.0, -depth));
            pos.push(Vec3::new(0.1, 0.0, -depth));
            pos.push(Vec3::new(0.0, 0.1, -depth));
            tris.push([base, base + 1, base + 2]);
        }
        let view = depth_view();
        let sums = centroid_sums(&pos, &tris);
        let (mut scratch, mut fast, mut exact) = (SortScratch::default(), Vec::new(), Vec::new());
        triangle_order(&pos, &tris, Some(&sums), view, false, &mut scratch, &mut fast);
        triangle_order(&pos, &tris, None, view, false, &mut scratch, &mut exact);
        assert_eq!(fast, reference_order(&pos, &tris, view, false));
        assert_eq!(fast, exact);
        // with cull the sums are ignored and the order is the old one
        triangle_order(&pos, &tris, Some(&sums), view, true, &mut scratch, &mut fast);
        assert_eq!(fast, reference_order(&pos, &tris, view, true));
        // sums of the wrong length are ignored, never indexed
        triangle_order(&pos, &tris, Some(&sums[..3]), view, false, &mut scratch, &mut fast);
        assert_eq!(fast, exact);
    }

    #[test]
    fn centroid_keys_stay_far_to_near_on_random_meshes() {
        let mut rng = Rng(11);
        let (mut scratch, mut out) = (SortScratch::default(), Vec::new());
        for _ in 0..4 {
            let (pos, tris) = random_mesh(&mut rng, 300, 600);
            let view = test_view();
            let sums = centroid_sums(&pos, &tris);
            triangle_order(&pos, &tris, Some(&sums), view, false, &mut scratch, &mut out);
            assert_eq!(out.len(), tris.len() * 3);
            let depth = |t: &[u32; 3]| t.iter().map(|&i| (view * pos[i as usize].extend(1.0)).w).sum::<f32>();
            let ordered: Vec<f32> = out.as_chunks::<3>().0.iter().map(depth).collect();
            assert!(ordered.windows(2).all(|w| w[0] + 1.0e-3 >= w[1]), "not far to near");
            let mut got: Vec<[u32; 3]> = out.as_chunks::<3>().0.to_vec();
            let mut want = tris.clone();
            got.sort_unstable();
            want.sort_unstable();
            assert_eq!(got, want, "every triangle exactly once");
        }
    }

    #[test]
    fn needs_write_is_exact() {
        let mut last = Vec::new();
        assert!(!needs_write(&mut last, &[])); // nothing to write for an empty mesh
        assert!(needs_write(&mut last, &[0, 1, 2, 3, 4, 5])); // first write
        assert!(!needs_write(&mut last, &[0, 1, 2, 3, 4, 5]));
        assert!(needs_write(&mut last, &[3, 4, 5, 0, 1, 2])); // same triangles, new order
        assert!(needs_write(&mut last, &[3, 4, 5])); // shorter
        assert_eq!(last, vec![3, 4, 5]);
    }

    // (Round 27, DeepSeek reply #3: the partial-write range.)
    #[test]
    fn changed_range_identical_is_none_and_leaves_last_unchanged() {
        let mut last = vec![1, 2, 3, 4, 5];
        assert_eq!(changed_range(&mut last, &[1, 2, 3, 4, 5]), None);
        assert_eq!(last, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn changed_range_one_change_is_a_one_element_range() {
        let mut last = vec![1, 2, 3, 4, 5];
        assert_eq!(changed_range(&mut last, &[1, 2, 9, 4, 5]), Some(2..3));
        assert_eq!(last, vec![1, 2, 9, 4, 5]);
    }

    #[test]
    fn changed_range_first_and_last_change_span_the_whole_range() {
        let mut last = vec![1, 2, 3, 4, 5];
        assert_eq!(changed_range(&mut last, &[9, 2, 3, 4, 8]), Some(0..5));
        // (corrected: `changed_range` updates `last` to the new order on any change — the
        // as-sent assertion expected the old order, which contradicts every other test
        // here and the `needs_write` contract it wraps.)
        assert_eq!(last, vec![9, 2, 3, 4, 8]);
    }

    #[test]
    fn changed_range_asymmetric_end_change_does_not_panic() {
        // ([1,2,3] vs [1,2,9]: the mirrored `hi` came out 0, so the range was 2..1 and the
        // caller sliced it — a panic. The range must be 2..3.)
        let mut last = vec![1, 2, 3];
        assert_eq!(changed_range(&mut last, &[1, 2, 9]), Some(2..3));
        assert_eq!(last, vec![1, 2, 9]);
        let mut last = vec![1, 2, 3];
        assert_eq!(changed_range(&mut last, &[9, 2, 3]), Some(0..1));
        assert_eq!(last, vec![9, 2, 3]);
    }

    #[test]
    fn changed_range_length_change_writes_the_whole_buffer() {
        let mut last = vec![1, 2, 3, 4, 5];
        assert_eq!(changed_range(&mut last, &[1, 2, 3]), Some(0..3));
        assert_eq!(last, vec![1, 2, 3]);
        assert_eq!(changed_range(&mut last, &[1, 2, 3, 4]), Some(0..4));
        assert_eq!(last, vec![1, 2, 3, 4]);
    }

    #[test]
    fn changed_range_empty_to_empty_and_empty_to_non_empty() {
        let mut last = Vec::new();
        assert_eq!(changed_range(&mut last, &[]), None);
        assert_eq!(changed_range(&mut last, &[7, 8]), Some(0..2));
        assert_eq!(last, vec![7, 8]);
    }

    #[test]
    fn needs_write_matches_changed_range() {
        let mut last = vec![1, 2, 3];
        assert!(!needs_write(&mut last, &[1, 2, 3]));
        assert!(needs_write(&mut last, &[1, 2, 9]));
        assert_eq!(last, vec![1, 2, 9]);
    }
}

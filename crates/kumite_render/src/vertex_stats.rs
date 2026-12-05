//! Range analysis of static vertex data, to decide whether a packed vertex layout is safe.
//! (Round 14, from Claude's code reply #4: log the ranges at stage load for the normal
//! meshes and the floor-cell meshes separately, so the cell cost does not hide in the
//! first set. Whether packing is safe depends on data ranges: UVs above 1.0 lose texel
//! accuracy in f16, and normal.w feeds fog_of, so it needs precision.)

/// A static vertex's fields, as the analyser sees them (the names match
/// `StaticVertex`'s, so the stage loader maps them verbatim).
#[derive(Clone, Copy, Debug)]
pub struct VertexRef {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub cell: [f32; 4],
    pub normal: [f32; 4],
}
#[derive(Debug, Clone, PartialEq)]
pub struct VertexStats {
    pub count: usize,
    pub non_finite: usize,
    pub pos_max_abs: f32,
    pub uv_max_abs: f32,
    pub color_min: f32,
    pub color_max: f32,
    pub normal_xyz_max_abs: f32,
    pub normal_w_min: f32,
    pub normal_w_max: f32,
    pub cell_nonzero: usize,
}
impl Default for VertexStats {
    fn default() -> Self {
        Self {
            count: 0,
            non_finite: 0,
            pos_max_abs: 0.0,
            uv_max_abs: 0.0,
            color_min: f32::INFINITY,
            color_max: f32::NEG_INFINITY,
            normal_xyz_max_abs: 0.0,
            normal_w_min: f32::INFINITY,
            normal_w_max: f32::NEG_INFINITY,
            cell_nonzero: 0,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackPlan {
    pub uv_f16: bool,
    pub color_unorm8: bool,
    pub normal_snorm8: bool,
    pub cell: bool,
    pub bytes: usize,
}
impl VertexStats {
    pub fn add(&mut self, v: &VertexRef) {
        self.count += 1;
        let all = v.pos.iter().chain(&v.uv).chain(&v.color).chain(&v.cell).chain(&v.normal);
        if all.clone().any(|x| !x.is_finite()) {
            self.non_finite += 1;
            return;
        }
        self.pos_max_abs = v.pos.iter().fold(self.pos_max_abs, |m, x| m.max(x.abs()));
        self.uv_max_abs = v.uv.iter().fold(self.uv_max_abs, |m, x| m.max(x.abs()));
        for c in v.color {
            self.color_min = self.color_min.min(c);
            self.color_max = self.color_max.max(c);
        }
        self.normal_xyz_max_abs = v.normal[..3].iter().fold(self.normal_xyz_max_abs, |m, x| m.max(x.abs()));
        self.normal_w_min = self.normal_w_min.min(v.normal[3]);
        self.normal_w_max = self.normal_w_max.max(v.normal[3]);
        if v.cell.iter().any(|&x| x != 0.0) {
            self.cell_nonzero += 1;
        }
    }

    /// What would fit a smaller layout: f16 UVs only when |uv| <= 1 (a larger tiled UV loses
    /// texel accuracy), unorm8 colour for 0..=1, snorm8 normal for -1..=1 including w.
    /// Positions stay f32. `cell` costs 16 bytes only if any vertex uses it, so analyse cell
    /// meshes separately from the rest.
    pub fn plan_packing(&self) -> PackPlan {
        let uv_f16 = self.uv_max_abs <= 1.0;
        let color_unorm8 = self.color_min >= 0.0 && self.color_max <= 1.0;
        let normal_snorm8 = self.normal_xyz_max_abs <= 1.001 && self.normal_w_min >= -1.0 && self.normal_w_max <= 1.0;
        let cell = self.cell_nonzero > 0;
        let bytes = 12 + if uv_f16 { 4 } else { 8 } + if color_unorm8 { 4 } else { 16 } + if normal_snorm8 { 4 } else { 16 } + if cell { 16 } else { 0 };
        PackPlan { uv_f16, color_unorm8, normal_snorm8, cell, bytes }
    }

    pub fn summary(&self) -> String {
        let p = self.plan_packing();
        format!("vertex ranges: {} vertices ({} non-finite), pos |max| {:.1}, uv |max| {:.2}, color {:.2}..{:.2}, normal xyz |max| {:.3}, normal.w {:.3}..{:.3}, cell used by {}; packable to {} bytes (uv f16 {}, color unorm8 {}, normal snorm8 {}) vs 68", self.count, self.non_finite, self.pos_max_abs, self.uv_max_abs, self.color_min, self.color_max, self.normal_xyz_max_abs, self.normal_w_min, self.normal_w_max, self.cell_nonzero, p.bytes, p.uv_f16, p.color_unorm8, p.normal_snorm8)
    }
}
pub fn analyze(vertices: impl IntoIterator<Item = VertexRef>) -> VertexStats {
    let mut s = VertexStats::default();
    for v in vertices {
        s.add(&v);
    }
    s
}
#[cfg(test)]
mod tests {
    use super::*;
    fn v(color: f32, uv: f32, nw: f32) -> VertexRef {
        VertexRef { pos: [1.0, 2.0, -3.0], uv: [uv, 0.5], color: [color; 4], cell: [0.0; 4], normal: [0.0, 1.0, 0.0, nw] }
    }
    #[test]
    fn simple_data_packs_to_the_minimum() {
        let s = analyze([v(0.5, 0.25, 0.0), v(1.0, 1.0, 1.0)]);
        let p = s.plan_packing();
        assert_eq!(p, PackPlan { uv_f16: true, color_unorm8: true, normal_snorm8: true, cell: false, bytes: 24 });
        assert!((s.pos_max_abs - 3.0).abs() < 1e-6);
    }
    #[test]
    fn out_of_range_attributes_stay_wide() {
        let p = analyze([v(2.0, 8.0, 5.0)]).plan_packing();
        assert_eq!((p.uv_f16, p.color_unorm8, p.normal_snorm8, p.bytes), (false, false, false, 12 + 8 + 16 + 16));
    }
    #[test]
    fn cell_and_non_finite_are_counted() {
        let mut c = v(0.5, 0.5, 0.0);
        c.cell = [0.0, 0.0, 0.0, 1.0];
        let mut bad = v(0.5, 0.5, 0.0);
        bad.pos[0] = f32::NAN;
        let s = analyze([c, bad]);
        assert_eq!((s.count, s.non_finite, s.cell_nonzero), (2, 1, 1));
        assert!(s.plan_packing().cell);
        assert!(s.summary().contains("1 non-finite"));
    }
    #[test]
    fn an_empty_set_is_fully_packable() {
        assert_eq!(analyze([]).plan_packing().bytes, 24);
    }
}

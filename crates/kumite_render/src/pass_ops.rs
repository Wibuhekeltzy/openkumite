//! Attachment load/store ops for render passes.
//! (Round 14, from Claude's code reply #4: a pass should Store an attachment only when a later
//! pass reads it, and Load it only when it needs the previous contents — anything else is
//! tile memory written for nothing, and on a tile-based GPU like the Mali-G57 the bandwidth
//! shows up. The names say what is safe to use; use them in a pass's descriptor rather
//! than spelling out Load/Store, so the intent is visible.)
use wgpu::{Color, LoadOp, Operations, StoreOp};

pub fn clear_depth_discard() -> Operations<f32> {
    Operations { load: LoadOp::Clear(1.0), store: StoreOp::Discard }
}
pub fn clear_depth_store() -> Operations<f32> {
    Operations { load: LoadOp::Clear(1.0), store: StoreOp::Store }
}
pub fn clear_color_store(c: Color) -> Operations<Color> {
    Operations { load: LoadOp::Clear(c), store: StoreOp::Store }
}
pub fn clear_color_discard(c: Color) -> Operations<Color> {
    Operations { load: LoadOp::Clear(c), store: StoreOp::Discard }
}
pub fn load_depth_discard() -> Operations<f32> {
    Operations { load: LoadOp::Load, store: StoreOp::Discard }
}
pub fn load_color_discard() -> Operations<Color> {
    Operations { load: LoadOp::Load, store: StoreOp::Discard }
}
pub fn load_color_store() -> Operations<Color> {
    Operations { load: LoadOp::Load, store: StoreOp::Store }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers_spell_the_intent() {
        let c = clear_color_discard(Color::BLACK);
        assert!(matches!(c.load, LoadOp::Clear(_)));
        assert_eq!(c.store, StoreOp::Discard);
        if let LoadOp::Clear(clear) = c.load {
            assert_eq!(clear, Color::BLACK);
        } else {
            panic!("expected a Clear load");
        }
        assert_eq!(clear_depth_discard().store, StoreOp::Discard);
        assert_eq!(clear_depth_store().store, StoreOp::Store);
        assert_eq!(load_depth_discard().load, LoadOp::Load);
        assert_eq!(clear_color_store(Color::BLACK).store, StoreOp::Store);
    }
}

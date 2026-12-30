use super::{Bounds, ContentMask, Corners, Point, PrimitiveBatch, ScaledPixels, Scene};
use crate::{GlassMaterial, Pixels};
use std::rc::Rc;

/// Additional rounded boxes at the same paint point. The first member uses
/// the normal lens fields. An empty box ends the list. Share this immutable
/// payload on replay, without growing every non-glass paint operation.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassFusion {
    pub distance: ScaledPixels,
    pub companions: [GlassMember; crate::glass::MAX_GLASS_MEMBERS - 1],
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassMember {
    pub bounds: Bounds<ScaledPixels>,
    pub radius: ScaledPixels,
    pub contact: Point<ScaledPixels>,
    pub pressure: f32,
    pub highlight: f32,
    // The spring can change these four properties independently of the
    // group's tint, dispersion, light direction and rim.
    pub depth: Pixels,
    pub frost: Pixels,
    pub refraction: f32,
    pub specular: f32,
}

/// A backdrop read in layer order. Cached paint keeps the material and
/// geometry; replay resolves the split against this frame's primitives.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct ExperimentalGlass {
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub fusion: Option<Rc<GlassFusion>>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub opacity: f32,
    pub scale_factor: f32,
    pub material: GlassMaterial,
    pub contact: Point<ScaledPixels>,
    pub highlight: f32,
    pub pressure: f32,
    /// Only quads in the frame-global prefix `0..quad_count` may participate
    /// in the opaque prepass before this backdrop is captured.
    pub quad_count: usize,
}

impl ExperimentalGlass {
    /// Conservative visible footprints, before merging overlaps or padding
    /// the backdrop capture. At most four weights contribute to the length
    /// in the shader, so at least one must reach half the field radius.
    /// Expand before clipping: a bridge can be visible without either box.
    pub fn visible_regions(&self) -> impl Iterator<Item = Bounds<ScaledPixels>> + '_ {
        let pad = self.fusion.as_ref().map_or(ScaledPixels(0.), |group| {
            group.distance * 0.5 + ScaledPixels(1.)
        });
        std::iter::once(self.bounds)
            .chain(
                self.fusion
                    .iter()
                    .flat_map(|group| group.companions.iter().map(|s| s.bounds)),
            )
            .take_while(|bounds| !bounds.is_empty())
            .map(move |bounds| bounds.dilate(pad).intersect(&self.content_mask.bounds))
            .filter(|region| !region.is_empty())
    }
}

impl Scene {
    pub(crate) fn insert_experimental_glass(&mut self, glass: ExperimentalGlass) {
        if let Some(&index) = self.layer_stack.last() {
            // Split only the current layer. Its parts stay below all children,
            // including children already painted, and above later ancestor paint.
            let layer = &mut self.layers[index];
            let before = std::mem::take(&mut layer.current);
            layer.before_glass.push((before, glass));
        } else {
            self.apply_glass_barrier(glass);
        }
    }

    pub(super) fn apply_glass_barrier(&mut self, mut glass: ExperimentalGlass) {
        // A lens can sample outside its bounds. Restart overlap tracking past
        // the whole prefix so even disjoint draws cannot cross this boundary.
        let previous = self.glass_orders.last().copied().unwrap_or(0);
        self.glass_orders
            .push(previous + self.primitive_bounds.max_order());
        self.primitive_bounds.clear();
        glass.quad_count = self.quads.len();
        self.glass.push(glass);
    }

    /// Backdrop reads in the order they must be composited.
    #[doc(hidden)]
    pub fn experimental_glass(&self) -> &[ExperimentalGlass] {
        &self.glass
    }

    /// Returns frame-global batches between backdrop reads. Segment 0 precedes
    /// the first lens; segment `i + 1` follows lens `i` and ends at the next
    /// lens or frame end. Adjacent lenses have an empty segment between them.
    #[doc(hidden)]
    pub fn batches_for_glass_segment(
        &self,
        index: usize,
    ) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        let (before, after) = self.glass_orders.split_at(index);
        self.batches_between(before.last().copied(), after.first().copied())
    }
}

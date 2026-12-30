use super::{GlassMaterial, GlassPaint, SUPPORTED, clamped};
use crate::{
    App, Bounds, Canvas, Corners, ElementId, GlassFusion, GlassMember, IntoElement, Pixels, Point,
    Styled, Window, canvas, fill, px,
};

/// A rounded box in the local coordinates of a [`glass_group`].
#[derive(Clone, Debug)]
pub struct GlassShape {
    bounds: Bounds<Pixels>,
    radius: Pixels,
    response: Option<(ElementId, GlassInput)>,
}

/// Visual feedback supplied by the control above a [`GlassShape`]. The lens
/// never inserts a hitbox, handles activation or takes focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassInput {
    /// At rest.
    #[default]
    Idle,
    /// Track the pointer.
    Hovered,
    /// The pointer is down or dragging.
    Pressed,
    /// A keyboard press, centered on the control.
    Keyboard,
}

impl GlassShape {
    /// Empty or non-finite bounds are skipped. The radius is clamped to fit.
    pub fn new(bounds: Bounds<Pixels>, radius: Pixels) -> Self {
        Self {
            bounds,
            radius,
            response: None,
        }
    }

    /// Drive this shape's spring with the state of a foreground control.
    /// Supply a stable, distinct ID even at rest. Requires an interactive
    /// material and a stable [`GlassGroup::id`].
    pub fn respond(mut self, id: impl Into<ElementId>, input: GlassInput) -> Self {
        self.response = Some((id.into(), input));
        self
    }
}

/// Paints up to four rounded shapes as one lens behind subsequent siblings.
/// This absolute, parent-sized element has no input or layout of its own.
/// Use the same local bounds to position the controls. Unlike stacking
/// `.material()` backgrounds, all shapes read the same backdrop exactly once.
/// Without renderer support each shape paints the material's fallback color.
///
/// ```
/// use gpui::{Bounds, GlassShape, div, glass_group, liquid_glass, point, prelude::*, px, size};
/// let buttons = [20., 96.].map(|x| Bounds::new(point(px(x), px(0.)), size(px(64.), px(64.))));
/// let row = div().relative().size(px(180.))
///     .child(glass_group(liquid_glass().clear(), buttons.map(|b| GlassShape::new(b, px(32.))))
///         .fusion_distance(px(24.)))
///     .children(buttons.map(|b| div().absolute().left(b.left()).size(b.size.width)));
/// ```
pub fn glass_group<const N: usize>(
    material: GlassMaterial,
    shapes: [GlassShape; N],
) -> GlassGroup<N> {
    const {
        assert!(
            N <= super::MAX_GLASS_MEMBERS,
            "a glass group supports at most four shapes"
        )
    };
    GlassGroup {
        id: None,
        material,
        shapes,
        distance: super::DEFAULT_FUSION_DISTANCE,
    }
}

/// An explicit compound glass background. See [`glass_group`].
#[must_use]
pub struct GlassGroup<const N: usize> {
    id: Option<ElementId>,
    material: GlassMaterial,
    shapes: [GlassShape; N],
    distance: Pixels,
}

impl<const N: usize> GlassGroup<N> {
    /// Scopes the shapes' spring states. As with a styled element, omitting
    /// the ID gives a static background with no input feedback.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Reach of the attraction between shapes (0–64 logical pixels, default
    /// 20). Two faces join at about 59% of this gap. Zero disables bridging
    /// but overlapping shapes still receive only one coat of glass.
    pub fn fusion_distance(mut self, distance: Pixels) -> Self {
        self.distance = clamped(distance, 64);
        self
    }

    fn paint(self, origin: Point<Pixels>, window: &mut Window, cx: &App) {
        let material = self.material.normalized();
        let scale = window.scale_factor();
        let mut fusion = GlassFusion {
            distance: self.distance.scale(scale),
            companions: Default::default(),
        };
        let mut first = None;
        let mut companions = fusion.companions.iter_mut();
        for GlassShape {
            bounds,
            radius,
            response,
        } in self.shapes
        {
            let bounds = bounds + origin;
            if bounds.is_empty()
                || ![bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
                    .into_iter()
                    .all(|v| v.scale(scale).0.is_finite())
            {
                continue;
            }
            let radius = px(f32::from(radius).max(0.));
            if !SUPPORTED {
                let radii = Corners::all(radius).clamp_radii_for_quad_size(bounds.size);
                window.paint_quad(fill(bounds, material.fallback).corner_radii(radii));
                continue;
            }
            let paint = if let (Some(group), Some(_), Some((id, input))) =
                (&self.id, material.interaction, response)
            {
                window.with_element_namespace(group.clone(), |window| {
                    window.with_global_id(id, |id, window| {
                        GlassPaint::for_control(material, id, bounds, input, window, cx)
                    })
                })
            } else {
                GlassPaint::resting(bounds, material)
            };
            let bounds = paint.bounds;
            let radius = radius.min(bounds.size.width.min(bounds.size.height) * 0.5);
            if first.is_none() {
                first = Some((paint, radius));
            } else {
                *companions.next().expect("at most four shapes") =
                    GlassMember::new(&paint, radius, scale);
            }
        }
        if let Some((mut surface, radius)) = first {
            surface.fusion =
                (!fusion.companions[0].bounds.is_empty()).then(|| std::rc::Rc::new(fusion));
            window.paint_glass(surface, Corners::all(radius));
        }
    }
}

impl GlassMember {
    pub(super) fn new(paint: &GlassPaint, radius: Pixels, scale: f32) -> Self {
        Self {
            bounds: paint.bounds.scale(scale),
            radius: radius.scale(scale),
            contact: paint.contact.scale(scale),
            pressure: paint.pressure,
            highlight: paint.highlight,
            depth: paint.material.depth,
            frost: paint.material.frost,
            refraction: paint.material.refraction,
            specular: paint.material.specular,
        }
    }
}

impl<const N: usize> IntoElement for GlassGroup<N> {
    type Element = Canvas<()>;

    fn into_element(self) -> Self::Element {
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| self.paint(bounds.origin, window, cx),
        )
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .size_full()
    }
}

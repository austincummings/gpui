use super::{DEFAULT_FUSION_DISTANCE, GlassPaint, MAX_GLASS_MEMBERS, clamped};
use crate::{
    AnyElement, App, Corners, Display, Div, GlassFusion, GlassMember, Pixels, Stateful, Style,
    Visibility, Window, div, px,
};
use smallvec::SmallVec;
use std::rc::Rc;

/// A normal [`Div`] that joins the glass backgrounds of adjacent controls.
/// Layout, input, focus, and foreground content still belong to each child.
///
/// ```
/// use gpui::{div, glass_container, liquid_glass, prelude::*, px};
/// let control = |label: &'static str| div().id(label).size(px(64.)).rounded_full()
///     .material(liquid_glass().clear().interactive()).child(label);
/// let row = glass_container().fusion_distance(px(24.)).flex().gap(px(8.))
///     .child(control("−")).child(control("+"));
/// ```
///
/// Up to four adjacent direct children can share one backdrop. A non-glass
/// element, incompatible material, child opacity, or shadow starts a new
/// run. Apply opacity to the container to fade the whole surface together.
#[track_caller]
pub fn glass_container() -> Div {
    div().fusion_distance(DEFAULT_FUSION_DISTANCE)
}

impl Div {
    /// Enables automatic fusion of child backgrounds. The attraction reaches
    /// this many logical pixels (0–64); at zero only overlapping boxes join.
    pub fn fusion_distance(mut self, distance: Pixels) -> Self {
        self.fusion_distance = Some(clamped(distance, 64));
        self
    }
}

impl Stateful<Div> {
    /// See [`Div::fusion_distance`].
    pub fn fusion_distance(mut self, distance: Pixels) -> Self {
        self.element = self.element.fusion_distance(distance);
        self
    }
}

/// Frame-local, never stored in a view's replay data. A child consumes this
/// in normal paint, so style resolution and the spring step run only once.
pub(crate) struct PreparedGlass {
    pub style: Style,
    pub paint: Option<GlassPaint>,
}

struct Member<'a> {
    style: &'a mut Style,
    paint: &'a mut GlassPaint,
    radius: Pixels,
}

impl PreparedGlass {
    fn member(&mut self, rem_size: Pixels) -> Option<Member<'_>> {
        let paint = self.paint.as_mut()?;
        if self.style.display == Display::None
            || self.style.visibility == Visibility::Hidden
            || paint.bounds.is_empty()
            || self.style.opacity.is_some()
            || !self.style.box_shadow.is_empty()
        {
            return None;
        }
        let radii = self
            .style
            .corner_radii
            .to_pixels(rem_size)
            .clamp_radii_for_quad_size(paint.bounds.size);
        // The compound primitive represents each member with one radius.
        // Never silently round an asymmetric control to a different shape.
        if radii != Corners::all(radii.top_left) {
            return None;
        }
        Some(Member {
            style: &mut self.style,
            paint,
            radius: radii.top_left,
        })
    }
}

impl Member<'_> {
    fn compatible(&self, other: &Self) -> bool {
        // See GlassMember: depth, frost, refraction, specular and contact
        // are per-shape. Never let the first lens override shared settings.
        let a = self.paint.material;
        let b = other.paint.material;
        let left = a.interaction.unwrap_or_default();
        let right = b.interaction.unwrap_or_default();
        a.tint == b.tint
            && a.dispersion == b.dispersion
            && a.rim == b.rim
            && left.light_rotation == right.light_rotation
            && left.debug == right.debug
            && left.press_depth == right.press_depth
    }

    fn reaches(&self, other: &Self, distance: Pixels) -> bool {
        // A rounded rectangle is its inset box expanded by its radius.
        // Comparing outer AABBs alone joins diagonally separated circles.
        let a = self.paint.bounds.inset(self.radius);
        let b = other.paint.bounds.inset(other.radius);
        let dx = (a.left() - b.right()).max(b.left() - a.right());
        let dy = (a.top() - b.bottom()).max(b.top() - a.bottom());
        let reach = self.radius + other.radius + distance;
        if dx <= px(0.) || dy <= px(0.) {
            dx.max(dy) < reach
        } else {
            f32::from(dx).hypot(dy.into()) < f32::from(reach)
        }
    }
}

type Run<'a> = SmallVec<[Member<'a>; MAX_GLASS_MEMBERS]>;

/// Resolve actual prepaint bounds and current hitboxes after the window's
/// hit test, before *any* child paints. Do not move already-recorded paint
/// across a barrier. Each run submits one immutable lens at its first fill.
pub(crate) fn prepare_children<'a>(
    children: impl Iterator<Item = &'a mut AnyElement>,
    distance: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let mut run = Run::new();
    let scale = window.scale_factor();
    let rem_size = window.rem_size();
    // Shared tint, rim and dispersion springs must sample the same instant.
    // Even microseconds of skew would split a group during a preset change.
    let now = cx.background_executor().now();
    for child in children {
        let next = child
            .prepare_glass(now, window, cx)
            .and_then(|p| p.member(rem_size));
        if let Some(first) = run.first()
            && !next.as_ref().is_some_and(|member| first.compatible(member))
        {
            finish_run(&mut run, distance, scale);
        }
        if let Some(next) = next {
            run.push(next);
            if run.len() == MAX_GLASS_MEMBERS {
                join_prefix(&mut run, distance, scale);
            }
        }
    }
    finish_run(&mut run, distance, scale);
}

fn finish_run(run: &mut Run<'_>, distance: Pixels, scale: f32) {
    while !run.is_empty() {
        join_prefix(run, distance, scale);
    }
}

// A later child can connect two earlier ones. Check at most four shapes,
// keeping a disconnected sibling at its own place in the paint order.
fn connected(members: &[Member<'_>], distance: Pixels) -> bool {
    let mut reached = [false; MAX_GLASS_MEMBERS];
    reached[0] = true;
    for _ in 1..members.len() {
        let Some(index) = members.iter().enumerate().position(|(i, next)| {
            !reached[i]
                && members
                    .iter()
                    .enumerate()
                    .any(|(j, member)| reached[j] && member.reaches(next, distance))
        }) else {
            return false;
        };
        reached[index] = true;
    }
    true
}

fn join_prefix(run: &mut Run<'_>, distance: Pixels, scale: f32) {
    let count = (2..=run.len())
        .rev()
        .find(|&n| connected(&run[..n], distance))
        .unwrap_or(1);
    if count > 1 {
        let (first, rest) = run[..count].split_first_mut().unwrap();
        let mut fusion = GlassFusion {
            distance: distance.scale(scale),
            companions: Default::default(),
        };
        for (slot, child) in fusion.companions.iter_mut().zip(rest) {
            *slot = GlassMember::new(child.paint, child.radius, scale);
            // Keep the resolved interaction, border, children and hitbox;
            // only the fill is already accounted for by the first lens.
            child.style.background = None;
        }
        first.paint.fusion = Some(Rc::new(fusion));
    }
    run.drain(..count);
}

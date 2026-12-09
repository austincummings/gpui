//! Live Wayland subsurfaces hosted beneath a GPUI window.

use super::client::{Globals, WaylandClientStatePtr};
use anyhow::{Context as _, Result};
use gpui::{
    App, Bounds, Hitbox, HitboxBehavior, NativeView, NativeViewId, Pixels, Scene, Size, Window,
    point, px,
};
use gpui_util::collections::FxHashMap;
use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use wayland_backend::client::ObjectId;
use wayland_client::{
    Dispatch, Proxy, delegate_noop,
    globals::GlobalList,
    protocol::{wl_pointer, wl_subcompositor, wl_subsurface, wl_surface},
};
use wayland_protocols::wp::viewporter::client::wp_viewport;

/// Geometry in logical pixels. `visible` is relative to the full view, not the window.
/// The host maps that crop onto `surface_size` integer surface coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub size: Size<Pixels>,
    pub visible: Bounds<Pixels>,
    pub surface_size: Size<i32>,
    pub scale_factor: f32,
}

/// The producer owns its content, buffers, and frame timing. GPUI owns the surface's
/// role, viewport destination, placement and input region. Do not destroy the surface.
pub trait WaylandView {
    /// Stage content for this crop before returning. A layout change is synchronized
    /// with the parent presentation. Between changes the producer may attach, damage
    /// and commit new frames without asking GPUI to redraw. Stop presenting for `None`.
    /// Called on the window thread during presentation; do not re-enter the GPUI window.
    fn layout(&self, layout: Option<Layout>);

    /// Events are in the cropped surface's local coordinates. Only pointer input
    /// is bridged; this integration does not provide keyboard, IME or accessibility.
    fn pointer(&self, _pointer: &wl_pointer::WlPointer, _event: &wl_pointer::Event) {}
}

type Factory = Box<dyn FnOnce(&wl_surface::WlSurface, &GlobalList) -> Result<Rc<dyn WaylandView>>>;
pub(super) struct Request(pub Factory);

/// Creates a child on this window's Wayland connection. The factory can clone the
/// supplied surface to produce frames. Do not map it until the first visible layout.
/// Bind producer-specific protocols against the supplied registry on that same connection.
pub fn attach(
    window: &mut Window,
    cx: &mut App,
    create: impl 'static + FnOnce(&wl_surface::WlSurface, &GlobalList) -> Result<Rc<dyn WaylandView>>,
) -> Result<NativeView> {
    NativeView::from_platform_request(Box::new(Request(Box::new(create))), window, cx)
}

#[derive(Clone)]
pub(super) struct Target {
    pub window: ObjectId,
    pub id: NativeViewId,
}
delegate_noop!(WaylandClientStatePtr: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(WaylandClientStatePtr: ignore wl_subsurface::WlSubsurface);

impl Dispatch<wl_surface::WlSurface, Target> for WaylandClientStatePtr {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &Target,
        _: &wayland_client::Connection,
        _: &wayland_client::QueueHandle<Self>,
    ) {
    }
}

struct Child {
    surface: wl_surface::WlSurface,
    role: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
    producer: Rc<dyn WaylandView>,
    placement: Cell<Option<(Bounds<i32>, Layout)>>,
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.placement.get().is_some() {
            self.producer.layout(None);
        }
        self.viewport.destroy();
        self.role.destroy();
        self.surface.destroy();
    }
}

type Children = RefCell<FxHashMap<NativeViewId, Rc<Child>>>;
struct Attachment(Weak<Children>, NativeViewId);
impl Drop for Attachment {
    fn drop(&mut self) {
        if let Some(children) = self.0.upgrade() {
            // Run the producer's teardown outside the registry borrow.
            let child = children.borrow_mut().remove(&self.1);
            drop(child);
        }
    }
}

/// Keep affected children alive and synchronized until the parent commit.
/// A producer's layout callback can release its last `NativeView` handle.
#[derive(Default)]
pub(super) struct SynchronizedChildren(Vec<Rc<Child>>);

impl SynchronizedChildren {
    fn include(&mut self, child: &Rc<Child>) {
        if !self.0.iter().any(|other| Rc::ptr_eq(other, child)) {
            child.role.set_sync();
            self.0.push(child.clone());
        }
    }

    fn commit(&self) {
        for child in &self.0 {
            child.surface.commit();
        }
    }

    pub fn resume(self) {
        for child in self.0 {
            child.role.set_desync();
        }
    }
}

#[derive(Default)]
pub(super) struct Host {
    children: Rc<Children>,
    stacking: Vec<NativeViewId>,
    holes: Vec<(NativeViewId, Bounds<i32>)>,
    base_input: Option<Vec<Bounds<i32>>>,
    input_size: Option<Size<Pixels>>,
}

impl Host {
    pub fn attach(
        &self,
        id: NativeViewId,
        Request(create): Request,
        globals: &Globals,
        parent: &wl_surface::WlSurface,
    ) -> Result<Box<dyn Any>> {
        let subcompositor = globals
            .subcompositor
            .as_ref()
            .context("missing wl_subcompositor")?;
        let viewporter = globals
            .viewporter
            .as_ref()
            .context("missing wp_viewporter")?;
        let surface = globals.compositor.create_surface(
            &globals.qh,
            Target {
                window: parent.id(),
                id,
            },
        );
        let producer = match create(&surface, &globals.registry) {
            Ok(producer) => producer,
            Err(error) => {
                surface.destroy();
                return Err(error);
            }
        };
        let role = subcompositor.get_subsurface(&surface, parent, &globals.qh, ());
        let viewport = viewporter.get_viewport(&surface, &globals.qh, ());
        self.children.borrow_mut().insert(
            id,
            Rc::new(Child {
                surface,
                role,
                viewport,
                producer,
                placement: Cell::new(None),
            }),
        );
        Ok(Box::new(Attachment(Rc::downgrade(&self.children), id)))
    }

    pub fn close(&self) {
        drop(self.children.take());
    }

    pub fn producer(&self, id: NativeViewId) -> Option<Rc<dyn WaylandView>> {
        self.children
            .borrow()
            .get(&id)
            .map(|child| child.producer.clone())
    }

    pub fn showing(&self) -> bool {
        !self.stacking.is_empty()
    }

    pub fn stage(
        &mut self,
        globals: &Globals,
        parent: &wl_surface::WlSurface,
        scene: &Scene,
        hitboxes: &[Hitbox],
        scale: f32,
        size: Size<Pixels>,
    ) -> SynchronizedChildren {
        let mut synchronized = SynchronizedChildren::default();
        if scene.native_views.is_empty() && !self.showing() {
            return synchronized;
        }
        let mut stacking = Vec::new();
        let mut views = FxHashMap::default();
        let mut moved = false;
        for view in &scene.native_views {
            let Some(child) = self.children.borrow().get(&view.id).cloned() else {
                continue;
            };
            let logical = |value: gpui::ScaledPixels| px(value.0 / scale);
            let full = view.bounds.map(logical);
            let clip = view
                .bounds
                .intersect(&view.content_mask.bounds)
                .map(logical)
                .intersect(&Bounds::new(Default::default(), size));
            let Some((destination, layout)) = placement(full, clip, scale) else {
                continue;
            };
            views.insert(view.hitbox_id, (view.id, destination));
            stacking.push(view.id);
            let previous = child.placement.replace(Some((destination, layout)));
            if previous != Some((destination, layout)) {
                moved = true;
                child
                    .role
                    .set_position(destination.origin.x, destination.origin.y);
                if previous.map(|(_, layout)| layout) != Some(layout) {
                    synchronized.include(&child);
                    child
                        .viewport
                        .set_destination(destination.size.width, destination.size.height);
                    child.producer.layout(Some(layout));
                }
            }
        }
        for id in &self.stacking {
            if !stacking.contains(id) {
                let Some(child) = self.children.borrow().get(id).cloned() else {
                    continue;
                };
                synchronized.include(&child);
                child.placement.set(None);
                child.producer.layout(None);
                child.surface.attach(None, 0, 0);
            }
        }
        if self.stacking != stacking {
            // Walk front-to-back: each child is below the previous one, including
            // the frontmost child which must be below the GPUI surface itself.
            let mut above = parent;
            let children = self.children.borrow();
            for child in stacking.iter().rev().filter_map(|id| children.get(id)) {
                child.role.place_below(above);
                above = &child.surface;
            }
            self.stacking = stacking;
            moved = true;
        }
        let holes = input_holes(&views, hitboxes);
        if moved || self.holes != holes || self.input_size != Some(size) {
            self.holes = holes;
            self.input_size = Some(size);
            self.apply_input(globals, parent, size, &mut synchronized);
        }
        synchronized.commit();
        synchronized
    }

    pub fn set_input_region(
        &mut self,
        globals: &Globals,
        parent: &wl_surface::WlSurface,
        size: Size<Pixels>,
        base: Option<&[Bounds<Pixels>]>,
    ) {
        self.base_input =
            base.map(|rects| rects.iter().map(|rect| rect.map(|v| v.to_i32())).collect());
        let mut synchronized = SynchronizedChildren::default();
        self.apply_input(globals, parent, size, &mut synchronized);
        synchronized.commit();
        parent.commit();
        synchronized.resume();
    }

    fn apply_input(
        &self,
        globals: &Globals,
        parent: &wl_surface::WlSurface,
        size: Size<Pixels>,
        synchronized: &mut SynchronizedChildren,
    ) {
        let window = enclosing_rect(Bounds::new(Default::default(), size));
        let base = self
            .base_input
            .as_deref()
            .unwrap_or(std::slice::from_ref(&window));
        let add = |region: &wayland_client::protocol::wl_region::WlRegion, rect: Bounds<i32>| {
            if !rect.is_empty() {
                region.add(
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                );
            }
        };
        if self.base_input.is_none() && self.holes.is_empty() {
            parent.set_input_region(None);
        } else {
            let region = globals.compositor.create_region(&globals.qh, ());
            for rect in base {
                add(&region, *rect);
            }
            for (_, rect) in &self.holes {
                region.subtract(
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                );
            }
            parent.set_input_region(Some(&region));
            region.destroy();
        }
        for (id, child) in self.children.borrow().iter() {
            let Some((dest, _)) = child.placement.get() else {
                continue;
            };
            let region = globals.compositor.create_region(&globals.qh, ());
            for (_, rect) in self.holes.iter().filter(|(owner, _)| owner == id) {
                for base_rect in base {
                    let mut local = rect.intersect(base_rect);
                    local.origin -= dest.origin;
                    add(&region, local);
                }
            }
            synchronized.include(child);
            child.surface.set_input_region(Some(&region));
            region.destroy();
        }
    }
}

fn enclosing_rect(bounds: Bounds<Pixels>) -> Bounds<i32> {
    Bounds::from_corners(
        bounds.origin.map(|v| v.floor().to_i32()),
        bounds.bottom_right().map(|v| v.ceil().to_i32()),
    )
}

fn placement(
    full: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    scale_factor: f32,
) -> Option<(Bounds<i32>, Layout)> {
    if clip.is_empty() || full.is_empty() {
        return None;
    }
    let destination = enclosing_rect(clip);
    let mut visible = destination.map(|v| px(v as f32)).intersect(&full);
    visible.origin -= full.origin;
    Some((
        destination,
        Layout {
            size: full.size,
            visible,
            surface_size: destination.size,
            scale_factor,
        },
    ))
}

// Replay the frame's blocking hitboxes back-to-front. Painting alone never takes
// pointer input. Each rectangle in the result belongs to exactly one child.
fn input_holes(
    views: &FxHashMap<gpui::HitboxId, (NativeViewId, Bounds<i32>)>,
    hitboxes: &[Hitbox],
) -> Vec<(NativeViewId, Bounds<i32>)> {
    if views.is_empty() {
        return Vec::new();
    }
    exposed_regions(hitboxes.iter().filter_map(|hitbox| {
        let owner = views.get(&hitbox.id);
        if owner.is_none() && hitbox.behavior == HitboxBehavior::Normal {
            return None;
        }
        let bounds = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
        if bounds.is_empty() {
            return None;
        }
        let bounds = enclosing_rect(bounds);
        Some((bounds, owner.copied()))
    }))
}

fn exposed_regions(
    blockers: impl Iterator<Item = (Bounds<i32>, Option<(NativeViewId, Bounds<i32>)>)>,
) -> Vec<(NativeViewId, Bounds<i32>)> {
    let mut holes = Vec::new();
    let mut scratch = Vec::new();
    for (bounds, owner) in blockers {
        for (id, rect) in holes.drain(..) {
            subtract(rect, bounds, |part| scratch.push((id, part)));
        }
        std::mem::swap(&mut holes, &mut scratch);
        if let Some((id, dest)) = owner {
            let rect = bounds.intersect(&dest);
            if !rect.is_empty() {
                holes.push((id, rect));
            }
        }
    }
    holes
}

fn subtract(rect: Bounds<i32>, cover: Bounds<i32>, mut keep: impl FnMut(Bounds<i32>)) {
    let overlap = rect.intersect(&cover);
    if overlap.is_empty() {
        keep(rect);
        return;
    }
    for part in [
        Bounds::from_corners(rect.origin, point(rect.right(), overlap.top())),
        Bounds::from_corners(point(rect.left(), overlap.bottom()), rect.bottom_right()),
        Bounds::from_corners(
            point(rect.left(), overlap.top()),
            point(overlap.left(), overlap.bottom()),
        ),
        Bounds::from_corners(
            point(overlap.right(), overlap.top()),
            point(rect.right(), overlap.bottom()),
        ),
    ] {
        if !part.is_empty() {
            keep(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn crop_is_child_local_and_covers_the_fractional_hole() {
        let full = Bounds::new(point(px(10.4), px(-32.)), size(px(640.), px(640.)));
        let clip = Bounds::new(point(px(10.4), px(0.)), size(px(640.), px(200.)));
        let (dest, layout) = placement(full, clip, 1.25).expect("visible child");
        assert_eq!(dest, Bounds::new(point(10, 0), size(641, 200)));
        assert_eq!(
            layout.visible,
            Bounds::new(point(px(0.), px(32.)), size(px(640.), px(200.)))
        );
        assert_eq!(layout.surface_size, dest.size);
        assert_eq!(placement(full, Bounds::default(), 1.), None);
    }

    #[test]
    fn later_children_and_host_overlays_win_only_their_covered_pixels() {
        let child_a = NativeViewId::for_test(0);
        let child_b = NativeViewId::for_test(1);
        let first = Bounds::new(point(0, 0), size(10, 10));
        let second = Bounds::new(point(5, 2), size(10, 10));
        let overlay = Bounds::new(point(2, 4), size(10, 3));
        let holes = exposed_regions(
            [
                (first, Some((child_a, first))),
                (second, Some((child_b, second))),
                (overlay, None),
            ]
            .into_iter(),
        );
        for y in 0..13 {
            for x in 0..16 {
                let inside = |rect: Bounds<i32>| {
                    x >= rect.left() && x < rect.right() && y >= rect.top() && y < rect.bottom()
                };
                let expected = if inside(overlay) {
                    None
                } else if inside(second) {
                    Some(child_b)
                } else if inside(first) {
                    Some(child_a)
                } else {
                    None
                };
                let mut owners = holes.iter().filter(|(_, rect)| inside(*rect));
                assert_eq!(owners.next().map(|(id, _)| *id), expected, "at {x},{y}");
                assert!(owners.next().is_none());
            }
        }
    }
}

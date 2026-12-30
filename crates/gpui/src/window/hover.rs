//! Keeps `hover` and `group_hover` styles in step with what is under the pointer.
//!
//! Hit testing needs a finished layout, but hover styles can change the layout. So layout applies
//! the answer that the last hit test left in [`LaidOutHover`], and paint applies the current one.
//! Paint also records each answer as a [`PaintedHover`]. Whenever hovering may have changed, the
//! window checks these records in one place and redraws the views that no longer match.

use super::Window;
use crate::{App, EntityId, StyleRefinement, elements::GroupHitbox};
use gpui_util::collections::FxHashSet;
use std::{cell::Cell, rc::Rc};

/// How often a [`LaidOutHover`] can change during one [`HoverRound`].
///
/// A row that scrolls past a resting pointer needs two changes, on and off again. If other rows
/// keep changing in each frame, no new round starts between them. A hover style that moves its
/// element from under the pointer also gets two: on when the pointer arrives, and off when the
/// element has moved. Then the element is back under the pointer, and a third change would repeat
/// the cycle, so it stays laid out without hover.
const MAX_LAID_OUT_HOVER_CHANGES: u8 = 2;

/// Whether layout applies an element's `hover` or `group_hover` style. Kept across frames in the
/// element's state, so elements without an ID never lay out these styles.
#[derive(Clone, Copy, Default)]
pub(crate) struct LaidOutHover {
    hovered: bool,
    /// How often `hovered` changed during `round`.
    changes: u8,
    round: HoverRound,
}

impl LaidOutHover {
    pub(crate) fn is_hovered(self) -> bool {
        self.hovered
    }

    /// Returns `None` if this already changed as often as it can during `round`.
    fn change(self, round: HoverRound) -> Option<Self> {
        let changes = if self.round == round { self.changes } else { 0 };
        (changes < MAX_LAID_OUT_HOVER_CHANGES).then_some(Self {
            hovered: !self.hovered,
            changes: changes + 1,
            round,
        })
    }
}

/// The period over which changes to each [`LaidOutHover`] are limited, so that a hover style that
/// moves its own element can't redraw forever. Input starts a new round, and so does a frame in
/// which layout and hit testing agree for every hover style.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct HoverRound(u64);

impl HoverRound {
    fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}

/// A `hover` or `group_hover` style in the rendered frame.
pub(crate) struct PaintedHover {
    hitbox: GroupHitbox,
    /// Whether paint applied the style.
    hovered: bool,
    laid_out: Option<Rc<Cell<LaidOutHover>>>,
    /// Whether layout and paint disagreed on a style that affects more than paint.
    needs_layout: bool,
    view: EntityId,
}

impl Window {
    /// Whether paint should apply `style`, a hover style that depends on `hitbox`.
    pub(crate) fn paint_hover_style(
        &mut self,
        hitbox: GroupHitbox,
        style: &StyleRefinement,
        laid_out: Option<&Rc<Cell<LaidOutHover>>>,
        cx: &App,
    ) -> bool {
        self.track_hover(hitbox, laid_out.map(|state| (state, style)), cx)
    }

    /// Paint-only effects also need invalidation when another hitbox moves
    /// over a cached view without the pointer itself moving.
    pub(crate) fn track_hover(
        &mut self,
        hitbox: GroupHitbox,
        layout: Option<(&Rc<Cell<LaidOutHover>>, &StyleRefinement)>,
        cx: &App,
    ) -> bool {
        let hovered = self.applies_hover_style(&hitbox, cx);
        if self.invalidator.is_paint() {
            let needs_layout = layout.is_some_and(|(laid_out, style)| {
                laid_out.get().is_hovered() != hovered && !style.only_affects_paint()
            });
            let view = self.current_view();
            self.rendered_frame
                .records
                .push_painted_hover(PaintedHover {
                    hitbox,
                    hovered,
                    laid_out: layout.map(|(state, _)| state.clone()),
                    needs_layout,
                    view,
                });
        }
        hovered
    }

    fn applies_hover_style(&self, hitbox: &GroupHitbox, cx: &App) -> bool {
        !cx.has_active_drag() && !self.last_input_was_touch() && hitbox.is_hovered(self)
    }

    /// Updates hover styles after input that may have changed what is hovered.
    pub(super) fn update_hover_styles(&mut self, cx: &mut App) {
        self.hover_round.advance();
        for view in self.take_stale_hover_views(cx) {
            cx.notify(view);
        }
    }

    /// Updates which hover styles the next layout applies. Returns the views to redraw because
    /// they were painted or laid out with different ones.
    pub(super) fn take_stale_hover_views(&mut self, cx: &App) -> FxHashSet<EntityId> {
        let mut stale_views = FxHashSet::default();
        let mut all_match = true;
        for painted in self.rendered_frame.records.painted_hovers() {
            let PaintedHover {
                hitbox,
                hovered: painted_hovered,
                laid_out,
                needs_layout,
                view,
            } = painted;
            let hovered = self.applies_hover_style(hitbox, cx);
            let mut stale = *painted_hovered != hovered;
            if let Some(laid_out) = laid_out
                && laid_out.get().is_hovered() != hovered
            {
                if !stale && !needs_layout {
                    laid_out.set(LaidOutHover {
                        hovered,
                        ..laid_out.get()
                    });
                } else if let Some(changed) = laid_out.get().change(self.hover_round) {
                    laid_out.set(changed);
                    stale = true;
                } else {
                    all_match = false;
                }
            }
            if stale {
                all_match = false;
                stale_views.insert(*view);
            }
        }
        if all_match {
            self.hover_round.advance();
        }
        stale_views
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{FnView, cached_box, fn_view};
    use crate::{
        AnyElement, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke,
        Modifiers, MouseExitEvent, NativeView, ParentElement as _, Pixels, PlatformInput, Point,
        ScrollDelta, ScrollEvent, Styled as _, TestAppContext, VisualTestContext, canvas, div,
        point,
        prelude::{FluentBuilder as _, StatefulInteractiveElement as _},
        px,
    };
    use std::{
        cell::{Cell, RefCell},
        ptr::NonNull,
        rc::Rc,
    };

    const AWAY: Point<Pixels> = point(px(300.), px(300.));

    fn move_mouse(position: Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(position, None, Modifiers::none());
    }

    /// Scrolls without moving any content.
    fn scroll_at(position: Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-1.))),
            ..Default::default()
        });
    }

    /// Draws until the window is clean and returns how many frames that took.
    #[track_caller]
    fn settle(cx: &mut VisualTestContext) -> usize {
        for frames in 0..6 {
            if !cx.update(|window, _| window.invalidator.is_dirty()) {
                return frames;
            }
            cx.run_frame();
        }
        panic!("the window keeps redrawing");
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum HoverStyle {
        Element,
        Group,
    }

    /// White text on black, swapped while hovered. Paint decides the background. Layout decides
    /// the text color, which the underline takes.
    fn swatch(hover_style: HoverStyle, identified: bool) -> AnyElement {
        let swatch = div()
            .size_full()
            .bg(crate::black())
            .text_color(crate::white())
            .underline()
            .child("Text")
            .map(|swatch| match hover_style {
                HoverStyle::Element => {
                    swatch.hover(|style| style.bg(crate::white()).text_color(crate::black()))
                }
                HoverStyle::Group => swatch.group_hover("swatch", |style| {
                    style.bg(crate::white()).text_color(crate::black())
                }),
            });
        div()
            .size_full()
            .group("swatch")
            .map(|parent| {
                if identified {
                    parent.child(swatch.id("swatch"))
                } else {
                    parent.child(swatch)
                }
            })
            .into_any_element()
    }

    #[gpui::test]
    fn hover_styles_follow_the_pointer_without_mouse_moves(cx: &mut TestAppContext) {
        for (cached, hover_style, identified) in [
            (true, HoverStyle::Element, true),
            (true, HoverStyle::Group, true),
            (false, HoverStyle::Element, true),
            (false, HoverStyle::Group, true),
            (true, HoverStyle::Element, false),
            (true, HoverStyle::Group, false),
            (false, HoverStyle::Element, false),
            (false, HoverStyle::Group, false),
        ] {
            let case = format!("cached: {cached}, {hover_style:?}, identified: {identified}");
            let covered = Rc::new(Cell::new(false));
            let left = Rc::new(Cell::new(0.));
            let renders = Rc::new(Cell::new(0));
            let (root, mut cx) = cx.add_window_view({
                let (covered, left, renders) = (covered.clone(), left.clone(), renders.clone());
                move |_, cx| {
                    let leaf = fn_view(cx, move |_, _| {
                        renders.set(renders.get() + 1);
                        swatch(hover_style, identified)
                    });
                    FnView(Box::new(move |_, _| {
                        let leaf = if cached {
                            cached_box(&leaf, 40.)
                        } else {
                            div().size(px(40.)).child(leaf.clone()).into_any_element()
                        };
                        div()
                            .size_full()
                            .child(div().absolute().top_0().left(px(left.get())).child(leaf))
                            .when(covered.get(), |root| {
                                root.child(div().absolute().top_0().left_0().size_full().occlude())
                            })
                            .into_any_element()
                    }))
                }
            });
            let on_swatch = point(px(10.), px(10.));
            let hovered = |cx: &mut VisualTestContext| {
                settle(cx);
                cx.update(|window, _| {
                    let scene = &window.rendered_frame.scene;
                    let background = scene.quads[0].background == crate::white().into();
                    if identified {
                        let text = scene.underlines[0].color == crate::black();
                        assert_eq!(text, background, "{case}: text and background disagree");
                    }
                    background
                })
            };
            let set = |covers: bool, x: f32, cx: &mut VisualTestContext| {
                covered.set(covers);
                left.set(x);
                root.update(cx, |_, cx| cx.notify());
            };

            move_mouse(AWAY, &mut cx);
            assert!(!hovered(&mut cx), "{case}: pointer elsewhere");
            move_mouse(on_swatch, &mut cx);
            assert!(hovered(&mut cx), "{case}: pointer moved over");
            move_mouse(AWAY, &mut cx);
            assert!(!hovered(&mut cx), "{case}: pointer moved off");
            scroll_at(on_swatch, &mut cx);
            assert!(hovered(&mut cx), "{case}: scrolled over");

            set(true, 0., &mut cx);
            assert!(!hovered(&mut cx), "{case}: covered");
            set(false, 0., &mut cx);
            assert!(hovered(&mut cx), "{case}: uncovered");
            set(false, 100., &mut cx);
            assert!(!hovered(&mut cx), "{case}: moved from under the pointer");
            set(false, 0., &mut cx);
            assert!(hovered(&mut cx), "{case}: moved back");

            cx.simulate_keystrokes("a");
            assert!(!hovered(&mut cx), "{case}: key pressed");
            move_mouse(on_swatch + point(px(1.), px(0.)), &mut cx);
            assert!(hovered(&mut cx), "{case}: pointer moved after key press");
            move_mouse(AWAY, &mut cx);
            assert!(!hovered(&mut cx), "{case}: pointer moved away");

            let renders_before = renders.get();
            root.update(&mut cx, |_, cx| cx.notify());
            settle(&mut cx);
            if cached {
                assert_eq!(renders.get(), renders_before, "{case}: reused");
            }
        }
    }

    /// Cached copies of a view have their own element state. Uncached ones under one parent share it,
    /// so they can't all lay out the right hover style, but must not redraw forever either.
    #[gpui::test]
    fn copies_of_a_view_hover_separately(cx: &mut TestAppContext) {
        for (cached, hover_style) in [
            (true, HoverStyle::Element),
            (true, HoverStyle::Group),
            (false, HoverStyle::Element),
            (false, HoverStyle::Group),
        ] {
            let case = format!("cached: {cached}, {hover_style:?}");
            let (_, mut cx) = cx.add_window_view(|_, cx| {
                let leaf = fn_view(cx, move |_, _| swatch(hover_style, true));
                FnView(Box::new(move |_, _| {
                    div()
                        .size_full()
                        .children((0..3).map(|_| {
                            if cached {
                                cached_box(&leaf, 40.)
                            } else {
                                div().size(px(40.)).child(leaf.clone()).into_any_element()
                            }
                        }))
                        .into_any_element()
                }))
            });
            for (y, hovered) in [
                (300., [false, false, false]),
                (10., [true, false, false]),
                (50., [false, true, false]),
                (90., [false, false, true]),
                (300., [false, false, false]),
            ] {
                scroll_at(point(px(10.), px(y)), &mut cx);
                settle(&mut cx);
                cx.update(|window, _| {
                    let scene = &window.rendered_frame.scene;
                    let backgrounds = scene
                        .quads
                        .iter()
                        .map(|quad| quad.background == crate::white().into())
                        .collect::<Vec<_>>();
                    assert_eq!(backgrounds, hovered, "{case}: backgrounds at {y}");
                    if cached {
                        let texts = scene
                            .underlines
                            .iter()
                            .map(|underline| underline.color == crate::black())
                            .collect::<Vec<_>>();
                        assert_eq!(texts, hovered, "{case}: text at {y}");
                    }
                });
            }
        }
    }

    /// These redraw the window anyway, so that first frame must already lay out without hover.
    #[gpui::test]
    fn a_key_press_or_pointer_exit_ends_hover_in_one_frame(cx: &mut TestAppContext) {
        let position = point(px(10.), px(10.));
        let key_down = PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke::parse("a").unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        let exit = PlatformInput::MouseExited(MouseExitEvent {
            position,
            ..Default::default()
        });
        // Dispatching a key event already draws the window.
        for (event, frames_left) in [(key_down, 0), (exit, 1)] {
            for hover_style in [HoverStyle::Element, HoverStyle::Group] {
                let (_, mut cx) = cx.add_window_view(|_, _| {
                    FnView(Box::new(move |_, _| swatch(hover_style, true)))
                });
                move_mouse(position, &mut cx);
                settle(&mut cx);
                cx.update(|window, cx| {
                    assert_eq!(window.painted_underlines()[0].color, crate::black());
                    window.dispatch_event(event.clone(), cx);
                });
                assert_eq!(settle(&mut cx), frames_left, "{event:?}, {hover_style:?}");
                cx.update(|window, _| {
                    assert_eq!(window.painted_underlines()[0].color, crate::white());
                });
            }
        }
    }

    /// Rows that scroll under a resting pointer, with a redraw but no input event for each step.
    #[gpui::test]
    fn laid_out_hover_keeps_up_with_animated_scrolling(cx: &mut TestAppContext) {
        const ROW_HEIGHT: f32 = 20.;
        let offset = Rc::new(Cell::new(0.));
        let widths = Rc::new(RefCell::new(vec![0.; 20]));
        let (root, mut cx) = cx.add_window_view({
            let (offset, widths) = (offset.clone(), widths.clone());
            move |_, _| {
                FnView(Box::new(move |_, _| {
                    let row = |ix: usize| {
                        let widths = widths.clone();
                        // Hovering a row only widens it, so the others stay in place.
                        div()
                            .id(ix)
                            .absolute()
                            .left_0()
                            .top(px(ix as f32 * ROW_HEIGHT - offset.get()))
                            .h(px(ROW_HEIGHT))
                            .w(px(50.))
                            .hover(|style| style.w(px(100.)))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        widths.borrow_mut()[ix] = f32::from(bounds.size.width)
                                    },
                                    |_, _, _, _| {},
                                )
                                .size_full(),
                            )
                    };
                    div()
                        .size_full()
                        .children((0..20).map(row))
                        .into_any_element()
                }))
            }
        });
        move_mouse(point(px(10.), px(5.)), &mut cx);
        settle(&mut cx);

        let hovered_rows = || {
            widths
                .borrow()
                .iter()
                .enumerate()
                .filter_map(|(ix, width)| (*width == 100.).then_some(ix))
                .collect::<Vec<_>>()
        };
        assert_eq!(hovered_rows(), [0]);
        for step in 1..=10 {
            offset.set(step as f32 * ROW_HEIGHT);
            root.update(&mut cx, |_, cx| cx.notify());
            cx.run_frame();
        }
        settle(&mut cx);
        assert_eq!(hovered_rows(), [10]);
    }

    /// An element whose hover style moves it from under the pointer can't satisfy both layout and
    /// hit testing.
    #[gpui::test]
    fn a_hover_style_that_moves_its_element_settles(cx: &mut TestAppContext) {
        let (root, mut cx) = cx.add_window_view(|_, _| {
            FnView(Box::new(|_, _| {
                div()
                    .size_full()
                    .child(
                        div()
                            .id("evasive")
                            .absolute()
                            .left_0()
                            .size(px(20.))
                            .hover(|style| style.left(px(100.))),
                    )
                    .into_any_element()
            }))
        });
        for x in [10., 11., 12.] {
            move_mouse(point(px(x), px(10.)), &mut cx);
            settle(&mut cx);
            root.update(&mut cx, |_, cx| cx.notify());
            assert_eq!(settle(&mut cx), 1, "an unrelated redraw restarts it");
        }
    }

    #[gpui::test]
    fn paint_only_hover_styles_do_not_need_another_frame(cx: &mut TestAppContext) {
        let left = Rc::new(Cell::new(0.));
        let (root, mut cx) = cx.add_window_view({
            let left = left.clone();
            move |_, _| {
                FnView(Box::new(move |_, _| {
                    div()
                        .size_full()
                        .child(
                            div()
                                .id("paint-only")
                                .absolute()
                                .left(px(left.get()))
                                .size(px(20.))
                                .hover(|style| {
                                    style
                                        .bg(crate::red())
                                        .border_color(crate::blue())
                                        .shadow_md()
                                        .cursor_pointer()
                                }),
                        )
                        .into_any_element()
                }))
            }
        });
        move_mouse(point(px(10.), px(10.)), &mut cx);
        settle(&mut cx);
        for x in [100., 0.] {
            left.set(x);
            root.update(&mut cx, |_, cx| cx.notify());
            assert_eq!(settle(&mut cx), 1);
        }
    }

    /// Prepaint expects the first tile to show the native view and block the pointer, but it is
    /// invisible, so the scene has the second one. That is only known after painting.
    #[gpui::test]
    fn a_mispredicted_native_view_does_not_keep_redrawing(cx: &mut TestAppContext) {
        let (_, mut cx) = cx.add_window_view(|window, cx| {
            // SAFETY: The test platform never reads the view it is given.
            let native_view = unsafe { NativeView::new(NonNull::dangling(), window, cx) }
                .expect("the test platform attaches native views");
            FnView(Box::new(move |_, _| {
                let tile = |x| {
                    div()
                        .absolute()
                        .top_0()
                        .left(px(x))
                        .size(px(100.))
                        .child(native_view.clone())
                };
                div()
                    .size_full()
                    .child(
                        div()
                            .id("behind")
                            .size_full()
                            .hover(|style| style.text_color(crate::red())),
                    )
                    .child(tile(0.).invisible())
                    .child(tile(200.))
                    .into_any_element()
            }))
        });
        for x in [40., 240., 150.] {
            move_mouse(point(px(x), px(40.)), &mut cx);
            settle(&mut cx);
        }
    }

    /// Dropping ends a drag without moving the pointer.
    #[gpui::test]
    fn hover_styles_return_when_a_drag_ends(cx: &mut TestAppContext) {
        struct Preview;
        impl crate::Render for Preview {
            fn render(&mut self, _: &mut crate::Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }

        let width = Rc::new(Cell::new(0.));
        let (_, mut cx): (Entity<FnView>, _) = cx.add_window_view({
            let width = width.clone();
            move |_, _| {
                FnView(Box::new(move |_, _| {
                    let width = width.clone();
                    div()
                        .size_full()
                        .child(
                            div()
                                .id("draggable")
                                .size(px(50.))
                                .on_drag((), |_, _, _, cx| crate::AppContext::new(cx, |_| Preview))
                                .hover(|style| style.w(px(100.)))
                                .child(
                                    canvas(
                                        move |bounds, _, _| width.set(f32::from(bounds.size.width)),
                                        |_, _, _, _| {},
                                    )
                                    .size_full(),
                                ),
                        )
                        .into_any_element()
                }))
            }
        });
        let start = point(px(10.), px(10.));
        let end = point(px(30.), px(30.));
        move_mouse(start, &mut cx);
        settle(&mut cx);
        assert_eq!(width.get(), 100.);
        cx.simulate_mouse_down(start, crate::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, crate::MouseButton::Left, Modifiers::none());
        settle(&mut cx);
        assert_eq!(width.get(), 50., "dragging");
        cx.simulate_mouse_up(end, crate::MouseButton::Left, Modifiers::none());
        settle(&mut cx);
        assert_eq!(width.get(), 100., "dropped");
    }
}

//! Run with `cargo run -p gpui_platform --example glass_playground --features experimental-glass,wayland`.
//! Append `-- --transparent` for a transparent window. The moving plot is
//! always GPUI content; the window manager alone sees what's behind the window.

#[path = "experimental_glass/waveform.rs"]
mod waveform;

use gpui::{
    AccessibleAction, AnimationExt, Bounds, ClickEvent, Context, Div, Entity, EventEmitter,
    FocusHandle, FontWeight, GlassDebug, GlassInteraction, GlassMaterial, Instant, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, Role, SpringAnimation,
    SpringConfig, Stateful, StyleRefinement, Toggled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, canvas, div, glass_container, linear_color_stop, linear_gradient,
    liquid_glass, point, prelude::*, px, relative, rgb, rgba, size,
};
use waveform::{Playback, plot};

const WIDTH: f32 = 960.;
const HEIGHT: f32 = 584.;
const SIDEBAR: f32 = 294.;
const PAD: f32 = 24.;
const CARD_W: f32 = 340.;
const CARD_H: f32 = 152.;
const ACCENT: u32 = 0x73e5d8;
const TOOLBAR_W: f32 = 398.;
const TRACK_W: f32 = 128.;
const FUSION_DISTANCE: f32 = 54.;
const MERGED_GAP: f32 = 16.;
const DIAMETER: f32 = 128.;
const LABEL_SPACING: f32 = 84.;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Page {
    Optics,
    Motion,
    Fusion,
}

#[derive(Clone, Copy)]
enum Property {
    Depth,
    Frost,
    Refraction,
    Dispersion,
    Specular,
    Rim,
    Elasticity,
    Compression,
    Highlight,
    Direction,
    Stiffness,
    Damping,
    Mass,
    Speed,
    Distance,
}

struct Setting {
    name: &'static str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    unit: &'static str,
}

impl Property {
    const OPTICS: [Self; 6] = [
        Self::Depth,
        Self::Frost,
        Self::Refraction,
        Self::Dispersion,
        Self::Specular,
        Self::Rim,
    ];
    const MOTION: [Self; 8] = [
        Self::Elasticity,
        Self::Compression,
        Self::Highlight,
        Self::Direction,
        Self::Stiffness,
        Self::Damping,
        Self::Mass,
        Self::Speed,
    ];

    fn setting(self, inspector: &Inspector) -> Setting {
        let glass = inspector.material;
        let motion = inspector.motion;
        let setting = |name, value, min, max, step, unit| Setting {
            name,
            value,
            min,
            max,
            step,
            unit,
        };
        let fraction = |name, value| setting(name, value, 0., 1., 0.01, "");
        match self {
            Self::Depth => setting("Depth", glass.depth.into(), 0., 64., 1., " px"),
            Self::Frost => setting("Frost", glass.frost.into(), 0., 32., 1., " px"),
            Self::Refraction => fraction("Refraction", glass.refraction),
            Self::Dispersion => fraction("Dispersion", glass.dispersion),
            Self::Specular => fraction("Specular", glass.specular),
            Self::Rim => fraction("Rim", glass.rim),
            Self::Elasticity => fraction("Elasticity", motion.elasticity),
            Self::Compression => {
                setting("Press depth", motion.press_depth.into(), 0., 24., 1., " px")
            }
            Self::Highlight => fraction("Highlight", motion.highlight),
            Self::Direction => setting("Light rotation", motion.light_rotation, 0., 360., 5., "°"),
            Self::Stiffness => setting("Stiffness", motion.stiffness, 100., 1100., 10., ""),
            Self::Damping => setting("Damping", motion.damping, 4., 65., 1., ""),
            Self::Mass => setting("Mass", motion.mass, 0.25, 3., 0.05, ""),
            Self::Speed => setting("Playback speed", motion.speed, 0.1, 2., 0.1, "×"),
            Self::Distance => setting("Fusion distance", inspector.distance, 0., 64., 1., " px"),
        }
    }

    fn set(self, inspector: &mut Inspector, value: f32) {
        let setting = self.setting(inspector);
        let value = value.clamp(setting.min, setting.max);
        let glass = &mut inspector.material;
        let motion = &mut inspector.motion;
        match self {
            Self::Depth => glass.depth = px(value),
            Self::Frost => glass.frost = px(value),
            Self::Refraction => glass.refraction = value,
            Self::Dispersion => glass.dispersion = value,
            Self::Specular => glass.specular = value,
            Self::Rim => glass.rim = value,
            Self::Elasticity => motion.elasticity = value,
            Self::Compression => motion.press_depth = px(value),
            Self::Highlight => motion.highlight = value,
            Self::Direction => motion.light_rotation = value,
            Self::Stiffness => motion.stiffness = value,
            Self::Damping => motion.damping = value,
            Self::Mass => motion.mass = value,
            Self::Speed => motion.speed = value,
            Self::Distance => inspector.distance = value,
        }
    }
}

enum Drag {
    Card {
        offset: Point<Pixels>,
    },
    Lens {
        index: usize,
        offset: Point<Pixels>,
        other_x: Pixels,
        down: Point<Pixels>,
        moved: bool,
    },
    Slider(Property),
    Gain,
}

pub(crate) struct Playground {
    inspector: Entity<Inspector>,
    playback: Playback,
    gain: f32,
    position: Option<Point<Pixels>>,
    lenses: [Option<Point<Pixels>>; 2],
    lens_focus: [FocusHandle; 2],
    gap: f32,
    drag: Option<Drag>,
    tracking: bool,
    previous_frame: Option<Instant>,
    focus: FocusHandle,
    background: gpui::Background,
}

struct Inspector {
    material: GlassMaterial,
    motion: GlassInteraction,
    distance: f32,
    page: Page,
    #[cfg(all(test, feature = "test-support"))]
    renders: usize,
}

enum InspectorEvent {
    Drag(Property),
    Arrange { gap: f32 },
    Reset,
}

impl EventEmitter<InspectorEvent> for Inspector {}

fn button(name: &'static str) -> Stateful<Div> {
    div()
        .id(name)
        .debug_selector(|| name.to_string())
        .role(Role::Button)
        .aria_label(name)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .focus_visible(|s| s.border_1().border_color(rgb(ACCENT)))
}

fn segment(label: &'static str, selected: bool) -> Stateful<Div> {
    button(label)
        .h(px(30.))
        .flex_1()
        .rounded_md()
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .text_color(rgb(0xb1c0d0))
        .hover(|s| s.text_color(gpui::white()))
        .when(selected, |b| b.bg(rgb(0x2a3745)).text_color(gpui::white()))
        .child(label)
}

fn segments() -> Div {
    div().flex().p(px(3.)).rounded_lg().bg(rgb(0x080f17))
}

impl Playground {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        background: WindowBackgroundAppearance,
    ) -> Self {
        Self::on_page(window, cx, background, Page::Optics)
    }

    pub(crate) fn on_page(
        window: &mut Window,
        cx: &mut Context<Self>,
        background: WindowBackgroundAppearance,
        page: Page,
    ) -> Self {
        window.set_window_title("Glass playground");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let inspector = cx.new(|_| Inspector {
            material: liquid_glass().clear(),
            motion: GlassInteraction::default(),
            distance: FUSION_DISTANCE,
            page,
            #[cfg(all(test, feature = "test-support"))]
            renders: 0,
        });
        cx.subscribe(&inspector, |this, _, event, cx| match event {
            InspectorEvent::Drag(property) => this.drag = Some(Drag::Slider(*property)),
            InspectorEvent::Arrange { gap } => {
                this.gap = *gap;
                this.lenses = [None; 2];
                cx.notify();
            }
            InspectorEvent::Reset => {
                this.position = None;
                this.gap = MERGED_GAP;
                this.lenses = [None; 2];
                this.gain = 1.;
                this.tracking = true;
                cx.notify();
            }
        })
        .detach();
        Self {
            inspector,
            playback: Playback::new(cx),
            gain: 1.,
            position: None,
            gap: MERGED_GAP,
            lenses: [None; 2],
            lens_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            drag: None,
            tracking: true,
            previous_frame: None,
            focus,
            background: match background {
                WindowBackgroundAppearance::Opaque => linear_gradient(
                    140.,
                    linear_color_stop(rgb(0x105066), 0.),
                    linear_color_stop(rgb(0x271844), 1.),
                ),
                WindowBackgroundAppearance::Transparent
                | WindowBackgroundAppearance::Blurred
                | WindowBackgroundAppearance::MicaBackdrop
                | WindowBackgroundAppearance::MicaAltBackdrop => rgba(0x0b0d1140).into(),
            },
        }
    }
}

impl Inspector {
    fn set_slider(
        &mut self,
        property: Property,
        x: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let left = window.viewport_size().width - px(SIDEBAR - PAD);
        let fraction = ((x - left) / px(SIDEBAR - 2. * PAD)).clamp(0., 1.);
        let setting = property.setting(self);
        property.set(self, setting.min + fraction * (setting.max - setting.min));
        cx.notify();
    }

    fn slider(&self, property: Property, cx: &Context<Self>) -> Stateful<Div> {
        let Setting {
            name,
            value,
            min,
            max,
            step,
            unit,
        } = property.setting(self);
        let fraction = relative((value - min) / (max - min));
        let display = if step >= 1. {
            format!("{value:.1}{unit}")
        } else {
            format!("{value:.2}{unit}")
        };
        let mut slider = div()
            .id(name)
            .focusable()
            .tab_stop(true)
            .role(Role::Slider)
            .aria_label(name)
            .aria_min_numeric_value(min.into())
            .aria_max_numeric_value(max.into())
            .aria_numeric_value(value.into())
            .aria_numeric_value_step(step.into())
            .focus_visible(|s| s.text_color(rgb(ACCENT)));
        for (action, delta) in [
            (AccessibleAction::Increment, step),
            (AccessibleAction::Decrement, -step),
        ] {
            let view = cx.weak_entity();
            slider = slider.on_a11y_action(action, move |_, _, cx| {
                view.update(cx, |this, cx| {
                    property.set(this, property.setting(this).value + delta);
                    cx.notify();
                })
                .ok();
            });
        }
        slider
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(name)
                    .child(div().text_color(rgb(0xb1c0d0)).child(display)),
            )
            .child(
                div()
                    .debug_selector(|| name.to_string())
                    .relative()
                    .w_full()
                    .h(px(20.))
                    .cursor_ew_resize()
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(0x323e4b)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .h(px(4.))
                            .w(fraction)
                            .rounded_full()
                            .bg(rgb(ACCENT)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(3.))
                            .left(fraction)
                            .ml(px(-7.))
                            .size(px(14.))
                            .rounded_full()
                            .bg(gpui::white()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.emit(InspectorEvent::Drag(property));
                            this.set_slider(property, event.position.x, window, cx);
                        }),
                    ),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let value = property.setting(this).value;
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => value - step,
                    "right" | "up" => value + step,
                    "home" => min,
                    "end" => max,
                    _ => return,
                };
                property.set(this, next);
                cx.notify();
            }))
    }
}

impl Render for Inspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "test-support"))]
        {
            self.renders += 1;
        }
        let presets = [
            ("Clear", liquid_glass().clear()),
            ("Regular", liquid_glass().regular()),
            ("Tinted", liquid_glass().regular().tint(rgb(0x7973ff))),
        ];
        let colors = [
            ("No tint", None),
            ("Mint", Some(ACCENT)),
            ("Sky", Some(0x50b3ff)),
            ("Violet", Some(0x7973ff)),
            ("Rose", Some(0xff739d)),
            ("Amber", Some(0xffb660)),
        ];
        let panel = div()
            .size_full()
            .p(px(PAD))
            .bg(rgb(0x111822))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        segments().w(px(192.)).children(
                            [
                                ("Optics", Page::Optics),
                                ("Motion", Page::Motion),
                                ("Fusion", Page::Fusion),
                            ]
                            .map(|(name, page)| {
                                segment(name, self.page == page).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.page = page;
                                        this.motion.debug = GlassDebug::Off;
                                        cx.notify();
                                    },
                                ))
                            }),
                        ),
                    )
                    .child(
                        button("Reset")
                            .text_color(rgb(ACCENT))
                            .hover(|s| s.text_color(gpui::white()))
                            .child("Reset")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.material = liquid_glass().clear();
                                this.motion = GlassInteraction::default();
                                this.distance = FUSION_DISTANCE;
                                cx.emit(InspectorEvent::Reset);
                                cx.notify();
                            })),
                    ),
            );
        let diagnostics = || {
            segments().children(
                [
                    ("Glass", GlassDebug::Off),
                    ("Normals", GlassDebug::Normals),
                    ("Offset", GlassDebug::Displacement),
                ]
                .map(|(label, mode)| {
                    segment(label, self.motion.debug == mode).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.motion.debug = mode;
                            cx.notify();
                        },
                    ))
                }),
            )
        };
        if self.page == Page::Motion {
            return panel
                .children(Property::MOTION.map(|p| self.slider(p, cx)))
                .child(diagnostics());
        }
        let panel = panel.child(segments().children(presets.map(|(label, material)| {
            segment(label, self.material == material).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.material = material;
                    cx.notify();
                },
            ))
        })));
        if self.page == Page::Fusion {
            return panel
                .child(
                    segments().children([("Separated", 108.), ("Merged", MERGED_GAP)].map(
                        |(label, gap)| {
                            button(label)
                                .h(px(30.))
                                .flex_1()
                                .rounded_md()
                                .hover(|s| s.bg(rgb(0x2a3745)))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if gap == MERGED_GAP && this.distance < 2. * gap {
                                        this.distance = FUSION_DISTANCE;
                                    }
                                    cx.emit(InspectorEvent::Arrange { gap });
                                    cx.notify();
                                }))
                        },
                    )),
                )
                .children(
                    [
                        Property::Distance,
                        Property::Depth,
                        Property::Frost,
                        Property::Refraction,
                        Property::Rim,
                    ]
                    .map(|p| self.slider(p, cx)),
                )
                .child(diagnostics());
        }
        panel
            .children(Property::OPTICS.map(|p| self.slider(p, cx)))
            .child(
                div().flex().flex_col().gap(px(10.)).child("Tint").child(
                    div()
                        .flex()
                        .justify_between()
                        .children(colors.map(|(label, color)| {
                            let tint = color.map(|value| rgb(value).into());
                            button(label)
                                .rounded_full()
                                .size(px(30.))
                                .border_1()
                                .border_color(rgb(0x364250))
                                .when(self.material.tint == tint, |b| {
                                    b.border_color(gpui::white())
                                })
                                .hover(|s| s.border_color(rgb(ACCENT)))
                                .child(
                                    div()
                                        .rounded_full()
                                        .size(px(22.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when_some(color, |d, value| d.bg(rgb(value)))
                                        .when(color.is_none(), |d| d.child("/")),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.material.tint = tint;
                                    cx.notify();
                                }))
                        })),
                ),
            )
    }
}

impl Playground {
    fn card(
        &self,
        origin: Point<Pixels>,
        motion: GlassInteraction,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let stepper = |symbol: &'static str, label: &'static str, step: f32| {
            button(label)
                .size(px(48.))
                .rounded_full()
                .material(
                    liquid_glass()
                        .clear()
                        .tint(rgba(0xffffff44))
                        .with_interaction(motion),
                )
                .text_size(px(24.))
                .child(symbol)
                .hover(|s| s.text_color(rgb(ACCENT)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_gain(this.gain + step, cx);
                }))
        };
        div()
            .id("amplitude-card")
            .debug_selector(|| "card".into())
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(34.))
            .material(self.inspector.read(cx).material.with_interaction(motion))
            .shadow_xl()
            .cursor_grab()
            .flex()
            .items_center()
            .justify_between()
            .px(px(30.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.drag = Some(Drag::Card {
                        offset: event.position - origin,
                    });
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(15.)).child("Amplitude"))
                    .child(
                        div()
                            .text_size(px(46.))
                            .line_height(px(56.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{:.2}×", self.gain)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(stepper("−", "Decrease amplitude", -0.25))
                    .child(stepper("+", "Increase amplitude", 0.25)),
            )
    }

    fn set_gain(&mut self, gain: f32, cx: &mut Context<Self>) {
        self.gain = gain.clamp(0.25, 1.5);
        cx.notify();
    }

    fn set_gain_at(&mut self, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let left = (window.viewport_size().width - px(SIDEBAR + TRACK_W)) / 2.;
        self.set_gain(0.25 + 1.25 * ((x - left) / px(TRACK_W)), cx);
    }

    fn toolbar(
        &self,
        window: &Window,
        cx: &Context<Self>,
        motion: GlassInteraction,
        interval: String,
    ) -> Stateful<Div> {
        let lens = liquid_glass().clear().with_interaction(motion);
        let track = (self.gain - 0.25) / 1.25;
        let mut slider = div()
            .id("gain")
            .debug_selector(|| "Gain".into())
            .focusable()
            .tab_stop(true)
            .role(Role::Slider)
            .aria_label("Amplitude")
            .aria_min_numeric_value(0.25)
            .aria_max_numeric_value(1.5)
            .aria_numeric_value(self.gain.into())
            .aria_numeric_value_step(0.05)
            .relative()
            .w(px(TRACK_W))
            .h(px(32.))
            .cursor_ew_resize()
            .rounded_full()
            .focus_visible(|s| s.border_1().border_color(rgb(ACCENT)))
            .child(
                div()
                    .absolute()
                    .top(px(14.))
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(rgba(0xffffff44)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(14.))
                    .h(px(4.))
                    .w(relative(track))
                    .rounded_full()
                    .bg(rgb(ACCENT)),
            )
            .child(
                div()
                    .id("thumb")
                    .absolute()
                    .left(relative(track))
                    .ml(px(-14.))
                    .top(px(2.))
                    .size(px(28.))
                    .rounded_full()
                    .material(lens.tint(rgba(0xffffff99))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.drag = Some(Drag::Gain);
                    this.set_gain_at(event.position.x, window, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => this.gain - 0.05,
                    "right" | "up" => this.gain + 0.05,
                    "home" => 0.25,
                    "end" => 1.5,
                    _ => return,
                };
                this.set_gain(next, cx);
            }));
        for (action, delta) in [
            (AccessibleAction::Increment, 0.05),
            (AccessibleAction::Decrement, -0.05),
        ] {
            let weak = cx.weak_entity();
            slider = slider.on_a11y_action(action, move |_, _, cx| {
                weak.update(cx, |this, cx| this.set_gain(this.gain + delta, cx))
                    .ok();
            });
        }
        let spring = SpringConfig::new(
            motion.stiffness * motion.speed.powi(2),
            motion.damping * motion.speed,
            motion.mass,
        );
        let toggle = button("Pointer light")
            .role(Role::Switch)
            .aria_toggled(if self.tracking {
                Toggled::True
            } else {
                Toggled::False
            })
            .relative()
            .w(px(50.))
            .h(px(30.))
            .rounded_full()
            .material(lens.tint(if self.tracking {
                rgb(ACCENT)
            } else {
                rgb(0x101925)
            }))
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .size(px(22.))
                    .rounded_full()
                    .bg(gpui::white())
                    .with_spring(
                        "switch",
                        SpringAnimation::new(spring).to(px(if self.tracking { 24. } else { 4. })),
                        |knob, left| knob.left(left.clamp(px(1.), px(27.))),
                    ),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.tracking = !this.tracking;
                cx.notify();
            }));
        div()
            .id("toolbar")
            .absolute()
            .left((window.viewport_size().width - px(SIDEBAR + TOOLBAR_W)) / 2.)
            .bottom(px(24.))
            .w(px(TOOLBAR_W))
            .h(px(66.))
            .rounded_full()
            .shadow_lg()
            .material(liquid_glass().regular().with_interaction(motion))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(22.))
            .child(
                div()
                    .w(px(92.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child("Light")
                    .child(toggle),
            )
            .child(slider)
            .child(
                div()
                    .w(px(92.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().text_size(px(11.)).child("Frame interval"))
                    .child(interval),
            )
    }

    fn fusion(
        &self,
        window: &Window,
        motion: GlassInteraction,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let inspector = self.inspector.read(cx);
        let viewport = window.viewport_size();
        let center = point((viewport.width - px(SIDEBAR)) / 2., viewport.height / 2.);
        let radius = px(DIAMETER / 2.);
        let controls = [
            ("Decrease amplitude", "−", -0.25),
            ("Increase amplitude", "+", 0.25),
        ];
        let min = point(radius, radius + px(68.));
        let max = (center * 2. - min).max(&min);
        let mut positions = [0, 1].map(|i| {
            let side = if i == 0 { -1. } else { 1. };
            let initial = center + point((radius + px(self.gap / 2.)) * side, px(0.));
            self.lenses[i].unwrap_or(initial).clamp(&min, &max)
        });
        // A resize may have pushed both controls against the same edge.
        positions[0].x = positions[0].x.min(max.x - px(LABEL_SPACING));
        positions[1].x = positions[1].x.max(positions[0].x + px(LABEL_SPACING));
        let material = inspector.material.with_interaction(motion);
        glass_container()
            .id("amplitude-pair")
            .fusion_distance(px(inspector.distance))
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(self.gap))
            .children([0, 1].map(|i| {
                let (name, symbol, step) = controls[i];
                let position = positions[i];
                button(name)
                    .track_focus(&self.lens_focus[i])
                    .flex_none()
                    // The presets are ordinary flex rows. Only a freely
                    // dragged pair needs explicit control positions.
                    .when(self.lenses.iter().any(Option::is_some), |button| {
                        button
                            .absolute()
                            .left(position.x - radius)
                            .top(position.y - radius)
                    })
                    .size(px(DIAMETER))
                    .rounded_full()
                    .material(material)
                    .cursor_grab()
                    .text_size(px(48.))
                    .hover(|s| s.text_color(rgb(ACCENT)))
                    .child(symbol)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            // In the overlap only the topmost button gets the press.
                            this.lens_focus[i].focus(window, cx);
                            cx.stop_propagation();
                            this.drag = Some(Drag::Lens {
                                index: i,
                                offset: event.position - position,
                                other_x: positions[1 - i].x,
                                down: event.position,
                                moved: false,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, event, _, cx| {
                        if let ClickEvent::Mouse(_) = event
                            && matches!(this.drag, Some(Drag::Lens { moved: true, .. }))
                        {
                            return;
                        }
                        this.set_gain(this.gain + step, cx);
                    }))
            }))
            .child(
                div()
                    .absolute()
                    .bottom(px(26.))
                    .left(px(28.))
                    .child(format!(
                        "Amplitude  {:.2}×     Drag either lens. Click − or + to adjust.",
                        self.gain
                    )),
            )
    }

    fn stage(&mut self, window: &Window, cx: &Context<Self>) -> Div {
        let phase = self.playback.phase(window, cx);
        let inspector = self.inspector.read(cx);
        let mut motion = inspector.motion;
        if !self.tracking {
            motion.highlight = 0.;
        }
        let show_toolbar = inspector.page == Page::Motion;
        let show_fusion = inspector.page == Page::Fusion;
        let now = cx.background_executor().now();
        let interval = self.previous_frame.map(|prev| now - prev);
        self.previous_frame = (show_toolbar && self.playback.is_playing()).then_some(now);
        let gain = self.gain;
        let size = window.viewport_size();
        let limit = point(
            (size.width - px(SIDEBAR + CARD_W)).max(px(0.)),
            (size.height - px(CARD_H)).max(px(0.)),
        );
        let origin = self
            .position
            .unwrap_or(limit * 0.5)
            .clamp(&Point::default(), &limit);
        let label = if self.playback.is_playing() {
            "Pause"
        } else {
            "Play"
        };
        div()
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .bg(self.background)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        plot(
                            bounds,
                            phase,
                            gain,
                            [rgba(0xb1d6ff18), rgba(0xb1d6ff22)],
                            window,
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(25.))
                    .left(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(20.))
                    .child("Glass playground"),
            )
            .when(!show_toolbar && !show_fusion, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom(px(26.))
                        .left(px(28.))
                        .text_color(rgb(0xc4d4e5))
                        .child("Drag the panel. Use − and + to change the wave."),
                )
            })
            .map(|stage| {
                if show_fusion {
                    stage.child(self.fusion(window, motion, cx))
                } else {
                    stage.child(self.card(origin, motion, cx))
                }
            })
            .when(show_toolbar, |stage| {
                let label = match (self.playback.is_playing(), interval) {
                    (true, Some(d)) => format!("{:.1} ms", d.as_secs_f32() * 1000.),
                    (true, None) => "—".to_string(),
                    (false, _) => "Paused".to_string(),
                };
                stage.child(self.toolbar(window, cx, motion, label))
            })
            .child(
                button("Toggle playback")
                    .aria_label(label)
                    .absolute()
                    .right(px(24.))
                    .top(px(20.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(84.))
                    .h(px(38.))
                    .rounded_full()
                    .material(liquid_glass().regular().with_interaction(motion))
                    .hover(|s| s.text_color(rgb(ACCENT)))
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.playback.toggle(cx);
                        cx.notify();
                    })),
            )
    }
}

impl Render for Playground {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .font_family("IBM Plex Sans")
            .text_color(rgb(0xf5f8ff))
            .text_size(px(14.))
            .track_focus(&self.focus)
            .on_key_down(|event, window, cx| match event.keystroke.key.as_str() {
                "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
                "tab" => window.focus_next(cx),
                "escape" => window.remove_window(),
                _ => {}
            })
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if !event.dragging() {
                    return;
                }
                match this.drag {
                    Some(Drag::Card { offset }) => {
                        this.position = Some(event.position - offset);
                        cx.notify();
                    }
                    Some(Drag::Lens {
                        index,
                        offset,
                        other_x,
                        down,
                        ref mut moved,
                    }) => {
                        *moved |= (event.position - down).magnitude() > 3.;
                        if *moved {
                            // Keep both labels clickable, even in a deep overlap.
                            let mut p = event.position - offset;
                            p.x = if index == 0 {
                                p.x.min(other_x - px(LABEL_SPACING))
                            } else {
                                p.x.max(other_x + px(LABEL_SPACING))
                            };
                            this.lenses[index] = Some(p);
                            cx.notify();
                        }
                    }
                    Some(Drag::Slider(property)) => this.inspector.update(cx, |inspector, cx| {
                        inspector.set_slider(property, event.position.x, window, cx);
                    }),
                    Some(Drag::Gain) => this.set_gain_at(event.position.x, window, cx),
                    None => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(Drag::Lens { .. }) = this.drag.take() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(Drag::Lens { .. }) = this.drag.take() {
                        cx.notify();
                    }
                }),
            )
            .child(self.stage(window, cx))
            // Only the stage animates. Replay the inspector until it changes.
            .child(
                self.inspector.clone().cached(
                    StyleRefinement::default()
                        .flex_none()
                        .w(px(SIDEBAR))
                        .h_full(),
                ),
            )
    }
}

fn main() {
    let transparent = std::env::args_os().any(|arg| arg == "--transparent");
    let background = if transparent {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    };
    gpui_platform::application().run(move |cx| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.open_window(
            WindowOptions {
                app_id: transparent.then(|| "glass-app".into()),
                window_background: background,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(WIDTH), px(HEIGHT)),
                    cx,
                ))),
                window_min_size: Some(size(px(740.), px(520.))),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Playground::new(window, cx, background)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(all(test, debug_assertions, feature = "test-support", target_os = "linux"))]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    #[test]
    fn fusion_keeps_two_buttons_live_across_drag_and_separation() -> anyhow::Result<()> {
        let mut cx = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.open_headless_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            cx.new(|cx| Playground::new(window, cx, WindowBackgroundAppearance::Opaque))
        })?;
        let mut input = VisualTestContext::from_window(window.into(), &cx);
        input.simulate_scale_factor_change(1.);
        let mods = Modifiers::none();
        let click = |input: &mut VisualTestContext, name| {
            let center = input.debug_bounds(name).expect("control").center();
            input.simulate_click(center, mods);
        };
        let gain = |cx: &mut TestAppContext| window.update(cx, |view, _, _| view.gain).unwrap();
        cx.run_until_parked_with_frame();
        click(&mut input, "Fusion");
        let joined = cx.capture_screenshot(window.into())?;
        let minus = input.debug_bounds("Decrease amplitude").unwrap();
        let plus = input.debug_bounds("Increase amplitude").unwrap();
        assert!(minus.right() < plus.left());
        let middle = (minus.center() + plus.center()) / 2.;
        let bridge = |image: &gpui::BgraImage| {
            let index =
                f32::from(middle.y) as usize * WIDTH as usize + f32::from(middle.x) as usize;
            image.pixels()[index]
        };
        click(&mut input, "Separated");
        let separated = cx.capture_screenshot(window.into())?;
        assert_ne!(bridge(&joined), bridge(&separated));
        let left = input.debug_bounds("Decrease amplitude").unwrap().center();
        let right = input.debug_bounds("Increase amplitude").unwrap().center();
        let overlap = right - point(px(96.), px(0.));
        input.simulate_mouse_down(left, MouseButton::Left, mods);
        input.simulate_mouse_move(overlap, MouseButton::Left, mods);
        cx.run_until_parked_with_frame();
        input.simulate_mouse_up(overlap, MouseButton::Left, mods);
        assert_eq!(
            input.debug_bounds("Decrease amplitude").unwrap().center(),
            overlap
        );
        assert_eq!(gain(&mut cx), 1.);
        input.simulate_click((overlap + right) / 2., mods);
        assert_eq!(gain(&mut cx), 1.25, "only the top button should activate");
        input.simulate_click(overlap, mods);
        assert_eq!(gain(&mut cx), 1.);
        click(&mut input, "Merged");
        assert_eq!(
            bridge(&cx.capture_screenshot(window.into())?),
            bridge(&joined)
        );
        input.simulate_click(middle, mods);
        assert_eq!(gain(&mut cx), 1., "the bridge is not a button");
        input.simulate_click(minus.center(), mods);
        assert_eq!(gain(&mut cx), 0.75);
        cx.run_until_parked_with_frame();
        input.simulate_keystrokes("space");
        assert_eq!(gain(&mut cx), 0.5);
        input.simulate_keystrokes("tab");
        cx.run_until_parked_with_frame();
        input.simulate_keystrokes("enter");
        assert_eq!(gain(&mut cx), 0.75);
        input.simulate_click(plus.center(), mods);
        assert_eq!(gain(&mut cx), 1.);

        let contact = plus.right_center() - point(px(8.), px(0.));
        input.simulate_mouse_move(contact, None, mods);
        let hover = cx.capture_screenshot(window.into())?;
        let index = f32::from(contact.y) as usize * WIDTH as usize + f32::from(contact.x) as usize;
        assert!(
            hover.pixels()[index][2] > joined.pixels()[index][2],
            "missing pointer reflection"
        );

        cx.update(|cx| cx.set_reduce_motion(false));
        let keystroke = gpui::Keystroke::parse("space").unwrap();
        input.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.run_until_parked_with_frame();
        cx.advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked_with_frame();
        let held = cx.capture_screenshot(window.into())?;
        // A keyboard press lights the center rather than the old pointer
        // position. Sample beside the + glyph to avoid its foreground ink.
        let contact = plus.center() + point(px(18.), px(16.));
        let index = f32::from(contact.y) as usize * WIDTH as usize + f32::from(contact.x) as usize;
        assert!(
            held.pixels()[index][2] > joined.pixels()[index][2],
            "losing hover cancelled the keyboard press"
        );
        input.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(gain(&mut cx), 1.25);
        click(&mut input, "Decrease amplitude");
        cx.update(|cx| cx.set_reduce_motion(true));

        let end = plus.center() + point(px(128.), px(40.));
        input.simulate_mouse_down(plus.center(), MouseButton::Left, mods);
        input.simulate_mouse_move(end, MouseButton::Left, mods);
        let dragged = cx.capture_screenshot(window.into())?;
        input.simulate_mouse_up(end, MouseButton::Left, mods);
        assert_eq!(bridge(&dragged), bridge(&separated));
        assert_eq!(gain(&mut cx), 1., "drag must not activate the button");
        assert_eq!(input.debug_bounds("Decrease amplitude"), Some(minus));
        assert_eq!(
            input.debug_bounds("Increase amplitude").unwrap().center(),
            end
        );

        click(&mut input, "Merged");
        cx.run_until_parked_with_frame();
        let track = input.debug_bounds("Fusion distance").unwrap();
        input.simulate_click(track.left_center() + point(px(1.), px(0.)), mods);
        assert_eq!(
            bridge(&cx.capture_screenshot(window.into())?),
            bridge(&separated)
        );
        input.simulate_keystrokes("end");
        assert_ne!(
            bridge(&cx.capture_screenshot(window.into())?),
            bridge(&separated)
        );
        click(&mut input, "Optics");
        cx.run_until_parked_with_frame();
        assert!(input.debug_bounds("card").is_some());
        cx.quit();
        Ok(())
    }

    #[test]
    fn motion_controls_and_pointer_lighting() -> anyhow::Result<()> {
        let mut cx = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        // Start with playback stopped so pixel changes come from the controls.
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.open_headless_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            cx.new(|cx| Playground::new(window, cx, WindowBackgroundAppearance::Opaque))
        })?;
        let mut input = VisualTestContext::from_window(window.into(), &cx);
        input.simulate_scale_factor_change(1.);
        let mods = Modifiers::none();
        let click = |input: &mut VisualTestContext, name| {
            let center = input.debug_bounds(name).expect("control").center();
            input.simulate_click(center, mods);
        };
        cx.run_until_parked_with_frame();
        click(&mut input, "Motion");
        cx.run_until_parked_with_frame();
        let panel = input.debug_bounds("card").unwrap();
        let left = panel.left_center() + point(px(4.), px(0.));
        let right = panel.right_center() - point(px(4.), px(0.));
        input.simulate_mouse_move(left, None, mods);
        let first = cx.capture_screenshot(window.into())?;
        input.simulate_mouse_move(right, None, mods);
        let second = cx.capture_screenshot(window.into())?;
        let light = |image: &gpui::BgraImage, p: Point<Pixels>| {
            let index = f32::from(p.y) as usize * WIDTH as usize + f32::from(p.x) as usize;
            image.pixels()[index][2]
        };
        assert!(light(&first, left) > light(&second, left));
        assert!(light(&first, right) < light(&second, right));
        click(&mut input, "Pointer light");
        input.simulate_mouse_move(left, None, mods);
        let dark = cx.capture_screenshot(window.into())?;
        assert!(light(&dark, left) < light(&first, left));
        click(&mut input, "Pointer light");
        click(&mut input, "Normals");
        let normals = cx.capture_screenshot(window.into())?;
        click(&mut input, "Offset");
        let displacement = cx.capture_screenshot(window.into())?;
        // At the left bevel the red (horizontal) component of the outward
        // normal points left, while the refracted ray bends right.
        assert!(light(&normals, left) < 100);
        assert!(light(&displacement, left) > 150);
        click(&mut input, "Glass");
        let slider = input.debug_bounds("Gain").unwrap();
        input.simulate_mouse_down(slider.center(), MouseButton::Left, mods);
        input.simulate_mouse_move(slider.right_center(), MouseButton::Left, mods);
        input.simulate_mouse_up(slider.right_center(), MouseButton::Left, mods);
        assert_eq!(window.update(&mut cx, |view, _, _| view.gain)?, 1.5);
        input.simulate_keystrokes("home");
        assert_eq!(window.update(&mut cx, |view, _, _| view.gain)?, 0.25);
        click(&mut input, "Reset");
        cx.update(|cx| cx.set_reduce_motion(false));
        let plus = input.debug_bounds("Increase amplitude").unwrap();
        input.simulate_mouse_down(plus.center(), MouseButton::Left, mods);
        cx.run_until_parked_with_frame();
        cx.advance_clock(std::time::Duration::from_millis(100));
        let pressed = cx.capture_screenshot(window.into())?;
        assert_eq!(input.debug_bounds("Increase amplitude"), Some(plus));
        assert_eq!(input.debug_bounds("card"), Some(panel));
        input.simulate_mouse_up(panel.center(), MouseButton::Left, mods);
        input.simulate_mouse_move(plus.center(), None, mods);
        cx.run_until_parked_with_frame();
        cx.advance_clock(std::time::Duration::from_secs(2));
        let released = cx.capture_screenshot(window.into())?;
        // Releasing outside cancels the click. The underlying waveform and
        // pointer position are identical; only the lens response can differ.
        assert_eq!(window.update(&mut cx, |view, _, _| view.gain)?, 1.);
        assert_ne!(
            light(&pressed, plus.top_center()),
            light(&released, plus.top_center())
        );
        cx.quit();
        Ok(())
    }

    #[test]
    fn live_controls_update_the_same_glass_panel() -> anyhow::Result<()> {
        let mut cx = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.open_headless_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            cx.new(|cx| Playground::new(window, cx, WindowBackgroundAppearance::Opaque))
        })?;
        let mut input = VisualTestContext::from_window(window.into(), &cx);
        input.simulate_scale_factor_change(1.);
        let inspector = window.update(&mut cx, |view, _, _| view.inspector.clone())?;
        let material = |cx: &TestAppContext| inspector.read_with(cx, |view, _| view.material);
        let clear = cx.capture_screenshot(window.into())?;
        let click = |input: &mut VisualTestContext, name| {
            let bounds = input.debug_bounds(name).expect("control bounds");
            input.simulate_click(bounds.center(), Modifiers::none());
        };
        click(&mut input, "Regular");
        let regular = cx.capture_screenshot(window.into())?;
        let center = input.debug_bounds("card").expect("panel").center();
        // Ignore ordinary changes to the inspector's preset selection.
        let stage_changed = |first: &gpui::BgraImage, second: &gpui::BgraImage| {
            first
                .pixels()
                .chunks_exact(WIDTH as usize)
                .zip(second.pixels().chunks_exact(WIDTH as usize))
                .any(|(a, b)| a[..(WIDTH - SIDEBAR) as usize] != b[..(WIDTH - SIDEBAR) as usize])
        };
        assert!(stage_changed(&clear, &regular));
        assert_eq!(material(&cx), liquid_glass().regular());
        click(&mut input, "Tinted");
        let tinted = cx.capture_screenshot(window.into())?;
        assert!(stage_changed(&regular, &tinted));
        click(&mut input, "Increase amplitude");
        assert_eq!(window.update(&mut cx, |view, _, _| view.gain)?, 1.25);
        let track = input.debug_bounds("Frost").expect("slider");
        input.simulate_mouse_down(track.center(), MouseButton::Left, Modifiers::none());
        input.simulate_mouse_move(track.top_right(), MouseButton::Left, Modifiers::none());
        input.simulate_mouse_up(track.top_right(), MouseButton::Left, Modifiers::none());
        assert_eq!(material(&cx).frost, px(32.));
        input.simulate_keystrokes("left");
        assert_eq!(material(&cx).frost, px(31.));
        click(&mut input, "Clear");
        click(&mut input, "Mint");
        assert_eq!(material(&cx).tint, Some(rgb(ACCENT).into()));
        let end = point(px(481.), px(90.));
        input.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
        input.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        input.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.capture_screenshot(window.into())?;
        assert_eq!(
            input.debug_bounds("card").expect("moved panel").center(),
            end
        );
        click(&mut input, "Toggle playback");
        assert!(window.update(&mut cx, |view, _, _| view.playback.is_playing())?);
        let first = cx.capture_screenshot(window.into())?;
        let renders = inspector.read_with(&cx, |view, _| view.renders);
        cx.advance_clock(std::time::Duration::from_millis(100));
        let second = cx.capture_screenshot(window.into())?;
        assert!(stage_changed(&first, &second), "plot stopped animating");
        assert_eq!(inspector.read_with(&cx, |view, _| view.renders), renders);
        click(&mut input, "Reset");
        assert_eq!(material(&cx), liquid_glass().clear());
        assert!(window.update(&mut cx, |view, _, _| view.position.is_none())?);
        cx.capture_screenshot(window.into())?;
        assert_eq!(
            input.debug_bounds("card").expect("reset panel").center(),
            center
        );
        cx.quit();
        Ok(())
    }

    #[cfg(feature = "wayland")]
    #[test]
    #[ignore = "requires a graphical Wayland session"]
    fn transparent_layers_preserve_the_panel_and_foreground() -> anyhow::Result<()> {
        let mut cx = gpui::VisualTestAppContext::new(gpui_platform::visual_test_platform());
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.open_offscreen_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
            cx.new(|cx| Playground::new(window, cx, WindowBackgroundAppearance::Transparent))
        })?;
        let clear = cx.capture_screenshot(window.into())?;
        window.update(&mut cx, |view, _, cx| {
            view.inspector.update(cx, |inspector, cx| {
                inspector.material = inspector.material.tint(rgb(0xff739d));
                cx.notify();
            });
        })?;
        let tinted = cx.capture_screenshot(window.into())?;
        let mut background = 0;
        let mut changed = 0;
        let mut foreground = 0;
        for (a, b) in clear.pixels().iter().zip(tinted.pixels()) {
            if a[3] == 64 && a == b {
                background += 1;
            }
            if a[3] < 200 && b[3] > a[3] && b[2] > a[2] {
                changed += 1;
            }
            if *a == [255, 248, 245, 255] {
                assert_eq!(a, b, "tint leaked into foreground text");
                foreground += 1;
            }
        }
        assert!(foreground > 50, "missing text");
        assert!(background > clear.pixels().len() / 3, "panel became opaque");
        assert!(
            changed > 1000,
            "changing the main material had no visible effect"
        );
        Ok(())
    }
}

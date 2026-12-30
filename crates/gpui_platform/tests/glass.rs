//! Exercise glass through real GPUI layout, paint, batching and GPU readback.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

use anyhow::Result;
use gpui::{
    BgraImage, Bounds, Context, Entity, GlassMaterial, GlassShape, Render, StyleRefinement,
    TestAppContext, Window, div, glass_container, glass_group, liquid_glass, point, prelude::*, px,
    rgb, size,
};
#[cfg(target_os = "linux")]
use gpui::{GlassDebug, GlassInteraction};

const WIDTH: usize = 288;

struct Layers {
    lower: Option<GlassMaterial>,
    upper: Option<GlassMaterial>,
}

impl Render for Layers {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The second lens is a child of the first, but extends past it. The
        // white stripe is behind the second lens only; green is above both.
        div()
            .size_full()
            .bg(rgb(0x202020))
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(16.))
                    .w(px(160.))
                    .h(px(128.))
                    .rounded(px(24.))
                    .when_some(self.lower, |d, glass| d.material(glass))
                    .child(
                        div()
                            .absolute()
                            .top(px(19.))
                            .w(px(256.))
                            .h(px(4.))
                            .bg(gpui::white()),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(96.))
                            .w(px(160.))
                            .h(px(128.))
                            .rounded(px(24.))
                            .when_some(self.upper, |d, glass| d.material(glass)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .top(px(112.))
                    .w(px(272.))
                    .h(px(6.))
                    .bg(rgb(0x00ff00)),
            )
    }
}

fn pixel(image: &BgraImage, x: usize, y: usize) -> [u8; 4] {
    image.pixels()[y * WIDTH + x]
}

#[test]
fn nested_lenses_use_distinct_backdrops_and_uniforms() -> Result<()> {
    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let window = cx.open_headless_window(size(px(WIDTH as f32), px(160.)), |_, cx| {
        cx.new(|_| Layers {
            lower: None,
            upper: None,
        })
    })?;
    cx.platform()
        .window(window.into())
        .expect("open test window")
        .simulate_scale_factor_change(1.);
    let mut draw = |lower, upper| -> Result<BgraImage> {
        window.update(&mut cx, |layers, _, cx| {
            layers.lower = lower;
            layers.upper = upper;
            cx.notify();
        })?;
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx);
            window.render_to_image()
        })?
    };

    let red = Some(
        liquid_glass()
            .clear()
            .tint(gpui::red())
            .fallback(gpui::red()),
    );
    let blue = Some(
        liquid_glass()
            .clear()
            .tint(gpui::blue())
            .fallback(gpui::blue()),
    );
    let plain = draw(None, None)?;
    let left = draw(red, None)?;
    let right = draw(None, blue)?;
    let both = draw(red, blue)?;
    assert!(
        plain == draw(None, None)?,
        "glass leaked into a later frame"
    );
    assert!(both == draw(red, blue)?, "glass retained stale pixels");

    for x in 8..280 {
        assert_eq!(pixel(&both, x, 115), [0, 255, 0, 255], "foreground at {x}");
    }
    assert_eq!(pixel(&both, 17, 17), pixel(&plain, 17, 17));
    assert_eq!(pixel(&both, 64, 80), pixel(&left, 64, 80));
    assert_eq!(pixel(&both, 224, 80), pixel(&right, 224, 80));
    assert_eq!(
        pixel(&both, 64, 36),
        [255; 4],
        "lower glass sampled later ink"
    );

    let [b, g, r, _] = pixel(&both, 64, 80);
    assert!(r > b && r > g, "first lens lost its red tint");
    let [b, g, r, _] = pixel(&both, 224, 80);
    assert!(b > r && b > g, "second lens lost its blue tint");
    #[cfg(target_os = "linux")]
    {
        let [b, g, r, _] = pixel(&both, 144, 80);
        assert!(r > g && b > g, "overlap must include both tints");
        assert!(
            (18..35).any(|y| pixel(&both, 192, y)[1] > 120),
            "upper lens did not bend the white stripe"
        );

        // Change only the upper lens, never its geometry or the lower scene.
        // Each knob must affect the optical output, not merely the Rust value.
        let clear = liquid_glass().clear();
        let baseline = draw(red, Some(clear))?;
        for (name, adjusted) in [
            ("depth", clear.depth(px(4.))),
            ("frost", clear.frost(px(10.))),
            ("refraction", clear.refraction(0.)),
            ("dispersion", clear.dispersion(1.)),
            ("specular", clear.specular(0.)),
            ("rim", clear.rim(0.)),
            ("tint", clear.tint(gpui::blue())),
        ] {
            let result = draw(red, Some(adjusted))?;
            assert!(baseline != result, "{name} did not affect the lens");
            for y in 0..160 {
                assert_eq!(
                    pixel(&result, 64, y),
                    pixel(&baseline, 64, y),
                    "{name} leaked into the first lens"
                );
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    assert_eq!(pixel(&both, 144, 80), [255, 0, 0, 255], "opaque fallback");
    cx.quit();
    Ok(())
}

struct Compound {
    gap: f32,
    distance: f32,
    material: GlassMaterial,
    renders: usize,
    layout: bool,
}

impl Render for Compound {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        if self.layout {
            // No shape bounds or input plumbing. Use ordinary flex layout.
            return glass_container()
                .fusion_distance(px(self.distance))
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(self.gap))
                .children(["minus", "plus"].map(|id| {
                    div()
                        .id(id)
                        .size(px(96.))
                        .flex_none()
                        .rounded_full()
                        .material(self.material)
                }))
                .child(foreground_stripe());
        }
        let offset = 48. + self.gap / 2.;
        let shapes = [-offset, offset].map(|dx| {
            let bounds = Bounds::centered_at(point(px(128. + dx), px(64.)), size(px(96.), px(96.)));
            GlassShape::new(bounds, px(48.))
        });
        div()
            .relative()
            .size_full()
            .child(glass_group(self.material, shapes).fusion_distance(px(self.distance)))
            .child(foreground_stripe())
    }
}

fn foreground_stripe() -> gpui::Div {
    div()
        .absolute()
        .top(px(70.))
        .w_full()
        .h(px(2.))
        .bg(rgb(0x00ff00))
}

#[test]
fn glass_container_does_not_reorder_paint_or_absorb_a_fading_control() -> Result<()> {
    struct Row {
        automatic: bool,
        gap: f32,
        opacity: Option<f32>,
    }
    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let material = liquid_glass()
                .clear()
                .tint(gpui::red())
                .fallback(gpui::red());
            let lens = |x| {
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(24.))
                    .size(px(80.))
                    .rounded_full()
                    .material(material)
            };
            let second_x = 104. + self.gap;
            div().size_full().bg(rgb(0x202020)).child(
                div()
                    .size_full()
                    .when(self.automatic, |row| row.fusion_distance(px(32.)))
                    .child(lens(24.))
                    .when(self.opacity.is_none(), |row| {
                        row.child(
                            div()
                                .absolute()
                                .top(px(35.))
                                .left(px(second_x))
                                .w(px(80.))
                                .h(px(4.))
                                .bg(gpui::white()),
                        )
                    })
                    .child(
                        lens(second_x)
                            .when_some(self.opacity, |lens, opacity| lens.opacity(opacity)),
                    ),
            )
        }
    }

    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let window = cx.open_headless_window(size(px(WIDTH as f32), px(128.)), |_, cx| {
        cx.new(|_| Row {
            automatic: false,
            gap: 0.,
            opacity: None,
        })
    })?;
    cx.platform()
        .window(window.into())
        .unwrap()
        .simulate_scale_factor_change(1.);
    let mut draw = |automatic, gap, opacity| -> Result<_> {
        window.update(&mut cx, |row, _, cx| {
            *row = Row {
                automatic,
                gap,
                opacity,
            };
            cx.notify();
        })?;
        cx.capture_screenshot(window.into())
    };
    // The stripe is part of the second lens's backdrop even with a small
    // gap. A group spanning it would instead put the stripe on top.
    for gap in [8., 88.] {
        let plain = draw(false, gap, None)?;
        assert!(
            plain == draw(true, gap, None)?,
            "reordered sibling at {gap}px"
        );
        assert_ne!(pixel(&plain, (144. + gap) as usize, 36), [255; 4]);
    }
    // Moving a nearly transparent lens onto an opaque one must not change
    // the opaque lens's silhouette or halve its opacity.
    for opacity in [1., 0.5, 0.01, 0.] {
        assert!(draw(false, -80., Some(opacity))? == draw(true, -80., Some(opacity))?);
    }
    cx.quit();
    Ok(())
}

struct Backdrop {
    glass: Entity<Compound>,
    stripe: bool,
    opacity: f32,
    surrounding_lenses: bool,
}

impl Render for Backdrop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x202020))
            .when(self.stripe, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(66.))
                        .h(px(2.))
                        .w_full()
                        .bg(gpui::white()),
                )
            })
            .when(self.surrounding_lenses, |d| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .material(liquid_glass().clear().tint(gpui::blue())),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(16.))
                    .w(px(256.))
                    .h(px(128.))
                    .overflow_hidden()
                    .opacity(self.opacity)
                    .child(
                        self.glass
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
            )
            .when(self.surrounding_lenses, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(128.))
                        .top(px(58.))
                        .size(px(32.))
                        .material(liquid_glass().clear().tint(rgb(0x00ff00))),
                )
            })
    }
}

#[test]
fn compound_lens_fuses_before_contact_and_replays_over_live_paint() -> Result<()> {
    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let material = liquid_glass()
        .clear()
        .frost(px(0.))
        .tint(gpui::red())
        .fallback(gpui::red());
    let glass = cx.new(|_| Compound {
        gap: 16.,
        distance: 0.,
        material,
        renders: 0,
        layout: false,
    });
    let window = cx.open_headless_window(size(px(WIDTH as f32), px(160.)), |_, cx| {
        cx.new(|_| Backdrop {
            glass: glass.clone(),
            stripe: false,
            opacity: 1.,
            surrounding_lenses: false,
        })
    })?;
    cx.platform()
        .window(window.into())
        .unwrap()
        .simulate_scale_factor_change(1.);
    let draw = |cx: &mut TestAppContext, gap, distance, material| -> Result<BgraImage> {
        glass.update(cx, |view, cx| {
            view.gap = gap;
            view.distance = distance;
            view.material = material;
            cx.notify();
        });
        cx.capture_screenshot(window.into())
    };

    let plain = [32, 32, 32, 255];
    let separate = draw(&mut cx, 16., 8., material)?;
    let bridge = draw(&mut cx, 16., 54., material)?;
    let moved = draw(&mut cx, 80., 32., material)?;
    glass.update(&mut cx, |view, _| view.layout = true);
    assert!(
        bridge == draw(&mut cx, 16., 54., material)?,
        "flex children must match the explicit group"
    );
    assert!(
        moved == draw(&mut cx, 80., 32., material)?,
        "reflow left a bridge or lost the parent clip"
    );
    glass.update(&mut cx, |view, _| view.layout = false);
    assert_eq!(pixel(&separate, 144, 80), plain);
    assert_eq!(pixel(&moved, 144, 80), plain, "bridge survived separation");
    assert_eq!(pixel(&moved, 15, 80), plain, "leaked left of the clip");
    assert_eq!(pixel(&moved, 272, 80), plain, "leaked right of the clip");
    assert_ne!(pixel(&moved, 16, 80), plain);
    assert_ne!(pixel(&moved, 271, 80), plain);
    assert!(separate == draw(&mut cx, 16., 8., material)?);
    for x in 16..272 {
        assert_eq!(pixel(&bridge, x, 86), [0, 255, 0, 255], "foreground at {x}");
    }

    #[cfg(not(target_os = "linux"))]
    {
        assert!(bridge == separate, "fallback must not paint a bridge");
        assert_eq!(pixel(&bridge, 88, 80), [0, 0, 255, 255]);
        window.update(&mut cx, |root, _, cx| {
            root.opacity = 0.5;
            cx.notify();
        })?;
        let overlap = draw(&mut cx, -32., 32., material)?;
        // The unsupported backend paints two ordinary translucent quads.
        assert!(pixel(&overlap, 144, 80)[2] > pixel(&overlap, 96, 80)[2]);
    }
    #[cfg(target_os = "linux")]
    {
        // Once outside the reach of attraction even the facing rims must
        // look like isolated glass, not just the midpoint of the gap.
        for gap in [33., 36., 40., 48.] {
            let isolated = draw(&mut cx, gap, 0., material)?;
            let distant = draw(&mut cx, gap, 32., material)?;
            for (a, b) in isolated.pixels().iter().zip(distant.pixels()) {
                assert!(
                    a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1),
                    "gap {gap}"
                );
            }
        }
        let red = pixel(&bridge, 144, 80);
        assert!(red[2] > 100 && red[0] < 45, "no bridge: {red:?}");
        assert_eq!(pixel(&bridge, 144, 40), plain, "bridge is a rectangle");
        let overlap = draw(&mut cx, -32., 32., material)?;
        // One coat of tint and no interior rim where the circles overlap.
        for x in 124..164 {
            assert_eq!(
                pixel(&overlap, x, 80),
                pixel(&overlap, 96, 80),
                "seam at {x}"
            );
        }

        let debug = |mode| {
            material.with_interaction(GlassInteraction {
                debug: mode,
                ..Default::default()
            })
        };
        // A hard union still has one optical center in the overlap. The
        // displacement must not jump between two magnification origins.
        let hard = draw(&mut cx, -32., 0., debug(GlassDebug::Displacement))?;
        let offset = |x| pixel(&hard, x, 80)[2];
        assert!(offset(143).abs_diff(offset(144)) <= 3);
        let normals = draw(&mut cx, 16., 54., debug(GlassDebug::Normals))?;
        let offsets = draw(&mut cx, 16., 54., debug(GlassDebug::Displacement))?;
        // The top of the neck bends light inward. The horizontal component
        // goes smoothly through zero, rather than switching lenses abruptly.
        assert!(pixel(&normals, 144, 56)[1] < 100);
        assert!(pixel(&offsets, 144, 56)[1] > 136);
        for x in 134..154 {
            let red = |x| pixel(&normals, x, 56)[2];
            assert!(red(x).abs_diff(red(x + 1)) < 12, "normal flipped at {x}");
        }
        // From here on, replay a cached layout-derived pair, not manually
        // positioned shapes. Both routes must submit the same surface.
        glass.update(&mut cx, |view, _| view.layout = true);
        let before = draw(&mut cx, 16., 54., material)?;
        assert!(before == bridge);
        let renders = glass.read_with(&cx, |view, _| view.renders);
        window.update(&mut cx, |root, _, cx| {
            root.stripe = true;
            cx.notify();
        })?;
        let refracted = cx.capture_screenshot(window.into())?;
        assert_eq!(
            glass.read_with(&cx, |view, _| view.renders),
            renders,
            "did not replay"
        );
        assert!(
            (47..66).any(|y| pixel(&refracted, 144, y)[1] > 100),
            "the bridge didn't refract the new white stripe"
        );
        window.update(&mut cx, |root, _, cx| {
            root.opacity = 0.5;
            cx.notify();
        })?;
        let faded = cx.capture_screenshot(window.into())?;
        let half_red = pixel(&faded, 144, 80)[2];
        assert!((half_red as i16 * 2 - red[2] as i16 - 32).abs() <= 2);

        // Change the backdrop order without rebuilding the compound lens.
        // The top green lens must transmit both the red bridge and blue base.
        window.update(&mut cx, |root, _, cx| {
            root.opacity = 1.;
            root.stripe = false;
            cx.notify();
        })?;
        let single = draw(&mut cx, 16., 54., material.frost(px(4.)))?;
        let renders = glass.read_with(&cx, |view, _| view.renders);
        window.update(&mut cx, |root, _, cx| {
            root.surrounding_lenses = true;
            cx.notify();
        })?;
        let stacked = cx.capture_screenshot(window.into())?;
        assert_eq!(glass.read_with(&cx, |view, _| view.renders), renders);
        let [blue, green, red, _] = pixel(&stacked, 144, 78);
        assert!(
            blue > 40 && green > 80 && red > 55,
            "lost a layer: {blue} {green} {red}"
        );
        assert_ne!(pixel(&single, 144, 78), pixel(&stacked, 144, 78));
        window.update(&mut cx, |root, _, cx| {
            root.stripe = true;
            cx.notify();
        })?;
        let patterned = cx.capture_screenshot(window.into())?;
        assert_eq!(glass.read_with(&cx, |view, _| view.renders), renders);
        assert!((60..74).any(|y| pixel(&patterned, 144, y) != pixel(&stacked, 144, y)));
    }
    cx.quit();
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn separated_members_retain_their_own_optics() -> Result<()> {
    use gpui::GlassInput;

    struct Controls {
        hover: bool,
        reverse: bool,
    }
    impl Render for Controls {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut shapes = [0, 1].map(|i| {
                let bounds = Bounds::new(
                    point(px(16. + 160. * i as f32), px(24.)),
                    size(px(96.), px(96.)),
                );
                let input = if self.hover && i == 0 {
                    GlassInput::Hovered
                } else {
                    GlassInput::Idle
                };
                GlassShape::new(bounds, px(48.)).respond(("control", i as usize), input)
            });
            if self.reverse {
                shapes.reverse();
            }
            div().size_full().bg(rgb(0x222222)).child(
                glass_group(liquid_glass().highlight(0.).elasticity(0.), shapes).id("controls"),
            )
        }
    }
    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    cx.update(|cx| cx.set_reduce_motion(true));
    let window = cx.open_headless_window(size(px(WIDTH as f32), px(144.)), |_, cx| {
        cx.new(|_| Controls {
            hover: false,
            reverse: false,
        })
    })?;
    cx.platform()
        .window(window.into())
        .unwrap()
        .simulate_scale_factor_change(1.);
    let mut draw = |hover, reverse| -> Result<_> {
        window.update(&mut cx, |controls, _, cx| {
            *controls = Controls { hover, reverse };
            cx.notify();
        })?;
        cx.capture_screenshot(window.into())
    };
    let rest = draw(false, false)?;
    let hover = draw(true, false)?;
    let reverse = draw(true, true)?;
    assert!(
        rest != hover,
        "pointer light disabled the rest of the hover response"
    );
    assert!(hover == reverse, "member order changed the active lens");
    for (row, original) in hover
        .pixels()
        .chunks_exact(WIDTH)
        .zip(rest.pixels().chunks_exact(WIDTH))
    {
        assert_eq!(
            row[WIDTH / 2..],
            original[WIDTH / 2..],
            "hover affected the idle lens"
        );
    }
    cx.quit();
    Ok(())
}

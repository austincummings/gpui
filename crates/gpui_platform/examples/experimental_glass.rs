//! Cached glass for Linux/wgpu. Move the pointer to slide the plot
//! under the cached lens. Click to cycle between full, half and zero opacity.
//! `cargo run -p gpui_platform --example experimental_glass --features experimental-glass,wayland`
//! `cargo test -p gpui_platform --example experimental_glass --features experimental-glass,test-support`
//!
//! Append `-- --transparent` to the run command for a Wayland acrylic panel.
//! Float it over another window. Drag the plot to move the panel, click the
//! button to pause/resume, press G to compare refraction and Esc to close.

#[path = "experimental_glass/panel.rs"]
mod panel;
#[path = "experimental_glass/waveform.rs"]
mod waveform;

use gpui::{
    App, Bounds, Context, Entity, MouseMoveEvent, PathBuilder, Pixels, Render, StyleRefinement,
    Window, WindowBounds, WindowOptions, canvas, div, fill, liquid_glass, point, prelude::*, px,
    rgb, size,
};
use waveform::plot;

const WIDTH: f32 = 720.;
const HEIGHT: f32 = 320.;
const LENS_WIDTH: f32 = 320.;
const LENS_HEIGHT: f32 = 88.;

#[derive(Default)]
struct Lens {
    #[cfg(test)]
    renders: usize,
}

impl Render for Lens {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        div()
            .size_full()
            .rounded_full()
            .material(liquid_glass().clear())
    }
}

struct Plot {
    lens: Entity<Lens>,
    phase: f32,
    opacity: f32,
    clip_width: Pixels,
    show_marker: bool,
}

impl Plot {
    fn new(_: &mut Window, cx: &mut App) -> Entity<Self> {
        let lens = cx.new(|_| Lens::default());
        cx.new(|_| Self {
            lens,
            phase: 0.,
            opacity: 1.,
            clip_width: px(LENS_WIDTH),
            show_marker: true,
        })
    }
}

// An opaque quad and a path *after* the lens exercise both the reverse opaque
// prepass and the path-tile cursor, which must continue after the plot curves.
fn marker() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            let center = bounds.center();
            let color = rgb(0x77ffda);
            window.paint_quad(fill(
                Bounds::new(center - point(px(2.), px(12.)), size(px(4.), px(24.))),
                color,
            ));
            let mut path = PathBuilder::stroke(px(3.));
            for (offset, height) in [(-12., 3.), (-6., 7.), (6., 8.), (12., 4.)] {
                path.move_to(center + point(px(offset), px(-height)));
                path.line_to(center + point(px(offset), px(height)));
            }
            window.paint_path(path.build().expect("signal marker"), color);
        },
    )
    .absolute()
    .left(px(30.))
    .size(px(32.))
}

impl Render for Plot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.phase;
        div()
            .id("plot")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x0c1d30))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.phase = event.position.x.into();
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.opacity = if this.opacity == 0. {
                    1.
                } else {
                    this.opacity - 0.5
                };
                cx.notify();
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        plot(bounds, phase, 1., [rgb(0x192f44), rgb(0x224055)], window)
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .relative()
                    .w(px(LENS_WIDTH))
                    .h(px(LENS_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .h_full()
                            .w(self.clip_width)
                            .overflow_hidden()
                            .opacity(self.opacity)
                            .child(
                                self.lens.clone().cached(
                                    StyleRefinement::default()
                                        .w(px(LENS_WIDTH))
                                        .h_full()
                                        .flex_shrink_0(),
                                ),
                            ),
                    )
                    .font_family("IBM Plex Sans")
                    .text_color(rgb(0xffffff))
                    .text_size(px(23.))
                    .child("Amplitude    1.50")
                    .when(self.show_marker, |this| this.child(marker())),
            )
    }
}

fn main() {
    let transparent = std::env::args_os().any(|arg| arg == "--transparent");
    gpui_platform::application().run(move |cx| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        if transparent {
            panel::open(cx);
            return;
        }
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(WIDTH), px(HEIGHT)),
                    cx,
                ))),
                ..Default::default()
            },
            Plot::new,
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(all(test, target_os = "linux", feature = "test-support"))]
mod tests {
    use super::*;
    use gpui::{BgraImage, Modifiers, TestAppContext, VisualTestContext, WindowHandle};

    fn capture(
        cx: &mut TestAppContext,
        window: WindowHandle<Plot>,
        change: impl FnOnce(&mut Plot),
    ) -> anyhow::Result<BgraImage> {
        window.update(cx, |plot, _, cx| {
            change(plot);
            cx.notify();
        })?;
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx);
            window.render_to_image()
        })?
    }

    #[test]
    fn cached_lens_reads_this_frame_and_only_the_backdrop() -> anyhow::Result<()> {
        let mut cx = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                "../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"
            ))])?;
        let window = cx.open_headless_window(size(px(WIDTH), px(HEIGHT)), Plot::new)?;
        let mut input = VisualTestContext::from_window(window.into(), &cx);
        let lens = window.update(&mut cx, |plot, _, _| plot.lens.clone())?;
        let renders = |cx: &TestAppContext| cx.read_entity(&lens, |lens, _| lens.renders);

        for scale in [1., 1.25] {
            input.simulate_scale_factor_change(scale);
            // Entering the window triggers a full refresh. Measure reuse on
            // the subsequent move, when only the plot changes.
            input.simulate_mouse_move(point(px(1.), px(40.)), None, Modifiers::none());
            let initial = capture(&mut cx, window, |plot| {
                plot.phase = 0.;
                plot.clip_width = px(LENS_WIDTH);
                plot.opacity = 1.;
                plot.show_marker = true;
            })?;
            let before = renders(&cx);
            input.simulate_mouse_move(point(px(64.), px(40.)), None, Modifiers::none());
            let moved = cx.capture_screenshot(window.into())?;
            assert!(initial != moved, "pointer motion did not move the plot");
            assert_eq!(renders(&cx), before, "moving the plot rebuilt the lens");
            input.update(|window, _| window.refresh());
            let fresh = capture(&mut cx, window, |_| {})?;
            assert!(renders(&cx) > before);
            assert!(moved == fresh, "stale cached backdrop");

            // A later opaque quad must not appear in the lens's source texture.
            let unmarked = capture(&mut cx, window, |plot| plot.show_marker = false)?;
            let cursor = point(px(64.), px(40.));
            input.simulate_click(cursor, Modifiers::none());
            let half = cx.capture_screenshot(window.into())?;
            input.simulate_click(cursor, Modifiers::none());
            let flat = cx.capture_screenshot(window.into())?;
            let clipped = capture(&mut cx, window, |plot| {
                plot.opacity = 1.;
                plot.clip_width = px(LENS_WIDTH / 2.);
            })?;
            let empty = capture(&mut cx, window, |plot| plot.clip_width = px(0.))?;
            assert!(flat == empty, "an empty clip must be a no-op");
            assert_eq!(
                unmarked.size(),
                size(
                    gpui::DevicePixels((WIDTH * scale) as i32),
                    gpui::DevicePixels((HEIGHT * scale) as i32),
                )
            );
            let width = (WIDTH * scale) as usize;
            let center_x = (WIDTH - LENS_WIDTH) / 2. + 46.;
            let mut solid_ink = 0;
            let mut bent = 0;
            let mut marker = 0;
            for (i, &color) in unmarked.pixels().iter().enumerate() {
                let x = (i % width) as f32 / scale;
                let y = (i / width) as f32 / scale;
                let plain = flat.pixels()[i];
                let dx = ((x - WIDTH / 2.).abs() - (LENS_WIDTH - LENS_HEIGHT) / 2.).max(0.);
                if dx.hypot(y - HEIGHT / 2.) > LENS_HEIGHT / 2. + 2. {
                    assert_eq!(color, plain, "changed outside the lens at {x},{y}");
                }
                let expected = if x < WIDTH / 2. { color } else { plain };
                assert_eq!(clipped.pixels()[i], expected, "clip at {x},{y}");
                if color != moved.pixels()[i] {
                    assert!(
                        (x - center_x).abs() <= 15. && (y - HEIGHT / 2.).abs() <= 13.,
                        "marker leaked at {x},{y}"
                    );
                    marker += 1;
                }
                for (channel, &value) in color.iter().enumerate() {
                    let average = (u16::from(value) + u16::from(plain[channel])) / 2;
                    assert!(
                        half.pixels()[i][channel].abs_diff(average as u8) <= 2,
                        "opacity at {x},{y}"
                    );
                }
                if plain == [255; 4] {
                    assert_eq!(color, plain, "foreground text changed");
                    solid_ink += 1;
                }
                // A bright cyan wave has moved onto previously dark pixels,
                // well away from the rim and foreground glyphs.
                if (250.0..470.0).contains(&x)
                    && (122.0..140.0).contains(&y)
                    && plain[0] < 90
                    && color[0] > 150
                    && color[1] > 125
                    && color != initial.pixels()[i]
                {
                    bent += 1;
                }
            }
            assert!(
                marker > 160 && solid_ink > 100 && bent > 10,
                "marker={marker}, ink={solid_ink}, bent={bent}"
            );
        }
        cx.quit();
        Ok(())
    }
}

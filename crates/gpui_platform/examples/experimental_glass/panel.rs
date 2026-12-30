//! The compositor sees a normal transparent toplevel. Only the plot and the
//! panel tint are in GPUI's backdrop; the desktop never enters this shader.

use super::{HEIGHT, LENS_HEIGHT, LENS_WIDTH, WIDTH, marker, plot, waveform::Playback};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render, Role, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, canvas, div,
    liquid_glass, prelude::*, px, rgba, size,
};

pub(super) fn open(cx: &mut App) {
    cx.open_window(
        WindowOptions {
            app_id: Some("glass-app".into()),
            window_background: WindowBackgroundAppearance::Transparent,
            titlebar: None,
            window_decorations: Some(WindowDecorations::Server),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(WIDTH), px(HEIGHT)),
                cx,
            ))),
            window_min_size: Some(size(px(360.), px(180.))),
            ..Default::default()
        },
        Panel::new,
    )
    .detach_and_log_err(cx);
    cx.activate(true);
}

struct Panel {
    button: FocusHandle,
    playback: Playback,
    refract: bool,
}

impl Panel {
    fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        window.set_window_title("Glass · Waveform");
        let button = cx.focus_handle();
        button.focus(window, cx);
        cx.new(|cx| Self {
            button,
            playback: Playback::new(cx),
            refract: true,
        })
    }

    fn button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let label = if self.playback.is_playing() {
            "Pause plot"
        } else {
            "Play plot"
        };
        div()
            .id("playback")
            .track_focus(&self.button)
            .role(Role::Button)
            .aria_label(label)
            .block_mouse_except_scroll()
            .relative()
            .w(px(LENS_WIDTH))
            .h(px(LENS_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded_full()
            .when(self.refract, |button| {
                button.material(liquid_glass().clear())
            })
            // Keep the same contrast layer in both modes so G isolates the optics.
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded_full()
                    .bg(rgba(0x0b0d1150)),
            )
            .child(marker())
            .text_size(px(23.))
            .text_color(gpui::white())
            .hover(|style| style.text_color(gpui::rgb(0xcafff3)))
            .active(|style| style.text_color(gpui::rgb(0x77ffda)))
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.playback.toggle(cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.is_held || event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "g" => {
                        this.refract = !this.refract;
                        cx.notify();
                    }
                    "escape" => window.remove_window(),
                    _ => {}
                }
            }))
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.playback.phase(window, cx);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b0d1140))
            .font_family("IBM Plex Sans")
            .child(
                div()
                    .absolute()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.prevent_default();
                        window.start_window_move();
                    })
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                plot(
                                    bounds,
                                    phase,
                                    1.,
                                    [rgba(0xeef5ff14), rgba(0xeef5ff20)],
                                    window,
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(self.button(cx))
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    feature = "test-support",
    feature = "wayland"
))]
mod tests {
    use super::*;
    use gpui::{Modifiers, VisualTestAppContext, point};

    // The headless renderer clears to opaque black. Use a real Wayland surface,
    // but read only the client's own buffer, before compositor effects.
    #[test]
    #[ignore = "requires a graphical Wayland session"]
    fn transparent_plot_refracts_color_and_coverage_together() -> anyhow::Result<()> {
        let mut cx = VisualTestAppContext::new(gpui_platform::visual_test_platform());
        let handle = cx.open_offscreen_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
            Panel::new(window, cx)
        })?;
        let window = handle.into();
        cx.simulate_click(
            window,
            point(px(WIDTH / 2.), px(HEIGHT / 2.)),
            Modifiers::none(),
        );
        assert!(!handle.update(&mut cx, |panel, _, _| panel.playback.is_playing())?);
        // A keystroke clears the hover highlight. Compare both renders with
        // the pointer off the button so the foreground is identical.
        cx.simulate_mouse_move(window, point(px(20.), px(20.)), None, Modifiers::none());
        let glass = cx.capture_screenshot(window)?;
        cx.simulate_keystrokes(window, "g");
        let flat = cx.capture_screenshot(window)?;
        assert_eq!(glass.size(), flat.size());
        let mut displaced = 0;
        let mut vacated = 0;
        let mut ink = 0;
        let mut clear = 0;
        for (lens, plain) in glass.pixels().iter().zip(flat.pixels()) {
            if plain[3] == 64 && lens == plain {
                clear += 1;
            }
            if *plain == [255; 4] {
                assert_eq!(lens, plain, "foreground label changed");
                ink += 1;
            }
            // An opaque wave must carry its alpha into the neighboring
            // translucent region. Keeping the old alpha leaves a ghost line.
            if lens[3] > 220 && plain[3] < 160 && lens[0] > 100 && lens[1] > 100 {
                displaced += 1;
            }
            if plain[3] > 220 && lens[3] < 160 && plain[0] > 100 && plain[1] > 100 {
                vacated += 1;
            }
        }
        assert!(
            clear > glass.pixels().len() / 2,
            "lost the 25% panel background"
        );
        assert!(ink > 50, "missing foreground text");
        assert!(displaced > 10, "no refracted waveform coverage");
        assert!(vacated > 10, "waveform left opaque pixels behind");
        cx.simulate_keystrokes(window, "g");
        assert!(
            cx.capture_screenshot(window)? == glass,
            "stale lens after toggle"
        );
        cx.simulate_keystrokes(window, "space");
        assert!(handle.update(&mut cx, |panel, _, _| panel.playback.is_playing())?);
        cx.simulate_keystrokes(window, "escape");
        assert!(handle.entity(&cx).is_err());
        Ok(())
    }
}

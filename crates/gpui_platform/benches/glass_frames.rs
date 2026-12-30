//! Render the actual animated playground, including three small controls and
//! the scrolling plot. The headless target excludes desktop composition and
//! display pacing. Each iteration is a burst of four animation frames.
//! Look at GPU frame time as well as CPU submission time.
//! `timeout 240s cargo bench -p gpui_platform --features bench-support,experimental-glass --bench glass_frames`

#[cfg(target_os = "linux")]
#[path = "../examples/glass_playground.rs"]
#[expect(
    dead_code,
    reason = "The benchmark replaces the example's main function"
)]
mod playground;

#[cfg(target_os = "linux")]
#[gpui::bench(inputs = [960, 2560, 3440], input_name = "width", group = "Glass", fps = 120)]
fn animation(width: &u32, cx: &mut gpui::BenchAppContext) {
    frames(*width, Workload::Playback, cx);
}

#[cfg(target_os = "linux")]
#[gpui::bench(inputs = [960, 2560, 3440], input_name = "width", group = "Glass drag", fps = 144)]
fn drag(width: &u32, cx: &mut gpui::BenchAppContext) {
    frames(*width, Workload::Drag, cx);
}

#[cfg(target_os = "linux")]
#[gpui::bench(inputs = [960, 2560, 3440], input_name = "width", group = "Glass fusion", fps = 144)]
fn fusion(width: &u32, cx: &mut gpui::BenchAppContext) {
    frames(*width, Workload::Fusion, cx);
}

#[cfg(target_os = "linux")]
#[derive(PartialEq)]
enum Workload {
    Playback,
    Drag,
    Fusion,
}

#[cfg(target_os = "linux")]
fn frames(width: u32, workload: Workload, cx: &mut gpui::BenchAppContext) {
    use gpui::{WindowBackgroundAppearance, px, size};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;

    // Finish off-center so the final scene proves that the drag actually
    // moved the panel rather than just moving the pointer over a fixed lens.
    const FRAMES: u64 = 4;
    let (page, offsets) = match workload {
        Workload::Playback => (playground::Page::Optics, None),
        Workload::Drag => (playground::Page::Optics, Some([-32., 0., 32., 16.])),
        // Pull the left control apart, rejoin, then overlap. End with a
        // small gap so both controls contribute to the visible bridge.
        Workload::Fusion => (playground::Page::Fusion, Some([-64., 0., 32., 8.])),
    };
    let viewport = size(
        px(width as f32),
        px(if width == 960 { 584. } else { 1440. }),
    );
    cx.update(|cx| cx.set_reduce_motion(false));
    let mut window = cx.add_empty_window();
    window.simulate_scale_factor_change(1.);
    window.simulate_resize(viewport);
    window.update(|window, cx| {
        window.replace_root(cx, |window, cx| {
            playground::Playground::on_page(
                window,
                cx,
                WindowBackgroundAppearance::Transparent,
                page,
            )
        });
    });
    cx.run_until_idle();

    let center = window.update(|window, _| {
        let panel = window.rendered_scene().experimental_glass()[0].bounds;
        panel.center().map(|v| px(v.0))
    });
    if offsets.is_some() {
        window.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position: center,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        });
        cx.run_until_idle();
    }

    // Playback requests the next frame itself. Bound the number of submissions
    // between GPU query drains, even on adapters much slower than the CPU.
    let before = window.update(|window, _| {
        window
            .frame_duration_snapshot()
            .draw_duration_histogram
            .len()
    });
    let mut sessions = 0;
    cx.bench_renderer_session(
        Duration::from_secs(15),
        |_| {
            sessions += 1;
            let stop = Arc::new(AtomicBool::new(false));
            (stop.clone(), window.window_handle(), stop)
        },
        |stop, turn, window, cx| {
            if turn == FRAMES {
                stop.store(true, Ordering::Release);
            } else if let Some(offsets) = offsets {
                let dx = offsets[turn as usize];
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: center + gpui::point(px(dx), px(0.)),
                        pressed_button: Some(gpui::MouseButton::Left),
                        modifiers: gpui::Modifiers::default(),
                    }),
                    cx,
                );
            }
        },
    );
    window.update(|window, _| {
        let draws = window
            .frame_duration_snapshot()
            .draw_duration_histogram
            .len()
            - before;
        assert!(
            draws >= sessions * FRAMES,
            "only {draws} draws over {sessions} animations"
        );
        assert_eq!(window.viewport_size(), viewport);
        assert_eq!(window.scale_factor(), 1.);
        let scene = window.rendered_scene();
        let glass = scene.experimental_glass();
        let panel = &glass[0];
        if workload == Workload::Fusion {
            assert_eq!(glass.len(), 2, "one group and the playback button");
            let group = panel.fusion.as_ref().expect("missing fused controls");
            let right = group.companions[0].bounds;
            assert!(!right.is_empty());
            assert!(right.left() - panel.bounds.right() < group.distance * 0.5);
        } else {
            assert_eq!(glass.len(), 4);
        }
        if let Some(offsets) = offsets {
            assert!(panel.highlight > 0. && panel.pressure > 0.);
            assert!(panel.bounds.center().x > center.x.scale(1.));
            assert_eq!(panel.contact.x, (center.x + px(offsets[3])).scale(1.));
        }
        assert!(scene.paths.len() >= 2, "missing waveform");
        assert!(!scene.monochrome_sprites.is_empty() || !scene.subpixel_sprites.is_empty());
    });
}

#[cfg(target_os = "linux")]
gpui::bench_group! {
    name = benches;
    config = criterion::Criterion::default()
        .sample_size(10)
        .warm_up_time(std::time::Duration::from_millis(500))
        .measurement_time(std::time::Duration::from_secs(2))
        .without_plots();
    targets = animation, drag, fusion
}
#[cfg(target_os = "linux")]
gpui::bench_main!(benches);

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The glass benchmark needs the Linux headless wgpu renderer.");
}

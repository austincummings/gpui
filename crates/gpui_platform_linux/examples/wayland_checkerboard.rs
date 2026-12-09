//! Run on Wayland with `cargo run -p gpui_platform_linux --example wayland_checkerboard`.
//! Try a 125% display scale. Scroll until the gold top stripe disappears, then drag
//! the divider with the menu open. The pattern should stay clipped at the pane edge,
//! with square checks all the way to the last visible row (not vertical stripes).
//! Each board scrolls independently. A blinking stripe is presented by each child
//! even when GPUI is idle. Open the menu across both boards and compare click counts.

cfg_select! {
    any(target_os = "linux", target_os = "freebsd") => {
        #[path = "wayland_checkerboard/demo.rs"]
        mod demo;

        fn main() {
            demo::run();
        }
    }
    _ => {
        fn main() {
            eprintln!("This example requires Wayland.");
        }
    }
}

# gpui_platform

`gpui_platform` selects the backend for your target so you can run a
[GPUI](https://gpui.rs) application without writing platform-specific startup code.
Use `gpui` for views and windows and `gpui_platform` to create the application.
Upgrade the two crates together.

## Open a desktop window

After [setting up your toolchain](https://gpui.rs/docs/installation/), run this in a new Rust project:

```sh
cargo add gpui gpui_platform --features gpui_platform/font-kit,gpui_platform/wayland,gpui_platform/x11
```

`font-kit` enables text rendering on macOS. `wayland` and `x11` enable the
corresponding display protocols on Linux and FreeBSD. You can leave all three
enabled on Windows. On illumos, GPUI supports only headless apps: leave out
`wayland` and `x11`, and enable `text-system` to shape text.

Put this in `src/main.rs` and run `cargo run`:

```rust,no_run
use gpui::{AppContext, Context, IntoElement, ParentElement, QuitMode, Render, TaskExt, Window, div};

struct Greeting;

impl Render for Greeting {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Hello, GPUI!")
    }
}

fn main() {
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| Greeting))
                .detach_and_log_err(cx);
            cx.activate(true);
        });
}
```

See the [quick start](https://gpui.rs/docs/) to make the view interactive,
or the [API reference](https://docs.rs/gpui_platform) for headless and browser startup.

## Try experimental glass

Enable `gpui_platform/experimental-glass` to use `liquid_glass()` as the
background of a styled element. From this repository on Linux:

```sh
cargo run -p gpui_platform --example glass_playground --features experimental-glass,wayland
```

Use `x11` instead of `wayland` on X11. Append `-- --transparent` to test a
transparent window. Pause the wave to isolate changes to the glass.

- **Optics** changes the panel material. Drag the panel across the plot, hold
  an amplitude button down, then release it outside the button to cancel.
- **Motion** adjusts the spring, deformation, light and interaction playback
  speed. The floating toolbar toggles pointer light, changes amplitude, and
  shows the interval between playground renders (not GPU time). **Normals**
  shows lens curvature; **Offset** shows where the lens samples the backdrop.
  Select **Glass** to return to normal rendering.
- **Fusion** lets you drag the − and + buttons together over the plot, or
  jump to **Separated** and **Merged**. Change **Fusion distance** to connect
  the lenses across a gap. Click either button or use Tab and Space to change
  the amplitude. Try **Normals** with the wave paused to inspect the neck.

```rust,ignore
div()
    .id("play")
    .rounded_full()
    .material(
        liquid_glass()
            .clear()
            .interactive()
            .elasticity(0.75)
            .press_depth(px(6.))
            .highlight(0.8)
            .fallback(rgb(0x253442)),
    )
    .child("Play")
```

Use a stable element ID for interactive glass. The lens follows the pointer,
responds to presses, and springs toward new material values without moving
the element's layout or hitbox. Add ordinary GPUI click and focus handlers
for activation. Use `.with_interaction(GlassInteraction { … })` to tune the
spring. Reduced motion skips deformation and applies changes immediately.
Omit interaction settings for a static material.

`.material()` and `.bg()` replace the same fill. Glass samples earlier GPUI
paint in the window, including lower glass. It never samples the desktop or
other windows. The element's own text and border draw after its material.
The Linux and FreeBSD wgpu backend renders the optical effect. Other
backends draw the fallback color instead.

### Joining controls

Use `glass_container()` instead of `div()` to fuse adjacent glass backgrounds.
Give each interactive child its own ID and handlers as usual:

```rust,ignore
let step = |name: &'static str, delta: i32| {
    div().id(name).focusable().tab_stop(true).role(Role::Button)
        .flex().items_center().justify_center()
        .size(px(64.)).rounded_full()
        .material(liquid_glass().clear().interactive())
        .child(name)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.value += delta;
            cx.notify();
        }))
};
glass_container()
    .flex()
    .gap(px(8.))
    .fusion_distance(px(24.))
    .child(step("−", -1))
    .child(step("+", 1))
```

The container is a `Div`. You can also opt in with `.fusion_distance(...)`
on an existing `div()`. GPUI uses the children's laid-out bounds, corner
radii and live spring states. The joined background paints at the first
child's fill, before the children's labels and borders. The bridge adds no
hitbox. Give the container an ID if you reuse child IDs in different rows.

Each run can join up to four consecutive, nearby `div`, `img` or `svg`
children with glass fills and uniform corner radii. They can have different
depth, frost, refraction, specular intensity and pointer responses, but must
agree on tint, dispersion, rim, light direction, press depth and debug mode.
A plain sibling, individual shadow or opacity, or gap outside the attraction
range breaks the run.
Apply opacity to the container to fade the whole surface. Nested elements
and views keep their own paint order. Without optical support each child
keeps its fallback fill.

### Specifying shapes explicitly

For custom geometry, put a `glass_group` after the backdrop and before the
controls in a relative container. It paints at that point only. Derive both
the glass shapes and foreground positions from the same local bounds:

```rust,ignore
let shapes = bounds.map(|b| GlassShape::new(b, px(32.)));
div().relative().size_full()
    .child(glass_group(liquid_glass().clear(), shapes).fusion_distance(px(24.)))
    .children(bounds.map(|b| {
        div().absolute().left(b.left()).top(b.top())
            .w(b.size.width).h(b.size.height)
        // Add ordinary content, focus and click handlers here.
    }))
```

The group accepts an array of up to four rounded boxes. They share one
material, backdrop and clip; they don't share input. Don't put another
`.material()` on the buttons unless you want a second optical layer.
`fusion_distance` is the reach of attraction in logical pixels (0–64).
At 24 px, two approaching edges start to bend within 24 px and form a
bridge at a gap of about 14 px. Another nearby shape can strengthen the
bridge. At zero, only overlapping boxes join. Unsupported renderers paint
separate fallback fills: there's no bridge and translucent fills stack in
overlapping regions.

For spring feedback, give the group a stable `.id("transport")`, use an
interactive material and pass each control's current state to
`GlassShape::respond(id, input)` on every render, including
`GlassInput::Idle` at rest. Each member ID drives its own deformation,
press and highlight. The group itself doesn't intercept events or infer
control state. The bridge is visual only.

To compare rendering cost at 960 × 584, 2560 × 1440 and 3440 × 1440 on Linux,
run the animated scene at 1× scale without a display server:

```sh
timeout 240s cargo bench -p gpui_platform --features bench-support,experimental-glass --bench glass_frames
```

Compare the `Glass` playback workload with `Glass drag`, which moves the
panel during playback, and `Glass fusion`, which pulls two controls apart
and back together. Check `window draw` and `GPU frame time`. The latter
requires adapter timestamps. Each Criterion iteration submits four animation
frames, with GPU queries collected between iterations. Its duration is not a
per-frame latency. The benchmark excludes desktop effects and display sync.

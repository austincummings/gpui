use anyhow::{Context as _, Result};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    Application, Bounds, Context, MouseButton, NativeView, Pixels, Window, WindowOptions,
    WindowingModes, div, point, prelude::*, px, rgb, size,
};
use gpui_platform_linux::native_view::{self, Layout, WaylandView};
use std::{
    cell::{Cell, RefCell},
    io::Write as _,
    os::fd::AsFd as _,
    rc::Rc,
    time::Duration,
};
use wayland_client::{
    Connection, EventQueue, Proxy, WEnum, delegate_noop,
    protocol::{wl_buffer, wl_pointer, wl_shm, wl_shm_pool, wl_surface},
};

const SIDE: i32 = 640;
const BYTES_PER_PIXEL: i32 = 4;
const STRIDE: i32 = SIDE * BYTES_PER_PIXEL;
// wl_shm validates offset + height * stride even for a horizontally cropped last row.
const PLANE_BYTES: i32 = (SIDE + 1) * STRIDE;

fn byte_offset(pixel: gpui::Point<i32>) -> i32 {
    pixel.y * STRIDE + pixel.x * BYTES_PER_PIXEL
}

enum Event {
    Press,
    Scroll(f32),
}
struct BufferEvents;
delegate_noop!(BufferEvents: ignore wl_shm::WlShm);
delegate_noop!(BufferEvents: ignore wl_buffer::WlBuffer);
delegate_noop!(BufferEvents: ignore wl_shm_pool::WlShmPool);

struct Frames {
    source: Bounds<i32>,
    light: wl_buffer::WlBuffer,
    dark: wl_buffer::WlBuffer,
}

impl Drop for Frames {
    fn drop(&mut self) {
        // Both planes stay immutable, including while the compositor holds an older crop.
        self.light.destroy();
        self.dark.destroy();
    }
}

struct Board {
    surface: wl_surface::WlSurface,
    pool: wl_shm_pool::WlShmPool,
    queue: RefCell<EventQueue<BufferEvents>>,
    frames: RefCell<Option<Frames>>,
    light: Cell<bool>,
    events: mpsc::UnboundedSender<Event>,
}

impl Board {
    fn new(
        surface: &wl_surface::WlSurface,
        globals: &wayland_client::globals::GlobalList,
        index: usize,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<Self> {
        let connection = Connection::from_backend(
            surface
                .backend()
                .upgrade()
                .context("Wayland connection closed")?,
        );
        let queue = connection.new_event_queue();
        let mut file = tempfile::tempfile()?;
        for light in [true, false] {
            let pixels: Vec<u32> = (0..SIDE * (SIDE + 1))
                .map(|pixel| {
                    let (x, y) = (pixel % SIDE, pixel / SIDE);
                    if y < 8 || (x < 8 && light) {
                        0xffffc040
                    } else if (x / 32 + y / 32) % 2 == 0 {
                        if index == 0 { 0xff148588 } else { 0xff725491 }
                    } else if index == 0 {
                        0xff0e495b
                    } else {
                        0xff493659
                    }
                })
                .collect();
            file.write_all(bytemuck::cast_slice(&pixels))?;
        }
        let shm: wl_shm::WlShm = globals.bind(&queue.handle(), 1..=2, ())?;
        let pool = shm.create_pool(file.as_fd(), 2 * PLANE_BYTES, &queue.handle(), ());
        if shm.version() >= wl_shm::REQ_RELEASE_SINCE {
            shm.release();
        }
        Ok(Self {
            surface: surface.clone(),
            pool,
            queue: RefCell::new(queue),
            frames: RefCell::default(),
            light: Cell::new(true),
            events,
        })
    }

    fn present(&self) {
        if let Err(error) = self.queue.borrow_mut().dispatch_pending(&mut BufferEvents) {
            eprintln!("Checkerboard Wayland queue failed: {error}");
            return;
        }
        if let Some(frames) = self.frames.borrow().as_ref() {
            self.surface.attach(
                Some(if self.light.get() {
                    &frames.light
                } else {
                    &frames.dark
                }),
                0,
                0,
            );
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
            self.surface.commit();
        }
    }
}

impl WaylandView for Board {
    fn layout(&self, layout: Option<Layout>) {
        let Some(layout) = layout else {
            self.frames.borrow_mut().take();
            return;
        };
        let source = source_pixels(layout);
        if self
            .frames
            .borrow()
            .as_ref()
            .is_none_or(|frames| frames.source != source)
        {
            // Expose the crop as a buffer with the full image's stride. A wp_viewport
            // source with nonzero origin stretches the last texel on Hyprland 0.57.
            // Related subsurface cropping issue: https://github.com/hyprwm/Hyprland/issues/10515
            let create = |plane| {
                self.pool.create_buffer(
                    plane + byte_offset(source.origin),
                    source.size.width,
                    source.size.height,
                    STRIDE,
                    wl_shm::Format::Xrgb8888,
                    &self.queue.borrow().handle(),
                    (),
                )
            };
            self.frames.replace(Some(Frames {
                source,
                light: create(0),
                dark: create(PLANE_BYTES),
            }));
        }
        self.present();
    }

    fn pointer(&self, _: &wl_pointer::WlPointer, event: &wl_pointer::Event) {
        let event = match event {
            wl_pointer::Event::Button {
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => Event::Press,
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => Event::Scroll(*value as f32),
            _ => return,
        };
        if let Err(error) = self.events.unbounded_send(event)
            && !error.is_disconnected()
        {
            eprintln!("Cannot deliver checkerboard input: {error}");
        }
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.pool.destroy();
    }
}

fn source_pixels(layout: Layout) -> Bounds<i32> {
    let sample = |p: gpui::Point<Pixels>| {
        point(
            (p.x.to_f64() / layout.size.width.to_f64() * f64::from(SIDE))
                .clamp(0., f64::from(SIDE)),
            (p.y.to_f64() / layout.size.height.to_f64() * f64::from(SIDE))
                .clamp(0., f64::from(SIDE)),
        )
    };
    Bounds::from_corners(
        sample(layout.visible.origin).map(|v| v.floor() as i32),
        sample(layout.visible.bottom_right()).map(|v| v.ceil() as i32),
    )
}

struct Pane {
    view: Result<NativeView>,
    offset: Pixels,
    presses: usize,
}
struct Demo {
    panes: Vec<Pane>,
    divider: Pixels,
    dragging: bool,
    menu: bool,
    visible: bool,
    menu_clicks: usize,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panes = (0..2)
            .map(|index| {
                let (sender, mut events) = mpsc::unbounded();
                let executor = cx.foreground_executor().clone();
                let timers = cx.background_executor().clone();
                let view = native_view::attach(window, cx, move |surface, globals| {
                    let board = Rc::new(Board::new(surface, globals, index, sender)?);
                    let weak = Rc::downgrade(&board);
                    executor
                        .spawn(async move {
                            loop {
                                timers.timer(Duration::from_millis(550)).await;
                                let Some(board) = weak.upgrade() else { break };
                                board.light.set(!board.light.get());
                                board.present();
                            }
                        })
                        .detach();
                    Ok(board)
                });
                cx.spawn(async move |this, cx| {
                    while let Some(event) = events.next().await {
                        if this
                            .update(cx, |this, cx| {
                                if let Some(pane) = this.panes.get_mut(index) {
                                    match event {
                                        Event::Press => pane.presses += 1,
                                        Event::Scroll(delta) => {
                                            pane.offset =
                                                (pane.offset + px(delta)).clamp(px(0.), px(360.))
                                        }
                                    }
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                Pane {
                    view,
                    offset: px(0.),
                    presses: 0,
                }
            })
            .collect();
        Self {
            panes,
            divider: px(350.),
            dragging: false,
            menu: false,
            visible: true,
            menu_clicks: 0,
        }
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header =
            div()
                .flex()
                .gap_4()
                .p_2()
                .child(div().id("menu").child("Toggle menu").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = !this.menu;
                        cx.notify()
                    },
                )))
                .child(
                    div()
                        .id("visibility")
                        .child("Hide/show")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visible = !this.visible;
                            cx.notify()
                        })),
                )
                .children(
                    self.panes
                        .iter()
                        .enumerate()
                        .map(|(index, pane)| format!("Board {}: {}", index + 1, pane.presses)),
                )
                .child(format!("Menu: {}", self.menu_clicks));
        let mut row = div().flex().flex_1().min_h_0();
        for (index, pane) in self.panes.iter().enumerate() {
            if index == 1 {
                row = row.child(
                    div()
                        .id("divider")
                        .w(px(10.))
                        .h_full()
                        .flex_none()
                        .bg(rgb(0xdfa752))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dragging = true;
                                cx.notify()
                            }),
                        ),
                );
            }
            row = row.child(
                div()
                    .relative()
                    .h_full()
                    .overflow_hidden()
                    .when(index == 0, |pane| pane.w(self.divider).flex_none())
                    .when(index == 1, |pane| pane.min_w_0().flex_1())
                    .when(self.visible, |element| match &pane.view {
                        Ok(view) => element.child(
                            div()
                                .absolute()
                                .top(-pane.offset)
                                .w(px(SIDE as f32))
                                .h(px(SIDE as f32))
                                .child(view.clone()),
                        ),
                        Err(error) => element.child(format!("{error:#}")),
                    }),
            );
        }
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(0x202730))
            .text_color(gpui::white())
            .child(header)
            .child(row)
            .when(self.menu, |root| {
                root.child(
                    div()
                        .id("overlap")
                        .absolute()
                        .left(self.divider - px(100.))
                        .top(px(90.))
                        .w(px(220.))
                        .h(px(92.))
                        .occlude()
                        .bg(rgb(0xac4364))
                        .child("GPUI menu: click me")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu_clicks += 1;
                            cx.notify()
                        })),
                )
            })
            .when(self.dragging, |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor_col_resize()
                        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                            this.divider = event.position.x.clamp(px(100.), px(600.));
                            cx.notify()
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dragging = false;
                                cx.notify()
                            }),
                        ),
                )
            })
    }
}

pub fn run() {
    Application::with_platform(gpui_platform_linux::linux_platform(WindowingModes::WAYLAND)).run(
        |cx| {
            let options = WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(850.), px(500.)),
                ))),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                window.set_window_title("GPUI Wayland checkerboard");
                cx.new(|cx| Demo::new(window, cx))
            })
            .detach_and_log_err(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bottom_rows_of_a_scrolled_crop_keep_the_full_image_stride() {
        let crop = source_pixels(Layout {
            size: size(px(640.), px(640.)),
            visible: Bounds::new(point(px(48.), px(300.)), size(px(592.), px(340.))),
            surface_size: size(592, 340),
            scale_factor: 1.,
        });
        assert_eq!(crop.size, size(592, 340));
        let offset = byte_offset(crop.origin);
        for row in 0..crop.size.height {
            assert_eq!(offset + row * STRIDE, ((300 + row) * 640 + 48) * 4);
        }
        assert!(offset + crop.size.height * STRIDE <= PLANE_BYTES);
    }
}

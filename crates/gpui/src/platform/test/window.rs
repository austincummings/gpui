use crate::{
    AnyWindowHandle, Bounds, Capslock, Decorations, DevicePixels, DispatchEventResult, DisplayId,
    DrawOutcome, GpuSpecs, HeadlessAtlas, KeyDownEvent, Modifiers, NativeViewId, Pixels, Platform,
    PlatformAtlas, PlatformDisplay, PlatformHeadlessRenderer, PlatformInput, PlatformInputHandler,
    PlatformWindow, Point, PromptButton, RequestFrameOptions, Scene, Size, TextInputConfiguration,
    TextInputStateChange, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowInsets, WindowParams, WindowVisibility,
    platform::{test::TestPlatform, with_callback},
};
use gpui_util::ResultExt as _;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
};

#[cfg(any(test, feature = "test-support"))]
mod simulation;

pub(super) struct TestWindowState {
    a11y_callbacks: Option<crate::A11yCallbacks>,
    bounds: Bounds<Pixels>,
    handle: AnyWindowHandle,
    display: Rc<dyn PlatformDisplay>,
    title: Option<String>,
    #[cfg(target_os = "macos")]
    edited: bool,
    #[cfg(any(target_os = "macos", test, feature = "test-support"))]
    document_path: Option<std::path::PathBuf>,
    previewed_file: Option<(std::path::PathBuf, Vec<crate::KeybindingKeystroke>)>,
    platform: Weak<TestPlatform>,
    sprite_atlas: Rc<dyn PlatformAtlas>,
    renderer: Option<Box<dyn PlatformHeadlessRenderer>>,
    should_close_handler: Option<Box<dyn FnMut() -> bool>>,
    close_callback: Option<Box<dyn FnOnce()>>,
    hit_test_window_control_callback:
        Option<Box<dyn FnMut(Point<Pixels>) -> Option<WindowControlArea>>>,
    attached_native_views: Rc<Cell<usize>>,
    focused_native_view: Option<NativeViewId>,
    hit_test_native_view_callback: Option<Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>>,
    native_view_focused_callback: Option<Box<dyn FnMut(NativeViewId)>>,
    key_down_before_native_view_callback: Option<Box<dyn FnMut(KeyDownEvent) -> bool>>,
    input_callback: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    active_status_change_callback: Option<Box<dyn FnMut(bool)>>,
    visibility: WindowVisibility,
    visibility_callback: Option<Box<dyn FnMut(WindowVisibility)>>,
    hovered: bool,
    hover_status_change_callback: Option<Box<dyn FnMut(bool)>>,
    resize_callback: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    visual_viewport: Option<Bounds<Pixels>>,
    visual_viewport_callback: Option<Box<dyn FnMut()>>,
    insets: WindowInsets,
    insets_callback: Option<Box<dyn FnMut(WindowInsets)>>,
    virtual_keyboard_requests: usize,
    virtual_keyboard_dismissals: usize,
    moved_callback: Option<Box<dyn FnMut()>>,
    display_changed_callback: Option<Box<dyn FnMut()>>,
    appearance_change_callback: Option<Box<dyn FnMut()>>,
    request_frame_callback: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    frame_wake_count: Rc<Cell<usize>>,
    frame_scheduled: Rc<Cell<bool>>,
    next_draw_outcome: Option<DrawOutcome>,
    draw_count: usize,
    input_handler: Option<PlatformInputHandler>,
    text_input_configurations: Vec<TextInputConfiguration>,
    text_input_state_changes: Vec<TextInputStateChange>,
    /// Kept while fullscreen, so that leaving fullscreen returns to the maximized state.
    is_maximized: bool,
    is_fullscreen: bool,
    is_active: bool,
    mouse_position: Point<Pixels>,
    modifiers: Modifiers,
    capslock: Capslock,
    minimize_count: usize,
    window_move_count: usize,
    window_menu_position: Option<Point<Pixels>>,
    scale_factor: f32,
    appearance: WindowAppearance,
    decorations: Decorations,
    external_drag_files: Vec<(PathBuf, bool)>,
    start_external_drag_result: bool,
}

/// A simulated window. Clones and windows from [`TestPlatform::window`] inspect
/// the same state, but don't keep the window open.
pub struct TestWindow {
    pub(super) state: Rc<RefCell<TestWindowState>>,
    /// Only the window that GPUI owns has a registration.
    _registration: Option<WindowRegistration>,
}

impl Clone for TestWindow {
    fn clone(&self) -> Self {
        Self::from_state(self.state.clone())
    }
}

/// Lists a window on its platform until dropped.
struct WindowRegistration {
    platform: Weak<TestPlatform>,
    id: crate::WindowId,
}

impl Drop for WindowRegistration {
    fn drop(&mut self) {
        if let Some(platform) = self.platform.upgrade() {
            platform.remove_window(self.id);
        }
    }
}

// Test windows are not backed by a real platform window, so there is no raw
// handle to report; `NotSupported` is `raw_window_handle`'s variant for exactly this.
impl HasWindowHandle for TestWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

impl HasDisplayHandle for TestWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

impl TestWindow {
    pub(super) fn from_state(state: Rc<RefCell<TestWindowState>>) -> Self {
        Self {
            state,
            _registration: None,
        }
    }

    fn with_callback<F: ?Sized, R>(
        &self,
        slot: fn(&mut TestWindowState) -> &mut Option<Box<F>>,
        call: impl FnOnce(&mut F) -> R,
    ) -> Option<R> {
        with_callback(&self.state, slot, call)
    }

    #[cfg(feature = "bench-support")]
    pub(crate) fn take_gpu_stats(&self) -> anyhow::Result<crate::GpuStats> {
        match self.state.borrow_mut().renderer.as_mut() {
            Some(renderer) => renderer.take_gpu_stats(),
            None => Err(crate::GpuStatsUnsupported.into()),
        }
    }

    pub(crate) fn new(
        handle: AnyWindowHandle,
        params: WindowParams,
        platform: Weak<TestPlatform>,
        display: Rc<dyn PlatformDisplay>,
        appearance: WindowAppearance,
        renderer: Option<Box<dyn PlatformHeadlessRenderer>>,
    ) -> Self {
        let sprite_atlas: Rc<dyn PlatformAtlas> = match &renderer {
            Some(r) => r.sprite_atlas(),
            None => Rc::new(HeadlessAtlas::default()),
        };
        let registration = WindowRegistration {
            platform: platform.clone(),
            id: handle.window_id(),
        };
        let (is_maximized, is_fullscreen) = match params.window_bounds {
            WindowBounds::Windowed(_) => (false, false),
            WindowBounds::Maximized(_) => (true, false),
            WindowBounds::Fullscreen(_) => (false, true),
        };
        let state = TestWindowState {
            a11y_callbacks: None,
            bounds: params.window_bounds.get_bounds(),
            display,
            platform,
            handle,
            sprite_atlas,
            renderer,
            title: params
                .titlebar
                .and_then(|bar| bar.title)
                .map(|title| title.to_string()),
            #[cfg(target_os = "macos")]
            edited: false,
            #[cfg(any(target_os = "macos", test, feature = "test-support"))]
            document_path: None,
            previewed_file: None,
            should_close_handler: None,
            close_callback: None,
            hit_test_window_control_callback: None,
            input_callback: None,
            active_status_change_callback: None,
            visibility: WindowVisibility::Visible,
            visibility_callback: None,
            hovered: false,
            hover_status_change_callback: None,
            resize_callback: None,
            visual_viewport: None,
            visual_viewport_callback: None,
            insets: WindowInsets::default(),
            insets_callback: None,
            virtual_keyboard_requests: 0,
            virtual_keyboard_dismissals: 0,
            moved_callback: None,
            display_changed_callback: None,
            appearance_change_callback: None,
            attached_native_views: Rc::new(Cell::new(0)),
            focused_native_view: None,
            hit_test_native_view_callback: None,
            native_view_focused_callback: None,
            key_down_before_native_view_callback: None,
            request_frame_callback: None,
            frame_wake_count: Rc::new(Cell::new(0)),
            frame_scheduled: Rc::default(),
            next_draw_outcome: None,
            draw_count: 0,
            input_handler: None,
            text_input_configurations: Vec::new(),
            text_input_state_changes: Vec::new(),
            is_maximized,
            is_fullscreen,
            is_active: false,
            mouse_position: Point::default(),
            modifiers: Modifiers::default(),
            capslock: Capslock::default(),
            minimize_count: 0,
            window_move_count: 0,
            window_menu_position: None,
            // Preserve the test platform's historical 2x default.
            scale_factor: 2.0,
            appearance,
            decorations: Decorations::default(),
            external_drag_files: Vec::new(),
            start_external_drag_result: false,
        };
        Self {
            state: Rc::new(RefCell::new(state)),
            _registration: Some(registration),
        }
    }

    /// Deliver a platform tick even without a pending request. Use default
    /// options to exercise normal frame pacing. Call between updates.
    pub fn simulate_frame_request(&self, options: RequestFrameOptions) -> bool {
        let frame_scheduled = self.state.borrow().frame_scheduled.clone();
        self.with_callback(
            |state| &mut state.request_frame_callback,
            |callback| {
                frame_scheduled.set(false);
                callback(options)
            },
        )
        .is_some()
    }

    /// Returns whether a display tick is pending, even if no redraw is needed.
    pub fn frame_scheduled(&self) -> bool {
        self.state.borrow().frame_scheduled.get()
    }

    /// Resizes the window in logical pixels and notifies the application.
    pub fn simulate_resize(&self, size: Size<Pixels>) {
        let scale_factor = {
            let mut state = self.state.borrow_mut();
            state.bounds.size = size;
            state.scale_factor
        };
        self.with_callback(
            |state| &mut state.resize_callback,
            |callback| callback(size, scale_factor),
        );
    }

    /// Simulates a display scale change through the resize callback, preserving logical bounds.
    pub fn simulate_scale_factor_change(&self, scale_factor: f32) {
        let size = {
            let mut state = self.state.borrow_mut();
            state.scale_factor = scale_factor;
            state.bounds.size
        };
        self.simulate_resize(size);
    }

    pub(crate) fn simulate_active_status_change(&self, active: bool) {
        self.state.borrow_mut().is_active = active;
        self.with_callback(
            |state| &mut state.active_status_change_callback,
            |callback| callback(active),
        );
    }

    /// Applies the platform's appearance and notifies the application if it changed.
    pub(super) fn set_appearance(&self, appearance: WindowAppearance) {
        let previous = std::mem::replace(&mut self.state.borrow_mut().appearance, appearance);
        if previous != appearance {
            self.with_callback(
                |state| &mut state.appearance_change_callback,
                |callback| callback(),
            );
        }
    }

    /// Sets the [`DrawOutcome`] returned by the next [`PlatformWindow::draw`] call.
    #[cfg(all(test, feature = "profiler"))]
    pub(crate) fn set_next_draw_outcome(&self, outcome: DrawOutcome) {
        self.state.borrow_mut().next_draw_outcome = Some(outcome);
    }

    /// Runs an application's request from the foreground executor, as the native
    /// backends do, so that it takes effect after the current update.
    fn request(&self, apply: impl FnOnce(Self) + 'static) {
        let Some(platform) = self.state.borrow().platform.upgrade() else {
            return;
        };
        let state = Rc::downgrade(&self.state);
        platform
            .foreground_executor()
            .spawn(async move {
                if let Some(state) = state.upgrade() {
                    apply(Self::from_state(state));
                }
            })
            .detach();
    }

    /// Changes the window's geometry and notifies the application.
    fn change_bounds(&self, bounds: Bounds<Pixels>, display: Option<Rc<dyn PlatformDisplay>>) {
        let (size_changed, origin_changed, display_changed) = {
            let mut lock = self.state.borrow_mut();
            let display_changed = display.is_some_and(|display| {
                let changed = lock.display.id() != display.id();
                lock.display = display;
                changed
            });
            let prev = std::mem::replace(&mut lock.bounds, bounds);
            (
                prev.size != bounds.size,
                prev.origin != bounds.origin,
                display_changed,
            )
        };
        if display_changed {
            self.with_callback(
                |state| &mut state.display_changed_callback,
                |callback| callback(),
            );
        }
        if size_changed {
            self.simulate_resize(bounds.size);
        } else if origin_changed {
            self.with_callback(|state| &mut state.moved_callback, |callback| callback());
        }
    }

    fn report_size_later(&self) {
        self.request(|window| window.simulate_resize(window.bounds().size));
    }
}

impl PlatformWindow for TestWindow {
    fn a11y_init(&self, callbacks: crate::A11yCallbacks) {
        self.state.borrow_mut().a11y_callbacks = Some(callbacks);
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        let state = self.state.borrow();
        state
            .visual_viewport
            .unwrap_or_else(|| Bounds::new(Point::default(), state.bounds.size))
    }

    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.borrow_mut().visual_viewport_callback = Some(callback);
    }

    fn insets(&self) -> WindowInsets {
        self.state.borrow().insets.clone()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.state.borrow_mut().insets_callback = Some(callback);
    }

    fn show_soft_keyboard(&self) {
        self.state.borrow_mut().virtual_keyboard_requests += 1;
    }

    fn hide_soft_keyboard(&self) {
        self.state.borrow_mut().virtual_keyboard_dismissals += 1;
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.state.borrow().bounds
    }

    fn window_bounds(&self) -> WindowBounds {
        let state = self.state.borrow();
        if state.is_fullscreen {
            WindowBounds::Fullscreen(state.bounds)
        } else if state.is_maximized {
            WindowBounds::Maximized(state.bounds)
        } else {
            WindowBounds::Windowed(state.bounds)
        }
    }

    fn is_maximized(&self) -> bool {
        let state = self.state.borrow();
        state.is_maximized && !state.is_fullscreen
    }

    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.request(move |window| {
            let origin = window.bounds().origin;
            window.change_bounds(Bounds { origin, size }, None);
        });
    }

    fn set_bounds(&mut self, bounds: Bounds<Pixels>, display_id: Option<DisplayId>) {
        self.request(move |window| {
            if window.is_fullscreen() || window.is_maximized() {
                return;
            }
            let display = match display_id {
                Some(display_id) => {
                    let platform = window.state.borrow().platform.upgrade();
                    let Some(display) = platform
                        .and_then(|p| p.displays().into_iter().find(|d| d.id() == display_id))
                    else {
                        return;
                    };
                    Some(display)
                }
                None => None,
            };
            window.change_bounds(bounds, display);
        });
    }

    fn scale_factor(&self) -> f32 {
        self.state.borrow().scale_factor
    }

    fn appearance(&self) -> WindowAppearance {
        self.state.borrow().appearance
    }

    fn display(&self) -> Option<std::rc::Rc<dyn crate::PlatformDisplay>> {
        Some(self.state.borrow().display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.state.borrow().mouse_position
    }

    fn modifiers(&self) -> Modifiers {
        self.state.borrow().modifiers
    }

    fn capslock(&self) -> Capslock {
        self.state.borrow().capslock
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.state.borrow_mut().input_handler = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.state.borrow_mut().input_handler.take()
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.state
            .borrow_mut()
            .text_input_configurations
            .push(configuration);
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.state
            .borrow_mut()
            .text_input_state_changes
            .push(change);
    }

    fn prompt(
        &self,
        _level: crate::PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        Some(
            self.state
                .borrow_mut()
                .platform
                .upgrade()
                .expect("platform dropped")
                .prompt(msg, detail, answers),
        )
    }

    fn activate(&self) {
        let state = self.state.borrow();
        if let Some(platform) = state.platform.upgrade()
            && platform.window(state.handle).is_some()
        {
            platform.set_active_window(Some(state.handle));
        }
    }

    fn is_active(&self) -> bool {
        self.state.borrow().is_active
    }

    fn visibility(&self) -> WindowVisibility {
        self.state.borrow().visibility
    }

    fn is_hovered(&self) -> bool {
        self.state.borrow().hovered
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn get_title(&self) -> String {
        self.state.borrow().title.clone().unwrap_or_default()
    }

    fn set_title(&mut self, title: &str) {
        self.state.borrow_mut().title = Some(title.to_owned());
    }

    fn set_app_id(&mut self, _app_id: &str) {}

    fn set_background_appearance(&self, _background: WindowBackgroundAppearance) {}

    #[cfg(target_os = "macos")]
    fn set_edited(&mut self, edited: bool) {
        self.state.borrow_mut().edited = edited;
    }

    #[cfg(target_os = "macos")]
    fn set_document_path(&self, path: Option<&std::path::Path>) {
        self.state.borrow_mut().document_path = path.map(|p| p.to_path_buf());
    }

    #[cfg(target_os = "macos")]
    fn toggle_simple_fullscreen(&self) {}

    #[cfg(target_os = "macos")]
    fn is_simple_fullscreen(&self) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    fn set_traffic_light_position(&self, _position: Point<Pixels>) {}

    #[cfg(target_os = "macos")]
    fn tabbed_windows(&self) -> Option<Vec<crate::SystemWindowTab>> {
        None
    }

    #[cfg(target_os = "macos")]
    fn tab_bar_visible(&self) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    fn on_move_tab_to_new_window(&self, _callback: Box<dyn FnMut()>) {}

    #[cfg(target_os = "macos")]
    fn on_merge_all_windows(&self, _callback: Box<dyn FnMut()>) {}

    #[cfg(target_os = "macos")]
    fn on_select_previous_tab(&self, _callback: Box<dyn FnMut()>) {}

    #[cfg(target_os = "macos")]
    fn on_select_next_tab(&self, _callback: Box<dyn FnMut()>) {}

    #[cfg(target_os = "macos")]
    fn on_toggle_tab_bar(&self, _callback: Box<dyn FnMut()>) {}

    #[cfg(target_os = "macos")]
    fn merge_all_windows(&self) {}

    #[cfg(target_os = "macos")]
    fn move_tab_to_new_window(&self) {}

    #[cfg(target_os = "macos")]
    fn toggle_window_tab_overview(&self) {}

    #[cfg(target_os = "macos")]
    fn set_tabbing_identifier(&self, _identifier: Option<String>) {}

    fn can_preview_files(&self) -> bool {
        true
    }

    fn preview_file(
        &self,
        path: &std::path::Path,
        dismiss_keystrokes: Vec<crate::KeybindingKeystroke>,
    ) {
        self.state.borrow_mut().previewed_file = Some((path.to_path_buf(), dismiss_keystrokes));
    }

    #[cfg(target_os = "macos")]
    fn show_character_palette(&self) {}

    fn minimize(&self) {
        self.state.borrow_mut().minimize_count += 1;
    }

    /// Like [`Self::toggle_fullscreen`], keeps the bounds and reports a resize later.
    fn zoom(&self) {
        {
            let mut state = self.state.borrow_mut();
            if state.is_fullscreen {
                return;
            }
            state.is_maximized = !state.is_maximized;
        }
        self.report_size_later();
    }

    fn toggle_fullscreen(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.is_fullscreen = !state.is_fullscreen;
        }
        self.report_size_later();
    }

    fn is_fullscreen(&self) -> bool {
        self.state.borrow().is_fullscreen
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        let state = self.state.borrow();
        let frame_wake_count = state.frame_wake_count.clone();
        let frame_scheduled = state.frame_scheduled.clone();
        Some(Rc::new(move || {
            frame_wake_count.set(frame_wake_count.get() + 1);
            frame_scheduled.set(true);
        }))
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.state.borrow_mut().request_frame_callback = Some(callback);
    }

    fn schedule_frame(&self) {
        self.state.borrow().frame_scheduled.set(true);
    }

    fn on_input(&self, callback: Box<dyn FnMut(crate::PlatformInput) -> DispatchEventResult>) {
        self.state.borrow_mut().input_callback = Some(callback)
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.state.borrow_mut().active_status_change_callback = Some(callback)
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.state.borrow_mut().visibility_callback = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.state.borrow_mut().hover_status_change_callback = Some(callback)
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.state.borrow_mut().resize_callback = Some(callback)
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.state.borrow_mut().moved_callback = Some(callback)
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.borrow_mut().display_changed_callback = Some(callback)
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.state.borrow_mut().should_close_handler = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.state.borrow_mut().close_callback = Some(callback);
    }

    fn on_hit_test_window_control(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<WindowControlArea>>,
    ) {
        self.state.borrow_mut().hit_test_window_control_callback = Some(callback);
    }

    /// Counts the view as attached without ever reading `_view`, so tests may
    /// pass a dangling pointer.
    unsafe fn attach_native_view(
        &self,
        _id: NativeViewId,
        _view: std::ptr::NonNull<std::ffi::c_void>,
    ) -> Option<Box<dyn std::any::Any>> {
        struct Attachment(Rc<Cell<usize>>);

        impl Drop for Attachment {
            fn drop(&mut self) {
                self.0.set(self.0.get() - 1);
            }
        }

        let attached_native_views = self.state.borrow().attached_native_views.clone();
        attached_native_views.set(attached_native_views.get() + 1);
        Some(Box::new(Attachment(attached_native_views)))
    }

    fn set_focused_native_view(&self, id: Option<NativeViewId>) {
        self.state.borrow_mut().focused_native_view = id;
    }

    fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>) {
        self.state.borrow_mut().key_down_before_native_view_callback = Some(callback);
    }

    fn on_hit_test_native_view(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    ) {
        self.state.borrow_mut().hit_test_native_view_callback = Some(callback);
    }

    fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>) {
        self.state.borrow_mut().native_view_focused_callback = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.borrow_mut().appearance_change_callback = Some(callback);
    }

    fn draw(&self, scene: &Scene) -> DrawOutcome {
        let scale_factor = self.scale_factor();
        let mut state = self.state.borrow_mut();
        state.draw_count += 1;
        if let Some(outcome) = state.next_draw_outcome.take()
            && outcome != DrawOutcome::Presented
        {
            return outcome;
        }
        // A successful presentation is followed by a compositor callback.
        state.frame_scheduled.set(true);
        let device_size: Size<DevicePixels> = state.bounds.size.to_device_pixels(scale_factor);
        if let Some(renderer) = &mut state.renderer {
            renderer.render_scene(scene, device_size).warn_on_err();
        }
        DrawOutcome::Presented
    }

    fn sprite_atlas(&self) -> Rc<dyn PlatformAtlas> {
        self.state.borrow().sprite_atlas.clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn render_to_image(&self, scene: &Scene) -> anyhow::Result<crate::BgraImage> {
        let scale_factor = self.scale_factor();
        let mut state = self.state.borrow_mut();
        let size = state.bounds.size;
        if let Some(renderer) = &mut state.renderer {
            let device_size: Size<DevicePixels> = size.to_device_pixels(scale_factor);
            renderer.render_scene_to_image(scene, device_size)
        } else {
            anyhow::bail!("render_to_image not available: no HeadlessRenderer configured")
        }
    }

    #[cfg(target_os = "windows")]
    fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND {
        unimplemented!()
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.state.borrow_mut().window_menu_position = Some(position);
    }

    fn start_window_move(&self) {
        self.state.borrow_mut().window_move_count += 1;
    }

    fn can_start_external_drag(&self) -> bool {
        true
    }

    fn start_external_drag(&self, payload: &crate::ExternalDragPayload) -> bool {
        let mut state = self.state.borrow_mut();
        match payload {
            crate::ExternalDragPayload::Files(paths) => {
                state.external_drag_files.extend_from_slice(paths.entries());
            }
        }
        state.start_external_drag_result
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }

    fn window_decorations(&self) -> Decorations {
        self.state.borrow().decorations
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn request_decorations(&self, _decorations: crate::WindowDecorations) {}

    if_x11! {
        fn map_window(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    if_wayland! {
        fn set_exclusive_zone(&self, _zone: Pixels) {}

        fn set_exclusive_edge(&self, _edge: crate::layer_shell::Anchor) {}

        fn set_client_corner_radii(&self, _radii: crate::Corners<Pixels>) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Empty, TestAppContext};

    #[gpui::test]
    fn callback_registered_while_it_runs_replaces_it(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Empty);
        let window = cx.platform_window();
        let calls = Rc::new(RefCell::new(Vec::new()));

        window.on_insets_changed(Box::new({
            let window = window.clone();
            let calls = calls.clone();
            move |_| {
                calls.borrow_mut().push("first");
                let calls = calls.clone();
                window.on_insets_changed(Box::new(move |_| calls.borrow_mut().push("second")));
            }
        }));
        window.simulate_insets_change(WindowInsets::default());
        window.simulate_insets_change(WindowInsets::default());

        assert_eq!(*calls.borrow(), ["first", "second"]);
    }

    #[gpui::test]
    fn only_the_opened_window_keeps_itself_listed(cx: &mut TestAppContext) {
        let (_, mut cx) = cx.add_window_view(|_, _| Empty);
        let platform = cx
            .platform_window()
            .state
            .borrow()
            .platform
            .upgrade()
            .unwrap();
        let window_count = platform.windows().len();
        let clone = cx.platform_window();

        drop(clone.clone());
        assert_eq!(platform.windows().len(), window_count);

        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(platform.windows().len(), window_count - 1);
        drop(clone);
    }
}

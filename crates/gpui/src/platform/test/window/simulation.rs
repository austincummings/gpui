//! Controls and inspection of simulated windows for tests. Benchmarks don't compile this.

use super::{TestWindow, TestWindowState};
use crate::{
    Bounds, Decorations, DisplayId, FileDropEvent, Pixels, PlatformInput, Point,
    RequestFrameOptions, WindowInsets, WindowVisibility, platform::test::TestDisplay,
};
#[cfg(test)]
use crate::{
    KeyDownEvent, NativeViewId, TextInputConfiguration, TextInputStateChange, WindowControlArea,
};
use std::{path::PathBuf, rc::Rc};

impl TestWindowState {
    /// Remembers the pointer and modifier state that native windows can query
    /// from the OS at any time.
    fn track_input(&mut self, event: &PlatformInput) {
        let (position, modifiers) = match event {
            PlatformInput::MouseDown(event) => (event.position, event.modifiers),
            PlatformInput::MouseUp(event) => (event.position, event.modifiers),
            PlatformInput::MousePressure(event) => (event.position, event.modifiers),
            PlatformInput::MouseMove(event) => (event.position, event.modifiers),
            PlatformInput::MouseExited(event) => (event.position, event.modifiers),
            PlatformInput::Scroll(event) => (event.position, event.modifiers),
            PlatformInput::Pinch(event) => (event.position, event.modifiers),
            PlatformInput::FileDrop(
                FileDropEvent::Entered { position, paths: _ }
                | FileDropEvent::Pending { position }
                | FileDropEvent::Submit { position },
            ) => (*position, self.modifiers),
            PlatformInput::ModifiersChanged(event) => {
                self.capslock = event.capslock;
                (self.mouse_position, event.modifiers)
            }
            PlatformInput::KeyDown(_)
            | PlatformInput::KeyUp(_)
            | PlatformInput::FileDrop(FileDropEvent::Exited | FileDropEvent::Ended)
            | PlatformInput::LongPress(_)
            | PlatformInput::TouchDrag(_)
            | PlatformInput::BackGesture(_)
            | PlatformInput::Touch(_) => return,
        };
        self.mouse_position = position;
        self.modifiers = modifiers;
    }
}

impl TestWindow {
    pub(crate) fn title(&self) -> Option<String> {
        self.state.borrow().title.clone()
    }

    pub(crate) fn document_path(&self) -> Option<PathBuf> {
        self.state.borrow().document_path.clone()
    }

    pub(crate) fn previewed_file(&self) -> Option<(PathBuf, Vec<crate::KeybindingKeystroke>)> {
        self.state.borrow().previewed_file.clone()
    }

    pub(crate) fn simulate_accessibility_activation(&self) {
        let callbacks = self.state.borrow_mut().a11y_callbacks.take();
        if let Some(callbacks) = callbacks {
            (callbacks.activation)();
            self.state
                .borrow_mut()
                .a11y_callbacks
                .get_or_insert(callbacks);
        }
    }

    pub(crate) fn simulate_should_close(&self) -> bool {
        self.with_callback(
            |state| &mut state.should_close_handler,
            |callback| callback(),
        )
        .unwrap_or(false)
    }

    /// Requests an immediate redraw and presentation even when no frame is scheduled.
    /// Call between app updates. This does not drain tasks or advance virtual time.
    pub fn force_frame(&self) {
        self.simulate_frame_request(RequestFrameOptions {
            force_render: true,
            require_presentation: true,
            ..Default::default()
        });
    }

    /// Deliver one pending tick, bypassing only the inactive-window interval.
    /// Returns whether a tick was delivered, not whether the window needed a redraw.
    /// Call between updates. This does not drain tasks or advance virtual time.
    pub fn simulate_scheduled_frame(&self) -> bool {
        self.frame_scheduled()
            && self.simulate_frame_request(RequestFrameOptions {
                bypass_inactive_throttling: true,
                ..Default::default()
            })
    }

    /// Changes the window's visibility and notifies the application.
    pub fn simulate_visibility_change(&self, visibility: WindowVisibility) {
        self.state.borrow_mut().visibility = visibility;
        self.with_callback(
            |state| &mut state.visibility_callback,
            |callback| callback(visibility),
        );
    }

    /// Moves the window to the display with the given ID.
    pub fn simulate_move_to_display(&self, display_id: DisplayId) {
        self.state.borrow_mut().display = Rc::new(TestDisplay::with_id(display_id));
        self.with_callback(
            |state| &mut state.display_changed_callback,
            |callback| callback(),
        );
    }

    /// Changes the visible viewport without resizing the window.
    pub fn simulate_visual_viewport_change(&self, bounds: Bounds<Pixels>) {
        self.state.borrow_mut().visual_viewport = Some(bounds);
        self.with_callback(
            |state| &mut state.visual_viewport_callback,
            |callback| callback(),
        );
    }

    /// Changes the regions that system UI and the keyboard cover, and notifies the application.
    pub fn simulate_insets_change(&self, insets: WindowInsets) {
        self.state.borrow_mut().insets = insets.clone();
        self.with_callback(
            |state| &mut state.insets_callback,
            |callback| callback(insets),
        );
    }

    /// Changes the window decorations and notifies the application.
    pub fn simulate_decorations_change(&self, decorations: Decorations) {
        self.state.borrow_mut().decorations = decorations;
        self.with_callback(
            |state| &mut state.appearance_change_callback,
            |callback| callback(),
        );
    }

    /// Returns how many times [`PlatformWindow::draw`] has been called on this window.
    pub fn draw_count(&self) -> usize {
        self.state.borrow().draw_count
    }

    /// Returns how many times the application asked to minimize this window.
    pub fn minimize_count(&self) -> usize {
        self.state.borrow().minimize_count
    }

    /// Returns how many times the application handed a window move to the platform.
    pub fn window_move_count(&self) -> usize {
        self.state.borrow().window_move_count
    }

    /// Returns where the application last asked to open the native window menu.
    pub fn window_menu_position(&self) -> Option<Point<Pixels>> {
        self.state.borrow().window_menu_position
    }

    /// Reports a hover transition to the application. Does nothing if the state is unchanged.
    fn set_hovered(&self, hovered: bool) {
        let previous = std::mem::replace(&mut self.state.borrow_mut().hovered, hovered);
        if previous != hovered {
            self.with_callback(
                |state| &mut state.hover_status_change_callback,
                |callback| callback(hovered),
            );
        }
    }

    /// Reports that the pointer entered at `position`, without the mouse move
    /// that usually follows.
    #[cfg(test)]
    pub(crate) fn simulate_mouse_enter(&self, position: Point<Pixels>) {
        self.state.borrow_mut().mouse_position = position;
        self.set_hovered(true);
    }

    /// Updates the window's hover state from mouse moves and exits, then delivers the event.
    pub(crate) fn simulate_input(&self, event: PlatformInput) -> bool {
        match &event {
            PlatformInput::MouseMove(_) => self.set_hovered(true),
            PlatformInput::MouseExited(_) => self.set_hovered(false),
            // Native windows are entered by moving the pointer, before any other pointer input.
            PlatformInput::MouseDown(_)
            | PlatformInput::MouseUp(_)
            | PlatformInput::Scroll(_)
            | PlatformInput::Pinch(_)
            | PlatformInput::MousePressure(_)
            | PlatformInput::FileDrop(_)
            | PlatformInput::KeyDown(_)
            | PlatformInput::KeyUp(_)
            | PlatformInput::ModifiersChanged(_)
            | PlatformInput::Touch(_)
            | PlatformInput::LongPress(_)
            | PlatformInput::TouchDrag(_)
            | PlatformInput::BackGesture(_) => {}
        }
        {
            let mut state = self.state.borrow_mut();
            if let PlatformInput::MouseMove(_) = &event
                && let Some(platform) = state.platform.upgrade()
            {
                platform.restore_cursor_visibility();
            }
            state.track_input(&event);
        }
        self.with_callback(
            |state| &mut state.input_callback,
            |callback| callback(event),
        )
        .is_some_and(|result| !result.propagate)
    }
}

#[cfg(test)]
impl TestWindow {
    pub(crate) fn simulate_close(&self) {
        let callback = self.state.borrow_mut().close_callback.take();
        if let Some(callback) = callback {
            callback();
        }
    }

    pub(crate) fn virtual_keyboard_requests(&self) -> usize {
        self.state.borrow().virtual_keyboard_requests
    }

    pub(crate) fn virtual_keyboard_dismissals(&self) -> usize {
        self.state.borrow().virtual_keyboard_dismissals
    }

    /// Every [`TextInputConfiguration`] forwarded to this window, in order.
    pub(crate) fn text_input_configurations(&self) -> Vec<TextInputConfiguration> {
        self.state.borrow().text_input_configurations.clone()
    }

    pub(crate) fn text_input_state_changes(&self) -> Vec<TextInputStateChange> {
        self.state.borrow().text_input_state_changes.clone()
    }

    /// How many native views are attached to the window.
    pub(crate) fn attached_native_view_count(&self) -> usize {
        self.state.borrow().attached_native_views.get()
    }

    /// The native view the window last gave keyboard input to.
    pub(crate) fn focused_native_view(&self) -> Option<NativeViewId> {
        self.state.borrow().focused_native_view
    }

    /// Asks the window which native view a mouse event at `position` reaches.
    pub(crate) fn hit_test_native_view(&self, position: Point<Pixels>) -> Option<NativeViewId> {
        self.with_callback(
            |state| &mut state.hit_test_native_view_callback,
            |callback| callback(position),
        )?
    }

    /// Acts as if the user pressed a key while a native view had keyboard input,
    /// and returns whether the window used the key before the view saw it.
    pub(crate) fn simulate_key_down_before_native_view(&self, event: KeyDownEvent) -> bool {
        self.with_callback(
            |state| &mut state.key_down_before_native_view_callback,
            |callback| callback(event),
        )
        .unwrap_or(false)
    }

    /// Acts as if the user moved keyboard input to a native view through the platform.
    pub(crate) fn simulate_native_view_focused(&self, id: NativeViewId) {
        self.state.borrow_mut().focused_native_view = Some(id);
        self.with_callback(
            |state| &mut state.native_view_focused_callback,
            |callback| callback(id),
        );
    }

    /// Returns how many times this window's frame waker has been invoked.
    pub(crate) fn frame_wake_count(&self) -> usize {
        self.state.borrow().frame_wake_count.get()
    }

    /// Queries the window control at a logical client point without moving the pointer.
    pub(crate) fn simulate_window_control_hit_test(
        &self,
        position: Point<Pixels>,
    ) -> Option<WindowControlArea> {
        self.with_callback(
            |state| &mut state.hit_test_window_control_callback,
            |callback| callback(position),
        )?
    }

    pub(crate) fn external_drag_files(&self) -> Vec<(PathBuf, bool)> {
        self.state.borrow().external_drag_files.clone()
    }

    pub(crate) fn set_start_external_drag_result(&self, result: bool) {
        self.state.borrow_mut().start_external_drag_result = result;
    }
}

//! The window a view is in, and window controls for custom title bars.

use std::ptr::NonNull;

use elegance_sys as sys;

use crate::app::TitleBar;
use crate::dsl::ElgNew;
use crate::error::ffi;
use crate::ffi as cffi;
use crate::geometry::Rect;
use crate::view::{IntoView, View};

/// The window a view is in (`Environment::<WindowKey>`): close, minimize, maximize it.
/// Methods do nothing on the empty handle ([`WindowHandle::none`], the default).
pub struct WindowHandle {
    ptr: Option<NonNull<sys::WindowHandle>>,
}

impl Clone for WindowHandle {
    fn clone(&self) -> Self {
        match self.ptr {
            Some(ptr) => Self::from_raw(unsafe { sys::elg_window_clone(ptr.as_ptr()) }),
            None => Self::none(),
        }
    }
}

impl Drop for WindowHandle {
    fn drop(&mut self) {
        if let Some(ptr) = self.ptr {
            unsafe { sys::elg_window_free(ptr.as_ptr()) }
        }
    }
}

impl PartialEq for WindowHandle {
    fn eq(&self, other: &Self) -> bool {
        match (self.ptr, other.ptr) {
            (Some(a), Some(b)) => unsafe { sys::elg_window_eq(a.as_ptr(), b.as_ptr()) },
            (None, None) => true,
            _ => false,
        }
    }
}

impl Default for WindowHandle {
    fn default() -> Self {
        Self::none()
    }
}

impl Eq for WindowHandle {}

impl std::fmt::Debug for WindowHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.ptr {
            Some(ptr) => f.debug_tuple("WindowHandle").field(&ptr.as_ptr()).finish(),
            None => f.write_str("WindowHandle(none)"),
        }
    }
}

impl WindowHandle {
    /// The empty handle: no window.
    pub fn none() -> Self {
        Self { ptr: None }
    }
    /// Whether this is the empty handle.
    pub fn is_none(&self) -> bool {
        self.ptr.is_none()
    }
    pub(crate) fn from_raw(ptr: *mut sys::WindowHandle) -> Self {
        Self { ptr: NonNull::new(ptr) }
    }
    pub(crate) fn as_ptr(&self) -> *const sys::WindowHandle {
        self.ptr.map_or(std::ptr::null(), |p| p.as_ptr())
    }

    pub fn close(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_close(self.as_ptr()));
        }
    }
    pub fn minimize(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_minimize(self.as_ptr()));
        }
    }
    pub fn toggle_maximized(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_toggle_maximized(self.as_ptr()));
        }
    }
    pub fn is_maximized(&self) -> bool {
        self.ptr.is_some() && ffi!(sys::elg_window_is_maximized(self.as_ptr()))
    }
    /// Whether the window system last reported the window as fullscreen: `false` until it does,
    /// and for popups, embedded UIs and windows that are gone. A tracked read.
    pub fn is_fullscreen(&self) -> bool {
        self.ptr.is_some() && ffi!(sys::elg_window_is_fullscreen(self.as_ptr()))
    }
    /// Asks the window system to make the window fullscreen. It never waits or fails: if the
    /// window system refuses, [`WindowHandle::is_fullscreen`] stays `false`.
    pub fn enter_fullscreen(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_enter_fullscreen(self.as_ptr()));
        }
    }
    /// Asks the window system to take the window out of fullscreen. The size it then has is the
    /// window system's. Never waits or fails.
    pub fn leave_fullscreen(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_leave_fullscreen(self.as_ptr()));
        }
    }
    /// Enters fullscreen if the window isn't in it, else leaves it.
    pub fn toggle_fullscreen(&self) {
        if self.ptr.is_some() {
            ffi!(sys::elg_window_toggle_fullscreen(self.as_ptr()));
        }
    }
    pub fn is_active(&self) -> bool {
        self.ptr.is_some() && ffi!(sys::elg_window_is_active(self.as_ptr()))
    }
    /// The window's [`WindowDesc::title_bar`](crate::WindowDesc::title_bar).
    pub fn title_bar(&self) -> TitleBar {
        if self.ptr.is_none() {
            return TitleBar::System;
        }
        match ffi!(sys::elg_window_title_bar(self.as_ptr())) {
            1 => TitleBar::Hidden,
            2 => TitleBar::Integrated,
            _ => TitleBar::System,
        }
    }
    /// Where the system draws its window controls over the content (the traffic lights of a
    /// `TitleBar::Integrated` window on macOS), in the window's points. Empty where it doesn't
    /// (other title bars and platforms, fullscreen). Keep content clear of it. A tracked read:
    /// closures that call it rerun when it changes.
    pub fn system_controls_frame(&self) -> Rect {
        if self.ptr.is_none() {
            return Rect::default();
        }
        Rect::from_c(ffi!(sys::elg_window_system_controls_frame(self.as_ptr())))
    }
    /// Asks to be told whether a frame of this window was presented. `callback` runs once, on
    /// the UI thread, at the next turn between events once the outcome is known, and never inside
    /// this call; it gets `true` if the frame was presented and `false` if not (for instance when
    /// the window is hidden or minimized, or closed before the result was known).
    ///
    /// Which frame it is about is settled when the turn in which you ask ends: the latest frame
    /// that is waiting to be drawn then, or the next one if the window has changes or a running
    /// animation that no frame has drawn. A frame that changes nothing on the screen is passed
    /// over, and a frame replaced before it is drawn shares the result of the one that replaces
    /// it. Callbacks for one frame run in the order they were asked for, and each runs even when
    /// another panics. The callbacks of a window that closes run at the next turn (with `false` when their
    /// frame's result isn't known); those of a window still open when `App::run` returns are
    /// dropped without running, as is the callback of the empty handle, of a window that has
    /// closed, and of any handle while no app runs. That is no error. A panic in `callback` goes
    /// to the app's error handler like those of other callbacks.
    ///
    /// No platform layer reports presentation yet: on every platform the result is `true` once
    /// Elegance has submitted the frame for presentation, which doesn't mean that the frame is on
    /// the screen. UI thread.
    pub fn on_presented(&self, callback: impl FnOnce(bool) + 'static) {
        let callback = std::cell::RefCell::new(Some(callback));
        let closure = cffi::consumer::<i32, _>(move |presented| {
            let callback = callback.borrow_mut().take();
            if let Some(callback) = callback {
                callback(presented != 0);
            }
        });
        ffi!(sys::elg_window_on_presented(self.as_ptr(), closure));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowControlsStyle {
    /// The platform's: caption buttons on Windows and Linux, traffic lights on macOS.
    #[default]
    Automatic,
    /// Minimize / maximize / close buttons, as on Windows.
    Caption,
    /// Three colored circles, as on macOS.
    TrafficLights,
}

/// Minimize, maximize, and close buttons for a window with `TitleBar::Hidden`. With
/// `WindowControlsStyle::Automatic` they show only in hidden-title-bar windows: where the system
/// draws its own controls (`TitleBar::System` and `Integrated`) this is empty, so the same layout
/// works with either.
pub struct WindowControls {
    style: WindowControlsStyle,
    minimize: bool,
    maximize: bool,
}

impl Default for WindowControls {
    fn default() -> Self {
        Self { style: WindowControlsStyle::Automatic, minimize: true, maximize: true }
    }
}

#[elegance_macros::elg_builder]
impl WindowControls {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn style(mut self, style: impl Into<WindowControlsStyle>) -> Self {
        self.style = style.into();
        self
    }
    pub fn minimize(mut self, shown: bool) -> Self {
        self.minimize = shown;
        self
    }
    pub fn maximize(mut self, shown: bool) -> Self {
        self.maximize = shown;
        self
    }
}

impl ElgNew<()> for WindowControls {
    type Out = WindowControls;
    fn elg_new(_: ()) -> WindowControls {
        WindowControls::default()
    }
}

impl IntoView for WindowControls {
    fn into_view(self) -> View {
        View::from_raw(ffi!(sys::elg_window_controls(self.style as i32, self.minimize, self.maximize)))
    }
}

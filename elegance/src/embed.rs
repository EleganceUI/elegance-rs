//! Embedded mode: UIs that a host program drives itself, without a window or an event loop of
//! Elegance's own (ELGSPEC-0038). The host calls [`EmbedHost::update`] when it was woken,
//! [`EmbedHost::frame`] to lay out and paint the UIs that changed, and passes its input to
//! [`EmbedUi`]'s methods.
//!
//! Threads: everything here belongs to the *UI thread*, the thread that made the first UI, and
//! none of these types is `Send`. The `wake` function is the exception: it may run on any thread,
//! also from inside calls into Elegance, so it must only signal the host's own loop.
//!
//! There is no `quit`: the host ends by dropping its UIs and then the host (the native host is
//! freed when the last of the `EmbedHost`, its `EmbedUi`s and the render side is dropped). Drop the
//! render session, images and timelines first: freeing the host from another thread than the UI
//! thread is deferred to the end of the next `update()`.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::rc::Rc;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use elegance_sys as sys;

use crate::error::{self, Error, ErrorKind};
use crate::events::{
    KeyEvent, KeyEventKind, PointerEvent, PointerEventKind, PointerStyle, ScrollEvent, TextInputEvent,
    TextInputKind,
};
use crate::ffi as cffi;
use crate::geometry::Size;
use crate::view::IntoView;

type Wake = Box<dyn Fn() + Send + Sync>;
type ClipboardGet = Box<dyn Fn() -> String + Send>;
type ClipboardSet = Box<dyn Fn(&str) + Send>;

/// What a host gives Elegance: how to wake it, and the clipboard.
pub struct EmbedHostDesc {
    wake: Wake,
    clipboard: Option<(ClipboardGet, ClipboardSet)>,
    adapter: (u32, u32),
}

impl EmbedHostDesc {
    /// `wake` runs on any thread, also inside calls into Elegance, when the host should call
    /// [`EmbedHost::update`]. It must only signal the host's loop, must not call Elegance, and must
    /// not panic (a panic on another thread is lost).
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { wake: Box::new(wake), clipboard: None, adapter: (0, 0) }
    }

    /// The GPU the host's images are on, by PCI vendor and device id; 0 and 0: any. Beginning the
    /// render side fails when the device is on another adapter.
    pub fn adapter(mut self, vendor_id: u32, device_id: u32) -> Self {
        self.adapter = (vendor_id, device_id);
        self
    }

    /// The functions run on the UI thread, but are `Send` because the last owner of the host may drop
    /// them on the render thread. Without a clipboard, reading it gives the empty text and writing
    /// does nothing.
    pub fn clipboard(mut self, get: impl Fn() -> String + Send + 'static, set: impl Fn(&str) + Send + 'static) -> Self {
        self.clipboard = Some((Box::new(get), Box::new(set)));
        self
    }
}

struct HostPtr(NonNull<sys::ElgEmbedHost>);

// The native host's render calls come from the render thread and the rest from the UI thread; the
// native host synchronizes them itself. It is freed when the last `Arc` goes: the UIs and the
// render side keep it alive.
unsafe impl Send for HostPtr {}
unsafe impl Sync for HostPtr {}

impl Drop for HostPtr {
    fn drop(&mut self) {
        unsafe { sys::elg_embed_host_free(self.0.as_ptr()) };
        let _ = error::result();
    }
}

/// The host of a process's embedded UIs. Only one at a time can have UIs.
pub struct EmbedHost {
    inner: Arc<HostPtr>,
    _ui_thread: PhantomData<*const ()>,
}

/// What [`EmbedHost::update`] found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmbedUpdate {
    /// When to call `update` again if nothing wakes the host first, counted from the call.
    pub next_due_in: Option<Duration>,
    /// A UI needs [`EmbedHost::frame`].
    pub frame_needed: bool,
}

/// A UI that [`EmbedHost::frame`] laid out and painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EmbedFrame {
    ui: NonNull<sys::ElgEmbedUi>,
    /// Its size in points.
    pub size: Size,
    /// Its size in pixels at its scale.
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Its first frame.
    pub first: bool,
    /// Its size in points or pixels changed since the frame before (a change of scale counts).
    pub size_changed: bool,
}

impl EmbedFrame {
    /// Whether this is `ui`'s frame.
    pub fn is(&self, ui: &EmbedUi) -> bool {
        self.ui == ui.shared.ptr
    }
}

impl EmbedHost {
    /// Makes the host. Fails if an app runs or another host has UIs.
    #[track_caller]
    pub fn new(desc: EmbedHostDesc) -> Result<Self, Error> {
        let library = unsafe { sys::elg_abi_version() };
        if library != sys::ELG_ABI_VERSION {
            panic!(
                "elegance: the Elegance library has C API version {library}, but elegance-sys was made for version {}",
                sys::ELG_ABI_VERSION
            );
        }
        let wake = desc.wake;
        let (get, set) = match desc.clipboard {
            Some((get, set)) => (
                cffi::closure(move |_, ret| unsafe { cffi::write_string(ret, &get()) }),
                cffi::closure(move |args, _| set(unsafe { (*(args as *const sys::ElgStr)).as_str() })),
            ),
            None => (sys::ElgClosure::NONE, sys::ElgClosure::NONE),
        };
        let c = sys::ElgEmbedHostDesc {
            wake: cffi::send_closure(move |_, _| wake()),
            clipboard_get: get,
            clipboard_set: set,
            adapter_vendor_id: desc.adapter.0,
            adapter_device_id: desc.adapter.1,
        };
        let ptr = unsafe { sys::elg_embed_host_new(&c) };
        error::result()?;
        let ptr = NonNull::new(ptr).expect("elegance: no embed host");
        Ok(Self { inner: Arc::new(HostPtr(ptr)), _ui_thread: PhantomData })
    }

    fn ptr(&self) -> *mut sys::ElgEmbedHost {
        self.inner.0.as_ptr()
    }

    /// Makes a UI. The first one makes the calling thread the UI thread. `content` is turned into
    /// the root view once, on the UI thread, before this returns.
    #[track_caller]
    pub fn ui(&self, desc: EmbedUiDesc, content: impl IntoView + 'static) -> Result<EmbedUi, Error> {
        let content = RefCell::new(Some(content));
        let content = cffi::closure(move |_, ret| unsafe {
            let view = content.borrow_mut().take().map(IntoView::into_view).unwrap_or_default();
            view.write_into(ret);
        });
        let c = sys::ElgEmbedUiDesc {
            scale: desc.scale,
            has_size: desc.size.is_some() as u32,
            size: desc.size.unwrap_or_default().c(),
            dark: desc.dark as u32,
        };
        let ptr = unsafe { sys::elg_embed_ui_new(self.ptr(), &c, content) };
        error::result()?;
        let ptr = NonNull::new(ptr).expect("elegance: no embedded UI");
        Ok(EmbedUi {
            shared: Arc::new(UiShared { ptr, live: Mutex::new(true) }),
            host: Arc::clone(&self.inner),
            _ui_thread: PhantomData,
        })
    }

    /// The render side's handle, which moves to the host's render thread (not the UI thread) to
    /// begin the device there ([`EmbedRenderHandle::begin`]).
    pub fn render_handle(&self) -> EmbedRenderHandle {
        EmbedRenderHandle { host: Arc::clone(&self.inner) }
    }

    /// Runs the work the host was woken for: posted tasks, timers that are due, effects. Never
    /// waits for the GPU.
    #[track_caller]
    pub fn update(&self) -> EmbedUpdate {
        let mut out = sys::ElgEmbedUpdate::default();
        error::ffi!(sys::elg_embed_update(self.ptr(), &mut out));
        EmbedUpdate {
            next_due_in: (out.has_next_due != 0).then(|| Duration::from_nanos(out.next_due_in_ns)),
            frame_needed: out.frame_needed != 0,
        }
    }

    /// Lays out and paints each UI that needs it, and returns what changed. For a UI without a
    /// size, the frame's size is the one its root view asks for.
    #[track_caller]
    pub fn frame(&self) -> Vec<EmbedFrame> {
        let frames: Rc<RefCell<Vec<EmbedFrame>>> = Rc::default();
        let changed = cffi::closure({
            let frames = Rc::clone(&frames);
            move |args, _| unsafe {
                let change = &*(args as *const sys::ElgEmbedUiChange);
                let Some(ui) = NonNull::new(change.ui) else { return };
                frames.borrow_mut().push(EmbedFrame {
                    ui,
                    size: Size::from_c(change.size),
                    pixel_width: change.pixel_width,
                    pixel_height: change.pixel_height,
                    first: change.flags & 1 != 0,
                    size_changed: change.flags & 2 != 0,
                });
            }
        });
        error::ffi!(sys::elg_embed_frame(self.ptr(), changed));
        frames.take()
    }
}

/// How an embedded UI is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EmbedUiDesc {
    /// Pixels per point; above 0.
    pub scale: f32,
    /// In points; `None`: as big as the root view asks.
    pub size: Option<Size>,
    /// The dark color scheme.
    pub dark: bool,
}

impl Default for EmbedUiDesc {
    fn default() -> Self {
        Self { scale: 1.0, size: None, dark: false }
    }
}

/// What a UI answers to an input event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmbedInputResult {
    /// A handler took the event, or Elegance acted on it (Tab moving focus, Copy, ...). A press on
    /// a `.window_drag_area()` is not handled, so the host can move its window; pointer moves and
    /// leaves are handled only when a handler takes them.
    pub handled: bool,
    /// What the UI wants over the pointer after the event; never `Automatic`.
    pub pointer_style: PointerStyle,
}

impl EmbedInputResult {
    fn from_c(out: sys::ElgEmbedInputResult) -> Self {
        let pointer_style = match out.pointer_style {
            2 => PointerStyle::Pointer,
            3 => PointerStyle::Text,
            4 => PointerStyle::Crosshair,
            5 => PointerStyle::Move,
            6 => PointerStyle::Wait,
            7 => PointerStyle::Progress,
            8 => PointerStyle::ResizeHorizontal,
            9 => PointerStyle::ResizeVertical,
            10 => PointerStyle::ResizeNwse,
            11 => PointerStyle::ResizeNesw,
            12 => PointerStyle::NotAllowed,
            _ => PointerStyle::Arrow,
        };
        Self { handled: out.handled != 0, pointer_style }
    }
}

/// An embedded UI. Dropping it frees it.
pub struct EmbedUi {
    shared: Arc<UiShared>,
    // Keeps the native host alive.
    host: Arc<HostPtr>,
    _ui_thread: PhantomData<*const ()>,
}

/// The UI's pointer, and whether the UI still exists: the render thread draws it through an
/// [`EmbedUiHandle`], while the UI thread may drop it.
struct UiShared {
    ptr: NonNull<sys::ElgEmbedUi>,
    live: Mutex<bool>,
}

unsafe impl Send for UiShared {}
unsafe impl Sync for UiShared {}

impl Drop for EmbedUi {
    fn drop(&mut self) {
        // Waits for a render that is drawing this UI.
        let mut live = self.shared.live.lock().unwrap_or_else(|e| e.into_inner());
        *live = false;
        unsafe { sys::elg_embed_ui_free(self.shared.ptr.as_ptr()) };
        let _ = error::result();
        let _ = &self.host;
    }
}

impl EmbedUi {
    fn ptr(&self) -> *mut sys::ElgEmbedUi {
        self.shared.ptr.as_ptr()
    }

    /// A handle for the render thread to draw this UI with ([`EmbedRenderSession::render`]).
    pub fn render_handle(&self) -> EmbedUiHandle {
        EmbedUiHandle { shared: Arc::clone(&self.shared) }
    }

    /// Pixels per point; above 0.
    #[track_caller]
    pub fn set_scale(&self, scale: f32) {
        error::ffi!(sys::elg_embed_ui_set_scale(self.ptr(), scale));
    }

    /// In points; `None`: as big as the root view asks.
    #[track_caller]
    pub fn set_size(&self, size: Option<Size>) {
        error::ffi!(sys::elg_embed_ui_set_size(self.ptr(), size.is_some() as u32, size.unwrap_or_default().c()));
    }

    #[track_caller]
    pub fn set_dark(&self, dark: bool) {
        error::ffi!(sys::elg_embed_ui_set_dark(self.ptr(), dark as u32));
    }

    /// A pointer event, in the UI's points. The pointer leaving the UI is `PointerEventKind::Cancel`.
    #[track_caller]
    pub fn pointer(&self, event: &PointerEvent) -> EmbedInputResult {
        let c = sys::ElgPointerEvent {
            kind: match event.kind {
                PointerEventKind::Down => 0,
                PointerEventKind::Up => 1,
                PointerEventKind::Move => 2,
                PointerEventKind::Cancel => 3,
                PointerEventKind::Hover => 4,
            },
            location: event.location.c(),
            button: event.button.c(),
            click_count: event.click_count,
            modifiers: event.modifiers.0,
            window_location: event.window_location.c(),
        };
        self.input(|out| unsafe { sys::elg_embed_pointer(self.ptr(), &c, out) })
    }

    /// A scroll event, in the UI's points.
    #[track_caller]
    pub fn scroll(&self, event: &ScrollEvent) -> EmbedInputResult {
        let c = sys::ElgScrollEvent {
            location: event.location.c(),
            window_location: event.window_location.c(),
            dx: event.dx,
            dy: event.dy,
            precise: event.precise,
            modifiers: event.modifiers.0,
            phase: event.phase as i32,
            momentum: event.momentum,
            time: event.time,
        };
        self.input(|out| unsafe { sys::elg_embed_scroll(self.ptr(), &c, out) })
    }

    /// A key event.
    #[track_caller]
    pub fn key(&self, event: &KeyEvent) -> EmbedInputResult {
        let c = sys::ElgKeyEvent {
            kind: match event.kind {
                KeyEventKind::Down => 0,
                KeyEventKind::Up => 1,
            },
            key: event.key as i32,
            modifiers: event.modifiers.0,
            repeat: event.repeat,
        };
        self.input(|out| unsafe { sys::elg_embed_key(self.ptr(), &c, out) })
    }

    /// Text from the keyboard or an input method.
    #[track_caller]
    pub fn text(&self, event: &TextInputEvent) -> EmbedInputResult {
        let c = sys::ElgTextInputEvent {
            kind: match event.kind {
                TextInputKind::Commit => 0,
                TextInputKind::Composition => 1,
            },
            text: cffi::s(&event.text),
            cursor: event.cursor,
        };
        self.input(|out| unsafe { sys::elg_embed_text(self.ptr(), &c, out) })
    }

    /// The host's keyboard focus moved away from the UI or came back. Moving away takes focus
    /// from the view that has it (`handled`).
    #[track_caller]
    pub fn focus(&self, focused: bool) -> EmbedInputResult {
        self.input(|out| unsafe { sys::elg_embed_focus(self.ptr(), focused as u32, out) })
    }

    #[track_caller]
    fn input(&self, call: impl FnOnce(*mut sys::ElgEmbedInputResult)) -> EmbedInputResult {
        let mut out = sys::ElgEmbedInputResult::default();
        call(&mut out);
        error::check();
        EmbedInputResult::from_c(out)
    }
}

/// What the device that [`EmbedRenderHandle::begin`] made can share with the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmbedCaps {
    /// Bit (kind - 1) for each kind of image it imports: kind 1 is a memory object of the Mikros
    /// kernel ([`EmbedImageDesc::memory_handle`]). 0 on platforms without any.
    pub image_kinds: u32,
    /// Bit (kind - 1) for each kind of timeline: kind 1 is a timeline of the Mikros kernel.
    pub sync_kinds: u32,
    /// The longest side of an image, in pixels.
    pub max_texture_side: u32,
    /// The adapter the device is on.
    pub adapter_vendor_id: u32,
    pub adapter_device_id: u32,
}

/// The kind of image and timeline that Mikros hosts share: a kernel handle.
pub const EMBED_KIND_MIKROS_HANDLE: u32 = 1;

/// The render side of a host, for the host's render thread: `Send`, unlike the host itself. It
/// keeps the native host alive.
pub struct EmbedRenderHandle {
    host: Arc<HostPtr>,
}

impl EmbedRenderHandle {
    /// Makes the GPU device, on the adapter the host named, and blocks until it exists. Call it on
    /// the render thread, which isn't the UI thread, and make every other render call from there.
    /// Call it again after [`EmbedRenderError::DeviceLost`] (after dropping the old session and
    /// its images and timelines), sharing the images again.
    pub fn begin(&mut self) -> Result<(EmbedRenderSession<'_>, EmbedCaps), Error> {
        let mut caps = sys::ElgEmbedCaps::default();
        let ok = unsafe { sys::elg_embed_render_begin(self.host.0.as_ptr(), &mut caps) };
        error::result()?;
        if ok == 0 {
            return Err(Error::new(ErrorKind::Other, "elegance: couldn't begin the render side"));
        }
        let caps = EmbedCaps {
            image_kinds: caps.image_kinds,
            sync_kinds: caps.sync_kinds,
            max_texture_side: caps.max_texture_side,
            adapter_vendor_id: caps.adapter_vendor_id,
            adapter_device_id: caps.adapter_device_id,
        };
        Ok((EmbedRenderSession { host: &self.host, _render_thread: PhantomData }, caps))
    }
}

/// A running device. Not `Send`: all render calls come from the thread that began it. Dropping it
/// ends the device, and the images and timelines shared with it become stale.
pub struct EmbedRenderSession<'a> {
    host: &'a Arc<HostPtr>,
    _render_thread: PhantomData<*const ()>,
}

impl Drop for EmbedRenderSession<'_> {
    fn drop(&mut self) {
        unsafe { sys::elg_embed_render_end(self.host.0.as_ptr()) };
        let _ = error::result();
    }
}

/// A UI, as the render thread draws it. If the UI was dropped, rendering it is an error.
#[derive(Clone)]
pub struct EmbedUiHandle {
    shared: Arc<UiShared>,
}

/// An image of the host's to share with the device.
#[derive(Clone, Copy, Debug)]
pub struct EmbedImageDesc {
    /// [`EMBED_KIND_MIKROS_HANDLE`].
    pub kind: u32,
    /// 1: RGBA8, 2: BGRA8 (UNORM, drawn through its sRGB view).
    pub format: u32,
    /// In pixels: the size of the UI's frame.
    pub width: u32,
    pub height: u32,
    /// The kernel handle of the memory object; Elegance duplicates it.
    pub memory_handle: u32,
    /// The `VkImageCreateInfo` of the image the memory is bound to, as for a GPU image's frame.
    pub vk_image_create_info: *const c_void,
    pub vk_memory_type_index: u32,
    pub vk_dedicated_allocation: bool,
    pub vk_allocation_size: u64,
}

/// An image shared with the device. Drop it on the render thread.
pub struct EmbedImage {
    ptr: NonNull<sys::ElgEmbedImage>,
    _host: Arc<HostPtr>,
    _render_thread: PhantomData<*const ()>,
}

impl Drop for EmbedImage {
    fn drop(&mut self) {
        unsafe { sys::elg_embed_image_free(self.ptr.as_ptr()) };
        let _ = error::result();
    }
}

/// A timeline shared with the device, for acquire points. Drop it on the render thread.
pub struct EmbedTimeline {
    ptr: NonNull<sys::ElgEmbedTimeline>,
    _host: Arc<HostPtr>,
    _render_thread: PhantomData<*const ()>,
}

impl Drop for EmbedTimeline {
    fn drop(&mut self) {
        unsafe { sys::elg_embed_timeline_free(self.ptr.as_ptr()) };
        let _ = error::result();
    }
}

/// A point on a timeline that Elegance waits for before it writes an image.
#[derive(Clone, Copy, Default)]
pub struct EmbedPoint<'a> {
    /// `None`: the point has been reached.
    pub timeline: Option<&'a EmbedTimeline>,
    pub value: u64,
    /// The layouts of the host's release of the image to Elegance.
    pub vk_old_layout: i32,
    pub vk_new_layout: i32,
}

/// What the host waits for before it reads the image after a render.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmbedRelease {
    /// 0: nothing to wait for; [`EMBED_KIND_MIKROS_HANDLE`]: a timeline of the Mikros kernel.
    pub kind: u32,
    /// The timeline's kernel handle, borrowed: valid until the image's next render or its free;
    /// duplicate it to keep it.
    pub handle: u32,
    /// The value that Elegance's GPU work signals when the image holds the whole frame.
    pub value: u64,
    /// The layouts of the image's release back to the host.
    pub vk_old_layout: i32,
    pub vk_new_layout: i32,
}

/// What the host waits for after a render, before it reads the images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmbedRendered {
    pub target: EmbedRelease,
    /// The backdrop's release, if one was given.
    pub backdrop: Option<EmbedRelease>,
}

/// Why a render drew nothing; the host's image is as it was.
#[derive(Debug)]
pub enum EmbedRenderError {
    /// The device is lost: drop the session and the images and timelines, `begin` again, share
    /// the images again and render again.
    DeviceLost,
    /// The image isn't the size of the UI's last frame.
    SizeMismatch,
    /// An image or timeline of a device before the current one.
    StaleHandle,
    /// The UI has no frame yet (see [`EmbedHost::frame`]).
    NoFrame,
    /// The UI was dropped.
    UiGone,
    /// A usage or GPU error, such as an image or timeline of another host, or a backdrop that is the
    /// target.
    Failed(Error),
}

impl EmbedRenderSession<'_> {
    fn host(&self) -> *mut sys::ElgEmbedHost {
        self.host.0.as_ptr()
    }

    /// Shares an image of the host's with the device. Blocks until the device accepted it.
    ///
    /// # Safety
    /// `desc.vk_image_create_info` must point to a valid `VkImageCreateInfo` (with its `pNext`
    /// chain), and `desc.memory_handle` must be the kernel handle of the memory object that the
    /// image is bound to.
    pub unsafe fn share_image(&self, desc: &EmbedImageDesc) -> Result<EmbedImage, Error> {
        let c = sys::ElgEmbedImageDesc {
            kind: desc.kind,
            format: desc.format,
            width: desc.width,
            height: desc.height,
            memory_handle: desc.memory_handle,
            vk_image_create_info: desc.vk_image_create_info,
            vk_memory_type_index: desc.vk_memory_type_index,
            vk_dedicated_allocation: desc.vk_dedicated_allocation as u32,
            vk_allocation_size: desc.vk_allocation_size,
        };
        let ptr = unsafe { sys::elg_embed_image_share(self.host(), &c) };
        error::result()?;
        let ptr = NonNull::new(ptr).expect("elegance: no shared image");
        Ok(EmbedImage { ptr, _host: Arc::clone(self.host), _render_thread: PhantomData })
    }

    /// Shares a timeline of the host's, for acquire points. `handle`: its kernel handle for
    /// [`EMBED_KIND_MIKROS_HANDLE`]; Elegance duplicates it.
    pub fn share_timeline(&self, kind: u32, handle: u32) -> Result<EmbedTimeline, Error> {
        let ptr = unsafe { sys::elg_embed_timeline_share(self.host(), kind, handle) };
        error::result()?;
        let ptr = NonNull::new(ptr).expect("elegance: no shared timeline");
        Ok(EmbedTimeline { ptr, _host: Arc::clone(self.host), _render_thread: PhantomData })
    }

    /// Draws the UI's latest frame into `target`, once `acquire` is reached. Returns when the GPU
    /// work is submitted: it waits for neither the GPU nor the UI thread. `backdrop` is an image
    /// of what lies behind the UI, of the target's size and scale, that the UI's backdrop blurs
    /// show; it is not drawn into the target, and must not be the target.
    pub fn render(
        &self,
        ui: &EmbedUiHandle,
        target: &EmbedImage,
        acquire: EmbedPoint<'_>,
        backdrop: Option<(&EmbedImage, EmbedPoint<'_>)>,
    ) -> Result<EmbedRendered, EmbedRenderError> {
        let point = |point: EmbedPoint<'_>| sys::ElgEmbedPoint {
            timeline: point.timeline.map_or(std::ptr::null_mut(), |t| t.ptr.as_ptr()),
            value: point.value,
            vk_old_layout: point.vk_old_layout,
            vk_new_layout: point.vk_new_layout,
        };
        let c = sys::ElgEmbedRender {
            target: target.ptr.as_ptr(),
            acquire: point(acquire),
            backdrop: backdrop.map_or(std::ptr::null_mut(), |(image, _)| image.ptr.as_ptr()),
            backdrop_acquire: backdrop.map(|(_, acquire)| point(acquire)).unwrap_or_default(),
        };
        let mut out = sys::ElgEmbedRendered::default();
        // The UI can't be freed while it is drawn.
        let live = ui.shared.live.lock().unwrap_or_else(|e| e.into_inner());
        if !*live {
            return Err(EmbedRenderError::UiGone);
        }
        let status = unsafe { sys::elg_embed_render(self.host(), ui.shared.ptr.as_ptr(), &c, &mut out) };
        drop(live);
        let release = |r: sys::ElgEmbedRelease| EmbedRelease {
            kind: r.kind,
            handle: r.handle,
            value: r.value,
            vk_old_layout: r.vk_old_layout,
            vk_new_layout: r.vk_new_layout,
        };
        match status {
            0 => Ok(EmbedRendered { target: release(out.target), backdrop: backdrop.map(|_| release(out.backdrop)) }),
            1 => Err(EmbedRenderError::DeviceLost),
            2 => Err(EmbedRenderError::SizeMismatch),
            3 => Err(EmbedRenderError::StaleHandle),
            4 => Err(EmbedRenderError::NoFrame),
            _ => Err(EmbedRenderError::Failed(
                error::result()
                    .err()
                    .unwrap_or_else(|| Error::new(ErrorKind::Other, "elegance: render failed")),
            )),
        }
    }
}

//! The few calls of libmpv's client API the player makes (mpv/client.h). The render API is used from the
//! video view (native/video_view.m).

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::NonNull,
};

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
}

pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_DOUBLE: c_int = 5;

unsafe extern "C" {
    fn mpv_create() -> *mut c_void;
    fn mpv_initialize(ctx: *mut c_void) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut c_void);
    fn mpv_set_option_string(ctx: *mut c_void, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_set_property_string(ctx: *mut c_void, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_get_property_string(ctx: *mut c_void, name: *const c_char) -> *mut c_char;
    fn mpv_free(data: *mut c_void);
    fn mpv_command(ctx: *mut c_void, args: *mut *const c_char) -> c_int;
    fn mpv_command_async(ctx: *mut c_void, reply: u64, args: *mut *const c_char) -> c_int;
    fn mpv_observe_property(ctx: *mut c_void, reply: u64, name: *const c_char, format: c_int) -> c_int;
    fn mpv_wait_event(ctx: *mut c_void, timeout: f64) -> *mut RawEvent;
    fn mpv_set_wakeup_callback(ctx: *mut c_void, cb: Option<extern "C" fn(*mut c_void)>, d: *mut c_void);
    fn mpv_error_string(error: c_int) -> *const c_char;

}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn nl_video_view_create(mpv: *mut c_void) -> *mut c_void;
    fn nl_video_view_shutdown(view: *mut c_void);
    fn nl_hide_cursor_until_mouse_moves();
    fn nl_set_app_icon(bytes: *const c_void, length: std::ffi::c_ulong);
    fn nl_on_battery() -> std::ffi::c_int;
}

/// Whether the Mac runs on its battery now (never elsewhere, for now).
pub fn on_battery() -> bool {
    #[cfg(target_os = "macos")]
    // SAFETY: reads the power source; no arguments, nothing kept.
    unsafe {
        return nl_on_battery() != 0;
    }
    #[allow(unreachable_code)]
    false
}

/// The cat in the Dock for a copy run without its app bundle.
pub fn set_app_icon(_png: &[u8]) {
    #[cfg(target_os = "macos")]
    // SAFETY: the bytes outlive the call; AppKit copies them into its image.
    unsafe {
        nl_set_app_icon(_png.as_ptr().cast(), _png.len() as std::ffi::c_ulong)
    }
}

pub fn hide_cursor_until_mouse_moves() {
    #[cfg(target_os = "macos")]
    // SAFETY: an AppKit class method with no arguments, called on the main thread.
    unsafe {
        nl_hide_cursor_until_mouse_moves()
    }
}

pub enum Event {
    Property(String, Value),
    FileLoaded,
    EndFile { error: Option<String>, eof: bool },
    Shutdown,
}

pub enum Value {
    None,
    Flag(bool),
    Double(f64),
    Text(String),
}

/// One mpv player. Used from the main thread; its wakeup callback may fire on any thread.
pub struct Mpv {
    handle: NonNull<c_void>,
    view: Option<NonNull<c_void>>,
}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> anyhow::Result<Mpv> {
        // SAFETY: mpv_create has no preconditions; a null return is checked.
        let handle = NonNull::new(unsafe { mpv_create() }).ok_or_else(|| anyhow::anyhow!("libmpv did not start"))?;
        let mpv = Mpv { handle, view: None };
        for (name, value) in options {
            mpv.set_option(name, value);
        }
        // SAFETY: the handle is live and not yet initialized.
        let status = unsafe { mpv_initialize(handle.as_ptr()) };
        if status < 0 {
            anyhow::bail!("libmpv did not initialize: {}", error_string(status));
        }
        Ok(mpv)
    }

    /// The video view for this player, retained for the caller (GPUI takes it as a native view). macOS only: on
    /// Windows mpv draws in a window of its own for now.
    #[cfg(target_os = "macos")]
    pub fn create_view(&mut self) -> NonNull<c_void> {
        // SAFETY: the handle is live; the view keeps it until shutdown, which drop does first.
        let view = NonNull::new(unsafe { nl_video_view_create(self.handle.as_ptr()) }).expect("video view");
        self.view = Some(view);
        view
    }

    pub fn set_option(&self, name: &str, value: &str) {
        let (n, v) = (cstr(name), cstr(value));
        // SAFETY: both strings live through the call.
        unsafe { mpv_set_option_string(self.handle.as_ptr(), n.as_ptr(), v.as_ptr()) };
    }

    pub fn set(&self, name: &str, value: &str) {
        let (n, v) = (cstr(name), cstr(value));
        // SAFETY: both strings live through the call.
        unsafe { mpv_set_property_string(self.handle.as_ptr(), n.as_ptr(), v.as_ptr()) };
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let n = cstr(name);
        // SAFETY: the returned string is owned by us and freed with mpv_free.
        unsafe {
            let raw = mpv_get_property_string(self.handle.as_ptr(), n.as_ptr());
            if raw.is_null() {
                return None;
            }
            let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
            mpv_free(raw.cast());
            Some(text)
        }
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: a null-terminated array of strings that live through the call.
        unsafe { mpv_command(self.handle.as_ptr(), ptrs.as_mut_ptr()) };
    }

    /// A command that may take a while (loading a file, adding a subtitle from the network).
    pub fn command_async(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: as command; mpv copies the arguments.
        unsafe { mpv_command_async(self.handle.as_ptr(), 0, ptrs.as_mut_ptr()) };
    }

    pub fn observe(&self, name: &str, format: c_int) {
        let n = cstr(name);
        // SAFETY: the string lives through the call.
        unsafe { mpv_observe_property(self.handle.as_ptr(), 0, n.as_ptr(), format) };
    }

    /// Calls `wake` (on any thread) whenever events are waiting.
    pub fn on_wakeup(&self, wake: Box<dyn Fn() + Send + Sync>) {
        extern "C" fn trampoline(data: *mut c_void) {
            // SAFETY: data is the leaked box below, alive for the process.
            let wake = unsafe { &*(data as *const Box<dyn Fn() + Send + Sync>) };
            wake();
        }
        let data = Box::into_raw(Box::new(wake));
        // SAFETY: the callback and its data outlive the handle (the data is leaked, a few bytes per player).
        unsafe { mpv_set_wakeup_callback(self.handle.as_ptr(), Some(trampoline), data.cast()) };
    }

    pub fn next_event(&self) -> Option<Event> {
        // SAFETY: the returned event lives until the next wait; everything is copied out before then.
        unsafe {
            let event = &*mpv_wait_event(self.handle.as_ptr(), 0.0);
            match event.event_id {
                0 => None,
                1 => Some(Event::Shutdown),
                8 => Some(Event::FileLoaded),
                7 => {
                    let end = &*(event.data as *const RawEndFile);
                    let error = (end.reason == 4).then(|| error_string(end.error));
                    Some(Event::EndFile { error, eof: end.reason == 0 })
                }
                22 => {
                    let property = &*(event.data as *const RawProperty);
                    let name = CStr::from_ptr(property.name).to_string_lossy().into_owned();
                    let value = if property.data.is_null() {
                        Value::None
                    } else {
                        match property.format {
                            FORMAT_FLAG => Value::Flag(*(property.data as *const c_int) != 0),
                            FORMAT_DOUBLE => Value::Double(*(property.data as *const f64)),
                            FORMAT_STRING => {
                                Value::Text(CStr::from_ptr(*(property.data as *const *const c_char)).to_string_lossy().into_owned())
                            }
                            _ => Value::None,
                        }
                    };
                    Some(Event::Property(name, value))
                }
                _ => Some(Event::Property(String::new(), Value::None)),
            }
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: the render context goes first, with its GL context current, then the player.
        unsafe {
            #[cfg(target_os = "macos")]
            if let Some(view) = self.view.take() {
                nl_video_view_shutdown(view.as_ptr());
            }
            mpv_terminate_destroy(self.handle.as_ptr());
        }
        give_back_freed_memory();
    }
}

/// A player gone leaves its buffers freed (up to 190 MB of stream ahead and behind, and its frames), but macOS's
/// allocator keeps the pages and they go on counting as Kinora's: after a movie it looked 300 MB bigger than it was.
/// This hands them back. Measured on a session after a movie: 674 MB to 482 MB, with the same live data.
fn give_back_freed_memory() {
    #[cfg(target_os = "macos")]
    // SAFETY: a malloc call that only releases free pages; a null zone means every zone.
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

fn error_string(error: c_int) -> String {
    // SAFETY: mpv returns a static string for any code.
    unsafe { CStr::from_ptr(mpv_error_string(error)).to_string_lossy().into_owned() }
}
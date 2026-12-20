//! The video's place inside Kinora's window, on Windows: a child window of Kinora's that mpv draws into (its --wid).
//! GPUI composites its own content over child windows (Kinora builds GPUI with that change, see Cargo.toml), so the
//! player's controls are drawn over the video wherever the player paints nothing, as on the Mac. The child window
//! and mpv's own window inside it are disabled, so the mouse goes through them to Kinora's controls.
//!
//! Elsewhere there is nothing to host: the Mac shows the video as a native view (native/video_view.m).

#[cfg(windows)]
mod imp {
    use std::{ffi::c_void, ptr::null};

    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::EnableWindow,
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GW_CHILD, GW_HWNDNEXT, GetClientRect, GetParent, GetWindow,
                HTTRANSPARENT, RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, WM_ERASEBKGND,
                WM_NCHITTEST, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOPARENTNOTIFY,
                WS_VISIBLE,
            },
        },
    };

    pub struct VideoHost {
        hwnd: HWND,
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match message {
            // The mouse is Kinora's: it goes on to the window underneath, which is Kinora's.
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            // mpv paints every pixel; nothing to erase.
            WM_ERASEBKGND => 1,
            // SAFETY: the arguments are the ones Windows passed in.
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    fn class() -> *const u16 {
        static NAME: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
        let name = NAME.get_or_init(|| {
            let name = wide("KinoraVideo");
            // SAFETY: the class's name and procedure live for the process; registering twice only fails.
            unsafe {
                let class = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(procedure),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&class);
            }
            name
        });
        name.as_ptr()
    }

    impl VideoHost {
        /// A child window filling the GPUI window's client area, for mpv to draw into.
        pub fn new(window: &gpui::Window) -> Option<VideoHost> {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
            let parent = handle.hwnd.get() as HWND;
            // SAFETY: parent is the live window GPUI gave us; the child is ours until drop.
            unsafe {
                let mut rect: RECT = std::mem::zeroed();
                GetClientRect(parent, &mut rect);
                let hwnd = CreateWindowExW(
                    WS_EX_NOPARENTNOTIFY,
                    class(),
                    null(),
                    WS_CHILD | WS_VISIBLE | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    parent,
                    std::ptr::null_mut(),
                    GetModuleHandleW(null()),
                    null::<c_void>(),
                );
                (!hwnd.is_null()).then_some(VideoHost { hwnd })
            }
        }

        /// What mpv's --wid takes.
        pub fn wid(&self) -> String {
            (self.hwnd as isize).to_string()
        }

        /// Fills the window again when it was resized, and keeps mpv's window inside disabled (it is created after
        /// playback starts, and would take the mouse).
        pub fn fit(&self) {
            // SAFETY: the window is ours and alive; its parent is GPUI's.
            unsafe {
                let parent = GetParent(self.hwnd);
                let (mut outer, mut inner): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
                GetClientRect(parent, &mut outer);
                GetClientRect(self.hwnd, &mut inner);
                if (outer.right, outer.bottom) != (inner.right, inner.bottom) {
                    SetWindowPos(self.hwnd, std::ptr::null_mut(), 0, 0, outer.right, outer.bottom, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE);
                }
                let mut child = GetWindow(self.hwnd, GW_CHILD);
                while !child.is_null() {
                    EnableWindow(child, 0);
                    child = GetWindow(child, GW_HWNDNEXT);
                }
            }
        }
    }

    impl Drop for VideoHost {
        fn drop(&mut self) {
            // SAFETY: ours, destroyed once, on the thread that made it.
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct VideoHost;

    impl VideoHost {
        pub fn new(_window: &gpui::Window) -> Option<VideoHost> {
            None
        }

        pub fn wid(&self) -> String {
            String::new()
        }

        pub fn fit(&self) {}
    }
}

pub use imp::VideoHost;

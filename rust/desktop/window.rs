use super::{Desktop, assets::Assets, design::Appearance, service::Activity};
use catalyst::App as Services;
use gpui_kit::*;
use serde_json::Value;
use std::{
    borrow::Cow,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub fn launch(service: Arc<Services>, settings: Value) -> anyhow::Result<()> {
    let failure = Arc::new(Mutex::new(None));
    let report = failure.clone();
    gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_global(Activity::default());
            // GPUI exits the process right after its quit handlers when Windows ends the
            // session, so this is the last chance to stop servers. After a normal close
            // everything has stopped already and it returns at once.
            let closing = service.clone();
            cx.on_app_quit(move |_| {
                closing.shutdown();
                async {}
            })
            .detach();
            let _ = cx.text_system().add_fonts(vec![
                Cow::Borrowed(include_bytes!("../../resources/fonts/SNPro-Regular.otf")),
                Cow::Borrowed(include_bytes!("../../resources/fonts/SNPro-Medium.otf")),
                Cow::Borrowed(include_bytes!("../../resources/fonts/SNPro-Semibold.otf")),
                Cow::Borrowed(include_bytes!("../../resources/fonts/SNPro-Bold.otf")),
                Cow::Borrowed(include_bytes!(
                    "../../resources/fonts/GoogleSansCode-VariableFont_wght.ttf"
                )),
            ]);
            let (reduced_motion, increased_contrast) = accessibility();
            cx.set_reduce_motion(reduced_motion);
            cx.set_global(Appearance { increased_contrast });
            // Use the native system title bar so the window controls match the platform.
            let mut options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Catalyst".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1170.), px(770.)),
                cx,
            )));
            options.window_min_size = Some(size(px(820.), px(550.)));
            options.app_id = Some("com.catalyst.app".into());
            let opening = gpui_kit::open_window(options, cx, move |w, cx| {
                w.set_window_title("Catalyst");
                cx.new(|cx| Desktop::new(service, &settings, w, cx))
            });
            cx.spawn(async move |cx| match opening.await {
                Ok(_) => {
                    cx.update(|cx| cx.activate(true));
                }
                Err(error) => {
                    *report.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    failure
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .map_or(Ok(()), Err)
}

/// Set while signing out or shutting down would lose something.
static HOLD: AtomicBool = AtomicBool::new(false);
/// Set when Windows wanted to end the session and was told to wait.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether Windows asked to end the session since the last call.
pub(super) fn session_ending() -> bool {
    ENDING.swap(false, Ordering::Relaxed)
}

#[cfg(windows)]
mod session {
    use super::{ENDING, HOLD, Ordering};
    use std::ffi::c_void;

    pub type Hwnd = *mut c_void;
    type Procedure = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        pub fn SetWindowSubclass(hwnd: Hwnd, proc: Procedure, id: usize, data: usize) -> i32;
        fn RemoveWindowSubclass(hwnd: Hwnd, proc: Procedure, id: usize) -> i32;
        fn DefSubclassProc(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn ShutdownBlockReasonCreate(hwnd: Hwnd, reason: *const u16) -> i32;
        pub fn ShutdownBlockReasonDestroy(hwnd: Hwnd) -> i32;
    }

    /// Answers WM_QUERYENDSESSION, which GPUI always accepts. It only touches atomics,
    /// because Windows can deliver the message while the app is in the middle of an update.
    pub unsafe extern "system" fn procedure(
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        id: usize,
        _: usize,
    ) -> isize {
        const WM_QUERYENDSESSION: u32 = 0x0011;
        const WM_NCDESTROY: u32 = 0x0082;
        if message == WM_QUERYENDSESSION && HOLD.load(Ordering::Relaxed) {
            ENDING.store(true, Ordering::Relaxed);
            return 0;
        }
        unsafe {
            if message == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, procedure, id);
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }
}

#[cfg(windows)]
fn native_handle(window: &Window) -> Option<session::Hwnd> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as session::Hwnd),
        _ => None,
    }
}

/// Lets [`hold_session`] delay a Windows sign-out or shutdown.
#[cfg(windows)]
pub(super) fn guard_session(window: &Window) {
    if let Some(hwnd) = native_handle(window) {
        // The live HWND belongs to this thread, and the procedure keeps no pointers.
        unsafe { session::SetWindowSubclass(hwnd, session::procedure, 1, 0) };
    }
}
#[cfg(not(windows))]
pub(super) fn guard_session(_window: &Window) {}

/// Holds the session open for `reason`, which Windows shows to the user, or releases it.
#[cfg(windows)]
pub(super) fn hold_session(window: &Window, reason: Option<&str>) {
    HOLD.store(reason.is_some(), Ordering::Relaxed);
    let Some(hwnd) = native_handle(window) else {
        return;
    };
    // Windows copies the NUL-terminated text before the call returns.
    unsafe {
        session::ShutdownBlockReasonDestroy(hwnd);
        if let Some(reason) = reason {
            let reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
            session::ShutdownBlockReasonCreate(hwnd, reason.as_ptr());
        }
    }
}
#[cfg(not(windows))]
pub(super) fn hold_session(_window: &Window, reason: Option<&str>) {
    HOLD.store(reason.is_some(), Ordering::Relaxed);
}

#[cfg(windows)]
pub(super) fn topmost(window: &Window, top: bool) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowPos(
            hwnd: *mut c_void,
            after: *mut c_void,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            flags: u32,
        ) -> i32;
    }
    if let Some(hwnd) = native_handle(window) {
        // Use the live HWND from GPUI, without changing focus, size, or position.
        unsafe {
            SetWindowPos(
                hwnd,
                if top { -1_isize } else { -2_isize } as *mut c_void,
                0,
                0,
                0,
                0,
                0x0013,
            );
        }
    }
}
#[cfg(not(windows))]
pub(super) fn topmost(_window: &Window, _top: bool) {}

#[cfg(windows)]
fn accessibility() -> (bool, bool) {
    use std::{ffi::c_void, mem::size_of, ptr};
    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, result: *mut c_void, flags: u32) -> i32;
    }
    let mut animation = 1_i32;
    let mut contrast = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        scheme: ptr::null_mut(),
    };
    // These Win32 queries write a BOOL and a correctly sized HIGHCONTRASTW respectively.
    unsafe {
        let motion = SystemParametersInfoW(0x1042, 0, ptr::from_mut(&mut animation).cast(), 0) != 0
            && animation == 0;
        let size = contrast.size;
        let high = SystemParametersInfoW(0x0042, size, ptr::from_mut(&mut contrast).cast(), 0) != 0
            && contrast.flags & 1 != 0;
        (motion, high)
    }
}

#[cfg(not(windows))]
fn accessibility() -> (bool, bool) {
    (false, false)
}

#[cfg(all(test, windows))]
mod tests {
    use super::{HOLD, Ordering, session, session_ending};
    use std::ptr;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            extended: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: session::Hwnd,
            menu: session::Hwnd,
            instance: session::Hwnd,
            param: session::Hwnd,
        ) -> session::Hwnd;
        fn DestroyWindow(hwnd: session::Hwnd) -> i32;
        fn SendMessageW(hwnd: session::Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[::core::prelude::v1::test]
    fn windows_waits_to_end_the_session_only_while_something_would_be_lost() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = ptr::null_mut();
        // A hidden system control stands in for the app's window.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                null,
                null,
                null,
                null,
            );
            assert!(!hwnd.is_null());
            assert!(session::SetWindowSubclass(hwnd, session::procedure, 1, 0) != 0);

            assert_eq!(SendMessageW(hwnd, 0x0011, 0, 0), 1);
            assert!(!session_ending());

            HOLD.store(true, Ordering::Relaxed);
            assert_eq!(SendMessageW(hwnd, 0x0011, 0, 0), 0);
            HOLD.store(false, Ordering::Relaxed);
            assert!(session_ending());
            assert!(!session_ending());
            assert!(DestroyWindow(hwnd) != 0);
        }
    }
}

use super::{Desktop, assets::Assets, design::Appearance, service::Activity};
use catalyst::App as Services;
use gpui_kit::*;
use serde_json::Value;
use std::{
    borrow::Cow,
    sync::{Arc, Mutex},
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

#[cfg(windows)]
pub(super) fn topmost(window: &Window, top: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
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
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        // Use the live HWND from GPUI, without changing focus, size, or position.
        unsafe {
            SetWindowPos(
                handle.hwnd.get() as *mut c_void,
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

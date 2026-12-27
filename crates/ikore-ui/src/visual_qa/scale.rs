//! Exercise a monitor change only on the disposable visual QA window.
//! The OS still draws the non-client area at the monitor's own DPI. The capture
//! reports the actual client viewport and the scale GPUI used to shape and paint.
use gpui::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn suggested(mut frame: Rect, client: Rect, size: (f32, f32), percent: u32) -> Rect {
    let physical = |logical: f32| (logical * percent as f32 / 100.).round() as i32;
    frame.right += physical(size.0) - (client.right - client.left);
    frame.bottom += physical(size.1) - (client.bottom - client.top);
    frame
}

/// The command line accepts only the four test scales. A normal launch, a
/// demo without a ready file and benchmarks never take this path.
pub(super) fn request(window: &Window, size: (f32, f32), percent: u32, cx: &App) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get();
    let dpi = percent * 96 / 100;
    // Delivery must wait until GPUI has left the frame that requested it.
    cx.background_executor()
        .spawn(async move {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
                fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
                fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
                fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
            }
            let (mut frame, mut client, mut owner) = (Rect::default(), Rect::default(), 0);
            // SAFETY: the handle is the one GPUI exposed for this window. Check
            // ownership before delivery, and keep the suggested RECT on this
            // stack until synchronous dispatch on the window thread returns.
            unsafe {
                if GetWindowThreadProcessId(hwnd, &mut owner) == 0
                    || owner != std::process::id()
                    || GetWindowRect(hwnd, &mut frame) == 0
                    || GetClientRect(hwnd, &mut client) == 0
                {
                    return;
                }
                let mut target = suggested(frame, client, size, percent);
                const WM_DPICHANGED: u32 = 0x02e0;
                SendMessageW(
                    hwnd,
                    WM_DPICHANGED,
                    (dpi | (dpi << 16)) as usize,
                    (&raw mut target) as isize,
                );
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_capture_uses_client_pixels_and_keeps_the_native_frame() {
        let frame = Rect {
            left: 8,
            top: 4,
            right: 2916,
            bottom: 1836,
        };
        let client = Rect {
            left: 0,
            top: 0,
            right: 2880,
            bottom: 1753,
        };
        for (percent, expected) in [
            (100, (1440, 900)),
            (125, (1800, 1125)),
            (150, (2160, 1350)),
            (200, (2880, 1800)),
        ] {
            let target = suggested(frame, client, (1440., 900.), percent);
            assert_eq!(
                (
                    target.right - target.left - 28,
                    target.bottom - target.top - 79
                ),
                expected
            );
            assert_eq!((target.left, target.top), (8, 4));
        }
    }
}

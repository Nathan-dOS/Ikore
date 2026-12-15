//! A hidden top-level window receives broadcasts (a message-only window would not).
//! All power requests, including the final release, run on the same OS thread.
use crate::AppCore;
use ikore_terminal::awake::{AwakeClock, PowerHold};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE,
        MsgWaitForMultipleObjectsEx, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, RegisterClassW, UnregisterClassW, WM_POWERBROADCAST,
        WM_SETTINGCHANGE, WNDCLASSW,
    },
};

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_SETTINGCHANGE {
        ikore_terminal::host_tools::path::invalidate();
    }
    if message == WM_POWERBROADCAST
        && let Some(clock) = AwakeClock::host()
    {
        match w as u32 {
            PBT_APMSUSPEND => clock.suspend(),
            PBT_APMRESUMEAUTOMATIC => clock.resume(),
            // SAFETY: forward the unchanged parameters from Windows to the default handler.
            _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
        }
        return 1;
    }
    // SAFETY: Windows owns this window and all four callback arguments are unchanged.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn request(enable: bool) -> bool {
    let flag = if enable {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: documented thread-local flags. No power scheme or display settings.
    unsafe { SetThreadExecutionState(flag) != 0 }
}

pub struct PowerMonitor(Arc<AtomicBool>, Option<JoinHandle<()>>);
impl PowerMonitor {
    pub fn start(core: &Arc<AppCore>) -> std::io::Result<Self> {
        let clock = AwakeClock::install();
        let core = Arc::downgrade(core);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = std::thread::Builder::new()
            .name("ikore-power".into())
            .spawn(move || {
                // SAFETY: the class name and callback remain valid for the life of the
                // hidden window. Class, message pump and teardown share the owner thread.
                unsafe {
                    let instance = GetModuleHandleW(std::ptr::null());
                    let name = windows_sys::core::w!("Ikore.PowerMonitor");
                    let class = WNDCLASSW {
                        hInstance: instance,
                        lpfnWndProc: Some(window_proc),
                        lpszClassName: name,
                        ..Default::default()
                    };
                    let atom = RegisterClassW(&class);
                    let window = CreateWindowExW(
                        0,
                        name,
                        name,
                        0,
                        0,
                        0,
                        0,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        instance,
                        std::ptr::null(),
                    );
                    if window.is_null() {
                        eprintln!("Power notifications unavailable. Using the clock gap fallback.");
                    }
                    let mut hold = PowerHold::default();
                    while !stopping.load(Ordering::Acquire) {
                        let mut message = MSG::default();
                        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0
                        {
                            DispatchMessageW(&message);
                        }
                        clock.now();
                        let Some(app) = core.upgrade() else {
                            break;
                        };
                        hold.update(
                            app.running_executions(),
                            app.persistence().host().limits().prevent_idle_sleep,
                            request,
                        );
                        drop(app);
                        MsgWaitForMultipleObjectsEx(
                            0,
                            std::ptr::null(),
                            250,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                    }
                    hold.update(0, false, request);
                    if !window.is_null() {
                        DestroyWindow(window);
                    }
                    if atom != 0 {
                        UnregisterClassW(name, instance);
                    }
                }
            })?;
        Ok(Self(stop, Some(worker)))
    }
}
impl Drop for PowerMonitor {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        if let Some(worker) = self.1.take() {
            let _ = worker.join();
        }
    }
}

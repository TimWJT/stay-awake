//! Borderless, topmost black window over every monitor, with the cursor hidden. Any real mouse
//! movement, click, wheel or key press closes it and tells the main window
//! (`WM_APP_OVERLAY_DISMISSED`). A port of `DarkOverlay.cs`.

use std::cell::Cell;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, BLACK_BRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetSystemMetrics, PostMessageW,
    RegisterClassW, SetCursor, SetForegroundWindow, ShowWindow, HCURSOR, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SETCURSOR,
    WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_OVERLAY_DISMISSED: u32 = WM_APP + 2;

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static OWNER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static START: Cell<Option<POINT>> = const { Cell::new(None) };
    static SHOWN_AT: Cell<u64> = const { Cell::new(0) };
}

pub fn is_visible() -> bool {
    !WINDOW.with(|w| w.get()).is_invalid()
}

pub fn show(owner: HWND) {
    if is_visible() {
        return;
    }
    OWNER.with(|o| o.set(owner));
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        thread_local!(static REGISTERED: Cell<bool> = const { Cell::new(false) });
        if !REGISTERED.with(|r| r.get()) {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: hinstance.into(),
                lpszClassName: w!("StayAwake.Overlay"),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                hCursor: HCURSOR::default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
            REGISTERED.with(|r| r.set(true));
        }
        let mut p = POINT::default();
        START.with(|s| s.set(GetCursorPos(&mut p).is_ok().then_some(p)));
        SHOWN_AT.with(|s| s.set(GetTickCount64()));
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("StayAwake.Overlay"),
            w!("Stay Awake — Screen Dark"),
            WS_POPUP,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            None,
            None,
            Some(hinstance.into()),
            None,
        ) else {
            return;
        };
        WINDOW.with(|w| w.set(hwnd));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn hide() {
    let hwnd = WINDOW.with(|w| w.replace(HWND(std::ptr::null_mut())));
    if !hwnd.is_invalid() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn dismiss() {
    if !is_visible() {
        return;
    }
    hide();
    let owner = OWNER.with(|o| o.get());
    unsafe {
        let _ = PostMessageW(Some(owner), WM_APP_OVERLAY_DISMISSED, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            dismiss();
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            // Ignore the move Windows sends as the window appears, and tiny jitter.
            if unsafe { GetTickCount64() } - SHOWN_AT.with(|s| s.get()) < 250 {
                return LRESULT(0);
            }
            let mut now = POINT::default();
            if let Some(start) = START.with(|s| s.get()) {
                if unsafe { GetCursorPos(&mut now) }.is_ok() && (now.x - start.x).abs() < 3 && (now.y - start.y).abs() < 3 {
                    return LRESULT(0);
                }
            }
            dismiss();
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

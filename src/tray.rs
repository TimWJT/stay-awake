//! The tray icon (amber sun when awake, grey moon when off), drawn in code like the C# version,
//! its balloons, and the popup menu.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    PostMessageW, RegisterWindowMessageW, SetForegroundWindow, SetMenuItemInfoW, TrackPopupMenu, HICON,
    LR_DEFAULTCOLOR, MENUITEMINFOW, MENU_ITEM_FLAGS, MFS_DEFAULT, MFS_DISABLED, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MIIM_STATE, SM_CXSMICON, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_APP_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

pub fn taskbar_created_message() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

// ---------------------------------------------------------------------------------------------
// Icons: 4x4 supersampled shapes in the C# icon's 32x32 coordinates
// ---------------------------------------------------------------------------------------------

/// Distance from p to the segment a-b.
fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (qx, qy) = (ax + t * dx - px, ay + t * dy - py);
    (qx * qx + qy * qy).sqrt()
}

fn inside(on: bool, x: f32, y: f32) -> bool {
    if on {
        // Sun: disc (9,9,14,14) and 8 rays from r=11 to r=14, 3 px wide with round caps.
        if ((x - 16.0).powi(2) + (y - 16.0).powi(2)).sqrt() <= 7.0 {
            return true;
        }
        (0..8).any(|i| {
            let a = i as f32 * std::f32::consts::PI / 4.0;
            let (s, c) = a.sin_cos();
            seg_dist(x, y, 16.0 + c * 11.0, 16.0 + s * 11.0, 16.0 + c * 14.0, 16.0 + s * 14.0) <= 1.5
        })
    } else {
        // Moon: disc (4,4,24,24) minus disc (12,1,22,22).
        let in_moon = ((x - 16.0).powi(2) + (y - 16.0).powi(2)).sqrt() <= 12.0;
        let in_bite = ((x - 23.0).powi(2) + (y - 12.0).powi(2)).sqrt() <= 11.0;
        in_moon && !in_bite
    }
}

/// Top-down BGRA pixels (straight alpha).
pub fn draw_bgra(on: bool, size: u32) -> Vec<u8> {
    const SS: u32 = 4;
    let (r, g, b) = if on { (255u8, 176u8, 32u8) } else { (150, 156, 168) };
    let scale = 32.0 / size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = (x as f32 + (sx as f32 + 0.5) / SS as f32) * scale;
                    let py = (y as f32 + (sy as f32 + 0.5) / SS as f32) * scale;
                    if inside(on, px, py) {
                        hits += 1;
                    }
                }
            }
            let a = (hits * 255 / (SS * SS)) as u8;
            out.extend_from_slice(&[b, g, r, a]);
        }
    }
    out
}

fn make_icon(on: bool, size: i32) -> HICON {
    let size = size.clamp(16, 256) as u32;
    let pixels = draw_bgra(on, size);
    let row = (size * 4) as usize;
    let mask_row = size.div_ceil(32) as usize * 4;
    let mut dib = Vec::with_capacity(40 + pixels.len() + mask_row * size as usize);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&(size as i32 * 2).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&[0u8; 24]);
    for y in (0..size as usize).rev() {
        dib.extend_from_slice(&pixels[y * row..(y + 1) * row]);
    }
    dib.resize(dib.len() + mask_row * size as usize, 0);
    unsafe {
        CreateIconFromResourceEx(&dib, true, 0x0003_0000, size as i32, size as i32, LR_DEFAULTCOLOR).unwrap_or_default()
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    let mut i = 0;
    for c in s.encode_utf16().take(n) {
        dst[i] = c;
        i += 1;
    }
    dst[i] = 0;
}

pub struct Tray {
    hwnd: HWND,
    added: bool,
    on: bool,
    tip: String,
    on_icon: HICON,
    off_icon: HICON,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Tray {
        let mut t = Tray { hwnd, added: false, on: false, tip: "Stay Awake".into(), on_icon: HICON::default(), off_icon: HICON::default() };
        t.make_icons();
        t
    }

    fn make_icons(&mut self) {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem().max(96)) };
        for h in [self.on_icon, self.off_icon] {
            if !h.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(h);
                }
            }
        }
        self.on_icon = make_icon(true, size);
        self.off_icon = make_icon(false, size);
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    fn icon(&self) -> HICON {
        if self.on {
            self.on_icon
        } else {
            self.off_icon
        }
    }

    /// Adds the icon (again after Explorer restarted). True if it's there.
    pub fn add(&mut self) -> bool {
        let mut nid = self.data();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = self.icon();
        copy_wide(&mut nid.szTip, &self.tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            // An add that timed out may still have worked.
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool() || Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool();
            if self.added {
                nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
            }
        }
        self.added
    }

    pub fn refresh_dpi(&mut self) {
        self.make_icons();
        self.update(self.on, &self.tip.clone());
    }

    /// Sun or moon, and the hover text ("Stay Awake\n<status>").
    pub fn update(&mut self, on: bool, tip: &str) {
        self.on = on;
        self.tip = tip.to_string();
        if !self.added {
            return;
        }
        let mut nid = self.data();
        nid.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.hIcon = self.icon();
        copy_wide(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn say(&self, text: &str) {
        if !self.added {
            return;
        }
        let mut nid = self.data();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_NONE;
        copy_wide(&mut nid.szInfoTitle, "Stay Awake");
        copy_wide(&mut nid.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.added = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        for h in [self.on_icon, self.off_icon] {
            if !h.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(h);
                }
            }
        }
    }
}

/// One menu line.
pub enum Item {
    /// Bold, disabled status line.
    Header(String),
    Separator,
    Command { id: u32, text: String, checked: bool },
}

/// Shows the menu at the cursor and returns the chosen command (0 = none). Must be called while
/// app state is not borrowed: the menu runs its own message loop.
pub fn show_menu(hwnd: HWND, items: &[Item]) -> u32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for item in items {
            match item {
                Item::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                Item::Header(text) => {
                    let t = crate::util::wide(text);
                    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 1, PCWSTR(t.as_ptr()));
                    let info = MENUITEMINFOW {
                        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_STATE,
                        fState: MFS_DEFAULT | MFS_DISABLED,
                        ..Default::default()
                    };
                    let _ = SetMenuItemInfoW(menu, 1, false, &info);
                }
                Item::Command { id, text, checked } => {
                    let t = crate::util::wide(text);
                    let flags = MF_STRING | if *checked { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
                    let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(t.as_ptr()));
                }
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}

/// Dark or light popup menus (uxtheme ordinals 135/136), to follow the Windows theme.
pub fn use_dark_menus(dark: bool) {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let Ok(m) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(m, PCSTR(135 as *const u8)) {
            let set: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set(if dark { 2 } else { 3 });
        }
        if let Some(f) = GetProcAddress(m, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_have_a_solid_centre_and_clear_corners() {
        for on in [true, false] {
            let px = draw_bgra(on, 32);
            assert_eq!(px.len(), 32 * 32 * 4);
            let alpha = |x: usize, y: usize| px[(y * 32 + x) * 4 + 3];
            assert_eq!(alpha(0, 0), 0);
            assert_eq!(alpha(31, 31), 0);
            if on {
                assert_eq!(alpha(16, 16), 255);
            } else {
                assert_eq!(alpha(8, 20), 255); // the lit part of the crescent
                assert_eq!(alpha(22, 12), 0); // the bite
            }
        }
    }
}

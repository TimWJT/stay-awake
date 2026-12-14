//! The window, tray and message loop: a port of `App.xaml.cs`, `MainWindow.xaml.cs` and
//! `TrayIcon.cs`. All logic lives in `Controller`; this file only turns Windows messages into
//! controller calls and redraws.

use std::cell::RefCell;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM, COLORREF, WAIT_OBJECT_0, WAIT_EVENT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect,
    MonitorFromWindow, SetBkColor, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    HBRUSH, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, EM_LIMITTEXT, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, TOOLTIPS_CLASSW, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_RETURN, VK_TAB,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::controller::{Controller, Duration, NoticeKind, Platform};
use crate::overlay::{self, WM_APP_OVERLAY_DISMISSED};
use crate::power;
use crate::session::{Result, Session, Timestamp, TICKS_PER_HOUR, TICKS_PER_MINUTE};
use crate::tray::{self, Item, Tray, WM_APP_TRAY};
use crate::ui::{self, Action, Layout, Palette, Renderer, View, CLIENT_W};
use crate::update;
use crate::util::{self, Handle};

const WM_APP_CHECKED: u32 = WM_APP + 10;
const WM_APP_DOWNLOADED: u32 = WM_APP + 11;
const WM_APP_CUSTOM_START: u32 = WM_APP + 12;

const TIMER_TICK: usize = 1; // 5 s while on
const TIMER_UI: usize = 2; // 1 s while the window is shown
const TIMER_STARTUP: usize = 3; // once, 5 s after start
const TIMER_TRAY: usize = 4; // retry adding the tray icon

const CMD_OPEN: u32 = 10;
const CMD_PRESET: u32 = 20; // + index into Duration::ALL
const CMD_LOCK: u32 = 30;
const CMD_SCREEN: u32 = 31;
const CMD_TURN_OFF: u32 = 32;
const CMD_INSTALL: u32 = 33;
const CMD_QUIT: u32 = 34;

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

// ---------------------------------------------------------------------------------------------
// Platform
// ---------------------------------------------------------------------------------------------

pub struct WinPlatform {
    hwnd: HWND,
    watchdog: Option<Handle>,
}

impl Platform for WinPlatform {
    fn battery(&self) -> power::BatteryStatus {
        power::battery()
    }
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
    fn keep_awake(&self, on: bool) {
        power::keep_awake(on)
    }
    fn lock_workstation(&self) -> bool {
        power::lock_workstation()
    }
    fn last_input(&self) -> Option<(u32, u32)> {
        power::last_input()
    }
    fn ensure_watchdog(&mut self) -> Result<()> {
        use windows::Win32::System::Threading::WaitForSingleObject;
        if let Some(h) = &self.watchdog {
            if unsafe { WaitForSingleObject(h.0, 0) } != WAIT_OBJECT_0 {
                return Ok(()); // still running
            }
        }
        self.watchdog = Some(start_watchdog()?);
        Ok(())
    }
    /// Ends the helper. Only called once state.json is gone (nothing left to put back), so
    /// stopping it can't lose a restore. The handle has full access from CreateProcessW.
    fn drop_watchdog(&mut self) {
        if let Some(h) = self.watchdog.take() {
            unsafe {
                let _ = windows::Win32::System::Threading::TerminateProcess(h.0, 0);
            }
        }
    }
    fn show_overlay(&self) {
        overlay::show(self.hwnd)
    }
    fn hide_overlay(&self) {
        overlay::hide()
    }
    fn pid(&self) -> i32 {
        std::process::id() as i32
    }
}

/// Starts `StayAwake.exe --watch <pid>`, which puts the settings back if this process dies.
fn start_watchdog() -> Result<Handle> {
    use windows::Win32::System::Threading::{CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};
    let exe = std::env::current_exe()?;
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut cmd = util::wide(&format!("\"{}\" --watch {}", exe.display(), std::process::id()));
    let app = util::wide(&exe.display().to_string());
    let dir = util::wide(&dir.display().to_string());
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(windows::core::PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )
        .map_err(|e| crate::session::Error::Other(format!("Could not start the helper process: {}", e.message())))?;
        let _ = windows::Win32::Foundation::CloseHandle(pi.hThread);
    }
    Ok(Handle(pi.hProcess))
}

// ---------------------------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------------------------

struct App {
    hwnd: HWND,
    ctl: Controller,
    renderer: Renderer,
    pal: Palette,
    layout: Option<Layout>,
    hover: Option<Action>,
    pressed: Option<Action>,
    tracking: bool,
    tray: Tray,
    update_balloon: bool,
    edits: [HWND; 2],
    tooltip: HWND,
    edit_font: HFONT,
    edit_brush: HBRUSH,
    edit_focus: Option<usize>,
    dpi: u32,
    visible: bool,
    shown_once: bool,
    told_about_tray: bool,
    exiting: bool,
    tick_timer: bool,
    ui_timer: bool,
    tray_tries: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Runs `f` on the app state. None if it is already borrowed (a nested message from a modal
/// loop) or not created yet.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| {
        let mut b = a.try_borrow_mut().ok()?;
        b.as_mut().map(f)
    })
}

pub struct Options {
    pub start: Option<String>,
    pub tray: bool,
}

/// `--start <value>` and `--tray` (case-insensitive); anything else is ignored, like C#.
pub fn parse_args(args: &[String]) -> Options {
    let mut o = Options { start: None, tray: false };
    let mut i = 0;
    while i < args.len() {
        if args[i].eq_ignore_ascii_case("--start") && i + 1 < args.len() {
            i += 1;
            o.start = Some(args[i].clone());
        } else if args[i].eq_ignore_ascii_case("--tray") {
            o.tray = true;
        }
        i += 1;
    }
    o
}

pub fn run(session: Session, folder: &Path, opts: Options, quit_event: Option<Handle>, show_event: Option<Handle>) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES };
        let _ = InitCommonControlsEx(&icc);
    }
    let Ok(renderer) = Renderer::new() else {
        unsafe {
            MessageBoxW(None, w!("Stay Awake couldn't start its window (Direct2D is unavailable)."), w!("Stay Awake"), MB_OK | MB_ICONWARNING);
        }
        let _ = session.restore(None);
        return;
    };
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let hwnd = unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hIcon: LoadIconW(Some(hinstance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("StayAwake.Main"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("StayAwake.Main"),
            w!("Stay Awake"),
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            520,
            700,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                let _ = session.restore(None);
                return;
            }
        }
    };

    let dark = ui::windows_uses_dark();
    tray::use_dark_menus(dark);
    let taskbar_created = tray::taskbar_created_message();
    TASKBAR_CREATED.with(|t| t.set(taskbar_created));
    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
    let edits = unsafe {
        let mk = |text: PCWSTR, limit: usize| {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                text,
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_CENTER as u32 | ES_AUTOHSCROLL as u32),
                0,
                0,
                40,
                20,
                Some(hwnd),
                None,
                Some(hinstance.into()),
                None,
            )
            .unwrap_or_default();
            SendMessageW(h, EM_LIMITTEXT, Some(WPARAM(limit)), Some(LPARAM(0)));
            let _ = SetWindowSubclass(h, Some(edit_proc), 1, 0);
            h
        };
        [mk(w!("1"), 3), mk(w!("30"), 4)]
    };
    // Accessible names for the two boxes ("Custom hours" / "Custom minutes").
    let platform = WinPlatform { hwnd, watchdog: None };
    let ctl = Controller::new(session, Box::new(platform), folder);
    let mut app = App {
        hwnd,
        ctl,
        renderer,
        pal: Palette::new(dark),
        layout: None,
        hover: None,
        pressed: None,
        tracking: false,
        tray: Tray::new(hwnd),
        update_balloon: false,
        edits,
        tooltip: make_tooltips(hwnd),
        edit_font: HFONT::default(),
        edit_brush: HBRUSH::default(),
        edit_focus: None,
        dpi,
        visible: false,
        shown_once: false,
        told_about_tray: false,
        exiting: false,
        tick_timer: false,
        ui_timer: false,
        tray_tries: 0,
    };
    app.apply_theme(dark);
    app.make_edit_font();
    if !app.tray.add() {
        unsafe { SetTimer(Some(hwnd), TIMER_TRAY, 2000, None) };
    }
    unsafe {
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        SetTimer(Some(hwnd), TIMER_STARTUP, 5000, None);
    }
    app.ctl.initialize(opts.start.as_deref());
    APP.with(|a| *a.borrow_mut() = Some(app));
    with_app(|a| {
        a.refresh();
        if !opts.tray {
            a.show();
        }
    });

    // Message loop that also wakes for the named Quit / Show events (installer and second copy).
    let events: Vec<HANDLE> = [&quit_event, &show_event].iter().filter_map(|e| e.as_ref().map(|h| h.0)).collect();
    let quit_index = quit_event.as_ref().map(|_| 0u32);
    let show_index = show_event.as_ref().map(|_| if quit_event.is_some() { 1u32 } else { 0 });
    let mut msg = MSG::default();
    'outer: loop {
        let r = unsafe { MsgWaitForMultipleObjectsEx(Some(&events), u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        let i = r.0.wrapping_sub(WAIT_OBJECT_0.0);
        if Some(i) == quit_index {
            quit_app();
        } else if Some(i) == show_index {
            with_app(|a| a.show());
        }
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                break 'outer;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = WAIT_EVENT(0);
    }
    // Remove the tray icon; the process ends right after.
    let app = APP.with(|a| a.borrow_mut().take());
    drop(app);
}

/// Turn off (putting settings back) and leave. If settings couldn't be put back, show the window
/// with the error instead, so it can be retried.
fn quit_app() {
    with_app(|a| a.quit());
}

impl App {
    fn quit(&mut self) {
        if self.exiting {
            return;
        }
        if !self.ctl.try_shutdown() {
            self.show();
            return;
        }
        self.exiting = true;
        overlay::hide();
        self.tray.remove();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            PostQuitMessage(0);
        }
    }

    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn apply_theme(&mut self, dark: bool) {
        self.pal = Palette::new(dark);
        unsafe {
            let on: i32 = dark as i32;
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            self.edit_brush = CreateSolidBrush(COLORREF(self.pal.input_bg.colorref()));
        }
        tray::use_dark_menus(dark);
    }

    fn make_edit_font(&mut self) {
        unsafe {
            let old = self.edit_font;
            self.edit_font = CreateFontW(
                -((13.5 * self.scale()).round() as i32),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            for e in self.edits {
                SendMessageW(e, WM_SETFONT, Some(WPARAM(self.edit_font.0 as usize)), Some(LPARAM(1)));
            }
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
    }

    fn view(&self) -> (Palette, ViewData) {
        let c = &self.ctl;
        let state = c.state.as_ref();
        (
            self.pal,
            ViewData {
                active: c.is_active(),
                detail: c.remaining_text(),
                active_preset: c.active_preset,
                last_label: c.last_duration().label(),
                screen_off: c.screen_off(),
                state_lid: state.is_some_and(|s| s.lid_closed),
                lid_pref: c.lid_closed(),
                auto_update: c.auto_update(),
                battery: power::battery(),
                update: c.available_update.map(|v| v.to_string()),
                installing: c.installing_update,
                checking: c.checking_update,
                notice: c.notice.clone(),
                version: format!("v{}", update::current()),
            },
        )
    }

    fn build_layout(&self) -> Layout {
        let (pal, d) = self.view();
        let v = View {
            pal: &pal,
            active: d.active,
            detail: d.detail,
            active_preset: d.active_preset,
            last_label: d.last_label,
            screen_off: d.screen_off,
            state_lid: d.state_lid,
            lid_pref: d.lid_pref,
            auto_update: d.auto_update,
            battery: d.battery,
            update: d.update,
            installing: d.installing,
            checking: d.checking,
            notice: d.notice.as_ref().map(|(t, k)| (t.as_str(), *k)),
            version: d.version,
            hover: self.hover,
            pressed: self.pressed,
            edit_focus: self.edit_focus,
        };
        ui::layout(&v, &self.renderer)
    }

    /// After anything changed: balloons, tray, timers, and the window.
    fn refresh(&mut self) {
        for (text, about_update) in std::mem::take(&mut self.ctl.balloons) {
            self.update_balloon = about_update;
            self.tray.say(&text);
        }
        let mut tip = format!("Stay Awake\n{}", self.ctl.status_summary());
        tip.truncate(tip.char_indices().nth(127).map_or(tip.len(), |(i, _)| i));
        self.tray.update(self.ctl.is_active(), &tip);
        self.sync_timers();
        if self.visible {
            self.relayout();
        }
        if self.ctl.exit_requested {
            self.ctl.exit_requested = false;
            self.quit();
        }
    }

    fn sync_timers(&mut self) {
        let want_tick = self.ctl.is_active();
        if want_tick != self.tick_timer {
            self.tick_timer = want_tick;
            unsafe {
                if want_tick {
                    SetTimer(Some(self.hwnd), TIMER_TICK, 5000, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_TICK);
                }
            }
        }
        let want_ui = self.visible;
        if want_ui != self.ui_timer {
            self.ui_timer = want_ui;
            unsafe {
                if want_ui {
                    SetTimer(Some(self.hwnd), TIMER_UI, 1000, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_UI);
                }
            }
        }
    }

    fn window_size(&self, height: f32) -> (i32, i32) {
        let s = self.scale();
        let mut rc = RECT { left: 0, top: 0, right: (CLIENT_W * s).round() as i32, bottom: (height * s).round() as i32 };
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut rc, STYLE, false, WINDOW_EX_STYLE(0), self.dpi);
        }
        (rc.right - rc.left, rc.bottom - rc.top)
    }

    /// Lays out again, fits the window to the content (WPF SizeToContent) and moves the edits.
    fn relayout(&mut self) {
        let layout = self.build_layout();
        let (w, h) = self.window_size(layout.height);
        let s = self.scale();
        unsafe {
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            if wr.right - wr.left != w || wr.bottom - wr.top != h {
                let _ = SetWindowPos(self.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let line = (13.5 * 1.33 * s).round() as i32;
            for (i, r) in layout.edits.iter().enumerate() {
                let x = ((r.l + 3.0) * s).round() as i32;
                let cw = ((r.r - r.l - 6.0) * s).round() as i32;
                let cy = ((r.t + r.b) / 2.0 * s).round() as i32;
                let _ = MoveWindow(self.edits[i], x, cy - line / 2, cw, line, true);
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        for (id, action) in [(1usize, Action::Quit), (2, Action::DismissNotice)] {
            let r = layout.hits.iter().find(|h| h.1 == action).map_or(RECT::default(), |(r, _)| RECT {
                left: (r.l * s) as i32,
                top: (r.t * s) as i32,
                right: (r.r * s) as i32,
                bottom: (r.b * s) as i32,
            });
            let info = TTTOOLINFOW {
                cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
                hwnd: self.hwnd,
                uId: id,
                rect: r,
                ..Default::default()
            };
            unsafe {
                SendMessageW(self.tooltip, TTM_NEWTOOLRECTW, None, Some(LPARAM(&info as *const _ as isize)));
            }
        }
        self.layout = Some(layout);
    }

    fn show(&mut self) {
        unsafe {
            if !self.shown_once {
                self.shown_once = true;
                self.dpi = GetDpiForWindow(self.hwnd).max(96);
                self.make_edit_font();
                let layout = self.build_layout();
                let (w, h) = self.window_size(layout.height);
                let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(mon, &mut mi);
                let wa = mi.rcWork;
                let x = wa.left + ((wa.right - wa.left) - w) / 2;
                let y = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
                let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            self.visible = true;
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        }
        self.refresh();
    }

    fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.hover = None;
        self.pressed = None;
        self.renderer.release();
        self.layout = None;
        self.sync_timers();
    }

    fn close_clicked(&mut self) {
        if self.ctl.is_active() {
            // Closing while staying awake hides to the tray so the session isn't lost.
            self.hide();
            if !self.told_about_tray {
                self.told_about_tray = true;
                self.tray.say("Still keeping your PC awake in the tray. Click the sun icon to reopen or turn off.");
                self.update_balloon = false;
            }
        } else {
            // When off, closing quits completely so nothing is left running.
            self.quit();
        }
    }

    fn start_check(&mut self, manual: bool) {
        if !self.ctl.begin_check() {
            return;
        }
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = update::latest();
            let data = Box::into_raw(Box::new((manual, r)));
            unsafe {
                if PostMessageW(Some(HWND(hwnd as _)), WM_APP_CHECKED, WPARAM(0), LPARAM(data as isize)).is_err() {
                    drop(Box::from_raw(data));
                }
            }
        });
    }

    fn start_install(&mut self) {
        let Some(version) = self.ctl.begin_install() else { return };
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let r = update::download(version);
            let data = Box::into_raw(Box::new(r));
            unsafe {
                if PostMessageW(Some(HWND(hwnd as _)), WM_APP_DOWNLOADED, WPARAM(0), LPARAM(data as isize)).is_err() {
                    drop(Box::from_raw(data));
                }
            }
        });
    }

    fn custom_start(&mut self) {
        let read = |h: HWND| unsafe {
            let mut buf = [0u16; 16];
            let n = GetWindowTextW(h, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
        };
        let (ht, mt) = (read(self.edits[0]), read(self.edits[1]));
        let parse = |t: &str| if t.is_empty() { Some(0i64) } else { t.parse::<i64>().ok().filter(|v| *v >= 0) };
        let (Some(hours), Some(minutes)) = (parse(&ht), parse(&mt)) else {
            self.ctl.set_notice("Enter whole numbers (0 or more) for hours and minutes.".into(), NoticeKind::Warning);
            return;
        };
        let total = hours * TICKS_PER_HOUR + minutes * TICKS_PER_MINUTE;
        self.ctl.try_(|c| c.turn_on_custom(total).map(|_| ()));
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::TurnOff => self.ctl.try_(|c| c.turn_off(None)),
            Action::InstallUpdate => self.start_install(),
            Action::DismissNotice => self.ctl.clear_notice(),
            Action::Preset(i) => {
                let d = Duration::ALL[i];
                self.ctl.try_(|c| c.turn_on(d).map(|_| ()));
            }
            Action::CustomStart => self.custom_start(),
            Action::LockPc => self.ctl.lock_pc(),
            Action::ScreenOff => self.ctl.toggle_screen_off(),
            Action::LidClosed => {
                let lid = !self.ctl.lid_closed();
                self.ctl.set_lid_closed(lid);
            }
            Action::CheckUpdates => self.start_check(true),
            Action::AutoUpdate => {
                let on = !self.ctl.auto_update();
                self.ctl.set_auto_update(on);
            }
            Action::Quit => {
                self.quit();
                return;
            }
        }
        self.refresh();
    }

    fn menu_items(&self) -> Vec<Item> {
        let c = &self.ctl;
        let active = c.is_active();
        let mut items = vec![
            Item::Header(c.status_summary()),
            Item::Separator,
            Item::Command { id: CMD_OPEN, text: "Open Stay Awake".into(), checked: false },
            Item::Separator,
        ];
        for (i, d) in Duration::ALL.iter().enumerate() {
            items.push(Item::Command {
                id: CMD_PRESET + i as u32,
                text: format!("Stay awake {}", d.label()),
                checked: active && c.active_preset == Some(*d),
            });
        }
        items.push(Item::Separator);
        let last = c.last_duration().label();
        items.push(Item::Command {
            id: CMD_LOCK,
            text: if active { "Lock PC (already staying awake)".into() } else { format!("Lock PC and stay awake {last}") },
            checked: false,
        });
        items.push(Item::Command {
            id: CMD_SCREEN,
            text: if active {
                if c.screen_off() { "Screen off after 1 min (click to cancel)".into() } else { "Turn screen off after 1 min (no password)".into() }
            } else {
                format!("Turn screen off, no password, stay awake {last}")
            },
            checked: active && c.screen_off(),
        });
        if active {
            items.push(Item::Separator);
            items.push(Item::Command { id: CMD_TURN_OFF, text: "Turn off (sleep as normal)".into(), checked: false });
        }
        if let Some(v) = c.available_update {
            items.push(Item::Separator);
            items.push(Item::Command { id: CMD_INSTALL, text: format!("Install update (v{v})"), checked: false });
        }
        items.push(Item::Separator);
        items.push(Item::Command { id: CMD_QUIT, text: "Quit Stay Awake".into(), checked: false });
        items
    }

    fn menu_command(&mut self, cmd: u32) {
        match cmd {
            CMD_OPEN => self.show(),
            c if (CMD_PRESET..CMD_PRESET + 5).contains(&c) => self.act(Action::Preset((c - CMD_PRESET) as usize)),
            CMD_LOCK => self.act(Action::LockPc),
            CMD_SCREEN => self.act(Action::ScreenOff),
            CMD_TURN_OFF => self.act(Action::TurnOff),
            CMD_INSTALL => self.act(Action::InstallUpdate),
            CMD_QUIT => self.quit(),
            _ => {}
        }
    }

    fn hit(&self, lp: LPARAM) -> Option<Action> {
        let s = self.scale();
        let x = (lp.0 & 0xffff) as i16 as f32 / s;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32 / s;
        self.layout.as_ref()?.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a)
    }

    fn paint(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC) {
        if self.layout.is_none() {
            self.layout = Some(self.build_layout());
        }
        let Some(layout) = self.layout.take() else { return };
        self.renderer.render(self.hwnd, hdc, self.dpi, self.pal.bg, &layout.shapes, &self.pal);
        self.layout = Some(layout);
    }
}

/// Hover tips for Quit and the notice's ✕, as in the WPF window.
fn make_tooltips(owner: HWND) -> HWND {
    unsafe {
        let tip = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WINDOW_STYLE(WS_POPUP.0 | TTS_ALWAYSTIP),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(owner),
            None,
            None,
            None,
        )
        .unwrap_or_default();
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(400)));
        for (id, text) in [
            (1usize, w!("Restores sleep settings and closes Stay Awake completely.")),
            (2, w!("Dismiss")),
        ] {
            let info = TTTOOLINFOW {
                cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_SUBCLASS,
                hwnd: owner,
                uId: id,
                lpszText: windows::core::PWSTR(text.0 as *mut u16),
                ..Default::default()
            };
            SendMessageW(tip, TTM_ADDTOOLW, None, Some(LPARAM(&info as *const _ as isize)));
        }
        tip
    }
}

/// Plain copies of the controller's state for one layout pass.
struct ViewData {
    active: bool,
    detail: String,
    active_preset: Option<Duration>,
    last_label: &'static str,
    screen_off: bool,
    state_lid: bool,
    lid_pref: bool,
    auto_update: bool,
    battery: power::BatteryStatus,
    update: Option<String>,
    installing: bool,
    checking: bool,
    notice: Option<(String, NoticeKind)>,
    version: String,
}

// ---------------------------------------------------------------------------------------------
// Window procedures
// ---------------------------------------------------------------------------------------------

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let def = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            with_app(|a| a.paint(hdc));
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let (w, h) = ((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32);
            with_app(|a| a.renderer.resize(w, h));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with_app(|a| {
                if !a.tracking {
                    a.tracking = true;
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                let h = a.hit(lp);
                if h != a.hover {
                    a.hover = h;
                    a.relayout();
                }
            });
            LRESULT(0)
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            with_app(|a| {
                a.tracking = false;
                if a.hover.is_some() {
                    a.hover = None;
                    a.relayout();
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let over = (lp.0 & 0xffff) as u32 == HTCLIENT && with_app(|a| a.hover.is_some()).unwrap_or(false);
            if over {
                unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
                return LRESULT(1);
            }
            def()
        }
        WM_LBUTTONDOWN => {
            // Clicking outside the boxes takes the focus from them (outside the borrow: the
            // edit's EN_KILLFOCUS comes back through this window procedure).
            unsafe {
                if GetFocus() != hwnd {
                    let _ = SetFocus(Some(hwnd));
                }
            }
            with_app(|a| {
                a.pressed = a.hit(lp);
                if a.pressed.is_some() {
                    unsafe { SetCapture(hwnd) };
                    a.relayout();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let action = with_app(|a| {
                let pressed = a.pressed.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                let here = a.hit(lp);
                if pressed.is_some() {
                    a.relayout();
                }
                pressed.filter(|p| Some(*p) == here)
            })
            .flatten();
            if let Some(action) = action {
                with_app(|a| a.act(action));
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wp.0 as _);
            with_app(|a| unsafe {
                SetTextColor(hdc, COLORREF(a.pal.text.colorref()));
                SetBkColor(hdc, COLORREF(a.pal.input_bg.colorref()));
                LRESULT(a.edit_brush.0 as isize)
            })
            .unwrap_or_else(def)
        }
        WM_COMMAND => {
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                with_app(|a| {
                    let from = HWND(lp.0 as _);
                    a.edit_focus = if code == EN_SETFOCUS { a.edits.iter().position(|e| *e == from) } else { None };
                    if a.visible {
                        a.relayout();
                    }
                });
            }
            LRESULT(0)
        }
        WM_APP_CUSTOM_START => {
            with_app(|a| {
                a.custom_start();
                a.refresh();
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            with_app(|a| a.close_clicked());
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_TICK => {
                    with_app(|a| {
                        a.ctl.tick();
                        a.refresh();
                    });
                }
                TIMER_UI => {
                    with_app(|a| {
                        let due = a.ctl.state.as_ref().and_then(|s| s.ends_at).is_some_and(|e| Timestamp::now() >= e);
                        if due {
                            a.ctl.tick();
                            a.refresh();
                        } else if a.visible {
                            a.relayout(); // countdown and battery badge
                        }
                    });
                }
                TIMER_STARTUP => {
                    with_app(|a| {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_STARTUP);
                        }
                        std::thread::spawn(update::clean_up);
                        // Dev and copied builds never check by themselves.
                        if update::installed() && a.ctl.wants_auto_check() {
                            a.start_check(false);
                        }
                    });
                }
                TIMER_TRAY => {
                    with_app(|a| {
                        a.tray_tries += 1;
                        if a.tray.add() || a.tray_tries >= 30 {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_TRAY);
                            }
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lp.0 & 0xffff) as u32;
            match event {
                NIN_SELECT | NIN_KEYSELECT => {
                    with_app(|a| a.show());
                }
                WM_CONTEXTMENU => {
                    if let Some(items) = with_app(|a| a.menu_items()) {
                        let cmd = tray::show_menu(hwnd, &items);
                        if cmd != 0 {
                            with_app(|a| a.menu_command(cmd));
                        }
                    }
                }
                NIN_BALLOONUSERCLICK => {
                    with_app(|a| {
                        if a.update_balloon {
                            a.update_balloon = false;
                            a.start_install();
                            a.refresh();
                        } else {
                            a.show();
                        }
                    });
                }
                NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => {
                    with_app(|a| a.update_balloon = false);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_CHECKED => {
            let data = unsafe { Box::from_raw(lp.0 as *mut (bool, std::result::Result<Option<update::Version>, String>)) };
            let (manual, r) = *data;
            with_app(|a| {
                a.ctl.check_done(manual, r);
                a.refresh();
            });
            LRESULT(0)
        }
        WM_APP_DOWNLOADED => {
            let data = unsafe { Box::from_raw(lp.0 as *mut std::result::Result<std::path::PathBuf, String>) };
            with_app(|a| {
                a.ctl.download_done(*data);
                a.refresh();
            });
            LRESULT(0)
        }
        WM_APP_OVERLAY_DISMISSED => {
            with_app(|a| {
                a.ctl.overlay_dismissed();
                a.refresh();
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            with_app(|a| {
                a.ctl.tick();
                a.refresh();
            });
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            with_app(|a| {
                match wp.0 as u32 {
                    WTS_SESSION_LOCK => a.ctl.session_locked(),
                    WTS_SESSION_UNLOCK => a.ctl.session_unlocked(),
                    _ => {}
                }
                a.refresh();
            });
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            // Signing out or shutting down: put everything back now.
            quit_app();
            LRESULT(1)
        }
        WM_SETTINGCHANGE => {
            let is_theme = lp.0 != 0 && unsafe { PCWSTR(lp.0 as _).to_string() }.is_ok_and(|s| s == "ImmersiveColorSet");
            if is_theme {
                with_app(|a| {
                    a.apply_theme(ui::windows_uses_dark());
                    a.refresh();
                });
            }
            def()
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xffff) as u32;
            let r = unsafe { *(lp.0 as *const RECT) };
            with_app(|a| {
                a.dpi = dpi.max(96);
                a.renderer.set_dpi(a.dpi);
                a.make_edit_font();
                a.tray.refresh_dpi();
                unsafe {
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                a.relayout();
            });
            LRESULT(0)
        }
        _ => {
            if msg != 0 && msg == TASKBAR_CREATED.with(|t| t.get()) {
                with_app(|a| {
                    a.tray.add();
                    a.refresh();
                });
                return LRESULT(0);
            }
            def()
        }
    }
}

const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;
const NIN_BALLOONHIDE: u32 = WM_USER + 3;
const NIN_BALLOONTIMEOUT: u32 = WM_USER + 4;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
const WTS_SESSION_LOCK: u32 = 7;
const WTS_SESSION_UNLOCK: u32 = 8;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;

/// Enter in either box starts the custom timer; Tab moves between them.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => {
            unsafe {
                if let Ok(parent) = GetParent(hwnd) {
                    let _ = PostMessageW(Some(parent), WM_APP_CUSTOM_START, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if wp.0 as u16 == VK_TAB.0 => {
            unsafe {
                if let Ok(parent) = GetParent(hwnd) {
                    let next = GetNextDlgTabItem(parent, Some(hwnd), false).unwrap_or_default();
                    if !next.is_invalid() {
                        let _ = SetFocus(Some(next));
                    }
                }
            }
            return LRESULT(0);
        }
        WM_CHAR if wp.0 == 13 || wp.0 == 9 => return LRESULT(0),
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arguments_like_the_csharp_version() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let o = a(&["--start", "1h", "--tray"]);
        assert_eq!(o.start.as_deref(), Some("1h"));
        assert!(o.tray);
        let o = a(&["--START", "90"]);
        assert_eq!(o.start.as_deref(), Some("90"));
        assert!(!o.tray);
        let o = a(&["--TRAY", "--start"]); // value missing: ignored
        assert!(o.tray && o.start.is_none());
        let o = a(&["--whatever"]);
        assert!(!o.tray && o.start.is_none());
    }
}

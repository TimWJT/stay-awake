//! Stay Awake: keeps a Windows PC awake by changing the active power plan's sleep and display
//! timeouts (and lid action), and puts them back exactly as they were.
//!
//! `StayAwake.exe [--start 30m|1h|2h|4h|always|<minutes>] [--tray]` runs the app.
//! `StayAwake.exe --quit` asks a running copy to turn off and close (installer, uninstaller).
//! `StayAwake.exe --watch <pid>` is the crash-recovery helper the app starts for itself.

#![windows_subsystem = "windows"]

mod app;
mod controller;
mod overlay;
mod power;
mod session;
mod tray;
mod ui;
mod update;
mod util;

use std::time::{Duration, Instant};

use session::Session;

// Same names as the C# version: the installer waits for both mutexes to be gone.
const APP_MUTEX: &str = "Local\\StayAwake.App";
const WATCHDOG_MUTEX: &str = "Local\\StayAwake.Watchdog";
const QUIT_EVENT: &str = "Local\\StayAwake.Quit";
const SHOW_EVENT: &str = "Local\\StayAwake.Show";

fn new_session(folder: &std::path::Path) -> Session {
    Session::new(Box::new(power::WindowsPowerPlan), folder, Some(Box::new(power::WmiBrightness)))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = util::data_folder();

    if args.len() == 2 && args[0] == "--watch" {
        let code = match args[1].parse::<i32>() {
            Ok(pid) if pid > 0 => watch(&new_session(&folder), pid),
            _ => 1,
        };
        std::process::exit(code);
    }
    if args.len() == 1 && args[0] == "--quit" {
        std::process::exit(quit(&new_session(&folder)));
    }

    let Some((single, existed)) = util::create_mutex(APP_MUTEX, true) else { std::process::exit(1) };
    let show_event = util::create_event(SHOW_EVENT);
    if existed {
        // Already running: bring its window up.
        if let Some(e) = &show_event {
            unsafe {
                let _ = windows::Win32::System::Threading::SetEvent(e.0);
            }
        }
        return;
    }
    let quit_event = util::create_event(QUIT_EVENT);
    let opts = app::parse_args(&args);
    app::run(new_session(&folder), &folder, opts, quit_event, show_event);
    drop(single);
    // Skip Direct2D/COM teardown at exit; everything is already saved and put back.
    std::process::exit(0);
}

/// Waits for the app to end. If it crashed or was killed, puts the old settings back.
fn watch(session: &Session, pid: i32) -> i32 {
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
    let _alive = util::create_mutex(WATCHDOG_MUTEX, true);
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid as u32) {
            let h = util::Handle(h);
            WaitForSingleObject(h.0, INFINITE);
        }
    }
    match session.restore(Some(pid)) {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

/// Used by the installer and uninstaller: asks a running copy to turn off and close, then waits.
fn quit(session: &Session) -> i32 {
    util::set_existing_event(QUIT_EVENT);
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && (util::mutex_exists(APP_MUTEX) || util::mutex_exists(WATCHDOG_MUTEX)) {
        std::thread::sleep(Duration::from_millis(200));
    }
    match session.restore(None) {
        Ok(_) | Err(session::Error::Io(_) | session::Error::BadState | session::Error::Busy) => {}
        Err(_) => return 1,
    }
    if util::mutex_exists(APP_MUTEX) {
        1
    } else {
        0
    }
}

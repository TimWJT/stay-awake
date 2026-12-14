//! Small Win32 helpers: strings, named kernel objects, folders and local-time formatting.

use std::path::PathBuf;

use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, SYSTEMTIME, WAIT_ABANDONED,
    WAIT_OBJECT_0,
};
use windows::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SSHORTTIME, TIME_FORMAT_FLAGS, ENUM_DATE_FORMATS_FLAGS};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, ReleaseMutex, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::session::Timestamp;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The text Windows has for an error code, like C#'s `Win32Exception.Message`.
pub fn win32_message(code: u32) -> String {
    let msg = HRESULT::from_win32(code).message();
    let msg = msg.trim();
    if msg.is_empty() {
        format!("Windows error {code}.")
    } else {
        msg.to_string()
    }
}

/// `%LOCALAPPDATA%\StayAwake`: state.json and prefs.json (same folder as the C# version).
pub fn data_folder() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let base = unsafe {
        match SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                PathBuf::from(s)
            }
            Err(_) => PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()),
        }
    };
    base.join("StayAwake")
}

/// An owned kernel handle, closed on drop.
pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Creates (or opens) a named mutex, owning it if `own`. Returns the handle and whether it already
/// existed.
pub fn create_mutex(name: &str, own: bool) -> Option<(Handle, bool)> {
    let n = wide(name);
    unsafe {
        let h = CreateMutexW(None, own, PCWSTR(n.as_ptr())).ok()?;
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        Some((Handle(h), existed))
    }
}

/// True if some process has the named mutex open (C#'s `Mutex.TryOpenExisting`).
pub fn mutex_exists(name: &str) -> bool {
    let n = wide(name);
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(n.as_ptr())).map(|h| Handle(h)).is_ok() }
}

/// A named auto-reset event (`Local\StayAwake.Quit` / `.Show`).
pub fn create_event(name: &str) -> Option<Handle> {
    let n = wide(name);
    unsafe { CreateEventW(None, false, false, PCWSTR(n.as_ptr())).ok().map(Handle) }
}

/// Sets an existing named event. False if nobody has created it.
pub fn set_existing_event(name: &str) -> bool {
    let n = wide(name);
    unsafe {
        match OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(n.as_ptr())) {
            Ok(h) => {
                let h = Handle(h);
                SetEvent(h.0).is_ok()
            }
            Err(_) => false,
        }
    }
}

/// Holds a named mutex until dropped (an abandoned mutex counts as acquired, like C#).
pub struct NamedLock(Handle);

impl NamedLock {
    pub fn acquire(name: &str, timeout_ms: u32) -> Option<NamedLock> {
        let (h, _) = create_mutex(name, false)?;
        let r = unsafe { WaitForSingleObject(h.0, timeout_ms) };
        (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then(|| NamedLock(h))
    }
}

impl Drop for NamedLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0 .0);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Local time
// ---------------------------------------------------------------------------------------------

const UNIX_EPOCH_AS_FILETIME: i64 = 116_444_736_000_000_000;

pub fn local_time(t: Timestamp) -> Option<SYSTEMTIME> {
    let ft = (t.0 + UNIX_EPOCH_AS_FILETIME) as u64;
    let ft = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

/// Like .NET's `{0:t}`: the user's short time format, e.g. "4:30 pm".
pub fn short_time(t: Timestamp) -> String {
    let Some(st) = local_time(t) else { return String::new() };
    unsafe {
        let mut fmt = [0u16; 80];
        let n = GetLocaleInfoEx(PCWSTR::null(), LOCALE_SSHORTTIME, Some(&mut fmt));
        let fmt_ptr = if n > 0 { PCWSTR(fmt.as_ptr()) } else { PCWSTR::null() };
        let mut buf = [0u16; 80];
        let n = GetTimeFormatEx(PCWSTR::null(), TIME_FORMAT_FLAGS(0), Some(&st), fmt_ptr, Some(&mut buf));
        String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
    }
}

/// Like .NET's `{0:ddd t}`: "Tue 4:30 pm".
pub fn day_and_time(t: Timestamp) -> String {
    let Some(st) = local_time(t) else { return String::new() };
    let day = unsafe {
        let mut buf = [0u16; 40];
        let fmt = wide("ddd");
        let n = GetDateFormatEx(
            PCWSTR::null(),
            ENUM_DATE_FORMATS_FLAGS(0),
            Some(&st),
            PCWSTR(fmt.as_ptr()),
            Some(&mut buf),
            PCWSTR::null(),
        );
        String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
    };
    format!("{day} {}", short_time(t))
}

/// Same local calendar day?
pub fn same_local_day(a: Timestamp, b: Timestamp) -> bool {
    match (local_time(a), local_time(b)) {
        (Some(x), Some(y)) => (x.wYear, x.wMonth, x.wDay) == (y.wYear, y.wMonth, y.wDay),
        _ => false,
    }
}

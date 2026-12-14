//! The real Windows side of power: the active power plan (powrprof), panel brightness (WMI),
//! battery status, keep-awake requests, locking, and idle time.

use windows::core::{BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex, SetThreadExecutionState,
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR, VT_I4, VT_UI1};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

use crate::session::{self, Brightness, Error, Guid, PowerPlan, PowerSetting};

fn guid(g: Guid) -> GUID {
    GUID::from_u128(g.0)
}

fn check(code: u32) -> session::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Win32(code))
    }
}

/// The current user's Windows power plans.
pub struct WindowsPowerPlan;

impl PowerPlan for WindowsPowerPlan {
    fn active_scheme(&self) -> session::Result<Guid> {
        unsafe {
            let mut p: *mut GUID = std::ptr::null_mut();
            check(PowerGetActiveScheme(None, &mut p).0)?;
            let g = (*p).to_u128();
            let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(p as _)));
            Ok(Guid(g))
        }
    }

    fn read(&self, scheme: Guid, s: &PowerSetting) -> session::Result<u32> {
        let (scheme, sub, id) = (guid(scheme), guid(s.subgroup), guid(s.setting));
        let mut value = 0u32;
        let code = unsafe {
            if s.ac {
                PowerReadACValueIndex(None, Some(&scheme), Some(&sub), Some(&id), &mut value).0
            } else {
                PowerReadDCValueIndex(None, Some(&scheme), Some(&sub), Some(&id), &mut value)
            }
        };
        check(code).map(|_| value)
    }

    fn write(&self, scheme: Guid, s: &PowerSetting, value: u32) -> session::Result<()> {
        let (scheme, sub, id) = (guid(scheme), guid(s.subgroup), guid(s.setting));
        let code: WIN32_ERROR = unsafe {
            if s.ac {
                PowerWriteACValueIndex(None, &scheme, Some(&sub), Some(&id), value)
            } else {
                WIN32_ERROR(PowerWriteDCValueIndex(None, &scheme, Some(&sub), Some(&id), value))
            }
        };
        check(code.0)
    }

    fn apply(&self, scheme: Guid) -> session::Result<()> {
        let g = guid(scheme);
        check(unsafe { PowerSetActiveScheme(None, Some(&g)).0 })
    }
}

/// The built-in laptop panel's brightness, through WMI (`root\wmi`), like the C# version.
/// Every call runs on its own short-lived MTA thread, so a COM call never pumps the UI thread's
/// messages (no re-entrancy) and works the same in the helper process.
pub struct WmiBrightness;

impl Brightness for WmiBrightness {
    fn read(&self) -> Option<i32> {
        on_mta(|| unsafe { wmi_read() }).flatten()
    }

    fn write(&self, percent: i32) {
        let level = percent.clamp(0, 100) as u8;
        on_mta(move || unsafe { wmi_write(level) });
    }
}

fn on_mta<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|s| {
        s.spawn(|| unsafe {
            let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let r = f();
            if inited {
                CoUninitialize();
            }
            r
        })
        .join()
        .ok()
    })
}

unsafe fn wmi_services() -> Option<IWbemServices> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let services = locator
            .ConnectServer(&BSTR::from("ROOT\\WMI"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
            .ok()?;
        CoSetProxyBlanket(
            &services,
            10, // RPC_C_AUTHN_WINNT
            0,  // RPC_C_AUTHZ_NONE
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        Some(services)
    }
}

unsafe fn wmi_query(services: &IWbemServices, query: &str) -> Option<IEnumWbemClassObject> {
    unsafe {
        services
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )
            .ok()
    }
}

unsafe fn next(e: &IEnumWbemClassObject) -> Option<IWbemClassObject> {
    unsafe {
        let mut objs = [None];
        let mut got = 0u32;
        let hr = e.Next(WBEM_INFINITE, &mut objs, &mut got);
        if hr.is_err() || got == 0 {
            return None;
        }
        objs[0].take()
    }
}

unsafe fn wmi_read() -> Option<i32> {
    unsafe {
        let services = wmi_services()?;
        let e = wmi_query(&services, "SELECT CurrentBrightness FROM WmiMonitorBrightness")?;
        while let Some(obj) = next(&e) {
            let mut v = VARIANT::default();
            if obj.Get(windows::core::w!("CurrentBrightness"), 0, &mut v, None, None).is_ok() {
                let inner = &v.Anonymous.Anonymous;
                let level = match inner.vt {
                    VT_UI1 => Some(inner.Anonymous.bVal as i32),
                    VT_I4 => Some(inner.Anonymous.lVal),
                    _ => None,
                };
                let _ = VariantClear(&mut v);
                if level.is_some() {
                    return level;
                }
            }
        }
        None
    }
}

fn variant_i4(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        (*var.Anonymous.Anonymous).vt = VT_I4;
        (*var.Anonymous.Anonymous).Anonymous.lVal = v;
    }
    var
}

fn variant_u8(v: u8) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        (*var.Anonymous.Anonymous).vt = VT_UI1;
        (*var.Anonymous.Anonymous).Anonymous.bVal = v;
    }
    var
}

unsafe fn wmi_write(level: u8) -> Option<()> {
    unsafe {
        let services = wmi_services()?;
        let mut class = None;
        services
            .GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)
            .ok()?;
        let class = class?;
        let mut in_sig = None;
        class.GetMethod(windows::core::w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut()).ok()?;
        let in_sig = in_sig?;
        let e = wmi_query(&services, "SELECT * FROM WmiMonitorBrightnessMethods")?;
        while let Some(obj) = next(&e) {
            let mut path = VARIANT::default();
            if obj.Get(windows::core::w!("__PATH"), 0, &mut path, None, None).is_err() {
                continue;
            }
            let path_str = if path.Anonymous.Anonymous.vt == VT_BSTR {
                (*path.Anonymous.Anonymous.Anonymous.bstrVal).clone()
            } else {
                BSTR::new()
            };
            let _ = VariantClear(&mut path);
            let Ok(params) = in_sig.SpawnInstance(0) else { continue };
            let _ = params.Put(windows::core::w!("Timeout"), 0, &variant_i4(0), 0);
            let _ = params.Put(windows::core::w!("Brightness"), 0, &variant_u8(level), 0);
            let _ = services.ExecMethod(
                &path_str,
                &BSTR::from("WmiSetBrightness"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &params,
                None,
                None,
            );
        }
        Some(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BatteryStatus {
    pub has_battery: bool,
    pub on_battery: bool,
    pub percent: Option<i32>,
    pub too_low: bool,
}

impl BatteryStatus {
    /// Same reading of `SYSTEM_POWER_STATUS` as WinForms' `PowerStatus` did.
    pub fn from_raw(ac_line: u8, flag: u8, percent: u8) -> BatteryStatus {
        let has_battery = flag & 128 == 0 && flag != 255;
        let on_battery = ac_line == 0;
        let percent = (has_battery && percent <= 100).then_some(percent as i32);
        BatteryStatus { has_battery, on_battery, percent, too_low: session::battery_too_low(on_battery, percent) }
    }
}

pub fn battery() -> BatteryStatus {
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
        return BatteryStatus::from_raw(1, 255, 255);
    }
    BatteryStatus::from_raw(s.ACLineStatus, s.BatteryFlag, s.BatteryLifePercent)
}

/// Asks Windows to keep the system and display on (on) or drops the request (off).
pub fn keep_awake(on: bool) {
    unsafe {
        SetThreadExecutionState(if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        });
    }
}

pub fn lock_workstation() -> bool {
    unsafe { windows::Win32::System::Shutdown::LockWorkStation().is_ok() }
}

/// (tick of the last input, ms since then).
pub fn last_input() -> Option<(u32, u32)> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return None;
        }
        let now = windows::Win32::System::SystemInformation::GetTickCount();
        Some((info.dwTime, now.wrapping_sub(info.dwTime)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_battery_status_like_winforms() {
        let b = BatteryStatus::from_raw(0, 0, 20);
        assert!(b.has_battery && b.on_battery && b.too_low);
        assert_eq!(b.percent, Some(20));
        let b = BatteryStatus::from_raw(0, 0, 21);
        assert!(!b.too_low);
        let b = BatteryStatus::from_raw(1, 8, 10); // charging, plugged in
        assert!(!b.on_battery && !b.too_low);
        let b = BatteryStatus::from_raw(1, 128, 255); // desktop
        assert!(!b.has_battery && b.percent.is_none());
        let b = BatteryStatus::from_raw(0, 255, 255); // unknown
        assert!(!b.has_battery && !b.too_low);
    }

    /// Reads (never writes) the real panel brightness: `cargo test --release reads_brightness -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_brightness() {
        println!("brightness: {:?}", WmiBrightness.read());
        println!("active scheme: {:?}", WindowsPowerPlan.active_scheme().map(|g| g.to_string()));
        println!("battery: {:?}", battery());
    }
}

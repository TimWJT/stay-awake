//! Changes the sleep and display timeout settings while on, and puts the old ones back when off.
//!
//! Everything that changes power settings or brightness goes through [`Session`]. What was changed
//! is written to `%LOCALAPPDATA%\StayAwake\state.json` *before* anything is changed, in exactly the
//! JSON shape the C# version (System.Text.Json defaults) wrote, so either version can restore a
//! session the other one started.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

// ---------------------------------------------------------------------------------------------
// Guid and timestamp, serialised like System.Text.Json does
// ---------------------------------------------------------------------------------------------

/// A GUID kept in its text order (`xxxxxxxx-xxxx-...` read as one 128-bit number).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Guid(pub u128);

impl Guid {
    pub fn parse(s: &str) -> Option<Guid> {
        let s = s.trim();
        let s = s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(s);
        let b = s.as_bytes();
        if b.len() != 36 || [8, 13, 18, 23].iter().any(|&i| b[i] != b'-') {
            return None;
        }
        let hex: String = s.chars().filter(|&c| c != '-').collect();
        if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u128::from_str_radix(&hex, 16).ok().map(Guid)
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.0;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            (v >> 96) as u32,
            (v >> 80) as u16,
            (v >> 64) as u16,
            (v >> 48) as u16,
            v & 0xffff_ffff_ffff
        )
    }
}

impl Serialize for Guid {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Guid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Guid::parse(&s).ok_or_else(|| serde::de::Error::custom("bad guid"))
    }
}

/// A point in time: 100-ns ticks since 1970-01-01 UTC. Written as ISO 8601 with a UTC offset
/// (what .NET's `DateTimeOffset` reads); reads any offset .NET writes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Timestamp(pub i64);

pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
pub const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;

impl Timestamp {
    pub fn now() -> Timestamp {
        let d = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Timestamp(d.as_secs() as i64 * TICKS_PER_SECOND + d.subsec_nanos() as i64 / 100)
    }

    pub fn add_ticks(self, ticks: i64) -> Timestamp {
        Timestamp(self.0 + ticks)
    }

    pub fn to_iso(self) -> String {
        let secs = self.0.div_euclid(TICKS_PER_SECOND);
        let frac = self.0.rem_euclid(TICKS_PER_SECOND);
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{frac:07}+00:00",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        )
    }

    pub fn parse_iso(s: &str) -> Option<Timestamp> {
        let b = s.trim().as_bytes();
        let num = |from: usize, to: usize| -> Option<i64> {
            let part = b.get(from..to)?;
            if !part.iter().all(u8::is_ascii_digit) {
                return None;
            }
            std::str::from_utf8(part).ok()?.parse().ok()
        };
        let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
        if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !matches!(b.get(10), Some(b'T' | b't' | b' ')) {
            return None;
        }
        let (h, mi) = (num(11, 13)?, num(14, 16)?);
        if b.get(13) != Some(&b':') {
            return None;
        }
        let mut i = 16;
        let mut sec = 0;
        if b.get(16) == Some(&b':') {
            sec = num(17, 19)?;
            i = 19;
        }
        let mut frac = 0i64;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            let digits = &b[start..i];
            if digits.is_empty() {
                return None;
            }
            for k in 0..7 {
                frac = frac * 10 + digits.get(k).map_or(0, |c| (c - b'0') as i64);
            }
        }
        let offset_secs = match b.get(i) {
            None => 0,
            Some(b'Z' | b'z') if i + 1 == b.len() => 0,
            Some(&sign @ (b'+' | b'-')) => {
                let oh = num(i + 1, i + 3)?;
                let rest = if b.get(i + 3) == Some(&b':') { i + 4 } else { i + 3 };
                let om = num(rest, rest + 2)?;
                if rest + 2 != b.len() {
                    return None;
                }
                let v = oh * 3600 + om * 60;
                if sign == b'-' {
                    -v
                } else {
                    v
                }
            }
            _ => return None,
        };
        if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 59 {
            return None;
        }
        let days = days_from_civil(y, mo, d);
        let secs = days * 86_400 + h * 3600 + mi * 60 + sec - offset_secs;
        Some(Timestamp(secs * TICKS_PER_SECOND + frac))
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_iso())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Timestamp::parse_iso(&s).ok_or_else(|| serde::de::Error::custom("bad date"))
    }
}

// Howard Hinnant's civil calendar algorithms.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------------------------------------
// Power settings and the saved state
// ---------------------------------------------------------------------------------------------

/// One Windows power setting, for plugged in (`ac`) or battery.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PowerSetting {
    pub subgroup: Guid,
    pub setting: Guid,
    pub ac: bool,
}

const SLEEP: Guid = Guid(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP_AFTER: Guid = Guid(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const BUTTONS: Guid = Guid(0x4f971e89_eebd_4455_a8de_9e59040e7347);
const LID_CLOSE: Guid = Guid(0x5ca83367_6e45_459f_a27b_476b1d01c936);
const DISPLAY: Guid = Guid(0x7516b95f_f776_4464_8c53_06167f40cc99);
const SCREEN_OFF_AFTER: Guid = Guid(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const LOCK_SCREEN_OFF_AFTER: Guid = Guid(0x8ec4b3a5_6868_48c2_be75_4f3044be88a7);

const fn setting(subgroup: Guid, setting: Guid, ac: bool) -> PowerSetting {
    PowerSetting { subgroup, setting, ac }
}

pub const SLEEP_ON_BATTERY: PowerSetting = setting(SLEEP, SLEEP_AFTER, false);
pub const SLEEP_PLUGGED_IN: PowerSetting = setting(SLEEP, SLEEP_AFTER, true);
pub const LID_ON_BATTERY: PowerSetting = setting(BUTTONS, LID_CLOSE, false);
pub const LID_PLUGGED_IN: PowerSetting = setting(BUTTONS, LID_CLOSE, true);
pub const SCREEN_ON_BATTERY: PowerSetting = setting(DISPLAY, SCREEN_OFF_AFTER, false);
pub const SCREEN_PLUGGED_IN: PowerSetting = setting(DISPLAY, SCREEN_OFF_AFTER, true);
pub const LOCK_SCREEN_ON_BATTERY: PowerSetting = setting(DISPLAY, LOCK_SCREEN_OFF_AFTER, false);
pub const LOCK_SCREEN_PLUGGED_IN: PowerSetting = setting(DISPLAY, LOCK_SCREEN_OFF_AFTER, true);

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SavedSetting {
    pub setting: PowerSetting,
    pub original: u32,
    pub applied: u32,
}

/// What was changed and how to put it back. Field names and order match the C# record.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SessionState {
    #[serde(default)]
    pub owner_pid: i32,
    #[serde(default)]
    pub scheme: Guid,
    #[serde(default)]
    pub ends_at: Option<Timestamp>,
    #[serde(default)]
    pub lid_closed: bool,
    pub saved: Vec<SavedSetting>,
    #[serde(default)]
    pub screen_off: bool,
    #[serde(default)]
    pub saved_brightness: Option<i32>,
    #[serde(default)]
    pub lock_screen_timeout_skipped: bool,
}

// ---------------------------------------------------------------------------------------------
// Errors and the Windows seams
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub enum Error {
    /// A Windows error code (like C#'s Win32Exception).
    Win32(u32),
    Io(std::io::Error),
    /// state.json could not be read (it has been moved aside to state.json.bad).
    BadState,
    /// Another Stay Awake process held the state lock for 10 seconds.
    Busy,
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Win32(code) => f.write_str(&crate::util::win32_message(*code)),
            Error::Io(e) => write!(f, "{e}"),
            Error::BadState => f.write_str(
                "The saved sleep settings could not be read. Check your sleep settings in Windows.",
            ),
            Error::Busy => f.write_str("Stay Awake is busy."),
            Error::Other(s) => f.write_str(s),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub trait PowerPlan {
    fn active_scheme(&self) -> Result<Guid>;
    fn read(&self, scheme: Guid, setting: &PowerSetting) -> Result<u32>;
    fn write(&self, scheme: Guid, setting: &PowerSetting, value: u32) -> Result<()>;
    /// Makes written values take effect. Only call for the plan that is already active.
    fn apply(&self, scheme: Guid) -> Result<()>;
}

pub trait Brightness {
    fn read(&self) -> Option<i32>;
    fn write(&self, percent: i32);
}

impl<T: PowerPlan + ?Sized> PowerPlan for std::rc::Rc<T> {
    fn active_scheme(&self) -> Result<Guid> {
        (**self).active_scheme()
    }
    fn read(&self, scheme: Guid, setting: &PowerSetting) -> Result<u32> {
        (**self).read(scheme, setting)
    }
    fn write(&self, scheme: Guid, setting: &PowerSetting, value: u32) -> Result<()> {
        (**self).write(scheme, setting, value)
    }
    fn apply(&self, scheme: Guid) -> Result<()> {
        (**self).apply(scheme)
    }
}

impl<T: Brightness + ?Sized> Brightness for std::rc::Rc<T> {
    fn read(&self) -> Option<i32> {
        (**self).read()
    }
    fn write(&self, percent: i32) {
        (**self).write(percent)
    }
}

// ---------------------------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------------------------

pub struct Session {
    plan: Box<dyn PowerPlan>,
    brightness: Option<Box<dyn Brightness>>,
    folder: PathBuf,
}

impl Session {
    pub fn new(plan: Box<dyn PowerPlan>, folder: &Path, brightness: Option<Box<dyn Brightness>>) -> Self {
        Session { plan, brightness, folder: folder.to_path_buf() }
    }

    fn state_path(&self) -> PathBuf {
        self.folder.join("state.json")
    }

    pub fn load(&self) -> Result<Option<SessionState>> {
        let path = self.state_path();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        match serde_json::from_slice::<SessionState>(text) {
            Ok(state) => Ok(Some(state)),
            Err(_) => {
                let mut bad = path.clone().into_os_string();
                bad.push(".bad");
                std::fs::rename(&path, &bad)?;
                Err(Error::BadState)
            }
        }
    }

    pub fn start(
        &self,
        ends_at: Option<Timestamp>,
        lid_closed: bool,
        owner_pid: i32,
        screen_off: bool,
    ) -> Result<SessionState> {
        locked(|| {
            self.restore_core(None)?;
            let scheme = self.plan.active_scheme()?;

            // 0 means "never" for sleep/display timeouts and "do nothing" for the lid. Keeping the
            // display timeout at "never" stops Windows entering Modern Standby on battery.
            let mut required = vec![SLEEP_ON_BATTERY, SLEEP_PLUGGED_IN, SCREEN_ON_BATTERY, SCREEN_PLUGGED_IN];
            if lid_closed {
                required.extend([LID_ON_BATTERY, LID_PLUGGED_IN]);
            }
            let mut required_saved = Vec::new();
            for s in required {
                let original = self.plan.read(scheme, &s)?;
                if original != 0 {
                    required_saved.push(SavedSetting { setting: s, original, applied: 0 });
                }
            }

            // The console lock display timeout may be locked down on some PCs: best effort.
            let mut lock_saved = Vec::new();
            let mut lock_skipped = false;
            for s in [LOCK_SCREEN_ON_BATTERY, LOCK_SCREEN_PLUGGED_IN] {
                match self.plan.read(scheme, &s) {
                    Ok(0) => {}
                    Ok(original) => lock_saved.push(SavedSetting { setting: s, original, applied: 0 }),
                    Err(Error::Win32(_)) => lock_skipped = true,
                    Err(e) => return Err(e),
                }
            }

            let mut state = SessionState {
                owner_pid,
                scheme,
                ends_at,
                lid_closed,
                saved: required_saved.iter().chain(&lock_saved).cloned().collect(),
                screen_off,
                saved_brightness: None,
                lock_screen_timeout_skipped: lock_skipped,
            };
            self.save(&state)?;

            let applied = (|| -> Result<()> {
                for s in &required_saved {
                    self.plan.write(scheme, &s.setting, s.applied)?;
                }
                let mut written: Vec<&SavedSetting> = Vec::new();
                for s in &lock_saved {
                    match self.plan.write(scheme, &s.setting, s.applied) {
                        Ok(()) => written.push(s),
                        Err(Error::Win32(_)) => {
                            for w in &written {
                                let _ = self.plan.write(scheme, &w.setting, w.original);
                            }
                            state.saved = required_saved.clone();
                            state.lock_screen_timeout_skipped = true;
                            self.save(&state)?;
                            break;
                        }
                        Err(e) => return Err(e),
                    }
                }
                self.plan.apply(scheme)
            })();
            if let Err(e) = applied {
                let _ = self.restore_core(None); // keep the original error
                return Err(e);
            }
            Ok(state)
        })
    }

    /// Saves the current brightness in state.json and sets the panel brightness to 0.
    pub fn dim_screen(&self) -> Result<bool> {
        locked(|| {
            let Some(b) = &self.brightness else { return Ok(false) };
            let Some(mut state) = self.load()? else { return Ok(false) };
            if state.saved_brightness.is_none() {
                let Some(current) = b.read() else { return Ok(false) };
                state.saved_brightness = Some(current);
                self.save(&state)?;
            }
            b.write(0);
            Ok(true)
        })
    }

    /// Restores the saved brightness (if it is still at 0) and clears it in state.json.
    pub fn restore_brightness(&self) -> Result<()> {
        locked(|| {
            let Some(b) = &self.brightness else { return Ok(()) };
            let Some(mut state) = self.load()? else { return Ok(()) };
            let Some(saved) = state.saved_brightness else { return Ok(()) };
            if matches!(b.read(), None | Some(0)) {
                b.write(saved);
            }
            state.saved_brightness = None;
            self.save(&state)
        })
    }

    /// Puts the old settings and brightness back. Pass a pid to act only on a session owned by
    /// that process (the crash-recovery helper does).
    pub fn restore(&self, only_pid: Option<i32>) -> Result<bool> {
        locked(|| self.restore_core(only_pid))
    }

    fn restore_core(&self, only_pid: Option<i32>) -> Result<bool> {
        let Some(state) = self.load()? else { return Ok(false) };
        if only_pid.is_some_and(|pid| pid != state.owner_pid) {
            return Ok(false);
        }
        if let (Some(saved), Some(b)) = (state.saved_brightness, &self.brightness) {
            if matches!(b.read(), None | Some(0)) {
                b.write(saved);
            }
        }
        for s in &state.saved {
            // A different value means it was changed by hand in the meantime: leave it alone.
            if self.plan.read(state.scheme, &s.setting)? == s.applied {
                self.plan.write(state.scheme, &s.setting, s.original)?;
            }
        }
        if self.plan.active_scheme()? == state.scheme {
            self.plan.apply(state.scheme)?;
        }
        match std::fs::remove_file(self.state_path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        Ok(true)
    }

    fn save(&self, state: &SessionState) -> Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(&self.folder)?;
        let path = self.state_path();
        let mut temp = path.clone().into_os_string();
        temp.push(".tmp");
        {
            let mut file = std::fs::File::create(&temp)?;
            let json = serde_json::to_vec(state).map_err(|e| Error::Other(e.to_string()))?;
            file.write_all(&json)?;
            file.sync_all()?;
        }
        std::fs::rename(&temp, &path)?;
        Ok(())
    }
}

/// Runs `f` holding the `Local\StayAwake.State` mutex (shared with the C# version and the helper).
fn locked<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    let _lock = crate::util::NamedLock::acquire("Local\\StayAwake.State", 10_000).ok_or(Error::Busy)?;
    f()
}

pub const BATTERY_CUT_OFF: i32 = 20;

pub fn battery_too_low(on_battery: bool, percent: Option<i32>) -> bool {
    on_battery && percent.is_some_and(|p| p <= BATTERY_CUT_OFF)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;

    pub struct FakePlan {
        pub active: Cell<Guid>,
        pub fail_on_write: Cell<i32>,
        pub fail_win32_on_write: RefCell<HashSet<PowerSetting>>,
        pub writes: Cell<i32>,
        pub applies: Cell<i32>,
        pub values: RefCell<HashMap<(Guid, PowerSetting), u32>>,
    }

    impl PowerPlan for FakePlan {
        fn active_scheme(&self) -> Result<Guid> {
            Ok(self.active.get())
        }
        fn read(&self, g: Guid, s: &PowerSetting) -> Result<u32> {
            self.values.borrow().get(&(g, *s)).copied().ok_or_else(|| Error::Other("no such key".into()))
        }
        fn write(&self, g: Guid, s: &PowerSetting, v: u32) -> Result<()> {
            if self.fail_win32_on_write.borrow().contains(s) {
                return Err(Error::Win32(5));
            }
            let n = self.writes.get();
            self.writes.set(n + 1);
            if n == self.fail_on_write.get() {
                return Err(Error::Other("write failed".into()));
            }
            self.values.borrow_mut().insert((g, *s), v);
            Ok(())
        }
        fn apply(&self, g: Guid) -> Result<()> {
            assert_eq!(self.active.get(), g);
            self.applies.set(self.applies.get() + 1);
            Ok(())
        }
    }

    pub struct FakeBrightness {
        pub level: Cell<Option<i32>>,
    }

    impl Brightness for FakeBrightness {
        fn read(&self) -> Option<i32> {
            self.level.get()
        }
        fn write(&self, percent: i32) {
            self.level.set(Some(percent));
        }
    }

    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    pub struct Fixture {
        pub folder: PathBuf,
        pub plan: Rc<FakePlan>,
        pub brightness: Rc<FakeBrightness>,
        pub session: Session,
        pub before: HashMap<(Guid, PowerSetting), u32>,
    }

    impl Fixture {
        pub fn new() -> Fixture {
            let folder = std::env::temp_dir().join(format!(
                "StayAwakeTests-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let active = Guid(0x1111_2222_3333_4444_5555_6666_7777_8888 + NEXT.load(std::sync::atomic::Ordering::Relaxed) as u128);
            let plan = Rc::new(FakePlan {
                active: Cell::new(active),
                fail_on_write: Cell::new(-1),
                fail_win32_on_write: RefCell::new(HashSet::new()),
                writes: Cell::new(0),
                applies: Cell::new(0),
                values: RefCell::new(HashMap::new()),
            });
            {
                let mut v = plan.values.borrow_mut();
                v.insert((active, SLEEP_ON_BATTERY), 900);
                v.insert((active, SLEEP_PLUGGED_IN), 0);
                v.insert((active, LID_ON_BATTERY), 1);
                v.insert((active, LID_PLUGGED_IN), 1);
                v.insert((active, SCREEN_ON_BATTERY), 600);
                v.insert((active, SCREEN_PLUGGED_IN), 0);
                v.insert((active, LOCK_SCREEN_ON_BATTERY), 30);
                v.insert((active, LOCK_SCREEN_PLUGGED_IN), 30);
            }
            let before = plan.values.borrow().clone();
            let brightness = Rc::new(FakeBrightness { level: Cell::new(Some(75)) });
            let session = Session::new(Box::new(plan.clone()), &folder, Some(Box::new(brightness.clone())));
            Fixture { folder, plan, brightness, session, before }
        }

        pub fn another_session(&self) -> Session {
            Session::new(Box::new(self.plan.clone()), &self.folder, Some(Box::new(self.brightness.clone())))
        }

        pub fn now(&self, s: PowerSetting) -> u32 {
            self.plan.values.borrow()[&(self.plan.active.get(), s)]
        }

        pub fn all_back(&self) -> bool {
            *self.plan.values.borrow() == self.before
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn start_changes_sleep_and_display_timeouts_but_not_lid() {
        let f = Fixture::new();
        let state = f.session.start(None, false, 1, false).unwrap();
        assert_eq!(f.now(SLEEP_ON_BATTERY), 0);
        assert_eq!(f.now(SCREEN_ON_BATTERY), 0);
        assert_eq!(f.now(LOCK_SCREEN_ON_BATTERY), 0);
        assert_eq!(f.now(LOCK_SCREEN_PLUGGED_IN), 0);
        assert_eq!(f.now(LID_ON_BATTERY), 1);
        assert!(!state.lock_screen_timeout_skipped);
    }

    #[test]
    fn restore_puts_everything_back() {
        for lid in [false, true] {
            let f = Fixture::new();
            f.session.start(None, lid, 1, false).unwrap();
            if lid {
                assert_eq!(f.now(LID_ON_BATTERY), 0);
            }
            assert!(f.session.restore(None).unwrap());
            assert!(f.all_back());
            assert!(f.session.load().unwrap().is_none());
            assert!(!f.session.restore(None).unwrap());
        }
    }

    #[test]
    fn starting_twice_keeps_the_real_originals() {
        let f = Fixture::new();
        f.session.start(Some(Timestamp::now()), true, 1, false).unwrap();
        f.session.start(None, false, 1, false).unwrap();
        assert_eq!(f.now(LID_ON_BATTERY), 1);
        f.session.restore(None).unwrap();
        assert!(f.all_back());
    }

    #[test]
    fn a_new_copy_of_the_app_restores_after_a_crash() {
        let f = Fixture::new();
        f.session.start(None, true, 1, false).unwrap();
        assert!(f.another_session().restore(None).unwrap());
        assert!(f.all_back());
    }

    #[test]
    fn watchdog_ignores_a_session_owned_by_another_process() {
        let f = Fixture::new();
        f.session.start(None, false, 2, false).unwrap();
        assert!(!f.session.restore(Some(1)).unwrap());
        assert_eq!(f.now(SLEEP_ON_BATTERY), 0);
        assert!(f.session.restore(Some(2)).unwrap());
        assert!(f.all_back());
    }

    #[test]
    fn a_setting_changed_by_hand_is_left_alone() {
        let f = Fixture::new();
        f.session.start(None, false, 1, false).unwrap();
        f.plan.values.borrow_mut().insert((f.plan.active.get(), SLEEP_ON_BATTERY), 300);
        f.session.restore(None).unwrap();
        assert_eq!(f.now(SLEEP_ON_BATTERY), 300);
    }

    #[test]
    fn a_failed_change_is_undone() {
        let f = Fixture::new();
        f.plan.fail_on_write.set(1);
        assert!(matches!(f.session.start(None, true, 1, false), Err(Error::Other(_))));
        assert!(f.all_back());
        assert!(f.session.load().unwrap().is_none());
    }

    #[test]
    fn restore_does_not_switch_power_plan() {
        let f = Fixture::new();
        f.session.start(None, false, 1, false).unwrap();
        let original = f.plan.active.get();
        f.plan.active.set(Guid(42));
        let applies = f.plan.applies.get();
        f.session.restore(None).unwrap();
        assert_eq!(f.plan.values.borrow()[&(original, SLEEP_ON_BATTERY)], 900);
        assert_eq!(f.plan.applies.get(), applies);
    }

    #[test]
    fn a_failed_restore_keeps_the_saved_settings() {
        let f = Fixture::new();
        f.session.start(None, false, 1, false).unwrap();
        f.plan.fail_on_write.set(f.plan.writes.get());
        assert!(f.session.restore(None).is_err());
        assert!(f.session.load().unwrap().is_some());
        f.session.restore(None).unwrap();
        assert!(f.all_back());
    }

    #[test]
    fn a_broken_state_file_is_reported_and_set_aside() {
        let f = Fixture::new();
        std::fs::create_dir_all(&f.folder).unwrap();
        std::fs::write(f.folder.join("state.json"), "{oops").unwrap();
        assert!(matches!(f.session.restore(None), Err(Error::BadState)));
        assert!(f.folder.join("state.json.bad").exists());
        assert!(!f.session.restore(None).unwrap());
    }

    #[test]
    fn battery_cut_off() {
        assert!(battery_too_low(true, Some(20)));
        assert!(!battery_too_low(true, Some(21)));
        assert!(!battery_too_low(false, Some(5)));
        assert!(!battery_too_low(true, None));
        assert_eq!(BATTERY_CUT_OFF, 20);
    }

    #[test]
    fn lock_screen_timeout_write_failure_is_skipped_without_failing_start() {
        let f = Fixture::new();
        f.plan.fail_win32_on_write.borrow_mut().insert(LOCK_SCREEN_PLUGGED_IN);
        let state = f.session.start(None, false, 1, false).unwrap();
        assert!(state.lock_screen_timeout_skipped);
        assert_eq!(f.now(SLEEP_ON_BATTERY), 0);
        assert_eq!(f.now(SCREEN_ON_BATTERY), 0);
        // The partial lock-screen write (battery) was rolled back.
        assert_eq!(f.now(LOCK_SCREEN_ON_BATTERY), 30);
        assert_eq!(f.now(LOCK_SCREEN_PLUGGED_IN), 30);
        assert!(f.session.load().unwrap().unwrap().lock_screen_timeout_skipped);
        f.session.restore(None).unwrap();
        assert!(f.all_back());
    }

    #[test]
    fn dim_screen_saves_brightness_and_restore_brightness_puts_it_back() {
        let f = Fixture::new();
        f.session.start(None, false, 1, true).unwrap();
        assert!(f.session.dim_screen().unwrap());
        assert_eq!(f.brightness.level.get(), Some(0));
        assert_eq!(f.session.load().unwrap().unwrap().saved_brightness, Some(75));
        f.session.restore_brightness().unwrap();
        assert_eq!(f.brightness.level.get(), Some(75));
        assert_eq!(f.session.load().unwrap().unwrap().saved_brightness, None);
    }

    #[test]
    fn crash_or_watchdog_restore_puts_saved_brightness_back() {
        let f = Fixture::new();
        f.session.start(None, false, 1, true).unwrap();
        assert!(f.session.dim_screen().unwrap());
        assert!(f.another_session().restore(Some(1)).unwrap());
        assert_eq!(f.brightness.level.get(), Some(75));
        assert!(f.all_back());
    }

    #[test]
    fn manual_brightness_change_is_kept_on_restore() {
        let f = Fixture::new();
        f.session.start(None, false, 1, true).unwrap();
        assert!(f.session.dim_screen().unwrap());
        f.brightness.level.set(Some(50)); // brightness key pressed
        f.session.restore(None).unwrap();
        assert_eq!(f.brightness.level.get(), Some(50));
    }

    #[test]
    fn turning_screen_off_mode_off_keeps_stay_awake_and_restores_brightness() {
        let f = Fixture::new();
        f.session.start(None, false, 1, true).unwrap();
        assert!(f.session.dim_screen().unwrap());
        f.session.start(None, false, 1, false).unwrap();
        assert_eq!(f.brightness.level.get(), Some(75));
        assert_eq!(f.now(SLEEP_ON_BATTERY), 0);
        assert_eq!(f.now(SCREEN_ON_BATTERY), 0);
        assert!(!f.session.load().unwrap().unwrap().screen_off);
        f.session.restore(None).unwrap();
        assert!(f.all_back());
    }

    #[test]
    fn legacy_state_without_screen_off_loads_and_restores() {
        let f = Fixture::new();
        let active = f.plan.active.get();
        f.plan.values.borrow_mut().insert((active, SLEEP_ON_BATTERY), 0);
        std::fs::create_dir_all(&f.folder).unwrap();
        let json = format!(
            r#"{{
  "OwnerPid": 1,
  "Scheme": "{active}",
  "EndsAt": null,
  "LidClosed": false,
  "Saved": [
    {{
      "Setting": {{ "Subgroup": "{}", "Setting": "{}", "Ac": false }},
      "Original": 900,
      "Applied": 0
    }}
  ]
}}"#,
            SLEEP_ON_BATTERY.subgroup, SLEEP_ON_BATTERY.setting
        );
        std::fs::write(f.folder.join("state.json"), json).unwrap();
        let loaded = f.session.load().unwrap().unwrap();
        assert!(!loaded.screen_off);
        assert_eq!(loaded.saved_brightness, None);
        assert!(!loaded.lock_screen_timeout_skipped);
        assert!(f.session.restore(None).unwrap());
        assert_eq!(f.now(SLEEP_ON_BATTERY), 900);
    }

    /// Byte for byte what the C# 1.1.0 build wrote (System.Text.Json defaults), produced by running
    /// its `Session.Start` + `DimScreen` against a fake plan.
    pub const CSHARP_STATE: &str = include_str!("../tests/csharp-state.json");

    #[test]
    fn reads_a_state_file_written_by_the_csharp_version_and_restores_it() {
        let f = Fixture::new();
        let state: SessionState = serde_json::from_str(CSHARP_STATE).unwrap();
        assert_eq!(state.owner_pid, 4242);
        assert_eq!(state.scheme, Guid::parse("381b4222-f694-41f0-9685-ff5bb260df2e").unwrap());
        assert_eq!(state.ends_at, Timestamp::parse_iso("2026-12-14T05:30:00.0000000+00:00"));
        assert!(state.lid_closed && state.screen_off);
        assert_eq!(state.saved_brightness, Some(75));
        assert!(!state.lock_screen_timeout_skipped);
        assert_eq!(state.saved.len(), 8);
        assert_eq!(state.saved[0], SavedSetting { setting: SLEEP_ON_BATTERY, original: 900, applied: 0 });
        assert_eq!(state.saved[4].setting, LID_ON_BATTERY);
        assert_eq!(state.saved[7].setting, LOCK_SCREEN_PLUGGED_IN);

        // A crashed C# session gets fully restored by the Rust build.
        let scheme = state.scheme;
        f.plan.active.set(scheme);
        {
            let mut v = f.plan.values.borrow_mut();
            for s in &state.saved {
                v.insert((scheme, s.setting), 0);
            }
        }
        f.brightness.level.set(Some(0));
        std::fs::create_dir_all(&f.folder).unwrap();
        std::fs::write(f.folder.join("state.json"), CSHARP_STATE).unwrap();
        assert!(f.session.restore(Some(4242)).unwrap());
        for s in &state.saved {
            assert_eq!(f.plan.values.borrow()[&(scheme, s.setting)], s.original);
        }
        assert_eq!(f.brightness.level.get(), Some(75));
        assert!(!f.folder.join("state.json").exists());
    }

    #[test]
    fn writes_state_in_the_csharp_shape() {
        let state: SessionState = serde_json::from_str(CSHARP_STATE).unwrap();
        let ours = serde_json::to_string(&state).unwrap();
        // Same keys in the same order; only the date's spelling differs (UTC instead of local).
        let strip_date = |s: &str| {
            let at = s.find("\"EndsAt\":\"").unwrap() + 10;
            let end = at + s[at..].find('"').unwrap();
            format!("{}{}", &s[..at], &s[end..])
        };
        assert_eq!(strip_date(&ours), strip_date(CSHARP_STATE.trim()));
        let back: SessionState = serde_json::from_str(&ours).unwrap();
        assert_eq!(back, state);
    }

    /// Writes a state.json from this build for the C# build to read back (cross-version check):
    /// `STAY_AWAKE_STATE_OUT=<folder> cargo test --release write_state_for_csharp -- --ignored`.
    #[test]
    #[ignore]
    fn write_state_for_csharp() {
        let out = PathBuf::from(std::env::var("STAY_AWAKE_STATE_OUT").unwrap());
        let f = Fixture::new();
        let s = Session::new(Box::new(f.plan.clone()), &out, Some(Box::new(f.brightness.clone())));
        s.start(Timestamp::parse_iso("2026-12-14T16:30:00+11:00"), true, 4242, true).unwrap();
        assert!(s.dim_screen().unwrap());
    }

    #[test]
    fn guids_and_dates_round_trip() {
        let g = Guid::parse("238c9fa8-0aad-41ed-83f4-97be242c8f20").unwrap();
        assert_eq!(g, SLEEP);
        assert_eq!(g.to_string(), "238c9fa8-0aad-41ed-83f4-97be242c8f20");
        assert_eq!(Guid::parse("{238C9FA8-0AAD-41ED-83F4-97BE242C8F20}"), Some(g));
        assert_eq!(Guid::parse("238c9fa8-0aad-41ed-83f4-97be242c8f2"), None);

        let t = Timestamp::parse_iso("2026-12-14T16:30:00.1234567+11:00").unwrap();
        assert_eq!(t.to_iso(), "2026-12-14T05:30:00.1234567+00:00");
        assert_eq!(Timestamp::parse_iso(&t.to_iso()), Some(t));
        assert_eq!(Timestamp::parse_iso("2026-12-14T05:30:00.1234567Z"), Some(t));
        assert_eq!(Timestamp::parse_iso("1970-01-01T00:00:00+00:00"), Some(Timestamp(0)));
        assert_eq!(Timestamp::parse_iso("2000-02-29T00:00:00-01:30").unwrap().to_iso(), "2000-02-29T01:30:00.0000000+00:00");
        assert_eq!(Timestamp::parse_iso("nope"), None);
        let now = Timestamp::now();
        assert_eq!(Timestamp::parse_iso(&now.to_iso()), Some(now));
    }
}

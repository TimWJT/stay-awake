//! What Stay Awake does, without any window code: turning on and off, the timer, the 20% battery
//! cut-off, dark-screen mode, preferences and update state. A port of `StayAwakeController.cs`.
//! The window layer calls these methods and then redraws; tray balloons and "please exit" come
//! back through `balloons` / `exit_requested`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::power::BatteryStatus;
use crate::session::{
    Error, Result, Session, SessionState, Timestamp, BATTERY_CUT_OFF, TICKS_PER_HOUR, TICKS_PER_MINUTE,
    TICKS_PER_SECOND,
};
use crate::update::Version;

/// Numbers match the C# enum, so prefs.json files are shared between versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duration {
    OneHour = 0,
    FourHours = 1,
    UntilOff = 2,
    ThirtyMinutes = 3,
    TwoHours = 4,
}

impl Duration {
    pub const ALL: [Duration; 5] =
        [Duration::ThirtyMinutes, Duration::OneHour, Duration::TwoHours, Duration::FourHours, Duration::UntilOff];

    pub fn from_number(n: i64) -> Option<Duration> {
        Some(match n {
            0 => Duration::OneHour,
            1 => Duration::FourHours,
            2 => Duration::UntilOff,
            3 => Duration::ThirtyMinutes,
            4 => Duration::TwoHours,
            _ => return None,
        })
    }

    pub fn parse(name: &str) -> Option<Duration> {
        Some(match name.to_lowercase().as_str() {
            "30m" => Duration::ThirtyMinutes,
            "1h" => Duration::OneHour,
            "2h" => Duration::TwoHours,
            "4h" => Duration::FourHours,
            "always" => Duration::UntilOff,
            _ => return None,
        })
    }

    pub fn length(self) -> Option<i64> {
        match self {
            Duration::ThirtyMinutes => Some(30 * TICKS_PER_MINUTE),
            Duration::OneHour => Some(TICKS_PER_HOUR),
            Duration::TwoHours => Some(2 * TICKS_PER_HOUR),
            Duration::FourHours => Some(4 * TICKS_PER_HOUR),
            Duration::UntilOff => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Duration::ThirtyMinutes => "for 30 minutes",
            Duration::OneHour => "for 1 hour",
            Duration::TwoHours => "for 2 hours",
            Duration::FourHours => "for 4 hours",
            Duration::UntilOff => "until I turn it off",
        }
    }

    /// The preset button text in the window.
    pub fn button(self) -> &'static str {
        match self {
            Duration::ThirtyMinutes => "30 min",
            Duration::OneHour => "1 hour",
            Duration::TwoHours => "2 hours",
            Duration::FourHours => "4 hours",
            Duration::UntilOff => "Until off",
        }
    }
}

/// `--start` value: a preset name or 1..=10080 minutes.
#[derive(Debug, PartialEq)]
pub enum StartArg {
    Preset(Duration),
    Minutes(i64),
    Bad(String),
}

pub fn parse_start_arg(arg: &str) -> StartArg {
    if let Some(d) = Duration::parse(arg) {
        return StartArg::Preset(d);
    }
    match arg.trim().parse::<i64>() {
        Ok(m) if (1..=10_080).contains(&m) => StartArg::Minutes(m),
        _ => StartArg::Bad(arg.to_string()),
    }
}

// ---------------------------------------------------------------------------------------------
// prefs.json (same file and keys as the C# version)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Prefs {
    #[serde(default)]
    pub lid_closed: bool,
    #[serde(default = "default_last")]
    pub last: i64,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default)]
    pub last_check: Option<Timestamp>,
}

fn default_last() -> i64 {
    Duration::FourHours as i64
}

fn default_true() -> bool {
    true
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { lid_closed: false, last: default_last(), auto_update: true, last_check: None }
    }
}

impl Prefs {
    pub fn last_duration(&self) -> Duration {
        Duration::from_number(self.last).unwrap_or(Duration::FourHours)
    }

    pub fn load(path: &Path) -> Prefs {
        let Ok(bytes) = std::fs::read(path) else { return Prefs::default() };
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        serde_json::from_slice(text).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut temp = path.as_os_str().to_owned();
        temp.push(".tmp");
        {
            let mut f = std::fs::File::create(&temp)?;
            f.write_all(&serde_json::to_vec(self).map_err(|e| Error::Other(e.to_string()))?)?;
            f.sync_all()?;
        }
        std::fs::rename(&temp, path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// The controller
// ---------------------------------------------------------------------------------------------

/// Everything the controller needs from Windows, so tests can fake it.
pub trait Platform {
    fn battery(&self) -> BatteryStatus;
    fn now(&self) -> Timestamp;
    fn keep_awake(&self, on: bool);
    fn lock_workstation(&self) -> bool;
    fn last_input(&self) -> Option<(u32, u32)>;
    /// Makes sure the crash-recovery helper (`--watch <pid>`) is running.
    fn ensure_watchdog(&mut self) -> Result<()>;
    fn drop_watchdog(&mut self);
    fn show_overlay(&self);
    fn hide_overlay(&self);
    fn pid(&self) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Warning,
    Error,
}

const IDLE_DARK_TIMEOUT_MS: u32 = 60_000;

pub struct Controller {
    session: Session,
    pub platform: Box<dyn Platform>,
    prefs: Prefs,
    prefs_path: PathBuf,
    pub state: Option<SessionState>,
    pub active_preset: Option<Duration>,
    is_locked: bool,
    is_dark: bool,
    warned_on_battery: bool,
    dark_at_input_tick: u32,
    disposed: bool,
    pub available_update: Option<Version>,
    pub checking_update: bool,
    pub installing_update: bool,
    pub notice: Option<(String, NoticeKind)>,
    /// Tray balloons to show: (text, is about an update).
    pub balloons: Vec<(String, bool)>,
    pub exit_requested: bool,
}

fn unplugged_warning() -> String {
    format!("You're unplugged (on battery). Plug in for long jobs — Stay Awake will turn off at {BATTERY_CUT_OFF}%.")
}

const SCREEN_OFF_INFO: &str =
    "Your screen goes dark after 1 minute without use. Move the mouse or press a key to bring it back, no password needed.";

impl Controller {
    pub fn new(session: Session, platform: Box<dyn Platform>, folder: &Path) -> Controller {
        let prefs_path = folder.join("prefs.json");
        Controller {
            session,
            platform,
            prefs: Prefs::load(&prefs_path),
            prefs_path,
            state: None,
            active_preset: None,
            is_locked: false,
            is_dark: false,
            warned_on_battery: false,
            dark_at_input_tick: 0,
            disposed: false,
            available_update: None,
            checking_update: false,
            installing_update: false,
            notice: None,
            balloons: Vec::new(),
            exit_requested: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state.is_some()
    }
    pub fn lid_closed(&self) -> bool {
        self.prefs.lid_closed
    }
    pub fn last_duration(&self) -> Duration {
        self.prefs.last_duration()
    }
    pub fn auto_update(&self) -> bool {
        self.prefs.auto_update
    }
    pub fn screen_off(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.screen_off)
    }

    /// Runs an action and shows any error as a notice (C#'s `Try`).
    pub fn try_(&mut self, f: impl FnOnce(&mut Controller) -> Result<()>) {
        if let Err(e) = f(self) {
            self.set_notice(format!("Something went wrong: {e}"), NoticeKind::Error);
        }
    }

    pub fn initialize(&mut self, start_arg: Option<&str>) {
        self.try_(|c| {
            if c.session.restore(None)? {
                c.set_notice(
                    "Stay Awake closed unexpectedly last time. Your old sleep settings are back.".into(),
                    NoticeKind::Info,
                );
            }
            Ok(())
        });
        if let Some(arg) = start_arg {
            self.apply_start_arg(arg);
        }
    }

    pub fn apply_start_arg(&mut self, arg: &str) {
        match parse_start_arg(arg) {
            StartArg::Preset(d) => self.try_(|c| c.turn_on(d).map(|_| ())),
            StartArg::Minutes(m) => self.try_(|c| c.turn_on_custom(m * TICKS_PER_MINUTE).map(|_| ())),
            StartArg::Bad(a) => self.set_notice(
                format!("Unrecognized --start duration \"{a}\". Use 30m, 1h, 2h, 4h, always, or 1–10080 minutes."),
                NoticeKind::Warning,
            ),
        }
    }

    /// Should the automatic update check run now (at most once every 20 hours)?
    pub fn wants_auto_check(&self) -> bool {
        self.prefs.auto_update
            && self
                .prefs
                .last_check
                .is_none_or(|last| self.platform.now().0 - last.0 > 20 * TICKS_PER_HOUR)
    }

    pub fn status_summary(&self) -> String {
        match &self.state {
            None => "Off: PC sleeps as normal".into(),
            Some(SessionState { ends_at: Some(end), .. }) => {
                format!("Staying awake until {}", crate::util::short_time(*end))
            }
            Some(_) => "Staying awake until you turn it off".into(),
        }
    }

    pub fn remaining_text(&self) -> String {
        let Some(state) = &self.state else { return "Your Windows sleep settings are untouched.".into() };
        let Some(end) = state.ends_at else { return "Active until you turn it off.".into() };
        let now = self.platform.now();
        let left = end.0 - now.0;
        if left <= 0 {
            return "Finishing up…".into();
        }
        let until = if crate::util::same_local_day(end, now) {
            crate::util::short_time(end)
        } else {
            crate::util::day_and_time(end)
        };
        format!("Until {until}  ·  {}", format_left(left))
    }

    pub fn turn_on(&mut self, d: Duration) -> Result<bool> {
        self.clear_notice();
        let ends = d.length().map(|l| self.platform.now().add_ticks(l));
        if !self.turn_on_until(ends, Some(d), self.screen_off())? {
            return Ok(false);
        }
        self.prefs.last = d as i64;
        self.prefs.save(&self.prefs_path)?;
        Ok(true)
    }

    pub fn turn_on_custom(&mut self, length_ticks: i64) -> Result<bool> {
        if length_ticks <= 0 {
            self.set_notice("Enter a duration greater than 0 minutes.".into(), NoticeKind::Warning);
            return Ok(false);
        }
        self.clear_notice();
        let ends = self.platform.now().add_ticks(length_ticks);
        self.turn_on_until(Some(ends), None, self.screen_off())
    }

    fn turn_on_until(&mut self, ends: Option<Timestamp>, preset: Option<Duration>, screen_off: bool) -> Result<bool> {
        let bat = self.platform.battery();
        if bat.too_low {
            let msg = format!("Not turned on: battery is at {BATTERY_CUT_OFF}% or less. Plug in first.");
            self.set_notice(msg.clone(), NoticeKind::Warning);
            self.balloons.push((msg, false));
            return Ok(false);
        }
        self.begin(ends, self.prefs.lid_closed, preset, screen_off)?;
        if bat.on_battery {
            self.warned_on_battery = true;
            let msg = unplugged_warning();
            self.set_notice(msg.clone(), NoticeKind::Warning);
            self.balloons.push((msg, false));
        } else {
            self.warned_on_battery = false;
        }
        Ok(true)
    }

    fn begin(&mut self, ends: Option<Timestamp>, lid: bool, preset: Option<Duration>, screen_off: bool) -> Result<()> {
        let r = (|| -> Result<()> {
            self.exit_dark_mode()?;
            // The helper must be watching before anything changes.
            self.platform.ensure_watchdog()?;
            let state = self.session.start(ends, lid, self.platform.pid(), screen_off)?;
            let skipped = state.lock_screen_timeout_skipped;
            self.state = Some(state);
            self.active_preset = preset;
            self.platform.keep_awake(true);
            if skipped {
                self.set_notice(
                    "Windows didn't allow changing the lock-screen display timeout, so Lock PC may still enter standby on battery.".into(),
                    NoticeKind::Warning,
                );
            }
            Ok(())
        })();
        if r.is_err() {
            // Still set if the old settings could not be put back.
            self.state = self.session.load()?;
            if self.state.is_none() {
                self.active_preset = None;
                self.platform.keep_awake(false);
                self.platform.drop_watchdog();
            }
        }
        r
    }

    /// Puts everything back. `message` = (text, kind, also as a tray balloon).
    pub fn turn_off(&mut self, message: Option<(String, NoticeKind, bool)>) -> Result<()> {
        if self.state.is_none() {
            return Ok(());
        }
        let dark = self.exit_dark_mode();
        if let Err(e) = self.session.restore(None) {
            // If state.json was moved aside (corrupt), don't leave a phantom session behind.
            if self.session.load()?.is_none() {
                self.state = None;
                self.active_preset = None;
                self.platform.keep_awake(false);
            }
            return Err(e);
        }
        self.state = None;
        self.active_preset = None;
        self.warned_on_battery = false;
        self.platform.keep_awake(false);
        // Everything is back, so the crash-recovery helper has nothing left to do: end it now
        // instead of leaving it running until the app quits.
        self.platform.drop_watchdog();
        match message {
            Some((text, kind, balloon)) => {
                if balloon {
                    self.balloons.push((text.clone(), false));
                }
                self.set_notice(text, kind);
            }
            None => self.clear_notice(),
        }
        dark
    }

    pub fn lock_pc(&mut self) {
        self.try_(|c| {
            if c.state.is_none() {
                c.turn_on(c.last_duration())?;
            }
            if c.state.is_none() {
                return Ok(()); // battery too low
            }
            if !c.platform.lock_workstation() {
                c.set_notice("Windows would not lock. Press Win+L instead.".into(), NoticeKind::Warning);
            }
            Ok(())
        });
    }

    /// Screen goes dark after 1 minute without input, without locking (no password to get back).
    pub fn toggle_screen_off(&mut self) {
        self.try_(|c| {
            match c.state.clone() {
                None => {
                    c.clear_notice();
                    let last = c.last_duration();
                    let ends = last.length().map(|l| c.platform.now().add_ticks(l));
                    if !c.turn_on_until(ends, Some(last), true)? {
                        return Ok(());
                    }
                    if !c.platform.battery().on_battery {
                        c.set_notice(SCREEN_OFF_INFO.into(), NoticeKind::Info);
                    }
                }
                Some(s) if !s.screen_off => {
                    c.begin(s.ends_at, s.lid_closed, c.active_preset, true)?;
                    if c.platform.battery().on_battery {
                        c.set_notice(unplugged_warning(), NoticeKind::Warning);
                    } else {
                        c.set_notice(SCREEN_OFF_INFO.into(), NoticeKind::Info);
                    }
                }
                Some(s) => {
                    c.begin(s.ends_at, s.lid_closed, c.active_preset, false)?;
                    c.set_notice("Dark-screen mode turned off. Stay Awake is still on.".into(), NoticeKind::Info);
                }
            }
            Ok(())
        });
    }

    pub fn set_lid_closed(&mut self, lid: bool) {
        if lid == self.prefs.lid_closed {
            return;
        }
        self.try_(|c| {
            if let Some(s) = c.state.clone() {
                c.begin(s.ends_at, lid, c.active_preset, s.screen_off)?;
            }
            c.prefs.lid_closed = lid;
            c.prefs.save(&c.prefs_path)
        });
    }

    pub fn set_auto_update(&mut self, on: bool) {
        if on == self.prefs.auto_update {
            return;
        }
        self.try_(|c| {
            c.prefs.auto_update = on;
            c.prefs.save(&c.prefs_path)
        });
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub fn set_notice(&mut self, text: String, kind: NoticeKind) {
        self.notice = Some((text, kind));
    }

    /// Every 5 seconds while on, on power events, and when the countdown reaches 0.
    pub fn tick(&mut self) {
        let Some(state) = &self.state else { return };
        let ends_at = state.ends_at;
        self.try_(|c| {
            let bat = c.platform.battery();
            if ends_at.is_some_and(|end| c.platform.now() >= end) {
                c.turn_off(Some(("Time is up. Your PC sleeps as normal again.".into(), NoticeKind::Info, true)))
            } else if bat.too_low {
                c.turn_off(Some((
                    format!("Battery reached {BATTERY_CUT_OFF}%. Your PC sleeps as normal again."),
                    NoticeKind::Warning,
                    true,
                )))
            } else {
                if bat.on_battery && !c.warned_on_battery {
                    c.warned_on_battery = true;
                    let msg = format!(
                        "Unplugged: Stay Awake is running on battery. Plug in for long jobs (turns off at {BATTERY_CUT_OFF}%)."
                    );
                    c.set_notice(msg.clone(), NoticeKind::Warning);
                    c.balloons.push((msg, false));
                } else if !bat.on_battery {
                    c.warned_on_battery = false;
                }
                c.check_idle_dark_mode()
            }
        });
    }

    fn check_idle_dark_mode(&mut self) -> Result<()> {
        let Some(state) = &self.state else { return Ok(()) };
        if !(state.screen_off || self.is_locked) {
            if self.is_dark {
                self.exit_dark_mode()?;
            }
            return Ok(());
        }
        let Some((last_tick, idle_ms)) = self.platform.last_input() else { return Ok(()) };
        if !self.is_dark {
            if idle_ms >= IDLE_DARK_TIMEOUT_MS {
                self.dark_at_input_tick = last_tick;
                self.is_dark = true;
                self.session.dim_screen()?;
                if !self.is_locked {
                    self.platform.show_overlay();
                }
            }
        } else if last_tick != self.dark_at_input_tick {
            self.exit_dark_mode()?;
        }
        Ok(())
    }

    pub fn exit_dark_mode(&mut self) -> Result<()> {
        self.platform.hide_overlay();
        if !self.is_dark {
            return Ok(());
        }
        self.is_dark = false;
        self.session.restore_brightness()
    }

    /// The black overlay was closed by mouse or keyboard input.
    pub fn overlay_dismissed(&mut self) {
        self.try_(|c| c.exit_dark_mode());
    }

    pub fn session_locked(&mut self) {
        self.is_locked = true;
        self.platform.hide_overlay(); // can't draw over the lock screen; brightness 0 still applies
    }

    pub fn session_unlocked(&mut self) {
        self.is_locked = false;
        self.try_(|c| c.exit_dark_mode());
    }

    /// Start a check if one isn't running already.
    pub fn begin_check(&mut self) -> bool {
        if self.checking_update {
            return false;
        }
        self.checking_update = true;
        true
    }

    pub fn check_done(&mut self, manual: bool, result: std::result::Result<Option<Version>, String>) {
        self.checking_update = false;
        self.prefs.last_check = Some(self.platform.now());
        let _ = self.prefs.save(&self.prefs_path);
        match result {
            Ok(Some(v)) if crate::update::is_newer(v) => {
                self.available_update = Some(v);
                self.balloons.push((format!("Version {v} is available. Click here to install it."), true));
                if manual {
                    self.set_notice(format!("Version {v} is available to install."), NoticeKind::Info);
                }
            }
            Ok(_) => {
                if manual {
                    self.set_notice(
                        format!("You have the newest version (v{}).", crate::update::current()),
                        NoticeKind::Info,
                    );
                }
            }
            Err(_) => {
                if manual {
                    self.set_notice(
                        "Couldn't reach GitHub to check for updates. Check your internet connection.".into(),
                        NoticeKind::Warning,
                    );
                }
            }
        }
    }

    /// The version to download, if an install should start now.
    pub fn begin_install(&mut self) -> Option<Version> {
        let v = self.available_update?;
        if self.installing_update {
            return None;
        }
        self.installing_update = true;
        self.set_notice(format!("Downloading version {v}…"), NoticeKind::Info);
        Some(v)
    }

    pub fn download_done(&mut self, result: std::result::Result<PathBuf, String>) {
        let r = (|| -> std::result::Result<(), String> {
            let path = result?;
            self.turn_off(None).map_err(|e| e.to_string())?;
            if self.state.is_some() {
                return Ok(()); // settings couldn't be put back; don't close
            }
            crate::update::run_installer(&path)?;
            self.exit_requested = true;
            Ok(())
        })();
        if let Err(e) = r {
            self.set_notice(format!("Couldn't install the update: {e}"), NoticeKind::Error);
        }
        self.installing_update = false;
    }

    /// Turns off before quitting. False if the settings couldn't be put back (stay open).
    pub fn try_shutdown(&mut self) -> bool {
        if self.disposed {
            return true;
        }
        self.try_(|c| c.turn_off(None));
        if self.state.is_some() {
            return false;
        }
        self.disposed = true;
        let _ = self.exit_dark_mode();
        self.platform.drop_watchdog();
        true
    }
}

/// "1h 05m 09s left", "4m 09s left", "9s left".
pub fn format_left(ticks: i64) -> String {
    let total_secs = ticks / TICKS_PER_SECOND;
    if ticks >= TICKS_PER_HOUR {
        format!("{}h {:02}m {:02}s left", total_secs / 3600, total_secs % 3600 / 60, total_secs % 60)
    } else if ticks >= TICKS_PER_MINUTE {
        format!("{}m {:02}s left", total_secs / 60, total_secs % 60)
    } else {
        let ceil = (ticks + TICKS_PER_SECOND - 1) / TICKS_PER_SECOND;
        format!("{}s left", ceil.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::Fixture;
    use crate::session::SLEEP_ON_BATTERY;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeSys {
        battery: Cell<(bool, i32)>, // (on battery, percent)
        now: Cell<i64>,
        awake: Cell<bool>,
        overlay: Cell<bool>,
        idle: Cell<(u32, u32)>,
        watchdog_starts: Cell<u32>,
        watchdog_drops: Cell<u32>,
    }

    struct Sys(Rc<FakeSys>);

    impl Platform for Sys {
        fn battery(&self) -> BatteryStatus {
            let (on, pct) = self.0.battery.get();
            BatteryStatus::from_raw(if on { 0 } else { 1 }, 0, pct as u8)
        }
        fn now(&self) -> Timestamp {
            Timestamp(self.0.now.get())
        }
        fn keep_awake(&self, on: bool) {
            self.0.awake.set(on);
        }
        fn lock_workstation(&self) -> bool {
            true
        }
        fn last_input(&self) -> Option<(u32, u32)> {
            Some(self.0.idle.get())
        }
        fn ensure_watchdog(&mut self) -> Result<()> {
            self.0.watchdog_starts.set(self.0.watchdog_starts.get() + 1);
            Ok(())
        }
        fn drop_watchdog(&mut self) {
            self.0.watchdog_drops.set(self.0.watchdog_drops.get() + 1);
        }
        fn show_overlay(&self) {
            self.0.overlay.set(true);
        }
        fn hide_overlay(&self) {
            self.0.overlay.set(false);
        }
        fn pid(&self) -> i32 {
            7
        }
    }

    fn controller(f: &Fixture) -> (Controller, Rc<FakeSys>) {
        let sys = Rc::new(FakeSys::default());
        sys.battery.set((false, 100));
        sys.now.set(Timestamp::parse_iso("2026-12-14T00:00:00Z").unwrap().0);
        (Controller::new(f.another_session(), Box::new(Sys(sys.clone())), &f.folder), sys)
    }

    #[test]
    fn turns_on_for_a_preset_and_off_when_time_is_up() {
        let f = Fixture::new();
        let (mut c, sys) = controller(&f);
        assert!(c.turn_on(Duration::OneHour).unwrap());
        assert!(sys.awake.get());
        assert_eq!(sys.watchdog_starts.get(), 1);
        assert_eq!(f.now(SLEEP_ON_BATTERY), 0);
        assert_eq!(c.state.as_ref().unwrap().owner_pid, 7);
        assert_eq!(c.active_preset, Some(Duration::OneHour));
        sys.now.set(sys.now.get() + TICKS_PER_HOUR - TICKS_PER_SECOND);
        c.tick();
        assert!(c.is_active());
        sys.now.set(sys.now.get() + TICKS_PER_SECOND);
        c.tick();
        assert!(!c.is_active() && !sys.awake.get());
        assert!(f.all_back());
        assert_eq!(sys.watchdog_drops.get(), 1, "the helper ends once everything is back");
        assert_eq!(c.balloons.last().unwrap().0, "Time is up. Your PC sleeps as normal again.");
        // The preset is remembered in prefs.json, in the C# format.
        let prefs = std::fs::read_to_string(f.folder.join("prefs.json")).unwrap();
        assert!(prefs.contains("\"Last\":0"), "{prefs}");
    }

    #[test]
    fn battery_cut_off_turns_off_at_20_percent_and_refuses_to_start_below() {
        let f = Fixture::new();
        let (mut c, sys) = controller(&f);
        sys.battery.set((true, 50));
        assert!(c.turn_on(Duration::UntilOff).unwrap());
        assert_eq!(c.notice.as_ref().unwrap().1, NoticeKind::Warning); // unplugged warning
        sys.battery.set((true, 21));
        c.tick();
        assert!(c.is_active());
        sys.battery.set((true, 20));
        c.tick();
        assert!(!c.is_active());
        assert!(f.all_back());
        assert_eq!(c.notice.as_ref().unwrap().0, "Battery reached 20%. Your PC sleeps as normal again.");

        assert!(!c.turn_on(Duration::OneHour).unwrap());
        assert!(!c.is_active());
        assert!(f.all_back());
        // Plugged in at 20% is fine.
        sys.battery.set((false, 20));
        assert!(c.turn_on(Duration::OneHour).unwrap());
        c.tick();
        assert!(c.is_active());
        assert!(c.try_shutdown());
        assert!(f.all_back());
    }

    #[test]
    fn dark_screen_mode_dims_after_a_minute_idle_and_restores_on_input() {
        let f = Fixture::new();
        let (mut c, sys) = controller(&f);
        c.toggle_screen_off();
        assert!(c.screen_off());
        sys.idle.set((100, 59_000));
        c.tick();
        assert!(!sys.overlay.get());
        sys.idle.set((100, 60_000));
        c.tick();
        assert!(sys.overlay.get());
        assert_eq!(f.brightness.level.get(), Some(0));
        sys.idle.set((200, 10));
        c.tick();
        assert!(!sys.overlay.get());
        assert_eq!(f.brightness.level.get(), Some(75));
        // Dark again, then the app is closed: brightness and settings come back.
        sys.idle.set((200, 61_000));
        c.tick();
        assert_eq!(f.brightness.level.get(), Some(0));
        assert!(c.try_shutdown());
        assert_eq!(f.brightness.level.get(), Some(75));
        assert!(f.all_back());
    }

    #[test]
    fn a_crashed_session_is_restored_on_start() {
        let f = Fixture::new();
        f.session.start(None, true, 99, false).unwrap();
        let (mut c, _) = controller(&f);
        c.initialize(None);
        assert!(f.all_back());
        assert!(c.notice.as_ref().unwrap().0.starts_with("Stay Awake closed unexpectedly"));
    }

    #[test]
    fn lid_option_restarts_the_session_with_the_lid_setting() {
        let f = Fixture::new();
        let (mut c, _) = controller(&f);
        c.turn_on(Duration::TwoHours).unwrap();
        assert_eq!(f.now(crate::session::LID_ON_BATTERY), 1);
        c.set_lid_closed(true);
        assert_eq!(f.now(crate::session::LID_ON_BATTERY), 0);
        assert!(c.lid_closed());
        c.turn_off(None).unwrap();
        assert!(f.all_back());
    }

    #[test]
    fn parses_start_values() {
        assert_eq!(parse_start_arg("30m"), StartArg::Preset(Duration::ThirtyMinutes));
        assert_eq!(parse_start_arg("ALWAYS"), StartArg::Preset(Duration::UntilOff));
        assert_eq!(parse_start_arg("90"), StartArg::Minutes(90));
        assert_eq!(parse_start_arg("10080"), StartArg::Minutes(10_080));
        assert_eq!(parse_start_arg("10081"), StartArg::Bad("10081".into()));
        assert_eq!(parse_start_arg("0"), StartArg::Bad("0".into()));
        assert_eq!(parse_start_arg("soon"), StartArg::Bad("soon".into()));
    }

    #[test]
    fn duration_numbers_match_the_csharp_enum() {
        assert_eq!(Duration::OneHour as i64, 0);
        assert_eq!(Duration::FourHours as i64, 1);
        assert_eq!(Duration::UntilOff as i64, 2);
        assert_eq!(
            Duration::ALL,
            [Duration::ThirtyMinutes, Duration::OneHour, Duration::TwoHours, Duration::FourHours, Duration::UntilOff]
        );
        for d in Duration::ALL {
            assert_eq!(Duration::from_number(d as i64), Some(d));
        }
    }

    #[test]
    fn reads_csharp_prefs_and_defaults() {
        let p: Prefs = serde_json::from_str(
            r#"{"LidClosed":true,"Last":3,"AutoUpdate":false,"LastCheck":"2026-12-14T16:30:00.1234567+11:00"}"#,
        )
        .unwrap();
        assert!(p.lid_closed && !p.auto_update);
        assert_eq!(p.last_duration(), Duration::ThirtyMinutes);
        assert!(p.last_check.is_some());
        let d: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(d, Prefs::default());
        assert_eq!(d.last_duration(), Duration::FourHours);
        assert_eq!(
            serde_json::to_string(&Prefs::default()).unwrap(),
            r#"{"LidClosed":false,"Last":1,"AutoUpdate":true,"LastCheck":null}"#
        );
    }

    #[test]
    fn formats_time_left_like_the_csharp_version() {
        assert_eq!(format_left(TICKS_PER_HOUR + 5 * TICKS_PER_MINUTE + 9 * TICKS_PER_SECOND), "1h 05m 09s left");
        assert_eq!(format_left(4 * TICKS_PER_MINUTE + 9 * TICKS_PER_SECOND + 5), "4m 09s left");
        assert_eq!(format_left(9 * TICKS_PER_SECOND + 1), "10s left");
        assert_eq!(format_left(1), "1s left");
    }
}

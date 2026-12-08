using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Windows.Threading;
using Microsoft.Win32;
using Forms = System.Windows.Forms;

namespace StayAwake;

internal enum NoticeKind { None, Info, Warning, Error }

internal readonly record struct BatteryStatus(bool HasBattery, bool OnBattery, int? Percent, bool TooLow);

internal sealed class StayAwakeController
{
    sealed record Prefs(
        bool LidClosed = false,
        Duration Last = Duration.FourHours,
        bool AutoUpdate = true,
        DateTimeOffset? LastCheck = null);

    const uint IdleDarkTimeoutMs = 60_000;

    readonly Session session;
    readonly Dispatcher dispatcher;
    readonly DispatcherTimer timer;
    readonly DarkOverlay overlay = new();
    readonly string prefsPath = Path.Combine(Program.Folder, "prefs.json");
    Prefs prefs;
    Process? watchdog;
    bool isLocked;
    bool isDark;
    bool warnedOnBattery;
    uint darkAtInputTick;
    bool disposed;

    public SessionState? State { get; private set; }
    public Duration? ActivePreset { get; private set; }
    public bool IsActive => State is not null;
    public bool LidClosed => prefs.LidClosed;
    public Duration LastDuration => prefs.Last;
    public bool AutoUpdate => prefs.AutoUpdate;
    public Version? AvailableUpdate { get; private set; }
    public bool CheckingUpdate { get; private set; }
    public bool InstallingUpdate { get; private set; }
    public string? NoticeText { get; private set; }
    public NoticeKind NoticeKind { get; private set; }

    public event Action? StateChanged;
    public event Action<string, bool>? NotifyTray;
    public event Action? ExitRequested;

    public StayAwakeController(Session session, Dispatcher dispatcher)
    {
        this.session = session;
        this.dispatcher = dispatcher;
        prefs = LoadPrefs();

        timer = new DispatcherTimer(DispatcherPriority.Normal, dispatcher) { Interval = TimeSpan.FromSeconds(5) };
        timer.Tick += (_, _) => Tick();

        overlay.Dismissed += () => ExitDarkMode();

        SystemEvents.PowerModeChanged += OnPowerModeChanged;
        SystemEvents.SessionSwitch += OnSessionSwitch;
    }

    public void Initialize(string? startArg)
    {
        Try(() =>
        {
            if (session.Restore())
                SetNotice("Stay Awake closed unexpectedly last time. Your old sleep settings are back.", NoticeKind.Info);
        });

        NotifyStateChanged();

        var cleanup = new DispatcherTimer(DispatcherPriority.Background, dispatcher) { Interval = TimeSpan.FromSeconds(5) };
        cleanup.Tick += (_, _) =>
        {
            cleanup.Stop();
            _ = Task.Run(Updater.CleanUp);
            if (prefs.AutoUpdate && (prefs.LastCheck is not { } last || DateTimeOffset.Now - last > TimeSpan.FromHours(20)))
                _ = CheckForUpdateAsync(manual: false);
        };
        cleanup.Start();

        if (startArg is not null) ApplyStartArg(startArg);
    }

    public void ApplyStartArg(string startArg)
    {
        if (Durations.Parse(startArg) is { } duration)
            Try(() => TurnOn(duration));
        else if (int.TryParse(startArg, out var minutes) && minutes is >= 1 and <= 10_080)
            Try(() => TurnOnCustom(TimeSpan.FromMinutes(minutes)));
        else
            SetNotice($"Unrecognized --start duration \"{startArg}\". Use 30m, 1h, 2h, 4h, always, or 1–10080 minutes.", NoticeKind.Warning);
    }

    public string StatusSummary() => State switch
    {
        null => "Off: PC sleeps as normal",
        { EndsAt: { } end } => $"Staying awake until {end.LocalDateTime:t}",
        _ => "Staying awake until you turn it off"
    };

    public string RemainingText()
    {
        if (State is null) return "Your Windows sleep settings are untouched.";
        if (State.EndsAt is not { } end) return "Active until you turn it off.";

        var left = end - DateTimeOffset.Now;
        if (left <= TimeSpan.Zero) return "Finishing up…";

        string span;
        if (left.TotalHours >= 1)
            span = $"{(int)left.TotalHours}h {left.Minutes:00}m {left.Seconds:00}s left";
        else if (left.TotalMinutes >= 1)
            span = $"{left.Minutes}m {left.Seconds:00}s left";
        else
            span = $"{Math.Max(1, (int)Math.Ceiling(left.TotalSeconds))}s left";

        var endLocal = end.LocalDateTime;
        var untilText = endLocal.Date == DateTime.Now.Date ? $"{endLocal:t}" : $"{endLocal:ddd t}";
        return $"Until {untilText}  ·  {span}";
    }

    public bool TurnOn(Duration duration)
    {
        ClearNotice();
        if (!TurnOnUntil(Durations.EndsAt(duration), duration, State?.ScreenOff == true)) return false;
        SavePrefs(prefs with { Last = duration });
        NotifyStateChanged();
        return true;
    }

    public bool TurnOnCustom(TimeSpan length)
    {
        if (length <= TimeSpan.Zero)
        {
            SetNotice("Enter a duration greater than 0 minutes.", NoticeKind.Warning);
            return false;
        }
        ClearNotice();
        return TurnOnUntil(DateTimeOffset.Now.Add(length), preset: null, State?.ScreenOff == true);
    }

    bool TurnOnUntil(DateTimeOffset? endsAt, Duration? preset, bool screenOff = false)
    {
        var bat = GetBatteryStatus();
        if (bat.TooLow)
        {
            var msg = $"Not turned on: battery is at {BatteryRule.CutOff}% or less. Plug in first.";
            SetNotice(msg, NoticeKind.Warning);
            NotifyTray?.Invoke(msg, false);
            return false;
        }
        Begin(endsAt, prefs.LidClosed, preset, screenOff);
        if (bat.OnBattery)
        {
            warnedOnBattery = true;
            var msg = $"You're unplugged (on battery). Plug in for long jobs — Stay Awake will turn off at {BatteryRule.CutOff}%.";
            SetNotice(msg, NoticeKind.Warning);
            NotifyTray?.Invoke(msg, false);
        }
        else
        {
            warnedOnBattery = false;
        }
        return true;
    }

    void Begin(DateTimeOffset? endsAt, bool lid, Duration? preset, bool screenOff = false)
    {
        ExitDarkMode();
        try
        {
            if (watchdog is null or { HasExited: true })
            {
                watchdog?.Dispose();
                watchdog = Program.StartWatchdog();
            }
            State = session.Start(endsAt, lid, Environment.ProcessId, screenOff);
            ActivePreset = preset;
            SetThreadExecutionState(EsContinuous | EsSystemRequired | EsDisplayRequired);
            if (State.LockScreenTimeoutSkipped)
                SetNotice("Windows didn't allow changing the lock-screen display timeout, so Lock PC may still enter standby on battery.", NoticeKind.Warning);
        }
        catch
        {
            State = session.Load(); // still set if the old settings could not be put back
            if (State is null)
            {
                ActivePreset = null;
                SetThreadExecutionState(EsContinuous);
            }
            throw;
        }
        finally
        {
            timer.IsEnabled = State is not null;
            NotifyStateChanged();
        }
    }

    public void TurnOff(string? message = null, NoticeKind kind = NoticeKind.Info, bool notifyTray = false)
    {
        if (State is null) return;
        ExitDarkMode();
        try
        {
            session.Restore();
        }
        catch
        {
            // If state.json was moved aside (e.g. corrupt), don't leave a phantom active session behind.
            if (session.Load() is null)
            {
                State = null;
                ActivePreset = null;
                SetThreadExecutionState(EsContinuous);
                timer.IsEnabled = false;
                NotifyStateChanged();
            }
            throw;
        }
        State = null;
        ActivePreset = null;
        warnedOnBattery = false;
        SetThreadExecutionState(EsContinuous);
        timer.IsEnabled = false;
        if (message is not null)
        {
            SetNotice(message, kind);
            if (notifyTray) NotifyTray?.Invoke(message, false);
        }
        else
        {
            ClearNotice();
        }
        NotifyStateChanged();
    }

    public void LockPc()
    {
        Try(() =>
        {
            if (State is null) TurnOn(prefs.Last);
            if (State is null) return; // battery too low
            if (!LockWorkStation())
                SetNotice("Windows would not lock. Press Win+L instead.", NoticeKind.Warning);
        });
    }

    /// <summary>
    /// Makes the screen go dark after 1 minute without input, without locking, so no password is needed to get back in.
    /// Keeps Windows from turning the display off (which enters Modern Standby on battery), dims panel brightness to 0,
    /// and shows a black overlay that closes on any mouse move or key press.
    /// </summary>
    public void ScreenOff()
    {
        Try(() =>
        {
            if (State is null)
            {
                ClearNotice();
                if (!TurnOnUntil(Durations.EndsAt(prefs.Last), prefs.Last, screenOff: true)) return;
                if (!GetBatteryStatus().OnBattery)
                    SetNotice("Your screen goes dark after 1 minute without use. Move the mouse or press a key to bring it back, no password needed.", NoticeKind.Info);
            }
            else if (!State.ScreenOff)
            {
                Begin(State.EndsAt, State.LidClosed, ActivePreset, screenOff: true);
                if (GetBatteryStatus().OnBattery)
                    SetNotice($"You're unplugged (on battery). Plug in for long jobs — Stay Awake will turn off at {BatteryRule.CutOff}%.", NoticeKind.Warning);
                else
                    SetNotice("Your screen goes dark after 1 minute without use. Move the mouse or press a key to bring it back, no password needed.", NoticeKind.Info);
            }
            else
            {
                Begin(State.EndsAt, State.LidClosed, ActivePreset, screenOff: false);
                SetNotice("Dark-screen mode turned off. Stay Awake is still on.", NoticeKind.Info);
            }
        });
    }

    public void SetLidClosed(bool lid)
    {
        if (lid == prefs.LidClosed) return;
        Try(() =>
        {
            if (State is not null) Begin(State.EndsAt, lid, ActivePreset, State.ScreenOff);
            SavePrefs(prefs with { LidClosed = lid });
            NotifyStateChanged();
        });
    }

    public void SetAutoUpdate(bool enabled)
    {
        if (enabled == prefs.AutoUpdate) return;
        Try(() =>
        {
            SavePrefs(prefs with { AutoUpdate = enabled });
            NotifyStateChanged();
        });
    }

    public void ClearNotice()
    {
        if (NoticeKind == NoticeKind.None && NoticeText is null) return;
        NoticeText = null;
        NoticeKind = NoticeKind.None;
        NotifyStateChanged();
    }

    public void ShowWarning(string text) => SetNotice(text, NoticeKind.Warning);

    void SetNotice(string text, NoticeKind kind)
    {
        NoticeText = text;
        NoticeKind = kind;
        NotifyStateChanged();
    }

    public void Tick()
    {
        if (State is null)
        {
            NotifyStateChanged();
            return;
        }
        Try(() =>
        {
            var bat = GetBatteryStatus();
            if (State.EndsAt is { } end && DateTimeOffset.Now >= end)
                TurnOff("Time is up. Your PC sleeps as normal again.", NoticeKind.Info, notifyTray: true);
            else if (bat.TooLow)
                TurnOff($"Battery reached {BatteryRule.CutOff}%. Your PC sleeps as normal again.", NoticeKind.Warning, notifyTray: true);
            else
            {
                if (bat.OnBattery && !warnedOnBattery)
                {
                    warnedOnBattery = true;
                    var msg = $"Unplugged: Stay Awake is running on battery. Plug in for long jobs (turns off at {BatteryRule.CutOff}%).";
                    SetNotice(msg, NoticeKind.Warning);
                    NotifyTray?.Invoke(msg, false);
                }
                else if (!bat.OnBattery)
                {
                    warnedOnBattery = false;
                }
                CheckIdleDarkMode();
                NotifyStateChanged();
            }
        });
    }

    void CheckIdleDarkMode()
    {
        if (State is null) return;
        bool shouldDarkenWhenIdle = State.ScreenOff || isLocked;
        if (!shouldDarkenWhenIdle)
        {
            if (isDark) ExitDarkMode();
            return;
        }

        if (!TryGetLastInput(out var lastInputTick, out var idleMs)) return;

        if (!isDark)
        {
            if (idleMs >= IdleDarkTimeoutMs)
                EnterDarkMode(lastInputTick, showOverlay: !isLocked);
        }
        else if (lastInputTick != darkAtInputTick)
        {
            ExitDarkMode();
        }
    }

    void EnterDarkMode(uint inputTick, bool showOverlay)
    {
        darkAtInputTick = inputTick;
        isDark = true;
        session.DimScreen();
        if (showOverlay) overlay.Show();
    }

    void ExitDarkMode()
    {
        overlay.Hide();
        if (!isDark) return;
        isDark = false;
        session.RestoreBrightness();
    }

    static bool TryGetLastInput(out uint lastInputTick, out uint idleMs)
    {
        var info = new LASTINPUTINFO { cbSize = (uint)Marshal.SizeOf<LASTINPUTINFO>() };
        if (!GetLastInputInfo(ref info))
        {
            lastInputTick = 0;
            idleMs = 0;
            return false;
        }
        lastInputTick = info.dwTime;
        idleMs = unchecked((uint)Environment.TickCount - info.dwTime);
        return true;
    }

    public static BatteryStatus GetBatteryStatus()
    {
        var power = Forms.SystemInformation.PowerStatus;
        bool hasBattery = (power.BatteryChargeStatus & Forms.BatteryChargeStatus.NoSystemBattery) == 0
                          && power.BatteryChargeStatus != Forms.BatteryChargeStatus.Unknown;
        bool onBattery = power.PowerLineStatus == Forms.PowerLineStatus.Offline;
        int? percent = hasBattery && power.BatteryLifePercent is >= 0 and <= 1
            ? (int)Math.Round(power.BatteryLifePercent * 100)
            : null;
        return new BatteryStatus(hasBattery, onBattery, percent, BatteryRule.TooLow(onBattery, percent));
    }

    public async Task CheckForUpdateAsync(bool manual)
    {
        if (CheckingUpdate) return;
        CheckingUpdate = true;
        NotifyStateChanged();
        try
        {
            var latest = await Task.Run(Updater.LatestAsync);
            try { SavePrefs(prefs with { LastCheck = DateTimeOffset.Now }); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
            if (latest is not null && Updater.IsNewer(latest))
            {
                AvailableUpdate = latest;
                NotifyTray?.Invoke($"Version {latest} is available. Click here to install it.", true);
                if (manual) SetNotice($"Version {latest} is available to install.", NoticeKind.Info);
            }
            else if (manual)
            {
                SetNotice($"You have the newest version (v{Updater.Current}).", NoticeKind.Info);
            }
        }
        catch (Exception e) when (e is HttpRequestException or TaskCanceledException or IOException)
        {
            if (manual)
                SetNotice("Couldn't reach GitHub to check for updates. Check your internet connection.", NoticeKind.Warning);
        }
        finally
        {
            CheckingUpdate = false;
            NotifyStateChanged();
        }
    }

    public async Task InstallUpdateAsync()
    {
        if (AvailableUpdate is not { } version || InstallingUpdate) return;
        InstallingUpdate = true;
        SetNotice($"Downloading version {version}…", NoticeKind.Info);
        try
        {
            var installer = await Task.Run(() => Updater.DownloadAsync(version));
            TurnOff();
            if (State is not null) return; // settings couldn't be put back; don't close
            Updater.RunInstaller(installer);
            ExitRequested?.Invoke();
        }
        catch (Exception e)
        {
            SetNotice("Couldn't install the update: " + e.Message, NoticeKind.Error);
        }
        finally
        {
            InstallingUpdate = false;
            NotifyStateChanged();
        }
    }

    public bool TryShutdown()
    {
        if (disposed) return true;
        Try(() => TurnOff());
        if (State is not null) return false; // restore failed, stay open so it can be retried
        disposed = true;
        ExitDarkMode();
        timer.Stop();
        watchdog?.Dispose();
        watchdog = null;
        SystemEvents.PowerModeChanged -= OnPowerModeChanged;
        SystemEvents.SessionSwitch -= OnSessionSwitch;
        return true;
    }

    public void Try(Action action)
    {
        try { action(); }
        catch (Exception e) { SetNotice("Something went wrong: " + e.Message, NoticeKind.Error); }
    }

    void OnPowerModeChanged(object? sender, PowerModeChangedEventArgs e)
    {
        if (!disposed) dispatcher.BeginInvoke(Tick);
    }

    void OnSessionSwitch(object? sender, SessionSwitchEventArgs e)
    {
        if (disposed) return;
        dispatcher.BeginInvoke(() =>
        {
            if (disposed) return;
            if (e.Reason == SessionSwitchReason.SessionLock)
            {
                isLocked = true;
                overlay.Hide(); // can't draw over the lock screen; brightness 0 still applies
            }
            else if (e.Reason == SessionSwitchReason.SessionUnlock)
            {
                isLocked = false;
                ExitDarkMode();
            }
        });
    }

    void NotifyStateChanged() => StateChanged?.Invoke();

    Prefs LoadPrefs()
    {
        try { return JsonSerializer.Deserialize<Prefs>(File.ReadAllText(prefsPath)) ?? new(); }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { return new(); }
    }

    void SavePrefs(Prefs value)
    {
        prefs = value;
        Directory.CreateDirectory(Program.Folder);
        var temp = prefsPath + ".tmp";
        using (var file = File.Create(temp))
        {
            JsonSerializer.Serialize(file, value);
            file.Flush(flushToDisk: true);
        }
        File.Move(temp, prefsPath, overwrite: true);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }

    const uint EsContinuous = 0x80000000, EsSystemRequired = 0x00000001, EsDisplayRequired = 0x00000002;
    [DllImport("kernel32.dll")] static extern uint SetThreadExecutionState(uint flags);
    [DllImport("user32.dll", SetLastError = true)] static extern bool LockWorkStation();
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO plii);
}

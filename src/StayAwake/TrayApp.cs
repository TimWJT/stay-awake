using System.Diagnostics;
using System.Drawing.Drawing2D;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using Microsoft.Win32;

namespace StayAwake;

sealed class TrayApp : ApplicationContext
{
    sealed record Prefs(bool LidClosed = false, Duration Last = Duration.FourHours, bool AutoUpdate = true, DateTimeOffset? LastCheck = null);

    readonly Session session;
    readonly NotifyIcon tray;
    readonly ContextMenuStrip menu = new() { ShowImageMargin = false, ShowCheckMargin = true };
    readonly System.Windows.Forms.Timer timer = new() { Interval = 15_000 };
    readonly System.Windows.Forms.Timer closeTimer = new() { Interval = 10_000 }; // time to read the message
    readonly Icon onIcon = DrawIcon(true), offIcon = DrawIcon(false);
    readonly string prefsPath = Path.Combine(Program.Folder, "prefs.json");
    Prefs prefs;
    SessionState? state;
    Process? watchdog;
    Version? update;           // a newer release, once a check has found one
    bool updateBalloon;        // the balloon showing now is about that update
    bool installing;
    readonly EventWaitHandle quitEvent = new(false, EventResetMode.AutoReset, Program.QuitEvent);
    readonly RegisteredWaitHandle quitWait;

    public TrayApp(Session session, string? start)
    {
        this.session = session;
        prefs = LoadPrefs();
        menu.Font = new Font("Segoe UI", 10f);
        menu.Opening += (_, e) => { BuildMenu(); e.Cancel = false; };
        BuildMenu();
        tray = new NotifyIcon { ContextMenuStrip = menu, Icon = offIcon, Visible = true };
        tray.MouseUp += (_, e) => { if (e.Button == MouseButtons.Left) ShowMenu(); };
        tray.BalloonTipClicked += (_, _) => { if (updateBalloon) Try(InstallUpdate); };
        tray.BalloonTipClosed += (_, _) => updateBalloon = false;

        // The installer and uninstaller ask a running copy to close through this event.
        var ui = SynchronizationContext.Current!;
        quitWait = ThreadPool.RegisterWaitForSingleObject(quitEvent, (_, _) => ui.Post(_ => ExitThread(), null), null, -1, false);

        timer.Tick += (_, _) => Tick();
        closeTimer.Tick += (_, _) => { closeTimer.Stop(); if (state is null) ExitThread(); };
        SystemEvents.PowerModeChanged += OnPowerModeChanged;
        SystemEvents.SessionEnding += OnSessionEnding;

        Try(() =>
        {
            if (session.Restore()) Say("Stay Awake closed unexpectedly last time. Your old sleep settings are back.");
        });
        Refresh();
        if (prefs.AutoUpdate && (prefs.LastCheck is not { } last || DateTimeOffset.Now - last > TimeSpan.FromHours(20)))
        {
            // A few seconds after opening, so it never gets in the way of turning on.
            var later = new System.Windows.Forms.Timer { Interval = 5_000 };
            later.Tick += (_, _) => { later.Dispose(); Updater.CleanUp(); _ = CheckForUpdate(manual: false); };
            later.Start();
        }
        if (start is null)
        {
            // Windows often hides new tray icons under the ^ arrow, so say where it went.
            Say("Click the moon icon by the clock (or under ^) to choose how long to stay awake.");
            return;
        }
        if (Durations.Parse(start) is { } duration) Try(() => TurnOn(duration));
        else if (int.TryParse(start, out var minutes) && minutes > 0)
            Try(() => TurnOnUntil(DateTimeOffset.Now.AddMinutes(minutes)));
    }

    void BuildMenu()
    {
        menu.Items.Clear();
        menu.Items.Add(new ToolStripMenuItem(Status()) { Enabled = false, Font = new Font(menu.Font, FontStyle.Bold) });
        menu.Items.Add(new ToolStripSeparator());
        foreach (var d in Enum.GetValues<Duration>())
            Add($"Stay awake {Durations.Label(d)}", () => TurnOn(d));
        menu.Items.Add(new ToolStripSeparator());
        Add(state is null ? $"Lock PC and stay awake {Durations.Label(prefs.Last)}" : "Lock PC (already staying awake)", LockPc);
        menu.Items.Add(new ToolStripSeparator());
        Add("Stay awake with the lid closed (never in a bag)", ToggleLid).Checked = prefs.LidClosed;
        menu.Items.Add(new ToolStripSeparator());
        if (update is not null) Add($"Install update (version {update})", InstallUpdate).Font = new Font(menu.Font, FontStyle.Bold);
        Add("Check for updates now", () => _ = CheckForUpdate(manual: true));
        Add("Check for updates automatically", () => SavePrefs(prefs with { AutoUpdate = !prefs.AutoUpdate })).Checked = prefs.AutoUpdate;
        menu.Items.Add(new ToolStripSeparator());
        Add(state is null ? "Close this app" : "Turn off (sleep as normal)", ExitThread);
    }

    ToolStripMenuItem Add(string text, Action action)
    {
        var item = new ToolStripMenuItem(text) { Padding = new Padding(0, 3, 0, 3) };
        item.Click += (_, _) => Try(action);
        menu.Items.Add(item);
        return item;
    }

    string Status() => state switch
    {
        null => "Off: PC sleeps as normal",
        { EndsAt: { } end } => $"Staying awake until {end.LocalDateTime:t}",
        _ => "Staying awake until you turn it off"
    };

    void TurnOn(Duration duration)
    {
        if (TurnOnUntil(Durations.EndsAt(duration))) SavePrefs(prefs with { Last = duration });
    }

    bool TurnOnUntil(DateTimeOffset? endsAt)
    {
        if (BatteryTooLow())
        {
            Say($"Not turned on: battery is at {BatteryRule.CutOff}% or less. Plug in first.");
            return false;
        }
        Begin(endsAt, prefs.LidClosed);
        return true;
    }

    void Begin(DateTimeOffset? endsAt, bool lid)
    {
        try
        {
            if (watchdog is null or { HasExited: true }) watchdog = Program.StartWatchdog();
            closeTimer.Stop();
            state = session.Start(endsAt, lid, Environment.ProcessId);
            SetThreadExecutionState(EsContinuous | EsSystemRequired);
        }
        catch
        {
            state = session.Load(); // still set if the old settings could not be put back
            throw;
        }
        finally
        {
            Refresh();
        }
    }

    /// <summary>Turns off. With a message, also shows it and then closes the app so nothing is left running.</summary>
    void TurnOff(string? message)
    {
        if (state is null) return;
        session.Restore();
        state = null;
        SetThreadExecutionState(EsContinuous);
        Refresh();
        if (message is null) return;
        Say(message);
        closeTimer.Start();
    }

    void LockPc()
    {
        if (state is null) TurnOn(prefs.Last);
        if (state is null) return; // battery too low
        if (!LockWorkStation()) Say("Windows would not lock. Press Win+L instead.");
    }

    void ToggleLid()
    {
        var lid = !prefs.LidClosed;
        if (state is not null) Begin(state.EndsAt, lid);
        SavePrefs(prefs with { LidClosed = lid });
    }

    void Tick()
    {
        if (state is null) return;
        Try(() =>
        {
            if (state.EndsAt is { } end && DateTimeOffset.Now >= end)
                TurnOff("Time is up. Your PC sleeps as normal again.");
            else if (BatteryTooLow())
                TurnOff($"Battery reached {BatteryRule.CutOff}%. Your PC sleeps as normal again.");
        });
    }

    static bool BatteryTooLow()
    {
        var power = SystemInformation.PowerStatus;
        int? percent = power.BatteryLifePercent is >= 0 and <= 1 ? (int)Math.Round(power.BatteryLifePercent * 100) : null;
        return BatteryRule.TooLow(power.PowerLineStatus == PowerLineStatus.Offline, percent);
    }

    void OnPowerModeChanged(object? sender, PowerModeChangedEventArgs e) => Tick();
    void OnSessionEnding(object? sender, SessionEndingEventArgs e) => Try(() => TurnOff(null));

    void Refresh()
    {
        tray.Icon = state is null ? offIcon : onIcon;
        tray.Text = "Stay Awake\n" + Status();
        timer.Enabled = state is not null;
    }

    void Say(string text, bool aboutUpdate = false)
    {
        updateBalloon = aboutUpdate;
        tray.ShowBalloonTip(5000, "Stay Awake", text, ToolTipIcon.None);
    }

    async Task CheckForUpdate(bool manual)
    {
        try
        {
            var latest = await Task.Run(Updater.LatestAsync);
            SavePrefs(prefs with { LastCheck = DateTimeOffset.Now });
            if (latest is not null && Updater.IsNewer(latest))
            {
                update = latest;
                Say($"Version {latest} is available. Click here to install it.", aboutUpdate: true);
            }
            else if (manual) Say($"You have the newest version ({Updater.Current}).");
        }
        catch (Exception e) when (e is HttpRequestException or TaskCanceledException or IOException)
        {
            // Automatic checks stay quiet when offline.
            if (manual) Say("Couldn't reach GitHub to check for updates. Check your internet connection.");
        }
    }

    async void InstallUpdate()
    {
        if (update is not { } version || installing) return;
        installing = true;
        try
        {
            Say($"Downloading version {version}...");
            var installer = await Task.Run(() => Updater.DownloadAsync(version));
            TurnOff(null);
            if (state is not null) return; // settings couldn't be put back; don't close
            Updater.RunInstaller(installer);
            ExitThread();
        }
        catch (Exception e)
        {
            Say("Couldn't install the update: " + e.Message);
        }
        finally
        {
            installing = false;
        }
    }

    void Try(Action action)
    {
        try { action(); }
        catch (Exception e) { Say("Something went wrong: " + e.Message); }
    }

    // Opens the same menu as a right-click; NotifyIcon has no public way to do this.
    void ShowMenu() => typeof(NotifyIcon)
        .GetMethod("ShowContextMenu", BindingFlags.Instance | BindingFlags.NonPublic)?.Invoke(tray, null);

    Prefs LoadPrefs()
    {
        try { return JsonSerializer.Deserialize<Prefs>(File.ReadAllText(prefsPath)) ?? new(); }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { return new(); }
    }

    void SavePrefs(Prefs value)
    {
        prefs = value;
        Directory.CreateDirectory(Program.Folder);
        File.WriteAllText(prefsPath, JsonSerializer.Serialize(value));
    }

    protected override void ExitThreadCore()
    {
        Try(() => TurnOff(null));
        if (state is not null) return; // restore failed, stay open so it can be retried
        SystemEvents.PowerModeChanged -= OnPowerModeChanged;
        SystemEvents.SessionEnding -= OnSessionEnding;
        quitWait.Unregister(null);
        quitEvent.Dispose();
        tray.Visible = false;
        tray.Dispose();
        base.ExitThreadCore();
    }

    /// <summary>Amber sun when on, grey moon when off.</summary>
    static Icon DrawIcon(bool on)
    {
        using var bitmap = new Bitmap(32, 32);
        using (var g = Graphics.FromImage(bitmap))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            if (on)
            {
                using var amber = new SolidBrush(Color.FromArgb(255, 176, 32));
                using var ray = new Pen(amber, 3) { StartCap = LineCap.Round, EndCap = LineCap.Round };
                g.FillEllipse(amber, 9, 9, 14, 14);
                for (var i = 0; i < 8; i++)
                {
                    var (sin, cos) = MathF.SinCos(i * MathF.PI / 4);
                    g.DrawLine(ray, 16 + cos * 11, 16 + sin * 11, 16 + cos * 14, 16 + sin * 14);
                }
            }
            else
            {
                using var moon = new GraphicsPath();
                using var bite = new GraphicsPath();
                moon.AddEllipse(4, 4, 24, 24);
                bite.AddEllipse(12, 1, 22, 22);
                using var region = new Region(moon);
                region.Exclude(bite);
                using var grey = new SolidBrush(Color.FromArgb(150, 156, 168));
                g.FillRegion(grey, region);
            }
        }
        return Icon.FromHandle(bitmap.GetHicon());
    }

    const uint EsContinuous = 0x80000000, EsSystemRequired = 0x00000001;
    [DllImport("kernel32.dll")] static extern uint SetThreadExecutionState(uint flags);
    [DllImport("user32.dll", SetLastError = true)] static extern bool LockWorkStation();
}

using System.Diagnostics;
using System.IO;

namespace StayAwake;

static class Program
{
    internal static readonly string Folder =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "StayAwake");

    // The installer waits for both mutexes to be gone before replacing the exe.
    internal const string AppMutex = @"Local\StayAwake.App", WatchdogMutex = @"Local\StayAwake.Watchdog";
    internal const string QuitEvent = @"Local\StayAwake.Quit";
    internal const string ShowEvent = @"Local\StayAwake.Show";

    [STAThread]
    static int Main(string[] args)
    {
        var session = new Session(new WindowsPowerPlan(), Folder, new WmiBrightness());
        if (args is ["--watch", var pidText])
            return int.TryParse(pidText, out var pid) && pid > 0 ? Watch(session, pid) : 1;
        if (args is ["--quit"]) return Quit(session);

        using var single = new Mutex(true, AppMutex, out var first);
        using var showEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ShowEvent);
        if (!first)
        {
            showEvent.Set();
            return 0;
        }

        using var quitEvent = new EventWaitHandle(false, EventResetMode.AutoReset, QuitEvent);

        string? start = null;
        bool startHidden = false;
        for (int i = 0; i < args.Length; i++)
        {
            if (args[i].Equals("--start", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length)
                start = args[++i];
            else if (args[i].Equals("--tray", StringComparison.OrdinalIgnoreCase))
                startHidden = true;
        }

        var app = new App(session, start, startHidden, quitEvent, showEvent);
        app.Run();
        GC.KeepAlive(single);
        return 0;
    }

    /// <summary>Waits for the main app to end. If it crashed or was killed, puts the old settings back.</summary>
    static int Watch(Session session, int pid)
    {
        using var alive = new Mutex(true, WatchdogMutex);
        try
        {
            using var main = Process.GetProcessById(pid);
            main.WaitForExit();
        }
        catch (Exception e) when (e is ArgumentException or InvalidOperationException) { }
        try { session.Restore(onlyPid: pid); }
        catch { return 1; }
        return 0;
    }

    /// <summary>Used by the installer and uninstaller: asks a running copy to turn off and close, then waits for it.</summary>
    static int Quit(Session session)
    {
        if (EventWaitHandle.TryOpenExisting(QuitEvent, out var quit))
            using (quit) quit.Set();
        var deadline = DateTime.UtcNow.AddSeconds(15);
        while (DateTime.UtcNow < deadline && (IsHeld(AppMutex) || IsHeld(WatchdogMutex))) Thread.Sleep(200);
        try { session.Restore(); }
        catch (Exception e) when (e is IOException or InvalidDataException or TimeoutException) { }
        return IsHeld(AppMutex) ? 1 : 0;
    }

    static bool IsHeld(string name)
    {
        if (!Mutex.TryOpenExisting(name, out var mutex)) return false;
        mutex.Dispose();
        return true;
    }

    internal static Process? StartWatchdog() => Process.Start(
        new ProcessStartInfo(Environment.ProcessPath!, ["--watch", Environment.ProcessId.ToString()])
        {
            UseShellExecute = false,
            WorkingDirectory = AppContext.BaseDirectory
        });
}

// Keep original numeric values (0, 1, 2) stable so v1.0.0 prefs.json files upgrade cleanly.
enum Duration
{
    OneHour = 0,
    FourHours = 1,
    UntilOff = 2,
    ThirtyMinutes = 3,
    TwoHours = 4
}

static class Durations
{
    public static readonly Duration[] All =
    [
        Duration.ThirtyMinutes,
        Duration.OneHour,
        Duration.TwoHours,
        Duration.FourHours,
        Duration.UntilOff
    ];

    public static Duration? Parse(string name) => name.ToLowerInvariant() switch
    {
        "30m" => Duration.ThirtyMinutes,
        "1h" => Duration.OneHour,
        "2h" => Duration.TwoHours,
        "4h" => Duration.FourHours,
        "always" => Duration.UntilOff,
        _ => null
    };

    public static DateTimeOffset? EndsAt(Duration d) => d switch
    {
        Duration.ThirtyMinutes => DateTimeOffset.Now.AddMinutes(30),
        Duration.OneHour => DateTimeOffset.Now.AddHours(1),
        Duration.TwoHours => DateTimeOffset.Now.AddHours(2),
        Duration.FourHours => DateTimeOffset.Now.AddHours(4),
        _ => null
    };

    public static string Label(Duration d) => d switch
    {
        Duration.ThirtyMinutes => "for 30 minutes",
        Duration.OneHour => "for 1 hour",
        Duration.TwoHours => "for 2 hours",
        Duration.FourHours => "for 4 hours",
        _ => "until I turn it off"
    };
}

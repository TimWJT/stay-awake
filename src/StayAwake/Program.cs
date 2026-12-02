using System.Diagnostics;

namespace StayAwake;

static class Program
{
    internal static readonly string Folder =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "StayAwake");

    // The installer waits for both mutexes to be gone before replacing the exe.
    internal const string AppMutex = @"Local\StayAwake.App", WatchdogMutex = @"Local\StayAwake.Watchdog";
    internal const string QuitEvent = @"Local\StayAwake.Quit";

    [STAThread]
    static int Main(string[] args)
    {
        var session = new Session(new WindowsPowerPlan(), Folder);
        if (args is ["--watch", var pid]) return Watch(session, int.Parse(pid));
        if (args is ["--quit"]) return Quit(session);

        using var single = new Mutex(true, AppMutex, out var first);
        ApplicationConfiguration.Initialize();
        if (!first)
        {
            MessageBox.Show("Stay Awake is already running. Click its icon next to the clock.", "Stay Awake");
            return 0;
        }

        Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
        Application.ThreadException += (_, e) =>
            MessageBox.Show(e.Exception.Message, "Stay Awake", MessageBoxButtons.OK, MessageBoxIcon.Warning);

        // "--start 1h", "4h", "always" or a number of minutes turns it on straight away.
        var start = args is ["--start", var name] ? name : null;
        Application.Run(new TrayApp(session, start));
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
        catch (ArgumentException) { }
        session.Restore(onlyPid: pid);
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

enum Duration { OneHour, FourHours, UntilOff }

static class Durations
{
    public static Duration? Parse(string name) => name switch
    {
        "1h" => Duration.OneHour,
        "4h" => Duration.FourHours,
        "always" => Duration.UntilOff,
        _ => null
    };

    public static DateTimeOffset? EndsAt(Duration d) => d switch
    {
        Duration.OneHour => DateTimeOffset.Now.AddHours(1),
        Duration.FourHours => DateTimeOffset.Now.AddHours(4),
        _ => null
    };

    public static string Label(Duration d) => d switch
    {
        Duration.OneHour => "for 1 hour",
        Duration.FourHours => "for 4 hours",
        _ => "until I turn it off"
    };
}

using System.ComponentModel;
using System.IO;
using System.Text.Json;

namespace StayAwake;

public sealed record SavedSetting(PowerSetting Setting, uint Original, uint Applied);

/// <summary>What was changed and how to put it back. Written to disk before anything is changed.</summary>
public sealed record SessionState(
    int OwnerPid,
    Guid Scheme,
    DateTimeOffset? EndsAt,
    bool LidClosed,
    List<SavedSetting> Saved,
    bool ScreenOff = false,
    int? SavedBrightness = null,
    bool LockScreenTimeoutSkipped = false);

/// <summary>Changes the sleep and display timeout settings while on, and puts the old ones back when off.</summary>
public sealed class Session(IPowerPlan plan, string folder, IBrightness? brightness = null)
{
    string StatePath => Path.Combine(folder, "state.json");

    public SessionState? Load()
    {
        if (!File.Exists(StatePath)) return null;
        try
        {
            var state = JsonSerializer.Deserialize<SessionState>(File.ReadAllText(StatePath));
            if (state?.Saved is null) throw new JsonException("empty state");
            return state;
        }
        catch (JsonException)
        {
            File.Move(StatePath, StatePath + ".bad", overwrite: true);
            throw new InvalidDataException("The saved sleep settings could not be read. Check your sleep settings in Windows.");
        }
    }

    public SessionState Start(DateTimeOffset? endsAt, bool lidClosed, int ownerPid, bool screenOff = false) => Locked(() =>
    {
        RestoreCore(null);
        var scheme = plan.ActiveScheme();

        // 0 means "never" for sleep/display timeouts and "do nothing" for the lid.
        // Keeping display timeout at "never" prevents Windows from entering Modern Standby on battery.
        var required = new List<PowerSetting>
        {
            PowerSetting.SleepOnBattery,
            PowerSetting.SleepPluggedIn,
            PowerSetting.ScreenOnBattery,
            PowerSetting.ScreenPluggedIn
        };
        if (lidClosed) required.AddRange([PowerSetting.LidOnBattery, PowerSetting.LidPluggedIn]);

        var requiredSaved = new List<SavedSetting>();
        foreach (var setting in required)
        {
            var original = plan.Read(scheme, setting);
            if (original != 0) requiredSaved.Add(new SavedSetting(setting, original, 0));
        }

        // Console lock display timeout (VIDEOCONLOCK) may be restricted on some PCs; try it best-effort.
        var lockSettings = new[] { PowerSetting.LockScreenOnBattery, PowerSetting.LockScreenPluggedIn };
        var lockSaved = new List<SavedSetting>();
        bool lockSkipped = false;
        foreach (var setting in lockSettings)
        {
            try
            {
                var original = plan.Read(scheme, setting);
                if (original != 0) lockSaved.Add(new SavedSetting(setting, original, 0));
            }
            catch (Win32Exception)
            {
                lockSkipped = true;
            }
        }

        var allSaved = new List<SavedSetting>(requiredSaved.Count + lockSaved.Count);
        allSaved.AddRange(requiredSaved);
        allSaved.AddRange(lockSaved);

        var state = new SessionState(ownerPid, scheme, endsAt, lidClosed, allSaved, screenOff, LockScreenTimeoutSkipped: lockSkipped);
        Save(state);

        try
        {
            foreach (var s in requiredSaved) plan.Write(scheme, s.Setting, s.Applied);

            var writtenLock = new List<SavedSetting>();
            foreach (var s in lockSaved)
            {
                try
                {
                    plan.Write(scheme, s.Setting, s.Applied);
                    writtenLock.Add(s);
                }
                catch (Win32Exception)
                {
                    lockSkipped = true;
                    foreach (var w in writtenLock)
                    {
                        try { plan.Write(scheme, w.Setting, w.Original); }
                        catch { }
                    }
                    allSaved = new List<SavedSetting>(requiredSaved);
                    state = state with { Saved = allSaved, LockScreenTimeoutSkipped = true };
                    Save(state);
                    break;
                }
            }

            plan.Apply(scheme);
        }
        catch
        {
            try { RestoreCore(null); }
            catch { /* preserve the original exception */ }
            throw;
        }
        return state;
    });

    /// <summary>Saves the current brightness in state.json and sets the panel brightness to 0.</summary>
    public bool DimScreen() => Locked(() =>
    {
        if (brightness is null) return false;
        var state = Load();
        if (state is null) return false;

        if (state.SavedBrightness is null)
        {
            var current = brightness.Read();
            if (current is null) return false;
            Save(state with { SavedBrightness = current });
        }

        brightness.Write(0);
        return true;
    });

    /// <summary>Restores the saved brightness (if it is still at 0) and clears SavedBrightness in state.json.</summary>
    public void RestoreBrightness() => Locked(() =>
    {
        if (brightness is null) return;
        var state = Load();
        if (state?.SavedBrightness is not int saved) return;

        if (brightness.Read() is null or 0)
            brightness.Write(saved);

        Save(state with { SavedBrightness = null });
    });

    /// <summary>Puts the old settings and brightness back. Pass a pid to act only on a session owned by that process.</summary>
    public bool Restore(int? onlyPid = null) => Locked(() => RestoreCore(onlyPid));

    bool RestoreCore(int? onlyPid)
    {
        var state = Load();
        if (state is null || (onlyPid is not null && state.OwnerPid != onlyPid)) return false;

        if (state.SavedBrightness is int savedBrightness && brightness is not null)
        {
            try
            {
                if (brightness.Read() is null or 0)
                    brightness.Write(savedBrightness);
            }
            catch { }
        }

        foreach (var s in state.Saved)
        {
            // A different value means it was changed by hand in the meantime, so leave it alone.
            if (plan.Read(state.Scheme, s.Setting) == s.Applied)
                plan.Write(state.Scheme, s.Setting, s.Original);
        }
        if (plan.ActiveScheme() == state.Scheme) plan.Apply(state.Scheme);
        File.Delete(StatePath);
        return true;
    }

    void Save(SessionState state)
    {
        Directory.CreateDirectory(folder);
        var temp = StatePath + ".tmp";
        using (var file = File.Create(temp))
        {
            JsonSerializer.Serialize(file, state);
            file.Flush(flushToDisk: true);
        }
        File.Move(temp, StatePath, overwrite: true);
    }

    static T Locked<T>(Func<T> action)
    {
        using var mutex = new Mutex(false, @"Local\StayAwake.State");
        try
        {
            if (!mutex.WaitOne(TimeSpan.FromSeconds(10))) throw new TimeoutException("Stay Awake is busy.");
        }
        catch (AbandonedMutexException) { }
        try { return action(); }
        finally { mutex.ReleaseMutex(); }
    }

    static void Locked(Action action) => Locked(() => { action(); return 0; });
}

public static class BatteryRule
{
    public const int CutOff = 20;
    public static bool TooLow(bool onBattery, int? percent) => onBattery && percent is <= CutOff;
}

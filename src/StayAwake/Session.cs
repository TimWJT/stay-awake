using System.Text.Json;

namespace StayAwake;

public sealed record SavedSetting(PowerSetting Setting, uint Original, uint Applied);

/// <summary>What was changed and how to put it back. Written to disk before anything is changed.</summary>
public sealed record SessionState(int OwnerPid, Guid Scheme, DateTimeOffset? EndsAt, bool LidClosed, List<SavedSetting> Saved);

/// <summary>Changes the sleep settings while on, and puts the old ones back when off.</summary>
public sealed class Session(IPowerPlan plan, string folder)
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

    public SessionState Start(DateTimeOffset? endsAt, bool lidClosed, int ownerPid) => Locked(() =>
    {
        RestoreCore(null);
        var scheme = plan.ActiveScheme();
        var wanted = new List<PowerSetting> { PowerSetting.SleepOnBattery, PowerSetting.SleepPluggedIn };
        if (lidClosed) wanted.AddRange([PowerSetting.LidOnBattery, PowerSetting.LidPluggedIn]);

        // 0 means "never" for sleep and "do nothing" for the lid.
        var saved = wanted.Select(s => new SavedSetting(s, plan.Read(scheme, s), 0))
            .Where(s => s.Original != s.Applied).ToList();
        var state = new SessionState(ownerPid, scheme, endsAt, lidClosed, saved);
        Save(state);
        try
        {
            foreach (var s in saved) plan.Write(scheme, s.Setting, s.Applied);
            plan.Apply(scheme);
        }
        catch
        {
            RestoreCore(null);
            throw;
        }
        return state;
    });

    /// <summary>Puts the old settings back. Pass a pid to act only on a session owned by that process.</summary>
    public bool Restore(int? onlyPid = null) => Locked(() => RestoreCore(onlyPid));

    bool RestoreCore(int? onlyPid)
    {
        var state = Load();
        if (state is null || (onlyPid is not null && state.OwnerPid != onlyPid)) return false;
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
}

public static class BatteryRule
{
    public const int CutOff = 20;
    public static bool TooLow(bool onBattery, int? percent) => onBattery && percent is <= CutOff;
}

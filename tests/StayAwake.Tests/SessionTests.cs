using StayAwake;
using Xunit;

public sealed class FakePlan : IPowerPlan
{
    public Guid Active = Guid.NewGuid();
    public int FailOnWrite = -1;
    public int Writes, Applies;
    public Dictionary<(Guid, PowerSetting), uint> Values = new();

    public Guid ActiveScheme() => Active;
    public uint Read(Guid g, PowerSetting s) => Values[(g, s)];
    public void Write(Guid g, PowerSetting s, uint v)
    {
        if (Writes++ == FailOnWrite) throw new InvalidOperationException("write failed");
        Values[(g, s)] = v;
    }
    public void Apply(Guid g) { Assert.Equal(Active, g); Applies++; }
}

public sealed class SessionTests : IDisposable
{
    readonly string folder = Path.Combine(Path.GetTempPath(), "StayAwakeTests-" + Guid.NewGuid());
    readonly FakePlan plan = new();
    readonly Session session;
    readonly Dictionary<(Guid, PowerSetting), uint> before;

    public SessionTests()
    {
        plan.Values[(plan.Active, PowerSetting.SleepOnBattery)] = 900;
        plan.Values[(plan.Active, PowerSetting.SleepPluggedIn)] = 0;
        plan.Values[(plan.Active, PowerSetting.LidOnBattery)] = 1;
        plan.Values[(plan.Active, PowerSetting.LidPluggedIn)] = 1;
        before = new(plan.Values);
        session = new Session(plan, folder);
    }

    public void Dispose() { if (Directory.Exists(folder)) Directory.Delete(folder, true); }
    uint Now(PowerSetting s) => plan.Values[(plan.Active, s)];

    [Fact]
    public void Start_changes_sleep_but_not_lid()
    {
        session.Start(null, false, 1);
        Assert.Equal(0u, Now(PowerSetting.SleepOnBattery));
        Assert.Equal(1u, Now(PowerSetting.LidOnBattery));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void Restore_puts_everything_back(bool lid)
    {
        session.Start(null, lid, 1);
        Assert.True(session.Restore());
        Assert.Equal(before, plan.Values);
        Assert.Null(session.Load());
        Assert.False(session.Restore());
    }

    [Fact]
    public void Starting_twice_keeps_the_real_originals()
    {
        session.Start(DateTimeOffset.Now, true, 1);
        session.Start(null, false, 1);
        Assert.Equal(1u, Now(PowerSetting.LidOnBattery));
        session.Restore();
        Assert.Equal(before, plan.Values);
    }

    [Fact]
    public void A_new_copy_of_the_app_restores_after_a_crash()
    {
        session.Start(null, true, 1);
        Assert.True(new Session(plan, folder).Restore());
        Assert.Equal(before, plan.Values);
    }

    [Fact]
    public void Watchdog_ignores_a_session_owned_by_another_process()
    {
        session.Start(null, false, 2);
        Assert.False(session.Restore(onlyPid: 1));
        Assert.Equal(0u, Now(PowerSetting.SleepOnBattery));
        Assert.True(session.Restore(onlyPid: 2));
    }

    [Fact]
    public void A_setting_changed_by_hand_is_left_alone()
    {
        session.Start(null, false, 1);
        plan.Values[(plan.Active, PowerSetting.SleepOnBattery)] = 300;
        session.Restore();
        Assert.Equal(300u, Now(PowerSetting.SleepOnBattery));
    }

    [Fact]
    public void A_failed_change_is_undone()
    {
        plan.FailOnWrite = 1;
        Assert.Throws<InvalidOperationException>(() => session.Start(null, true, 1));
        Assert.Equal(before, plan.Values);
    }

    [Fact]
    public void Restore_does_not_switch_power_plan()
    {
        session.Start(null, false, 1);
        var original = plan.Active;
        plan.Active = Guid.NewGuid();
        var applies = plan.Applies;
        session.Restore();
        Assert.Equal(900u, plan.Values[(original, PowerSetting.SleepOnBattery)]);
        Assert.Equal(applies, plan.Applies);
    }

    [Fact]
    public void A_failed_restore_keeps_the_saved_settings()
    {
        session.Start(null, false, 1);
        plan.FailOnWrite = plan.Writes;
        Assert.Throws<InvalidOperationException>(() => session.Restore());
        Assert.NotNull(session.Load());
        session.Restore();
        Assert.Equal(before, plan.Values);
    }

    [Fact]
    public void A_broken_state_file_is_reported_and_set_aside()
    {
        Directory.CreateDirectory(folder);
        File.WriteAllText(Path.Combine(folder, "state.json"), "{oops");
        Assert.Throws<InvalidDataException>(() => session.Restore());
        Assert.False(session.Restore());
    }

    [Theory]
    [InlineData(true, 20, true)]
    [InlineData(true, 21, false)]
    [InlineData(false, 5, false)]
    [InlineData(true, null, false)]
    public void Battery_cut_off(bool onBattery, int? percent, bool low) =>
        Assert.Equal(low, BatteryRule.TooLow(onBattery, percent));
}

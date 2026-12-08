using System.ComponentModel;
using System.Runtime.InteropServices;

namespace StayAwake;

/// <summary>One Windows power setting, for plugged in (Ac) or battery.</summary>
public sealed record PowerSetting(Guid Subgroup, Guid Setting, bool Ac)
{
    static readonly Guid Sleep = new("238c9fa8-0aad-41ed-83f4-97be242c8f20");
    static readonly Guid SleepAfter = new("29f6c1db-86da-48c5-9fdb-f2b67b1f44da");
    static readonly Guid Buttons = new("4f971e89-eebd-4455-a8de-9e59040e7347");
    static readonly Guid LidClose = new("5ca83367-6e45-459f-a27b-476b1d01c936");
    static readonly Guid Display = new("7516b95f-f776-4464-8c53-06167f40cc99");
    static readonly Guid ScreenOffAfter = new("3c0bc021-c8a8-4e07-a973-6b14cbcb2b7e");
    static readonly Guid LockScreenOffAfter = new("8ec4b3a5-6868-48c2-be75-4f3044be88a7");

    public static readonly PowerSetting SleepOnBattery = new(Sleep, SleepAfter, false);
    public static readonly PowerSetting SleepPluggedIn = new(Sleep, SleepAfter, true);
    public static readonly PowerSetting LidOnBattery = new(Buttons, LidClose, false);
    public static readonly PowerSetting LidPluggedIn = new(Buttons, LidClose, true);
    public static readonly PowerSetting ScreenOnBattery = new(Display, ScreenOffAfter, false);
    public static readonly PowerSetting ScreenPluggedIn = new(Display, ScreenOffAfter, true);
    public static readonly PowerSetting LockScreenOnBattery = new(Display, LockScreenOffAfter, false);
    public static readonly PowerSetting LockScreenPluggedIn = new(Display, LockScreenOffAfter, true);
}

public interface IPowerPlan
{
    Guid ActiveScheme();
    uint Read(Guid scheme, PowerSetting setting);
    void Write(Guid scheme, PowerSetting setting, uint value);

    /// <summary>Makes written values take effect. Only call for the plan that is already active.</summary>
    void Apply(Guid scheme);
}

public sealed class WindowsPowerPlan : IPowerPlan
{
    public Guid ActiveScheme()
    {
        Check(PowerGetActiveScheme(IntPtr.Zero, out var pointer));
        try { return Marshal.PtrToStructure<Guid>(pointer); }
        finally { LocalFree(pointer); }
    }

    public uint Read(Guid scheme, PowerSetting s)
    {
        var (sub, id) = (s.Subgroup, s.Setting);
        uint value;
        Check(s.Ac
            ? PowerReadACValueIndex(IntPtr.Zero, ref scheme, ref sub, ref id, out value)
            : PowerReadDCValueIndex(IntPtr.Zero, ref scheme, ref sub, ref id, out value));
        return value;
    }

    public void Write(Guid scheme, PowerSetting s, uint value)
    {
        var (sub, id) = (s.Subgroup, s.Setting);
        Check(s.Ac
            ? PowerWriteACValueIndex(IntPtr.Zero, ref scheme, ref sub, ref id, value)
            : PowerWriteDCValueIndex(IntPtr.Zero, ref scheme, ref sub, ref id, value));
    }

    public void Apply(Guid scheme) => Check(PowerSetActiveScheme(IntPtr.Zero, ref scheme));

    static void Check(uint error)
    {
        if (error != 0) throw new Win32Exception((int)error);
    }

    [DllImport("powrprof.dll")] static extern uint PowerGetActiveScheme(IntPtr root, out IntPtr scheme);
    [DllImport("powrprof.dll")] static extern uint PowerSetActiveScheme(IntPtr root, ref Guid scheme);
    [DllImport("powrprof.dll")] static extern uint PowerReadACValueIndex(IntPtr root, ref Guid scheme, ref Guid sub, ref Guid setting, out uint value);
    [DllImport("powrprof.dll")] static extern uint PowerReadDCValueIndex(IntPtr root, ref Guid scheme, ref Guid sub, ref Guid setting, out uint value);
    [DllImport("powrprof.dll")] static extern uint PowerWriteACValueIndex(IntPtr root, ref Guid scheme, ref Guid sub, ref Guid setting, uint value);
    [DllImport("powrprof.dll")] static extern uint PowerWriteDCValueIndex(IntPtr root, ref Guid scheme, ref Guid sub, ref Guid setting, uint value);
    [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr memory);
}

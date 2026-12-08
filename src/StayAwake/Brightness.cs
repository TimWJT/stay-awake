using System.Management;
using System.Runtime.InteropServices;

namespace StayAwake;

public interface IBrightness
{
    int? Read();
    void Write(int percent);
}

/// <summary>Reads and sets the built-in laptop panel brightness via WMI (root\wmi).</summary>
public sealed class WmiBrightness : IBrightness
{
    public int? Read()
    {
        try
        {
            using var searcher = new ManagementObjectSearcher(@"\\.\root\wmi", "SELECT CurrentBrightness FROM WmiMonitorBrightness");
            using var results = searcher.Get();
            foreach (ManagementObject obj in results)
            {
                using (obj)
                {
                    if (obj["CurrentBrightness"] is byte level)
                        return level;
                }
            }
        }
        catch (Exception e) when (e is ManagementException or UnauthorizedAccessException or COMException or PlatformNotSupportedException) { }
        return null;
    }

    public void Write(int percent)
    {
        byte level = (byte)Math.Clamp(percent, 0, 100);
        try
        {
            using var searcher = new ManagementObjectSearcher(@"\\.\root\wmi", "SELECT * FROM WmiMonitorBrightnessMethods");
            using var results = searcher.Get();
            foreach (ManagementObject obj in results)
            {
                using (obj)
                {
                    obj.InvokeMethod("WmiSetBrightness", new object[] { 0u, level });
                }
            }
        }
        catch (Exception e) when (e is ManagementException or UnauthorizedAccessException or COMException or PlatformNotSupportedException) { }
    }
}

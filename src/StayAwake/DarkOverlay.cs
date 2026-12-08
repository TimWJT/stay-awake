using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using MediaBrushes = System.Windows.Media.Brushes;
using WpfCursors = System.Windows.Input.Cursors;

namespace StayAwake;

/// <summary>
/// Borderless, topmost black window spanning every monitor with the cursor hidden.
/// Any real mouse movement, click, wheel, or key press closes it and triggers Dismissed.
/// </summary>
internal sealed class DarkOverlay
{
    Window? window;
    POINT startCursor;
    bool hasStartCursor;
    long shownAtMs;

    public bool IsVisible => window is not null;
    public event Action? Dismissed;

    public void Show()
    {
        if (window is not null) return;

        hasStartCursor = GetCursorPos(out startCursor);
        shownAtMs = Environment.TickCount64;

        var w = new Window
        {
            Title = "Stay Awake — Screen Dark",
            WindowStyle = WindowStyle.None,
            ResizeMode = ResizeMode.NoResize,
            ShowInTaskbar = false,
            ShowActivated = true,
            Topmost = true,
            Background = MediaBrushes.Black,
            Cursor = WpfCursors.None,
            WindowStartupLocation = WindowStartupLocation.Manual,
            Left = SystemParameters.VirtualScreenLeft,
            Top = SystemParameters.VirtualScreenTop,
            Width = SystemParameters.VirtualScreenWidth,
            Height = SystemParameters.VirtualScreenHeight
        };

        w.PreviewKeyDown += (_, _) => Dismiss();
        w.PreviewMouseDown += (_, _) => Dismiss();
        w.PreviewMouseWheel += (_, _) => Dismiss();
        w.PreviewMouseMove += (_, _) =>
        {
            // Ignore the synthetic MouseMove fired immediately when the window appears.
            if (Environment.TickCount64 - shownAtMs < 250) return;
            if (hasStartCursor && GetCursorPos(out var now))
            {
                if (Math.Abs(now.X - startCursor.X) < 3 && Math.Abs(now.Y - startCursor.Y) < 3)
                    return;
            }
            Dismiss();
        };

        window = w;
        w.Show();
        w.Activate();
    }

    public void Hide()
    {
        var w = window;
        if (w is null) return;
        window = null;
        w.Close();
    }

    void Dismiss()
    {
        if (window is null) return;
        Hide();
        Dismissed?.Invoke();
    }

    [StructLayout(LayoutKind.Sequential)]
    struct POINT { public int X, Y; }

    [DllImport("user32.dll")]
    static extern bool GetCursorPos(out POINT lpPoint);
}

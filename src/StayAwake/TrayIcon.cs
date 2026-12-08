using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

namespace StayAwake;

/// <summary>Amber sun in the system tray when awake, grey moon when off.</summary>
internal sealed class TrayIcon : IDisposable
{
    readonly StayAwakeController controller;
    readonly Dispatcher dispatcher;
    readonly Forms.NotifyIcon tray;
    readonly Forms.ContextMenuStrip menu = new() { ShowImageMargin = false, ShowCheckMargin = true };
    readonly Font menuFont = new("Segoe UI", 9.5f);
    readonly Font boldFont;
    readonly Icon onIcon = DrawIcon(true);
    readonly Icon offIcon = DrawIcon(false);
    bool updateBalloon;
    bool disposed;

    public event Action? OpenRequested;
    public event Action? QuitRequested;

    public TrayIcon(StayAwakeController controller, Dispatcher dispatcher)
    {
        this.controller = controller;
        this.dispatcher = dispatcher;
        boldFont = new Font(menuFont, FontStyle.Bold);
        menu.Font = menuFont;
        menu.Opening += (_, e) => { BuildMenu(); e.Cancel = false; };
        BuildMenu();

        tray = new Forms.NotifyIcon
        {
            ContextMenuStrip = menu,
            Icon = offIcon,
            Visible = true,
            Text = "Stay Awake"
        };
        tray.MouseClick += (_, e) =>
        {
            if (e.Button == Forms.MouseButtons.Left) OpenRequested?.Invoke();
        };
        tray.BalloonTipClicked += (_, _) =>
        {
            if (updateBalloon) _ = controller.InstallUpdateAsync();
            else OpenRequested?.Invoke();
        };
        tray.BalloonTipClosed += (_, _) => updateBalloon = false;

        controller.StateChanged += Refresh;
        Refresh();
    }

    void ClearMenuItems()
    {
        while (menu.Items.Count > 0)
        {
            var item = menu.Items[0];
            menu.Items.RemoveAt(0);
            item.Dispose();
        }
    }

    void BuildMenu()
    {
        ClearMenuItems();
        menu.Items.Add(new Forms.ToolStripMenuItem(controller.StatusSummary())
        {
            Enabled = false,
            Font = boldFont
        });
        menu.Items.Add(new Forms.ToolStripSeparator());
        Add("Open Stay Awake", () => OpenRequested?.Invoke());
        menu.Items.Add(new Forms.ToolStripSeparator());

        foreach (var d in Durations.All)
        {
            var item = Add($"Stay awake {Durations.Label(d)}", () => controller.Try(() => controller.TurnOn(d)));
            item.Checked = controller.IsActive && controller.ActivePreset == d;
        }

        menu.Items.Add(new Forms.ToolStripSeparator());
        Add(controller.IsActive
            ? "Lock PC (already staying awake)"
            : $"Lock PC and stay awake {Durations.Label(controller.LastDuration)}",
            () => controller.LockPc());
        var screenItem = Add(controller.IsActive
            ? controller.State?.ScreenOff == true ? "Screen off after 1 min (click to cancel)" : "Turn screen off after 1 min (no password)"
            : $"Turn screen off, no password, stay awake {Durations.Label(controller.LastDuration)}",
            () => controller.ScreenOff());
        screenItem.Checked = controller.IsActive && controller.State?.ScreenOff == true;

        if (controller.IsActive)
        {
            menu.Items.Add(new Forms.ToolStripSeparator());
            Add("Turn off (sleep as normal)", () => controller.Try(() => controller.TurnOff()));
        }

        if (controller.AvailableUpdate is { } version)
        {
            menu.Items.Add(new Forms.ToolStripSeparator());
            Add($"Install update (v{version})", () => _ = controller.InstallUpdateAsync()).Font = boldFont;
        }

        menu.Items.Add(new Forms.ToolStripSeparator());
        Add("Quit Stay Awake", () => QuitRequested?.Invoke());
    }

    Forms.ToolStripMenuItem Add(string text, Action action)
    {
        var item = new Forms.ToolStripMenuItem(text) { Padding = new Forms.Padding(0, 3, 0, 3) };
        item.Click += (_, _) => action();
        menu.Items.Add(item);
        return item;
    }

    public void Refresh()
    {
        if (disposed) return;
        if (!dispatcher.CheckAccess())
        {
            dispatcher.BeginInvoke(Refresh);
            return;
        }
        tray.Icon = controller.IsActive ? onIcon : offIcon;
        var text = "Stay Awake\n" + controller.StatusSummary();
        tray.Text = text.Length > 63 ? text[..63] : text;
    }

    public void Say(string text, bool aboutUpdate = false)
    {
        if (disposed) return;
        if (!dispatcher.CheckAccess())
        {
            dispatcher.BeginInvoke(() => Say(text, aboutUpdate));
            return;
        }
        updateBalloon = aboutUpdate;
        tray.ShowBalloonTip(5000, "Stay Awake", text, Forms.ToolTipIcon.None);
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        controller.StateChanged -= Refresh;
        tray.Visible = false;
        tray.Dispose();
        ClearMenuItems();
        menu.Dispose();
        boldFont.Dispose();
        menuFont.Dispose();
        onIcon.Dispose();
        offIcon.Dispose();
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
        var handle = bitmap.GetHicon();
        try
        {
            using var temp = Icon.FromHandle(handle);
            return (Icon)temp.Clone();
        }
        finally
        {
            DestroyIcon(handle);
        }
    }

    [DllImport("user32.dll")] static extern bool DestroyIcon(IntPtr handle);
}

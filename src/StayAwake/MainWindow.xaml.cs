using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using WpfBrush = System.Windows.Media.Brush;
using WpfButton = System.Windows.Controls.Button;

namespace StayAwake;

public partial class MainWindow : Window
{
    readonly StayAwakeController controller;
    readonly TrayIcon tray;
    readonly DispatcherTimer uiTimer = new() { Interval = TimeSpan.FromSeconds(1) };
    bool allowClose;
    bool toldAboutTray;
    bool syncingChecks;

    internal MainWindow(StayAwakeController controller, TrayIcon tray)
    {
        this.controller = controller;
        this.tray = tray;
        InitializeComponent();

        VersionText.Text = $"v{Updater.Current}";
        SourceInitialized += (_, _) => ApplyTitleBarTheme(App.IsDark);
        IsVisibleChanged += (_, _) =>
        {
            uiTimer.IsEnabled = IsVisible;
            if (IsVisible) RefreshUi();
        };

        uiTimer.Tick += (_, _) =>
        {
            if (controller.IsActive)
            {
                if (controller.State?.EndsAt is { } end && DateTimeOffset.Now >= end)
                    controller.Tick();
                else
                    StatusDetail.Text = controller.RemainingText();
            }
            UpdateBatteryBadge();
        };

        controller.StateChanged += () => Dispatcher.BeginInvoke(RefreshUi);
        RefreshUi();
    }

    public void ShowFromTray()
    {
        Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        Topmost = true;
        Topmost = false;
        Focus();
        RefreshUi();
    }

    internal void AllowClose() => allowClose = true;

    protected override void OnClosing(CancelEventArgs e)
    {
        if (!allowClose)
        {
            if (controller.IsActive)
            {
                // Closing the window while staying awake hides it to the tray so the session isn't lost.
                e.Cancel = true;
                Hide();
                if (!toldAboutTray)
                {
                    toldAboutTray = true;
                    tray.Say("Still keeping your PC awake in the tray. Click the sun icon to reopen or turn off.");
                }
                return;
            }

            // When off, closing the window quits completely so nothing is left running.
            e.Cancel = true;
            ((App)System.Windows.Application.Current).QuitApp();
            return;
        }
        base.OnClosing(e);
    }

    void RefreshUi()
    {
        bool active = controller.IsActive;

        // Hero card
        HeroCard.Background = Brush(active ? "AmberBg" : "Card");
        HeroCard.BorderBrush = Brush(active ? "AmberBorder" : "Border");
        IconBadge.Background = Brush(active ? "Card" : "MoonBg");
        SunIcon.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
        MoonIcon.Visibility = active ? Visibility.Collapsed : Visibility.Visible;
        StatusTitle.Text = active ? "Staying awake" : "Off";
        StatusTitle.Foreground = Brush(active ? "AmberFg" : "Text");
        StatusDetail.Text = controller.RemainingText();
        TurnOffButton.Visibility = active ? Visibility.Visible : Visibility.Collapsed;

        // Preset buttons
        var presetButtons = new (WpfButton Btn, Duration Duration)[]
        {
            (Btn30m, Duration.ThirtyMinutes),
            (Btn1h, Duration.OneHour),
            (Btn2h, Duration.TwoHours),
            (Btn4h, Duration.FourHours),
            (BtnAlways, Duration.UntilOff),
        };
        foreach (var (btn, d) in presetButtons)
        {
            bool selected = active && controller.ActivePreset == d;
            btn.Style = (Style)FindResource(selected ? "ActivePillButton" : "PillButton");
        }

        // Lock PC button label
        LockPcButton.Content = active
            ? "Lock PC (already staying awake)"
            : $"Lock PC and stay awake {Durations.Label(controller.LastDuration)}";
        ScreenOffButton.Content = active
            ? controller.State?.ScreenOff == true ? "Screen goes dark after 1 min (click to cancel)" : "Turn screen off after 1 min (no password)"
            : $"Turn screen off, no password, stay awake {Durations.Label(controller.LastDuration)}";

        // Checkboxes (guard against re-entrancy)
        syncingChecks = true;
        LidClosedCheck.IsChecked = controller.LidClosed;
        AutoUpdateCheck.IsChecked = controller.AutoUpdate;
        syncingChecks = false;

        // Power plan status
        if (active)
        {
            var lidPart = controller.State?.LidClosed == true ? " · Lid close: Do nothing" : "";
            var screenPart = controller.State?.ScreenOff == true ? " · Dark screen after: 1 min" : "";
            PowerPlanStatusText.Text = $"Sleep & display timeout: Never (plugged in & battery){lidPart}{screenPart}. Originals saved and restored automatically.";
        }
        else
        {
            PowerPlanStatusText.Text = "Untouched — sleep settings are at your normal values.";
        }

        // Battery badge
        UpdateBatteryBadge();

        // Update banner
        if (controller.AvailableUpdate is { } version)
        {
            UpdateBanner.Visibility = Visibility.Visible;
            UpdateBannerText.Text = $"Stay Awake v{version} is available.";
            InstallUpdateButton.IsEnabled = !controller.InstallingUpdate;
            InstallUpdateButton.Content = controller.InstallingUpdate ? "Downloading…" : $"Install v{version}";
        }
        else
        {
            UpdateBanner.Visibility = Visibility.Collapsed;
        }

        CheckUpdatesButton.IsEnabled = !controller.CheckingUpdate && !controller.InstallingUpdate;
        CheckUpdatesButton.Content = controller.CheckingUpdate ? "Checking…" : "Check for updates";

        // Notice banner
        if (controller.NoticeText is { Length: > 0 } notice && controller.NoticeKind != NoticeKind.None)
        {
            var (bg, fg) = controller.NoticeKind switch
            {
                NoticeKind.Warning => ("WarnBg", "WarnFg"),
                NoticeKind.Error => ("DangerBg", "DangerFg"),
                _ => ("InfoBg", "InfoFg"),
            };
            NoticeBanner.Background = Brush(bg);
            NoticeText.Foreground = Brush(fg);
            NoticeText.Text = notice;
            NoticeBanner.Visibility = Visibility.Visible;
        }
        else
        {
            NoticeBanner.Visibility = Visibility.Collapsed;
        }
    }

    void UpdateBatteryBadge()
    {
        var bat = StayAwakeController.GetBatteryStatus();
        if (!bat.HasBattery)
        {
            BatteryBadgeText.Text = "Plugged in (desktop)";
            BatteryBadge.Background = Brush("CardAlt");
            BatteryBadgeText.Foreground = Brush("Text");
            return;
        }

        string source = bat.OnBattery ? "On battery" : "Plugged in";
        BatteryBadgeText.Text = bat.Percent is int p ? $"{source} · {p}%" : source;

        if (bat.TooLow)
        {
            BatteryBadge.Background = Brush("WarnBg");
            BatteryBadgeText.Foreground = Brush("WarnFg");
        }
        else if (!bat.OnBattery)
        {
            BatteryBadge.Background = Brush("GoodBg");
            BatteryBadgeText.Foreground = Brush("GoodFg");
        }
        else
        {
            BatteryBadge.Background = Brush("CardAlt");
            BatteryBadgeText.Foreground = Brush("Text");
        }
    }

    // ---------------- event handlers ----------------

    void Preset_Click(object sender, RoutedEventArgs e)
    {
        if (sender is WpfButton { Tag: string tag } && Durations.Parse(tag) is { } duration)
            controller.Try(() => controller.TurnOn(duration));
    }

    void CustomStart_Click(object sender, RoutedEventArgs e) => StartCustomDuration();

    void CustomInput_KeyDown(object sender, System.Windows.Input.KeyEventArgs e)
    {
        if (e.Key == Key.Enter) StartCustomDuration();
    }

    void StartCustomDuration()
    {
        var hText = CustomHoursBox.Text.Trim();
        var mText = CustomMinutesBox.Text.Trim();
        int hours = 0, minutes = 0;
        bool validHours = hText.Length == 0 || (int.TryParse(hText, out hours) && hours >= 0);
        bool validMinutes = mText.Length == 0 || (int.TryParse(mText, out minutes) && minutes >= 0);
        if (!validHours || !validMinutes)
        {
            controller.ShowWarning("Enter whole numbers (0 or more) for hours and minutes.");
            return;
        }
        var total = TimeSpan.FromHours(hours) + TimeSpan.FromMinutes(minutes);
        controller.Try(() => controller.TurnOnCustom(total));
    }

    void TurnOff_Click(object sender, RoutedEventArgs e) =>
        controller.Try(() => controller.TurnOff());

    void LockPc_Click(object sender, RoutedEventArgs e) => controller.LockPc();

    void ScreenOff_Click(object sender, RoutedEventArgs e) => controller.ScreenOff();

    void LidClosed_Changed(object sender, RoutedEventArgs e)
    {
        if (!syncingChecks) controller.SetLidClosed(LidClosedCheck.IsChecked == true);
    }

    void AutoUpdate_Changed(object sender, RoutedEventArgs e)
    {
        if (!syncingChecks) controller.SetAutoUpdate(AutoUpdateCheck.IsChecked == true);
    }

    void CheckUpdates_Click(object sender, RoutedEventArgs e) =>
        _ = controller.CheckForUpdateAsync(manual: true);

    void InstallUpdate_Click(object sender, RoutedEventArgs e) =>
        _ = controller.InstallUpdateAsync();

    void DismissNotice_Click(object sender, RoutedEventArgs e) =>
        controller.ClearNotice();

    void Quit_Click(object sender, RoutedEventArgs e) =>
        ((App)System.Windows.Application.Current).QuitApp();

    WpfBrush Brush(string key) => (WpfBrush)FindResource(key);

    // ---------------- dark title bar ----------------

    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

    public void ApplyTitleBarTheme(bool dark)
    {
        var hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd == IntPtr.Zero) return;
        int on = dark ? 1 : 0;
        DwmSetWindowAttribute(hwnd, 20, ref on, sizeof(int));
        RefreshUi();
    }
}

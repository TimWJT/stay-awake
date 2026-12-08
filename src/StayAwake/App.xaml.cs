using System.Windows;
using System.Windows.Media;
using Microsoft.Win32;
using MediaColor = System.Windows.Media.Color;
using MediaColorConverter = System.Windows.Media.ColorConverter;

namespace StayAwake;

public partial class App : System.Windows.Application
{
    readonly Session session;
    readonly string? startArg;
    readonly bool startHidden;
    readonly EventWaitHandle quitEvent;
    readonly EventWaitHandle showEvent;
    RegisteredWaitHandle? quitWait;
    RegisteredWaitHandle? showWait;
    UserPreferenceChangedEventHandler? themeHandler;
    StayAwakeController? controller;
    TrayIcon? tray;
    MainWindow? window;
    bool exiting;

    public static bool IsDark { get; private set; }

    public App(Session session, string? startArg, bool startHidden, EventWaitHandle quitEvent, EventWaitHandle showEvent)
    {
        this.session = session;
        this.startArg = startArg;
        this.startHidden = startHidden;
        this.quitEvent = quitEvent;
        this.showEvent = showEvent;
        InitializeComponent();
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        ApplyTheme();

        themeHandler = (_, args) =>
        {
            if (args.Category == UserPreferenceCategory.General)
                Dispatcher.BeginInvoke(ApplyTheme);
        };
        SystemEvents.UserPreferenceChanged += themeHandler;
        SessionEnding += (_, _) => QuitApp();

        DispatcherUnhandledException += (_, ex) =>
        {
            ex.Handled = true;
            System.Windows.MessageBox.Show(ex.Exception.Message, "Stay Awake", MessageBoxButton.OK, MessageBoxImage.Warning);
        };

        controller = new StayAwakeController(session, Dispatcher);
        tray = new TrayIcon(controller, Dispatcher);
        window = new MainWindow(controller, tray);
        MainWindow = window;

        tray.OpenRequested += () => window.ShowFromTray();
        tray.QuitRequested += QuitApp;
        controller.ExitRequested += QuitApp;
        controller.NotifyTray += (message, aboutUpdate) => tray.Say(message, aboutUpdate);

        quitWait = ThreadPool.RegisterWaitForSingleObject(quitEvent, (_, _) => Dispatcher.BeginInvoke(QuitApp), null, -1, false);
        showWait = ThreadPool.RegisterWaitForSingleObject(showEvent, (_, _) => Dispatcher.BeginInvoke(() => window.ShowFromTray()), null, -1, false);

        controller.Initialize(startArg);

        if (!startHidden) window.Show();
    }

    internal void QuitApp()
    {
        if (exiting) return;
        if (controller is not null && !controller.TryShutdown())
        {
            window?.ShowFromTray();
            return; // restore failed; show window so user can see the error and retry
        }

        exiting = true;
        quitWait?.Unregister(null);
        showWait?.Unregister(null);
        if (themeHandler is not null) SystemEvents.UserPreferenceChanged -= themeHandler;
        tray?.Dispose();
        window?.AllowClose();
        Shutdown();
    }

    void ApplyTheme()
    {
        bool dark = false;
        using (var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", writable: false))
        {
            if (key?.GetValue("AppsUseLightTheme") is int light) dark = light == 0;
        }

        void Set(string name, string lightHex, string darkHex)
        {
            var brush = new SolidColorBrush((MediaColor)MediaColorConverter.ConvertFromString(dark ? darkHex : lightHex));
            brush.Freeze();
            Resources[name] = brush;
        }

        Set("Bg", "#F4F5F7", "#15171B");
        Set("Card", "#FFFFFF", "#1E2127");
        Set("CardAlt", "#F8F9FB", "#252931");
        Set("Border", "#E2E5EA", "#30343C");
        Set("Text", "#1A1D23", "#E9EBEE");
        Set("Sub", "#5D6673", "#9BA3AF");
        Set("Accent", "#D97706", "#F59E0B");
        Set("AccentHover", "#B45309", "#FBBF24");
        Set("AccentText", "#FFFFFF", "#141007");
        Set("AmberBg", "#FEF3C7", "#32260C");
        Set("AmberBorder", "#F59E0B", "#B47A14");
        Set("AmberFg", "#92400E", "#FCD34D");
        Set("MoonBg", "#EBEEF3", "#262A33");
        Set("MoonFg", "#64748B", "#94A3B8");
        Set("GoodBg", "#E7F6EC", "#14301E");
        Set("GoodFg", "#166534", "#6EE7A0");
        Set("InfoBg", "#E8F0FE", "#172447");
        Set("InfoFg", "#1E40AF", "#9DBBFF");
        Set("WarnBg", "#FEF3C7", "#3A2A08");
        Set("WarnFg", "#92400E", "#FCD34D");
        Set("DangerBg", "#FEE2E2", "#3B181A");
        Set("DangerFg", "#991B1B", "#FCA5A5");
        Set("InputBg", "#FFFFFF", "#181B20");

        IsDark = dark;
        window?.ApplyTitleBarTheme(dark);
    }
}

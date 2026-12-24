using System.Windows;
namespace LockMe;
public partial class App : Application
{
    private UpgradeLease? _instance;
    private RegisteredWaitHandle? _listener;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        if (e.Args is ["--enroll", var nonce])
        {
            ShutdownMode = ShutdownMode.OnExplicitShutdown;
            Shutdown(Enrollment.Setup(nonce));
            return;
        }
        if (e.Args is ["--revoke"])
        {
            Shutdown(Enrollment.Revoke());
            return;
        }
        if (e.Args is ["--install-signin"] or ["--remove-signin"])
        {
            Shutdown(SignInComponent.Configure(e.Args[0] == "--remove-signin"));
            return;
        }
        if (MainWindow != null) return;
        bool login = e.Args is ["--login"];
        bool upgrade = e.Args is ["--upgrade"];
        try
        {
            _instance = new UpgradeLease();
            if (!_instance.Enter(login, upgrade))
            {
                Shutdown();
                return;
            }
        }
        catch (Exception ex) when (UpgradeLease.Unavailable(ex))
        {
            MessageBox.Show("无法确认现有实例的状态，请稍后重新打开 LockMe。", "LockMe");
            Shutdown(1);
            return;
        }
        var desktop = new MainWindow(null, login, upgrade);
        _listener = ThreadPool.RegisterWaitForSingleObject(_instance.Activation, (_, _) =>
            Dispatcher.InvokeAsync(() =>
            {
                if (!Dispatcher.HasShutdownStarted && !_instance.TryTransfer(desktop.PrepareUpgrade, desktop.ExitForUpgrade))
                    desktop.PresentWindow();
            }), null, Timeout.Infinite, false);
        SessionEnding += (_, _) => desktop.AllowExit();
        desktop.Show();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _listener?.Unregister(null);
        _instance?.Dispose();
        base.OnExit(e);
    }
}

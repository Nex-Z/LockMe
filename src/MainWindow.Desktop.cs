using System.ComponentModel;
using System.Drawing;
using System.Windows;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

namespace LockMe;

public partial class MainWindow
{
    private readonly string _preferencesPath;
    private DesktopSettings _settings;
    private readonly Journal _journal;
    private readonly DispatcherTimer _returnTimer = new(DispatcherPriority.Background);
    private bool _settingsFailed, _fromLogin, _exiting, _explainedTray;
    private bool _fromUpgrade, _restoring, _lockOnlyPending, _managingApproval, _normalLaunch;
    private Forms.NotifyIcon? _tray;
    private Forms.ContextMenuStrip? _trayMenu;
    private Icon? _icon;
    private DeviceOptions CurrentOptions => new(_pace, _real, _unlockMode);

    private void RememberDevice()
    {
        if (Selected is not Device device) return;
        if (_settings.SelectedId == DesktopSettings.Id(device.Key) && _settings.For(device.Key) == CurrentOptions) return;
        _settings.Remember(device.Key, CurrentOptions);
        _settingsFailed = !_settings.Save(_preferencesPath);
        if (_settingsFailed) UpdateView();
    }

    private bool StartupReady => Selected is { } device &&
        (_fromUpgrade ? _settings.SelectedId == DesktopSettings.Id(device.Key) && _settings.For(device.Key) == CurrentOptions :
            _settings.MayResume(device.Key, CurrentOptions, !CurrentOptions.NeedsAuthorization ||
                Enrollment.Available(device.Key, AccountCompatibility.Read()))) &&
        StartButton.IsEnabled && _adapter == "已开启" && PaceSeconds == _pace && (!_real || CanProtect);

    private async Task RestoreOnLogin()
    {
        try
        {
            if (_settingsFailed || _learningDirectory != null) return;
            if (_fromUpgrade)
            {
                if (_settings.SelectedId == null) return;
            }
            else if (_settings.ResumeId == null || LoginStartup.Check() != LoginStartup.Status.Enabled) return;
            // Bluetooth may enumerate after the Windows desktop starts. Retry
            // only during startup, and never over a user-initiated interaction.
            foreach (var seconds in new[] { 3, 6, 10 })
            {
                if (StartupReady) break;
                Hint.Text = "等待启动设备和蓝牙就绪，稍后重试。手动操作窗口将取消自动开始。";
                await Task.Delay(TimeSpan.FromSeconds(seconds));
                if (!_fromLogin || _closed || _session.Running || _loading) return;
                await ReloadDevices();
                if (!_fromLogin || _closed || _session.Running) return;
            }
            if (!StartupReady || (!_fromUpgrade && LoginStartup.Check() != LoginStartup.Status.Enabled))
            {
                _stopReason = "未能自动开始。请检查设备、蓝牙及本机会话，再手动开始检测。";
                Hint.Text = _stopReason;
                return;
            }
            _restoring = true;
            ToggleTest(this, new RoutedEventArgs());
            if (_session.Running && _settings.Background && !_lockOnlyPending && !_fromUpgrade && !_normalLaunch)
                HideToTray();
        }
        finally { _fromLogin = _fromUpgrade = _restoring = false; }
    }

    // Use one deadline during the short return countdown. This avoids
    // increasing BLE scan frequency or running a fast timer while idle.
    private void ScheduleReturn()
    {
        _returnTimer.Stop();
        if (!_session.Running || _session.Primary.Detector is not
            { State: Phase.Returning, NextDeadline: { } deadline }) return;
        var delay = (deadline - DateTimeOffset.Now).TotalMilliseconds;
        _returnTimer.Interval = TimeSpan.FromMilliseconds(Math.Clamp(Math.Ceiling(delay), 1, 5000));
        _returnTimer.Start();
    }

    private void ReturnDue(object? sender, EventArgs args)
    {
        _returnTimer.Stop();
        if (_closed || !_session.Running || _monitor == null) return;
        var now = DateTimeOffset.Now;
        _session.Advance(now);
        ProcessAutomation(now, sampled: false);
        ScheduleReturn();
        UpdateView();
    }

    private void CreateTray()
    {
        try
        {
            _icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!);
            if (_icon == null) return;
            _trayMenu = new Forms.ContextMenuStrip();
            _trayMenu.Items.Add("打开 LockMe", null, (_, _) => PresentWindow());
            _trayMenu.Items.Add("历史记录", null, (_, _) =>
            {
                PresentWindow();
                if (IsEnabled) OpenHistory(this, new RoutedEventArgs());
            });
            _trayMenu.Items.Add(new Forms.ToolStripSeparator());
            _trayMenu.Items.Add("退出 LockMe", null, (_, _) =>
            {
                PresentWindow();
                if (!IsEnabled) return;
                if (_session.Running && MessageBox.Show(this, "退出将停止当前检测和保护，确定退出？", "退出 LockMe",
                    MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK)
                    return;
                AllowExit();
                Close();
            });
            _tray = new Forms.NotifyIcon { Icon = _icon, Text = "LockMe", ContextMenuStrip = _trayMenu, Visible = true };
            _tray.MouseClick += (_, e) => { if (e.Button == Forms.MouseButtons.Left) PresentWindow(); };
            _tray.BalloonTipClicked += (_, _) => PresentWindow();
        }
        catch (Exception e) when (e is ArgumentException or Win32Exception or InvalidOperationException or System.IO.IOException)
        {
            DisposeTray();
        }
    }

    private void UpdateTray()
    {
        if (_tray == null) return;
        string state = !_session.Running ? "未检测" :
            _lockOnlyPending ? "仅锁屏，待授权" :
            _session.RealMode ? _unlockWarning != null ? "自动解锁已暂停" : SimStatus.Text : "仅模拟";
        string text = "LockMe · " + state + (_session.Running ? " · " + PhaseTitle.Text : "");
        if (_tray.Text != text) _tray.Text = text;
    }

    private void DisposeTray()
    {
        _tray?.Dispose();
        _tray = null;
        _trayMenu?.Dispose();
        _icon?.Dispose();
    }

    internal void PresentWindow()
    {
        if (_closed) return;
        _fromLogin = false;
        if (!IsVisible) Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        UpdateView();
    }

    private bool HideToTray()
    {
        if (_tray == null) return false;
        Hide();
        if (!_explainedTray)
        {
            _explainedTray = true;
            _tray.ShowBalloonTip(4000, "LockMe 正在后台运行", "单击托盘图标打开窗口，右键可以退出。",
                Forms.ToolTipIcon.Info);
        }
        return true;
    }

    internal void AllowExit() => _exiting = true;

    protected override void OnClosing(CancelEventArgs e)
    {
        base.OnClosing(e);
        if (!e.Cancel && !_exiting && _session.Running && _settings.Background && HideToTray()) e.Cancel = true;
    }

    private void OpenSettings(object sender, RoutedEventArgs e)
    {
        var dialog = new SettingsWindow(_settings, Selected, CurrentOptions, _learningDirectory != null, _rules,
            _preferencesPath) { Owner = this };
        if (dialog.ShowDialog() != true || dialog.Saved == null) return;
        _settings = dialog.Saved;
        _settingsFailed = false;
        _journal.RetentionDays = _settings.KeepDays;
        UpdateControls();
        UpdateView();
    }

    private void OpenHistory(object sender, RoutedEventArgs e)
    {
        new HistoryWindow(_journal) { Owner = this }.ShowDialog();
        UpdateView();
    }
}

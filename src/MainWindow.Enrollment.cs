using System.Security;
using System.Security.Cryptography;
using System.Windows;

namespace LockMe;

public partial class MainWindow
{
    private void ReportUnlock(string label, string info)
    {
        if (label == "自动解锁暂停") _unlockWarning = info;
        _session.Add(new(DateTimeOffset.Now, label, info, "#91611D", Mode: "本机认证"));
    }

    private bool TryAuthorizedRun()
    {
        if (_learningDirectory != null || Selected == null ||
            (_unlockMode == UnlockMode.OnWake && _windows?.DisplayMonitoring != true)) return false;
        try
        {
            using var ticket = Enrollment.Ticket(Selected.Key, AccountCompatibility.Read());
            if (ticket == null) return false;
            _authorization = new UnlockSession(ticket, ReportUnlock, enrolled: true);
            return true;
        }
        catch (Exception e) when (e is UnauthorizedAccessException or SecurityException or
            System.ComponentModel.Win32Exception or InvalidOperationException or ArgumentException or
            System.IO.IOException or CryptographicException) { return false; }
    }

    private void UpdateEnrollment()
    {
        var info = _learningDirectory == null ? Enrollment.Read() : null;
        EnrollmentButton.IsEnabled = !_loading && !_managingApproval && (Selected != null || info != null);
        EnrollmentLabel.Text = info == null ? "一次授权" : info.State == 1 ? "管理授权" : "授权暂停";
        EnrollmentButton.ToolTip = info == null ? "授权本机自动解锁，可同时开启手机靠近时的开机登录"
            : info.Status + (info.Boot ? " · 已选开机登录" : " · 仅解锁") + " · 点击查看或撤销";
    }

    private async void ManageEnrollment(object sender, RoutedEventArgs e)
    {
        if (_learningDirectory != null || _managingApproval || _loading || _osLocked ||
            _actions?.LockPending == true || _authorization?.Pending == true) return;
        _fromLogin = false;
        var approval = Enrollment.Read();
        var device = Selected;
        bool revoke = approval != null;
        if (approval != null)
        {
            if (approval.Owner != Enrollment.UserSid())
            {
                MessageBox.Show(this, "请由完成本机授权的 Windows 账户管理此授权。", "管理授权");
                return;
            }
            var matches = device != null && DesktopSettings.Id(device.Key) == approval.DeviceId;
            string detail = (matches ? "当前设备" : "其他已配对设备") +
                (approval.Boot ? " · 开机登录与自动解锁" : " · 仅自动解锁") +
                "\n" + approval.Status + "\n\n如需更换设备或密码，请先撤销，再重新授权。" +
                "\n继续撤销将停止当前检测并请求管理员确认。";
            if (MessageBox.Show(this, detail + "\n\n要继续撤销吗？", "管理授权",
                MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) != MessageBoxResult.Yes) return;
        }
        else
        {
            if (device == null || !CurrentOptions.NeedsAuthorization)
            {
                MessageBox.Show(this, "请先选择设备，再从锁屏模式选择「主动解锁」或「亮屏解锁」。", "一次授权");
                return;
            }
            if (!CanProtect || !AccountCompatibility.Read().CanTryPassword ||
                !SignInComponent.Persistent.Bundled || _unlockMode == UnlockMode.OnWake && _windows?.DisplayMonitoring != true)
            {
                MessageBox.Show(this, "当前本机会话、屏幕监控、蓝牙或账户密码登录条件未满足。请检查锁屏模式中的账户状态。", "暂时无法授权");
                return;
            }
            RememberDevice();
            if (_settingsFailed) { MessageBox.Show(this, "请先保存当前设备设置。", "一次授权"); return; }
        }

        bool resume = _session.Running;
        if (resume) StopMonitoring();
        _managingApproval = true;
        IsEnabled = false;
        int code;
        try { code = await Enrollment.ManageAsync(device, _rules, revoke); }
        finally { IsEnabled = true; _managingApproval = false; }
        if (_closed) return;
        Activate();
        bool success = code == 0 || revoke && code == 26;
        if (success)
        {
            if (revoke)
            {
                if (_settings.ResumeId == _settings.ApprovedTarget) _settings.SetResume(null);
                _settings.ApprovedTarget = null;
                _stopReason = "已撤销长期授权，自动锁屏已停止。";
            }
            else if (device != null)
            {
                _settings.Remember(device.Key, CurrentOptions);
                _settings.ApprovedTarget = DesktopSettings.Id(device.Key);
                _settings.SetResume(device.Key);
            }
            _settingsFailed = !_settings.Save(_preferencesPath);
            if (!revoke && (_settingsFailed || !LoginStartup.Set(true)))
                MessageBox.Show(this, "已保存授权，但未能保存自动启动选项。请在设置中核对登录启动项。", "自动运行未配置");
        }
        if (code != 0 && code != 1223)
        {
            var reason = code switch
            {
                5 => "请使用同一个 Windows 管理员账户批准授权，或先移除旧授权。",
                21 => "无法再次确认所选设备，请刷新配对列表后重试。",
                22 => "账户、桌面会话或检测模式发生变化，请检查后重试。",
                24 => "未能安装配套登录组件。请检查 Windows 应用控制策略。",
                25 => "开机服务安装失败，已取消新授权。请在设置中检查是否已有其他版本的服务。",
                26 => "已删除授权，部分组件仍被占用，请重启后核对。",
                _ => $"操作未完成（{code}）。请检查权限和安装文件。"
            };
            MessageBox.Show(this, reason, "管理授权", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        UpdateControls();
        UpdateView();
        if ((success ? !revoke : resume) && CanProtect && StartButton.IsEnabled && !_session.Running &&
            device != null && Selected?.Key == device.Key)
        {
            _restoring = true;
            try { ToggleTest(this, new RoutedEventArgs()); }
            finally { _restoring = false; }
        }
        if (success && !revoke && _session.Running && !_lockOnlyPending)
            MessageBox.Show(this, "已开启长期授权和离开锁屏。请等到「保护中」再离开。若已选择开机登录，可用「重启」验证首次登录。", "授权完成");
    }
}

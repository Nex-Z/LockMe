using System.IO;
using System.Windows;

namespace LockMe;

// A strong reading must be corroborated before the detector can arm Windows
// actions. Never reuse evidence from before a session change or detector reset.
internal sealed class NearEvidence
{
    private readonly StrongEvidence _strong = new();
    internal int Count => _strong.Count;

    public void Clear() => _strong.Clear();

    public bool Update(DateTimeOffset now, Policy rules, Phase phase, int? raw, int? filtered)
    {
        if (phase is Phase.Waiting or Phase.Away or Phase.Leaving) Clear();
        else
        {
            _strong.Expire(now, rules);
            if (raw is int dbm) _strong.Observe(now, rules, dbm, filtered, Math.Max(2, rules.Hits));
        }

        return phase == Phase.Present && filtered >= rules.Threshold &&
            _strong.Count >= Math.Max(2, rules.Hits) && Session.Recent(now, _strong.Last, 6);
    }
}

public partial class MainWindow
{
    private readonly string? _learningDirectory;
    private readonly Dictionary<ulong, AdaptiveLearning> _profiles = [];
    private AdaptiveLearning? _learning;
    private WindowsSession? _windows;
    private LockCoordinator? _actions;
    private readonly NearEvidence _near = new();
    private Mutex? _lockLease;
    private bool _real, _learningSaveFailed, _osLocked;
    private UnlockMode _unlockMode;
    private UnlockSession? _authorization;
    private string? _unlockWarning;
    private string ModeDescription => _unlockMode switch
    {
        UnlockMode.Active => "主动解锁",
        UnlockMode.OnWake => "亮屏解锁",
        _ => "手动登录"
    };
    private string? _stopReason;
    private DateTimeOffset _adapterChecked, _checkpoint, _nextEvaluation;
    private ulong? _selectedKey;
    internal string ScreenStatus => _windows?.DisplayState switch
    {
        WindowsSession.MonitorState.On => "亮屏",
        WindowsSession.MonitorState.Dimmed => "亮屏（已变暗）",
        WindowsSession.MonitorState.Off => "熄屏",
        _ => "未知"
    };
    internal bool CanProtect => _windows is { Available: true, Local: true, Locked: false, IdleSeconds: not null }
        && _adapter == "已开启";

    private void ConnectWindows()
    {
        _windows = new WindowsSession(this);
        _windows.LockChanged += SessionChanged;
        _windows.Interrupted += SessionInterrupted;
        _windows.BeginUnlock = () => _authorization?.Begin() == true;
        _windows.DisplayChanged += on =>
        {
            if (!_real || !_session.Running || _monitor == null) return;
            _session.Add(new(DateTimeOffset.Now, "显示变化", ScreenStatus, Mode: "系统保护"));
            if (!_osLocked) return;
            if (!on && _unlockMode == UnlockMode.OnWake && _authorization?.Pending == true)
            {
                _authorization.EndLock();
                _session.Add(new(DateTimeOffset.Now, "屏幕熄灭", "已停止等待本次请求，已提交的验证由 Windows 处理", Mode: "系统保护"));
            }
            _actions?.OnDisplayChange(DateTimeOffset.Now, on);
        };
        _actions = new LockCoordinator(_windows, (label, message) =>
            _session.Add(new(DateTimeOffset.Now, label, message, "#91611D", Mode: "系统保护")));
    }

    private void SessionChanged(bool locked)
    {
        if (_closed || !_session.Running || _monitor == null || locked == _osLocked) return;
        _osLocked = locked;
        var now = DateTimeOffset.Now;
        _near.Clear();
        // Automatic sign-in depends on signal strength. Do not feed its own
        // decision back as independent proof that the user really returned.
        bool independent = _authorization?.Pending != true;
        if (locked) _authorization?.EndLock();
        else _authorization?.OnUnlocked();
        _session.SystemTransition(now, locked);
        if (!locked && independent) _learning?.ObserveUnlock(now);
        _actions?.OnSessionChange(locked);
        UpdateView();
    }

    private void SessionInterrupted()
    {
        if (_closed || !_session.Running || _monitor == null) return;
        _stopReason = "电脑休眠或本机会话变化，已停止检测。请重新开始。";
        _session.Add(new(DateTimeOffset.Now, "会话中断", _stopReason, "#B45309"));
        StopMonitoring();
    }

    private void SelectProfile(Device? device)
    {
        if (_selectedKey != device?.Key)
        {
            _selectedKey = device?.Key;
            _stopReason = null;
            _learningSaveFailed = false;
            DeviceOptions saved = device == null ? new() : _settings.For(device.Key);
            _real = saved.Real;
            _unlockMode = saved.Mode;
            _pace = saved.Pace;
            foreach (var item in Pace.ContextMenu!.Items.OfType<System.Windows.Controls.MenuItem>())
                item.IsChecked = (string)item.Tag == _pace.ToString();
        }
        _learning = null;
        if (device != null)
        {
            if (!_profiles.TryGetValue(device.Key, out _learning))
                _profiles[device.Key] = _learning = AdaptiveLearning.Load(device.Key,
                    RuleFile.LoadForDevice(device.Key), _learningDirectory);
        }
        _rules = _learning?.Effective ?? new Policy();
    }

    private void ChooseMode(object sender, RoutedEventArgs e)
    {
        if (_session.Running) return;
        var device = Selected;
        while (true)
        {
            var dialog = new ModeWindow(device?.Name ?? "尚未选择设备", _rules, _real, _unlockMode, device != null && CanProtect,
                AccountCompatibility.Read(), SignInComponent.Installed, _windows?.DisplayMonitoring == true,
                SignInComponent.Persistent.Bundled) { Owner = this };
            if (SignInComponent.Registered && !SignInComponent.Installed)
            {
                dialog.InstallButton.Content = "移除登录组件";
                dialog.InstallButton.IsEnabled = true;
                dialog.ComponentHint.Text = "登录组件与当前版本不匹配，请先移除原组件。";
            }
            else if (!SignInComponent.Bundled)
            {
                dialog.InstallButton.IsEnabled = false;
                dialog.ComponentHint.Text = "当前构建未包含登录组件，请使用完整发布版。";
            }
            if (dialog.ShowDialog() != true) return;
            if (!dialog.ManageComponent)
            {
                _real = dialog.UseWindows;
                _unlockMode = dialog.SelectedMode;
                RememberDevice();
                _stopReason = null;
                break;
            }
            if (SignInComponent.Manage(this))
            {
                _unlockMode = UnlockMode.Manual;
                RememberDevice();
                UpdateControls();
            }
        }
        UpdateControls();
        UpdateView();
    }

    private void OpenLearning(object sender, RoutedEventArgs e)
    {
        if (Selected is not Device device || _learning == null) return;
        var dialog = new LearningWindow(device.Name, _learning, _session.Running) { Owner = this };
        if (dialog.ShowDialog() != true) return;
        SaveLearning();
        if (!_session.Running)
        {
            _rules = _learning.Effective;
            ShowRules();
        }
        else
            _session.Add(new(DateTimeOffset.Now, "学习设置", LearningSummary, Mode: "自动学习"));
        UpdateControls();
        UpdateView();
    }

    private string LearningSummary => _learning is not { Enabled: true } model ? "已暂停" :
        $"本机学习 · 离开阈值{(model.AutoLock ? "自动" : "固定")} · 返回阈值{(model.AutoReturn ? "自动" : "固定")}";

    private void UpdateLearningLabel()
    {
        LearningLabel.Text = _learning switch
        {
            null => "选择设备",
            { Enabled: false } => "已暂停",
            { Samples: 0 } => _session.Running ? "等待信号" : "已开启",
            _ => $"{_learning.Samples:N0} 次"
        };
        LearningButton.ToolTip = _learning == null ? "选择设备后管理自动学习" : _learning.Status;
    }

    private void SaveLearning()
    {
        if (_learning != null) _learningSaveFailed = !_learning.Save();
    }

    private bool PrepareRun()
    {
        if (!_real) return true;
        if (!CanProtect)
        {
            MessageBox.Show(this, "无法确认本机会话或蓝牙状态。请在已解锁的本机桌面打开蓝牙后重试，或切换到仅模拟。",
                "无法启用真实锁屏", MessageBoxButton.OK, MessageBoxImage.Warning);
            return false;
        }

        // Other simulated runs are harmless. Only one instance in this logon
        // session may control the workstation.
        bool acquired = false;
        try
        {
            _lockLease = new Mutex(false, @"Local\LockMe.WindowsLock");
            acquired = _lockLease.WaitOne(0);
        }
        catch (AbandonedMutexException) { acquired = true; }
        catch (Exception e) when (e is UnauthorizedAccessException or IOException or WaitHandleCannotBeOpenedException) { }
        if (acquired)
        {
            _lockOnlyPending = false;
            if (_unlockMode == UnlockMode.Manual || TryAuthorizedRun()) return true;
            if (_restoring)
            {
                // The selected mode stays intact, but the coordinator receives
                // Manual until the user has finished enrolling this device.
                _lockOnlyPending = true;
                return true;
            }
            if (AuthorizeRun()) return true;
            _lockLease!.ReleaseMutex();
            _lockLease.Dispose();
            _lockLease = null;
            return false;
        }
        _lockLease?.Dispose();
        _lockLease = null;
        MessageBox.Show(this, "无法独占本机会话的锁屏操作。请检查其他 LockMe 窗口是否已启用真实锁屏。",
            "无法启用真实锁屏", MessageBoxButton.OK, MessageBoxImage.Warning);
        return false;
    }

    private bool AuthorizeRun()
    {
        var account = AccountCompatibility.Read();
        if (!SignInComponent.Installed || !account.CanTryPassword ||
            (_unlockMode == UnlockMode.OnWake && _windows?.DisplayMonitoring != true))
        {
            MessageBox.Show(this, "请检查账户和屏幕监控状态。可在主窗口点击「一次授权」，或在锁屏模式中安装临时登录组件。", "无法启用自动解锁");
            return false;
        }
        var dialog = new ConsentWindow(Selected!.Name, _unlockMode, account) { Owner = this };
        try
        {
            if (dialog.ShowDialog() != true || !CanProtect || !SignInComponent.Installed) return false;
            using var secret = dialog.Authorization.SecurePassword;
            _authorization = new UnlockSession(secret, ReportUnlock);
            return true;
        }
        catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or UnauthorizedAccessException
            or System.Security.SecurityException or InvalidOperationException or ArgumentException)
        {
            MessageBox.Show(this, "无法建立本机会话的授权通道，未开始检测。请使用原有登录方式。", "无法授权");
            return false;
        }
        finally { dialog.Authorization.Clear(); }
    }

    private void StartAutomation()
    {
        _near.Clear();
        _stopReason = null;
        _osLocked = false;
        _checkpoint = DateTimeOffset.Now;
        _nextEvaluation = _checkpoint.AddMinutes(1);
        _session.Add(new(_checkpoint, "学习设置", LearningSummary, Mode: "自动学习"));
        _unlockWarning = null;
        if (_real) _session.Add(new(_checkpoint, "解锁策略", (_lockOnlyPending ? "待授权 · 仅手动登录" : ModeDescription) +
            $" · 当前屏幕状态为{ScreenStatus}", Mode: "系统保护"));
        _actions?.Start(_real, _lockOnlyPending ? UnlockMode.Manual : _unlockMode);
    }

    private void StopAutomation()
    {
        _lockOnlyPending = false;
        _actions?.Stop();
        _authorization?.Dispose();
        _authorization = null;
        if (_lockLease != null)
        {
            _lockLease.ReleaseMutex();
            _lockLease.Dispose();
            _lockLease = null;
        }
        if (_learning == null || _monitor == null) return;
        _learning.EndSession();
        // A run may end before the next safe evaluation. Keep this run's
        // recorded rules intact and use the new values only on the next run.
        var now = DateTimeOffset.Now;
        if (_session.Samples > 0 && _learning.Evaluate(now))
            _session.Add(new(now, "阈值调整", $"下轮生效 · {_learning.History[0]}", Mode: "自动学习"));
        SaveLearning();
        _rules = _learning.Effective;
        ShowRules();
    }

    private void ProcessAutomation(DateTimeOffset now, bool sampled)
    {
        if (_monitor == null || !_session.Running || _windows == null || _actions == null) return;
        var detector = _session.Primary.Detector;
        var raw = sampled ? _session.Rssi : null;
        bool healthy = _adapter == "已开启" && Session.Recent(now, _adapterChecked, 12) && _monitor.Listening;
        if (_real)
        {
            if (!healthy) _near.Clear();
            bool near = healthy && _near.Update(now, _session.Rules, detector.State, raw, detector.Filtered);
            bool strong = sampled && raw >= _session.Rules.Threshold &&
                (_actions.WakeTime == null || _session.LastSignal >= _actions.WakeTime);
            _actions.Tick(now, detector.State == Phase.Away, near, healthy, newStrong: strong);
            if (_authorization?.Pending == true)
                _authorization.Advance(healthy && near && _windows.Local && _osLocked && _windows.Locked &&
                    (_unlockMode != UnlockMode.OnWake || _windows.DisplayOn == true));
            if (!_actions.Enabled)
            {
                _stopReason = _actions.Status;
                StopMonitoring();
                return;
            }
        }

        if (_learning is not { Enabled: true } model) return;
        if (!healthy || !_windows.Local || _windows.IdleSeconds is not double idle)
        {
            model.EndSession();
            return;
        }
        bool active = idle <= 5 && !_osLocked && !_windows.Locked;
        model.Observe(now, raw, sampled ? detector.Filtered : null, active);
        // Only retune while the user is present. Never move the goalposts in
        // the middle of a departure, an unlock countdown or an OS lock.
        bool changed = false;
        if (now >= _nextEvaluation && active && detector.CanRetune && _session.Comparison?.Detector.CanRetune != false)
        {
            _nextEvaluation = now.AddMinutes(1);
            changed = model.Evaluate(now) && _session.Retune(now, model.Effective);
            if (changed)
            {
                _rules = model.Effective;
                _near.Clear();
                _actions.ReconfirmPresence();
                ShowRules();
            }
        }
        if (!changed && (now - _checkpoint).TotalSeconds < 60) return;
        _checkpoint = now;
        SaveLearning();
    }
}

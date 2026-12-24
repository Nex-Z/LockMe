using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

namespace LockMe;

public partial class MainWindow : Window
{
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly Dictionary<ulong, Session> _sessions = [];
    private Session _session = new();
    internal Session CurrentSession => _session;
    private Device? Selected => DeviceList.SelectedItem as Device;
    private RadioMonitor? _monitor;
    private int _pace, _runId, _updates;
    private string _adapter = "状态未知";
    private bool _loading = true, _closed, _probing, _checking;
    private static readonly Brush Green = BrushFor("#0D9488"), Amber = BrushFor("#D97706"),
        Slate = BrushFor("#A2B0C4"), Red = BrushFor("#CA4545"), Blue = BrushFor("#2563EB");
    private const string DefaultHint = "选择已配对的设备就能直接开始检测。找不到设备时，可先在 Windows 中配对再刷新。";
    private Policy _rules = new();
    private static Brush BrushFor(string hex) => (Brush)new BrushConverter().ConvertFromString(hex)!;

    public MainWindow() : this(null) { }

    [DllImport("dwmapi.dll", ExactSpelling = true)]
    private static extern int DwmSetWindowAttribute(nint hwnd, int attribute, in int value, int size);

    protected override void OnSourceInitialized(EventArgs e)
    {
        base.OnSourceInitialized(e);
        // Let the compositor handle the outer shadow and snapped/maximized edges.
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000) || SystemParameters.HighContrast) return;
        const int cornerPreference = 33, round = 2;
        _ = DwmSetWindowAttribute(new WindowInteropHelper(this).Handle, cornerPreference, round, sizeof(int));
    }

    internal MainWindow(string? learningDirectory, bool login = false, bool upgrade = false)
    {
        _learningDirectory = learningDirectory;
        _fromUpgrade = upgrade;
        _fromLogin = login || upgrade;
        string root = learningDirectory ?? System.IO.Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LockMe");
        _preferencesPath = System.IO.Path.Combine(root, "settings.json");
        _settings = DesktopSettings.Load(_preferencesPath, out _settingsFailed);
        _normalLaunch = !login && !upgrade;
        if (_normalLaunch && learningDirectory == null && _settings.ApprovedTarget != null &&
            _settings.ApprovedTarget == _settings.SelectedId && _settings.SelectedId == _settings.ResumeId)
            _fromLogin = true;
        _journal = new Journal(System.IO.Path.Combine(root, "logs"), _settings.KeepDays);
        InitializeComponent();
        _returnTimer.Tick += ReturnDue;
        PreviewMouseDown += (_, _) => _fromLogin = false;
        PreviewKeyDown += (_, _) => _fromLogin = false;
        ShowRules();
        SwitchView();
        Width = Math.Min(Width, SystemParameters.WorkArea.Width - 30);
        Height = Math.Min(Height, SystemParameters.WorkArea.Height - 30);
        _timer.Tick += Tick;
        StateChanged += (_, _) =>
        {
            bool max = WindowState == WindowState.Maximized;
            Frame.Margin = new Thickness(max ? 7 : 0);
            SizeButton.Content = max ? "\uE923" : "\uE922";
        };
    }

    private async void WindowLoaded(object sender, RoutedEventArgs e)
    {
        if (_windows != null || _closed) return;
        if (_learningDirectory == null) CreateTray();
        ConnectWindows();
        _timer.Start();
        UpdateView();
        await ReloadDevices();
        if (!_closed && _fromLogin) await RestoreOnLogin();
    }

    private void WindowClosed(object? sender, EventArgs e)
    {
        _closed = true;
        _timer.Stop();
        _returnTimer.Stop();
        StopMonitoring();
        _windows?.Dispose();
        _journal.Dispose();
        DisposeTray();
    }

    private void CloseWindow(object sender, RoutedEventArgs e) => Close();
    private void Minimize(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;
    private void Maximize(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private async void Refresh(object sender, RoutedEventArgs e) => await ReloadDevices();

    private async Task ReloadDevices()
    {
        if (_session.Running) return;
        ulong? old = Selected?.Key;
        _loading = true;
        UpdateControls();
        ListMessage.Text = "正在读取设备…";
        ListMessage.Visibility = Visibility.Visible;
        DeviceList.ItemsSource = null;
        var radio = Task.Run(RadioMonitor.PairedAsync);
        var legacy = Task.Run(ClassicBluetooth.Paired);
        var adapter = CheckAdapter();
        string warning = "";
        IReadOnlyList<RadioDevice> endpoints = [];
        IReadOnlyList<ClassicDevice> classic = [];
        try { endpoints = await radio.WaitAsync(TimeSpan.FromSeconds(8)); }
        catch { warning = "系统设备列表读取失败，请刷新重试"; }
        try { classic = await legacy.WaitAsync(TimeSpan.FromSeconds(5)); }
        catch { warning = "无法读取经典蓝牙设备，请检查蓝牙后刷新"; }
        await adapter;
        if (_closed) return;
        var devices = Device.Merge(endpoints, classic);
        DeviceList.ItemsSource = devices;
        DeviceCount.Text = devices.Length.ToString();
        ListMessage.Text = warning != "" ? warning : _adapter == "已关闭" ? "请打开蓝牙后刷新"
            : _adapter == "无适配器" ? "没有找到蓝牙适配器" : "尚无已配对的蓝牙设备";
        ListMessage.Visibility = devices.Length > 0 ? Visibility.Collapsed : Visibility.Visible;
        DeviceList.SelectedItem = _settings.Choose(devices, old, _fromLogin && !_fromUpgrade);
        _loading = false;
        ShowSelected();
        if (warning != "") Footnote.Text = warning;
    }

    private async Task CheckAdapter()
    {
        if (_checking) return;
        _checking = true;
        string state;
        try { state = await Task.Run(RadioMonitor.AdapterStateAsync).WaitAsync(TimeSpan.FromSeconds(4)); }
        catch { state = "状态未知"; }
        _checking = false;
        if (_closed) return;
        _adapter = state;
        _adapterChecked = DateTimeOffset.Now;
        AdapterDot.Fill = state == "已开启" ? Green : Amber;
        AdapterText.Text = "蓝牙" + (state == "无适配器" ? "适配器未找到" : state);
        if ((state is "已关闭" or "无适配器") && _session.Running)
        {
            _stopReason = "蓝牙已中断，检测已停止。请检查系统蓝牙设置，刷新后重新开始。";
            _session.Add(new(DateTimeOffset.Now, "蓝牙中断", _stopReason, "#B45309"));
            StopMonitoring();
        }
        UpdateControls();
    }

    private void PairDevice(object sender, RoutedEventArgs e)
    {
        try { Process.Start(new ProcessStartInfo("ms-settings:bluetooth") { UseShellExecute = true }); }
        catch { MessageBox.Show(this, "请在 Windows 设置中打开「蓝牙和设备」。", "打开蓝牙设置"); }
    }

    private void DeviceSelected(object sender, SelectionChangedEventArgs e)
    {
        if (!_loading && !_session.Running)
        {
            ShowSelected();
            RememberDevice();
        }
    }

    private void ShowSelected()
    {
        var device = Selected;
        SelectProfile(device);
        if (device == null)
        {
            _session = new();
        }
        else
        {
            if (!_sessions.TryGetValue(device.Key, out var existing))
                _sessions[device.Key] = existing = new Session();
            _session = existing;
        }
        _session.Journal = _journal;
        ShowRules();
        Heading.Text = device?.Name ?? "选择检测设备";
        Heading.ToolTip = device?.Name;
        Description.Text = device == null ? "在左侧选择已配对的手机，或先配对新设备"
            : $"{device.Protocol}   ·   地址尾号 {device.Key & 65535:X4}   ·   已配对";
        Events.ItemsSource = _session.Rows;
        SignalTab.IsChecked = _session.Start.HasValue ? _session.Primary.Passive : PaceSeconds == 0;
        LatencyTab.IsChecked = SignalTab.IsChecked != true;
        UpdateControls();
        UpdateView();
    }

    private void PaceClick(object sender, RoutedEventArgs e)
    {
        Pace.ContextMenu!.PlacementTarget = Pace;
        Pace.ContextMenu.Placement = PlacementMode.Bottom;
        Pace.ContextMenu.IsOpen = true;
    }

    private void SetPace(object sender, RoutedEventArgs e)
    {
        if (_session.Running || e.OriginalSource is not MenuItem item) return;
        _pace = int.Parse((string)item.Tag);
        RememberDevice();
        foreach (var option in Pace.ContextMenu.Items.OfType<MenuItem>())
            option.IsChecked = option == item;
        if (!_session.Start.HasValue)
        {
            SignalTab.IsChecked = _pace == 0;
            LatencyTab.IsChecked = _pace > 0;
        }
        UpdateControls();
        UpdateView();
    }

    private int PaceSeconds => Selected?.Classic is null ? 0 : _pace;

    internal void UpdateControls()
    {
        bool active = _session.Running;
        UpdateEnrollment();
        SettingsButton.IsEnabled = !_loading;
        CloseButton.ToolTip = active && _settings.Background && _tray != null ? "收起到托盘，继续检测" : "退出 LockMe";
        DeviceList.IsEnabled = RefreshButton.IsEnabled = !_loading && !active;
        Pace.IsEnabled = !_loading && !active && Selected?.Classic != null;
        PaceText.Text = PaceSeconds == 0 ? "信号强度" : $"混合 · 每 {_pace} 秒";
        RulesButton.IsEnabled = !_loading && !active && Selected != null;
        ModeButton.IsEnabled = !_loading && !active;
        LearningButton.IsEnabled = !_loading && Selected != null;
        ModeLabel.Text = !_real ? "仅模拟" : _lockOnlyPending ? "仅锁屏" : _unlockMode switch
        {
            UnlockMode.OnWake => "亮屏解锁",
            UnlockMode.Active => "主动解锁",
            _ => "真实锁屏"
        };
        ModeButton.Background = _real ? WarmTint : Brushes.White;
        ModeButton.Foreground = _real ? WarmInk : GreyInk;
        UpdateLearningLabel();
        bool available = !_loading && Selected != null && _adapter is not ("已关闭" or "无适配器");
        CalibrateButton.IsEnabled = available && !active;
        CalibrateButton.ToolTip = active ? "停止检测后可以校准" : Selected == null ? "请先选择设备"
            : CalibrateButton.IsEnabled ? "可选。采集在场和离开两种信号，为当前设备推荐阈值" : "请先打开蓝牙并刷新";
        StartButton.IsEnabled = active || available;
        StartButton.Background = active ? Red : Blue;
        StartIcon.Text = active ? "\uE71A" : "\uE768";
        StartText.Text = active ? "停止检测" : _real ? "启用锁屏" : "开始检测";
        Marks.IsEnabled = active;
        ResetButton.IsEnabled = !active && _session.Rows.Count > 0;
        ExportButton.IsEnabled = _session.Rows.Count > 0;
        Hint.Text = active ? TestHint() : Selected == null ?
            _settings.SelectedId != null && !_loading ? "找不到之前选择的设备。请检查配对状态后刷新，或手动选择其他设备。" : DefaultHint :
            _stopReason != null ? _stopReason :
            _real && _unlockMode != UnlockMode.Manual ? $"已选择{ModeDescription}。长期使用请点右上角的授权按钮。显示「保护中」后再离开。" :
            _real ? "点击「启用锁屏」后，确认设备在场才开始保护。返回后请手动登录。" :
            PaceSeconds == 0 ? "点击「开始检测」即可日常使用。只监听蓝牙广播，无需校准或手动标记。"
            : "混合检测会定时查询设备。若只想按蓝牙广播强弱判断，请切换到「信号强度」。";
    }

    private string TestHint()
    {
        if (_lockOnlyPending)
            return $"已启动离开锁屏。{ModeDescription}尚未启用，请点右上角的授权按钮，完成前需手动登录。";
        if (_session.RealMode)
            return _unlockWarning ?? (_actions?.Status ?? "等待系统状态") + $"。返回策略为{ModeDescription}。";
        if (_session.Interval == 0 && _session.LastSignal == null)
            return _session.Duration(DateTimeOffset.Now).TotalSeconds < 20
                ? "等待这台设备的 BLE 广播。收到首个有效信号后自动开始判断。"
                : "未收到匹配的 BLE 广播。请检查设备和蓝牙，试着让手机亮屏。部分设备不会持续广播。";
        if (_session.Attempts >= 3 && _session.Success == 0 && _session.LastSignal == null)
            return "尚未收到响应。请先把手机放在电脑旁并亮屏，检查配对状态。若仍无响应，导出记录以便排查。";
        if (_session.Primary.Detector.State == Phase.Waiting)
            return "正在等待设备的首个有效信号。";
        if (_session.Samples == 0 && _session.Success >= 3)
            return "能查到设备，但还没有 BLE 读数。模拟解锁需要达标的 BLE 广播，请检查手机条目。";
        if (!_session.Primary.Score.ExpectsAwayMark)
            return "已标记离开。实际回到电脑旁时点击「标记返回」，用于核对模拟结果。";
        if (_session.Primary.Detector.Locked)
            return "当前为模拟锁定。只有返回信号持续达标才会模拟解锁，处于两个阈值之间时保持锁定。";
        return "可最小化窗口继续检测。信号处于两个阈值之间时保持当前状态，单次波动不会直接触发模拟锁屏。";
    }

    private void ToggleTest(object sender, RoutedEventArgs e)
    {
        _fromLogin = false;
        if (_session.Running) { StopMonitoring(); return; }
        if (Selected is not Device device || !StartButton.IsEnabled || !PrepareRun()) return;
        RememberDevice();
        var token = ++_runId;
        _session.Begin(DateTimeOffset.Now, PaceSeconds, _rules, _real);
        StartAutomation();
        SignalTab.IsChecked = true;
        StatsTab.IsChecked = true;
        SwitchView();
        _monitor = new(device.Endpoints,
            sample => Post(token, () =>
            {
                var previous = _session.Primary.Detector.State;
                var before = _session.Samples;
                var now = DateTimeOffset.Now;
                _session.Observe(sample, now);
                if (_session.Samples != before)
                {
                    ProcessAutomation(now, sampled: true);
                    ScheduleReturn();
                }
                if (previous != _session.Primary.Detector.State) UpdateView();
            }),
            msg => Post(token, () => MonitorWarning(msg)));
        try { _monitor.Start(advertisementsOnly: _session.Interval == 0); }
        catch (Exception ex)
        {
            MonitorWarning($"蓝牙监听未能启动 (0x{ex.HResult:X8})");
            if (!_session.Running) return;
        }
        UpdateControls();
        UpdateView();
        if (device.Classic is ulong address && _session.Interval > 0)
            _ = ProbeLoop(token, address, _session.Interval);
    }

    private void MonitorWarning(string message)
    {
        _session.Add(new(DateTimeOffset.Now, "监听提示", message, "#B45309"));
        // In signal-only mode scanner failure must not count as a departure.
        if (_session.Interval != 0 && !_real) return;
        _stopReason = message.TrimEnd('。') + "。已停止检测，请检查蓝牙后重试。";
        StopMonitoring();
    }

    private void Post(int token, Action callback)
    {
        if (Dispatcher.HasShutdownStarted) return;
        Dispatcher.InvokeAsync(() =>
        {
            if (token == _runId && !_closed) callback();
        }, DispatcherPriority.Background);
    }

    private void StopMonitoring()
    {
        if (!_session.Running) return;
        _returnTimer.Stop();
        _runId++;
        _probing = false;
        StopAutomation();
        _monitor?.Dispose();
        _monitor = null;
        _session.Stop(DateTimeOffset.Now);
        if (_closed) return;
        if (!IsVisible && _tray != null)
        {
            _tray.ShowBalloonTip(5000, "LockMe 已停止检测", _stopReason ?? "请打开窗口检查状态。",
                System.Windows.Forms.ToolTipIcon.Warning);
            PresentWindow();
        }
        UpdateControls();
        UpdateView();
    }

    private async Task ProbeLoop(int token, ulong address, int interval)
    {
        while (token == _runId)
        {
            _probing = true;
            var watch = Stopwatch.StartNew();
            ProbeResult result;
            try { result = await Task.Run(() => ClassicBluetooth.Probe(address)); }
            catch (Exception ex) { result = new(false, $"蓝牙查询出错 (0x{ex.HResult:X8})", ex.HResult); }
            if (token != _runId) return;
            _probing = false;
            _session.Probe(DateTimeOffset.Now, result, (int)watch.ElapsedMilliseconds);
            ScheduleReturn();
            UpdateView();
            // Maintain start-to-start cadence when possible, with a minimum backoff after slow queries.
            await Task.Delay(Math.Max(1000, interval * 1000 - (int)watch.ElapsedMilliseconds));
        }
    }

    private void Tick(object? sender, EventArgs e)
    {
        if (++_updates % 5 == 0) _ = CheckAdapter();
        if (_session.Running)
        {
            var now = DateTimeOffset.Now;
            _session.Advance(now);
            ProcessAutomation(now, sampled: false);
            ScheduleReturn();
            UpdateView();
        }
    }

    internal void UpdateView()
    {
        var s = _session;
        if (s.Running)
        {
            Hint.Text = TestHint();
            UpdateLearningLabel();
        }
        var now = s.End ?? DateTimeOffset.Now;
        var hasSignal = Session.Recent(now, s.LastSignal, 8);
        var hasResponse = Session.Recent(now, s.LastResponse, Math.Max(8, s.Interval + 2));
        bool missed = s.LatestProbe.HasValue && !s.LastDuration.HasValue && s.LatestProbe > (s.LastResponse ?? DateTimeOffset.MinValue);
        var seen = s.LastSignal > (s.LastResponse ?? DateTimeOffset.MinValue) ? s.LastSignal : s.LastResponse;
        string since = seen == null ? "" : $"最近响应 · {Math.Max(0, (int)(now - seen.Value).TotalSeconds)} 秒前";
        (Status.Text, Status.Foreground, Status.ToolTip) = !s.Start.HasValue ? ("待检测", Slate, "尚未开始采样")
            : !s.Running ? ("已停止", Slate, seen == null ? "本轮未观察到响应" : $"最后响应 · {seen.Value:HH:mm:ss}")
            : hasSignal || (hasResponse && !missed) ? ("有响应", Green, since)
            : missed ? ("未响应", Amber, seen == null ? "本次未查到服务" : since)
            : _probing ? ("查询中", Blue, seen == null ? "正在等待设备响应" : since)
            : ("监听中", Blue, s.Connected == true ? "系统显示已连接" : "等待新信号");
        bool recentQuery = Session.Recent(now, s.LatestProbe, s.Interval + 3);
        Latency.Text = recentQuery && s.LastDuration.HasValue ? s.LastDuration.Value.ToString() : "—";
        LatencyHint.Text = !s.Start.HasValue ? (Selected != null && PaceSeconds == 0 ? "仅被动监听" : "尚无查询结果")
            : s.Interval == 0 ? "被动监听不发起查询"
            : $"成功 {s.Success} / {s.Attempts} 次" + (_probing ? "  ·  查询中" : "");
        var signal = hasSignal ? s.Primary.Detector.Filtered : null;
        Signal.Text = signal?.ToString() ?? "—";
        (SignalZone.Text, SignalZone.Foreground) = signal == null ? ("", Slate)
            : signal <= s.Rules.WeakThreshold ? ("弱信号", WarmInk)
            : signal >= s.Rules.Threshold ? ("强信号", TealInk) : ("过渡区", Blue);
        SignalHint.Text = !s.Start.HasValue ? "仅限匹配的 BLE 广播" :
            hasSignal ? $"原始 {s.Rssi} dBm · {s.LastSignal:HH:mm:ss}" :
            s.LastSignal.HasValue ? $"最后广播 · {s.LastSignal:HH:mm:ss}" : "未收到匹配的 BLE 广播";
        UpdateSimulation(s);
        NoEvents.Visibility = s.Rows.Count == 0 && LogTab.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        var duration = s.Duration(now);
        Elapsed.Text = $"{(int)duration.TotalHours:00}:{duration.Minutes:00}:{duration.Seconds:00}";
        UpdateTray();
        Footnote.Text = _settingsFailed ? "无法读取或保存本机设置，请打开「设置」重新保存"
            : _journal.Failed ? "部分日志未能保存，请导出当前窗口记录并检查磁盘空间"
            : _journal.CleanupFailed ? "历史日志清理未完成，请检查日志目录"
            : s.Dropped > 0 ? $"窗口保留最近 100,000 条，已略去 {s.Dropped} 条"
            : _learningSaveFailed ? "学习记录未能保存到本机，当前窗口内仍然有效"
            : _lockOnlyPending ? $"{_actions?.Status}   ·   尚未授权自动解锁，锁屏后需手动登录"
            : s.Running && s.RealMode ? $"{_actions?.Status}   ·   已记录 {s.History.Count} 条"
            : s.Running ? $"仅在本机检测，不会锁屏或解锁   ·   已记录 {s.History.Count} 条"
            : s.History.Count > 0 ? $"已记录 {s.History.Count} 条" + (_settings.KeepDays > 0 ? "   ·   可在历史记录中查看" : "   ·   自动保存已关闭")
            : _real ? "尚未启用。确认本机可正常登录后再启用真实锁屏。"
            : "仅在本机检测，不会锁屏或解锁";
        if (IsVisible && WindowState != WindowState.Minimized) RefreshChart(now);
    }

    private void ChangeChart(object sender, RoutedEventArgs e) => RefreshChart(_session.End ?? DateTimeOffset.Now);

    private void RefreshChart(DateTimeOffset now)
    {
        bool signal = SignalTab.IsChecked == true;
        ChartUnit.Text = signal ? "最近 2 分钟 · dBm" : "最近 2 分钟 · ms";
        KeyLine.Fill = signal ? Green : Blue;
        KeyText.Text = signal ? "平滑信号" : "有响应";
        RawKey.Visibility = signal ? Visibility.Visible : Visibility.Collapsed;
        FailKey.Visibility = signal ? Visibility.Collapsed : Visibility.Visible;
        string empty = !_session.Start.HasValue ? "开始检测后，曲线会在这里更新"
            : signal ? "尚未收到与所选设备匹配的 BLE 广播"
            : _session.Interval == 0 ? "仅被动监听时不进行耗时查询"
            : _session.Running ? "等待查询结果…" : "最近 2 分钟没有查询结果";
        var rules = _session.Start.HasValue ? _session.Rules : _rules;
        Timeline.SetData(_session.Points, now, TimeSpan.FromMinutes(2), signal, empty,
            rules.Threshold, rules.WeakThreshold);
    }

    private void AddMark(object sender, RoutedEventArgs e)
    {
        if (!_session.Running) return;
        var now = DateTimeOffset.Now;
        var mark = (string)((Button)sender).Tag;
        int marks = _session.Primary.Score.Marks;
        _session.Mark(now, mark);
        if (_session.Primary.Score.Marks > marks) _learning?.Mark(now, mark == "离开");
        UpdateView();
    }

    private void Reset(object sender, RoutedEventArgs e)
    {
        if (Selected == null || _session.Running) return;
        if (MessageBox.Show(this, "清空当前窗口内此设备的检测记录？本机历史、学习数据和已导出的文件会保留。", "清空记录",
            MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK) return;
        _sessions.Remove(Selected.Key);
        ShowSelected();
    }

    private void Export(object sender, RoutedEventArgs e)
    {
        var dialog = new SaveFileDialog
        {
            Filter = "CSV 文件 (*.csv)|*.csv", FileName = $"LockMe-{DateTime.Now:yyyyMMdd-HHmmss}.csv",
            Title = "导出当前设备的检测记录", DefaultExt = ".csv", AddExtension = true
        };
        if (dialog.ShowDialog(this) != true) return;
        try
        {
            Session.Save(dialog.FileName, _session.History);
            MessageBox.Show(this, $"已导出 {_session.History.Count} 条记录，未包含设备名称和地址。", "导出完成");
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, ex.Message, "导出失败", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }
}

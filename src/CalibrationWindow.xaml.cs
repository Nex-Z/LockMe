using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;
using static LockMe.CalibrationRun;

namespace LockMe;

internal sealed record CalibrationLine(int Index, string Title, string Time, string Count,
    string Median, string Range, string State, bool Active, bool Ready, bool Sparse)
{
    public int Number => Index + 1;
    public string RetryHint => Index == 0
        ? $"补测桌前信号，立即采集 {StepSeconds} 秒。"
        : $"补测离开后的信号，先用 {MoveSeconds} 秒移动，再采集 {StepSeconds} 秒。";
}

public partial class CalibrationWindow : Window
{
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly Device _device;
    private readonly Policy _original;
    private CalibrationRun? _pending, _completed;
    private RadioMonitor? _monitor;
    private CalibrationReport? _report;
    private int _lastSecond = -1;
    internal Policy? Recommended { get; private set; }

    internal CalibrationWindow(Device device, Policy rules)
    {
        InitializeComponent();
        _device = device;
        _original = rules;
        DeviceName.Text = device.Name;
        DeviceName.ToolTip = device.Name;
        Current.Text = $"当前参数    离开 ≤ {rules.WeakThreshold} dBm    ·    返回 ≥ {rules.Threshold} dBm    ·    校准时不会锁屏";
        _timer.Tick += (_, _) => UpdateRun(DateTimeOffset.Now);
        RenderIdle();
    }

    private void Primary(object sender, RoutedEventArgs e)
    {
        if (_pending != null)
        {
            StopListening();
            RenderIdle();
        }
        else if (Recommended != null) DialogResult = true;
        else StartAll(sender, e);
    }

    private void StartAll(object sender, RoutedEventArgs e) => Listen(new(DateTimeOffset.Now));

    private void Retry(object sender, RoutedEventArgs e)
    {
        if (_completed != null && sender is Button { Tag: int index })
            Listen(_completed.Retry(DateTimeOffset.Now, index));
    }

    private void Listen(CalibrationRun run)
    {
        if (_pending != null) return;
        _pending = run;
        _lastSecond = -1;
        var dispatcher = Dispatcher;
        void Post(Action action)
        {
            if (dispatcher.HasShutdownStarted) return;
            dispatcher.InvokeAsync(() => { if (_pending == run) action(); });
        }

        _monitor = new RadioMonitor(_device.Endpoints,
            sample => Post(() => run.Observe(sample, DateTimeOffset.Now)),
            error => Post(() => Failed(error)));
        try
        {
            _monitor.Start(advertisementsOnly: true);
            UpdateRun(DateTimeOffset.Now);
            _timer.Start();
        }
        catch (Exception ex) { Failed($"蓝牙监听无法启动 (0x{ex.HResult:X8})"); }
    }

    private void Failed(string message)
    {
        StopListening();
        RenderIdle();
        MessageBox.Show(this, message + "\n本次采集已停止，请检查蓝牙后重试。", "信号校准",
            MessageBoxButton.OK, MessageBoxImage.Warning);
    }

    private void WindowClosed(object? sender, EventArgs e) => StopListening();

    private void StopListening()
    {
        _pending = null;
        _timer.Stop();
        _monitor?.Dispose();
        _monitor = null;
    }

    private void UpdateRun(DateTimeOffset now)
    {
        if (_pending is not { } run) return;
        if (run.Finished(now))
        {
            StopListening();
            ShowReport(run, now);
            return;
        }
        int elapsed = run.Elapsed(now);
        if (elapsed == _lastSecond) return;
        _lastSecond = elapsed;
        ShowProgress(run, now);
    }

    internal void ShowReport(CalibrationRun run, DateTimeOffset now)
    {
        _report = run.Finish(now);
        _completed = run;
        Recommended = _report is { WeakThreshold: int weak, ReturnThreshold: int back }
            ? _original with { WeakThreshold = weak, Threshold = back } : null;
        RenderIdle();
    }

    private static string FormatSeconds(int n) => TimeSpan.FromSeconds(n).ToString(@"mm\:ss");

    private void RenderIdle()
    {
        bool ready = _report != null;
        bool canApply = Recommended != null;
        PrimaryButton.Content = !ready ? "开始校准" : canApply ? "应用到此设备" : "全部重测";
        RestartButton.Visibility = canApply ? Visibility.Visible : Visibility.Collapsed;
        ExportButton.Visibility = ready ? Visibility.Visible : Visibility.Collapsed;
        Track.Visibility = Visibility.Hidden;
        Banner.Background = !ready ? (Brush)FindResource("CanvasGrey") :
            new SolidColorBrush(canApply ? Color.FromRgb(227, 247, 241) : Color.FromRgb(255, 245, 226));
        StageTitle.Foreground = !ready ? (Brush)FindResource("Ink") :
            new SolidColorBrush(canApply ? Color.FromRgb(5, 107, 88) : Color.FromRgb(154, 79, 5));
        StageTitle.Text = !ready ? $"先在桌前正常使用电脑 {StepSeconds} 秒" :
            canApply ? $"建议阈值     离开 ≤ {Recommended!.WeakThreshold} dBm    ·    返回 ≥ {Recommended.Threshold} dBm"
                : "暂时无法推荐阈值";
        Clock.Text = ready ? "" : $"全程  {FormatSeconds(FullDuration)}";
        if (_report != null)
        {
            Guidance.Text = _report.Explanation + "\n" + (canApply
                ? "应用只更新此设备的两个阈值，其他参数保持不变。直接关闭会保留原设置。"
                : "未更改任何参数。可直接关闭窗口，沿用原设置开始检测。");
            Tip.Text = "常见范围为第 10 至第 90 百分位，单位 dBm。补测只替换该步的样本。\n" +
                $"点击「补测」时重启手机秒表。桌前立即采集，离开时先留出 {MoveSeconds} 秒移动。";
        }
        else
        {
            Guidance.Text = $"点击「开始校准」时同步启动手机秒表。到 {FormatSeconds(StepSeconds)} 时带手机走到希望锁屏的位置。\n" +
                $"{FormatSeconds(CaptureStart(1))} 自动开始第二步。在那里停留 {StepSeconds} 秒，{FormatSeconds(FullDuration)} 后再回来。";
            Tip.Text = $"仅被动监听所选设备的 BLE 广播，每步至少需要 {Calibration.MinimumSamples} 个样本。移动的 {MoveSeconds} 秒不计入样本。\n" +
                "可以跳过校准，关闭窗口后直接使用现有参数开始检测。";
        }
        ShowRows();
    }

    internal void ShowProgress(CalibrationRun run, DateTimeOffset now)
    {
        PrimaryButton.Content = "停止采集";
        ExportButton.Visibility = RestartButton.Visibility = Visibility.Collapsed;
        Banner.Background = new SolidColorBrush(Color.FromRgb(239, 245, 255));
        StageTitle.Foreground = (Brush)FindResource("Ink");
        Track.Visibility = Visibility.Visible;
        int elapsed = run.Elapsed(now), index = run.Step(elapsed);
        int start = CaptureStart(index, run.RetryStep);
        bool moving = elapsed < start;
        int left = (moving ? start : start + StepSeconds) - elapsed;
        Bar.Width = Track.ActualWidth * elapsed / run.Duration;
        StageTitle.Text = (run.RetryStep.HasValue ? "补测" : $"第 {index + 1} / 2 步") + "    " + Positions[index];
        Clock.Text = (moving ? "移动  " : "采集中  ") + FormatSeconds(left);
        if (moving)
        {
            Guidance.Text = "带手机走到希望锁屏的位置，移动期间不计样本。\n" +
                $"秒表到 {FormatSeconds(start)} 时自动开始采集，停留至 {FormatSeconds(run.Duration)} 再返回。";
        }
        else
        {
            string signal = run.Latest(now) is int value ? $"当前信号 {value} dBm" : "正在等待广播";
            string next = index switch
            {
                1 => $"请在原地停留，秒表到 {FormatSeconds(run.Duration)} 时即可返回。",
                0 when elapsed >= StepSeconds / 2 && run.Count(0) == 0 =>
                    "桌前仍无读数。建议停止采集，在主窗口确认设备是否有 BLE 信号。",
                0 when run.RetryStep.HasValue => "请像平时一样使用电脑，倒计时结束后自动更新结果。",
                _ => $"像平时一样使用电脑。秒表到 {FormatSeconds(StepSeconds)} 时，带手机走到希望锁屏的位置。"
            };
            Guidance.Text = $"{signal}，已采集 {run.Count(index)} 个样本。\n{next}";
        }
        Tip.Text = $"总计时 {FormatSeconds(elapsed)} / {FormatSeconds(run.Duration)}    ·    " +
            (run.RetryStep.HasValue ? "只补测选中的一步。中途停止采集会保留上次结果。"
                : $"{FormatSeconds(StepSeconds)} 离开桌前     {FormatSeconds(CaptureStart(1))} 开始停留     {FormatSeconds(FullDuration)} 采集结束");
        ShowRows(run, index, moving);
    }

    private void ShowRows(CalibrationRun? run = null, int index = -1, bool moving = false)
    {
        bool ready = run == null && _report != null;
        TimeHeader.Text = ready ? "采集时长" : "采集时段";
        Steps.ItemsSource = Positions.Select((title, i) =>
        {
            bool active = index == i;
            bool retained = run?.RetryStep is int retry && retry != i;
            var stats = ready || retained ? _report?.Steps[i]
                : i < index || (active && !moving) ? run?.Stats(i) : null;
            int? n = stats?.Count;
            int start = CaptureStart(i, run?.RetryStep);
            string stamp = ready ? $"{StepSeconds} 秒" : retained ? "已保留"
                : $"{FormatSeconds(start)} – {FormatSeconds(start + StepSeconds)}";
            bool sparse = n < Calibration.MinimumSamples;
            string state = active ? (moving ? "移动中" : "采集中")
                : n == null ? "待采集" : n == 0 ? "无信号" : sparse ? "不足" : "完成";
            return new CalibrationLine(i, title, stamp, n?.ToString() ?? "—", stats?.Median?.ToString() ?? "—",
                stats?.P10 == null ? "—" : $"{stats.P10} ～ {stats.P90}", state, active, ready, sparse);
        }).ToList();
    }

    private void ExportReport(object sender, RoutedEventArgs e)
    {
        if (_report == null) return;
        var dialog = new SaveFileDialog
        {
            Title = "导出两步校准结果", DefaultExt = ".csv", Filter = "CSV 文件 (*.csv)|*.csv",
            FileName = $"LockMe-Calibration-{DateTime.Now:yyyyMMdd-HHmmss}.csv"
        };
        if (dialog.ShowDialog(this) != true) return;
        try { CalibrationRun.Export(dialog.FileName, _report); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            MessageBox.Show(this, ex.Message, "导出失败", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }
}

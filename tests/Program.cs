using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using LockMe;

internal static class Program
{
    private static int _checks;
    private static void Verify(bool value, string check)
    {
        if (!value) throw new InvalidOperationException(check);
        _checks++;
    }

    private static Device[] Fixtures()
    {
        Guid common = Guid.NewGuid();
        var devices = Device.Merge(
        [
            new(0x12345678FA31, "测试手机", true, true, false, common),
            new(0x234567899123, "测试手机", false, false, false, common),
            new(0x345678905739, "测试手机", true, false, true, null),
            new(0x45678900B2CC, "测试手表", false, false, false, null)
        ], [new(0x12345678FA31, "测试手机", true, false)]);
        Verify(devices.Length == 3 && devices[0].Endpoints.Count == 2, "Group transports by container, not name");
        Verify(devices[0].Classic.HasValue && devices[0].HasBle, "Dual-mode");
        Verify(devices[2].Classic == null, "LE-only should never use service discovery");
        return devices;
    }

    private static void CheckSession(string dir)
    {
        var s = new Session();
        var now = DateTimeOffset.Now;
        s.Begin(now, 5);
        s.Observe(new(now.AddMinutes(-2), -62, null, true, "BLE"), now);
        s.Observe(new(now, -127, null, true, "BLE"), now);
        s.Observe(new(now, null, true, null, "AEP"), now);
        Verify(s.Connected == true && s.LastResponse == null && s.LastSignal == null, "Ignore cached and invalid data");
        s.Observe(new(now, -70, null, true, "BLE"), now);
        s.Observe(new(now.AddMilliseconds(300), -80, null, true, "BLE"), now.AddMilliseconds(300));
        Verify(s.Rssi == -70 && s.Points.Count == 1, "Downsample bursts");
        Verify(Session.Recent(now, s.LastSignal, 8) && !Session.Recent(now.AddSeconds(8), s.LastSignal, 8), "Expire signal");
        s.Probe(now, new(true, "已响应", 0), 240);
        s.Probe(now, new(false, "跳过", 10036), 0);
        Verify(s.Attempts == 1 && s.LastDuration == 240, "Skip outstanding query");
        s.Mark(now, "离开");
        s.Probe(now, new(false, "超时", 10060), 12000);
        Verify(s.Attempts == 2 && s.Success == 1 && s.LastDuration == null, "Failures are not successful latency values");
        Verify(s.Points[^2].Marker == "离开" && s.Points[^1].Failed, "Chart markers");
        s.Stop(now.AddSeconds(12));
        s.Observe(new(now, -40, null, true, "BLE"), now);
        Verify(!s.Running && s.Rssi == -70 && s.Duration(now).TotalSeconds == 12, "Freeze on stop");
        var file = Path.Combine(dir, "synthetic.csv");
        Session.Save(file, s.History);
        string[] lines = File.ReadAllLines(file);
        Verify(lines.Length == s.History.Count + 1 && lines.Any(l => l.Contains("离开")), "Complete CSV");
        Verify(lines.Any(l => l.Contains(",12000,,0,10060,1,")) && lines.Any(l => l.Contains(",-70,")), "Quantitative CSV");
        s.Begin(now.AddSeconds(30), 0);
        Verify(s.History.Count == lines.Length && s.Points.Count == 0 && s.Attempts == 0 && s.Rssi == null, "Repeated test keeps export history");
        Verify(ClassicBluetooth.Probe(0).ErrorCode == 87, "No probe for invalid address");
        for (int i = 0; i < 1250; i++) s.Mark(now.AddSeconds(i + 30), i % 2 == 0 ? "离开" : "返回");
        Verify(s.Points.Count <= 1024 && s.Rows.Count == 300 && s.History.Count > 1250, "Bound view sizes");
    }

    private static void CheckWalks(string dir)
    {
        var s = new Session();
        var start = DateTimeOffset.UnixEpoch;
        DateTimeOffset At(int seconds) => start.AddSeconds(seconds);
        void Broadcast(int t, int rssi) => s.Observe(new(At(t), rssi, null, true, "BLE"), At(t));
        s.Begin(start, 5);
        for (var n = 0; n < 3; n++)
        {
            var t = n * 50;
            Broadcast(t, -56);
            s.Mark(At(t+1), "离开");
            s.Mark(At(t+2), "离开");
            Verify(s.Primary.Detector.State == Phase.Present, "Mark does not force transition");
            s.Advance(At(t+10));
            Verify(s.Primary.Detector.LeaveRemaining == 5, "Mixed simulation countdown");
            s.Advance(At(t+15));
            Verify(s.Comparison!.Detector.Locked && !s.Primary.Detector.Locked, "Parallel comparison");
            s.Probe(At(t+16), new(false, "忙", 10036), 0);
            Verify(!s.Primary.Detector.Locked, "Skipped probe cannot lock");
            s.Probe(At(t+17), new(false, "未响应", 10060), 12000);
            Broadcast(t+20, -80);
            s.Mark(At(t+25), "返回");
            Broadcast(t+26, -64);
            s.Probe(At(t+27), new(true, "响应", 0), 300);
            Verify(s.Primary.Detector.State == Phase.Returning, "Ignore early weak response");
            Broadcast(t+30, -65);
            s.Advance(At(t+32));
            Verify(s.Primary.Detector.UnlockRemaining == 1, "Three-second protection");
            s.Advance(At(t+33));
            Verify(s.Primary.Detector.State == Phase.Present, "Returned");
            Broadcast(t+39, -59);
        }
        s.Stop(At(149));
        Verify(s.Primary.Score is { Rounds: 3, Correct: 6, Misses: 0, AverageLockSeconds: 16, AverageUnlockSeconds: 8 }, "Three mixed rounds");
        Verify(s.Comparison?.Score.AverageLockSeconds == 14, "Distinct comparison latency");
        Verify(s.Points.Count(p => p.SimLocked.HasValue) == 6, "Chart marks main actions only");
        s.Begin(At(160), 0);
        s.Advance(At(190));
        Verify(s.Comparison == null && s.Primary.Score.Marks == 0 && !s.Primary.Detector.Locked, "New round starts fresh");
        Broadcast(191, -53);
        s.Advance(At(210));
        Verify(s.Primary.Detector.Locked, "Passive mode");
        s.Stop(At(212));
        s.Advance(At(250), -51);
        Verify(s.Primary.Detector.Locked && s.Primary.Detector.StrongCount == 0, "Stopped stays frozen");
        string file = Path.Combine(dir, "walks.csv");
        Session.Save(file, s.History);
        string contents = File.ReadAllText(file);
        Verify(contents.Contains("模拟锁屏") && contents.Contains("回放解锁") && contents.Contains("本轮统计") &&
            contents.Contains(",2,\"信号强度\"") && contents.Contains("16.0 秒"), "CSV distinguishes trials and policies");
        var path = Path.Combine(dir, "settings.json");
        var policy = new Policy(25, -65, 12, 3, 2);
        RuleFile.Save(policy, path);
        Verify(RuleFile.Load(path) == policy, "Restore settings");
        File.WriteAllText(path, "{");
        Verify(RuleFile.Load(path) == new Policy(), "Corrupted settings fallback");
        File.WriteAllText(path, """{"Threshold":-95,"UnlockSeconds":0}""");
        Verify(RuleFile.Load(path) == new Policy(Threshold:-95, WeakThreshold:-100, UnlockSeconds:0), "Upgrade legacy custom rules");

        s.Begin(At(300), 5);
        Broadcast(301, -60);
        s.Mark(At(302), "离开");
        Broadcast(303, -90);
        Broadcast(305, -81);
        s.Probe(At(312), new(true, "查询成功", 0), 200);
        Broadcast(313, -80);
        Verify(s.Primary.Detector.WeakLock && s.Comparison!.Detector.WeakLock, "Weak takes precedence over SDP success");
        Verify(s.History.Any(e => e.Label == "模拟锁屏" && e.Detail.Contains("持续弱信号")), "Lock cause in log");
    }

    private static void CheckBackgroundUse(string dir)
    {
        var s = new Session();
        var start = DateTimeOffset.UnixEpoch;
        void Broadcast(int t, int rssi)
        {
            var now = start.AddSeconds(t);
            s.Observe(new(now, rssi, null, true, "BLE"), now);
        }

        s.Begin(start, 0);
        Broadcast(0, -64);
        Broadcast(1, -61);
        Broadcast(2, -103);
        Verify(s.History.Last() is { Dbm: -103, Filtered: -64 } &&
            s.Points.Last() is { Rssi: -103, Filtered: -64 }, "Same raw and smoothed values on chart and log");
        var file = Path.Combine(dir, "background.csv");
        Session.Save(file, s.History);
        var lines = File.ReadAllLines(file);
        Verify(lines[0].EndsWith("平滑信号_dBm") && lines[^1].Contains(",-103,") &&
            lines[^1].EndsWith(",-64"), "CSV retains both values for replay");

        // Time is synthetic. Exercise the actual history limits over 30 hours.
        const int end = 30 * 3600;
        for (int i = 3; i < end; i++) Broadcast(i, i % 71 == 0 ? -94 : -67 + i % 6);
        Verify(s.Attempts == 0 && s.Primary.Locks == 0 && s.Primary.Unlocks == 0 &&
            s.History.Count == 100000 && s.Dropped > 0 && s.Points.Count <= 1024 &&
            s.Rows.Count == 300, "Bounded long-running session without false locks on isolated dips");
        s.Advance(start.AddSeconds(end + 14));
        Broadcast(end + 16, -58);
        Broadcast(end + 18, -54);
        s.Advance(start.AddSeconds(end + 21));
        Verify(s.Primary is { Locks: 1, Unlocks: 1 } && s.Primary.Score.Marks == 0 &&
            s.Primary.LastAction!.Contains("模拟解锁"), "Unmarked simulation survives history rollover");
    }

    private static CalibrationRun CalibrationFixture()
    {
        int[] levels = [-59, -86];
        var origin = DateTimeOffset.UnixEpoch;
        var run = new CalibrationRun(origin);
        for (int i = 0; i < 2; i++)
        {
            for (int j = 0; j < 30; j += 2)
            {
                var t = origin.AddSeconds(45 * i + j);
                run.Observe(new(t, levels[i] + j % 7 - 3, null, true, "BLE"), t);
                run.Observe(new(t.AddMilliseconds(50), -32, null, true, "BLE"), t.AddMilliseconds(50));
            }
            if (i == 0)
                foreach (int second in new[] { 30, 35, 44 })
                {
                    var t = origin.AddSeconds(second);
                    run.Observe(new(t, -40, null, true, "BLE"), t);
                }
        }
        return run;
    }

    private static void CheckCalibration(string dir)
    {
        DateTimeOffset At(int t) => DateTimeOffset.UnixEpoch.AddSeconds(t);
        var run = CalibrationFixture();
        Verify(run.Duration == 75 && !run.Finished(At(74)) && run.Finished(At(75)), "Two timed positions");
        var report = run.Finish(At(75));
        Verify(report.CanApply && report.Steps.Count == 2 && report.Steps.All(step => step.Count == 15 && step.P90 < -45), "Skip moves and bursts");
        var retry = run.Retry(At(180), 1);
        Verify(retry.Duration == 45 && retry.Count(1) == 0 && run.Count(1) == 15, "Retry isolation");
        var deskRetry = run.Retry(At(180), 0);
        deskRetry.Observe(new(At(180), -65, null, true, "BLE"), At(180));
        Verify(deskRetry.Count(0) == 1 && deskRetry.Duration == 30, "Desk retry starts immediately");
        retry.Observe(new(At(189), -40, null, true, "BLE"), At(190));
        retry.Observe(new(At(195), -40, null, true, "BLE"), At(201));
        retry.Observe(new(At(196), -40, null, true, "AEP"), At(196));
        retry.Observe(new(At(197), -127, null, true, "BLE"), At(197));
        Verify(retry.Count(1) == 0, "Drop stale, invalid, system, and transition evidence");
        for (int i = 200; i <= 226; i += 2)
            retry.Observe(new(At(i), -65, null, true, "BLE"), At(i));
        Verify(retry.Finish(At(225)) is { CanApply: false } r && r.Steps[1].Count == 13 &&
            r.Steps[0] == report.Steps[0], "Overlap after isolated retry");
        var file = Path.Combine(dir, "calibration.csv");
        CalibrationRun.Export(file, report);
        var rows = File.ReadAllLines(file);
        Verify(rows.Length == 3 && rows[1].Contains("桌前") && rows[2].Contains("希望锁屏"), "Two-step report");
    }

    private static void CheckAdaptiveRun()
    {
        var start = DateTimeOffset.UnixEpoch;
        var rules = new Policy();
        var near = new NearEvidence();
        bool Update(int seconds, int? raw, int? filtered, Phase phase = Phase.Present) =>
            near.Update(start.AddSeconds(seconds), rules, phase, raw, filtered);
        Verify(!Update(0, -60, -60) && !Update(0, -60, -60), "Duplicate callback cannot arm Windows");
        Verify(!Update(2, null, -60) && Update(4, -59, -59), "Two distinct strong broadcasts required");
        Verify(!Update(10, null, -59), "Old readings cannot trigger display requests");
        Verify(!Update(11, -62, -62, Phase.Away) && !Update(12, -63, -63), "Reset on departure");
        Verify(!Update(13, -60, -64, Phase.Returning) && Update(16, null, -64), "Require confirmed near");
        near.Clear();
        Verify(!Update(17, null, -64), "Reset on Windows session changes");

        var s = new Session();
        s.Begin(start, 0, rules, real: true);
        var candidate = rules with { WeakThreshold = -79 };
        Verify(!s.Retune(start, candidate), "No adjustment without a signal");
        s.Advance(start, -56);
        Verify(s.Retune(start, candidate) && s.Rules == candidate, "Apply learned threshold during stable presence");
        s.Advance(start.AddSeconds(1), -79);
        s.Advance(start.AddSeconds(4), -79);
        Verify(!s.Retune(start.AddSeconds(5), rules), "Do not retune a pending departure");
        s.Advance(start.AddSeconds(11), -79);
        Verify(s.Primary.Detector.Locked && s.SystemLocks == 0, "Predicted departure is not system confirmation");
        s.SystemTransition(start.AddSeconds(18), true);
        s.Advance(start.AddSeconds(31), -55);
        s.Advance(start.AddSeconds(33), -55);
        s.Advance(start.AddSeconds(36));
        Verify(!s.Primary.Detector.Locked && s.SystemUnlocks == 0, "Bluetooth cannot declare Windows unlocked");
        s.SystemTransition(start.AddSeconds(40), false);
        Verify(s.SystemLocks == 1 && s.SystemUnlocks == 1 && s.History.Any(e => e.Label == "判定返回") &&
            !s.History.Any(e => e.Label.StartsWith("模拟")) && s.Points.Count(p => p.Marker?.StartsWith("系统") == true) == 2,
            "Confirmed Windows events are distinct in the chart and CSV");
    }

    [STAThread]
    public static int Main(string[] args)
    {
        string dir = Path.Combine(AppContext.BaseDirectory, "artifacts");
        Directory.CreateDirectory(dir);
        CheckSession(dir);
        CheckWalks(dir);
        CheckBackgroundUse(dir);
        AdaptiveLearningTests.Run();
        ReturnSpeedTests.Run();
        DesktopSettingsTests.Run();
        UpgradeTests.Run();
        EnrollmentTests.Run();
        JournalTests.Run();
        if (Array.IndexOf(args, "--history") is int reportIndex && reportIndex >= 0)
        {
            var log = HistoryReport.Read(args[reportIndex + 1]);
            Console.WriteLine($"History: {log.Samples} samples, {log.Locks} locks, {log.Unlocks} unlocks, " +
                $"{log.Automatic} automatic, {log.LastConfirmationMs:0.0} ms, {log.Invalid} incomplete");
        }
        int lit = Array.IndexOf(args, "--check-lit-return");
        if (lit >= 0) LockCoordinatorTests.ReplayLitReturn(args[lit + 1]);
        LockCoordinatorTests.Run();
        UnlockSessionTests.Run();
        CheckAdaptiveRun();
        CalibrationTests.Run();
        CheckCalibration(dir);
        TrialStatsTests.Run();
        int replayIndex = Array.IndexOf(args, "--replay");
        PresenceTests.Run(replayIndex < 0 ? null : args[replayIndex + 1]);
        var devices = Fixtures();
        if (args.Contains("--ui")) CheckWindow(dir, devices);
        Console.WriteLine($"PASS  {_checks} checks   {dir}");
        return 0;
    }

    // Exercise the real WPF layout and Windows enumeration off-screen. Replace the
    // list with invented names BEFORE rendering any image. Never probe a real peer.
    private static void CheckWindow(string dir, Device[] devices)
    {
        var app = new App();
        app.InitializeComponent();
        var root = Path.Combine(dir, "test-profiles", Guid.NewGuid().ToString("N"));
        var w = new MainWindow(root) { WindowStartupLocation = WindowStartupLocation.Manual,
            Left = -20000, Top = -20000, ShowInTaskbar = false, ShowActivated = false };
        Exception? failed = null;
        w.Loaded += async (_, _) =>
        {
            try
            {
                for (int i = 0; !w.RefreshButton.IsEnabled && i < 200; i++) await Task.Delay(100);
                Verify(w.RefreshButton.IsEnabled, "Enumeration completed");
                var chrome = System.Windows.Shell.WindowChrome.GetWindowChrome(w);
                Verify(!w.AllowsTransparency && chrome?.GlassFrameThickness == new Thickness(1) &&
                    chrome.ResizeBorderThickness == new Thickness(6), "Opaque DWM frame with resizable edges");
                Verify(System.Windows.Shell.WindowChrome.GetIsHitTestVisibleInChrome(
                    (IInputElement)w.SettingsButton.Parent), "Title bar actions remain clickable");
                Console.WriteLine($"Windows paired groups: {w.DeviceList.Items.Count}, {w.AdapterText.Text}");
                Console.WriteLine($"Windows session available for protection (read-only): {w.CanProtect}");
                Console.WriteLine($"Session display state (read-only): {w.ScreenStatus}");
                Console.WriteLine($"Account (read-only): {AccountCompatibility.Read().Summary}");
                Console.WriteLine($"Component bundled: {SignInComponent.Bundled}, installed: {SignInComponent.Installed}");
                Console.WriteLine($"Enrollment provider bundled: {SignInComponent.Persistent.Bundled}");
                w.DeviceList.ItemsSource = devices;
                w.DeviceList.SelectedIndex = -1;
                w.DeviceCount.Text = devices.Length.ToString();
                w.ListMessage.Visibility = Visibility.Collapsed;
                w.DeviceList.SelectedIndex = 2;
                Verify(!w.Pace.IsEnabled && w.SignalTab.IsChecked == true, "LE passive mode");
                if (w.StartButton.IsEnabled)
                {
                    Click(w.StartButton);
                    Verify(!w.CalibrateButton.IsEnabled, "No parallel calibration");
                    Verify(w.CurrentSession.Running && !w.DeviceList.IsEnabled, "Passive monitor started");
                    Click((Button)w.Marks.Children[0]);
                    Verify(w.CurrentSession.Points.Any(p => p.Marker == "离开"), "Manual mark");
                    Click(w.StartButton);
                    Verify(w.CalibrateButton.IsEnabled, "Wizard enabled after stop");
                    Verify(!w.CurrentSession.Running && w.DeviceList.IsEnabled, "Passive monitor stopped");
                }
                w.DeviceList.SelectedIndex = -1;
                w.Width = 1150; w.Height = 820;
                await Capture("empty");
                w.DeviceList.SelectedIndex = 0;
                Verify(w.ModeLabel.Text == "仅模拟" && w.LearningButton.IsEnabled, "Real actions require opt-in");
                Verify(w.SignalTab.IsChecked == true && w.Pace.IsEnabled && w.PaceText.Text == "信号强度" &&
                    !w.ChartTabs.IsVisible, "Dual-mode devices default to BLE without calibration");
                await Capture("ready");
                var settings = new SettingsWindow(new DesktopSettings(), devices[0], new(), true)
                {
                    WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000, ShowActivated = false, ShowInTaskbar = false
                };
                settings.Show();
                settings.UpdateLayout();
                Verify(!settings.Resume.IsEnabled && !settings.BootButton.IsEnabled &&
                    settings.KeepDays == 14 && settings.BackgroundEnabled, "Settings default and guarded tests");
                settings.Login.IsChecked = true;
                settings.Resume.IsChecked = true;
                settings.Target.IsChecked = true;
                Verify(settings.ResumeTarget == devices[0].Key, "An explicit choice can start simulation");
                SaveImage((FrameworkElement)settings.Content, "preferences");
                settings.Close();
                var automaticSettings = new SettingsWindow(new DesktopSettings(), devices[0], new(0, true, UnlockMode.Active), true);
                automaticSettings.Login.IsChecked = true;
                Verify(!automaticSettings.Resume.IsEnabled && automaticSettings.ResumeTarget == null, "No automatic consent at startup");
                automaticSettings.Close();
                var savedSettings = new SettingsWindow(new DesktopSettings(), devices[0], new(), true, new Policy(),
                    Path.Combine(root, "saved-panel.json"))
                {
                    WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000, ShowActivated = false, ShowInTaskbar = false
                };
                savedSettings.ContentRendered += (_, _) =>
                {
                    savedSettings.Login.IsChecked = true;
                    savedSettings.Resume.IsChecked = true;
                    savedSettings.Tray.IsChecked = false;
                    Click(savedSettings.SaveButton);
                };
                Verify(savedSettings.ShowDialog() == true &&
                    DesktopSettings.Load(Path.Combine(root, "saved-panel.json"), out var failedSettings) is
                        { Background: false, ResumeId: not null } && !failedSettings, "Save settings to isolated directory");
                using (var archive = new Journal(Path.Combine(root, "archive")))
                {
                    var record = new Session { Journal = archive };
                    var stamp = DateTimeOffset.Now;
                    record.Begin(stamp.AddMinutes(-1), 0, real: true);
                    for (int i = 0; i < 14; i++) record.Advance(stamp.AddSeconds(i - 55), -60);
                    record.SystemTransition(stamp.AddSeconds(-22), true);
                    record.Add(new(stamp.AddSeconds(-10), "判定返回", "2 次信号 ≥ -65 dBm，稳定 3 秒"));
                    record.Add(new(stamp.AddSeconds(-10), "解锁触发", "屏幕持续亮起，设备已返回"));
                    record.Add(new(stamp.AddSeconds(-9.84), "解锁核对", "登录组件返回成功，同一会话已解锁"));
                    record.SystemTransition(stamp.AddSeconds(-9.84), false);
                    var history = new HistoryWindow(archive)
                    {
                        WindowStartupLocation = WindowStartupLocation.Manual,
                        Left = -20000, Top = -20000, ShowActivated = false, ShowInTaskbar = false
                    };
                    history.Show();
                    for (int i = 0; i < 100 && !history.SaveCopyButton.IsEnabled; i++) await Task.Delay(50);
                    history.UpdateLayout();
                    Verify(history.Timing.Text == "160 ms" && history.Count.Text == "14" && history.Auto.Text == "1",
                        "History reads the open log, counting confirmed unlocks");
                    SaveImage((FrameworkElement)history.Content, "history");
                    history.Close();
                    record.Stop(stamp);
                }
                var profile = new AccountCompatibility(WindowsAccountKind.Microsoft, false);
                var mode = new ModeWindow("测试手机", new(), false, UnlockMode.Manual, true, profile, true, true)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                mode.Show();
                Verify(!mode.UseWindows && mode.SelectedMode == UnlockMode.Manual, "Simulation mode suppresses wake");
                mode.Real.IsChecked = true;
                mode.UpdateLayout();
                Verify(mode.UseWindows && mode.Active.IsEnabled && mode.OnWake.IsEnabled, "Explicit Windows option");
                mode.Active.IsChecked = true;
                Verify(mode.SelectedMode == UnlockMode.Active, "Automatic return selected");
                mode.OnWake.IsChecked = true;
                Verify(mode.SelectedMode == UnlockMode.OnWake, "Manual display wake selected");
                SaveImage((FrameworkElement)mode.Content, "mode");
                mode.Close();
                var limited = new ModeWindow("测试手机", new(), true, UnlockMode.Active, true,
                    new(WindowsAccountKind.Microsoft, true), true, true);
                Verify(!limited.Active.IsEnabled && !limited.OnWake.IsEnabled && limited.SelectedMode == UnlockMode.Manual,
                    "No password route for Hello-only");
                limited.Close();
                var missing = new ModeWindow("测试手机", new(), true, UnlockMode.Active, true, profile, false, true);
                Verify(!missing.Active.IsEnabled && missing.SelectedMode == UnlockMode.Manual &&
                    missing.InstallButton.IsEnabled, "Component required");
                missing.Close();
                var noScreen = new ModeWindow("测试手机", new(), true, UnlockMode.OnWake, true, profile, true, false);
                Verify(noScreen.Active.IsEnabled && !noScreen.OnWake.IsEnabled &&
                    noScreen.SelectedMode == UnlockMode.Manual, "Wake requires session display support");
                noScreen.Close();
                var consent = new ConsentWindow("测试手机", UnlockMode.OnWake, profile)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                consent.Show();
                consent.UpdateLayout();
                SaveImage((FrameworkElement)consent.Content, "consent");
                Verify(!consent.ApproveButton.IsEnabled && consent.Confirm.IsChecked != true,
                    "No implicit account authorization");
                consent.Confirm.IsChecked = true;
                Verify(!consent.ApproveButton.IsEnabled, "An empty value is never accepted");
                consent.Close();
                var enrolled = new ConsentWindow("测试手机", UnlockMode.Active, profile, true, true, new())
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000, ShowInTaskbar = false
                };
                enrolled.Show();
                enrolled.UpdateLayout();
                Verify(!enrolled.ApproveButton.IsEnabled && enrolled.Confirm.IsChecked != true &&
                    enrolled.SignInAtBoot.IsChecked == true && enrolled.SignInAtBoot.IsVisible, "Explicit saved consent required");
                SaveImage((FrameworkElement)enrolled.Content, "enroll08");
                enrolled.SignInAtBoot.IsChecked = false;
                enrolled.Confirm.IsChecked = true;
                Verify(!enrolled.ApproveButton.IsEnabled, "Never register with empty input");
                enrolled.Close();
                var learner = AdaptiveLearning.Load(4, new Policy(), Path.Combine(dir, "panel-test"));
                var day = DateTimeOffset.Now.Date.AddDays(-1).AddHours(10);
                for (int k = 0; k < 2; k++)
                {
                    for (int j = 0; j < 42; j++)
                    {
                        var stamp = day.AddDays(k).AddSeconds(j);
                        if (j == 0) learner.ObserveUnlock(stamp);
                        if (j == 11) learner.Mark(stamp, true);
                        var signal = j < 21 ? -61 : -78;
                        learner.Observe(stamp, signal, signal, j < 21);
                    }
                }
                learner.Evaluate(day.AddDays(1).AddMinutes(1));
                var learningPanel = new LearningWindow("测试手机", learner, false)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                learningPanel.Show();
                learningPanel.UpdateLayout();
                Verify(learningPanel.AutoLock.IsChecked == true && learningPanel.Samples.Text == "84" &&
                    learningPanel.UndoButton.IsEnabled, "Learning metrics and rollback available");
                SaveImage((FrameworkElement)learningPanel.Content, "learning");
                learningPanel.LearningEnabled.IsChecked = false;
                learningPanel.Close();
                Verify(learner.Enabled, "Closing panel keeps unsaved changes out of detector");
                var livePanel = new LearningWindow("测试手机", learner, true)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                livePanel.ContentRendered += (_, _) =>
                {
                    livePanel.LearningEnabled.IsChecked = false;
                    Click(livePanel.SaveButton);
                };
                Verify(livePanel.ShowDialog() == true && !livePanel.ResetButton.IsEnabled &&
                    !livePanel.UndoButton.IsEnabled && !learner.Enabled, "Can pause learning while detecting");
                if (w.StartButton.IsEnabled)
                {
                    Click(w.StartButton);
                    Verify(w.CurrentSession.Interval == 0 && w.CurrentSession.Comparison == null &&
                        w.CurrentSession.Rules == new Policy(), "Default session starts without classic probes");
                    Click(w.StartButton);
                }
                var signalOnly = w.CurrentSession;
                var signalStart = DateTimeOffset.Now.AddSeconds(-121);
                signalOnly.Begin(signalStart, 0);
                for (int n = 0; n < 60; n++)
                {
                    int dbm = n switch
                    {
                        8 => -96, 35 => -46, 52 => -89,
                        >= 18 and < 26 => -56 - (n - 18) * 4,
                        >= 26 and < 42 => -88 + n % 6,
                        >= 42 and < 48 => -83 + (n - 42) * 4,
                        _ => -58 + n % 5
                    };
                    var sampleTime = signalStart.AddSeconds(n * 2);
                    signalOnly.Observe(new(sampleTime, dbm, null, true, "BLE"), sampleTime);
                }
                w.UpdateControls(); w.UpdateView();
                Verify(signalOnly.Primary is { Locks: 1, Unlocks: 1 } && signalOnly.Primary.Score.Marks == 0 &&
                    w.SignalZone.Text == "强信号" && w.PassiveHint.Text.Contains("模拟解锁"),
                    "No labels or calibration required to complete a cycle");
                await Capture("signal");
                // Hidden test icon. Exercise close interception and restore without adding
                // anything to the user's notification area or stopping protection.
                static void SetState(MainWindow window, string name, object value) =>
                    typeof(MainWindow).GetField(name, System.Reflection.BindingFlags.Instance |
                        System.Reflection.BindingFlags.NonPublic)!.SetValue(window, value);
                SetState(w, "_tray", new System.Windows.Forms.NotifyIcon { Visible = false });
                SetState(w, "_explainedTray", true);
                w.Close();
                Verify(!w.IsVisible && signalOnly.Running, "Closing while detecting hides to tray");
                w.Show();
                Verify(w.IsVisible && w.CurrentSession == signalOnly && signalOnly.Running, "Restoring preserves run");
                signalOnly.Stop(DateTimeOffset.Now);
                w.UpdateControls(); w.UpdateView();
                var options = w.Pace.ContextMenu!.Items.OfType<MenuItem>().ToArray();
                void SelectPace(int seconds)
                {
                    var option = options.Single(x => (string)x.Tag == seconds.ToString());
                    option.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent, option));
                    Verify(option.IsChecked && options.Count(x => x.IsChecked) == 1, "Exactly one interval");
                }
                SelectPace(0);
                Verify(w.SignalTab.IsChecked == true && w.PaceText.Text == "信号强度", "Change passive listening");
                SelectPace(3);
                SelectPace(10);
                Verify(w.PaceText.Text == "混合 · 每 10 秒", "Ten-second query interval");
                SelectPace(5);
                var s = w.CurrentSession;
                var end = DateTimeOffset.Now;
                var start = end.AddSeconds(-121);
                s.Begin(start, 5);
                w.LatencyTab.IsChecked = true;
                for (int i = 0; i <= 24; i++)
                {
                    var time = start.AddSeconds(i * 5);
                    if (i == 8 || i == 17) s.Mark(time, i == 8 ? "离开" : "返回");
                    if (i >= 10 && i <= 16) s.Probe(time, new(false, "未收到设备响应", 10060), 4950);
                    else
                    {
                        s.Observe(new(time, -49 - i % 7, null, true, "BLE"), time);
                        s.Probe(time, new(true, "收到 SDP 服务响应", 0), i == 9 ? 367 : 63 + (i * 61) % 137);
                    }
                }
                w.UpdateControls(); w.UpdateView();
                Verify(w.PhaseTitle.Text == "在场" && w.RoundText.Text.EndsWith("1 趟"), "Simulation results");
                Verify(s.Primary.Score.Correct == 2 && s.Comparison?.Score.Correct == 2, "Round scoring");
                await Capture("active");
                w.Width = w.MinWidth; w.Height = w.MinHeight;
                w.SignalTab.IsChecked = true;
                w.UpdateView();
                await Capture("compact");
                Verify(w.Status.Text == "有响应" && w.Signal.Text != "—" && w.Latency.Text != "—", "Dashboard has data");
                Verify(w.Timeline.ActualHeight >= 100, "Compact window is usable");
                bool sharp = true;
                for (DependencyObject? p = w.Timeline; p != null; p = VisualTreeHelper.GetParent(p))
                    if (p is UIElement { Effect: not null }) sharp = false;
                Verify(sharp, "No effect layer includes the live chart");
                w.LogTab.IsChecked = true;
                w.LogTab.RaiseEvent(new RoutedEventArgs(Button.ClickEvent, w.LogTab));
                Verify(w.Events.IsVisible && !w.StatsView.IsVisible, "Show detailed logs");
                await Capture("log");
                w.StatsTab.IsChecked = true;
                w.StatsTab.RaiseEvent(new RoutedEventArgs(Button.ClickEvent, w.StatsTab));
                Verify(!w.Events.IsVisible && w.StatsView.IsVisible, "Restore comparison");
                var rules = new RuleWindow(new Policy(26, -62, 18, 3, 2))
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                rules.Show();
                rules.UpdateLayout();
                Verify(rules.Rules.Hits == 3 && rules.ThresholdLabel.Text.Contains("-62") &&
                    rules.HoldLabel.Text.Contains("2"), "Parameter editor initialization");
                Click(rules.RestoreButton);
                rules.UpdateLayout();
                Verify(rules.Rules == new Policy(), "Default parameter preset");
                Verify(!rules.Advanced.IsExpanded, "Advanced settings optional");
                SaveImage((FrameworkElement)rules.Content, "rules");
                rules.Advanced.IsExpanded = true;
                rules.UpdateLayout();
                SaveImage((FrameworkElement)rules.Content, "advanced");
                rules.WeakThreshold.Value = -59;
                Verify(rules.Rules.Threshold == -54, "Keep gap when adjusting departure");
                rules.Threshold.Value = -92;
                Verify(rules.Rules.WeakThreshold == -97, "Keep gap when adjusting return");
                rules.Close();

                var original = new Policy(21, -68, 10, 3, 4);
                var wizard = new CalibrationWindow(devices[0], original)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                void CaptureWizard(string name)
                {
                    wizard.UpdateLayout();
                    SaveImage((FrameworkElement)wizard.Content, name);
                }
                wizard.Show();
                CaptureWizard("calibration");
                if (w.AdapterText.Text == "蓝牙已开启")
                {
                    Click(wizard.PrimaryButton);
                    Verify(wizard.PrimaryButton.Content.Equals("停止采集"), "Start passive calibration");
                    Click(wizard.PrimaryButton);
                    Verify(wizard.PrimaryButton.Content.Equals("开始校准"), "Stop calibration without applying");
                }
                var fixture = CalibrationFixture();
                var origin = DateTimeOffset.UnixEpoch;
                wizard.ShowProgress(fixture, origin.AddSeconds(74));
                CaptureWizard("collecting");
                wizard.ShowReport(fixture, origin.AddSeconds(75));
                Verify(wizard.Recommended is { LeaveSeconds: 21, Hits: 3, UnlockSeconds: 4 }, "Calibration preserves timing");
                CaptureWizard("recommended");
                if (w.AdapterText.Text == "蓝牙已开启")
                {
                    var before = wizard.Recommended;
                    var item = (ContentPresenter)wizard.Steps.ItemContainerGenerator.ContainerFromIndex(1);
                    Click((Button)wizard.Steps.ItemTemplate.FindName("RetryButton", item));
                    Verify(wizard.StageTitle.Text.Contains("希望锁屏"), "Start targeted retry");
                    Click(wizard.PrimaryButton);
                    Verify(wizard.Recommended == before && wizard.PrimaryButton.Content.Equals("应用到此设备"), "Cancel retry retains original");
                }
                wizard.ShowReport(new CalibrationRun(origin), origin.AddSeconds(75));
                Verify(wizard.Recommended == null, "Cannot apply empty samples");
                CaptureWizard("sparse");
                wizard.Close();

                var modal = new CalibrationWindow(devices[0], original)
                {
                    ShowActivated = false, WindowStartupLocation = WindowStartupLocation.Manual,
                    Left = -20000, Top = -20000
                };
                modal.ContentRendered += (_, _) =>
                {
                    modal.ShowReport(fixture, origin.AddSeconds(75));
                    Click(modal.PrimaryButton);
                };
                Verify(modal.ShowDialog() == true && modal.Recommended != null, "Explicit apply from wizard");
                // Check the actual mode picker on an idle, synthetic device.
                // Never press Start when the Windows option is selected.
                s.Stop(DateTimeOffset.Now);
                w.UpdateControls();
                w.DeviceList.SelectedIndex = 1;
                if (w.CanProtect)
                {
                    var pick = w.Dispatcher.InvokeAsync(() =>
                    {
                        var dialog = w.OwnedWindows.OfType<ModeWindow>().Single();
                        dialog.Real.IsChecked = true;
                        Click(dialog.ApplyButton);
                    }, DispatcherPriority.ApplicationIdle);
                    Click(w.ModeButton);
                    await pick;
                    Verify(w.ModeLabel.Text == "真实锁屏" && w.StartText.Text == "启用锁屏" &&
                        !w.CurrentSession.Running && w.SimStatus.Text == "未启用", "Mode choice alone cannot lock");
                    await Capture("windows-ready");
                    w.DeviceList.SelectedIndex = 0;
                    Verify(w.ModeLabel.Text == "仅模拟" && w.StartText.Text == "开始检测",
                        "Windows actions never carry over to another device");
                }
            }
            catch (Exception e) { failed = e; }
            finally { w.AllowExit(); w.Close(); }
        };
        app.Run(w);
        if (failed != null) throw failed;
        static void Click(Button b) => b.RaiseEvent(new RoutedEventArgs(Button.ClickEvent, b));

        async Task Capture(string name)
        {
            await Task.Delay(150);
            w.UpdateLayout();
            await w.Dispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
            SaveImage(w.Frame, name);
        }
        void SaveImage(FrameworkElement root, string name)
        {
            var bmp = new RenderTargetBitmap((int)root.ActualWidth, (int)root.ActualHeight, 96, 96, PixelFormats.Pbgra32);
            bmp.Render(root);
            var png = new PngBitmapEncoder();
            png.Frames.Add(BitmapFrame.Create(bmp));
            using var output = File.Create(Path.Combine(dir, name + ".png"));
            png.Save(output);
        }
    }
}

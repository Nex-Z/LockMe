using System.IO;
using LockMe;

internal static class DesktopSettingsTests
{
    internal static void Run()
    {
        var folder = Directory.CreateTempSubdirectory("LockMe-Settings-");
        var path = Path.Combine(folder.FullName, "settings.json");
        int checks = 0;
        void Verify(bool condition, string info)
        {
            if (!condition) throw new InvalidOperationException(info);
            checks++;
        }
        try
        {
            var phones = Device.Merge([new(0x112233445566, "Same name", true, true, true, null),
                new(0xAABB11223344, "Same name", true, true, true, null)], []);
            ulong one = phones[0].Key, two = phones[1].Key;
            var settings = DesktopSettings.Load(path, out bool failed);
            Verify(!failed && settings.KeepDays == 14 && settings.ResumeId == null &&
                settings.Choose(phones, null, false) == phones[0], "Safe first launch");
            var preview = new DeviceOptions(3);
            var manual = new DeviceOptions(5, true);
            var automatic = new DeviceOptions(0, true, UnlockMode.OnWake);
            settings.Remember(one, manual);
            settings.SetResume(one);
            settings.Remember(two, automatic);
            settings.KeepDays = 7;
            settings.Background = false;
            Verify(settings.Save(path), "Write settings");
            var json = File.ReadAllText(path);
            Verify(!json.Contains("Same name") && !json.Contains(one.ToString()) && !json.Contains(two.ToString())
                && !json.Contains("112233445566") && !json.Contains("Password"), "No identifying text");
            settings = DesktopSettings.Load(path, out failed);
            Verify(!failed && settings.KeepDays == 7 && !settings.Background &&
                settings.For(one) == manual && settings.For(two) == automatic, "Per-device preference round trip");
            Verify(settings.Choose(phones, null, false)?.Key == two && settings.Choose(phones, null, true)?.Key == one,
                "Normal launch and explicit startup target are distinct");
            Verify(settings.Choose([phones[1]], null, true) == null && settings.Choose([phones[0]], null, false) == null,
                "Absent target cannot fall back to same-name phone");
            Verify(settings.MayResume(one, manual) && !settings.MayResume(two, automatic)
                && !settings.MayResume(one, preview), "Startup pinned to method, device and mode");
            var edited = settings.Edit(two, automatic, true, false, 1, true);
            Verify(edited.MayResume(one, manual) && edited.KeepDays == 1 && settings.KeepDays == 7,
                "Editing unrelated preferences preserves startup target and works on a copy");
            Verify(edited.Edit(null, preview, true, false, 14, true).MayResume(one, manual) &&
                edited.Edit(two, automatic, false, false, 14, true).ResumeId == null,
                "Missing device preserves binding and disabling startup revokes it");
            settings.Remember(one, preview);
            Verify(settings.ResumeId == null && !settings.MayResume(one, preview), "Choice changes revoke unattended start");
            settings.SetResume(two);
            Verify(!settings.MayResume(two, automatic) && !settings.Save(path), "Cannot persist automatic unlock authorization");
            settings.SetResume(null);
            settings.Remember(one, new(9));
            Verify(!settings.Save(path), "Unknown pace not saved");
            settings.Remember(one, new(0, true, (UnlockMode)99));
            Verify(!settings.Save(path), "Unknown mode not saved");
            settings.Remember(one, preview);
            settings.SetResume(one);
            Verify(settings.Save(path) && DesktopSettings.Load(path, out failed).MayResume(one, preview) && !failed,
                "Restore a simulated run");
            Verify(Directory.GetFiles(folder.FullName).Length == 1 && !settings.Save(Path.Combine(path, "file")),
                "No staging files left and write failure is visible");
            string before = File.ReadAllText(path);
            try
            {
                AtomicFile.Write(path, output =>
                {
                    output.WriteByte(42);
                    throw new IOException("Synthetic disk error");
                });
            }
            catch (IOException) { }
            Verify(File.ReadAllText(path) == before && Directory.GetFiles(folder.FullName).Length == 1,
                "Failed export does not truncate the existing file");
            foreach (var corrupt in new[] { "{", "{\"Devices\":null}", "{\"Version\":2}", "{\"KeepDays\":-1}",
                "{\"ResumeId\":\"123\"}", new string(' ', 150000) })
            {
                File.WriteAllText(path, corrupt);
                var safe = DesktopSettings.Load(path, out failed);
                Verify(failed && safe.KeepDays == 0 && safe.ResumeId == null && !safe.For(two).Real,
                    "Damaged settings cannot start logging or controlling Windows");
            }
            Verify(LoginStartup.Command(@"E:\My Apps\LockMe.exe") == "\"E:\\My Apps\\LockMe.exe\" --login",
                "Login command quotes the full exe name");
            Verify(new BootReport("Ready", DateTimeOffset.Now, 220, 1, 0, null).Summary.Contains("未收到广播")
                && new BootReport("Ready", DateTimeOffset.Now, 500, 1, 4, 320).Summary.Contains("4 条"),
                "Opening the adapter and receiving packets are distinct");
            Verify(new BootReport("Ready", DateTimeOffset.Now, 6000, 1, 46, 320, 3, true, -65, 5920)
                .Summary.Contains("5.9 秒") && BootTarget.Ids(phones[0]).Single() == DesktopSettings.Id(one),
                "Device-specific results display the actual detection delay");
            VerifyHistory(Path.Combine(folder.FullName, "history.csv"), Verify);
        }
        finally { folder.Delete(recursive: true); }
        Console.WriteLine($"PASS  {checks} settings and history checks");
    }

    private static void VerifyHistory(string path, Action<bool, string> verify)
    {
        var at = DateTimeOffset.Now;
        Session.Save(path, [
            new(at, "开始检测", "测试"),
            new(at, "BLE 广播", "信号"),
            new(at, "系统锁屏", "事件"),
            new(at, "解锁触发", "主动解锁"),
            new(at, "解锁核对", "登录组件返回成功，同一会话已解锁"),
            new(at.AddMilliseconds(156), "系统解锁", "事件"),
            new(at.AddSeconds(2), "系统锁屏", "事件"),
            new(at.AddSeconds(3), "解锁触发", "测试"),
            new(at.AddSeconds(3), "解锁核对", "未取得本次自动验证的成功回执"),
            new(at.AddSeconds(4), "系统解锁", "事件"),
            new(at.AddSeconds(5), "模拟解锁", "测试"),
            new(at.AddSeconds(6), "系统解锁", "其他"),
        ]);
        File.AppendAllText(path, "truncated,row");
        var report = HistoryReport.Read(path);
        verify(report is { Samples: 1, Locks: 2, Unlocks: 3, Automatic: 1, Invalid: 1, LastConfirmationMs: 156 },
            "Only a confirmed request is automatic, truncated tail ignored");
        verify(report.Events.Any(e => e.Detail.Contains("156 ms")), "Completed latency in history");
        Session.Save(path, Enumerable.Range(0, 1005).Select(i => new LogEntry(at, "状态变化", i.ToString())));
        var many = HistoryReport.Read(path);
        verify(many.EventCount == 1005 && many.Events.Count == 1000 && many.Events.First().Detail == "5",
            "History display is bounded");
    }
}

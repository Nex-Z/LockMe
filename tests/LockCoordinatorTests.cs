using LockMe;
using Microsoft.VisualBasic.FileIO;
using System.Globalization;

internal static class LockCoordinatorTests
{
    // Nothing in these tests constructs a window or calls a Windows API.
    private sealed class FakeSession : IWindowsSession
    {
        public bool Available { get; set; } = true;
        public bool Local { get; set; } = true;
        public bool Locked { get; set; }
        public double? IdleSeconds { get; set; } = 30;
        public bool? DisplayOn { get; set; } = false;
        public bool AcceptLock = true, AcceptDisplay = true, AcceptUnlock = true;
        public int Locks, Displays, Unlocks;
        public readonly List<string> Events = [];

        public bool RequestLock() { Locks++; return AcceptLock; }
        public bool RequestDisplay() { Displays++; return AcceptDisplay; }
        public bool RequestUnlock() { Unlocks++; return AcceptUnlock; }

        public LockCoordinator Start(bool real = true, UnlockMode mode = UnlockMode.Active)
        {
            var coordinator = new LockCoordinator(this, (label, _) => Events.Add(label));
            coordinator.Start(real, mode);
            return coordinator;
        }

        public void Display(LockCoordinator coordinator, double second, bool on)
        {
            DisplayOn = on;
            coordinator.OnDisplayChange(At(second), on);
        }

        public void Notify(LockCoordinator coordinator, bool locked)
        {
            Locked = locked;
            coordinator.OnSessionChange(locked);
        }
    }

    private static DateTimeOffset At(double seconds) => DateTimeOffset.UnixEpoch.AddSeconds(seconds);

    internal static void Run()
    {
        SafetyGates();
        Departure();
        IdleWait();
        Confirmation();
        Return();
        ReturnWithDisplayStillOn();
        ReturnAfterScreenTimeout();
        ScreenEvidence();
        Wake();
        WakeRejections();
        SignalRoundTrip();
    }

    private static void SignalRoundTrip()
    {
        var session = new Session();
        session.Begin(At(0), interval: 0, real: true);
        var detector = session.Primary.Detector;
        var evidence = new NearEvidence();
        var windows = new FakeSession();
        var controller = windows.Start();

        void Read(int second, int? dbm = null)
        {
            var now = At(second);
            session.Advance(now, dbm);
            bool near = evidence.Update(now, session.Rules, detector.State, dbm, detector.Filtered);
            controller.Tick(now, detector.State == Phase.Away, near, radioHealthy: true);
        }

        void Confirm(int second, bool locked)
        {
            evidence.Clear();
            session.SystemTransition(At(second), locked);
            windows.Notify(controller, locked);
        }

        Read(0, -50);
        Check(!controller.Protecting);
        Read(1, -51);
        Check(controller.Protecting);
        Read(15);
        Check(detector.State == Phase.Leaving && windows.Locks == 0);
        Read(16);
        Check(detector.State == Phase.Away && windows.Locks == 1 && session.SystemLocks == 0);
        Confirm(17, true);
        Check(windows.Locked && session.SystemLocks == 1);

        Read(20, -52);
        Read(21, -51);
        Read(23);
        Check(detector.State == Phase.Returning && windows.Displays == 0 && windows.Unlocks == 0);
        Read(24);
        Check(detector.State == Phase.Present && windows.Displays == 1 && windows.Unlocks == 1);
        Read(25, -50);
        Read(26, -51);
        Check(windows.Locked && session.SystemUnlocks == 0 && !controller.Protecting);
        Check(windows.Displays == 1 && windows.Locks == 1 && windows.Unlocks == 1);
        Confirm(27, false);
        Check(!windows.Locked && session.SystemUnlocks == 1);
        Read(28, -51);
        Check(!controller.Protecting);
        Read(29, -50);
        Check(controller.Protecting && windows.Displays == 1);
        Check(session.Retune(At(30), session.Rules with { Threshold = -64 }));
        evidence.Clear();
        controller.ReconfirmPresence();
        Read(45);
        Check(!controller.Protecting && windows.Locks == 1);
    }

    private static void SafetyGates()
    {
        var simulation = new FakeSession();
        var off = simulation.Start(real: false);
        off.Tick(At(0), false, true, true);
        off.Tick(At(15), true, false, true);
        simulation.Notify(off, true);
        off.Tick(At(20), false, true, true);
        Check(simulation.Events.Count + simulation.Locks + simulation.Displays + simulation.Unlocks == 0);

        FakeSession[] refused = [new() { Available = false }, new() { Local = false },
            new() { Locked = true }, new() { IdleSeconds = null }];
        foreach (var session in refused)
        {
            var controller = session.Start();
            session.Available = session.Local = true;
            session.IdleSeconds = 30;
            session.Notify(controller, false);
            controller.Tick(At(0), false, true, true);
            controller.Tick(At(15), true, false, true);
            Check(session.Locks + session.Displays + session.Unlocks == 0);
        }

        var remote = new FakeSession();
        var c = remote.Start();
        c.Tick(At(0), false, true, true);
        remote.Local = false;
        c.Tick(At(15), true, false, true);
        remote.Local = true;
        c.Tick(At(20), false, true, true);
        c.Tick(At(35), true, false, true);
        Check(remote.Locks + remote.Displays + remote.Unlocks == 0);
    }

    private static void Departure()
    {
        var session = new FakeSession();
        var c = session.Start();
        c.Tick(At(0), false, false, true);
        c.Tick(At(15), true, false, true); // Starting in absence never arms.
        c.Tick(At(20), false, true, true);
        c.Tick(At(35), true, false, false);
        c.Tick(At(36), true, false, true);
        Check(session.Locks == 0);

        session.AcceptLock = false;
        c.Tick(At(40), false, true, true);
        c.Tick(At(55), true, false, true);
        c.Tick(At(90), true, false, true);
        Check(session.Locks == 1 && session.Events.Last() == "锁屏失败");
        session.Notify(c, true); // A subsequent manual lock is unrelated.
        c.Tick(At(91), false, true, true);
        Check(session.Displays == 0 && session.Unlocks == 0);
        session.Notify(c, false);
        c.Tick(At(110), true, false, true);
        Check(session.Locks == 1);
        c.Tick(At(111), false, true, true);
        c.Tick(At(130), true, false, true);
        Check(session.Locks == 2);
    }

    private static void IdleWait()
    {
        foreach (double? idle in new double?[] { null, double.NaN, double.PositiveInfinity, -1, 0, 2.99 })
        {
            var session = new FakeSession();
            var c = session.Start();
            c.Tick(At(0), false, true, true);
            session.IdleSeconds = idle;
            c.Tick(At(10), true, false, true);
            session.IdleSeconds = 16;
            c.Tick(At(24), true, false, true);
            Check(session.Locks == 0);
        }

        var pc = new FakeSession { IdleSeconds = 10 };
        var wait = pc.Start();
        wait.Tick(At(0), false, true, true);
        wait.Tick(At(10), true, false, true);
        pc.IdleSeconds = 14.9;
        wait.Tick(At(14.9), true, false, true);
        Check(pc.Locks == 0);
        pc.IdleSeconds = 15;
        wait.Tick(At(15), true, false, true);
        Check(pc.Locks == 1);

        foreach (string cause in new[] { "input", "late input", "return", "timeout", "radio", "stop" })
        {
            var session = new FakeSession { IdleSeconds = 3 };
            var c = session.Start();
            c.Tick(At(0), false, true, true);
            c.Tick(At(10), true, false, true);
            if (cause == "stop") c.Stop();
            if (cause == "timeout") session.IdleSeconds = 25;
            if (cause == "input") session.IdleSeconds = 0;
            if (cause == "late input") session.IdleSeconds = 5;
            c.Tick(At(cause == "timeout" ? 30 : 16), cause != "return", false, cause != "radio");
            session.IdleSeconds = 20;
            c.Tick(At(35), true, false, true);
            Check(session.Locks == 0);
        }
    }

    private static void Confirmation()
    {
        foreach (string cause in new[] { "manual", "timeout", "return", "radio", "input", "no WTS", "stop" })
        {
            var session = new FakeSession();
            var c = session.Start();
            c.Tick(At(0), false, true, true);
            Check(c.Enabled && c.Protecting);
            if (cause != "manual")
            {
                c.Tick(At(15), true, false, true);
                c.Tick(At(16), true, false, true);
                Check(session.Locks == 1 && !c.Protecting && session.Events.Last() == "请求锁屏");
            }
            if (cause == "timeout")
            {
                c.Tick(At(20), true, false, true);
                c.Tick(At(30), true, false, true);
                Check(session.Locks == 1 && session.Events.Last() == "确认超时");
            }
            if (cause == "return") c.Tick(At(17), false, true, true);
            if (cause == "radio") c.Tick(At(17), true, false, false);
            if (cause == "input") session.IdleSeconds = 0;
            if (cause == "stop") c.Stop();
            if (cause == "no WTS") session.Locked = true;
            else session.Notify(c, true);
            c.Tick(At(40), false, true, true);
            c.Tick(At(50), false, true, true);
            Check(session.Displays == 0 && session.Unlocks == 0 && session.Locks == (cause == "manual" ? 0 : 1));
        }
    }

    private static void Return()
    {
        foreach (string cause in new[] { "normal", "off", "failed", "rejected", "remote", "radio", "stop", "unlock", "relock" })
        {
            var session = new FakeSession { AcceptDisplay = cause != "failed", AcceptUnlock = cause != "rejected" };
            var c = session.Start(mode: cause == "off" ? UnlockMode.Manual : UnlockMode.Active);
            c.Tick(At(0), false, true, true);
            c.Tick(At(15), true, false, true);
            session.Locked = true;
            c.Tick(At(16), true, false, true); // Polling can run before WTS delivery.
            session.Notify(c, true);
            c.Tick(At(17), true, false, true);
            c.Tick(At(18), false, false, true);
            Check(session.Locks == 1 && session.Displays == 0 && session.Unlocks == 0);
            if (cause == "remote") session.Local = false;
            if (cause == "radio") c.Tick(At(19), false, true, false);
            if (cause == "stop") c.Stop();
            if (cause == "unlock") session.Notify(c, false);
            if (cause == "relock") session.Notify(c, true); // No matching unlock notification.
            c.Tick(At(20), false, true, true);
            c.Tick(At(21), false, true, true);
            if (cause != "rejected")
                Check(session.Displays == (cause is "normal" or "failed" ? 1 : 0));
            Check(session.Unlocks == (cause is "normal" or "failed" or "rejected" ? 1 : 0));
            if (cause is "rejected" or "failed" or "off")
            {
                int displays = session.Displays;
                session.IdleSeconds = 0;
                session.Display(c, 22, true);
                c.Tick(At(23), false, true, true, newStrong: true);
                c.Tick(At(60), false, true, true, newStrong: true);
                Check(session.Locked && session.Displays == displays && displays <= 1);
                Check(session.Unlocks == (cause == "off" ? 0 : 1));
            }
            if (cause == "normal")
            {
                Check(session.Locked);
                session.Notify(c, false);
                c.Tick(At(22), true, false, true);
                c.Tick(At(40), true, false, true);
                Check(session.Locks == 1 && !c.Protecting);
                c.Tick(At(45), false, true, true);
                c.Tick(At(60), true, false, true);
                Check(session.Locks == 2);
            }
        }
    }

    private static (FakeSession, LockCoordinator) AwaitWake(bool? displayOn = true, bool manualLock = false,
        bool confirmed = true)
    {
        var session = new FakeSession { DisplayOn = displayOn };
        var c = session.Start(mode: UnlockMode.OnWake);
        c.Tick(At(0), false, true, true);
        if (!manualLock) c.Tick(At(15), true, false, true);
        if (confirmed) session.Notify(c, true);
        else session.Locked = true; // A read of the lock flag alone is not confirmation.
        Check(session.Locks == (manualLock ? 0 : 1) && session.Displays + session.Unlocks == 0);
        return (session, c);
    }

    private static void ReturnWithDisplayStillOn()
    {
        // The phone returns before Windows turns the screen off. There is
        // no display transition or input, only a confirmed return.
        var (session, c) = AwaitWake(displayOn: true);
        c.Tick(At(16), true, false, true);
        c.Tick(At(19), false, false, true, newStrong: true);
        Check(session.Displays + session.Unlocks == 0);
        // The confirmation delay normally expires on a timer, not on a packet.
        c.Tick(At(22), false, true, true);
        if (session.Unlocks != 1 || session.Displays != 0 || !session.Locked)
            throw new InvalidOperationException("OnWake: a confirmed return while continuously lit must request unlock once without waking the display");
        c.Tick(At(25), false, true, true, newStrong: true);
        Check(session.Unlocks == 1 && session.Displays == 0);

        // Neither a manual lock nor a missing lock confirmation permits
        // this shortcut, even with a strong signal and a lit display.
        foreach (var (windows, controller) in new[]
            { AwaitWake(manualLock: true), AwaitWake(confirmed: false), AwaitWake(displayOn: null) })
        {
            controller.Tick(At(22), false, true, true, newStrong: true);
            Check(windows.Displays + windows.Unlocks == 0);
        }
    }

    // One passive default-policy run. Use the recorded system lock as the
    // acknowledgement and the real decision timestamp as a clock tick only.
    // Older CSVs don't contain monitor/input state. Model the reported lit
    // screen, idle console and a healthy radio; no OS actions are performed.
    internal static void ReplayLitReturn(string path)
    {
        using var reader = new TextFieldParser(path);
        reader.SetDelimiters(",");
        var header = reader.ReadFields()!;
        int clock = Array.IndexOf(header, "本地时间"), kind = Array.IndexOf(header, "事件");
        int rssi = Array.IndexOf(header, "BLE信号_dBm");
        var session = new Session();
        var near = new NearEvidence();
        var os = new FakeSession { DisplayOn = true };
        var coordinator = os.Start(mode: UnlockMode.OnWake);
        int packets = 0, confirmations = 0;
        bool found = false;
        while (!reader.EndOfData)
        {
            var row = reader.ReadFields()!;
            var time = DateTimeOffset.Parse(row[clock], CultureInfo.InvariantCulture);
            switch (row[kind])
            {
                case "开始检测": session.Begin(time, 0, real: true); continue;
                case "系统锁屏":
                    Check(os.Locks == 1);
                    near.Clear();
                    os.Notify(coordinator, true);
                    confirmations++;
                    continue;
                case "系统解锁":
                    Check(found && os.Locked);
                    os.Notify(coordinator, false);
                    continue;
                case "判定返回":
                case "判定离开":
                    session.Advance(time);
                    break;
                case "BLE 广播":
                    packets++;
                    session.Observe(new(time, int.Parse(row[rssi], CultureInfo.InvariantCulture), null, true, "BLE"), time);
                    break;
                default: continue;
            }
            var detector = session.Primary.Detector;
            int? raw = row[kind] == "BLE 广播" ? session.Rssi : null;
            bool fresh = near.Update(time, session.Rules, detector.State, raw, detector.Filtered);
            coordinator.Tick(time, detector.State == Phase.Away, fresh, true, newStrong: raw >= session.Rules.Threshold);
            if (row[kind] != "判定返回") continue;
            Console.WriteLine($"Lit replay {time:HH:mm:ss.fff}: {detector.State}, filtered={detector.Filtered}, fresh={fresh}, lock-confirmed={os.Locked}, unlock-requests={os.Unlocks}, display-requests={os.Displays}, {coordinator.Status}");
            Check(fresh && os.Locked && confirmations == 1);
            found = true;
            Check(os.Unlocks == 1 && os.Displays == 0);
        }
        Check(found && os.Locks == 1 && os.Unlocks == 1 && os.Displays == 0);
        Console.WriteLine($"PASS  continuously lit replay of {packets} BLE readings");
    }

    private static void ReturnAfterScreenTimeout()
    {
        var (session, c) = AwaitWake(displayOn: true);
        c.Tick(At(30), true, false, true);
        session.Display(c, 75, false);
        session.IdleSeconds = 120;
        c.Tick(At(120), false, true, true, newStrong: true);
        c.Tick(At(180), false, true, true, newStrong: true);
        Check(session.Displays + session.Unlocks == 0);
        session.IdleSeconds = 0;
        session.Display(c, 181, true);
        c.Tick(At(182), false, true, true, newStrong: false);
        Check(session.Displays + session.Unlocks == 0);
        c.Tick(At(183), false, true, true, newStrong: true);
        Check(session.Unlocks == 1 && session.Displays == 0 && session.Locked);
    }

    private static void Wake()
    {
        foreach (var scenario in new[] { "normal", "already dark", "rejected", "delayed" })
        {
            var (session, c) = AwaitWake(displayOn: scenario != "already dark");
            session.AcceptUnlock = scenario != "rejected";
            if (scenario != "already dark") session.Display(c, 16, false);
            // Even fresh proximity alone must leave a dark screen alone.
            c.Tick(At(19), false, true, true, newStrong: true);
            Check(session.Unlocks + session.Displays == 0);
            session.IdleSeconds = scenario == "normal" ? 2 : 0;
            session.Display(c, 20, true);
            c.Tick(At(20), false, true, true); // Replaying pre-wake evidence is insufficient.
            Check(session.Unlocks + session.Displays == 0);
            double delay = scenario == "delayed" ? 7.5 : 0.5;
            session.IdleSeconds += delay;
            c.Tick(At(20 + delay), false, true, true, newStrong: true);
            Check(session.Unlocks == 1 && session.Displays == 0 && session.Locked);
            c.Tick(At(28), false, true, true, newStrong: true);
            session.Display(c, 30, false);
            session.IdleSeconds = 0;
            session.Display(c, 31, true);
            c.Tick(At(32), false, true, true, newStrong: true);
            Check(session.Unlocks == 1 && session.Displays == 0);
        }
    }

    private static void ScreenEvidence()
    {
        // Loss of display visibility breaks the continuous-on guarantee.
        foreach (bool? unavailable in new bool?[] { null, false })
        {
            var (pc, detector) = AwaitWake();
            pc.DisplayOn = unavailable;
            detector.Tick(At(18), true, false, true);
            pc.DisplayOn = true;
            detector.Tick(At(20), false, true, true, newStrong: true);
            Check(pc.Unlocks == 0 && pc.Displays == 0);
        }
        // A new post-wake hit can arrive just before a timer finishes
        // confirming the return. The timer is not itself a radio sample.
        var (session, c) = AwaitWake(displayOn: false);
        session.IdleSeconds = 0;
        session.Display(c, 20, true);
        c.Tick(At(21), false, false, true, newStrong: true);
        Check(session.Unlocks == 0);
        c.Tick(At(24), false, true, true);
        Check(session.Unlocks == 1 && session.Displays == 0);
    }

    private static void WakeRejections()
    {
        string[] cases = ["Win+L", "no WTS", "unknown", "no input", "old input", "unknown input",
            "expired", "no new sample", "not near", "off again", "stopped", "lost radio", "remote", "unlocked"];
        foreach (string reason in cases)
        {
            var (session, c) = AwaitWake(reason == "unknown" ? null : true, reason == "Win+L", reason != "no WTS");
            if (reason != "unknown") session.Display(c, 16, false);
            session.IdleSeconds = reason switch
            {
                "no input" => 30,
                "old input" => 2.1,
                "unknown input" => null,
                _ => 0
            };
            session.Display(c, 20, true);
            if (reason == "off again") session.Display(c, 20.5, false);
            if (reason == "stopped") c.Stop();
            if (reason == "lost radio") c.Tick(At(20.5), false, true, false);
            if (reason == "remote") session.Local = false;
            if (reason == "unlocked") session.Notify(c, false);
            if (reason != "expired")
                c.Tick(At(21), false, reason != "not near", true, newStrong: reason != "no new sample");
            session.IdleSeconds += 9;
            c.Tick(At(29), false, true, true, newStrong: true);
            if (session.Displays + session.Unlocks != 0)
                throw new InvalidOperationException($"Unexpected action on wake: {reason}");
        }
    }

    private static void Check(bool ok, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!ok) throw new InvalidOperationException($"LockCoordinator check failed on line {line}");
    }
}

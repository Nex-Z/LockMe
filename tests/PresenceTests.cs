using System.Globalization;
using System.IO;
using LockMe;
using Microsoft.VisualBasic.FileIO;

internal static class PresenceTests
{
    private static DateTimeOffset At(double seconds) => DateTimeOffset.UnixEpoch.AddSeconds(seconds);

    public static void Run(string? csvPath)
    {
        int checks = 0;
        void Check(bool ok, string name)
        {
            if (!ok) throw new InvalidOperationException(name);
            checks++;
        }

        var mixed = new Presence(new(Threshold: -70, UnlockSeconds: 0), false);
        mixed.Advance(At(0), -127, false);
        mixed.Advance(At(60));
        Check(mixed.State == Phase.Waiting && !mixed.Locked, "Missing initial signal");
        mixed.Advance(At(61), success: true);
        Check(mixed.State == Phase.Present && mixed.LeaveRemaining == 15, "First SDP response");
        mixed.Advance(At(69));
        Check(mixed.State == Phase.Leaving && mixed.LeaveRemaining == 7, "Suspected absence");
        mixed.Advance(At(70), success: false);
        mixed.Advance(At(71), -91);
        Check(mixed.State == Phase.Present && !mixed.HasFailure, "Packet loss recovered");
        mixed.Advance(At(86));
        Check(!mixed.Locked && mixed.LeaveRemaining == 0, "No SDP failure since last signal");
        mixed.Advance(At(87), success: false);
        Check(mixed.State == Phase.Away && mixed.Locked && mixed.LeaveRemaining == null &&
            !mixed.WeakLock && mixed.WeakCount == 0, "Mixed absence clears weak samples");
        mixed.Advance(At(88), -78, true);
        Check(mixed.State == Phase.Away && mixed.HasSuccess, "Weak broadcast does not unlock");
        mixed.Advance(At(89), -70);
        mixed.Advance(At(89), -70);
        mixed.Advance(At(87), -50);
        Check(mixed.State == Phase.Returning && mixed.StrongCount == 1 && mixed.ReturnRemaining == 10,
            "Late and duplicate samples");
        mixed.Advance(At(92));
        Check(mixed.ReturnRemaining == 7 && mixed.Locked, "Rolling return window");
        mixed.Advance(At(100));
        Check(mixed.State == Phase.Away && !mixed.HasSuccess && mixed.StrongCount == 0, "Expired evidence");
        mixed.Advance(At(101), -55, true);
        mixed.Advance(At(102), success: false);
        mixed.Advance(At(103), -63);
        Check(mixed.Locked && !mixed.HasSuccess && mixed.StrongCount == 2, "Last completed probe was a failure");
        mixed.Advance(At(104), success: true);
        Check(!mixed.Locked && mixed.StrongCount == 0 && mixed.LeaveRemaining == 15, "Mixed return");

        var passive = new Presence(new(8, -60, 6, 2, UnlockSeconds: 0), true);
        passive.Advance(At(0), success: true);
        Check(passive.State == Phase.Waiting, "Ignore probes in passive mode");
        passive.Advance(At(1), -55);
        passive.Advance(At(8.9), success: true);
        Check(!passive.Locked && passive.LeaveRemaining == 1, "No premature expiry");
        passive.Advance(At(9));
        Check(passive.Locked, "Passive timeout");
        passive.Advance(At(10), -61);
        passive.Advance(At(12), -60);
        Check(passive.Locked && passive.StrongCount == 1, "Custom threshold");
        passive.Advance(At(18), -56);
        Check(!passive.Locked, "Inclusive return window");
        passive.Advance(At(26));
        passive.Advance(At(27), -55);
        Check(passive.Locked && passive.StrongCount == 1, "Previous walk cannot count toward next walk");

        var delay = new Presence(new(), false);
        delay.Advance(At(0), -65);
        delay.Advance(At(16), success: false);
        delay.Advance(At(17), -55, true);
        delay.Advance(At(18), -57);
        Check(delay.Locked && delay.UnlockRemaining == 3, "Start unlock timer");
        delay.Advance(At(19), success: false);
        Check(delay.Locked && delay.UnlockRemaining == null, "Cancel on SDP failure");
        delay.Advance(At(26), success: true);
        delay.Advance(At(27.5), -55);
        Check(delay.Locked && delay.UnlockRemaining == 3, "Window lapse resets countdown");
        delay.Advance(At(28.5));
        Check(delay.UnlockRemaining == null && delay.Locked, "Expired broadcast cancels countdown");
        delay.Advance(At(29), -55);
        delay.Advance(At(31));
        Check(delay.UnlockRemaining == 1 && delay.Locked, "Unlock remains pending");
        delay.Advance(At(32));
        Check(delay.State == Phase.Present && delay.UnlockRemaining == null, "Unlock after stable evidence");
        CheckWeakSignal(Check);
        CheckReturnTiming(Check);
        CheckSmoothing(Check);
        Console.WriteLine($"PASS  {checks} presence checks");

        if (csvPath == null) return;
        Replay(csvPath, passive: false);
        Replay(csvPath, passive: true);
    }

    private static void CheckWeakSignal(Action<bool, string> check)
    {
        foreach (bool passive in new[] { false, true })
        {
            var p = new Presence(new(), passive);
            p.Advance(At(0), -80, true);
            p.Advance(At(0), -85);
            p.Advance(At(1), -127);
            p.Advance(At(2), -90);
            p.Advance(At(1), -65);
            check(p.State == Phase.Leaving && p.WeakCount == 2 && p.WeakSpanSeconds == 2,
                "Suspect departure on two distinct valid weak broadcasts");
            p.Advance(At(9.999), -81);
            p.Advance(At(10), success: true);
            check(!p.Locked && p.WeakCount == 3 && p.WeakSpanSeconds == 9,
                "Time and probes cannot extend a short weak streak");
            p.Advance(At(10), -80);
            check(p.Locked && p.WeakLock && p.WeakCount == 0 && p.WeakSpanSeconds == 0 &&
                p.HasSuccess == !passive, "Weak signal at ten seconds locks even with SDP success");
            p.Advance(At(11), -81);
            p.Advance(At(12), -65, true);
            p.Advance(At(13), -64);
            p.Advance(At(15.999), -71);
            check(p.WeakLock && p.WeakCount == 0 && p.StrongCount == 2 && p.UnlockRemaining == 1,
                "A marginal sample preserves both valid hits and the pending unlock");
            p.Advance(At(16));
            check(!p.Locked && !p.WeakLock && p.StrongCount == 0, "Three stable seconds clear weak lock");
            p.Advance(At(17), -80);
            check(p.State == Phase.Present && p.WeakCount == 1, "Next departure starts fresh");
        }

        var custom = new Presence(new(WeakThreshold: -85), false);
        custom.Advance(At(0), -87);
        custom.Advance(At(5), -90);
        custom.Advance(At(9), -84);
        check(custom.WeakCount == 2 && custom.WeakSpanSeconds == 5,
            "One outlier does not extend the weak streak");
        custom.Advance(At(10), -84);
        check(custom.State == Phase.Present && custom.WeakCount == 0,
            "Sustained recovery above the configured weak threshold breaks the streak");
        custom.Advance(At(11), -85);
        custom.Advance(At(12), -87);
        custom.Advance(At(31.001), -85);
        check(!custom.Locked && custom.WeakCount == 2 && custom.WeakSpanSeconds == 19,
            "Only the most recent twenty seconds count");
        custom.Advance(At(32), -86, true);
        check(custom.WeakLock && custom.Locked, "Twenty-second window includes its boundary");
    }

    private static void CheckReturnTiming(Action<bool, string> check)
    {
        var p = new Presence(new(), false);
        p.Advance(At(0), -60);
        p.Advance(At(15), success: false);
        p.Advance(At(16), success: true);
        p.Advance(At(23), -65);
        p.Advance(At(24), -65);
        check(p.NextDeadline == At(27), "Hold starts with the second qualifying hit");
        p.Advance(At(26));
        check(p.UnlockRemaining == 1 && p.HasSuccess, "SDP success is valid at the window boundary");
        p.Advance(At(26.5));
        check(p.Locked && p.StrongCount == 2 && p.NextDeadline == null && p.UnlockRemaining == null,
            "Stale SDP cancels a pending unlock despite two strong samples");
        p.Advance(At(27.25), success: true);
        p.Advance(At(28), -69);
        check(p.NextDeadline == At(30.25), "New SDP restarts the delay and extra hits do not postpone it");
        p.Advance(At(30.25));
        check(!p.Locked, "Unlock at the exact delayed deadline");

        var passive = new Presence(new(), true);
        passive.Advance(At(0), -60);
        passive.Advance(At(15));
        passive.Advance(At(16), -65);
        passive.Advance(At(17.5), -60);
        var times = new List<DateTimeOffset>();
        while (passive.NextDeadline is { } due && due < At(45))
        {
            times.Add(due);
            passive.Advance(due);
        }
        check(times.SequenceEqual(new[] { At(20.5), At(32.5) }) && passive.Locked && !passive.WeakLock,
            "A sparse trace includes both a delayed unlock and the next silence lock");
    }

    private static void CheckSmoothing(Action<bool, string> check)
    {
        var p = new Presence(new(), true);
        p.Advance(At(0), -61);
        p.Advance(At(1), -59);
        p.Advance(At(2), -104);
        check(p.Filtered == -61 && !p.Locked && p.WeakCount == 1, "Median rejects an isolated dip");
        for (int second = 3; second <= 35; second++) p.Advance(At(second), -70);
        check(!p.Locked && p.State == Phase.Present, "Intermediate strengths preserve presence");
        p.Advance(At(50));
        check(p.Locked, "No fresh samples eventually locks");
        for (int second = 51; second <= 70; second++) p.Advance(At(second), -68);
        check(p.Locked && p.StrongCount == 0, "Intermediate strengths preserve lock");
        p.Advance(At(71), -49);
        check(p.Locked && p.Filtered == -68, "Isolated strong outlier");
        p.Advance(At(72), -72);
        check(p.StrongCount == 0 && p.Locked, "Recovery must persist");
        p.Advance(At(73), -59);
        p.Advance(At(74), -60);
        check(p.UnlockRemaining == 3, "Two genuine hits start confirmation");
        p.Advance(At(75), -78);
        p.Advance(At(76), -75);
        p.Advance(At(78));
        check(p.Locked && p.UnlockRemaining == null, "Loss of smoothed strength cancels the unlock");
        p.Advance(At(90), -53);
        check(p.Filtered == -53 && p.StrongCount == 1, "Stale readings do not enter the new median");
        p.Advance(At(92), -65);
        p.Advance(At(95));
        check(!p.Locked && p.State == Phase.Present, "Unassisted BLE return");
    }

    // Replay only raw evidence. In passive mode this is a counterfactual filter
    // of a mixed trace, not a measurement of a second physical walk.
    private static void Replay(string path, bool passive)
    {
        using var reader = new TextFieldParser(path);
        reader.SetDelimiters(",");
        var header = reader.ReadFields() ?? throw new InvalidDataException("Empty recording");
        int Column(string name)
        {
            int i = Array.IndexOf(header, name);
            return i >= 0 ? i : throw new InvalidDataException("Missing column " + name);
        }
        int clock = Column("本地时间"), type = Column("事件"), detail = Column("详情");
        int dbm = Column("BLE信号_dBm"), ok = Column("查询成功");
        var policy = new Policy();
        var detector = new Presence(policy, passive);
        var score = new TrialStats();
        int run = 0;
        bool running = false;
        Console.WriteLine(passive ? "BLE-only replay" : "BLE + SDP replay");

        void Feed(DateTimeOffset now, int? signal = null, bool? probe = null)
        {
            bool before = detector.Locked;
            detector.Advance(now, signal, probe);
            if (before == detector.Locked) return;
            score.Transition(now, detector.Locked);
            Console.WriteLine($"  {now:HH:mm:ss.fff} {detector.State} {score.LastResult}");
        }

        void Report()
        {
            score.Finish();
            Console.WriteLine(score.Marks == 0 ? $"  Run {run}: no manual marks, not scored" :
                $"  Run {run}: {score.Correct}/{score.Marks} matched, " +
                $"{score.FalseLocks} extra locks, {score.FalseUnlocks} extra unlocks, {score.Misses} missed");
            running = false;
        }

        while (!reader.EndOfData)
        {
            var row = reader.ReadFields()!;
            var time = DateTimeOffset.Parse(row[clock], CultureInfo.InvariantCulture);
            if (row[type] == "开始检测")
            {
                if (running) Report();
                detector = new Presence(policy, passive);
                score = new TrialStats();
                run++;
                running = true;
            }
            if (!running) continue;
            // An unlock and a subsequent silence lock can both fall between
            // reports. Evidence exactly at a deadline is evaluated with that tick.
            while (detector.NextDeadline is { } due && due < time) Feed(due);
            if (row[type] == "位置标记") score.Mark(time, row[detail] == "离开");
            int? signal = row[type] == "BLE 广播" ? int.Parse(row[dbm], CultureInfo.InvariantCulture) : null;
            bool? probe = !passive && (row[type] is "查询成功" or "未响应") ? row[ok] == "1" : null;
            Feed(time, signal, probe);
            if (row[type] == "停止检测") Report();
        }
        if (running) Report();
        if (run == 0) throw new InvalidDataException("No test runs in recording");
    }
}

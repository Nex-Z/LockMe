using System.IO;
using System.Text.Json.Nodes;
using LockMe;

internal static class AdaptiveLearningTests
{
    private static readonly DateTimeOffset Start = new(2026, 2, 1, 9, 0, 0, TimeSpan.FromHours(8));
    private static DateTimeOffset At(int day, int second) => Start.AddDays(day).AddSeconds(second);

    private static void Signals(AdaptiveLearning model, int day, int start, int length, int dbm, bool active)
    {
        for (int t = start; t < start + length; t++)
        {
            var now = At(day, t);
            model.Observe(now, null, null, active);
            model.Observe(now, dbm, dbm, active);
        }
    }

    private static void AutoDay(AdaptiveLearning model, int day, int near = -56, int far = -78)
    {
        Signals(model, day, 0, 21, near, true);
        Signals(model, day, 21, 21, far, false);
    }

    public static void Run()
    {
        var directory = Directory.CreateTempSubdirectory("LockMe-Learning-");
        try
        {
            string temp = directory.FullName;
            var baseline = new Policy();
            AdaptiveLearning Load(ulong key) => AdaptiveLearning.Load(key, baseline, temp);
            var model = Load(1);
            Check(model.Enabled && model.AutoLock && model.AutoReturn && !model.CanUndo);
            AutoDay(model, 0);
            Check(!model.Evaluate(At(0, 60)) && model.Effective == baseline);
            Check(model.Duration == TimeSpan.FromSeconds(41) && model.Samples == 42);
            Check(model.NearSamples == 21 && model.AwaySamples == 21 && model.Days == 1);
            Check(model.Save());

            // The second day's independent evidence improves an actual missed
            // weak-signal lock. It cannot relax the return rule on its own.
            model = Load(1);
            AutoDay(model, 1);
            Check(model.Evaluate(At(1, 60)));
            Check(model.Effective == baseline with { WeakThreshold = -78 });
            Check(model.CanUndo && model.SuggestedWeak > -78 && model.SuggestedReturn == null);
            Check(!model.Evaluate(At(1, 120)) && !model.Evaluate(At(2, 60)));
            Check(model.Save());
            Check(Load(2).Effective == baseline && Load(2).Samples == 0);
            model = Load(1);
            Check(model.Days == 2 && model.History.Count == 1 && model.CanUndo && model.SuggestedWeak > -78);
            Check(model.Effective.WeakThreshold == -78 && model.Duration == TimeSpan.FromSeconds(82));
            model.Undo();
            Check(model.Effective == baseline && !model.CanUndo && model.History.Count == 2);
            Check(!model.Evaluate(At(1, 180)));

            var paused = Load(3);
            Signals(paused, 0, 0, 21, -56, true);
            paused.Enabled = false;
            paused.ObserveUnlock(At(0, 22));
            Signals(paused, 0, 23, 21, -78, false);
            Check(!paused.Evaluate(At(0, 45)) && paused.Samples == 21);
            Check(paused.Save() && !Load(3).Enabled);
            paused.Enabled = true;
            Signals(paused, 0, 46, 21, -78, false);
            Check(paused.AwaySamples == 0 && paused.NearSamples == 21 && paused.Duration.TotalSeconds == 40);
            paused.AutoLock = false;
            paused.Reset();
            Check(paused.Samples == 0 && paused.History.Count == 0 && !paused.AutoLock);
            AutoDay(paused, 1);
            AutoDay(paused, 2);
            Check(!paused.Evaluate(At(2, 60)) && paused.SuggestedWeak.HasValue);
            paused.AutoLock = true;
            Check(paused.Evaluate(At(2, 120)));
            var manual = baseline with { Threshold = -60, WeakThreshold = -84 };
            paused.Rebase(manual);
            Check(paused.Effective == manual && paused.Samples == 84 && !paused.CanUndo);
            Check(!paused.Evaluate(At(2, 180)) && paused.Save());
            Check(AdaptiveLearning.Load(3, manual, temp).Effective == manual);
            Check(Load(3).Effective == baseline);

            CheckEvidence(Load(4));
            CheckReturn(Load(5));
            CheckReplay(Load(6));
            CheckFalseReturn(Load(7));
            CheckStorage(temp);
        }
        finally { directory.Delete(recursive: true); }
    }

    private static void CheckEvidence(AdaptiveLearning model)
    {
        for (int d = 0; d < 2; d++)
        {
            Signals(model, d, 0, 21, -56, true);
            Signals(model, d, 21, 21, -56, false);
            Signals(model, d, 42, 8, -88, false);
            for (int t = 50; t < 80; t++) model.Observe(At(d, t), -88, -56, false);
            for (int t = 80; t < 180; t++) model.Observe(At(d, t), null, null, false);
            model.Observe(At(d, 180), -127, -127, false);
            model.Observe(At(d, 181), 21, 21, false);
            model.EndSession();
            Signals(model, d, 190, 21, -90, false);
        }
        Check(model.AwaySamples == 0 && model.Samples == 202 && !model.Evaluate(At(1, 220)));
    }

    private static void CheckReturn(AdaptiveLearning model)
    {
        model.AutoLock = false;
        model.AutoReturn = false;
        for (int d = 0; d < 2; d++)
        {
            model.Mark(At(d, 0), away: true);
            Signals(model, d, 0, 10, -56, true); // Walking out.
            Signals(model, d, 10, 21, -87, false);
            if (d == 0) model.ObserveUnlock(At(d, 31));
            else model.Mark(At(d, 31), away: false);
            Signals(model, d, 31, 21, -66, false);
        }
        Check(model.NearSamples == 42 && model.AwaySamples == 42);
        Check(!model.Evaluate(At(1, 60)) && model.SuggestedReturn <= -67);
        model.AutoReturn = true;
        Check(model.Evaluate(At(1, 120)));
        Check(model.Effective == new Policy(Threshold: -67));
        model.AutoReturn = false;
        Check(model.Save());
        model.Reset();
        Check(model.Effective == new Policy() && !model.CanUndo && model.Days == 0);
    }

    private static void CheckReplay(AdaptiveLearning model)
    {
        // One rare, sustained weak desk window slips under the 10% tail.
        // A simple percentile fit will lose it, replay must veto the step.
        Signals(model, 0, 0, 11, -79, true);
        Signals(model, 0, 11, 94, -56, true);
        Signals(model, 0, 105, 21, -78, false);
        AutoDay(model, 1);
        Check(!model.Evaluate(At(1, 60)) && model.SuggestedWeak > -78);
        Check(model.Status.Contains("回放") && !model.CanUndo);

        model.Reset();
        AutoDay(model, 0);
        AutoDay(model, 1);
        Check(model.Evaluate(At(1, 60)));
        Signals(model, 1, 70, 21, -79, true);
        Check(model.Evaluate(At(1, 100)));
        Check(model.Effective == new Policy() && model.Status.Contains("冻结"));
        AutoDay(model, 2);
        Check(!model.Evaluate(At(2, 60)) && !model.CanUndo);

        model.Reset();
        var tight = new Policy(Threshold: -65, WeakThreshold: -70);
        model.Rebase(tight);
        AutoDay(model, 0, near: -45, far: -67);
        AutoDay(model, 1, near: -45, far: -67);
        Check(!model.Evaluate(At(1, 60)) && model.SuggestedWeak > -70 && model.Effective == tight);
    }

    private static void CheckFalseReturn(AdaptiveLearning model)
    {
        model.AutoLock = false;
        for (int d = 0; d < 2; d++)
        {
            model.ObserveUnlock(At(d, 0));
            Signals(model, d, 0, 21, -66, true);
            model.Mark(At(d, 30), away: true);
            Signals(model, d, 40, 21, -90, false);
        }
        Check(model.Evaluate(At(1, 90)) && model.Effective.Threshold == -67);
        // A confirmed absence with signal -66 now triggers a false return.
        // Disabling auto-return must also prevent automatic reversals.
        model.AutoReturn = false;
        model.Mark(At(1, 91), away: true);
        Signals(model, 1, 101, 21, -66, false);
        Check(!model.Evaluate(At(1, 125)) && model.Status.Contains("冻结"));
        Check(model.Effective.Threshold == -67 && model.CanUndo);
        model.Undo();
        Check(model.Effective.Threshold == -65 && !model.Status.Contains("冻结"));
    }

    private static void CheckStorage(string temp)
    {
        const ulong key = 123456789012345;
        string folder = Path.Combine(temp, "storage");
        AdaptiveLearning Load() => AdaptiveLearning.Load(key, new Policy(), folder);
        var model = Load();
        for (int day = 0; day < 20; day++)
        {
            Signals(model, day, 0, 210, -56, true);
            Signals(model, day, 210, 210, -78, false);
        }
        Check(model.Save());
        string path = Directory.GetFiles(folder).Single();
        Check(Path.GetFileNameWithoutExtension(path).Length == 64);
        string json = File.ReadAllText(path);
        Check(!json.Contains(key.ToString()) && json.Length < 512 * 1024);
        var restored = Load();
        Check(restored.Days == 14 && restored.Samples == 14 * 420 && restored.NearSamples == 14 * 6 * 21);
        Check(restored.AwaySamples == restored.NearSamples);

        var broken = JsonNode.Parse(json)!;
        broken["Effective"]!["Threshold"] = -100;
        File.WriteAllText(path, broken.ToJsonString());
        Check(Load().Samples == 0 && Load().Effective == new Policy());
        broken = JsonNode.Parse(json)!;
        broken["Days"]![0]!["Windows"]![0]!["Points"] = null;
        File.WriteAllText(path, broken.ToJsonString());
        Check(Load().Samples == 0);
        File.WriteAllText(path, "broken");
        Check(Load().Samples == 0 && Load().Save());
        File.WriteAllText(path, new string('x', 512 * 1024 + 1));
        Check(Load().Samples == 0);
        Check(!AdaptiveLearning.Load(key, new Policy(), path).Save());
    }

    private static void Check(bool ok, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!ok) throw new InvalidOperationException($"Adaptive learning check failed on line {line}");
    }
}

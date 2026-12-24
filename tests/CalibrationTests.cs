using LockMe;

internal static class CalibrationTests
{
    public static void Run()
    {
        static int[] Samples(int rssi, int count = Calibration.MinimumSamples) =>
            Enumerable.Repeat(rssi, count).ToArray();
        static void Reject(CalibrationReport report)
        {
            Check(!report.CanApply && report.WeakThreshold == null && report.ReturnThreshold == null);
            Check(!string.IsNullOrWhiteSpace(report.Explanation));
        }

        int[] desk = [-47, -52, -56, -49, -50, -51, -127, 21];
        int[] away = Samples(-84);
        var clear = Calibration.Analyze([desk, away]);
        Check(clear.CanApply && clear.WeakThreshold == -75 && clear.ReturnThreshold == -61);
        Check(clear.Steps.Count == 2);
        Check(clear.Steps[0] == new SignalDistribution(6, -51, -52, -49));
        Check(clear.Steps[1] == new SignalDistribution(6, -84, -84, -84));
        Check(desk[0] == -47); // Sorting leaves the original trace intact.

        var spikes = Calibration.Analyze([[-126, -52, -52, -52, -52, -52], [-84, -84, -84, -84, -84, 20]]);
        Check(spikes.WeakThreshold == clear.WeakThreshold && spikes.ReturnThreshold == clear.ReturnThreshold);

        Reject(Calibration.Analyze([desk]));
        Reject(Calibration.Analyze([desk, away, away]));
        Reject(Calibration.Analyze([[], []]));
        Reject(Calibration.Analyze([[], away]));
        Reject(Calibration.Analyze([Samples(-60, 5), away]));
        Reject(Calibration.Analyze([desk, [-84, -84, -84, -84, -84, -127]]));
        var silent = Calibration.Analyze([desk, []]);
        Reject(silent);
        Check(silent.Steps[1] == new SignalDistribution(0, null, null, null));
        Check(silent.Explanation.Contains("离开"));

        // Distant medians can mask overlapping typical ranges.
        Reject(Calibration.Analyze([desk, [-90, -90, -90, -90, -52, -50]]));
        Reject(Calibration.Analyze([away, desk]));
        static CalibrationReport Pair(int near, int far) => Calibration.Analyze([Samples(near), Samples(far)]);
        Reject(Pair(-65, -73));
        Check(Pair(-65, -74) is { WeakThreshold: -72, ReturnThreshold: -67 });
        Reject(Pair(-94, -110));
        Reject(Pair(-30, -51));
        Check(Pair(-93, -102) is { WeakThreshold: -100, ReturnThreshold: -95 });
        Check(Pair(-43, -52) is { WeakThreshold: -50, ReturnThreshold: -45 });
        CheckWindows();
    }

    private static void CheckWindows()
    {
        static DateTimeOffset At(double t) => DateTimeOffset.UnixEpoch.AddSeconds(t);
        static void Ble(CalibrationRun run, double t, int dbm = -55, double delay = 0) =>
            run.Observe(new(At(t), dbm, null, true, "BLE"), At(t + delay));

        var run = new CalibrationRun(At(0));
        Ble(run, -0.1);
        Ble(run, 0);
        Ble(run, 0.9);
        Ble(run, 29.9, delay: 1); // Delivered during transit, timestamp still belongs to desk.
        Check(run.Count(0) == 2 && run.Latest(At(31)) == null);
        Ble(run, 30, -20, delay: 1);
        Ble(run, 44.9, -20, delay: 1);
        Ble(run, 45, -85, delay: 1);
        Ble(run, 74.9, -85);
        Ble(run, 75, -20);
        Check(run.Stats(1) == new SignalDistribution(2, -85, -85, -85));
        Check(run.Latest(At(75)) == null);

        var desk = run.Retry(At(80), 0);
        Check(desk.Duration == 30 && desk.Count(0) == 0 && desk.Count(1) == 2);
        Ble(desk, 80);
        Ble(desk, 110);
        Check(desk.Count(0) == 1 && run.Count(0) == 2);
        var away = desk.Retry(At(110), 1);
        Check(away.Duration == 45 && away.Count(1) == 0);
        Ble(away, 124.9, -20);
        Ble(away, 125, -90);
        Ble(away, 155, -20);
        Check(away.Stats(1) == new SignalDistribution(1, -90, -90, -90));
        Check(away.Count(0) == 1 && desk.Count(1) == 2);
    }

    private static void Check(bool ok, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!ok) throw new InvalidOperationException($"Calibration check failed on line {line}");
    }
}

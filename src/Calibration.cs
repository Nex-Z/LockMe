namespace LockMe;

internal sealed record SignalDistribution(int Count, int? Median, int? P10, int? P90);

internal sealed record CalibrationReport(IReadOnlyList<SignalDistribution> Steps,
    int? WeakThreshold, int? ReturnThreshold, string Explanation)
{
    public bool CanApply => WeakThreshold.HasValue && ReturnThreshold.HasValue;
}

internal static class Calibration
{
    public const int MinimumSamples = 6;
    private const int Margin = 2;
    private const int MinimumGap = 5;

    // Only measured signal levels can establish a pair of thresholds.
    public static CalibrationReport Analyze(IReadOnlyList<IReadOnlyList<int>> steps)
    {
        var stats = steps.Select(Summarize).ToArray();
        CalibrationReport Reject(string reason) => new(stats, null, null, reason);

        if (stats.Length != 2) return Reject("请完成桌前和离开两步采集，再查看建议。");
        if (stats[0].Count == 0)
            return Reject("桌前未收到所选设备的 BLE 广播。请在主窗口确认能看到信号读数，或跳过校准。");
        if (stats[1].Count == 0)
            return Reject("离开后没有收到 BLE 广播，无法估算离开时的信号强度。可以补测第 2 步，或跳过校准。");
        for (int i = 0; i < stats.Length; i++)
        {
            if (stats[i].Count < MinimumSamples)
                return Reject($"第 {i + 1} 步只有 {stats[i].Count} 个有效样本，至少需要 {MinimumSamples} 个。请检查手机蓝牙后补测这一步。");
        }

        // Compare the weak end of normal use with the strong end of being away.
        int near = stats[0].P10!.Value;
        int far = stats[1].P90!.Value;
        if (near - far < 2 * Margin + MinimumGap)
            return Reject("离开后的信号没有明显减弱，难以区分两种状态。请按平时的方式携带手机重测，或跳过校准。");

        int lower = Math.Max(-100, far + Margin);
        int upper = Math.Min(-40, near - Margin);
        if (lower > -50 || upper - lower < MinimumGap)
            return Reject("可设置的阈值范围无法区分这组信号。请调整手机或电脑的位置后重测。");

        // Split spare room between both margins and the gap between thresholds.
        int extra = (upper - lower - MinimumGap) / 3;
        int weak = Math.Min(-50, lower + extra);
        int returning = upper - extra;
        return new(stats, weak, returning, "桌前和离开时的信号差异明显。应用后请带手机走一趟，检查模拟结果。");
    }

    internal static SignalDistribution Summarize(IReadOnlyList<int> samples)
    {
        var sorted = samples.Where(rssi => rssi is >= -126 and <= 20).Order().ToArray();
        int count = sorted.Length;
        if (count == 0) return new(0, null, null, null);

        double middle = (sorted[(count - 1) / 2] + sorted[count / 2]) / 2.0;
        // Symmetric nearest ranks exclude one isolated extreme even at six samples.
        int tail = (int)Math.Round((count - 1) * 0.1, MidpointRounding.AwayFromZero);
        return new(count, (int)Math.Round(middle, MidpointRounding.AwayFromZero),
            sorted[tail], sorted[count - 1 - tail]);
    }
}

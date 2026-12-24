using System.IO;
using System.Text;

namespace LockMe;

// Use the timestamp of the advertisement, not the dispatcher tick that happened
// to paint the countdown. A late callback must not enter the next position.
internal sealed class CalibrationRun
{
    internal static readonly string[] Positions = ["桌前正常使用", "希望锁屏的位置"];
    internal const int MoveSeconds = 15;
    internal const int StepSeconds = 30;
    internal const int FullDuration = StepSeconds * 2 + MoveSeconds;

    private readonly List<int>[] _samples;
    private readonly DateTimeOffset _start;
    private DateTimeOffset? _last;
    internal int? RetryStep { get; }
    internal int Duration => RetryStep switch
    {
        0 => StepSeconds,
        1 => MoveSeconds + StepSeconds,
        _ => FullDuration
    };

    // A desk retry can start immediately. Only the away measurement needs transit.
    internal static int CaptureStart(int index, int? retryStep = null) =>
        index == 0 ? 0 : retryStep == 1 ? MoveSeconds : StepSeconds + MoveSeconds;
    internal CalibrationRun(DateTimeOffset start)
    {
        _start = start;
        _samples = Positions.Select(_ => new List<int>()).ToArray();
    }

    private CalibrationRun(DateTimeOffset start, CalibrationRun previous, int index)
    {
        _start = start;
        RetryStep = index;
        _samples = previous._samples.Select(list => list.ToList()).ToArray();
        _samples[index].Clear();
    }

    internal CalibrationRun Retry(DateTimeOffset now, int index)
    {
        if (!Finished(now)) throw new InvalidOperationException("请先完成当前采集。");
        if (index is < 0 or > 1) throw new ArgumentOutOfRangeException(nameof(index));
        return new(now, this, index);
    }

    internal bool Finished(DateTimeOffset now) => (now - _start).TotalSeconds >= Duration;
    internal int Elapsed(DateTimeOffset time) => Math.Clamp((int)(time - _start).TotalSeconds, 0, Duration);
    internal int Step(int elapsed) => RetryStep ?? (elapsed < StepSeconds ? 0 : 1);
    internal int Count(int index) => _samples[index].Count;
    internal SignalDistribution Stats(int index) => Calibration.Summarize(_samples[index]);
    internal int? Latest(DateTimeOffset now) =>
        !Finished(now) && Session.Recent(now, _last, 5) && _samples[Step(Elapsed(now))] is [.., var signal] ? signal : null;

    internal void Observe(RadioReading reading, DateTimeOffset now)
    {
        if (reading is not { Source: "BLE", Rssi: int dbm } || dbm is < -126 or > 20) return;
        var time = reading.Time;
        if (time < _start || time > now || (now - time).TotalSeconds > 5 || Finished(time)
            || (time - _last)?.TotalSeconds < 1) return;
        int elapsed = Elapsed(time);
        int index = Step(elapsed);
        if (elapsed < CaptureStart(index, RetryStep)) return;
        _samples[index].Add(dbm);
        _last = time;
    }

    internal CalibrationReport Finish(DateTimeOffset now)
    {
        if (!Finished(now)) throw new InvalidOperationException("采集尚未完成。");
        return Calibration.Analyze(_samples);
    }

    internal static void Export(string path, CalibrationReport result)
    {
        using var writer = new StreamWriter(path, false, new UTF8Encoding(true));
        writer.WriteLine("采集场景,有效样本数,中位数_dBm,P10_dBm,P90_dBm,建议离开_dBm,建议返回_dBm,说明");
        for (int i = 0; i < result.Steps.Count; i++)
        {
            var step = result.Steps[i];
            writer.WriteLine(string.Join(",", Positions[i], step.Count, step.Median, step.P10, step.P90,
                result.WeakThreshold, result.ReturnThreshold, "\"" + result.Explanation.Replace("\"", "\"\"") + "\""));
        }
    }
}

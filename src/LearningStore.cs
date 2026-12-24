using System.IO;
using System.Security.Cryptography;
using System.Text.Json;

namespace LockMe;

// Persist only short, labelled BLE traces. The time axis restarts at zero
// in each trace. No device address, session log or input events are needed.
internal enum Evidence { Desk, Drop, MarkedAway, ConfirmedReturn }
internal readonly record struct SignalPoint(int Ms, int Dbm);
internal sealed record SignalWindow(Evidence Kind, List<SignalPoint> Points)
{
    public const int SpanMs = Policy.WeakWindowSeconds * 1000;
    internal bool Away => Kind is Evidence.Drop or Evidence.MarkedAway;
    internal bool Qualified => Points.Count >= Policy.WeakHits && Points[^1].Ms >= Policy.WeakMinSpanSeconds * 1000;

    internal bool Valid()
    {
        if (!Enum.IsDefined(Kind) || Points is not { Count: > 0 } || !Qualified ||
            Points[0].Ms != 0 || Points[^1].Ms > SpanMs) return false;
        for (int i = 0; i < Points.Count; i++)
        {
            if (Points[i].Dbm is < -126 or > 20 || Points[i].Ms is < 0 or > SpanMs) return false;
            if (i > 0 && Points[i].Ms - Points[i - 1].Ms is < 1000 or > 5000) return false;
        }
        return true;
    }
}

internal sealed class LearningDay(DateOnly date)
{
    public const int PerKind = 6;
    public DateOnly Date { get; } = date;
    public long Ticks { get; set; }
    public int Samples { get; set; }
    public List<SignalWindow> Windows { get; init; } = [];

    internal bool Valid() => Ticks is >= 0 and <= 26 * TimeSpan.TicksPerHour &&
        Samples is >= 0 and <= 26 * 3600 && Windows != null &&
        Windows.All(w => w != null && w.Valid()) &&
        Windows.GroupBy(w => w.Kind).All(group => group.Count() <= PerKind) &&
        Windows.Sum(w => w.Points.Count) <= Samples;
}

internal sealed class LearningStore
{
    public const int RetentionDays = 14;
    public const int HistoryLimit = 20;
    private const int MaxBytes = 512 * 1024;
    public int Version { get; init; } = 1;
    public required Policy Baseline { get; set; }
    public required Policy Effective { get; set; }
    public Policy? Previous { get; set; }
    public DateOnly? LastChange { get; set; }
    public bool Frozen { get; set; }
    public bool Enabled { get; set; } = true;
    public bool AutoLock { get; set; } = true;
    public bool AutoReturn { get; set; } = true;
    public List<LearningDay> Days { get; init; } = [];
    public List<string> History { get; init; } = [];

    private bool ValidPolicy(Policy policy) => policy is
        { WeakThreshold: >= -100 and <= -50, Threshold: >= -95 and <= -40 } &&
        policy.Threshold >= policy.WeakThreshold + 5 &&
        policy with { WeakThreshold = Baseline.WeakThreshold, Threshold = Baseline.Threshold } == Baseline;

    private bool Valid() => Version == 1 && Baseline is
        { LeaveSeconds: >= 5 and <= 60, WindowSeconds: >= 6 and <= 30, Hits: >= 1 and <= 5, UnlockSeconds: >= 0 and <= 5 } &&
        ValidPolicy(Baseline) && ValidPolicy(Effective) &&
        (Previous == null || LastChange != null && ValidPolicy(Previous) &&
            Math.Abs(Previous.WeakThreshold - Effective.WeakThreshold) <= 2 &&
            Math.Abs(Previous.Threshold - Effective.Threshold) <= 2) &&
        Days is { Count: <= RetentionDays } && Days.All(d => d != null && d.Valid()) &&
        Days.Select(d => d.Date).SequenceEqual(Days.Select(d => d.Date).Distinct().Order()) &&
        History is { Count: <= HistoryLimit } && History.All(h => h is { Length: <= 160 });

    internal static string PathFor(ulong key, string? directory)
    {
        directory ??= Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "LockMe", "learning");
        string id = Convert.ToHexString(SHA256.HashData(BitConverter.GetBytes(key)));
        return Path.Combine(directory, id + ".json");
    }

    internal static LearningStore Read(string path, Policy baseline)
    {
        try
        {
            if (File.Exists(path))
            {
                using var stream = File.OpenRead(path);
                if (stream.Length <= MaxBytes && JsonSerializer.Deserialize<LearningStore>(stream) is { } data &&
                    data.Valid()) return data;
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException) { }
        return new() { Baseline = baseline, Effective = baseline };
    }

    internal bool Save(string path)
    {
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            byte[] json = JsonSerializer.SerializeToUtf8Bytes(this);
            if (json.Length > MaxBytes) return false;
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            try
            {
                File.WriteAllBytes(temp, json);
                File.Move(temp, path, overwrite: true);
            }
            finally { File.Delete(temp); }
            return true;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException)
        {
            return false;
        }
    }
}

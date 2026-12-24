using System.Globalization;
using System.Text;
using LockMe;
using Microsoft.VisualBasic.FileIO;

bool replay = args is [_, "--replay"];
if (!replay && args.Length != 1)
{
    Console.Error.WriteLine("Usage: Oracle <output.tsv> [--replay]");
    return 2;
}

CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
// Only the test harness opts into history and provides an empty temporary file.
if (replay && (Path.GetDirectoryName(Path.GetFullPath(args[0])) != Path.TrimEndingDirectorySeparator(Path.GetTempPath())
    || !Path.GetFileName(args[0]).StartsWith("lockme-parity-", StringComparison.Ordinal)
    || !File.Exists(args[0]) || File.GetAttributes(args[0]).HasFlag(FileAttributes.ReparsePoint)))
{
    Console.Error.WriteLine("Replay requires the parity test's temporary file.");
    return 2;
}
using var file = File.Open(args[0], replay ? FileMode.Open : FileMode.OpenOrCreate, FileAccess.Write, FileShare.None);
if (file.Length != 0)
{
    Console.Error.WriteLine("Refusing to overwrite a nonempty file.");
    return 1;
}
using var writer = new StreamWriter(file, new UTF8Encoding(false)) { NewLine = "\n" };

void Row(params object?[] values) => writer.WriteLine(string.Join('\t', values.Select(v => v switch
{
    null => "-", true => "1", false => "0", _ => v.ToString()
})));

Presence Reset(string name, string mode, Policy policy)
{
    Row("reset", name, mode, policy.LeaveSeconds, policy.Threshold, policy.WindowSeconds,
        policy.Hits, policy.UnlockSeconds, policy.WeakThreshold);
    return mode == "locked" ? Presence.LockedReplay(policy) : new Presence(policy, mode == "passive");
}

// Historical rows retain 100 ns precision, always relative to the start of each run.
long TimeCode(DateTimeOffset t) => replay ? (t - DateTimeOffset.UnixEpoch).Ticks : t.ToUnixTimeMilliseconds();

void Feed(Presence p, DateTimeOffset time, int? dbm = null, bool? probe = null)
{
    p.Advance(time, dbm, probe);
    Row("step", TimeCode(time), dbm, probe, p.State, p.Locked, p.Filtered, p.WeakCount, p.WeakSpanSeconds,
        p.WeakLock, p.StrongCount, p.HasSuccess, p.HasFailure, p.LeaveRemaining, p.ReturnRemaining,
        p.UnlockRemaining, p.NextDeadline is { } due ? TimeCode(due) : null, p.CanRetune);
}

void Run(string name, string mode, Policy policy, IEnumerable<Step> trace)
{
    var p = Reset(name, mode, policy);
    foreach (var (ms, dbm, probe) in trace)
        Feed(p, DateTimeOffset.FromUnixTimeMilliseconds(ms), dbm, probe);
}

if (replay)
{
    try
    {
        string path = Environment.GetEnvironmentVariable("LOCKME_REPLAY") ?? "";
        if (!Path.IsPathFullyQualified(path) || !path.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)
            || Path.GetFullPath(path).StartsWith(@"\\", StringComparison.Ordinal))
            throw new InvalidDataException();
        // Match PresenceTests.Replay's passive mode. RSSI was already sampled
        // by the recorder. Other events advance the clock but cannot add hits.
        using var input = new TextFieldParser(path);
        input.SetDelimiters(",");
        var header = input.ReadFields() ?? throw new InvalidDataException();
        int clock = Array.IndexOf(header, "本地时间"), kind = Array.IndexOf(header, "事件");
        bool relative = clock < 0;
        if (relative) clock = Array.IndexOf(header, "相对时间_ms");
        int signal = Array.IndexOf(header, "BLE信号_dBm");
        if (clock < 0 || kind < 0 || signal < 0) throw new InvalidDataException();
        Presence? detector = null;
        DateTimeOffset start = default;
        int count = 0;
        while (!input.EndOfData)
        {
            var row = input.ReadFields();
            if (row == null || row.Length != header.Length) throw new InvalidDataException();
            var stamp = relative
                ? DateTimeOffset.UnixEpoch.AddMilliseconds(ulong.Parse(row[clock], CultureInfo.InvariantCulture))
                : DateTimeOffset.Parse(row[clock], CultureInfo.InvariantCulture);
            if (row[kind] == "开始检测" || (relative && detector == null))
            {
                detector = Reset("history", "passive", new());
                start = stamp;
            }
            if (detector == null || stamp < start) continue;
            var time = DateTimeOffset.UnixEpoch + (stamp - start);
            while (detector.NextDeadline is { } due && due < time) Feed(detector, due);
            int? raw = null;
            if (row[kind] == "BLE 广播")
            {
                raw = int.Parse(row[signal], CultureInfo.InvariantCulture);
                if (raw is < -126 or > 20) throw new InvalidDataException();
                count++;
            }
            Feed(detector, time, raw);
            if (row[kind] == "停止检测") detector = null;
        }
        if (count == 0) throw new InvalidDataException();
        return 0;
    }
    catch (Exception)
    {
        // Parser errors can include file paths, timestamps or raw CSV values.
        Console.Error.WriteLine("Cannot replay this local LockMe CSV. Check its path, columns and BLE samples.");
        return 1;
    }
}

// Every tick is explicit. Preserve callback order, including ties and late packets.
Run("silence", "passive", new(), [
    new(0, -127, true), new(0, -60), new(7499), new(7500), new(14999), new(15000),
    new(16000, -65), new(17500, -60), new(20499), new(20500), new(32500), new(45000)]);
Run("weak_span", "mixed", new(), [
    new(0, -80), new(0, -85), new(2000, -90), new(1000, -65), new(9999, -81),
    new(10000, null, true), new(10000, -80), new(11000, -81), new(12000, -65, true),
    new(13000, -64), new(15999, -71), new(16000)]);
Run("weak_window", "mixed", new(WeakThreshold: -85), [
    new(0, -87), new(1000, -90), new(20000), new(20001, -85), new(21000, -86, true)]);
Run("probe", "mixed", new(), [
    new(0, -60), new(15000), new(15000, null, false), new(16000, null, true),
    new(23000, -65), new(24000, -65), new(26000), new(26001), new(27250, null, true),
    new(28000, -69), new(30249), new(30250)]);
Run("duplicates", "mixed", new(UnlockSeconds: 0), [
    new(0, -127, false), new(1, 21), new(2, 20), new(2, -126), new(3, -126),
    new(15003, null, false), new(15003, null, true), new(16000, -55, true),
    new(16000, -55), new(15999, -50), new(17000, null, false), new(18000, -63),
    new(19000, null, true)]);
Run("median", "passive", new(), [
    new(0, -61), new(1000, -59), new(2000, -104), new(3000, -70), new(18000),
    new(19000, -68), new(20000, -68), new(21000, -49), new(22000, -72),
    new(23000, -59), new(24000, -60), new(25000, -78), new(26000, -75), new(27000)]);
Run("single_dip", "locked", new(), [
    new(0, -70), new(1655, -67), new(3307, -62), new(4961, -71), new(8245, -64),
    new(11244), new(11245)]);
Run("expired_dip", "locked", new(WindowSeconds: 30), [
    new(0, -63), new(1000, -68), new(10000), new(10001, -63), new(11000, -72),
    new(12000, -64), new(13000, -67), new(14000, -67), new(15000, -64)]);
Run("inclusive", "locked", new(UnlockSeconds: 0), [new(0, -65), new(10000, -65)]);
Run("expired", "locked", new(UnlockSeconds: 0), [new(0, -65), new(10001, -65)]);

Policy[] policies = [new(), new(Hits: 1, UnlockSeconds: 0), new(8, -70, 6, 3, 2, -75),
    new(25, -58, 30, 4, 5, -88)];
foreach (string mode in new[] { "passive", "mixed", "locked" })
    for (int i = 0; i < policies.Length; i++)
        Run($"random_{mode}_{i}", mode, policies[i], Samples(policies[i]));
return 0;

// Fixed integer sequence for identical inputs across runtimes and modes.
static IEnumerable<Step> Samples(Policy p)
{
    uint state = 0x4C6F636B;
    int Pick(int count)
    {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        return (int)(state % (uint)count);
    }
    int[] deltas = [0, 1, 250, 999, 1000, 1001, 2000, 2999, 3000, 6000, 10000, 15000, 20001];
    int?[] signals = [null, null, null, -127, 21, -126, p.WeakThreshold - 1, p.WeakThreshold,
        p.WeakThreshold + 1, p.Threshold - 7, p.Threshold - 6, p.Threshold - 1, p.Threshold,
        p.Threshold + 1, -52, -45];
    bool?[] probes = [null, null, null, true, false];
    long ms = 0;
    for (int i = 0; i < 512; i++)
    {
        ms += deltas[Pick(deltas.Length)];
        yield return new(ms, signals[Pick(signals.Length)], probes[Pick(probes.Length)]);
    }
}

readonly record struct Step(long Ms, int? Dbm = null, bool? Probe = null);

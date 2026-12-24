using System.Collections.ObjectModel;
using System.Globalization;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;

namespace LockMe;

// Only an address or a Windows container can join the two transports. Device names
// are editable, non-unique labels and should never be used for matching.
internal sealed class Device
{
    internal IReadOnlyList<RadioDevice> Endpoints { get; }
    internal ulong? Classic { get; }
    internal ulong Key { get; }
    internal bool IsPhone { get; }
    internal bool HasBle { get; }
    internal string Protocol => Classic is null ? "BLE" : HasBle ? "经典蓝牙 + BLE" : "经典蓝牙";
    public string Name { get; }
    public string Subtitle => $"{Protocol}  ·  {Key & 65535:X4}";
    public string Symbol => IsPhone ? "\uE8EA" : "\uE702";
    public override string ToString() => $"{Name} {Subtitle}";

    private Device(List<RadioDevice> endpoints)
    {
        Endpoints = endpoints;
        Classic = endpoints.FirstOrDefault(d => d.IsClassic)?.Address;
        Key = Classic ?? endpoints[0].Address;
        HasBle = endpoints.Any(d => !d.IsClassic);
        IsPhone = endpoints.Any(d => d.IsPhone);
        Name = endpoints.FirstOrDefault(d => !string.IsNullOrWhiteSpace(d.Name))?.Name.Trim() ?? "未命名设备";
    }

    internal static Device[] Merge(IReadOnlyList<RadioDevice> devices, IReadOnlyList<ClassicDevice> classic)
    {
        var combined = devices.ToList();
        foreach (var d in classic)
        {
            int index = combined.FindIndex(e => e.IsClassic && e.Address == d.Address);
            if (index == -1) combined.Add(new(d.Address, d.Name, true, d.IsPhone, d.Connected, null));
            else if (d.IsPhone) combined[index] = combined[index] with { IsPhone = true };
        }
        List<List<RadioDevice>> groups = [];
        foreach (var d in combined.Where(x => x.Address != 0).OrderByDescending(x => x.IsClassic))
        {
            int i = groups.FindIndex(g => g.Any(item => item.Address == d.Address ||
                (d.ContainerId.HasValue && d.ContainerId != Guid.Empty && item.ContainerId == d.ContainerId)));
            if (i < 0) groups.Add([d]);
            else groups[i].Add(d);
        }
        return groups.Select(g => new Device(g)).OrderByDescending(d => d.IsPhone)
            .ThenByDescending(d => d.Classic.HasValue).ThenBy(d => d.Name).ToArray();
    }
}

internal sealed record LogEntry(DateTimeOffset Time, string Label, string Detail,
    string Color = "#536985", int? Duration = null, int? Dbm = null, int? Code = null, bool? Responded = null,
    int Run = 0, string Mode = "", string? Decision = null, int? Filtered = null)
{
    public string Clock => Time.ToLocalTime().ToString("HH:mm:ss");
    public string Value => Duration is not null ? $"{Duration} ms" : Dbm is not null ? $"{Dbm} dBm" : "—";
}

internal sealed partial class Session
{
    // Opaque in-memory identity, unrelated to the paired device or account.
    private readonly Guid _source = Guid.NewGuid();
    internal Journal? Journal { get; set; }
    public List<ChartPoint> Points { get; } = [];
    public ObservableCollection<LogEntry> Rows { get; } = [];
    public Queue<LogEntry> History { get; } = [];
    public int Dropped { get; private set; }
    public int Attempts { get; private set; }
    public int Success { get; private set; }
    public int? LastDuration { get; private set; }
    public DateTimeOffset? End { get; private set; }
    public DateTimeOffset? Start { get; private set; }
    public DateTimeOffset? LastSignal { get; private set; }
    public DateTimeOffset? LastResponse { get; private set; }
    public DateTimeOffset? LatestProbe { get; private set; }
    public int? Rssi { get; private set; }
    public bool? Connected { get; private set; }
    public int Interval { get; private set; }
    public bool Running => Start is not null && End is null;
    public TimeSpan Duration(DateTimeOffset now) => (End ?? now) - (Start ?? now);
    public static bool Recent(DateTimeOffset now, DateTimeOffset? sample, int seconds) =>
        sample.HasValue && now >= sample.Value && (now - sample.Value).TotalSeconds < seconds;

    public void Begin(DateTimeOffset time, int interval, Policy? policy = null, bool real = false)
    {
        if (Running) throw new InvalidOperationException("请先停止当前检测");
        Interval = interval;
        Run++;
        RealMode = real;
        SystemLocks = SystemUnlocks = 0;
        SystemAction = null;
        Rules = policy ?? new Policy();
        Primary = new(Rules, interval == 0 ? "信号强度" : "混合检测", interval == 0);
        Comparison = interval == 0 ? null : new(Rules, "BLE 回放", true);
        Start = time;
        End = LastSignal = LastResponse = LatestProbe = null;
        Rssi = LastDuration = null;
        Connected = null;
        Attempts = Success = Samples = 0;
        Points.Clear();
        string mode = interval == 0 ? "信号强度 · BLE 被动监听" : $"混合检测 · 每 {interval} 秒查询";
        Add(new(time, "开始检测", $"{(real ? "Windows 锁屏" : "仅模拟")} · {mode} · {RuleText(Rules)}", "#2563EB"));
    }

    public void Stop(DateTimeOffset time)
    {
        if (!Running) return;
        End = time;
        Summarize(Primary, time);
        if (Comparison != null) Summarize(Comparison, time);
        Add(new(time, "停止检测", Attempts == 0 ? "已停止监听" : $"本轮收到 {Success} 次响应，共查询 {Attempts} 次"),
            endOfRun: true);
    }

    public void Add(LogEntry entry, bool endOfRun = false)
    {
        // Keep views bounded even if a user leaves the prototype running overnight.
        if (History.Count >= 100000) { History.Dequeue(); Dropped++; }
        entry = entry with { Run = Run, Mode = entry.Mode.Length > 0 ? entry.Mode : Primary.Name };
        History.Enqueue(entry);
        Journal?.Append(_source, entry, endOfRun);
        Rows.Insert(0, entry);
        if (Rows.Count > 300) Rows.RemoveAt(300);
    }

    private void Plot(ChartPoint p)
    {
        Points.Add(p);
        if (Points.Count > 1024) Points.RemoveRange(0, 256);
    }

    public void Mark(DateTimeOffset time, string mark)
    {
        if (!Running || mark is not ("离开" or "返回")) return;
        bool away = mark == "离开";
        if (Primary.Score.ExpectsAwayMark != away) return;
        Primary.Score.Mark(time, away);
        Comparison?.Score.Mark(time, away);
        Plot(new(time, null, null, mark));
        Add(new(time, "位置标记", mark, "#635BCD"));
    }

    public void Probe(DateTimeOffset time, ProbeResult response, int elapsed)
    {
        if (!Running || Interval == 0 || time < Start) return;
        if (response.ErrorCode == 10036)
        {
            Add(new(time, "跳过查询", response.Detail, "#B45309", Code: response.ErrorCode));
            return;
        }
        Attempts++;
        LatestProbe = time;
        LastDuration = response.Responded ? elapsed : null;
        if (response.Responded)
        {
            Success++;
            LastResponse = time;
        }
        Plot(new(time, LastDuration, null, Failed: !response.Responded));
        Add(new(time, response.Responded ? "查询成功" : "未响应", response.Detail,
            response.Responded ? "#16715B" : "#B45309", elapsed, Code: response.ErrorCode, Responded: response.Responded));
        Advance(time, success: response.Responded);
    }

    public void Observe(RadioReading reading, DateTimeOffset now)
    {
        if (!Running || reading.Time < Start || (now - reading.Time).Duration().TotalSeconds > 5) return;
        if (reading.Rssi is int signal)
        {
            // Downsample a burst of advertisements to one actual sample per second.
            if (signal is < -126 or > 20 || (reading.Time - LastSignal)?.TotalSeconds < 1) return;
            LastSignal = reading.Time;
            Rssi = signal;
            Samples++;
            Advance(now, rssi: signal);
        }
        else
        {
            if (reading.Connected.HasValue && Connected != reading.Connected)
            {
                Connected = reading.Connected;
                Add(new(now, "系统连接", Connected == true ? "Windows 显示已连接" : "Windows 未建立持续连接"));
            }
            if (reading.Present == true && !Recent(now, LastResponse, 2))
            {
                LastResponse = now;
                Add(new(now, "系统发现", "Windows 更新了设备发现时间", "#16715B"));
            }
        }
    }

    // The journal and a manual export share the same replay format. Only
    // app-generated diagnostics belong here, never the account or device.
    internal const string CsvHeader = "本地时间,事件,详情,查询耗时_ms,BLE信号_dBm,查询成功,系统错误码,检测轮次,模式,判定,平滑信号_dBm";

    public static void Save(string file, IEnumerable<LogEntry> rows)
    {
        AtomicFile.Write(file, output =>
        {
            using var writer = new StreamWriter(output, new UTF8Encoding(true), leaveOpen: true);
            writer.WriteLine(CsvHeader);
            foreach (var e in rows) writer.WriteLine(CsvLine(e));
        });
    }

    internal static string CsvLine(LogEntry e)
    {
        static string? Number(int? n) => n?.ToString(CultureInfo.InvariantCulture);
        return string.Join(",", e.Time.ToLocalTime().ToString("O", CultureInfo.InvariantCulture),
            Cell(e.Label), Cell(e.Detail), Number(e.Duration), Number(e.Dbm),
            e.Responded is null ? "" : e.Responded.Value ? "1" : "0", Number(e.Code),
            Number(e.Run), Cell(e.Mode), Cell(e.Decision ?? ""), Number(e.Filtered));
    }

    // A Windows diagnostic may contain an identifier. Drop suspect text
    // rather than silently retaining it for weeks. Keep one event per line.
    private static readonly Regex Sensitive = new(
        @"[@\\]|(?:[0-9A-F]{2}[:-]){5}[0-9A-F]{2}|[0-9A-F]{12}|密码|口令|password|\bpin\b",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);

    private static string Cell(string text)
    {
        if (Sensitive.IsMatch(text)) text = "已省略敏感内容";
        text = text.Replace('\r', ' ').Replace('\n', ' ');
        if (text.TrimStart() is ['=' or '+' or '-', ..]) text = "'" + text;
        return "\"" + text.Replace("\"", "\"\"") + "\"";
    }
}

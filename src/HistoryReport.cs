using System.Globalization;
using System.IO;
using System.Text;
using Microsoft.VisualBasic.FileIO;

namespace LockMe;

internal sealed record HistoryRow(string Time, string Label, string Detail, string Color);

// Read persisted files as history only. No rows from disk enter monitoring,
// user authorization, automatic learning, or lock state.
internal sealed class HistoryReport
{
    internal int Locks { get; private set; }
    internal int Unlocks { get; private set; }
    internal int Automatic { get; private set; }
    internal int Samples { get; private set; }
    internal int Invalid { get; private set; }
    internal int EventCount { get; private set; }
    internal double? LastConfirmationMs { get; private set; }
    internal Queue<HistoryRow> Events { get; } = new();
    private DateTimeOffset? _triggered;
    private bool _receipt;

    internal static HistoryReport Read(string path, CancellationToken cancel = default)
    {
        var report = new HistoryReport();
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        if (stream.Length > 64 * 1024 * 1024) throw new InvalidDataException();
        using var parser = new TextFieldParser(stream, Encoding.UTF8);
        parser.SetDelimiters(",");
        if (parser.ReadLine() != Session.CsvHeader) throw new InvalidDataException();
        while (!parser.EndOfData)
        {
            cancel.ThrowIfCancellationRequested();
            string[]? row;
            try { row = parser.ReadFields(); }
            catch (MalformedLineException) { report.Invalid++; continue; }
            if (row is not { Length: 11 } || row[1].Length > 48 || row[2].Length > 2048 ||
                !DateTimeOffset.TryParseExact(row[0], "O", CultureInfo.InvariantCulture, DateTimeStyles.None, out var time))
            {
                report.Invalid++;
                continue;
            }
            report.Observe(time, row[1], row[2]);
        }
        return report;
    }

    private void Observe(DateTimeOffset at, string label, string detail)
    {
        string color = "#526782";
        switch (label)
        {
            case "BLE 广播": Samples++; return;
            case "查询成功" or "未响应" or "系统发现": return;
            case "开始检测" or "停止检测" or "自动解锁暂停" or "系统锁屏":
                if (label == "系统锁屏") { Locks++; color = "#A45309"; }
                _triggered = null;
                _receipt = false;
                break;
            case "解锁触发":
                _triggered = at;
                _receipt = false;
                break;
            case "解锁核对":
                _receipt = detail == "登录组件返回成功，同一会话已解锁";
                break;
            case "系统解锁":
                Unlocks++;
                color = "#087866";
                if (_receipt && _triggered is { } triggered && (at - triggered).TotalSeconds is >= 0 and < 60)
                {
                    Automatic++;
                    LastConfirmationMs = (at - triggered).TotalMilliseconds;
                    detail = $"自动解锁已确认 · 触发至系统确认 {LastConfirmationMs:0} ms";
                }
                _triggered = null;
                _receipt = false;
                break;
            case "判定离开" or "判定返回" or "模拟锁屏" or "模拟解锁":
                color = "#215DD9";
                break;
        }
        EventCount++;
        if (Events.Count >= 1000) Events.Dequeue();
        Events.Enqueue(new(at.ToLocalTime().ToString("HH:mm:ss"), label, detail, color));
    }
}

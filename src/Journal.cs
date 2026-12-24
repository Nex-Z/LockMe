using System.Globalization;
using System.IO;
using System.Text;
using System.Threading.Channels;

namespace LockMe;

// One dispatcher owns the journal. Its only hot-path call (Append) does no
// file I/O and never waits for a slow disk while Windows needs a response.
internal sealed class Journal : IDisposable
{
    private readonly record struct Work(Guid Source, LogEntry? Entry, TaskCompletionSource? Fence, bool End = false);
    private readonly Channel<Work> _queue = Channel.CreateBounded<Work>(
        new BoundedChannelOptions(2048) { SingleReader = true, SingleWriter = true });
    private readonly Task _consumer;
    private StreamWriter? _file;
    private string? _currentPath;
    private Guid _source;
    private DateOnly _fileDate, _pruned;
    private volatile bool _failed, _cleanupFailed;
    private bool _disposed;
    private int _days;

    internal string DirectoryPath { get; }
    internal bool Failed => _failed;
    internal bool CleanupFailed => _cleanupFailed;
    internal int RetentionDays
    {
        get => _days;
        set
        {
            if (_days == value || _disposed) return;
            ValidateDays(value);
            Flush();
            _days = value;
            if (value == 0) CloseFile();
            else Prune(DateOnly.FromDateTime(DateTime.Today));
        }
    }

    internal Journal(string? directory = null, int retentionDays = 14)
    {
        ValidateDays(retentionDays);
        DirectoryPath = directory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LockMe", "logs");
        _days = retentionDays;
        _consumer = Task.Run(Consume);
    }

    private static void ValidateDays(int days)
    {
        if (days is < 0 or > 90) throw new ArgumentOutOfRangeException(nameof(days));
    }

    internal void Append(Guid source, LogEntry entry, bool endOfRun)
    {
        if (_disposed || _days == 0) return;
        if (!_queue.Writer.TryWrite(new(source, entry, null, endOfRun))) _failed = true;
    }

    internal void Flush()
    {
        if (_disposed) return;
        var complete = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        _queue.Writer.WriteAsync(new(default, null, complete)).AsTask().GetAwaiter().GetResult();
        complete.Task.GetAwaiter().GetResult();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _queue.Writer.TryComplete();
        _consumer.GetAwaiter().GetResult();
    }

    private static bool StorageError(Exception ex) =>
        ex is IOException or UnauthorizedAccessException or System.Security.SecurityException
            or ArgumentException or NotSupportedException;

    private async Task Consume()
    {
        if (_days > 0) Prune(DateOnly.FromDateTime(DateTime.Today));
        await foreach (var work in _queue.Reader.ReadAllAsync().ConfigureAwait(false))
        {
            if (work.Fence != null)
            {
                work.Fence.SetResult();
                continue;
            }
            try
            {
                Write(work.Source, work.Entry!);
                if (work.End) CloseFile();
            }
            catch (Exception ex) when (StorageError(ex))
            {
                // A later event can start a clean segment after recovery.
                // Preserve the warning since this window has a gap on disk.
                _failed = true;
                CloseFile();
            }
        }
        CloseFile();
    }

    private void CloseFile()
    {
        try { _file?.Dispose(); }
        catch (Exception ex) when (StorageError(ex)) { _failed = true; }
        _file = null;
        _currentPath = null;
    }

    private const string Prefix = "LockMe-log-";
    private const string StampFormat = "yyyyMMdd-HHmmss";

    private void Write(Guid source, LogEntry entry)
    {
        DateTime local = entry.Time.LocalDateTime;
        DateOnly date = DateOnly.FromDateTime(local);
        if (_file == null || _source != source || _fileDate != date)
        {
            CloseFile();
            DateOnly today = DateOnly.FromDateTime(DateTime.Today);
            if (_pruned != today) Prune(today);
            Directory.CreateDirectory(DirectoryPath);
            string stamp = local.ToString(StampFormat, CultureInfo.InvariantCulture);
            string path = Path.Combine(DirectoryPath, $"{Prefix}{stamp}-{Guid.NewGuid():N}.csv");
            // Never resume a possibly truncated CSV after a crash. Share for
            // inspection, but exclude writes and deletions until the run ends.
            var stream = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            _file = new StreamWriter(stream, new UTF8Encoding(true));
            _currentPath = path;
            _source = source;
            _fileDate = date;
            _file.WriteLine(Session.CsvHeader);
        }
        _file.WriteLine(Session.CsvLine(entry));
        _file.Flush(); // Push each complete row into the OS cache, no per-row fsync.
    }

    internal IReadOnlyList<FileInfo> Files()
    {
        Flush();
        DateOnly today = DateOnly.FromDateTime(DateTime.Today);
        if (_days > 0 && _pruned != today) Prune(today);
        return Existing().OrderByDescending(item => item.File.LastWriteTimeUtc)
            .Select(item => item.File).ToArray();
    }

    internal int ClearHistory()
    {
        Flush();
        return DeleteBefore(null);
    }

    private void Prune(DateOnly today)
    {
        _pruned = today;
        DeleteBefore(today.DayNumber - _days + 1);
    }

    private int DeleteBefore(int? firstKeptDay)
    {
        _cleanupFailed = false;
        int removed = 0;
        foreach (var (file, day) in Existing())
        {
            if (file.FullName == _currentPath || day.DayNumber >= firstKeptDay) continue;
            try
            {
                file.Delete();
                removed++;
            }
            // Another running copy or a viewer may still hold the segment.
            catch (IOException ex) when ((ex.HResult & 0xffff) is 32 or 33) { }
            catch (Exception ex) when (StorageError(ex)) { _cleanupFailed = true; }
        }
        return removed;
    }

    private List<(FileInfo File, DateOnly Day)> Existing()
    {
        var result = new List<(FileInfo, DateOnly)>();
        try
        {
            foreach (var file in new DirectoryInfo(DirectoryPath).EnumerateFiles(Prefix + "*.csv"))
            {
                // Never prune manual exports, similarly named files, or links.
                if ((file.Attributes & FileAttributes.ReparsePoint) != 0) continue;
                var name = file.Name.AsSpan();
                if (!name.StartsWith(Prefix, StringComparison.Ordinal) ||
                    !name.EndsWith(".csv", StringComparison.Ordinal)) continue;
                var body = name[Prefix.Length..^4];
                if (body.Length == 48 && body[15] == '-' &&
                    DateTime.TryParseExact(body[..15], StampFormat, CultureInfo.InvariantCulture,
                        DateTimeStyles.None, out var date) && Guid.TryParseExact(body[16..], "N", out _))
                    result.Add((file, DateOnly.FromDateTime(date)));
            }
        }
        catch (DirectoryNotFoundException) { }
        catch (Exception ex) when (StorageError(ex)) { _cleanupFailed = true; }
        return result;
    }
}

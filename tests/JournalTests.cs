using System.IO;
using System.Text;
using LockMe;

internal static class JournalTests
{
    public static void Run()
    {
        var root = Directory.CreateTempSubdirectory("LockMe-Journal-");
        try
        {
            CheckFormat(root.FullName);
            CheckSegments(Path.Combine(root.FullName, "segments"));
            CheckRetention(Path.Combine(root.FullName, "retention"));
            CheckErrors(Path.Combine(root.FullName, "errors"));
        }
        finally { root.Delete(recursive: true); }
    }

    private static void CheckFormat(string root)
    {
        string directory = Path.Combine(root, "format");
        var now = DateTimeOffset.Now;
        var journal = new Journal(directory);
        var s = new Session { Journal = journal };
        s.Begin(now, 0, real: true);
        s.Advance(now, -52);
        s.Mark(now, "离开");
        s.SystemTransition(now, true);
        s.SystemTransition(now, false);
        s.Add(new(now, "解锁核对", "登录组件返回成功，同一会话已解锁"));
        s.Add(new(now, "示例", "引号\"及,逗号\n仍在一行"));
        s.Add(new(now, "示例", "AA:BC:12:34:56:EF", Mode: @"SAMPLE\person", Decision: "user@example.invalid"));
        s.Add(new(now, "示例", "password=not-a-real-secret"));
        s.Add(new(now, "示例", "=2+2"));
        s.Stop(now);
        journal.Dispose(); // No explicit flush. Closing must drain all pending events.
        string actual = Directory.GetFiles(directory).Single();
        string expected = Path.Combine(root, "manual.csv");
        Session.Save(expected, s.History);
        var bytes = File.ReadAllBytes(actual);
        Check(!journal.Failed && bytes.SequenceEqual(File.ReadAllBytes(expected)));
        Check(bytes.AsSpan().StartsWith(Encoding.UTF8.Preamble));
        var lines = File.ReadAllLines(actual);
        Check(lines.Length == s.History.Count + 1 && lines[0] == Session.CsvHeader);
        Check(lines.Any(l => l.Contains(",-52,") && l.EndsWith(",-52")));
        Check(lines.Any(l => l.Contains("登录组件返回成功")) && lines.Any(l => l.Contains("引号\"\"及,逗号")));
        var contents = File.ReadAllText(actual);
        Check(!contents.Contains("AA:BC") && !contents.Contains("person") && !contents.Contains("user@"));
        Check(!contents.Contains("not-a-real-secret") && contents.Contains("'=2+2"));
    }

    private static void CheckSegments(string directory)
    {
        DateTime yesterday = DateTime.Today.AddSeconds(-1);
        DateTime today = DateTime.Today;
        using var journal = new Journal(directory);
        var first = new Session { Journal = journal };
        first.Begin(yesterday, 0);
        first.Advance(yesterday, -52);
        first.Advance(today, -57);
        var files = journal.Files();
        Check(files.Count == 2);
        first.Stop(today);
        var second = new Session { Journal = journal };
        second.Begin(today, 5);
        second.Probe(today, new ProbeResult(true, "SDP", 0), 124);
        Check(journal.Files().Count == 3);
        Check(journal.ClearHistory() == 2);
        string active = journal.Files().Single().FullName;
        using (var handle = new FileStream(active, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
        using (var reader = new StreamReader(handle))
        {
            string text = reader.ReadToEnd();
            Check(text.Contains("SDP") && !text.Contains("BLE 广播"));
            Check(text.EndsWith(Environment.NewLine));
        }
        using (var other = new Journal(directory))
        {
            Check(other.ClearHistory() == 0 && File.Exists(active));
            Check(!other.CleanupFailed);
        }
        second.Stop(today);
        Check(journal.ClearHistory() == 1 && journal.Files().Count == 0);
    }

    private static void CheckRetention(string directory)
    {
        using (var journal = new Journal(directory, 0))
        {
            var s = new Session { Journal = journal };
            DateTime day = DateTime.Today;
            s.Begin(day, 0);
            s.Stop(day);
            Check(journal.Files().Count == 0 && !Directory.Exists(directory));
            journal.RetentionDays = 90;
            foreach (int age in new[] { 14, 13, 1, 0 })
            {
                s.Begin(day.AddDays(-age), 0);
                s.Stop(day.AddDays(-age));
            }
            Check(journal.Files().Count == 4);
            journal.RetentionDays = 0;
            Check(journal.Files().Count == 4);
        }
        var manual = Path.Combine(directory, "LockMe-20000101-120000.csv");
        var other = Path.Combine(directory, "LockMe-log-20000101-120000-unrelated.csv");
        File.WriteAllText(manual, "manual");
        File.WriteAllText(other, "unrelated");
        using (var journal = new Journal(directory))
        {
            Check(journal.Files().Count == 3 && !journal.CleanupFailed);
            journal.RetentionDays = 1;
            Check(journal.Files().Count == 1);
            Check(journal.ClearHistory() == 1);
            Check(File.Exists(manual) && File.Exists(other));
        }
    }

    private static void CheckErrors(string path)
    {
        File.WriteAllText(path, "not a directory");
        using var journal = new Journal(path);
        var s = new Session { Journal = journal };
        DateTime today = DateTime.Today;
        s.Begin(today, 0);
        s.Advance(today, -63);
        journal.Flush();
        Check(journal.Failed && s.Running && s.History.Any(e => e.Dbm == -63));
        File.Delete(path);
        s.Advance(today.AddSeconds(1), -58);
        s.Stop(today.AddSeconds(2));
        Check(File.ReadAllText(journal.Files().Single().FullName).Contains(",-58,"));
        Check(journal.Failed); // A gap remains even after disk recovery.
    }

    private static void Check(bool ok, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!ok) throw new InvalidOperationException($"Journal check failed on line {line}");
    }
}

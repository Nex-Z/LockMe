using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Security;

namespace LockMe;

// One desktop owner per user and interactive session. A replacement must
// obtain this lease before it loads a profile or starts any Windows actions.
internal sealed class UpgradeLease : IDisposable
{
    private static readonly NamedWaitHandleOptions Local = new() { CurrentSessionOnly = true, CurrentUserOnly = true };
    private static readonly Version Running = typeof(UpgradeLease).Assembly.GetName().Version!;
    private readonly string? _image = Environment.ProcessPath;
    private readonly string _name;
    private readonly Mutex _owner;
    private bool _held;
    internal EventWaitHandle Activation { get; }

    internal UpgradeLease(string name = "LockMe.Desktop")
    {
        _name = name;
        _owner = new(false, name + ".Owner", Local);
        Activation = new(false, EventResetMode.AutoReset, name + ".Activate", Local);
    }

    private bool Claim(int milliseconds)
    {
        try { _held = _owner.WaitOne(milliseconds); }
        catch (AbandonedMutexException) { _held = true; }
        return _held;
    }

    private string Ticket(int pid, Version version) => $"{_name}.Upgrade.{pid}.{version}";

    internal bool Enter(bool login, bool upgrade)
    {
        if (Claim(0)) return true;
        if (login) return false;
        if (!upgrade)
        {
            Activation.Set();
            return false;
        }

        // User-scoped one-shot acknowledgements are the only payload. Never
        // transfer a command line, password, approval, OS lock or BLE state.
        string ticket = Ticket(Environment.ProcessId, Running);
        using var ready = new EventWaitHandle(false, EventResetMode.AutoReset, ticket, Local, out bool created);
        if (!created) return false;
        using var waiting = new EventWaitHandle(false, EventResetMode.AutoReset, ticket + ".Waiting", Local, out created);
        if (!created) return false;
        Activation.Set();
        if (!ready.WaitOne(4000)) return Claim(0);
        return waiting.Set() && Claim(15000);
    }

    internal static bool IsReplacement(string image, string? caller, int session, int otherSession,
        Version running, Version installed) =>
        session > 0 && session == otherSession && installed > running &&
        Path.IsPathFullyQualified(image) && !image.StartsWith(@"\\", StringComparison.Ordinal) &&
        Path.GetFileName(image).Equals("LockMe.exe", StringComparison.OrdinalIgnoreCase) &&
        image.Equals(caller, StringComparison.OrdinalIgnoreCase);

    // Ordinary launches just restore the original window. Only inspect a
    // candidate if the installed image was already replaced by a newer build.
    internal bool TryTransfer(Func<bool> prepare, Action exit)
    {
        if (!_held || _image == null || !Path.IsPathFullyQualified(_image) ||
            _image.StartsWith(@"\\", StringComparison.Ordinal)) return false;
        try
        {
            if (File.GetAttributes(_image).HasFlag(FileAttributes.ReparsePoint)) return false;
            // An ordinary version query can return the resources of our
            // still-loaded image even after it was renamed. Query the new
            // file via its extended DOS path instead. Refuse on uncertainty.
            var info = FileVersionInfo.GetVersionInfo(@"\\?\" + _image);
            if (info.OriginalFilename != "LockMe.dll" ||
                !Version.TryParse(info.FileVersion, out var installed) || installed <= Running) return false;
            using var self = Process.GetCurrentProcess();
            var peers = Process.GetProcessesByName("LockMe");
            try
            {
                foreach (var peer in peers)
                {
                    if (peer.Id == Environment.ProcessId) continue;
                    string ticket = Ticket(peer.Id, installed);
                    if (!EventWaitHandle.TryOpenExisting(ticket, Local, out var ready)) continue;
                    using (ready)
                    {
                        if (peer.SessionId != self.SessionId || !IsReplacement(_image, peer.MainModule?.FileName,
                            self.SessionId, peer.SessionId, Running, installed)) continue;
                        if (!prepare() || peer.HasExited ||
                            !EventWaitHandle.TryOpenExisting(ticket + ".Waiting", Local, out var waiting)) return false;
                        // A slow disk flush may have outlived the request.
                        // Close only after the successor confirms it is still waiting.
                        using (waiting)
                            if (!ready.Set() || !waiting.WaitOne(1000) || peer.HasExited) return false;
                        exit();
                        return true;
                    }
                }
            }
            finally { foreach (var peer in peers) peer.Dispose(); }
        }
        catch (Exception e) when (Unavailable(e)) { }
        return false;
    }

    internal static bool Unavailable(Exception e) => e is Win32Exception or IOException or SecurityException
        or UnauthorizedAccessException or WaitHandleCannotBeOpenedException or InvalidOperationException;

    public void Dispose()
    {
        Activation.Dispose();
        if (_held) _owner.ReleaseMutex();
        _owner.Dispose();
    }
}

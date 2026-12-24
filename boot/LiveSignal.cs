using System.Buffers.Binary;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

namespace LockMe.Boot;

// No historical data is ever used here. The kernel discards Current on full
// shutdown. Its existence also excludes a second publisher in this boot.
internal static class LiveSignal
{
    private const uint RegOptionVolatile = 1, RegCreatedNewKey = 1;
    private const int SampleLifetimeMs = 5000;
    private const int ServiceStartReasonAuto = 2, LevelStartReason = 1;
    private const string Value = "LiveNear";

    internal static bool IsAutomatic(int reason) => reason == ServiceStartReasonAuto;

    internal static bool Automatic(nint handle)
    {
        nint info = 0;
        try
        {
            return handle != 0 && QueryServiceDynamicInformation(handle, LevelStartReason, out info) &&
                info != 0 && IsAutomatic(Marshal.ReadInt32(info));
        }
        catch (Exception) { return false; }
        finally { if (info != 0) LocalFree(info); }
    }

    internal static uint ConsoleId() => WTSGetActiveConsoleSessionId();

    internal static bool MatchingConsole(uint atStart, uint current) =>
        atStart is > 0 and < uint.MaxValue && atStart == current;

    internal static bool ReadyFrame(byte[]? data, string id, uint session, ulong started,
        ulong tick, long utc)
    {
        if (data is not { Length: 40 } || !TargetConfig.ValidEnrollment(id) ||
            BinaryPrimitives.ReadUInt32LittleEndian(data) != 0x52384D4C ||
            !MatchingConsole(session, BinaryPrimitives.ReadUInt32LittleEndian(data.AsSpan(4))) ||
            !data.AsSpan(24).SequenceEqual(Convert.FromHexString(id))) return false;
        var updated = BinaryPrimitives.ReadUInt64LittleEndian(data.AsSpan(8));
        var stamp = BinaryPrimitives.ReadInt64LittleEndian(data.AsSpan(16));
        return updated > 0 && updated >= started && updated <= tick && tick - updated < SampleLifetimeMs &&
            stamp > 0 && stamp <= utc && utc - stamp < SampleLifetimeMs * TimeSpan.TicksPerMillisecond;
    }

    // Early SCM startup may precede assignment of the console. Pin the first
    // valid session and never follow a switch, even if notifications arrive late.
    internal static bool PinConsole(ref uint session, uint current)
    {
        if (session is 0 or uint.MaxValue) session = current;
        return MatchingConsole(session, current);
    }

    internal static bool Ready(string id, ref uint session, ulong started)
    {
        if (!PinConsole(ref session, ConsoleId())) return false;
        using var runtime = Registry.LocalMachine.OpenSubKey(BootService.Runtime,
            RegistryKeyPermissionCheck.ReadSubTree, RegistryRights.QueryValues)
            ?? throw new InvalidDataException();
        // RegistryKey.GetValue also maps some non-binary types to byte[].
        return runtime.GetValue("LoginReady") is byte[] data &&
            runtime.GetValueKind("LoginReady") == RegistryValueKind.Binary &&
            ReadyFrame(data, id, session, started, GetTickCount64(), DateTimeOffset.UtcNow.ToFileTime());
    }

    // LocalService may only see session 0. Reject any contradictory session
    // it can see. The SYSTEM consumer must positively establish pre-logon
    // using its full session view, even if this view looks complete.
    internal static bool Compatible(uint console, IEnumerable<(uint Session, int State)> sessions)
    {
        const int connected = 1, listen = 6;
        bool found = false;
        foreach (var (id, state) in sessions)
        {
            if (id == 0 || (id != console && state == listen)) continue;
            if (id != console || found || state != connected) return false;
            found = true;
        }
        return true;
    }

    private static bool ConsoleUnchanged(uint console)
    {
        if (!MatchingConsole(console, ConsoleId())) return false;
        if (!WTSEnumerateSessionsW(0, 0, 1, out nint sessions, out int count))
            return Marshal.GetLastWin32Error() == 5; // limited LocalService view
        try
        {
            if (sessions == 0 || count is < 1 or > 256) return false;
            var all = new (uint, int)[count];
            for (int i = 0; i < count; i++)
            {
                var info = Marshal.PtrToStructure<SessionInfo>(sessions + i * Marshal.SizeOf<SessionInfo>());
                all[i] = (info.Session, info.State);
            }
            return Compatible(console, all);
        }
        finally { if (sessions != 0) WTSFreeMemory(sessions); }
    }

    // LiveNear is always exactly 40 bytes. UTC and boot-relative age refer
    // to the same last strong sample, NOT to the end of the hold interval.
    internal static byte[]? Encode(string id, uint session, DateTimeOffset sample,
        DateTimeOffset now, ulong tick)
    {
        if (!TargetConfig.ValidEnrollment(id) || !MatchingConsole(session, session) ||
            sample > now || sample.UtcDateTime.Year < 1601) return null;
        long elapsed = (long)Math.Ceiling((now - sample).TotalMilliseconds);
        if (elapsed >= SampleLifetimeMs || tick <= (ulong)elapsed) return null;
        byte[] bytes = new byte[40];
        BinaryPrimitives.WriteUInt32LittleEndian(bytes, 0x38304D4C);
        BinaryPrimitives.WriteUInt32LittleEndian(bytes.AsSpan(4), session);
        BinaryPrimitives.WriteUInt64LittleEndian(bytes.AsSpan(8), tick - (ulong)elapsed);
        BinaryPrimitives.WriteInt64LittleEndian(bytes.AsSpan(16), sample.ToFileTime());
        Convert.FromHexString(id).CopyTo(bytes, 24);
        return bytes;
    }

    private static RegistryKey? CreateVolatile()
    {
        using var parent = Registry.LocalMachine.OpenSubKey(BootService.Runtime,
            RegistryKeyPermissionCheck.ReadWriteSubTree, RegistryRights.CreateSubKey);
        if (parent == null) return null;

        var sid = (SecurityIdentifier)new NTAccount("NT SERVICE", BootService.Name)
            .Translate(typeof(SecurityIdentifier));
        byte[] acl = Setup.RuntimePolicy(sid, child: true).GetSecurityDescriptorBinaryForm();
        var pin = GCHandle.Alloc(acl, GCHandleType.Pinned);
        try
        {
            var sa = new Attributes { Size = Marshal.SizeOf<Attributes>(), Descriptor = pin.AddrOfPinnedObject() };
            int error = RegCreateKeyExW(parent.Handle, "Current", 0, 0, RegOptionVolatile,
                (uint)RegistryRights.SetValue, ref sa, out var created, out uint disposition);
            if (error == 0 && !created.IsInvalid && disposition == RegCreatedNewKey)
                return RegistryKey.FromHandle(created);
            created?.Dispose();
            return null;
        }
        finally { pin.Free(); }
    }

    internal static string Outcome(int deleteResult, bool expired) => deleteResult switch
    {
        2 => "Consumed", // ERROR_FILE_NOT_FOUND
        0 => expired ? "Expired" : "Published",
        _ => "Unavailable"
    };

    internal static async Task<string> PublishAsync(string id, uint session, ulong started,
        DateTimeOffset sample, CancellationToken stop, Action published)
    {
        if (stop.IsCancellationRequested || !ConsoleUnchanged(session) || !Ready(id, ref session, started))
            return "Unavailable";
        using var current = CreateVolatile();
        if (current == null || stop.IsCancellationRequested || !ConsoleUnchanged(session) ||
            !Ready(id, ref session, started)) return "Unavailable";
        var tick = GetTickCount64();
        var record = Encode(id, session, sample, DateTimeOffset.UtcNow, tick);
        if (record == null || stop.IsCancellationRequested) return "Unavailable";
        ulong start = BinaryPrimitives.ReadUInt64LittleEndian(record.AsSpan(8));
        bool Expired() => GetTickCount64() - start >= SampleLifetimeMs ||
            (DateTimeOffset.UtcNow - sample).TotalMilliseconds is < 0 or >= SampleLifetimeMs;
        int deletion;
        current.SetValue(Value, record, RegistryValueKind.Binary);
        try
        {
            published();
            while (!stop.IsCancellationRequested && !Expired() &&
                   MatchingConsole(session, ConsoleId()))
                await Task.Delay(75, stop);
        }
        catch (OperationCanceledException) when (stop.IsCancellationRequested) { }
        finally
        {
            // The single consumer can delete the value first. Leave the
            // empty volatile key as a one-shot latch until full shutdown.
            deletion = RegDeleteValueW(current.Handle, Value);
        }
        return Outcome(deletion, Expired());
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Attributes
    {
        public int Size;
        public nint Descriptor;
        public int Inherit;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SessionInfo
    {
        public uint Session;
        public nint Station;
        public int State;
    }

    [DllImport("advapi32.dll", ExactSpelling = true)]
    private static extern bool QueryServiceDynamicInformation(nint handle, int level, out nint info);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern nint LocalFree(nint p);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint WTSGetActiveConsoleSessionId();
    [DllImport("kernel32.dll", ExactSpelling = true)]
    internal static extern ulong GetTickCount64();
    [DllImport("wtsapi32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool WTSEnumerateSessionsW(nint server, uint reserved, uint version,
        out nint sessions, out int count);
    [DllImport("wtsapi32.dll", ExactSpelling = true)]
    private static extern void WTSFreeMemory(nint sessions);
    [DllImport("advapi32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern int RegDeleteValueW(SafeRegistryHandle key, string value);
    [DllImport("advapi32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern int RegCreateKeyExW(SafeRegistryHandle parent, string name, uint reserved,
        nint keyClass, uint options, uint rights, ref Attributes attributes,
        out SafeRegistryHandle handle, out uint disposition);
}

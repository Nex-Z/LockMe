using System.IO;
using System.Security;
using System.Security.Cryptography;
using System.Text.Json;
using Microsoft.Win32;

namespace LockMe;

internal sealed record DeviceOptions(int Pace = 0, bool Real = false, UnlockMode Mode = UnlockMode.Manual)
{
    internal bool Valid => Pace is 0 or 3 or 5 or 10 && Enum.IsDefined(Mode) && (Real || Mode == UnlockMode.Manual);
    internal bool NeedsAuthorization => Real && Mode != UnlockMode.Manual;
}

// Only preferences. A prior lock, session, signal, or proof of presence
// must never survive in this file, even across a clean application restart.
internal sealed record DesktopSettings
{
    public int Version { get; init; } = 1;
    public bool Background { get; set; } = true;
    public int KeepDays { get; set; } = 14;
    public string? SelectedId { get; set; }
    public Dictionary<string, DeviceOptions> Devices { get; init; } = [];
    public string? ResumeId { get; set; }
    public DeviceOptions? ResumeOptions { get; set; }
    // This is just the startup preference. The Windows enrollment is always
    // independently verified by both processes before automatic operation.
    public string? ApprovedTarget { get; set; }

    internal static string Id(ulong key) => Convert.ToHexString(SHA256.HashData(BitConverter.GetBytes(key)));
    internal DeviceOptions For(ulong key) => Devices.GetValueOrDefault(Id(key)) ?? new();
    internal void Remember(ulong key, DeviceOptions options)
    {
        string id = Id(key);
        if (Devices.Count >= 256 && !Devices.ContainsKey(id))
            Devices.Remove(Devices.Keys.First(k => k != ResumeId && k != ApprovedTarget));
        Devices[id] = options;
        SelectedId = id;
        if (ResumeId == id && ResumeOptions != options)
        {
            if (options.NeedsAuthorization && ApprovedTarget == id) SetResume(key);
            else SetResume(null);
        }
    }

    internal void SetResume(ulong? key)
    {
        ResumeId = key is ulong value ? Id(value) : null;
        ResumeOptions = key is ulong device ? For(device) : null;
    }

    internal bool MayResume(ulong key, DeviceOptions options, bool granted = false) =>
        ResumeId == Id(key) && ResumeOptions == options && For(key) == options &&
        (!options.NeedsAuthorization || granted && ApprovedTarget == ResumeId);

    internal DesktopSettings Edit(ulong? selected, DeviceOptions options, bool? login, bool resume, int days, bool tray)
    {
        var updated = this with { Devices = new(Devices), Background = tray, KeepDays = days };
        if (selected.HasValue) updated.Remember(selected.Value, options);
        if (login == false) updated.SetResume(null);
        else if (login == true && selected is ulong key)
        {
            if (resume && (!options.NeedsAuthorization || updated.ApprovedTarget == Id(key))) updated.SetResume(key);
            else if (updated.ResumeId == Id(key)) updated.SetResume(null);
        }
        return updated;
    }

    internal Device? Choose(Device[] devices, ulong? old, bool login)
    {
        var target = old.HasValue ? Id(old.Value) : login ? ResumeId ?? SelectedId : SelectedId;
        // Never substitute another phone when the remembered device is missing.
        return target == null ? devices.FirstOrDefault(d => d.IsPhone)
            : devices.FirstOrDefault(d => Id(d.Key) == target);
    }

    private static bool ValidId(string? id) => id is { Length: 64 } && id.All(char.IsAsciiHexDigitUpper);
    private bool Valid() => Version == 1 && KeepDays is 0 or 1 or 7 or 14 or 30 or 90 &&
        Devices is { Count: <= 256 } && Devices.All(x => ValidId(x.Key) && x.Value is { Valid: true }) &&
        (SelectedId == null || Devices.ContainsKey(SelectedId)) &&
        (ApprovedTarget == null || Devices.ContainsKey(ApprovedTarget)) &&
        (ResumeId == null ? ResumeOptions == null : ResumeOptions is { Valid: true }
            && (!ResumeOptions.NeedsAuthorization || ApprovedTarget == ResumeId)
            && Devices.GetValueOrDefault(ResumeId) == ResumeOptions);

    internal static DesktopSettings Load(string path, out bool failed)
    {
        failed = false;
        try
        {
            using var file = File.OpenRead(path);
            if (file.Length <= 128 * 1024 && JsonSerializer.Deserialize<DesktopSettings>(file) is { } value && value.Valid())
                return value;
        }
        catch (Exception e) when (e is FileNotFoundException or DirectoryNotFoundException) { return new(); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or SecurityException or JsonException) { }
        failed = true;
        // Do not enable unattended actions or logging from a corrupt configuration.
        return new() { KeepDays = 0 };
    }

    internal bool Save(string path)
    {
        if (!Valid()) return false;
        try { AtomicFile.Write(path, JsonSerializer.SerializeToUtf8Bytes(this)); return true; }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or SecurityException) { return false; }
    }
}

internal static class AtomicFile
{
    internal static void Write(string path, byte[] data)
        => Write(path, stream => stream.Write(data));

    internal static void Write(string path, Action<Stream> write)
    {
        path = Path.GetFullPath(path);
        var directory = Path.GetDirectoryName(path)!;
        Directory.CreateDirectory(directory);
        string temp = Path.Combine(directory, $".lockme-{Guid.NewGuid():N}.tmp");
        try
        {
            using (var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                write(stream);
                stream.Flush(flushToDisk: true);
            }
            File.Move(temp, path, overwrite: true);
        }
        finally { File.Delete(temp); }
    }
}

internal static class LoginStartup
{
    private const string Key = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string Name = "LockMe";
    internal static string Command(string exe) => $"\"{exe}\" --login";
    internal enum Status { Off, Enabled, Conflict, Unknown }
    internal static Status Check()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(Key);
            return key?.GetValue(Name) switch
            {
                null => Status.Off,
                string command when string.Equals(command, Command(Environment.ProcessPath!), StringComparison.OrdinalIgnoreCase)
                    => Status.Enabled,
                _ => Status.Conflict
            };
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or SecurityException) { return Status.Unknown; }
    }

    internal static bool Set(bool enabled)
    {
        var expected = enabled ? Status.Enabled : Status.Off;
        var current = Check();
        if (current == expected) return true;
        if (current is Status.Conflict or Status.Unknown || Environment.ProcessPath is not string exe ||
            !Path.GetFileName(exe).Equals("LockMe.exe", StringComparison.OrdinalIgnoreCase) ||
            enabled && Command(exe).Length > 260) return false;
        try
        {
            using var key = Registry.CurrentUser.CreateSubKey(Key);
            if (enabled) key.SetValue(Name, Command(exe), RegistryValueKind.String);
            else key.DeleteValue(Name, false);
            return Check() == expected;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or SecurityException) { return false; }
    }
}

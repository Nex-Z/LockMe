using System.IO.MemoryMappedFiles;
using System.Security.Principal;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32;
using System.Security.AccessControl;

namespace LockMe.Boot;

// The setup handoff is local to the interactive session. Neither command lines
// nor the service's public configuration contain the endpoint aliases.
internal sealed record TargetConfig(string[] Ids, Policy Rules, string? Enrollment = null)
{
    private const int MaxBytes = 4096 - sizeof(int);
    private static readonly JsonSerializerOptions Strict = new()
    {
        AllowDuplicateProperties = false,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        MaxDepth = 4
    };
    private sealed record Transfer(string[] Ids, Policy Rules, string Owner, string? Enrollment = null);

    internal static bool ValidEnrollment(string? value) => value is { Length: 32 } &&
        value.All(char.IsAsciiHexDigitUpper) && value.Any(c => c != '0');

    internal bool Valid => (Enrollment == null || ValidEnrollment(Enrollment)) &&
        Ids is { Length: >= 1 and <= 8 } &&
        Ids.All(id => id is { Length: 64 } && id.All(char.IsAsciiHexDigitUpper)) &&
        Ids.Distinct(StringComparer.Ordinal).Count() == Ids.Length &&
        Rules is { LeaveSeconds: >= 5 and <= 60, Threshold: >= -95 and <= -40,
            WeakThreshold: >= -100 and <= -50, Hits: >= 1 and <= 5, WindowSeconds: >= 6 and <= 30,
            UnlockSeconds: >= 0 and <= 5 } && Rules.Threshold >= Rules.WeakThreshold + 5;

    internal static TargetConfig Receive(string nonce, SecurityIdentifier owner)
    {
        if (!Guid.TryParseExact(nonce, "N", out var guid) || nonce != guid.ToString("N"))
            throw new InvalidDataException();
        using var map = MemoryMappedFile.OpenExisting(@"Local\LockMe.Boot.Setup." + nonce,
            MemoryMappedFileRights.Read);
        using var data = map.CreateViewAccessor(0, 4096, MemoryMappedFileAccess.Read);
        int size = data.ReadInt32(0);
        if (size is <= 0 or > MaxBytes) throw new InvalidDataException();
        var bytes = new byte[size];
        if (data.ReadArray(sizeof(int), bytes, 0, bytes.Length) != size) throw new InvalidDataException();
        var transfer = JsonSerializer.Deserialize<Transfer>(bytes, Strict) ?? throw new InvalidDataException();
        if (transfer.Owner != owner.Value) throw new UnauthorizedAccessException();
        var config = new TargetConfig(transfer.Ids, transfer.Rules, transfer.Enrollment);
        return config.Valid ? config : throw new InvalidDataException();
    }

    internal static TargetConfig? Load()
    {
        using var key = Registry.LocalMachine.OpenSubKey(BootService.Key + @"\Target",
            RegistryKeyPermissionCheck.ReadSubTree, RegistryRights.QueryValues);
        if (key == null) return null;
        if (key.GetValue("Binding") is not byte[] { Length: > 0 and <= MaxBytes } bytes ||
            JsonSerializer.Deserialize<TargetConfig>(bytes, Strict) is not { Valid: true } config)
            throw new InvalidDataException();
        return config;
    }
}

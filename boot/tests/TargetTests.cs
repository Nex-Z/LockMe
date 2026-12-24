using System.IO.MemoryMappedFiles;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text.Json;
using LockMe;

namespace LockMe.Boot;

internal static class TargetTests
{
    internal static async Task Run(Action<bool, string> check)
    {
        var sid = new SecurityIdentifier("S-1-5-80-10-20-30-40-50");
        var users = new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null);
        var owner = new SecurityIdentifier("S-1-5-21-9-8-7-1001");
        var status = Setup.StatusPolicy(sid, owner);
        var configAcl = Setup.StatusPolicy(sid, owner, binding: true);
        static RegistryRights? Rights(RegistrySecurity acl, SecurityIdentifier user) =>
            acl.GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<RegistryAccessRule>()
                .SingleOrDefault(r => r.IdentityReference.Equals(user))?.RegistryRights;
        check(Rights(status, owner) == RegistryRights.ReadKey && Rights(status, users) == null,
            "only installer can read target report without elevation");
        check(Rights(configAcl, sid) == RegistryRights.QueryValues && Rights(configAcl, owner) == null &&
            Rights(configAcl, users) == null, "only service and admins can read endpoint hashes");
        check(Setup.MatchesPolicy(configAcl, Setup.StatusPolicy(sid, owner, true)) &&
            !Setup.MatchesPolicy(configAcl, status), "binding ACL verification");
        static string Hash(ulong value) => Convert.ToHexString(SHA256.HashData(BitConverter.GetBytes(value)));
        const ulong device = 0x123456789abc;
        var config = new TargetConfig([Hash(device), Hash(device + 1)], new Policy());
        check(config.Valid && !(config with { Ids = [] }).Valid &&
            !(config with { Ids = [Hash(device), Hash(device)] }).Valid &&
            !(config with { Ids = ["123456789abc"] }).Valid &&
            !(config with { Ids = Enumerable.Range(0, 9).Select(x => Hash((ulong)x)).ToArray() }).Valid,
            "endpoint bounds, encoding and uniqueness");
        check(!(config with { Rules = new(Threshold: -35) }).Valid &&
            !(config with { Rules = new(WindowSeconds: 180) }).Valid &&
            !(config with { Rules = new(Threshold: -78, WeakThreshold: -80) }).Valid, "rule validation");

        var nonce = Guid.NewGuid().ToString("N");
        using (var map = MemoryMappedFile.CreateNew(@"Local\LockMe.Boot.Setup." + nonce, 4096,
            MemoryMappedFileAccess.ReadWrite))
        using (var writer = map.CreateViewAccessor(0, 4096, MemoryMappedFileAccess.Write))
        {
            var bytes = JsonSerializer.SerializeToUtf8Bytes(new { config.Ids, config.Rules, Owner = owner.Value });
            writer.Write(0, bytes.Length);
            writer.WriteArray(4, bytes, 0, bytes.Length);
            var incoming = TargetConfig.Receive(nonce, owner);
            check(incoming.Ids.SequenceEqual(config.Ids) && incoming.Rules == config.Rules &&
                incoming.Enrollment == null, "setup handoff");
            const string enrollment = "00112233445566778899AABBCCDDEEFF";
            bytes = JsonSerializer.SerializeToUtf8Bytes(new { config.Ids, config.Rules, Owner = owner.Value,
                Enrollment = enrollment });
            writer.Write(0, bytes.Length);
            writer.WriteArray(4, bytes, 0, bytes.Length);
            check(TargetConfig.Receive(nonce, owner).Enrollment == enrollment, "target handoff with enrollment");
            bytes = JsonSerializer.SerializeToUtf8Bytes(new { config.Ids, config.Rules, Owner = owner.Value,
                Enrollment = "invalid" });
            writer.Write(0, bytes.Length);
            writer.WriteArray(4, bytes, 0, bytes.Length);
            try { TargetConfig.Receive(nonce, owner); check(false, "invalid enrollment"); }
            catch (InvalidDataException) { check(true, "invalid enrollment"); }
            try { TargetConfig.Receive(nonce, sid); check(false, "wrong owner"); }
            catch (UnauthorizedAccessException) { check(true, "wrong owner"); }
            writer.Write(0, 4095);
            try { TargetConfig.Receive(nonce, owner); check(false, "oversized handoff"); }
            catch (InvalidDataException) { check(true, "oversized handoff"); }
        }

        var now = DateTimeOffset.UtcNow;
        var result = await new BootCheck(config).RunAsync((probe, _) =>
        {
            probe.BeginSample(now);
            probe.Started();
            for (int i = 0; i < 20; i++) probe.Received(device + 5, -40, now, now);
            probe.Received(device, -70, now.AddSeconds(-1), now);
            probe.Received(device, -61, now, now);
            probe.Received(device, -61, now, now);
            probe.Received(device, -127, now.AddSeconds(1), now.AddSeconds(1));
            probe.Received(device, -40, now.AddSeconds(1), now.AddSeconds(8));
            check(!probe.Enough.IsCompleted, "ambient packets, stale data and duplicates do not count");
            probe.Received(device + 1, -64, now.AddSeconds(2), now.AddSeconds(2));
            probe.Tick(now.AddMilliseconds(4999));
            check(!probe.Enough.IsCompleted, "hold interval");
            probe.Tick(now.AddSeconds(5));
            check(probe.Enough.IsCompleted, "two fresh hits and hold");
            return Task.FromResult(State.Ready);
        }, default);
        check(result is { TargetPackets: 2, TargetNear: true, TargetThreshold: -65, TargetNearMs: >= 0 },
            "paired aliases aggregate");
        string json = JsonSerializer.Serialize(result);
        check(!config.Ids.Any(json.Contains) && !json.Contains(owner.Value) &&
            !json.Contains(device.ToString()) && !json.Contains("123456789abc"), "private summary");
        var weak = new TargetDetector(config with { Rules = new(Hits: 1, UnlockSeconds: 0) }, now);
        weak.Observe(device, -60, now, now);
        check(!weak.Near, "one packet never enough");
        for (int ms = 1; ms < 1000; ms++)
            weak.Observe(device + 1, -50, now.AddMilliseconds(ms), now.AddMilliseconds(ms));
        check(weak is { Near: false, Samples: 1 }, "one sample per second across alias burst");
        var boundary = new TargetDetector(config, now);
        boundary.Observe(device, -64, now, now);
        boundary.Observe(device + 1, -64, now.AddSeconds(1), now.AddSeconds(1));
        boundary.Tick(now.AddSeconds(4));
        check(boundary is { Near: true, Samples: 2 }, "exactly one second between samples");
        weak.Observe(device, -90, now.AddSeconds(1), now.AddSeconds(1));
        weak.Observe(device, -90, now.AddSeconds(2), now.AddSeconds(2));
        weak.Tick(now.AddSeconds(8));
        check(weak is { Near: false, Samples: 3 }, "weak target does not confirm");
        using var login = new CancellationTokenSource();
        var absent = await new BootCheck(config).RunAsync(async (probe, token) =>
        {
            probe.BeginSample(now);
            probe.Started();
            probe.Received(device + 5, -40, now, now);
            login.Cancel();
            await Task.Delay(Timeout.Infinite, token);
            return State.Ready;
        }, login.Token);
        check(absent is { State: "Ready", TargetPackets: 0, TargetNear: false, TargetNearMs: null },
            "login ends target sampling with no false evidence");
    }
}

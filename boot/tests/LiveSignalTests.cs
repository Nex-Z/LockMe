using System.Buffers.Binary;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text.Json;
using LockMe;

namespace LockMe.Boot;

internal static class LiveSignalTests
{
    private const string Enrollment = "00112233445566778899AABBCCDDEEFF";

    internal static async Task Run(Action<bool, string> check)
    {
        const ulong phone = 0xABCD12345678;
        var hash = Convert.ToHexString(SHA256.HashData(BitConverter.GetBytes(phone)));
        var config = new TargetConfig([hash], new Policy(), Enrollment);
        var stamp = new DateTimeOffset(2026, 12, 25, 0, 0, 0, TimeSpan.Zero);
        check(config.Valid, "valid boot enrollment");
        foreach (string wrong in new[] { "", new string('0', 32), Enrollment.ToLowerInvariant(),
            Enrollment + "F", Enrollment[..31], "G" + Enrollment[1..] })
            check(!(config with { Enrollment = wrong }).Valid, "invalid binding");
        check(LiveSignal.IsAutomatic(2), "SCM automatic start");
        foreach (int reason in new[] { 0, 1, 3, 4, 8, 16 })
            check(!LiveSignal.IsAutomatic(reason), "reject non-boot startup reason");
        check(!LiveSignal.MatchingConsole(0, 0) && !LiveSignal.MatchingConsole(uint.MaxValue, uint.MaxValue)
            && !LiveSignal.MatchingConsole(1, 2) && LiveSignal.MatchingConsole(1, 1), "session continuity");
        check(LiveSignal.Compatible(1, [(0, 4), (1, 1), (65536, 6)]), "connected unauthenticated console");
        check(LiveSignal.Compatible(1, [(0, 4)]), "limited local-service view requires system-side verification");
        check(!LiveSignal.Compatible(1, [(1, 1), (2, 0)]) && !LiveSignal.Compatible(1, [(1, 1), (2, 4)]),
            "already occupied interactive session");
        foreach (int state in new[] { 0, 2, 3, 4, 5, 6, 7, 8, 9 })
            check(!LiveSignal.Compatible(1, [(1, state)]), "non-login state");
        var ok = LiveSignal.Encode(Enrollment, 3, stamp, stamp.AddMilliseconds(4999), 10000);
        check(ok is { Length: 40 } && BinaryPrimitives.ReadUInt32LittleEndian(ok) == 0x38304D4C &&
            BinaryPrimitives.ReadUInt32LittleEndian(ok.AsSpan(4)) == 3 &&
            BinaryPrimitives.ReadUInt64LittleEndian(ok.AsSpan(8)) == 5001 &&
            BinaryPrimitives.ReadInt64LittleEndian(ok.AsSpan(16)) == stamp.ToFileTime() &&
            Convert.ToHexString(ok.AsSpan(24)) == Enrollment, "freshness frame layout");
        check(LiveSignal.Encode(Enrollment, 1, stamp, stamp.AddSeconds(5), 10000) == null &&
            LiveSignal.Encode(Enrollment, 1, stamp, stamp.AddSeconds(-2), 10000) == null &&
            LiveSignal.Encode(Enrollment, 1, stamp, stamp.AddSeconds(1), 900) == null, "strict 5s TTL and no underflow");
        check(LiveSignal.Encode(Enrollment, 0, stamp, stamp, 1) == null &&
            LiveSignal.Encode("BAD", 1, stamp, stamp, 1) == null, "malformed attribution rejected");

        uint initial = uint.MaxValue;
        check(!LiveSignal.PinConsole(ref initial, 0) && LiveSignal.PinConsole(ref initial, 3) &&
            !LiveSignal.PinConsole(ref initial, 4) && initial == 3, "late console fixed once");
        var frame = LiveSignal.Encode(Enrollment, 3, stamp, stamp, 5001)!;
        bool Ready(byte[]? bytes, int age = 0, ulong tick = 5001, ulong started = 5001) =>
            LiveSignal.ReadyFrame(bytes, Enrollment, 3, started, tick, stamp.AddMilliseconds(age).ToFileTime());
        check(!Ready(frame), "live record cannot impersonate login UI");
        BinaryPrimitives.WriteUInt32LittleEndian(frame, 0x52384D4C);
        check(Ready(frame) && Ready(frame, 4999, 10000), "readiness accepted strictly within both ages");
        check(!Ready(frame, 5000) && !Ready(frame, 0, 10001) && !Ready(frame, -1) &&
            !Ready(frame, 0, 5000) && !Ready(frame, 0, 5002, 5002), "expired, future or pre-service frame");
        check(!Ready(null) && !Ready(frame[..39]) && !Ready([..frame, 0]), "exact ready size");
        foreach (var index in new int[] { 0, 4, 24, 39 })
        {
            byte[] altered = [..frame];
            altered[index] ^= 1;
            check(!Ready(altered), "wrong frame marker, session or binding");
        }
        check(LiveSignal.Outcome(2, true) == "Consumed" && LiveSignal.Outcome(2, false) == "Consumed" &&
            LiveSignal.Outcome(0, true) == "Expired" && LiveSignal.Outcome(0, false) == "Published" &&
            LiveSignal.Outcome(5, false) == "Unavailable", "consumption status does not infer authentication");
        var fresh = new BootCheck(config, () => true);
        var result = await fresh.RunAsync((p, _) =>
        {
            p.BeginSample(stamp);
            p.Started();
            p.Received(phone, -60, stamp, stamp);
            var next = stamp.AddSeconds(2);
            p.Received(phone, -64, next, next);
            check(p.FreshSample == null, "no signal until full hold");
            p.Tick(stamp.AddSeconds(5));
            check(p.FreshSample == next, "timer cannot advance the last real sample");
            return Task.FromResult(State.Ready);
        }, default);
        check(result.TargetNear == true && !JsonSerializer.Serialize(result).Contains(Enrollment),
            "no enrollment in durable summary");
        void FirstHits(BootCheck p)
        {
            p.BeginSample(stamp);
            p.Started();
            p.Received(phone, -60, stamp, stamp);
            var next = stamp.AddSeconds(1);
            p.Received(phone, -61, next, next);
            p.Tick(stamp.AddSeconds(4));
        }
        bool ready = false;
        var late = new BootCheck(config, () => ready);
        FirstHits(late);
        check(!late.Enough.IsCompleted && late.FreshSample == null, "hold until UI is ready");
        late.Received(phone, -62, stamp.AddSeconds(5), stamp.AddSeconds(5));
        ready = true;
        late.Tick(stamp.AddSeconds(6));
        check(late.Enough.IsCompleted && late.FreshSample == stamp.AddSeconds(5),
            "new signal collected during readiness delay");
        late.Received(phone, -61, stamp.AddSeconds(7), stamp.AddSeconds(7));
        check(late.FreshSample == stamp.AddSeconds(5), "freeze exactly one result");
        ready = false;
        var expired = new BootCheck(config, () => ready);
        FirstHits(expired);
        ready = true;
        expired.Tick(stamp.AddSeconds(6));
        check(!expired.Enough.IsCompleted && expired.FreshSample == null, "UI cannot refresh old signal");
        expired.Received(phone, -63, stamp.AddSeconds(7), stamp.AddSeconds(7));
        expired.Tick(stamp.AddSeconds(10));
        check(!expired.Enough.IsCompleted, "start over after long silence");
        expired.Received(phone, -63, stamp.AddSeconds(11), stamp.AddSeconds(11));
        expired.Tick(stamp.AddSeconds(14));
        check(expired.FreshSample == stamp.AddSeconds(11), "new full confirmation after silence");
        ready = false;
        var left = new BootCheck(config, () => ready);
        FirstHits(left);
        left.Received(phone, -90, stamp.AddSeconds(5), stamp.AddSeconds(5));
        ready = true;
        left.Tick(stamp.AddSeconds(5));
        check(!left.Enough.IsCompleted, "weak sample invalidates pending arrival");
        var missingUi = await new BootCheck(config).RunAsync((p, _) =>
        {
            FirstHits(p);
            p.Tick(stamp.AddSeconds(12));
            return Task.FromResult(State.Ready);
        }, default);
        check(missingUi is { TargetNear: true, Delivery: "NoLoginUI" }, "record unmet readiness separately");
        var inaccessible = await new BootCheck(config, () => throw new UnauthorizedAccessException())
            .RunAsync((p, _) => { FirstHits(p); return Task.FromResult(State.Ready); }, default);
        check(inaccessible is { TargetNear: true, Delivery: "Unavailable" }, "failed read cannot publish");
        var stale = new TargetDetector(config, stamp);
        stale.Observe(phone, -64, stamp, stamp);
        var second = stamp.AddSeconds(1);
        stale.Observe(phone, -64, second, second);
        stale.Tick(stamp.AddSeconds(6));
        check(!stale.Near && stale.LastStrong == null, "late tick cannot confirm stale reports");
        var weak = new TargetDetector(config, stamp);
        weak.Observe(phone, -62, stamp, stamp);
        weak.Observe(phone, -63, second, second);
        weak.Observe(phone, -89, stamp.AddSeconds(3), stamp.AddSeconds(3));
        weak.Tick(stamp.AddSeconds(4));
        check(!weak.Near && weak.LastStrong == null, "median cannot mask weak final report");

        var sid = new SecurityIdentifier("S-1-5-80-10-20-30-40-50");
        var local = new SecurityIdentifier(WellKnownSidType.LocalServiceSid, null);
        var users = new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null);
        foreach (bool child in new[] { true, false })
        {
            var policy = Setup.RuntimePolicy(sid, child);
            var rights = policy.GetAccessRules(true, true, typeof(SecurityIdentifier))
                .Cast<RegistryAccessRule>().ToArray();
            check(policy.AreAccessRulesProtected && rights.All(r => !r.IdentityReference.Equals(local)
                && !r.IdentityReference.Equals(users)), "no service-account-wide or user access to volatile key");
            check(rights.Single(r => r.IdentityReference.Equals(sid)).RegistryRights ==
                (child ? RegistryRights.SetValue : RegistryRights.CreateSubKey | RegistryRights.QueryValues),
                "service cannot publish login readiness");
        }
    }
}

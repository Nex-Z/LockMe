using System.Security.Cryptography;

namespace LockMe.Boot;

// One selected device can have several paired endpoints. Never retain any
// observed Bluetooth address, and never carry presence into a desktop session.
internal sealed class TargetDetector(TargetConfig config, DateTimeOffset since)
{
    private readonly byte[][] _ids = config.Ids.Select(Convert.FromHexString).ToArray();
    private Presence _presence =
        Presence.LockedReplay(config.Rules with { Hits = Math.Max(2, config.Rules.Hits) });
    private DateTimeOffset? _last, _clock;
    private int _raw;
    internal DateTimeOffset? LastStrong => Near && _raw >= config.Rules.Threshold &&
        _presence.Filtered >= config.Rules.Threshold ? _last : null;
    internal int Samples { get; private set; }
    internal bool Near => _presence.State == Phase.Present;

    private bool Matches(ulong address)
    {
        if (address is 0 or >= 0xFFFFFFFFFFFFUL) return false;
        Span<byte> raw = stackalloc byte[sizeof(ulong)];
        Span<byte> id = stackalloc byte[SHA256.HashSizeInBytes];
        BitConverter.TryWriteBytes(raw, address);
        SHA256.HashData(raw, id);
        foreach (var candidate in _ids)
            if (id.SequenceEqual(candidate)) return true;
        return false;
    }

    internal void Observe(ulong address, int dbm, DateTimeOffset stamp, DateTimeOffset now)
    {
        // The desktop session also limits all endpoints of a device together to 1 Hz.
        if ((Near && config.Enrollment == null) || stamp < since || stamp < _clock || (stamp - _last)?.TotalSeconds < 1 ||
            stamp > now || (now - stamp).TotalSeconds > 5 ||
            dbm is < -126 or > 20 || !Matches(address)) return;
        // A gap while waiting for LogonUI requires a new pair of hits.
        CheckConfirmedSample(now);
        _clock = _last = stamp;
        _raw = dbm;
        Samples++;
        _presence.Advance(stamp, dbm);
        CheckConfirmedSample(now);
    }

    internal void Tick(DateTimeOffset now)
    {
        // Advancing before a deadline could reject a slightly delayed radio callback.
        if (!Near && _presence.NextDeadline is { } due && now >= due)
        {
            _clock = now;
            _presence.Advance(now);
        }
        CheckConfirmedSample(now);
    }

    private void CheckConfirmedSample(DateTimeOffset now)
    {
        // A timer firing later than expected or a low final reading obscured
        // by the median is insufficient for the short-lived signal.
        if (config.Enrollment == null || !Near) return;
        if (LastStrong is { } sample && (now - sample).TotalMilliseconds is >= 0 and < 5000) return;
        _presence = Presence.LockedReplay(config.Rules with { Hits = Math.Max(2, config.Rules.Hits) });
    }
}

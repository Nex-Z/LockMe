using System.Diagnostics;
using System.Text.Json.Serialization;

namespace LockMe.Boot;

internal enum State { Starting, Ready, NoRadio, RadioOff, Unsupported, AdapterOnly, Unavailable, Timeout, Stopped }

internal sealed record Snapshot(string State, DateTimeOffset Utc, long ElapsedMs, int Attempts,
    int Packets, long? FirstPacketMs,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? TargetPackets = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? TargetNear = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? TargetThreshold = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? TargetNearMs = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Delivery = null);

// A single readiness check per service start. Only adapter discovery can retry.
// A successful watcher with no received advertisements is a valid, distinct result.
internal sealed class BootCheck(TargetConfig? target = null, Func<bool>? loginReady = null)
{
    internal const int MaxPackets = 16;
    private static readonly int[] RetrySeconds = [2, 3, 5, 8, 12, 15];
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private readonly object _gate = new();
    private readonly TaskCompletionSource _enough = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private bool _listening, _finished;
    private int _packets, _attempts;
    private long? _firstMs, _nearMs;
    private string? _delivery;
    private TargetDetector? _detector;
    internal bool Targeted => target != null;
    internal DateTimeOffset? FreshSample { get; private set; }

    internal void BeginSample(DateTimeOffset since)
    {
        if (target != null) _detector = new TargetDetector(target, since);
    }

    internal void Started()
    {
        lock (_gate) _listening = true;
    }

    internal void Received(ulong address = 0, int dbm = -127, DateTimeOffset stamp = default,
        DateTimeOffset now = default)
    {
        lock (_gate)
        {
            if (_finished || Enough.IsCompleted) return;
            _firstMs ??= _clock.ElapsedMilliseconds;
            _packets++;
            if (_detector != null)
            {
                _detector.Observe(address, dbm, stamp, now);
                CheckTarget();
            }
            else if (_packets == MaxPackets) _enough.TrySetResult();
        }
    }

    internal void Tick(DateTimeOffset now)
    {
        lock (_gate)
        {
            if (_finished || _detector == null || Enough.IsCompleted) return;
            _detector.Tick(now);
            CheckTarget(poll: true);
        }
    }

    private void CheckTarget(bool poll = false)
    {
        if (_detector?.Near != true) return;
        _nearMs ??= _clock.ElapsedMilliseconds;
        if (target?.Enrollment != null)
        {
            // Keep sampling while the login UI starts. Only poll on the
            // periodic tick, never from a Bluetooth callback.
            _delivery = "NoLoginUI";
            if (!poll) return;
            try
            {
                if (loginReady?.Invoke() != true) return;
                _delivery = "Unavailable"; // replaced only after publication
                FreshSample = _detector.LastStrong;
            }
            catch (Exception) { _delivery = "Unavailable"; }
        }
        _enough.TrySetResult();
    }

    internal Task Enough => _enough.Task;

    private Snapshot Finish(State state)
    {
        lock (_gate)
        {
            _finished = true;
            return new(state.ToString(), DateTimeOffset.UtcNow, _clock.ElapsedMilliseconds,
                _attempts, _packets, _firstMs, Targeted ? _detector?.Samples ?? 0 : null,
                Targeted ? _nearMs.HasValue : null, target?.Rules.Threshold, _nearMs, _delivery);
        }
    }

    internal async Task<Snapshot> RunAsync(Func<BootCheck, CancellationToken, Task<State>> inspect,
        CancellationToken stop, Func<TimeSpan, CancellationToken, Task>? delay = null,
        TimeSpan? budget = null)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(stop);
        timeout.CancelAfter(budget ?? TimeSpan.FromSeconds(60));
        var token = timeout.Token;
        State last = State.Starting;
        try
        {
            while (true)
            {
                token.ThrowIfCancellationRequested();
                _attempts++;
                try
                {
                    // Bound even the synchronous part of a hung WinRT driver call.
                    last = await Task.Run(() => inspect(this, token), token).WaitAsync(token);
                }
                catch (OperationCanceledException) when (token.IsCancellationRequested) { throw; }
                catch (Exception) { last = State.Unavailable; }

                if (last is State.Ready or State.Unsupported || _attempts > RetrySeconds.Length)
                    return Finish(last);
                lock (_gate)
                {
                    if (_listening || _packets != 0) return Finish(last);
                }
                await (delay ?? Task.Delay)(TimeSpan.FromSeconds(RetrySeconds[_attempts - 1]), token);
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {
            lock (_gate)
            {
                if (!stop.IsCancellationRequested && !(Targeted && _listening)) return Finish(State.Timeout);
                if (_listening || _packets != 0) return Finish(State.Ready);
                return Finish(last == State.Starting ? State.Stopped : last);
            }
        }
    }
}

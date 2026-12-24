using LockMe;

internal static class ReturnSpeedTests
{
    private static DateTimeOffset At(double second) => DateTimeOffset.UnixEpoch.AddSeconds(second);

    internal static void Run()
    {
        int checks = 0;
        void Check(bool condition, string message)
        {
            if (!condition) throw new InvalidOperationException(message);
            checks++;
        }

        Policy rules = new();
        var near = new NearEvidence();
        var p = Presence.LockedReplay(rules);
        bool Read(double seconds, int? raw = null)
        {
            p.Advance(At(seconds), raw);
            return near.Update(At(seconds), rules, p.State, raw, p.Filtered);
        }

        // Measured gaps from a return. The first spike still has a low median.
        Read(0, -70);
        Read(1.655, -67);
        Check(!Read(3.307, -62) && p.Filtered == -67, "Early spike never counts twice");
        Check(!Read(4.961, -71) && p.UnlockRemaining == null, "Dip does not count as a hit");
        Check(!Read(8.245, -64) && p.Filtered == -64 && p.NextDeadline == At(11.245),
            "Second real hit and recovered median start full confirmation");
        Check(!Read(11.244) && p.Locked, "The entire hold interval is required");
        Check(Read(11.245) && !p.Locked, "Confirmed return survives a single bounded dip");
        near.Clear();
        Check(!Read(11.562, -65), "One new hit after session change cannot rearm");

        near.Clear();
        p = new Presence(rules, true);
        Read(0, -74);
        Read(2, -65);
        Check(!Read(5, -66) && Read(9.4, -63), "Initial arming tolerates one borderline sample");

        void Reject(int[] samples, string message)
        {
            near.Clear();
            p = Presence.LockedReplay(rules);
            bool stayedLocked = true;
            for (int i = 0; i < samples.Length; i++)
                stayedLocked &= !Read(i, samples[i]) && p.Locked;
            Check(stayedLocked && !Read(samples.Length + 2) && p.Locked && p.UnlockRemaining == null, message);
        }
        Reject([-67, -67, -63, -69], "A spike followed by silence cannot confirm return");
        Reject([-68, -68, -65, -68, -66, -64], "No chaining multiple dips");
        Reject([-67, -67, -64, -82, -62], "A weak sample separates candidate hits");
        Reject([-90, -90, -64, -72, -65], "A deep dip breaks the pair");
        Reject([-70, -70, -63, -62, -67, -66, -63], "Lost median during confirmation resets hits");
        Reject(Enumerable.Repeat(-67, 40).ToArray(), "Steady middle strength is not a return");

        near.Clear();
        p = Presence.LockedReplay(rules);
        Read(0, -64);
        Read(1, -67);
        Read(8, -62);
        Check(!Read(11) && p.Locked, "Recovery does not extend the original window");
        Read(20, -65);
        Read(21, -67);
        near.Clear();
        Read(22, -63);
        Check(!Read(25), "A session reset must discard a partially observed pair");
        near.Clear();
        near.Update(At(0), rules, Phase.Present, -64, -67);
        near.Update(At(1), rules, Phase.Present, -68, -67);
        Check(!near.Update(At(1), rules, Phase.Present, -60, -64), "No duplicate at the time of the dip");
        near.Clear();
        rules = new Policy(WindowSeconds: 30);
        p = Presence.LockedReplay(rules);
        Read(0, -63);
        Read(1, -68);
        Check(p.ReturnRemaining == 9, "A pending dip expires with the matching median window");
        Check(!Read(11, -63) && p.StrongCount == 1 && p.UnlockRemaining == null,
            "Stale median cannot corroborate a pair even with a longer configured window");
        rules = new Policy(Threshold: -70, WeakThreshold: -75);
        Reject([-71, -71, -68, -73, -70], "Narrow calibrated gap also narrows the dip tolerance");
        rules = new Policy(Hits: 3);
        Reject([-67, -67, -64, -66, -62], "Three requested hits cannot be met by two");
        rules = new Policy(Hits: 1, UnlockSeconds: 0);
        near.Clear();
        p = Presence.LockedReplay(rules);
        Check(!Read(0, -62), "Windows always needs two distinct strong reports");
        Console.WriteLine($"PASS  {checks} return timing checks");
    }
}

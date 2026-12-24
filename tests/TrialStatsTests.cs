using LockMe;

internal static class TrialStatsTests
{
    private static DateTimeOffset At(double seconds) => DateTimeOffset.UnixEpoch.AddSeconds(seconds);

    public static void Run()
    {
        var trial = new TrialStats();
        Check(trial.ExpectsAwayMark && trial.Marks == 0 && trial.Pending == 0);
        trial.Mark(At(0), false); // Cannot return before leaving.
        trial.Mark(At(1), true);
        trial.Mark(At(2), true);
        Check(!trial.ExpectsAwayMark && trial.Marks == 1 && trial.Pending == 1);
        trial.Transition(At(25.25), true);
        trial.Transition(At(26), true); // Repeated status is not a new action.
        trial.Mark(At(80), false);
        trial.Transition(At(90), false);
        trial.Mark(At(100), true);
        trial.Transition(At(120.75), true);
        trial.Mark(At(150), false);
        trial.Transition(At(153), false);
        trial.Finish();
        Check(trial.Rounds == 2 && trial.Marks == 4 && trial.Correct == 4);
        Check(trial.FalseLocks + trial.FalseUnlocks + trial.Misses + trial.Pending == 0);
        Check(trial.AverageLockSeconds == 22.5 && trial.AverageUnlockSeconds == 6.5);

        var early = new TrialStats();
        early.Transition(At(10), true);
        early.Mark(At(13), true);
        Check(early.FalseLocks == 1 && early.Pending == 1 && early.AverageLockSeconds == null);
        early.Transition(At(14), true); // Already locked at marker, no zero-latency hit.
        early.Transition(At(19), false);
        early.Mark(At(23), false);
        Check(early.Misses == 1 && early.FalseUnlocks == 1 && early.Correct == 0);
        early.Finish();
        early.Finish();
        early.Mark(At(25), true);
        early.Transition(At(25), true);
        Check(early.Misses == 2 && early.Pending == 0 && early.Marks == 2 && early.FalseLocks == 1);
        Check(early.AverageUnlockSeconds == null && early.AverageLockSeconds == null);

        var bounced = new TrialStats();
        bounced.Mark(At(5), true);
        bounced.Transition(At(10), true);
        bounced.Transition(At(11), false);
        bounced.Transition(At(12), true);
        bounced.Mark(At(20), false);
        bounced.Transition(At(23), false);
        bounced.Mark(At(30), true);
        bounced.Finish();
        Check(bounced.FalseLocks == 1 && bounced.FalseUnlocks == 1);
        Check(bounced.Correct == 2 && bounced.AverageLockSeconds == 5 && bounced.AverageUnlockSeconds == 3);
        Check(bounced.Misses == 1 && bounced.Pending == 0 && bounced.Rounds == 1);

        var unmarked = new TrialStats();
        unmarked.Transition(At(1), true);
        unmarked.Transition(At(3), false);
        unmarked.Finish();
        Check(unmarked.Marks + unmarked.Misses + unmarked.Correct + unmarked.FalseLocks + unmarked.FalseUnlocks == 0);
        Check(unmarked.AverageUnlockSeconds == null && unmarked.AverageLockSeconds == null);
    }

    private static void Check(bool ok, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!ok) throw new InvalidOperationException($"TrialStats check failed on line {line}");
    }
}

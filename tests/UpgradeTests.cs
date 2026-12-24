using LockMe;

internal static class UpgradeTests
{
    internal static void Run()
    {
        int checks = 0;
        void Verify(bool condition, string reason)
        {
            if (!condition) throw new InvalidOperationException(reason);
            checks++;
        }

        const string image = @"C:\Apps\LockMe\LockMe.exe";
        var current = new Version(0, 8, 0, 0);
        var next = new Version(0, 9, 0, 0);
        bool Allowed(string? candidate, int session = 17, Version? version = null) =>
            UpgradeLease.IsReplacement(image, candidate, 17, session, current, version ?? next);
        Verify(Allowed(image.ToLowerInvariant()), "Same directory and newer build");
        Verify(!Allowed(image, 18) && !Allowed(image, 0), "Never hand off between Windows sessions");
        Verify(!Allowed(null) && !Allowed(@"C:\Apps\Other\LockMe.exe") && !Allowed(image + ".old"),
            "Other directory, missing process or wrong file name");
        Verify(!Allowed(image, version: current) && !Allowed(image, version: new Version(0, 7, 0, 0)),
            "Reopening or downgrading cannot interrupt an active instance");
        Verify(!UpgradeLease.IsReplacement(@"\\server\a\LockMe.exe", @"\\server\a\LockMe.exe",
            17, 17, current, next), "No network path");

        // Use a private, throwaway namespace, never the actual desktop instance.
        string scope = "LockMe.Test." + Guid.NewGuid().ToString("N");
        bool Launch(bool login) => Task.Run(() =>
        {
            using var secondary = new UpgradeLease(scope);
            return secondary.Enter(login, false);
        }).GetAwaiter().GetResult();
        using (var owner = new UpgradeLease(scope))
        {
            Verify(owner.Enter(false, false), "Initial desktop ownership");
            Verify(!Launch(true) && !owner.Activation.WaitOne(0), "Login startup never steals focus");
            Verify(!Launch(false) && owner.Activation.WaitOne(0), "Second normal launch restores the window");
            Verify(!owner.TryTransfer(() => throw new Exception("unexpected upgrade"),
                () => throw new Exception("unexpected shutdown")), "No handoff from a regular launcher");
        }
        Verify(Launch(false), "The next process can claim ownership after orderly close");
        Console.WriteLine($"PASS  {checks} desktop upgrade checks");
    }
}

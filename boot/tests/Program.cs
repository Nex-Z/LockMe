using LockMe.Boot;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text.Json;

// No radio, service or registry calls. Test scheduling, the storage schema and ACLs in memory.
int passed = 0;
void Check(bool ok, string description)
{
    if (!ok) throw new Exception(description);
    passed++;
}

static Task NoWait(TimeSpan _, CancellationToken __) => Task.CompletedTask;

var empty = await new BootCheck().RunAsync((check, _) =>
{
    check.Started();
    return Task.FromResult(State.Ready);
}, default);
Check(empty is { State: "Ready", Packets: 0, FirstPacketMs: null, Attempts: 1 }, "empty passive sample");

var unavailable = await new BootCheck().RunAsync((_, _) =>
    Task.FromResult(State.NoRadio), default, NoWait);
Check(unavailable is { State: "NoRadio", Attempts: 7, Packets: 0 }, "missing adapter, bounded retries");
Check(RadioCheck.Fallback(State.Unavailable, () => true) == State.AdapterOnly, "native enumeration only");
Check(RadioCheck.Fallback(State.NoRadio, () => false) == State.NoRadio, "no native radio either");

var retry = 0;
var delays = new List<double>();
var observed = await new BootCheck().RunAsync(async (check, _) =>
{
    if (++retry < 3) return State.RadioOff;
    check.Started();
    Parallel.For(0, 100, _ => check.Received());
    await check.Enough.WaitAsync(TimeSpan.FromSeconds(1));
    return State.Ready;
}, default, (delay, _) => { delays.Add(delay.TotalSeconds); return Task.CompletedTask; });
Check(observed is { State: "Ready", Attempts: 3, Packets: 16 }, "bounded receive counter");
Check(delays.SequenceEqual([2d, 3d]), "discovery backs off");
Check(observed.FirstPacketMs >= 0 && observed.FirstPacketMs <= observed.ElapsedMs, "first packet timing");

var off = await new BootCheck().RunAsync((_, _) =>
    Task.FromResult(State.Unsupported), default, NoWait);
Check(off is { State: "Unsupported", Attempts: 1 }, "unsupported adapter");
var failed = await new BootCheck().RunAsync((_, _) =>
    throw new UnauthorizedAccessException("private"), default, NoWait);
Check(failed is { State: "Unavailable", Attempts: 7 }, "permission failure");
var aborted = await new BootCheck().RunAsync((check, _) =>
{
    check.Started();
    throw new UnauthorizedAccessException("private");
}, default, NoWait);
Check(aborted is { State: "Unavailable", Attempts: 1 }, "do not repeat a scan");

using var cancelled = new CancellationTokenSource();
cancelled.Cancel();
var skipped = await new BootCheck().RunAsync((_, _) =>
    throw new Exception(), cancelled.Token, NoWait);
Check(skipped is { State: "Stopped", Attempts: 0 }, "stop before start");

using var login = new CancellationTokenSource();
var ending = await new BootCheck().RunAsync(async (check, token) =>
{
    check.Started();
    check.Received();
    login.Cancel();
    await Task.Delay(Timeout.Infinite, token);
    return State.Ready;
}, login.Token, NoWait);
Check(ending is { State: "Ready", Attempts: 1, Packets: 1 }, "logon stops sample");
var blocked = new TaskCompletionSource<State>(TaskCreationOptions.RunContinuationsAsynchronously);
var timed = await new BootCheck().RunAsync((_, _) => blocked.Task,
    default, NoWait, TimeSpan.FromMilliseconds(50));
blocked.SetResult(State.Ready);
Check(timed is { State: "Timeout", Packets: 0 }, "driver does not return");

var doc = JsonSerializer.SerializeToElement(observed);
Check(doc.EnumerateObject().Select(p => p.Name).Order().SequenceEqual(
    new[] { "State", "Utc", "ElapsedMs", "Attempts", "Packets", "FirstPacketMs" }.Order()),
    "strict schema");
Check(doc.Deserialize<Snapshot>() == observed, "snapshot roundtrip");
Check(!JsonSerializer.Serialize(failed).Contains("private"), "exception detail never persisted");
Check(BootService.Parameters == @"SYSTEM\CurrentControlSet\Services\LockMe.Boot\Parameters", "status location");

var fakeSid = new SecurityIdentifier("S-1-5-80-10-20-30-40-50");
var users = new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null);
var localService = new SecurityIdentifier(WellKnownSidType.LocalServiceSid, null);
var status = Setup.StatusPolicy(fakeSid);
var rules = status.GetAccessRules(true, false, typeof(SecurityIdentifier)).Cast<RegistryAccessRule>().ToArray();
Check(status.AreAccessRulesProtected, "status blocks inheritance");
Check(rules.Single(rule => fakeSid.Equals(rule.IdentityReference)).RegistryRights == RegistryRights.SetValue, "SID can only write value");
Check(rules.Single(rule => users.Equals(rule.IdentityReference)).RegistryRights == RegistryRights.ReadKey, "users can only read");
Check(!rules.Any(rule => localService.Equals(rule.IdentityReference)), "no account-wide write rule");
var binary = Setup.FolderPolicy();
Check(binary.AreAccessRulesProtected, "service directory blocks inheritance");
var readers = binary.GetAccessRules(true, false, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>()
    .Where(rule => users.Equals(rule.IdentityReference) || localService.Equals(rule.IdentityReference)).ToArray();
Check(readers.Length == 2 && readers.All(rule => (rule.FileSystemRights &
    (FileSystemRights.Write | FileSystemRights.Delete | FileSystemRights.ChangePermissions)) == 0), "binary read-only");

string executable = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
    "LockMe.Boot", "LockMe.Boot.exe");
var command = $"\"{executable}\" --service";
Check(Setup.OwnedService(command, @"NT AUTHORITY\LocalService"), "quoted own command");
Check(!Setup.OwnedService(command, "LocalSystem"), "reject foreign account");
Check(!Setup.OwnedService(command + " --install", @"NT AUTHORITY\LocalService"), "reject modified command");
await TargetTests.Run(Check);
await LiveSignalTests.Run(Check);
Console.WriteLine($"Boot checks passed: {passed}");

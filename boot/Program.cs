using Microsoft.Win32;
using System.ComponentModel;
using System.Security.AccessControl;
using System.ServiceProcess;
using System.Text.Json;

namespace LockMe.Boot;

internal sealed class BootService : ServiceBase
{
    internal const string Name = "LockMe.Boot";
    internal const string Key = @"SYSTEM\CurrentControlSet\Services\" + Name;
    internal const string Parameters = Key + @"\Parameters";
    internal const string Runtime = Key + @"\Runtime";

    private readonly CancellationTokenSource _stop = new();
    private readonly CancellationTokenSource _continuity = new();
    private Task? _work;

    private BootService()
    {
        ServiceName = Name;
        AutoLog = false;
        CanHandleSessionChangeEvent = true;
        CanHandlePowerEvent = true;
        CanShutdown = true;
    }

    private static int Main(string[] args)
    {
        try
        {
            if (args is ["--install"]) return Setup.Install();
            if (args is ["--install-target", var nonce]) return Setup.Install(nonce);
            if (args is ["--uninstall"]) return Setup.Uninstall();
            if (args is not ["--service"] || Environment.UserInteractive) return 87;
            using var service = new BootService();
            Run(service);
            return service.ExitCode;
        }
        catch (Win32Exception e) { return e.NativeErrorCode == 0 ? 1 : e.NativeErrorCode; }
        catch (UnauthorizedAccessException) { return 5; }
        catch (Exception e) when (e is InvalidDataException or JsonException) { return 87; }
        catch (Exception) { return 1; }
    }

    protected override void OnStart(string[] args)
    {
        _continuity.CancelAfter(TimeSpan.FromSeconds(60));
        ulong started = LiveSignal.GetTickCount64();
        bool automatic = args.Length == 0 && LiveSignal.Automatic(ServiceHandle);
        uint console = LiveSignal.ConsoleId();
        _work = Task.Run(async () =>
        {
            try
            {
                // ServiceBase publishes RUNNING after OnStart returns. Avoid racing that
                // transition with a very early Stop on unsupported machines.
                using (var own = new ServiceController(Name))
                {
                    try { own.WaitForStatus(ServiceControllerStatus.Running, TimeSpan.FromSeconds(2)); }
                    catch (Exception) { await Task.Delay(250); }
                }
                using var status = Registry.LocalMachine.OpenSubKey(Parameters,
                    RegistryKeyPermissionCheck.ReadWriteSubTree, RegistryRights.SetValue);
                if (status is null) { ExitCode = 2; return; }
                void Publish(Snapshot snapshot) =>
                    status.SetValue("Snapshot", JsonSerializer.Serialize(snapshot), RegistryValueKind.String);
                Publish(new(nameof(State.Starting), DateTimeOffset.UtcNow, 0, 0, 0, null));
                try
                {
                    var config = TargetConfig.Load();
                    if (config?.Enrollment != null && !automatic)
                    {
                        Publish(new(nameof(State.Stopped), DateTimeOffset.UtcNow, 0, 0, 0, null, Delivery: "Unavailable"));
                        return;
                    }
                    using var active = CancellationTokenSource.CreateLinkedTokenSource(_stop.Token, _continuity.Token);
                    var check = new BootCheck(config, () => !active.IsCancellationRequested &&
                        config?.Enrollment is { } binding && LiveSignal.Ready(binding, ref console, started));
                    var result = await check.RunAsync(RadioCheck.InspectAsync,
                        config?.Enrollment == null ? _stop.Token : active.Token);
                    if (automatic && config?.Enrollment is { } id && result is
                        { State: "Ready", TargetNear: true, TargetPackets: >= 2 } &&
                        check.FreshSample is { } sample && !active.IsCancellationRequested)
                    {
                        string delivery;
                        try
                        {
                            delivery = await LiveSignal.PublishAsync(id, console, started, sample, active.Token,
                                () => Publish(result with { Delivery = "Published" }));
                        }
                        catch (Exception) { delivery = "Unavailable"; }
                        result = result with { Delivery = delivery };
                    }
                    Publish(result);
                }
                catch (Exception)
                {
                    Publish(new(nameof(State.Unavailable), DateTimeOffset.UtcNow, 0, 0, 0, null));
                    ExitCode = 1;
                }
            }
            catch (UnauthorizedAccessException) { ExitCode = 5; }
            catch (Exception) { ExitCode = 1; }
        });
        // Stop only after the work task completes. OnStop can safely await that task.
        _ = _work.ContinueWith(_ => Stop(), TaskScheduler.Default);
    }

    protected override void OnSessionChange(SessionChangeDescription change)
    {
        _continuity.Cancel();
        if (change.Reason == SessionChangeReason.SessionLogon) _stop.Cancel();
    }

    protected override bool OnPowerEvent(PowerBroadcastStatus status)
    {
        if (status is PowerBroadcastStatus.Suspend or PowerBroadcastStatus.ResumeAutomatic or
            PowerBroadcastStatus.ResumeCritical or PowerBroadcastStatus.ResumeSuspend)
            _continuity.Cancel();
        return true;
    }

    protected override void OnStop()
    {
        _stop.Cancel();
        _work?.Wait(TimeSpan.FromSeconds(2));
    }

    protected override void OnShutdown() => OnStop();
}

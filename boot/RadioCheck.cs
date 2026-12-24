using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using Windows.Devices.Bluetooth;
using Windows.Devices.Bluetooth.Advertisement;
using Windows.Devices.Radios;

namespace LockMe.Boot;

internal static class RadioCheck
{
    internal static async Task<State> InspectAsync(BootCheck check, CancellationToken token)
    {
        bool found = false;
        try
        {
            var adapter = await BluetoothAdapter.GetDefaultAsync().AsTask(token);
            if (adapter == null) return Fallback(State.NoRadio, HasRadio);
            found = true;
            if (!adapter.IsLowEnergySupported) return State.Unsupported;
            var radio = await adapter.GetRadioAsync().AsTask(token);
            if (radio?.State is RadioState.Off or RadioState.Disabled) return State.RadioOff;
            return await ListenAsync(check, token);
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { throw; }
        catch (Exception)
        {
            token.ThrowIfCancellationRequested();
            return found ? State.AdapterOnly : Fallback(State.Unavailable, HasRadio);
        }
    }

    // A service can lack WinRT radio access in session 0. This legacy local-radio
    // enumeration opens a handle only; it neither enumerates peers nor reads addresses.
    internal static State Fallback(State failure, Func<bool> radio) =>
        radio() ? State.AdapterOnly : failure;

    private static bool HasRadio()
    {
        uint size = sizeof(uint); // BLUETOOTH_FIND_RADIO_PARAMS { DWORD dwSize; }
        var search = BluetoothFindFirstRadio(ref size, out var radio);
        if (search == 0) return false;
        using var handle = new SafeFileHandle(radio, ownsHandle: true);
        BluetoothFindRadioClose(search);
        return !handle.IsInvalid;
    }

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("bthprops.cpl", ExactSpelling = true)]
    private static extern nint BluetoothFindFirstRadio(ref uint size, out nint radio);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("bthprops.cpl", ExactSpelling = true)]
    private static extern bool BluetoothFindRadioClose(nint search);

    private static async Task<State> ListenAsync(BootCheck check, CancellationToken token)
    {
        token.ThrowIfCancellationRequested();
        var stopped = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var watcher = new BluetoothLEAdvertisementWatcher { ScanningMode = BluetoothLEScanningMode.Passive };
        void OnReceived(BluetoothLEAdvertisementWatcher _, BluetoothLEAdvertisementReceivedEventArgs data)
        {
            if (token.IsCancellationRequested) return;
            if (!check.Targeted) { check.Received(); return; }
            try
            {
                check.Received(data.BluetoothAddress, data.RawSignalStrengthInDBm,
                    data.Timestamp, DateTimeOffset.UtcNow);
            }
            catch (Exception) { stopped.TrySetResult(); }
        }
        void OnStopped(BluetoothLEAdvertisementWatcher _, BluetoothLEAdvertisementWatcherStoppedEventArgs __)
            => stopped.TrySetResult();

        watcher.Received += OnReceived;
        watcher.Stopped += OnStopped;
        try
        {
            token.ThrowIfCancellationRequested();
            check.BeginSample(DateTimeOffset.UtcNow);
            watcher.Start();
            if (watcher.Status != BluetoothLEAdvertisementWatcherStatus.Started) return State.AdapterOnly;
            check.Started();
            if (!check.Targeted)
                await Task.WhenAny(stopped.Task, check.Enough, Task.Delay(TimeSpan.FromSeconds(12), token));
            else
                while (!stopped.Task.IsCompleted && !check.Enough.IsCompleted && !token.IsCancellationRequested)
                {
                    await Task.WhenAny(stopped.Task, check.Enough, Task.Delay(250, token));
                    if (!token.IsCancellationRequested) check.Tick(DateTimeOffset.UtcNow);
                }
            return stopped.Task.IsCompleted || watcher.Status != BluetoothLEAdvertisementWatcherStatus.Started
                ? State.AdapterOnly : State.Ready;
        }
        finally
        {
            watcher.Received -= OnReceived;
            watcher.Stopped -= OnStopped;
            watcher.Stop();
        }
    }
}

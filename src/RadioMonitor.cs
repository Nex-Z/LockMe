using System.Globalization;
using Windows.Devices.Bluetooth;
using Windows.Devices.Bluetooth.Advertisement;
using Windows.Devices.Enumeration;
using Windows.Devices.Radios;

namespace LockMe;

internal sealed record RadioDevice(ulong Address, string Name, bool IsClassic, bool IsPhone,
                                   bool Connected, Guid? ContainerId);
internal sealed record RadioReading(DateTimeOffset Time, int? Rssi, bool? Connected,
                                    bool? Present, string Source);

/// <summary>Observes a selected device. Never opens a GATT connection or requests pairing.</summary>
internal sealed class RadioMonitor : IDisposable
{
    private const string Aep = "System.Devices.Aep.";
    private const string AddressKey = Aep + "DeviceAddress";
    private const string ConnectedKey = Aep + "IsConnected";
    private const string PresentKey = Aep + "IsPresent";
    private const string SeenKey = Aep + "Bluetooth.LastSeenTime";
    private const string ContainerKey = Aep + "ContainerId";
    private const string MajorKey = Aep + "Bluetooth.Cod.Major";
    private const string AppearanceKey = Aep + "Bluetooth.Le.Appearance";
    private const string CategoryKey = Aep + "Category";

    private readonly HashSet<ulong> _addresses;
    private readonly bool[] _protocols;
    private readonly Action<RadioReading> _onReading;
    private readonly Action<string> _onMessage;
    private readonly List<DeviceWatcher> _watchers = [];
    private readonly Dictionary<string, (bool Connected, bool? Present)> _endpoints = [];
    private BluetoothLEAdvertisementWatcher? _advertisements;
    private DateTimeOffset _since;
    private volatile bool _disposed;

    public bool Listening
    {
        get
        {
            try { return !_disposed && _advertisements?.Status == BluetoothLEAdvertisementWatcherStatus.Started; }
            catch (Exception ex) when (ex is InvalidOperationException or System.Runtime.InteropServices.COMException)
            { return false; }
        }
    }

    public RadioMonitor(IReadOnlyList<RadioDevice> targets, Action<RadioReading> onReading,
                        Action<string> onMessage)
    {
        _addresses = targets.Select(t => t.Address).Where(a => a != 0).ToHashSet();
        _protocols = targets.Select(t => t.IsClassic).Distinct().ToArray();
        _onReading = onReading;
        _onMessage = onMessage;
    }

    public static async Task<string> AdapterStateAsync()
    {
        try
        {
            var adapter = await BluetoothAdapter.GetDefaultAsync();
            if (adapter is null) return "无适配器";
            return (await adapter.GetRadioAsync())?.State switch
            {
                RadioState.On => "已开启",
                RadioState.Off or RadioState.Disabled => "已关闭",
                _ => "状态未知"
            };
        }
        catch (Exception) { return "状态未知"; }
    }

    private static string PairedSelector(bool classic) => classic
        ? BluetoothDevice.GetDeviceSelectorFromPairingState(true)
        : BluetoothLEDevice.GetDeviceSelectorFromPairingState(true);

    public static async Task<IReadOnlyList<RadioDevice>> PairedAsync()
    {
        var result = new List<RadioDevice>();
        Exception? failure = null;
        foreach (bool classic in new[] { true, false })
        {
            try
            {
                var devices = await DeviceInformation.FindAllAsync(PairedSelector(classic),
                    [AddressKey, ConnectedKey, ContainerKey, MajorKey, AppearanceKey, CategoryKey],
                    DeviceInformationKind.AssociationEndpoint);
                foreach (var device in devices)
                {
                    if (!device.Pairing.IsPaired || !GetAddress(device, out ulong address)) continue;
                    var p = device.Properties;
                    // Bluetooth CoD major 2 = phone. LE Appearance uses the upper ten bits.
                    bool phone = p.GetValueOrDefault(MajorKey) is ushort major && major == 2
                        || p.GetValueOrDefault(AppearanceKey) is ushort appearance && appearance >> 6 == 1
                        || p.GetValueOrDefault(CategoryKey) is string[] categories &&
                           categories.Any(c => c.Split('.').Contains("Phone", StringComparer.OrdinalIgnoreCase));
                    Guid? container = p.GetValueOrDefault(ContainerKey) is Guid g && g != Guid.Empty ? g : null;
                    result.Add(new RadioDevice(address, device.Name, classic, phone,
                        p.GetValueOrDefault(ConnectedKey) is true, container));
                }
            }
            catch (Exception ex) { failure = ex; }
        }
        if (result.Count == 0 && failure is not null)
            throw new InvalidOperationException("无法读取 Windows 已配对设备。", failure);
        return result;
    }

    private static bool GetAddress(DeviceInformation device, out ulong address)
    {
        address = 0;
        if (device.Properties.GetValueOrDefault(AddressKey) is not string raw) return false;
        var digits = raw.Replace(":", "").Replace("-", "");
        return digits.Length == 12 &&
               ulong.TryParse(digits, NumberStyles.HexNumber, CultureInfo.InvariantCulture, out address)
               && address != 0;
    }

    public void Start(bool advertisementsOnly = false)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_addresses.Count == 0 || _since != default) return;
        _since = DateTimeOffset.Now;
        if (!advertisementsOnly) StartSystemWatchers();

        try
        {
            _advertisements = new() { ScanningMode = BluetoothLEScanningMode.Passive };
            _advertisements.Received += Received;
            _advertisements.Stopped += BleStopped;
            _advertisements.Start();
        }
        catch (Exception ex) { _onMessage($"BLE 监听不可用 (0x{ex.HResult:X8})"); }
    }

    private void StartSystemWatchers()
    {
        foreach (bool classic in _protocols)
        {
            try
            {
                var watcher = DeviceInformation.CreateWatcher(PairedSelector(classic),
                    [AddressKey, ConnectedKey, PresentKey, SeenKey], DeviceInformationKind.AssociationEndpoint);
                _watchers.Add(watcher);
                watcher.Added += Added;
                watcher.Updated += Updated;
                watcher.Removed += Removed;
                watcher.Stopped += Stopped;
                watcher.Start();
            }
            catch (Exception ex) { _onMessage($"系统设备监听不可用 (0x{ex.HResult:X8})"); }
        }
    }

    private void Received(BluetoothLEAdvertisementWatcher _, BluetoothLEAdvertisementReceivedEventArgs data)
    {
        if (_disposed || !_addresses.Contains(data.BluetoothAddress)) return;
        var time = data.Timestamp;
        int dbm = data.RawSignalStrengthInDBm;
        // -127 indicates a lost signal. Never draw it as an actual measurement.
        if (!Fresh(time) || dbm is < -126 or > 20) return;
        _onReading(new RadioReading(time, dbm, null, true, "BLE"));
    }

    private void Added(DeviceWatcher _, DeviceInformation device)
    {
        if (_disposed || !device.Pairing.IsPaired || !GetAddress(device, out ulong address)
            || !_addresses.Contains(address)) return;
        lock (_endpoints)
        {
            if (_disposed) return;
            // Initial results include cached devices. Only take the OS connection flag.
            _endpoints[device.Id] = (device.Properties.GetValueOrDefault(ConnectedKey) is true, null);
            ReportStatus(null);
        }
    }

    private void Updated(DeviceWatcher _, DeviceInformationUpdate update)
    {
        lock (_endpoints)
        {
            if (_disposed || !_endpoints.TryGetValue(update.Id, out var previous)) return;
            var p = update.Properties;
            bool connected = p.GetValueOrDefault(ConnectedKey) as bool? ?? previous.Connected;
            // Windows can replay IsPresent=true for each cached pairing in an Updated
            // immediately after Added. A new LastSeenTime must corroborate a positive.
            bool? present = p.GetValueOrDefault(PresentKey) is false ? false :
                p.GetValueOrDefault(SeenKey) is DateTimeOffset seen && Fresh(seen) ? true : null;
            if (connected == previous.Connected && present is null) return;
            _endpoints[update.Id] = (connected, present ?? previous.Present);
            ReportStatus(present);
        }
    }

    private bool Fresh(DateTimeOffset time) =>
        time >= _since && Math.Abs((DateTimeOffset.Now - time).TotalSeconds) <= 5;

    private void Removed(DeviceWatcher _, DeviceInformationUpdate update)
    {
        lock (_endpoints)
        {
            if (!_disposed && _endpoints.Remove(update.Id)) ReportStatus(false);
        }
    }

    private void ReportStatus(bool? present)
    {
        var endpoints = _endpoints.Values;
        // AEP SignalStrength is protocol-specific. It has no general dBm guarantee.
        _onReading(new RadioReading(DateTimeOffset.Now, null, endpoints.Any(v => v.Connected),
            present == false && endpoints.Any(v => v.Present == true) ? null : present, "AEP"));
    }

    private void Stopped(DeviceWatcher watcher, object args)
    {
        if (!_disposed && watcher.Status == DeviceWatcherStatus.Aborted)
            _onMessage("系统设备监听中断，请检查蓝牙后重新开始。");
    }

    private void BleStopped(BluetoothLEAdvertisementWatcher _, BluetoothLEAdvertisementWatcherStoppedEventArgs e)
    {
        if (!_disposed && e.Error != BluetoothError.Success)
            _onMessage($"BLE 监听中断，请检查蓝牙后重新开始 ({e.Error})");
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        foreach (var watcher in _watchers)
        {
            watcher.Added -= Added;
            watcher.Updated -= Updated;
            watcher.Removed -= Removed;
            watcher.Stopped -= Stopped;
            try
            {
                if (watcher.Status is DeviceWatcherStatus.Started or DeviceWatcherStatus.EnumerationCompleted)
                    watcher.Stop();
            }
            // An adapter may be disabled or removed between checking status and calling Stop.
            catch (InvalidOperationException) { }
            catch (System.Runtime.InteropServices.COMException) { }
        }
        if (_advertisements is not null)
        {
            _advertisements.Received -= Received;
            _advertisements.Stopped -= BleStopped;
            try { _advertisements.Stop(); }
            catch (InvalidOperationException) { }
            catch (System.Runtime.InteropServices.COMException) { }
        }
    }
}

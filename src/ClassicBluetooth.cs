using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;

namespace LockMe;

internal sealed record ClassicDevice(ulong Address, string Name, bool IsPhone, bool Connected);
internal sealed record ProbeResult(bool Responded, string Detail, int ErrorCode);

internal static class ClassicBluetooth
{
    private const int NoMoreItems = 259;
    private const int AddressFamilyBluetooth = 32;
    private const int NamespaceBluetooth = 16;
    private const int FlushCache = 0x1000;
    private const int ReturnAddress = 0x100;
    private static readonly Guid L2Cap = new("00000100-0000-1000-8000-00805f9b34fb");
    private static readonly object Gate = new();
    private static Task<ProbeResult>? _pending;

    // Read Windows' paired-device list only. Neither discovery nor pairing is started.
    public static IReadOnlyList<ClassicDevice> Paired()
    {
        var devices = new Dictionary<ulong, ClassicDevice>();
        var search = new SearchParams
        {
            Size = Marshal.SizeOf<SearchParams>(),
            ReturnAuthenticated = 1,
            ReturnRemembered = 1
        };
        var device = new DeviceInfo { Size = Marshal.SizeOf<DeviceInfo>() };
        var handle = BluetoothFindFirstDevice(ref search, ref device);
        if (handle == 0)
        {
            CheckEnumerationEnd();
            return [];
        }
        try
        {
            do
            {
                if (device.Authenticated == 0 || device.Address == 0) continue;
                var name = string.IsNullOrWhiteSpace(device.Name) ? "未命名设备" : device.Name.Trim();
                var isPhone = (device.ClassOfDevice & 0x1F00) == 0x0200;
                if (!devices.ContainsKey(device.Address) || device.Connected != 0)
                    devices[device.Address] = new(device.Address, name, isPhone, device.Connected != 0);
            }
            while (BluetoothFindNextDevice(handle, ref device));
            CheckEnumerationEnd();
        }
        finally { BluetoothFindDeviceClose(handle); }
        return devices.Values.OrderByDescending(d => d.IsPhone).ThenBy(d => d.Name).ToArray();
    }

    private static void CheckEnumerationEnd()
    {
        var code = Marshal.GetLastPInvokeError();
        if (code != 0 && code != NoMoreItems)
            throw new Win32Exception(code, $"无法枚举已配对的蓝牙设备（{code}）");
    }

    // SDP Begin can block in the radio driver and cannot be cancelled before it
    // returns a lookup handle. Bound the caller's wait and never pile up workers.
    public static ProbeResult Probe(ulong address)
    {
        if (address == 0 || address >= 0xFFFFFFFFFFFFUL)
            return new(false, "无效蓝牙地址", 87);

        Task<ProbeResult> query;
        lock (Gate)
        {
            if (_pending is { IsCompleted: false }) return new(false, "上次查询尚未结束", 10036);
            query = _pending = Task.Run(() => QueryPaired(address));
        }
        try { return query.WaitAsync(TimeSpan.FromSeconds(12)).GetAwaiter().GetResult(); }
        catch (TimeoutException) { return new(false, "蓝牙查询超过 12 秒", 10060); }
    }

    private static ProbeResult QueryPaired(ulong address)
    {
        try
        {
            if (!Paired().Any(d => d.Address == address))
                return new(false, "未找到已配对设备", 1168);
        }
        catch (Win32Exception e) { return new(false, e.Message, e.NativeErrorCode); }

        // WSADATA occupies 408 bytes on x64, 400 on x86. We only need startup status.
        var result = WSAStartup(0x0202, new byte[512]);
        if (result != 0) return Failure(result);
        try { return Lookup(address); }
        finally { WSACleanup(); }
    }

    private static string FormatAddress(ulong address)
    {
        var endpoint = new BluetoothEndpoint { Family = AddressFamilyBluetooth, Address = address };
        var length = 40; // AF_BTH requires 40 characters even for a 19-character address.
        var buffer = new StringBuilder(length);
        if (WSAAddressToStringW(ref endpoint, Marshal.SizeOf<BluetoothEndpoint>(), 0, buffer, ref length) != 0)
            throw new Win32Exception(Marshal.GetLastPInvokeError());
        return buffer.ToString();
    }

    // A single service lookup on the selected address. L2CAP covers classic
    // profiles without opening an audio/data channel or reading phone content.
    private static ProbeResult Lookup(ulong address)
    {
        var serviceId = Marshal.AllocHGlobal(Marshal.SizeOf<Guid>());
        try
        {
            Marshal.StructureToPtr(L2Cap, serviceId, false);
            var query = new QuerySet
            {
                Size = Marshal.SizeOf<QuerySet>(),
                Namespace = NamespaceBluetooth,
                Context = FormatAddress(address),
                ServiceClassId = serviceId
            };
            if (WSALookupServiceBeginW(ref query, FlushCache | ReturnAddress, out var lookup) != 0)
                return Failure(Marshal.GetLastPInvokeError());
            try
            {
                // A lookup handle alone does not establish that any record was returned.
                var buffer = new byte[4096];
                while (true)
                {
                    var size = buffer.Length;
                    BitConverter.TryWriteBytes(buffer, query.Size);
                    if (WSALookupServiceNextW(lookup, ReturnAddress, ref size, buffer) == 0)
                        return new(true, "收到 SDP 服务响应", 0);
                    var error = Marshal.GetLastPInvokeError();
                    if (error != 10014 || size <= buffer.Length || size > 65536)
                        return Failure(error);
                    buffer = new byte[size];
                }
            }
            finally { WSALookupServiceEnd(lookup); }
        }
        catch (Win32Exception e) { return Failure(e.NativeErrorCode); }
        finally { Marshal.FreeHGlobal(serviceId); }
    }

    private static ProbeResult Failure(int code) => new(false, code switch
    {
        10013 => "蓝牙访问被拒绝",
        10036 => "上次查询尚未结束",
        10047 or 10050 or 10091 => "蓝牙适配器不可用",
        10060 => "蓝牙查询超时",
        10051 or 10061 or 10064 or 10065 => "未收到设备响应",
        10102 or 10108 or 10110 or 11001 or 11004 => "未找到 SDP 服务记录",
        _ => $"蓝牙查询失败（{code}）"
    }, code);

    // Layouts from bluetoothapis.h, ws2bth.h and WinSock2.h. Only SOCKADDR_BTH is packed.
    [StructLayout(LayoutKind.Sequential)]
    private struct SearchParams
    {
        public int Size, ReturnAuthenticated, ReturnRemembered, ReturnUnknown, ReturnConnected, IssueInquiry;
        public byte TimeoutMultiplier;
        public nint Radio;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DeviceInfo
    {
        public int Size;
        public ulong Address;
        public uint ClassOfDevice;
        public int Connected, Remembered, Authenticated;
        public SystemTime LastSeen, LastUsed;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 248)]
        public string? Name;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SystemTime
    {
        public ushort Year, Month, DayOfWeek, Day, Hour, Minute, Second, Milliseconds;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct BluetoothEndpoint
    {
        public ushort Family;
        public ulong Address;
        public Guid ServiceClassId;
        public uint Port;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct QuerySet
    {
        public int Size;
        public nint InstanceName, ServiceClassId, Version, Comment;
        public int Namespace;
        public nint ProviderId;
        public string? Context;
        public int NumberOfProtocols;
        public nint Protocols, QueryString;
        public int NumberOfAddresses;
        public nint Addresses;
        public int OutputFlags;
        public nint Blob;
    }

    [DllImport("bthprops.cpl", SetLastError = true)]
    private static extern nint BluetoothFindFirstDevice(ref SearchParams search, ref DeviceInfo device);

    [DllImport("bthprops.cpl", SetLastError = true)]
    private static extern bool BluetoothFindNextDevice(nint handle, ref DeviceInfo device);

    [DllImport("bthprops.cpl")]
    private static extern bool BluetoothFindDeviceClose(nint handle);

    [DllImport("ws2_32.dll")]
    private static extern int WSAStartup(ushort version, [Out] byte[] data);

    [DllImport("ws2_32.dll")]
    private static extern int WSACleanup();

    [DllImport("ws2_32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern int WSAAddressToStringW(ref BluetoothEndpoint address, int length,
        nint protocolInfo, StringBuilder buffer, ref int characters);

    [DllImport("ws2_32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern int WSALookupServiceBeginW([In] ref QuerySet query, int flags, out nint handle);

    [DllImport("ws2_32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern int WSALookupServiceNextW(nint handle, int flags, ref int size, [In, Out] byte[] buffer);

    [DllImport("ws2_32.dll")]
    private static extern int WSALookupServiceEnd(nint handle);
}

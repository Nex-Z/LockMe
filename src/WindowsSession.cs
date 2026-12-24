using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;

namespace LockMe;

// All calls and notifications run on the window's dispatcher.
internal sealed class WindowsSession : IWindowsSession, IDisposable
{
    private const int WmWtsSessionChange = 0x02b1, WmPowerBroadcast = 0x0218, WmDestroy = 0x0002;
    private const int PbtPowerSettingChange = 0x8013;
    private const uint DeviceNotifyWindowHandle = 0;
    private static readonly Guid SessionDisplayStatus = new("2B84C20E-AD23-4DDF-93DB-05FFBD7EFCA5");
    private const int WtsSessionLock = 7, WtsSessionUnlock = 8;
    private const int WtsClientProtocolType = 16, WtsSessionInfoEx = 25;
    private const int SmRemoteSession = 0x1000, SmRemoteControl = 0x2001;
    private const uint NotifyForThisSession = 0, EsDisplayRequired = 2;
    private readonly uint _sessionId;
    private readonly nint _handle;
    private readonly HwndSource? _source;
    private bool _registered, _disposed;
    private nint _displayNotification;

    public event Action<bool>? LockChanged;
    public event Action? Interrupted;
    internal event Action<bool>? DisplayChanged;
    internal Func<bool>? BeginUnlock { get; set; }
    bool? IWindowsSession.DisplayOn => DisplayOn;
    public bool RequestUnlock() => LocalConsole && ReadLock() == true && BeginUnlock?.Invoke() == true;

    internal enum MonitorState { Unknown = -1, Off = 0, On = 1, Dimmed = 2 }
    internal MonitorState DisplayState { get; private set; } = MonitorState.Unknown;
    internal bool DisplayMonitoring => !_disposed && _displayNotification != 0 && _source is { IsDisposed: false };
    internal bool? DisplayOn => !DisplayMonitoring || DisplayState == MonitorState.Unknown
        ? null : DisplayState != MonitorState.Off;

    internal WindowsSession(Window owner)
    {
        _handle = new WindowInteropHelper(owner).Handle;
        if (_handle == 0 || !ProcessIdToSessionId((uint)Environment.ProcessId, out _sessionId)
            || _sessionId is 0 or uint.MaxValue) return;
        _source = HwndSource.FromHwnd(_handle);
        if (_source is null) return;
        _source.AddHook(WindowMessage);
        try { _registered = WTSRegisterSessionNotification(_handle, NotifyForThisSession); }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException)
        {
            // Keep simulation available even if the session API is missing.
            _registered = false;
        }
        try
        {
            _displayNotification = RegisterPowerSettingNotification(_handle, in SessionDisplayStatus, DeviceNotifyWindowHandle);
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException)
        {
            // Session lock events remain usable without screen notifications.
            _displayNotification = 0;
        }
    }

    public bool Available => _registered && _source is { IsDisposed: false };

    private bool LocalConsole => Available && WTSGetActiveConsoleSessionId() == _sessionId
        && GetSystemMetrics(SmRemoteSession) == 0 && GetSystemMetrics(SmRemoteControl) == 0
        && Query(WtsClientProtocolType, out ushort protocol) && protocol == 0;

    public bool Local => LocalConsole && ReadLock().HasValue;
    public bool Locked => !Available || ReadLock() != false;

    public double? IdleSeconds
    {
        get
        {
            var input = new LastInput { Size = (uint)Marshal.SizeOf<LastInput>() };
            if (!Available || !GetLastInputInfo(ref input)) return null;
            // Both values wrap at 2^32 ms. Reject an ambiguous or future input tick.
            uint elapsed = unchecked(GetTickCount() - input.Time);
            return elapsed <= int.MaxValue ? elapsed / 1000d : null;
        }
    }

    // Recheck immediately before acting, including the actual lock flag. An
    // unknown state must authorize neither locking nor a display request.
    public bool RequestLock() => LocalConsole && ReadLock() == false
        && IdleSeconds >= LockCoordinator.RequiredIdleSeconds && LockWorkStation();

    // One display idle timer reset. Never request continuous execution.
    public bool RequestDisplay() => LocalConsole && ReadLock() == true
        && SetThreadExecutionState(EsDisplayRequired) != 0;

    private bool? ReadLock()
    {
        if (!Query(WtsSessionInfoEx, out SessionHeader info) || info.Level != 1
            || info.SessionId != _sessionId || info.State != 0 /* WTSActive */) return null;
        return info.Flags switch { 0 => true, 1 => false, _ => null };
    }

    private bool Query<T>(int kind, out T value) where T : unmanaged
    {
        value = default;
        if (!WTSQuerySessionInformationW(0, _sessionId, kind, out var data, out var bytes)
            || data == 0) return false;
        try
        {
            if (bytes < Marshal.SizeOf<T>()) return false;
            value = Marshal.PtrToStructure<T>(data);
            return true;
        }
        finally { WTSFreeMemory(data); }
    }

    private void ReadDisplay(nint data)
    {
        if (_disposed || data == 0) return;
        var header = Marshal.PtrToStructure<PowerSettingHeader>(data);
        if (header.Setting != SessionDisplayStatus) return;
        int value = header.DataLength == sizeof(uint)
            ? Marshal.ReadInt32(data, Marshal.SizeOf<PowerSettingHeader>()) : -1;
        var previous = DisplayOn;
        DisplayState = value is >= 0 and <= 2 ? (MonitorState)value : MonitorState.Unknown;
        // The initial report is a baseline. Dimming an already lit screen
        // and returning to full brightness do not constitute a wake event.
        if (previous is bool wasOn && DisplayOn is bool nowOn && wasOn != nowOn)
            DisplayChanged?.Invoke(nowOn);
    }

    private nint WindowMessage(nint hwnd, int message, nint command, nint session, ref bool handled)
    {
        if (message == WmDestroy) Dispose();
        else if (message == WmPowerBroadcast && command == PbtPowerSettingChange)
            ReadDisplay(session); // lParam is a POWERBROADCAST_SETTING pointer here.
        else if (message == WmPowerBroadcast && command is 4 or 6 or 7 or 18)
        {
            DisplayState = MonitorState.Unknown;
            Interrupted?.Invoke(); // suspend, critical resume, user resume, automatic resume
        }
        else if (message == WmWtsSessionChange && _registered && session == _sessionId)
        {
            if (command is WtsSessionLock or WtsSessionUnlock)
            {
                bool locked = command == WtsSessionLock;
                if (LocalConsole && ReadLock() == locked) LockChanged?.Invoke(locked);
                else Interrupted?.Invoke();
            }
            // Console/remote attach or detach, logon/off, remote control, termination.
            else if (command is 1 or 2 or 3 or 4 or 5 or 6 or 9 or 11)
            {
                DisplayState = MonitorState.Unknown;
                Interrupted?.Invoke();
            }
        }
        return 0;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        DisplayState = MonitorState.Unknown;
        if (_displayNotification != 0)
        {
            UnregisterPowerSettingNotification(_displayNotification);
            _displayNotification = 0;
        }
        if (_registered)
        {
            _registered = false;
            WTSUnRegisterSessionNotification(_handle);
        }
        if (_source is { IsDisposed: false }) _source.RemoveHook(WindowMessage);
    }

    // POWERBROADCAST_SETTING has a variable-length payload after this header.
    [StructLayout(LayoutKind.Sequential)]
    private struct PowerSettingHeader
    {
        public Guid Setting;
        public uint DataLength;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct LastInput
    {
        public uint Size, Time;
    }

    // Only the WTSINFOEXW prefix. Data is an 8-byte aligned union because
    // WTSINFOEX_LEVEL1_W contains LARGE_INTEGER fields. No strings are copied.
    [StructLayout(LayoutKind.Explicit)]
    private struct SessionHeader
    {
        [FieldOffset(0)] public uint Level;
        [FieldOffset(8)] public uint SessionId;
        [FieldOffset(12)] public int State;
        [FieldOffset(16)] public int Flags;
    }

    [DllImport("kernel32.dll")]
    private static extern bool ProcessIdToSessionId(uint processId, out uint sessionId);

    [DllImport("kernel32.dll")]
    private static extern uint WTSGetActiveConsoleSessionId();

    [DllImport("kernel32.dll")]
    private static extern uint GetTickCount();

    [DllImport("kernel32.dll")]
    private static extern uint SetThreadExecutionState(uint flags);

    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int index);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern nint RegisterPowerSettingNotification(nint recipient, in Guid setting, uint flags);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool UnregisterPowerSettingNotification(nint notification);

    [DllImport("user32.dll")]
    private static extern bool GetLastInputInfo(ref LastInput input);

    [DllImport("user32.dll")]
    private static extern bool LockWorkStation();

    [DllImport("wtsapi32.dll")]
    private static extern bool WTSRegisterSessionNotification(nint hwnd, uint flags);

    [DllImport("wtsapi32.dll")]
    private static extern bool WTSUnRegisterSessionNotification(nint hwnd);

    [DllImport("wtsapi32.dll", ExactSpelling = true)]
    private static extern bool WTSQuerySessionInformationW(nint server, uint sessionId, int infoClass,
                                                         out nint data, out uint bytes);

    [DllImport("wtsapi32.dll")]
    private static extern void WTSFreeMemory(nint data);
}

using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using Microsoft.Win32;

namespace LockMe;

internal enum WindowsAccountKind { Unknown, Local, Microsoft, Organization }

// Informational only. Account type and device settings cannot authenticate a
// user, determine if an online account has a password or authorize any action.
internal sealed record AccountCompatibility(WindowsAccountKind Kind, bool? HelloOnlyHint)
{
    public bool CanTryPassword => Kind == WindowsAccountKind.Local ||
        Kind == WindowsAccountKind.Microsoft && HelloOnlyHint == false;
    public string Name => Kind switch
    {
        WindowsAccountKind.Microsoft => "个人微软账户",
        WindowsAccountKind.Local => "本地账户",
        WindowsAccountKind.Organization => "组织账户",
        _ => "账户类型未知"
    };

    public string Detail => Kind switch
    {
        WindowsAccountKind.Microsoft when HelloOnlyHint == true => "本机可能仅允许 Windows Hello 登录",
        WindowsAccountKind.Microsoft when HelloOnlyHint == false => "未检测到仅限 Hello 的标记，密码登录未验证",
        WindowsAccountKind.Microsoft => "无法确认本机是否仅允许 Windows Hello 登录",
        WindowsAccountKind.Organization => "登录方式由组织策略决定",
        WindowsAccountKind.Local => "尚未验证此账户的登录方式",
        _ => "未能确认当前会话的账户类型"
    };
    public string Summary => $"{Name} · {Detail}";

    public static AccountCompatibility Read()
    {
        WindowsAccountKind kind = WindowsAccountKind.Unknown;
        try
        {
            kind = ReadSessionKind();
            return new(kind, kind == WindowsAccountKind.Microsoft ? ReadHelloOnlyHint() : null);
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException or
            UnauthorizedAccessException or SecurityException or IOException or InvalidOperationException)
        {
            return new(kind, null);
        }
    }

    private static WindowsAccountKind ReadSessionKind()
    {
        // Read the interactive session, not a potentially different Run As
        // identity. Never send the username to a server or copy it into .NET.
        const uint currentSession = uint.MaxValue;
        const int wtsDomainName = 7, wtsUserName = 5;
        if (!WTSQuerySessionInformationW(0, currentSession, wtsDomainName, out var domain, out _) || domain == 0)
            return WindowsAccountKind.Unknown;
        string? authority;
        try { authority = Marshal.PtrToStringUni(domain); }
        finally { WTSFreeMemory(domain); }

        if (string.IsNullOrWhiteSpace(authority)) return WindowsAccountKind.Unknown;
        if (!authority.Equals(Environment.MachineName, StringComparison.OrdinalIgnoreCase))
        {
            if (authority.Equals("MicrosoftAccount", StringComparison.OrdinalIgnoreCase))
                return WindowsAccountKind.Microsoft;
            if (authority.Equals("AzureAD", StringComparison.OrdinalIgnoreCase))
                return WindowsAccountKind.Organization;

            // An unfamiliar authority is not necessarily a domain account.
            const int netSetupDomainName = 3;
            if (NetGetJoinInformation(0, out var joined, out var status) != 0 || joined == 0)
                return WindowsAccountKind.Unknown;
            try
            {
                return status == netSetupDomainName &&
                    authority.Equals(Marshal.PtrToStringUni(joined), StringComparison.OrdinalIgnoreCase)
                    ? WindowsAccountKind.Organization : WindowsAccountKind.Unknown;
            }
            finally { NetApiBufferFree(joined); }
        }

        if (!WTSQuerySessionInformationW(0, currentSession, wtsUserName, out var name, out _) || name == 0)
            return WindowsAccountKind.Unknown;
        try
        {
            if (Marshal.ReadInt16(name) == 0 || NetUserGetInfo(0, name, 24, out var info) != 0 || info == 0)
                return WindowsAccountKind.Unknown;
            try
            {
                // USER_INFO_24 prefix only: BOOL, DWORD, LPWSTR. The internet
                // principal and SID fields are never accessed.
                if (Marshal.ReadInt32(info) == 0) return WindowsAccountKind.Local;
                var provider = Marshal.PtrToStringUni(Marshal.ReadIntPtr(info, 8));
                return string.Equals(provider, "MicrosoftAccount", StringComparison.OrdinalIgnoreCase)
                    ? WindowsAccountKind.Microsoft : WindowsAccountKind.Unknown;
            }
            finally { NetApiBufferFree(info); }
        }
        finally { WTSFreeMemory(name); }
    }

    // This setting is an implementation detail, not a supported policy API.
    // Treat absent, inaccessible or unfamiliar values as indeterminate.
    private static bool? ReadHelloOnlyHint()
    {
        const string path = @"SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device";
        using var key = Registry.LocalMachine.OpenSubKey(path, writable: false);
        return key?.GetValue("DevicePasswordLessBuildVersion") switch { 2 => true, 0 => false, _ => null };
    }

    [DllImport("wtsapi32.dll", ExactSpelling = true)]
    private static extern bool WTSQuerySessionInformationW(nint server, uint sessionId, int infoClass,
        out nint data, out uint bytes);
    [DllImport("wtsapi32.dll")]
    private static extern void WTSFreeMemory(nint data);
    [DllImport("netapi32.dll", ExactSpelling = true)]
    private static extern uint NetGetJoinInformation(nint server, out nint name, out int status);
    [DllImport("netapi32.dll", ExactSpelling = true)]
    private static extern uint NetUserGetInfo(nint server, nint username, uint level, out nint data);
    [DllImport("netapi32.dll", ExactSpelling = true)]
    private static extern uint NetApiBufferFree(nint data);
}

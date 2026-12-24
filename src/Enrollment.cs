using Microsoft.Win32;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text.Json;
using System.Windows;

namespace LockMe;

internal sealed record ApprovalInfo(string Owner, string DeviceId, int Account, int State, bool Boot, int LastKind, int LastResult)
{
    internal bool Matches(string owner, ulong key, AccountCompatibility account) =>
        Owner == owner && DeviceId == DesktopSettings.Id(key) && account.CanTryPassword &&
        Account == (int)account.Kind && State == 1;

    internal string Status => State switch
    {
        2 => "上次验证未收到结果，已暂停",
        3 => "Windows 拒绝了验证，已暂停",
        1 when LastResult == 1 => LastKind == 1 ? "上次开机验证成功" : "上次自动解锁验证成功",
        1 => "已授权，等待首次验证",
        _ => "授权不可用"
    };
}

// Only the elevated, user-visible enrollment window accepts a new password.
// Never read the protected password from the desktop, even with elevation.
// Windows supplies the identity and the native provider consumes it locally.
internal static class Enrollment
{
    private const string Path08 = @"SOFTWARE\LockMe.Approval.08";
    private static ProviderPackage Package => SignInComponent.Persistent;
    internal sealed record Request(string[] Ids, Policy Rules, string Owner);

    internal static string UserSid()
    {
        using var user = WindowsIdentity.GetCurrent();
        return user.User?.Value ?? throw new UnauthorizedAccessException();
    }

    private static bool Admin()
    {
        using var user = WindowsIdentity.GetCurrent();
        return Environment.Is64BitProcess && !user.IsSystem &&
            new WindowsPrincipal(user).IsInRole(WindowsBuiltInRole.Administrator);
    }

    internal static ApprovalInfo? Read()
    {
        try
        {
            using var info = Registry.LocalMachine.OpenSubKey(Path08);
            if (info == null) return null;
            return new(info.GetValue("Owner") as string ?? "", info.GetValue("Device") as string ?? "",
                info.GetValue("Account") as int? ?? 0, info.GetValue("State") as int? ?? 0,
                info.GetValue("Boot") is 1, info.GetValue("LastKind") as int? ?? 0,
                info.GetValue("LastResult") as int? ?? 0);
        }
        catch (Exception e) when (e is UnauthorizedAccessException or SecurityException or IOException)
        { return new("", "", 0, 0, false, 0, 0); }
    }

    internal static bool Available(ulong key, AccountCompatibility account) =>
        Read()?.Matches(UserSid(), key, account) == true && Package.Installed;

    internal static SecureString? Ticket(ulong key, AccountCompatibility account)
    {
        if (!Available(key, account)) return null;
        using var info = Registry.LocalMachine.OpenSubKey(Path08);
        if (info?.GetValue("Id") is not byte[] { Length: 16 } id ||
            info.GetValue("Ticket") is not byte[] { Length: > 0 and <= 4096 } sealedTicket) return null;
        return OpenTicket(sealedTicket, id);
    }

    internal static SecureString OpenTicket(byte[] sealedTicket, byte[] id)
    {
        var ticket = ProtectedData.Unprotect(sealedTicket, id, DataProtectionScope.CurrentUser);
        try
        {
            if (ticket.Length != 32) throw new CryptographicException();
            var result = new SecureString();
            foreach (var b in ticket) result.AppendChar((char)(0x100 + b));
            result.MakeReadOnly();
            return result;
        }
        finally { CryptographicOperations.ZeroMemory(ticket); }
    }

    internal static (byte[] Protected, byte[] Ticket) Protect(SecureString input, byte[] id)
    {
        if (input.Length is < 1 or > 80 || id.Length != 16) throw new ArgumentException();
        byte[] data = new byte[32 + (input.Length + 1) * 2];
        byte[] random = RandomNumberGenerator.GetBytes(32);
        nint clear = 0;
        try
        {
            random.CopyTo(data, 0);
            clear = Marshal.SecureStringToGlobalAllocUnicode(input);
            Marshal.Copy(clear, data, 32, input.Length * 2);
            return (ProtectedData.Protect(data, id, DataProtectionScope.LocalMachine),
                ProtectedData.Protect(random, id, DataProtectionScope.CurrentUser));
        }
        finally
        {
            if (clear != 0) Marshal.ZeroFreeGlobalAllocUnicode(clear);
            CryptographicOperations.ZeroMemory(random);
            CryptographicOperations.ZeroMemory(data);
        }
    }

    internal static RegistrySecurity Access(SecurityIdentifier? reader)
    {
        var policy = new RegistrySecurity();
        policy.SetOwner(new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null));
        policy.SetAccessRuleProtection(true, false);
        foreach (var type in new[] { WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid })
            policy.AddAccessRule(new RegistryAccessRule(new SecurityIdentifier(type, null),
                RegistryRights.FullControl, AccessControlType.Allow));
        if (reader != null)
            policy.AddAccessRule(new RegistryAccessRule(reader, RegistryRights.ReadKey, AccessControlType.Allow));
        return policy;
    }

    internal static bool MatchesAccess(RegistrySecurity expected, RegistrySecurity actual)
    {
        static IEnumerable<(string, RegistryRights, AccessControlType, InheritanceFlags, PropagationFlags)>
            Grants(RegistrySecurity policy) => policy.GetAccessRules(true, true, typeof(SecurityIdentifier))
                .Cast<RegistryAccessRule>().Select(rule => (rule.IdentityReference.Value, rule.RegistryRights,
                    rule.AccessControlType, rule.InheritanceFlags, rule.PropagationFlags)).Order();
        return actual.AreAccessRulesProtected &&
            actual.GetOwner(typeof(SecurityIdentifier)) is SecurityIdentifier owner &&
            (owner.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) ||
             owner.IsWellKnown(WellKnownSidType.LocalSystemSid)) && Grants(expected).SequenceEqual(Grants(actual));
    }

    private static RegistryKey Create(RegistryKey parent, string name, SecurityIdentifier? reader)
    {
        using (var previous = parent.OpenSubKey(name))
            if (previous != null) throw new IOException("Already configured");
        var policy = Access(reader);
        var key = parent.CreateSubKey(name, RegistryKeyPermissionCheck.ReadWriteSubTree, RegistryOptions.None, policy)
            ?? throw new UnauthorizedAccessException();
        try
        {
            if (!MatchesAccess(policy, key.GetAccessControl(AccessControlSections.Access | AccessControlSections.Owner)))
                throw new UnauthorizedAccessException();
            return key;
        }
        catch
        {
            using (key)
            {
                if (key.SubKeyCount == 0 && key.ValueCount == 0)
                    parent.DeleteSubKey(name, false);
            }
            throw;
        }
    }

    internal static Request ReadRequest(string nonce)
    {
        if (!Guid.TryParseExact(nonce, "N", out var guid) || nonce != guid.ToString("N"))
            throw new InvalidDataException();
        using var map = MemoryMappedFile.OpenExisting(@"Local\LockMe.Boot.Setup." + nonce, MemoryMappedFileRights.Read);
        using var data = map.CreateViewAccessor(0, 4096, MemoryMappedFileAccess.Read);
        int length = data.ReadInt32(0);
        if (length is < 1 or > 4092) throw new InvalidDataException();
        var bytes = new byte[length];
        if (data.ReadArray(4, bytes, 0, length) != length) throw new InvalidDataException();
        var input = JsonSerializer.Deserialize<Request>(bytes) ?? throw new InvalidDataException();
        if (input.Owner != UserSid() || input.Ids is not { Length: >= 1 and <= 8 } ||
            input.Rules is not { Threshold: >= -95 and <= -40, WeakThreshold: >= -100 and <= -50, Hits: >= 1 and <= 5,
                LeaveSeconds: >= 5 and <= 60, WindowSeconds: >= 6 and <= 30, UnlockSeconds: >= 0 and <= 5 } ||
            input.Rules.Threshold < input.Rules.WeakThreshold + 5) throw new InvalidDataException();
        return input;
    }

    private static Device? DeviceFor(Request request)
    {
        var endpoints = Task.Run(RadioMonitor.PairedAsync);
        var classic = Task.Run(ClassicBluetooth.Paired);
        Task.WaitAll([endpoints, classic], TimeSpan.FromSeconds(12));
        if (!endpoints.IsCompletedSuccessfully || !classic.IsCompletedSuccessfully) return null;
        return Device.Merge(endpoints.Result, classic.Result).SingleOrDefault(device =>
            BootTarget.Ids(device).Order().SequenceEqual(request.Ids.Order()));
    }

    internal static int Setup(string nonce)
    {
        try
        {
            if (!Admin() || !Package.Bundled || Read() != null) return 5;
            var input = ReadRequest(nonce);
            var device = DeviceFor(input);
            if (device == null) return 21;
            var settings = DesktopSettings.Load(Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LockMe", "settings.json"), out bool error);
            var options = settings.For(device.Key);
            var account = AccountCompatibility.Read();
            if (error || !account.CanTryPassword || settings.SelectedId != DesktopSettings.Id(device.Key) ||
                !options.NeedsAuthorization) return 22;
            var dialog = new ConsentWindow(device.Name, options.Mode, account, true,
                BootService.Bundled && BootService.Read().Installed == false, input.Rules)
            {
                WindowStartupLocation = WindowStartupLocation.CenterScreen, ShowInTaskbar = true
            };
            var handle = new System.Windows.Interop.WindowInteropHelper(dialog);
            handle.EnsureHandle();
            using var windows = new WindowsSession(dialog);
            bool changed = false;
            windows.Interrupted += () => changed = true;
            windows.LockChanged += _ => changed = true;
            try
            {
                if (!windows.Local || windows.Locked) return 22;
                if (dialog.ShowDialog() != true) return 1223;
                if (changed || AccountCompatibility.Read() != account || Read() != null) return 22;
                using var inputSecret = dialog.Authorization.SecurePassword;
                return Register(device, input.Rules, account, inputSecret, dialog.SignInAtBoot.IsChecked == true);
            }
            finally { dialog.Authorization.Clear(); }
        }
        catch (Exception) { return 23; }
    }

    private static int Register(Device device, Policy rules, AccountCompatibility account, SecureString input, bool boot)
    {
        bool configured = false, created = false, installed = false, service = false;
        var id = RandomNumberGenerator.GetBytes(16);
        try
        {
            var owner = new SecurityIdentifier(UserSid());
            var protectedData = Protect(input, id);
            using var key = Create(Registry.LocalMachine, Path08, owner);
            created = true;
            key.SetValue("Owner", owner.Value);
            key.SetValue("Device", DesktopSettings.Id(device.Key));
            key.SetValue("Account", (int)account.Kind);
            key.SetValue("Boot", boot ? 1 : 0);
            key.SetValue("Id", id, RegistryValueKind.Binary);
            key.SetValue("Ticket", protectedData.Ticket, RegistryValueKind.Binary);
            using (var vault = Create(key, "Private", null))
                vault.SetValue("Protected", protectedData.Protected, RegistryValueKind.Binary);
            if (!Package.Installed)
            {
                if (Package.Configure(false) != 0) return 24;
                installed = true;
            }
            if (boot)
            {
                if (BootService.Read().Installed != false || BootService.ManageAsync(false, device, rules,
                    Convert.ToHexString(id)).GetAwaiter().GetResult() != null || BootService.Read().Installed != true)
                    return 25;
                service = true;
            }
            key.SetValue("State", 1);
            key.Flush();
            configured = true;
            return 0;
        }
        finally
        {
            if (!configured)
            {
                if (created) Erase();
                if (service) BootService.ManageAsync(true, null, rules).GetAwaiter().GetResult();
                if (installed) Package.Configure(true);
            }
        }
    }

    private static void Erase()
    {
        using (var key = Registry.LocalMachine.OpenSubKey(Path08, writable: true))
        {
            if (key == null) return;
            key.SetValue("State", 0);
            key.DeleteValue("Ticket", false);
            key.DeleteSubKey("Private", false);
        }
        Registry.LocalMachine.DeleteSubKey(Path08, false);
    }

    internal static int Revoke()
    {
        try
        {
            if (!Admin() || Read() is not { } approval || approval.Owner != UserSid()) return 5;
            if (MessageBox.Show("撤销此账户的长期授权、删除加密凭据并移除配套登录组件？原有 Windows 登录方式会保留。",
                "LockMe · 撤销长期授权", MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel)
                != MessageBoxResult.OK) return 1223;
            Erase();
            bool removed = !Package.Registered || Package.Configure(true) == 0;
            if (approval.Boot && BootService.Read().Installed == true)
                removed &= BootService.ManageAsync(true, null, new()).GetAwaiter().GetResult() == null;
            return removed ? 0 : 26;
        }
        catch (Exception) { return 23; }
    }

    internal static async Task<int> ManageAsync(Device? device, Policy rules, bool revoke)
    {
        try
        {
            using var request = revoke ? null : new BootTarget(device!, rules);
            using var setup = Process.Start(new ProcessStartInfo(Environment.ProcessPath!,
                revoke ? "--revoke" : "--enroll " + request!.Nonce)
            {
                Verb = "runas", UseShellExecute = true, WorkingDirectory = Environment.SystemDirectory
            });
            if (setup == null) return 23;
            await setup.WaitForExitAsync();
            return setup.ExitCode;
        }
        catch (Win32Exception e) when (e.NativeErrorCode == 1223) { return 1223; }
        catch (Exception) { return 23; }
    }
}

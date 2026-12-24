using Microsoft.Win32;
using System.ComponentModel;
using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;
using System.ServiceProcess;
using System.Text.Json;

namespace LockMe.Boot;

// The caller presents the UAC prompt. No choice of path, account, service or command
// is accepted from the caller. Newly installed services start on next boot only.
internal static class Setup
{
    private const string Account = @"NT AUTHORITY\LocalService";
    private const string Name = BootService.Name;
    private static readonly string Parent = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
    private static readonly string Folder = Path.Combine(Parent, Name);
    private static readonly string Target = Path.Combine(Folder, Name + ".exe");
    private static readonly string Command = $"\"{Target}\" --service";

    private static bool IsAdmin => new WindowsPrincipal(WindowsIdentity.GetCurrent())
        .IsInRole(WindowsBuiltInRole.Administrator);
    private static bool IsLink(string path) =>
        (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0;

    private static void RunSc(string action, params string[] args)
    {
        var info = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "sc.exe"))
        {
            WorkingDirectory = Environment.SystemDirectory,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        info.ArgumentList.Add(action);
        info.ArgumentList.Add(Name);
        foreach (var arg in args) info.ArgumentList.Add(arg);
        using var process = Process.Start(info) ?? throw new InvalidOperationException();
        process.WaitForExit();
        if (process.ExitCode != 0) throw new Win32Exception(process.ExitCode);
    }

    internal static DirectorySecurity FolderPolicy()
    {
        var policy = new DirectorySecurity();
        policy.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        void Add(WellKnownSidType type, FileSystemRights rights) => policy.AddAccessRule(
            new FileSystemAccessRule(new SecurityIdentifier(type, null), rights,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None, AccessControlType.Allow));
        Add(WellKnownSidType.LocalSystemSid, FileSystemRights.FullControl);
        Add(WellKnownSidType.BuiltinAdministratorsSid, FileSystemRights.FullControl);
        Add(WellKnownSidType.BuiltinUsersSid, FileSystemRights.ReadAndExecute);
        Add(WellKnownSidType.LocalServiceSid, FileSystemRights.ReadAndExecute);
        return policy;
    }

    internal static RegistrySecurity StatusPolicy(SecurityIdentifier sid, SecurityIdentifier? owner = null,
        bool binding = false)
    {
        var policy = new RegistrySecurity();
        policy.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        void Add(WellKnownSidType type, RegistryRights rights) => policy.AddAccessRule(
            new RegistryAccessRule(new SecurityIdentifier(type, null), rights, AccessControlType.Allow));
        Add(WellKnownSidType.LocalSystemSid, RegistryRights.FullControl);
        Add(WellKnownSidType.BuiltinAdministratorsSid, RegistryRights.FullControl);
        if (!binding)
        {
            var reader = owner ?? new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null);
            policy.AddAccessRule(new RegistryAccessRule(reader, RegistryRights.ReadKey, AccessControlType.Allow));
        }
        policy.AddAccessRule(new RegistryAccessRule(sid,
            binding ? RegistryRights.QueryValues : RegistryRights.SetValue, AccessControlType.Allow));
        return policy;
    }

    internal static bool MatchesPolicy(RegistrySecurity expected, RegistrySecurity actual)
    {
        static IEnumerable<(string, RegistryRights, AccessControlType, InheritanceFlags, PropagationFlags)>
            Grants(RegistrySecurity policy) => policy.GetAccessRules(true, true, typeof(SecurityIdentifier))
                .Cast<RegistryAccessRule>().Select(r => (r.IdentityReference.Value, r.RegistryRights,
                    r.AccessControlType, r.InheritanceFlags, r.PropagationFlags)).Order();
        return actual.AreAccessRulesProtected && Grants(expected).SequenceEqual(Grants(actual));
    }

    // Only this service can create its per-boot signal key. The owner of
    // the volatile key must not grant other LocalService processes access.
    internal static RegistrySecurity RuntimePolicy(SecurityIdentifier sid, bool child)
    {
        var policy = new RegistrySecurity();
        policy.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        void Add(SecurityIdentifier identity, RegistryRights rights) =>
            policy.AddAccessRule(new RegistryAccessRule(identity, rights, AccessControlType.Allow));
        Add(new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null), RegistryRights.FullControl);
        Add(new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null), RegistryRights.FullControl);
        Add(sid, child ? RegistryRights.SetValue : RegistryRights.CreateSubKey | RegistryRights.QueryValues);
        if (child) Add(new SecurityIdentifier("S-1-3-4"), RegistryRights.ReadPermissions); // OWNER RIGHTS
        return policy;
    }

    private static void CreateStatusKey(SecurityIdentifier? owner, TargetConfig? config)
    {
        var sid = (SecurityIdentifier)new NTAccount("NT SERVICE", Name).Translate(typeof(SecurityIdentifier));
        using var service = Registry.LocalMachine.OpenSubKey(BootService.Key, writable: true)
            ?? throw new InvalidOperationException();
        void Create(string name, bool binding)
        {
            var policy = StatusPolicy(sid, owner, binding);
            using var key = service.CreateSubKey(name, RegistryKeyPermissionCheck.ReadWriteSubTree,
                RegistryOptions.None, policy) ?? throw new InvalidOperationException();
            // CreateSubKey may open an existing key. Verify the applied policy before writing.
            if (!MatchesPolicy(policy, key.GetAccessControl(AccessControlSections.Access)))
                throw new UnauthorizedAccessException();
            if (binding) key.SetValue("Binding", JsonSerializer.SerializeToUtf8Bytes(config), RegistryValueKind.Binary);
        }
        Create("Parameters", binding: false);
        if (config != null) Create("Target", binding: true);
        if (config?.Enrollment != null)
        {
            var policy = RuntimePolicy(sid, child: false);
            using var runtime = service.CreateSubKey("Runtime", RegistryKeyPermissionCheck.ReadWriteSubTree,
                RegistryOptions.None, policy) ?? throw new InvalidOperationException();
            if (!MatchesPolicy(policy, runtime.GetAccessControl(AccessControlSections.Access)))
                throw new UnauthorizedAccessException();
        }
    }

    internal static int Install(string? nonce = null)
    {
        if (!IsAdmin) return 5;
        SecurityIdentifier? owner = null;
        TargetConfig? config = null;
        if (nonce != null)
        {
            owner = WindowsIdentity.GetCurrent().User ?? throw new UnauthorizedAccessException();
            config = TargetConfig.Receive(nonce, owner);
        }
#pragma warning disable IL3000 // Empty Location is the intended check for a published single-file app.
        if (typeof(Setup).Assembly.Location.Length != 0) return 87;
#pragma warning restore IL3000
        if (Environment.ProcessPath is not { } source || IsLink(source) ||
            !Path.IsPathFullyQualified(Parent) || IsLink(Parent)) return 87;
        using (var existing = Registry.LocalMachine.OpenSubKey(BootService.Key))
            if (existing != null || Path.Exists(Folder)) return 183;

        new DirectoryInfo(Folder).Create(FolderPolicy());
        if (IsLink(Folder)) return 87;
        bool created = false, copied = false;
        try
        {
            using (var input = File.OpenRead(source))
            using (var output = File.Open(Target, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                copied = true;
                input.CopyTo(output);
                output.Flush(flushToDisk: true);
            }
            RunSc("create", "binPath=", Command, "type=", "own", "start=", "disabled",
                "obj=", Account, "DisplayName=", "LockMe 开机蓝牙检测");
            created = true;
            RunSc("sidtype", "restricted");
            RunSc("privs", "SeChangeNotifyPrivilege");
            RunSc("description", "开机限时检查蓝牙适配器与 BLE 广播，完成后自动停止。");
            CreateStatusKey(owner, config);
            RunSc("config", "start=", "auto");
            return 0;
        }
        catch
        {
            if (created) RunSc("delete");
            if (copied) File.Delete(Target);
            if (!Directory.EnumerateFileSystemEntries(Folder).Any()) Directory.Delete(Folder);
            throw;
        }
    }

    internal static bool OwnedService(string? command, string? account) =>
        string.Equals(command, Command, StringComparison.OrdinalIgnoreCase) &&
        string.Equals(account, Account, StringComparison.OrdinalIgnoreCase);

    internal static int Uninstall()
    {
        if (!IsAdmin) return 5;
        if (!Path.IsPathFullyQualified(Parent) || IsLink(Parent) ||
            (Path.Exists(Folder) && IsLink(Folder)) || (Path.Exists(Target) && IsLink(Target)) ||
            string.Equals(Environment.ProcessPath, Target, StringComparison.OrdinalIgnoreCase)) return 87;
        using (var service = Registry.LocalMachine.OpenSubKey(BootService.Key))
        {
            if (service is null) return Path.Exists(Folder) ? 183 : 0;
            if (!OwnedService(service.GetValue("ImagePath") as string,
                    service.GetValue("ObjectName") as string)) return 183;
        }
        using (var controller = new ServiceController(Name))
        {
            if (controller.Status == ServiceControllerStatus.Running) controller.Stop(stopDependentServices: false);
            controller.WaitForStatus(ServiceControllerStatus.Stopped, TimeSpan.FromSeconds(10));
        }
        RunSc("delete");
        if (Directory.Exists(Folder))
        {
            // SCM may report STOPPED just before the process releases its image.
            for (int attempt = 0; ; attempt++)
            {
                try { File.Delete(Target); break; }
                catch (Exception e) when (attempt < 20 && e is IOException or UnauthorizedAccessException)
                { Thread.Sleep(100); }
            }
            if (!Directory.EnumerateFileSystemEntries(Folder).Any()) Directory.Delete(Folder);
        }
        return 0;
    }
}

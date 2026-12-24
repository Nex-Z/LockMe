using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Security;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Windows;
using Microsoft.Win32;

namespace LockMe;

internal static class SignInComponent
{
    private static readonly ProviderPackage Temporary = new("{9684BB21-4EBE-4E7B-B41E-40FC37E86769}",
        "LockMe V0.6", "LockMe.SignIn.06", "LockMe.SignIn.dll");
    internal static readonly ProviderPackage Persistent = new("{AB70C413-E7D0-46F6-8898-95041B7F2641}",
        "LockMe V0.8", "LockMe.SignIn.08", "LockMe.Enrolled.dll");
    internal static bool Bundled => Temporary.Bundled;
    internal static bool Registered => Temporary.Registered;
    internal static bool Installed => Temporary.Installed;
    public static int Configure(bool remove) => Temporary.Configure(remove);
    public static bool Manage(Window owner) => Temporary.Manage(owner);
}

internal sealed class ProviderPackage(string id, string title, string folderName, string resource)
{
    private string Title => title;
    private string Class => @"SOFTWARE\Classes\CLSID\" + id;
    private string Inproc => Class + @"\InprocServer32";
    private string Provider => @"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers\" + id;
    private string Folder => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), folderName);
    private string Dll => Path.Combine(Folder, resource);
    private Stream Resource() => typeof(SignInComponent).Assembly.GetManifestResourceStream(resource)
        ?? throw new FileNotFoundException("登录组件未随此版本发布");
    internal bool Bundled => typeof(SignInComponent).Assembly.GetManifestResourceInfo(resource) != null;
    private bool Matches()
    {
        if (!File.Exists(Dll) || File.GetAttributes(Dll).HasFlag(FileAttributes.ReparsePoint)
            || File.GetAttributes(Folder).HasFlag(FileAttributes.ReparsePoint)) return false;
        using var embedded = Resource();
        using var existing = File.OpenRead(Dll);
        return existing.Length == embedded.Length && SHA256.HashData(existing).SequenceEqual(SHA256.HashData(embedded));
    }

    internal bool Registered
    {
        get
        {
            try
            {
                using var cp = Registry.LocalMachine.OpenSubKey(Provider);
                using var server = Registry.LocalMachine.OpenSubKey(Inproc);
                return cp?.GetValue("") as string == Title && server?.GetValue("") as string == Dll &&
                    server?.GetValue("ThreadingModel") as string == "Apartment";
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
            { return false; }
        }
    }

    internal bool Installed
    {
        get
        {
            try { return Registered && Matches(); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
            { return false; }
        }
    }

    public bool Manage(Window owner)
    {
        bool remove = Registered;
        string prompt = remove
            ? "将注销并移除 LockMe 的登录组件。Windows 原有登录方式会保留。"
            : "将以管理员权限向此电脑的 Windows 登录界面添加 LockMe 选项。组件为本地编译的实验版本，尚未签名。\n\n" +
              "安装前请确保能独立使用原有方式登录，建议先在测试环境验证。不会禁用系统登录方式，也不会启用开机自动登录。";
        if (MessageBox.Show(owner, prompt, remove ? "移除登录组件" : "安装实验性登录组件",
            MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel) != MessageBoxResult.OK) return false;
        try
        {
            using var setup = Process.Start(new ProcessStartInfo(Environment.ProcessPath!,
                remove ? "--remove-signin" : "--install-signin")
                { UseShellExecute = true, Verb = "runas", WorkingDirectory = Environment.SystemDirectory });
            if (setup == null) return false;
            setup.WaitForExit();
            if (setup.ExitCode == 0 && (remove ? !Registered : Installed)) return true;
            if (remove && setup.ExitCode == 4 && !Registered)
            {
                MessageBox.Show(owner, "已注销组件。文件正在使用或与内置版本不一致，已保留在安装目录。", "LockMe");
                return true;
            }
        }
        catch (Win32Exception e) when (e.NativeErrorCode == 1223) { return false; }
        catch (Exception e) when (e is Win32Exception or InvalidOperationException or IOException) { }
        MessageBox.Show(owner, "未完成组件更改。请检查管理员权限、组件是否被占用或系统应用控制策略。请继续使用 Windows 原有登录选项。",
            "LockMe", MessageBoxButton.OK, MessageBoxImage.Warning);
        return false;
    }

    // Only an explicit elevated setup invocation reaches these two operations.
    // No paths, binary names, CLSIDs or other user-controlled data as arguments.
    public int Configure(bool remove)
    {
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            if (!new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator)
                || !Environment.Is64BitProcess || !Bundled) return 1;
            if (remove)
            {
                if (!Registered) return 2;
                Unregister();
                try
                {
                    if (File.Exists(Dll) && !Matches()) return 4;
                    if (File.Exists(Dll)) File.Delete(Dll);
                }
                catch (IOException) { return 4; }
                return 0;
            }
            if (Installed) return 0;
            using (var cls = Registry.LocalMachine.OpenSubKey(Class))
            using (var cp = Registry.LocalMachine.OpenSubKey(Provider))
                if (cls != null || cp != null) return 2;
            var dir = new DirectoryInfo(Folder);
            if (!dir.Exists)
            {
                var security = new DirectorySecurity();
                security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)");
                dir.Create(security);
                dir.Refresh();
            }
            if (dir.Attributes.HasFlag(FileAttributes.ReparsePoint)) return 2;
            // Program Files normally inherits an administrators-owned directory.
            var access = dir.GetAccessControl();
            if (access.GetOwner(typeof(SecurityIdentifier)) is not SecurityIdentifier owner ||
                (!owner.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) &&
                 !owner.IsWellKnown(WellKnownSidType.LocalSystemSid))) return 2;
            foreach (System.Security.AccessControl.FileSystemAccessRule rule in
                access.GetAccessRules(true, true, typeof(SecurityIdentifier)))
            {
                if (rule.AccessControlType != System.Security.AccessControl.AccessControlType.Allow ||
                    (rule.PropagationFlags & System.Security.AccessControl.PropagationFlags.InheritOnly) != 0) continue;
                var sid = (SecurityIdentifier)rule.IdentityReference;
                if (sid.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) || sid.IsWellKnown(WellKnownSidType.LocalSystemSid)
                    || sid.Value == "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464") continue;
                if (((int)rule.FileSystemRights & 0xd0156) != 0) return 2;
            }
            if (!File.Exists(Dll))
            {
                using var embedded = Resource();
                using var file = File.Open(Dll, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                embedded.CopyTo(file);
            }
            if (!Matches()) return 2;
            try
            {
                using (var cls = Registry.LocalMachine.CreateSubKey(Class)) cls.SetValue("", Title);
                using (var server = Registry.LocalMachine.CreateSubKey(Inproc))
                {
                    server.SetValue("", Dll);
                    server.SetValue("ThreadingModel", "Apartment");
                }
                using (var cp = Registry.LocalMachine.CreateSubKey(Provider)) cp.SetValue("", Title);
                if (Installed) return 0;
            }
            catch { Unregister(); throw; }
            Unregister();
            return 3;
        }
        catch { return 1; }
    }

    private void Unregister()
    {
        Registry.LocalMachine.DeleteSubKey(Provider, false);
        Registry.LocalMachine.DeleteSubKey(Inproc, false);
        Registry.LocalMachine.DeleteSubKey(Class, false);
    }
}

using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.MemoryMappedFiles;
using System.Reflection;
using System.Security;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text.Json;
using Microsoft.Win32;

namespace LockMe;

internal sealed record BootReport(string State, DateTimeOffset Utc, long ElapsedMs, int Attempts,
    int Packets, long? FirstPacketMs, int? TargetPackets = null, bool? TargetNear = null,
    int? TargetThreshold = null, long? TargetNearMs = null, string? Delivery = null)
{
    internal string Summary
    {
        get
        {
            string state = State switch
            {
                "Starting" => "自检尚未完成",
                "Ready" when Packets > 0 => $"监听就绪 · 收到 {Packets} 条广播" +
                    (FirstPacketMs is long ms ? $" · 首条 {ms / 1000d:0.0} 秒" : ""),
                "Ready" => "监听已启动，未收到广播",
                "NoRadio" => "未找到蓝牙适配器",
                "AdapterOnly" => "检测到蓝牙适配器，BLE 监听未就绪",
                "RadioOff" => "蓝牙已关闭",
                "Unsupported" => "适配器不支持 BLE",
                "Stopped" => "本次自检提前结束",
                "Timeout" => "自检超时",
                _ => "监听不可用或结果未知"
            };
            if (TargetPackets is int count)
            {
                string outcome = TargetNear == true && TargetNearMs is long elapsed
                    ? $"在 {elapsed / 1000d:0.0} 秒后达到阈值" : count > 0 ? "未确认靠近" : "未收到指定设备广播";
                state += $"\n指定设备 {count} 个样本 · {TargetThreshold} dBm · {outcome}";
            }
            state += Delivery switch
            {
                "NoLoginUI" => " · 未等到登录组件就绪",
                "Published" => " · 未确认登录组件接收",
                "Consumed" => " · 登录组件已接收，验证结果见管理授权",
                "Expired" => " · 登录组件未及时接收",
                "Unavailable" => " · 此次未能交付登录组件",
                _ => ""
            };
            return $"{Utc.ToLocalTime():MM-dd HH:mm}   {state}";
        }
    }
}

// Temporary setup data for a user-selected device. Only a random map
// identifier goes on the command line. No radio samples or credentials.
internal sealed class BootTarget : IDisposable
{
    private readonly MemoryMappedFile _map;
    internal string Nonce { get; } = Guid.NewGuid().ToString("N");

    internal static string[] Ids(Device device) => device.Endpoints.Select(e => DesktopSettings.Id(e.Address))
        .Distinct().ToArray();

    internal BootTarget(Device device, Policy rules, string? enrollment = null)
    {
        using var identity = WindowsIdentity.GetCurrent();
        var ids = Ids(device);
        if (ids.Length is < 1 or > 8) throw new ArgumentException("Invalid number of endpoints");
        var owner = identity.User?.Value ?? throw new UnauthorizedAccessException();
        byte[] bytes = enrollment == null
            ? JsonSerializer.SerializeToUtf8Bytes(new { Ids = ids, Rules = rules, Owner = owner })
            : JsonSerializer.SerializeToUtf8Bytes(new { Ids = ids, Rules = rules, Owner = owner, Enrollment = enrollment });
        _map = MemoryMappedFile.CreateNew(@"Local\LockMe.Boot.Setup." + Nonce, 4096, MemoryMappedFileAccess.ReadWrite);
        try
        {
            using var writer = _map.CreateViewAccessor(0, 4096, MemoryMappedFileAccess.Write);
            writer.Write(0, bytes.Length);
            writer.WriteArray(4, bytes, 0, bytes.Length);
        }
        catch { _map.Dispose(); throw; }
    }

    public void Dispose() => _map.Dispose();
}

internal static class BootService
{
    private const string ServiceKey = @"SYSTEM\CurrentControlSet\Services\LockMe.Boot";
    private static readonly string ProgramFile = Path.Combine(AppContext.BaseDirectory, "boot", "LockMe.Boot.exe");
    private static readonly string? Digest = typeof(BootService).Assembly.GetCustomAttributes<AssemblyMetadataAttribute>()
        .FirstOrDefault(x => x.Key == "BootSHA256")?.Value;
    internal static bool Bundled => Digest is { Length: 64 } && File.Exists(ProgramFile);

    internal static (bool? Installed, string Message) Read()
    {
        try
        {
            using var service = Registry.LocalMachine.OpenSubKey(ServiceKey);
            if (service == null) return (false, "未安装 · 安装后从下次开机开始运行");
            if (service.GetValue("Start") is not 2) return (true, "服务已安装，未设为自动启动");
            using var parameters = ReadResults(service);
            if (parameters == null) return (true, "已安装 · 需使用安装账户查看自检结果");
            if (parameters?.GetValue("Snapshot") is not string json) return (true, "已安装 · 等待首次开机自检");
            if (json.Length <= 4096 && JsonSerializer.Deserialize<BootReport>(json) is { } report)
                return (true, report.Summary);
            return (true, "已安装 · 暂无有效结果");
        }
        catch (JsonException) { return (true, "已安装 · 无法解析上次自检结果"); }
        catch (Exception e) when (e is IOException or SecurityException or UnauthorizedAccessException)
        { return (null, "无法读取开机服务状态"); }
    }

    private static RegistryKey? ReadResults(RegistryKey service)
    {
        try { return service.OpenSubKey("Parameters"); }
        catch (Exception e) when (e is UnauthorizedAccessException or SecurityException) { return null; }
    }

    internal static async Task<string?> ManageAsync(bool remove, Device? device, Policy rules, string? enrollment = null)
    {
        try
        {
            if (!Bundled || File.GetAttributes(ProgramFile).HasFlag(FileAttributes.ReparsePoint) ||
                File.GetAttributes(Path.GetDirectoryName(ProgramFile)!).HasFlag(FileAttributes.ReparsePoint))
                return "缺少同版本的开机服务，请检查发布目录。";
            using var file = new FileStream(ProgramFile, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (!string.Equals(Digest, Convert.ToHexString(await SHA256.HashDataAsync(file).ConfigureAwait(false)), StringComparison.OrdinalIgnoreCase))
                return "开机服务文件校验未通过，已取消操作。";
            using var target = remove || device == null ? null : new BootTarget(device, rules, enrollment);
            string action = remove ? "--uninstall" : target == null ? "--install" : "--install-target " + target.Nonce;
            using var identity = WindowsIdentity.GetCurrent();
            bool elevated = new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
            using var setup = Process.Start(new ProcessStartInfo(ProgramFile, action)
            {
                UseShellExecute = !elevated, Verb = elevated ? "" : "runas", CreateNoWindow = elevated,
                WorkingDirectory = Environment.SystemDirectory,
                WindowStyle = ProcessWindowStyle.Hidden
            });
            if (setup == null) return "无法启动服务安装程序。";
            await setup.WaitForExitAsync().ConfigureAwait(false);
            if (setup.ExitCode == 0 && Read().Installed == !remove) return null;
            if (remove && setup.ExitCode == 0) return "已请求移除。请关闭服务管理器，重新打开设置查看结果。";
            if (setup.ExitCode == 5) return "无法以当前账户完成安装，请检查管理员权限。指定设备检测需要由当前账户批准。";
            return $"未完成服务变更，返回码 {setup.ExitCode}。请检查服务状态和管理员权限。";
        }
        catch (Win32Exception e) when (e.NativeErrorCode == 1223) { return "已取消开机服务变更。"; }
        catch (Exception e) when (e is IOException or SecurityException or UnauthorizedAccessException
            or InvalidOperationException or Win32Exception or ArgumentException)
        { return "无法启动或验证开机服务，请检查文件和权限。"; }
    }
}

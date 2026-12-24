using System.Windows;
using System.Windows.Controls;

namespace LockMe;

public partial class SettingsWindow : Window
{
    private readonly bool _test;
    private readonly LoginStartup.Status _startup;
    private readonly Device? _device;
    private readonly DeviceOptions _options;
    private readonly Policy _rules;
    private readonly int _oldDays;
    private readonly DesktopSettings _original;
    private readonly string? _path;
    internal DesktopSettings? Saved { get; private set; }
    private bool? _installed;
    private readonly bool _granted, _bootInUse;
    private bool _managing;
    internal bool BackgroundEnabled => Tray.IsChecked == true;
    internal int KeepDays => int.Parse((string)((ComboBoxItem)Retention.SelectedItem).Tag);
    internal ulong? ResumeTarget => Resume.IsEnabled && Resume.IsChecked == true && Login.IsChecked == true ? _device?.Key : null;

    internal SettingsWindow(DesktopSettings settings, Device? device, DeviceOptions options, bool test = false,
        Policy? rules = null, string? path = null)
    {
        InitializeComponent();
        MaxHeight = Math.Max(460, SystemParameters.WorkArea.Height - 32);
        _test = test;
        _device = device;
        _options = options;
        _rules = rules ?? new Policy();
        _oldDays = settings.KeepDays;
        _original = settings;
        _path = path;
        _startup = test ? LoginStartup.Status.Off : LoginStartup.Check();
        Tray.IsChecked = settings.Background;
        Login.IsChecked = _startup == LoginStartup.Status.Enabled;
        Login.IsEnabled = _startup is LoginStartup.Status.Off or LoginStartup.Status.Enabled;
        _granted = !test && device != null && settings.ApprovedTarget == DesktopSettings.Id(device.Key) &&
            Enrollment.Available(device.Key, AccountCompatibility.Read());
        _bootInUse = !test && Enrollment.Read()?.Boot == true;
        Resume.IsChecked = device != null && settings.MayResume(device.Key, options, _granted) && Login.IsChecked == true;
        Retention.SelectedItem = Retention.Items.Cast<ComboBoxItem>().First(i => (string)i.Tag == settings.KeepDays.ToString());
        Login.Checked += UpdateStartup;
        Login.Unchecked += UpdateStartup;
        UpdateStartup();
        ReadBoot();
        Closing += (_, e) => e.Cancel = _managing;
    }

    private void UpdateStartup(object? sender = null, RoutedEventArgs? e = null)
    {
        Resume.IsEnabled = Login.IsChecked == true && _device != null && (!_options.NeedsAuthorization || _granted);
        if (!Resume.IsEnabled) Resume.IsChecked = false;
        string mode = _options.Real ? "真实锁屏，手动登录" : "仅模拟";
        StartupHint.Text = _startup switch
        {
            LoginStartup.Status.Conflict => "已有其他路径的 LockMe 启动项，本次保留原值。",
            LoginStartup.Status.Unknown => "无法读取当前账户的启动项。",
            _ when _device == null => "请先在主窗口选中一台设备。",
            _ when _options.NeedsAuthorization && _granted => "已为当前设备授权。重新登录后自动恢复所选模式，无需每轮输入密码。",
            _ when _options.NeedsAuthorization => "在主窗口完成「一次授权」后，即可自动恢复检测和解锁。临时授权只对当轮生效。",
            _ => $"仅用于「{_device.Name}」的{mode}模式。更改检测方式或锁屏模式后，需重新勾选。"
        };
        if (Login.IsChecked == true && _original.ResumeId != null &&
            (_device == null || _original.ResumeId != DesktopSettings.Id(_device.Key)))
            StartupHint.Text += " 已有其他启动设备，勾选此项可替换它。";
    }

    private void ReadBoot()
    {
        (_installed, BootStatus.Text) = _test ? (false, "未安装 · 安装后从下次开机开始运行") : BootService.Read();
        BootButton.Content = _installed == true ? "移除开机服务" : "安装开机服务";
        BootButton.IsEnabled = !_test && !_bootInUse && _installed.HasValue && BootService.Bundled;
        Target.Visibility = _installed == false ? Visibility.Visible : Visibility.Collapsed;
        Target.IsEnabled = _device != null && BootTarget.Ids(_device).Length is >= 1 and <= 8;
        TargetHint.Text = _bootInUse ? "已绑定长期授权。更换设备或关闭开机登录，请在主窗口「管理授权」中撤销。" :
            _installed != false ? "此服务只负责自检。若需开机登录，请移除后在主窗口选择「一次授权」。" :
            Target.IsEnabled ? $"安装时绑定「{_device!.Name}」和当前阈值 {_rules.Threshold} dBm，仅用于开机检测。" :
            "请先在主窗口选择一台支持的已配对设备。";
        if (!_test && !BootService.Bundled) BootStatus.Text += " · 缺少配套安装文件";
    }

    private async void ManageBoot(object sender, RoutedEventArgs e)
    {
        if (_test || _managing || _installed is not bool remove) return;
        var device = !remove && Target.IsEnabled && Target.IsChecked == true ? _device : null;
        string prompt = remove ? "移除此电脑的开机蓝牙服务及其配置？桌面程序和登录组件保持原样。" :
            "为这台电脑安装开机蓝牙服务？需要管理员同意。服务以本地服务账户运行，最多检查 60 秒。不会自动登录或更改 Windows 登录选项。" +
            (device == null ? "仅检查蓝牙接收能力。" :
                $"\n\n将为「{device.Name}」保存配对标识的哈希值及判定参数。结果与桌面检测分开记录。请以当前账户批准安装。");
        if (MessageBox.Show(this, prompt, "开机蓝牙自检", MessageBoxButton.OKCancel,
            MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK) return;
        _managing = true;
        SaveButton.IsEnabled = BootButton.IsEnabled = false;
        try
        {
            string? error = await BootService.ManageAsync(remove, device, _rules);
            if (error != null) MessageBox.Show(this, error, "开机蓝牙自检");
        }
        finally
        {
            _managing = false;
            SaveButton.IsEnabled = true;
            ReadBoot();
        }
    }

    private void Save(object sender, RoutedEventArgs e)
    {
        if (_managing) return;
        if (KeepDays > 0 && (_oldDays == 0 || KeepDays < _oldDays) &&
            MessageBox.Show(this, $"将清理超过 {KeepDays} 个自然日的历史日志。已导出的 CSV 会保留。确定继续？", "更改日志保留期限",
                MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK)
            return;
        bool login = Login.IsChecked == true;
        var updated = _original.Edit(_device?.Key, _options, Login.IsEnabled ? login : null,
            ResumeTarget != null, KeepDays, BackgroundEnabled);
        if (_path == null || !updated.Save(_path))
        {
            MessageBox.Show(this, "未能写入设置，原日志保留期和登录启动项不变。请检查目录权限和磁盘空间。", "设置未保存");
            return;
        }
        if (!_test && Login.IsEnabled && login != (_startup == LoginStartup.Status.Enabled) && !LoginStartup.Set(login))
        {
            bool restored = _original.Save(_path);
            MessageBox.Show(this, "未能更新 Windows 登录启动项，请检查程序路径和权限。" +
                (restored ? "已恢复原设置。" : "原设置未能恢复，请重新保存并核对启动选项。"), "设置未保存");
            return;
        }
        Saved = updated;
        DialogResult = true;
    }
}

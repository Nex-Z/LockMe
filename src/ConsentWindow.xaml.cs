using System.Windows;

namespace LockMe;

public partial class ConsentWindow : Window
{
    internal ConsentWindow(string device, UnlockMode mode, AccountCompatibility account,
        bool persistent = false, bool boot = false, Policy? rules = null)
    {
        InitializeComponent();
        DeviceName.Text = device;
        DeviceName.ToolTip = device;
        AccountType.Text = account.Name;
        ModeName.Text = mode switch
        {
            UnlockMode.Active => "主动解锁",
            UnlockMode.OnWake => "亮屏解锁",
            _ => "手动登录"
        };

        bool supported = account.CanTryPassword && mode is UnlockMode.Active or UnlockMode.OnWake;
        if (supported)
        {
            ModeDetail.Text = "仅在 LockMe 发起锁屏且 Windows 确认后生效。" + (mode == UnlockMode.Active
                ? "设备靠近时立即尝试解锁一次，无需手动亮屏。"
                : "屏幕一直亮着时，设备返回就尝试解锁，无需操作电脑。屏幕熄灭后，需手动亮屏并重新确认设备在附近。");
        }
        else
        {
            ModeDetail.Visibility = Visibility.Collapsed;
            Authorization.IsEnabled = Confirm.IsEnabled = false;
            Unavailable.Text = "当前账户或模式不支持自动解锁，请取消并选择手动登录。";
            Unavailable.Visibility = Visibility.Visible;
        }
        if (persistent)
        {
            Caption.Text = "一次授权";
            Title = "LockMe · 本机长期授权";
            PersistentOptions.Visibility = Visibility.Visible;
            SignInAtBoot.IsEnabled = boot;
            SignInAtBoot.IsChecked = boot;
            BootDetail.Text = boot
                ? $"安装开机服务。首次登录前最多检测 60 秒，需至少 {Math.Max(2, rules?.Hits ?? 2)} 次 ≥ {rules?.Threshold ?? -65} dBm 的广播并稳定达标。"
                : "开机服务已存在或无法安装。请先移除旧版自检服务。此时仅可授权登录后的自动解锁。";
            Usage.Text = "在本机安装登录组件，使用 Windows 加密保存此账户密码。登录后自动运行。管理员仍可能访问凭据。可在主窗口「管理授权」中撤销并删除凭据。";
            ConsentText.Text = "我了解误登录和误解锁风险，同意在本机长期保存加密凭据并按以上范围自动运行。";
            ApproveButton.Content = "授权并启用";
            CancelHint.Text = "取消不会保存密码";
            System.Windows.Automation.AutomationProperties.SetName(Authorization, "授权 LockMe 在本机使用的账户密码");
        }
        Loaded += (_, _) => CancelButton.Focus();
        Closed += (_, _) =>
        {
            if (DialogResult != true) Authorization.Clear();
        };
    }

    private bool CanApprove()
    {
        if (!Authorization.IsEnabled || Confirm.IsChecked != true) return false;
        // Only check the length. Never materialize a managed password string.
        using var input = Authorization.SecurePassword;
        return input.Length > 0;
    }

    private void InputChanged(object sender, RoutedEventArgs e)
    {
        if (IsInitialized) ApproveButton.IsEnabled = CanApprove();
    }

    private void Approve(object sender, RoutedEventArgs e)
    {
        if (CanApprove()) DialogResult = true;
    }
}

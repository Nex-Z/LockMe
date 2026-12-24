using System.Windows;
using System.Windows.Media;

namespace LockMe;

public partial class ModeWindow : Window
{
    private readonly bool _automatic;

    internal bool UseWindows => Real.IsEnabled && Real.IsChecked == true;
    internal UnlockMode SelectedMode => !UseWindows ? UnlockMode.Manual
        : Active.IsEnabled && Active.IsChecked == true ? UnlockMode.Active
        : OnWake.IsEnabled && OnWake.IsChecked == true ? UnlockMode.OnWake
        : UnlockMode.Manual;
    internal bool ManageComponent { get; private set; }

    internal ModeWindow(string name, Policy rules, bool real, UnlockMode mode, bool available,
                        AccountCompatibility account, bool installed, bool displayMonitoring, bool persistent = false)
    {
        InitializeComponent();
        DeviceName.Text = name;
        DeviceName.ToolTip = name;
        Condition.Text = $"先收到至少 {Math.Max(2, rules.Hits)} 次 ≥ {rules.Threshold} dBm 的近处广播，确认在场后开始保护。" +
            "设备离开且本机空闲满 15 秒后请求锁屏。等待期间操作电脑可取消。";
        Real.IsEnabled = available;
        if (!available)
        {
            Availability.Visibility = Visibility.Visible;
            Availability.Text = "无法确认本机会话或蓝牙状态，当前仅支持模拟。";
        }
        Real.IsChecked = real && available;
        Preview.IsChecked = !UseWindows;

        AccountStatus.Text = account.Summary;
        ComponentStatus.Text = installed ? "登录组件已安装" : "自动解锁需要登录组件";
        InstallButton.Content = installed ? "移除登录组件" : "安装登录组件";
        InstallButton.IsEnabled = installed || account.CanTryPassword;
        ComponentHint.Text = !account.CanTryPassword ? "无法确认当前账户支持密码登录，自动解锁暂不可用。"
            : installed ? "组件为 Windows 增加登录方式。移除需要管理员权限，原有登录方式保留。"
            : "组件尚未安装。安装需要管理员权限，完成后可选择自动解锁方式。";
        if (!account.CanTryPassword) ComponentHint.Foreground = Brushes.SaddleBrown;

        if (persistent && account.CanTryPassword)
        {
            ComponentStatus.Text = installed ? "临时授权组件已安装" : "临时授权组件未安装";
            ComponentHint.Text = "此处仅管理临时授权组件。长期授权由主窗口的授权按钮管理。";
        }
        _automatic = available && (installed || persistent) && account.CanTryPassword;
        Active.IsEnabled = _automatic;
        OnWake.IsEnabled = _automatic && displayMonitoring;
        if (!displayMonitoring)
            WakeHint.Visibility = Visibility.Visible;
        Active.IsChecked = UseWindows && _automatic && mode == UnlockMode.Active;
        OnWake.IsChecked = UseWindows && _automatic && displayMonitoring && mode == UnlockMode.OnWake;
        Manual.IsChecked = Active.IsChecked != true && OnWake.IsChecked != true;

        Preview.Checked += Changed;
        Real.Checked += Changed;
        UpdateChoice();
    }

    private void Changed(object sender, RoutedEventArgs e) => UpdateChoice();

    private void UpdateChoice()
    {
        PreviewCard.BorderBrush = (Brush)FindResource(UseWindows ? "Line" : "Blue");
        RealCard.BorderBrush = (Brush)FindResource(UseWindows ? "Blue" : "Line");
        ApplyButton.Content = UseWindows ? "选择真实锁屏" : "选择仅模拟";
        string? reason = !Real.IsEnabled ? Availability.Text
            : !UseWindows ? "请先选择「离开时锁定 Windows」。"
            : !_automatic ? ComponentHint.Text : null;
        Active.ToolTip = reason;
        OnWake.ToolTip = reason ?? (WakeHint.Visibility == Visibility.Visible ? WakeHint.Text : null);
    }

    private void Manage(object sender, RoutedEventArgs e)
    {
        if (!InstallButton.IsEnabled) return;
        ManageComponent = true;
        DialogResult = true;
    }

    private void Apply(object sender, RoutedEventArgs e) => DialogResult = true;
}

using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;

namespace LockMe;

public partial class LearningWindow : Window
{
    private readonly AdaptiveLearning _learning;
    private readonly bool _running;

    internal LearningWindow(string deviceName, AdaptiveLearning learning, bool running)
    {
        InitializeComponent();
        _learning = learning;
        _running = running;
        DeviceName.Text = deviceName;
        DeviceName.ToolTip = deviceName;
        LearningEnabled.IsChecked = learning.Enabled;
        AutoLock.IsChecked = learning.AutoLock;
        AutoReturn.IsChecked = learning.AutoReturn;
        ResetButton.IsEnabled = !running;
        RunningHint.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        RefreshSummary();

        // Monitoring can continue in the owner while this dialog is open.
        // Keep the three draft switches independent of the live readings.
        if (running)
        {
            var timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
            timer.Tick += (_, _) => RefreshSummary();
            Loaded += (_, _) => timer.Start();
            Closed += (_, _) => timer.Stop();
        }
    }

    private void RefreshSummary()
    {
        var elapsed = _learning.Duration;
        Duration.Text = $"{(int)elapsed.TotalHours:00}:{elapsed.Minutes:00}:{elapsed.Seconds:00}";
        Samples.Text = _learning.Samples.ToString("N0");
        NearSamples.Text = _learning.NearSamples.ToString("N0");
        AwaySamples.Text = _learning.AwaySamples.ToString("N0");
        Days.Text = _learning.Days.ToString("N0");
        Status.Text = _learning.Status;

        var rules = _learning.Effective;
        CurrentWeak.Text = $"{rules.WeakThreshold} dBm";
        CurrentReturn.Text = $"{rules.Threshold} dBm";
        ShowSuggestion(SuggestedWeak, _learning.SuggestedWeak);
        ShowSuggestion(SuggestedReturn, _learning.SuggestedReturn);
        UndoButton.IsEnabled = !_running && _learning.CanUndo;

        var history = _learning.History;
        if (History.ItemsSource is not string[] entries || !entries.SequenceEqual(history))
        {
            History.ItemsSource = history.ToArray();
            NoHistory.Visibility = history.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    private static void ShowSuggestion(TextBlock value, int? dbm)
    {
        value.Text = dbm.HasValue ? $"{dbm} dBm" : "暂无建议";
        value.SetResourceReference(TextBlock.ForegroundProperty, dbm.HasValue ? "Blue" : "Muted");
    }

    private void Apply(object sender, RoutedEventArgs e)
    {
        _learning.Enabled = LearningEnabled.IsChecked == true;
        _learning.AutoLock = AutoLock.IsChecked == true;
        _learning.AutoReturn = AutoReturn.IsChecked == true;
        DialogResult = true;
    }

    private void Undo(object sender, RoutedEventArgs e)
    {
        if (_running || !_learning.CanUndo) return;
        _learning.Undo();
        DialogResult = true;
    }

    private void Reset(object sender, RoutedEventArgs e)
    {
        if (_running) return;
        var answer = MessageBox.Show(this,
            "要清空此设备的学习样本和调整记录，并恢复手动设定的阈值吗？\n\n此操作无法撤销，其他设备不受影响。",
            "重置学习数据", MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No);
        if (answer != MessageBoxResult.Yes) return;
        _learning.Reset();
        DialogResult = true;
    }
}

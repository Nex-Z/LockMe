using Microsoft.Win32;
using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;

namespace LockMe;

public partial class HistoryWindow : Window
{
    private sealed record Item(string Path, string Caption);
    private readonly Journal _journal;
    private CancellationTokenSource? _pending;

    internal HistoryWindow(Journal journal)
    {
        InitializeComponent();
        _journal = journal;
        Height = Math.Min(Height, SystemParameters.WorkArea.Height - 32);
        Closed += (_, _) => CancelRead();
        Populate();
    }

    private void Populate(string? extra = null)
    {
        CancelRead();
        var files = _journal.Files();
        var items = files.Select((f, n) => new Item(f.FullName,
            $"{DateTime.ParseExact(f.Name.Substring(11, 15), "yyyyMMdd-HHmmss", System.Globalization.CultureInfo.InvariantCulture):yyyy-MM-dd  HH:mm:ss} 起    ·    记录 {n+1}")).ToList();
        if (extra != null) items.Insert(0, new(extra, "外部记录    ·    " + Path.GetFileName(extra)));
        Inventory.Text = $"本机 {files.Count} 份   ·   " +
            (_journal.RetentionDays == 0 ? "已关闭自动保存" : $"保留 {_journal.RetentionDays} 天");
        Files.ItemsSource = items;
        ClearButton.IsEnabled = files.Count > 0;
        if (items.Count > 0) Files.SelectedIndex = 0;
        else Reset(_journal.CleanupFailed ? "无法读取历史记录，请检查目录权限。" :
            _journal.RetentionDays == 0 ? "尚无历史记录，可在设置中开启自动保存。" : "开始检测后，记录会自动保存在这里。");
    }

    private void Reset(string message)
    {
        SaveCopyButton.IsEnabled = false;
        Count.Text = Locks.Text = Unlocks.Text = Auto.Text = Timing.Text = "—";
        Records.ItemsSource = null;
        Empty.Text = message;
        Detail.Text = "只读查看，历史记录不会参与在场判断和自动学习。";
    }

    private void CancelRead()
    {
        _pending?.Cancel();
        _pending?.Dispose();
        _pending = null;
    }

    private async void SelectFile(object sender, SelectionChangedEventArgs e)
    {
        CancelRead();
        if (Files.SelectedItem is not Item item) return;
        Reset("正在读取记录…");
        _pending = new();
        var token = _pending.Token;
        try
        {
            var report = await Task.Run(() => HistoryReport.Read(item.Path, token), token);
            if (token.IsCancellationRequested) return;
            SaveCopyButton.IsEnabled = true;
            Count.Text = report.Samples.ToString("N0");
            Locks.Text = report.Locks.ToString("N0");
            Unlocks.Text = report.Unlocks.ToString("N0");
            Auto.Text = report.Automatic.ToString("N0");
            Timing.Text = report.LastConfirmationMs is double ms ? $"{ms:0} ms" : "—";
            Empty.Text = report.Events.Count == 0 ? "此文件中没有关键事件。" : "";
            Records.ItemsSource = report.Events.Reverse().ToArray();
            if (Records.Items.Count > 0) Records.ScrollIntoView(Records.Items[0]);
            Detail.Text = (report.EventCount > 1000 ? "仅展示最近 1,000 个事件" : $"共 {report.EventCount} 个关键事件") +
                (report.Invalid > 0 ? $" · 已跳过 {report.Invalid} 条不完整记录" : " · 耗时不含蓝牙判定，自动解锁需有成功回执");
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) when (ex is IOException or InvalidDataException or UnauthorizedAccessException or ArgumentException)
        {
            if (!token.IsCancellationRequested) Reset("无法读取此文件。请选择 64 MB 内的 LockMe 检测 CSV。");
        }
    }

    private void Refresh(object sender, RoutedEventArgs e) => Populate();

    private void OpenFolder(object sender, RoutedEventArgs e)
    {
        try
        {
            Directory.CreateDirectory(_journal.DirectoryPath);
            Process.Start(new ProcessStartInfo(_journal.DirectoryPath) { UseShellExecute = true });
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.ComponentModel.Win32Exception)
        { MessageBox.Show(this, "无法打开本机日志目录。", "历史记录"); }
    }

    private void ChooseFile(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Title = "查看 LockMe 检测记录", Filter = "检测记录 (*.csv)|*.csv" };
        if (dialog.ShowDialog(this) == true) Populate(dialog.FileName);
    }

    private void SaveCopy(object sender, RoutedEventArgs e)
    {
        if (Files.SelectedItem is not Item item) return;
        var dialog = new SaveFileDialog { Title = "另存完整检测记录", Filter = "CSV 文件 (*.csv)|*.csv",
            FileName = $"LockMe-{DateTime.Now:yyyyMMdd-HHmmss}.csv", DefaultExt = ".csv" };
        if (dialog.ShowDialog(this) != true) return;
        try
        {
            _journal.Flush();
            using var input = File.Open(item.Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            AtomicFile.Write(dialog.FileName, output => input.CopyTo(output));
            Detail.Text = "已另存 CSV 文件。";
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        { MessageBox.Show(this, "无法另存文件，请选择其他文件名或目录。", "历史记录"); }
    }

    private void ClearHistory(object sender, RoutedEventArgs e)
    {
        if (MessageBox.Show(this, "永久删除所有设备已结束的本机历史日志？正在写入的文件、手动导出的 CSV 和学习数据会保留。",
            "清理旧日志", MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel) != MessageBoxResult.OK)
            return;
        int count = _journal.ClearHistory();
        Populate();
        MessageBox.Show(this, $"已清理 {count} 份日志。" + (_journal.CleanupFailed ? "部分文件无法删除，请检查权限。" : ""), "清理旧日志");
    }
}

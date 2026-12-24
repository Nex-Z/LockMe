using System.IO;
using System.Security.Cryptography;
using System.Text.Json;
using System.Windows;
using System.Windows.Controls;

namespace LockMe;

internal static class RuleFile
{
    internal const int MinGap = 5;
    private static readonly string SettingsDirectory = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LockMe");
    private static readonly string DefaultFile = Path.Combine(SettingsDirectory, "simulation.json");

    private static string DevicePath(ulong key)
    {
        string id = Convert.ToHexString(SHA256.HashData(BitConverter.GetBytes(key)));
        return Path.Combine(SettingsDirectory, "profiles", id + ".json");
    }

    internal static Policy LoadForDevice(ulong key) => Read(DevicePath(key)) ?? Load();
    internal static void SaveForDevice(ulong key, Policy rules) => Save(rules, DevicePath(key));
    internal static Policy Load(string? path = null) => Read(path ?? DefaultFile) ?? new();

    private static Policy? Read(string path)
    {
        try
        {
            if (!File.Exists(path) || new FileInfo(path).Length > 4096) return null;
            using var data = JsonDocument.Parse(File.ReadAllText(path));
            var rules = data.RootElement.Deserialize<Policy>();
            if (rules is not { LeaveSeconds: >= 5 and <= 60, Threshold: >= -95 and <= -40,
                WindowSeconds: >= 6 and <= 30, Hits: >= 1 and <= 5, UnlockSeconds: >= 0 and <= 5,
                WeakThreshold: >= -100 and <= -50 }) return null;

            // Preserve a v0.2 return threshold even if it is below the new weak default.
            if (!data.RootElement.TryGetProperty(nameof(Policy.WeakThreshold), out _))
                return rules with { WeakThreshold = Math.Min(rules.WeakThreshold, rules.Threshold - MinGap) };
            return rules.Threshold >= rules.WeakThreshold + MinGap ? rules : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException) { }
        return null;
    }

    internal static void Save(Policy rules, string? path = null)
    {
        path ??= DefaultFile;
        AtomicFile.Write(path, JsonSerializer.SerializeToUtf8Bytes(rules));
    }
}

public partial class RuleWindow : Window
{
    internal Policy Rules => new((int)Leave.Value, (int)Threshold.Value, (int)WindowLength.Value,
        (int)Hits.Value, (int)Hold.Value, (int)WeakThreshold.Value);

    internal RuleWindow(Policy rules)
    {
        InitializeComponent();
        foreach (Slider slider in new[] { Leave, WeakThreshold, Threshold, WindowLength, Hits, Hold })
            slider.ValueChanged += UpdateRules;
        ShowRules(rules);
        SizeChanged += KeepCentered;
    }

    // Growing only downward can put the action buttons below a short screen.
    private void KeepCentered(object sender, SizeChangedEventArgs e)
    {
        if (!IsLoaded || !e.HeightChanged || e.PreviousSize.Height == 0 || Owner is null) return;
        double center = Owner.Top + Owner.ActualHeight / 2;
        if (Math.Abs(Top + e.PreviousSize.Height / 2 - center) < 2)
            Top = center - e.NewSize.Height / 2;
    }

    private void UpdateRules(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (Threshold.Value < WeakThreshold.Value + RuleFile.MinGap)
        {
            if (sender == WeakThreshold) Threshold.Value = WeakThreshold.Value + RuleFile.MinGap;
            else WeakThreshold.Value = Threshold.Value - RuleFile.MinGap;
        }
        RefreshLabels();
    }

    private void ShowRules(Policy rules)
    {
        Leave.Value = rules.LeaveSeconds;
        WeakThreshold.Value = rules.WeakThreshold;
        Threshold.Value = rules.Threshold;
        WindowLength.Value = rules.WindowSeconds;
        Hits.Value = rules.Hits;
        Hold.Value = rules.UnlockSeconds;
        RefreshLabels();
    }

    private void RefreshLabels()
    {
        var rules = Rules;
        WeakThresholdLabel.Text = $"{rules.WeakThreshold} dBm";
        ThresholdLabel.Text = $"{rules.Threshold} dBm";
        GapHint.Text = $"两个阈值相差 {rules.Threshold - rules.WeakThreshold} dB。为避免反复切换，间隔不足 {RuleFile.MinGap} dB 时会自动调整另一项。";
        LeaveLabel.Text = $"{rules.LeaveSeconds} 秒";
        HoldLabel.Text = rules.UnlockSeconds == 0 ? "立即" : $"{rules.UnlockSeconds} 秒";
        WindowLabel.Text = $"{rules.WindowSeconds} 秒";
        HitLabel.Text = $"{rules.Hits} 次";
        LeaveHint.Text = $"信号持续 ≤ {rules.WeakThreshold} dBm，或连续 {rules.LeaveSeconds} 秒未收到广播。";
        ReturnHint.Text = $"{rules.WindowSeconds} 秒内至少 {rules.Hits} 次 ≥ {rules.Threshold} dBm，" +
            (rules.UnlockSeconds == 0 ? "达标后立即确认。" : $"持续达标 {rules.UnlockSeconds} 秒后确认。");
        WeakHint.Text = $"持续弱信号要求 {Policy.WeakWindowSeconds} 秒内至少 {Policy.WeakHits} 次 ≤ {rules.WeakThreshold} dBm，" +
            $"首尾相隔至少 {Policy.WeakMinSpanSeconds} 秒。";
    }

    private void Restore(object sender, RoutedEventArgs e) => ShowRules(new());
    private void Apply(object sender, RoutedEventArgs e) => DialogResult = true;
}

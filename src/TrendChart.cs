using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

namespace LockMe;

public sealed record ChartPoint(DateTimeOffset Time, double? Milliseconds, int? Rssi,
    string? Marker = null, bool Failed = false, bool? SimLocked = null, int? Filtered = null);

public sealed class TrendChart : FrameworkElement
{
    private static readonly Typeface Font = new("Segoe UI, Microsoft YaHei UI");
    private static readonly Brush Axis = ColorBrush("#64748B");
    private static readonly Brush Blue = ColorBrush("#2563EB");
    private static readonly Brush Teal = ColorBrush("#0D9488");
    private static readonly Brush RawSignal = ColorBrush("#94A3B8");
    private static readonly Brush MarkerColor = ColorBrush("#6366A6");
    private static readonly Brush Dark = ColorBrush("#1E293B");
    private static readonly Pen GridPen = new(ColorBrush("#DEE7F1"), 1) { DashStyle = new([3, 4], 0) };
    private static readonly Pen MarkPen = new(ColorBrush("#A5B4FC"), 1) { DashStyle = DashStyles.Dash };
    private static readonly Pen CrossPen = new(ColorBrush("#EA8527"), 1.7);
    private static readonly Pen LockPen = new(ColorBrush("#C45C12"), 1.2) { DashStyle = DashStyles.Dash };
    private static readonly Pen UnlockPen = new(ColorBrush("#118054"), 1.2) { DashStyle = DashStyles.Dash };
    private static readonly Pen ThresholdPen = new(ColorBrush("#275FCA"), 1) { DashStyle = new([6, 4], 0) };
    private static readonly Pen WeakPen = new(ColorBrush("#B35A0B"), 1) { DashStyle = new([6, 4], 0) };

    private readonly List<ChartPoint> _samples = [];
    private readonly List<(Point Position, ChartPoint Sample, bool IsMarker)> _hits = [];
    private DateTimeOffset _start = DateTimeOffset.Now.AddMinutes(-2);
    private TimeSpan _span = TimeSpan.FromMinutes(2);
    private bool _rssi;
    private int? _threshold, _weak;
    private string _emptyMessage = "暂无检测数据";
    private DrawingGroup? _layer;
    private Rect _plot;
    private Point? _mouse;
    private double _dpi;
    private Size _size;

    private static SolidColorBrush ColorBrush(string html)
    {
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(html));
        brush.Freeze();
        return brush;
    }

    private FormattedText Text(string text, double size, Brush ink) =>
        new(text, CultureInfo.CurrentCulture, FlowDirection.LeftToRight, Font, size, ink, _dpi);

    public void SetData(IReadOnlyList<ChartPoint> points, DateTimeOffset endTime, TimeSpan span,
        bool showRssi, string emptyMessage, int? threshold = null, int? weakThreshold = null)
    {
        _span = span.TotalSeconds >= 1 ? span : TimeSpan.FromSeconds(1);
        _start = endTime - _span;
        _rssi = showRssi;
        _threshold = showRssi ? threshold : null;
        _weak = showRssi ? weakThreshold : null;
        _emptyMessage = emptyMessage;
        _samples.Clear();
        // Keep a snapshot of this time window only. The caller can append or prune its own list.
        int i = points.Count;
        while (i > 0 && points[i - 1].Time >= _start) i--;
        for (; i < points.Count && points[i].Time <= endTime; i++)
        {
            var p = points[i];
            if (p.SimLocked.HasValue || !string.IsNullOrEmpty(p.Marker) || Value(p) != null || (!_rssi && p.Failed))
                _samples.Add(p);
        }
        _layer = null;
        InvalidateVisual();
    }

    private double? Value(ChartPoint p) => _rssi
        ? p.Filtered ?? p.Rssi
        : !p.Failed && p.Milliseconds is >= 0 and < double.PositiveInfinity ? p.Milliseconds : null;

    private double X(DateTimeOffset time) =>
        _plot.Left + (time - _start).TotalSeconds / _span.TotalSeconds * _plot.Width;

    protected override void OnRender(DrawingContext dc)
    {
        if (ActualWidth < 155 || ActualHeight < 80) return;
        double dpi = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        // Hover only redraws the crosshair and tooltip, not the complete history.
        if (_layer == null || RenderSize != _size || dpi != _dpi)
        {
            _size = RenderSize;
            _dpi = dpi;
            _layer = new DrawingGroup();
            using var context = _layer.Open();
            DrawHistory(context);
        }
        dc.DrawDrawing(_layer);
        if (_mouse is Point mouse) DrawHover(dc, mouse);
    }

    private void DrawHistory(DrawingContext dc)
    {
        _hits.Clear();
        dc.DrawRectangle(Brushes.White, null, new Rect(RenderSize));
        bool marked = false, failed = false;
        double low = _rssi ? -100 : 0, high = _rssi ? -20 : 0;
        int count = 0;
        foreach (var p in _samples)
        {
            marked |= p.SimLocked.HasValue || !string.IsNullOrEmpty(p.Marker);
            failed |= !_rssi && p.Failed;
            if (Value(p) is not double v) continue;
            count++;
            low = Math.Min(low, v);
            high = Math.Max(high, v);
            if (_rssi && p.Rssi is int raw)
            {
                low = Math.Min(low, raw);
                high = Math.Max(high, raw);
            }
        }
        if (_rssi)
        {
            if (_threshold is int target)
            {
                low = Math.Min(low, target - 5.0);
                high = Math.Max(high, target + 5.0);
            }
            if (_weak is int weak) low = Math.Min(low, weak - 5.0);
            low = Math.Floor(low / 20) * 20;
            high = Math.Ceiling(high / 20) * 20;
        }
        else
        {
            // Leave headroom and use rounded ticks at every zoom level.
            double step = Math.Max(high * 1.06 / 4, 5);
            double unit = Math.Pow(10, Math.Floor(Math.Log10(step)));
            high = count == 0 ? 1000 : 4 * unit * ((step / unit) switch
            {
                <= 1 => 1, <= 2 => 2, <= 2.5 => 2.5, <= 5 => 5, _ => 10
            });
        }

        double top = marked ? 23 : 10;
        var caption = _threshold is int level ? Text($"返回 {level}", 11, ThresholdPen.Brush) : null;
        var weakCaption = _weak is int w ? Text($"离开 {w}", 11, WeakPen.Brush) : null;
        double leftInset = Math.Max(46, Math.Max(caption?.Width ?? 0, weakCaption?.Width ?? 0) + 14);
        _plot = new Rect(leftInset, top, ActualWidth - leftInset - 28, ActualHeight - top - 32);
        double HeightAt(int? dbm) => dbm is int n ? _plot.Bottom - _plot.Height * (n - low) / (high - low) : double.NaN;
        double thresholdY = HeightAt(_threshold), weakY = HeightAt(_weak);
        double returnLabel = thresholdY, leaveLabel = weakY;
        // Only separate the labels. The lines stay at the measured scale.
        if (weakY - thresholdY < 16)
        {
            leaveLabel = Math.Min(_plot.Bottom, (thresholdY + weakY) / 2 + 8);
            returnLabel = leaveLabel - 16;
        }
        for (int i = 0; i <= 4; i++)
        {
            double y = _plot.Bottom - _plot.Height * i / 4;
            var tick = Text((low + (high - low) * i / 4).ToString("0.#"), 11.5, Axis);
            if ((caption == null || Math.Abs(y - returnLabel) >= 15) &&
                (weakCaption == null || Math.Abs(y - leaveLabel) >= 15) && (_plot.Height >= 54 || i % 2 == 0))
                dc.DrawText(tick, new Point(_plot.Left - tick.Width - 10, y - tick.Height / 2));
            dc.DrawLine(GridPen, new Point(_plot.Left, y), new Point(_plot.Right, y));
        }
        if (caption != null)
        {
            dc.DrawLine(ThresholdPen, new Point(_plot.Left, thresholdY), new Point(_plot.Right, thresholdY));
            dc.DrawText(caption, new Point(_plot.Left - caption.Width - 8, returnLabel - caption.Height / 2));
        }
        if (weakCaption != null)
        {
            dc.DrawLine(WeakPen, new Point(_plot.Left, weakY), new Point(_plot.Right, weakY));
            dc.DrawText(weakCaption, new Point(_plot.Left - weakCaption.Width - 8, leaveLabel - weakCaption.Height / 2));
        }
        int divisions = Math.Min((int)_span.TotalSeconds, Math.Clamp((int)(_plot.Width / 76), 1, 8));
        for (int i = 0; i <= divisions; i++)
        {
            var time = _start + _span * ((double)i / divisions);
            var tick = Text(time.ToString("HH:mm:ss", CultureInfo.InvariantCulture), 11.5, Axis);
            dc.DrawText(tick, new Point(X(time) - tick.Width / 2, _plot.Bottom + 13));
        }

        if (marked) DrawMarkers(dc);
        if (count != 0 || failed) DrawSeries(dc, low, high);
        if (count == 0)
        {
            var msg = Text(failed ? "尚无成功响应，橙色 × 表示探测失败" : _emptyMessage, 12, Axis);
            msg.MaxTextWidth = _plot.Width - 16;
            msg.TextAlignment = TextAlignment.Center;
            msg.MaxLineCount = 2;
            double y = _plot.Top + (_plot.Height - msg.Height) / 2;
            if (caption != null && thresholdY > y - 5 && thresholdY < y + msg.Height + 5)
            {
                if (thresholdY - _plot.Top > msg.Height + 10) y = thresholdY - msg.Height - 7;
                else if (_plot.Bottom - thresholdY > msg.Height + 10) y = thresholdY + 7;
            }
            var bounds = new Rect(_plot.Left + (_plot.Width - msg.Width) / 2 - 7, y - 4, msg.Width + 14, msg.Height + 8);
            dc.DrawRoundedRectangle(Brushes.White, null, bounds, 5, 5);
            dc.DrawText(msg, new Point(_plot.Left + 8, y));
        }
    }

    private static string MarkerText(ChartPoint p) => p.SimLocked switch
    {
        true => "模拟锁屏",
        false => "模拟解锁",
        null => p.Marker ?? ""
    };

    private void DrawMarkers(DrawingContext dc)
    {
        double right = 0;
        foreach (var p in _samples)
        {
            if (string.IsNullOrEmpty(p.Marker) && !p.SimLocked.HasValue) continue;
            double x = X(p.Time);
            var at = new Point(x, _plot.Top);
            _hits.Add((at, p, true));
            Pen pen = p.SimLocked switch { true => LockPen, false => UnlockPen, null => MarkPen };
            dc.DrawLine(pen, at, new Point(x, _plot.Bottom));
            if (p.SimLocked.HasValue)
                dc.DrawRoundedRectangle(pen.Brush, null, new Rect(x - 3, _plot.Top - 3, 6, 6), 1, 1);
            else
                dc.DrawEllipse(MarkerColor, null, at, 2.4, 2.4);
            var label = Text(MarkerText(p), 11, p.SimLocked.HasValue ? pen.Brush : MarkerColor);
            label.MaxLineCount = 1;
            label.MaxTextWidth = 92;
            // Close manual and simulated events may be less than a label apart.
            // Shift the newer label just enough to remain legible above its own point.
            double left = Math.Max(x - label.Width / 2, right);
            if (left > x - 3 || left + label.Width > ActualWidth) continue;
            dc.DrawText(label, new Point(left, 1));
            right = left + label.Width + 8;
        }
    }

    private void DrawSeries(DrawingContext dc, double low, double high)
    {
        Point Position(ChartPoint p, double v) =>
            new(X(p.Time), _plot.Bottom - _plot.Height * (v - low) / (high - low));

        // Draw spikes behind the filtered line. Both positions share the same tooltip.
        if (_rssi)
        {
            foreach (var p in _samples)
            {
                if (p.Rssi is not int raw || p.Filtered is not int filtered || raw == filtered) continue;
                var dot = Position(p, raw);
                dc.DrawEllipse(RawSignal, null, dot, 2, 2);
                _hits.Add((dot, p, false));
            }
        }

        var line = (SolidColorBrush)(_rssi ? Teal : Blue);
        var tint = line.Color;
        tint.A = 45;
        var shade = new LinearGradientBrush(tint, Color.FromArgb(3, tint.R, tint.G, tint.B), 90);
        var series = new StreamGeometry();
        Point? last = null;
        DateTimeOffset previous = default;
        int begin = _hits.Count;
        int lastSuccess = -1;
        using (var path = series.Open())
        {
            foreach (var p in _samples)
            {
                if (!_rssi && p.Failed)
                {
                    // Failed probes live below the plot. Do not treat a timeout as a latency.
                    _hits.Add((new Point(X(p.Time), _plot.Bottom + 6), p, false));
                    if (last is Point end) path.LineTo(new Point(end.X, _plot.Bottom), false, false);
                    last = null;
                    continue;
                }
                if (Value(p) is not double v) continue;
                var point = Position(p, v);
                // Leave a break across missing advertisements or a skipped 10-second probe.
                if (!last.HasValue || (p.Time - previous).TotalSeconds > (_rssi ? 6 : 18))
                {
                    if (last is Point end) path.LineTo(new Point(end.X, _plot.Bottom), false, false);
                    path.BeginFigure(new Point(point.X, _plot.Bottom), true, false);
                    path.LineTo(point, false, false);
                }
                else path.LineTo(point, true, false);
                previous = p.Time;
                last = point;
                lastSuccess = _hits.Count;
                _hits.Add((point, p, false));
            }
            if (last is Point tail) path.LineTo(new Point(tail.X, _plot.Bottom), false, false);
        }
        dc.DrawGeometry(shade, new Pen(line, 2) { LineJoin = PenLineJoin.Round }, series);
        var white = new Pen(Brushes.White, 1.4);
        double lastDot = -100;
        for (int i = begin; i < _hits.Count; i++)
        {
            var (pt, sample, _) = _hits[i];
            if (!_rssi && sample.Failed)
            {
                dc.DrawLine(CrossPen, new Point(pt.X - 3, pt.Y - 3), new Point(pt.X + 3, pt.Y + 3));
                dc.DrawLine(CrossPen, new Point(pt.X - 3, pt.Y + 3), new Point(pt.X + 3, pt.Y - 3));
            }
            else if (i == lastSuccess)
                dc.DrawEllipse(line, white, pt, 4, 4);
            else if (pt.X - lastDot >= 8)
            {
                dc.DrawEllipse(line, null, pt, 2.25, 2.25);
                lastDot = pt.X;
            }
        }
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        _mouse = e.GetPosition(this);
        InvalidateVisual();
    }

    protected override void OnMouseLeave(MouseEventArgs e)
    {
        base.OnMouseLeave(e);
        _mouse = null;
        InvalidateVisual();
    }

    private FormattedText Tooltip(ChartPoint p, bool marker)
    {
        string time = p.Time.ToString("HH:mm:ss", CultureInfo.InvariantCulture);
        string[] fields;
        if (marker) fields = [time, MarkerText(p)];
        else if (!_rssi) fields = [time, p.Failed ? "无响应" : $"{p.Milliseconds:0.#} ms"];
        else if (p.Rssi is int raw && p.Filtered is int filtered)
            fields = [time, $"原始 {raw} dBm", $"平滑 {filtered} dBm"];
        else fields = [time, $"{p.Filtered ?? p.Rssi} dBm"];

        var tip = Text(string.Join("    ", fields), 12, Brushes.White);
        if (tip.Width > ActualWidth - 24)
            tip = Text(string.Join("\n", fields), 12, Brushes.White);
        tip.MaxTextWidth = ActualWidth - 24;
        tip.MaxLineCount = 3;
        return tip;
    }

    private void DrawHover(DrawingContext dc, Point mouse)
    {
        int hit = -1;
        double best = double.MaxValue;
        for (int i = 0; i < _hits.Count; i++)
        {
            var pt = _hits[i].Position;
            double dx = Math.Abs(pt.X - mouse.X);
            if (dx > 18) continue;
            double score = dx + Math.Abs(pt.Y - mouse.Y) * 0.14;
            if (score >= best) continue;
            best = score;
            hit = i;
        }
        if (hit < 0) return;
        var (at, p, marker) = _hits[hit];
        var tip = Tooltip(p, marker);
        double w = tip.Width + 18, h = tip.Height + 10;
        double x = at.X + w + 12 < ActualWidth ? at.X + 12 : Math.Max(0, at.X - w - 12);
        double y = h <= _plot.Height
            ? Math.Clamp(at.Y - h / 2, _plot.Top, _plot.Bottom - h)
            : (ActualHeight - h) / 2;
        dc.DrawLine(MarkPen, new Point(at.X, _plot.Top), new Point(at.X, _plot.Bottom));
        if (!marker && !_rssi && p.Failed)
            dc.DrawEllipse(null, new Pen(CrossPen.Brush, 1), at, 5.5, 5.5);
        else
            dc.DrawEllipse(Brushes.White, new Pen(Dark, 1.4), at, 3.5, 3.5);
        dc.DrawRoundedRectangle(Dark, null, new Rect(x, y, w, h), 6, 6);
        dc.DrawText(tip, new Point(x + 9, y + 5));
    }
}

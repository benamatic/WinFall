using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Interop;
using System.Windows.Shapes;
using System.Windows.Threading;
using Brush = System.Windows.Media.Brush;
using Brushes = System.Windows.Media.Brushes;
using Color = System.Windows.Media.Color;
using ColorConverter = System.Windows.Media.ColorConverter;
using Rectangle = System.Windows.Shapes.Rectangle;

namespace WinFall.WindowsShell;

/// <summary>
/// Transparent, click-through, capture-excluded visual layer. It never owns
/// input focus or target selection; it only renders validated previews.
/// </summary>
public partial class ClickThroughOverlayWindow : Window
{
    private const int GwlExStyle = -20;
    private const int WsExTransparent = 0x20;
    private const int WsExLayered = 0x80000;
    private const int WsExNoActivate = 0x08000000;
    private const int WsExToolWindow = 0x80;
    private const int WmDpiChanged = 0x02E0;
    private const uint WdaExcludeFromCapture = 0x11;
    private readonly CompanionMarkStore _marks = new();
    private readonly DispatcherTimer _markTimer = new() { Interval = TimeSpan.FromMilliseconds(250) };

    public ClickThroughOverlayWindow()
    {
        InitializeComponent();
        Loaded += OnLoaded;
        SourceInitialized += OnSourceInitialized;
        Deactivated += (_, _) => { };
        _markTimer.Tick += (_, _) =>
        {
            if (_marks.Expire(DateTimeOffset.UtcNow)) RenderMarks();
            if (_marks.Marks.Count == 0) _markTimer.Stop();
        };
        Closed += (_, _) => _markTimer.Stop();
    }

    public void SetState(OverlayState state, string? safetyTarget, string? detail = null)
    {
        OverlayStateText.Text = state.DisplayName();
        OverlayDetailText.Text = detail ?? "";
        if (state is OverlayState.Thinking or OverlayState.Working)
            ReplyText.Visibility = Visibility.Collapsed;
        var previewAvailable = SafetyTargetPreview.TryParse(safetyTarget, out var preview);
        SafetyTargetText.Text = previewAvailable
            ? $"Safety target preview: {preview!.Label}"
            : "Safety target: none selected (preview format x,y,width,height | label)";
        StateCard.Visibility = Visibility.Visible;
        if (previewAvailable)
        {
            ShowTargetPreview(preview!);
        }
        else
        {
            ClearTargetPreview();
        }
    }

    public void HideOverlay() => Hide();

    public void ShowReply(string text)
    {
        ReplyText.Text = text.Length <= 300 ? text : text[..300] + "…";
        ReplyText.Visibility = Visibility.Visible;
    }

    public void ShowMark(CompanionMark mark)
    {
        if (mark.Shape == "answer" && mark.Rect is null && mark.Points.Count == 0 && mark.Clip.Count == 0)
        {
            if (mark.Label is { } answer) ShowReply(answer);
            return;
        }
        _marks.Apply(mark, DateTimeOffset.UtcNow);
        RenderMarks();
        _markTimer.Start();
    }

    public void ClearMarks()
    {
        _marks.Clear();
        GuideCanvas.Children.Clear();
        _markTimer.Stop();
    }

    public void ClearCompanionAnnotations()
    {
        ClearMarks();
        ClearTargetPreview();
        ReplyText.Text = "";
        ReplyText.Visibility = Visibility.Collapsed;
    }

    private System.Windows.Point ScreenPoint(CompanionPoint point) =>
        GuideCanvas.PointFromScreen(new System.Windows.Point(point.X, point.Y));

    private void RenderMarks()
    {
        if (!IsLoaded) return;
        GuideCanvas.Children.Clear();
        foreach (var mark in _marks.Marks)
        {
            try { RenderMark(mark); }
            catch (InvalidOperationException) { }
            catch (ArgumentException) { }
        }
    }

    private void RenderMark(CompanionMark mark)
    {
        var layer = new Canvas { Width = GuideCanvas.ActualWidth, Height = GuideCanvas.ActualHeight };
        if (mark.Clip.Count > 0)
        {
            var geometry = new GeometryGroup { FillRule = FillRule.Nonzero };
            foreach (var physicalClip in mark.Clip)
            {
                var a = ScreenPoint(new(physicalClip.X, physicalClip.Y));
                var b = ScreenPoint(new(physicalClip.X + physicalClip.Width, physicalClip.Y + physicalClip.Height));
                geometry.Children.Add(new RectangleGeometry(new Rect(a, b)));
            }
            layer.Clip = geometry;
        }
        GuideCanvas.Children.Add(layer);
        var color = Colors.Gold;
        if (mark.Color is { Length: <= 24 } name)
        {
            try { if (ColorConverter.ConvertFromString(name) is Color parsed) color = parsed; }
            catch (FormatException) { }
        }
        if (mark.Kind == "safety-preview") color = Colors.Cyan;
        var brush = new SolidColorBrush(color);
        var points = mark.Points.Select(ScreenPoint).ToArray();
        Rect? rect = null;
        if (mark.Rect is { } physical)
        {
            var a = ScreenPoint(new(physical.X, physical.Y));
            var b = ScreenPoint(new(physical.X + physical.Width, physical.Y + physical.Height));
            rect = new Rect(a, b);
        }
        var anchor = points.FirstOrDefault();
        if (points.Length == 0 && mark.Clip.Count > 0)
            anchor = ScreenPoint(new(mark.Clip[0].X, mark.Clip[0].Y));
        if (rect is { } area)
            anchor = area.TopLeft;
        if (mark.Kind is "point" or "safety-preview")
        {
            var center = points.Length > 0 ? points[0] : rect!.Value.TopLeft + new Vector(rect.Value.Width / 2, rect.Value.Height / 2);
            var diameter = 36.0;
            AddShape(layer, new Ellipse { Stroke = brush, StrokeThickness = 3 },
                new Rect(center.X - diameter / 2, center.Y - diameter / 2, diameter, diameter));
            AddShape(layer, new Ellipse { Fill = brush }, new Rect(center.X - 3, center.Y - 3, 6, 6));
            if (mark.Kind == "safety-preview" && rect is { Width: > 0, Height: > 0 } target)
                AddShape(layer, new Rectangle { Stroke = brush, StrokeThickness = 2, StrokeDashArray = [4, 2] }, target);
            anchor = new System.Windows.Point(center.X + 21, center.Y + 8);
        }
        else if (mark.Shape is "box" or "highlight" or "circle" or "ellipse")
        {
            if (rect is { Width: > 0, Height: > 0 } bounds)
            {
                Shape shape = mark.Shape is "circle" or "ellipse" ? new Ellipse() : new Rectangle();
                shape.Stroke = brush;
                shape.StrokeThickness = mark.Width;
                if (mark.Shape == "highlight")
                    shape.Fill = new SolidColorBrush(Color.FromArgb(55, color.R, color.G, color.B));
                AddShape(layer, shape, bounds);
            }
        }
        else if (mark.Shape is "line" or "arrow" or "stroke" or "pen" or "marker")
        {
            if (points.Length < 2 && rect is { } span)
                points = [span.TopLeft, span.BottomRight];
            if (points.Length >= 2)
            {
                var line = new Polyline
                {
                    Points = new PointCollection(points), Stroke = brush,
                    StrokeThickness = mark.Width, StrokeEndLineCap = PenLineCap.Round,
                    StrokeStartLineCap = PenLineCap.Round, StrokeLineJoin = PenLineJoin.Round
                };
                if (mark.Shape == "marker") line.Opacity = 0.55;
                layer.Children.Add(line);
                if (mark.Shape == "arrow")
                    AddArrowHead(layer, points[^2], points[^1], brush);
                anchor = points[^1];
            }
        }
        if (!string.IsNullOrWhiteSpace(mark.Label))
            AddGuideLabel(layer, mark.Label, anchor, brush);
    }

    private static void AddShape(Canvas layer, Shape shape, Rect bounds)
    {
        shape.Width = bounds.Width;
        shape.Height = bounds.Height;
        Canvas.SetLeft(shape, bounds.X);
        Canvas.SetTop(shape, bounds.Y);
        layer.Children.Add(shape);
    }

    private static void AddArrowHead(Canvas layer, System.Windows.Point from, System.Windows.Point to, Brush brush)
    {
        var direction = to - from;
        if (direction.Length < 1) return;
        direction.Normalize();
        var side = new Vector(-direction.Y, direction.X);
        var arrow = new Polygon
        {
            Fill = brush,
            Points = new PointCollection([to, to - direction * 16 + side * 7, to - direction * 16 - side * 7])
        };
        layer.Children.Add(arrow);
    }

    private void AddGuideLabel(Canvas layer, string text, System.Windows.Point anchor, Brush accent)
    {
        var box = new Border
        {
            Padding = new Thickness(7),
            CornerRadius = new CornerRadius(5),
            Background = new SolidColorBrush(Color.FromArgb(235, 23, 32, 45)),
            BorderBrush = accent, BorderThickness = new Thickness(1),
            Child = new TextBlock { Text = text, Foreground = Brushes.White, TextWrapping = TextWrapping.Wrap, MaxWidth = 385 }
        };
        box.Measure(new System.Windows.Size(double.PositiveInfinity, double.PositiveInfinity));
        Canvas.SetLeft(box, Math.Clamp(anchor.X, 0, Math.Max(0, GuideCanvas.ActualWidth - box.DesiredSize.Width)));
        Canvas.SetTop(box, Math.Clamp(anchor.Y, 0, Math.Max(0, GuideCanvas.ActualHeight - box.DesiredSize.Height)));
        layer.Children.Add(box);
    }

    public void ClearTargetPreview()
    {
        TargetHighlight.Visibility = Visibility.Collapsed;
        TargetCircle.Visibility = Visibility.Collapsed;
        TargetArrow.Visibility = Visibility.Collapsed;
        TargetArrowHead.Visibility = Visibility.Collapsed;
        TargetLabelBorder.Visibility = Visibility.Collapsed;
    }

    private void ShowTargetPreview(SafetyTargetPreview preview)
    {
        Canvas.SetLeft(TargetHighlight, preview.X);
        Canvas.SetTop(TargetHighlight, preview.Y);
        TargetHighlight.Width = preview.Width;
        TargetHighlight.Height = preview.Height;
        TargetHighlight.Visibility = Visibility.Visible;

        var diameter = Math.Min(preview.Width, preview.Height) + 28;
        Canvas.SetLeft(TargetCircle, preview.X + (preview.Width - diameter) / 2);
        Canvas.SetTop(TargetCircle, preview.Y + (preview.Height - diameter) / 2);
        TargetCircle.Width = diameter;
        TargetCircle.Height = diameter;
        TargetCircle.Visibility = Visibility.Visible;

        var start = new System.Windows.Point(preview.X + preview.Width / 2, Math.Max(0, preview.Y - 70));
        var end = new System.Windows.Point(preview.X + preview.Width / 2, preview.Y + 2);
        TargetArrow.X1 = start.X;
        TargetArrow.Y1 = start.Y;
        TargetArrow.X2 = end.X;
        TargetArrow.Y2 = end.Y;
        TargetArrow.Visibility = Visibility.Visible;
        TargetArrowHead.Points = new PointCollection
        {
            new(end.X, end.Y),
            new(end.X - 9, end.Y - 16),
            new(end.X + 9, end.Y - 16)
        };
        TargetArrowHead.Visibility = Visibility.Visible;

        TargetLabel.Text = preview.Label;
        TargetLabelBorder.Measure(new System.Windows.Size(double.PositiveInfinity, double.PositiveInfinity));
        Canvas.SetLeft(TargetLabelBorder, preview.X);
        Canvas.SetTop(TargetLabelBorder, Math.Max(0, preview.Y - 112));
        TargetLabelBorder.Visibility = Visibility.Visible;
    }

    private void OnLoaded(object sender, RoutedEventArgs e)
    {
        if (PresentationSource.FromVisual(this) is not HwndSource source)
        {
            return;
        }

        var style = GetWindowLongPtr(source.Handle, GwlExStyle).ToInt64();
        style |= WsExTransparent | WsExLayered | WsExNoActivate | WsExToolWindow;
        SetWindowLongPtr(source.Handle, GwlExStyle, new IntPtr(style));
        SetWindowDisplayAffinity(source.Handle, WdaExcludeFromCapture);
    }

    private void OnSourceInitialized(object? sender, EventArgs e)
    {
        if (PresentationSource.FromVisual(this) is HwndSource source)
        {
            source.AddHook(WindowMessageHook);
        }
    }

    private IntPtr WindowMessageHook(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WmDpiChanged)
        {
            Left = SystemParameters.VirtualScreenLeft;
            Top = SystemParameters.VirtualScreenTop;
            Width = SystemParameters.VirtualScreenWidth;
            Height = SystemParameters.VirtualScreenHeight;
            Dispatcher.BeginInvoke(RenderMarks);
        }

        return IntPtr.Zero;
    }

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    private static extern IntPtr GetWindowLongPtr(IntPtr hWnd, int nIndex);

    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")]
    private static extern IntPtr SetWindowLongPtr(IntPtr hWnd, int nIndex, IntPtr dwNewLong);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint affinity);
}

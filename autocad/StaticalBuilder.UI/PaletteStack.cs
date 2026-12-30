using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;

namespace StaticalBuilder.UI;

/// <summary>
/// The picture of the stack of the one selected column, in the Connections group of the palette: an elevation, bottom to
/// top, drawn on a WPF canvas from the steps the core wrote for the column (ConnectionReport.Stack, SD1 step 2,
/// ecad::structural::connect), with no query of its own. The footing (or what the lowest column rests on), then one
/// rectangle for the column of each floor: its width is the section's B to one scale for the whole stack, its height the
/// floor's height (the levels it spans). The floor name and level stand to the left of the column, its section and
/// bars to the right; the selected column's own segment is in the accent colour and a click on the segment of another
/// floor selects that column in the drawing. A section or bars that differ from the column below are marked with a
/// diamond on the joint and in the pending colour. At each floor top a line is the slab level, a band its thickness and
/// short stubs the beams that frame in. Under the picture: the hint when the drawing has no floors table, and in red
/// every issue the core reports for the column. A line of text that does not fit the height of its segment is left out,
/// never drawn over another. The brushes are the shared tokens of <see cref="PaletteTheme"/>, so a theme switch repaints
/// the picture in place. Drafting only: no ACI 318-25 clause applies.
/// </summary>
internal sealed class PaletteStack
{
    private const double LeftWidth = 54;
    private const double CentreWidth = 84;
    private const double RightGap = 6;
    private const double MinDrawWidth = 120;
    private const double MaxColumnWidth = 44;
    private const double MinColumnWidth = 14;
    private const double StubLength = 16;
    private const double LineHeight = 14;
    private const double Pad = 6;
    private const double MinSegment = 28;
    private const double DefaultSegment = 54;
    private const double MaxTotal = 360;
    private const double PixelsPerMetre = 22;
    private const double FootingHeight = 12;
    private const double FootingOverhang = 14;
    private const double CaptionHeight = 18;
    private const double MarkerSize = 10;
    private const string Hint = "Fill the floors in the Floors window to see the stack";

    /// <summary>The picture with its hint and warnings; collapsed when there is nothing to draw.</summary>
    internal readonly StackPanel View = new() { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 2, 0, 4) };
    private readonly Canvas canvas = new() { ClipToBounds = true, SnapsToDevicePixels = true };
    private readonly StackPanel notes = new();
    private readonly Action<string> select;
    private ConnectionReport? report;
    private double drawnWidth;

    /// <param name="select">Called with the hex handle of the column whose segment was clicked.</param>
    internal PaletteStack(Action<string> select)
    {
        this.select = select;
        AutomationProperties.SetName(canvas, "Column stack picture");
        AutomationProperties.SetAutomationId(canvas, "ColumnStackPicture");
        canvas.SizeChanged += (_, args) =>
        {
            if (report is not null && Math.Abs(args.NewSize.Width - drawnWidth) > 0.5)
            {
                Draw(report, args.NewSize.Width);
            }
        };
        View.Children.Add(canvas);
        View.Children.Add(notes);
    }

    /// <summary>Draws the stack of the column the report is about. Returns false (and hides the picture) when the
    /// report is not a column's, or the column is outside every floor so it has no stack.</summary>
    internal bool Show(ConnectionReport? next)
    {
        if (next is null || next.Kind != "column" || next.Stack.All(step => step.Footing))
        {
            report = null;
            View.Visibility = Visibility.Collapsed;
            canvas.Children.Clear();
            notes.Children.Clear();
            return false;
        }
        report = next;
        Draw(next, canvas.ActualWidth > 0 ? canvas.ActualWidth : LeftWidth + CentreWidth + 108);
        View.Visibility = Visibility.Visible;
        return true;
    }

    private void Draw(ConnectionReport source, double width)
    {
        drawnWidth = width;
        canvas.Children.Clear();
        notes.Children.Clear();
        List<ConnectionStep> floors = source.Stack.Where(step => !step.Footing).ToList();
        ConnectionStep? footing = source.Stack.FirstOrDefault(step => step.Footing);
        // The segments from the top: the height of each in pixels, to one scale when every floor's levels are known.
        double[] metres = floors.Select(step => step.Level is double roof && step.Bottom is double floor ? roof - floor : 0)
            .ToArray();
        bool scaled = metres.All(height => height > 0);
        double scale = scaled ? Math.Min(PixelsPerMetre, MaxTotal / metres.Sum()) : PixelsPerMetre;
        double[] heights = floors.Select((_, index) => scaled ? Math.Max(MinSegment, metres[index] * scale) : DefaultSegment)
            .ToArray();
        // One scale for the widths of the whole stack: the widest B is MaxColumnWidth.
        double widest = floors.Max(step => step.WidthCm ?? 0);
        double[] widths = floors.Select(step => step.WidthCm is double b && widest > 0
            ? Maths.Clamp(b / widest * MaxColumnWidth, MinColumnWidth, MaxColumnWidth)
            : MaxColumnWidth * 0.6).ToArray();
        double centre = LeftWidth + CentreWidth / 2;
        double rightX = LeftWidth + CentreWidth + RightGap;
        double rightWidth = Math.Max(0, width - rightX - 2);
        double bandHalf = MaxColumnWidth / 2 + StubLength;
        bool narrow = width < MinDrawWidth;

        double top = Pad;
        double[] tops = new double[floors.Count];
        for (int row = 0; row < floors.Count; row++)
        {
            int index = floors.Count - 1 - row;
            tops[index] = top;
            top += heights[index];
        }
        double bottomY = top;
        double total = bottomY + (footing is not null ? FootingHeight + 2 : source.FloorsDefined ? CaptionHeight : 0) + Pad;
        canvas.Height = total;
        DrawNotes(source);
        if (narrow)
        {
            canvas.Height = 0;
            return;
        }

        // The slab level line, the slab band and the beam stubs at the top of each floor's column, under the column.
        for (int index = 0; index < floors.Count; index++)
        {
            ConnectionStep step = floors[index];
            double y = tops[index];
            if (step.SlabCm is double slab)
            {
                double band = Maths.Clamp(slab * scale / 100, 2, 8);
                Add(new Rectangle { Width = bandHalf * 2, Height = Math.Min(band, heights[index] / 2), Fill = PaletteTheme.InkMuted, Opacity = 0.3 },
                    centre - bandHalf, y);
            }
            Add(new Line { X1 = centre - bandHalf, X2 = centre + bandHalf, Y1 = y, Y2 = y, Stroke = PaletteTheme.InkMuted, StrokeThickness = 1, StrokeDashArray = new DoubleCollection { 3, 2 }, Opacity = 0.8, IsHitTestVisible = false }, 0, 0);
            DrawStubs(step, centre, widths[index], y, heights[index], scale);
        }

        // The column of each floor.
        for (int index = 0; index < floors.Count; index++)
        {
            DrawSegment(floors[index], centre - widths[index] / 2, tops[index], widths[index], heights[index], index, width);
        }

        // Where the section or the bars change from the floor below: a diamond on the joint.
        for (int index = 1; index < floors.Count; index++)
        {
            ConnectionStep upper = floors[index];
            if (upper.SectionChanged || upper.BarsChanged)
            {
                DrawMarker(floors[index - 1], upper, centre, tops[index - 1]);
            }
        }

        // What the lowest column stands on.
        if (footing is not null)
        {
            Add(new Rectangle
            {
                Width = MaxColumnWidth + FootingOverhang * 2,
                Height = FootingHeight,
                Fill = PaletteTheme.InkMuted,
                Opacity = 0.45,
                ToolTip = "Footing"
            }, centre - MaxColumnWidth / 2 - FootingOverhang, bottomY);
            // A drawn footing shows its name, its depth and its top and underside (T.O.F, B.O.F); the plain footing, the
            // founding level, which is the top of the footing.
            Label(footing.FootingName ?? "Footing", 2, bottomY - 1, LeftWidth - 4, PaletteTheme.Ink, bold: true);
            string founded = footing.Level is double level ? "T.O.F " + LevelText(level) : "level not set";
            if (footing.FootingBottom is double bottom)
            {
                founded += ", B.O.F " + LevelText(bottom);
            }
            if (footing.FootingDepthCm is double depth)
            {
                founded = depth.ToString("0.##", System.Globalization.CultureInfo.InvariantCulture) + " cm deep, " + founded;
            }
            Label(founded, rightX, bottomY - 1, rightWidth, PaletteTheme.InkMuted);
        }
        else if (source.FloorsDefined)
        {
            ConnectionStep lowest = floors[0];
            Add(new Line { X1 = centre - MaxColumnWidth / 2 - 6, X2 = centre + MaxColumnWidth / 2 + 6, Y1 = 0, Y2 = 0, Stroke = PaletteTheme.InkMuted, StrokeThickness = 1, StrokeDashArray = new DoubleCollection { 3, 2 }, IsHitTestVisible = false }, 0, bottomY);
            string caption = lowest.State == "Planted" ? "Planted: rests on a beam" : "Nothing below: starts here";
            Label(caption, 2, bottomY + 3, width - 4, PaletteTheme.InkMuted, italic: true);
        }
    }

    // The hint for a drawing with no floors table, and every issue the core reports for the column, in red.
    private void DrawNotes(ConnectionReport source)
    {
        if (!source.FloorsDefined)
        {
            var hint = new TextBlock
            {
                Text = Hint,
                FontSize = PaletteTheme.SmallFontSize,
                Foreground = PaletteTheme.InkMuted,
                FontStyle = FontStyles.Italic,
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 2, 0, 0)
            };
            AutomationProperties.SetName(hint, "Column stack hint");
            notes.Children.Add(hint);
        }
        foreach (string issue in source.Issues)
        {
            var line = new TextBlock
            {
                Text = issue,
                FontSize = PaletteTheme.SmallFontSize,
                Foreground = PaletteTheme.Error,
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 2, 0, 0)
            };
            AutomationProperties.SetName(line, "Column stack warning: " + issue);
            notes.Children.Add(line);
        }
    }

    // One floor's column: the rectangle (the accent colour when it is the selected column, a click selects it when it
    // is another), its floor name and level on the left, its section, bars and state on the right. A line that does not
    // fit the height is left out.
    private void DrawSegment(ConnectionStep step, double x, double y, double width, double height, int index,
        double canvasWidth)
    {
        bool own = step.Own;
        string section = step.Section ?? "?";
        string description = $"{step.Label}, section {section}" + (step.Bars is string barText ? ", bars " + barText : ", no bars")
            + (step.Level is double level ? ", level " + LevelText(level) : string.Empty)
            + (step.Bottom is double bottom ? ", from " + LevelText(bottom) : string.Empty);
        var body = new Rectangle
        {
            Width = width,
            Height = height,
            Fill = own ? PaletteTheme.Accent : PaletteTheme.Field,
            Stroke = own ? PaletteTheme.Accent : PaletteTheme.Border,
            StrokeThickness = own ? 2 : 1,
            ToolTip = own ? description + " (selected column)" : description + ". Click to select this column.",
            Cursor = !own && step.Handle is not null ? Cursors.Hand : null
        };
        AutomationProperties.SetName(body, "Column stack segment " + description + (own ? ", selected" : string.Empty));
        AutomationProperties.SetAutomationId(body, "ColumnStackSegment" + index.ToString(CultureInfo.InvariantCulture));
        if (!own && step.Handle is string handle)
        {
            body.MouseEnter += (_, _) => body.Stroke = PaletteTheme.BorderStrong;
            body.MouseLeave += (_, _) => body.Stroke = PaletteTheme.Border;
            body.MouseLeftButtonUp += (_, args) =>
            {
                select(handle);
                args.Handled = true;
            };
        }
        Add(body, x, y);

        int lines = (int)((height - 4) / LineHeight);
        double rightX = LeftWidth + CentreWidth + RightGap;
        double rightWidth = Math.Max(0, canvasWidth - rightX - 2);
        Brush nameBrush = own ? PaletteTheme.Accent : PaletteTheme.Ink;
        var left = new List<(string Text, Brush Brush, bool Bold, bool Italic)> { (step.Label, nameBrush, true, false) };
        if (step.Level is double top)
        {
            left.Add((LevelText(top), PaletteTheme.InkMuted, false, false));
        }
        var right = new List<(string Text, Brush Brush, bool Bold, bool Italic)>
        {
            (section, step.SectionChanged ? PaletteTheme.Guide : PaletteTheme.Ink, true, false),
            step.Bars is string barsText
                ? (barsText, step.BarsChanged ? PaletteTheme.Guide : PaletteTheme.Ink, false, false)
                : ("no bars", PaletteTheme.InkMuted, false, true)
        };
        if (step.State is string state && state != "Continuous")
        {
            right.Add((state, PaletteTheme.InkMuted, false, true));
        }
        for (int line = 0; line < lines && line < left.Count; line++)
        {
            (string leftText, Brush brush, bool bold, bool italic) = left[line];
            Label(leftText, 2, y + 2 + line * LineHeight, LeftWidth - 4, brush, bold, italic);
        }
        for (int line = 0; line < lines && line < right.Count; line++)
        {
            (string rightText, Brush brush, bool bold, bool italic) = right[line];
            Label(rightText, rightX, y + 2 + line * LineHeight, rightWidth, brush, bold, italic);
        }
    }

    // The beams that frame in at the top of the floor: a beam that ends at the column is one stub, on alternate sides
    // (the side is not known to the core); a beam that passes through is a stub on both. Each hangs from the level line
    // as deep as the beam, to the scale of the floor heights.
    private void DrawStubs(ConnectionStep step, double centre, double width, double y, double height, double scale)
    {
        var left = new List<ConnectionBeam>();
        var right = new List<ConnectionBeam>();
        int ended = 0;
        foreach (ConnectionBeam beam in step.Beams)
        {
            if (!beam.Ends)
            {
                left.Add(beam);
                right.Add(beam);
            }
            else if (ended++ % 2 == 0)
            {
                left.Add(beam);
            }
            else
            {
                right.Add(beam);
            }
        }
        foreach ((List<ConnectionBeam> side, double x) in new[] { (left, centre - width / 2 - StubLength), (right, centre + width / 2) })
        {
            if (side.Count == 0)
            {
                continue;
            }
            double depth = Maths.Clamp(side.Max(beam => beam.DepthCm) * scale / 100, 4, height * 0.8);
            string names = string.Join("; ", side.Select(beam => $"{beam.Label} ({(beam.Ends ? "ends here" : "passes through")})"));
            var stub = new Rectangle
            {
                Width = StubLength,
                Height = depth,
                Fill = PaletteTheme.InkMuted,
                Opacity = 0.6,
                Stroke = PaletteTheme.InkMuted,
                StrokeThickness = 1,
                ToolTip = $"{step.Label}: beams {names}"
            };
            AutomationProperties.SetName(stub, $"Column stack beams on {step.Label}: {names}");
            Add(stub, x, y);
        }
    }

    // The diamond on the joint between two floors where the section or the bars change, with what they change from.
    private void DrawMarker(ConnectionStep lower, ConnectionStep upper, double centre, double joint)
    {
        var changes = new List<string>();
        if (upper.SectionChanged)
        {
            changes.Add($"section {lower.Section ?? "?"} ({lower.Label}) to {upper.Section ?? "?"} ({upper.Label})");
        }
        if (upper.BarsChanged)
        {
            changes.Add($"bars {lower.Bars ?? "none"} ({lower.Label}) to {upper.Bars ?? "none"} ({upper.Label})");
        }
        string text = "Changes at " + upper.Label + ": " + string.Join("; ", changes);
        var marker = new Polygon
        {
            Points = new PointCollection
            {
                new Point(MarkerSize / 2, 0), new Point(MarkerSize, MarkerSize / 2),
                new Point(MarkerSize / 2, MarkerSize), new Point(0, MarkerSize / 2)
            },
            Fill = PaletteTheme.Guide,
            Stroke = PaletteTheme.Surface,
            StrokeThickness = 1,
            ToolTip = text
        };
        AutomationProperties.SetName(marker, "Column stack " + text);
        Add(marker, centre - MarkerSize / 2, joint - MarkerSize / 2);
    }

    private void Label(string text, double x, double y, double width, Brush brush, bool bold = false, bool italic = false)
    {
        if (width < 12)
        {
            return;
        }
        var block = new TextBlock
        {
            Text = text,
            Width = width,
            Foreground = brush,
            FontSize = PaletteTheme.SmallFontSize,
            FontWeight = bold ? FontWeights.SemiBold : FontWeights.Normal,
            FontStyle = italic ? FontStyles.Italic : FontStyles.Normal,
            TextTrimming = TextTrimming.CharacterEllipsis,
            TextWrapping = TextWrapping.NoWrap,
            ToolTip = text,
            IsHitTestVisible = false
        };
        Add(block, x, y);
    }

    private void Add(UIElement element, double x, double y)
    {
        Canvas.SetLeft(element, x);
        Canvas.SetTop(element, y);
        canvas.Children.Add(element);
    }

    // A level in metres the way the plans write it: +3.20.
    private static string LevelText(double metres) => metres.ToString("+0.00;-0.00;+0.00", CultureInfo.InvariantCulture);
}

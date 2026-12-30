using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;

namespace StaticalBuilder.UI;

/// <summary>
/// The plan picture of the one selected footing in the Connections section (engineer 2026-11-17: «لازم يكون في شكل في
/// البروبرتيز مرسوم فيه القاعدة والأبعاد ... بيوري له انهي بعد اتصفر»): the footing to scale with B left to right and
/// L bottom to top, its columns filled, and on each side a box with the projection from the column face to the footing
/// edge in cm (ecad::modules::structure::footing::projections). A side taken to 0 is a neighbour side: its edge is drawn
/// thick in the error colour, and the neighbour text the core wrote ("Corner neighbour footing (left and top sides)")
/// is under the picture. A box sends "Left=50" on Enter or when it loses focus with a changed value; the core moves that
/// one edge and the palette refreshes from the drawing. Drafting only: no ACI 318-25 clause applies.
/// </summary>
internal sealed class PaletteFootingPlan
{
    private static readonly string[] Sides = { "Left", "Right", "Bottom", "Top" };
    private const double Width = 248;
    private const double Height = 200;
    private const double SideRoom = 50;   // the left and right boxes
    private const double EndRoom = 26;    // the top and bottom boxes
    private const double BoxWidth = 44;
    private const double BoxHeight = 20;
    private const double FlushCm = 0.5;   // footing::FLUSH_CM

    internal readonly StackPanel View = new() { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 2, 0, 4) };
    private readonly Canvas canvas = new() { Width = Width, Height = Height, HorizontalAlignment = HorizontalAlignment.Left };
    private readonly TextBlock note = new()
    {
        FontSize = PaletteTheme.SmallFontSize,
        TextWrapping = TextWrapping.Wrap,
        Margin = new Thickness(0, 2, 0, 0)
    };
    private readonly Action<string> edit;

    /// <param name="edit">Sends one projection edit, "Left=50", to the selected footing.</param>
    internal PaletteFootingPlan(Action<string> edit)
    {
        this.edit = edit;
        View.Children.Add(canvas);
        View.Children.Add(note);
    }

    /// <summary>Draws the plan; false (and hidden) when there is none to draw.</summary>
    internal bool Show(FootingPlan? plan)
    {
        canvas.Children.Clear();
        if (plan is null || plan.BCm <= 0 || plan.LCm <= 0)
        {
            View.Visibility = Visibility.Collapsed;
            return false;
        }
        double scale = Math.Min((Width - 2 * SideRoom) / plan.BCm, (Height - 2 * EndRoom) / plan.LCm);
        double cx = Width / 2, cy = Height / 2;
        Point At(double x, double y) => new(cx + x * scale, cy - y * scale);
        double halfB = plan.BCm / 2, halfL = plan.LCm / 2;
        Point low = At(-halfB, halfL), high = At(halfB, -halfL);
        var outline = new Rectangle
        {
            Width = high.X - low.X,
            Height = high.Y - low.Y,
            Stroke = PaletteTheme.Ink,
            StrokeThickness = 1,
            Fill = PaletteTheme.Field
        };
        Add(outline, low.X, low.Y);
        foreach (IReadOnlyList<(double X, double Y)> ring in plan.Columns)
        {
            var column = new Polygon { Fill = PaletteTheme.InkMuted, Stroke = PaletteTheme.Ink, StrokeThickness = 1 };
            foreach ((double x, double y) in ring)
            {
                column.Points.Add(At(x, y));
            }
            canvas.Children.Add(column);
        }
        IReadOnlyList<double>? projections = plan.Projections is { Count: 4 } p ? p : null;
        // The four edges: left, right, bottom, top, each with its box outside it.
        (Point From, Point To, double BoxX, double BoxY)[] edges =
        {
            (At(-halfB, -halfL), At(-halfB, halfL), low.X - BoxWidth - 3, cy - BoxHeight / 2),
            (At(halfB, -halfL), At(halfB, halfL), high.X + 3, cy - BoxHeight / 2),
            (At(-halfB, -halfL), At(halfB, -halfL), cx - BoxWidth / 2, high.Y + 3),
            (At(-halfB, halfL), At(halfB, halfL), cx - BoxWidth / 2, low.Y - BoxHeight - 3)
        };
        for (int side = 0; side < 4; side++)
        {
            bool flush = projections is not null && projections[side] < FlushCm;
            if (flush)
            {
                canvas.Children.Add(new Line
                {
                    X1 = edges[side].From.X, Y1 = edges[side].From.Y,
                    X2 = edges[side].To.X, Y2 = edges[side].To.Y,
                    Stroke = PaletteTheme.Error,
                    StrokeThickness = 3
                });
            }
            if (projections is not null)
            {
                Add(Box(side, projections[side], flush), edges[side].BoxX, edges[side].BoxY);
            }
        }
        note.Text = plan.Neighbour ?? (projections is null ? "No column inside this footing" : string.Empty);
        note.Foreground = plan.Neighbour is null ? PaletteTheme.InkMuted : PaletteTheme.Error;
        note.Visibility = note.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        View.Visibility = Visibility.Visible;
        return true;
    }

    // One projection box: the cm value, red when the side is flush; a changed value goes to the core.
    private TextBox Box(int side, double cm, bool flush)
    {
        // A side taken to 0 comes back from the core as -0 (a rounded tiny negative); the box shows 0, not "-0".
        string shown = (Math.Abs(cm) < 0.05 ? 0.0 : cm).ToString("0.#", CultureInfo.InvariantCulture);
        var box = new TextBox
        {
            Style = PaletteTheme.TextBoxStyle,
            Text = shown,
            Width = BoxWidth,
            Height = BoxHeight,
            FontSize = PaletteTheme.SmallFontSize,
            HorizontalContentAlignment = HorizontalAlignment.Center,
            Foreground = flush ? PaletteTheme.Error : PaletteTheme.Ink,
            ToolTip = $"{Sides[side]} projection from the column face (cm); 0 makes this side a neighbour side"
        };
        void Commit()
        {
            string text = box.Text.Trim();
            if (text == shown)
            {
                return;
            }
            if (!double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double value) || value < 0)
            {
                box.Text = shown;
                return;
            }
            shown = text;
            edit($"{Sides[side]}={text}");
        }
        box.KeyDown += (_, e) =>
        {
            if (e.Key == Key.Enter)
            {
                Commit();
                e.Handled = true;
            }
            else if (e.Key == Key.Escape)
            {
                box.Text = shown;
                e.Handled = true;
            }
        };
        box.LostKeyboardFocus += (_, _) => Commit();
        return box;
    }

    private void Add(UIElement element, double x, double y)
    {
        Canvas.SetLeft(element, x);
        Canvas.SetTop(element, y);
        canvas.Children.Add(element);
    }
}

using System;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using AcColor = Autodesk.AutoCAD.Colors.Color;
using AcColorMethod = Autodesk.AutoCAD.Colors.ColorMethod;

namespace StaticalBuilder.UI;

/// <summary>
/// The colour rows of the Style group (StyleColour, StyleHatchColour): the usual TextBox that takes an ACI number
/// (1 to 255) or "r,g,b", plus a swatch of the colour it holds at the left of the box and a "..." button at the right
/// that opens AutoCAD's colour dialog. The dialog's answer goes to the core as the same text a person could type, so
/// the core stays the only judge of what a colour is. This class holds the parts that are not WPF row plumbing.
/// </summary>
internal static class PaletteColour
{
    internal const double SwatchSize = 14;
    internal const string ButtonTip = "Choose colour";

    /// <summary>Whether the core's field id is one of the two colour rows.</summary>
    internal static bool IsColourField(string field) => field is "StyleColour" or "StyleHatchColour";

    /// <summary>
    /// The colour a typed text stands for: "3" (an ACI number, 1 to 255) or "r,g,b" (three numbers, 0 to 255). Anything
    /// else is not a colour here, and the swatch shows nothing for it; the core still reads the text itself on Enter.
    /// </summary>
    internal static bool TryParse(string text, out AcColor colour)
    {
        colour = null!;
        string[] parts = text.Split(',');
        if (parts.Length == 1 && TryByte(parts[0], 1, 255, out int index))
        {
            colour = AcColor.FromColorIndex(AcColorMethod.ByAci, (short)index);
            return true;
        }

        if (parts.Length == 3
            && TryByte(parts[0], 0, 255, out int red)
            && TryByte(parts[1], 0, 255, out int green)
            && TryByte(parts[2], 0, 255, out int blue))
        {
            colour = AcColor.FromRgb((byte)red, (byte)green, (byte)blue);
            return true;
        }

        return false;
    }

    private static bool TryByte(string text, int min, int max, out int value)
    {
        return int.TryParse(text.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out value)
            && value >= min && value <= max;
    }

    /// <summary>The text the core takes for a colour the dialog returned, or null for one a layer cannot have (ByLayer, ByBlock).</summary>
    internal static string? ToText(AcColor colour)
    {
        if (colour.ColorMethod == AcColorMethod.ByAci && colour.ColorIndex >= 1 && colour.ColorIndex <= 255)
        {
            return colour.ColorIndex.ToString(CultureInfo.InvariantCulture);
        }

        if (colour.ColorMethod == AcColorMethod.ByColor)
        {
            return FormattableString.Invariant($"{colour.Red},{colour.Green},{colour.Blue}");
        }

        return null;
    }

    /// <summary>
    /// Opens AutoCAD's colour dialog (index, true colour and book tabs; no ByBlock or ByLayer) at the colour the box
    /// holds, and returns the chosen colour as text, or null when the dialog is cancelled or answers with a colour a
    /// layer cannot have. The dialog is modal and ours alone: the palette's edit is applied by the caller.
    /// </summary>
    internal static string? Choose(string current)
    {
        var dialog = new Autodesk.AutoCAD.Windows.ColorDialog { IncludeByBlockByLayer = false };
        if (TryParse(current, out AcColor start))
        {
            dialog.Color = start;
        }

        return dialog.ShowDialog() == System.Windows.Forms.DialogResult.OK ? ToText(dialog.Color) : null;
    }

    /// <summary>The swatch: a 14 px square at the left of the box, in the border token, filled by <see cref="Show"/>.</summary>
    internal static Border Swatch()
    {
        return new Border
        {
            Width = SwatchSize,
            Height = SwatchSize,
            Margin = new Thickness(6, 0, 2, 0),
            VerticalAlignment = VerticalAlignment.Center,
            BorderBrush = PaletteTheme.BorderStrong,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(2),
            Background = Brushes.Transparent,
            IsHitTestVisible = false
        };
    }

    /// <summary>Fills the swatch with the colour of <paramref name="text"/>; an empty box for a text that is not a colour.</summary>
    internal static void Show(Border swatch, string text)
    {
        swatch.Background = Brushes.Transparent;
        if (!TryParse(text, out AcColor colour))
        {
            return;
        }

        try
        {
            System.Drawing.Color value = colour.ColorValue;
            swatch.Background = new SolidColorBrush(System.Windows.Media.Color.FromRgb(value.R, value.G, value.B));
        }
        catch (Autodesk.AutoCAD.Runtime.Exception)
        {
            // A colour AutoCAD cannot turn into RGB leaves the swatch empty; the typed value still works.
        }
    }

    /// <summary>
    /// The "..." button at the right of the box: a bordered text in the palette's own button look (no focus, so the
    /// palette keeps its keyboard behaviour), Field fill and FieldHover under the mouse. <paramref name="click"/> runs
    /// on a full click while the button is enabled. A press on it never reaches the box's focus handler.
    /// </summary>
    internal static Border Button(Action click)
    {
        var button = new Border
        {
            Width = 22,
            Height = 18,
            Margin = new Thickness(2, 0, 2, 0),
            VerticalAlignment = VerticalAlignment.Center,
            Background = PaletteTheme.Field,
            BorderBrush = PaletteTheme.Border,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(2),
            Focusable = false,
            Cursor = Cursors.Hand,
            ToolTip = ButtonTip,
            Child = new TextBlock
            {
                Text = "...",
                FontSize = PaletteTheme.SmallFontSize,
                Foreground = PaletteTheme.Ink,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Focusable = false
            }
        };
        bool pressed = false;
        button.MouseEnter += (_, _) => button.Background = PaletteTheme.FieldHover;
        button.MouseLeave += (_, _) =>
        {
            pressed = false;
            button.Background = PaletteTheme.Field;
        };
        button.MouseLeftButtonDown += (_, args) =>
        {
            args.Handled = true;
            pressed = button.IsEnabled;
        };
        button.MouseLeftButtonUp += (_, args) =>
        {
            args.Handled = true;
            if (pressed && button.IsEnabled)
            {
                pressed = false;
                click();
            }
        };
        button.IsEnabledChanged += (_, _) => button.Opacity = button.IsEnabled ? 1 : 0.45;
        return button;
    }
}

using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace StaticalBuilder.UI;

/// <summary>
/// The header of the structure palette: [icon] title and a pill on the first line, a caption on the second, then a
/// hairline. Built once; <see cref="Show"/> only changes text, brush references and the icon (when the kind changes).
/// The brushes are the shared unfrozen tokens of <see cref="PaletteTheme"/>, so a theme switch repaints it in place.
/// </summary>
internal sealed class PaletteHeader
{
    internal readonly Grid View = new() { Margin = new Thickness(0, 0, 0, 6) };
    private readonly Viewbox icon = new()
    {
        Width = 16,
        Height = 16,
        Stretch = Stretch.Uniform,
        HorizontalAlignment = HorizontalAlignment.Left,
        VerticalAlignment = VerticalAlignment.Center
    };
    private readonly TextBlock title = new()
    {
        FontSize = Theme.TitleSize,
        FontFamily = Theme.Ui,
        FontWeight = FontWeights.SemiBold,
        Foreground = PaletteTheme.Ink,
        VerticalAlignment = VerticalAlignment.Center,
        TextTrimming = TextTrimming.CharacterEllipsis
    };
    private readonly TextBlock caption = new()
    {
        FontSize = PaletteTheme.SmallFontSize,
        Foreground = PaletteTheme.InkMuted,
        VerticalAlignment = VerticalAlignment.Center,
        TextTrimming = TextTrimming.CharacterEllipsis
    };
    private readonly Border pill = new()
    {
        BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(8),
        Padding = new Thickness(6, 1, 6, 1),
        HorizontalAlignment = HorizontalAlignment.Right,
        VerticalAlignment = VerticalAlignment.Center,
        Margin = new Thickness(8, 0, 0, 0)
    };
    private readonly TextBlock pillText = new() { FontSize = Theme.TagSize, FontWeight = FontWeights.SemiBold };
    // The Statical Builder app mark, the brand of the product, in front of the kind icon.
    private readonly Image mark = new()
    {
        Source = Icons.AppMark(),
        Width = 16,
        Height = 16,
        HorizontalAlignment = HorizontalAlignment.Left,
        VerticalAlignment = VerticalAlignment.Center
    };
    private string? iconKind;

    internal PaletteHeader()
    {
        // Columns: app mark (16 + 8 gap), kind icon (16 + 8 gap), title, pill. Rows: line 1, line 2 (44 in all), a gap, the hairline.
        View.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(24) });
        View.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(24) });
        View.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        View.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        View.RowDefinitions.Add(new RowDefinition { Height = new GridLength(24) });
        View.RowDefinitions.Add(new RowDefinition { Height = new GridLength(20) });
        View.RowDefinitions.Add(new RowDefinition { Height = new GridLength(8) });
        View.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1) });
        pill.Child = pillText;
        Grid.SetColumn(icon, 1);
        Grid.SetColumn(title, 2);
        Grid.SetColumn(pill, 3);
        Grid.SetRow(caption, 1);
        Grid.SetColumn(caption, 2);
        Grid.SetColumnSpan(caption, 2);
        var rule = new Border { Background = PaletteTheme.Hairline };
        Grid.SetRow(rule, 3);
        Grid.SetColumnSpan(rule, 4);
        View.Children.Add(mark);
        View.Children.Add(icon);
        View.Children.Add(title);
        View.Children.Add(pill);
        View.Children.Add(caption);
        View.Children.Add(rule);
    }

    /// <summary>Title (the kind), pill (TOOL or SELECTION) and caption; the icon follows the kind.</summary>
    internal void Show(string kind, bool tool, string captionText)
    {
        title.Text = kind;
        caption.Text = captionText;
        pillText.Text = tool ? "TOOL" : "SELECTION";
        Brush brush = tool ? PaletteTheme.Accent : PaletteTheme.InkMuted;
        pillText.Foreground = brush;
        pill.BorderBrush = brush;
        if (kind != iconKind)
        {
            iconKind = kind;
            Canvas? canvas = PaletteIcons.Create(kind);
            icon.Child = canvas;
            // Hidden keeps the indent, so the title stays where it is for a kind with no icon.
            icon.Visibility = canvas is null ? Visibility.Hidden : Visibility.Visible;
        }
    }
}

/// <summary>
/// The line under the fields: 11 px, 18 high (up to three wrapped lines), 6 above, Collapsed unless it has something to say. The caller picks the
/// message and its colour token (Pending for "Enter or Tab to apply", Error for a hint or a refusal).
/// </summary>
internal sealed class PaletteFooter
{
    internal readonly Border View;
    private readonly TextBlock text = new()
    {
        FontSize = PaletteTheme.SmallFontSize,
        VerticalAlignment = VerticalAlignment.Center,
        // The core's reason for a refused edit can be a sentence: it wraps (three lines of 16 at most, the last one ends in an ellipsis, the tooltip has it all).
        TextWrapping = TextWrapping.Wrap,
        LineHeight = 16,
        LineStackingStrategy = LineStackingStrategy.BlockLineHeight,
        MaxHeight = 48,
        TextTrimming = TextTrimming.CharacterEllipsis
    };

    internal PaletteFooter()
    {
        View = new Border
        {
            MinHeight = 18,
            Margin = new Thickness(0, 6, 0, 0),
            Visibility = Visibility.Collapsed,
            Child = text
        };
    }

    internal void Show(string message, Brush brush)
    {
        text.Text = message;
        text.Foreground = brush;
        text.ToolTip = message;
        View.Visibility = Visibility.Visible;
    }

    internal void Hide()
    {
        View.Visibility = Visibility.Collapsed;
    }
}

/// <summary>The separators between the groups of rows, and the rank of a field. Each element is built once and moved in and out of the field list.</summary>
internal static class PaletteGroups
{
    internal const int Geometry = 0;
    internal const int Options = 1;
    internal const int Rib = 2;
    /// <summary>The look of what the running tool draws: layer colour, hatch colour, pattern, scale, angle. Tool mode only.</summary>
    internal const int Style = 3;
    internal const int Count = 4;

    /// <summary>A group label: 22 high, 11 SemiBold upper case Text2, 8 above.</summary>
    internal static Border Label(string text)
    {
        return new Border
        {
            Height = 30,
            Padding = new Thickness(0, 8, 0, 0),
            Child = new TextBlock
            {
                Text = text.ToUpperInvariant(),
                FontSize = PaletteTheme.SmallFontSize,
                FontWeight = FontWeights.SemiBold,
                Foreground = PaletteTheme.InkMuted,
                VerticalAlignment = VerticalAlignment.Center
            }
        };
    }

    /// <summary>The hairline between two groups when there are no labels: 1 px, 4 above and below.</summary>
    internal static Border Rule()
    {
        return new Border
        {
            Height = 1,
            Margin = new Thickness(0, 4, 0, 4),
            Background = PaletteTheme.Hairline
        };
    }

    /// <summary>
    /// The group of a field. Geometry holds the sizes (Angle last: it is rare, and the core already sends it after the
    /// others), Rib every id that starts with "Rib" (the rule of is_rib in ribbon.rs), Options the choices and any id this
    /// table does not know, so a field the core adds later still shows. Style holds every id that starts with "Style"
    /// (StyleColour, StyleHatchColour, StylePattern, StyleScale, StyleAngle: the rows the core builds for the tool).
    /// </summary>
    internal static int Of(string field)
    {
        if (field.StartsWith("Rib", StringComparison.Ordinal))
        {
            return Rib;
        }
        if (field.StartsWith("Style", StringComparison.Ordinal))
        {
            return Style;
        }
        return field switch
        {
            "Width" or "Depth" or "Upper" or "Thickness" or "Topping" or "Band" or "Angle" or "Level" => Geometry,
            _ => Options
        };
    }
}

/// <summary>
/// What the palette shows when there is no panel: a glyph, a title, one line of help and four buttons that start the
/// drawing tools. While a tool runs that has no settings (OPENING, COLGROUP) it says so and hides the help and the
/// buttons. Built once. It sits beside the field list, not inside it, because the field list is disabled in this state.
/// </summary>
internal sealed class PaletteEmpty
{
    private const string IdleTitle = "Nothing selected";
    private const string RunningTitle = "No settings for this tool";
    private const string Help = "Select structural objects to edit their sizes, or start Column, Beam, Wall or Slab.";
    private static readonly (string Label, string Command)[] Tools =
    {
        ("Column", "SBCOLUMN"), ("Beam", "SBBEAM"), ("Wall", "SBWALL"), ("Slab", "SBSLAB")
    };

    internal readonly StackPanel View = new() { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 24, 0, 0) };
    private readonly TextBlock title = new()
    {
        Text = IdleTitle,
        FontSize = Theme.StepSize,
        FontWeight = FontWeights.SemiBold,
        Foreground = PaletteTheme.Ink,
        HorizontalAlignment = HorizontalAlignment.Center,
        Margin = new Thickness(0, 8, 0, 0)
    };
    private readonly TextBlock help = new()
    {
        Text = Help,
        FontSize = PaletteTheme.SmallFontSize,
        Foreground = PaletteTheme.InkMuted,
        MaxWidth = 220,
        TextWrapping = TextWrapping.Wrap,
        TextAlignment = TextAlignment.Center,
        HorizontalAlignment = HorizontalAlignment.Center,
        Margin = new Thickness(0, 6, 0, 0)
    };
    private readonly WrapPanel buttons = new()
    {
        HorizontalAlignment = HorizontalAlignment.Center,
        Margin = new Thickness(0, 12, 0, 0)
    };

    /// <param name="run">Starts a command by its name (COLUMN, BEAM, WALL, SLAB).</param>
    internal PaletteEmpty(Action<string> run)
    {
        View.Children.Add(new Viewbox
        {
            Width = 28,
            Height = 28,
            Opacity = 0.6,
            HorizontalAlignment = HorizontalAlignment.Center,
            Child = PaletteIcons.CreateEmpty()
        });
        View.Children.Add(title);
        View.Children.Add(help);
        foreach ((string label, string command) in Tools)
        {
            buttons.Children.Add(Button(label, command, run));
        }
        View.Children.Add(buttons);
    }

    /// <summary>The wording for the two cases: nothing is going on, or a tool without settings is running.</summary>
    internal void Show(bool toolRunning)
    {
        title.Text = toolRunning ? RunningTitle : IdleTitle;
        Visibility rest = toolRunning ? Visibility.Collapsed : Visibility.Visible;
        help.Visibility = rest;
        buttons.Visibility = rest;
    }

    // A border and a text, never focusable (the palette keeps its keyboard behaviour); Field fill, FieldHover under the mouse.
    internal static Border Button(string label, string command, Action<string> run)
    {
        var button = new Border
        {
            Height = 24,
            Padding = new Thickness(10, 0, 10, 0),
            Margin = new Thickness(4),
            Background = PaletteTheme.Field,
            BorderBrush = PaletteTheme.Border,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(3),
            Focusable = false,
            Cursor = Cursors.Hand,
            Child = new TextBlock
            {
                Text = label,
                Foreground = PaletteTheme.Ink,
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
        button.MouseLeftButtonDown += (_, _) => pressed = true;
        button.MouseLeftButtonUp += (_, _) =>
        {
            if (pressed)
            {
                pressed = false;
                run(command);
            }
        };
        return button;
    }
}

/// <summary>
/// The choices of the prompt that waits now, as buttons in the empty state's style: a heading, one button for each
/// keyword (Enter for an empty one), Done when the prompt also ends on Enter, and Cancel. Built once, refilled at each
/// prompt, and it sits above the field list, outside the disabled part, so its buttons always work.
/// </summary>
internal sealed class PalettePrompt
{
    private readonly Action<string> choose;
    private readonly Action cancel;
    internal readonly StackPanel View = new() { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 0, 0, 4) };
    private readonly TextBlock heading = new()
    {
        FontSize = PaletteTheme.SmallFontSize,
        FontWeight = FontWeights.SemiBold,
        Foreground = PaletteTheme.InkMuted,
        Margin = new Thickness(0, 2, 0, 2)
    };
    private readonly WrapPanel buttons = new();

    /// <param name="choose">Types a keyword at the waiting prompt (an empty one is Enter).</param>
    /// <param name="cancel">Cancels the running command.</param>
    internal PalettePrompt(Action<string> choose, Action cancel)
    {
        this.choose = choose;
        this.cancel = cancel;
        View.Children.Add(heading);
        View.Children.Add(buttons);
    }

    /// <summary>Fills the buttons; null choices hide the section.</summary>
    internal void Show(string title, IReadOnlyList<(string Label, string Keyword)>? options, bool canFinish)
    {
        buttons.Children.Clear();
        if (options is null)
        {
            View.Visibility = Visibility.Collapsed;
            return;
        }
        heading.Text = title.ToUpperInvariant();
        foreach ((string label, string keyword) in options)
        {
            buttons.Children.Add(PaletteEmpty.Button(label, keyword, choose));
        }
        if (canFinish)
        {
            buttons.Children.Add(PaletteEmpty.Button("Done", string.Empty, choose));
        }
        buttons.Children.Add(PaletteEmpty.Button("Cancel", string.Empty, _ => cancel()));
        View.Visibility = Visibility.Visible;
    }
}

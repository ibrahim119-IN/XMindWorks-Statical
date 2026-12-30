using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;

namespace StaticalBuilder.UI;

/// <summary>
/// The Connections section under the fields of the palette when exactly one column, beam or slab is selected (SD1
/// step 2, ecad::structural::connect): read-only lines the core wrote, a label and its text each, and for a column its
/// stack from the footing to the roof (Footing, GF, 1F, Roof) with its own floor marked, drawn as the elevation picture
/// of <see cref="PaletteStack"/> (the issues of the column are then its red lines under the picture, not rows again).
/// A line the core marks as an issue is in the error colour, a note in the second text colour. Built once and refilled when the report changes; the
/// brushes are the shared tokens of <see cref="PaletteTheme"/>, so a theme switch repaints it in place. Drafting only:
/// no ACI 318-25 clause applies.
/// </summary>
internal sealed class PaletteConnections
{
    // The label column of a line: wide enough for "Reinforcement" (the longest label) and "Neighbours" at the small size.
    private const double LabelWidth = 92;
    private const string Arrow = " → ";

    internal readonly StackPanel View = new() { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 4, 0, 0) };
    private readonly StackPanel body = new();
    private readonly PaletteStack picture;
    private readonly PaletteFootingPlan footing;
    private ConnectionLookup? shown;

    /// <param name="select">Selects the column of the given hex handle in the drawing (a click on a segment of the
    /// stack picture).</param>
    /// <param name="project">Sends one footing projection edit, "Left=50", to the selected footing.</param>
    internal PaletteConnections(Action<string> select, Action<string> project)
    {
        picture = new PaletteStack(select);
        footing = new PaletteFootingPlan(project);
        View.Children.Add(PaletteGroups.Label("Connections"));
        View.Children.Add(picture.View);
        View.Children.Add(footing.View);
        View.Children.Add(body);
    }

    /// <summary>Shows the lookup of the one selected element; null (or nothing to say) hides the section.</summary>
    internal void Show(ConnectionLookup? lookup)
    {
        if (Equals(lookup, shown) && (lookup is null) == (View.Visibility == Visibility.Collapsed))
        {
            return;
        }
        shown = lookup;
        body.Children.Clear();
        bool drawn = picture.Show(lookup?.Report);
        drawn |= footing.Show(lookup?.Report is { Kind: "footing" } plan ? plan.Plan : null);
        if (lookup?.Report is ConnectionReport report)
        {
            string? previous = null;
            foreach (ConnectionRow row in report.Rows)
            {
                // The picture shows the issues of the column in red under it.
                if (drawn && row.Tone == "issue")
                {
                    continue;
                }
                // A run of lines with the same label (three beams, two supports) names it once.
                body.Children.Add(Line(row.Label == previous ? string.Empty : row.Label, row.Text, row.Tone));
                previous = row.Label;
            }
            if (report.Stack.Count > 0 && !drawn)
            {
                body.Children.Add(Stack(report));
            }
        }
        else if (lookup?.Problem is string problem)
        {
            body.Children.Add(new TextBlock
            {
                Text = "Connections are not available: " + problem,
                FontSize = PaletteTheme.SmallFontSize,
                Foreground = PaletteTheme.InkMuted,
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 2, 0, 2)
            });
        }
        View.Visibility = body.Children.Count == 0 && !drawn ? Visibility.Collapsed : Visibility.Visible;
    }

    // One line: the label in the second text colour, the text beside it, wrapped when it is long.
    private static Grid Line(string label, string text, string tone)
    {
        var grid = new Grid { Margin = new Thickness(0, 1, 0, 1) };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(LabelWidth) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        var name = new TextBlock
        {
            Text = label,
            FontSize = PaletteTheme.SmallFontSize,
            Foreground = PaletteTheme.InkMuted,
            VerticalAlignment = VerticalAlignment.Top,
            Margin = new Thickness(0, 1, 6, 0),
            TextTrimming = TextTrimming.CharacterEllipsis,
            ToolTip = label.Length == 0 ? null : label
        };
        var value = new TextBlock
        {
            Text = text,
            Foreground = tone switch
            {
                "issue" => PaletteTheme.Error,
                "note" => PaletteTheme.InkMuted,
                _ => PaletteTheme.Ink
            },
            FontStyle = tone == "note" ? FontStyles.Italic : FontStyles.Normal,
            TextWrapping = TextWrapping.Wrap
        };
        Grid.SetColumn(value, 1);
        grid.Children.Add(name);
        grid.Children.Add(value);
        return grid;
    }

    // The stack of a column on one wrapped line: "Footing -> GF -> 1F -> Roof", its own floor in the accent colour.
    private static Grid Stack(ConnectionReport report)
    {
        var line = new TextBlock { TextWrapping = TextWrapping.Wrap };
        for (int index = 0; index < report.Stack.Count; index++)
        {
            ConnectionStep step = report.Stack[index];
            if (index > 0)
            {
                line.Inlines.Add(new Run(Arrow) { Foreground = PaletteTheme.InkMuted });
            }
            line.Inlines.Add(new Run(step.Label)
            {
                Foreground = step.Own ? PaletteTheme.Accent : PaletteTheme.Ink,
                FontWeight = step.Own ? FontWeights.SemiBold : FontWeights.Normal
            });
        }
        var grid = new Grid { Margin = new Thickness(0, 1, 0, 1) };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(LabelWidth) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.Children.Add(new TextBlock
        {
            Text = "Stack",
            FontSize = PaletteTheme.SmallFontSize,
            Foreground = PaletteTheme.InkMuted,
            VerticalAlignment = VerticalAlignment.Top,
            Margin = new Thickness(0, 1, 6, 0)
        });
        Grid.SetColumn(line, 1);
        grid.Children.Add(line);
        return grid;
    }
}

using System.Collections.Generic;
using System.Windows.Controls;
using System.Windows.Media;
using Path = System.Windows.Shapes.Path;

namespace StaticalBuilder.UI;

/// <summary>
/// The header icons of the structure palette: 24 x 24 outline paths (the same shapes as the SVG files in
/// assets\icons\structure), stroke 1.5, no fill. The outline takes the Accent colour and the hatch Text2. The brushes
/// are the shared unfrozen tokens, so an icon already on screen repaints when the theme changes.
/// A canvas is built for a kind when the header needs it; a canvas can sit in one place only, so nothing is cached.
/// </summary>
internal static class PaletteIcons
{
    // Kind of the panel (as the core names it) -> outline and hatch path data.
    private static readonly Dictionary<string, (string Outline, string Hatch)> Table = new()
    {
        ["Column"] = ("M6 5h12v14H6z", "M10 5l8 9.33M14 5l4 4.67"),
        ["Beam"] = ("M3 8h4v8H3zM17 8h4v8h-4z", "M7 10h10M7 14h10"),
        ["Wall"] = ("M3 7.5h18v9H3z", "M3 13l5.5-5.5M4.5 16.5l9-9M9.5 16.5l9-9"),
        ["Slab"] = ("M3 14l5-6h13l-5 6z M3 14v3h13v-3M16 17l5-6V8", "M7 14l4.17-5M10 14l4.17-5M13 14l4.17-5"),
        ["Footing"] = ("M3 4h18v16H3z M9 9h6v6H9z", string.Empty),
        ["Mixed"] = ("M4 4h9v9H4z M11 11h9v9h-9z", string.Empty)
    };

    private const string EmptyBox = "M5 5h9v9H5z";
    private const string EmptyCursor = "M13 13l7 3-3 1-1 3z";

    /// <summary>A 24 x 24 canvas for a panel kind (outline Accent, hatch Text2), or null for a kind with no icon.</summary>
    internal static Canvas? Create(string kind)
    {
        if (!Table.TryGetValue(kind, out (string Outline, string Hatch) data))
        {
            return null;
        }
        var canvas = new Canvas { Width = 24, Height = 24 };
        canvas.Children.Add(Stroke(data.Outline, PaletteTheme.Accent, null));
        if (data.Hatch.Length > 0)
        {
            canvas.Children.Add(Stroke(data.Hatch, PaletteTheme.InkMuted, null));
        }
        return canvas;
    }

    /// <summary>The empty-state glyph: a dashed box and a cursor, both Text2.</summary>
    internal static Canvas CreateEmpty()
    {
        var canvas = new Canvas { Width = 24, Height = 24 };
        canvas.Children.Add(Stroke(EmptyBox, PaletteTheme.InkMuted, new DoubleCollection { 2, 2 }));
        canvas.Children.Add(Stroke(EmptyCursor, PaletteTheme.InkMuted, null));
        return canvas;
    }

    private static Path Stroke(string data, Brush brush, DoubleCollection? dashes)
    {
        var path = new Path
        {
            Data = Geometry.Parse(data),
            Stroke = brush,
            StrokeThickness = 1.5,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
            StrokeLineJoin = PenLineJoin.Round
        };
        if (dashes is not null)
        {
            path.StrokeDashArray = dashes;
        }
        return path;
    }
}

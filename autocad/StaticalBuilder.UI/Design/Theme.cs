using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace StaticalBuilder;

/// <summary>
/// The one design-system layer of Statical Builder Structure: the tokens of the design system (colours, type, spacing, radius,
/// control sizes) as WPF resources that follow AutoCAD's dark or light colour theme, the base control styles, and
/// <see cref="Dress"/>, which gives a window the shared look, the Statical Builder icon and the header of the WindowShell.
/// It lives in StaticalBuilder because the windows are there and the palette and ribbon (StaticalBuilder.UI)
/// reference this project, never the other way round. Every window and the palette read their colours from here.
/// Everything runs on the UI thread of AutoCAD.
/// </summary>
/// <remarks>
/// Colour tokens (<see cref="Surface"/>, <see cref="Ink"/> ...) are frozen brushes of the colour the theme has now, so
/// they can go anywhere, including styles, templates and drawings (WPF freezes the brushes those hold, and a shared unfrozen
/// brush would be frozen by the first one). <see cref="Apply"/> makes new ones when the colours change: a window built after
/// a switch reads the new colours, and <see cref="Resources"/> holds the same brushes under "Tok.Name" for DynamicResource,
/// which every merged dictionary follows. The palette, which must repaint in place, keeps live copies (PaletteTheme).
/// </remarks>
internal static class Theme
{
    // ---- Spacing (design tokens space-1 .. space-6), radius and sizes -------------------------------------------------

    /// <summary>Label to its field; icon to its text.</summary>
    internal const double Space1 = 4;
    /// <summary>Between controls in a row; grid cell padding.</summary>
    internal const double Space2 = 8;
    /// <summary>Window and card inner padding; between rows of a form.</summary>
    internal const double Space3 = 12;
    /// <summary>Between sections of a window.</summary>
    internal const double Space4 = 16;
    /// <summary>Between the Next step card and the content under it.</summary>
    internal const double Space6 = 24;

    internal const double RadiusSm = 2;
    internal const double RadiusMd = 4;
    internal const double RadiusPill = 8;

    /// <summary>Buttons, text boxes, segmented controls.</summary>
    internal const double ControlH = 26;
    /// <summary>Grid and list rows.</summary>
    internal const double RowH = 24;
    /// <summary>Default width of a docked panel.</summary>
    internal const double PanelW = 360;

    // ---- Type (design styles window-title, step-title, body, label, tag, value) ----------------------------------------

    internal const double TitleSize = 15;
    internal const double StepSize = 13;
    internal const double BodySize = 12;
    internal const double LabelSize = 11;
    internal const double TagSize = 10;

    /// <summary>The "ui" family: Windows' own, with a fallback that covers Arabic.</summary>
    internal static readonly FontFamily Ui = new("Segoe UI Variable Text, Segoe UI, Noto Sans Arabic");

    /// <summary>The "mono" family: bar notation, sizes and levels.</summary>
    internal static readonly FontFamily Mono = new("Cascadia Mono, Consolas, Courier New");

    // ---- Colour tokens ---------------------------------------------------------------------------------------------------

    // Relative luminance below which the host counts as dark: black and white text have equal contrast there.
    private const double DarkBelow = 0.18;
    private static readonly Color DarkSurface = Color.FromRgb(0x3B, 0x44, 0x53);
    private static readonly Color LightSurface = Color.FromRgb(0xF0, 0xF0, 0xF0);

    /// <summary>When set, the theme is taken as dark (true) or light (false) and AutoCAD is not asked. Offline tools only.</summary>
    internal static bool? ForcedDark
    {
        get => ThemeOverride.Dark;
        set => ThemeOverride.Dark = value;
    }

    private static readonly Dictionary<string, Color> Colours = new();

    // Names follow tokens.json (kebab-case there). The keys in Resources are "Tok." + the name below.
    internal static SolidColorBrush Surface { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush SurfaceRaised { get; private set; } = Frozen(Colors.Gray);
    /// <summary>The selected row or item: a step above the surface in dark, a pale accent wash in light (the raised surface is too close to white there). Not a design token.</summary>
    internal static SolidColorBrush Selected { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Field { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush FieldHover { get; private set; } = Frozen(Colors.Gray);
    /// <summary>The field under the keyboard focus in the palette's row boxes (field plus a light wash). Not a design token.</summary>
    internal static SolidColorBrush FieldFocus { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Border { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush BorderStrong { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Hairline { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Ink { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush InkMuted { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush InkDisabled { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Accent { get; private set; } = Frozen(Colors.Gray);
    /// <summary>Accent at about a third of its strength: a picked bar's halo. Not a design token.</summary>
    internal static SolidColorBrush AccentWash { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush OnAccent { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Guide { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush GuideWash { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Done { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Error { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush Brand { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush BrandNavy { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush SheetBar { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush SheetStirrup { get; private set; } = Frozen(Colors.Gray);
    internal static SolidColorBrush SheetFaded { get; private set; } = Frozen(Colors.Gray);
    /// <summary>The wash a hovered button or row takes: a light veil over whatever is under it. Not a design token.</summary>
    internal static SolidColorBrush HoverWash { get; private set; } = Frozen(Colors.Gray);


    /// <summary>
    /// The six colours that tell the ties of a section picture apart (the column type editor): a categorical series,
    /// one set for each theme. Not part of the token table; kept here so no window holds a colour of its own.
    /// </summary>
    internal static IReadOnlyList<Brush> Series { get; private set; } = Array.Empty<Brush>();

    /// <summary>
    /// Frozen copies of the tokens under "Tok.Surface", "Tok.Field" and so on, for DynamicResource in templates.
    /// Merge it into a window's or the palette's root; <see cref="Apply"/> replaces the entries, and every reference follows.
    /// </summary>
    internal static readonly ResourceDictionary Resources = new();

    /// <summary>Raised after <see cref="Apply"/> when the dark or light mode changed (ribbon icons re-tint on it).</summary>
    internal static event Action? ModeChanged;

    static Theme()
    {
        Apply();
    }

    /// <summary>True when the host palette is dark (relative luminance below 0.18).</summary>
    internal static bool IsDark { get; private set; }

    private static SolidColorBrush Frozen(Color colour)
    {
        var brush = new SolidColorBrush(colour);
        brush.Freeze();
        return brush;
    }

    /// <summary>The current colour of a token.</summary>
    internal static Color ColourOf(string name) => Colours[name];

    /// <summary>Reads the host palette colour and rewrites every token. Safe to call again at any time.</summary>
    internal static void Apply()
    {
        Color bg = ReadBackground(out bool dark);
        bool changed = dark != IsDark && Colours.Count > 0;
        IsDark = dark;
        Dictionary<string, Color> t;
        if (dark)
        {
            Color field = Mix(bg, Colors.Black, 0.22);
            t = new()
            {
                ["Surface"] = bg,
                ["SurfaceRaised"] = Mix(bg, Colors.White, 0.07),
                ["Selected"] = Mix(bg, Colors.White, 0.10),
                ["Field"] = field,
                ["FieldHover"] = Mix(field, Colors.White, 0.06),
                ["FieldFocus"] = Mix(field, Colors.White, 0.10),
                ["Border"] = Mix(bg, Colors.White, 0.14),
                ["BorderStrong"] = Mix(bg, Colors.White, 0.28),
                ["Hairline"] = Color.FromArgb(0x1A, 0xFF, 0xFF, 0xFF),
                ["Ink"] = Color.FromRgb(0xE6, 0xE9, 0xEE),
                ["InkMuted"] = Color.FromRgb(0xB4, 0xBA, 0xC6),
                ["InkDisabled"] = Color.FromRgb(0x8A, 0x93, 0xA3),
                ["Accent"] = Color.FromRgb(0x4D, 0xA8, 0xE8),
                ["AccentWash"] = Color.FromArgb(0x55, 0x4D, 0xA8, 0xE8),
                ["OnAccent"] = Color.FromRgb(0x0F, 0x1D, 0x2A),
                ["Guide"] = Color.FromRgb(0xF2, 0xB8, 0x4B),
                ["GuideWash"] = Color.FromArgb(0x24, 0xF2, 0xB8, 0x4B),
                ["Done"] = Color.FromRgb(0x63, 0xC7, 0xB2),
                ["Error"] = Color.FromRgb(0xFF, 0x9A, 0xA3),
                ["SheetBar"] = Color.FromRgb(0x4D, 0x7C, 0xFF),
                ["SheetStirrup"] = Color.FromRgb(0xFF, 0x9B, 0x38),
                ["SheetFaded"] = Color.FromRgb(0x8F, 0x96, 0xA3),
                ["HoverWash"] = Color.FromArgb(0x14, 0xFF, 0xFF, 0xFF),
            };
        }
        else
        {
            t = new()
            {
                ["Surface"] = bg,
                ["SurfaceRaised"] = Color.FromRgb(0xF9, 0xFA, 0xFB),
                ["Selected"] = Color.FromRgb(0xD6, 0xE6, 0xF5),
                ["Field"] = Colors.White,
                ["FieldHover"] = Color.FromRgb(0xFA, 0xFA, 0xFA),
                ["FieldFocus"] = Colors.White,
                ["Border"] = Color.FromRgb(0xC3, 0xC8, 0xD0),
                ["BorderStrong"] = Color.FromRgb(0x8E, 0x96, 0xA3),
                ["Hairline"] = Color.FromArgb(0x1F, 0x00, 0x00, 0x00),
                ["Ink"] = Color.FromRgb(0x1F, 0x23, 0x29),
                ["InkMuted"] = Color.FromRgb(0x5A, 0x61, 0x70),
                ["InkDisabled"] = Color.FromRgb(0x9A, 0xA0, 0xAB),
                ["Accent"] = Color.FromRgb(0x08, 0x65, 0xA5),
                ["AccentWash"] = Color.FromArgb(0x40, 0x08, 0x65, 0xA5),
                ["OnAccent"] = Colors.White,
                ["Guide"] = Color.FromRgb(0x9A, 0x58, 0x00),
                ["GuideWash"] = Color.FromArgb(0x14, 0x9A, 0x58, 0x00),
                ["Done"] = Color.FromRgb(0x0F, 0x7B, 0x66),
                ["Error"] = Color.FromRgb(0xC6, 0x28, 0x28),
                ["SheetBar"] = Color.FromRgb(0x00, 0x00, 0xFF),
                ["SheetStirrup"] = Color.FromRgb(0xFF, 0x7F, 0x00),
                ["SheetFaded"] = Color.FromRgb(0x9A, 0x9A, 0x9A),
                ["HoverWash"] = Color.FromArgb(0x0F, 0x00, 0x00, 0x00),
            };
        }
        t["Brand"] = Color.FromRgb(0xB5, 0x22, 0x32);
        t["BrandNavy"] = Color.FromRgb(0x11, 0x2C, 0x40);
        var fresh = new Dictionary<string, SolidColorBrush>();
        foreach ((string name, Color colour) in t)
        {
            Colours[name] = colour;
            SolidColorBrush brush = Frozen(colour);
            fresh[name] = brush;
            Resources["Tok." + name] = brush;
        }
        Selected = fresh["Selected"];
        Surface = fresh["Surface"]; SurfaceRaised = fresh["SurfaceRaised"]; Field = fresh["Field"]; FieldHover = fresh["FieldHover"];
        FieldFocus = fresh["FieldFocus"]; Border = fresh["Border"]; BorderStrong = fresh["BorderStrong"]; Hairline = fresh["Hairline"];
        Ink = fresh["Ink"]; InkMuted = fresh["InkMuted"]; InkDisabled = fresh["InkDisabled"]; Accent = fresh["Accent"];
        AccentWash = fresh["AccentWash"]; OnAccent = fresh["OnAccent"]; Guide = fresh["Guide"]; GuideWash = fresh["GuideWash"];
        Done = fresh["Done"]; Error = fresh["Error"]; Brand = fresh["Brand"]; BrandNavy = fresh["BrandNavy"];
        SheetBar = fresh["SheetBar"]; SheetStirrup = fresh["SheetStirrup"]; SheetFaded = fresh["SheetFaded"]; HoverWash = fresh["HoverWash"];
        Series = (dark
            ? new[] { "#5EC8F2", "#8BE07A", "#E08BE8", "#F29E5E", "#7AA8FF", "#FFE07A" }
            : new[] { "#0B7FB0", "#2E8B1F", "#A33AB0", "#B8601A", "#2A5BD0", "#9A7A00" })
            .Select(hex =>
            {
                var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
                brush.Freeze();
                return (Brush)brush;
            }).ToList();
        if (changed)
        {
            ModeChanged?.Invoke();
        }
    }

    /// <summary>The host palette colour and whether it is dark. The colour AutoCAD reports first, then COLORTHEME.</summary>
    private static Color ReadBackground(out bool dark)
    {
        if (ForcedDark is bool forced)
        {
            dark = forced;
            return forced ? DarkSurface : LightSurface;
        }
        try
        {
            if (HostPaletteColour() is System.Drawing.Color paletteColor && paletteColor.A != 0)
            {
                Color bg = Color.FromRgb(paletteColor.R, paletteColor.G, paletteColor.B);
                dark = Luminance(bg) < DarkBelow;
                return bg;
            }
        }
        catch (System.Exception)
        {
            // The internal theme API is not usable (or AutoCAD is not loaded): fall back to COLORTHEME.
        }
        Color control = SystemColors.ControlColor;
        bool controlIsDark = Luminance(control) < DarkBelow;
        try
        {
            dark = HostColorTheme() == 0;
        }
        catch (System.Exception)
        {
            dark = controlIsDark;
        }
        // The system colour does not follow the AutoCAD theme: when the two disagree, take a sample of the theme
        // itself, so the text colours chosen for the theme still read on the page.
        return dark == controlIsDark ? control : (dark ? DarkSurface : LightSurface);
    }

    // AutoCAD's own palette colour: Autodesk.AutoCAD.Internal.ActiveThemeColor.PaletteBackground (acmgd), read by
    // reflection because this project does not reference acmgd.
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static System.Drawing.Color? HostPaletteColour()
    {
        Assembly? host = AppDomain.CurrentDomain.GetAssemblies()
            .FirstOrDefault(assembly => string.Equals(assembly.GetName().Name, "acmgd", StringComparison.OrdinalIgnoreCase));
        PropertyInfo? property = host?.GetType("Autodesk.AutoCAD.Internal.ActiveThemeColor")?
            .GetProperty("PaletteBackground", BindingFlags.Public | BindingFlags.Static);
        return property?.GetValue(null) as System.Drawing.Color?;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static int HostColorTheme()
    {
        return Convert.ToInt32(Autodesk.AutoCAD.ApplicationServices.Core.Application.GetSystemVariable("COLORTHEME"));
    }

    /// <summary>WCAG relative luminance of an sRGB colour, 0 (black) to 1 (white).</summary>
    internal static double Luminance(Color color)
    {
        static double Linear(byte channel)
        {
            double value = channel / 255.0;
            return value <= 0.03928 ? value / 12.92 : Math.Pow((value + 0.055) / 1.055, 2.4);
        }
        return 0.2126 * Linear(color.R) + 0.7152 * Linear(color.G) + 0.0722 * Linear(color.B);
    }

    /// <summary>Blends one colour toward another by an amount from 0 to 1, channel by channel in sRGB.</summary>
    internal static Color Mix(Color from, Color to, double amount)
    {
        static byte Channel(byte a, byte b, double t) => (byte)Math.Round(a + (b - a) * t);
        return Color.FromRgb(Channel(from.R, to.R, amount), Channel(from.G, to.G, amount), Channel(from.B, to.B, amount));
    }
}

/// <summary>Holds the offline override of <see cref="Theme.ForcedDark"/> apart from Theme, so it can be set before Theme first runs (its static constructor reads the theme).</summary>
internal static class ThemeOverride
{
    internal static bool? Dark;
}

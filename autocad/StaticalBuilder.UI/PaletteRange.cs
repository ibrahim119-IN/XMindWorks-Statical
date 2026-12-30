using System;
using System.Globalization;
using System.Text.RegularExpressions;

namespace StaticalBuilder.UI;

/// <summary>
/// The range hint of the palette footer: while a size, topping or band box holds an edit that is still pending, a number
/// outside what the core accepts is told in one line before Enter is pressed. The limits are the core's own (structural
/// <c>record.rs</c> <c>checked_size</c>, <c>checked_topping</c> and <c>checked_band</c>: sizes 1 to 1000 cm snapped to
/// tenths, a topping above 0 and at most 1000 cm, a band above 0 and at most 300 cm), and the core still decides on Enter
/// (a topping must also be less than the slab's thickness, which only the core knows); this only warns early. A text that is not a plain number says
/// nothing here (the core reads and refuses it on Enter). A slab's level is a signed number of metres (a comma for the
/// decimal point and a trailing m are accepted) within 10 m of the floor, snapped to a millimetre
/// (<c>checked_level</c>, <c>MAX_LEVEL_CM</c>).
/// </summary>
internal static class PaletteRange
{
    private const double MinSizeCm = 1;
    private const double MaxSizeCm = 1000;
    private const double MaxBandCm = 300;
    private const double MaxLevelCm = 1000;

    /// <summary>The core snaps a size to a tenth of a centimetre when the number is within this of it.</summary>
    private const double SizeNoiseCm = 1.0e-6;

    private static readonly Regex PlainNumber = new(@"^\s*[+-]?[0-9]+([.,][0-9]+)?\s*$", RegexOptions.CultureInvariant);

    private static readonly Regex PlainLevel = new(@"^\s*[+-]?[0-9]+([.,][0-9]+)?\s*[mM]?\s*$", RegexOptions.CultureInvariant);

    /// <summary>
    /// The one-line hint for <paramref name="text"/> typed in the box of <paramref name="field"/> (the core's field name),
    /// or null when the text is inside the range, is not a plain number, or the field has no numeric range.
    /// </summary>
    internal static string? Hint(string field, string text)
    {
        if (field == "Level")
        {
            return LevelHint(text);
        }

        if (field == "Topping")
        {
            return ToppingHint(text);
        }

        bool size = field is "Width" or "Depth" or "Thickness";
        if (!size && field != "Band")
        {
            return null;
        }

        if (!PlainNumber.IsMatch(text)
            || !double.TryParse(text.Trim().Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out double value))
        {
            return null;
        }

        if (size)
        {
            double snapped = Snapped(value);
            return snapped < MinSizeCm || snapped > MaxSizeCm ? $"{field}: 1 to 1000 cm" : null;
        }

        return value <= 0 || value > MaxBandCm ? "Band: more than 0, at most 300 cm" : null;
    }

    private static string? ToppingHint(string text)
    {
        if (!PlainNumber.IsMatch(text)
            || !double.TryParse(text.Trim().Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out double value))
        {
            return null;
        }

        double snapped = Snapped(value);
        return snapped <= 0 || snapped > MaxSizeCm ? "Topping: more than 0, at most 1000 cm" : null;
    }

    private static string? LevelHint(string text)
    {
        if (!PlainLevel.IsMatch(text))
        {
            return null;
        }

        string digits = text.Trim().TrimEnd('m', 'M').Trim().Replace(',', '.');
        if (!double.TryParse(digits, NumberStyles.Float, CultureInfo.InvariantCulture, out double metres))
        {
            return null;
        }

        // The core snaps a level to a tenth of a centimetre (a millimetre), half away from zero.
        double cm = Math.Round(metres * 100 * 10, MidpointRounding.AwayFromZero) / 10;
        return Math.Abs(cm) > MaxLevelCm ? "Level: -10 to 10 m" : null;
    }

    private static double Snapped(double value)
    {
        double tenth = Math.Round(value * 10, MidpointRounding.AwayFromZero) / 10;
        return Math.Abs(value - tenth) <= SizeNoiseCm ? tenth : value;
    }
}

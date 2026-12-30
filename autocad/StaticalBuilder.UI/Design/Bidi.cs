using System.Text;

namespace StaticalBuilder;

/// <summary>
/// Display-only help for English sentences that carry an Arabic name (a beam mark, a column name an office wrote in Arabic).
/// WPF's text layout honours the left-to-right and right-to-left marks but not the embeddings or the isolates of the
/// Unicode bidirectional algorithm (tried offline: they change nothing), so an Arabic letter followed by digits made the digits
/// and the words after them join its right-to-left run: "ARABIC 2 20x60 Dropped (handle 53AE)" came out as "20 2 ARABIC60 ...".
/// Each Arabic run is put between two left-to-right marks, which ends the run there: the sentence keeps its order and the
/// name reads as itself. The marks are invisible and only for the screen: what is written into the drawing is never passed
/// through here.
/// </summary>
internal static class Bidi
{
    private const char LeftToRightMark = '\u200E';

    /// <summary>The text with each Arabic run between two left-to-right marks (the run is its Arabic letters, marks and the
    /// spaces between Arabic words; digits and Latin text are never part of it). A text with no Arabic, or whose runs are
    /// already marked, is returned as it is, so applying it twice changes nothing.</summary>
    internal static string Isolate(string? text)
    {
        if (string.IsNullOrEmpty(text) || !HasArabic(text!))
        {
            return text ?? string.Empty;
        }
        var result = new StringBuilder(text!.Length + 8);
        int at = 0;
        while (at < text.Length)
        {
            if (!IsArabic(text[at]))
            {
                result.Append(text[at]);
                at++;
                continue;
            }
            int end = at + 1;
            while (end < text.Length)
            {
                if (IsArabic(text[end]))
                {
                    end++;
                    continue;
                }
                // A space (or a joiner) between two Arabic words stays inside the run.
                int next = end;
                while (next < text.Length && (text[next] == ' ' || text[next] == '\u200C' || text[next] == '\u200D'))
                {
                    next++;
                }
                if (next > end && next < text.Length && IsArabic(text[next]))
                {
                    end = next + 1;
                    continue;
                }
                break;
            }
            bool markedBefore = at > 0 && text[at - 1] == LeftToRightMark;
            bool markedAfter = end < text.Length && text[end] == LeftToRightMark;
            if (!markedBefore)
            {
                result.Append(LeftToRightMark);
            }
            result.Append(text, at, end - at);
            if (!markedAfter)
            {
                result.Append(LeftToRightMark);
            }
            at = end;
        }
        return result.ToString();
    }

    private static bool HasArabic(string text)
    {
        foreach (char letter in text)
        {
            if (IsArabic(letter))
            {
                return true;
            }
        }
        return false;
    }

    /// <summary>A character of the Arabic blocks (Arabic, Supplement, Extended-A, Presentation Forms A and B).</summary>
    private static bool IsArabic(char c) =>
        c is >= '\u0600' and <= '\u06FF' or >= '\u0750' and <= '\u077F' or >= '\u08A0' and <= '\u08FF'
            or >= '\uFB50' and <= '\uFDFF' or >= '\uFE70' and <= '\uFEFF';
}

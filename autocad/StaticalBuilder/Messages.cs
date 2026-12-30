using System;
using System.Collections.Generic;
using System.Linq;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder;

/// <summary>How serious a message is. The command line prints it as a prefix the engineer can scan; the panels show it as
/// the MessageLine glyph (info: i, done: tick, guide: dot, warning: triangle, error: cross).</summary>
internal enum Severity
{
    /// <summary>A result or a fact; no mark of its own.</summary>
    Info,
    /// <summary>A step finished.</summary>
    Done,
    /// <summary>The tool tells the engineer what to do next.</summary>
    Guide,
    /// <summary>Something changed or was left out; work goes on.</summary>
    Warning,
    /// <summary>Refused: nothing was done. Always says how to fix it.</summary>
    Error,
}

/// <summary>
/// The one place every command-line message of Statical Builder Structure goes through (design system: MessageLine). A message
/// is one short line with a severity prefix, result first: <c>Done: Beam sheet: 37 groups drawn · 2 notes (Details: SBDETAILS)</c>.
/// Reasons, clauses and numbers do not sit in the line: they are the message's details, kept here and printed on demand
/// by the SBDETAILS command. A long text given without separate details is split into its headline (the first sentence,
/// at most <see cref="HeadlineMax"/> characters) and the rest as details, so a paragraph never reaches the command line.
/// </summary>
internal static class Messages
{
    /// <summary>The longest headline that is printed whole.</summary>
    internal const int HeadlineMax = 110;

    private const int KeptDetails = 40;
    private static readonly List<(Severity Severity, string Headline, string Details)> Kept = new();

    /// <summary>The prefix of a severity on the command line; empty for info rows.</summary>
    internal static string Prefix(Severity severity) => severity switch
    {
        Severity.Done => "Done: ",
        Severity.Guide => "Next: ",
        Severity.Warning => "Warning: ",
        Severity.Error => "Error: ",
        _ => "Info: ",
    };

    /// <summary>
    /// Writes one message. <paramref name="details"/> is the reasons behind it (clauses, numbers, lists), shown only by
    /// SBDETAILS. Without it, a text longer than the headline limit is cut at its first sentence, and the rest is kept as details.
    /// </summary>
    internal static void Write(Editor ed, Severity severity, string text, string? details = null)
    {
        text = CommandCatalog.DisplayMessage(text);
        (string headline, string? kept) = details is null ? Split(text) : (Clean(text), details);
        if (!string.IsNullOrWhiteSpace(kept))
        {
            Remember(severity, headline, kept!);
            headline += " (Details: SBDETAILS)";
        }
        ed.WriteMessage("\n{0}{1}", Prefix(severity), headline);
    }

    internal static void Info(Editor ed, string text, string? details = null) => Write(ed, Severity.Info, text, details);

    internal static void Done(Editor ed, string text, string? details = null) => Write(ed, Severity.Done, text, details);

    internal static void Guide(Editor ed, string text, string? details = null) => Write(ed, Severity.Guide, text, details);

    internal static void Warning(Editor ed, string text, string? details = null) => Write(ed, Severity.Warning, text, details);

    internal static void Error(Editor ed, string text, string? details = null) => Write(ed, Severity.Error, text, details);

    /// <summary>
    /// Prints the lines a command or the core produced, one message each. A line that starts with "INVALID: " (the core's
    /// refusal marker) is an error, with the marker taken off; any other line is an info row and carries no prefix (a list of
    /// bars or floors stays a list). A row that is too long is cut to its headline with its details kept, like any message.
    /// </summary>
    internal static void Lines(Editor ed, IEnumerable<string> lines)
    {
        foreach (string line in lines)
        {
            const string invalid = "INVALID: ";
            if (line.StartsWith(invalid, StringComparison.Ordinal))
            {
                Write(ed, Severity.Error, line.Substring(invalid.Length));
                continue;
            }
            (string headline, string? kept) = Split(CommandCatalog.DisplayMessage(line));
            if (!string.IsNullOrWhiteSpace(kept))
            {
                Remember(Severity.Info, headline, kept!);
                headline += " (Details: SBDETAILS)";
            }
            ed.WriteMessage("\n{0}", headline);
        }
    }

    /// <summary>Prints one row of a list (floors, bars, layers) exactly as given: no prefix, never cut, because a list row carries the numbers the engineer reads.</summary>
    internal static void Rows(Editor ed, string row) => ed.WriteMessage("\n{0}", row);

    /// <summary>
    /// Splits a text into its headline and its details. A text up to <see cref="HeadlineMax"/> characters is its own
    /// headline. A longer one is cut where its first sentence ends (a full stop or a semicolon after at least 24
    /// characters, or a colon after 12 that has a long text behind it); with no such place it is left whole.
    /// </summary>
    internal static (string Headline, string? Details) Split(string text)
    {
        string clean = Clean(text);
        if (clean.Length <= HeadlineMax)
        {
            return (clean, null);
        }
        int cut = -1;
        for (int i = 24; i < clean.Length && i <= HeadlineMax; i++)
        {
            char c = clean[i];
            // No cut at an opening bracket: names carry brackets ("ON GL (أ) & BET GL (13&1)") and a cut there
            // leaves half a name on the line.
            bool end = (c == '.' || c == ';') && (i + 1 == clean.Length || clean[i + 1] == ' ')
                // A colon late in a long text ends its subject ("Not applied (no moment diagram): the clause...").
                || (c == ':' && i + 1 < clean.Length && clean[i + 1] == ' ' && i >= 12 && clean.Length - i > 60);
            if (end)
            {
                cut = i;
                break;
            }
        }
        if (cut < 0)
        {
            return (clean, null);
        }
        string headline = clean.Substring(0, cut).TrimEnd(' ', ';', ',', ':').TrimEnd();
        string rest = clean.Substring(cut).TrimStart('.', ';', ':', ' ');
        return (headline.EndsWith('.') ? headline.TrimEnd('.') : headline, rest.Length == 0 ? null : rest);
    }

    private static string Clean(string text)
    {
        string clean = text.Replace("\r", string.Empty).Replace('\n', ' ').Trim();
        // The core's refusal marker is the severity, which the prefix already says.
        return clean.StartsWith("INVALID: ", StringComparison.Ordinal) ? clean.Substring(9) : clean;
    }

    private static void Remember(Severity severity, string headline, string details)
    {
        Kept.Add((severity, headline, details));
        if (Kept.Count > KeptDetails)
        {
            Kept.RemoveAt(0);
        }
    }

    /// <summary>Prints the details of the messages kept since the drawing session began (the last 40), newest last. Returns false when there are none.</summary>
    internal static bool PrintDetails(Editor ed)
    {
        if (Kept.Count == 0)
        {
            return false;
        }
        foreach ((Severity severity, string headline, string details) in Kept)
        {
            ed.WriteMessage("\n{0}{1}", Prefix(severity), headline);
            foreach (string part in details.Split(new[] { '\n' }, StringSplitOptions.RemoveEmptyEntries))
            {
                ed.WriteMessage("\n    {0}", part.Trim());
            }
        }
        return true;
    }
}

public partial class StructureCommands
{
    /// <summary>SBDETAILS: prints the details behind the messages the command line has shown (the reasons, clauses and numbers each short line leaves out).</summary>
    [CommandMethod("STATICALBUILDER", "SBDETAILS", CommandFlags.Modal)]
    public void MessageDetails()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        if (!Messages.PrintDetails(doc.Editor))
        {
            Messages.Info(doc.Editor, "No details to show.");
        }
    }
}

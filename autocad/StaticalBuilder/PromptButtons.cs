using System;
using System.Collections.Generic;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.EditorInput;

namespace StaticalBuilder;

/// <summary>
/// The keyword choices of the prompt that waits now, told to the palette so each choice is a button there as well as a
/// word on the command line. Every keyword prompt of this assembly publishes here: a native tool's step (ToolHost) and
/// the prompts the C# commands ask themselves (<see cref="Ask"/>). A click types the keyword at the prompt like the
/// engineer would, so the prompt reads it the way it reads typed text. The choices are cleared the moment the prompt is
/// answered or the command ends, so a button never outlives its question.
/// </summary>
internal static class PromptButtons
{
    /// <summary>
    /// The document, the heading of the section, the choices (label, keyword; an empty keyword is Enter) and whether the
    /// prompt also ends on Enter (a Done button). The choices are null when the prompt is over.
    /// </summary>
    internal static event Action<Document, string, IReadOnlyList<(string Label, string Keyword)>?, bool>? Changed;

    internal static void Publish(Document doc, string heading, IReadOnlyList<(string Label, string Keyword)> options,
        bool canFinish)
    {
        Raise(doc, heading, options, canFinish);
    }

    internal static void Clear(Document doc)
    {
        Raise(doc, string.Empty, null, false);
    }

    private static void Raise(Document doc, string heading, IReadOnlyList<(string Label, string Keyword)>? options,
        bool canFinish)
    {
        try
        {
            Changed?.Invoke(doc, heading, options, canFinish);
        }
        catch (System.Exception error)
        {
            // The buttons are a convenience: a failure there never ends the prompt.
            Trace.Note($"PromptButtons.Raise failed: {error.Message}");
        }
    }

    /// <summary>A click on a choice: its keyword typed at the waiting prompt (an empty keyword is Enter).</summary>
    internal static void Click(Document doc, string keyword)
    {
        Trace.Note($"PromptButtons.Click keyword={keyword}");
        // Echoed, so a jig that reads typed text back from LASTPROMPT sees the keyword.
        doc.SendStringToExecute(keyword + "\n", true, false, true);
    }

    /// <summary>The Cancel button: the same two Escapes the palette's Escape key sends.</summary>
    internal static void Cancel(Document doc)
    {
        Trace.Note("PromptButtons.Cancel");
        doc.SendStringToExecute("\x03\x03", true, false, false);
    }

    /// <summary>
    /// ed.GetKeywords with the keywords of <paramref name="options"/> shown as buttons while it waits. The buttons are
    /// the keywords themselves, in the order they were added.
    /// </summary>
    internal static PromptResult Ask(Document doc, PromptKeywordOptions options, string heading)
    {
        var buttons = new List<(string Label, string Keyword)>();
        foreach (Keyword keyword in options.Keywords)
        {
            buttons.Add((keyword.DisplayName, keyword.GlobalName));
        }
        Publish(doc, heading, buttons, false);
        try
        {
            return doc.Editor.GetKeywords(options);
        }
        finally
        {
            Clear(doc);
        }
    }
}

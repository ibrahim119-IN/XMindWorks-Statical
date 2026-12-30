using System;
using System.Collections.Generic;

namespace StaticalBuilder;

/// <summary>One-shot answers to native prompts survive docked-palette command restarts.</summary>
internal static class PresetAnswers
{
    private static readonly TimeSpan Life = TimeSpan.FromSeconds(15);
    private static string? command;
    private static string[] answers = Array.Empty<string>();
    private static DateTime set;

    /// <summary>Sets the answers of <paramref name="forCommand"/>, in the order its prompts ask them.</summary>
    internal static void Set(string forCommand, params string[] words)
    {
        command = forCommand;
        answers = words;
        set = DateTime.UtcNow;
    }

    /// <summary>
    /// The answers set for <paramref name="forCommand"/> and not yet taken, each only once; empty when there are none,
    /// when they are stale, or when they were set for another command (which drops them).
    /// </summary>
    internal static IReadOnlyList<string> Take(string forCommand)
    {
        string[] taken = Array.Empty<string>();
        if (command is not null
            && string.Equals(command, forCommand, StringComparison.OrdinalIgnoreCase)
            && DateTime.UtcNow - set <= Life)
        {
            taken = answers;
        }
        command = null;
        answers = Array.Empty<string>();
        return taken;
    }
}

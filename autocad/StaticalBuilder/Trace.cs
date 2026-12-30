using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.CompilerServices;

namespace StaticalBuilder;

internal static class Trace
{
    private static readonly bool enabled = Environment.GetEnvironmentVariable("STATICALBUILDER_TRACE") == "1";
    private static readonly object gate = new();

    internal static Probe Measure(string name)
    {
        return enabled ? new Probe(name, Stopwatch.GetTimestamp()) : default;
    }

    /// <summary>
    /// One timestamped "NOTE text" line in the trace file when STATICALBUILDER_TRACE=1. With an interpolated text the
    /// compiler builds the text only when tracing is on, so a note costs nothing while it is off.
    /// </summary>
    internal static void Note(NoteText text)
    {
        if (!text.On)
        {
            return;
        }
        Write("NOTE " + text.Text());
    }

    internal static void Note(string text)
    {
        if (enabled)
        {
            Write("NOTE " + text);
        }
    }

    /// <summary>
    /// One timestamped "ERROR what: exception" line, with the exception's type, message and stack, in the trace file
    /// when STATICALBUILDER_TRACE=1: what the one refusal line a command prints cannot carry.
    /// </summary>
    internal static void Error(string what, System.Exception error)
    {
        if (enabled)
        {
            Write($"ERROR {what}: {error}");
        }
    }

    private static void Write(string line)
    {
        try
        {
            lock (gate)
            {
                File.AppendAllText(Path.Combine(Path.GetTempPath(), "statical-builder-trace.log"),
                    DateTime.Now.ToString("HH:mm:ss.fff", CultureInfo.InvariantCulture) + " " + line
                    + Environment.NewLine);
            }
        }
        catch (System.Exception)
        {
            // A trace failure must not interrupt the code being traced.
        }
    }

    [InterpolatedStringHandler]
    internal ref struct NoteText
    {
#if NETFRAMEWORK
        // The .NET Framework (AutoCAD 2018 to 2024) has no interpolated string handler of its own: a plain builder, with
        // the same invariant culture.
        private readonly System.Text.StringBuilder? inner;

        public NoteText(int literalLength, int formattedCount, out bool shouldAppend)
        {
            shouldAppend = enabled;
            inner = shouldAppend ? new System.Text.StringBuilder(literalLength + (16 * formattedCount)) : null;
            On = shouldAppend;
        }

        internal bool On { get; }

        public void AppendLiteral(string value) => inner!.Append(value);

        public void AppendFormatted<T>(T value) =>
            inner!.Append(value is IFormattable formattable ? formattable.ToString(null, CultureInfo.InvariantCulture) : value?.ToString());

        internal string Text() => inner?.ToString() ?? string.Empty;
#else
        private DefaultInterpolatedStringHandler inner;

        public NoteText(int literalLength, int formattedCount, out bool shouldAppend)
        {
            shouldAppend = enabled;
            inner = shouldAppend ? new DefaultInterpolatedStringHandler(literalLength, formattedCount, CultureInfo.InvariantCulture) : default;
            On = shouldAppend;
        }

        internal bool On { get; }

        public void AppendLiteral(string value) => inner.AppendLiteral(value);

        public void AppendFormatted<T>(T value) => inner.AppendFormatted(value);

        internal string Text() => inner.ToStringAndClear();
#endif
    }

    internal readonly struct Probe : IDisposable
    {
        private readonly string? name;
        private readonly long start;

        internal Probe(string name, long start)
        {
            this.name = name;
            this.start = start;
        }

        public void Dispose()
        {
            if (name is null)
            {
                return;
            }
            double milliseconds = Maths.Elapsed(start).TotalMilliseconds;
            try
            {
                lock (gate)
                {
                    File.AppendAllText(Path.Combine(Path.GetTempPath(), "statical-builder-trace.log"),
                        DateTime.Now.ToString("HH:mm:ss.fff", CultureInfo.InvariantCulture) + " " + name + " "
                        + milliseconds.ToString(CultureInfo.InvariantCulture) + Environment.NewLine);
                }
            }
            catch (System.Exception)
            {
                // A trace failure must not interrupt the command being measured.
            }
        }
    }
}

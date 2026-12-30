// AutoCAD 2018 to 2024 run on the .NET Framework, whose library lacks some members the sources use. They are given here
// under the names and the namespaces the newer runtime has them, so the sources read the same for every AutoCAD; on the newer
// runtime (AutoCAD 2025 and later) this file adds only `Maths`, which forwards to the runtime.

using System;
using System.Collections.Generic;

namespace StaticalBuilder
{
    /// <summary>The two number helpers the .NET Framework lacks as static members of its own types.</summary>
    internal static class Maths
    {
#if NETFRAMEWORK
        internal static bool IsFinite(double value) => !double.IsNaN(value) && !double.IsInfinity(value);

        internal static double Clamp(double value, double min, double max)
        {
            if (min > max)
            {
                throw new ArgumentException($"'{min}' cannot be greater than {max}.");
            }
            return value < min ? min : value > max ? max : value;
        }

        internal static int Clamp(int value, int min, int max)
        {
            if (min > max)
            {
                throw new ArgumentException($"'{min}' cannot be greater than {max}.");
            }
            return value < min ? min : value > max ? max : value;
        }
#else
        internal static bool IsFinite(double value) => double.IsFinite(value);

        internal static double Clamp(double value, double min, double max) => Math.Clamp(value, min, max);

        internal static int Clamp(int value, int min, int max) => Math.Clamp(value, min, max);
#endif

        /// <summary>The time since a <see cref="System.Diagnostics.Stopwatch.GetTimestamp"/> reading.</summary>
        internal static TimeSpan Elapsed(long start) =>
            TimeSpan.FromTicks((long)((System.Diagnostics.Stopwatch.GetTimestamp() - start) * ((double)TimeSpan.TicksPerSecond / System.Diagnostics.Stopwatch.Frequency)));

        /// <summary>The milliseconds since the system started, as a 64-bit count that does not wrap.</summary>
        internal static long TickCount64() =>
            (long)(System.Diagnostics.Stopwatch.GetTimestamp() * (1000.0 / System.Diagnostics.Stopwatch.Frequency));
    }
}

#if NETFRAMEWORK
namespace System
{
    internal static class NetFxStrings
    {
        internal static string[] Split(this string text, char separator, StringSplitOptions options = StringSplitOptions.None) =>
            text.Split(new[] { separator }, options);

        internal static string[] Split(this string text, string separator, StringSplitOptions options = StringSplitOptions.None) =>
            text.Split(new[] { separator }, options);

        internal static bool Contains(this string text, string value, StringComparison comparison) => text.IndexOf(value, comparison) >= 0;

        internal static bool StartsWith(this string text, char value) => text.Length > 0 && text[0] == value;

        internal static bool EndsWith(this string text, char value) => text.Length > 0 && text[text.Length - 1] == value;

        internal static string Replace(this string text, string oldValue, string newValue, StringComparison comparison)
        {
            if (oldValue.Length == 0)
            {
                throw new ArgumentException("The value to replace is empty.", nameof(oldValue));
            }
            var result = new System.Text.StringBuilder(text.Length);
            int from = 0;
            while (true)
            {
                int at = text.IndexOf(oldValue, from, comparison);
                if (at < 0)
                {
                    break;
                }
                result.Append(text, from, at - from).Append(newValue);
                from = at + oldValue.Length;
            }
            return result.Append(text, from, text.Length - from).ToString();
        }

        /// <summary>An interpolated text appended in the given culture.</summary>
        internal static System.Text.StringBuilder Append(this System.Text.StringBuilder builder, IFormatProvider provider, FormattableString text) =>
            builder.Append(text.ToString(provider));
    }
}

namespace System.Collections.Generic
{
    internal static class NetFxCollections
    {
        internal static void Deconstruct<TKey, TValue>(this KeyValuePair<TKey, TValue> pair, out TKey key, out TValue value)
        {
            key = pair.Key;
            value = pair.Value;
        }

        internal static TValue GetValueOrDefault<TKey, TValue>(this IReadOnlyDictionary<TKey, TValue> dictionary, TKey key) =>
            dictionary.TryGetValue(key, out TValue value) ? value : default!;

        internal static TValue GetValueOrDefault<TKey, TValue>(this IReadOnlyDictionary<TKey, TValue> dictionary, TKey key, TValue fallback) =>
            dictionary.TryGetValue(key, out TValue value) ? value : fallback;

        internal static bool TryAdd<TKey, TValue>(this IDictionary<TKey, TValue> dictionary, TKey key, TValue value)
        {
            if (dictionary.ContainsKey(key))
            {
                return false;
            }
            dictionary.Add(key, value);
            return true;
        }

        internal static bool Remove<TKey, TValue>(this IDictionary<TKey, TValue> dictionary, TKey key, out TValue value)
        {
            if (dictionary.TryGetValue(key, out value))
            {
                dictionary.Remove(key);
                return true;
            }
            value = default!;
            return false;
        }
    }
}

namespace System.Linq
{
    internal static class NetFxLinq
    {
        internal static IEnumerable<(TFirst First, TSecond Second)> Zip<TFirst, TSecond>(this IEnumerable<TFirst> first, IEnumerable<TSecond> second) =>
            first.Zip(second, (a, b) => (a, b));
    }
}

namespace System.Runtime.CompilerServices
{
    internal static class NetFxWeakTables
    {
        internal static void AddOrUpdate<TKey, TValue>(this ConditionalWeakTable<TKey, TValue> table, TKey key, TValue value)
            where TKey : class
            where TValue : class
        {
            table.Remove(key);
            table.Add(key, value);
        }
    }
}

namespace System.Diagnostics
{
    internal static class NetFxProcesses
    {
        /// <summary>Ends the process, with every process it started when <paramref name="entireProcessTree"/> is set.</summary>
        internal static void Kill(this Process process, bool entireProcessTree)
        {
            if (entireProcessTree)
            {
                try
                {
                    var start = new ProcessStartInfo("taskkill.exe", "/PID " + process.Id.ToString(Globalization.CultureInfo.InvariantCulture) + " /T /F")
                    {
                        UseShellExecute = false,
                        CreateNoWindow = true,
                    };
                    using Process? killer = Process.Start(start);
                    if (killer is not null && killer.WaitForExit(10000) && killer.ExitCode == 0)
                    {
                        return;
                    }
                }
                catch (ComponentModel.Win32Exception)
                {
                    // Left to the plain end below.
                }
            }
            if (!process.HasExited)
            {
                process.Kill();
            }
        }
    }
}
#endif

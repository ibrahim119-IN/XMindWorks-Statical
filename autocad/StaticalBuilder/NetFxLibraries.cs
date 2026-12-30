#if NETFRAMEWORK
using System;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading;

namespace StaticalBuilder;

/// <summary>
/// The libraries this plugin brings beside it for AutoCAD 2018 to 2024 (the JSON reader and what it needs). On the .NET
/// Framework each of them asks for the others by an exact version, a program settles the differences in its own
/// configuration file, and a plugin has none: AutoCAD's file knows nothing of them, and AutoCAD or another plugin may hold
/// another version of one. So a request for any of them that the runtime could not answer is answered here with the copy
/// beside this assembly, whatever version was asked for.
/// </summary>
internal static class NetFxLibraries
{
    private static readonly string[] Names =
    {
        "Microsoft.Bcl.AsyncInterfaces",
        "System.Buffers",
        "System.Memory",
        "System.Numerics.Vectors",
        "System.Runtime.CompilerServices.Unsafe",
        "System.Text.Encodings.Web",
        "System.Text.Json",
        "System.Threading.Tasks.Extensions",
        "System.ValueTuple",
    };

    private static int installed;

    /// <summary>Runs before any code of this assembly, so the answer is in place before the first JSON text is read.</summary>
    [ModuleInitializer]
    internal static void Install()
    {
        if (Interlocked.Exchange(ref installed, 1) == 0)
        {
            AppDomain.CurrentDomain.AssemblyResolve += Resolve;
        }
    }

    private static Assembly? Resolve(object? sender, ResolveEventArgs args)
    {
        string? name = new AssemblyName(args.Name).Name;
        if (name is null || Array.FindIndex(Names, known => string.Equals(known, name, StringComparison.OrdinalIgnoreCase)) < 0)
        {
            return null;
        }
        string? folder = Path.GetDirectoryName(typeof(NetFxLibraries).Assembly.Location);
        if (string.IsNullOrEmpty(folder))
        {
            return null;
        }
        string path = Path.Combine(folder, name + ".dll");
        return File.Exists(path) ? Assembly.LoadFrom(path) : null;
    }
}
#endif

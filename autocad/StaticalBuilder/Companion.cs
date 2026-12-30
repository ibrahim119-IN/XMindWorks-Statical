using System;
using System.Reflection;

namespace StaticalBuilder;

/// Both products understand the same drawing records. Only one should initiate
/// follow-up geometry work after a plain AutoCAD command such as MOVE or ERASE.
/// The load notification only updates flags, never calls back into AutoCAD.
internal static class Companion
{
    private static volatile bool detailing, ui;
    internal static bool DetailingLoaded => detailing;
    internal static bool DetailingUiLoaded => ui;

    internal static void Start()
    {
        AppDomain.CurrentDomain.AssemblyLoad -= Loaded;
        AppDomain.CurrentDomain.AssemblyLoad += Loaded;
        foreach (var a in AppDomain.CurrentDomain.GetAssemblies()) Observe(a);
    }

    internal static void Stop() => AppDomain.CurrentDomain.AssemblyLoad -= Loaded;

    private static void Loaded(object? sender, AssemblyLoadEventArgs args) => Observe(args.LoadedAssembly);

    private static void Observe(Assembly a)
    {
        if (a.IsDynamic) return;
        string? name = a.GetName().Name;
        if (string.Equals(name, "ExtremeCAD.Structure", StringComparison.OrdinalIgnoreCase)) detailing = true;
        if (string.Equals(name, "ExtremeCAD.Structure.UI", StringComparison.OrdinalIgnoreCase)) ui = true;
    }
}

#if NETFRAMEWORK
using System.Runtime.CompilerServices;

namespace StaticalBuilder.UI;

/// <summary>AutoCAD 2018 to 2024: the libraries beside the plugin are answered for before any code of this assembly runs.</summary>
internal static class NetFxStart
{
    [ModuleInitializer]
    internal static void Run() => NetFxLibraries.Install();
}
#endif

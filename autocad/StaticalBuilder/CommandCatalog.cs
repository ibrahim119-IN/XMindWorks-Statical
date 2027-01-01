using System;

namespace StaticalBuilder;

/// Public names never leak into the existing structural DXF and native session protocol.
internal static class CommandCatalog
{
    internal const string Group = "STATICALBUILDER";
    internal const string Product = "XMindWorks Statical";
    internal const string FullDxf = "SBDXF";
    internal const string EtabsDxf = "SBETABSOUT";
    internal const string Properties = "SBPROPERTIES";
    internal const string Details = "SBDETAILS";
    internal const string Update = "SBSET";
    internal const string ConvertColumn = "SBCONVERTCOL";
    internal const string ConvertBeam = "SBCONVERTBEAM";
    internal const string ConvertSlab = "SBCONVERTSLAB";
    internal const string ConvertOpening = "SBCONVERTOPEN";
    internal const string Labels = "SBLABELS";
    internal const string LabelUnits = "SBLABELUNITS";
    internal const string Renumber = "SBNUMBER";

    internal static bool IsConvert(string command) =>
        command is ConvertColumn or ConvertBeam or ConvertSlab or ConvertOpening;

    // Translate the prefix only. Do not rewrite the user's layer names, block
    // names, drawing contents, paths or values embedded in the rest of a line.
    internal static string DisplayMessage(string line)
    {
        int split = line.IndexOf(':');
        if (split < 1 || split > 20) return line;
        string? replacement = line.Substring(0, split) switch
        {
            "STRFOOTING" => "SBFOOTING",
            "STRFOOTCOMBINE" => "SBCOMBINE",
            "STRFOOTSTRIP" => "SBSTRIP",
            "STRLEVEL" => "SBLEVEL",
            "STRLABELS" => Labels,
            "STRNUMBER" => Renumber,
            "COLGROUP" => "SBCOLGROUP",
            "STRUCTSET" => Update,
            "ETABSOUT" => EtabsDxf,
            "COLUMN" => "SBCOLUMN",
            "BEAM" => "SBBEAM",
            "SLAB" => "SBSLAB",
            "WALL" => "SBWALL",
            "OPENING" => "SBOPENING",
            _ => null
        };
        return replacement is null ? line : replacement + line.Substring(split);
    }

    internal static string EngineName(string command) => command switch
    {
        "SBCOLUMN" or ConvertColumn => "COLUMN",
        "SBBEAM" or "SBSTRAP" or ConvertBeam => "BEAM",
        "SBWALL" => "WALL",
        "SBSLAB" or ConvertSlab => "SLAB",
        "SBOPENING" or ConvertOpening => "OPENING",
        "SBCOLGROUP" => "COLGROUP",
        "SBLEVEL" => "STRLEVEL",
        "SBFOOTING" => "STRFOOTING",
        "SBCOMBINE" => "STRFOOTCOMBINE",
        "SBSTRIP" => "STRFOOTSTRIP",
        Labels or LabelUnits => "STRLABELS",
        Renumber => "STRNUMBER",
        _ => throw new ArgumentOutOfRangeException(nameof(command), command, "Unknown drawing command")
    };
}

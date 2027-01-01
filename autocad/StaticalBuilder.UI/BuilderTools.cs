using System.Collections.Generic;

namespace StaticalBuilder.UI;

/// Every item is local to this bundle. The first path is linework, the second
/// is the part the tool makes or changes. Both use the same 32 unit grid.
internal sealed record BuilderTool(
    string Command,
    string Label,
    string Tip,
    string Lines,
    string Accent,
    bool Compact = false,
    BuilderTool[]? Items = null);
internal sealed record BuilderPanel(string Title, params BuilderTool[] Tools);

internal static class BuilderTools
{
    internal static readonly IReadOnlyList<BuilderPanel> Panels = new BuilderPanel[]
    {
        new("Elements",
            new("SBCOLUMN", "Column", "Place or convert columns with base-point snap (Center/Corners/Edges). Edit size, rotation and state in Properties.",
                "M3 16H29 M16 3V29 M7 5H25V27H7Z", "M11 9H21V23H11Z M11 16L18 9 M14 23L21 16"),
            new("SBBEAM", "Beam", "Draw or convert a beam by its axis. Set width, depth, kind and justification.",
                "M3 7H9V25H3Z M23 7H29V25H23Z M2 16H30", "M9 11H23 M9 21H23 M13 11V21 M19 11V21"),
            new("SBWALL", "Wall", "Draw a wall path with structural thickness, face justification (Top/Zero/Bottom), state and auto-joining.",
                "M5 27V5H27V12H12V27Z", "M5 13L13 5 M15 12L22 5 M5 22L12 15 M20 12L27 5"),
            new("SBSLAB", "Slab", "Pick a bay, convert a boundary or draw a slab and set its type.",
                "M3 5H29V27H3Z M6 8H26V24H6Z", "M7 21L20 8 M13 24L26 11 M7 14L13 8 M20 24L26 18"),
            new("SBOPENING", "Opening", "Cut a rectangular slab opening from two corners.",
                "M3 4H29V28H3Z", "M9 10H23V22H9Z M9 10L23 22 M23 10L9 22", true),
            new("SBLEVEL", "Slab level", "Set a signed offset in metres for the selected slabs.",
                "M3 24H29 M8 28H24", "M16 4V23 M9 15L16 23L23 15 M9 7H23", true),
            new("SBCOLGROUP", "Group columns", "Group selected columns into blocks by their state.",
                "M3 11V4H10 M22 4H29V11 M29 21V28H22 M10 28H3V21", "M8 9H13V23H8Z M19 9H24V23H19Z", true),
            new("SBCONVERT", "Convert",
                "Convert existing CAD geometry (closed rectangles, lines or closed polylines) into smart structural elements.",
                "M3 7H11V25H3Z M12 16H17 M15 13L18 16L15 19",
                "M20 7H29V25H20Z M20 15L27 8 M22 25L29 18",
                false,
                new BuilderTool[]
                {
                    new(CommandCatalog.ConvertColumn, "Convert Columns",
                        "Convert closed rectangular polylines into structural columns (reads width, depth & rotation automatically).",
                        "M3 7H11V25H3Z M12 16H17 M15 13L18 16L15 19",
                        "M20 7H29V25H20Z M20 15L27 8 M22 25L29 18"),
                    new(CommandCatalog.ConvertBeam, "Convert Beams",
                        "Convert lines, open polylines or multilines into structural beams trimmed at column faces.",
                        "M3 16H12 M13 16H17 M15 13L18 16L15 19",
                        "M20 10H30 M20 22H30 M23 10V22 M27 10V22"),
                    new(CommandCatalog.ConvertSlab, "Convert Slabs",
                        "Convert closed polylines into structural slabs (supports Centrelines [CL] snapping onto beam axes).",
                        "M3 7H12V25H3Z M13 16H17 M15 13L18 16L15 19",
                        "M20 7H29V25H20Z M20 17L28 9 M22 25L29 18"),
                    new(CommandCatalog.ConvertOpening, "Convert Openings",
                        "Convert closed rectangular polylines into slab openings that trim hollow-block ribs and solid bands.",
                        "M3 8H12V24H3Z M13 16H17 M15 13L18 16L15 19",
                        "M20 8H29V24H20Z M20 8L29 24 M29 8L20 24")
                })),
        new("Foundations",
            new("SBFOOTING", "Footing", "Place an isolated footing under a column. Set sizes, level and plain concrete in Properties.",
                "M3 4H29V28H3Z M7 8H25V24H7Z", "M13 11H19V21H13Z M7 8L13 11 M19 21L25 24 M13 21L7 24 M19 11L25 8"),
            new("SBCOMBINE", "Combined", "Combine overlapping footings in one operation.",
                "M3 6H29V26H3Z M7 12H12V20H7Z M20 12H25V20H20Z", "M13 7V10 M19 7V10 M13 22V25 M19 22V25 M12 16H20"),
            new("SBSTRIP", "Strip", "Select at least two aligned columns to form a strip footing.",
                "M2 9H30V23H2Z M2 16H30", "M5 12H9V20H5Z M14 12H18V20H14Z M23 12H27V20H23Z"),
            new("SBSTRAP", "Strap beam", "Start a strap beam for the connection between boundary and inner footings.",
                "M2 8H11V24H2Z M20 6H30V26H20Z M5 13V19 M25 12V20", "M6 13H25 M6 19H25")),
        new("Properties",
            new BuilderTool(CommandCatalog.Properties, "Properties", "Edit the active drawing tool or selected structural elements.",
                "M4 6H28 M4 16H28 M4 26H28", "M9 3H14V9H9Z M20 13H25V19H20Z M12 23H17V29H12Z"),
            new BuilderTool("SBLABELMENU", "Labels",
                "Toggle automatic labels above beams, switch display units (mm/cm/m), label selected columns/walls, or renumber marks.",
                "M3 18H29 M3 25H29 M3 18V25 M29 18V25",
                "M7 5H25V14H7Z M10 9.5H22",
                false,
                new BuilderTool[]
                {
                    new(CommandCatalog.Labels, "Auto Labels",
                        "Turn automatic text labels above beams On/Off, or select columns and walls to label.",
                        "M3 18H29 M3 25H29 M3 18V25 M29 18V25",
                        "M7 5H25V14H7Z M10 9.5H22"),
                    new(CommandCatalog.LabelUnits, "Label Units (mm/cm/m)",
                        "Choose whether structural label dimensions display in millimetres (mm), centimetres (cm), or metres (m).",
                        "M3 17H29V26H3Z M8 17V21 M13 17V23 M18 17V21 M23 17V23",
                        "M6 6H26V13H6Z M10 9.5H15 M18 9.5H22"),
                    new(CommandCatalog.Renumber, "Renumber Marks",
                        "Renumber column, beam and wall marks (C1, B1, W1...) ascending or descending and refresh labels.",
                        "M5 6H13V14H5Z M5 18H13V26H5Z",
                        "M17 10H27 M17 22H27 M22 6L26 10L22 14")
                })),
        new("DXF export",
            new(CommandCatalog.FullDxf, "Full DXF", "Save a copy of the entire drawing including footings, blocks and annotations, in the drawing's original units.",
                "M4 3H19L25 9V14 M4 3V29H18 M19 3V9H25 M8 13H15V23H8Z", "M21 16V25 M16 21L21 26L26 21 M16 29H29"),
            new(CommandCatalog.EtabsDxf, "ETABS DXF", "Export ETABS geometry in metres. Footing outlines are excluded. No ETABS installation is needed.",
                "M3 9L13 4L24 9L14 14Z M3 9V24L14 29V14 M24 9V15 M3 16L14 21L20 18", "M18 23H30 M25 18L30 23L25 28"))
    };
}

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Autodesk.AutoCAD.Geometry;

// The runtime's own search, after the resolver below, also looks only beside
// this assembly: never a copy on PATH.
[assembly: DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory)]

namespace StaticalBuilder;

/// <summary>ETABSOUT's steps before the overwrite question, as Statical Builder runs them.</summary>
/// <param name="Lines">Lines to print and stop on; empty when the export can go ahead.</param>
/// <param name="Path">The file to write, when the export can go ahead.</param>
/// <param name="Exists">Whether that file is already there.</param>
internal sealed record EtabsPlan(IReadOnlyList<string> Lines, string? Path, bool Exists);

/// <summary>The reply of STRUCTCHECK and ETABSOUT: the lines to print and, for STRUCTCHECK, the warnings among them.</summary>
/// <param name="Lines">Lines to print, as before.</param>
/// <param name="Findings">STRUCTCHECK's warnings in the order of the lines; null when the core sent none (ETABSOUT, an older core).</param>
internal sealed record ReportReply(IReadOnlyList<string> Lines, IReadOnlyList<CheckFinding>? Findings);

/// <summary>One warning of STRUCTCHECK with what STRZOOM needs to take the engineer to it.</summary>
/// <param name="Text">The warning, as printed.</param>
/// <param name="Handles">The handles (hex) of the objects the warning names.</param>
/// <param name="At">The place the warning names, in drawing units; null when it names none.</param>
/// <param name="Span">Three metres in drawing units: the margin to frame the place with.</param>
internal sealed record CheckFinding(string Text, IReadOnlyList<string> Handles, Point2d? At, double Span);

/// <summary>One line of a connection report: what it is about, its text, and its tone ("info", "issue" or "note").</summary>
internal sealed record ConnectionRow(string Label, string Text, string Tone);

/// <summary>One beam framing into a column of the stack: its label, its depth (cm) and whether it ends at the column
/// (else it passes through).</summary>
internal sealed record ConnectionBeam(string Label, double DepthCm, bool Ends);

/// <summary>One step of a column stack: the footing or the name of a floor; <paramref name="Own"/> is the floor of the
/// column the report is about. The footing holds only its founding <paramref name="Level"/> (metres, the top of the
/// footing, T.O.F; null when not set). A floor holds that floor's column: its <paramref name="Handle"/> (hex), the <paramref name="Level"/> of the
/// floor's top and the <paramref name="Bottom"/> of the column (metres, null when not known), its
/// <paramref name="Section"/> text (B x H as the record states it, in <paramref name="WidthCm"/> and
/// <paramref name="DepthCm"/>), its <paramref name="Bars"/> in short form (null with no reinforcement), its
/// <paramref name="State"/>, whether its section or bars differ from the column below, the thickest slab touching it
/// and the beams that frame in. A footing step that is a footing of the drawing also holds its
/// <paramref name="FootingName"/>, its <paramref name="FootingDepthCm"/> and its underside <paramref name="FootingBottom"/>
/// (B.O.F, metres, null when no founding level is stated); its <paramref name="Level"/> is then its top (T.O.F).
/// Everything the stack picture of the palette draws.</summary>
internal sealed record ConnectionStep(string Label, bool Own, bool Footing, string? Handle, double? Level,
    double? Bottom, string? Section, double? WidthCm, double? DepthCm, string? Bars, string? State,
    bool SectionChanged, bool BarsChanged, double? SlabCm, IReadOnlyList<ConnectionBeam> Beams,
    string? FootingName = null, double? FootingDepthCm = null, double? FootingBottom = null);

/// <summary>What the core says one column, beam or slab is connected to: <paramref name="Rows"/> and
/// <paramref name="Stack"/> for the palette, <paramref name="Lines"/> for the command line.</summary>
internal sealed record ConnectionReport(string Handle, string Kind, string Title, string? Floor,
    IReadOnlyList<ConnectionRow> Rows, IReadOnlyList<ConnectionStep> Stack, bool FloorsDefined,
    IReadOnlyList<string> Lines, IReadOnlyList<string> Issues, IReadOnlyList<string> Notes,
    FootingPlan? Plan = null);

/// <summary>A footing's plan for the palette's footing picture (ecad::structural::connect::FootingPlan): cm in the
/// footing's own axes, x along B (left to right), y along L (bottom to top), from its centre. <paramref name="Projections"/>
/// are left, right, bottom and top from the column faces (null when it carries no column); <paramref name="Neighbour"/>
/// names its flush sides (null when every side projects).</summary>
internal sealed record FootingPlan(double BCm, double LCm, IReadOnlyList<IReadOnlyList<(double X, double Y)>> Columns,
    IReadOnlyList<double>? Projections, string? Neighbour);

/// <summary>The core's answer to a connections request: the reports, the handles it has no report for, the notes
/// about the whole drawing and the elements outside every floor boundary (such as "Column 2A3"). <paramref name="Error"/>
/// is the refusal to print when the drawing cannot be read for connections; null otherwise.</summary>
internal sealed record ConnectionsReply(string? Error, IReadOnlyList<ConnectionReport> Reports,
    IReadOnlyList<string> Unknown, IReadOnlyList<string> Notes, IReadOnlyList<string> Outside);

internal sealed record SessionReply(string Status, IReadOnlyList<(string Kind, string Text)> Lines,
    ToolStep? Command, ToolPanel? Panel, Commit? Commit, string? Error);

internal sealed record ToolPanel(string Kind, IReadOnlyList<PanelControl> Controls);

internal sealed record PanelControl(string Field, string Label, string? Value, IReadOnlyList<string>? Choices);

internal sealed record ToolStep(string Name, string Prompt, IReadOnlyList<string> Accepts,
    IReadOnlyList<(string Label, string Keyword)> Options, Point3d? Base);

internal sealed record Commit(string? Dxf, IReadOnlyList<string> Added, IReadOnlyList<string> Modified,
    IReadOnlyList<string> Removed, IReadOnlyDictionary<string, IReadOnlyList<string>> Links,
    IReadOnlyList<string> Blocks, int? Insunits, IReadOnlyList<XRecordWrite> XRecords,
    IReadOnlyList<LayerColour> Layers);

/// <summary>A layer's new colour: an ACI number or a true colour, set on the layer of that name when it exists.</summary>
/// <param name="Name">The layer's name.</param>
/// <param name="Aci">The colour index (1 to 255), or null for a true colour.</param>
/// <param name="Rgb">Red, green and blue of a true colour, or null for an index colour.</param>
internal sealed record LayerColour(string Name, short? Aci, (byte R, byte G, byte B)? Rgb);

/// <summary>An XRecord of the Model layout's extension dictionary that the core changed: replaced whole, except the entries it keeps.</summary>
/// <param name="Name">The record's name in the dictionary.</param>
/// <param name="Entries">Every entry the core writes, in order.</param>
/// <param name="Keep">Group codes whose entries the record already holds and keeps, ahead of the written ones (the
/// style record's floor height, which the plugin writes itself); empty to replace the whole record.</param>
internal sealed record XRecordWrite(string Name, IReadOnlyList<XRecordEntry> Entries, IReadOnlyList<int> Keep);

/// <summary>One entry of an <see cref="XRecordWrite"/>: a 16-bit integer or a string, by its group code.</summary>
internal sealed record XRecordEntry(int Code, short? Int16, string? Text);

internal static class NativeCore
{
    private const string Library = "statical_builder_core";
    internal const uint AbiVersion = 1;
    private const string Unreadable = "the core library returned an unreadable reply.";

    // Set only after a matching answer, so a failed first call (a missing DLL,
    // say) is asked again next time instead of being remembered.
    private static volatile bool compatible;

    static NativeCore()
    {
#if NETFRAMEWORK
        // The .NET Framework (AutoCAD 2018 to 2024) has no import resolver: the copy beside this assembly is loaded once by
        // its full path, and every import after that finds the loaded module by its name. A failed load is left to the
        // runtime's own search (beside this assembly only, by the attribute above), which raises DllNotFoundException.
        LoadLibraryExW(CorePath(), IntPtr.Zero, LoadWithAlteredSearchPath);
#else
        // The plugin's own copy. A failed load returns Zero and the
        // runtime raises DllNotFoundException with its own reason; the next
        // command tries again.
        NativeLibrary.SetDllImportResolver(typeof(NativeCore).Assembly, (name, assembly, searchPath) =>
            name == Library
                && NativeLibrary.TryLoad(CorePath(), out IntPtr handle)
                ? handle
                : IntPtr.Zero);
#endif
    }

    /// <summary>The core library's file: beside this assembly (a packed bundle has a copy in every series folder), else one
    /// folder up (the installer writes the one copy every AutoCAD series shares into the bundle's Contents folder).</summary>
    private static string CorePath()
    {
        string folder = Path.GetDirectoryName(typeof(NativeCore).Assembly.Location)!;
        string beside = Path.Combine(folder, "statical_builder_core.dll");
        if (File.Exists(beside))
        {
            return beside;
        }
        string? above = Path.GetDirectoryName(folder);
        return above is null ? beside : Path.Combine(above, "statical_builder_core.dll");
    }

#if NETFRAMEWORK
    private const uint LoadWithAlteredSearchPath = 0x00000008;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);

    /// <summary>The UTF-8 text at <paramref name="text"/> up to its ending zero (the .NET Framework has no reader of its own).</summary>
    private static unsafe string? Utf8Text(IntPtr text)
    {
        if (text == IntPtr.Zero)
        {
            return null;
        }
        byte* start = (byte*)text;
        int length = 0;
        while (start[length] != 0)
        {
            length++;
        }
        return length == 0 ? string.Empty : Encoding.UTF8.GetString(start, length);
    }
#else
    private static string? Utf8Text(IntPtr text) => Marshal.PtrToStringUTF8(text);
#endif

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern uint sb_acad_abi_version();

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_structure_report(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string input,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string? output);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_etabs_plan(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string input,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string name,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string openFiles);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_begin(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string snapshot,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_changed(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string path,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_struct_properties(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_connections(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string snapshot,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_property(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string snapshot,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_input(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string input);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_preview(double x, double y, double z);

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sb_acad_session_end();

    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    private static extern void sb_acad_free(IntPtr text);

    private static void EnsureCompatible()
    {
        if (compatible)
        {
            return;
        }
        uint got = sb_acad_abi_version();
        if (got != AbiVersion)
        {
            throw new InvalidOperationException(
                $"the core library statical_builder_core.dll does not match this plugin (interface {got}, expected {AbiVersion}).");
        }
        compatible = true;
    }

    /// <summary>STRUCTCHECK when <paramref name="output"/> is null, else ETABSOUT writing it.</summary>
    internal static ReportReply StructureReport(string input, string? output)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_structure_report(input, output));
        return new ReportReply(Lines(reply.RootElement), Findings(reply.RootElement));
    }

    /// <summary>ETABSOUT's name rule, open-drawing refusal and export check; writes nothing.</summary>
    internal static EtabsPlan PlanEtabs(string input, string name, IEnumerable<string> openFiles)
    {
        EnsureCompatible();
        string open;
        using (var buffer = new MemoryStream())
        {
            using (var writer = new Utf8JsonWriter(buffer))
            {
                writer.WriteStartArray();
                foreach (string file in openFiles)
                {
                    writer.WriteStringValue(file);
                }
                writer.WriteEndArray();
            }
            open = Encoding.UTF8.GetString(buffer.ToArray());
        }
        using JsonDocument reply = Take(sb_acad_etabs_plan(input, name, open));
        JsonElement root = reply.RootElement;
        IReadOnlyList<string> lines = Lines(root);
        string? path = null;
        bool exists = false;
        if (root.TryGetProperty("path", out JsonElement pathElement) && pathElement.ValueKind != JsonValueKind.Null)
        {
            path = pathElement.ValueKind == JsonValueKind.String
                ? pathElement.GetString()
                : throw new InvalidOperationException(Unreadable);
        }
        // With a path to write, "exists" decides the overwrite question: it
        // must be there and be true or false.
        if (path is not null)
        {
            if (!root.TryGetProperty("exists", out JsonElement existsElement))
            {
                throw new InvalidOperationException(Unreadable);
            }
            exists = existsElement.ValueKind switch
            {
                JsonValueKind.True => true,
                JsonValueKind.False => false,
                _ => throw new InvalidOperationException(Unreadable),
            };
        }
        if (lines.Count == 0 && string.IsNullOrEmpty(path))
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new EtabsPlan(lines, path, exists);
    }

    internal static SessionReply Begin(string snapshot, string command, IReadOnlyList<string> selection, string workDir)
    {
        EnsureCompatible();
        string request = Json(writer =>
        {
            writer.WriteString("command", command);
            WriteStrings(writer, "selection", selection);
            writer.WriteString("work_dir", workDir);
        });
        using JsonDocument reply = Take(sb_acad_session_begin(snapshot, request));
        return ReadSession(reply.RootElement);
    }

    internal static SessionReply SessionChanged(string dxfPath, string requestJson)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_session_changed(dxfPath, requestJson));
        return ReadSession(reply.RootElement);
    }

    internal static string StructProperties(string request)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_struct_properties(request));
        return reply.RootElement.GetRawText();
    }

    internal static (string Status, ToolPanel? Panel, IReadOnlyList<string> Parents, string? Error)
        ReadStructProperties(string request)
    {
        using JsonDocument reply = JsonDocument.Parse(StructProperties(request));
        JsonElement root = reply.RootElement;
        string status = Text(Member(root, "status"));
        return (status, status == "completed" ? ReadPanel(Member(root, "panel")) : null,
            status == "needs" ? Strings(Member(root, "parents")) : Array.Empty<string>(),
            NullableText(Member(root, "error")));
    }

    /// <summary>What the elements named in the request (handles, or all of them) are connected to, from a copy of the
    /// drawing (ecad::structural::connect).</summary>
    internal static string Connections(string snapshot, string request)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_connections(snapshot, request));
        return reply.RootElement.GetRawText();
    }

    internal static ConnectionsReply ReadConnections(string json)
    {
        using JsonDocument reply = JsonDocument.Parse(json);
        JsonElement root = reply.RootElement;
        string status = Text(Member(root, "status"));
        if (status == "failed")
        {
            throw new InvalidOperationException(Text(Member(root, "error")));
        }
        if (status == "refused")
        {
            return new ConnectionsReply(Text(Member(root, "error")), Array.Empty<ConnectionReport>(),
                Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>());
        }
        if (status != "completed")
        {
            throw new InvalidOperationException(Unreadable);
        }
        var reports = new List<ConnectionReport>();
        foreach (JsonElement report in Elements(Member(root, "reports")))
        {
            var rows = new List<ConnectionRow>();
            foreach (JsonElement row in Elements(Member(report, "rows")))
            {
                rows.Add(new ConnectionRow(Text(Member(row, "label")), Text(Member(row, "text")),
                    Text(Member(row, "tone"))));
            }
            var stack = new List<ConnectionStep>();
            foreach (JsonElement step in Elements(Member(report, "stack")))
            {
                var beams = new List<ConnectionBeam>();
                foreach (JsonElement beam in Elements(Member(step, "beams")))
                {
                    beams.Add(new ConnectionBeam(Text(Member(beam, "label")), Number(Member(beam, "depth_cm")),
                        Flag(Member(beam, "ends"))));
                }
                stack.Add(new ConnectionStep(Text(Member(step, "label")), Flag(Member(step, "own")),
                    Flag(Member(step, "footing")), NullableText(Member(step, "handle")),
                    OptionalNumber(step, "level"), OptionalNumber(step, "bottom"),
                    NullableText(Member(step, "section")), OptionalNumber(step, "width_cm"),
                    OptionalNumber(step, "depth_cm"), NullableText(Member(step, "bars")),
                    NullableText(Member(step, "state")), Flag(Member(step, "section_changed")),
                    Flag(Member(step, "bars_changed")), OptionalNumber(step, "slab_cm"), beams,
                    NullableText(Member(step, "footing_name")), OptionalNumber(step, "footing_depth_cm"),
                    OptionalNumber(step, "footing_bottom")));
            }
            reports.Add(new ConnectionReport(Text(Member(report, "handle")), Text(Member(report, "kind")),
                Text(Member(report, "title")), NullableText(Member(report, "floor")), rows, stack,
                Flag(Member(report, "floors_defined")), Strings(Member(report, "lines")), Strings(Member(report, "issues")),
                Strings(Member(report, "notes")), ReadFootingPlan(report)));
        }
        var outside = new List<string>();
        foreach (JsonElement item in Elements(Member(root, "outside")))
        {
            outside.Add($"{Text(Member(item, "kind"))} {Text(Member(item, "handle"))}");
        }
        return new ConnectionsReply(null, reports, Strings(Member(root, "unknown")), Strings(Member(root, "notes")),
            outside);
    }

    // A report's footing plan; null for any other element (and for a core that sends none).
    private static FootingPlan? ReadFootingPlan(JsonElement report)
    {
        if (!report.TryGetProperty("footing_plan", out JsonElement plan) || plan.ValueKind == JsonValueKind.Null)
        {
            return null;
        }
        var columns = new List<IReadOnlyList<(double X, double Y)>>();
        foreach (JsonElement column in Elements(Member(plan, "columns")))
        {
            var corners = new List<(double X, double Y)>();
            foreach (JsonElement corner in Elements(column))
            {
                var xy = Elements(corner).Select(Number).ToArray();
                if (xy.Length != 2)
                {
                    throw new InvalidOperationException(Unreadable);
                }
                corners.Add((xy[0], xy[1]));
            }
            columns.Add(corners);
        }
        JsonElement sides = Member(plan, "projections");
        IReadOnlyList<double>? projections = sides.ValueKind == JsonValueKind.Null ? null : Elements(sides).Select(Number).ToArray();
        if (projections is { Count: not 4 })
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new FootingPlan(Number(Member(plan, "b_cm")), Number(Member(plan, "l_cm")), columns, projections,
            NullableText(Member(plan, "neighbour")));
    }

    internal static double? OptionalNumber(JsonElement root, string name)
    {
        JsonElement value = Member(root, name);
        return value.ValueKind == JsonValueKind.Null ? null : Number(value);
    }

    private static bool Flag(JsonElement value)
    {
        return value.ValueKind switch
        {
            JsonValueKind.True => true,
            JsonValueKind.False => false,
            _ => throw new InvalidOperationException(Unreadable)
        };
    }

    private static Point3d Point(JsonElement value)
    {
        if (value.ValueKind != JsonValueKind.Array || value.GetArrayLength() != 3)
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new Point3d(Number(value[0]), Number(value[1]), Number(value[2]));
    }

    private static double Number(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Number && value.TryGetDouble(out double number)
            && Maths.IsFinite(number)
            ? number
            : throw new InvalidOperationException(Unreadable);
    }

    internal static SessionReply SessionProperty(string snapshot, string request)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_session_property(snapshot, request));
        return ReadSession(reply.RootElement);
    }

    internal static SessionReply Input(string kind)
    {
        using var trace = Trace.Measure("NativeCore.Input");
        return SendInput(writer => writer.WriteString("kind", kind));
    }

    internal static SessionReply Input(string kind, string text)
    {
        using var trace = Trace.Measure("NativeCore.Input");
        return SendInput(writer =>
        {
            writer.WriteString("kind", kind);
            writer.WriteString("text", text);
        });
    }

    internal static SessionReply Input(double x, double y, double z)
    {
        using var trace = Trace.Measure("NativeCore.Input");
        return SendInput(writer =>
        {
            writer.WriteString("kind", "point");
            writer.WriteStartArray("point");
            writer.WriteNumberValue(x);
            writer.WriteNumberValue(y);
            writer.WriteNumberValue(z);
            writer.WriteEndArray();
        });
    }

    internal static SessionReply Input(IReadOnlyList<string> handles)
    {
        using var trace = Trace.Measure("NativeCore.Input");
        return SendInput(writer =>
        {
            writer.WriteString("kind", "selection");
            WriteStrings(writer, "handles", handles);
        });
    }

    internal static SessionReply Control(string field, string value)
    {
        using var trace = Trace.Measure("NativeCore.Control");
        return SendInput(writer =>
        {
            writer.WriteString("kind", "control");
            writer.WriteString("field", field);
            writer.WriteString("value", value);
        });
    }

    private static SessionReply SendInput(Action<Utf8JsonWriter> write)
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_session_input(Json(write)));
        return ReadSession(reply.RootElement);
    }

    internal static IReadOnlyList<double[][]> Preview(double x, double y, double z)
    {
        using var trace = Trace.Measure("NativeCore.Preview");
        try
        {
            EnsureCompatible();
            using JsonDocument reply = Take(sb_acad_session_preview(x, y, z));
            var polylines = new List<double[][]>();
            foreach (JsonElement polyline in Elements(Member(reply.RootElement, "polylines")))
            {
                var points = new List<double[]>();
                foreach (JsonElement point in Elements(polyline))
                {
                    if (point.ValueKind != JsonValueKind.Array || point.GetArrayLength() != 3)
                    {
                        throw new InvalidOperationException(Unreadable);
                    }
                    var coordinates = new double[3];
                    for (int i = 0; i < coordinates.Length; i++)
                    {
                        JsonElement coordinate = point[i];
                        if (coordinate.ValueKind != JsonValueKind.Number
                            || !coordinate.TryGetDouble(out coordinates[i]) || !Maths.IsFinite(coordinates[i]))
                        {
                            throw new InvalidOperationException(Unreadable);
                        }
                    }
                    points.Add(coordinates);
                }
                polylines.Add(points.ToArray());
            }
            return polylines;
        }
        catch (System.Exception)
        {
            return Array.Empty<double[][]>();
        }
    }

    internal static string End()
    {
        EnsureCompatible();
        using JsonDocument reply = Take(sb_acad_session_end());
        return Text(Member(reply.RootElement, "status"));
    }

    private static string Json(Action<Utf8JsonWriter> write)
    {
        using var buffer = new MemoryStream();
        using (var writer = new Utf8JsonWriter(buffer))
        {
            writer.WriteStartObject();
            write(writer);
            writer.WriteEndObject();
        }
        return Encoding.UTF8.GetString(buffer.ToArray());
    }

    private static void WriteStrings(Utf8JsonWriter writer, string name, IReadOnlyList<string> values)
    {
        writer.WriteStartArray(name);
        foreach (string value in values)
        {
            writer.WriteStringValue(value);
        }
        writer.WriteEndArray();
    }

    private static SessionReply ReadSession(JsonElement root)
    {
        string status = Text(Member(root, "status"));
        var lines = new List<(string Kind, string Text)>();
        foreach (JsonElement line in Elements(Member(root, "lines")))
        {
            lines.Add((Text(Member(line, "kind")), Text(Member(line, "text"))));
        }
        ToolStep? command = null;
        JsonElement commandElement = Member(root, "command");
        if (commandElement.ValueKind != JsonValueKind.Null)
        {
            var options = new List<(string Label, string Keyword)>();
            foreach (JsonElement option in Elements(Member(commandElement, "options")))
            {
                options.Add((Text(Member(option, "label")), Text(Member(option, "keyword"))));
            }
            Point3d? basePoint = null;
            if (commandElement.TryGetProperty("base", out JsonElement baseElement)
                && baseElement.ValueKind != JsonValueKind.Null)
            {
                if (baseElement.ValueKind != JsonValueKind.Array || baseElement.GetArrayLength() != 3)
                {
                    throw new InvalidOperationException(Unreadable);
                }
                var coordinates = new double[3];
                for (int i = 0; i < coordinates.Length; i++)
                {
                    JsonElement coordinate = baseElement[i];
                    if (coordinate.ValueKind != JsonValueKind.Number
                        || !coordinate.TryGetDouble(out coordinates[i]) || !Maths.IsFinite(coordinates[i]))
                    {
                        throw new InvalidOperationException(Unreadable);
                    }
                }
                basePoint = new Point3d(coordinates[0], coordinates[1], coordinates[2]);
            }
            command = new ToolStep(Text(Member(commandElement, "name")), Text(Member(commandElement, "prompt")),
                Strings(Member(commandElement, "accepts")), options, basePoint);
        }
        ToolPanel? panel = ReadPanel(Member(root, "panel"));
        Commit? commit = null;
        JsonElement commitElement = Member(root, "commit");
        if (commitElement.ValueKind != JsonValueKind.Null)
        {
            JsonElement linksElement = Member(commitElement, "links");
            if (linksElement.ValueKind != JsonValueKind.Object)
            {
                throw new InvalidOperationException(Unreadable);
            }
            var links = new Dictionary<string, IReadOnlyList<string>>();
            foreach (JsonProperty link in linksElement.EnumerateObject())
            {
                links.Add(link.Name, Strings(link.Value));
            }
            int? insunits = null;
            JsonElement unitsElement = Member(commitElement, "insunits");
            if (unitsElement.ValueKind != JsonValueKind.Null)
            {
                if (unitsElement.ValueKind != JsonValueKind.Number || !unitsElement.TryGetInt32(out int units))
                {
                    throw new InvalidOperationException(Unreadable);
                }
                insunits = units;
            }
            IReadOnlyList<string> blocks = commitElement.TryGetProperty("blocks", out JsonElement blocksElement)
                ? Strings(blocksElement)
                : Array.Empty<string>();
            // Present only when the core changed a record of the drawing's own (the mark catalogue).
            IReadOnlyList<XRecordWrite> xrecords = commitElement.TryGetProperty("xrecords", out JsonElement xrecordsElement)
                ? ReadXRecords(xrecordsElement)
                : Array.Empty<XRecordWrite>();
            // Present only when the core changed a layer's colour (a style edit in the palette).
            IReadOnlyList<LayerColour> layers = commitElement.TryGetProperty("layers", out JsonElement layersElement)
                ? ReadLayers(layersElement)
                : Array.Empty<LayerColour>();
            commit = new Commit(NullableText(Member(commitElement, "dxf")),
                Strings(Member(commitElement, "added")), Strings(Member(commitElement, "modified")),
                Strings(Member(commitElement, "removed")), links, blocks, insunits, xrecords, layers);
        }
        return new SessionReply(status, lines, command, panel, commit, NullableText(Member(root, "error")));
    }

    private static IReadOnlyList<XRecordWrite> ReadXRecords(JsonElement element)
    {
        var records = new List<XRecordWrite>();
        foreach (JsonElement record in Elements(element))
        {
            var entries = new List<XRecordEntry>();
            foreach (JsonElement entry in Elements(Member(record, "entries")))
            {
                JsonElement code = Member(entry, "code");
                if (code.ValueKind != JsonValueKind.Number || !code.TryGetInt32(out int number))
                {
                    throw new InvalidOperationException(Unreadable);
                }
                if (entry.TryGetProperty("i16", out JsonElement integer))
                {
                    if (integer.ValueKind != JsonValueKind.Number || !integer.TryGetInt16(out short value))
                    {
                        throw new InvalidOperationException(Unreadable);
                    }
                    entries.Add(new XRecordEntry(number, value, null));
                }
                else
                {
                    entries.Add(new XRecordEntry(number, null, Text(Member(entry, "s"))));
                }
            }
            // Present only on a record some of whose entries the core leaves to the plugin.
            var keep = new List<int>();
            if (record.TryGetProperty("keep", out JsonElement keepElement))
            {
                if (keepElement.ValueKind != JsonValueKind.Array)
                {
                    throw new InvalidOperationException(Unreadable);
                }
                foreach (JsonElement kept in keepElement.EnumerateArray())
                {
                    if (kept.ValueKind != JsonValueKind.Number || !kept.TryGetInt32(out int number))
                    {
                        throw new InvalidOperationException(Unreadable);
                    }
                    keep.Add(number);
                }
            }
            records.Add(new XRecordWrite(Text(Member(record, "name")), entries, keep));
        }
        return records;
    }

    private static IReadOnlyList<LayerColour> ReadLayers(JsonElement element)
    {
        var layers = new List<LayerColour>();
        foreach (JsonElement layer in Elements(element))
        {
            string name = Text(Member(layer, "name"));
            if (layer.TryGetProperty("aci", out JsonElement aci))
            {
                if (aci.ValueKind != JsonValueKind.Number || !aci.TryGetInt16(out short index) || index < 1 || index > 255)
                {
                    throw new InvalidOperationException(Unreadable);
                }
                layers.Add(new LayerColour(name, index, null));
                continue;
            }
            JsonElement rgb = Member(layer, "rgb");
            if (rgb.ValueKind != JsonValueKind.Array || rgb.GetArrayLength() != 3)
            {
                throw new InvalidOperationException(Unreadable);
            }
            var channels = new byte[3];
            for (int i = 0; i < channels.Length; i++)
            {
                JsonElement channel = rgb[i];
                if (channel.ValueKind != JsonValueKind.Number || !channel.TryGetByte(out channels[i]))
                {
                    throw new InvalidOperationException(Unreadable);
                }
            }
            layers.Add(new LayerColour(name, null, (channels[0], channels[1], channels[2])));
        }
        return layers;
    }

    private static ToolPanel? ReadPanel(JsonElement panel)
    {
        if (panel.ValueKind == JsonValueKind.Null)
        {
            return null;
        }
        var controls = new List<PanelControl>();
        foreach (JsonElement control in Elements(Member(panel, "controls")))
        {
            JsonElement choices = Member(control, "choices");
            controls.Add(new PanelControl(Text(Member(control, "field")), Text(Member(control, "label")),
                NullableText(Member(control, "value")),
                choices.ValueKind == JsonValueKind.Null ? null : Strings(choices)));
        }
        return new ToolPanel(Text(Member(panel, "kind")), controls);
    }

    private static JsonElement Member(JsonElement root, string name)
    {
        if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty(name, out JsonElement value))
        {
            throw new InvalidOperationException(Unreadable);
        }
        return value;
    }

    private static string Text(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.String
            ? value.GetString()!
            : throw new InvalidOperationException(Unreadable);
    }

    private static string? NullableText(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Null ? null : Text(value);
    }

    private static JsonElement.ArrayEnumerator Elements(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Array
            ? value.EnumerateArray()
            : throw new InvalidOperationException(Unreadable);
    }

    private static IReadOnlyList<string> Strings(JsonElement value)
    {
        var result = new List<string>();
        foreach (JsonElement item in Elements(value))
        {
            result.Add(Text(item));
        }
        return result;
    }

    /// <summary>Reads and frees a reply from the core library.</summary>
    private static JsonDocument Take(IntPtr text)
    {
        string? json;
        try
        {
            json = Utf8Text(text);
        }
        finally
        {
            sb_acad_free(text);
        }
        if (json is null)
        {
            throw new InvalidOperationException(Unreadable);
        }
        try
        {
            JsonDocument reply = JsonDocument.Parse(json);
            if (reply.RootElement.ValueKind != JsonValueKind.Object)
            {
                reply.Dispose();
                throw new InvalidOperationException(Unreadable);
            }
            return reply;
        }
        catch (JsonException)
        {
            throw new InvalidOperationException(Unreadable);
        }
    }

    /// <summary>
    /// STRUCTCHECK's findings. They only serve STRZOOM, so a reply without them or with a member of another shape
    /// reads as none: the lines still print.
    /// </summary>
    private static IReadOnlyList<CheckFinding>? Findings(JsonElement root)
    {
        if (!root.TryGetProperty("findings", out JsonElement findings) || findings.ValueKind != JsonValueKind.Array)
        {
            return null;
        }
        var result = new List<CheckFinding>();
        foreach (JsonElement finding in findings.EnumerateArray())
        {
            if (finding.ValueKind != JsonValueKind.Object
                || !finding.TryGetProperty("text", out JsonElement text) || text.ValueKind != JsonValueKind.String
                || !finding.TryGetProperty("handles", out JsonElement handles) || handles.ValueKind != JsonValueKind.Array)
            {
                return null;
            }
            var list = new List<string>();
            foreach (JsonElement handle in handles.EnumerateArray())
            {
                if (handle.ValueKind != JsonValueKind.String)
                {
                    return null;
                }
                list.Add(handle.GetString()!);
            }
            Point2d? at = null;
            if (finding.TryGetProperty("at", out JsonElement place) && place.ValueKind == JsonValueKind.Array
                && place.GetArrayLength() == 2 && place[0].ValueKind == JsonValueKind.Number
                && place[1].ValueKind == JsonValueKind.Number)
            {
                at = new Point2d(place[0].GetDouble(), place[1].GetDouble());
            }
            double span = finding.TryGetProperty("span", out JsonElement margin) && margin.ValueKind == JsonValueKind.Number
                ? margin.GetDouble()
                : 0.0;
            result.Add(new CheckFinding(text.GetString()!, list, at, span));
        }
        return result;
    }

    private static IReadOnlyList<string> Lines(JsonElement root)
    {
        if (!root.TryGetProperty("lines", out JsonElement lines) || lines.ValueKind != JsonValueKind.Array)
        {
            throw new InvalidOperationException(Unreadable);
        }
        var result = new List<string>();
        foreach (JsonElement line in lines.EnumerateArray())
        {
            if (line.ValueKind != JsonValueKind.String)
            {
                throw new InvalidOperationException(Unreadable);
            }
            result.Add(line.GetString()!);
        }
        return result;
    }
}

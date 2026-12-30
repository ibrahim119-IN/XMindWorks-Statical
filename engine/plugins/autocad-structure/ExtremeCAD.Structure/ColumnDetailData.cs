using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json;

namespace ExtremeCAD.Structure;

/// <summary>A beam at a face of a column's top joint: its mark (<c>""</c> when it has none), its width and full depth, how
/// far it rises above the floor's level (T.O.C.; more than 0 only for an inverted beam, whose soffit is then
/// <c>UpperMm - DepthMm</c> from T.O.C.), its kind as the record names it, and its axis's distance from the column's centre,
/// all in mm. On the near and far faces the offset runs along the elevation's horizontal axis (positive to the right), on
/// the left and right faces across the view (core: the joint's beam, K5).</summary>
internal sealed record ColBeam(string Label, double WidthMm, double DepthMm, double UpperMm, string Kind, double OffsetMm);

/// <summary>A slab at a face of a column's top joint: its thickness, its top from the floor's level (T.O.C.; negative when
/// sunk), mm, and its kind as the record names it (core: the joint's slab, K5).</summary>
internal sealed record ColSlab(double ThicknessMm, double TopMm, string Kind);

/// <summary>What frames one face of a column's top joint: the beam, the slab seen beyond the cut and the slab on the
/// viewer's side of the same beam when its thickness or top differs; each null when there is none. The near and far faces
/// never carry a slab.</summary>
internal sealed record ColFace(ColBeam? Beam, ColSlab? Slab, ColSlab? SlabNear);

/// <summary>The four faces of a storey's top joint in the frame of the stack's elevation (the lowest storey's): left and
/// right are the two ends of its horizontal axis, near the face toward the viewer (the half the cut removes), far the face
/// beyond the cut. The core remaps a storey turned in plan into this frame, so the sheet never rotates them (core: the
/// segment's joint, K5).</summary>
internal sealed record ColJoint(ColFace Left, ColFace Right, ColFace Near, ColFace Far);

/// <summary>A point of a section in mm, x along its smaller side and y along its larger, from its centre (core: a
/// <c>[x, y]</c> pair of [f64; 2]).</summary>
internal sealed record ColPoint(double X, double Y);

/// <summary>A run of tie levels at one spacing, from <c>FromMm</c> to <c>ToMm</c> above the column's foot; its kind is
/// EndBottom, Middle, EndTop or Joint (core: TieZone).</summary>
internal static class ColTieOutline
{
    /// <summary>The outline a tie of the core's reply carries, null when it carries none.</summary>
    internal static IReadOnlyList<(double X, double Y)>? Of(System.Text.Json.JsonElement tie)
    {
        if (!tie.TryGetProperty("outline_mm", out System.Text.Json.JsonElement outline)
            || outline.ValueKind != System.Text.Json.JsonValueKind.Array)
        {
            return null;
        }
        var points = new List<(double X, double Y)>();
        foreach (System.Text.Json.JsonElement point in outline.EnumerateArray())
        {
            if (point.ValueKind != System.Text.Json.JsonValueKind.Array || point.GetArrayLength() != 2)
            {
                return null;
            }
            points.Add((point[0].GetDouble(), point[1].GetDouble()));
        }
        return points.Count >= 3 ? points : null;
    }
}

internal sealed record ColZone(string Kind, double FromMm, double ToMm, double SpacingMm, int Levels);

/// <summary>A tie shape of a storey with its mark: <c>Row</c> T, X2, X3, R2-1 or O1, <c>Shape</c> Closed or Crosstie, its
/// legs out to out then its hook tails, its cut length and the number of levels it is cut at (core: TieDetail).</summary>
internal sealed record ColTie(string Mark, string Row, string Shape, IReadOnlyList<double> LegsMm, double CutMm, int Levels,
    string Clause)
{
    /// <summary>The corners of an own polygonal tie (a triangle, a diamond, a pentagon), out to out, mm, in ring order
    /// (core: TieDetail.outline_mm); null for every other tie. Its legs are then its sides in that order and its two hook
    /// tails.</summary>
    internal IReadOnlyList<(double X, double Y)>? Outline { get; init; }
}

/// <summary>One storey of a stack: the levels of its foot and top in metres, its clear height and top joint in mm, the
/// section (smaller side first), its bars and ties, the ring numbers of its inner ties, where its centre stands in plan
/// and the direction of its B (for the place of each bar across the elevation), and what frames the four faces of its top
/// joint (core: SegmentDetail).</summary>
internal sealed record ColSegment(string Handle, string Floor, double BottomM, double TopM, double? ClearHeightMm,
    double? JointMm, double BMm, double HMm, double BarMm, int BarsB, int BarsH, double TieMm,
    IReadOnlyList<double> TieHeightsMm, IReadOnlyList<ColZone> Zones, IReadOnlyList<ColTie> Ties, double CoverMm,
    double CentreXMm, double CentreYMm, double AngleDeg, IReadOnlyList<IReadOnlyList<int>> Rings, ColJoint Joint)
{
    internal double HeightMm => (TopM - BottomM) * 1000.0;
}

/// <summary>One vertical piece of a stack as the core emits it (core: Piece): its mark, row, role (Continuing, Stopping,
/// Dowelled, Dowel, Developed), the storey (handle) whose bars they are, the bars of one stack, diameter, shape (Straight,
/// L, U, Cranked), legs from the foot up, cut length, the levels it starts and ends at in mm, its laps and crank, where
/// each of its bars stands in the section of the storey that owns it (<c>Positions</c>, one for each of <c>Count</c>) and
/// where the same bars stand at its top in the section of the storey above (<c>TopPositions</c>, empty unless it
/// continues).</summary>
internal sealed record ColPiece(string Mark, string Row, string Role, string Owner, int Count, double DiaMm, string Shape,
    IReadOnlyList<double> LegsMm, double CutMm, double FromMm, double ToMm, double? LapAboveMm, double? SplitLapMm,
    double? LapBelowMm, double? CrankOffsetMm, double? CrankFromMm, double? CrankToMm, IReadOnlyList<ColPoint> Positions,
    IReadOnlyList<ColPoint> TopPositions, bool BottomHook, bool TopHook, double BendRadiusMm, string Clause);

/// <summary>The dowel of a column on its footing, as the footing's schedule lists it (core: DowelRef): its mark there,
/// diameter, count, the upright inside the footing, its foot, how far it rises above the footing, its straight length
/// and cut length, and the lap it rises by.</summary>
internal sealed record ColDowel(string? Mark, double DiaMm, int Count, double UprightInMm, double FootMm, double RiseMm,
    double StraightMm, double CutMm, double? LapMm, string? Clause);

/// <summary>The footing under a stack: its handle and name, its depth in mm, its top (T.O.F) and underside (B.O.F) in
/// metres when stated, its plan (width B, length L, the direction of B in degrees, its centre from the lowest column's
/// centre in mm, all in the file's axes), the PC under it (thickness and projection, mm) and the dowel (core:
/// FootingLink). With a neck, <c>NeckTopM</c> is the level N where the stack's own bars start and <c>NeckMm</c> its height
/// above the footing's top (0 and null with no neck; the dowel then rises through the neck, its <c>RiseMm</c> the neck's height
/// plus its projection above N). <c>Detail</c> is the footing's type exactly as the footing detail gives it (its mesh, its
/// columns, its ties; null when not available, as from an older core) and <c>DetailColumn</c> the index in its columns of this
/// stack's lowest column (null when it is none of them).</summary>
internal sealed record ColFooting(string Handle, string Name, double DepthMm, double? TofM, double? BofM, double WidthMm,
    double LengthMm, double RotationDeg, ColPoint OffsetMm, double PcThicknessMm, double PcProjectionMm, ColDowel? Dowel,
    double? NeckTopM = null, double NeckMm = 0, FootType? Detail = null, int? DetailColumn = null);

/// <summary>One stack of columns (core: StackDetail): its label, its type name, its columns' handles, its storeys, its
/// pieces, its footing, its notes, and where it stands on the drawing's grid: <c>Location</c> its place (<c>B-3</c>) with
/// <c>LocationRank</c> the positions of the two grid lines used (for sorting the places of a type), both null when it has
/// no place, and <c>LocationNote</c> the short text the LOCATION cell shows instead (<c>AXES NOT NAMED</c>), or null.
/// <c>SameAs</c> is the index of the earlier stack the sheet shows exactly as this one (core: same_as): that stack's
/// detail is drawn once for both; null for a stack that is drawn. <c>Bare</c> lists the storeys whose column has no
/// reinforcement set (core: bare): each is one of <c>Segments</c> with no bars, ties or pieces, and the sheet draws its
/// concrete outline and its note.</summary>
internal sealed record ColStack(string Label, string TypeName, IReadOnlyList<string> Handles,
    IReadOnlyList<ColSegment> Segments, IReadOnlyList<ColPiece> Pieces, ColFooting? Footing, IReadOnlyList<string> Notes,
    string? Location, IReadOnlyList<int>? LocationRank, string? LocationNote, int? SameAs,
    IReadOnlyList<ColBare> Bare)
{
    /// <summary>The note of the bare storey <paramref name="storey"/> (an index of <see cref="Segments"/>), or null when that
    /// storey has its bars.</summary>
    internal string? BareNote(int storey) => Bare.FirstOrDefault(found => found.Storey == storey)?.Note;
}

/// <summary>A storey of a stack whose column has no reinforcement set (core: BareStorey): its index in the stack's
/// segments and the one short line the sheet writes for it.</summary>
internal sealed record ColBare(int Storey, string Note);

/// <summary>What the core says for the column detail: the code, mm per drawing unit, the stacks, the bar bending
/// schedule of the columns (the footings' dowels by reference) and the notes.</summary>
internal sealed record ColDetailData(string CodeLabel, TieCodeKind Code, double MmPerUnit, IReadOnlyList<ColStack> Stacks,
    Bbs Bbs, IReadOnlyList<string> Notes, double HookAngle = ColumnTieCode.DefaultHookAngle);

/// <summary>Reads the core's reply of <see cref="NativeCore.ColumnDetail"/> (core: ecad::structural::col_detail).</summary>
internal static class ColumnDetailReader
{
    private const string Unreadable = "the core library returned an unreadable reply.";

    internal static ColDetailData Read(JsonElement root, TieCodeKind code)
    {
        double mmPerUnit = Number(Member(root, "mm_per_unit"));
        if (!Maths.IsFinite(mmPerUnit) || mmPerUnit <= 0)
        {
            throw new InvalidOperationException(Unreadable);
        }
        JsonElement detail = Member(root, "detail");
        var stacks = Elements(Member(detail, "stacks")).Select(ReadStack).ToList();
        // A repeated stack names an earlier stack that is itself drawn: anything else is not the core's form.
        for (int index = 0; index < stacks.Count; index++)
        {
            if (stacks[index].SameAs is int same && (same < 0 || same >= index || stacks[same].SameAs is not null))
            {
                throw new InvalidOperationException(Unreadable);
            }
        }
        return new ColDetailData(Text(Member(detail, "code_label")), code, mmPerUnit, stacks, ReadBbs(detail),
            Strings(Member(detail, "notes")), ColumnTieCode.HookAngleOf(root));
    }

    // The columns' schedule in the shared form BbsDrawing draws (the footing's schedule): a closed tie is the "Tie"
    // symbol; a dowel row is the footing's, listed by reference (its count and weight are 0 here).
    private static Bbs ReadBbs(JsonElement detail)
    {
        var rows = Elements(Member(detail, "bbs")).Select(row => new BbsRow(Text(Member(row, "element")),
            (long)Number(Member(row, "elements")), Text(Member(row, "mark")), Text(Member(row, "position")),
            Number(Member(row, "dia_mm")), (long)Number(Member(row, "per_stack")), (long)Number(Member(row, "total")),
            Text(Member(row, "shape")) == "Closed" ? "Tie" : Text(Member(row, "shape")),
            Elements(Member(row, "dims")).Select(Number).ToList(), Number(Member(row, "length_mm")),
            Number(Member(row, "total_m")), Number(Member(row, "kg")), OptionalText(Member(row, "in_footing")),
            (int)Number(Member(row, "group")))).ToList();
        var diameters = Elements(Member(detail, "diameters")).Select(found => new BbsDiameter(Number(Member(found, "dia_mm")),
            Number(Member(found, "total_m")), Number(Member(found, "kg")))).ToList();
        return new Bbs("BAR BENDING SCHEDULE OF COLUMNS", rows, diameters, Number(Member(detail, "total_kg")),
            new List<string>());
    }

    private static ColStack ReadStack(JsonElement stack)
    {
        ColFooting? footing = null;
        JsonElement link = Member(stack, "footing");
        if (link.ValueKind != JsonValueKind.Null)
        {
            ColDowel? dowel = null;
            JsonElement found = Member(link, "dowel");
            if (found.ValueKind != JsonValueKind.Null)
            {
                dowel = new ColDowel(OptionalText(Member(found, "mark")), Number(Member(found, "dia_mm")),
                    (int)Number(Member(found, "count")), Number(Member(found, "upright_in_mm")),
                    Number(Member(found, "foot_mm")), Number(Member(found, "rise_mm")),
                    Number(Member(found, "straight_mm")), Number(Member(found, "cut_mm")), Optional(Member(found, "lap_mm")),
                    OptionalText(Member(found, "clause")));
            }
            footing = new ColFooting(Text(Member(link, "handle")), Text(Member(link, "name")),
                Number(Member(link, "depth_mm")), Optional(Member(link, "tof_m")), Optional(Member(link, "bof_m")),
                Number(Member(link, "width_mm")), Number(Member(link, "length_mm")), Number(Member(link, "rotation_deg")),
                Points(Member(link, "offset_mm")).Single(), Number(Member(link, "pc_thickness_mm")),
                Number(Member(link, "pc_projection_mm")), dowel, NeckTop(link), NeckHeight(link), Detail(link),
                DetailColumn(link));
            // The stack's lowest column is one of the type's columns: an index outside them, or one with no type, is not
            // the core's form.
            if (footing.DetailColumn is int index
                && (footing.Detail is null || index < 0 || index >= footing.Detail.Columns.Count))
            {
                throw new InvalidOperationException(Unreadable);
            }
        }
        // The place and its rank come together: a place without its two line positions, or a rank without a place, is not
        // the core's form.
        string? location = OptionalText(Member(stack, "location"));
        JsonElement rankValue = Member(stack, "location_rank");
        List<int>? rank = rankValue.ValueKind == JsonValueKind.Null
            ? null
            : Elements(rankValue).Select(position => (int)Number(position)).ToList();
        if ((location is null) != (rank is null) || rank is { Count: not 2 })
        {
            throw new InvalidOperationException(Unreadable);
        }
        var segments = Elements(Member(stack, "segments")).Select(ReadSegment).ToList();
        // A bare storey is one of the stack's storeys, named once, with no bars and no piece: anything else is not the
        // core's form.
        var bare = Elements(Member(stack, "bare")).Select(found =>
        {
            double storey = Number(Member(found, "storey"));
            return storey == Math.Floor(storey) && storey >= 0 && storey < segments.Count
                ? new ColBare((int)storey, Text(Member(found, "note")))
                : throw new InvalidOperationException(Unreadable);
        }).ToList();
        if (bare.Select(found => found.Storey).Distinct().Count() != bare.Count)
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new ColStack(Text(Member(stack, "label")), Text(Member(stack, "type_name")),
            Strings(Member(stack, "handles")), segments,
            Elements(Member(stack, "pieces")).Select(ReadPiece).ToList(), footing, Strings(Member(stack, "notes")),
            location, rank, OptionalText(Member(stack, "location_note")),
            Optional(Member(stack, "same_as")) is double same ? (int)same : null, bare);
    }

    // The members the footing link gained for the neck and the footing's own detail; a reply without them (an older core) is a
    // footing with no neck and no detail, which the sheet draws as it always did.
    private static double? NeckTop(JsonElement link) =>
        link.TryGetProperty("neck_top_m", out JsonElement value) ? Optional(value) : null;

    private static double NeckHeight(JsonElement link) =>
        link.TryGetProperty("neck_mm", out JsonElement value) ? Number(value) : 0;

    private static FootType? Detail(JsonElement link) =>
        link.TryGetProperty("detail", out JsonElement value) && value.ValueKind != JsonValueKind.Null
            ? FootingDetailReader.ReadType(value)
            : null;

    private static int? DetailColumn(JsonElement link)
    {
        if (!link.TryGetProperty("detail_column", out JsonElement value) || value.ValueKind == JsonValueKind.Null)
        {
            return null;
        }
        double index = Number(value);
        return index == Math.Floor(index) && index >= 0 && index <= int.MaxValue ? (int)index : throw new InvalidOperationException(Unreadable);
    }

    private static ColSegment ReadSegment(JsonElement segment)
    {
        var centre = Elements(Member(segment, "centre_mm")).Select(Number).ToList();
        if (centre.Count != 2)
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new ColSegment(Text(Member(segment, "handle")), Text(Member(segment, "floor")),
            Number(Member(segment, "bottom_m")), Number(Member(segment, "top_m")),
            Optional(Member(segment, "clear_height_mm")), Optional(Member(segment, "joint_mm")),
            Number(Member(segment, "b_mm")), Number(Member(segment, "h_mm")), Number(Member(segment, "bar_mm")),
            (int)Number(Member(segment, "bars_b")), (int)Number(Member(segment, "bars_h")),
            Number(Member(segment, "tie_mm")), Elements(Member(segment, "tie_heights_mm")).Select(Number).ToList(),
            Elements(Member(segment, "zones")).Select(zone => new ColZone(Text(Member(zone, "kind")),
                Number(Member(zone, "from_mm")), Number(Member(zone, "to_mm")), Number(Member(zone, "spacing_mm")),
                (int)Number(Member(zone, "levels")))).ToList(),
            Elements(Member(segment, "ties")).Select(tie => new ColTie(Text(Member(tie, "mark")), Text(Member(tie, "row")),
                Text(Member(tie, "shape")), Elements(Member(tie, "legs_mm")).Select(Number).ToList(),
                Number(Member(tie, "cut_mm")), (int)Number(Member(tie, "levels")), Text(Member(tie, "clause")))
                { Outline = ColTieOutline.Of(tie) }).ToList(),
            Number(Member(segment, "cover_mm")), centre[0], centre[1], Number(Member(segment, "angle_deg")),
            Elements(Member(segment, "rings")).Select(ring => (IReadOnlyList<int>)Elements(ring).Select(bar => (int)Number(bar)).ToList()).ToList(),
            ReadJoint(Member(segment, "joint")));
    }

    // {"left":<face>,"right":<face>,"near":<face>,"far":<face>}. The near and far faces carry no slab (the cut removes
    // the near one, the column hides the far one), so a slab there is not the core's form.
    private static ColJoint ReadJoint(JsonElement joint)
    {
        ColFace near = ReadFace(Member(joint, "near")), far = ReadFace(Member(joint, "far"));
        if (near.Slab is not null || near.SlabNear is not null || far.Slab is not null || far.SlabNear is not null)
        {
            throw new InvalidOperationException(Unreadable);
        }
        return new ColJoint(ReadFace(Member(joint, "left")), ReadFace(Member(joint, "right")), near, far);
    }

    // {"beam":<beam>|null,"slab":<slab>|null,"slab_near":<slab>|null}, with
    // <beam> {"label":..,"width_mm":..,"depth_mm":..,"upper_mm":..,"kind":..,"offset_mm":..} and
    // <slab> {"thickness_mm":..,"top_mm":..,"kind":..}.
    private static ColFace ReadFace(JsonElement face)
    {
        JsonElement beam = Member(face, "beam");
        return new ColFace(
            beam.ValueKind == JsonValueKind.Null
                ? null
                : new ColBeam(Text(Member(beam, "label")), Number(Member(beam, "width_mm")), Number(Member(beam, "depth_mm")),
                    Number(Member(beam, "upper_mm")), Text(Member(beam, "kind")), Number(Member(beam, "offset_mm"))),
            ReadSlab(Member(face, "slab")), ReadSlab(Member(face, "slab_near")));
    }

    private static ColSlab? ReadSlab(JsonElement slab)
    {
        return slab.ValueKind == JsonValueKind.Null
            ? null
            : new ColSlab(Number(Member(slab, "thickness_mm")), Number(Member(slab, "top_mm")), Text(Member(slab, "kind")));
    }

    private static ColPiece ReadPiece(JsonElement piece)
    {
        return new ColPiece(Text(Member(piece, "mark")), Text(Member(piece, "row")), Text(Member(piece, "role")),
            Text(Member(piece, "owner")), (int)Number(Member(piece, "count")), Number(Member(piece, "dia_mm")),
            Text(Member(piece, "shape")), Elements(Member(piece, "legs_mm")).Select(Number).ToList(),
            Number(Member(piece, "cut_mm")), Number(Member(piece, "from_mm")), Number(Member(piece, "to_mm")),
            Optional(Member(piece, "lap_above_mm")), Optional(Member(piece, "split_lap_mm")),
            Optional(Member(piece, "lap_below_mm")), Optional(Member(piece, "crank_offset_mm")),
            Optional(Member(piece, "crank_from_mm")), Optional(Member(piece, "crank_to_mm")),
            Points(Member(piece, "positions_mm")), Points(Member(piece, "top_positions_mm")),
            Bool(Member(piece, "bottom_hook")), Bool(Member(piece, "top_hook")), Number(Member(piece, "bend_radius_mm")),
            Text(Member(piece, "clause")));
    }

    // [[x, y], ...] (the core's [f64; 2] pairs); `offset_mm` is one pair, read as a list of one.
    private static List<ColPoint> Points(JsonElement value)
    {
        if (value.ValueKind == JsonValueKind.Array && value.GetArrayLength() == 2 && value[0].ValueKind == JsonValueKind.Number)
        {
            return new List<ColPoint> { new(Number(value[0]), Number(value[1])) };
        }
        return Elements(value).Select(pair =>
        {
            var xy = Elements(pair).Select(Number).ToList();
            return xy.Count == 2 ? new ColPoint(xy[0], xy[1]) : throw new InvalidOperationException(Unreadable);
        }).ToList();
    }

    private static JsonElement Member(JsonElement element, string name)
    {
        if (element.ValueKind != JsonValueKind.Object || !element.TryGetProperty(name, out JsonElement value))
        {
            throw new InvalidOperationException(Unreadable);
        }
        return value;
    }

    private static string Text(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.String ? value.GetString()! : throw new InvalidOperationException(Unreadable);
    }

    private static string? OptionalText(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Null ? null : Text(value);
    }

    private static double Number(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Number ? value.GetDouble() : throw new InvalidOperationException(Unreadable);
    }

    private static double? Optional(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Null ? null : Number(value);
    }

    private static bool Bool(JsonElement value)
    {
        return value.ValueKind switch
        {
            JsonValueKind.True => true,
            JsonValueKind.False => false,
            _ => throw new InvalidOperationException(Unreadable)
        };
    }

    private static IEnumerable<JsonElement> Elements(JsonElement value)
    {
        return value.ValueKind == JsonValueKind.Array ? value.EnumerateArray() : throw new InvalidOperationException(Unreadable);
    }

    private static List<string> Strings(JsonElement value)
    {
        return Elements(value).Select(Text).ToList();
    }
}

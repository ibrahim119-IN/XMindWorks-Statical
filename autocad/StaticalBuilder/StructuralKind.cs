using System;
using System.Globalization;
using Autodesk.AutoCAD.DatabaseServices;

namespace StaticalBuilder;

/// <summary>Object tags in the shared drawing records.</summary>
internal enum StructKind
{
    Column,
    Beam,
    Slab,
    Opening,
    Wall,
    Footing
}

/// <summary>What a structural entity's record says it is: an object of a kind, or a piece of a parent object.</summary>
/// <param name="Kind">The object's kind; null for a piece and for a record this build cannot read.</param>
/// <param name="Parent">The handle (as a number) of the object a piece belongs to; null for an object.</param>
/// <param name="Group">Whether the record is a column group's: it reads as a column, but has no size or state of its own.</param>
internal readonly record struct StructuralRecord(StructKind? Kind, long? Parent, bool Group = false);
/// <summary>Reads the kind of a structural entity from its TYREX_STRUCT record.</summary>
internal static class StructuralKind
{
    internal const string AppName = "TYREX_STRUCT";


    // The record tags. They are pinned by the Rust test the_tags_and_the_piece_layout_are_the_ones_the_plugin_reads
    // in src/structural/record.rs, so this table cannot drift from the core.
    private const short TagColumn = 0;
    private const short TagBeam = 1;
    private const short TagSlab = 2;
    private const short TagOpening = 3;
    private const short TagPiece = 4;
    private const short TagWall = 5;
    private const short TagColumnGroup = 6;
    private const short TagFooting = 7;

    /// <summary>
    /// Reads the record on <paramref name="entity"/>. AutoCAD puts the application name first, so the values are
    /// [0] the name, [1] the signature, [2] the version (any version is read), [3] the tag; a piece goes on with
    /// [4] its part and [5] the handle of its parent. A column group is a column, as in the core's model.
    /// </summary>
    internal static StructuralRecord Read(Entity entity)
    {
        if (!Header(entity, out TypedValue[] values, out short tag))
        {
            return default;
        }
        switch (tag)
        {
            case TagColumn:
                return new StructuralRecord(StructKind.Column, null);
            case TagColumnGroup:
                return new StructuralRecord(StructKind.Column, null, true);
            case TagBeam:
                return new StructuralRecord(StructKind.Beam, null);
            case TagSlab:
                return new StructuralRecord(StructKind.Slab, null);
            case TagOpening:
                return new StructuralRecord(StructKind.Opening, null);
            case TagWall:
                return new StructuralRecord(StructKind.Wall, null);
            case TagFooting:
                return new StructuralRecord(StructKind.Footing, null);
            case TagPiece:
                return new StructuralRecord(null, values.Length > 5 ? ParentOf(values[5]) : null);
            default:
                return default;
        }
    }

    // The part code of the slab pick area among the pieces (PieceKind::SlabArea in src/structural/record.rs, pinned there by
    // the_level_pieces_have_their_own_codes_after_the_wall_mark).
    private const short PieceSlabArea = 12;

    /// <summary>
    /// Whether the entity is the pick-area hatch of a slab (the piece the core draws under each slab so a click inside
    /// the outline picks it; it stands for its parent slab).
    /// </summary>
    internal static bool IsSlabArea(Entity entity)
    {
        return PieceCode(entity) == PieceSlabArea;
    }

    // The part code of the footing pick area (PieceKind::FootingArea in src/structural/record.rs, pinned there by
    // the_tags_and_the_piece_layout_are_the_ones_the_plugin_reads).
    private const short PieceFootingArea = 17;

    /// <summary>
    /// Whether the entity is the pick-area hatch of a footing (the piece the core draws under each footing so a click
    /// inside the outline picks it; it stands for its parent footing).
    /// </summary>
    internal static bool IsFootingArea(Entity entity)
    {
        return PieceCode(entity) == PieceFootingArea;
    }

    /// <summary>Whether the entity is the pick-area hatch of a slab or of a footing.</summary>
    internal static bool IsPickArea(Entity entity)
    {
        return PieceCode(entity) is PieceSlabArea or PieceFootingArea;
    }

    // The part code of a piece, or null for an entity that is not one.
    private static short? PieceCode(Entity entity)
    {
        return Header(entity, out TypedValue[] values, out short tag)
            && tag == TagPiece
            && values.Length > 4
            && values[4].TypeCode == (int)DxfCode.ExtendedDataInteger16
            && values[4].Value is short part
            ? part
            : null;
    }

    /// <summary>
    /// The values of the record on <paramref name="entity"/> (the application name first) and its tag; false when the
    /// entity has no record, or one whose signature and tag are not where the core writes them.
    /// </summary>
    private static bool Header(Entity entity, out TypedValue[] values, out short tag)
    {
        values = Array.Empty<TypedValue>();
        tag = 0;
        using ResultBuffer? data = entity.GetXDataForApplication(AppName);
        if (data is null)
        {
            return false;
        }
        TypedValue[] all = data.AsArray();
        if (all.Length < 4
            || all[1].TypeCode != (int)DxfCode.ExtendedDataAsciiString
            || all[1].Value is not string signature || signature != "STRUCTURAL_RECORD"
            || all[3].TypeCode != (int)DxfCode.ExtendedDataInteger16
            || all[3].Value is not short found)
        {
            return false;
        }
        values = all;
        tag = found;
        return true;
    }

    private static long? ParentOf(TypedValue value)
    {
        if (value.TypeCode != (int)DxfCode.ExtendedDataHandle)
        {
            return null;
        }
        if (value.Value is Handle handle)
        {
            return handle.Value;
        }
        return value.Value is string text
            && long.TryParse(text, NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out long parsed)
            ? parsed
            : null;
    }
}

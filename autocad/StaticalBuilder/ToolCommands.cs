using System;
using System.Collections.Generic;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder;

public class ToolCommands
{
    [CommandMethod("STATICALBUILDER", "SBCOLUMN", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Column()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, "SBCOLUMN", Array.Empty<ObjectId>());
        }
    }

    [CommandMethod("STATICALBUILDER", "SBBEAM", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Beam()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, "SBBEAM", Array.Empty<ObjectId>());
        }
    }

    [CommandMethod("STATICALBUILDER", "SBWALL", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Wall()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, "SBWALL", Array.Empty<ObjectId>());
        }
    }

    [CommandMethod("STATICALBUILDER", "SBSLAB", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Slab()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, "SBSLAB", Array.Empty<ObjectId>());
        }
    }

    [CommandMethod("STATICALBUILDER", "SBOPENING", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Opening()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, "SBOPENING", Array.Empty<ObjectId>());
        }
    }

    [CommandMethod("STATICALBUILDER", "SBCOLGROUP", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void ColumnGroup()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, "SBCOLGROUP", ids);
    }

    /// <summary>
    /// Sets how far the selected slabs sit above or below the floor, in metres (0 takes it off). The core asks the
    /// level and, for one slab, where its mark goes; a slab with a level is marked on the plan and a sunk solid or flat
    /// slab is hatched. One undo step. With no slab selected it asks for them.
    /// </summary>
    [CommandMethod("STATICALBUILDER", "SBLEVEL", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void SlabLevel()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, "SBLEVEL", ids);
    }

    /// <summary>
    /// Places an isolated footing under each picked column, centred on it, with the sizes of the palette (B, L, depth,
    /// the PC base's projection and thickness, the name and the founding level). Columns selected first are founded at
    /// Enter. One undo step. The footing is edited later in the palette like any other object.
    /// </summary>
    [CommandMethod("STATICALBUILDER", "SBFOOTING", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void Footing()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, "SBFOOTING", ids);
    }

    /// <summary>
    /// Combines the selected footings whose reinforced outlines overlap into one combined footing that carries all their
    /// columns: the smallest rectangle that holds them, the deepest depth and the lowest top (founding level), named CF1,
    /// CF2. Footings selected first are combined at once; otherwise it asks for them. Footings that do not overlap are
    /// refused with the one that does not named. One undo step. The plain concrete base of footings that meet is merged
    /// on its own, without a command.
    /// </summary>
    [CommandMethod("STATICALBUILDER", "SBCOMBINE", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void CombineFootings()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, "SBCOMBINE", ids);
    }

    /// <summary>
    /// One strip footing (SF1, SF2) under a row of two or more columns: along the line of the row, the palette's B across
    /// it and the same projection past the end columns. Columns selected first are founded at once; otherwise it asks for
    /// them (its pick takes columns only). Footings under those columns become the strip. One undo step.
    /// </summary>
    [CommandMethod("STATICALBUILDER", "SBSTRIP", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void StripFooting()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, "SBSTRIP", ids);
    }

    /// <summary>
    /// The Beam tool set to a strap beam (SB1, SB2) of the foundation, the beam that ties a neighbour footing to an inner
    /// footing: its Kind is answered Strap ahead of the prompts (PresetAnswers), then the beam is drawn as any beam is.
    /// </summary>
    [CommandMethod("STATICALBUILDER", "SBSTRAP", CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void StrapBeam()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PresetAnswers.Set("SBSTRAP", "K", "Strap");
        ToolHost.Run(doc, "SBSTRAP", Array.Empty<ObjectId>());
    }

    /// <summary>Converts closed rectangular polylines directly into structural columns (reads width, depth &amp; rotation).</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.ConvertColumn, CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void ConvertColumns() => RunConvert(CommandCatalog.ConvertColumn);

    /// <summary>Converts lines, open polylines or multilines directly into structural beams trimmed at column faces.</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.ConvertBeam, CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void ConvertBeams() => RunConvert(CommandCatalog.ConvertBeam);

    /// <summary>Converts closed polylines directly into structural slabs (supports Centrelines [CL] snapping).</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.ConvertSlab, CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void ConvertSlabs() => RunConvert(CommandCatalog.ConvertSlab);

    /// <summary>Converts closed rectangular polylines directly into structural slab openings.</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.ConvertOpening, CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void ConvertOpenings() => RunConvert(CommandCatalog.ConvertOpening);

    /// <summary>
    /// Toggles automatic text labels above beams (On/Off), switches label units (mm/cm/m), or labels/unlabels selected
    /// columns, walls and column groups.
    /// </summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.Labels, CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.NoBlockEditor)]
    public void Labels()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        ToolHost.Run(doc, CommandCatalog.Labels, ids);
    }

    /// <summary>Directly sets the drawing-wide display unit (mm, cm or m) for structural labels and refreshes them.</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.LabelUnits, CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void LabelUnits()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PresetAnswers.Set(CommandCatalog.LabelUnits, "Units");
        ToolHost.Run(doc, CommandCatalog.LabelUnits, Array.Empty<ObjectId>());
    }

    /// <summary>Renumbers column, beam and wall marks (C1, B1, W1...) ascending or descending and refreshes labels.</summary>
    [CommandMethod("STATICALBUILDER", CommandCatalog.Renumber, CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void Renumber()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is not null)
        {
            ToolHost.Run(doc, CommandCatalog.Renumber, Array.Empty<ObjectId>());
        }
    }

    private static void RunConvert(string command)
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        IReadOnlyList<ObjectId> ids = selection.Status == PromptStatus.OK && selection.Value is not null
            ? selection.Value.GetObjectIds()
            : Array.Empty<ObjectId>();
        PresetAnswers.Set(command, "Convert");
        ToolHost.Run(doc, command, ids);
    }
}

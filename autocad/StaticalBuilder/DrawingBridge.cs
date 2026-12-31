using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.Geometry;

namespace StaticalBuilder;

internal sealed class DrawingBridge
{
    private readonly Document doc;
    private readonly Dictionary<string, ObjectId> added = new();

    internal DrawingBridge(Document doc)
    {
        this.doc = doc;
    }

    internal string Snapshot(string workDir)
    {
        PrepareSnapshot(doc);
        string path = Path.Combine(workDir, "drawing.dxf");
        doc.Database.DxfOut(path, 16, false);
        return path;
    }

    internal ObjectId Resolve(string hex)
    {
        if (added.TryGetValue(hex, out ObjectId id))
        {
            return id;
        }
        doc.Database.TryGetObjectId(new Handle(Convert.ToInt64(hex, 16)), out id);
        return id;
    }

    internal string HandleFor(ObjectId id)
    {
        foreach (KeyValuePair<string, ObjectId> entry in added)
        {
            if (entry.Value == id)
            {
                return entry.Key;
            }
        }
        return id.Handle.ToString();
    }

    /// <summary>Applies the core's commit in one transaction (one UNDO step). <paramref name="within"/> is more of the same
    /// change: it runs inside that transaction after the commit's own writes, is given the objects this call created
    /// (it adds the ones it creates, so a failure erases them again) and, when it throws, takes the whole change back.
    /// False when the commit or <paramref name="within"/> was refused or failed; the command line says why.</summary>
    internal bool Apply(Commit commit, string command, string workDir, Action<Transaction, List<ObjectId>>? within = null)
    {
        using var trace = Trace.Measure("DrawingBridge.Apply");
        Database db = doc.Database;
        // Objects this call created: erased again when the write fails, since an aborted transaction is not
        // relied on to take back objects WblockCloneObjects made.
        var created = new List<ObjectId>();
        var unlocked = new List<ObjectId>();
        try
        {
            using (Database? side = commit.Dxf is null ? null : new Database(false, true))
            {
                var sources = new Dictionary<string, ObjectId>();
                var associations = new Dictionary<string, List<(HatchLoopTypes Type, List<string> Boundaries)>>();
                if (side is not null)
                {
                    side.DxfIn(commit.Dxf!, Path.Combine(workDir, "dxf-in.log"));
                    ListOrphanStyles(side);
                    var changed = new List<string>(commit.Added);
                    changed.AddRange(commit.Modified);
                    foreach (string hex in changed)
                    {
                        if (!side.TryGetObjectId(new Handle(Convert.ToInt64(hex, 16)), out ObjectId id))
                        {
                            return Refuse(command, hex);
                        }
                        sources[hex] = id;
                    }
                    var addedHandles = new HashSet<string>(commit.Added);
                    var modifiedHandles = new HashSet<string>(commit.Modified);
                    using Transaction sourceTr = side.TransactionManager.StartOpenCloseTransaction();
                    foreach (KeyValuePair<string, ObjectId> source in sources)
                    {
                        if (sourceTr.GetObject(source.Value, OpenMode.ForRead) is not Hatch hatch || !hatch.Associative)
                        {
                            continue;
                        }
                        bool rebuild = modifiedHandles.Contains(source.Key);
                        bool associated = true;
                        var loops = new List<(HatchLoopTypes Type, List<string> Boundaries)>();
                        for (int i = 0; i < hatch.NumberOfLoops; i++)
                        {
                            using ObjectIdCollection boundaryIds = hatch.GetAssociatedObjectIdsAt(i);
                            if (boundaryIds.Count == 0)
                            {
                                associated = false;
                                break;
                            }
                            var boundaries = new List<string>();
                            foreach (ObjectId boundaryId in boundaryIds)
                            {
                                string boundary = boundaryId.Handle.ToString();
                                boundaries.Add(boundary);
                                if (!addedHandles.Contains(boundary))
                                {
                                    rebuild = true;
                                }
                            }
                            loops.Add((hatch.LoopTypeAt(i), boundaries));
                        }
                        if (associated && rebuild)
                        {
                            associations.Add(source.Key, loops);
                        }
                    }
                    sourceTr.Commit();
                }
                // Everything the change refers to must be there before anything is written.
                foreach (string hex in commit.Modified)
                {
                    if (Missing(hex))
                    {
                        return Refuse(command, hex);
                    }
                }
                foreach (KeyValuePair<string, IReadOnlyList<string>> link in commit.Links)
                {
                    if (!sources.ContainsKey(link.Key) && Missing(link.Key))
                    {
                        return Refuse(command, link.Key);
                    }
                    foreach (string hex in link.Value)
                    {
                        if (!sources.ContainsKey(hex) && Missing(hex))
                        {
                            return Refuse(command, hex);
                        }
                    }
                }
                unlocked = UnlockLayers(db);
                using Transaction tr = db.TransactionManager.StartTransaction();
                if (side is not null)
                {
                    ReplaceBlocks(side, db, tr, commit.Blocks, created);
                    using var ids = new ObjectIdCollection();
                    foreach (ObjectId id in sources.Values)
                    {
                        ids.Add(id);
                    }
                    if (ids.Count > 0)
                    {
                        using var mapping = new IdMapping();
                        side.WblockCloneObjects(ids, ModelSpaceId(db, tr), mapping, DuplicateRecordCloning.Ignore, false);
                        var clones = new Dictionary<ObjectId, ObjectId>();
                        // Enumerating avoids AutoCAD's crashing IdMapping indexer.
                        foreach (IdPair pair in mapping)
                        {
                            if (pair.IsPrimary && pair.IsCloned)
                            {
                                clones.Add(pair.Key, pair.Value);
                            }
                        }
                        foreach (string hex in commit.Added)
                        {
                            added[hex] = clones[sources[hex]];
                            created.Add(added[hex]);
                        }
                        foreach (string hex in commit.Modified)
                        {
                            ObjectId cloneId = clones[sources[hex]];
                            // A failure after this point must not leave the clone beside the original.
                            created.Add(cloneId);
                            DBObject clone = tr.GetObject(cloneId, OpenMode.ForWrite, false, true);
                            clone.SwapIdWith(Resolve(hex), false, true);
                            // The swap left the old object on the clone's id. A hidden object (STRHIDE, STRISOLATE)
                            // stays hidden when the core rewrites it.
                            DBObject old = tr.GetObject(cloneId, OpenMode.ForWrite, false, true);
                            bool wasHidden = old is Entity { Visible: false };
                            old.Erase();
                            if (wasHidden
                                && tr.GetObject(Resolve(hex), OpenMode.ForWrite, false, true) is Entity kept)
                            {
                                kept.Visible = false;
                            }
                        }
                    }
                }
                // Swapped clones' ids now hold the old objects; associate the final ids instead.
                foreach (var association in associations)
                {
                    var hatch = (Hatch)tr.GetObject(Resolve(association.Key), OpenMode.ForWrite, false, true);
                    hatch.RemoveAssociatedObjectIds();
                    while (hatch.NumberOfLoops > 0)
                    {
                        hatch.RemoveLoopAt(hatch.NumberOfLoops - 1);
                    }
                    hatch.Associative = true;
                    foreach ((HatchLoopTypes type, List<string> boundaries) in association.Value)
                    {
                        using var ids = new ObjectIdCollection();
                        foreach (string boundary in boundaries)
                        {
                            ids.Add(Resolve(boundary));
                        }
                        hatch.AppendLoop(type, ids);
                    }
                    hatch.EvaluateHatch(true);
                }
                foreach (string hex in commit.Removed)
                {
                    ObjectId id = Resolve(hex);
                    if (!id.IsNull && !id.IsErased)
                    {
                        tr.GetObject(id, OpenMode.ForWrite, false, true).Erase();
                    }
                }
                foreach (KeyValuePair<string, IReadOnlyList<string>> link in commit.Links)
                {
                    var entity = (Entity)tr.GetObject(Resolve(link.Key), OpenMode.ForWrite, false, true);
                    using ResultBuffer? data = entity.GetXDataForApplication("TYREX_STRUCT");
                    if (data is null)
                    {
                        throw new InvalidOperationException($"{link.Key} has no structural record");
                    }
                    TypedValue[] values = data.AsArray();
                    int index = 0;
                    for (int i = 0; i < values.Length; i++)
                    {
                        if (values[i].TypeCode == (int)DxfCode.ExtendedDataHandle)
                        {
                            if (index >= link.Value.Count)
                            {
                                throw new InvalidOperationException($"{link.Key} has more links than the change gives");
                            }
                            values[i] = new TypedValue((int)DxfCode.ExtendedDataHandle,
                                Resolve(link.Value[index++]).Handle.ToString());
                        }
                    }
                    using var rewritten = new ResultBuffer(values);
                    entity.XData = rewritten;
                }
                // A piece (hatch, label, rib) added for a hidden object comes in hidden: its parent is read from its
                // record, whose handles the links above have just made the drawing's own.
                foreach (string hex in commit.Added)
                {
                    HideUnderHiddenParent(db, tr, Resolve(hex));
                }
                // Draw order, so a click picks what the engineer sees on top: the pieces' hatches (a slab's ribs, sunk or
                // solid band, a wall's fill) go behind the objects, and the pick area of a slab behind everything.
                // The first change in a drawing this session looks at every object (a drawing made before this order, or
                // a column block made before its pick fill), later ones only at the objects they touch.
                IntPtr dbKey = db.UnmanagedObject;
                bool firstChange = !FilledDrawings.Contains(dbKey);
                List<ObjectId> touched = firstChange
                    ? ((BlockTableRecord)tr.GetObject(ModelSpaceId(db, tr), OpenMode.ForRead)).Cast<ObjectId>().ToList()
                    : commit.Added.Concat(commit.Modified).Select(Resolve).ToList();
                var areas = new ObjectIdCollection();
                var fills = new ObjectIdCollection();
                foreach (ObjectId id in touched)
                {
                    if (!id.IsNull && !id.IsErased
                        && tr.GetObject(id, OpenMode.ForRead, false, true) is Hatch piece
                        && StructuralKind.Read(piece) is { Kind: null, Parent: not null })
                    {
                        (StructuralKind.IsPickArea(piece) ? areas : fills).Add(id);
                    }
                }
                if (areas.Count > 0 || fills.Count > 0)
                {
                    var space = (BlockTableRecord)tr.GetObject(ModelSpaceId(db, tr), OpenMode.ForRead);
                    var order = (DrawOrderTable)tr.GetObject(space.DrawOrderTableId, OpenMode.ForWrite);
                    if (fills.Count > 0)
                    {
                        order.MoveToBottom(fills);
                    }
                    if (areas.Count > 0)
                    {
                        order.MoveToBottom(areas);
                    }
                }
                // A column block defined before the pick fill existed keeps its old definition (an existing block is
                // not replaced on import): the fill is added to it here, so a click inside any column picks it.
                foreach (ObjectId id in touched)
                {
                    if (!id.IsNull && !id.IsErased
                        && tr.GetObject(id, OpenMode.ForRead, false, true) is BlockReference column
                        && string.Equals(column.Layer, "STR COL", StringComparison.OrdinalIgnoreCase))
                    {
                        AddColumnPickFill(db, tr, column.BlockTableRecord);
                    }
                }
                if (firstChange)
                {
                    MarkDrawingFilled(db, dbKey);
                }
                // Inside the transaction, so a failure here takes the whole change back.
                if (commit.Insunits is int units)
                {
                    db.Insunits = (UnitsValue)units;
                }
                // The layers are unlocked above and locked again after this write (Relock), so a colour change
                // reaches a locked layer too; the core has already refused it where the user's lock forbids it.
                foreach (LayerColour layer in commit.Layers)
                {
                    WriteLayerColour(db, tr, layer);
                }
                foreach (XRecordWrite xrecord in commit.XRecords)
                {
                    WriteModelXRecord(db, tr, xrecord);
                }
                within?.Invoke(tr, created);
                tr.Commit();
            }
            return true;
        }
        catch (System.Exception error)
        {
            Discard(created);
            Trace.Error(command, error);
            Messages.Error(doc.Editor, "Could not write the change into the drawing · try again", $"{command}: {error.Message}");
            return false;
        }
        finally
        {
            Relock(command, unlocked);
        }
    }

    private static void HideUnderHiddenParent(Database db, Transaction tr, ObjectId id)
    {
        if (id.IsNull || id.IsErased
            || tr.GetObject(id, OpenMode.ForRead, false, true) is not Entity { Visible: true } piece
            || StructuralKind.Read(piece).Parent is not long parent
            || !db.TryGetObjectId(new Handle(parent), out ObjectId parentId)
            || tr.GetObject(parentId, OpenMode.ForRead, false, true) is not Entity { Visible: false })
        {
            return;
        }
        piece.UpgradeOpen();
        piece.Visible = false;
    }

    // AutoCAD refuses to swap or erase an object on a locked layer (SwapIdWith opens the old object itself),
    // while Statical Builder's tools rewrite their own pieces on a locked layer. The locked layers are unlocked for
    // the write and locked again after it, all inside the command's one undo step.
    private static List<ObjectId> UnlockLayers(Database db)
    {
        var unlocked = new List<ObjectId>();
        using Transaction tr = db.TransactionManager.StartTransaction();
        var layers = (LayerTable)tr.GetObject(db.LayerTableId, OpenMode.ForRead);
        foreach (ObjectId id in layers)
        {
            var layer = (LayerTableRecord)tr.GetObject(id, OpenMode.ForRead);
            // An xref's layers hold none of the structural objects the change writes.
            if (layer.IsLocked && !layer.IsDependent)
            {
                layer.UpgradeOpen();
                layer.IsLocked = false;
                unlocked.Add(id);
            }
        }
        tr.Commit();
        return unlocked;
    }

    private void Relock(string command, List<ObjectId> layers)
    {
        if (layers.Count == 0)
        {
            return;
        }
        try
        {
            using Transaction tr = doc.Database.TransactionManager.StartTransaction();
            foreach (ObjectId id in layers)
            {
                ((LayerTableRecord)tr.GetObject(id, OpenMode.ForWrite)).IsLocked = true;
            }
            tr.Commit();
        }
        catch (System.Exception error)
        {
            Messages.Error(doc.Editor, "Could not lock the layers again · try again", $"{command}: {error.Message}");
        }
    }

    private bool Missing(string hex)
    {
        ObjectId id = Resolve(hex);
        return id.IsNull || id.IsErased;
    }

    private bool Refuse(string command, string hex)
    {
        Messages.Error(doc.Editor, "The drawing changed under the command · nothing was written, run it again", $"{command}: the change does not match the drawing ({hex} is missing); nothing was written.");
        return false;
    }

    private void Discard(List<ObjectId> created)
    {
        try
        {
            using Transaction tr = doc.Database.TransactionManager.StartTransaction();
            foreach (ObjectId id in created)
            {
                if (id.IsValid && !id.IsErased)
                {
                    tr.GetObject(id, OpenMode.ForWrite, false, true).Erase();
                }
            }
            tr.Commit();
        }
        catch (System.Exception)
        {
            // The first error is the one reported.
        }
        foreach (KeyValuePair<string, ObjectId> entry in new List<KeyValuePair<string, ObjectId>>(added))
        {
            if (created.Contains(entry.Value))
            {
                added.Remove(entry.Key);
            }
        }
    }

    private sealed record SourceBlock(string Name, ObjectId Id, Point3d Origin, List<ObjectId> Entities);

    // A changed definition keeps its record, so every reference to it stays: its entities are erased and the
    // change's entities cloned into it with Ignore, which never overwrites a layer, style or other symbol table
    // record of the drawing (Replace would, for every duplicate record the clone reaches). A definition the
    // drawing lacks is cloned whole, also with Ignore.
    private static void ReplaceBlocks(Database side, Database db, Transaction tr, IReadOnlyList<string> names,
        List<ObjectId> created)
    {
        if (names.Count == 0)
        {
            return;
        }
        var wanted = new List<SourceBlock>();
        using (Transaction sourceTr = side.TransactionManager.StartTransaction())
        {
            var sources = (BlockTable)sourceTr.GetObject(side.BlockTableId, OpenMode.ForRead);
            foreach (string name in names)
            {
                if (!sources.Has(name))
                {
                    throw new InvalidOperationException($"the change is missing the block {name}");
                }
                var source = (BlockTableRecord)sourceTr.GetObject(sources[name], OpenMode.ForRead);
                var entities = new List<ObjectId>();
                foreach (ObjectId id in source)
                {
                    entities.Add(id);
                }
                wanted.Add(new SourceBlock(name, source.ObjectId, source.Origin, entities));
            }
            sourceTr.Commit();
        }
        foreach (SourceBlock block in wanted)
        {
            var targets = (BlockTable)tr.GetObject(db.BlockTableId, OpenMode.ForRead);
            using var ids = new ObjectIdCollection();
            using var mapping = new IdMapping();
            if (!targets.Has(block.Name))
            {
                ids.Add(block.Id);
                side.WblockCloneObjects(ids, db.BlockTableId, mapping, DuplicateRecordCloning.Ignore, false);
                Created(mapping, created);
                continue;
            }
            ObjectId targetId = targets[block.Name];
            var old = new List<ObjectId>();
            foreach (ObjectId id in (BlockTableRecord)tr.GetObject(targetId, OpenMode.ForRead))
            {
                old.Add(id);
            }
            foreach (ObjectId id in old)
            {
                tr.GetObject(id, OpenMode.ForWrite, false, true).Erase();
            }
            foreach (ObjectId id in block.Entities)
            {
                ids.Add(id);
            }
            if (ids.Count > 0)
            {
                side.WblockCloneObjects(ids, targetId, mapping, DuplicateRecordCloning.Ignore, false);
                Created(mapping, created);
            }
            var target = (BlockTableRecord)tr.GetObject(targetId, OpenMode.ForRead);
            if (target.Origin != block.Origin)
            {
                target.UpgradeOpen();
                target.Origin = block.Origin;
            }
            foreach (ObjectId reference in target.GetBlockReferenceIds(true, false))
            {
                // The list can still name references the user erased and has not purged.
                if (reference.IsErased)
                {
                    continue;
                }
                ((Entity)tr.GetObject(reference, OpenMode.ForWrite, false, true)).RecordGraphicsModified(true);
            }
        }
    }

    private static void Created(IdMapping mapping, List<ObjectId> created)
    {
        foreach (IdPair pair in mapping)
        {
            if (pair.IsPrimary && pair.IsCloned)
            {
                created.Add(pair.Value);
            }
        }
    }

    /// <summary>
    /// Sets the colour of the layer of that name, inside the commit's transaction (so one undo step takes it back with
    /// the rest). A layer the drawing does not have is skipped: it is created, with the colour, by the entities that
    /// need it.
    /// </summary>
    private static void WriteLayerColour(Database db, Transaction tr, LayerColour look)
    {
        var layers = (LayerTable)tr.GetObject(db.LayerTableId, OpenMode.ForRead);
        if (!layers.Has(look.Name))
        {
            return;
        }
        var layer = (LayerTableRecord)tr.GetObject(layers[look.Name], OpenMode.ForWrite);
        layer.Color = look.Aci is short index
            ? Autodesk.AutoCAD.Colors.Color.FromColorIndex(Autodesk.AutoCAD.Colors.ColorMethod.ByAci, index)
            : Autodesk.AutoCAD.Colors.Color.FromRgb(look.Rgb!.Value.R, look.Rgb!.Value.G, look.Rgb!.Value.B);
    }

    /// <summary>
    /// Replaces the entry list of a named XRecord in the Model layout's extension dictionary, creating the
    /// record and the dictionary when they are not there yet. The entries of the group codes in <c>Keep</c> stay
    /// where the record holds them, ahead of the written ones (the style record's floor height is the plugin's own).
    /// The name is the core's alone, so nothing of anyone else's is overwritten. It runs inside the commit's
    /// transaction: a failure takes the whole change back, and the record is in the same undo step as the entities.
    /// </summary>
    private static void WriteModelXRecord(Database db, Transaction tr, XRecordWrite write)
    {
        Xrecord record = ModelSettings.Open(db, tr, write.Name);
        var values = new List<TypedValue>();
        if (write.Keep.Count > 0)
        {
            using ResultBuffer? current = record.Data;
            if (current is not null)
            {
                foreach (TypedValue held in current.AsArray())
                {
                    if (IsKept(write.Keep, held.TypeCode))
                    {
                        values.Add(held);
                    }
                }
            }
        }
        foreach (XRecordEntry entry in write.Entries)
        {
            values.Add(entry.Int16 is short number
                ? new TypedValue(entry.Code, number)
                : new TypedValue(entry.Code, entry.Text ?? string.Empty));
        }
        using var data = new ResultBuffer(values.ToArray());
        record.Data = data;
    }

    // Whether the commit asks to keep the entries of this group code as the drawing has them (the floor height, which
    // the plugin holds live and the core never sees).
    private static bool IsKept(IReadOnlyList<int> keep, short code)
    {
        foreach (int kept in keep)
        {
            if (kept == code)
            {
                return true;
            }
        }

        return false;
    }

    private const string ColumnAreaLayer = "STR COL AREA";

    // The drawings whose every column block has been given its pick fill this session, keyed by native DB pointer
    // so managed wrapper recreation never forces repeated full-ModelSpace scans.
    private static readonly HashSet<IntPtr> FilledDrawings = new();

    private static void MarkDrawingFilled(Database db, IntPtr dbKey)
    {
        if (FilledDrawings.Add(dbKey))
        {
            db.DatabaseToBeDestroyed += (_, _) => FilledDrawings.Remove(dbKey);
        }
    }

    /// <summary>
    /// Adds the near-clear solid pick fill (layer STR COL AREA, no plot, 90% transparent: the core's COLUMN_AREA_LAYER
    /// and COLUMN_AREA_TRANSPARENCY, src/structural/mod.rs) over the outline of a column block that has none.
    /// </summary>
    private static void AddColumnPickFill(Database db, Transaction tr, ObjectId blockId)
    {
        var block = (BlockTableRecord)tr.GetObject(blockId, OpenMode.ForRead);
        Polyline? outline = null;
        foreach (ObjectId member in block)
        {
            Entity entity = (Entity)tr.GetObject(member, OpenMode.ForRead);
            if (entity is Hatch && string.Equals(entity.Layer, ColumnAreaLayer, StringComparison.OrdinalIgnoreCase))
            {
                return;
            }
            outline ??= entity as Polyline;
        }
        if (outline is null || !outline.Closed || outline.NumberOfVertices < 3)
        {
            return;
        }
        var layers = (LayerTable)tr.GetObject(db.LayerTableId, OpenMode.ForRead);
        if (!layers.Has(ColumnAreaLayer))
        {
            layers.UpgradeOpen();
            var layer = new LayerTableRecord { Name = ColumnAreaLayer };
            layers.Add(layer);
            tr.AddNewlyCreatedDBObject(layer, true);
            // Set once the layer is in the drawing: these need its database.
            layer.IsPlottable = false;
            layer.Color = Autodesk.AutoCAD.Colors.Color.FromColorIndex(Autodesk.AutoCAD.Colors.ColorMethod.ByAci, 8);
            layer.Transparency = new Autodesk.AutoCAD.Colors.Transparency((byte)25);
        }
        block.UpgradeOpen();
        var fill = new Hatch();
        block.AppendEntity(fill);
        tr.AddNewlyCreatedDBObject(fill, true);
        fill.SetDatabaseDefaults(db);
        fill.Layer = ColumnAreaLayer;
        fill.Transparency = new Autodesk.AutoCAD.Colors.Transparency((byte)25);
        fill.Normal = outline.Normal;
        fill.Elevation = outline.Elevation;
        fill.SetHatchPattern(HatchPatternType.PreDefined, "SOLID");
        fill.Associative = false;
        var loop = new HatchLoop(HatchLoopTypes.Polyline | HatchLoopTypes.External);
        for (int i = 0; i < outline.NumberOfVertices; i++)
        {
            loop.Polyline.Add(new BulgeVertex(outline.GetPoint2dAt(i), outline.GetBulgeAt(i)));
        }
        loop.Polyline.Add(new BulgeVertex(outline.GetPoint2dAt(0), 0.0));
        fill.AppendLoop(loop);
        fill.EvaluateHatch(true);
    }

    private static ObjectId ModelSpaceId(Database db, Transaction tr)
    {
        var blocks = (BlockTable)tr.GetObject(db.BlockTableId, OpenMode.ForRead);
        return blocks[BlockTableRecord.ModelSpace];
    }

    internal static void PrepareSnapshot(Document doc)
    {
        if (DrawingCopy.IsPrepared(doc))
        {
            return;
        }
        Database db = doc.Database;
        int listed = ScanMlineStyles(db, out int nullStyleCount, out System.Exception? listingError);
        if (listed > 0)
        {
            Messages.Warning(doc.Editor, ListedMessage(listed));
        }
        if (listingError is not null)
        {
            // The copy for the core does not need the listing; only a save does. The tool goes on.
            Messages.Error(doc.Editor, "Could not list the drawing's multiline styles · the tool goes on", $"Statical Builder: {listingError.Message}");
        }
        if (nullStyleCount > 0)
        {
            throw new InvalidOperationException(
                $"{nullStyleCount} multiline(s) in this drawing have no multiline style (a save dropped it). Run AUDIT, answer Yes, then run the command again.");
        }
        DrawingCopy.MarkPrepared(doc);
    }

    internal static string ListedMessage(int count) =>
        $"Statical Builder: {count} multiline style(s) left out of this drawing's style list by an older Statical Builder are listed again, so that saving keeps them.";

    internal static int ListOrphanStyles(Database db)
    {
        int listed = ScanMlineStyles(db, out _, out System.Exception? error);
        if (error is not null)
        {
            throw error;
        }
        return listed;
    }

    // Single-pass scan over non-xref blocks: lists any orphaned MlineStyle back into MLStyleDictionary AND counts
    // Mlines with a null style in one transaction instead of scanning the entire drawing twice.
    private static int ScanMlineStyles(Database db, out int nullStyleCount, out System.Exception? listingError)
    {
        int listed = 0;
        nullStyleCount = 0;
        listingError = null;
        using Transaction tr = db.TransactionManager.StartTransaction();
        var blocks = (BlockTable)tr.GetObject(db.BlockTableId, OpenMode.ForRead);
        DBDictionary? dict = db.MLStyleDictionaryId.IsNull
            ? null
            : (DBDictionary)tr.GetObject(db.MLStyleDictionaryId, OpenMode.ForRead);
        Autodesk.AutoCAD.Runtime.RXClass mlineClass = Autodesk.AutoCAD.Runtime.RXObject.GetClass(typeof(Mline));
        foreach (ObjectId blockId in blocks)
        {
            var block = (BlockTableRecord)tr.GetObject(blockId, OpenMode.ForRead);
            // An xref's styles belong to the xref's own file.
            if (block.IsFromExternalReference || block.IsDependent)
            {
                continue;
            }
            foreach (ObjectId id in block)
            {
                // Only multilines are opened: a drawing can hold many thousands of other objects.
                if (id.ObjectClass != mlineClass || tr.GetObject(id, OpenMode.ForRead) is not Mline mline)
                {
                    continue;
                }
                if (mline.Style.IsNull)
                {
                    nullStyleCount++;
                    continue;
                }
                if (dict is null || listingError is not null)
                {
                    continue;
                }
                try
                {
                    if (tr.GetObject(mline.Style, OpenMode.ForRead) is not MlineStyle style)
                    {
                        continue;
                    }
                    // Listed already, or owned by something else than the style list: leave it.
                    if (!style.OwnerId.IsNull && (style.OwnerId != db.MLStyleDictionaryId || dict.Contains(mline.Style)))
                    {
                        continue;
                    }
                    string name = style.Name;
                    if (dict.Contains(name) && dict.GetAt(name) != mline.Style)
                    {
                        for (int suffix = 2; dict.Contains(name); suffix++)
                        {
                            name = $"{style.Name}_{suffix}";
                        }
                    }
                    tr.GetObject(db.MLStyleDictionaryId, OpenMode.ForWrite);
                    tr.GetObject(mline.Style, OpenMode.ForWrite);
                    if (style.Name != name)
                    {
                        style.Name = name;
                    }
                    dict.SetAt(name, style);
                    listed++;
                }
                catch (System.Exception error)
                {
                    listingError = error;
                }
            }
        }
        tr.Commit();
        return listed;
    }
}

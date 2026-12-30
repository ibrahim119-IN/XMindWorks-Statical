using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;

namespace StaticalBuilder;

/// <summary>What the palette shows for one selected element: its report, or the reason there is none.</summary>
/// <param name="Report">The core's report; null when the drawing could not be read for connections or the element is
/// not a column, a beam or a slab.</param>
/// <param name="Problem">Why there is no report, when the cause is the drawing (a damaged floors table, a multiline
/// with no style) or the core; null when the element simply has none.</param>
internal sealed record ConnectionLookup(ConnectionReport? Report, string? Problem);

/// <summary>
/// The connection reports the palette shows (SD1 step 2, ecad::structural::connect), kept per drawing until the drawing
/// changes. One call of the core reports every column, beam and slab of the drawing from one copy of it, so selecting
/// another element costs nothing until something in the drawing is added, changed or erased: the database events
/// below only count the changes, and the count tells the cache its reports are old. A failed read is kept for the same
/// count, so a drawing the core refuses is not read again at every refresh of the palette. Drafting only: no ACI 318-25
/// clause applies.
/// </summary>
internal static class ConnectionCache
{
    private sealed class State
    {
        internal long Changes;
        internal long ReadAt = -1;
        internal Dictionary<string, ConnectionReport> Reports = new(StringComparer.OrdinalIgnoreCase);
        internal string? Problem;
        // True while this cache makes its own copy: what AutoCAD touches then (tables and viewports brought up to date
        // for the copy) is not the engineer's change and must not make the copy old the moment it is made.
        internal bool Reading;
    }

    // Keyed by the drawing itself (its native object), not by the managed Database: AutoCAD may hand out a new wrapper of
    // the same drawing, and a table keyed by the wrapper then started a new, empty state at every lookup (a full read at
    // every selection). A state is dropped when its drawing is destroyed, so a later drawing at the same address starts
    // clean.
    private static readonly Dictionary<IntPtr, State> states = new();

    /// <summary>
    /// The report of the element <paramref name="id"/> in <paramref name="doc"/>, read from a fresh copy of the drawing
    /// when the drawing changed since the last read. Never throws: a failure is the lookup's <c>Problem</c>.
    /// </summary>
    internal static ConnectionLookup Lookup(Document doc, ObjectId id)
    {
        try
        {
            using var trace = Trace.Measure("ConnectionCache.Lookup");
            State state = StateOf(doc.Database);
            if (state.ReadAt != state.Changes)
            {
                Read(doc, state);
            }
            string handle = id.Handle.Value.ToString("X", CultureInfo.InvariantCulture);
            return state.Reports.TryGetValue(handle, out ConnectionReport? report)
                ? new ConnectionLookup(report, null)
                : new ConnectionLookup(null, state.Problem);
        }
        catch (System.Exception error)
        {
            return new ConnectionLookup(null, error.Message);
        }
    }

    private static State StateOf(Database db)
    {
        IntPtr key = db.UnmanagedObject;
        if (states.TryGetValue(key, out State? known))
        {
            return known;
        }
        var state = new State();
        // The count of changes only: nothing here reads or writes the drawing. Only what a report is read from counts:
        // the elements (entities) and the records on them and in the drawing (the floors, the marks), so a view, layer or
        // system record AutoCAD touches while the engineer only selects does not send the next lookup to a new read.
        void Count(DBObject? changed)
        {
            if (!state.Reading && (changed is Entity || changed is Xrecord || changed is DBDictionary))
            {
                state.Changes++;
                Trace.Note($"ConnectionCache change {changed.GetType().Name} {changed.Handle}");
            }
        }
        void Changed(object? sender, ObjectEventArgs args) => Count(args.DBObject);
        db.ObjectAppended += Changed;
        db.ObjectModified += Changed;
        db.ObjectErased += (sender, args) => Count(args.DBObject);
        db.ObjectReappended += Changed;
        db.ObjectUnappended += Changed;
        db.DatabaseToBeDestroyed += (sender, args) => states.Remove(key);
        states.Add(key, state);
        Trace.Note($"ConnectionCache new state for {key}");
        return state;
    }

    // One copy of the drawing and one call of the core for every element. The count is taken when the read is over and
    // nothing done during it counts (Reading): the copy may list orphan multiline styles and AutoCAD brings tables and
    // viewports up to date for it, changes the new reports already include.
    private static void Read(Document doc, State state)
    {
        state.Reports = new Dictionary<string, ConnectionReport>(StringComparer.OrdinalIgnoreCase);
        state.Problem = null;
        string path = Path.Combine(Path.GetTempPath(), $"StaticalBuilder-{Guid.NewGuid():N}.dxf");
        var clock = System.Diagnostics.Stopwatch.StartNew();
        state.Reading = true;
        try
        {
            using DocumentLock locked = doc.LockDocument();
            DrawingBridge.PrepareSnapshot(doc);
            doc.Database.DxfOut(path, 16, false);
            ConnectionsReply reply = NativeCore.ReadConnections(NativeCore.Connections(path, "{\"all\":true}"));
            if (reply.Error is string refusal)
            {
                state.Problem = refusal;
                return;
            }
            foreach (ConnectionReport report in reply.Reports)
            {
                state.Reports[report.Handle] = report;
            }
        }
        catch (System.Exception error)
        {
            state.Problem = error.Message;
            state.Reports = new Dictionary<string, ConnectionReport>(StringComparer.OrdinalIgnoreCase);
        }
        finally
        {
            state.Reading = false;
            state.ReadAt = state.Changes;
            Trace.Note($"ConnectionCache.Read {clock.ElapsedMilliseconds} ms, {state.Reports.Count} reports, problem={state.Problem ?? "none"}");
            try
            {
                File.Delete(path);
            }
            catch (IOException)
            {
            }
            catch (UnauthorizedAccessException)
            {
            }
        }
    }
}

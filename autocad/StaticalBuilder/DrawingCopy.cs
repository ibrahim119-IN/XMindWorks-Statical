using System;
using System.Collections.Generic;
using System.IO;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;

namespace StaticalBuilder;

/// <summary>
/// The copy of the drawing the core reads (a DXF in the temp folder), kept while the drawing does not change: a command that
/// follows another with nothing changed between them reads the copy already written instead of writing the whole drawing
/// again (opening a window, its checks, the palette's refresh, launching a tool, or exporting). Every change of the database
/// (an object modified, added or erased, a drawing variable set) moves the drawing's stamp, and a copy is used again only at
/// the stamp it was written at. A copy a caller still holds (a window that checks against the copy it opened with) is not
/// deleted under it: the file goes when it is neither the drawing's kept copy nor held. STATICALBUILDER_NO_COPY_CACHE=1 in
/// the environment turns the keeping off. No ACI 318-25 or ECP 203-2025 clause applies.
/// </summary>
internal static class DrawingCopy
{
    private sealed class Entry
    {
        internal long Stamp;
        internal long CopyStamp = -1;
        internal long PreparedStamp = -1;
        internal string? Path;
        // True while Acquire writes a snapshot: internal table/viewport touchups performed by AutoCAD during
        // PrepareSnapshot / DxfOut are already reflected in the new DXF and must not invalidate it immediately.
        internal bool Reading;
    }

    // Keyed by the native database pointer rather than managed Document/Database wrappers, matching ConnectionCache:
    // AutoCAD may wrap the same drawing in a new managed instance across calls. Dropped on DatabaseToBeDestroyed.
    private static readonly Dictionary<IntPtr, Entry> entries = new();
    // The copies callers hold: the path and how many hold it.
    private static readonly Dictionary<string, int> held = new(StringComparer.OrdinalIgnoreCase);
    private static readonly bool off = Environment.GetEnvironmentVariable("STATICALBUILDER_NO_COPY_CACHE") == "1";

    // The view moves without the model changing: these do not move the stamp.
    private static readonly HashSet<string> viewVariables = new(StringComparer.OrdinalIgnoreCase)
    {
        "VIEWCTR", "VIEWSIZE", "VIEWDIR", "VIEWTWIST", "TARGET", "CVPORT", "VSMIN", "VSMAX", "SCREENSIZE", "EXTMIN", "EXTMAX"
    };

    /// <summary>The drawing's stamp: it moves with every change of the database since the tool first looked at the drawing.</summary>
    internal static long Stamp(Document doc) => Of(doc).Stamp;

    /// <summary>True when <see cref="DrawingBridge.PrepareSnapshot"/> has already scanned the drawing at its current stamp.</summary>
    internal static bool IsPrepared(Document doc)
    {
        Entry entry = Of(doc);
        return !off && entry.PreparedStamp == entry.Stamp;
    }

    /// <summary>Records that <see cref="DrawingBridge.PrepareSnapshot"/> succeeded at the drawing's current stamp.</summary>
    internal static void MarkPrepared(Document doc)
    {
        Entry entry = Of(doc);
        entry.PreparedStamp = entry.Stamp;
    }

    /// <summary>
    /// Returns a readable DXF snapshot of <paramref name="doc"/>, reusing the kept copy when the drawing has not changed.
    /// Callers MUST pair every successful call with <see cref="ReleaseAndClean"/> in a <c>finally</c> block.
    /// </summary>
    internal static string Acquire(Document doc)
    {
        if (Kept(doc) is string kept)
        {
            return kept;
        }
        Entry entry = Of(doc);
        string path = Path.Combine(Path.GetTempPath(), $"StaticalBuilder-{Guid.NewGuid():N}.dxf");
        entry.Reading = true;
        try
        {
            DrawingBridge.PrepareSnapshot(doc);
            doc.Database.DxfOut(path, 16, false);
        }
        catch
        {
            Delete(path);
            throw;
        }
        finally
        {
            entry.Reading = false;
        }
        if (off)
        {
            Hold(path);
        }
        else
        {
            Keep(doc, path);
        }
        return path;
    }

    /// <summary>The kept copy of the drawing when nothing changed since it was written (the caller then holds it and gives it
    /// back with <see cref="Release"/>); null when a copy must be written.</summary>
    internal static string? Kept(Document doc)
    {
        Entry entry = Of(doc);
        if (off || entry.Path is null || entry.CopyStamp != entry.Stamp || !File.Exists(entry.Path))
        {
            return null;
        }
        Hold(entry.Path);
        return entry.Path;
    }

    /// <summary>Keeps the copy just written at <paramref name="path"/> as the drawing's copy; the caller holds it. The copy
    /// kept before goes unless a caller still holds it.</summary>
    internal static void Keep(Document doc, string path)
    {
        Entry entry = Of(doc);
        string? old = entry.Path;
        entry.Path = path;
        entry.CopyStamp = entry.Stamp;
        Hold(path);
        if (old is not null && !string.Equals(old, path, StringComparison.OrdinalIgnoreCase) && !held.ContainsKey(old))
        {
            Delete(old);
        }
    }

    /// <summary>A caller gives its copy back. True when the file is to be deleted now: it is not a drawing's current kept
    /// copy and no other caller holds it.</summary>
    internal static bool Release(string path)
    {
        if (held.TryGetValue(path, out int count))
        {
            if (count > 1)
            {
                held[path] = count - 1;
                return false;
            }
            held.Remove(path);
        }
        foreach (Entry entry in entries.Values)
        {
            if (string.Equals(entry.Path, path, StringComparison.OrdinalIgnoreCase))
            {
                if (entry.CopyStamp == entry.Stamp)
                {
                    return false;
                }
                // Stale copy: drop the reference now so temp files do not accumulate until the next snapshot.
                entry.Path = null;
                entry.CopyStamp = -1;
            }
        }
        return true;
    }

    /// <summary>Releases a copy acquired from <see cref="Acquire"/> (or <see cref="Kept"/>) and deletes it once unreferenced.</summary>
    internal static void ReleaseAndClean(string? path)
    {
        if (path is not null && Release(path))
        {
            Delete(path);
        }
    }

    private static void Hold(string path)
    {
        held[path] = held.TryGetValue(path, out int count) ? count + 1 : 1;
    }

    private static Entry Of(Document doc)
    {
        Database db = doc.Database;
        IntPtr key = db.UnmanagedObject;
        if (entries.TryGetValue(key, out Entry? entry))
        {
            return entry;
        }
        entry = new Entry();
        entries[key] = entry;
        Entry mine = entry;
        db.ObjectModified += (_, args) =>
        {
            if (!mine.Reading && args.DBObject is not ViewportTableRecord and not ViewTableRecord)
            {
                mine.Stamp++;
            }
        };
        db.ObjectAppended += (_, _) =>
        {
            if (!mine.Reading)
            {
                mine.Stamp++;
            }
        };
        db.ObjectErased += (_, _) =>
        {
            if (!mine.Reading)
            {
                mine.Stamp++;
            }
        };
        db.ObjectReappended += (_, _) =>
        {
            if (!mine.Reading)
            {
                mine.Stamp++;
            }
        };
        db.ObjectUnappended += (_, _) =>
        {
            if (!mine.Reading)
            {
                mine.Stamp++;
            }
        };
        db.SystemVariableChanged += (_, args) =>
        {
            if (!mine.Reading && !viewVariables.Contains(args.Name))
            {
                mine.Stamp++;
            }
        };
        db.DatabaseToBeDestroyed += (_, _) => Forget(key);
        return entry;
    }

    // A drawing that closes takes its kept copy with it (a caller that still holds it deletes it when it gives it back).
    private static void Forget(IntPtr key)
    {
        if (!entries.TryGetValue(key, out Entry? entry))
        {
            return;
        }
        entries.Remove(key);
        if (entry.Path is not null && !held.ContainsKey(entry.Path))
        {
            Delete(entry.Path);
        }
    }

    private static void Delete(string path)
    {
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

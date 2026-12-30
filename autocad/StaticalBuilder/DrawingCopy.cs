using System;
using System.Collections.Generic;
using System.IO;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder;

/// <summary>
/// The copy of the drawing the core reads (a DXF in the temp folder), kept while the drawing does not change: a command that
/// follows another with nothing changed between them reads the copy already written instead of writing the whole drawing
/// again (opening a window, its checks, the palette's refresh). Every change of the database (an object modified, added or
/// erased, a drawing variable set) moves the drawing's stamp, and a copy is used again only at the stamp it was written at.
/// A copy a caller still holds (a window that checks against the copy it opened with) is not deleted under it: the file goes
/// when it is neither the drawing's kept copy nor held. STATICALBUILDER_NO_COPY_CACHE=1 in the environment turns the keeping off.
/// No ACI 318-25 or ECP 203-2025 clause applies.
/// </summary>
internal static class DrawingCopy
{
    private sealed class Entry
    {
        internal long Stamp;
        internal long CopyStamp = -1;
        internal string? Path;
    }

    private static readonly Dictionary<Document, Entry> entries = new();
    // The copies callers hold: the path and how many hold it.
    private static readonly Dictionary<string, int> held = new(StringComparer.OrdinalIgnoreCase);
    private static readonly bool off = Environment.GetEnvironmentVariable("STATICALBUILDER_NO_COPY_CACHE") == "1";
    private static bool watching;

    // The view moves without the model changing: these do not move the stamp.
    private static readonly HashSet<string> viewVariables = new(StringComparer.OrdinalIgnoreCase)
    {
        "VIEWCTR", "VIEWSIZE", "VIEWDIR", "VIEWTWIST", "TARGET", "CVPORT", "VSMIN", "VSMAX", "SCREENSIZE", "EXTMIN", "EXTMAX"
    };

    /// <summary>The drawing's stamp: it moves with every change of the database since the tool first looked at the drawing.</summary>
    internal static long Stamp(Document doc) => Of(doc).Stamp;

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

    /// <summary>A caller gives its copy back. True when the file is to be deleted now: it is not a drawing's kept copy and no
    /// other caller holds it.</summary>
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
                return false;
            }
        }
        return true;
    }

    private static void Hold(string path)
    {
        held[path] = held.TryGetValue(path, out int count) ? count + 1 : 1;
    }

    private static Entry Of(Document doc)
    {
        if (entries.TryGetValue(doc, out Entry? entry))
        {
            return entry;
        }
        entry = new Entry();
        entries[doc] = entry;
        Entry mine = entry;
        Database db = doc.Database;
        db.ObjectModified += (_, args) =>
        {
            if (args.DBObject is not ViewportTableRecord and not ViewTableRecord)
            {
                mine.Stamp++;
            }
        };
        db.ObjectAppended += (_, _) => mine.Stamp++;
        db.ObjectErased += (_, _) => mine.Stamp++;
        db.ObjectReappended += (_, _) => mine.Stamp++;
        db.ObjectUnappended += (_, _) => mine.Stamp++;
        db.SystemVariableChanged += (_, args) =>
        {
            if (!viewVariables.Contains(args.Name))
            {
                mine.Stamp++;
            }
        };
        if (!watching)
        {
            watching = true;
            Application.DocumentManager.DocumentToBeDestroyed += (_, args) => Forget(args.Document);
        }
        return entry;
    }

    // A drawing that closes takes its kept copy with it (a caller that still holds it deletes it when it gives it back).
    private static void Forget(Document doc)
    {
        if (!entries.TryGetValue(doc, out Entry? entry))
        {
            return;
        }
        entries.Remove(doc);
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

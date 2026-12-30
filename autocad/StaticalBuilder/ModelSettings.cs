using System;
using System.Collections.Generic;
using System.Linq;
using Autodesk.AutoCAD.DatabaseServices;

namespace StaticalBuilder;

/// <summary>
/// The one place the drawing's settings records live: the XRecords in the Model layout's extension dictionary
/// (TYREX_FLOORS, TYREX_COLUMN_REBAR, TYREX_COLUMN_CODE, TYREX_PLAN_LAYERS, TYREX_GRID, the marks catalogue, the styles
/// record and every record a commit of the core writes). Every reader and writer opens that dictionary and its record
/// through here, so the lookup and its message exist once.
/// </summary>
internal static class ModelSettings
{
    private const string ModelLayout = "Model";

    /// <summary>The Model layout's extension dictionary. With <paramref name="create"/> it is opened for write and made
    /// when the layout has none, and a drawing with no Model layout is an <see cref="InvalidOperationException"/>;
    /// without it, it is opened for read and null when it is not there (nothing is created).</summary>
    internal static DBDictionary? Dictionary(Database db, Transaction tr, bool create)
    {
        var layouts = (DBDictionary)tr.GetObject(db.LayoutDictionaryId, OpenMode.ForRead);
        if (!layouts.Contains(ModelLayout))
        {
            return create ? throw new InvalidOperationException("This drawing has no Model layout to keep its settings in.") : null;
        }
        var model = (Layout)tr.GetObject(layouts.GetAt(ModelLayout), OpenMode.ForRead);
        if (model.ExtensionDictionary.IsNull)
        {
            if (!create)
            {
                return null;
            }
            model.UpgradeOpen();
            model.CreateExtensionDictionary();
        }
        return (DBDictionary)tr.GetObject(model.ExtensionDictionary, create ? OpenMode.ForWrite : OpenMode.ForRead);
    }

    /// <summary>The XRecord <paramref name="name"/> of the Model layout, opened for read; null when the drawing has none
    /// (nothing is created).</summary>
    internal static Xrecord? Record(Database db, Transaction tr, string name)
    {
        DBDictionary? dictionary = Dictionary(db, tr, false);
        return dictionary is not null && dictionary.Contains(name)
            ? (Xrecord)tr.GetObject(dictionary.GetAt(name), OpenMode.ForRead)
            : null;
    }

    /// <summary>The XRecord <paramref name="name"/> of the Model layout, opened for write: the record and the extension
    /// dictionary are made when the drawing has none yet (a new record holds no data). Runs inside the caller's
    /// transaction, so the record is in the caller's undo step.</summary>
    internal static Xrecord Open(Database db, Transaction tr, string name)
    {
        DBDictionary dictionary = Dictionary(db, tr, true)!;
        if (dictionary.Contains(name))
        {
            return (Xrecord)tr.GetObject(dictionary.GetAt(name), OpenMode.ForWrite);
        }
        var record = new Xrecord();
        dictionary.SetAt(name, record);
        tr.AddNewlyCreatedDBObject(record, true);
        return record;
    }

    /// <summary>Replaces the data of the XRecord <paramref name="name"/> of the Model layout with
    /// <paramref name="values"/> (<see cref="Open"/>).</summary>
    internal static void Replace(Database db, Transaction tr, string name, IReadOnlyList<TypedValue> values)
    {
        Xrecord record = Open(db, tr, name);
        using var data = new ResultBuffer(values.ToArray());
        record.Data = data;
    }

    /// <summary>Replaces the record <paramref name="name"/> with the core's stored form of it (plan_layers::StoredText):
    /// an Int16 version under <paramref name="versionCode"/>, then one String per entry under
    /// <paramref name="entryCode"/>, exactly as the core returned them.</summary>
    internal static void ReplaceStored(Database db, Transaction tr, string name, short versionCode, short version,
        short entryCode, IReadOnlyList<string> entries)
    {
        var values = new List<TypedValue> { new(versionCode, version) };
        foreach (string entry in entries)
        {
            values.Add(new TypedValue(entryCode, entry));
        }
        Replace(db, tr, name, values);
    }
}

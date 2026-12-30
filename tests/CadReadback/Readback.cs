using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

[assembly: CommandClass(typeof(StaticalBuilder.Tests.Readback))]

namespace StaticalBuilder.Tests;

/// Test-only command. It opens the two exported files into side databases.
/// The active database is never replaced and this assembly is never packaged.
public class Readback
{
    private static object Read(string path)
    {
        using var db = new Database(false, true);
        db.DxfIn(path, Path.ChangeExtension(path, ".read.log"));
        var shapes = new SortedDictionary<string,int>();
        var tags = new SortedDictionary<string,int>();
        var centers = new List<double[]>();
        using Transaction tr = db.TransactionManager.StartOpenCloseTransaction();
        var model = (BlockTableRecord)tr.GetObject(SymbolUtilityServices.GetBlockModelSpaceId(db), OpenMode.ForRead);
        foreach (ObjectId id in model)
        {
            if (id.IsErased || tr.GetObject(id, OpenMode.ForRead) is not Entity entity) continue;
            string key = entity.Layer + " / " + entity.GetRXClass().DxfName;
            shapes[key] = shapes.GetValueOrDefault(key) + 1;
            using ResultBuffer? x = entity.GetXDataForApplication("TYREX_STRUCT");
            if (x is not null && x.AsArray() is { Length: >= 4 } values && values[3].Value is short kind)
            {
                string name = kind.ToString(System.Globalization.CultureInfo.InvariantCulture);
                tags[name] = tags.GetValueOrDefault(name) + 1;
                if (kind == 0 && entity is BlockReference b)
                    centers.Add(new[] { b.Position.X,b.Position.Y });
            }
            if (entity.Layer == "DXF Col" && entity is Polyline pl)
            {
                var ext = pl.GeometricExtents;
                centers.Add(new[] { (ext.MinPoint.X+ext.MaxPoint.X)/2, (ext.MinPoint.Y+ext.MaxPoint.Y)/2 });
            }
        }
        tr.Commit();
        return new { units=(int)db.Insunits, shapes, tags, centers };
    }

    [CommandMethod("STATICALBUILDERTEST", "SBTESTREADBACK", CommandFlags.Modal)]
    public void Check()
    {
        var doc=Application.DocumentManager.MdiActiveDocument;
        string? folder=Environment.GetEnvironmentVariable("SB_TRIAL_DIR");
        if (string.IsNullOrEmpty(folder) || !Directory.Exists(folder)) return;
        var model = new {
            source=Path.GetFileName(doc.Database.Filename),
            full=Read(Path.Combine(folder,"full.dxf")),
            etabs=Read(Path.Combine(folder,"structure.dxf")),
            products=AppDomain.CurrentDomain.GetAssemblies().Select(a=>a.GetName().Name)
                .Where(n=>n is "ExtremeCAD.Structure" or "StaticalBuilder" or "StaticalBuilder.UI").ToArray()
        };
        File.WriteAllText(Path.Combine(folder,"readback.json"),JsonSerializer.Serialize(model,new JsonSerializerOptions{WriteIndented=true}));
        doc.Editor.WriteMessage("\nSB_TEST_READBACK_OK\n");
    }
}

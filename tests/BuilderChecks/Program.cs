using System.IO;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Runtime.InteropServices;
using System.Windows.Media;
using System.Xml.Linq;
using StaticalBuilder;
using StaticalBuilder.UI;

internal static class Program
{
    private static int count;
    private static readonly string[] PublicNames = {
        "SBCOLUMN","SBBEAM","SBWALL","SBSLAB","SBOPENING","SBLEVEL","SBCOLGROUP",
        "SBCONVERTCOL","SBCONVERTBEAM","SBCONVERTSLAB","SBCONVERTOPEN",
        "SBFOOTING","SBCOMBINE","SBSTRIP","SBSTRAP","SBPROPERTIES",
        "SBLABELS","SBLABELUNITS","SBNUMBER","SBDXF","SBETABSOUT"
    };

    private static void Check(bool ok, string check)
    {
        if (!ok) throw new InvalidDataException("FAILED " + check);
        count++;
    }

    [STAThread]
    public static void Main(string[] args)
    {
        TestRibbon();
        TestDxfFiles();
        Console.WriteLine($"Catalog, vector paths and export file handling passed ({count} checks)");
        if (args.Length == 1) CheckBundle(Path.GetFullPath(args[0]));
        Console.WriteLine($"Passed {count} checks.");
    }

    private static void TestRibbon()
    {
        var raw = BuilderTools.Panels.SelectMany(p => p.Tools).ToArray();
        var list = raw.SelectMany(t => t.Items is { Length: > 0 } items ? items : new[] { t }).ToArray();
        Check(BuilderTools.Panels.Count == 4, "panel count");
        Check(list.Select(t => t.Command).SequenceEqual(PublicNames), "tool roster and order");
        foreach (var tool in raw.Concat(raw.SelectMany(t => t.Items ?? Array.Empty<BuilderTool>())))
        {
            Check(tool.Label.Length > 0 && tool.Tip.Length > 12, "label and tip " + tool.Command);
            foreach (string d in new[] { tool.Lines, tool.Accent })
            {
                var bounds = Geometry.Parse(d).Bounds;
                Check(!bounds.IsEmpty && bounds.Left >= 0 && bounds.Top >= 0 && bounds.Right <= 32 && bounds.Bottom <= 32,
                    "icon bounds " + tool.Command);
            }
        }
        var expected = new[] { "COLUMN", "BEAM", "WALL", "SLAB", "OPENING", "STRLEVEL", "COLGROUP",
            "COLUMN", "BEAM", "SLAB", "OPENING",
            "STRFOOTING", "STRFOOTCOMBINE", "STRFOOTSTRIP", "BEAM" };
        Check(PublicNames.Take(15).Select(CommandCatalog.EngineName).SequenceEqual(expected), "engine command map");
        Check(CommandCatalog.EngineName("SBLABELS") == "STRLABELS"
            && CommandCatalog.EngineName("SBLABELUNITS") == "STRLABELS"
            && CommandCatalog.EngineName("SBNUMBER") == "STRNUMBER", "label and renumber command map");
        Check(CommandCatalog.IsConvert("SBCONVERTCOL") && CommandCatalog.IsConvert("SBCONVERTBEAM")
            && CommandCatalog.IsConvert("SBCONVERTSLAB") && CommandCatalog.IsConvert("SBCONVERTOPEN")
            && !CommandCatalog.IsConvert("SBCOLUMN"), "convert command classification");
        bool rejected = false;
        try { CommandCatalog.EngineName("STRBBSEXPORT"); } catch (ArgumentOutOfRangeException) { rejected = true; }
        Check(rejected, "unrelated command is not routed");
        Check(CommandCatalog.DisplayMessage("STRFOOTSTRIP: SF1")=="SBSTRIP: SF1", "strip user-facing name");
        Check(CommandCatalog.DisplayMessage("STRLEVEL: -0.15")=="SBLEVEL: -0.15", "slab-level user-facing name");
        Check(CommandCatalog.DisplayMessage("STRLABELS: labels on")=="SBLABELS: labels on", "labels user-facing name");
        Check(CommandCatalog.DisplayMessage("STRNUMBER: 3 types")=="SBNUMBER: 3 types", "renumber user-facing name");
        Check(CommandCatalog.DisplayMessage("ETABSOUT: wrote D:/BEAM.dxf")=="SBETABSOUT: wrote D:/BEAM.dxf", "preserve export paths");
        Check(CommandCatalog.DisplayMessage("DXF Col: 4")=="DXF Col: 4", "preserve layer reports");
    }

    private static void TestDxfFiles()
    {
        var name = "sb-dxf-" + Guid.NewGuid().ToString("N");
        string folder = Path.Combine(Path.GetTempPath(),name);
        Directory.CreateDirectory(folder);
        try
        {
            string Resolve(string path) => DxfFiles.Resolve(folder, path, new[] { Path.Combine(folder,"Open.DXF") });
            var dest=Resolve("قواعد 01");
            Check(dest==Path.Combine(folder,"قواعد 01.dxf"),"relative Unicode filename and extension");
            Check(Resolve("\"Full DXF.DXF\"")==Path.Combine(folder,"Full DXF.DXF"),"quoted name");
            foreach(string invalid in new[] { "a.dwg", "empty.", " ", "open.dxf", "sub\\..\\Open", "name.*", "not-created\\x.dxf" })
            {
                bool refused=false;
                try { Resolve(invalid); }
                catch (Exception ex) when (ex is ArgumentException or IOException) { refused=true; }
                Check(refused,"destination rejected " + invalid);
            }
            const string old = "existing data";
            const string ascii = "  0\r\nSECTION\r\n  2\r\nENTITIES\r\n  0\r\nENDSEC\r\n  0\r\nEOF\r\n";
            File.WriteAllText(dest,old);
            foreach (string failure in new[] {"partial","missing","cancelled","newly-created"})
            {
                bool rejected=false;
                try
                {
                    DxfFiles.Write(dest,failure!="newly-created",p=>
                    {
                        if(failure=="missing") return;
                        File.WriteAllText(p,failure=="partial" ? "incomplete" : ascii);
                        if(failure=="cancelled") throw new OperationCanceledException();
                    });
                }
                catch(Exception ex) when(ex is IOException or InvalidDataException or OperationCanceledException) { rejected=true; }
                Check(rejected && File.ReadAllText(dest)==old && Directory.GetFiles(folder).Length==1,"preserve file on "+failure);
            }
            DxfFiles.Write(dest,true,p=>File.WriteAllText(p,ascii));
            Check(File.ReadAllText(dest)==ascii,"confirmed replacement");
            string second=Resolve("second");
            DxfFiles.Write(second,false,p=>File.WriteAllText(p,ascii));
            Check(File.ReadAllText(second)==ascii && Directory.GetFiles(folder).Length==2,"write to a new name");
        }
        finally
        {
            foreach (var f in Directory.GetFiles(folder)) File.Delete(f);
            Directory.Delete(folder);
        }
    }

    private static HashSet<string> Registrations(string path,int series)
    {
        using var input=File.OpenRead(path);
        using var pe=new PEReader(input);
        var reader=pe.GetMetadataReader();
        var references=reader.AssemblyReferences.Select(reader.GetAssemblyReference)
            .ToDictionary(r=>reader.GetString(r.Name),r=>r.Version,StringComparer.OrdinalIgnoreCase);
        Check(references["acdbmgd"].Major==series,"AutoCAD reference "+path);
        Check(!references.Keys.Any(k=>k.StartsWith("ExtremeCAD.",StringComparison.OrdinalIgnoreCase)
            || k.StartsWith("ETABS",StringComparison.OrdinalIgnoreCase)),"reference isolation");
        var names=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach(var method in reader.MethodDefinitions)
        {
            foreach(var ah in reader.GetMethodDefinition(method).GetCustomAttributes())
            {
                var attr=reader.GetCustomAttribute(ah);
                if(attr.Constructor.Kind!=HandleKind.MemberReference) continue;
                var owner=reader.GetMemberReference((MemberReferenceHandle)attr.Constructor).Parent;
                if(owner.Kind!=HandleKind.TypeReference || reader.GetString(reader.GetTypeReference((TypeReferenceHandle)owner).Name)!="CommandMethodAttribute") continue;
                var blob=reader.GetBlobReader(attr.Value);
                Check(blob.ReadUInt16()==1 && blob.ReadSerializedString()==CommandCatalog.Group,"command group");
                string command=blob.ReadSerializedString()!;
                Check(command.StartsWith("SB",StringComparison.Ordinal) && names.Add(command),"unique command "+command);
            }
        }
        return names;
    }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint ReadAbi();

    private static void CheckBundle(string bundle)
    {
        var manifest=XDocument.Load(Path.Combine(bundle,"PackageContents.xml")).Root!;
        Check((string?)manifest.Attribute("Name")==CommandCatalog.Product,"name");
        var groups=manifest.Elements("Components").ToList();
        Check(groups.Count==5,"AutoCAD series groups");
        foreach(int n in Enumerable.Range(22,5))
        {
            string prefix=$"./Contents/R{n}/";
            var group=groups.Single(g=>g.Elements("ComponentEntry").Any(x=>x.Attribute("ModuleName")!.Value.StartsWith(prefix,StringComparison.Ordinal)));
            var entries=group.Elements("ComponentEntry").ToArray();
            Check(entries.Length==2 && entries.All(e=>e.Attribute("LoadOnAutoCADStartup")?.Value=="True"),"module entries");
            var names=new HashSet<string>();
            foreach(var e in entries)
            {
                string rel=e.Attribute("ModuleName")!.Value;
                Check(rel.StartsWith(prefix,StringComparison.Ordinal),"module series");
                var set=Registrations(Path.Combine(bundle,rel),n);
                Check(!names.Overlaps(set),"no duplicate registration across assemblies");
                names.UnionWith(set);
            }
            Check(names.SetEquals(PublicNames.Concat(new[]{"SBSET","SBDETAILS"})),"complete command set");
            Console.WriteLine($"R{n}: {names.Count} commands, {PublicNames.Length} buttons");
        }
        var core=NativeLibrary.Load(Path.Combine(bundle,"Contents","statical_builder_core.dll"));
        try
        {
            Check(Marshal.GetDelegateForFunctionPointer<ReadAbi>(NativeLibrary.GetExport(core,"sb_acad_abi_version"))()==1,"native interface version");
            foreach(var name in new[]{"session_begin","session_input","session_end","session_preview","session_property","session_changed","struct_properties","connections","etabs_plan","structure_report","free"})
                Check(NativeLibrary.TryGetExport(core,"sb_acad_"+name,out _),"native export "+name);
            foreach(var name in new[]{"ocs_acad_abi_version","sb_acad_flat_slab","sb_acad_xbx_export","sb_acad_etabs_model","sb_acad_col_detail","sb_acad_loads"})
                Check(!NativeLibrary.TryGetExport(core,name,out _),"excluded export "+name);
        }
        finally { NativeLibrary.Free(core); }
    }
}

using System;
using System.Collections.Generic;
using System.IO;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder;

public partial class StructureCommands
{
    [CommandMethod(CommandCatalog.Group, CommandCatalog.FullDxf, CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void FullDrawingDxf() => ExportDxf(false);

    [CommandMethod(CommandCatalog.Group, CommandCatalog.EtabsDxf, CommandFlags.Modal | CommandFlags.NoBlockEditor)]
    public void EtabsGeometryDxf() => ExportDxf(true);

    private static void ExportDxf(bool etabs)
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null) return;
        Editor ed = doc.Editor;
        string command = etabs ? CommandCatalog.EtabsDxf : CommandCatalog.FullDxf;
        string? snapshot = null;
        try
        {
            string drawing = doc.Database.Filename;
            bool named = doc.IsNamedDrawing && !string.IsNullOrEmpty(drawing);
            string folder = (named ? Path.GetDirectoryName(drawing) : null)
                ?? Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);
            string file = etabs ? "etabs.dxf" : (named ? Path.GetFileNameWithoutExtension(drawing) : "Drawing") + "-Full.dxf";
            string mode = etabs ? "ETABS DXF - metres, footing outlines excluded"
                : "Full DXF - drawing units, including foundations";
            bool dialog = Convert.ToInt32(Application.GetSystemVariable("FILEDIA")) == 1;
            string? raw = AskForPath(ed, mode, folder, file, dialog);
            if (raw is null) return;
            var opened = new List<string>();
            foreach (Document current in Application.DocumentManager)
            {
                if (current.IsNamedDrawing && !string.IsNullOrEmpty(current.Database.Filename))
                    opened.Add(current.Database.Filename);
            }
            string path = DxfFiles.Resolve(folder, raw, opened);
            if (etabs)
            {
                snapshot = WriteCopy(doc, command);
                if (snapshot is null) return;
                if (!TryCore(ed, command, () => NativeCore.PlanEtabs(snapshot, path, opened), out EtabsPlan? plan))
                    return;
                if (plan.Lines.Count > 0)
                {
                    Print(ed, plan.Lines);
                    return;
                }
                path = plan.Path!;
            }
            bool replace = File.Exists(path);
            bool dialogConfirmed = dialog && string.Equals(path, raw, StringComparison.OrdinalIgnoreCase);
            if (replace && !dialogConfirmed && !ConfirmReplacement(doc, path))
            {
                Messages.Info(ed, "Export cancelled. Existing file left unchanged.");
                return;
            }
            if (!etabs)
            {
                // Write the actual database. The ETABS reader intentionally drops footings,
                // hatches, symbols and nonstructural objects and must never run on this route.
                DxfFiles.Write(path, replace, fileName => doc.Database.DxfOut(fileName, 16, false));
                ed.WriteMessage("\nSBDXF wrote \"{0}\". Drawing units and foundations preserved.", path);
                return;
            }
            string input = snapshot!;
            var resultLines = new List<string>();
            DxfFiles.Write(path, replace, stage =>
            {
                ReportReply outcome = NativeCore.StructureReport(input, stage);
                if (!File.Exists(stage)) throw new IOException(string.Join(Environment.NewLine, outcome.Lines));
                // Retain the core's layer counts and warnings, with a user-facing destination.
                foreach (string line in outcome.Lines)
                    resultLines.Add(line.Replace(stage, path));
            });
            Print(ed, resultLines);
        }
        catch (System.Exception error)
        {
            Trace.Error(command, error);
            Messages.Error(ed, command + " could not export the DXF. " + error.Message);
        }
        finally
        {
            if (snapshot is not null) DeleteCopy(snapshot);
        }
    }

    private static string? AskForPath(Editor ed, string mode, string folder, string file, bool dialog)
    {
        if (dialog)
        {
            PromptFileNameResult pick = ed.GetFileNameForSave(new PromptSaveFileOptions(mode)
            {
                DialogCaption = CommandCatalog.Product + "  |  " + mode,
                InitialDirectory = folder,
                InitialFileName = file,
                Filter = "DXF Files (*.dxf)|*.dxf",
                ForceOverwriteWarningForScriptsAndLisp = true
            });
            return pick.Status == PromptStatus.OK ? pick.StringResult : null;
        }
        string fallback = Path.Combine(folder, file);
        PromptResult answer = ed.GetString(new PromptStringOptions("\n" + mode + "\nFile name <" + fallback + ">: ")
        {
            AllowSpaces = true
        });
        if (answer.Status != PromptStatus.OK && answer.Status != PromptStatus.None) return null;
        return string.IsNullOrWhiteSpace(answer.StringResult) ? fallback : answer.StringResult;
    }

    private static bool ConfirmReplacement(Document doc, string path)
    {
        var options = new PromptKeywordOptions("\n\"" + path + "\" exists. Replace it?")
        {
            AllowNone = true,
            AppendKeywordsToMessage = true
        };
        options.Keywords.Add("Yes");
        options.Keywords.Add("No");
        options.Keywords.Default = "No";
        PromptResult result = PromptButtons.Ask(doc, options, "Replace file");
        return result.Status == PromptStatus.OK && result.StringResult == "Yes";
    }
}

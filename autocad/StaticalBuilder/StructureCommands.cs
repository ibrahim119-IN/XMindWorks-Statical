using System;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Geometry;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

[assembly: CommandClass(typeof(StaticalBuilder.StructureCommands))]
[assembly: CommandClass(typeof(StaticalBuilder.ToolCommands))]

namespace StaticalBuilder;

public partial class StructureCommands
{
    [CommandMethod("STATICALBUILDER", "SBSET", CommandFlags.Modal | CommandFlags.UsePickSet | CommandFlags.Redraw | CommandFlags.NoBlockEditor)]
    public void StructuralSet()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        bool paletteLaunch = ToolHost.IsPaletteLaunch;
        var pending = ToolHost.TakeSelectionEdit(doc);
        Trace.Note($"SBSET start paletteLaunch={paletteLaunch} pending={pending is not null} running={ToolHost.IsRunning}");
        if (doc is null || (paletteLaunch && pending is null))
        {
            return;
        }
        const string command = "SBSET";
        Editor ed = doc.Editor;
        if (ToolHost.IsRunning)
        {
            Messages.Error(ed, "Finish the running structural tool first");
            return;
        }
        ObjectId[] ids;
        string field;
        string value;
        if (pending is { } edit)
        {
            var remaining = new List<ObjectId>();
            foreach (ObjectId id in edit.Ids)
            {
                if (id.IsValid && !id.IsErased && !id.IsEffectivelyErased)
                {
                    remaining.Add(id);
                }
            }
            if (remaining.Count == 0)
            {
                return;
            }
            ids = remaining.ToArray();
            field = edit.Field;
            value = edit.Value;
        }
        else
        {
            PromptSelectionResult selection = ed.SelectImplied();
            if (selection.Status != PromptStatus.OK || selection.Value is null || selection.Value.Count == 0)
            {
                selection = ed.GetSelection(new PromptSelectionOptions { MessageForAdding = "\nSelect structural objects:" });
            }
            if (selection.Status != PromptStatus.OK || selection.Value is null || selection.Value.Count == 0)
            {
                return;
            }
            ids = selection.Value.GetObjectIds();
            var options = new PromptKeywordOptions("\nProperty [Width/Depth/Upper/Angle/Thickness/Topping/Band/Level/State/Kind/Type]:")
            {
                AllowNone = false,
                AppendKeywordsToMessage = false
            };
            // Upper is the inverted beam's, Topping (cm) the hollow slab's and Level (metres, signed) the slab's: the core
            // refuses any of them for a selection whose panel has no such field.
            foreach (string keyword in new[] { "Width", "Depth", "Upper", "Angle", "Thickness", "Topping", "Band", "Level", "State", "Kind", "Type" })
            {
                options.Keywords.Add(keyword);
            }
            PromptResult fieldResult = PromptButtons.Ask(doc, options, "Property");
            if (fieldResult.Status != PromptStatus.OK)
            {
                return;
            }
            PromptResult valueResult = ed.GetString(new PromptStringOptions("\nNew value:") { AllowSpaces = true });
            if (valueResult.Status != PromptStatus.OK)
            {
                return;
            }
            field = fieldResult.StringResult;
            value = valueResult.StringResult;
        }
        ApplyPropertyEdit(doc, ids, command, field, value);
    }


    // Only the editing surface of the builder can submit changes.
    private static bool ApplyPropertyEdit(Document doc, ObjectId[] ids, string command, string field, string value)
    {
        Editor ed = doc.Editor;
        bool completed = false;
        string? workDir = null;
        bool begun = false;
        try
        {
            Trace.Note($"{command} applying field={field} value={value} ids={ids.Length}");
            workDir = Path.Combine(Path.GetTempPath(), "StaticalBuilder-" + Guid.NewGuid().ToString("N"));
            var bridge = new DrawingBridge(doc);
            string snapshot;
            try
            {
                Directory.CreateDirectory(workDir);
                snapshot = bridge.Snapshot(workDir);
            }
            catch (System.Exception error)
            {
                Messages.Error(ed, "Could not copy the drawing for the core · try again", $"{command}: {error.Message}");
                return false;
            }
            string request;
            using (var buffer = new MemoryStream())
            {
                using (var writer = new Utf8JsonWriter(buffer))
                {
                    writer.WriteStartObject();
                    writer.WriteString("work_dir", workDir);
                    writer.WriteStartArray("handles");
                    foreach (ObjectId id in ids)
                    {
                        writer.WriteStringValue(bridge.HandleFor(id));
                    }
                    writer.WriteEndArray();
                    writer.WriteString("field", field);
                    writer.WriteString("value", value);
                    writer.WriteEndObject();
                }
                request = Encoding.UTF8.GetString(buffer.ToArray());
            }
            if (!TryCore(ed, command, () => NativeCore.SessionProperty(snapshot, request), out SessionReply? reply))
            {
                return false;
            }
            begun = true;
            Trace.Note($"{command} core replied status={reply.Status} commit={reply.Commit is not null}");
            if (reply.Status == "completed")
            {
                ToolHost.Print(ed, reply, new HashSet<string>());
                // A commit the drawing refuses (Apply prints why and rolls back) is not a completed edit.
                if (reply.Commit is Commit commit)
                {
                    completed = bridge.Apply(commit, command, workDir);
                }
                else
                {
                    completed = true;
                }
            }
            else
            {
                ToolHost.Print(ed, reply, new HashSet<string>());
                string reason = ToolHost.RefusalReason(reply) ?? reply.Error ?? "The core refused the property change";
                ToolHost.RaiseEditRefused(doc, field, reason);
                if (reply.Lines.Count == 0) Messages.Error(ed, reason);
            }
        }
        finally
        {
            try
            {
                if (begun)
                {
                    TryCore(ed, command, NativeCore.End, out string? _);
                }
            }
            finally
            {
                try
                {
                    if (workDir is not null)
                    {
                        Directory.Delete(workDir, true);
                    }
                }
                catch (IOException)
                {
                }
                catch (UnauthorizedAccessException)
                {
                }
            }
        }
        return completed;
    }
    /// <summary>The drawing as a temporary DXF for the core; null after printing why not. The copy written last is used again
    /// while the drawing has not changed since (<see cref="DrawingCopy"/>); the caller gives it back with DeleteCopy either way.</summary>
    private static string? WriteCopy(Document doc, string command)
    {
        if (DrawingCopy.Kept(doc) is string kept)
        {
            return kept;
        }
        string path = Path.Combine(Path.GetTempPath(), $"StaticalBuilder-{Guid.NewGuid():N}.dxf");
        try
        {
            DrawingBridge.PrepareSnapshot(doc);
            doc.Database.DxfOut(path, 16, false);
            // After the write: preparing the snapshot can itself change the drawing once (the multiline styles it lists).
            DrawingCopy.Keep(doc, path);
            return path;
        }
        catch (System.Exception error)
        {
            DeleteCopy(path);
            Messages.Error(doc.Editor, "Could not copy the drawing for the core · try again", $"{command}: {error.Message}");
            return null;
        }
    }

    /// <summary>
    /// Deletes the temporary copy. A file held open by another program (a
    /// virus scanner, say) stays in the temp folder rather than hiding the
    /// command's result.
    /// </summary>
    private static void DeleteCopy(string path)
    {
        // The drawing's kept copy, or a copy another caller still holds, stays (DrawingCopy).
        if (!DrawingCopy.Release(path))
        {
            return;
        }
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

    /// <summary>Runs a core call; prints a missing or mismatched core library instead of failing.</summary>
    internal static bool TryCore<T>(Editor ed, string command, Func<T> call, [NotNullWhen(true)] out T? result)
        where T : class
    {
        try
        {
            result = call();
            return true;
        }
        catch (DllNotFoundException error)
        {
            Messages.Error(ed, "The Statical Builder core did not load · reinstall Statical Builder", $"{command}: the core library statical_builder_core.dll beside StaticalBuilder.dll could not be loaded: {error.Message}");
        }
        catch (System.Exception error) when (error is EntryPointNotFoundException
            || error is BadImageFormatException || error is InvalidOperationException)
        {
            Messages.Error(ed, $"{command}: {error.Message}");
        }
        result = null;
        return false;
    }

    private static void Print(Editor ed, IEnumerable<string> lines)
    {
        Messages.Lines(ed, lines);
    }
}

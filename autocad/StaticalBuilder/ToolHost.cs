using System;
using System.Collections.Generic;
using System.IO;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Geometry;
using Autodesk.AutoCAD.GraphicsInterface;

namespace StaticalBuilder;

internal static class ToolHost
{
    // The core runs one tool session at a time; a tool waiting in another drawing keeps it.
    private static Document? running;
    private const string ControlMarker = "SBCONTROLTOKEN";
    private static readonly Queue<(string Field, string Value)> controls = new();
    // Markers sent by QueueControl and not yet seen at a prompt. Clearing the queue leaves it alone, so a marker
    // still in flight is swallowed when it arrives instead of being read as unreadable typed input.
    private static int markersInFlight;
    private static (Document Document, IReadOnlyList<ObjectId> Ids, string Field, string Value)? selectionEdit;
    private static bool paletteLaunch;
    // The answers a ribbon menu item gave this tool ahead of its prompts (PresetAnswers), taken one per keyword prompt.
    private static readonly Queue<string> presets = new();
    private static bool firstPanel;

    internal static bool IsRunning => running is not null;
    internal static bool IsPaletteLaunch => paletteLaunch;

    internal static event Action<Document, ToolPanel?, bool, bool>? PanelChanged;

    /// <summary>
    /// Set by the palette side. Asked once at the start of a tool, before its first prompt: true when it had to show a
    /// docked palette that was hidden. AutoCAD cancels the next prompt of the command that showed a docked palette,
    /// so that command ends here at once and the tool is started again with the palette already up.
    /// </summary>
    internal static Func<bool>? DockedPanelShown;
    private static string? restarting;
    private static IReadOnlyList<ObjectId>? restartPick;

    /// <summary>
    /// The core refused an edit made in the palette: the document, the field, and the core's own words. In a tool it
    /// is raised right after the PanelChanged of the same reply; for a selection edit, from SBSET.
    /// </summary>
    internal static event Action<Document, string, string>? EditRefused;

    // The field of the control sent to the core and not yet answered into HandleReply (a refused control is told to the
    // palette with its field).
    private static string? controlSent;

    /// <summary>
    /// The reason a reply refused the edit it answers: the first Error line when the drawing did not change, else the
    /// reply's error text; null when the edit went through. Follow notices also use Error lines, so an edit that
    /// committed a change is not a refusal.
    /// </summary>
    internal static string? RefusalReason(SessionReply reply)
    {
        if (reply.Commit is not null)
        {
            return null;
        }
        foreach ((string kind, string line) in reply.Lines)
        {
            if (kind == "Error")
            {
                return Plain(line);
            }
        }
        return reply.Error is string error ? Plain(error) : null;
    }

    internal static void RaiseEditRefused(Document doc, string field, string reason)
    {
        Trace.Note($"ToolHost.EditRefused field={field} reason={reason}");
        EditRefused?.Invoke(doc, field, reason);
    }

    // A history line without the glyph the command line prints in front of it.
    private static string Plain(string line)
    {
        return line.StartsWith("\u24d8 ", StringComparison.Ordinal)
            || line.StartsWith("\u2715 ", StringComparison.Ordinal) ? line.Substring(2) : line;
    }

    internal static void QueueSelectionEdit(Document doc, IReadOnlyList<ObjectId> ids, string field, string value)
    {
        bool queued = selectionEdit is not null;
        selectionEdit = (doc, new List<ObjectId>(ids).ToArray(), field, value);
        paletteLaunch = true;
        Trace.Note($"ToolHost.QueueSelectionEdit field={field} value={value} ids={ids.Count} alreadyQueued={queued} running={IsRunning}");
        if (!queued)
        {
            try
            {
                doc.SendStringToExecute("_.SBSET\n", false, false, false);
                Trace.Note("ToolHost.QueueSelectionEdit sent _.SBSET");
            }
            catch (System.Exception)
            {
                selectionEdit = null;
                paletteLaunch = false;
                throw;
            }
        }
    }

    internal static (Document Document, IReadOnlyList<ObjectId> Ids, string Field, string Value)?
        TakeSelectionEdit(Document? doc)
    {
        var edit = selectionEdit;
        selectionEdit = null;
        paletteLaunch = false;
        Trace.Note($"ToolHost.TakeSelectionEdit pending={edit is not null} field={edit?.Field} value={edit?.Value}");
        return edit is { } pending && ReferenceEquals(pending.Document, doc) ? pending : null;
    }

    internal static void QueueControl(Document doc, string field, string value)
    {
        if (!ReferenceEquals(running, doc))
        {
            return;
        }
        controls.Enqueue((field, value));
        Trace.Note($"ToolHost.QueueControl field={field} value={value}");
        doc.SendStringToExecute(ControlMarker + "\n", false, false, false);
        markersInFlight++;
    }

    private static void MarkerSeen()
    {
        if (markersInFlight > 0)
        {
            markersInFlight--;
        }
    }

    private static bool RestartForDockedPanel(Document doc, string command, ref IReadOnlyList<ObjectId> pickFirst)
    {
        if (restarting == command)
        {
            // The second start: the objects selected before the first one are this command's, the pick-first set went
            // with the command that ended.
            restarting = null;
            if (pickFirst.Count == 0 && restartPick is not null)
            {
                pickFirst = restartPick;
            }
            restartPick = null;
            return false;
        }
        restarting = null;
        restartPick = null;
        bool shown;
        try
        {
            shown = DockedPanelShown?.Invoke() == true;
        }
        catch (System.Exception)
        {
            // The palette must never keep a tool from starting.
            return false;
        }
        if (!shown)
        {
            return false;
        }
        restarting = command;
        restartPick = pickFirst;
        doc.SendStringToExecute(command + " ", true, false, false);
        return true;
    }

    internal static void Run(Document doc, string command, IReadOnlyList<ObjectId> pickFirst)
    {
        using var trace = Trace.Measure("ToolHost.Run");
        Editor ed = doc.Editor;
        if (running is not null)
        {
            Messages.Error(ed, "Another tool is waiting · finish or cancel it first",
                $"{command}: finish the structural tool waiting in {Path.GetFileName(running.Name)} first.");
            return;
        }
        if (!doc.Database.TileMode
            && Convert.ToInt32(Autodesk.AutoCAD.ApplicationServices.Core.Application.GetSystemVariable("CVPORT")) == 1)
        {
            Messages.Error(ed, "Draws in model space only · switch to the Model tab or a layout viewport",
                $"{command} draws in model space.");
            return;
        }
        if (RestartForDockedPanel(doc, command, ref pickFirst))
        {
            return;
        }
        running = doc;
        firstPanel = true;
        // Taken only now, after any restart for the palette above, which would have lost them.
        presets.Clear();
        foreach (string preset in PresetAnswers.Take(command))
        {
            presets.Enqueue(preset);
        }
        // Markers of an earlier tool reached the bare command line before this command was typed.
        markersInFlight = 0;
        string? workDir = null;
        string? snapshot = null;
        bool begun = false;
        try
        {
            workDir = Path.Combine(Path.GetTempPath(), "StaticalBuilder-" + Guid.NewGuid().ToString("N"));
            var bridge = new DrawingBridge(doc);
            try
            {
                Directory.CreateDirectory(workDir);
                using var snapshotTrace = Trace.Measure("ToolHost.Run.Snapshot");
                snapshot = DrawingCopy.Acquire(doc);
            }
            catch (System.Exception error)
            {
                Messages.Error(ed, "Could not copy the drawing for the core · try again", $"{command}: {error.Message}");
                return;
            }
            bool isConvert = CommandCatalog.IsConvert(command);
            IReadOnlyList<ObjectId> convertPick = isConvert ? pickFirst : Array.Empty<ObjectId>();
            IReadOnlyList<string> selection = isConvert ? Array.Empty<string>() : Handles(bridge, pickFirst);
            if (!StructureCommands.TryCore(ed, command, () =>
                {
                    using var beginTrace = Trace.Measure("ToolHost.Run.Begin");
                    return NativeCore.Begin(snapshot, CommandCatalog.EngineName(command), selection, workDir);
                },
                out SessionReply? reply))
            {
                return;
            }
            begun = true;
            var prompts = new HashSet<string>();
            bool useGetPoint = false;
            bool finishSelection = false;
            bool cancelAfterReply = false;
            bool replyHandled = false;
            bool enteredConvert = false;
            while (true)
            {
                if (!replyHandled)
                {
                    if (!HandleReply(doc, reply, bridge, command, workDir, prompts))
                    {
                        return;
                    }
                }
                replyHandled = false;
                // In pick-first mode the engine consumes the entire column list in
                // one commit but its next step still asks to confirm the empty list.
                // Only end the completed batch, after Apply has succeeded. Interactive
                // selection and changes of dimensions before placement stay available.
                if (command == "SBFOOTING" && pickFirst.Count != 0 && reply.Commit is not null)
                {
                    return;
                }
                if (reply.Command is not ToolStep step || cancelAfterReply)
                {
                    return;
                }
                // Direct Convert ribbon commands exit cleanly once the Convert selection finishes
                // (whether objects were committed or skipped), instead of dropping into manual placement.
                if (isConvert && enteredConvert && !Accepts(step, "selection"))
                {
                    return;
                }
                Func<SessionReply>? input;
                if (finishSelection && Accepts(step, "selection"))
                {
                    // GetSelection (or pick-first convert) already supplied the entities; confirm the batch.
                    finishSelection = false;
                    input = () => NativeCore.Input("enter");
                }
                else if (Accepts(step, "selection"))
                {
                    if (isConvert)
                    {
                        enteredConvert = true;
                    }
                    if (convertPick.Count > 0)
                    {
                        IReadOnlyList<string> handles = Handles(bridge, convertPick);
                        convertPick = Array.Empty<ObjectId>();
                        finishSelection = true;
                        input = () => NativeCore.Input(handles);
                    }
                    else
                    {
                        input = ReadSelection(doc, step, bridge, command, workDir, prompts,
                            out finishSelection, out cancelAfterReply, out replyHandled);
                    }
                }
                else
                {
                    input = ReadInput(ed, step, bridge, ref useGetPoint, out finishSelection, out cancelAfterReply);
                }
                if (input is null || !StructureCommands.TryCore(ed, command, input, out SessionReply? next))
                {
                    return;
                }
                reply = next;
            }
        }
        finally
        {
            try
            {
                if (begun)
                {
                    StructureCommands.TryCore(ed, command, NativeCore.End, out string? _);
                }
            }
            finally
            {
                running = null;
                presets.Clear();
                controls.Clear();
                controlSent = null;
                firstPanel = false;
                PromptButtons.Clear(doc);
                PanelChanged?.Invoke(doc, null, false, false);
                DrawingCopy.ReleaseAndClean(snapshot);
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
    }

    private static bool HandleReply(Document doc, SessionReply reply, DrawingBridge bridge,
        string command, string workDir, HashSet<string> prompts)
    {
        string? edited = controlSent;
        controlSent = null;
        try
        {
            Print(doc.Editor, reply, prompts);
            if (reply.Commit is Commit commit && !bridge.Apply(commit, command, workDir))
            {
                return false;
            }
            if (reply.Error is string error)
            {
                bool printed = false;
                foreach ((string kind, string line) in reply.Lines)
                {
                    if (kind == "Error" && line.IndexOf(error, StringComparison.Ordinal) >= 0)
                    {
                        printed = true;
                        break;
                    }
                }
                if (!printed)
                {
                    Messages.Error(doc.Editor, error);
                }
            }
            return true;
        }
        finally
        {
            // The palette pops up once per tool, at the first reply that carries a panel: a tool with no panel
            // (OPENING, COLGROUP) no longer opens an empty one. The flag is cleared at the end of the tool too.
            bool show = firstPanel && reply.Panel is not null;
            if (reply.Panel is not null)
            {
                firstPanel = false;
            }
            // The choices of the step that now waits become buttons, before the panel update so a tool without a
            // panel keeps the palette up for them.
            if (reply.Command is ToolStep waiting)
            {
                PublishStep(doc, reply.Panel, waiting);
            }
            else
            {
                PromptButtons.Clear(doc);
            }
            PanelChanged?.Invoke(doc, reply.Panel,
                reply.Command is ToolStep step && !Accepts(step, "selection"), show);
            // A refused edit is told to the palette after its panel update, which would clear it otherwise.
            if (edited is not null && RefusalReason(reply) is string reason)
            {
                RaiseEditRefused(doc, edited, reason);
            }
        }
    }

    private static Func<SessionReply>? ReadSelection(Document doc, ToolStep step, DrawingBridge bridge,
        string command, string workDir, HashSet<string> prompts, out bool selected, out bool cancelled,
        out bool replyHandled)
    {
        controls.Clear();
        Editor ed = doc.Editor;
        selected = false;
        cancelled = false;
        replyHandled = false;
        var options = new PromptSelectionOptions { MessageForAdding = "\n" + step.Prompt };
        AddKeywords(options.Keywords, step);
        SessionReply? current = null;
        bool failed = false;
        var stop = new Autodesk.AutoCAD.Runtime.Exception(Autodesk.AutoCAD.Runtime.ErrorStatus.UserBreak);
        void KeywordInput(object? sender, SelectionTextInputEventArgs args)
        {
            Func<SessionReply>? input = TextInput("token", args.Input);
            if (input is null)
            {
                return;
            }
            if (!StructureCommands.TryCore(ed, command, input,
                out SessionReply? next))
            {
                failed = true;
                throw stop;
            }
            current = next;
            if (!HandleReply(doc, next, bridge, command, workDir, prompts))
            {
                failed = true;
                throw stop;
            }
            if (next.Command is not ToolStep waiting || !Accepts(waiting, "selection"))
            {
                throw stop;
            }
        }
        options.KeywordInput += KeywordInput;
        PromptSelectionResult? result = null;
        try
        {
            // The footing tool founds columns only: a pick on a column over a slab (its area, its boundary line through the
            // column) must find the column, so its pick takes column blocks alone (trial F5, 2026-11-17).
            result = command is "SBFOOTING" or "SBSTRIP"
                ? ed.GetSelection(options, new SelectionFilter(new[]
                {
                    new TypedValue((int)DxfCode.Start, "INSERT"),
                    new TypedValue((int)DxfCode.LayerName, "STR COL")
                }))
                : ed.GetSelection(options);
        }
        catch (Autodesk.AutoCAD.Runtime.Exception error) when (ReferenceEquals(error, stop))
        {
            // Leave this pick without sending a cancel to the core's new step.
        }
        finally
        {
            options.KeywordInput -= KeywordInput;
        }
        if (failed)
        {
            return null;
        }
        if (current is not null && (current.Command is not ToolStep currentStep || !Accepts(currentStep, "selection")))
        {
            replyHandled = true;
            SessionReply reply = current;
            return () => reply;
        }
        if (result is not null && result.Status == PromptStatus.OK && result.Value is not null)
        {
            IReadOnlyList<string> handles = Handles(bridge, result.Value.GetObjectIds());
            selected = true;
            return () => NativeCore.Input(handles);
        }
        if (result is not null && (result.Status == PromptStatus.None || result.Status == PromptStatus.Error))
        {
            return () => NativeCore.Input("enter");
        }
        cancelled = true;
        return () => NativeCore.Input("cancel");
    }

    private static Func<SessionReply> ReadInput(Editor ed, ToolStep step, DrawingBridge bridge,
        ref bool useGetPoint, out bool selected, out bool cancelled)
    {
        selected = false;
        cancelled = false;
        string message = "\n" + step.Prompt;
        bool pointDiscarded = false;
        while (true)
        {
            if (Accepts(step, "point"))
            {
                // A ribbon item's keyword answer (Strap Beam gives Kind, then Strap) goes first when this point prompt
                // offers that keyword; the keyword's own question then takes the next answer (trial G1, 2026-11-17: the
                // preset was never taken at the Beam tool's point prompt, so the strap beam came out dropped).
                if (presets.Count > 0 && OffersKeyword(step, presets.Peek()))
                {
                    string preset = presets.Dequeue();
                    ed.WriteMessage("\n{0}", step.Prompt + " " + preset);
                    Func<SessionReply>? presetInput = TextInput("token", preset);
                    if (presetInput is not null)
                    {
                        return presetInput;
                    }
                }
                PromptResult result = ReadPoint(ed, step, ref useGetPoint, out Point3d point, out string? typed,
                    out bool controlQueued);
                if (result.Status == PromptStatus.OK)
                {
                    if (controlQueued)
                    {
                        // A point with a control queued: the control's marker is still on its way. Discard the
                        // point and ask again, so the marker arrives at this prompt and the control applies.
                        if (!pointDiscarded)
                        {
                            pointDiscarded = true;
                            continue;
                        }
                        // A second point and still no marker: apply the control now and keep this point out.
                        // The marker stays counted in flight, so it is swallowed when it arrives.
                        Func<SessionReply>? queued = DequeueControl();
                        if (queued is null)
                        {
                            continue;
                        }
                        return queued;
                    }
                    return () => NativeCore.Input(point.X, point.Y, point.Z);
                }
                if (result.Status == PromptStatus.Keyword || result.Status == PromptStatus.Other)
                {
                    // The palette types its marker without an echo, so the jig may not read it back.
                    if (string.IsNullOrEmpty(typed) && controls.Count > 0)
                    {
                        typed = ControlMarker;
                    }
                    if (string.IsNullOrEmpty(typed) && markersInFlight > 0)
                    {
                        // Its control was applied already: a stray marker, nothing to say or change.
                        MarkerSeen();
                        continue;
                    }
                    if (string.IsNullOrEmpty(typed))
                    {
                        // GetPoint returns typed text reliably: it takes over for the rest of this tool.
                        Messages.Error(ed, "The typed input could not be read here · type it again");
                        useGetPoint = true;
                        continue;
                    }
                    Func<SessionReply>? input = TextInput("token", typed);
                    if (input is null)
                    {
                        continue;
                    }
                    return input;
                }
                if (result.Status == PromptStatus.None)
                {
                    return () => NativeCore.Input("enter");
                }
            }
            else if (Accepts(step, "token") || Accepts(step, "text"))
            {
                bool text = Accepts(step, "text");
                if (presets.Count > 0)
                {
                    // The ribbon item already named the answer: it is echoed like a typed one and sent.
                    string preset = presets.Dequeue();
                    ed.WriteMessage("\n{0}", step.Prompt + " " + preset);
                    Func<SessionReply>? presetInput = TextInput(text ? "text" : "token", preset);
                    if (presetInput is not null)
                    {
                        return presetInput;
                    }
                }
                var options = new PromptKeywordOptions(message)
                {
                    AllowNone = true,
                    AllowArbitraryInput = true,
                    AppendKeywordsToMessage = false
                };
                AddKeywords(options.Keywords, step);
                // GetKeywords needs at least one keyword; typed text that is not one comes back as Other.
                PromptResult result = options.Keywords.Count > 0
                    ? ed.GetKeywords(options)
                    : ed.GetString(new PromptStringOptions(message) { AllowSpaces = text });
                if ((result.Status == PromptStatus.OK || result.Status == PromptStatus.Keyword
                        || result.Status == PromptStatus.Other)
                    && !string.IsNullOrEmpty(result.StringResult))
                {
                    Func<SessionReply>? input = TextInput(text ? "text" : "token", result.StringResult);
                    if (input is null)
                    {
                        continue;
                    }
                    return input;
                }
                if (result.Status == PromptStatus.OK || result.Status == PromptStatus.None)
                {
                    return () => NativeCore.Input("enter");
                }
            }
            else
            {
                PromptResult result = ed.GetString(new PromptStringOptions(message));
                if ((result.Status == PromptStatus.OK || result.Status == PromptStatus.Keyword
                        || result.Status == PromptStatus.Other)
                    && string.Equals(result.StringResult, ControlMarker, StringComparison.OrdinalIgnoreCase))
                {
                    Func<SessionReply>? input = TextInput("token", result.StringResult);
                    if (input is null)
                    {
                        continue;
                    }
                    return input;
                }
                if (result.Status == PromptStatus.OK || result.Status == PromptStatus.None)
                {
                    return () => NativeCore.Input("enter");
                }
            }
            cancelled = true;
            return () => NativeCore.Input("cancel");
        }
    }

    private static Func<SessionReply>? TextInput(string kind, string text)
    {
        if (!string.Equals(text, ControlMarker, StringComparison.OrdinalIgnoreCase))
        {
            return () => NativeCore.Input(kind, text);
        }
        MarkerSeen();
        return DequeueControl();
    }

    private static Func<SessionReply>? DequeueControl()
    {
        if (controls.Count == 0)
        {
            return null;
        }
        (string field, string value) = controls.Dequeue();
        return () =>
        {
            controlSent = field;
            return NativeCore.Control(field, value);
        };
    }

    private static PromptResult ReadPoint(Editor ed, ToolStep step, ref bool useGetPoint, out Point3d point,
        out string? typed, out bool controlQueued)
    {
        if (!useGetPoint)
        {
            var jig = new PreviewJig(step);
            try
            {
                PromptResult result = ed.Drag(jig);
                point = jig.Point;
                typed = jig.Typed ?? (string.IsNullOrEmpty(result.StringResult) ? null : result.StringResult);
                PromptResult pointResult = jig.Response is PromptPointResult response ? response : result;
                controlQueued = pointResult.Status == PromptStatus.OK && controls.Count > 0;
                return pointResult;
            }
            catch (System.Exception)
            {
                useGetPoint = true;
            }
        }
        var options = new PromptPointOptions("\n" + step.Prompt)
        {
            AllowNone = Accepts(step, "enter"),
            AllowArbitraryInput = true,
            AppendKeywordsToMessage = false
        };
        if (step.Base is Point3d basePoint)
        {
            // PromptPointOptions.BasePoint expects the current UCS; the core supplies WCS.
            options.BasePoint = basePoint.TransformBy(ed.CurrentUserCoordinateSystem.Inverse());
            options.UseBasePoint = true;
        }
        AddKeywords(options.Keywords, step);
        PromptPointResult answer = ed.GetPoint(options);
        point = answer.Status == PromptStatus.OK
            ? answer.Value.TransformBy(ed.CurrentUserCoordinateSystem)
            : default;
        typed = answer.StringResult;
        controlQueued = answer.Status == PromptStatus.OK && controls.Count > 0;
        return answer;
    }

    private static IReadOnlyList<string> Handles(DrawingBridge bridge, IReadOnlyList<ObjectId> ids)
    {
        var handles = new List<string>();
        foreach (ObjectId id in ids)
        {
            handles.Add(bridge.HandleFor(id));
        }
        return handles;
    }

    private static bool Accepts(ToolStep step, string kind)
    {
        foreach (string accepts in step.Accepts)
        {
            if (accepts == kind)
            {
                return true;
            }
        }
        return false;
    }

    /// <summary>
    /// Tells the palette the choices of a step: every option with a keyword is a button, except one that edits a value
    /// the tool's panel shows as a field (Width, Depth, State ...) while the panel takes input: the field is the way
    /// there. An option with no keyword is Enter and stays a button; with none, an Enter-accepting step gets Done.
    /// </summary>
    private static void PublishStep(Document doc, ToolPanel? panel, ToolStep step)
    {
        bool fieldsOpen = panel is not null && !Accepts(step, "selection");
        var buttons = new List<(string Label, string Keyword)>();
        foreach ((string label, string keyword) in step.Options)
        {
            if (fieldsOpen && HasField(panel!, label))
            {
                continue;
            }
            buttons.Add((label, keyword));
        }
        bool finish = Accepts(step, "enter") && !buttons.Exists(button => button.Keyword.Length == 0);
        Trace.Note($"ToolHost.PublishStep step={step.Name} options={step.Options.Count} buttons={buttons.Count} finish={finish}");
        PromptButtons.Publish(doc, "Choices", buttons, finish);
    }

    private static bool HasField(ToolPanel panel, string label)
    {
        foreach (PanelControl control in panel.Controls)
        {
            if (string.Equals(control.Field, label, StringComparison.OrdinalIgnoreCase)
                || string.Equals(control.Label, label, StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }
        return false;
    }

    private static bool OffersKeyword(ToolStep step, string word)
    {
        foreach ((string label, string keyword) in step.Options)
        {
            if (string.Equals(word, keyword, StringComparison.OrdinalIgnoreCase)
                || string.Equals(word, label, StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }
        return false;
    }

    private static void AddKeywords(KeywordCollection keywords, ToolStep step)
    {
        foreach ((string label, string keyword) in step.Options)
        {
            if (keyword.Length == 0)
            {
                continue;
            }
            try
            {
                keywords.Add(keyword, keyword, label);
            }
            catch (System.Exception)
            {
                // Arbitrary input still lets the core recognise this option.
            }
        }
    }

    internal static void Print(Editor ed, SessionReply reply, HashSet<string> prompts)
    {
        if (reply.Command is ToolStep step)
        {
            prompts.Add(step.Prompt);
        }
        foreach ((string kind, string line) in reply.Lines)
        {
            // The core's markers (U+24D8 for a note, U+2715 for a refusal) are its severity: it goes on as the prefix.
            bool refusal = kind == "Error" || line.StartsWith("\u2715 ", StringComparison.Ordinal);
            string text = line.StartsWith("\u24d8 ", StringComparison.Ordinal)
                || line.StartsWith("\u2715 ", StringComparison.Ordinal) ? line.Substring(2) : line;
            if (kind == "Info" && (prompts.Contains(text) || text == "*Cancel*"))
            {
                continue;
            }
            if (refusal)
            {
                Messages.Error(ed, text);
            }
            else
            {
                Messages.Lines(ed, new[] { text });
            }
        }
    }

    private sealed class PreviewJig : DrawJig
    {
        private static readonly Tolerance PointTolerance = new(1e-9, 1e-9);
        private readonly ToolStep step;
        private bool hasPoint;
        private Point3d previewPoint;
        private Point3d[][]? cachedPolylines;

        internal Point3d Point { get; private set; }
        internal PromptPointResult? Response { get; private set; }
        internal string? Typed { get; private set; }

        internal PreviewJig(ToolStep step)
        {
            this.step = step;
        }

        protected override SamplerStatus Sampler(JigPrompts prompts)
        {
            var options = new JigPromptPointOptions("\n" + step.Prompt)
            {
                AppendKeywordsToMessage = false,
                UserInputControls = UserInputControls.Accept3dCoordinates
                    | UserInputControls.AcceptOtherInputString | UserInputControls.GovernedByOrthoMode
            };
            if (step.Base is Point3d basePoint)
            {
                // JigPromptPointOptions.BasePoint expects WCS, as supplied by the core.
                options.BasePoint = basePoint;
                options.UseBasePoint = true;
            }
            if (Accepts(step, "enter"))
            {
                options.UserInputControls |= UserInputControls.NullResponseAccepted;
            }
            AddKeywords(options.Keywords, step);
            PromptPointResult result = prompts.AcquirePoint(options);
            if (result.Status != PromptStatus.OK)
            {
                Response = result;
                if (result.Status == PromptStatus.Keyword || result.Status == PromptStatus.Other)
                {
                    // In a jig, typed text that is not a keyword (a section such as 40x80, or the palette's
                    // marker) comes back with an empty string (acedGetInput is empty too); the command
                    // line echo in LASTPROMPT still holds it after the prompt.
                    Typed = string.IsNullOrEmpty(result.StringResult) ? LastInput(step.Prompt) : result.StringResult;
                }
                return SamplerStatus.Cancel;
            }
            if (hasPoint && result.Value.IsEqualTo(Point, PointTolerance))
            {
                return SamplerStatus.NoChange;
            }
            Point = result.Value;
            hasPoint = true;
            return SamplerStatus.OK;
        }

        // LASTPROMPT is the last command line, input included: "<prompt> 40x80". Only the prompt's last
        // line is echoed there; anything else in LASTPROMPT is not this prompt's answer.
        private static string? LastInput(string prompt)
        {
            try
            {
                string asked = string.Empty;
                string[] lines = prompt.Split('\n');
                for (int i = lines.Length - 1; i >= 0 && asked.Length == 0; i--)
                {
                    asked = lines[i].Trim();
                }
                if (Autodesk.AutoCAD.ApplicationServices.Core.Application.GetSystemVariable("LASTPROMPT")
                        is not string last || asked.Length == 0)
                {
                    return null;
                }
                string line = last.TrimStart();
                if (!line.StartsWith(asked, StringComparison.Ordinal))
                {
                    return null;
                }
                string text = line.Substring(asked.Length).Trim();
                return text.Length == 0 ? null : text;
            }
            catch (System.Exception)
            {
                return null;
            }
        }

        protected override bool WorldDraw(WorldDraw draw)
        {
            try
            {
                if (cachedPolylines is null || !previewPoint.IsEqualTo(Point, PointTolerance))
                {
                    IReadOnlyList<double[][]> raw = NativeCore.Preview(Point.X, Point.Y, Point.Z);
                    var converted = new Point3d[raw.Count][];
                    for (int p = 0; p < raw.Count; p++)
                    {
                        double[][] polyline = raw[p];
                        var points = new Point3d[polyline.Length];
                        for (int i = 0; i < polyline.Length; i++)
                        {
                            points[i] = new Point3d(polyline[i][0], polyline[i][1], polyline[i][2]);
                        }
                        converted[p] = points;
                    }
                    cachedPolylines = converted;
                    previewPoint = Point;
                }
                foreach (Point3d[] points in cachedPolylines)
                {
                    using var collection = new Point3dCollection(points);
                    draw.Geometry.Polyline(collection, Vector3d.ZAxis, IntPtr.Zero);
                }
            }
            catch (System.Exception)
            {
                // Preview failures do not end the drawing command.
            }
            return true;
        }
    }
}

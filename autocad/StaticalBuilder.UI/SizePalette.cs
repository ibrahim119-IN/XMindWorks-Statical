using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Media;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Windows;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;
using Visibility = System.Windows.Visibility;

namespace StaticalBuilder.UI;

internal sealed class SizePalette : IDisposable
{
    private const string Varies = PaletteTheme.Varies;
    // The field list while the controls are disabled (a tool waiting for a pick in the drawing).
    private const double DisabledOpacity = 0.55;
    // Widest label column; a longer label is cut with an ellipsis and shows its full text as a tooltip.
    private const double LabelMaxWidth = 120;
    // The line for a selection edit typed while a command runs; the command line gets the same words.
    private const string RefusalText = "Finish the running command first - nothing was changed";
    private readonly Action<System.Exception> report;
    // The content root: the part that exists while there is a panel (controls) and the empty state beside it. The empty
    // state cannot sit inside controls: controls is disabled when there is nothing to edit, and its buttons must still work.
    private readonly StackPanel page = new();
    // Header, rows and footer. Its IsEnabled is the one enable rule of every row.
    private readonly StackPanel controls = new() { IsEnabled = false };
    private readonly StackPanel fields = new();
    private readonly PaletteHeader header = new();
    private readonly PaletteFooter footer = new();
    private readonly PaletteEmpty empty;
    // The keyword choices of the prompt that waits (buttons above the fields), and the document that asked them.
    private readonly PalettePrompt prompt;
    private Document? promptDocument;
    private bool promptActive;
    // One label per group (shown when the panel has Rib or Style rows) and the hairline that stands in for them. Built
    // once, moved in and out of the field list like the rows.
    private readonly Border[] groupLabels =
    {
        PaletteGroups.Label("Geometry"), PaletteGroups.Label("Options"), PaletteGroups.Label("Ribs"),
        PaletteGroups.Label("Style")
    };
    private readonly Border groupRule = PaletteGroups.Rule();
    // Scratch lists of Refresh (rows by group, then the flat plan of what the field list shows), reused each time.
    private readonly List<Row>[] groups = { new(), new(), new(), new() };
    private readonly List<UIElement> plan = new();
    private readonly Dictionary<(string Field, string Kind, string? Choices), Row> rows = new();
    private PaletteSet? palette;
    private Document? document;
    private ToolPanel? panel;
    private bool takesTypedInput;
    private bool updating;
    private bool selectionMode;
    private bool closedByHim;
    /// <summary>
    /// The engineer opened the palette himself (SBPROPERTIES or the Properties button): it stays up, in its empty state
    /// when there is no panel, until he closes it with X. Cleared by that close.
    /// </summary>
    private bool userOpened;
    // The footer line of an edit the palette refused (a selection edit while a command runs). It clears with the next
    // typed character or the next Update; there is no timer.
    private string? refusal;
    private bool changingVisibility;
    /// <summary>
    /// The visibility our own code last asked for. AutoCAD can raise the Hide
    /// StateChanged event late (seconds after our SetVisible(false) returned, when
    /// changingVisibility is already false); that event is not the user closing the
    /// palette. Only a Hide while we wanted it shown counts as his close.
    /// </summary>
    private bool wantVisible;
    /// <summary>
    /// A Hide that AutoCAD raised and we did not ask for, not yet judged. Docking and undocking re-parent the palette:
    /// AutoCAD raises Hide and, a moment later, Show for it. Only a Hide that no Show follows is his close with X, so
    /// the judgement waits for the next Update (<see cref="JudgeHide"/>), by when the palette is shown again or not.
    /// </summary>
    private bool hideSeen;
    private bool stateChecked;
    private ObjectId[] selectionIds = Array.Empty<ObjectId>();
    // What the one selected column, beam or slab is connected to (SD1 step 2), read-only under the fields.
    private readonly PaletteConnections connections;
    private ConnectionLookup? connection;

    internal SizePalette(Action<System.Exception> report)
    {
        this.report = report;
        // A click on another floor's segment of the stack picture selects that column in the drawing.
        connections = new PaletteConnections(handle => Guard(() => SelectColumn(handle)),
            value => Guard(() =>
            {
                if (document is Document doc && selectionMode)
                {
                    Queue(doc, "Projection", value, true, selectionIds);
                }
            }));
        page.Background = PaletteTheme.Surface;
        page.Margin = new Thickness(12, 8, 12, 8);
        System.Windows.Documents.TextElement.SetFontFamily(page, PaletteTheme.Font);
        System.Windows.Documents.TextElement.SetFontSize(page, PaletteTheme.FontSize);
        TextOptions.SetTextFormattingMode(page, TextFormattingMode.Display);
        page.UseLayoutRounding = true;
        page.SnapsToDevicePixels = true;
        // Every row shares one label column, so all the boxes start at the same x and have the same width.
        Grid.SetIsSharedSizeScope(fields, true);
        // The tokens by key and the ComboBox styles, for the DynamicResource references inside the ComboBox template.
        page.Resources.MergedDictionaries.Add(Theme.Resources);
        page.Resources.MergedDictionaries.Add(ComboStyle.Resources);
        // The four buttons of the empty state start the tools like the ribbon does, then hand the keyboard to the
        // drawing, where the tool asks its first question.
        empty = new PaletteEmpty(command => Guard(() =>
        {
            StructureRibbon.Run(command, report);
            Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
        }));
        // A click on a choice types its keyword at the prompt, then hands the keyboard back to the drawing.
        prompt = new PalettePrompt(
            keyword => Guard(() =>
            {
                if (promptDocument is Document asked)
                {
                    PromptButtons.Click(asked, keyword);
                    Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
                }
            }),
            () => Guard(() =>
            {
                if (promptDocument is Document asked)
                {
                    PromptButtons.Cancel(asked);
                    Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
                }
            }));
        controls.Children.Add(header.View);
        controls.Children.Add(fields);
        controls.Children.Add(connections.View);
        controls.Children.Add(footer.View);
        page.Children.Add(prompt.View);
        page.Children.Add(controls);
        page.Children.Add(empty.View);
        RefreshTheme();
    }

    internal void Update(Document doc, ToolPanel? next, bool typedInput, bool selection, ObjectId[] ids, bool show)
    {
        bool firstSelection = selection && next is not null && panel is null;
        JudgeHide();
        Trace.Note($"SizePalette.Update panel={(next is null ? "null" : next.Kind)} selection={selection} show={show} first={firstSelection} ids={ids.Length} closedByHim={closedByHim} want={wantVisible} visible={palette?.Visible}");
        if (show)
        {
            if (closedByHim)
            {
                Trace.Note("closedByHim cleared by a show request");
            }
            closedByHim = false;
        }
        // A refusal belongs to the moment it was made: any new state of the palette replaces it.
        refusal = null;
        foreach (Row row in rows.Values)
        {
            row.Reason = null;
        }
        document = next is null ? null : doc;
        panel = next;
        takesTypedInput = typedInput;
        selectionMode = selection;
        selectionIds = ids;
        // Only one column, beam or slab read from the drawing's selection has connections to show; a tool's panel,
        // several objects, a wall or an opening have none. The cache reads the drawing only when it has changed.
        connection = selection && next is { Kind: "Column" or "Beam" or "Slab" or "Footing" } && ids.Length == 1
            && !ToolHost.IsRunning
            ? ConnectionCache.Lookup(doc, ids[0])
            : null;
        Refresh(show || firstSelection);
    }

    /// <summary>
    /// The engineer asked for the palette (SBPROPERTIES, the Properties button): it is shown now and stays up until he
    /// closes it, even with nothing to edit. The caller refreshes the panel with a show request right after, which
    /// reads the selection and the running tool.
    /// </summary>
    internal void Reopen()
    {
        Trace.Note($"SizePalette.Reopen closedByHim={closedByHim} userOpened={userOpened} visible={palette?.Visible}");
        userOpened = true;
        closedByHim = false;
    }

    internal bool ExplicitlyOpen => userOpened && !closedByHim;

    /// <summary>
    /// True while the palette is hidden by our own doing (no panel, a tool that ended), not closed by him: the next
    /// structural selection brings it back, so UiApplication watches the implied selection for one that raised no event.
    /// </summary>
    internal bool WaitsForSelection
    {
        get
        {
            JudgeHide();
            return palette is not null && !wantVisible && !closedByHim && !userOpened;
        }
    }

    /// <summary>
    /// Decides a Hide AutoCAD raised on its own: the palette is still not shown, so he closed it with X; it is shown
    /// again, so it was a dock or undock moving it.
    /// </summary>
    private void JudgeHide()
    {
        if (!hideSeen)
        {
            return;
        }
        hideSeen = false;
        if (palette is not null && !palette.Visible)
        {
            closedByHim = true;
            // He closed it: a palette he had opened himself goes back to being shown by the tools and selections.
            userOpened = false;
            Trace.Note("closedByHim set (Hide not ours, still hidden)");
        }
        else
        {
            Trace.Note("Hide not ours ignored (shown again: a dock or undock)");
        }
    }

    /// <summary>
    /// The keyword choices of the prompt that waits (null: it is over). A running tool whose palette was hidden by our
    /// own doing (a tool with no panel) gets it back; a C# command's prompt only fills a palette that is up already,
    /// because showing a docked palette inside a running command cancels its next prompt (the command asks for the
    /// palette before its prompt instead, see ToolHost.RestartForPalette).
    /// </summary>
    internal void ShowPrompt(Document doc, string title, IReadOnlyList<(string Label, string Keyword)>? options,
        bool canFinish)
    {
        bool was = promptActive;
        promptActive = options is not null;
        promptDocument = promptActive ? doc : null;
        prompt.Show(title, options, canFinish);
        Trace.Note($"SizePalette.ShowPrompt title={title} buttons={(options is null ? "none" : options.Count.ToString())} finish={canFinish} was={was} visible={palette?.Visible}");
        if (promptActive && ToolHost.IsRunning && !closedByHim && palette is not null && !palette.Visible)
        {
            SetVisible(true);
        }
        if (was != promptActive)
        {
            Refresh(false);
        }
    }

    internal static ToolPanel? ReadSelectionPanel(Document doc, out ObjectId[] ids)
    {
        ids = Array.Empty<ObjectId>();
        PromptSelectionResult selection = doc.Editor.SelectImplied();
        if (selection.Status != PromptStatus.OK || selection.Value is null || selection.Value.Count == 0)
        {
            return null;
        }
        using Transaction tr = doc.Database.TransactionManager.StartOpenCloseTransaction();
        var objects = new List<Entity>();
        ids = selection.Value.GetObjectIds();
        foreach (ObjectId id in ids)
        {
            if (tr.GetObject(id, OpenMode.ForRead) is not Entity entity)
            {
                return null;
            }
            using ResultBuffer? data = entity.GetXDataForApplication("TYREX_STRUCT");
            if (data is null)
            {
                return null;
            }
            objects.Add(entity);
        }
        var reply = NativeCore.ReadStructProperties(SelectionRequest(objects, null));
        if (reply.Status == "needs")
        {
            var parents = new List<Entity>();
            foreach (string handle in reply.Parents)
            {
                try
                {
                    if (!doc.Database.TryGetObjectId(new Handle(Convert.ToInt64(handle, 16)), out ObjectId id)
                        || id.IsNull || id.IsErased || id.IsEffectivelyErased
                        || tr.GetObject(id, OpenMode.ForRead) is not Entity entity)
                    {
                        return null;
                    }
                    parents.Add(entity);
                }
                catch (System.Exception)
                {
                    return null;
                }
            }
            reply = NativeCore.ReadStructProperties(SelectionRequest(objects, parents));
        }
        if (reply.Status == "failed")
        {
            throw new InvalidOperationException(reply.Error);
        }
        tr.Commit();
        return reply.Status == "completed" ? reply.Panel : null;
    }

    private static string SelectionRequest(IReadOnlyList<Entity> objects, IReadOnlyList<Entity>? parents)
    {
        using var buffer = new MemoryStream();
        using (var writer = new Utf8JsonWriter(buffer))
        {
            writer.WriteStartObject();
            WriteObjects(writer, "objects", objects);
            if (parents is not null)
            {
                WriteObjects(writer, "parents", parents);
            }
            writer.WriteEndObject();
        }
        return Encoding.UTF8.GetString(buffer.ToArray());
    }

    private static void WriteObjects(Utf8JsonWriter writer, string name, IReadOnlyList<Entity> objects)
    {
        writer.WriteStartArray(name);
        foreach (Entity entity in objects)
        {
            writer.WriteStartObject();
            string handle = entity.Handle.ToString();
            writer.WriteString("handle", handle);
            writer.WriteString("layer", entity.Layer);
            using ResultBuffer? data = entity.GetXDataForApplication("TYREX_STRUCT");
            if (data is not null)
            {
                StructImage.WriteXData(writer, data, handle);
            }
            if (entity is BlockReference block)
            {
                writer.WriteNumber("rotation", block.Rotation);
            }
            writer.WriteEndObject();
        }
        writer.WriteEndArray();
    }

    // The colours come from the palette background and COLORTHEME (see PaletteTheme). Only the shared brushes change
    // colour here, so every row repaints in place.
    internal void RefreshTheme()
    {
        PaletteTheme.Apply();
    }

    // What the field list shows, in order. Groups go Geometry, Options, Rib, Style (the core order is kept inside a
    // group, so this is a stable sort). A panel with Rib or Style rows (a slab, or any tool's panel) gets a label over
    // each group; every other panel (a selection's) gets one hairline before Options, so a four-row panel has no
    // section bars.
    private void BuildPlan()
    {
        plan.Clear();
        bool labelled = groups[PaletteGroups.Rib].Count > 0 || groups[PaletteGroups.Style].Count > 0;
        for (int group = 0; group < PaletteGroups.Count; group++)
        {
            List<Row> list = groups[group];
            if (list.Count == 0)
            {
                continue;
            }
            if (labelled)
            {
                plan.Add(groupLabels[group]);
            }
            else if (group == PaletteGroups.Options && groups[PaletteGroups.Geometry].Count > 0)
            {
                plan.Add(groupRule);
            }
            foreach (Row row in list)
            {
                plan.Add(row.View);
            }
        }
    }

    // The second line of the header. The tool name is the kind in lower case; a selection counts its objects (the
    // core sends only the fields they share for a Mixed selection); a tool at a selection step is disabled.
    private string Caption(string kind)
    {
        if (!selectionMode)
        {
            return controls.IsEnabled
                ? $"New {kind.ToLowerInvariant()} settings"
                : "Pick in the drawing, then edit here";
        }
        string count = $"{selectionIds.Length} selected";
        return kind == "Mixed" ? count + ", common fields only" : count;
    }

    private void Refresh(bool show)
    {
        using var trace = Trace.Measure("SizePalette.Refresh");
        updating = true;
        try
        {
            bool currentDocument = document is Document doc
                && ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument);
            if (!currentDocument || panel is not ToolPanel current)
            {
                controls.IsEnabled = false;
                controls.Visibility = Visibility.Collapsed;
                connections.Show(null);
                // A tool with no panel (OPENING, COLGROUP) is still running: say that instead of "nothing selected".
                empty.Show(ToolHost.IsRunning);
                empty.View.Visibility = promptActive ? Visibility.Collapsed : Visibility.Visible;
                // Nothing is shown any more: a typed edit must not wait for the next target.
                foreach (Row row in rows.Values)
                {
                    DropPending(row, true);
                }
            }
            else
            {
                controls.Visibility = Visibility.Visible;
                empty.View.Visibility = Visibility.Collapsed;
                foreach (List<Row> group in groups)
                {
                    group.Clear();
                }
                foreach (PanelControl control in current.Controls)
                {
                    var key = (control.Field, current.Kind,
                        control.Choices is null ? null : JsonSerializer.Serialize(control.Choices));
                    if (!rows.TryGetValue(key, out Row? row))
                    {
                        row = CreateRow(control);
                        rows.Add(key, row);
                    }
                    groups[PaletteGroups.Of(control.Field)].Add(row);
                    row.Input.IsEnabled = selectionMode || takesTypedInput;
                    if (row.Input is TextBox text)
                    {
                        // A pending edit belongs to the target it was typed for; another target drops it.
                        bool stale = row.Pending && (row.Target is null || !IsCurrentTarget(row.Target));
                        if (stale)
                        {
                            DropPending(row, false);
                        }
                        if (stale || (!text.IsKeyboardFocusWithin && !row.Pending))
                        {
                            text.Text = control.Value ?? (selectionMode ? Varies : string.Empty);
                            row.Last = text.Text;
                        }
                    }
                    else if (row.Input is ComboBox choices)
                    {
                        bool varies = selectionMode && control.Value is null;
                        if (varies && !choices.Items.Contains(Varies))
                        {
                            choices.Items.Insert(0, Varies);
                        }
                        else if (!varies && choices.Items.Contains(Varies))
                        {
                            choices.Items.Remove(Varies);
                        }
                        choices.SelectedItem = varies ? Varies : control.Value;
                        row.Last = choices.SelectedItem as string;
                    }
                }
                // The field list in one flat pass: the same index-compare Insert as before, over the plan (group
                // elements and row views), so nothing is rebuilt and a row that is already in place is not touched.
                BuildPlan();
                int index = 0;
                foreach (UIElement element in plan)
                {
                    if (index >= fields.Children.Count || !ReferenceEquals(fields.Children[index], element))
                    {
                        fields.Children.Remove(element);
                        fields.Children.Insert(index, element);
                    }
                    index++;
                }
                while (fields.Children.Count > index)
                {
                    fields.Children.RemoveAt(fields.Children.Count - 1);
                }
                foreach (Row row in rows.Values)
                {
                    if (row.Pending && !fields.Children.Contains(row.View))
                    {
                        DropPending(row, true);
                    }
                }
                controls.IsEnabled = selectionMode || takesTypedInput;
                fields.Opacity = controls.IsEnabled ? 1 : DisabledOpacity;
                header.Show(current.Kind, !selectionMode, Caption(current.Kind));
                connections.Show(selectionMode ? connection : null);
                foreach (Row row in rows.Values)
                {
                    ApplyBoxState(row);
                }
                RefreshHint();
            }
            if (show && !closedByHim)
            {
                Trace.Note($"SizePalette.Refresh decision=show closedByHim={closedByHim}");
                EnsurePalette();
                SetVisible(true);
            }
            else if (panel is null && !userOpened && !Docked && !promptActive)
            {
                Trace.Note($"SizePalette.Refresh decision=hide (no panel) show={show} closedByHim={closedByHim}");
                SetVisible(false);
            }
            else
            {
                Trace.Note($"SizePalette.Refresh decision=keep show={show} closedByHim={closedByHim} userOpened={userOpened} visible={palette?.Visible}");
            }
        }
        finally
        {
            updating = false;
        }
    }

    private void EnsurePalette()
    {
        if (palette is not null)
        {
            return;
        }
        // A fixed identity of its own, so AutoCAD keeps the palette's place and size between sessions.
        palette = new PaletteSet(Brand.Product, new Guid("079B8354-17B3-4933-B4E4-C2C6D93F18D0"))
        {
            Style = PaletteSetStyles.ShowCloseButton,
            KeepFocus = false,
            // Only a minimum: the size and the dock are AutoCAD's, kept per Guid.
            MinimumSize = new System.Drawing.Size(240, 200)
        };
        palette.StateChanged += (_, args) => Guard(() =>
        {
            Trace.Note($"StateChanged new={args.NewState} changing={changingVisibility} want={wantVisible} closedByHim={closedByHim} visible={palette?.Visible}");
            if (args.NewState == StateEventIndex.Hide && !changingVisibility && wantVisible)
            {
                // Not judged here: a dock or undock raises Hide too, then Show (JudgeHide, at the next Update).
                hideSeen = true;
            }
            if (args.NewState == StateEventIndex.Hide)
            {
                wantVisible = false;
            }
            else if (args.NewState == StateEventIndex.Show && !changingVisibility)
            {
                // AutoCAD shows it again (the end of a dock or undock): it is up, so that Hide was not a close.
                hideSeen = false;
                wantVisible = true;
            }
            Trace.Note($"StateChanged done closedByHim={closedByHim} want={wantVisible}");
        });
        var content = new ScrollViewer
        {
            Background = PaletteTheme.Surface,
            Content = page,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto
        };
        content.PreviewKeyDown += (_, args) => Guard(() =>
        {
            if (args.Key != Key.Escape)
            {
                return;
            }
            // Escape in an open dropdown closes the dropdown only (the ComboBox's own handler does it).
            foreach (Row row in rows.Values)
            {
                if (row.Input is ComboBox { IsDropDownOpen: true })
                {
                    return;
                }
            }
            args.Handled = true;
            // This handler runs before the box's own PreviewKeyDown: Escape ends a refusal here.
            ClearAllReasons();
            RefreshHint();
            if (Application.DocumentManager.MdiActiveDocument is Document doc
                && !string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES"))))
            {
                doc.SendStringToExecute("\x03\x03", true, false, false);
            }
            Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
        });
        palette.AddVisual(Brand.Product, content, true);
        // The theme may have changed while the palette was not shown.
        PaletteTheme.Apply();
    }

    /// <summary>
    /// True while the palette sits in a dock. AutoCAD resizes the drawing area when a docked palette is shown or
    /// hidden, and that cancels the prompt of a running tool; a floating palette does not. So a docked palette is
    /// never hidden by our own doing (it shows its empty state), only by his X.
    /// </summary>
    private bool Docked
    {
        get
        {
            try
            {
                return palette is not null && palette.Dock != DockSides.None;
            }
            catch (System.Exception)
            {
                return false;
            }
        }
    }

    /// <summary>
    /// Called when a tool starts, before it asks anything. A palette that is hidden (his X, or the state the last session
    /// ended with) is shown here. True when it came up docked, and then the caller starts the tool again: AutoCAD
    /// cancels the next prompt of the command that showed a docked palette. (A hidden palette reports a dock before it
    /// is shown, so the dock is read after the show.) A floating palette shows without that cancel: false.
    /// </summary>
    internal bool ShowDockedBeforeTool()
    {
        JudgeHide();
        EnsurePalette();
        if (palette is null || palette.Visible)
        {
            Trace.Note($"SizePalette.ShowDockedBeforeTool nothing to show visible={palette?.Visible}");
            return false;
        }
        closedByHim = false;
        SetVisible(true);
        Trace.Note($"SizePalette.ShowDockedBeforeTool shown docked={Docked}");
        return Docked;
    }

    private void SetVisible(bool visible)
    {
        if (palette is null)
        {
            return;
        }
        Trace.Note($"SetVisible value={visible} palette.Visible={palette.Visible} want={wantVisible}");
        wantVisible = visible;
        if (palette.Visible == visible)
        {
            return;
        }
        changingVisibility = true;
        try
        {
            palette.Visible = visible;
        }
        finally
        {
            changingVisibility = false;
            Trace.Note($"SetVisible done palette.Visible={palette.Visible} dock={palette.Dock} size={palette.Size}");
        }
    }

    /// <summary>
    /// AutoCAD keeps the palette's dock, place and size in the profile and gives them back as saved. A saved size of
    /// nothing (a docked pane of width 0, a window of height 0) shows no palette at all, on every start. A hidden palette
    /// reports a default size, so this looks once per session at a shown one, and only while no command runs (moving a
    /// palette cancels the prompt of a running tool): such a palette is floated again at a usable size and place.
    /// </summary>
    internal void RepairUnusableState()
    {
        if (stateChecked || palette is null || !palette.Visible)
        {
            return;
        }
        stateChecked = true;
        try
        {
            System.Drawing.Size size = palette.Size;
            Trace.Note($"SizePalette.RepairUnusableState looks size={size} dock={palette.Dock} visible={palette.Visible}");
            if (size.Width >= UsableSide && size.Height >= UsableSide)
            {
                return;
            }
            Trace.Note($"SizePalette.RepairUnusableState size={size} dock={palette.Dock}: floated again at a usable size");
            palette.Dock = DockSides.None;
            palette.Size = new System.Drawing.Size(320, 520);
            System.Drawing.Rectangle area = System.Windows.Forms.Screen.PrimaryScreen?.WorkingArea
                ?? new System.Drawing.Rectangle(0, 0, 1280, 800);
            palette.Location = new System.Drawing.Point(area.Left + 100, area.Top + 100);
        }
        catch (System.Exception error)
        {
            Trace.Note($"SizePalette.RepairUnusableState failed: {error.Message}");
        }
    }

    // Below this (pixels) a palette side is taken as unusable.
    private const int UsableSide = 100;

    // What a pending edit was typed for: the selection mode or tool, its kind, its objects and its drawing.
    private sealed class Target
    {
        internal readonly Document? Doc;
        internal readonly string Kind;
        internal readonly bool Selection;
        internal readonly ObjectId[] Ids;

        internal Target(Document? doc, string kind, bool selection, ObjectId[] ids)
        {
            Doc = doc;
            Kind = kind;
            Selection = selection;
            Ids = selection ? (ObjectId[])ids.Clone() : Array.Empty<ObjectId>();
        }
    }

    private sealed class Row
    {
        internal readonly Grid View;
        internal readonly Control Input;
        // The box around the input. It draws the border and fill of every state (ApplyBoxState), so the same
        // look holds while the TextBox has focus, and a ComboBox sits in the same box.
        internal readonly Border Wrap;
        // A 3 px bar on the left edge of the box while an edit is pending.
        internal readonly Border Bar;
        // The unit, inside the box on the right; it turns to the pending colour with the box.
        internal readonly TextBlock Unit;
        // "none" over an empty TextBox (the Rib fields), null on the other rows.
        internal readonly TextBlock? Placeholder;
        internal string? Last;
        internal bool Pending;
        internal Target? Target;
        // The colour rows (StyleColour, StyleHatchColour): a swatch of the typed colour at the left of the box, and the
        // "..." button at its right that opens AutoCAD colour dialog. Null on every other row.
        internal Border? Swatch { get; set; }
        internal Border? Pick { get; set; }
        // A typed number outside the range the core accepts, and the message for it (set by the range hint).
        internal bool Error { get; set; }
        internal string? ErrorText { get; set; }
        // The core's reason for an edit of this row it refused (or the running command's refusal): the box shows the
        // error state and the footer the reason, until the next key in the box or the next panel update.
        internal string? Reason { get; set; }

        internal Row(Grid view, Control input, Border wrap, Border bar, TextBlock unit, TextBlock? placeholder)
        {
            View = view;
            Input = input;
            Wrap = wrap;
            Bar = bar;
            Unit = unit;
            Placeholder = placeholder;
        }
    }

    private Target CurrentTarget() => new(document, panel?.Kind ?? string.Empty, selectionMode, selectionIds);

    private bool IsCurrentTarget(Target target)
    {
        if (!ReferenceEquals(target.Doc, document) || target.Kind != (panel?.Kind ?? string.Empty)
            || target.Selection != selectionMode)
        {
            return false;
        }
        if (!selectionMode)
        {
            return true;
        }
        if (target.Ids.Length != selectionIds.Length)
        {
            return false;
        }
        for (int i = 0; i < selectionIds.Length; i++)
        {
            if (target.Ids[i] != selectionIds[i])
            {
                return false;
            }
        }
        return true;
    }

    // Clears the pending mark; withText also puts the last known value back (the row has no control to read from).
    private static void DropPending(Row row, bool withText)
    {
        if (!row.Pending)
        {
            return;
        }
        row.Pending = false;
        row.Target = null;
        // A range hint is about the typed text; the text is gone or applied.
        row.Error = false;
        row.ErrorText = null;
        if (withText && row.Input is TextBox text)
        {
            // Callers hold the updating guard.
            text.Text = row.Last ?? string.Empty;
        }
        ApplyBoxState(row);
    }

    // The one place a box gets its look. Precedence: disabled, error (a range hint or a refused edit), pending, focus,
    // hover, rest. Focus is the keyboard focus anywhere inside the box, or an open dropdown. A pending box keeps its
    // pending look while it has focus (the caret shows the focus).
    private static void ApplyBoxState(Row row)
    {
        bool enabled = row.Input.IsEnabled;
        bool failed = row.Error || row.Reason is not null;
        bool pendingLook = enabled && row.Pending && !failed;
        Brush border;
        Brush fill;
        if (!enabled)
        {
            border = PaletteTheme.Hairline;
            fill = Brushes.Transparent;
        }
        else if (failed)
        {
            border = PaletteTheme.Error;
            fill = PaletteTheme.Field;
        }
        else if (row.Pending)
        {
            border = PaletteTheme.Guide;
            fill = PaletteTheme.GuideWash;
        }
        else if (row.Wrap.IsKeyboardFocusWithin || row.Input is ComboBox { IsDropDownOpen: true })
        {
            border = PaletteTheme.Accent;
            fill = PaletteTheme.FieldFocus;
        }
        else if (row.Wrap.IsMouseOver)
        {
            border = PaletteTheme.BorderStrong;
            fill = PaletteTheme.FieldHover;
        }
        else
        {
            border = PaletteTheme.Border;
            fill = PaletteTheme.Field;
        }
        row.Wrap.BorderBrush = border;
        row.Wrap.Background = fill;
        row.Bar.Visibility = pendingLook ? Visibility.Visible : Visibility.Collapsed;
        row.Unit.Foreground = !enabled ? PaletteTheme.InkDisabled : pendingLook ? PaletteTheme.Guide : PaletteTheme.InkMuted;
    }

    private Row CreateRow(PanelControl control)
    {
        var view = new Grid { Height = 26 };
        // Column 0 is the label column shared by every row, column 1 a gap, column 2 the box.
        view.ColumnDefinitions.Add(new ColumnDefinition
        {
            Width = GridLength.Auto,
            MinWidth = 88,
            MaxWidth = LabelMaxWidth,
            SharedSizeGroup = "L"
        });
        view.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(8) });
        view.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        // The ComboBox styles are set explicitly: its dropdown is a separate window and must not rely on lookup.
        Control input = control.Choices is null
            ? new TextBox { Style = PaletteTheme.TextBoxStyle }
            : new ComboBox
            {
                Style = ComboStyle.Combo,
                ItemContainerStyle = ComboStyle.Item,
                // The items stay the raw labels the tool reads; only what the box and the list show is spaced out.
                ItemTemplate = ComboStyle.ItemTemplate
            };
        string label = control.Label;
        string suffix = string.Empty;
        int unit = label.LastIndexOf(" (", StringComparison.Ordinal);
        if (unit >= 0 && label.EndsWith(')'))
        {
            // Skip " (" (2 characters) and ")" (1): the suffix length excludes 3.
            suffix = label.Substring(unit + 2, label.Length - unit - 3);
            label = label.Substring(0, unit);
        }
        // The box: [input][unit] in one rounded border, so every box has the same width whatever its unit.
        var inner = new Grid();
        inner.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        inner.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        // A colour row has the swatch before the TextBox and the "..." button after the unit, inside the same box.
        bool colourRow = input is TextBox && PaletteColour.IsColourField(control.Field);
        int first = 0;
        if (colourRow)
        {
            inner.ColumnDefinitions.Insert(0, new ColumnDefinition { Width = GridLength.Auto });
            inner.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            first = 1;
        }
        var units = new TextBlock
        {
            Text = suffix,
            FontSize = PaletteTheme.SmallFontSize,
            Foreground = PaletteTheme.InkMuted,
            Margin = new Thickness(0, 0, 6, 0),
            VerticalAlignment = VerticalAlignment.Center,
            IsHitTestVisible = false
        };
        TextBlock? placeholder = null;
        if (input is TextBox && control.Field.StartsWith("Rib", StringComparison.Ordinal))
        {
            // An empty Rib field means no rib (the core sends an empty string): say so instead of a blank box.
            placeholder = new TextBlock
            {
                Text = "none",
                // Information, not a disabled control: Text2 (4.5:1 on every box state) in italics, never TextDis.
                Foreground = PaletteTheme.InkMuted,
                FontStyle = FontStyles.Italic,
                Margin = new Thickness(6, 0, 6, 0),
                VerticalAlignment = VerticalAlignment.Center,
                IsHitTestVisible = false
            };
        }
        var bar = new Border
        {
            Width = 3,
            HorizontalAlignment = HorizontalAlignment.Left,
            CornerRadius = new CornerRadius(3, 0, 0, 3),
            Background = PaletteTheme.Guide,
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false
        };
        inner.Children.Add(input);
        Grid.SetColumn(input, first);
        if (input is TextBox)
        {
            Grid.SetColumn(units, first + 1);
            inner.Children.Add(units);
        }
        else
        {
            Grid.SetColumnSpan(input, 2);
        }
        if (placeholder is not null)
        {
            // After the TextBox, so it draws over it; it never takes a click.
            inner.Children.Add(placeholder);
        }
        Grid.SetColumnSpan(bar, inner.ColumnDefinitions.Count);
        inner.Children.Add(bar);
        var wrap = new Border
        {
            Height = 22,
            VerticalAlignment = VerticalAlignment.Center,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(3),
            Child = inner
        };
        var row = new Row(view, input, wrap, bar, units, placeholder);
        if (colourRow && input is TextBox colourBox)
        {
            Border swatch = PaletteColour.Swatch();
            Border pick = PaletteColour.Button(() => Guard(() => ChooseColour(row, control.Field, colourBox)));
            Grid.SetColumn(swatch, 0);
            Grid.SetColumn(pick, 3);
            inner.Children.Add(swatch);
            inner.Children.Add(pick);
            row.Swatch = swatch;
            row.Pick = pick;
            // The button is disabled with the row, as the box is (a tool waiting for a pick in the drawing).
            pick.IsEnabled = input.IsEnabled;
            input.IsEnabledChanged += (_, _) => pick.IsEnabled = input.IsEnabled;
        }
        var labelText = new TextBlock { Text = label, TextTrimming = TextTrimming.CharacterEllipsis };
        view.Children.Add(new Label
        {
            Content = labelText,
            Target = input,
            Style = PaletteTheme.LabelStyle,
            MaxWidth = LabelMaxWidth,
            ToolTip = label
        });
        Grid.SetColumn(wrap, 2);
        view.Children.Add(wrap);
        wrap.MouseEnter += (_, _) => ApplyBoxState(row);
        wrap.MouseLeave += (_, _) => ApplyBoxState(row);
        wrap.IsKeyboardFocusWithinChanged += (_, _) => ApplyBoxState(row);
        input.IsEnabledChanged += (_, _) => ApplyBoxState(row);
        if (input is ComboBox box)
        {
            // An open dropdown counts as focus; the apply logic of the ComboBox below is not involved.
            box.DropDownOpened += (_, _) =>
            {
                ClearAllReasons();
                ApplyBoxState(row);
                RefreshHint();
            };
            box.DropDownClosed += (_, _) => ApplyBoxState(row);
        }
        ApplyBoxState(row);
        if (input is TextBox text)
        {
            // Tab or a programmatic focus selects the whole value, ready to be typed over; a mouse click
            // still places the caret where it landed.
            text.GotKeyboardFocus += (_, _) => Guard(() =>
            {
                if (Mouse.LeftButton != MouseButtonState.Pressed)
                {
                    text.SelectAll();
                }
            });
            // A click on the unit or the edge of the box (the TextBox handles its own clicks) focuses the TextBox.
            wrap.MouseLeftButtonDown += (_, args) => Guard(() =>
            {
                if (!args.Handled && text.IsEnabled)
                {
                    args.Handled = true;
                    text.Focus();
                    text.CaretIndex = text.Text.Length;
                }
            });
            text.TextChanged += (_, _) => Guard(() =>
            {
                // Outside the updating guard: a Refresh that sets the text also updates the placeholder.
                if (row.Placeholder is not null)
                {
                    row.Placeholder.Visibility = text.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
                }
                if (row.Swatch is not null)
                {
                    PaletteColour.Show(row.Swatch, text.Text);
                }
                if (!updating)
                {
                    bool pending = text.Text != row.Last;
                    if (pending && !row.Pending)
                    {
                        row.Target = CurrentTarget();
                    }
                    else if (!pending)
                    {
                        row.Target = null;
                    }
                    row.Pending = pending;
                    // A plain number outside the range the core accepts: say so in the footer and mark the box. This
                    // never blocks Enter; the core is the only judge, and it evaluates everything else (pi, sqrt, units).
                    string? hint = pending ? PaletteRange.Hint(control.Field, text.Text) : null;
                    row.Error = hint is not null;
                    row.ErrorText = hint;
                    // Typing replaces a refusal line, and the reason any refused edit gave (another box's reason must not
                    // hide this box's own hints).
                    ClearAllReasons();
                    ApplyBoxState(row);
                    RefreshHint();
                }
            });
            text.PreviewKeyDown += (_, args) => Guard(() =>
            {
                ClearReason(row);
                if (args.Key != Key.Enter && args.Key != Key.Tab)
                {
                    return;
                }
                if (updating || !controls.IsEnabled || document is not Document doc
                    || (selectionMode && text.Text == Varies))
                {
                    return;
                }
                args.Handled = true;
                if (row.Pending)
                {
                    string? previous = row.Last;
                    row.Last = text.Text;
                    DropPending(row, false);
                    RefreshHint();
                    Trace.Note($"Text apply field={control.Field} value={text.Text} key={args.Key}");
                    Queue(doc, control.Field, text.Text, selectionMode, selectionIds, () => Revert(row, previous));
                }
                // Enter or Tab on an untouched field only hands the keyboard back to the drawing.
                Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
            });
        }
        else if (input is ComboBox choices)
        {
            foreach (string choice in control.Choices!)
            {
                choices.Items.Add(choice);
            }
            // Arrow keys only move through the items. A value is applied by a mouse pick in the dropdown
            // (the selection changed while it was open, then it closed) or by Enter/Tab on the ComboBox.
            bool keyStep = false;
            bool openChange = false;
            // Enter or Tab in the open list: the ComboBox commits its highlighted item itself as it closes,
            // and DropDownClosed applies it.
            bool commitOnClose = false;
            bool Ready(out Document doc, out string value)
            {
                doc = null!;
                value = string.Empty;
                if (updating || !controls.IsEnabled || document is not Document current
                    || choices.SelectedItem is not string selected || (selectionMode && selected == Varies))
                {
                    return false;
                }
                doc = current;
                value = selected;
                return true;
            }
            choices.DropDownOpened += (_, _) =>
            {
                Trace.Note($"Combo DropDownOpened field={control.Field} selected={choices.SelectedItem} last={row.Last}");
                openChange = false;
                commitOnClose = false;
            };
            choices.SelectionChanged += (_, _) => Guard(() =>
            {
                Trace.Note($"Combo SelectionChanged field={control.Field} selected={choices.SelectedItem} updating={updating} open={choices.IsDropDownOpen} keyStep={keyStep}");
                if (!updating && choices.IsDropDownOpen && !keyStep)
                {
                    openChange = true;
                }
            });
            choices.DropDownClosed += (_, _) => Guard(() =>
            {
                bool picked = openChange || commitOnClose;
                Trace.Note($"Combo DropDownClosed field={control.Field} selected={choices.SelectedItem} last={row.Last} picked={picked} updating={updating} enabled={controls.IsEnabled}");
                openChange = false;
                commitOnClose = false;
                if (!picked || !Ready(out Document doc, out string value))
                {
                    return;
                }
                if (value != row.Last)
                {
                    string? previous = row.Last;
                    row.Last = value;
                    Trace.Note($"Combo apply field={control.Field} value={value}");
                    Queue(doc, control.Field, value, selectionMode, selectionIds, () => Revert(row, previous));
                }
                Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
            });
            choices.PreviewMouseDown += (_, _) => keyStep = false;
            choices.PreviewKeyUp += (_, _) => keyStep = false;
            choices.PreviewKeyDown += (_, args) => Guard(() =>
            {
                ClearReason(row);
                if (args.Key == Key.Escape)
                {
                    if (choices.IsDropDownOpen)
                    {
                        // Closes the dropdown only (the palette's Escape handler stands aside) and puts
                        // the applied value back.
                        args.Handled = true;
                        openChange = false;
                        commitOnClose = false;
                        choices.IsDropDownOpen = false;
                        bool was = updating;
                        updating = true;
                        try
                        {
                            choices.SelectedItem = row.Last;
                        }
                        finally
                        {
                            updating = was;
                        }
                    }
                    return;
                }
                if (args.Key != Key.Enter && args.Key != Key.Tab)
                {
                    keyStep = true;
                    return;
                }
                if (choices.IsDropDownOpen)
                {
                    // Not handled: the ComboBox selects the highlighted item and closes the list.
                    commitOnClose = true;
                    return;
                }
                if (!Ready(out Document doc, out string value))
                {
                    return;
                }
                args.Handled = true;
                openChange = false;
                choices.IsDropDownOpen = false;
                if (value != row.Last)
                {
                    string? previous = row.Last;
                    row.Last = value;
                    Trace.Note($"Combo apply by key field={control.Field} value={value} key={args.Key}");
                    Queue(doc, control.Field, value, selectionMode, selectionIds, () => Revert(row, previous));
                }
                Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
            });
        }
        return row;
    }

    // The footer line, by precedence: the core's reason for a refused edit, then the palette's own refusal, then a range
    // hint, then "Enter or Tab to apply" while a box is pending.
    private void RefreshHint()
    {
        foreach (Row row in rows.Values)
        {
            if (row.Reason is not null && fields.Children.Contains(row.View))
            {
                footer.Show(row.Reason, PaletteTheme.Error);
                return;
            }
        }
        if (refusal is not null)
        {
            footer.Show(refusal, PaletteTheme.Error);
            return;
        }
        bool pending = false;
        foreach (Row row in rows.Values)
        {
            if (!fields.Children.Contains(row.View))
            {
                continue;
            }
            if (row.Error && row.ErrorText is not null)
            {
                footer.Show(row.ErrorText, PaletteTheme.Error);
                return;
            }
            pending |= row.Pending;
        }
        if (pending)
        {
            footer.Show("Enter or Tab to apply", PaletteTheme.Guide);
            return;
        }
        footer.Hide();
    }

    // The "..." button of a colour row: AutoCAD colour dialog at the colour in the box. The answer takes the way the same
    // text typed and applied takes (the box, Last, the pending mark, Queue), so the core stays the only judge of it. If
    // the dialog cannot be shown from the palette, the footer says so and the typed value keeps working.
    private void ChooseColour(Row row, string field, TextBox text)
    {
        if (updating || !controls.IsEnabled || !row.Input.IsEnabled || selectionMode || document is not Document doc)
        {
            return;
        }
        string? chosen;
        try
        {
            chosen = PaletteColour.Choose(text.Text);
        }
        catch (System.Exception error)
        {
            Trace.Note($"Colour dialog field={field} failed: {error.GetType().Name}: {error.Message}");
            refusal = "The colour dialog did not open; type the colour instead.";
            RefreshHint();
            return;
        }
        string shown = chosen ?? "(cancelled)";
        Trace.Note($"Colour dialog field={field} current={text.Text} chosen={shown}");
        // The dialog is modal and ran its own message loop: the tool or the drawing may have changed meanwhile.
        if (chosen is null || updating || !controls.IsEnabled || !row.Input.IsEnabled
            || !ReferenceEquals(doc, document))
        {
            return;
        }
        string? previous = row.Last;
        DropPending(row, false);
        bool was = updating;
        updating = true;
        try
        {
            text.Text = chosen;
        }
        finally
        {
            updating = was;
        }
        row.Last = chosen;
        ClearAllReasons();
        RefreshHint();
        if (chosen != previous)
        {
            Trace.Note($"Colour apply field={field} value={chosen}");
            Queue(doc, field, chosen, selectionMode, selectionIds, () => Revert(row, previous));
        }
        Autodesk.AutoCAD.Internal.Utils.SetFocusToDwgView();
    }

    /// <summary>
    /// The core refused an edit of this field: its reason goes to the footer and the row's box takes the error state,
    /// until the next key in that box or the next panel update. Does nothing when the field has no row on show.
    /// The core's reason starts with "INVALID: " as the command line prints it; the palette shows the reason alone.
    /// </summary>
    internal void ShowRefusal(string field, string reason)
    {
        const string prefix = "INVALID: ";
        if (reason.StartsWith(prefix, StringComparison.Ordinal))
        {
            reason = reason.Substring(prefix.Length);
        }
        foreach (KeyValuePair<(string Field, string Kind, string? Choices), Row> pair in rows)
        {
            if (pair.Key.Field != field || !fields.Children.Contains(pair.Value.View))
            {
                continue;
            }
            Trace.Note($"SizePalette.ShowRefusal field={field} reason={reason}");
            pair.Value.Reason = reason;
            ApplyBoxState(pair.Value);
            RefreshHint();
            return;
        }
        Trace.Note($"SizePalette.ShowRefusal field={field}: no row on show");
    }

    // A key in the box (or its list opening) ends the error state a refused edit gave it.
    private void ClearReason(Row row)
    {
        if (row.Reason is null)
        {
            return;
        }
        // The running-command refusal sits in both places (the box and the footer line): they end together.
        if (refusal is not null && refusal == row.Reason)
        {
            refusal = null;
        }
        row.Reason = null;
        ApplyBoxState(row);
        RefreshHint();
    }

    // Typing, a drop-down opening, a colour pick or Escape: every refusal on show ends (the palette's own line and the
    // reason on any box). The caller refreshes the footer.
    private void ClearAllReasons()
    {
        refusal = null;
        foreach (Row other in rows.Values)
        {
            if (other.Reason is not null)
            {
                other.Reason = null;
                ApplyBoxState(other);
            }
        }
    }

    // Puts a refused edit's old value back in its box (the box still shows what was typed or picked) and marks the box
    // with the running-command refusal.
    private void Revert(Row row, string? previous)
    {
        bool was = updating;
        updating = true;
        try
        {
            if (row.Input is TextBox text)
            {
                text.Text = previous ?? string.Empty;
            }
            else if (row.Input is ComboBox choices)
            {
                choices.SelectedItem = previous;
            }
            row.Last = previous;
        }
        finally
        {
            updating = was;
        }
        row.Reason = RefusalText;
        ApplyBoxState(row);
    }

    // onRefused runs when a running command refuses a selection edit, before the footer line goes up.
    private void Queue(Document doc, string field, string value, bool selection, IReadOnlyList<ObjectId> ids,
        Action? onRefused = null)
    {
        try
        {
            Trace.Note($"SizePalette.Queue field={field} value={value} selection={selection} ids={ids.Count} active={ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument)} CMDNAMES='{Convert.ToString(Application.GetSystemVariable("CMDNAMES"))}'");
            if (ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument))
            {
                if (selection)
                {
                    if (!string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES"))))
                    {
                        StaticalBuilder.Messages.Error(doc.Editor, RefusalText);
                        // No refresh here: with a command running it would find no panel and collapse the controls,
                        // and the footer line lives inside them. The palette keeps what it shows, the box gets its
                        // old value back, and the line goes up on the footer. The next Update replaces it.
                        onRefused?.Invoke();
                        refusal = RefusalText;
                        RefreshHint();
                        Trace.Note($"SizePalette.Queue refused: a command is running; footer visible={controls.Visibility == Visibility.Visible} text='{RefusalText}'");
                        return;
                    }
                    ToolHost.QueueSelectionEdit(doc, ids, field,
                        value.Replace("\r", string.Empty).Replace("\n", string.Empty));
                }
                else
                {
                    ToolHost.QueueControl(doc, field, value);
                }
            }
        }
        catch (System.Exception error)
        {
            report(error);
        }
    }

    // Selects the column of the given hex handle as the drawing's pickfirst selection, the way STRSELECT does; the
    // palette then follows the selection event. Not while a command or tool runs, nor in another drawing.
    private void SelectColumn(string handle)
    {
        if (document is not Document doc || !ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument)
            || ToolHost.IsRunning || !doc.Editor.IsQuiescent)
        {
            return;
        }
        if (!long.TryParse(handle, System.Globalization.NumberStyles.HexNumber,
                System.Globalization.CultureInfo.InvariantCulture, out long value)
            || !doc.Database.TryGetObjectId(new Handle(value), out ObjectId id) || id.IsErased)
        {
            return;
        }
        doc.Editor.SetImpliedSelection(new[] { id });
    }

    private void Guard(Action action)
    {
        try
        {
            action();
        }
        catch (System.Exception error)
        {
            report(error);
        }
    }

    public void Dispose()
    {
        Trace.Note("SizePalette.Dispose");
        wantVisible = false;
        changingVisibility = true;
        palette?.Dispose();
    }
}

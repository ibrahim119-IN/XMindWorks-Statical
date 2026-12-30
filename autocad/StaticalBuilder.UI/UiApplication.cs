using System;
using System.Collections.Generic;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Runtime;
using Autodesk.Windows;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

[assembly: ExtensionApplication(typeof(StaticalBuilder.UI.UiApplication))]

namespace StaticalBuilder.UI;

public sealed class UiApplication : IExtensionApplication
{
    /// <summary>How often the selection watch looks at the implied selection while the palette is hidden.</summary>
    private const long SelectionWatchMilliseconds = 300;

    private SizePalette? palette;
    private readonly HashSet<Document> documents = new();
    private Document? toolDocument;
    private ToolPanel? toolPanel;
    private bool takesTypedInput;
    private bool waitingForRibbon;
    private bool waitingForWorkspace;
    private bool waitingForPanel;
    // The implied selection the last RefreshPanel read (even when it gave no panel); null when that refresh could not
    // read it (a command was running), so the next look at the selection counts as new.
    private ObjectId[]? lastReadIds;
    // A selection edit the core refused: SBSET raises it, and the palette shows it after the refresh that the end of
    // that command queues (the refresh would clear it before).
    private (string Field, string Reason)? pendingRefusal;
    private long selectionWatchAt;
    private string? failure;
    private bool failurePrinted;

    /// <summary>The running instance, for the SBPROPERTIES command (null before Initialize and after Terminate).</summary>
    internal static UiApplication? Current { get; private set; }

    public void Initialize()
    {
        Guard(() =>
        {
            Current = this;
            ToolHost.PanelChanged += PanelChanged;
            ToolHost.DockedPanelShown = DockedPanelShown;
            ToolHost.EditRefused += EditRefused;
            PromptButtons.Changed += PromptChanged;
            EditWatcher.ObjectsChanged += ObjectsChanged;
            Application.DocumentManager.DocumentActivated += DocumentActivated;
            Application.DocumentManager.DocumentCreated += DocumentCreated;
            Application.DocumentManager.DocumentToBeDestroyed += DocumentToBeDestroyed;
            Application.SystemVariableChanged += SystemVariableChanged;
            Application.Idle += SelectionWatch;
            foreach (Document doc in Application.DocumentManager)
            {
                Attach(doc);
            }
            EnsureRibbon();
            RefreshPanel();
        });
    }

    public void Terminate()
    {
        Guard(() =>
        {
            ToolHost.PanelChanged -= PanelChanged;
            ToolHost.DockedPanelShown = null;
            ToolHost.EditRefused -= EditRefused;
            PromptButtons.Changed -= PromptChanged;
            EditWatcher.ObjectsChanged -= ObjectsChanged;
            Application.DocumentManager.DocumentActivated -= DocumentActivated;
            Application.DocumentManager.DocumentCreated -= DocumentCreated;
            Application.DocumentManager.DocumentToBeDestroyed -= DocumentToBeDestroyed;
            Application.SystemVariableChanged -= SystemVariableChanged;
            ComponentManager.ItemInitialized -= ItemInitialized;
            Application.Idle -= WorkspaceReady;
            Application.Idle -= PanelReady;
            Application.Idle -= ThemeSettled;
            Application.Idle -= SelectionWatch;
            StructureRibbon.Detach();
            waitingForPanel = false;
            foreach (Document doc in new List<Document>(documents))
            {
                Detach(doc);
            }
            palette?.Dispose();
            if (ReferenceEquals(Current, this))
            {
                Current = null;
            }
        });
    }

    private void EnsureRibbon()
    {
        RibbonControl? ribbon = ComponentManager.Ribbon;
        if (ribbon is null)
        {
            if (!waitingForRibbon)
            {
                waitingForRibbon = true;
                ComponentManager.ItemInitialized += ItemInitialized;
            }
            return;
        }
        if (waitingForRibbon)
        {
            waitingForRibbon = false;
            ComponentManager.ItemInitialized -= ItemInitialized;
        }
        StructureRibbon.Ensure(ribbon, Report);
    }

    private void ItemInitialized(object? sender, RibbonItemEventArgs args)
    {
        Guard(() =>
        {
            if (ComponentManager.Ribbon is not null)
            {
                EnsureRibbon();
            }
        });
    }

    private void SystemVariableChanged(
        object? sender, Autodesk.AutoCAD.ApplicationServices.SystemVariableChangedEventArgs args)
    {
        Guard(() =>
        {
            if (string.Equals(args.Name, "COLORTHEME", StringComparison.OrdinalIgnoreCase))
            {
                // The shared theme first (windows, ribbon icons and the palette all read it), then the palette's own refresh.
                Theme.Apply();
                palette?.RefreshTheme();
                // The palette colour AutoCAD reports may still be the old one while this event runs: read it once more at Idle.
                Application.Idle -= ThemeSettled;
                Application.Idle += ThemeSettled;
            }
            if (string.Equals(args.Name, "WSCURRENT", StringComparison.OrdinalIgnoreCase) && !waitingForWorkspace)
            {
                waitingForWorkspace = true;
                Application.Idle += WorkspaceReady;
            }
        });
    }

    private void ThemeSettled(object? sender, EventArgs args)
    {
        Guard(() =>
        {
            Application.Idle -= ThemeSettled;
            Theme.Apply();
            palette?.RefreshTheme();
        });
    }

    private void WorkspaceReady(object? sender, EventArgs args)
    {
        Guard(() =>
        {
            Application.Idle -= WorkspaceReady;
            waitingForWorkspace = false;
            EnsureRibbon();
        });
    }

    private void PanelChanged(Document doc, ToolPanel? panel, bool takesTypedInput, bool show)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.PanelChanged panel={(panel is null ? "null" : panel.Kind)} typed={takesTypedInput} show={show}");
            toolDocument = panel is null ? null : doc;
            toolPanel = panel;
            this.takesTypedInput = takesTypedInput;
            RefreshPanel(show);
        });
    }

    private void PromptChanged(Document doc, string title, IReadOnlyList<(string Label, string Keyword)>? options,
        bool canFinish)
    {
        Guard(() =>
        {
            if (options is not null && !ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument))
            {
                return;
            }
            if (palette is null && options is null)
            {
                return;
            }
            palette ??= new SizePalette(Report);
            palette.ShowPrompt(doc, title, options, canFinish);
        });
    }

    private bool DockedPanelShown()
    {
        bool shown = false;
        Guard(() =>
        {
            palette ??= new SizePalette(Report);
            shown = palette.ShowDockedBeforeTool();
        });
        return shown;
    }

    private void EditRefused(Document doc, string field, string reason)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.EditRefused field={field} running={ToolHost.IsRunning}");
            if (!ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument))
            {
                return;
            }
            if (ToolHost.IsRunning)
            {
                // A tool: the reply's own panel update came just before this.
                palette?.ShowRefusal(field, reason);
                return;
            }
            pendingRefusal = (field, reason);
            QueuePanelRefresh();
        });
    }

    private void DocumentActivated(object? sender, DocumentCollectionEventArgs args)
    {
        Guard(() =>
        {
            Attach(args.Document);
            RefreshPanel();
            PrintFailure();
        });
    }

    private void DocumentCreated(object? sender, DocumentCollectionEventArgs args)
    {
        Guard(() => Attach(args.Document));
    }

    private void DocumentToBeDestroyed(object? sender, DocumentCollectionEventArgs args)
    {
        Guard(() =>
        {
            Detach(args.Document);
            if (ReferenceEquals(toolDocument, args.Document))
            {
                toolDocument = null;
                toolPanel = null;
            }
        });
    }

    private void Attach(Document doc)
    {
        if (documents.Add(doc))
        {
            doc.ImpliedSelectionChanged += ImpliedSelectionChanged;
            doc.CommandWillStart += CommandWillStart;
            doc.CommandEnded += CommandEnded;
        }
    }

    private void Detach(Document doc)
    {
        if (documents.Remove(doc))
        {
            doc.ImpliedSelectionChanged -= ImpliedSelectionChanged;
            doc.CommandWillStart -= CommandWillStart;
            doc.CommandEnded -= CommandEnded;
        }
    }

    private void ImpliedSelectionChanged(object? sender, EventArgs args)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.ImpliedSelectionChanged active={ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument)}");
            if (ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument))
            {
                QueuePanelRefresh();
            }
        });
    }

    private void CommandWillStart(object? sender, CommandEventArgs args)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.CommandWillStart name={args.GlobalCommandName} paletteLaunch={ToolHost.IsPaletteLaunch} active={ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument)}");
            if (ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument)
                && string.Equals(args.GlobalCommandName, "SBSET", StringComparison.OrdinalIgnoreCase)
                && !ToolHost.IsPaletteLaunch)
            {
                RefreshPanel(true);
            }
        });
    }

    private void CommandEnded(object? sender, CommandEventArgs args)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.CommandEnded name={args.GlobalCommandName} paletteLaunch={ToolHost.IsPaletteLaunch} active={ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument)}");
            if (ReferenceEquals(sender, Application.DocumentManager.MdiActiveDocument))
            {
                QueuePanelRefresh();
            }
        });
    }

    private void ObjectsChanged(Document doc)
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.ObjectsChanged active={ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument)}");
            if (ReferenceEquals(doc, Application.DocumentManager.MdiActiveDocument))
            {
                QueuePanelRefresh();
            }
        });
    }

    private void QueuePanelRefresh()
    {
        if (!waitingForPanel)
        {
            waitingForPanel = true;
            Application.Idle += PanelReady;
        }
    }

    private void PanelReady(object? sender, EventArgs args)
    {
        Guard(() =>
        {
            Application.Idle -= PanelReady;
            waitingForPanel = false;
            Trace.Note("UiApplication.PanelReady (idle)");
            if (!Companion.DetailingUiLoaded) AddSlabsOfPickedAreas();
            RefreshPanel();
            if (pendingRefusal is (string field, string reason))
            {
                pendingRefusal = null;
                palette?.ShowRefusal(field, reason);
            }
        });
    }

    private void RefreshPanel()
    {
        RefreshPanel(false);
    }

    /// <summary>
    /// A click inside a slab picks its pick-area hatch (the core's transparent piece under the slab): the slab it stands
    /// for is added to the pickfirst set, so Move, Copy, Erase and the palette act on the slab as when its outline is
    /// picked (the engineer's ask: the slab picked from anywhere inside it, like a block). Only when no command runs.
    /// </summary>
    private static void AddSlabsOfPickedAreas()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null || !string.IsNullOrEmpty(doc.CommandInProgress))
        {
            return;
        }
        PromptSelectionResult implied = doc.Editor.SelectImplied();
        if (implied.Status != PromptStatus.OK || implied.Value is null)
        {
            return;
        }
        var picked = new List<ObjectId>(implied.Value.GetObjectIds());
        var known = new HashSet<ObjectId>(picked);
        Database db = doc.Database;
        using (Transaction tr = db.TransactionManager.StartOpenCloseTransaction())
        {
            foreach (ObjectId id in picked.ToArray())
            {
                if (id.IsErased || tr.GetObject(id, OpenMode.ForRead) is not Entity entity
                    || !StructuralKind.IsPickArea(entity)
                    || StructuralKind.Read(entity).Parent is not long parent
                    || !db.TryGetObjectId(new Handle(parent), out ObjectId slab)
                    || slab.IsErased || !known.Add(slab))
                {
                    continue;
                }
                picked.Add(slab);
            }
            tr.Commit();
        }
        if (picked.Count > implied.Value.Count)
        {
            doc.Editor.SetImpliedSelection(picked.ToArray());
        }
    }

    /// <summary>
    /// The engineer asked for the properties window (SBPROPERTIES, the Properties button): shown now, and it stays up
    /// until he closes it with X, in its empty state when nothing is selected and no tool runs.
    /// </summary>
    internal void OpenPalette()
    {
        Guard(() =>
        {
            Trace.Note($"UiApplication.OpenPalette palette={(palette is null ? "null" : "set")}");
            if (Application.DocumentManager.MdiActiveDocument is null)
            {
                return;
            }
            palette ??= new SizePalette(Report);
            palette.Reopen();
            RefreshPanel(true);
        });
    }

    /// <summary>
    /// Picking the element that is already selected raises no ImpliedSelectionChanged, so a palette that is hidden
    /// (no panel, a tool that ended) would stay hidden. While it waits for a selection, a cheap look at the implied
    /// selection, at most every <see cref="SelectionWatchMilliseconds"/>, queues the usual refresh when it holds
    /// something the last refresh did not read. A palette he closed with X is not woken: that stays his choice.
    /// </summary>
    private void SelectionWatch(object? sender, EventArgs args)
    {
        Guard(() =>
        {
            if (palette is not null && !ToolHost.IsRunning && !waitingForPanel
                && string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES"))))
            {
                // Once per session, with no command running: a saved palette state that shows nothing is reset.
                palette.RepairUnusableState();
            }
            if (Companion.DetailingUiLoaded || palette is not { WaitsForSelection: true } || waitingForPanel || ToolHost.IsRunning)
            {
                return;
            }
            long now = Maths.TickCount64();
            if (now - selectionWatchAt < SelectionWatchMilliseconds)
            {
                return;
            }
            selectionWatchAt = now;
            if (Application.DocumentManager.MdiActiveDocument is not Document doc
                || !doc.Editor.IsQuiescent
                || !string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES"))))
            {
                return;
            }
            ObjectId[] ids;
            try
            {
                PromptSelectionResult implied = doc.Editor.SelectImplied();
                if (implied.Status != PromptStatus.OK || implied.Value is null || implied.Value.Count == 0)
                {
                    return;
                }
                ids = implied.Value.GetObjectIds();
            }
            catch (Autodesk.AutoCAD.Runtime.Exception)
            {
                // AutoCAD is not in a state to answer (a document switch, a modal dialog): look again at the next tick.
                return;
            }
            if (lastReadIds is not null && new HashSet<ObjectId>(lastReadIds).SetEquals(ids))
            {
                return;
            }
            Trace.Note($"UiApplication.SelectionWatch found a selection no event told of ids={ids.Length} lastRead={(lastReadIds is null ? "none" : lastReadIds.Length.ToString())}");
            QueuePanelRefresh();
        });
    }

    private void RefreshPanel(bool show)
    {
        using var trace = Trace.Measure("UiApplication.RefreshPanel");
        if (Application.DocumentManager.MdiActiveDocument is not Document doc)
        {
            return;
        }
        ToolPanel? panel = ReferenceEquals(toolDocument, doc) ? toolPanel : null;
        bool selection = panel is null;
        ObjectId[] ids = Array.Empty<ObjectId>();
        bool readSelection = !Companion.DetailingUiLoaded || show || palette?.ExplicitlyOpen == true;
        if (selection && readSelection && !ToolHost.IsRunning
            && string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES"))))
        {
            using var selectionTrace = Trace.Measure("UiApplication.RefreshPanel.Selection");
            // The ids are recorded even when the read throws: SelectionWatch compares against them, and a stale value
            // would queue the same failing read every pass.
            try
            {
                panel = SizePalette.ReadSelectionPanel(doc, out ids);
            }
            finally
            {
                lastReadIds = ids;
            }
        }
        else
        {
            lastReadIds = null;
        }
        Trace.Note($"UiApplication.RefreshPanel show={show} CMDNAMES='{Convert.ToString(Application.GetSystemVariable("CMDNAMES"))}' running={ToolHost.IsRunning} selection={selection} panel={(panel is null ? "null" : panel.Kind)} ids={ids.Length} palette={(palette is null ? "null" : "set")}");
        if (palette is null && (panel is not null || show))
        {
            palette = new SizePalette(Report);
        }
        using var updateTrace = Trace.Measure("UiApplication.RefreshPanel.Update");
        palette?.Update(doc, panel, takesTypedInput, selection, ids, show);
    }

    private void Guard(Action action)
    {
        try
        {
            action();
        }
        catch (System.Exception error)
        {
            Report(error);
        }
    }

    private void Report(System.Exception error)
    {
        failure ??= error.Message;
        PrintFailure();
    }

    private void PrintFailure()
    {
        try
        {
            if (!failurePrinted && failure is not null
                && Application.DocumentManager.MdiActiveDocument is Document doc)
            {
                StaticalBuilder.Messages.Error(doc.Editor, failure);
                failurePrinted = true;
            }
        }
        catch (System.Exception)
        {
            // Reporting a UI failure must not interrupt AutoCAD either.
        }
    }
}

using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.EditorInput;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

[assembly: CommandClass(typeof(StaticalBuilder.UI.PaletteCommands))]

namespace StaticalBuilder.UI;

/// <summary>
/// SBPROPERTIES, the typed form of the ribbon's Properties button: shows the properties window and keeps it up until the
/// engineer closes it with X, even when there is nothing to edit (its empty state then offers the tools).
/// </summary>
public class PaletteCommands
{
    [CommandMethod("STATICALBUILDER", "SBPROPERTIES", CommandFlags.Modal | CommandFlags.UsePickSet)]
    public void ShowPalette()
    {
        Document? doc = Application.DocumentManager.MdiActiveDocument;
        if (doc is null)
        {
            return;
        }
        // The command may take the pickfirst selection with it: put it back so the window shows what is selected.
        PromptSelectionResult implied = doc.Editor.SelectImplied();
        ObjectId[] ids = implied.Status == PromptStatus.OK && implied.Value is not null
            ? implied.Value.GetObjectIds()
            : System.Array.Empty<ObjectId>();
        UiApplication.Current?.OpenPalette();
        if (ids.Length > 0)
        {
            doc.Editor.SetImpliedSelection(ids);
        }
    }
}

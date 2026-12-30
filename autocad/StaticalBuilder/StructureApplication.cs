using System;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

[assembly: ExtensionApplication(typeof(StaticalBuilder.StructureApplication))]

namespace StaticalBuilder;

public sealed class StructureApplication : IExtensionApplication
{
    // Opening a drawing is read-only for this add-in. No automatic conversion
    // or migration of an existing file on NETLOAD or DocumentCreated.
    public void Initialize()
    {
        try
        {
            Companion.Start();
            var documents = Application.DocumentManager;
            documents.DocumentCreated += Created;
            documents.DocumentToBeDestroyed += Closing;
            foreach (Document doc in documents) EditWatcher.Attach(doc);
            documents.MdiActiveDocument?.Editor.WriteMessage(
                "\nXMindWorks Statical loaded. SBCOLUMN / SBBEAM / SBWALL / SBSLAB / SBFOOTING / SBDXF / SBETABSOUT\n");
        }
        catch (System.Exception ex) { Trace.Error("XMindWorks Statical startup", ex); }
    }

    public void Terminate()
    {
        Companion.Stop();
        try
        {
            var documents = Application.DocumentManager;
            documents.DocumentCreated -= Created;
            documents.DocumentToBeDestroyed -= Closing;
            foreach (Document doc in documents) EditWatcher.Detach(doc);
        }
        catch (System.Exception ex) { Trace.Error("XMindWorks Statical shutdown", ex); }
    }

    private static void Created(object? sender, DocumentCollectionEventArgs e) => EditWatcher.Attach(e.Document);
    private static void Closing(object? sender, DocumentCollectionEventArgs e) => EditWatcher.Detach(e.Document);
}

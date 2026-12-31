using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text;
using System.Text.Json;
using Autodesk.AutoCAD.ApplicationServices;
using Autodesk.AutoCAD.DatabaseServices;
using Autodesk.AutoCAD.Geometry;
using Autodesk.AutoCAD.Runtime;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder;

internal sealed class EditWatcher
{
    private static readonly Dictionary<Document, EditWatcher> watchers = new();
    private static readonly Lazy<HashSet<string>> skippedCommands = new(SkippedCommands);
    private static int writingDepth;

    private readonly Document doc;
    private Dictionary<string, string> images = new();
    private Dictionary<string, string> marks = new();
    private HashSet<ObjectId> added = new();
    private readonly Dictionary<ObjectId, string> mlineStyleNames = new();
    private int commandDepth;
    private int lispDepth;
    private bool lockHeld;
    private bool skipped;
    private bool idleAttached;

    private bool Ignore => Companion.DetailingLoaded || ToolHost.IsRunning || writingDepth != 0 || skipped;

    internal static event Action<Document>? ObjectsChanged;

    private EditWatcher(Document doc)
    {
        this.doc = doc;
        Database db = doc.Database;
        db.ObjectOpenedForModify += ObjectOpenedForModify;
        db.ObjectErased += ObjectErased;
        db.ObjectAppended += ObjectAppended;
        db.ObjectReappended += ObjectAppended;
        db.ObjectUnappended += ObjectUnappended;
        doc.CommandWillStart += CommandWillStart;
        doc.CommandEnded += CommandFinished;
        doc.CommandCancelled += CommandFinished;
        doc.CommandFailed += CommandFinished;
        doc.LispWillStart += LispWillStart;
        doc.LispEnded += LispEnded;
        Application.DocumentManager.DocumentLockModeChanged += LockModeChanged;
    }

    internal static void Attach(Document doc)
    {
        try
        {
            if (!Companion.DetailingLoaded && !watchers.ContainsKey(doc))
            {
                _ = skippedCommands.Value;
                watchers.Add(doc, new EditWatcher(doc));
            }
        }
        catch (System.Exception)
        {
        }
    }

    internal static void Detach(Document doc)
    {
        if (!watchers.Remove(doc, out EditWatcher? watcher))
        {
            return;
        }
        Database db = doc.Database;
        db.ObjectOpenedForModify -= watcher.ObjectOpenedForModify;
        db.ObjectErased -= watcher.ObjectErased;
        db.ObjectAppended -= watcher.ObjectAppended;
        db.ObjectReappended -= watcher.ObjectAppended;
        db.ObjectUnappended -= watcher.ObjectUnappended;
        doc.CommandWillStart -= watcher.CommandWillStart;
        doc.CommandEnded -= watcher.CommandFinished;
        doc.CommandCancelled -= watcher.CommandFinished;
        doc.CommandFailed -= watcher.CommandFinished;
        doc.LispWillStart -= watcher.LispWillStart;
        doc.LispEnded -= watcher.LispEnded;
        Application.DocumentManager.DocumentLockModeChanged -= watcher.LockModeChanged;
        watcher.DropBatch();
    }

    internal static IDisposable Writing() => new WriteGuard();

    private sealed class WriteGuard : IDisposable
    {
        private bool disposed;

        internal WriteGuard()
        {
            writingDepth++;
        }

        public void Dispose()
        {
            if (!disposed)
            {
                disposed = true;
                writingDepth--;
            }
        }
    }

    private static HashSet<string> SkippedCommands()
    {
        var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "U", "UNDO", "REDO", "MREDO", "OOPS"
        };
        foreach (Type type in typeof(EditWatcher).Assembly.GetTypes())
        {
            foreach (MethodInfo method in type.GetMethods(BindingFlags.Public | BindingFlags.NonPublic
                | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly))
            {
                foreach (CommandMethodAttribute command in method.GetCustomAttributes<CommandMethodAttribute>(false))
                {
                    names.Add(command.GlobalName);
                }
            }
        }
        return names;
    }

    private void ObjectOpenedForModify(object? sender, ObjectEventArgs args)
    {
        Handle(() =>
        {
            if (Ignore || args.DBObject is not Entity entity)
            {
                return;
            }
            // The object still holds its old state at this notification.
            Capture(entity);
            UpdateIdle();
        });
    }

    private void ObjectErased(object? sender, ObjectErasedEventArgs args)
    {
        Handle(() =>
        {
            if (Ignore || !args.Erased || args.DBObject is not Entity entity)
            {
                return;
            }
            Capture(entity);
            UpdateIdle();
        });
    }

    private void ObjectAppended(object? sender, ObjectEventArgs args)
    {
        Handle(() =>
        {
            if (Ignore || args.DBObject is not Entity entity)
            {
                return;
            }
            // A clone can receive its XData after it is appended.
            added.Add(entity.ObjectId);
            UpdateIdle();
        });
    }

    private void ObjectUnappended(object? sender, ObjectEventArgs args)
    {
        Handle(() =>
        {
            if (Ignore)
            {
                return;
            }
            added.Remove(args.DBObject.ObjectId);
            UpdateIdle();
        });
    }

    private void CommandWillStart(object? sender, CommandEventArgs args)
    {
        Handle(() =>
        {
            if (commandDepth == 0)
            {
                // Transparent commands keep the outer command's skip decision.
                skipped = skippedCommands.Value.Contains(args.GlobalCommandName);
            }
            commandDepth++;
            UpdateIdle();
        });
    }

    private void CommandFinished(object? sender, CommandEventArgs args)
    {
        Handle(() =>
        {
            if (commandDepth == 0 || --commandDepth != 0)
            {
                return;
            }
            bool drop = skipped;
            skipped = false;
            if (drop)
            {
                DropBatch();
            }
            else
            {
                Follow(false);
            }
        });
    }

    private void LispWillStart(object? sender, LispWillStartEventArgs args)
    {
        Handle(() =>
        {
            lispDepth++;
            Trace.Note($"EditWatcher.LispWillStart depth={lispDepth} line={args.FirstLine}");
            UpdateIdle();
        });
    }

    private void LispEnded(object? sender, EventArgs args)
    {
        Handle(() =>
        {
            Trace.Note($"EditWatcher.LispEnded depth={lispDepth}");
            if (lispDepth > 0)
            {
                lispDepth--;
            }
            if (commandDepth == 0 && lispDepth == 0 && !Ignore)
            {
                Follow(false);
            }
        });
    }

    private void LockModeChanged(object? sender, DocumentLockModeChangedEventArgs args)
    {
        Handle(() =>
        {
            if (args.Document != doc)
            {
                return;
            }
            // A release carries the locking command's name after a '#'. Any release clears the flag, so a nested
            // lock falls back to the named lock rather than writing unlocked.
            lockHeld = !(args.GlobalCommandName ?? "").StartsWith('#');
        });
    }

    private void Idle(object? sender, EventArgs args)
    {
        Handle(() =>
        {
            if (commandDepth == 0 && lispDepth == 0 && !Ignore && string.IsNullOrEmpty(doc.CommandInProgress))
            {
                Follow(true);
            }
        });
    }

    private void UpdateIdle()
    {
        bool waiting = commandDepth == 0 && lispDepth == 0 && (images.Count != 0 || added.Count != 0);
        if (waiting && !idleAttached)
        {
            Application.Idle += Idle;
            idleAttached = true;
        }
        else if (!waiting && idleAttached)
        {
            Application.Idle -= Idle;
            idleAttached = false;
        }
    }

    private void DropBatch()
    {
        images.Clear();
        marks.Clear();
        added.Clear();
        mlineStyleNames.Clear();
        UpdateIdle();
    }

    private void Follow(bool atIdle)
    {
        if (Companion.DetailingLoaded)
        {
            DropBatch();
            return;
        }
        using var trace = Trace.Measure("EditWatcher.Follow");
        // Take the batch before the snapshot and commit can raise more events.
        Dictionary<string, string> beforeImages = images;
        Dictionary<string, string> beforeMarks = marks;
        HashSet<ObjectId> addedIds = added;
        images = new Dictionary<string, string>();
        marks = new Dictionary<string, string>();
        added = new HashSet<ObjectId>();
        mlineStyleNames.Clear();
        UpdateIdle();
        string? workDir = null;
        string? snapshot = null;
        try
        {
            var addedHandles = new HashSet<string>();
            var appendedHandles = new HashSet<string>();
            using (Transaction tr = doc.Database.TransactionManager.StartOpenCloseTransaction())
            {
                foreach (ObjectId id in addedIds)
                {
                    try
                    {
                        appendedHandles.Add(id.Handle.ToString());
                        if (!id.IsValid || id.IsErased || id.IsEffectivelyErased
                            || tr.GetObject(id, OpenMode.ForRead) is not Entity entity)
                        {
                            continue;
                        }
                        using ResultBuffer? data = entity.GetXDataForApplication("TYREX_STRUCT");
                        if (data is not null)
                        {
                            addedHandles.Add(entity.Handle.ToString());
                        }
                    }
                    catch (System.Exception)
                    {
                    }
                }
                tr.Commit();
            }
            var modified = new List<string>();
            var removed = new List<string>();
            var before = new List<string>();
            if (beforeImages.Count > 0)
            {
                // One shared transaction for the entire modified-entity batch instead of N+M nested transactions.
                using Transaction tr = doc.Database.TransactionManager.StartOpenCloseTransaction();
                foreach (KeyValuePair<string, string> image in beforeImages)
                {
                    if (appendedHandles.Contains(image.Key))
                    {
                        continue;
                    }
                    bool missing = !doc.Database.TryGetObjectId(new Handle(Convert.ToInt64(image.Key, 16)), out ObjectId id)
                        || id.IsNull || id.IsErased;
                    if (!missing)
                    {
                        try
                        {
                            bool unchanged = tr.GetObject(id, OpenMode.ForRead) is Entity entity
                                && beforeMarks.TryGetValue(image.Key, out string? mark)
                                && ComparisonMark(entity, BuildImage(entity, tr)) == mark;
                            if (unchanged)
                            {
                                continue;
                            }
                        }
                        catch (System.Exception)
                        {
                        }
                    }
                    (missing ? removed : modified).Add(image.Key);
                    before.Add(image.Value);
                }
                tr.Commit();
            }
            if (addedHandles.Count == 0 && modified.Count == 0 && removed.Count == 0)
            {
                return;
            }
            // A Properties-palette edit keeps its lock until the next lock request (LockMode already reads NotLocked);
            // writing under it puts the follow in the palette edit's own undo step.
            using DocumentLock? documentLock = atIdle && lockHeld
                ? null
                : doc.LockDocument(DocumentLockMode.Write, "Statical Builder", "Statical Builder", false);
            using IDisposable writing = Writing();
            workDir = Path.Combine(Path.GetTempPath(), "StaticalBuilder-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(workDir);
            var bridge = new DrawingBridge(doc);
            snapshot = DrawingCopy.Acquire(doc);
            string request;
            using (var buffer = new MemoryStream())
            {
                using (var writer = new Utf8JsonWriter(buffer))
                {
                    writer.WriteStartObject();
                    writer.WriteString("work_dir", workDir);
                    writer.WritePropertyName("added");
                    JsonSerializer.Serialize(writer, addedHandles);
                    writer.WritePropertyName("modified");
                    JsonSerializer.Serialize(writer, modified);
                    writer.WritePropertyName("removed");
                    JsonSerializer.Serialize(writer, removed);
                    writer.WriteStartArray("before");
                    foreach (string image in before)
                    {
                        writer.WriteRawValue(image);
                    }
                    writer.WriteEndArray();
                    writer.WriteEndObject();
                }
                request = Encoding.UTF8.GetString(buffer.ToArray());
            }
            if (!StructureCommands.TryCore(doc.Editor, "Statical Builder",
                () => NativeCore.SessionChanged(snapshot, request), out SessionReply? reply))
            {
                return;
            }
            if (reply.Status == "completed")
            {
                ToolHost.Print(doc.Editor, reply, new HashSet<string>());
                if (reply.Commit is Commit commit && bridge.Apply(commit, "Statical Builder", workDir))
                {
                    ObjectsChanged?.Invoke(doc);
                }
            }
            else if (reply.Status == "refused")
            {
                Messages.Error(doc.Editor, reply.Lines[0].Text);
                Messages.Warning(doc.Editor, "The edit was taken back");
                doc.SendStringToExecute("_.U ", true, false, false);
            }
            else if (reply.Status == "failed")
            {
                Messages.Error(doc.Editor, reply.Error ?? "The edit could not be checked");
            }
        }
        finally
        {
            DrawingCopy.ReleaseAndClean(snapshot);
            mlineStyleNames.Clear();
            try
            {
                if (workDir is not null)
                {
                    Directory.Delete(workDir, true);
                }
            }
            catch (System.Exception)
            {
            }
        }
    }

    private void Capture(Entity entity)
    {
        string handle = entity.Handle.ToString();
        if (images.ContainsKey(handle))
        {
            return;
        }
        string? image = BuildImage(entity);
        if (image is not null)
        {
            string mark = ComparisonMark(entity, image);
            images.Add(handle, image);
            marks.Add(handle, mark);
        }
    }

    private string? BuildImage(Entity entity, Transaction? activeTr = null)
    {
        using ResultBuffer? data = entity.GetXDataForApplication("TYREX_STRUCT");
        if (data is null)
        {
            return null;
        }
        string handle = entity.Handle.ToString();
        using var buffer = new MemoryStream();
        using (var writer = new Utf8JsonWriter(buffer))
        {
            writer.WriteStartObject();
            writer.WriteString("handle", handle);
            RXClass entityClass = entity.GetRXClass();
            writer.WriteString("type", string.IsNullOrEmpty(entityClass.DxfName) ? entityClass.Name : entityClass.DxfName);
            writer.WriteString("owner", entity.OwnerId.Handle.ToString());
            writer.WriteString("layer", entity.Layer);
            StructImage.WriteXData(writer, data, handle);
            writer.WritePropertyName("geometry");
            if (entity is Polyline polyline)
            {
                writer.WriteStartObject();
                writer.WriteBoolean("closed", polyline.Closed);
                writer.WriteNumber("elevation", polyline.Elevation);
                writer.WritePropertyName("normal");
                WriteNumbers(writer, polyline.Normal.X, polyline.Normal.Y, polyline.Normal.Z);
                writer.WriteStartArray("vertices");
                for (int i = 0; i < polyline.NumberOfVertices; i++)
                {
                    Point2d point = polyline.GetPoint2dAt(i);
                    WriteNumbers(writer, point.X, point.Y, polyline.GetBulgeAt(i),
                        polyline.GetStartWidthAt(i), polyline.GetEndWidthAt(i));
                }
                writer.WriteEndArray();
                writer.WriteEndObject();
            }
            else if (entity is Mline mline)
            {
                string styleName = ReadMlineStyleName(mline.Style, activeTr);
                writer.WriteStartObject();
                writer.WriteString("style", styleName);
                writer.WriteNumber("justification", (int)mline.Justification);
                writer.WriteNumber("scale", mline.Scale);
                writer.WriteBoolean("closed", mline.IsClosed);
                writer.WritePropertyName("normal");
                WriteNumbers(writer, mline.Normal.X, mline.Normal.Y, mline.Normal.Z);
                writer.WriteStartArray("vertices");
                for (int i = 0; i < mline.NumberOfVertices; i++)
                {
                    Point3d point = mline.VertexAt(i);
                    WriteNumbers(writer, point.X, point.Y, point.Z);
                }
                writer.WriteEndArray();
                writer.WriteEndObject();
            }
            else if (entity is BlockReference block)
            {
                writer.WriteStartObject();
                writer.WriteString("block", block.Name);
                writer.WritePropertyName("position");
                WriteNumbers(writer, block.Position.X, block.Position.Y, block.Position.Z);
                writer.WriteNumber("rotation", block.Rotation);
                writer.WritePropertyName("scale");
                WriteNumbers(writer, block.ScaleFactors.X, block.ScaleFactors.Y, block.ScaleFactors.Z);
                writer.WritePropertyName("normal");
                WriteNumbers(writer, block.Normal.X, block.Normal.Y, block.Normal.Z);
                writer.WriteEndObject();
            }
            else
            {
                writer.WriteNullValue();
            }
            writer.WriteEndObject();
        }
        return Encoding.UTF8.GetString(buffer.ToArray());
    }

    private string ReadMlineStyleName(ObjectId styleId, Transaction? activeTr)
    {
        if (mlineStyleNames.TryGetValue(styleId, out string? cached))
        {
            return cached;
        }
        string name;
        if (activeTr is not null)
        {
            name = ((MlineStyle)activeTr.GetObject(styleId, OpenMode.ForRead)).Name;
        }
        else
        {
            using Transaction tr = doc.Database.TransactionManager.StartOpenCloseTransaction();
            name = ((MlineStyle)tr.GetObject(styleId, OpenMode.ForRead)).Name;
            tr.Commit();
        }
        mlineStyleNames[styleId] = name;
        return name;
    }

    private static string ComparisonMark(Entity entity, string? image)
    {
        string extents = "";
        try
        {
            Extents3d bounds = entity.GeometricExtents;
            extents = FormattableString.Invariant(
                $"{bounds.MinPoint.X:R},{bounds.MinPoint.Y:R},{bounds.MinPoint.Z:R}|{bounds.MaxPoint.X:R},{bounds.MaxPoint.Y:R},{bounds.MaxPoint.Z:R}");
        }
        catch (System.Exception)
        {
        }
        string mark = image + "|" + extents;
        if (entity is Hatch hatch)
        {
            try
            {
                mark += FormattableString.Invariant(
                    $"|{hatch.PatternName}|{hatch.PatternScale:R}|{hatch.PatternAngle:R}|{hatch.Associative}");
            }
            catch (System.Exception)
            {
            }
        }
        return mark;
    }

    private static void WriteNumbers(Utf8JsonWriter writer, params double[] numbers)
    {
        writer.WriteStartArray();
        foreach (double number in numbers)
        {
            writer.WriteNumberValue(number);
        }
        writer.WriteEndArray();
    }

    private void Handle(Action action)
    {
        try
        {
            action();
        }
        catch (System.Exception error)
        {
            try
            {
                Messages.Error(doc.Editor, $"Statical Builder: {error.Message}");
            }
            catch (System.Exception)
            {
            }
        }
    }
}

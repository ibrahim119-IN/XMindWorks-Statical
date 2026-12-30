using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Windows.Forms;
using System.Xml.Linq;

namespace StaticalBuilder.Setup;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        bool silent = args.Contains("--silent", StringComparer.OrdinalIgnoreCase);
        try
        {
            bool remove = false, allUsers = false;
            string custom = null;
            for (int i = 0; i < args.Length; i++)
            {
                switch (args[i].ToLowerInvariant())
                {
                    case "--silent": break;
                    case "--uninstall": remove = true; break;
                    case "--all-users": allUsers = true; break;
                    case "--target":
                        if (++i == args.Length || !Path.IsPathRooted(args[i])) throw new ArgumentException("An absolute test folder is required.");
                        custom = Path.GetFullPath(args[i]);
                        break;
                    default: throw new ArgumentException("Unknown option " + args[i]);
                }
            }
            var destination = new Destination(custom, allUsers);
            if (silent)
            {
                destination.Apply(remove);
                return 0;
            }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            using var form = new SetupWindow(destination, remove);
            Application.Run(form);
            return 0;
        }
        catch (Exception ex)
        {
            if (!silent) MessageBox.Show(ex.Message, "XMindWorks Statical", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return ex is UnauthorizedAccessException ? 2 : ex is AutoCadBusy ? 3 : 1;
        }
    }
}

internal sealed class AutoCadBusy : IOException
{
    internal AutoCadBusy() : base("Close AutoCAD before installing or removing XMindWorks Statical.") { }
}

internal sealed class Destination
{
    private const string Bundle = "StaticalBuilder.bundle";
    private const string Id = "{A7211D8D-05C1-4DB5-A200-CA7B23DCBE6A}";
    private const string Manifest = "PackageContents.xml";
    private const string Index = "SHA256SUMS.txt";
    private readonly string parent;
    private readonly bool trial;
    internal string Folder => Path.Combine(parent, Bundle);
    internal bool Present => Directory.Exists(Folder);

    internal Destination(string path, bool allUsers)
    {
        trial = path != null;
        parent = path ?? Standard(allUsers ? Environment.SpecialFolder.ProgramFiles : Environment.SpecialFolder.ApplicationData);
    }

    private static string Standard(Environment.SpecialFolder scope) =>
        Path.Combine(Environment.GetFolderPath(scope), "Autodesk", "ApplicationPlugins");

    private void CheckHost(bool remove)
    {
        if (trial) return;
        if (Process.GetProcessesByName("acad").Length != 0 || Process.GetProcessesByName("accoreconsole").Length != 0)
            throw new AutoCadBusy();
        if (remove) return;
        foreach (var scope in new[] { Environment.SpecialFolder.ApplicationData, Environment.SpecialFolder.ProgramFiles, Environment.SpecialFolder.CommonApplicationData })
        {
            string other = Path.Combine(Standard(scope), Bundle);
            if (!other.Equals(Folder, StringComparison.OrdinalIgnoreCase) && Directory.Exists(other))
                throw new IOException("Another copy of XMindWorks Statical already exists. Use that installation scope.\n" + other);
        }
    }

    private static string LocalPath(string root, string relative)
    {
        string[] parts = relative.Replace('\\','/').Split('/');
        if (parts.Any(p => p == "." || p == ".." || p.Length == 0 || p.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0))
            throw new InvalidDataException("Invalid file name in bundle.");
        return Path.Combine(root, Path.Combine(parts));
    }

    private static IEnumerable<string> Files(string root)
    {
        if ((File.GetAttributes(root) & FileAttributes.ReparsePoint) != 0)
            throw new IOException("The bundle folder must be a regular folder.");
        foreach (string item in Directory.EnumerateFileSystemEntries(root))
        {
            var attributes = File.GetAttributes(item);
            if ((attributes & FileAttributes.ReparsePoint) != 0)
                throw new IOException("The bundle contains a file system link. No changes were made.");
            if ((attributes & FileAttributes.Directory) == 0) yield return item;
            else foreach (string sub in Files(item)) yield return sub;
        }
    }

    // This installer owns exactly one bundle. Never delete a folder with a different
    // product code or user-added files. Validate both the staged and existing copies.
    private static void Verify(string folder)
    {
        var remaining = new HashSet<string>(Files(folder), StringComparer.OrdinalIgnoreCase);
        string manifest = Path.Combine(folder, Manifest);
        string index = Path.Combine(folder, Index);
        if (!remaining.Contains(manifest) || !remaining.Remove(index)
            || !string.Equals((string)XDocument.Load(manifest).Root?.Attribute("ProductCode"), Id, StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("The destination is not a managed XMindWorks Statical bundle. No files were replaced.");
        string[] versions = { "R22", "R23", "R24", "R25", "R26" };
        foreach (string relative in versions.SelectMany(r => new[] {
            "Contents/" + r + "/StaticalBuilder.dll",
            "Contents/" + r + "/StaticalBuilder.UI.dll"
        }).Concat(new[] { "Contents/statical_builder_core.dll" }))
        {
            if (!remaining.Contains(LocalPath(folder, relative))) throw new InvalidDataException("Missing file " + relative);
        }
        using var hash = SHA256.Create();
        foreach (string line in File.ReadLines(index))
        {
            if (line.Length < 67 || line.Substring(64,2) != "  ") throw new InvalidDataException("Invalid file list.");
            string file = LocalPath(folder, line.Substring(66));
            if (!remaining.Remove(file)) throw new IOException("The installed file set has changed. Preserve the existing bundle before replacing it.");
            using var stream = File.OpenRead(file);
            string digest = BitConverter.ToString(hash.ComputeHash(stream)).Replace("-", "");
            if (!digest.Equals(line.Substring(0,64), StringComparison.OrdinalIgnoreCase))
                throw new IOException("File differs from the packaged version. No changes were made.\n" + file);
        }
        if (remaining.Count != 0) throw new IOException("The bundle contains extra files. Back them up before using Setup.");
    }

    internal void Apply(bool remove)
    {
        CheckHost(remove);
        bool existing = Present;
        if (existing) Verify(Folder);
        if (remove && !existing) return;
        Directory.CreateDirectory(parent);
        string ticket = Guid.NewGuid().ToString("N");
        string stage = Path.Combine(parent, ".sb-new-" + ticket);
        string previous = Path.Combine(parent, ".sb-old-" + ticket);
        try
        {
            if (!remove)
            {
                Directory.CreateDirectory(stage);
                using (Stream data = Assembly.GetExecutingAssembly().GetManifestResourceStream("StaticalBuilder.payload.zip")
                    ?? throw new InvalidDataException("Missing bundle payload."))
                using (var archive = new ZipArchive(data, ZipArchiveMode.Read))
                {
                    foreach (ZipArchiveEntry input in archive.Entries)
                    {
                        if (input.Name.Length == 0) continue;
                        string path = LocalPath(stage, input.FullName);
                        Directory.CreateDirectory(Path.GetDirectoryName(path));
                        using var source = input.Open();
                        using var dest = new FileStream(path,FileMode.CreateNew,FileAccess.Write);
                        source.CopyTo(dest);
                    }
                }
                Verify(stage);
            }
            if (existing) Directory.Move(Folder, previous);
            try
            {
                if (!remove) Directory.Move(stage, Folder);
            }
            catch
            {
                if (existing && !Present) Directory.Move(previous, Folder);
                throw;
            }
            if (existing) Directory.Delete(previous, true);
        }
        finally
        {
            if (Directory.Exists(stage)) Directory.Delete(stage, true);
        }
    }
}

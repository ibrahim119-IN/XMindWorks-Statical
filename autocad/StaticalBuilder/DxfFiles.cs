using System;
using System.Collections.Generic;
using System.IO;
using System.Text;

namespace StaticalBuilder;

/// Both exporters use the same destination rules. Nothing replaces an existing
/// file before the writer has closed a complete ASCII DXF and the user has agreed.
internal static class DxfFiles
{
    internal static string Resolve(string folder, string name, IEnumerable<string> openDrawings)
    {
        if (string.IsNullOrWhiteSpace(name))
            throw new ArgumentException("Choose a DXF file name.");
        string raw = name.Trim().Trim('"');
        string leaf = Path.GetFileName(raw);
        if (string.IsNullOrWhiteSpace(leaf) || leaf.EndsWith(".", StringComparison.Ordinal)
            || leaf.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
            throw new ArgumentException("Choose a valid DXF file name.");
        if (Path.GetExtension(raw).Length == 0)
            raw += ".dxf";
        if (!string.Equals(Path.GetExtension(raw), ".dxf", StringComparison.OrdinalIgnoreCase))
            throw new ArgumentException("The export file must have a .dxf extension.");
        string result = Path.GetFullPath(Path.IsPathRooted(raw) ? raw : Path.Combine(folder, raw));
        foreach (string source in openDrawings)
        {
            if (!string.IsNullOrEmpty(source) && string.Equals(result, Path.GetFullPath(source), StringComparison.OrdinalIgnoreCase))
                throw new IOException("This is an open drawing. Choose another file name.");
        }
        if (Directory.Exists(result) || !Directory.Exists(Path.GetDirectoryName(result)))
            throw new IOException("Choose a file in an existing folder.");
        return result;
    }

    internal static void Write(string path, bool replace, Action<string> writer)
    {
        string folder = Path.GetDirectoryName(path) ?? throw new IOException("Missing output folder.");
        string stage = Path.Combine(folder, "SB-" + Guid.NewGuid().ToString("N") + ".dxf");
        try
        {
            writer(stage);
            Verify(stage);
            // If a different file appeared since the dialog, Move without overwrite refuses it.
            if (replace)
                File.Replace(stage, path, null);
            else
                File.Move(stage, path);
        }
        finally
        {
            try { if (File.Exists(stage)) File.Delete(stage); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    private static void Verify(string stage)
    {
        using FileStream stream = File.OpenRead(stage);
        int needed = (int)Math.Min(stream.Length, 128L);
        byte[] tail = new byte[needed];
        stream.Seek(-needed, SeekOrigin.End);
        int offset = 0;
        while (offset < needed)
        {
            int read = stream.Read(tail, offset, needed - offset);
            if (read == 0) break;
            offset += read;
        }
        string[] lines = Encoding.ASCII.GetString(tail, 0, offset).TrimEnd().Split('\n');
        if (lines.Length < 2 || lines[lines.Length - 2].Trim() != "0" || lines[lines.Length - 1].Trim() != "EOF")
            throw new InvalidDataException("The writer returned an incomplete DXF. No export was published.");
    }
}

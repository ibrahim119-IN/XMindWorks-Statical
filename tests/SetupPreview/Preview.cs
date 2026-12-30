using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Windows.Forms;

namespace StaticalBuilder.Setup;

// Render only. Never start the installer, create a destination or change a profile.
internal static class Preview
{
    [STAThread]
    private static void Main(string[] args)
    {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        var location = new Destination(@"C:\Users\Engineer\AppData\Roaming\Autodesk\ApplicationPlugins", false);
        using var form = new SetupWindow(location, false);
        static void Realize(Control c)
        {
            _ = c.Handle;
            foreach (Control child in c.Controls) Realize(child);
        }
        Realize(form);
        form.PerformLayout();
        using var image = new Bitmap(form.Width,form.Height);
        form.DrawToBitmap(image, new Rectangle(0,0,form.Width,form.Height));
        image.Save(Path.GetFullPath(args[0]), ImageFormat.Png);
        Console.WriteLine("Setup form rendered without installing.");
    }
}

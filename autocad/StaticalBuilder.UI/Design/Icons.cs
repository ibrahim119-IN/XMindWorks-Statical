using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace StaticalBuilder.UI;

internal static class Icons
{
    private static ImageSource? appMark;

    internal static ImageSource AppMark()
    {
        if (appMark is not null) return appMark;
        using Stream? stream = typeof(Icons).Assembly
            .GetManifestResourceStream("StaticalBuilder.UI.Design.xmindworks-badge.png");
        if (stream is not null)
        {
            var bmp = new BitmapImage();
            bmp.BeginInit();
            bmp.StreamSource = stream;
            bmp.CacheOption = BitmapCacheOption.OnLoad;
            bmp.DecodePixelWidth = 64;
            bmp.EndInit();
            bmp.Freeze();
            appMark = bmp;
            return bmp;
        }
        var g = new DrawingGroup();
        using (DrawingContext c = g.Open())
        {
            c.DrawRoundedRectangle(new SolidColorBrush(Color.FromRgb(0x11, 0x2C, 0x40)), null, new Rect(0, 0, 32, 32), 6, 6);
            c.DrawGeometry(null, new Pen(Brushes.White, 2.4),
                Geometry.Parse("M6 25V10H16V25 M16 10V6H26V25 M6 17H26"));
            c.DrawLine(new Pen(new SolidColorBrush(Color.FromRgb(0xB5, 0x22, 0x32)), 3), new Point(3, 26), new Point(29, 26));
        }
        g.Freeze();
        appMark = Frozen(g);
        return appMark;
    }

    internal static ImageSource Tool(BuilderTool tool, bool small)
    {
        var group = new DrawingGroup();
        using (DrawingContext c = group.Open())
        {
            c.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, 32, 32));
            c.DrawGeometry(null, Stroke(Theme.Ink, small ? 2.4 : 1.6), Geometry.Parse(tool.Lines));
            c.DrawGeometry(null, Stroke(Theme.Accent, small ? 2.8 : 2.1), Geometry.Parse(tool.Accent));
        }
        group.Freeze();
        return Frozen(group);
    }

    private static Pen Stroke(Brush brush, double width) => new(brush, width)
    {
        LineJoin = PenLineJoin.Round, StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round
    };

    private static DrawingImage Frozen(DrawingGroup data)
    {
        var icon = new DrawingImage(data);
        icon.Freeze();
        return icon;
    }
}

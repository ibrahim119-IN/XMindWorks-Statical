using System.Collections;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.Loader;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

// Draw a reference card from the shipped WPF icon factory, texts and menu data.
// No AutoCAD UI or AutoCAD process is involved in this test.
internal static class Program
{
    private const BindingFlags Static = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    private static object Field(object obj,string prop) => obj.GetType().GetProperty(prop)!.GetValue(obj)!;
    private static SolidColorBrush Solid(string color) => new((Color)ColorConverter.ConvertFromString(color));

    [STAThread]
    private static void Main(string[] args)
    {
        string folder = Path.GetFullPath(args[0]);
        string target = Path.GetFullPath(args[1]);
        Directory.CreateDirectory(target);
        AssemblyLoadContext.Default.LoadFromAssemblyPath(Path.Combine(folder, "StaticalBuilder.dll"));
        Assembly ui=AssemblyLoadContext.Default.LoadFromAssemblyPath(Path.Combine(folder, "StaticalBuilder.UI.dll"));
        Type Get(string name) => ui.GetType("StaticalBuilder."+name,true)!;
        var panels=(IEnumerable)Get("UI.BuilderTools").GetField("Panels",Static)!.GetValue(null)!;
        var draw=Get("UI.Icons").GetMethod("Tool",Static)!;
        var mark=(ImageSource)Get("UI.Icons").GetMethod("AppMark",Static)!.Invoke(null,null)!;
        foreach(bool dark in new[]{true,false})
        {
            Get("ThemeOverride").GetField("Dark",Static)!.SetValue(null,dark);
            Get("Theme").GetMethod("Apply",Static)!.Invoke(null,null);
            var visual=new DrawingVisual();
            var bg=Solid(dark?"#152B34":"#F5F8F8");
            var fg=Solid(dark?"#F7FBFC":"#162D34");
            var accent=Solid(dark?"#71DECA":"#076B63");
            var label=Solid(dark?"#C4D3D9":"#4C6269");
            var box=Solid(dark?"#213944":"#FFFFFF");
            const int width=1180,height=430;
            int seen=0;
            using (var dc=visual.RenderOpen())
            {
                void Text(string text,double x,double y,double size,Brush brush,bool bold=false,string family="Segoe UI")
                {
                    var typeface=new Typeface(new FontFamily(family),FontStyles.Normal,bold?FontWeights.SemiBold:FontWeights.Normal,FontStretches.Normal);
                    dc.DrawText(new FormattedText(text,CultureInfo.InvariantCulture,FlowDirection.LeftToRight,typeface,size,brush,1.0),new Point(x,y));
                }
                dc.DrawRectangle(bg,null,new Rect(0,0,width,height));
                dc.DrawImage(mark,new Rect(28,18,42,42));
                Text("Statical Builder",86,17,28,fg,true);
                Text("AUTOCAD   /   COMMAND REFERENCE",884,30,15,label,true);
                void Arabic(string message,double right,double y)
                {
                    var text = new FormattedText(message,CultureInfo.GetCultureInfo("ar-EG"),FlowDirection.RightToLeft,
                        new Typeface("Segoe UI"),15,fg,1.0);
                    dc.DrawText(text,new Point(right,y));
                }
                dc.DrawLine(new Pen(label,0.5),new Point(28,72),new Point(1152,72));
                int section=0;
                foreach(object panel in panels)
                {
                    int y=section==0?112:244;
                    int i=section==2?4:section==3?5:0;
                    Text((string)Field(panel,"Title"),28+i*162,y-31,17,accent,true);
                    section++;
                    foreach (object spec in (IEnumerable)Field(panel,"Tools"))
                    {
                        int x=28+i++*162;
                        if(x+152>width)throw new InvalidOperationException("Card overflow");
                        var icon=(ImageSource)draw.Invoke(null,new[]{spec,(object)false})!;
                        var small=(ImageSource)draw.Invoke(null,new[]{spec,(object)true})!;
                        if(!icon.IsFrozen||icon.Width!=32||small.Height!=32||!small.IsFrozen)throw new InvalidDataException("Unexpected icon geometry");
                        seen++;
                        dc.DrawRoundedRectangle(box,null,new Rect(x,y,152,86),6,6);
                        dc.DrawImage(icon,new Rect(x+10,y+11,29,29));
                        Text((string)Field(spec,"Label"),x+44,y+15,13.3,fg,true);
                        Text((string)Field(spec,"Command"),x+12,y+50,15.2,label,false,"Consolas");
                    }
                }
                if (seen!=14) throw new InvalidDataException("Expected fourteen UI tools.");
                Text("SBDXF",28,348,16,accent,true,"Consolas");
                Arabic("الرسم كاملًا بالقواعد والبلوكات، بنفس وحدة الرسم",551,345);
                Text("SBETABSOUT",596,348,16,accent,true,"Consolas");
                Arabic("هندسة التحليل بالمتر، من غير حدود القواعد",1150,345);
                dc.DrawLine(new Pen(label,0.5),new Point(28,382),new Point(1152,382));
                Text("SBSET   ·   Edit a selection                SBDETAILS   ·   Last messages",28,395,14,label,false,"Consolas");
                Text("AutoCAD 2018–2027   /   Windows x64",904,394,14,label,true);
            }
            var bmp=new RenderTargetBitmap(width*2,height*2,192,192,PixelFormats.Pbgra32);
            bmp.Render(visual);
            var encoder=new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bmp));
            using var output=File.Create(Path.Combine(target,dark?"Commands-dark.png":"Commands-light.png"));
            encoder.Save(output);
            Console.WriteLine((dark?"Dark":"Light")+" theme, "+seen+" icons rendered in both sizes from the R26 assembly.");
        }
    }
}

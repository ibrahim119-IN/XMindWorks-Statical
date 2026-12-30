using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;

internal static class Program
{
    private const BindingFlags Hidden = BindingFlags.NonPublic | BindingFlags.Static;
    private static object Read(object target,string name) =>
        target.GetType().GetProperty(name)!.GetValue(target) ?? throw new InvalidDataException(name);
    private static IEnumerable<object> Items(object target, string name) =>
        ((IEnumerable)Read(target,name)).Cast<object>();

    private static IEnumerable<object> Buttons(object source)
    {
        foreach(var item in Items(source,"Items"))
        {
            if(item.GetType().Name=="RibbonButton")yield return item;
            if(item.GetType().Name=="RibbonRowPanel" || item.GetType().Name=="RibbonSplitButton")
                foreach(var button in Buttons(item))yield return button;
        }
    }

    [STAThread]
    public static void Main(string[] args)
    {
        string folder=Path.GetFullPath(args[0]);
        string acad=Path.GetFullPath(args[1]);
        AssemblyLoadContext.Default.Resolving += (ctx, name) =>
        {
            string file=Path.Combine(acad,name.Name+".dll");
            return File.Exists(file) ? ctx.LoadFromAssemblyPath(file) : null;
        };
        var ctx=AssemblyLoadContext.Default;
        ctx.LoadFromAssemblyPath(Path.Combine(folder,"StaticalBuilder.dll"));
        var app=ctx.LoadFromAssemblyPath(Path.Combine(folder,"StaticalBuilder.UI.dll"));
        var windowLib=ctx.LoadFromAssemblyPath(Path.Combine(acad,"AdWindows.dll"));
        var ribbon=Activator.CreateInstance(windowLib.GetType("Autodesk.Windows.RibbonControl",true)!)!;
        var hook=app.GetType("StaticalBuilder.UI.StructureRibbon",true)!;
        var ensure=hook.GetMethod("Ensure",Hidden)!;
        app.GetType("StaticalBuilder.ThemeOverride",true)!.GetField("Dark",Hidden)!.SetValue(null,true);
        var errors=new List<Exception>();
        var onError=new Action<Exception>(errors.Add);
        // Repeat to model workspace refresh. A tab or button must not be duplicated.
        for(int i=0;i<2;i++)ensure.Invoke(null,new object[]{ribbon,onError});
        var tab=Items(ribbon,"Tabs").Single(t=>Read(t,"Title").ToString()=="XMindWorks Statical");
        var panels=Items(tab,"Panels").Select(p=>Read(p,"Source")).ToArray();
        var buttons=panels.SelectMany(Buttons).ToArray();
        var ids=buttons.Select(b=>Read(b,"Id").ToString()).ToList();
        Console.WriteLine("Control: "+ribbon.GetType().FullName+" "+windowLib.GetName().Version);
        Console.WriteLine("Panels: "+string.Join(", ",panels.Select(p=>Read(p,"Title"))));
        Console.WriteLine("Buttons: "+string.Join(", ",buttons.Select(b=>Read(b,"Text"))));
        if (panels.Length!=4 || ids.Distinct().Count()!=18 || buttons.Length!=18 || errors.Count!=0)throw new InvalidDataException("Wrong ribbon layout");
        foreach(var button in buttons)
        {
            var tip=Read(button,"ToolTip");
            string id=Read(button,"Id").ToString()!;
            if(!id.EndsWith("_"+Read(tip,"Command"),StringComparison.Ordinal))throw new InvalidDataException(id);
            _=Read(button,"CommandHandler");
            _=Read(button,"Image");
            _=Read(button,"LargeImage");
        }
        app.GetType("StaticalBuilder.ThemeOverride",true)!.GetField("Dark",Hidden)!.SetValue(null,false);
        app.GetType("StaticalBuilder.Theme",true)!.GetMethod("Apply",Hidden)!.Invoke(null,null);
        hook.GetMethod("Detach",Hidden)!.Invoke(null,null);
        Console.WriteLine("PASS. One tab after two calls, labels, handlers, tooltips, icons and theme change checked. No button clicked.");
    }
}

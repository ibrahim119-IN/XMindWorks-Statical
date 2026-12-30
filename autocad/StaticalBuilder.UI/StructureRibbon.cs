using System;
using System.Collections.Generic;
using System.Windows.Controls;
using System.Windows.Input;
using Autodesk.Windows;
using Application = Autodesk.AutoCAD.ApplicationServices.Core.Application;

namespace StaticalBuilder.UI;

internal static class StructureRibbon
{
    internal const string TabId = "XMINDWORKS_STATICAL";
    private static readonly List<(RibbonItem Item, BuilderTool Spec)> icons = new();

    internal static void Ensure(RibbonControl ribbon, Action<Exception> report)
    {
        foreach (RibbonTab other in ribbon.Tabs)
            if (other.Id == TabId) return;

        var tab = new RibbonTab { Id = TabId, Title = CommandCatalog.Product };
        icons.Clear();
        foreach (var panel in BuilderTools.Panels)
        {
            var source = new RibbonPanelSource { Title = panel.Title };
            var column = new RibbonRowPanel();
            foreach (var tool in panel.Tools)
            {
                if (tool.Items is { Length: > 0 } children)
                {
                    if (column.Items.Count > 0)
                    {
                        source.Items.Add(column);
                        column = new RibbonRowPanel();
                    }
                    source.Items.Add(new RibbonSeparator { SeparatorStyle = RibbonSeparatorStyle.Line });
                    var menu = new RibbonSplitButton
                    {
                        Id = TabId + "_" + tool.Command,
                        Text = tool.Label,
                        ShowText = true,
                        ShowImage = true,
                        IsSplit = false,
                        IsSynchronizedWithCurrentItem = false,
                        ListStyle = RibbonSplitButtonListStyle.Descriptive,
                        Size = RibbonItemSize.Large,
                        Orientation = Orientation.Vertical,
                        ToolTip = new RibbonToolTip { Title = tool.Label, Content = tool.Tip }
                    };
                    icons.Add((menu, tool));
                    foreach (var sub in children)
                    {
                        var item = new RibbonButton
                        {
                            Id = TabId + "_" + sub.Command,
                            Text = sub.Label,
                            Description = sub.Tip,
                            ShowText = true,
                            ShowImage = true,
                            Size = RibbonItemSize.Large,
                            Orientation = Orientation.Horizontal,
                            ToolTip = new RibbonToolTip { Title = sub.Label, Content = sub.Tip, Command = sub.Command },
                            CommandHandler = new Start(sub.Command, report)
                        };
                        icons.Add((item, sub));
                        menu.Items.Add(item);
                    }
                    source.Items.Add(menu);
                    continue;
                }
                var button = new RibbonButton
                {
                    Id = TabId + "_" + tool.Command,
                    Text = tool.Label,
                    ShowText = true,
                    ShowImage = true,
                    Size = tool.Compact ? RibbonItemSize.Standard : RibbonItemSize.Large,
                    Orientation = tool.Compact ? Orientation.Horizontal : Orientation.Vertical,
                    ToolTip = new RibbonToolTip { Title = tool.Label, Content = tool.Tip, Command = tool.Command },
                    CommandHandler = new Start(tool.Command, report)
                };
                icons.Add((button, tool));
                if (tool.Compact)
                {
                    if (column.Items.Count != 0) column.Items.Add(new RibbonRowBreak());
                    column.Items.Add(button);
                }
                else source.Items.Add(button);
            }
            if (column.Items.Count > 0) source.Items.Add(column);
            tab.Panels.Add(new RibbonPanel { Source = source });
        }
        Tint();
        Theme.ModeChanged -= Tint;
        Theme.ModeChanged += Tint;
        ribbon.Tabs.Add(tab);
    }

    private static void Tint()
    {
        foreach (var (item, spec) in icons)
        {
            item.Image = Icons.Tool(spec, true);
            item.LargeImage = Icons.Tool(spec, false);
        }
    }

    internal static void Detach()
    {
        Theme.ModeChanged -= Tint;
        icons.Clear();
    }

    internal static void Run(string command, Action<Exception> report)
    {
        try
        {
            var doc = Application.DocumentManager.MdiActiveDocument;
            if (doc is null) return;
            if (command == CommandCatalog.Properties)
            {
                UiApplication.Current?.OpenPalette();
                return;
            }
            // Do not clear the pick-first selection when a tool is started from idle.
            bool idle = string.IsNullOrEmpty(Convert.ToString(Application.GetSystemVariable("CMDNAMES")));
            doc.SendStringToExecute((idle ? string.Empty : "\u0003\u0003") + "_" + command + " ", true, false, true);
        }
        catch (Exception error) { report(error); }
    }

    private sealed class Start(string name, Action<Exception> report) : ICommand
    {
        public event EventHandler? CanExecuteChanged { add { } remove { } }
        public bool CanExecute(object? parameter) => Application.DocumentManager.MdiActiveDocument is not null;
        public void Execute(object? parameter) => Run(name, report);
    }
}

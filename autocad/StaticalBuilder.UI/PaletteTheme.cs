using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;

namespace StaticalBuilder.UI;

/// <summary>
/// The palette's view of the shared design tokens of <see cref="Theme"/> (StaticalBuilder), which owns every colour,
/// the dark and light detection and the "Tok.Name" resource copies, and the palette's own control styles (the row label and
/// the bare TextBox inside a row box). The palette must repaint in place when AutoCAD switches theme, so it holds unfrozen
/// live brushes here, one per token it uses, and <see cref="Apply"/> only writes their <c>.Color</c> from the theme: every
/// element that holds one repaints and nothing is rebuilt. They are shared and must stay unfrozen: styles reach them through
/// a <see cref="System.Windows.Data.Binding"/> (<see cref="Of"/>), since a brush set straight into a sealed style is frozen.
/// Everything here runs on the UI thread of AutoCAD (the first access is the SizePalette constructor).
/// </summary>
internal static class PaletteTheme
{
    /// <summary>The literal the core sends for a field whose objects disagree; the TextBox style italicises it.</summary>
    internal const string Varies = "*VARIES*";
    internal const double FontSize = Theme.BodySize;
    internal const double SmallFontSize = Theme.LabelSize;

    internal static FontFamily Font => Theme.Ui;

    // Live brushes of the tokens the palette uses; names follow Theme (design tokens.json).
    internal static readonly SolidColorBrush Surface = Live();
    internal static readonly SolidColorBrush Field = Live();
    internal static readonly SolidColorBrush FieldHover = Live();
    internal static readonly SolidColorBrush FieldFocus = Live();
    internal static readonly SolidColorBrush Border = Live();
    internal static readonly SolidColorBrush BorderStrong = Live();
    internal static readonly SolidColorBrush Hairline = Live();
    internal static readonly SolidColorBrush Ink = Live();
    internal static readonly SolidColorBrush InkMuted = Live();
    internal static readonly SolidColorBrush InkDisabled = Live();
    internal static readonly SolidColorBrush Accent = Live();
    internal static readonly SolidColorBrush Guide = Live();
    internal static readonly SolidColorBrush GuideWash = Live();
    internal static readonly SolidColorBrush Error = Live();

    private static SolidColorBrush Live() => new(Colors.Gray);

    /// <summary>A binding that hands a style the live brush itself, so the style never freezes it.</summary>
    internal static System.Windows.Data.Binding Of(Brush brush) => new() { Source = brush };

    /// <summary>
    /// A row label: ink-muted, no padding, centred in its row, on a bare template. The stock Label template turns the
    /// text system grey when disabled and a template trigger beats a style setter, so the label has none of it:
    /// the whole field list is dimmed by its opacity and the label stays ink-muted.
    /// </summary>
    internal static readonly Style LabelStyle = BuildLabelStyle();

    /// <summary>
    /// The TextBox inside a row box: no border and no fill of its own (the box around it draws every state),
    /// the theme colours for text, caret and selection, VARIES in italics, dimmed while disabled.
    /// </summary>
    internal static readonly Style TextBoxStyle = BuildTextBoxStyle();

    static PaletteTheme()
    {
        Sync();
    }

    /// <summary>Reads the host palette colour (the shared <see cref="Theme.Apply"/>) and repaints the live brushes. Safe to call again at any time.</summary>
    internal static void Apply()
    {
        Theme.Apply();
        Sync();
    }

    private static void Sync()
    {
        Surface.Color = Theme.Surface.Color;
        Field.Color = Theme.Field.Color;
        FieldHover.Color = Theme.FieldHover.Color;
        FieldFocus.Color = Theme.FieldFocus.Color;
        Border.Color = Theme.Border.Color;
        BorderStrong.Color = Theme.BorderStrong.Color;
        Hairline.Color = Theme.Hairline.Color;
        Ink.Color = Theme.Ink.Color;
        InkMuted.Color = Theme.InkMuted.Color;
        InkDisabled.Color = Theme.InkDisabled.Color;
        Accent.Color = Theme.Accent.Color;
        Guide.Color = Theme.Guide.Color;
        GuideWash.Color = Theme.GuideWash.Color;
        Error.Color = Theme.Error.Color;
    }

    private static Style BuildLabelStyle()
    {
        var style = new Style(typeof(Label));
        style.Setters.Add(new Setter(Control.ForegroundProperty, Of(InkMuted)));
        style.Setters.Add(new Setter(Control.PaddingProperty, new Thickness(0)));
        style.Setters.Add(new Setter(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center));
        style.Setters.Add(new Setter(Control.VerticalContentAlignmentProperty, VerticalAlignment.Center));
        style.Setters.Add(new Setter(Control.TemplateProperty, BuildLabelTemplate()));
        return style;
    }

    // Border and ContentPresenter, no triggers. The content (a TextBlock) inherits the Foreground of the Label.
    private static ControlTemplate BuildLabelTemplate()
    {
        var template = new ControlTemplate(typeof(Label));
        var root = new FrameworkElementFactory(typeof(System.Windows.Controls.Border));
        root.SetValue(System.Windows.Controls.Border.PaddingProperty, new TemplateBindingExtension(Control.PaddingProperty));
        root.SetValue(UIElement.SnapsToDevicePixelsProperty, true);
        var content = new FrameworkElementFactory(typeof(ContentPresenter));
        content.SetValue(FrameworkElement.HorizontalAlignmentProperty,
            new TemplateBindingExtension(Control.HorizontalContentAlignmentProperty));
        content.SetValue(FrameworkElement.VerticalAlignmentProperty,
            new TemplateBindingExtension(Control.VerticalContentAlignmentProperty));
        content.SetValue(ContentPresenter.RecognizesAccessKeyProperty, true);
        root.AppendChild(content);
        template.VisualTree = root;
        return template;
    }

    private static Style BuildTextBoxStyle()
    {
        var style = new Style(typeof(TextBox));
        style.Setters.Add(new Setter(Control.ForegroundProperty, Of(Ink)));
        style.Setters.Add(new Setter(Control.BackgroundProperty, Brushes.Transparent));
        style.Setters.Add(new Setter(Control.BorderThicknessProperty, new Thickness(0)));
        style.Setters.Add(new Setter(Control.PaddingProperty, new Thickness(6, 0, 6, 0)));
        style.Setters.Add(new Setter(Control.VerticalContentAlignmentProperty, VerticalAlignment.Center));
        style.Setters.Add(new Setter(Control.MinHeightProperty, 0.0));
        style.Setters.Add(new Setter(Control.FontFamilyProperty, Theme.Mono));
        style.Setters.Add(new Setter(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Stretch));
        style.Setters.Add(new Setter(TextBoxBase.CaretBrushProperty, Of(Ink)));
        style.Setters.Add(new Setter(TextBoxBase.SelectionBrushProperty, Of(Accent)));
        // A light wash of Accent with Ink on top reads in both themes, VARIES (ink-muted) included.
        style.Setters.Add(new Setter(TextBoxBase.SelectionOpacityProperty, 0.25));
        style.Setters.Add(new Setter(TextBoxBase.SelectionTextBrushProperty, Of(Ink)));
        style.Setters.Add(new Setter(Control.TemplateProperty, BuildTextBoxTemplate()));
        // The disabled trigger comes last, so it wins over the VARIES colour.
        var varies = new Trigger { Property = TextBox.TextProperty, Value = Varies };
        varies.Setters.Add(new Setter(Control.FontStyleProperty, FontStyles.Italic));
        varies.Setters.Add(new Setter(Control.ForegroundProperty, Of(InkMuted)));
        style.Triggers.Add(varies);
        var disabled = new Trigger { Property = UIElement.IsEnabledProperty, Value = false };
        disabled.Setters.Add(new Setter(Control.ForegroundProperty, Of(InkDisabled)));
        style.Triggers.Add(disabled);
        return style;
    }

    // A bare template: a hit-testable surface around the content host and nothing else. The stock template
    // changes its border on hover and focus and fades the whole box when disabled; the row box does all that.
    private static ControlTemplate BuildTextBoxTemplate()
    {
        var template = new ControlTemplate(typeof(TextBox));
        var root = new FrameworkElementFactory(typeof(System.Windows.Controls.Border));
        root.SetValue(System.Windows.Controls.Border.BackgroundProperty,
            new TemplateBindingExtension(Control.BackgroundProperty));
        root.SetValue(UIElement.SnapsToDevicePixelsProperty, true);
        var host = new FrameworkElementFactory(typeof(ScrollViewer), "PART_ContentHost");
        host.SetValue(UIElement.FocusableProperty, false);
        host.SetValue(ScrollViewer.HorizontalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
        host.SetValue(ScrollViewer.VerticalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
        host.SetValue(Control.PaddingProperty, new TemplateBindingExtension(Control.PaddingProperty));
        host.SetValue(Control.VerticalContentAlignmentProperty,
            new TemplateBindingExtension(Control.VerticalContentAlignmentProperty));
        root.AppendChild(host);
        template.VisualTree = root;
        return template;
    }
}

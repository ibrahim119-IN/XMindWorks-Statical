using System;
using System.Globalization;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Markup;

namespace StaticalBuilder.UI;

/// <summary>
/// The look of the palette ComboBox, as one XAML string parsed once (code only, no XAML file in the project).
/// The box itself is drawn by the row wrapper (SizePalette.ApplyBoxState); this template is a transparent
/// ToggleButton over the box with a chevron, the selected text, and a popup in the same colours as the boxes.
/// Colours are DynamicResource references to the "Tok." keys of <see cref="Theme.Resources"/>, which the
/// palette merges into its root, so a theme switch recolours an open popup too. The popup is a separate window:
/// the styles are also set explicitly on each ComboBox (Style and ItemContainerStyle), never found implicitly.
/// The class stays System.Windows.Controls.ComboBox, so the handlers of the palette are not involved.
/// </summary>
internal static class ComboStyle
{
    // Font and size in the item style match PaletteTheme (Segoe UI 12): a popup item should not depend on inheritance.
    private const string ItemXaml = """
      <Style x:Key="Tok.ComboItem" TargetType="ComboBoxItem">
        <Setter Property="OverridesDefaultStyle" Value="True"/>
        <Setter Property="FocusVisualStyle" Value="{x:Null}"/>
        <Setter Property="SnapsToDevicePixels" Value="True"/>
        <Setter Property="FontFamily" Value="Segoe UI"/>
        <Setter Property="FontSize" Value="12"/>
        <Setter Property="Foreground" Value="{DynamicResource Tok.Ink}"/>
        <Setter Property="HorizontalContentAlignment" Value="Left"/>
        <Setter Property="VerticalContentAlignment" Value="Center"/>
        <Setter Property="Template">
          <Setter.Value>
            <ControlTemplate TargetType="ComboBoxItem">
              <Border x:Name="Bd" Height="24" Background="Transparent" SnapsToDevicePixels="True">
                <Grid>
                  <Border x:Name="Mark" Width="2" HorizontalAlignment="Left"
                          Background="{DynamicResource Tok.Accent}" Visibility="Collapsed"/>
                  <ContentPresenter Margin="6,0,6,0" HorizontalAlignment="Left" VerticalAlignment="Center"/>
                </Grid>
              </Border>
              <ControlTemplate.Triggers>
                <DataTrigger Binding="{Binding Content, RelativeSource={RelativeSource Self}}" Value="*VARIES*">
                  <Setter Property="FontStyle" Value="Italic"/>
                  <Setter Property="Foreground" Value="{DynamicResource Tok.InkMuted}"/>
                </DataTrigger>
                <Trigger Property="IsHighlighted" Value="True">
                  <Setter TargetName="Bd" Property="Background" Value="{DynamicResource Tok.FieldHover}"/>
                </Trigger>
                <Trigger Property="IsSelected" Value="True">
                  <Setter Property="Foreground" Value="{DynamicResource Tok.Accent}"/>
                  <Setter TargetName="Mark" Property="Visibility" Value="Visible"/>
                </Trigger>
                <Trigger Property="IsEnabled" Value="False">
                  <Setter Property="Foreground" Value="{DynamicResource Tok.InkDisabled}"/>
                </Trigger>
              </ControlTemplate.Triggers>
            </ControlTemplate>
          </Setter.Value>
        </Setter>
      </Style>
    """;

    // The toggle is a transparent surface over the whole box (it takes the click) with the chevron on its right.
    private const string ToggleXaml = """
                <ToggleButton x:Name="Toggle" Focusable="False" ClickMode="Press"
                              IsChecked="{Binding Path=IsDropDownOpen, Mode=TwoWay, RelativeSource={RelativeSource TemplatedParent}}">
                  <ToggleButton.Template>
                    <ControlTemplate TargetType="ToggleButton">
                      <Border Background="Transparent">
                        <Path x:Name="Chevron" Data="M0,0 L3,3.5 L6,0" Width="6" Height="4" Margin="0,0,8,0"
                              HorizontalAlignment="Right" VerticalAlignment="Center"
                              Stroke="{DynamicResource Tok.InkMuted}" StrokeThickness="1.4"
                              StrokeStartLineCap="Round" StrokeEndLineCap="Round" StrokeLineJoin="Round"/>
                      </Border>
                      <ControlTemplate.Triggers>
                        <Trigger Property="IsEnabled" Value="False">
                          <Setter TargetName="Chevron" Property="Stroke" Value="{DynamicResource Tok.InkDisabled}"/>
                        </Trigger>
                      </ControlTemplate.Triggers>
                    </ControlTemplate>
                  </ToggleButton.Template>
                </ToggleButton>
    """;

    private const string ComboOpenXaml = """
      <Style x:Key="Tok.Combo" TargetType="ComboBox">
        <Setter Property="OverridesDefaultStyle" Value="True"/>
        <Setter Property="FocusVisualStyle" Value="{x:Null}"/>
        <Setter Property="SnapsToDevicePixels" Value="True"/>
        <Setter Property="Foreground" Value="{DynamicResource Tok.Ink}"/>
        <Setter Property="Background" Value="Transparent"/>
        <Setter Property="BorderThickness" Value="0"/>
        <Setter Property="HorizontalContentAlignment" Value="Left"/>
        <Setter Property="VerticalContentAlignment" Value="Center"/>
        <Setter Property="MaxDropDownHeight" Value="240"/>
        <Setter Property="ScrollViewer.HorizontalScrollBarVisibility" Value="Disabled"/>
        <Setter Property="ScrollViewer.VerticalScrollBarVisibility" Value="Auto"/>
        <Setter Property="ScrollViewer.CanContentScroll" Value="True"/>
        <Setter Property="Template">
          <Setter.Value>
            <ControlTemplate TargetType="ComboBox">
              <Grid>
    """;

    // The selected text, the dropdown (named PART_Popup, which ComboBox looks for) and the template triggers.
    private const string ComboCloseXaml = """
                <ContentPresenter x:Name="ContentSite" IsHitTestVisible="False" Margin="6,0,24,0"
                                  HorizontalAlignment="Left" VerticalAlignment="Center"
                                  Content="{TemplateBinding SelectionBoxItem}"
                                  ContentTemplate="{TemplateBinding SelectionBoxItemTemplate}"
                                  ContentTemplateSelector="{TemplateBinding ItemTemplateSelector}"
                                  ContentStringFormat="{TemplateBinding SelectionBoxItemStringFormat}"/>
                <Popup x:Name="PART_Popup" Placement="Bottom" IsOpen="{TemplateBinding IsDropDownOpen}"
                       AllowsTransparency="True" Focusable="False" PopupAnimation="None">
                  <Grid MinWidth="{TemplateBinding ActualWidth}" MaxHeight="{TemplateBinding MaxDropDownHeight}"
                        SnapsToDevicePixels="True">
                    <!-- A 1 px frame on all four sides, in the token that stands out from the palette in both
                         themes (Tok.Border is too close to the light palette to read on the right and bottom); the
                         1 px gutter on the right and bottom keeps the popup window from cutting those two edges. -->
                    <Border Margin="0,2,1,1" Background="{DynamicResource Tok.Field}" SnapsToDevicePixels="True"
                            UseLayoutRounding="True" BorderBrush="{DynamicResource Tok.BorderStrong}"
                            BorderThickness="1" CornerRadius="3">
                      <ScrollViewer SnapsToDevicePixels="True">
                        <ItemsPresenter KeyboardNavigation.DirectionalNavigation="Contained"/>
                      </ScrollViewer>
                    </Border>
                  </Grid>
                </Popup>
              </Grid>
              <ControlTemplate.Triggers>
                <DataTrigger Binding="{Binding SelectionBoxItem, RelativeSource={RelativeSource Self}}" Value="*VARIES*">
                  <Setter TargetName="ContentSite" Property="TextElement.FontStyle" Value="Italic"/>
                  <Setter TargetName="ContentSite" Property="TextElement.Foreground" Value="{DynamicResource Tok.InkMuted}"/>
                </DataTrigger>
                <Trigger Property="IsEnabled" Value="False">
                  <Setter Property="Foreground" Value="{DynamicResource Tok.InkDisabled}"/>
                  <Setter TargetName="ContentSite" Property="TextElement.Foreground" Value="{DynamicResource Tok.InkDisabled}"/>
                </Trigger>
              </ControlTemplate.Triggers>
            </ControlTemplate>
          </Setter.Value>
        </Setter>
      </Style>
    """;

    private const string Xaml =
        "<ResourceDictionary xmlns=\"http://schemas.microsoft.com/winfx/2006/xaml/presentation\" "
        + "xmlns:x=\"http://schemas.microsoft.com/winfx/2006/xaml\">"
        + ItemXaml + ComboOpenXaml + ToggleXaml + ComboCloseXaml
        + "</ResourceDictionary>";

    /// <summary>The parsed dictionary; merged into the palette root so the keys resolve there.</summary>
    internal static readonly ResourceDictionary Resources = (ResourceDictionary)XamlReader.Parse(Xaml);

    /// <summary>Style of a palette ComboBox (set explicitly on each one).</summary>
    internal static readonly Style Combo = (Style)Resources["Tok.Combo"];

    /// <summary>Style of the items in its dropdown (ItemContainerStyle, set explicitly on each ComboBox).</summary>
    internal static readonly Style Item = (Style)Resources["Tok.ComboItem"];

    /// <summary>
    /// The item template of every palette ComboBox: the item stays the raw choice string (the core's label, which is
    /// what is sent back), the text shown is <see cref="DisplayText"/>. The selected-item box of the style and the
    /// triggers on *VARIES* read the raw item, so they are untouched.
    /// </summary>
    internal static readonly DataTemplate ItemTemplate = BuildItemTemplate();

    private static DataTemplate BuildItemTemplate()
    {
        var text = new FrameworkElementFactory(typeof(TextBlock));
        text.SetBinding(TextBlock.TextProperty, new Binding { Converter = new ChoiceTextConverter() });
        return new DataTemplate { VisualTree = text };
    }

    /// <summary>
    /// A choice label as people read it: CamelCase split into words, the later words in lower case ("RibUnderWall"
    /// shows as "Rib under wall"). Only a lower-case letter followed by a capital starts a new word, so a run of
    /// capitals ("XY"), a name with digits or dashes (the hatch patterns ANSI31, AR-CONC, ISO03W100) and *VARIES* stay
    /// as they are, and a one-word label is unchanged. Display only: the raw label is what the handlers compare and send.
    /// </summary>
    internal static string DisplayText(string raw)
    {
        if (raw.Length < 2 || raw == "*VARIES*")
        {
            return raw;
        }

        var shown = new StringBuilder(raw.Length + 4);
        for (int i = 0; i < raw.Length; i++)
        {
            char c = raw[i];
            bool nextLower = i + 1 < raw.Length && char.IsLower(raw[i + 1]);
            bool starts = i > 0 && char.IsUpper(c) && char.IsLower(raw[i - 1]);
            if (starts)
            {
                shown.Append(' ');
                shown.Append(nextLower ? char.ToLower(c, CultureInfo.InvariantCulture) : c);
            }
            else
            {
                shown.Append(c);
            }
        }

        return shown.ToString();
    }

    private sealed class ChoiceTextConverter : IValueConverter
    {
        public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture) =>
            value is string raw ? DisplayText(raw) : value;

        public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture) =>
            throw new NotSupportedException();
    }
}

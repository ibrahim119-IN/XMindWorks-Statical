using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Windows.Forms;

namespace StaticalBuilder.Setup;

internal sealed class SetupWindow : Form
{
    private readonly Destination destination;
    private readonly Button install, remove, close;
    private readonly Label status, badgeLabel;
    private readonly RoundedPanel badgePill;

    // Official XMindWorks Toolkit Palette
    private static readonly Color Navy = Color.FromArgb(0x11, 0x2C, 0x40);
    private static readonly Color NavyDivider = Color.FromArgb(0x37, 0x50, 0x62);
    private static readonly Color IceText = Color.FromArgb(0xC2, 0xD7, 0xE5);
    private static readonly Color IceMuted = Color.FromArgb(0xB6, 0xD0, 0xDF);
    private static readonly Color Ink = Color.FromArgb(0x14, 0x2C, 0x43);
    private static readonly Color Subtle = Color.FromArgb(0x50, 0x65, 0x7A);
    private static readonly Color Accent = Color.FromArgb(0x08, 0x65, 0xA5);
    private static readonly Color AccentHover = Color.FromArgb(0x03, 0x58, 0x8F);
    private static readonly Color BrandRed = Color.FromArgb(0xB5, 0x22, 0x32);
    private static readonly Color SurfaceCard = Color.FromArgb(0xF6, 0xF8, 0xFB);
    private static readonly Color CardBorder = Color.FromArgb(0xD6, 0xE2, 0xEF);
    private static readonly Color InfoBg = Color.FromArgb(0xEE, 0xF5, 0xF8);
    private static readonly Color InfoInk = Color.FromArgb(0x30, 0x4E, 0x66);
    private static readonly Color FooterBg = Color.FromArgb(0xF9, 0xFB, 0xFC);
    private static readonly Color LineColor = Color.FromArgb(0xD8, 0xE0, 0xE8);

    internal SetupWindow(Destination place, bool uninstall)
    {
        destination = place;
        Text = "XMindWorks Statical  |  Setup";
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        AutoScaleMode = AutoScaleMode.Dpi;
        AutoScaleDimensions = new SizeF(96F, 96F);
        FormBorderStyle = FormBorderStyle.FixedDialog;
        StartPosition = FormStartPosition.CenterScreen;
        MaximizeBox = false;
        MinimizeBox = false;
        BackColor = Color.White;
        ClientSize = new Size(760, 488);
        Font = new Font("Segoe UI", 9.5F);
        DoubleBuffered = true;

        // ---- Left XMindWorks Navy Sidebar (226 px) ----
        var sidebar = new Panel { BackColor = Navy, Bounds = new Rectangle(0, 0, 226, 488) };
        Controls.Add(sidebar);

        var logoCard = new RoundedPanel(10, Color.White, Color.White) { Bounds = new Rectangle(22, 26, 72, 54) };
        var markImage = LoadEmbeddedMark();
        if (markImage != null)
        {
            logoCard.Controls.Add(new PictureBox
            {
                Bounds = new Rectangle(7, 5, 58, 44),
                Image = markImage,
                SizeMode = PictureBoxSizeMode.Zoom,
                BackColor = Color.Transparent
            });
        }
        sidebar.Controls.Add(logoCard);

        sidebar.Controls.Add(LabelAt(22, 92, 186, 32, "XMindWorks", 17F, Color.White, FontStyle.Bold));
        sidebar.Controls.Add(LabelAt(22, 125, 186, 22, "Statical for AutoCAD", 10.5F, IceText));
        sidebar.Controls.Add(new Panel { BackColor = NavyDivider, Bounds = new Rectangle(22, 162, 182, 1) });

        // Sidebar feature highlights
        sidebar.Controls.Add(LabelAt(22, 182, 182, 22, "•  AutoCAD 2018 – 2027", 9.2F, IceText));
        sidebar.Controls.Add(LabelAt(22, 210, 182, 22, "•  Windows x64  ·  Offline", 9.2F, IceText));
        sidebar.Controls.Add(LabelAt(22, 238, 182, 22, "•  20 Structural Commands", 9.2F, IceText));
        sidebar.Controls.Add(LabelAt(22, 266, 182, 22, "•  Full DXF & ETABS Export", 9.2F, IceText));

        // Sidebar red signature bar + footer
        sidebar.Controls.Add(new Panel { BackColor = BrandRed, Bounds = new Rectangle(22, 386, 34, 3) });
        sidebar.Controls.Add(LabelAt(22, 398, 182, 20, "Version 1.1.0", 9.5F, Color.White, FontStyle.Bold));
        sidebar.Controls.Add(LabelAt(22, 421, 182, 19, "Open source  /  GPL-3.0", 8.8F, IceMuted));
        sidebar.Controls.Add(LabelAt(22, 443, 182, 19, "Powered by XMindWorks", 8.8F, IceMuted));

        // ---- Right White Content Canvas (534 px) ----
        int rx = 256;
        int rw = 474;

        Controls.Add(LabelAt(rx, 26, rw, 18, "XMINDWORKS FOR AUTOCAD", 8.5F, Accent, FontStyle.Bold));
        Controls.Add(LabelAt(rx, 46, rw, 36, "XMindWorks Statical Setup", 18.5F, Ink, FontStyle.Bold));
        Controls.Add(LabelAt(rx, 86, rw, 42,
            "Draw intelligent columns, beams, walls, slabs and foundations with live connections, then export Full DXF or ETABS DXF in metres.",
            9.5F, Subtle));

        // Summary Card
        var card = new RoundedPanel(8, SurfaceCard, CardBorder) { Bounds = new Rectangle(rx, 144, rw, 152) };
        Controls.Add(card);

        card.Controls.Add(LabelAt(16, 14, 240, 22, "AutoCAD 2018 – 2027 (x64)", 10F, Ink, FontStyle.Bold));
        badgePill = new RoundedPanel(6, Color.FromArgb(0xE6, 0xF4, 0xEA), Color.FromArgb(0xCE, 0xEA, 0xD6))
        {
            Bounds = new Rectangle(rw - 116, 13, 100, 24)
        };
        badgeLabel = new Label
        {
            Dock = DockStyle.Fill,
            TextAlign = ContentAlignment.MiddleCenter,
            Font = new Font("Segoe UI", 8.5F, FontStyle.Bold),
            ForeColor = Color.FromArgb(0x13, 0x73, 0x33),
            BackColor = Color.Transparent
        };
        badgePill.Controls.Add(badgeLabel);
        card.Controls.Add(badgePill);

        card.Controls.Add(new Panel { BackColor = CardBorder, Bounds = new Rectangle(16, 48, rw - 32, 1) });
        card.Controls.Add(LabelAt(16, 58, 220, 20, "Ribbon tab & properties", 9F, Subtle));
        card.Controls.Add(LabelAt(240, 58, 218, 20, "XMindWorks Statical", 9F, Ink, FontStyle.Bold));
        card.Controls.Add(LabelAt(16, 84, 220, 20, "Installation scope", 9F, Subtle));
        card.Controls.Add(LabelAt(240, 84, 218, 20, "Current Windows user", 9F, Ink, FontStyle.Bold));

        card.Controls.Add(LabelAt(16, 110, 120, 18, "Bundle folder", 8.5F, Subtle));
        card.Controls.Add(LabelAt(16, 127, rw - 32, 19, DisplayFolder(destination.Folder), 8.5F, Ink));

        // Info Bar
        var infoBar = new RoundedPanel(7, InfoBg, Color.FromArgb(0xD5, 0xE6, 0xF0)) { Bounds = new Rectangle(rx, 314, rw, 56) };
        Controls.Add(infoBar);
        status = LabelAt(14, 9, rw - 28, 38, "Close AutoCAD before installing or removing the bundle.", 9.3F, InfoInk);
        infoBar.Controls.Add(status);

        // Footer Bar
        var footer = new Panel { BackColor = FooterBg, Bounds = new Rectangle(226, 418, 534, 70) };
        footer.Controls.Add(new Panel { BackColor = LineColor, Bounds = new Rectangle(0, 0, 534, 1) });
        Controls.Add(footer);

        close = ActionButton(footer, 30, 86, "Close", FooterBg, Subtle, Color.Transparent);
        remove = ActionButton(footer, 242, 108, "Remove", Color.White, Ink, Color.FromArgb(0xC6, 0xD3, 0xDE));
        install = ActionButton(footer, 362, 142, "Install", Accent, Color.White, Accent);
        install.FlatAppearance.MouseOverBackColor = AccentHover;

        install.Click += (_, _) => Run(false);
        remove.Click += (_, _) => Run(true);
        close.Click += (_, _) => Close();
        CancelButton = close;
        RefreshActions();
        AcceptButton = uninstall && destination.Present ? remove : install;
    }

    private static string DisplayFolder(string fullPath)
    {
        string appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
        if (!string.IsNullOrEmpty(appData) && fullPath.StartsWith(appData, StringComparison.OrdinalIgnoreCase))
            return "%APPDATA%" + fullPath.Substring(appData.Length);
        return fullPath;
    }

    private static Image LoadEmbeddedMark()
    {
        using Stream stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("StaticalBuilder.Setup.xmindworks-mark.png");
        if (stream == null) return null;
        using var img = Image.FromStream(stream);
        return new Bitmap(img);
    }

    private static Label LabelAt(int x, int y, int w, int h, string text, float size, Color color, FontStyle style = FontStyle.Regular) =>
        new Label
        {
            Bounds = new Rectangle(x, y, w, h),
            Text = text,
            Font = new Font("Segoe UI", size, style),
            ForeColor = color,
            BackColor = Color.Transparent,
            UseMnemonic = false,
            AutoEllipsis = true
        };

    private static Button ActionButton(Control parent, int x, int w, string text, Color background, Color ink, Color border)
    {
        var b = new Button
        {
            Bounds = new Rectangle(x, 16, w, 38),
            Text = text,
            Font = new Font("Segoe UI", 9.8F, FontStyle.Bold),
            BackColor = background,
            ForeColor = ink,
            FlatStyle = FlatStyle.Flat,
            Cursor = Cursors.Hand
        };
        if (border == Color.Transparent)
        {
            b.FlatAppearance.BorderSize = 0;
        }
        else
        {
            b.FlatAppearance.BorderSize = 1;
            b.FlatAppearance.BorderColor = border;
        }
        parent.Controls.Add(b);
        return b;
    }

    private void RefreshActions()
    {
        remove.Enabled = destination.Present;
        install.Text = destination.Present ? "Reinstall" : "Install";
        badgeLabel.Text = destination.Present ? "Installed" : "Ready";
        badgePill.SetColors(
            destination.Present ? Color.FromArgb(0xE6, 0xF4, 0xEA) : Color.FromArgb(0xED, 0xF5, 0xFC),
            destination.Present ? Color.FromArgb(0xCE, 0xEA, 0xD6) : Color.FromArgb(0xB9, 0xCE, 0xE4));
        badgeLabel.ForeColor = destination.Present ? Color.FromArgb(0x13, 0x73, 0x33) : Accent;
        install.Enabled = close.Enabled = true;
    }

    private void Run(bool uninstall)
    {
        if (uninstall && MessageBox.Show(this, "Remove XMindWorks Statical from this folder?\n" + destination.Folder,
            Text, MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) != DialogResult.Yes)
            return;
        install.Enabled = remove.Enabled = close.Enabled = false;
        UseWaitCursor = true;
        status.Text = uninstall ? "Checking and removing installed files…" : "Verifying SHA-256 checksums and installing bundle…";
        status.Refresh();
        try
        {
            destination.Apply(uninstall);
            status.Text = uninstall
                ? "XMindWorks Statical removed cleanly."
                : "Installed successfully! Start AutoCAD and open the XMindWorks Statical tab.";
            AcceptButton = close;
        }
        catch (Exception ex)
        {
            status.Text = "The operation could not be completed.";
            MessageBox.Show(this, ex.Message, Text, MessageBoxButtons.OK, MessageBoxIcon.Warning);
        }
        finally
        {
            UseWaitCursor = false;
            RefreshActions();
        }
    }

    private sealed class RoundedPanel : Panel
    {
        private readonly int radius;
        private Color fill;
        private Color border;

        internal RoundedPanel(int r, Color fillColor, Color borderColor)
        {
            radius = r;
            fill = fillColor;
            border = borderColor;
            BackColor = Color.Transparent;
            DoubleBuffered = true;
        }

        internal void SetColors(Color fillColor, Color borderColor)
        {
            fill = fillColor;
            border = borderColor;
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            var rect = new Rectangle(0, 0, Width - 1, Height - 1);
            using var path = RoundedRect(rect, radius);
            using var brush = new SolidBrush(fill);
            using var pen = new Pen(border, 1F);
            e.Graphics.FillPath(brush, path);
            if (border != fill) e.Graphics.DrawPath(pen, path);
        }

        private static GraphicsPath RoundedRect(Rectangle b, int r)
        {
            int d = r * 2;
            var gp = new GraphicsPath();
            gp.AddArc(b.X, b.Y, d, d, 180, 90);
            gp.AddArc(b.Right - d, b.Y, d, d, 270, 90);
            gp.AddArc(b.Right - d, b.Bottom - d, d, d, 0, 90);
            gp.AddArc(b.X, b.Bottom - d, d, d, 90, 90);
            gp.CloseFigure();
            return gp;
        }
    }
}

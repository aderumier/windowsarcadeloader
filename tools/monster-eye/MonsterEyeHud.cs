// Monster Eye 5D: the lost NGUI atlases and fonts of the HUD, drawn again (docs/IMPLEMENTATION.md,
// Monster Eye 5D, "HUD atlases and fonts"). Part of MonsterEyeRebuild (build.sh compiles both).
//
// The HUD's widgets are whole in the readable scenes (level128..130, resources.assets): only
// their pictures were lost, in encrypted sharedassets129..131 (each NGUI atlas: a UIAtlas
// MonoBehaviour, its material and its texture; each NGUI font: a UIFont, its material and its
// texture). lost-objects.tsv's `atlas` rows name the atlases written again, `font` rows the
// fonts. The sprites are drawn here with System.Drawing (mono's libgdiplus) after the cabinet's
// videos, at their widgets' sizes; each font is a bitmap font made from a free system font
// (Noto Sans CJK, DejaVu Sans: SIL OFL / Bitstream Vera licences) with the characters the
// readable labels use.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;

public static partial class MonsterEyeRebuild
{
    /// A sprite of a lost atlas: its name, its size in pixels (the widget's: NGUI's
    /// MakePixelPerfect sizes a widget to its sprite) and its painter. Big plain sprites are drawn
    /// smaller: the widgets stretch them.
    sealed class HudSprite
    {
        public string Name;
        public int W, H;
        public Action<Graphics, int, int> Paint;
        /// a block of other sprites drawn as one picture (the weak point ring's): their rects
        /// inside it
        public byte[] Rgba;
        public Dictionary<string, int[]> Children;
    }

    // ---- painting helpers ----

    static readonly Dictionary<string, FontFamily> families = new Dictionary<string, FontFamily>();

    /// A font family through fontconfig (build.sh adds the game folder's fonts/ to it, so the
    /// HUD's fonts need not be installed); the generic sans serif when it has none.
    static FontFamily Family(string name, FontStyle style = FontStyle.Bold)
    {
        FontFamily f;
        string key = name + "/" + style;
        if (families.TryGetValue(key, out f))
            return f;
        try { f = new FontFamily(name); }
        catch (ArgumentException)
        {
            Console.Error.WriteLine("warning: font {0} not installed, the HUD uses the generic sans serif", name);
            f = FontFamily.GenericSansSerif;
        }
        families[key] = f;
        return f;
    }

    const string Latin = "DejaVu Sans", Cjk = "Noto Sans CJK TC";

    static Color Rgb(int r, int g, int b, int a = 255) { return Color.FromArgb(a, r, g, b); }

    /// A text outline (GraphicsPath) fitted into a rectangle: as tall as it allows, narrowed to
    /// its width, stretched by `wide` (the cabinet's extended display font), aligned by `align`
    /// (-1 left, 0 centre, 1 right).
    static GraphicsPath TextPath(string s, RectangleF r, string family = Latin, FontStyle style = FontStyle.Bold, float wide = 1.15f, int align = 0, float italic = 0)
    {
        var p = new GraphicsPath();
        var fmt = new StringFormat(StringFormat.GenericTypographic) { FormatFlags = StringFormatFlags.MeasureTrailingSpaces };
        p.AddString(s, Family(family, style), (int)style, 100, new PointF(0, 0), fmt);
        RectangleF b = p.GetBounds();
        if (b.Width <= 0 || b.Height <= 0)
            return p;
        float k = Math.Min(r.Height / b.Height, r.Width / (b.Width * wide));
        float w = b.Width * wide * k, h = b.Height * k;
        float x = align < 0 ? r.X : align > 0 ? r.Right - w : r.X + (r.Width - w) / 2;
        float y = r.Y + (r.Height - h) / 2;
        var m = new Matrix();
        m.Translate(x, y);
        m.Shear(-italic, 0);
        m.Scale(wide * k, k);
        m.Translate(-b.X, -b.Y);
        p.Transform(m);
        return p;
    }

    /// Text drawn with a vertical gradient, an outline and a soft shadow.
    static void Text(Graphics g, string s, RectangleF r, Color top, Color bottom, Color outline, float outlineWidth,
        string family = Latin, float wide = 1.15f, int align = 0, float italic = 0, FontStyle style = FontStyle.Bold)
    {
        var p = TextPath(s, r, family, style, wide, align, italic);
        RectangleF b = p.GetBounds();
        if (b.Height <= 0)
            return;
        if (outlineWidth > 0)
            using (var pen = new Pen(outline, outlineWidth * 2) { LineJoin = LineJoin.Round })
                g.DrawPath(pen, p);
        using (var br = new LinearGradientBrush(new RectangleF(b.X, b.Y - 1, b.Width + 1, b.Height + 2), top, bottom, LinearGradientMode.Vertical))
            g.FillPath(br, p);
    }

    /// A horizontal bar's outline: `left` and `right` say each end's shape (0 square, 1 rounded,
    /// 2 slanted with its top further out, 3 slanted with its bottom further out).
    static GraphicsPath Bar(RectangleF r, int left, int right)
    {
        float h = r.Height, s = h * 0.8f;
        var p = new GraphicsPath();
        // top edge left to right, right end, bottom edge right to left, left end
        float tl = left == 2 ? r.Left : left == 3 ? r.Left + s : left == 1 ? r.Left + h / 2 : r.Left;
        float bl = left == 2 ? r.Left + s : left == 3 ? r.Left : left == 1 ? r.Left + h / 2 : r.Left;
        float tr = right == 2 ? r.Right : right == 3 ? r.Right - s : right == 1 ? r.Right - h / 2 : r.Right;
        float br = right == 2 ? r.Right - s : right == 3 ? r.Right : right == 1 ? r.Right - h / 2 : r.Right;
        p.AddLine(tl, r.Top, tr, r.Top);
        if (right == 1)
            p.AddArc(r.Right - h, r.Top, h, h, -90, 180);
        else
            p.AddLine(tr, r.Top, br, r.Bottom);
        p.AddLine(br, r.Bottom, bl, r.Bottom);
        if (left == 1)
            p.AddArc(r.Left, r.Top, h, h, 90, 180);
        else
            p.AddLine(bl, r.Bottom, tl, r.Top);
        p.CloseFigure();
        return p;
    }

    static void Fill(Graphics g, GraphicsPath p, Color top, Color bottom)
    {
        RectangleF b = p.GetBounds();
        using (var br = new LinearGradientBrush(new RectangleF(b.X, b.Y - 1, b.Width + 1, b.Height + 2), top, bottom, LinearGradientMode.Vertical))
            g.FillPath(br, p);
    }

    static void Stroke(Graphics g, GraphicsPath p, Color c, float width)
    {
        using (var pen = new Pen(c, width) { LineJoin = LineJoin.Round })
            g.DrawPath(pen, p);
    }

    /// A gauge's glass: a gradient fill and a white gloss over its top third.
    static void Gauge(Graphics g, RectangleF r, int left, int right, Color top, Color middle, Color bottom)
    {
        var p = Bar(r, left, right);
        using (var br = new LinearGradientBrush(new RectangleF(r.X, r.Y - 1, r.Width, r.Height + 2), top, bottom, LinearGradientMode.Vertical))
        {
            br.InterpolationColors = new ColorBlend { Colors = new[] { top, middle, bottom }, Positions = new[] { 0f, 0.45f, 1f } };
            g.FillPath(br, p);
        }
        var gloss = Bar(new RectangleF(r.X + r.Height * 0.3f, r.Y + r.Height * 0.12f, r.Width - r.Height * 0.6f, r.Height * 0.3f), 1, 1);
        using (var br = new LinearGradientBrush(gloss.GetBounds(), Rgb(255, 255, 255, 150), Rgb(255, 255, 255, 20), LinearGradientMode.Vertical))
            g.FillPath(br, gloss);
    }

    /// A soft glow: an ellipse fading from `c` at its centre (`core` of the radius full) out.
    static void Glow(Graphics g, RectangleF r, Color c, float core = 0.2f)
    {
        var p = new GraphicsPath();
        p.AddEllipse(r);
        using (var br = new PathGradientBrush(p))
        {
            br.CenterColor = c;
            br.SurroundColors = new[] { Color.FromArgb(0, c) };
            br.Blend = new Blend { Factors = new[] { 0f, 0.35f, 1f, 1f }, Positions = new[] { 0f, 0.5f, 1f - core, 1f } };
            g.FillPath(br, p);
        }
    }

    /// A band fading out at both ends (the credits' and continue screens' backgrounds).
    static void Band(Graphics g, int w, int h, Color c, float fade = 0.25f)
    {
        using (var br = new LinearGradientBrush(new RectangleF(-1, 0, w + 2, h), c, c, LinearGradientMode.Horizontal))
        {
            br.InterpolationColors = new ColorBlend
            {
                Colors = new[] { Color.FromArgb(0, c), c, c, Color.FromArgb(0, c) },
                Positions = new[] { 0f, fade, 1 - fade, 1f }
            };
            g.FillRectangle(br, 0, 0, w, h);
        }
    }

    /// The cabinet's round S (start) button.
    static void StartButton(Graphics g, RectangleF r)
    {
        var p = new GraphicsPath();
        p.AddEllipse(r);
        Fill(g, p, Rgb(120, 200, 255), Rgb(20, 80, 200));
        Stroke(g, p, Rgb(230, 245, 255), Math.Max(1.5f, r.Width / 14));
        Text(g, "S", new RectangleF(r.X + r.Width * 0.25f, r.Y + r.Height * 0.2f, r.Width * 0.5f, r.Height * 0.6f), Color.White, Rgb(220, 235, 255), Rgb(10, 40, 120), Math.Max(1, r.Width / 24), Latin, 1f);
    }

    static HudSprite S(string name, int w, int h, Action<Graphics, int, int> paint) { return new HudSprite { Name = name, W = w, H = h, Paint = paint }; }

    /// Ten digit sprites `<prefix>0`..`<prefix>9`.
    static IEnumerable<HudSprite> Digits(string prefix, int w, int h, Color top, Color bottom, Color outline, float outlineWidth, float wide = 1.15f, float italic = 0)
    {
        for (int d = 0; d < 10; d++)
        {
            string s = d.ToString();
            yield return S(prefix + s, w, h, (g, W, H) => Text(g, s, new RectangleF(outlineWidth + 1, outlineWidth + 1, W - 2 * outlineWidth - 2, H - 2 * outlineWidth - 2), top, bottom, outline, outlineWidth, Latin, wide, 0, italic));
        }
    }

    /// A plain sprite of one colour, drawn small (its widgets stretch it).
    static HudSprite Plain(string name, Color c) { return S(name, 8, 8, (g, w, h) => { using (var b = new SolidBrush(c)) g.FillRectangle(b, 0, 0, w, h); }); }

    /// A text sprite: the words fitted in the sprite with the cabinet's white lettering.
    static HudSprite Words(string name, int w, int h, string text, float margin = 0.15f, int align = 0)
    {
        return S(name, w, h, (g, W, H) => Text(g, text, new RectangleF(3, H * margin, W - 6, H * (1 - 2 * margin)), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), Math.Max(1.5f, H / 22f), Latin, 1.1f, align));
    }

    // ---- the atlases' sprites ----

    /// The sprites of each lost atlas (`<file>:<path id>`), after both cabinet videos. Names the
    /// readable widgets give an atlas and this table lacks stay undrawn (UIAtlas.GetSprite: null).
    static Dictionary<string, List<HudSprite>> HudCatalogue()
    {
        var c = new Dictionary<string, List<HudSprite>>();
        Color blue = Rgb(70, 150, 255), paleBlue = Rgb(160, 210, 255), dark = Rgb(12, 18, 32, 200);

        // sharedassets129:58, the battle HUD: the score plates (UIBattleScore), life and energy
        // gauges and the boss's life (UIHpEnergyLv), the energy blast's S button, the weak
        // point ring's bars and triangles (WeakRingAtlas())
        var hud = new List<HudSprite>();
        hud.AddRange(Digits("", 47, 42, Color.White, Rgb(200, 210, 225), Rgb(20, 45, 110), 2.2f, 1.05f));
        // the plate behind the digits: dark glass fading out at its ends
        hud.Add(S("Score_Bottom", 367, 60, (g, w, h) =>
        {
            var p = Bar(new RectangleF(2, 10, w - 4, h - 20), 0, 2);
            using (var br = new LinearGradientBrush(new RectangleF(0, 0, w, h), dark, dark, LinearGradientMode.Horizontal))
            {
                br.InterpolationColors = new ColorBlend { Colors = new[] { Rgb(12, 18, 32, 60), Rgb(12, 18, 32, 190), Rgb(12, 18, 32, 190) }, Positions = new[] { 0f, 0.3f, 1f } };
                g.FillPath(br, p);
            }
        }));
        // the plate's outline (rounded at its outer end, slanted at the inner one) and the
        // blue tag behind SCORE
        hud.Add(S("Score_Bottom2", 431, 46, (g, w, h) =>
        {
            var tag = Bar(new RectangleF(4, 6, 118, h - 12), 1, 3);
            using (var br = new LinearGradientBrush(new RectangleF(0, 0, 124, h), Rgb(40, 110, 230, 230), Rgb(40, 110, 230, 0), LinearGradientMode.Horizontal))
                g.FillPath(br, tag);
            var p = Bar(new RectangleF(3, 4, w - 6, h - 8), 1, 2);
            Stroke(g, p, Rgb(60, 130, 255, 120), 5);
            Stroke(g, p, paleBlue, 2);
        }));
        hud.Add(S("Score_Text", 60, 10, (g, w, h) => Text(g, "SCORE", new RectangleF(1, 0.5f, w - 2, h - 1), Rgb(230, 240, 255), Rgb(190, 210, 240), Color.Empty, 0, Latin, 1.1f)));
        // the life gauges: player 1's blue, slanted at its outer (left) end; player 2's pink,
        // the same mirrored (its widget is not, the frames behind it are)
        hud.Add(S("Player_L_HP", 670, 34, (g, w, h) => Gauge(g, new RectangleF(1, 1, w - 2, h - 2), 2, 1, Rgb(150, 230, 255), Rgb(40, 150, 245), Rgb(15, 80, 210))));
        hud.Add(S("Player_R_HP", 670, 34, (g, w, h) => Gauge(g, new RectangleF(1, 1, w - 2, h - 2), 1, 2, Rgb(255, 190, 235), Rgb(245, 110, 200), Rgb(215, 50, 150))));
        // the life just lost (white, tinted red)
        hud.Add(S("Player_HP_Damage", 668, 34, (g, w, h) => Fill(g, Bar(new RectangleF(1, 1, w - 2, h - 2), 2, 1), Color.White, Rgb(220, 220, 220))));
        // the red glow of low life (tinted)
        hud.Add(S("Player_HP_Damage_Danger", 706, 68, (g, w, h) =>
        {
            for (int k = 0; k < 10; k++)
                Stroke(g, Bar(new RectangleF(18 + k * 0.4f, 17 + k * 0.4f, w - 36 - k * 0.8f, h - 34 - k * 0.8f), 2, 1), Rgb(255, 255, 255, 22), 30 - k * 3);
            Fill(g, Bar(new RectangleF(18, 17, w - 36, h - 34), 2, 1), Rgb(255, 255, 255, 170), Rgb(255, 255, 255, 120));
        }));
        // the gauge's frame: dark glass and a metal rim
        hud.Add(S("Player_L_HPBottom", 706, 60, (g, w, h) =>
        {
            var p = Bar(new RectangleF(4, 4, w - 8, 44), 2, 1);
            Fill(g, p, Rgb(25, 28, 38, 235), Rgb(10, 12, 20, 235));
            Stroke(g, p, Rgb(110, 115, 130), 5);
            Stroke(g, p, Rgb(225, 228, 235), 2);
        }));
        // the coloured wing behind the frame's ends
        hud.Add(S("Player_L_Bottom", 730, 66, (g, w, h) =>
        {
            var p = Bar(new RectangleF(2, 8, w - 4, h - 22), 2, 2);
            Fill(g, p, Rgb(70, 130, 230, 230), Rgb(25, 60, 160, 230));
            Stroke(g, p, Rgb(160, 200, 255), 2);
        }));
        // the energy gauge: a dark tube, three glowing segments (one per 100 EP) and the rail
        // over them (caps and separators, open in the middle)
        hud.Add(S("Player_Energy_Bottom", 578, 24, (g, w, h) => Gauge(g, new RectangleF(1, 3, w - 2, h - 6), 0, 0, Rgb(80, 85, 95), Rgb(35, 38, 46), Rgb(20, 22, 28))));
        hud.Add(S("Player_energy", 183, 22, (g, w, h) =>
        {
            Glow(g, new RectangleF(-10, -6, w + 20, h + 12), Rgb(255, 240, 150, 160), 0.5f);
            Gauge(g, new RectangleF(1, 5, w - 2, h - 10), 1, 1, Rgb(255, 255, 245), Rgb(255, 250, 200), Rgb(240, 210, 70));
        }));
        hud.Add(S("Player_Energy_Frame", 621, 40, (g, w, h) =>
        {
            var tube = Bar(new RectangleF(16, 12, w - 32, 16), 0, 0);
            Stroke(g, tube, Rgb(150, 155, 165), 2.5f);
            Action<float, float> cap = (x, cw) =>
            {
                var p = Bar(new RectangleF(x, 9, cw, 22), 1, 1);
                Fill(g, p, Rgb(235, 238, 245), Rgb(90, 95, 110));
                Stroke(g, p, Rgb(60, 62, 70), 1);
            };
            cap(2, 22);
            cap(w - 24, 22);
            float seg = (w - 32) / 3f;
            cap(16 + seg - 4, 8);
            cap(16 + 2 * seg - 4, 8);
        }));
        // the boss's life across the top
        hud.Add(S("Boss_HP_bottom", 969, 51, (g, w, h) =>
        {
            var p = Bar(new RectangleF(3, 9, w - 6, h - 18), 1, 1);
            Fill(g, p, Rgb(60, 62, 72, 235), Rgb(25, 26, 32, 235));
            Stroke(g, p, Rgb(200, 202, 210), 2.5f);
        }));
        hud.Add(S("Boss_HP", 947, 27, (g, w, h) => Gauge(g, new RectangleF(1, 2, w - 2, h - 4), 1, 1, Rgb(240, 200, 255), Rgb(205, 130, 245), Rgb(150, 70, 210))));
        hud.Add(S("Boss_HP_Damage", 947, 27, (g, w, h) => Fill(g, Bar(new RectangleF(1, 2, w - 2, h - 4), 1, 1), Color.White, Rgb(225, 225, 225))));
        hud.Add(S("Boss_HP_deco", 945, 27, (g, w, h) =>
        {
            var p = Bar(new RectangleF(1, 2, w - 2, h - 4), 1, 1);
            Stroke(g, p, Rgb(255, 255, 255, 90), 1.5f);
        }));
        // the energy blast's hint: the S button and its glow
        hud.Add(S("EnergyBar", 193, 190, (g, w, h) => StartButton(g, new RectangleF(w * 0.18f, h * 0.18f, w * 0.64f, h * 0.64f))));
        hud.Add(S("EnergyBar2", 193, 192, (g, w, h) => Glow(g, new RectangleF(4, 4, w - 8, h - 8), Rgb(120, 200, 255, 200), 0.3f)));
        c["sharedassets129.assets:58"] = hud;

        // sharedassets129:59, the HUD's glows: the energy gauge's flashes, the weak point ring's
        // glow (WeakRingAtlas()), the results' rank glow
        var glows = new List<HudSprite>();
        glows.Add(S("EnergyBar_UseGlow", 189, 24, (g, w, h) => Glow(g, new RectangleF(0, 0, w, h), Rgb(255, 255, 255, 220), 0.1f)));
        glows.Add(S("EnergyBar_Glow01", 321, 77, (g, w, h) => Glow(g, new RectangleF(0, 0, w, h), Rgb(255, 255, 255, 120), 0.05f)));
        glows.Add(S("EnergyBar_Glow02", 441, 27, (g, w, h) => Glow(g, new RectangleF(0, 0, w, h), Rgb(255, 255, 255, 200), 0.1f)));
        glows.Add(S("EnergyBar_Glow03", 263, 21, (g, w, h) => Glow(g, new RectangleF(0, 0, w, h), Rgb(255, 255, 255, 200), 0.1f)));
        glows.Add(S("Results_Rank_S_Glow", 179, 126, (g, w, h) => Glow(g, new RectangleF(0, 0, w, h), Rgb(255, 240, 180, 200), 0.1f)));
        c["sharedassets129.assets:59"] = glows;

        // sharedassets129:62: the results' rank letters and the black backgrounds
        var ranks = new List<HudSprite>();
        ranks.Add(Plain("Background_black", Color.Black));
        Action<string, string, Color, Color, Color> rank = (name, letter, top, bottom, outline) =>
        {
            ranks.Add(S("Results_Rank_" + name, 348, 204, (g, w, h) => Text(g, letter, new RectangleF(60, 8, w - 120, h - 16), top, bottom, outline, 5, Latin, 1.25f, 0, 0.25f)));
            if (name == "S")
                ranks.Add(S("Results_Rank_S_Bottom", 348, 204, (g, w, h) => Text(g, letter, new RectangleF(60, 8, w - 120, h - 16), Rgb(0, 0, 0, 150), Rgb(0, 0, 0, 150), Rgb(0, 0, 0, 90), 9, Latin, 1.25f, 0, 0.25f)));
        };
        rank("S", "S", Rgb(255, 245, 160), Rgb(235, 150, 20), Rgb(90, 40, 0));
        rank("A", "A", Rgb(255, 170, 140), Rgb(230, 40, 30), Rgb(90, 10, 0));
        rank("B", "B", Rgb(160, 215, 255), Rgb(30, 110, 230), Rgb(5, 30, 90));
        rank("C", "C", Rgb(190, 255, 170), Rgb(40, 190, 50), Rgb(5, 70, 10));
        c["sharedassets129.assets:62"] = ranks;

        // sharedassets130:123..126: the continue screen (UIContinue): its countdown, CONTINUE?,
        // the bands behind, the progress bar of the stage
        var cont = new List<HudSprite>();
        cont.AddRange(Digits("Continue_", 188, 167, Color.White, Rgb(210, 218, 230), Rgb(15, 20, 35, 230), 5, 1.1f));
        cont.Add(S("Continue_continue", 614, 133, (g, w, h) => Text(g, "CONTINUE?", new RectangleF(10, 22, w - 20, h - 44), Color.White, Rgb(210, 218, 230), Rgb(15, 20, 35, 230), 4, Latin, 1.15f)));
        cont.Add(S("Continue_continue_single", 380, 87, (g, w, h) => Text(g, "CONTINUE?", new RectangleF(8, 16, w - 16, h - 32), Color.White, Rgb(210, 218, 230), Rgb(15, 20, 35, 230), 3, Latin, 1.15f)));
        cont.Add(S("Continue_NEW_bottom", 458, 50, (g, w, h) =>
        {
            Band(g, w, h, Rgb(10, 20, 45, 200), 0.2f);
            using (var pen = new Pen(Rgb(90, 160, 255, 200), 1.5f)) { g.DrawLine(pen, w * 0.1f, 1, w * 0.9f, 1); g.DrawLine(pen, w * 0.1f, h - 2, w * 0.9f, h - 2); }
        }));
        cont.Add(S("Continue_NEW_RecoveryBottom", 366, 42, (g, w, h) =>
        {
            var p = Bar(new RectangleF(2, 6, w - 4, h - 12), 1, 1);
            Fill(g, p, Rgb(10, 40, 15, 200), Rgb(0, 20, 5, 200));
            Stroke(g, p, Rgb(120, 230, 90), 1.5f);
        }));
        c["sharedassets130.assets:123"] = cont;
        c["sharedassets130.assets:124"] = new List<HudSprite> { S("Continue_both_BGBottom", 320, 110, (g, w, h) => Band(g, w, h, Rgb(0, 0, 0, 170), 0.15f)) };
        c["sharedassets130.assets:125"] = new List<HudSprite> { S("Continue_NEW_BlackBottom", 464, 88, (g, w, h) => Band(g, w, h, Rgb(0, 0, 0, 175), 0.18f)) };
        var bar = new List<HudSprite>();
        bar.Add(Plain("Background_black", Color.Black));
        bar.Add(S("Continue_ProgressBar_bar2", 908, 22, (g, w, h) => Gauge(g, new RectangleF(0, 6, w, h - 12), 0, 0, Rgb(255, 245, 170), Rgb(255, 200, 60), Rgb(230, 140, 20))));
        // the road from START! to NEXT: a white line ending in an arrow head
        bar.Add(S("Continue_ProgressBar_barMainDeco", 982, 40, (g, w, h) =>
        {
            using (var b = new SolidBrush(Rgb(240, 240, 245)))
            {
                g.FillRectangle(b, 20, h / 2f - 2, w - 60, 4);
                g.FillPolygon(b, new[] { new PointF(w - 42, h / 2f - 9), new PointF(w - 4, h / 2f), new PointF(w - 42, h / 2f + 9) });
            }
        }));
        bar.Add(S("Continue_ProgressBar_Deco", 11, 36, (g, w, h) => { using (var b = new SolidBrush(Rgb(230, 230, 235))) g.FillRectangle(b, 3, 2, w - 6, h - 4); }));
        bar.Add(S("Continue_ProgressBar_roadDeco", 17, 2, (g, w, h) => g.FillRectangle(Brushes.White, 0, 0, w, h)));
        bar.Add(S("Continue_ProgressBar_icon", 106, 96, (g, w, h) =>
        {
            var p = new GraphicsPath();
            p.AddPolygon(new[] { new PointF(w / 2f, h - 4), new PointF(w * 0.22f, h * 0.35f), new PointF(w * 0.78f, h * 0.35f) });
            Fill(g, p, Rgb(255, 240, 160), Rgb(255, 140, 20));
            Stroke(g, p, Rgb(70, 25, 0), 3);
        }));
        c["sharedassets130.assets:126"] = bar;

        // sharedassets130:138..140: the stage results (UIInGameResult): titles, plates, the
        // event ranks
        var res = new List<HudSprite>();
        // the scene lists them 2, 1, 3, 4, 5 for Stages 1-1, 1-2, 3, 4-1, 5
        string[] stages = { "OCEAN PARK", "CHINATOWN", "FOREST TRAIN", "CENTRAL STATION", "ADAM CITY" };
        for (int k = 0; k < stages.Length; k++)
        {
            string s = stages[k];
            res.Add(S("Results_s_Scene_Title" + (k + 1), 457, 115, (g, w, h) => Text(g, s, new RectangleF(6, 26, w - 12, h - 52), Rgb(255, 245, 170), Rgb(240, 160, 20), Rgb(70, 30, 0, 230), 3, Latin, 1.2f)));
        }
        Action<string, int, int, string> label = (name, w0, h0, s) => res.Add(S(name, w0, h0, (g, w, h) => Text(g, s, new RectangleF(4, h * 0.2f, w - 8, h * 0.6f), Color.White, Rgb(210, 215, 225), Rgb(10, 10, 15, 230), 2.5f, Latin, 1.1f)));
        label("Results_s_SceneScore", 184, 55, "SCORE");
        label("Results_s_SceneScore2", 184, 55, "SCORE");
        label("Results_s_Scene_Evaluate", 184, 55, "EVENT RANK");
        label("Results_s_Scene_Evaluate2", 184, 55, "EVENT RANK");
        label("Results_s_Total", 184, 55, "TOTAL");
        label("Results_s_Evaluate", 99, 55, "RANK");
        // the plates: dark riveted metal (labels), worn grey stone (values), the blue total
        Action<string, int, int, Color, Color, int, int> plate = (name, w0, h0, top, bottom, left, right) => res.Add(S(name, w0, h0, (g, w, h) =>
        {
            var p = Bar(new RectangleF(4, h * 0.14f, w - 8, h * 0.72f), left, right);
            Fill(g, p, top, bottom);
            Stroke(g, p, Rgb(60, 60, 66), 5);
            Stroke(g, p, Rgb(215, 210, 205), 2);
            using (var b = new SolidBrush(Rgb(150, 150, 155)))
                foreach (float x in new[] { 14f, w - 18f })
                {
                    g.FillEllipse(b, x, h * 0.2f, 4, 4);
                    g.FillEllipse(b, x, h * 0.8f - 4, 4, 4);
                }
        }));
        plate("Results_s_UI_L", 399, 97, Rgb(55, 58, 62), Rgb(25, 27, 30), 0, 0);
        plate("Results_s_UI", 449, 117, Rgb(55, 58, 62), Rgb(25, 27, 30), 0, 0);
        plate("Results_s_UI_R", 399, 97, Rgb(150, 135, 125, 235), Rgb(105, 92, 85, 235), 0, 0);
        plate("Results_s_UI_R2", 432, 117, Rgb(150, 135, 125, 235), Rgb(105, 92, 85, 235), 0, 0);
        res.Add(S("Results_s_UI_Rs", 60, 97, (g, w, h) =>
        {
            using (var pen = new Pen(Rgb(225, 225, 230), 4)) g.DrawLines(pen, new[] { new PointF(14, h * 0.12f), new PointF(w - 20, h * 0.12f), new PointF(w - 20, h * 0.88f), new PointF(14, h * 0.88f) });
        }));
        res.Add(S("Results_UI_Blue", 441, 86, (g, w, h) => Gauge(g, new RectangleF(2, h * 0.12f, w - 4, h * 0.76f), 0, 0, Rgb(110, 210, 255), Rgb(35, 150, 225), Rgb(15, 95, 180))));
        Action<string, string, Color, Color> small = (name, s, top, bottom) => res.Add(S("Results_Rank_" + name, 149, 110, (g, w, h) => Text(g, s, new RectangleF(18, 10, w - 36, h - 20), top, bottom, Rgb(20, 20, 20, 220), 3, Latin, 1.25f, 0, 0.3f)));
        small("Ss", "S", Rgb(255, 245, 160), Rgb(235, 150, 20));
        small("As", "A", Rgb(255, 170, 140), Rgb(230, 40, 30));
        small("Bs", "B", Rgb(160, 215, 255), Rgb(30, 110, 230));
        small("Cs", "C", Rgb(190, 255, 170), Rgb(40, 190, 50));
        c["sharedassets130.assets:138"] = res;

        // sharedassets131:146..147: the credits line (UICredit) and the coin page's numbers
        var credits = new List<HudSprite>();
        credits.AddRange(Digits("", 46, 40, Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 2, 1.05f));
        // INSERT <n> COIN(S): the number (its own widgets) stands in the gap
        credits.Add(S("Credits_Text_CoinStart", 247, 41, (g, w, h) =>
        {
            Text(g, "INSERT", new RectangleF(2, 9, 96, h - 18), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.8f, Latin, 1.1f, -1);
            Text(g, "COIN(S)", new RectangleF(158, 9, w - 160, h - 18), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.8f, Latin, 1.1f, 1);
        }));
        credits.Add(S("Credits_Text_CoinContinue", 248, 41, (g, w, h) =>
        {
            Text(g, "INSERT", new RectangleF(2, 9, 96, h - 18), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.8f, Latin, 1.1f, -1);
            Text(g, "COIN(S)", new RectangleF(160, 9, w - 162, h - 18), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.8f, Latin, 1.1f, 1);
        }));
        Action<string, int, int, string> press = (name, w0, h0, then) => credits.Add(S(name, w0, h0, (g, w, h) =>
        {
            // both rows above the credits line, which crosses the widget 16 px over its bottom
            float rows = h - 20;
            Text(g, "PRESS", new RectangleF(w * 0.18f, 1, w * 0.46f, rows * 0.47f), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.4f, Latin, 1.1f, 1);
            StartButton(g, new RectangleF(w * 0.66f, 0, rows * 0.5f, rows * 0.5f));
            Text(g, then, new RectangleF(w * 0.1f, rows * 0.53f, w * 0.8f, rows * 0.45f), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), 1.4f, Latin, 1.1f);
        }));
        press("Credits_Text_ButtonStart", 159, 57, "TO START");
        press("Credits_Text_ButtonContinue", 161, 61, "TO CONTINUE");
        // above the credits line (16 px over the widgets' bottom), as the cabinet draws them
        Func<string, int, int, string, HudSprite> above = (name, w0, h0, text) => S(name, w0, h0, (g, W, H) =>
            Text(g, text, new RectangleF(3, 1, W - 6, H - 21), Color.White, Rgb(205, 215, 230), Rgb(15, 25, 45, 220), Math.Max(1.5f, H / 22f), Latin, 1.1f));
        credits.Add(above("Credits_Text_PlzWait", 129, 41, "PLEASE WAIT"));
        credits.Add(Words("Credits_Text_Coins", 104, 41, "CREDIT", 0.25f));
        credits.Add(above("Credits_Text_FreePlay", 136, 41, "FREE PLAY"));
        c["sharedassets131.assets:146"] = credits;
        var creditBands = new List<HudSprite>();
        creditBands.Add(S("Credits_Text_Bottom", 286, 37, (g, w, h) => Band(g, w, h, Rgb(0, 0, 0, 150), 0.22f)));
        Action<string, int, int> line = (name, w0, h0) => creditBands.Add(S(name, w0, h0, (g, w, h) =>
        {
            using (var br = new LinearGradientBrush(new RectangleF(-1, 0, w + 2, h), blue, blue, LinearGradientMode.Horizontal))
            {
                br.InterpolationColors = new ColorBlend { Colors = new[] { Color.FromArgb(0, blue), paleBlue, Color.White, paleBlue, Color.FromArgb(0, blue) }, Positions = new[] { 0f, 0.25f, 0.5f, 0.75f, 1f } };
                g.FillRectangle(br, 0, h / 2f - 1.5f, w, 3);
            }
        }));
        line("credits_deco", 289, 16);
        line("credits_deco2", 481, 19);
        c["sharedassets131.assets:147"] = creditBands;
        return c;
    }

    // ---- writing the atlases and fonts ----

    /// A sprite's picture, RGBA32 rows top first (System.Drawing's straight BGRA turned round).
    static byte[] Paint(HudSprite s)
    {
        using (var bmp = new Bitmap(s.W, s.H, PixelFormat.Format32bppArgb))
        {
            using (var g = Graphics.FromImage(bmp))
            {
                g.Clear(Color.Transparent);
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.TextRenderingHint = TextRenderingHint.AntiAlias;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                s.Paint(g, s.W, s.H);
            }
            return Pixels(bmp);
        }
    }

    static byte[] Pixels(Bitmap bmp)
    {
        var data = bmp.LockBits(new Rectangle(0, 0, bmp.Width, bmp.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        var px = new byte[bmp.Width * bmp.Height * 4];
        for (int y = 0; y < bmp.Height; y++)
            Marshal.Copy(data.Scan0 + y * data.Stride, px, y * bmp.Width * 4, bmp.Width * 4);
        bmp.UnlockBits(data);
        for (int i = 0; i < px.Length; i += 4)
        {
            byte b = px[i];
            px[i] = px[i + 2];
            px[i + 2] = b;
        }
        return px;
    }

    /// Shelf packing: each item's top left corner in a `width` wide picture, 2 pixels apart
    /// (no bleeding under bilinear filtering); the picture's height (a multiple of 4).
    static int Pack(List<int[]> sizes, int width, out List<int[]> at)
    {
        const int gap = 2;
        var order = Enumerable.Range(0, sizes.Count).OrderByDescending(i => sizes[i][1]).ThenByDescending(i => sizes[i][0]).ToList();
        at = new List<int[]>(new int[sizes.Count][]);
        int x = 0, y = 0, shelf = 0;
        foreach (int i in order)
        {
            int w = sizes[i][0], h = sizes[i][1];
            if (w + gap > width)
                throw new InvalidDataException("a sprite wider than its atlas");
            if (x + w + gap > width)
            {
                x = 0;
                y += shelf;
                shelf = 0;
            }
            at[i] = new[] { x + gap / 2, y + gap / 2 };
            x += w + gap;
            shelf = Math.Max(shelf, h + gap);
        }
        // a multiple of 4 (Unity takes non power of two sizes without mipmaps)
        return (y + shelf + 3) / 4 * 4;
    }

    static byte[] Texture(string name, int width, int height, byte[] pixels)
    {
        // Texture2D (4.6): name, width, height, image size, format (RGBA32), no mipmaps,
        // readable, read allowed, image count, dimension (2D), filter (bilinear), aniso, mip
        // bias, wrap (clamp), lightmap format, colour space, the image (bottom row first)
        var flipped = new byte[pixels.Length];
        for (int y = 0; y < height; y++)
            Buffer.BlockCopy(pixels, y * width * 4, flipped, (height - 1 - y) * width * 4, width * 4);
        return new Writer().Str(name).Int(width).Int(height).Int(flipped.Length).Int(4)
            .Bool(false).Bool(false).Bool(true).Align()
            .Int(1).Int(2).Int(1).Int(1).Int(0).Int(1).Int(0).Int(1)
            .Int(flipped.Length).Raw(flipped).Align().Bytes();
    }

    static int External(SerializedFile file, string name)
    {
        int i = file.Externals.FindIndex(e => e.Path == name);
        if (i < 0)
        {
            file.Externals.Add(new SerializedFile.External { Path = name });
            i = file.Externals.Count - 1;
        }
        return i + 1;
    }

    /// The prefab holding a lost atlas's or font's component: GameObject (components, layer,
    /// name, tag, active), Transform (no child, no father), the MonoBehaviour at `id`.
    static void Prefab(SerializedFile file, long id, string name, long go, byte[] behaviour)
    {
        const short MonoBehaviourClass = 114;
        long transform = go - 1;
        file.Objects.Add(new SerializedFile.Obj { PathId = go, TypeId = GameObjectClass, ClassId = GameObjectClass, Data = new Writer()
            .Int(2).Int(TransformClass).Int(0).Int((int)transform).Int(MonoBehaviourClass).Int(0).Int((int)id)
            .Int(0).Str(name).Raw(new byte[] { 0, 0, 1 }).Align().Bytes() });
        file.Objects.Add(new SerializedFile.Obj { PathId = transform, TypeId = TransformClass, ClassId = TransformClass, Data = new Writer()
            .Int(0).Int((int)go).Float(0).Float(0).Float(0).Float(1).Float(0).Float(0).Float(0).Float(1).Float(1).Float(1)
            .Int(0).Int(0).Int(0).Bytes() });
        file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = -1, ClassId = MonoBehaviourClass, Data = behaviour });
    }

    /// A material of NGUI's Unlit/Transparent Colored stand-in (sharedassets0:100002) with
    /// `texture` as _MainTex: name, shader, keywords, render queue, the texture, no float or
    /// colour.
    static byte[] UiMaterial(string name, int shared0, long texture)
    {
        const int transparentColored = 100002;
        return new Writer().Str(name).Int(shared0).Int(transparentColored).Int(0).Int(-1)
            .Int(1).Str("_MainTex").Int(0).Int((int)texture).Float(1).Float(1).Float(0).Float(0).Int(0).Int(0).Bytes();
    }

    /// lost-objects.tsv's atlas rows of one file: every atlas's sprites (HudCatalogue(), the weak
    /// point ring's from WeakRingAtlas()) packed into one texture with one material. Each atlas's
    /// first sprite, which widgets with no sprite name take, is transparent.
    static void Atlases(SerializedFile file, string fileName, List<string[]> rows, int script)
    {
        int shared0 = External(file, "sharedassets0.assets");
        long texture = int.MaxValue - 100, material = int.MaxValue - 101;
        var catalogue = HudCatalogue();
        // the pictures to pack: the transparent first sprite, then each atlas's
        var items = new List<HudSprite> { S("Lost", 4, 4, (g, w, h) => { }) };
        var weak = new Dictionary<string, int[]>();
        var names = new List<List<string>>();
        foreach (string[] c in rows)
        {
            if (c[3] != "hud")
                throw new InvalidDataException("unknown atlas stand-in " + c[3]);
            var list = new List<string> { "Lost" };
            List<HudSprite> sprites;
            if (catalogue.TryGetValue(fileName + ":" + c[1], out sprites))
                foreach (var s in sprites)
                {
                    items.Add(s);
                    list.Add(s.Name);
                }
            if (fileName == "sharedassets129.assets" && (c[1] == "58" || c[1] == "59"))
            {
                if (weak.Count == 0)
                {
                    byte[] block = WeakRingAtlas(weak);
                    // its sprites lie in the top 640 rows (WeakRingAtlas() stores rows bottom first)
                    const int size = 1024, rowsUsed = 640;
                    var top = new byte[size * rowsUsed * 4];
                    for (int y = 0; y < rowsUsed; y++)
                        Buffer.BlockCopy(block, (size - 1 - y) * size * 4, top, y * size * 4, size * 4);
                    items.Add(new HudSprite { Name = "#weakring", W = size, H = rowsUsed, Rgba = top, Children = weak });
                }
                list.AddRange(c[1] == "58"
                    ? new[] { "WeakRingNEW_Bar1", "WeakRingNEW_Bar2", "WeakRingNEW_Bar3", "WeakRingNEW_TargetDeco", "WeakRingNEW_TargetDeco2" }
                    : new[] { "WeakRingNEW_Bottom", "WeakRingNEW_Bottom2" });
            }
            names.Add(list);
        }
        List<int[]> at;
        const int width = 2048;
        int height = Pack(items.Select(s => new[] { s.W, s.H }).ToList(), width, out at);
        if (height > 4096)
            throw new InvalidDataException(fileName + ": the HUD sprites need more than a 2048x4096 texture");
        var pixels = new byte[width * height * 4];
        var rects = new Dictionary<string, int[]>();
        for (int i = 0; i < items.Count; i++)
        {
            var s = items[i];
            byte[] px = s.Rgba ?? Paint(s);
            for (int y = 0; y < s.H; y++)
                Buffer.BlockCopy(px, y * s.W * 4, pixels, ((at[i][1] + y) * width + at[i][0]) * 4, s.W * 4);
            if (s.Children != null)
            {
                foreach (var kv in s.Children)
                    rects[kv.Key] = new[] { at[i][0] + kv.Value[0], at[i][1] + kv.Value[1], kv.Value[2], kv.Value[3] };
            }
            else if (rects.ContainsKey(s.Name))
                throw new InvalidDataException(fileName + ": two HUD sprites named " + s.Name);
            else
                rects[s.Name] = new[] { at[i][0], at[i][1], s.W, s.H };
        }
        string label = Path.GetFileNameWithoutExtension(fileName);
        file.Objects.Add(new SerializedFile.Obj { PathId = texture, TypeId = TextureClass, ClassId = TextureClass, Data = Texture("HUD " + label, width, height, pixels) });
        file.Objects.Add(new SerializedFile.Obj { PathId = material, TypeId = MaterialClass, ClassId = MaterialClass, Data = UiMaterial("HUD " + label, shared0, texture) });
        for (int k = 0; k < rows.Count; k++)
        {
            string[] c = rows[k];
            long id = long.Parse(c[1]);
            // UIAtlas: MonoBehaviour (game object, enabled, script, name), material, sprites
            // (name, outer and inner rects in pixels from the top left, rotated, paddings),
            // coordinates (pixels), pixel size, no replacement
            var w = new Writer().Int(0).Int((int)(int.MaxValue - 102 - 2 * k)).Bool(true).Align().Int(shared0).Int(script).Str("")
                .Int(0).Int((int)material).Int(names[k].Count);
            foreach (string name in names[k])
            {
                int[] r = rects[name];
                w.Str(name);
                for (int twice = 0; twice < 2; twice++)
                    w.Float(r[0]).Float(r[1]).Float(r[2]).Float(r[3]);
                w.Bool(false).Align().Float(0).Float(0).Float(0).Float(0);
            }
            w.Int(0).Float(1).Int(0).Int(0);
            Prefab(file, id, c[4], int.MaxValue - 102 - 2 * k, w.Bytes());
        }
    }

    // ---- fonts ----

    /// The characters readable labels print with a font (`<file>:<path id>`): every UILabel
    /// (UIWidget's fields, then its font and text) of the listed files, and printable ASCII.
    static string FontCharacters(string folder, string[] files, string fontFile, long fontId, int labelScript)
    {
        var chars = new SortedSet<char>();
        for (char ch = ' '; ch <= '~'; ch++)
            chars.Add(ch);
        foreach (string name in files)
        {
            var f = SerializedFile.Read(Path.Combine(folder, name));
            Func<int, string> target = fid => fid == 0 ? name : fid <= f.Externals.Count ? Path.GetFileName(f.Externals[fid - 1].Path) : "";
            foreach (var o in f.Objects.Where(o => o.ClassId == 114))
            {
                byte[] d = o.Data;
                if (d.Length < 24 || target(BitConverter.ToInt32(d, 12)) != "sharedassets0.assets" || BitConverter.ToInt32(d, 16) != labelScript)
                    continue;
                // name, then UIWidget: material, texture, colour, pivot, depth
                int at = 24 + (BitConverter.ToInt32(d, 20) + 3) / 4 * 4 + 8 + 8 + 16 + 4 + 4;
                if (target(BitConverter.ToInt32(d, at)) != fontFile || BitConverter.ToInt32(d, at + 4) != fontId)
                    continue;
                int n = BitConverter.ToInt32(d, at + 8);
                foreach (char ch in System.Text.Encoding.UTF8.GetString(d, at + 12, n))
                    if (ch >= ' ')
                        chars.Add(ch);
            }
        }
        return new string(chars.ToArray());
    }

    /// lost-objects.tsv's font rows: an NGUI bitmap font (UIFont: material, BMFont glyph table)
    /// with its own material and texture. Stand-in column: `<family>:<style>:<pixel
    /// size>:<files whose labels give the characters>`. The glyphs are white (the labels tint
    /// them), on a baseline at 0.8 of the line.
    static void Fonts(SerializedFile file, string folder, string fileName, List<string[]> rows, int fontScript, int labelScript)
    {
        int shared0 = External(file, "sharedassets0.assets");
        for (int k = 0; k < rows.Count; k++)
        {
            string[] c = rows[k], spec = c[3].Split(':');
            long id = long.Parse(c[1]);
            var style = spec[1] == "bold" ? FontStyle.Bold : FontStyle.Regular;
            var family = Family(spec[0], style);
            int size = int.Parse(spec[2]);
            string chars = FontCharacters(folder, spec[3].Split(','), fileName, id, labelScript);
            // an optional fifth field: the Latin glyphs' width (the cabinet's narrow HUD face; a
            // wide one wraps "PRESS (S) TO START" onto the credits line's rule)
            float narrow = spec.Length > 4 ? float.Parse(spec[4], System.Globalization.CultureInfo.InvariantCulture) : 1;
            float em = size, ascent = em * family.GetCellAscent(style) / family.GetEmHeight(style);
            int baseline = (int)Math.Round(size * 0.8);
            var fmt = new StringFormat(StringFormat.GenericTypographic) { FormatFlags = StringFormatFlags.MeasureTrailingSpaces };
            // each glyph: its outline, its box and its advance
            var glyphs = new List<Tuple<char, GraphicsPath, Rectangle, int>>();
            using (var probe = new Bitmap(4, 4))
            using (var pg = Graphics.FromImage(probe))
            using (var font = new Font(family, em, style, GraphicsUnit.Pixel))
                foreach (char ch in chars)
                {
                    var p = new GraphicsPath();
                    p.AddString(ch.ToString(), family, (int)style, em, new PointF(0, 0), fmt);
                    float sx = ch < 0x2E80 ? narrow : 1;
                    if (sx != 1)
                        using (var m = new Matrix(sx, 0, 0, 1, 0, 0))
                            p.Transform(m);
                    RectangleF b = p.PointCount > 0 ? p.GetBounds() : RectangleF.Empty;
                    var box = b.Width > 0 ? Rectangle.FromLTRB((int)Math.Floor(b.Left) - 1, (int)Math.Floor(b.Top) - 1, (int)Math.Ceiling(b.Right) + 1, (int)Math.Ceiling(b.Bottom) + 1) : Rectangle.Empty;
                    int advance = (int)Math.Round(pg.MeasureString(ch.ToString(), font, new PointF(0, 0), fmt).Width * sx);
                    if (ch == ' ')
                        advance = (int)Math.Round(em * 0.3 * sx);
                    glyphs.Add(Tuple.Create(ch, p, box, advance));
                }
            List<int[]> at;
            int width = 1024;
            while (glyphs.Sum(t => (t.Item3.Width + 2) * (t.Item3.Height + 2)) > width * width * 0.7)
                width *= 2;
            int height = Pack(glyphs.Select(t => new[] { Math.Max(1, t.Item3.Width), Math.Max(1, t.Item3.Height) }).ToList(), width, out at);
            byte[] pixels;
            using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb))
            {
                using (var g = Graphics.FromImage(bmp))
                {
                    g.Clear(Color.FromArgb(0, 255, 255, 255));
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    for (int i = 0; i < glyphs.Count; i++)
                    {
                        var t = glyphs[i];
                        if (t.Item3.Width <= 0)
                            continue;
                        var m = new Matrix();
                        m.Translate(at[i][0] - t.Item3.Left, at[i][1] - t.Item3.Top);
                        t.Item2.Transform(m);
                        g.FillPath(Brushes.White, t.Item2);
                    }
                }
                pixels = Pixels(bmp);
            }
            long texture = int.MaxValue - 200 - 4 * k, material = texture - 1, go = texture - 2;
            file.Objects.Add(new SerializedFile.Obj { PathId = texture, TypeId = TextureClass, ClassId = TextureClass, Data = Texture(c[4], width, height, pixels) });
            file.Objects.Add(new SerializedFile.Obj { PathId = material, TypeId = MaterialClass, ClassId = MaterialClass, Data = UiMaterial(c[4], shared0, texture) });
            // UIFont: MonoBehaviour (game object, enabled, script, name), material, UV rect,
            // BMFont (size, base, texture width and height, sprite name, glyphs: index, x, y,
            // width, height, offsets, advance, channel, kerning), spacing, no atlas, no
            // replacement, pixel size, no symbol, no dynamic font (its size, style, offset)
            var w = new Writer().Int(0).Int((int)go).Bool(true).Align().Int(shared0).Int(fontScript).Str("")
                .Int(0).Int((int)material).Float(0).Float(0).Float(1).Float(1)
                .Int(size).Int(baseline).Int(width).Int(height).Str("").Int(glyphs.Count);
            for (int i = 0; i < glyphs.Count; i++)
            {
                var t = glyphs[i];
                bool empty = t.Item3.Width <= 0;
                w.Int(t.Item1).Int(empty ? 0 : at[i][0]).Int(empty ? 0 : at[i][1]).Int(t.Item3.Width).Int(t.Item3.Height)
                    .Int(t.Item3.Left).Int((int)Math.Round(t.Item3.Top - ascent + baseline)).Int(t.Item4).Int(15).Int(0);
            }
            w.Int(0).Int(0).Int(0).Int(0).Int(0).Int(0).Float(1).Int(0).Int(0).Int(0).Int(16).Int(0).Float(0);
            Prefab(file, id, c[4], go, w.Bytes());
            Console.WriteLine("{0}: font {1} ({2} glyphs, {3}x{4})", fileName, c[4], glyphs.Count, width, height);
        }
    }
}

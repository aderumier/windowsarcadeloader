// Monster Eye 5D: the heroes' faces (docs/IMPLEMENTATION.md, Monster Eye 5D, *The heroes*).
//
// Jack's, Betty's and Bruce's face meshes are lost with sharedassets2, their face rigs are not:
// each `<name>Face:jntBipHeadPoint` renderer keeps its 63 bones (51 FMarker skin markers round
// the brows, eyelids, nose, cheeks, lips and chin, the jaw, the eyes, the tongue; Bruce's
// sunglasses' root) and 250 clips move them (dialogue, blinks). A head is made over them per
// hero (hero-faces.tsv): a cranium egg whose radius, seen from its centre, is bent through
// every marker (a Gaussian radial basis on the sphere of directions, the cranium kept where
// no marker is), skinned to the markers near each vertex (the lips' two sides kept apart) so
// the game's own clips move the jaw, lips and lids. Textures: Jack's face is readable (his
// atlas' half face: the UVs follow it through landmarks); Betty's and Bruce's are lost, made
// from frames of a cabinet video when one is given (MONSTEREYE_VIDEO): each texel's point on
// the head projected into the frames (an affine camera fitted on landmarks clicked in them),
// the side turned away from the camera taken from its mirror, colours corrected per frame.
//
//   MonsterEyeRebuild.exe --faces <game folder> <tool folder> <output folder>
//
// writes the faces as OBJ and their textures as PPM (a preview, nothing in the game changes).

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// The folder of the tables (hero-faces.tsv) and the game's data folder: set by Main.
    static string ToolDir = ".", DataDir = ".";
    /// --faces: the folder the previews go to.
    static string FacePreview;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    static double Num(string s) { return double.Parse(s, Inv); }
    static double[] Nums(string s) { return s.Split(',').Select(Num).ToArray(); }

    /// hero-faces.tsv rows of a hero and key (hero, key, fields...).
    static List<string[]> HeroRows(string hero, string key)
    {
        string path = Path.Combine(ToolDir, "hero-faces.tsv");
        return File.ReadAllLines(path).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'))
            .Where(c => c[0] == hero && c[1] == key).ToList();
    }

    /// `name=value` fields.
    static Dictionary<string, string> Fields(IEnumerable<string> fields)
    {
        var d = new Dictionary<string, string>();
        foreach (var f in fields)
        {
            int eq = f.IndexOf('=');
            if (eq > 0) d[f.Substring(0, eq)] = f.Substring(eq + 1);
        }
        return d;
    }

    /// A thin plate spline from 2D points to a value, a little smoothed (lambda).
    sealed class Tps
    {
        double[][] P; double[] W; double A0, Ax, Ay;
        static double K(double r2) { return r2 < 1e-12 ? 0 : 0.5 * r2 * Math.Log(r2); }

        public static Tps Fit(List<double[]> p, List<double> value, double lambda)
        {
            int n = p.Count, m = n + 3;
            var a = new double[m, m + 1];
            for (int i = 0; i < n; i++)
            {
                for (int j = 0; j < n; j++)
                {
                    double dx = p[i][0] - p[j][0], dy = p[i][1] - p[j][1];
                    a[i, j] = K(dx * dx + dy * dy) + (i == j ? lambda : 0);
                }
                a[i, n] = 1; a[i, n + 1] = p[i][0]; a[i, n + 2] = p[i][1];
                a[n, i] = 1; a[n + 1, i] = p[i][0]; a[n + 2, i] = p[i][1];
                a[i, m] = value[i];
            }
            var x = Solve(a, m);
            return new Tps { P = p.ToArray(), W = x.Take(n).ToArray(), A0 = x[n], Ax = x[n + 1], Ay = x[n + 2] };
        }

        public double Eval(double x, double y)
        {
            double v = A0 + Ax * x + Ay * y;
            for (int i = 0; i < P.Length; i++)
            {
                double dx = x - P[i][0], dy = y - P[i][1];
                v += W[i] * K(dx * dx + dy * dy);
            }
            return v;
        }
    }

    /// Gaussian elimination with partial pivoting of an augmented m x (m + 1) matrix.
    static double[] Solve(double[,] a, int m)
    {
        for (int c = 0; c < m; c++)
        {
            int p = c;
            for (int r = c + 1; r < m; r++) if (Math.Abs(a[r, c]) > Math.Abs(a[p, c])) p = r;
            if (p != c) for (int j = 0; j <= m; j++) { double t = a[c, j]; a[c, j] = a[p, j]; a[p, j] = t; }
            double d = a[c, c];
            if (Math.Abs(d) < 1e-14) throw new InvalidDataException("singular system");
            for (int r = c + 1; r < m; r++)
            {
                double f = a[r, c] / d;
                if (f == 0) continue;
                for (int j = c; j <= m; j++) a[r, j] -= f * a[c, j];
            }
        }
        var x = new double[m];
        for (int r = m - 1; r >= 0; r--)
        {
            double s = a[r, m];
            for (int j = r + 1; j < m; j++) s -= a[r, j] * x[j];
            x[r] = s / a[r, r];
        }
        return x;
    }

    /// A hero's head: the face rig's frame (origin between the eyes, x to the character's left,
    /// y up from the chin to the brows, z forward; unit: the eyes' distance) and the head's shape.
    sealed class Face
    {
        public string Hero, Prefix, Scene, Body;
        public Rig Rig;
        public double[] O, X, Y, Z;
        public double E;
        public Dictionary<string, double[]> L = new Dictionary<string, double[]>();   // the rig's bones (short names), local
        public Dictionary<string, string> Opt;
        public double[] C;                 // the cranium's centre
        public double[] R;                 // its radii: side, up, down, front, back
        List<double[]> dirs = new List<double[]>();
        double[] w;
        double sigma;

        static readonly Dictionary<string, Face> cache = new Dictionary<string, Face>();

        public static Face Get(string folder, string hero)
        {
            Face f;
            if (cache.TryGetValue(hero, out f)) return f;
            var row = HeroRows(hero, "rig").Single();
            f = new Face { Hero = hero, Scene = row[2], Body = row[5], Opt = Fields(row.Skip(6)) };
            f.Rig = Rig.Read(folder, row[2], row[3], long.Parse(row[4]));
            f.Prefix = row[3].Substring(0, row[3].IndexOf(':') + 1);
            var world = new Dictionary<string, double[]>();
            for (int i = 0; i < f.Rig.Bones.Count; i++)
                world[f.Rig.Names[i].Substring(f.Rig.Names[i].IndexOf(':') + 1)] = f.Rig.Position(f.Rig.Bones[i]);
            // the Doctor's nose tip is not a bone of her renderer: a place, no skin
            if (!world.ContainsKey("NoseTop")) world["NoseTop"] = f.Rig.Position(f.Rig.Find(f.Prefix + "NoseTop"));
            var eL = world["LfEye"]; var eR = world["RtEye"];
            f.O = Scale(Add(eL, eR), 0.5);
            f.E = Len(Sub(eL, eR));
            f.X = Scale(Sub(eL, eR), 1 / f.E);
            var up = Sub(world["FMarker6"], world["FMarker48"]);
            up = Sub(up, Scale(f.X, Dot(up, f.X)));
            f.Y = Scale(up, 1 / Len(up));
            f.Z = Cross(f.X, f.Y);
            if (Dot(Sub(world["NoseTop"], f.O), f.Z) < 0) f.Z = Scale(f.Z, -1);
            foreach (var kv in world) f.L[kv.Key] = f.ToLocal(kv.Value);
            f.C = f.Opt.ContainsKey("centre") ? Nums(f.Opt["centre"]) : new[] { 0, 0.3, -1.0 };
            f.R = f.Opt.ContainsKey("radii") ? Nums(f.Opt["radii"]) : new[] { 1.25, 1.55, 3.0, 1.6, 1.6 };
            f.Fit();
            cache[hero] = f;
            return f;
        }

        public double[] ToLocal(double[] p) { var d = Sub(p, O); return new[] { Dot(d, X) / E, Dot(d, Y) / E, Dot(d, Z) / E }; }
        public double[] ToWorld(double[] l) { return Add(O, Scale(Add(Add(Scale(X, l[0]), Scale(Y, l[1])), Scale(Z, l[2])), E)); }
        public double[] DirToWorld(double[] l) { return Add(Add(Scale(X, l[0]), Scale(Y, l[1])), Scale(Z, l[2])); }

        /// The skin markers: the FMarkers and the nose's tip.
        public IEnumerable<string> SkinMarkers { get { return L.Keys.Where(n => n.StartsWith("FMarker") || n == "NoseTop"); } }

        double Base(double[] d)
        {
            double rx = R[0], ry = d[1] > 0 ? R[1] : R[2], rz = d[2] > 0 ? R[3] : R[4];
            // under the jaw the neck: narrower, the throat set back from the chin
            if (d[1] < 0) { rx *= 1 - 0.2 * d[1] * d[1]; if (d[2] > 0) rz *= 1 - 0.45 * d[1] * d[1]; }
            return 1 / Math.Sqrt(d[0] * d[0] / (rx * rx) + d[1] * d[1] / (ry * ry) + d[2] * d[2] / (rz * rz));
        }

        double Kernel(double[] a, double[] b)
        {
            double c = Math.Max(-1, Math.Min(1, Dot(a, b)));
            double t = Math.Acos(c) / sigma;
            return Math.Exp(-t * t);
        }

        // the features' places and sizes, from the markers (Fit)
        double noseY, noseBase, noseTip, noseBridge, mouthHalf, mouthY0, chinY;
        double browH, lipH, socketH, cheekH, noseW, lidH;

        static double G(double x, double s) { return Math.Exp(-x * x / (s * s)); }

        /// The face's features at a place (local x, y, before them), outward: the nose (bridge,
        /// tip, wings, its underside), the eye sockets and the lids over the eyeballs, the brows'
        /// ridge, the cheekbones, the lips and the line between them, the fold over the chin.
        double Detail(double x, double y)
        {
            double a = Math.Abs(x), h = 0;
            // the nose: a ridge from between the brows to the tip, wider down, cut under the tip
            double t = (0.16 - y) / (0.16 - noseY);
            if (t > -0.6)
            {
                double u = Math.Max(0, Math.Min(1, t));
                double ridge = (noseBridge * SmoothStep(u / 0.35) + (noseTip - noseBridge) * Math.Pow(u, 2.2)) + 0.03 * G(t, 0.3);
                double under = 1 - SmoothStep((noseY - 0.03 - y) / (noseY - 0.03 - noseBase));
                double wide = noseW * (0.62 + 0.38 * u * u);
                h += ridge * under * Math.Exp(-Math.Pow(a / wide, 2.4));
            }
            // its wings
            h += 0.42 * noseTip * G(a - 1.12 * noseW, 0.45 * noseW) * G(y - (noseBase + 0.13), y > noseBase + 0.13 ? 0.13 : 0.075);
            // the sockets, deepest at the inner corner; the lids over the eyeball, the fold above
            h -= socketH * G(a - 0.47, 0.34) * G(y - 0.05, 0.2) + 0.5 * socketH * G(a - 0.24, 0.1) * G(y - 0.02, 0.13);
            h += lidH * G(a - 0.5, 0.23) * G(y + 0.01, 0.13) - 0.25 * lidH * G(a - 0.5, 0.26) * G(y - 0.145, 0.03);
            h += browH * SmoothStep((a - 0.05) / 0.2) * (1 - SmoothStep((a - 0.75) / 0.25)) * G(y - 0.3 + 0.12 * a * a, 0.13);
            h += cheekH * G(a - 0.72, 0.28) * G(y + 0.48, 0.24);
            // the mouth: each lip full in the middle, thin at the corners
            double m = mouthHalf, q = a / m;
            if (q < 1.25)
            {
                double line = mouthY0 + (0.02 * q * q), full = Math.Sqrt(Math.Max(0, 1 - q * q / 1.1));
                double bow = 1 - 0.18 * G(a, 0.05);   // the upper lip's dip
                h += lipH * full * bow * G(y - (line + 0.075), 0.062);
                h += 1.1 * lipH * full * G(y - (line - 0.09), 0.078);
                h -= 0.5 * lipH * (0.35 + 0.65 * full) * G(y - line, 0.022);
                h -= 0.35 * lipH * G(a - m * 1.05, 0.06) * G(y - line, 0.07);
            }
            h -= 0.02 * G(a, 0.05) * G(y - (mouthY0 + noseBase) / 2 - 0.03, 0.08);
            h -= 0.045 * G(a, 0.35) * G(y - (mouthY0 - 0.27), 0.07);
            h += 0.05 * G(a, 0.27) * G(y - (chinY + 0.2), 0.17);
            return h;
        }

        /// How much a place is the lips (0 to 1), and in lineShade the line between them.
        public double Lips(double x, double y, out double lineShade)
        {
            double q = Math.Abs(x) / mouthHalf; lineShade = 0;
            if (q >= 1.05) return 0;
            double line = mouthY0 + 0.02 * q * q, full = Math.Sqrt(Math.Max(0, 1 - q * q / 1.1));
            double top = 0.13 * full * (1 - 0.15 * G(x, 0.05)), bottom = 0.17 * full, d = y - line;
            double inside = d >= 0 ? d / Math.Max(0.01, top) : -d / Math.Max(0.01, bottom);
            lineShade = full * G(d, 0.016);
            return 1 - SmoothStep((inside - 0.7) / 0.45);
        }

        static double SmoothStep(double x) { x = Math.Max(0, Math.Min(1, x)); return x * x * (3 - 2 * x); }

        double Features(double[] d, double r)
        {
            if (d[2] <= 0) return 0;
            return Detail(C[0] + d[0] * r, C[1] + d[1] * r) * SmoothStep(d[2] / 0.35);
        }

        /// The head under the features: a wide radial basis of the log of the markers' distance
        /// (their features taken off) over the cranium's, 0 at anchors spread over the directions
        /// no marker is near; smooth, the markers met within a few hundredths.
        void Fit()
        {
            noseY = L["NoseTop"][1]; noseBase = L["FMarker28"][1] + 0.02; chinY = L["FMarker48"][1];
            mouthHalf = (Math.Abs(L["FMarker32"][0]) + Math.Abs(L["FMarker38"][0])) / 2 * 1.02;
            mouthY0 = (L["FMarker35"][1] + L["FMarker41"][1]) / 2;
            double under = L["FMarker28"][2] - 0.07, brow = L["FMarker6"][2];
            Func<string, double, double> opt = (k, v) => Opt.ContainsKey(k) ? Num(Opt[k]) : v;
            noseTip = (L["NoseTop"][2] - under) * opt("nosetip", 0.92);
            noseBridge = Math.Max(0.06, L["FMarker16"][2] - (under + brow) / 2) * opt("nosebridge", 1);
            noseW = opt("nosewidth", 0.17); browH = opt("brow", 0.05); lipH = opt("lips", 0.075); socketH = opt("socket", 0.13); cheekH = opt("cheek", 0.05); lidH = opt("lid", 0.07);
            sigma = opt("sigma", 0.42);
            var values = new List<double>(); var ridge = new List<double>();
            var skip = new[] { "NoseTop", "FMarker16", "FMarker15", "FMarker17", "FMarker20", "FMarker21", "FMarker22", "FMarker23" };
            var smooth = Opt.ContainsKey("smooth") ? Opt["smooth"].Split(',') : new string[0];
            foreach (var n in SkinMarkers.Where(n => !smooth.Contains(n) && !skip.Contains(n)).OrderBy(n => n, StringComparer.Ordinal))
            {
                var p = L[n];
                var d = Sub(p, C); double l = Len(d); d = Scale(d, 1 / l);
                double off = n == "FMarker28" ? 0.07 : d[2] > 0 ? Detail(p[0], p[1]) : 0;
                dirs.Add(d); values.Add(Math.Log((l - off) / Base(d))); ridge.Add(0.06);
            }
            int markers = dirs.Count;
            const int anchors = 260;
            for (int i = 0; i < anchors; i++)
            {
                double y = 1 - 2 * (i + 0.5) / anchors, r = Math.Sqrt(1 - y * y), ph = i * Math.PI * (3 - Math.Sqrt(5));
                var d = new[] { r * Math.Cos(ph), y, r * Math.Sin(ph) };
                if (dirs.Take(markers).Any(m => Dot(m, d) > Math.Cos(0.42))) continue;
                dirs.Add(d); values.Add(0); ridge.Add(0.06);
            }
            int n_ = dirs.Count;
            var a = new double[n_, n_ + 1];
            for (int i = 0; i < n_; i++)
            {
                for (int j = 0; j < n_; j++) a[i, j] = Kernel(dirs[i], dirs[j]) + (i == j ? ridge[i] : 0);
                a[i, n_] = values[i];
            }
            w = Solve(a, n_);
        }

        public double Radius(double[] d)
        {
            double s = 0;
            for (int i = 0; i < dirs.Count; i++)
            {
                double c = Dot(dirs[i], d);
                if (c < -0.2) continue;
                double t = Math.Acos(Math.Min(1, c)) / sigma;
                s += w[i] * Math.Exp(-t * t);
            }
            double r = Base(d) * Math.Exp(s);
            return r + Features(d, r);
        }

        public double[] Surface(double[] d) { return Add(C, Scale(d, Radius(d))); }

        /// A point's place round the head: its angle round the vertical axis through the
        /// cranium's centre (0 at the front, + to the character's left) and its height.
        public double[] Cyl(double[] p) { return new[] { Math.Atan2(p[0], p[2] - C[2]), p[1] }; }

        /// The head's surface point at an angle and height (null: none there).
        public double[] AtCyl(double a, double y)
        {
            var h = new[] { Math.Sin(a), 0, Math.Cos(a) };
            Func<double, bool> inside = t =>
            {
                var p = new[] { h[0] * t, y, C[2] + h[2] * t };
                var d = Sub(p, C); double l = Len(d);
                return l < 1e-9 || l < Radius(Scale(d, 1 / l));
            };
            if (!inside(0)) return null;
            double lo = 0, hi = 4;
            if (inside(hi)) return null;
            for (int i = 0; i < 24; i++) { double m = (lo + hi) / 2; if (inside(m)) lo = m; else hi = m; }
            return new[] { h[0] * lo, y, C[2] + h[2] * lo };
        }

        /// The mouth's line: its height at x (the corners FMarker32/38, the lips' middle 35 and 41).
        public double MouthY(double x, out double half)
        {
            half = Math.Max(Math.Abs(L["FMarker32"][0]), Math.Abs(L["FMarker38"][0]));
            double yc = (L["FMarker32"][1] + L["FMarker38"][1]) / 2, y0 = (L["FMarker35"][1] + L["FMarker41"][1]) / 2;
            double t = Math.Min(1, Math.Abs(x) / half);
            return y0 + (yc - y0) * t * t;
        }

        /// Bones under the jaw (the lower lip, the chin, the jaw's angles, the tongue).
        public bool OnJaw(string shortName)
        {
            long t = Rig.Find(Prefix + shortName);
            for (; t != 0; t = Rig.FatherOf(t))
                if (Rig.TName(t) == Prefix + "jaw") return true;
            return false;
        }
    }

    /// The UVs of a hero's face: `atlas` (Jack): a readable atlas' half face, a thin plate
    /// spline from the place round the head (|angle|, height) to the atlas' pixels through
    /// landmarks; `cell`: the face cell of the generated sheet (FacePhoto), angle and height
    /// linear over it.
    sealed class FaceUv
    {
        public string Mode;
        public double Size;                  // atlas pixels
        public Tps U, V;
        public double[] Range;               // cell: angle from, to, height from, to
        public double[] Hole;                // atlas: the eye socket's ellipse (x, y, half width, half height, px)
        public double[] Ball;                // atlas: the eyeball picture (x, y, radius to the eye's side, px)
        public double[] Ear;                 // atlas: the ear picture (x, y, px per unit)
        public double Mirror;                // atlas: the face's middle column (px)
        public double Wide = 1;              // atlas: the texture this many atlases wide (the atlas at its left)

        public static FaceUv Get(Face f)
        {
            var row = HeroRows(f.Hero, "uv").Single();
            var uv = new FaceUv { Mode = row[2] };
            var o = Fields(row.Skip(3));
            if (uv.Mode == "cell")
            {
                uv.Range = o.ContainsKey("range") ? Nums(o["range"]) : new[] { -2.0, 2.0, -3.0, 1.8 };
                if (o.ContainsKey("wide")) uv.Wide = Num(o["wide"]);
                return uv;
            }
            uv.Size = Num(o["size"]);
            if (o.ContainsKey("hole")) uv.Hole = Nums(o["hole"]);
            if (o.ContainsKey("ball")) uv.Ball = Nums(o["ball"]);
            if (o.ContainsKey("ear")) uv.Ear = Nums(o["ear"]);
            if (o.ContainsKey("mirror")) uv.Mirror = Num(o["mirror"]);
            if (o.ContainsKey("wide")) uv.Wide = Num(o["wide"]);
            var src = new List<double[]>(); var px = new List<double>(); var py = new List<double>();
            foreach (var kv in o.Where(kv => kv.Key.StartsWith("@") || f.L.ContainsKey(kv.Key)))
            {
                double[] at;
                if (kv.Key.StartsWith("@")) at = Nums(kv.Key.Substring(1));
                else { at = f.Cyl(f.L[kv.Key]); at[0] = Math.Abs(at[0]); }
                var p = Nums(kv.Value);
                p[0] -= uv.Mirror;
                src.Add(at); px.Add(p[0]); py.Add(p[1]);
                // the mirror line: the same pixel column 0 for both sides
                if (kv.Key.StartsWith("@") || Math.Abs(f.L[kv.Key][0]) > 0.02) { src.Add(new[] { -at[0], at[1] }); px.Add(-p[0]); py.Add(p[1]); }
            }
            uv.U = Tps.Fit(src, px, 0.02);
            uv.V = Tps.Fit(src, py, 0.02);
            return uv;
        }

        /// The atlas pixel of a place (angle mirrored).
        public double[] Pixel(double[] cyl)
        {
            double a = Math.Abs(cyl[0]);
            return new[] { Mirror + Math.Max(0, U.Eval(a, cyl[1])), V.Eval(a, cyl[1]) };
        }

        public float[] At(Face f, double[] p)
        {
            var c = f.Cyl(p);
            if (Mode == "cell")
            {
                double u = Math.Max(0, Math.Min(1, (c[0] - Range[0]) / (Range[1] - Range[0])));
                double v = Math.Max(0, Math.Min(1, (c[1] - Range[2]) / (Range[3] - Range[2])));
                return CellUv(u, v);
            }
            var px = Pixel(c);
            return new[] { (float)(px[0] / Size), (float)(1 - px[1] / Size) };
        }
    }

    /// The face cell of the sheet (the 4x4 grid's cell 12, bottom left), 2 texels of the
    /// sheet's 1024 kept at its edges.
    static float[] CellUv(double u, double v)
    {
        const double cell = 0.25, e = 2.0 / 1024;
        return new[] { (float)(e + (cell - 2 * e) * u), (float)(e + (cell - 2 * e) * v) };
    }

    /// The lost face mesh of a hero's `<name>Face:jntBipHeadPoint` renderer (lost-objects.tsv
    /// kind `mesh`, stand-in `face:<hero>`): the head over the face rig, its eyes (where the
    /// atlas has an eyeball), ears, sunglasses (`glasses=eyes|up` in the hero's rig row).
    static byte[] FaceMesh(string folder, string hero, long meshId, string name)
    {
        var f = Face.Get(folder, hero);
        var uv = FaceUv.Get(f);
        var rig = f.Rig;
        var verts = new List<double[]>(); var uvs = new List<float[]>(); var tris = new List<int>();
        var triCentre = new List<double[]>();   // the point each triangle faces away from
        var skinIndex = new List<int[]>(); var skinWeight = new List<float[]>();
        Func<string, int> boneOf = n => { int i = rig.Names.IndexOf(f.Prefix + n); if (i < 0) throw new InvalidDataException(hero + ": no bone " + n); return i; };
        int root = rig.Names.IndexOf(f.Prefix + "faceRoot");
        if (root < 0) root = 0;
        var markers = f.SkinMarkers.Concat(new[] { "jaw" }).Where(n => f.L.ContainsKey(n) && rig.Names.Contains(f.Prefix + n)).ToList();
        var jaw = markers.ToDictionary(n => n, n => f.OnJaw(n));
        var markerBone = markers.ToDictionary(n => n, boneOf);
        Action<double[]> skin = p =>
        {
            double half;
            double my = f.MouthY(p[0], out half);
            bool nearMouth = Math.Abs(p[0]) < half * 1.5 && Math.Abs(p[1] - my) < 0.6 && p[2] > f.C[2];
            bool below = p[1] < my;
            var ws = new List<KeyValuePair<int, double>>();
            foreach (var n in markers)
            {
                if (nearMouth && jaw[n] != below) continue;
                double d = Len(Sub(p, f.L[n])) / 0.32;
                double wt = Math.Exp(-d * d);
                if (wt > 0.01) ws.Add(new KeyValuePair<int, double>(markerBone[n], wt));
            }
            ws.Add(new KeyValuePair<int, double>(root, 0.15));
            var top = ws.OrderByDescending(x => x.Value).Take(4).ToList();
            double sum = top.Sum(x => x.Value);
            skinIndex.Add(Enumerable.Range(0, 4).Select(i => i < top.Count ? top[i].Key : 0).ToArray());
            skinWeight.Add(Enumerable.Range(0, 4).Select(i => i < top.Count ? (float)(top[i].Value / sum) : 0f).ToArray());
        };
        Action<int> rigid = b => { skinIndex.Add(new[] { b, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 }); };

        // the head: a grid of directions round the cranium's centre, denser at the face (columns
        // round from the back's seam, rings from the top)
        const int rings = 150, sides = 180;
        int first = verts.Count;
        for (int i = 0; i <= rings; i++)
        {
            double t = (double)i / rings, th = Math.PI * (t + 0.6 * Math.Sin(2 * Math.PI * t) / (2 * Math.PI));
            for (int j = 0; j <= sides; j++)
            {
                double s = 2.0 * j / sides - 1, ph = Math.PI * (0.45 * s + 0.55 * s * s * s);
                var d = new[] { Math.Sin(th) * Math.Sin(ph), Math.Cos(th), Math.Sin(th) * Math.Cos(ph) };
                var p = f.Surface(d);
                verts.Add(p); uvs.Add(uv.At(f, p)); skin(p);
            }
        }
        Func<int, bool> inHole = v =>
        {
            if (uv.Hole == null) return false;
            var px = uv.Pixel(f.Cyl(verts[v]));
            double dx = (px[0] - uv.Hole[0]) / uv.Hole[2], dy = (px[1] - uv.Hole[1]) / uv.Hole[3];
            return dx * dx + dy * dy < 1;
        };
        for (int i = 0; i < rings; i++)
            for (int j = 0; j < sides; j++)
            {
                int a0 = first + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                if (!(inHole(a0) && inHole(a1) && inHole(b0))) { tris.AddRange(new[] { a0, a1, b0 }); triCentre.Add(f.C); }
                if (!(inHole(a1) && inHole(b1) && inHole(b0))) { tris.AddRange(new[] { a1, b1, b0 }); triCentre.Add(f.C); }
            }
        // a lit ellipsoid: centre, axes (unit, local), radii, a UV per point (its unit sphere
        // direction in the axes' frame), a skin per point
        Action<double[], double[][], double[], Func<double[], float[]>, Action<double[]>> ellipsoid = (c, ax, r, uvAt, skinAt) =>
        {
            const int er = 12, es = 16;
            int f0 = verts.Count;
            for (int i = 0; i <= er; i++)
                for (int j = 0; j <= es; j++)
                {
                    double th = Math.PI * i / er, ph = 2 * Math.PI * j / es;
                    var u = new[] { Math.Sin(th) * Math.Cos(ph), Math.Sin(th) * Math.Sin(ph), Math.Cos(th) };   // z: the front pole
                    var p = Add(c, Add(Add(Scale(ax[0], u[0] * r[0]), Scale(ax[1], u[1] * r[1])), Scale(ax[2], u[2] * r[2])));
                    verts.Add(p); uvs.Add(uvAt(u)); skinAt(p);
                }
            for (int i = 0; i < er; i++)
                for (int j = 0; j < es; j++)
                {
                    int a0 = f0 + i * (es + 1) + j, a1 = a0 + 1, b0 = a0 + es + 1, b1 = b0 + 1;
                    tris.AddRange(new[] { a0, b0, a1, a1, b0, b1 });
                    triCentre.Add(c); triCentre.Add(c);
                }
        };
        var unitX = new double[] { 1, 0, 0 }; var unitY = new double[] { 0, 1, 0 }; var unitZ = new double[] { 0, 0, 1 };
        Func<string, float[]> cellOf = part => { var c = SheetCellCentre(part); return new[] { (float)c[0], (float)c[1] }; };
        // the eyeballs (the atlas' eyeball picture: the iris at the front pole), each held by its eye
        if (uv.Ball != null)
            foreach (var eye in new[] { "LfEye", "RtEye" })
            {
                // its front at the head's surface in front of the eye, a little behind
                double lid = (f.L["FMarker10"][2] + f.L["FMarker11"][2]) / 2 - f.L[eye][2];
                double r = Opt(f, "eyeball", 0.92) * lid;
                var ray = Sub(f.L[eye], f.C); ray = Scale(ray, 1 / Len(ray));
                var skinAt = f.Surface(new[] { ray[0], ray[1], ray[2] });
                var at = new[] { f.L[eye][0], f.L[eye][1], f.L[eye][2] + (skinAt[2] - f.L[eye][2]) - r - 0.03 };
                int b = boneOf(eye);
                ellipsoid(at, new[] { unitX, unitY, unitZ }, new[] { r, r, r }, u =>
                {
                    double ang = Math.Acos(Math.Max(-1, Math.Min(1, u[2]))) / (Math.PI / 2), l = Math.Sqrt(u[0] * u[0] + u[1] * u[1]);
                    double k = l > 1e-9 ? ang * uv.Ball[2] / l : 0;
                    return new[] { (float)((uv.Ball[0] + u[0] * k) / uv.Size), (float)(1 - (uv.Ball[1] - u[1] * k) / uv.Size) };
                }, p => rigid(b));
            }
        // the ears: flat ellipsoids on the head's sides, behind the jaw's angle
        foreach (int sgn in new[] { 1, -1 })
        {
            var e = Opt3(f, "ear", new[] { 1.85, -0.45, -0.06 });   // angle, height, out
            var on = f.AtCyl(sgn * e[0], e[1]) ?? f.Surface(new[] { sgn * 1.0, 0, 0 });
            var outward = new[] { sgn * 1.0, 0, 0 };
            var c = Add(on, Scale(outward, e[2]));
            var back = new[] { 0, 0, -1.0 };
            ellipsoid(c, new[] { back, unitY, outward }, new[] { 0.24, 0.46, 0.11 }, u =>
            {
                if (uv.Mode == "cell") return cellOf("skin");
                double z = u[0] * 0.24, y = u[1] * 0.46;
                return new[] { (float)((uv.Ear[0] + z * uv.Ear[2]) / uv.Size), (float)(1 - (uv.Ear[1] - y * uv.Ear[2]) / uv.Size) };
            }, p => rigid(root));
        }
        // sunglasses: two dark lenses, a bridge and the arms to the ears, held by the sunglasses'
        // root (Bruce) or the face; `up`: pushed up onto the hair (Betty)
        if (f.Opt.ContainsKey("glasses"))
        {
            int b = rig.Names.IndexOf(f.Prefix + "jntSunGlassRoot");
            if (b < 0) b = root;
            bool up = f.Opt["glasses"] == "up";
            var lens = new List<double[]>();
            foreach (int sgn in new[] { 1, -1 })
            {
                double[] c, n;
                if (up)
                {
                    var d = Sub(new[] { sgn * 0.55, Opt(f, "glassesup", 1.9), -0.3 }, f.C); d = Scale(d, 1 / Len(d));
                    n = d; c = Add(f.Surface(d), Scale(d, 0.3));
                }
                else
                {
                    var eye = f.L[sgn > 0 ? "LfEye" : "RtEye"];
                    double front = Math.Max(f.L[sgn > 0 ? "FMarker11" : "FMarker10"][2], f.L[sgn > 0 ? "FMarker8" : "FMarker4"][2]);
                    c = new[] { eye[0] * 1.08, eye[1] - 0.05, front + 0.12 };
                    n = new[] { sgn * 0.12, 0, 1.0 }; n = Scale(n, 1 / Len(n));
                }
                var side = Cross(unitY, n); side = Scale(side, 1 / Len(side));
                var vert = Cross(n, side);
                var size = Opt3(f, "lens", new[] { 0.46, 0.29, 0.05 });   // half width, height, thickness
                ellipsoid(c, new[] { side, vert, n }, size, u => cellOf("glasses"), p => rigid(b));
                lens.Add(c);
                // the arm: from the lens' outer edge back to the ear
                var outer = Add(c, Scale(side, sgn * 0.46));
                var ear = f.AtCyl(sgn * 1.75, up ? 0.9 : -0.1);
                if (ear != null)
                {
                    ear = Add(ear, new[] { sgn * 0.08, 0, 0 });
                    var mid = Scale(Add(outer, ear), 0.5); var along = Sub(ear, outer); double l = Len(along); along = Scale(along, 1 / l);
                    var o1 = Cross(along, unitY); o1 = Scale(o1, 1 / Len(o1)); var o2 = Cross(along, o1);
                    ellipsoid(mid, new[] { o1, o2, along }, new[] { 0.04, 0.06, l / 2 }, u => cellOf("glasses"), p => rigid(b));
                }
            }
            var bm = Scale(Add(lens[0], lens[1]), 0.5); var bx = Sub(lens[0], lens[1]); double bl = Len(bx) - 0.8;
            ellipsoid(bm, new[] { unitY, unitZ, Scale(bx, 1 / Len(bx)) }, new[] { 0.04, 0.04, Math.Max(0.05, bl / 2 + 0.05) }, u => cellOf("glasses"), p => rigid(b));
        }
        // short hair under a hat (`cap=1`: no hair mesh of its own), in the sheet's hair colour;
        // FaceCap makes it in the world: back to the local frame, wound from the cranium's centre
        if (f.Opt.ContainsKey("cap"))
        {
            var cv = new List<double[]>(); var cn = new List<double[]>(); var ct = new List<int>();
            int c0 = verts.Count;
            FaceCap(f, root, cv, cn, uvs, ct, skinIndex, skinWeight, cellOf("hair"));
            verts.AddRange(cv.Select(f.ToLocal));
            foreach (int t in ct) tris.Add(c0 + t);
            for (int t = 0; t < ct.Count; t += 3) triCentre.Add(f.C);
        }
        // in the world, each triangle wound to be seen from outside (its cross product pointing
        // out: Unity's culling), the normals the triangles' round each vertex
        var world = verts.Select(f.ToWorld).ToList();
        var worldNormals = verts.Select(v => new double[3]).ToList();
        for (int t = 0; t < tris.Count; t += 3)
        {
            var n = Cross(Sub(world[tris[t + 1]], world[tris[t]]), Sub(world[tris[t + 2]], world[tris[t]]));
            var mid = Scale(Add(Add(world[tris[t]], world[tris[t + 1]]), world[tris[t + 2]]), 1 / 3.0);
            if (Dot(n, Sub(mid, f.ToWorld(triCentre[t / 3]))) < 0) { int k = tris[t + 1]; tris[t + 1] = tris[t + 2]; tris[t + 2] = k; n = Scale(n, -1); }
            for (int k = 0; k < 3; k++) worldNormals[tris[t + k]] = Add(worldNormals[tris[t + k]], n);
        }
        worldNormals = worldNormals.Select(n => { double l = Len(n); return l > 0 ? Scale(n, 1 / l) : f.Z; }).ToList();
        var normals = worldNormals.Select(n => new[] { Dot(n, f.X), Dot(n, f.Y), Dot(n, f.Z) }).ToList();
        // `wide=`: the atlas is the left part of a wider texture, the painted sheet with the face cell its right (Jack's)
        if (uv.Wide != 1) uvs = uvs.Select(t => new[] { (float)((t[0] + (uv.Mode == "cell" ? uv.Wide - 1 : 0)) / uv.Wide), t[1] }).ToList();
        if (FacePreview != null) WriteObj(Path.Combine(FacePreview, hero + ".obj"), verts, normals, uvs, tris);
        var bones = rig.Bones;
        var worlds = bones.Select(rig.World).ToList();
        double height = f.E / 0.052;
        return SkinnedMeshBytes(folder, name, bones, worlds, rig.World(rig.Renderer), world, worldNormals, uvs, skinIndex, skinWeight, tris, hero + "'s face " + f.Scene, height, (int)Opt(f, "submeshes", 1));
    }

    static double Opt(Face f, string key, double dflt) { return f.Opt.ContainsKey(key) ? Num(f.Opt[key]) : dflt; }
    static double[] Opt3(Face f, string key, double[] dflt) { return f.Opt.ContainsKey(key) ? Nums(f.Opt[key]) : dflt; }

    /// The centre of a part's cell of the sheet (`SheetTexture`).
    static double[] SheetCellCentre(string part)
    {
        int cell = Math.Max(0, Array.IndexOf(SheetCells, part));
        return new[] { (cell % 4) / 4.0 + 0.125, 1 - (cell / 4 + 1) / 4.0 + 0.125 };
    }

    static void WriteObj(string path, List<double[]> v, List<double[]> n, List<float[]> uv, List<int> tris)
    {
        using (var w = new StreamWriter(path))
        {
            foreach (var p in v) w.WriteLine("v {0} {1} {2}", p[0].ToString("0.#####", Inv), p[1].ToString("0.#####", Inv), p[2].ToString("0.#####", Inv));
            foreach (var t in uv) w.WriteLine("vt {0} {1}", t[0].ToString("0.#####", Inv), t[1].ToString("0.#####", Inv));
            foreach (var p in n) { double l = Len(p); l = l > 0 ? l : 1; w.WriteLine("vn {0} {1} {2}", (p[0] / l).ToString("0.###", Inv), (p[1] / l).ToString("0.###", Inv), (p[2] / l).ToString("0.###", Inv)); }
            for (int i = 0; i < tris.Count; i += 3)
                w.WriteLine("f {0}/{0}/{0} {1}/{1}/{1} {2}/{2}/{2}", tris[i] + 1, tris[i + 1] + 1, tris[i + 2] + 1);
        }
    }

    /// A hero's face cell (RGBA, rows from the bottom): the game folder's `faces/<hero>.png` when
    /// it is there (a size x size picture), else painted from the cabinet video (MONSTEREYE_VIDEO)
    /// and kept there for the next builds; null with neither.
    static byte[] FacePhoto(string hero, int size, int[] skin)
    {
        string dir = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(DataDir)), "faces");
        string png = Path.Combine(dir, hero + (size == 256 ? "" : "-" + size) + ".png");
        if (File.Exists(png))
            using (var b = new System.Drawing.Bitmap(png))
                if (b.Width == size && b.Height == size)
                {
                    var px = new byte[size * size * 4];
                    for (int y = 0; y < size; y++)
                        for (int x = 0; x < size; x++)
                        {
                            var c = b.GetPixel(x, size - 1 - y); int o = (y * size + x) * 4;
                            px[o] = c.R; px[o + 1] = c.G; px[o + 2] = c.B; px[o + 3] = 255;
                        }
                    Console.WriteLine("{0}'s face: {1}", hero, png);
                    return px;
                }
                else Console.WriteLine("{0}'s face: {1} is {2}x{3}, not {4}x{4}: painted again", hero, png, b.Width, b.Height, size);
        var painted = PaintFacePhoto(hero, size, skin);
        if (painted != null)
        {
            Directory.CreateDirectory(dir);
            using (var b = new System.Drawing.Bitmap(size, size))
            {
                for (int y = 0; y < size; y++)
                    for (int x = 0; x < size; x++)
                    {
                        int o = (y * size + x) * 4;
                        b.SetPixel(x, size - 1 - y, System.Drawing.Color.FromArgb(255, painted[o], painted[o + 1], painted[o + 2]));
                    }
                b.Save(png, System.Drawing.Imaging.ImageFormat.Png);
            }
            Console.WriteLine("{0}'s face: kept in {1}", hero, png);
        }
        return painted;
    }

    /// A hero's face painted from the cabinet video's frames (hero-faces.tsv `photo` rows) into
    /// a size x size cell (RGBA, rows from the bottom), over `skin`; null without the video.
    static byte[] PaintFacePhoto(string hero, int size, int[] skin)
    {
        string video = Environment.GetEnvironmentVariable("MONSTEREYE_VIDEO");
        var photos = HeroRows(hero, "photo");
        if (string.IsNullOrEmpty(video) || photos.Count == 0)
            return null;
        if (!File.Exists(video))
        {
            Console.WriteLine("{0}'s face: no video {1}, a plain face", hero, video);
            return null;
        }
        var expect = HeroRows("video", "duration").Select(c => Num(c[2])).FirstOrDefault();
        double duration = VideoDuration(video);
        if (expect > 0 && Math.Abs(duration - expect) > 1)
        {
            Console.WriteLine("{0}'s face: {1} lasts {2} s, not the {3} s of hero-faces.tsv's frames: a plain face", hero, video, duration, expect);
            return null;
        }
        var f = Face.Get(DataDir, hero);
        var uv = FaceUv.Get(f);
        // the head's points over the cell: a grid of places, each texel between them
        const int g = 160;
        var grid = new double[g + 1, g + 1][];
        for (int i = 0; i <= g; i++)
            for (int j = 0; j <= g; j++)
                grid[i, j] = f.AtCyl(uv.Range[0] + (uv.Range[1] - uv.Range[0]) * j / g, uv.Range[2] + (uv.Range[3] - uv.Range[2]) * i / g);
        var shots = photos.Select(c => new Shot(f, video, c)).ToList();
        // each texel: the frames' colours by how squarely each saw the place (its mirror's a
        // little, for what a frame did not see), and how much of it to keep over the skin
        var colour = new double[size * size][];
        var keep = new double[size * size];
        // `lipcolour=r,g,b,strength`: the lips tinted (frames too pale there), the line between them darkened
        var lipColour = f.Opt.ContainsKey("lipcolour") ? Nums(f.Opt["lipcolour"]) : null;
        var lips = new double[size * size]; var lipLine = new double[size * size];
        double edgeTexels = 2.0 * size / 256;   // the cell's edge kept as CellUv keeps it
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double u = Math.Max(0, Math.Min(1, (x + 0.5 - edgeTexels) / (size - 2 * edgeTexels)));
                double v = Math.Max(0, Math.Min(1, (y + 0.5 - edgeTexels) / (size - 2 * edgeTexels)));
                double gu = u * g, gv = v * g;
                int j = Math.Min(g - 1, (int)gu), i = Math.Min(g - 1, (int)gv);
                double fu = gu - j, fv = gv - i;
                var p00 = grid[i, j]; var p01 = grid[i, j + 1]; var p10 = grid[i + 1, j]; var p11 = grid[i + 1, j + 1];
                if (p00 == null || p01 == null || p10 == null || p11 == null) continue;
                var p = Add(Add(Scale(p00, (1 - fu) * (1 - fv)), Scale(p01, fu * (1 - fv))), Add(Scale(p10, (1 - fu) * fv), Scale(p11, fu * fv)));
                // the normal over a wider step (the nose's sides stay seen)
                int j0 = Math.Max(0, j - 2), j1 = Math.Min(g, j + 3), i0 = Math.Max(0, i - 2), i1 = Math.Min(g, i + 3);
                if (grid[i, j0] == null || grid[i, j1] == null || grid[i0, j] == null || grid[i1, j] == null) continue;
                var n = Cross(Sub(grid[i, j1], grid[i, j0]), Sub(grid[i1, j], grid[i0, j]));
                if (Len(n) > 0) n = Scale(n, 1 / Len(n));
                if (Dot(n, Sub(p, f.C)) < 0) n = Scale(n, -1);
                var cyl = f.Cyl(p);
                if (lipColour != null && p[2] > f.C[2]) lips[y * size + x] = f.Lips(p[0], p[1], out lipLine[y * size + x]);
                double sw = 0, area = 0; var acc = new double[3];
                foreach (var s in shots)
                {
                    double inArea = s.InArea(cyl);
                    if (inArea <= 0) continue;
                    foreach (bool mirror in new[] { false, true })
                    {
                        var q = mirror ? new[] { -p[0], p[1], p[2] } : p;
                        var qn = mirror ? new[] { -n[0], n[1], n[2] } : n;
                        double vis = Dot(qn, s.View);
                        if (vis <= -0.2) continue;
                        var col = s.Sample(q);
                        if (col == null) continue;
                        double wt = Math.Pow(Math.Max(0, vis) + 0.1, 3) * s.Weight * inArea * s.MaskAt(q) * (mirror ? s.MirrorWeight : 1);
                        for (int k = 0; k < 3; k++) acc[k] += col[k] * wt;
                        sw += wt;
                        area = Math.Max(area, inArea);
                    }
                }
                if (sw <= 0) continue;
                int o = y * size + x;
                colour[o] = acc.Select(c => c / sw).ToArray();
                double edge = Math.Min(Math.Min(u, 1 - u), Math.Min(v, 1 - v));
                keep[o] = Math.Min(1, sw / 0.02) * Math.Min(1, edge / 0.04) * area;
            }
        // the frames' skin matched to the sheet's (the body's) skin: the mean of the texels kept
        // whole, between their darkest and brightest quarters
        var whole = Enumerable.Range(0, size * size).Where(o => colour[o] != null && keep[o] > 0.95).OrderBy(o => colour[o].Sum()).ToList();
        var gain = new double[] { 1, 1, 1 };
        if (whole.Count > 100)
        {
            var mid = whole.Skip(whole.Count / 4).Take(whole.Count / 2).ToList();
            double match = shots.Max(s => s.Match);
            for (int k = 0; k < 3; k++) gain[k] = 1 + (skin[k] / mid.Average(o => colour[o][k]) - 1) * match;
        }
        // `flat=`: the frame's own light evened out (the game lights the face again): where the
        // blurred picture is brighter than the skin it is brought down to it, a little up in the dark
        double flat = shots.Max(s => s.Flat);
        if (flat > 0)
        {
            var sumL = new double[(size + 1) * (size + 1)]; var sumK = new double[(size + 1) * (size + 1)];
            for (int y = 0; y < size; y++)
                for (int x = 0; x < size; x++)
                {
                    int o = y * size + x, q = (y + 1) * (size + 1) + x + 1; double k0 = colour[o] != null ? keep[o] + 1e-6 : 0;
                    double l = k0 > 0 ? 0.299 * colour[o][0] * gain[0] + 0.587 * colour[o][1] * gain[1] + 0.114 * colour[o][2] * gain[2] : 0;
                    sumL[q] = sumL[q - 1] + sumL[q - size - 1] - sumL[q - size - 2] + l * k0;
                    sumK[q] = sumK[q - 1] + sumK[q - size - 1] - sumK[q - size - 2] + k0;
                }
            double skinL = 0.299 * skin[0] + 0.587 * skin[1] + 0.114 * skin[2];
            int r = size / 24; double contrast = shots.Min(s => s.Contrast);
            for (int y = 0; y < size; y++)
                for (int x = 0; x < size; x++)
                {
                    int o = y * size + x; if (colour[o] == null) continue;
                    int x0 = Math.Max(0, x - r), x1 = Math.Min(size, x + r + 1), y0 = Math.Max(0, y - r), y1 = Math.Min(size, y + r + 1);
                    Func<double[], double> box = a => a[y1 * (size + 1) + x1] - a[y0 * (size + 1) + x1] - a[y1 * (size + 1) + x0] + a[y0 * (size + 1) + x0];
                    double mean = box(sumL) / Math.Max(1e-9, box(sumK)), ratio = skinL / Math.Max(8, mean);
                    double f2 = Math.Pow(ratio, ratio < 1 ? flat : 0.25 * flat);
                    // the skin's own small contrast softened (`contrast=`), the darks (eyes, brows, beard) kept
                    double lum = 0.299 * colour[o][0] * gain[0] + 0.587 * colour[o][1] * gain[1] + 0.114 * colour[o][2] * gain[2];
                    double dark = Math.Max(0, Math.Min(1, (0.62 - lum * f2 / skinL) / 0.3));
                    double to = mean + (lum - mean) * (contrast + (1 - contrast) * dark);
                    f2 *= to / Math.Max(1, lum);
                    // and never far brighter than the skin, its hue drawn to the skin's
                    double l2 = lum * f2, top = skinL * 1.12;
                    if (l2 > top) { f2 *= (top + (l2 - top) * 0.25) / l2; l2 = lum * f2; }
                    double hue = 0.75 * (1 - dark) * flat;
                    colour[o] = colour[o].Select((v, k) => (v * gain[k] * f2 * (1 - hue) + skin[k] * l2 / skinL * hue) / gain[k]).ToArray();
                }
        }
        var pixels = new byte[size * size * 4];
        for (int o = 0; o < size * size; o++)
        {
            var c = skin.Select(k => (double)k).ToArray();
            if (colour[o] != null)
                for (int k = 0; k < 3; k++) c[k] += (colour[o][k] * gain[k] - c[k]) * keep[o];
            if (lipColour != null)
            {
                double shade = (0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]) / (0.299 * skin[0] + 0.587 * skin[1] + 0.114 * skin[2]);
                for (int k = 0; k < 3; k++)
                    c[k] = (c[k] + (lipColour[k] * (0.5 + 0.5 * shade) - c[k]) * lips[o] * lipColour[3]) * (1 - 0.5 * lipLine[o]);
            }
            for (int k = 0; k < 3; k++) pixels[o * 4 + k] = (byte)Math.Max(0, Math.Min(255, Math.Round(c[k])));
            pixels[o * 4 + 3] = 255;
        }
        Console.WriteLine("{0}'s face: painted from {1} frames of {2}", hero, shots.Count, Path.GetFileName(video));
        return pixels;
    }

    static double VideoDuration(string video)
    {
        var psi = new ProcessStartInfo("ffprobe", "-v error -show_entries format=duration -of csv=p=0 \"" + video + "\"") { RedirectStandardOutput = true, UseShellExecute = false };
        using (var p = Process.Start(psi))
        {
            string s = p.StandardOutput.ReadToEnd().Trim();
            p.WaitForExit();
            double d;
            return double.TryParse(s, NumberStyles.Float, Inv, out d) ? d : 0;
        }
    }

    /// A video frame (ffmpeg, RGB) at a time.
    static byte[] VideoFrame(string video, double time, out int width, out int height)
    {
        width = 1920; height = 1080;
        var psi = new ProcessStartInfo("ffmpeg", string.Format(Inv, "-v error -ss {0} -i \"{1}\" -frames:v 1 -vf scale={2}:{3} -f rawvideo -pix_fmt rgb24 -", time, video, width, height))
        { RedirectStandardOutput = true, UseShellExecute = false };
        using (var p = Process.Start(psi))
        using (var ms = new MemoryStream())
        {
            p.StandardOutput.BaseStream.CopyTo(ms);
            p.WaitForExit();
            var b = ms.ToArray();
            if (b.Length != width * height * 3) throw new InvalidDataException(video + " at " + time + " s: no frame");
            return b;
        }
    }

    /// A photo row: `<hero> photo <time> <landmark>=x,y... [weight=] [mirror=] [levels=lo,hi,gamma]
    /// [gain=r,g,b] [sat=] [mask=x0,y0,x1,y1;...]`: the frame, an affine camera fitted on the
    /// landmarks (the rig's bones by short name, in the frame's pixels) and a thin plate spline
    /// over what is left, the colour fix.
    sealed class Shot
    {
        public double[] View;              // toward the camera, local
        public double Weight = 1, MirrorWeight = 0.05, Match = 1, Flat = 0;
        double[] area = { 1.3, -3, 1.3 };   // the places the frame paints: |angle|, height from, to
        byte[] img; int w, h;
        double[] cx, cy;                   // the camera: x = cx . (p, 1)
        Tps rx, ry;
        double lo = 0, hi = 255, gamma = 1, sat = 1, soft = 10;
        public double Contrast = 1;
        double[] gain = { 1, 1, 1 };
        List<double[]> masks = new List<double[]>();

        public Shot(Face f, string video, string[] row)
        {
            var o = Fields(row.Skip(3));
            img = VideoFrame(video, Num(row[2]), out w, out h);
            if (o.ContainsKey("weight")) Weight = Num(o["weight"]);
            if (o.ContainsKey("mirror")) MirrorWeight = Num(o["mirror"]);
            if (o.ContainsKey("levels")) { var l = Nums(o["levels"]); lo = l[0]; hi = l[1]; gamma = l[2]; }
            if (o.ContainsKey("gain")) gain = Nums(o["gain"]);
            if (o.ContainsKey("sat")) sat = Num(o["sat"]);
            if (o.ContainsKey("soft")) soft = Num(o["soft"]);
            if (o.ContainsKey("contrast")) Contrast = Num(o["contrast"]);
            if (o.ContainsKey("flat")) Flat = Num(o["flat"]);
            if (o.ContainsKey("match")) Match = Num(o["match"]);
            if (o.ContainsKey("area")) area = Nums(o["area"]);
            if (o.ContainsKey("mask")) masks = o["mask"].Split(';').Select(Nums).ToList();
            var pts = o.Where(kv => f.L.ContainsKey(kv.Key)).Select(kv => new { P = f.L[kv.Key], I = Nums(kv.Value) }).ToList();
            if (pts.Count < 5) throw new InvalidDataException(f.Hero + " photo " + row[2] + ": fewer than 5 landmarks");
            // least squares: x = c . (p, 1), for each image axis
            Func<int, double[]> fit = axis =>
            {
                var a = new double[4, 5];
                foreach (var q in pts)
                {
                    var v = new[] { q.P[0], q.P[1], q.P[2], 1 };
                    for (int i = 0; i < 4; i++) { for (int j = 0; j < 4; j++) a[i, j] += v[i] * v[j]; a[i, 4] += v[i] * q.I[axis]; }
                }
                for (int i = 0; i < 4; i++) a[i, i] += 1e-6;
                return Solve(a, 4);
            };
            cx = fit(0); cy = fit(1);
            var view = Cross(new[] { cx[0], cx[1], cx[2] }, new[] { cy[0], cy[1], cy[2] });
            View = Scale(view, 1 / Len(view));
            if (View[2] < 0) View = Scale(View, -1);
            var src = pts.Select(q => Project0(q.P)).ToList();
            rx = Tps.Fit(src, pts.Select((q, k) => q.I[0] - src[k][0]).ToList(), 50);
            ry = Tps.Fit(src, pts.Select((q, k) => q.I[1] - src[k][1]).ToList(), 50);
            double err = Math.Sqrt(pts.Select((q, k) => Math.Pow(q.I[0] - src[k][0], 2) + Math.Pow(q.I[1] - src[k][1], 2)).Average());
            Console.WriteLine("{0} photo {1} s: {2} landmarks, affine camera within {3} px, view {4}", f.Hero, row[2], pts.Count, err.ToString("0.0", Inv),
                string.Join(",", View.Select(x => x.ToString("0.00", Inv))));
        }

        /// How much of a place the frame paints: 1 inside the oval of its area, to 0 a third
        /// past it.
        public double InArea(double[] cyl)
        {
            double yc = (area[1] + area[2]) / 2, hy = (area[2] - area[1]) / 2;
            double r = Math.Sqrt(Math.Pow(cyl[0] / area[0], 2) + Math.Pow((cyl[1] - yc) / hy, 2));
            return Math.Max(0, Math.Min(1, (1.15 - r) / 0.35));
        }

        double[] Project0(double[] p) { return new[] { cx[0] * p[0] + cx[1] * p[1] + cx[2] * p[2] + cx[3], cy[0] * p[0] + cy[1] * p[1] + cy[2] * p[2] + cy[3] }; }

        /// 0 inside a mask, to 1 `soft` pixels out of it.
        double MaskWeight(double x, double y)
        {
            double w0 = 1;
            foreach (var m in masks)
            {
                double dx = Math.Max(0, Math.Max(m[0] - x, x - m[2])), dy = Math.Max(0, Math.Max(m[1] - y, y - m[3]));
                w0 = Math.Min(w0, Math.Min(1, Math.Sqrt(dx * dx + dy * dy) / soft));
            }
            return w0;
        }
        public double MaskAt(double[] p) { var q = Project0(p); return MaskWeight(q[0] + rx.Eval(q[0], q[1]), q[1] + ry.Eval(q[0], q[1])); }

        public double[] Sample(double[] p)
        {
            var q = Project0(p);
            double x = q[0] + rx.Eval(q[0], q[1]), y = q[1] + ry.Eval(q[0], q[1]);
            if (x < 0 || y < 0 || x >= w - 1 || y >= h - 1) return null;
            if (MaskWeight(x, y) <= 0) return null;
            int x0 = (int)x, y0 = (int)y; double fx = x - x0, fy = y - y0;
            var c = new double[3];
            for (int k = 0; k < 3; k++)
            {
                Func<int, int, double> at = (xx, yy) => img[(yy * w + xx) * 3 + k];
                double v = at(x0, y0) * (1 - fx) * (1 - fy) + at(x0 + 1, y0) * fx * (1 - fy) + at(x0, y0 + 1) * (1 - fx) * fy + at(x0 + 1, y0 + 1) * fx * fy;
                v = Math.Max(0, Math.Min(1, (v - lo) / (hi - lo)));
                c[k] = Math.Pow(v, gamma) * 255 * gain[k];
            }
            double luma = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            for (int k = 0; k < 3; k++) c[k] = luma + (c[k] - luma) * sat;
            return c;
        }
    }

    /// A cap of hair over a hero's head (HairMesh with `face=<hero>`): the head's surface pushed
    /// out, above a hairline that runs from the forehead (the rig row's `hairline=front,side,back`
    /// heights) down the sides to the nape, held by the head bone.
    static void FaceCap(Face f, int bone, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int> tris, List<int[]> skinIndex, List<float[]> skinWeight, float[] uv = null)
    {
        var hl = Opt3(f, "hairline", new[] { 0.6, -0.2, -1.9 });
        double thick = Opt(f, "hairthickness", 0.14), locks = Opt(f, "hairlocks", 0.3);
        const int rings = 100, sides = 160;
        var index = new int[(rings + 1) * (sides + 1)];
        int first = verts.Count;
        for (int i = 0; i <= rings; i++)
            for (int j = 0; j <= sides; j++)
            {
                double th = Math.PI * i / rings, ph = Math.PI * (2.0 * j / sides - 1);
                var d = new[] { Math.Sin(th) * Math.Sin(ph), Math.Cos(th), Math.Sin(th) * Math.Cos(ph) };
                var p = f.Surface(d);
                double ang = f.Cyl(p)[0], a = Math.Abs(ang) / (Math.PI / 2);
                double line = a < 1 ? hl[0] + (hl[1] - hl[0]) * a : hl[1] + (hl[2] - hl[1]) * (a - 1);
                line += Opt(f, "caplift", 0) * Math.Max(0, 1.3 - a);   // behind the cards' roots in front
                // locks: the edge in points (`hairlocks=depth`), the cap's thickness uneven
                line -= locks * Math.Pow(Math.Abs(Math.Sin(ang * 7)), 3);
                index[i * (sides + 1) + j] = -1;
                if (p[1] < line) continue;
                index[i * (sides + 1) + j] = verts.Count;
                double bump = 1 + 0.35 * Math.Sin(ang * 11 + p[1] * 3) * Math.Sin(p[1] * 5 - ang * 4);
                verts.Add(f.ToWorld(Add(p, Scale(d, thick * bump))));
                normals.Add(f.DirToWorld(d));
                uvs.Add(uv ?? new[] { (float)j / sides, (float)i / rings });
                skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
            }
        var centre = f.ToWorld(f.C);
        for (int i = 0; i < rings; i++)
            for (int j = 0; j < sides; j++)
            {
                int a0 = index[i * (sides + 1) + j], a1 = index[i * (sides + 1) + j + 1], b0 = index[(i + 1) * (sides + 1) + j], b1 = index[(i + 1) * (sides + 1) + j + 1];
                if (a0 >= 0 && b0 >= 0 && a1 >= 0) Wind(verts, tris, a0, b0, a1, centre);
                if (a1 >= 0 && b0 >= 0 && b1 >= 0) Wind(verts, tris, a1, b0, b1, centre);
            }
    }

    /// A triangle seen from outside (its cross product pointing out, away from `inside`).
    static void Wind(List<double[]> verts, List<int> tris, int a, int b, int c, double[] inside)
    {
        var n = Cross(Sub(verts[b], verts[a]), Sub(verts[c], verts[a]));
        if (Dot(n, Sub(verts[a], inside)) < 0) tris.AddRange(new[] { a, c, b });
        else tris.AddRange(new[] { a, b, c });
    }

    /// A straw hat over a hero's head (BodyMesh with `hat=1` and `face=<hero>`): a crown round
    /// the cranium, a dark band, a brim drooping a little, revolved round the head's axis;
    /// `hat=brim height,brim radius,crown radius[,crown over the head]`, `hatcurl=` (the brim's
    /// sides up), `hattilt=` (back, radians), `hatz=` (forward) in the rig row.
    static void FaceHat(Face f, int bone, float[] straw, float[] band, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int> tris, List<int[]> skinIndex, List<float[]> skinWeight)
    {
        var h = Opt3(f, "hat", new[] { 0.95, 2.8, 1.7 });
        double yb = h[0], top = f.Surface(new double[] { 0, 1, 0 })[1] + (h.Length > 3 ? h[3] : 0.3), rc = h[2];
        // the profile (radius, height, normal's radius and height components, band?)
        var prof = new List<double[]>();
        for (int k = 0; k <= 6; k++)
        {
            double t = k / 6.0 * Math.PI / 2;   // the dome: from the top down to the wall
            prof.Add(new[] { rc * 0.92 * Math.Sin(t), top - 0.45 * (1 - Math.Cos(t)), Math.Sin(t), Math.Cos(t), 0 });
        }
        prof.Add(new[] { rc, yb + 0.36, 1, 0, 0 });
        prof.Add(new[] { rc, yb + 0.35, 1, 0, 1 }); prof.Add(new[] { rc, yb + 0.05, 1, 0, 1 });
        prof.Add(new[] { rc, yb + 0.05, 0, 1, 0 });
        // (`hatshape=cowboy`: finer, to bend it)
        bool cowboy = f.Opt.ContainsKey("hatshape") && f.Opt["hatshape"] == "cowboy";
        int bends = cowboy ? 8 : 2;
        for (int k = 1; k <= bends; k++) { double q = (double)k / bends; prof.Add(new[] { rc + (h[1] - rc) * q, yb - 0.25 * Math.Pow(q, 2.3), 0.05 + 0.15 * q, 1, 0 }); }
        prof.Add(new[] { h[1] + 0.04, yb - 0.31, 1, 0, 0 });
        prof.Add(new[] { h[1], yb - 0.33, -0.2, -1, 0 });
        for (int k = bends - 1; k >= 0; k--) { double q = (double)k / bends; prof.Add(new[] { rc + (h[1] - rc) * q, yb - 0.03 - 0.29 * Math.Pow(q, 2.3), -0.05, -1, 0 }); }
        var axis = new[] { 0, 0, f.C[2] + Opt(f, "hatz", 0.1) };
        double tilt = Opt(f, "hattilt", 0.12);   // back a little (radians round x)
        const int sides = 48;
        int first = verts.Count;
        for (int k = 0; k < prof.Count; k++)
            for (int j = 0; j <= sides; j++)
            {
                double ph = 2 * Math.PI * j / sides;
                // the brim curled up at the sides (`hatcurl`), the more the farther out
                double curl = Opt(f, "hatcurl", 0.0) * Math.Pow(Math.Sin(ph), 2) * Math.Max(0, (prof[k][0] - rc) / (h[1] - rc));
                var p = new[] { prof[k][0] * Math.Sin(ph), prof[k][1] + curl, prof[k][0] * Math.Cos(ph) };
                var n = new[] { prof[k][2] * Math.Sin(ph), prof[k][3], prof[k][2] * Math.Cos(ph) };
                if (cowboy)
                {
                    // felt: the brim rolled up at the sides and drawn in, low in front and behind;
                    // the crown narrow, pinched in front, a crease along its top
                    double q = Math.Max(0, (prof[k][0] - rc) / (h[1] - rc)), side = Math.Pow(Math.Sin(ph), 2);
                    if (q > 0) p = new[] { p[0] * (1 - 0.2 * q * side), prof[k][1] + Opt(f, "hatcurl", 0.0) * side * Math.Pow(q, 1.6) - 0.22 * q * q * (1 - side), p[2] * (1 + 0.06 * q) };
                    else
                    {
                        double up = Math.Max(0, Math.Min(1, (p[1] - yb - 0.35) / Math.Max(0.1, top - yb - 0.35))), z = p[2] / rc;
                        double x = p[0] * (1 - 0.12 * up - 0.3 * up * Smooth(z));
                        p = new[] { x, p[1] - 0.42 * up * Math.Exp(-Math.Pow(x / (0.33 * rc), 2)) * (1 - 0.3 * z * z) + 0.12 * up * z, p[2] * (1 + 0.05 * up) };
                    }
                }
                Func<double[], double[]> rot = v => new[] { v[0], v[1] * Math.Cos(tilt) + v[2] * Math.Sin(tilt), -v[1] * Math.Sin(tilt) + v[2] * Math.Cos(tilt) };
                p = Add(rot(p), axis); n = rot(n);
                verts.Add(f.ToWorld(p));
                var wn = f.DirToWorld(n); normals.Add(Scale(wn, 1 / Len(wn)));
                uvs.Add(prof[k][4] > 0 ? band : straw);
                skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
            }
        int firstTri = tris.Count;
        for (int k = 0; k + 1 < prof.Count; k++)
            for (int j = 0; j < sides; j++)
            {
                int a0 = first + k * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                foreach (var t in new[] { new[] { a0, b0, a1 }, new[] { a1, b0, b1 } })
                {
                    var cr = Cross(Sub(verts[t[1]], verts[t[0]]), Sub(verts[t[2]], verts[t[0]]));
                    if (Len(cr) < 1e-12) continue;
                    if (Dot(cr, normals[t[0]]) < 0) tris.AddRange(new[] { t[0], t[2], t[1] }); else tris.AddRange(t);
                }
            }
        if (cowboy) new MeshLists { V = verts, N = normals, UV = uvs, T = tris, BI = skinIndex, BW = skinWeight }.Normals(first, firstTri);
    }

    /// --faces: the heroes' face meshes (OBJ) and photo cells (PPM) into a folder.
    static int FacePreviews(string game, string tools, string output)
    {
        ToolDir = tools; DataDir = Path.Combine(game, "MonsterEye_Data"); FacePreview = output;
        Directory.CreateDirectory(output);
        foreach (var row in File.ReadAllLines(Path.Combine(tools, "hero-faces.tsv")).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t')).Where(c => c[1] == "rig"))
        {
            string hero = row[0];
            FaceMesh(DataDir, hero, long.Parse(row[4]), hero + "Face");
            {
                var f = Face.Get(DataDir, hero);
                var v = new List<double[]>(); var n = new List<double[]>(); var t = new List<float[]>(); var tr = new List<int>();
                FaceCap(f, 0, v, n, t, tr, new List<int[]>(), new List<float[]>());
                if (f.Opt.ContainsKey("hat")) FaceHat(f, 0, new float[2], new float[2], v, n, t, tr, new List<int[]>(), new List<float[]>());
                WriteObj(Path.Combine(output, hero + "-cap.obj"), v.Select(f.ToLocal).ToList(), n.Select(x => new[] { Dot(x, f.X), Dot(x, f.Y), Dot(x, f.Z) }).ToList(), t, tr);
                Console.WriteLine("{0}: cap {1} vertices, centre {2}, eyes {3}", hero, v.Count, string.Join(",", f.C), f.E);
            }
            var cell = FacePhoto(hero, 256, new[] { 200, 150, 120 });
            if (cell != null)
                using (var s = File.Create(Path.Combine(output, hero + "-cell.ppm")))
                {
                    var head = System.Text.Encoding.ASCII.GetBytes("P6\n256 256\n255\n");
                    s.Write(head, 0, head.Length);
                    for (int y = 255; y >= 0; y--)
                        for (int x = 0; x < 256; x++) { int o = (y * 256 + x) * 4; s.WriteByte(cell[o]); s.WriteByte(cell[o + 1]); s.WriteByte(cell[o + 2]); }
                }
        }
        return 0;
    }
}

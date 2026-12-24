// Monster Eye 5D: the heroes' bodies, clothes and hair (docs/IMPLEMENTATION.md, Monster Eye 5D,
// *The heroes*). Their meshes and textures are lost (encrypted sharedassets2): the bodies are
// lofted over the skeletons of the scenes (hero-bodies.tsv), their clothes painted here after
// the cabinet videos, the hair made of strand cards over the face meshes' heads.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// MONSTEREYE_PREVIEW=<folder>: the hero meshes (world OBJ) and textures (PPM) written there too.
    static string HeroPreview = Environment.GetEnvironmentVariable("MONSTEREYE_PREVIEW");

    static int DumpFace(string game, string tools, string hero)
    {
        ToolDir = tools; DataDir = Path.Combine(game, "MonsterEye_Data");
        var f = Face.Get(DataDir, hero);
        var uv = FaceUv.Get(f);
        foreach (var kv in f.L.OrderBy(k => k.Key))
        {
            var t = uv.At(f, kv.Value);
            Console.WriteLine("{0}\t{1}\tuv={2:0.000},{3:0.000}", kv.Key, string.Join(",", kv.Value.Select(x => x.ToString("0.00", Inv))), t[0], t[1]);
        }
        return 0;
    }

    static int DumpBones(string game, string scene, string obj, long mesh)
    {
        var rig = Rig.Read(Path.Combine(game, "MonsterEye_Data"), scene, obj, mesh);
        for (int i = 0; i < rig.Bones.Count; i++)
        {
            var p = rig.Position(rig.Bones[i]);
            Console.WriteLine("{0}\t{1}\t{2}", i, rig.Names[i], string.Join(" ", p.Select(x => x.ToString("0.000", Inv))));
        }
        return 0;
    }

    /// hero-bodies.tsv rows of a hero and key, as `name=value` fields.
    /// --heroes: the heroes' meshes (OBJ, world space) and textures (PPM) of lost-objects.tsv into
    /// a folder, from a built game folder, without building it.
    static int HeroPreviews(string game, string tools, string output)
    {
        ToolDir = tools; DataDir = Path.Combine(game, "MonsterEye_Data"); HeroPreview = output;
        Directory.CreateDirectory(output);
        foreach (var c in File.ReadAllLines(Path.Combine(tools, "lost-objects.tsv")).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t')).Where(c => c.Length > 4))
        {
            var at = c[3].Split(':');
            if (c[2] == "texture" && at[0] == "hero") HeroTexture(DataDir, c[4], c[3].Substring(5));
            else if (c[2] == "texture" && at[0] == "strands") StrandTexture(c[4], c[3].Substring(8));
            else if (c[2] == "texture" && at[0] == "parts") PartsTexture(DataDir, c[4], c[3].Substring(6));
            else if (c[2] == "mesh" && at[0] == "body") BodyMesh(DataDir, at[1], at[2], long.Parse(c[1]), c[4], at.Skip(3).ToArray());
            else if (c[2] == "mesh" && at[0] == "face") FaceMesh(DataDir, at[1], long.Parse(c[1]), c[4]);
            else if (c[2] == "mesh" && at[0] == "hair") HairMesh(DataDir, at[1], at[2], at[3], long.Parse(c[1]), c[4], at.Length > 4 && at[4].StartsWith("face=") ? at[4].Substring(5) : null);
        }
        return 0;
    }

    static Dictionary<string, string> BodyRow(string hero, string key)
    {
        string path = Path.Combine(ToolDir, "hero-bodies.tsv");
        var row = File.ReadAllLines(path).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'))
            .FirstOrDefault(c => c[0] == hero && c[1] == key);
        return row == null ? new Dictionary<string, string>() : Fields(row.Skip(2));
    }

    static double[] RowNums(Dictionary<string, string> row, string key, double[] dflt) { return row.ContainsKey(key) ? Nums(row[key]) : dflt; }
    static double RowNum(Dictionary<string, string> row, string key, double dflt) { return row.ContainsKey(key) ? Num(row[key]) : dflt; }

    static double Smooth(double x) { x = Math.Max(0, Math.Min(1, x)); return x * x * (3 - 2 * x); }
    static double Lerp(double a, double b, double t) { return a + (b - a) * t; }
    static double[] Norm(double[] a) { double l = Len(a); return l > 1e-12 ? Scale(a, 1 / l) : new double[] { 0, 1, 0 }; }
    static double[] Perp(double[] a, double[] axis) { return Sub(a, Scale(axis, Dot(a, axis))); }

    /// A smooth curve through keys (x ascending): Catmull-Rom's tangents, the ends flat.
    static double Curve(double[] xs, double[] ys, double x)
    {
        int n = xs.Length;
        if (x <= xs[0]) return ys[0];
        if (x >= xs[n - 1]) return ys[n - 1];
        int i = 0;
        while (i + 2 < n && x > xs[i + 1]) i++;
        double h = xs[i + 1] - xs[i], t = (x - xs[i]) / h;
        Func<int, double> slope = k => k <= 0 || k >= n - 1 ? 0 : (ys[k + 1] - ys[k - 1]) / (xs[k + 1] - xs[k - 1]);
        double m0 = slope(i) * h, m1 = slope(i + 1) * h, t2 = t * t, t3 = t2 * t;
        return (2 * t3 - 3 * t2 + 1) * ys[i] + (t3 - 2 * t2 + t) * m0 + (-2 * t3 + 3 * t2) * ys[i + 1] + (t3 - t2) * m1;
    }

    /// The lists of a skinned mesh in the making (world space).
    sealed class MeshLists
    {
        public List<double[]> V = new List<double[]>(), N = new List<double[]>(); public List<float[]> UV = new List<float[]>();
        public List<int> T = new List<int>(); public List<int[]> BI = new List<int[]>(); public List<float[]> BW = new List<float[]>();
        public int Add(double[] p, float[] uv, int[] bi, float[] bw)
        {
            V.Add(p); N.Add(new double[3]); UV.Add(uv); BI.Add(bi); BW.Add(bw);
            return V.Count - 1;
        }
        /// The normals of the vertices from `first` on: their triangles' (by area), the vertices
        /// at one place (a tube's seam) sharing theirs.
        public void Normals(int first, int firstTri)
        {
            var sum = new Dictionary<string, double[]>();
            Func<double[], string> key = p => string.Join(",", p.Select(x => Math.Round(x * 2e4)));
            for (int t = firstTri; t < T.Count; t += 3)
            {
                var n = Cross(Sub(V[T[t + 1]], V[T[t]]), Sub(V[T[t + 2]], V[T[t]]));
                for (int k = 0; k < 3; k++)
                {
                    if (T[t + k] < first) continue;
                    string kk = key(V[T[t + k]]);
                    double[] s; if (!sum.TryGetValue(kk, out s)) sum[kk] = s = new double[3];
                    s[0] += n[0]; s[1] += n[1]; s[2] += n[2];
                }
            }
            for (int v = first; v < V.Count; v++) { double[] s; N[v] = sum.TryGetValue(key(V[v]), out s) ? Norm(s) : new double[] { 0, 1, 0 }; }
        }
    }

    /// A ring of a tube: its centre, its offset at an angle (0 at the part's front, + toward its
    /// left), its v and its skin.
    sealed class Ring
    {
        public double[] C; public Func<double, double[]> Off; public double V; public int[] BI; public float[] BW;
    }

    /// Skin weights from (bone, weight) pairs: the 4 largest, normalised.
    static void SkinOf(IEnumerable<KeyValuePair<int, double>> ws, out int[] bi, out float[] bw)
    {
        var top = ws.Where(x => x.Value > 1e-4 && x.Key >= 0).GroupBy(x => x.Key).Select(g => new KeyValuePair<int, double>(g.Key, g.Sum(x => x.Value)))
            .OrderByDescending(x => x.Value).Take(4).ToList();
        double s = top.Sum(x => x.Value);
        bi = Enumerable.Range(0, 4).Select(i => i < top.Count ? top[i].Key : 0).ToArray();
        bw = Enumerable.Range(0, 4).Select(i => i < top.Count ? (float)(top[i].Value / s) : 0f).ToArray();
    }

    /// A tube through rings, `sides` round (a seam at the back: angle -pi and pi), its UVs by
    /// `uv(angle, v)`, its ends closed by fans when asked. Wound to face out of the rings' centres.
    static void Tube(MeshLists m, List<Ring> rings, int sides, Func<double, double, float[]> uv, bool capStart, bool capEnd, double domeStart = 0.55, double domeEnd = 0.55)
    {
        int first = m.V.Count;
        foreach (var r in rings)
            for (int j = 0; j <= sides; j++)
            {
                double ph = -Math.PI + 2 * Math.PI * j / sides;
                m.Add(Add(r.C, r.Off(ph)), uv(ph, r.V), r.BI, r.BW);
            }
        Action<int, int, int, double[]> tri = (a, b, c, inside) => Wind(m.V, m.T, a, b, c, inside);
        for (int i = 0; i + 1 < rings.Count; i++)
        {
            var mid = Scale(Add(rings[i].C, rings[i + 1].C), 0.5);
            for (int j = 0; j < sides; j++)
            {
                int a0 = first + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                tri(a0, b0, a1, mid); tri(a1, b0, b1, mid);
            }
        }
        foreach (bool start in new[] { true, false })
        {
            if (start ? !capStart : !capEnd) continue;
            var r = start ? rings[0] : rings[rings.Count - 1];
            var next = start ? rings[1] : rings[rings.Count - 2];
            int row = first + (start ? 0 : rings.Count - 1) * (sides + 1);
            // a dome: rings shrinking out along the tube, then its tip; its inside toward the next ring
            var along = Norm(Sub(r.C, next.C));
            double rad = Enumerable.Range(0, 8).Average(k => Len(r.Off(Math.PI * k / 4))) * (start ? domeStart : domeEnd);
            for (int k = 1; k <= 3; k++)
            {
                double th = Math.PI / 2 * k / 4;
                int row2 = m.V.Count;
                for (int j = 0; j <= sides; j++)
                {
                    double ph = -Math.PI + 2 * Math.PI * j / sides;
                    m.Add(Add(Add(r.C, Scale(along, rad * Math.Sin(th))), Scale(r.Off(ph), Math.Cos(th))), uv(ph, r.V), r.BI, r.BW);
                }
                for (int j = 0; j < sides; j++)
                {
                    tri(row + j, row2 + j, row + j + 1, next.C); tri(row + j + 1, row2 + j, row2 + j + 1, next.C);
                }
                row = row2;
            }
            int c = m.Add(Add(r.C, Scale(along, rad)), uv(0, r.V), r.BI, r.BW);
            for (int j = 0; j < sides; j++) tri(row + j, row + j + 1, c, next.C);
        }
    }

    /// The point at arc length fraction s of a polyline, and its direction.
    static double[] AlongPolyline(List<double[]> pts, double s, out double[] dir)
    {
        var seg = new List<double>();
        for (int i = 0; i + 1 < pts.Count; i++) seg.Add(Len(Sub(pts[i + 1], pts[i])));
        double total = seg.Sum(), at = Math.Max(0, Math.Min(1, s)) * total;
        for (int i = 0; i < seg.Count; i++)
        {
            if (at <= seg[i] || i == seg.Count - 1)
            {
                double t = seg[i] > 0 ? Math.Min(1, at / seg[i]) : 0;
                var d0 = Norm(Sub(pts[i + 1], pts[i]));
                // the direction blended over the joints (a smooth bend)
                double[] d = d0;
                if (t < 0.3 && i > 0) d = Norm(Add(Scale(Norm(Sub(pts[i], pts[i - 1])), 0.5 * (0.3 - t) / 0.3), Scale(d0, 1 - 0.5 * (0.3 - t) / 0.3)));
                else if (t > 0.7 && i + 2 < pts.Count) d = Norm(Add(Scale(Norm(Sub(pts[i + 2], pts[i + 1])), 0.5 * (t - 0.7) / 0.3), Scale(d0, 1 - 0.5 * (t - 0.7) / 0.3)));
                dir = d;
                return Add(pts[i], Scale(Sub(pts[i + 1], pts[i]), t));
            }
            at -= seg[i];
        }
        dir = Norm(Sub(pts[pts.Count - 1], pts[pts.Count - 2]));
        return pts[pts.Count - 1];
    }

    /// The arc length fraction of a polyline nearest a point.
    static double NearestOnPolyline(List<double[]> pts, double[] p)
    {
        double total = 0, best = 0, bestD = double.MaxValue, run = 0;
        for (int i = 0; i + 1 < pts.Count; i++) total += Len(Sub(pts[i + 1], pts[i]));
        for (int i = 0; i + 1 < pts.Count; i++)
        {
            var d = Sub(pts[i + 1], pts[i]); double l = Len(d);
            double t = l > 0 ? Math.Max(0, Math.Min(1, Dot(Sub(p, pts[i]), d) / (l * l))) : 0;
            double dist = Len(Sub(p, Add(pts[i], Scale(d, t))));
            if (dist < bestD) { bestD = dist; best = (run + t * l) / total; }
            run += l;
        }
        return best;
    }

    // ---- the sheet's regions (2048 square; Jack's to the right of his readable atlas) ----

    /// The heroes' painted sheet: the regions of the lofted body (u round from the back's seam,
    /// v along), the face mesh's cells of the 4x4 grid (face 12, glasses 13, skin 0, hair 1, hat
    /// 8, band 14) where the old sheet had them.
    static float[] RegionUv(string region, double ph, double t)
    {
        double a = (ph + Math.PI) / (2 * Math.PI);   // 0..1 round
        t = Math.Max(0, Math.Min(1, t));
        const double e = 4.0 / 2048;
        Func<double, double, double, double, float[]> rect = (u0, u1, v0, v1) =>
            new[] { (float)(u0 + e + (u1 - u0 - 2 * e) * a), (float)(v0 + e + (v1 - v0 - 2 * e) * t) };
        switch (region)
        {
            case "torso": return rect(0.5, 1.0, 0.5, 1.0);
            case "arm": return rect(0.0, 0.25, 0.5, 0.75);
            case "leg": return new[] { (float)(0.25 + e + (0.25 - 2 * e) * a), (float)(0.75 - e - (0.5 - 2 * e) * t) };
            case "shoe": return rect(0.5, 0.75, 0.25, 0.5);
            case "hand": return rect(0.75, 1.0, 0.25, 0.5);
            case "collar": return rect(0.75, 1.0, 0.0, 0.25);
            case "neck": return rect(0.0, 0.25, 0.75, 1.0);
        }
        throw new InvalidDataException("no sheet region " + region);
    }

    /// A body's profile (hero-bodies.tsv): the torso's half widths, front and back depths at its
    /// keys (crotch, hip, waist, chest, shoulder, shoulder top, neck), in units of the pelvis to
    /// head distance; the limbs' radii along them.
    sealed class BodyProfile
    {
        public double[] W, F, B; public double Bust, Pecs, Belly;
        public double[] Arm, Leg; public double Neck;
        public static BodyProfile Get(string hero)
        {
            var t = BodyRow(hero, "torso"); var l = BodyRow(hero, "limbs");
            if (t.Count == 0) throw new InvalidDataException("hero-bodies.tsv: no torso row for " + hero);
            return new BodyProfile
            {
                W = Nums(t["w"]), F = Nums(t["f"]), B = Nums(t["b"]),
                Bust = RowNum(t, "bust", 0), Pecs = RowNum(t, "pecs", 0), Belly = RowNum(t, "belly", 0),
                Arm = RowNums(l, "arm", new[] { 0.075, 0.065, 0.052, 0.055, 0.04 }),
                Leg = RowNums(l, "leg", new[] { 0.14, 0.115, 0.083, 0.09, 0.052 }),
                Neck = RowNum(l, "neck", 0.08),
            };
        }
    }

    /// The lofted body (BodyMesh's `shape=<hero>`): one continuous torso from the crotch to the
    /// neck through the spine's bones (its sections by the profile, the bust, the shoulders as
    /// wide as the upper arms' joints), the neck, tubes along the legs to shoes and, without a
    /// readable arm, along the arms to hands with fingers; each ring skinned to the bones around
    /// it, blended over the joints. UVs on the painted sheet's regions (`uvMap` moves them).
    /// `part`: `down` the legs and shoes only, `up` all but them (the Doctor's two meshes).
    static void LoftBody(Rig rig, string hero, bool readableArms, MeshLists m, Func<float[], float[]> uvMap, string part = null)
    {
        int firstVertex = m.V.Count, firstTri = m.T.Count;
        var prof = BodyProfile.Get(hero);
        var names = rig.Names; var bones = rig.Bones;
        // the skeleton's joints by name (the renderer's bones or not: Bruce's calves and forearms
        // are not, their twist bones are), their positions and the bones their skin goes to
        int pelvisBone = names.FindIndex(n => n.EndsWith(" Pelvis"));
        if (pelvisBone < 0) throw new InvalidDataException(hero + ": no pelvis");
        string pre = names[pelvisBone].Substring(0, names[pelvisBone].Length - " Pelvis".Length);
        var joints = new List<long>();
        Func<string, int> find = w =>
        {
            long t = rig.Find(pre + w);
            if (t == 0) { int i = names.FindIndex(n => n.EndsWith(w, StringComparison.OrdinalIgnoreCase)); if (i < 0) return -1; t = bones[i]; }
            int k = joints.IndexOf(t); if (k < 0) { joints.Add(t); k = joints.Count - 1; }
            return k;
        };
        Func<int, double[]> P = i => rig.Position(joints[i]);
        Func<int, int> B = i =>
        {
            long t = joints[i];
            int b = bones.IndexOf(t);
            if (b >= 0) return b;
            List<long> kids;
            if (rig.ChildrenOf.TryGetValue(t, out kids)) foreach (long k in kids) if (bones.Contains(k)) return bones.IndexOf(k);
            for (long fa = rig.FatherOf(t); fa != 0; fa = rig.FatherOf(fa)) if (bones.Contains(fa)) return bones.IndexOf(fa);
            return pelvisBone;
        };
        int pelvis = find(" Pelvis"), spine = find(" Spine"), spine1 = find(" Spine1"), neck = find(" Neck");
        int head = find(" Head");
        if (head < 0) { int hb = names.IndexOf("head"); if (hb >= 0) { joints.Add(bones[hb]); head = joints.Count - 1; } }
        int thL = find(" L Thigh"), thR = find(" R Thigh"), uaL = find(" L UpperArm"), uaR = find(" R UpperArm");
        if (new[] { pelvis, spine, neck, head, thL, thR, uaL, uaR }.Any(i => i < 0))
            throw new InvalidDataException(hero + ": a body bone missing");
        double U = Len(Sub(P(head), P(pelvis)));
        var up = Norm(Sub(P(neck), P(pelvis)));
        var leftHip = Norm(Perp(Sub(P(thL), P(thR)), up));
        var frontHip = Norm(Cross(up, leftHip));
        var nose = rig.FaceFront(joints[head]);
        if (Dot(frontHip, nose) < 0) Console.WriteLine("{0}: the body's front is away from the face (turned head?)", hero);
        // the torso's centre line: the crotch, pelvis, spines, neck
        var crotch = Sub(P(pelvis), Scale(up, 0.12 * U));
        var line = new List<double[]> { crotch, P(pelvis), P(spine) };
        if (spine1 >= 0) line.Add(P(spine1));
        line.Add(P(neck));
        double sHip = NearestOnPolyline(line, Scale(Add(P(thL), P(thR)), 0.5));
        double sSh = NearestOnPolyline(line, Scale(Add(P(uaL), P(uaR)), 0.5));
        sSh = Math.Min(sSh, 0.94);
        var keys = new[] { 0, sHip, sHip + 0.38 * (sSh - sHip), sHip + 0.72 * (sSh - sHip), sSh, sSh + 0.55 * (1 - sSh), 1 };
        double shoulderW = Len(Perp(Sub(P(uaL), P(uaR)), up)) / 2 / U + prof.Arm[0] * 0.75;
        var W = prof.W.Select((w, i) => i == 4 ? shoulderW : w).ToArray();
        double sChest = keys[3];
        // the bones along the line and their places on it
        var spineBones = new List<int> { pelvis, spine };
        if (spine1 >= 0) spineBones.Add(spine1);
        spineBones.Add(neck);
        var spineS = spineBones.Select(b => NearestOnPolyline(line, P(b))).ToList();
        int clL = find(" L Clavicle"), clR = find(" R Clavicle");
        int chestL = names.FindIndex(n => n == "chest l"), chestR = names.FindIndex(n => n == "chest r");
        const double n_ = 2.3;   // the sections' superellipse
        Func<double, double> ex = x => Math.Sign(x) * Math.Pow(Math.Abs(x), 2 / n_);
        // the torso's section at s: half width, front and back by angle
        Func<double, double, double[]> section = (s, ph) =>
        {
            double w = Curve(keys, W, s), f = Curve(keys, prof.F, s), b = Curve(keys, prof.B, s);
            double x = Math.Sin(ph), y = Math.Cos(ph);
            if (y > 0)
            {
                double g = Math.Exp(-Math.Pow((s - sChest) / 0.075, 2));
                f += (prof.Bust * Math.Exp(-Math.Pow((Math.Abs(ph) - 0.5) / 0.32, 2)) + prof.Pecs * Math.Exp(-Math.Pow((Math.Abs(ph) - 0.45) / 0.45, 2))) * g;
                f += prof.Belly * Math.Exp(-Math.Pow((s - (keys[1] + keys[2]) / 2) / 0.12, 2)) * Math.Exp(-ph * ph / 0.6);
            }
            return new[] { w * ex(x) * U, (y > 0 ? f : b) * ex(y) * U };
        };
        int torsoFrom = m.V.Count, torsoTo = m.V.Count;
        if (part != "down")
        {
        var rings = new List<Ring>();
        const int torsoRings = 44, torsoSides = 56;
        for (int i = 0; i <= torsoRings; i++)
        {
            double s = (double)i / torsoRings;
            double[] dir;
            var c = AlongPolyline(line, s, out dir);
            // the frame: the hips' left turning to the shoulders' over the torso
            var leftSh = Norm(Perp(Sub(P(uaL), P(uaR)), dir));
            var left = Norm(Perp(Add(Scale(leftHip, 1 - Smooth((s - sHip) / (sSh - sHip))), Scale(leftSh, Smooth((s - sHip) / (sSh - sHip)))), dir));
            var front = Norm(Cross(dir, left));
            // the skin: the spine's bones by place, the clavicles at the shoulders, the thighs low
            var ws = new List<KeyValuePair<int, double>>();
            int k = 0;
            while (k + 1 < spineS.Count && s > spineS[k + 1]) k++;
            if (k + 1 >= spineS.Count) ws.Add(new KeyValuePair<int, double>(B(spineBones[k]), 1));
            else
            {
                double t = Smooth((s - spineS[k]) / Math.Max(1e-6, spineS[k + 1] - spineS[k]));
                ws.Add(new KeyValuePair<int, double>(B(spineBones[k]), 1 - t)); ws.Add(new KeyValuePair<int, double>(B(spineBones[k + 1]), t));
            }
            double ss = s;
            var lw = ws.ToList();
            rings.Add(new Ring { C = c, V = s, Off = ph => { var o = section(ss, ph); return Add(Scale(left, o[0]), Scale(front, o[1])); } });
            int[] bi; float[] bw; SkinOf(lw, out bi, out bw); rings[rings.Count - 1].BI = bi; rings[rings.Count - 1].BW = bw;
        }
        // per vertex skin over the shoulders, the bust and the hips: rings hold one skin, so the
        // torso's vertices are skinned after (by their place)
        int torsoFirst = m.V.Count;
        Tube(m, rings, torsoSides, (ph, v) => uvMap(RegionUv("torso", ph, v)), true, true, 0.12, 0.3);
        double[] dummy;
        for (int v = torsoFirst; v < m.V.Count; v++)
        {
            var p = m.V[v];
            double s = NearestOnPolyline(line, p);
            var ws = new List<KeyValuePair<int, double>>();
            for (int j = 0; j < 4; j++) if (m.BW[v][j] > 0) ws.Add(new KeyValuePair<int, double>(m.BI[v][j], m.BW[v][j]));
            double lat = Dot(Sub(p, AlongPolyline(line, s, out dummy)), Norm(Perp(Sub(P(uaL), P(uaR)), up))) / (shoulderW * U);
            double shoulder = Smooth((s - sChest) / (sSh - sChest + 0.05)) * Smooth((Math.Abs(lat) - 0.45) / 0.45);
            int cl = lat > 0 ? clL : clR, ua = lat > 0 ? uaL : uaR;
            if (cl >= 0) ws.Add(new KeyValuePair<int, double>(B(cl), 0.8 * shoulder));
            ws.Add(new KeyValuePair<int, double>(B(ua), 0.35 * shoulder * Smooth((Math.Abs(lat) - 0.75) / 0.25)));
            int ch = lat > 0 ? chestL : chestR;
            if (ch >= 0 && Dot(Sub(p, AlongPolyline(line, s, out dummy)), frontHip) > 0)
                ws.Add(new KeyValuePair<int, double>(ch, 1.2 * Math.Exp(-Math.Pow((s - sChest) / 0.07, 2)) * Math.Exp(-Math.Pow((Math.Abs(lat) - 0.4) / 0.25, 2))));
            double hipLat = Dot(Sub(p, AlongPolyline(line, s, out dummy)), leftHip);
            double hip = Smooth((sHip + 0.08 - s) / 0.12) * Smooth((Math.Abs(hipLat) / U - 0.05) / 0.12);
            ws.Add(new KeyValuePair<int, double>(B(hipLat > 0 ? thL : thR), 0.5 * hip));
            int[] bi; float[] bw; SkinOf(ws, out bi, out bw); m.BI[v] = bi; m.BW[v] = bw;
        }
        torsoTo = m.V.Count;
        }
        // a piece of cloth over the torso: `at` (u, v 0..1) gives its place on the torso (s along,
        // angle round) and how far off its surface, outward and up (U); outside and lining, each
        // vertex skinned as the torso's nearest
        Action<int, int, Func<double, double, double[]>, Func<double, double, double[]>> patch = (nu, nv, at, sheet) =>
        {
            double[] dir;
            var pts = new List<double[]>(); var uvs = new List<float[]>(); var skins = new List<int>();
            for (int i = 0; i <= nv; i++)
                for (int j = 0; j <= nu; j++)
                {
                    double u = (double)j / nu, v = (double)i / nv;
                    var q = at(u, v); double s = Math.Max(0, Math.Min(1, q[0]));
                    var c = AlongPolyline(line, s, out dir);
                    var leftSh = Norm(Perp(Sub(P(uaL), P(uaR)), dir));
                    double turn = Smooth((s - sHip) / (sSh - sHip));
                    var left = Norm(Perp(Add(Scale(leftHip, 1 - turn), Scale(leftSh, turn)), dir)); var front = Norm(Cross(dir, left));
                    var o = section(s, q[1]);
                    var on = Add(c, Add(Scale(left, o[0]), Scale(front, o[1])));
                    var outward = Norm(Add(Scale(left, o[0]), Scale(front, o[1])));
                    var p = Add(on, Add(Scale(outward, q[2] * U), Scale(up, q[3] * U)));
                    pts.Add(p);
                    var t = sheet(u, v); uvs.Add(uvMap(RegionUv("collar", t[0], t[1])));
                    int near = torsoFrom; double best = double.MaxValue;
                    for (int k = torsoFrom; k < torsoTo; k++) { double d = Len(Sub(m.V[k], on)); if (d < best) { best = d; near = k; } }
                    skins.Add(near);
                }
            foreach (bool inner in new[] { false, true })
            {
                int f0 = m.V.Count;
                for (int k = 0; k < pts.Count; k++)
                {
                    int i = k / (nu + 1), j = k % (nu + 1);
                    var du = Sub(pts[i * (nu + 1) + Math.Min(nu, j + 1)], pts[i * (nu + 1) + Math.Max(0, j - 1)]);
                    var dv = Sub(pts[Math.Min(nv, i + 1) * (nu + 1) + j], pts[Math.Max(0, i - 1) * (nu + 1) + j]);
                    var n = Norm(Cross(du, dv));
                    m.Add(inner ? Sub(pts[k], Scale(n, 0.004 * U)) : pts[k], uvs[k], m.BI[skins[k]], m.BW[skins[k]]);
                }
                for (int i = 0; i < nv; i++)
                    for (int j = 0; j < nu; j++)
                    {
                        int a0 = f0 + i * (nu + 1) + j, a1 = a0 + 1, b0 = a0 + nu + 1, b1 = b0 + 1;
                        m.T.AddRange(inner ? new[] { a0, b0, a1, a1, b0, b1 } : new[] { a0, a1, b0, a1, b1, b0 });
                    }
            }
        };
        // a tube along a chain of joints: radii at its joints (and the segments' middles)
        Action<List<double[]>, List<int>, double[], string, double[], double, bool, bool, double[]> chain = (pts, owner, radii, region, ref0, flatten, capS, capE, flatAxis) =>
        {
            var rr = new List<Ring>();
            double total = 0; for (int i = 0; i + 1 < pts.Count; i++) total += Len(Sub(pts[i + 1], pts[i]));
            const int per = 9;
            double[] prevFront = null;
            double flip = 0;
            for (int seg = 0; seg + 1 < pts.Count; seg++)
                for (int k = seg == 0 ? 0 : 1; k <= per; k++)
                {
                    double t = (double)k / per;
                    double run = 0; for (int i = 0; i < seg; i++) run += Len(Sub(pts[i + 1], pts[i]));
                    double s = (run + t * Len(Sub(pts[seg + 1], pts[seg]))) / total;
                    double[] dir;
                    var c = AlongPolyline(pts, s, out dir);
                    // radius: joint radii, a fuller middle
                    double r0 = radii[Math.Min(2 * seg, radii.Length - 1)], r1 = radii[Math.Min(2 * seg + 1, radii.Length - 1)], r2 = radii[Math.Min(2 * seg + 2, radii.Length - 1)];
                    double r = t < 0.5 ? Lerp(r0, r1, Smooth(t * 2)) : Lerp(r1, r2, Smooth(t * 2 - 1));
                    var front = prevFront == null ? Norm(Perp(ref0, dir)) : Norm(Perp(prevFront, dir));
                    prevFront = front;
                    var left = Norm(Cross(front, dir));
                    // one side for the whole chain: left toward the body's left where it can tell
                    if (flip == 0) flip = Dot(left, leftHip) < 0 && Math.Abs(Dot(dir, up)) > 0.5 ? -1 : 1;
                    left = Scale(left, flip);
                    var lf = left; var fr = front; double rad = r * U;
                    double fl = flatten;
                    var ws = new List<KeyValuePair<int, double>>();
                    ws.Add(new KeyValuePair<int, double>(B(owner[seg]), 1));
                    if (t < 0.25 && seg > 0) { ws[0] = new KeyValuePair<int, double>(B(owner[seg]), 0.5 + 2 * t); ws.Add(new KeyValuePair<int, double>(B(owner[seg - 1]), 0.5 - 2 * t)); }
                    if (t > 0.75 && seg + 1 < owner.Count) { ws[0] = new KeyValuePair<int, double>(B(owner[seg]), 0.5 + 2 * (1 - t)); ws.Add(new KeyValuePair<int, double>(B(owner[seg + 1]), 0.5 - 2 * (1 - t))); }
                    int[] bi; float[] bw; SkinOf(ws, out bi, out bw);
                    double[] fa = flatAxis;
                    rr.Add(new Ring
                    {
                        C = c, V = s, BI = bi, BW = bw,
                        Off = ph =>
                        {
                            var o = Add(Scale(fr, Math.Cos(ph) * rad), Scale(lf, Math.Sin(ph) * rad));
                            if (fa != null) { var ax = Norm(Perp(fa, dir)); o = Sub(o, Scale(ax, Dot(o, ax) * (1 - fl))); }
                            return o;
                        },
                    });
                }
            Tube(m, rr, 20, (ph, v) => uvMap(RegionUv(region, ph, v)), capS, capE);
        };
        Func<int, int, double[]> extend = (from, to) => Add(P(to), Scale(Sub(P(to), P(from)), 0.0));
        // the neck: from the shoulders' top into the head
        if (part != "down")
        {
            var top = Add(P(head), Scale(Norm(Sub(P(head), P(neck))), 0.06 * U));
            var start = Sub(P(neck), Scale(up, 0.06 * U));
            chain(new List<double[]> { start, P(neck), top }, new List<int> { neck, head }, new[] { prof.Neck * 1.15, prof.Neck * 1.05, prof.Neck, prof.Neck * 0.95, prof.Neck * 0.9 }, "neck", frontHip, 1, false, true, null);
        }
        // the legs: hip, knee, ankle, then the shoe from the heel to the toe
        foreach (string side in part == "up" ? new string[0] : new[] { "L", "R" })
        {
            int th = find(" " + side + " Thigh"), calf = find(" " + side + " Calf"), foot = find(" " + side + " Foot"), toe = find(" " + side + " Toe0");
            if (th < 0 || calf < 0 || foot < 0) continue;
            // from inside the hips (toward the body's middle and up), the thigh's top inside the torso
            var hipTop = Add(Add(P(th), Scale(up, 0.07 * U)), Scale(Sub(P(pelvis), P(th)), 0.5));
            chain(new List<double[]> { hipTop, P(th), P(calf), P(foot) }, new List<int> { th, th, calf }, new[] { prof.Leg[0] * 0.45, prof.Leg[0] * 0.72, prof.Leg[0] * 0.92, prof.Leg[1] * 1.02, prof.Leg[2], prof.Leg[3], prof.Leg[4] }, "leg", frontHip, 1, true, false, null);
            // the shoe: heel behind the ankle, the ball (the toe bone), the tip
            var shin = Norm(Sub(P(calf), P(foot)));
            var toeP = toe >= 0 ? P(toe) : Add(P(foot), Scale(Norm(Perp(frontHip, shin)), 0.18 * U));
            var fwd = Norm(Perp(Sub(toeP, P(foot)), shin));
            var heel = Add(Sub(P(foot), Scale(fwd, 0.08 * U)), Scale(shin, -0.055 * U));
            var mid = Add(Add(P(foot), Scale(fwd, 0.06 * U)), Scale(shin, -0.045 * U));
            var ball = Add(toeP, Scale(shin, 0.012 * U));
            var tip = Add(Add(toeP, Scale(fwd, 0.085 * U)), Scale(shin, 0.0 * U));
            int toeB = toe >= 0 ? toe : foot;
            chain(new List<double[]> { heel, mid, ball, tip }, new List<int> { foot, foot, toeB }, new[] { 0.055, 0.062, 0.064, 0.062, 0.058, 0.05, 0.03 }, "shoe", shin, 0.62, true, true, shin);
        }
        // the arms (without a readable one): shoulder, elbow, wrist, then the hand
        foreach (string side in part == "down" ? new string[0] : new[] { "L", "R" })
        {
            int ua = find(" " + side + " UpperArm"), fa = find(" " + side + " Forearm"), hand = find(" " + side + " Hand");
            if (ua < 0 || fa < 0 || hand < 0) continue;
            var outward = Norm(Sub(P(fa), P(ua)));
            if (readableArms)
            {
                // the sleeve's or skin's top over the shoulder, to where the readable arm begins
                var stubEnd = Add(P(ua), Scale(Sub(P(fa), P(ua)), 0.29));
                // from inside the torso's shoulder (toward the neck, the collar bone's), no ball on the shoulder
                int cl = find(" " + side + " Clavicle"); if (cl < 0) cl = ua;
                var inside = Sub(Lerp3(P(ua), P(neck), 0.4), Scale(up, 0.045 * U));
                double r0 = prof.Arm[0];
                chain(new List<double[]> { inside, P(ua), stubEnd }, new List<int> { cl, ua }, new[] { r0 * 0.5, r0 * 0.68, r0 * 0.8, r0 * 0.87, r0 * 0.88, r0 * 0.84, r0 * 0.74, r0 * 0.58, r0 * 0.35 }, "arm", frontHip, 1, true, true, null);
                continue;
            }
            var start = Sub(P(ua), Scale(outward, 0.05 * U));
            chain(new List<double[]> { start, P(ua), P(fa), P(hand) }, new List<int> { ua, ua, fa }, new[] { prof.Arm[0] * 0.8, prof.Arm[0] * 0.95, prof.Arm[0], prof.Arm[1], prof.Arm[2], prof.Arm[3], prof.Arm[4] }, "arm", frontHip, 1, true, false, null);
            // a loose rolled sleeve over the upper arm (limbs `sleeve=<end>,<looser>`: Bruce's), its
            // turned up cuff; painted as the collar
            var sl = RowNums(BodyRow(hero, "limbs"), "sleeve", null);
            if (sl != null)
            {
                Func<double, double[]> on = t => Add(P(ua), Scale(Sub(P(fa), P(ua)), t));
                double r = prof.Arm[0] * sl[1];
                chain(new List<double[]> { start, on(sl[0] * 0.5), on(sl[0]) }, new List<int> { ua, ua }, new[] { r * 0.85, r * 0.97, r, r, r * 0.97 }, "collar", frontHip, 1, true, true, null);
                chain(new List<double[]> { on(sl[0] - 0.2), on(sl[0] - 0.08), on(sl[0] + 0.02) }, new List<int> { ua, ua }, new[] { r * 1.05, r * 1.1, r * 1.1, r * 1.1, r * 1.06 }, "collar", frontHip, 1, true, true, null);
            }
            // the palm: the wrist to the knuckles (the fingers' first joints), flat
            var fingers = Enumerable.Range(0, 5).Select(k => find(" " + side + " Finger" + k)).ToList();
            var knuckles = fingers.Skip(1).Where(k => k >= 0).Select(P).ToList();
            if (knuckles.Count == 0) continue;
            var knuckle = Scale(knuckles.Aggregate(new double[3], Add), 1.0 / knuckles.Count);
            var across = knuckles.Count > 1 ? Norm(Sub(knuckles[0], knuckles[knuckles.Count - 1])) : leftHip;
            var palmDir = Norm(Sub(knuckle, P(hand)));
            var palmN = Norm(Cross(palmDir, across));
            chain(new List<double[]> { P(hand), Scale(Add(P(hand), knuckle), 0.5), knuckle }, new List<int> { hand, hand }, new[] { prof.Arm[4] * 1.05, prof.Arm[4] * 1.25, prof.Arm[4] * 1.3, prof.Arm[4] * 1.25, prof.Arm[4] * 1.15 }, "hand", palmN, 0.42, false, true, palmN);
            // the fingers: each chain of three bones and its tip
            for (int k = 0; k < 5; k++)
            {
                if (fingers[k] < 0) continue;
                var ch = new List<int> { fingers[k] };
                for (int q = 1; q <= 2; q++) { int b = find(" " + side + " Finger" + k + q); if (b >= 0) ch.Add(b); }
                var pts = ch.Select(P).ToList();
                if (pts.Count < 2) continue;
                pts.Add(Add(pts[pts.Count - 1], Scale(Sub(pts[pts.Count - 1], pts[pts.Count - 2]), 0.85)));
                double fr = (k == 0 ? 0.019 : 0.016) * (prof.Arm[4] / 0.04);
                var radii = Enumerable.Range(0, 2 * pts.Count - 1).Select(q => fr * (1 - 0.25 * q / (2.0 * pts.Count))).ToArray();
                var owners = ch.ToList(); while (owners.Count < pts.Count - 1) owners.Add(ch[ch.Count - 1]);
                chain(pts, owners, radii, "hand", palmN, 1, true, true, null);
            }
        }
        // Jack's collar: a white band round the neck's foot, open at the front
        var collar = BodyRow(hero, "collar");
        if (collar.ContainsKey("points") && part != "down")
        {
            // a fold-down collar (`points=` the length of its points, `open=` the angle between
            // them, `deep=` how far down the open neck its ends sit, `stand=` its height, `width=`)
            double open = RowNum(collar, "open", 0.5), points = RowNum(collar, "points", 0.14), deep = RowNum(collar, "deep", 0.1),
                stand = RowNum(collar, "stand", 0.05), wide = RowNum(collar, "width", 0.02);
            patch(48, 9, (u, v) =>
            {
                double q = 2 * u - 1, a = Math.Abs(q), end = Smooth((a - 0.72) / 0.28), tip = Math.Pow(Smooth((a - 0.6) / 0.4), 2);
                double s0 = 0.998 - deep * end;
                double ph = Math.PI + q * (Math.PI - open);
                if (v < 0.3) { double t = v / 0.3; return new[] { s0, ph, 0.002 + 0.006 * t, stand * t * (1 - 0.6 * end) }; }
                else
                {
                    double t = (v - 0.3) / 0.7;
                    // the leaf falls outward onto the shoulders and the chest, its points away from the opening
                    double away = q > 0 ? -1 : 1;
                    return new[] { s0 - t * (wide + (points + 0.03) * tip), ph + away * t * 0.35 * end, 0.008 + 0.016 * Math.Sin(Math.PI * Math.Min(1, t * 1.15)) + 0.006 * t, stand * (1 - 0.6 * end) * (1 - t * t) };
                }
            }, (u, v) => new[] { (2 * u - 1) * Math.PI * 0.98, 0.45 * v });
        }
        // a sling bag on the back (Jack's), from his right shoulder, where its strap comes, down to
        // the left: `w=` half widths (radians) and `thick=` along it
        var bag = BodyRow(hero, "bag");
        if (bag.Count > 0 && part != "down")
        {
            double[] bw_ = RowNums(bag, "w", new[] { 0.25, 0.7, 0.8 }), th = RowNums(bag, "thick", new[] { 0.05, 0.15, 0.17 }), along = RowNums(bag, "s", new[] { 0.95, 0.3 }), at = RowNums(bag, "at", new[] { 0.75, -0.3 });
            patch(28, 32, (u, v) =>
            {
                double b = 2 * u - 1, w = Curve(new[] { 0, 0.5, 1 }, bw_, v), h = Curve(new[] { 0, 0.5, 1 }, th, v);
                double round = Math.Pow(1 - Math.Pow(Math.Abs(b), 5), 0.6) * Math.Pow(1 - Math.Pow(Math.Abs(2 * v - 1), 9), 0.6);
                double corner = 1 - 0.25 * Math.Pow(Math.Abs(2 * v - 1), 6);
                return new[] { Lerp(along[0], along[1], v), Math.PI + Lerp(at[0], at[1], v) + b * w * corner, -0.012 + (h + 0.012) * round, 0 };
            }, (u, v) => new[] { (2 * u - 1) * Math.PI * 0.98, 0.52 + 0.47 * v });
        }
        if (collar.Count > 0 && !collar.ContainsKey("points") && part != "down")
        {
            double cr = RowNum(collar, "r", 0.11), ch = RowNum(collar, "height", 0.07), open = RowNum(collar, "open", 0.6);
            var c0 = Sub(P(neck), Scale(up, 0.035 * U)); var c1 = Add(c0, Scale(up, ch * U));
            var left = Norm(Perp(Sub(P(uaL), P(uaR)), up)); var front = Norm(Cross(up, left));
            foreach (bool inner in new[] { false, true })
            {
                var rr = new List<Ring>();
                for (int i = 0; i <= 3; i++)
                {
                    double t = i / 3.0, rad = (cr * (1 + 0.28 * t) + (inner ? -0.006 : 0)) * U;
                    var c = Add(c0, Scale(Sub(c1, c0), t));
                    int[] bi; float[] bw; SkinOf(new[] { new KeyValuePair<int, double>(B(neck), 0.6 + 0.4 * t), new KeyValuePair<int, double>(B(spine1 >= 0 ? spine1 : spine), 0.4 - 0.4 * t) }, out bi, out bw);
                    rr.Add(new Ring { C = c, V = t, BI = bi, BW = bw, Off = ph =>
                    {
                        // the open front: the band's ends turned out
                        double q = Math.Abs(ph) < open ? 0 : 1;
                        var o = Add(Scale(front, Math.Cos(ph) * rad * (0.85 + 0.15 * q)), Scale(left, Math.Sin(ph) * rad));
                        return o;
                    } });
                }
                int f0 = m.V.Count, t0 = m.T.Count;
                int sides = 40;
                // the band without its front (the opening): a tube over the back half's angles
                for (int i = 0; i < rr.Count; i++)
                    for (int j = 0; j <= sides; j++)
                    {
                        double ph = open + (2 * Math.PI - 2 * open) * j / sides;
                        m.Add(Add(rr[i].C, rr[i].Off(ph)), uvMap(RegionUv("collar", ph > Math.PI ? ph - 2 * Math.PI : ph, rr[i].V)), rr[i].BI, rr[i].BW);
                    }
                for (int i = 0; i + 1 < rr.Count; i++)
                    for (int j = 0; j < sides; j++)
                    {
                        int a0 = f0 + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                        var mid = Scale(Add(rr[i].C, rr[i + 1].C), 0.5);
                        // the inner layer seen from inside: wound from a point far out
                        var from = inner ? Add(mid, Scale(Sub(m.V[a0], mid), 50)) : mid;
                        Wind(m.V, m.T, a0, b0, a1, from); Wind(m.V, m.T, a1, b0, b1, from);
                    }
            }
        }
        // an open coat's skirt (the Doctor's): sections from the waist down (`y=` heights over the
        // pelvis, `w=`, `f=`, `b=` half width, front and back depth, `open=` the front's half
        // angle), outside and lining, each vertex held by the coat's bones (`bones=` their name's
        // part) near it, by the pelvis at the waist
        var coat = BodyRow(hero, "coat");
        if (coat.Count > 0 && part != "down")
        {
            double[] cy = RowNums(coat, "y", null), cw = RowNums(coat, "w", null), cf = RowNums(coat, "f", null), cb = RowNums(coat, "b", null);
            double open = RowNum(coat, "open", 0.4), backShift = RowNum(coat, "z", 0);
            var tails = Enumerable.Range(0, names.Count).Where(i => names[i].Contains(coat["bones"]) && Dot(Sub(rig.Position(bones[i]), P(pelvis)), up) < 0.15 * U
                && Math.Abs(Dot(Sub(rig.Position(bones[i]), P(pelvis)), leftHip)) < 0.5 * U).ToList();
            var tailAt = tails.Select(i => rig.Position(bones[i])).ToList();
            double yTop = cy[0], yBottom = cy[cy.Length - 1];
            var keysUp = cy.Reverse().ToArray();
            const int rows = 16, sides = 48;
            foreach (bool inner in new[] { false, true })
            {
                int f0 = m.V.Count;
                for (int i = 0; i <= rows; i++)
                {
                    double y = Lerp(yTop, yBottom, (double)i / rows);
                    double w = Curve(keysUp, cw.Reverse().ToArray(), y), f = Curve(keysUp, cf.Reverse().ToArray(), y), b = Curve(keysUp, cb.Reverse().ToArray(), y);
                    var c = Add(P(pelvis), Add(Scale(up, y * U), Scale(frontHip, backShift * U)));
                    for (int j = 0; j <= sides; j++)
                    {
                        double ph = open + (2 * Math.PI - 2 * open) * j / sides, x = Math.Sin(ph), z = Math.Cos(ph);
                        // light folds toward the hem
                        double fold = 1 + 0.03 * Math.Sin(ph * 9) * i / rows - (inner ? 0.02 : 0);
                        var p = Add(c, Add(Scale(leftHip, w * ex(x) * U * fold), Scale(frontHip, (z > 0 ? f : b) * ex(z) * U * fold)));
                        var ws = new List<KeyValuePair<int, double>>();
                        for (int k = 0; k < tails.Count; k++) ws.Add(new KeyValuePair<int, double>(tails[k], Math.Exp(-Math.Pow(Len(Sub(p, tailAt[k])) / (0.15 * U), 2)) + 1e-9));
                        double sum = ws.Sum(q => q.Value), hold = Smooth((y + 0.03) / Math.Max(0.02, yTop + 0.03));
                        ws = ws.Select(q => new KeyValuePair<int, double>(q.Key, q.Value / sum * (1 - hold))).OrderByDescending(q => q.Value).Take(3).ToList();
                        ws.Add(new KeyValuePair<int, double>(pelvisBone, hold));
                        int[] bi; float[] bw; SkinOf(ws, out bi, out bw);
                        m.Add(p, uvMap(RegionUv("collar", ph > Math.PI ? ph - 2 * Math.PI : ph, (double)i / rows)), bi, bw);
                    }
                }
                for (int i = 0; i < rows; i++)
                    for (int j = 0; j < sides; j++)
                    {
                        int a0 = f0 + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                        var mid = Add(P(pelvis), Scale(up, Lerp(yTop, yBottom, (i + 0.5) / rows) * U));
                        var from = inner ? Add(mid, Scale(Sub(m.V[a0], mid), 50)) : mid;
                        Wind(m.V, m.T, a0, b0, a1, from); Wind(m.V, m.T, a1, b0, b1, from);
                    }
            }
        }
        m.Normals(firstVertex, firstTri);
        if (HeroPreview != null)
            File.AppendAllText(Path.Combine(HeroPreview, "frames.txt"), hero + "\t" + string.Join(",", Scale(Add(P(pelvis), P(neck)), 0.5).Select(x => x.ToString("0.####", Inv)))
                + " " + string.Join(",", up.Select(x => x.ToString("0.####", Inv))) + " " + string.Join(",", frontHip.Select(x => x.ToString("0.####", Inv))) + " " + (4 * U).ToString("0.###", Inv) + " 32\n");
        Console.WriteLine("{0}: lofted body, {1} vertices (unit {2:0.000}, hips at {3:0.00}, shoulders at {4:0.00})", hero, m.V.Count, U, sHip, sSh);
    }

    // ---- textures ----

    /// A readable texture's pixels (RGBA, rows from the bottom: Unity's), its first image:
    /// DXT1, DXT5, RGBA32, ARGB32 or RGB24.
    static byte[] DecodeTexture(string folder, string file, long id, out int width, out int height)
    {
        var d = SerializedFile.Read(Path.Combine(folder, file)).Objects.Single(o => o.PathId == id && o.ClassId == TextureClass).Data;
        int at = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        width = BitConverter.ToInt32(d, at); height = BitConverter.ToInt32(d, at + 4);
        int format = BitConverter.ToInt32(d, at + 12);
        at += 16 + 4;              // the three flags, aligned
        at += 4 * 8;               // image count, dimension, filter, aniso, mip bias, wrap, lightmap format, colour space
        int length = BitConverter.ToInt32(d, at); at += 4;
        int w = width, h = height;
        var px = new byte[w * h * 4];
        if (format == 10 || format == 12)
        {
            int block = format == 10 ? 8 : 16;
            for (int by = 0; by < h / 4; by++)
                for (int bx = 0; bx < w / 4; bx++)
                {
                    int b = at + (by * (w / 4) + bx) * block;
                    var alpha = new byte[16];
                    for (int i = 0; i < 16; i++) alpha[i] = 255;
                    if (format == 12)
                    {
                        int a0 = d[b], a1 = d[b + 1];
                        ulong bits = 0; for (int i = 0; i < 6; i++) bits |= (ulong)d[b + 2 + i] << (8 * i);
                        for (int i = 0; i < 16; i++)
                        {
                            int k = (int)(bits >> (3 * i) & 7);
                            int a = k == 0 ? a0 : k == 1 ? a1 : a0 > a1 ? ((8 - k) * a0 + (k - 1) * a1) / 7 : k == 6 ? 0 : k == 7 ? 255 : ((6 - k) * a0 + (k - 1) * a1) / 5;
                            alpha[i] = (byte)a;
                        }
                        b += 8;
                    }
                    int c0 = d[b] | d[b + 1] << 8, c1 = d[b + 2] | d[b + 3] << 8;
                    Func<int, int[]> rgb = c => new[] { (c >> 11 & 31) * 255 / 31, (c >> 5 & 63) * 255 / 63, (c & 31) * 255 / 31 };
                    var p0 = rgb(c0); var p1 = rgb(c1);
                    var pal = new int[4][];
                    pal[0] = p0; pal[1] = p1;
                    if (c0 > c1 || format == 12)
                    {
                        pal[2] = Enumerable.Range(0, 3).Select(k => (2 * p0[k] + p1[k]) / 3).ToArray();
                        pal[3] = Enumerable.Range(0, 3).Select(k => (p0[k] + 2 * p1[k]) / 3).ToArray();
                    }
                    else { pal[2] = Enumerable.Range(0, 3).Select(k => (p0[k] + p1[k]) / 2).ToArray(); pal[3] = new[] { 0, 0, 0 }; }
                    uint idx = BitConverter.ToUInt32(d, b + 4);
                    for (int i = 0; i < 16; i++)
                    {
                        int x = bx * 4 + i % 4, y = by * 4 + i / 4, k = (int)(idx >> (2 * i) & 3);
                        int o = (y * w + x) * 4;
                        px[o] = (byte)pal[k][0]; px[o + 1] = (byte)pal[k][1]; px[o + 2] = (byte)pal[k][2];
                        px[o + 3] = format == 10 && c0 <= c1 && k == 3 ? (byte)0 : alpha[i];
                    }
                }
        }
        else if (format == 4 || format == 5 || format == 3)
        {
            int n = format == 3 ? 3 : 4;
            for (int i = 0; i < w * h; i++)
            {
                int s = at + i * n;
                if (format == 5) { px[i * 4] = d[s + 1]; px[i * 4 + 1] = d[s + 2]; px[i * 4 + 2] = d[s + 3]; px[i * 4 + 3] = d[s]; }
                else { px[i * 4] = d[s]; px[i * 4 + 1] = d[s + 1]; px[i * 4 + 2] = d[s + 2]; px[i * 4 + 3] = n == 4 ? d[s + 3] : (byte)255; }
            }
        }
        else throw new InvalidDataException(file + ":" + id + ": texture format " + format);
        return px;
    }

    /// A Texture2D (4.6, RGBA32) with its mipmaps (each the last halved; `alphaMax`: a texel's
    /// alpha the most of its four, so alpha-tested strands stay at a distance).
    static byte[] MipTexture(string name, int w, int h, byte[] px, int wrap, bool alphaMax)
    {
        var levels = new List<byte[]> { px };
        int lw = w, lh = h;
        while (lw > 1 || lh > 1)
        {
            int nw = Math.Max(1, lw / 2), nh = Math.Max(1, lh / 2);
            var prev = levels[levels.Count - 1]; var next = new byte[nw * nh * 4];
            for (int y = 0; y < nh; y++)
                for (int x = 0; x < nw; x++)
                    for (int k = 0; k < 4; k++)
                    {
                        int x0 = Math.Min(lw - 1, 2 * x), x1 = Math.Min(lw - 1, 2 * x + 1), y0 = Math.Min(lh - 1, 2 * y), y1 = Math.Min(lh - 1, 2 * y + 1);
                        int a = prev[(y0 * lw + x0) * 4 + k], b = prev[(y0 * lw + x1) * 4 + k], c = prev[(y1 * lw + x0) * 4 + k], e = prev[(y1 * lw + x1) * 4 + k];
                        next[(y * nw + x) * 4 + k] = (byte)(k == 3 && alphaMax ? Math.Max(Math.Max(a, b), Math.Max(c, e)) : (a + b + c + e + 2) / 4);
                    }
            levels.Add(next); lw = nw; lh = nh;
        }
        var all = levels.SelectMany(l => l).ToArray();
        return new Writer().Str(name).Int(w).Int(h).Int(all.Length).Int(4)
            .Bool(true).Bool(false).Bool(true).Align()
            .Int(1).Int(2).Int(1).Int(1).Int(0).Int(wrap).Int(0).Int(1)
            .Int(all.Length).Raw(all).Align().Bytes();
    }

    static void WritePpm(string path, int w, int h, byte[] px)
    {
        using (var s = File.Create(path))
        {
            var head = System.Text.Encoding.ASCII.GetBytes("P6\n" + w + " " + h + "\n255\n");
            s.Write(head, 0, head.Length);
            for (int y = h - 1; y >= 0; y--)
                for (int x = 0; x < w; x++) { int o = (y * w + x) * 4; s.WriteByte(px[o]); s.WriteByte(px[o + 1]); s.WriteByte(px[o + 2]); }
        }
    }

    /// A hero's painted texture (lost-objects.tsv stand-in `hero:<hero>[:<atlas file>:<id>]`): the
    /// sheet of the lofted body's regions and the face mesh's cells (HeroSheet), 2048 square;
    /// with a readable atlas, the atlas on the left and the sheet on the right (4096 x 2048: the
    /// body's `wide=1` UVs), the readable arms and face keeping the atlas.
    static byte[] HeroTexture(string folder, string name, string spec)
    {
        var a = spec.Split(':');
        string hero = a[0];
        const int size = 2048;
        var sheet = HeroSheet(hero, size);
        if (a.Length < 3)
        {
            if (HeroPreview != null) WritePpm(Path.Combine(HeroPreview, name + ".ppm"), size, size, sheet);
            return MipTexture(name, size, size, sheet, 1, false);
        }
        int aw, ah;
        var atlas = DecodeTexture(folder, a[1], long.Parse(a[2]), out aw, out ah);
        if (aw != size || ah != size) throw new InvalidDataException(spec + ": the atlas is not " + size);
        var px = new byte[2 * size * size * 4];
        for (int y = 0; y < size; y++)
        {
            Buffer.BlockCopy(atlas, y * size * 4, px, y * 2 * size * 4, size * 4);
            Buffer.BlockCopy(sheet, y * size * 4, px, (y * 2 * size + size) * 4, size * 4);
        }
        if (HeroPreview != null) WritePpm(Path.Combine(HeroPreview, name + ".ppm"), 2 * size, size, px);
        return MipTexture(name, 2 * size, size, px, 1, false);
    }

    /// A colour of hero-bodies.tsv's `colours` row (RRGGBB), as 0..1.
    static double[] HeroColour(Dictionary<string, string> pal, string key, string dflt)
    {
        string hex = pal.ContainsKey(key) ? pal[key] : dflt;
        int c = Convert.ToInt32(hex, 16);
        return new[] { (c >> 16 & 255) / 255.0, (c >> 8 & 255) / 255.0, (c & 255) / 255.0 };
    }

    static double[] Mix(double[] a, double[] b, double t) { return new[] { Lerp(a[0], b[0], t), Lerp(a[1], b[1], t), Lerp(a[2], b[2], t) }; }
    static double[] Lerp3(double[] a, double[] b, double t) { return Add(a, Scale(Sub(b, a), t)); }
    static double[] Shade(double[] a, double k) { return new[] { a[0] * k, a[1] * k, a[2] * k }; }

    /// The distance from a point to a segment (2D).
    static double SegDist(double x, double y, double x0, double y0, double x1, double y1)
    {
        double dx = x1 - x0, dy = y1 - y0, l2 = dx * dx + dy * dy;
        double t = l2 > 0 ? Math.Max(0, Math.Min(1, ((x - x0) * dx + (y - y0) * dy) / l2)) : 0;
        double ex = x - (x0 + t * dx), ey = y - (y0 + t * dy);
        return Math.Sqrt(ex * ex + ey * ey);
    }

    /// The sheet of a hero (RGBA rows from the bottom): each region of the lofted body painted
    /// by HeroPaint, the face cell from the cabinet video (FacePhoto), the flat cells.
    static byte[] HeroSheet(string hero, int size)
    {
        var pal = BodyRow(hero, "colours");
        var px = new byte[size * size * 4];
        var skin = HeroColour(pal, "skin", "D9A890");
        byte[] face = null;
        const int faceSize = 512;   // the sheet's cell
        if (pal.ContainsKey("photo")) face = FacePhoto(hero, faceSize, skin.Select(c => (int)(c * 255)).ToArray());
        Action<int, int, double[], double> put = (x, y, c, alpha) =>
        {
            int o = (y * size + x) * 4;
            for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Max(0, Math.Min(255, c[k] * 255 + 0.5));
            px[o + 3] = (byte)(alpha * 255);
        };
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double u = (x + 0.5) / size, v = (y + 0.5) / size;
                Func<double, double, double, double, double[]> local = (u0, u1, v0, v1) => new[] { ((u - u0) / (u1 - u0)) * 2 * Math.PI - Math.PI, (v - v0) / (v1 - v0) };
                string region = null; double[] at = null;
                if (u >= 0.5 && v >= 0.5) { region = "torso"; at = local(0.5, 1, 0.5, 1); }
                else if (u < 0.25 && v >= 0.5 && v < 0.75) { region = "arm"; at = local(0, 0.25, 0.5, 0.75); }
                else if (u >= 0.25 && u < 0.5 && v >= 0.25 && v < 0.75) { region = "leg"; at = local(0.25, 0.5, 0.75, 0.25); }
                else if (u >= 0.5 && u < 0.75 && v >= 0.25 && v < 0.5) { region = "shoe"; at = local(0.5, 0.75, 0.25, 0.5); }
                else if (u >= 0.75 && v >= 0.25 && v < 0.5) { region = "hand"; at = local(0.75, 1, 0.25, 0.5); }
                else if (u >= 0.75 && v < 0.25) { region = "collar"; at = local(0.75, 1, 0, 0.25); }
                else if (u < 0.25 && v >= 0.75) { region = "neck"; at = local(0, 0.25, 0.75, 1); }
                if (region != null) { put(x, y, HeroPaint(hero, pal, region, at[0], at[1]), 1); continue; }
                // the face mesh's cells
                int cell = (int)(u * 4) + 4 * (3 - (int)(v * 4));
                string part = cell < SheetCells.Length ? SheetCells[cell] : "skin";
                double cu = u * 4 - Math.Floor(u * 4), cv = v * 4 - Math.Floor(v * 4);
                if (part == "face" && face != null)
                {
                    int fo = (Math.Min(faceSize - 1, (int)(cv * faceSize)) * faceSize + Math.Min(faceSize - 1, (int)(cu * faceSize))) * 4;
                    put(x, y, new[] { face[fo] / 255.0, face[fo + 1] / 255.0, face[fo + 2] / 255.0 }, 1);
                    continue;
                }
                var col = HeroColour(pal, part, pal.ContainsKey("skin") ? pal["skin"] : "D9A890");
                if (part == "hat")
                {
                    // straw: a weave
                    double wv = 0.5 + 0.5 * Math.Sin(cu * 220) * Math.Sin(cv * 220);
                    col = Shade(col, 0.82 + 0.22 * wv + 0.1 * (Fbm(cu * 40, cv * 40, 7) - 0.5));
                }
                else if (part == "hair") col = Shade(col, 0.85 + 0.3 * Fbm(cu * 3, cv * 90, 11));
                put(x, y, col, 1);
            }
        return px;
    }

    /// A hero's clothes and skin at a place of a body region (angle round from the part's
    /// front, + to its left; t along: the torso from the crotch to the neck, a limb from its top),
    /// after the cabinet videos. 0..1 colours.
    static double[] HeroPaint(string hero, Dictionary<string, string> pal, string region, double ph, double t)
    {
        double a = Math.Abs(ph);
        Func<string, string, double[]> C = (k, d) => HeroColour(pal, k, d);
        var skin = C("skin", "D9A890");
        Func<double, double, int, double> fbm = (x, y, seed) => Fbm(x, y, seed);
        var skinC = Shade(skin, 0.96 + 0.08 * (fbm(ph * 6, t * 8, 3) - 0.5));
        if (region == "neck") return skinC;
        if (hero == "Jack")
        {
            var shirt = Shade(C("shirt", "DCDCE6"), 0.9 + 0.12 * fbm(ph * 3, t * 5, 21) - 0.06 * Math.Pow(Math.Max(0, Math.Sin(ph * 5 + t * 9)), 6));
            if (region == "collar" && t < 0.5)
                return Shade(C("shirt", "DCDCE6"), (t < 0.14 ? 0.7 : t > 0.43 || a > 2.98 ? 0.84 : 1) * (0.94 + 0.1 * fbm(ph * 4, t * 9, 22)));
            if (region == "collar")
            {
                // the bag: blue canvas, a flap over a pocket, dark webbing at its sides, orange pulls
                double bx = ph / Math.PI, by = (t - 0.52) / 0.47;
                var canvas = Shade(C("bag", "3A56A8"), 0.86 + 0.22 * fbm(bx * 5, by * 8, 24) + 0.05 * Math.Sin(bx * 260) * Math.Sin(by * 260));
                if (Math.Abs(bx - 0.62) < 0.07 || by < 0.05) return C("webbing", "14151C");
                if (Math.Abs(by - 0.52) < 0.008 || Math.Abs(by - 0.86) < 0.008) return Shade(canvas, 0.5);
                if (Math.Abs(by - 0.545) < 0.004 || Math.Abs(bx + 0.72) < 0.012) return Shade(canvas, 1.5);
                if (Math.Abs(bx - 0.36) < 0.025 && by > 0.18 && by < 0.27) return C("pull", "C08A4A");
                if (by > 0.6 && by < 0.8 && Math.Abs(bx + 0.1) < 0.36) return Shade(canvas, Math.Abs(by - 0.6) < 0.01 || Math.Abs(by - 0.8) < 0.01 || Math.Abs(Math.Abs(bx + 0.1) - 0.36) < 0.02 ? 0.55 : 1.12);
                return canvas;
            }
            if (region == "arm") return shirt;
            if (region == "hand") return C("glove", "1C1C1E");
            if (region == "shoe")
                return Shade(C("boot", "1E1D1F"), 0.85 + 0.35 * Math.Pow(Math.Max(0, Math.Cos(ph)), 4) * (t > 0.5 ? 1 : 0.5));
            if (region == "leg")
            {
                if (t > 0.86) return Shade(C("boot", "1E1D1F"), 0.9 + 0.25 * Math.Pow(Math.Max(0, Math.Cos(ph * 0.8)), 3));
                var tr = C("trousers", "2C2C34");
                // a crease down the front, folds at the knee
                double k = 0.92 + 0.12 * fbm(ph * 4, t * 14, 5) + 0.1 * Math.Exp(-ph * ph / 0.02) - 0.1 * Math.Exp(-Math.Pow((t - 0.5) / 0.05, 2)) * fbm(ph * 8, t * 30, 6);
                return Shade(tr, k);
            }
            // the torso: trousers and belt, the shirt, the pinstriped vest open at the collar, the bag's strap
            double X = ph * 0.17, Y = t * 0.62;
            // the strap: from the right shoulder down the front to the left hip, round the back
            double dFront = SegDist(X, Y, -0.95 * 0.17, 0.99 * 0.62, 1.5 * 0.17, 0.10 * 0.62);
            double pb = ph < 0 ? ph : ph - 2 * Math.PI;
            double dBack = SegDist(pb * 0.17, Y, -2.2 * 0.17, 0.99 * 0.62, (1.75 - 2 * Math.PI) * 0.17, 0.10 * 0.62);
            double dStrap = Math.Min(dFront, dBack);
            if (dStrap < 0.026 && t > 0.06)
            {
                var strap = C("strap", "3A4EA8");
                if (dStrap > 0.019) strap = C("strapedge", "7088D8");
                else if (Math.Abs(dStrap - 0.016) < 0.0012 && ((int)((X + Y) / 0.006) & 1) == 0) strap = Shade(strap, 1.35);
                return Shade(strap, 0.92 + 0.12 * fbm(X * 60, Y * 60, 9));
            }
            // the bag's own belt round the waist
            if (a > 0.5 && Math.Abs(t - 0.2 + 0.03 * Math.Cos(ph)) < 0.02) return Shade(C("bag", "3A56A8"), Math.Abs(t - 0.2 + 0.03 * Math.Cos(ph)) > 0.016 ? 0.6 : 0.9);
            if (t < 0.085)
            {
                if (t > 0.05) return a < 0.1 && t > 0.055 && t < 0.08 ? C("buckle", "8C8C92") : C("belt", "1C1A18");
                return Shade(C("trousers", "2C2C34"), 0.9 + 0.1 * fbm(ph * 4, t * 10, 5));
            }
            // the shirt unbuttoned at the neck: his skin in a deep V
            double vneck = 0.3 * Smooth((t - 0.74) / 0.24);
            if (t > 0.74 && a < vneck) return Shade(skinC, 0.86 + 0.16 * Smooth(a / Math.Max(0.02, vneck)) - (vneck - a < 0.035 ? 0.09 : 0));
            bool open = t > 0.42 && a < 0.04 + 0.62 * Smooth((t - 0.42) / 0.5);
            bool armhole = t > 0.78 && a > 1.1 && a < 2.05;
            bool neckline = t > 0.96;
            if (open || armhole || neckline)
            {
                // the shirt's placket and buttons down the front
                if (open && a < 0.012) return Shade(shirt, 0.86);
                if (open && a < 0.03 && ((int)(t * 40) % 3 == 0)) return Shade(shirt, 0.8);
                return shirt;
            }
            var vest = C("vest", "70747F");
            double stripe = (X / 0.0085) - Math.Floor(X / 0.0085);
            var col = stripe < 0.3 ? C("pinstripe", "BEC2CE") : stripe > 0.6 && stripe < 0.7 ? Mix(vest, C("pinstripe", "BEC2CE"), 0.35) : vest;
            col = Shade(col, 0.9 + 0.14 * fbm(X * 20, Y * 12, 13));
            // its edges: the opening's, the armholes', the hem's
            double edgeOpen = t > 0.42 ? (a - (0.04 + 0.62 * Smooth((t - 0.42) / 0.5))) * 0.17 : a * 0.17;
            double edgeArm = t > 0.78 ? Math.Min(Math.Abs(a - 1.1), Math.Abs(a - 2.05)) * 0.17 : 1;
            if (edgeOpen < 0.008 || edgeArm < 0.006 || t < 0.1) col = Shade(vest, 0.62);
            // buttons below the opening
            foreach (double bt in new[] { 0.16, 0.24, 0.32, 0.40 })
                if (Math.Sqrt(Math.Pow(X, 2) + Math.Pow(Y - bt * 0.62, 2)) < 0.0065) col = C("button", "26262A");
            // the welt pockets
            if (Math.Abs(Y - 0.26 * 0.62) < 0.0035 && a > 0.35 && a < 0.85) col = Shade(vest, 0.5);
            // the back: shadowed under the strap, darker
            if (a > 2.05) col = Shade(col, 0.88);
            return col;
        }
        if (hero == "Betty")
        {
            var cami = C("top", "6A3A6C");
            if (region == "arm" || region == "hand") return skinC;
            if (region == "collar") return cami;
            if (region == "shoe") return Shade(C("boot", "221E22"), 0.85 + 0.35 * Math.Pow(Math.Max(0, Math.Cos(ph)), 4));
            if (region == "leg")
            {
                // black shorts, a turned up denim hem, frayed; a holster's band round the thigh
                double hem = 0.205 + 0.03 * Math.Cos(ph) + 0.004 * Math.Sin(ph * 60);
                if (t < hem - 0.028) return Shade(C("shorts", "2C2834"), 0.92 + 0.1 * fbm(ph * 4, t * 10, 4));
                if (t < hem) return Shade(C("denim", "7E93A6"), 0.8 + 0.35 * fbm(ph * 20, t * 120, 5));
                if (t > 0.3 && t < 0.322) return C("shorts", "2C2834");
                if (t > 0.76)
                {
                    // calf boots, a fold at their top
                    var boot = Shade(C("boot", "221E22"), 0.85 + 0.3 * Math.Pow(Math.Max(0, Math.Cos(ph)), 6) + 0.08 * fbm(ph * 3, t * 20, 8));
                    return t < 0.775 ? Shade(boot, 1.4) : boot;
                }
                return skinC;
            }
            double X = ph * 0.15, Y = t * 0.58;
            if (t < 0.13)
            {
                if (t < 0.085) return Shade(C("shorts", "2C2834"), 0.95);
                return a < 0.16 && t > 0.095 && t < 0.122 ? C("buckle", "6A6A72") : Shade(C("shorts", "2C2834"), Math.Abs(t - 0.107) < 0.003 ? 1.8 : 0.7);
            }
            double top = 0.80 + 0.045 * Math.Sin(a) - 0.045 * Math.Pow(a / Math.PI, 2);
            // the straps: up from the top's line over the shoulders
            double sf = 0.55 + 0.22 * Smooth((t - 0.8) / 0.17), sb = 2.55 - 0.18 * Smooth((t - 0.76) / 0.2);
            bool strap = t > top - 0.02 && (Math.Abs(a - sf) * 0.15 < 0.006 || Math.Abs(a - sb) * 0.15 < 0.006 || (t > 0.955 && t < 0.985 && a > sf && a < sb));
            if (strap) return Shade(cami, 0.78);
            // the top's edge: a lace trim in scallops
            double scallop = 0.008 * Math.Abs(Math.Sin(X / 0.009 * Math.PI));
            if (t > top + scallop) return skinC;
            if (t > top - 0.022)
            {
                double lace = 0.5 + 0.5 * Math.Sin(X / 0.003) * Math.Sin(Y / 0.003);
                return Shade(C("lace", "8C5A8C"), 0.7 + 0.25 * lace);
            }
            // ribs and a lace column down the front
            double rib = 0.5 + 0.5 * Math.Cos(X / 0.007 * 2 * Math.PI);
            var col = Shade(cami, 0.84 + 0.16 * rib + 0.14 * (fbm(X * 30, Y * 30, 17) - 0.5));
            // pale ruffled bands down it, a wide and a narrow one in turn
            double wave = X + 0.0022 * Math.Sin(Y / 0.0085 * Math.PI), pitch = 0.034, band = wave / pitch - Math.Floor(wave / pitch);
            double inBand = Math.Max(Math.Exp(-Math.Pow((band - 0.3) / 0.07, 2)), 0.7 * Math.Exp(-Math.Pow((band - 0.78) / 0.035, 2)));
            col = Mix(col, C("lace", "8C5A8C"), inBand * (0.45 + 0.4 * fbm(X * 300, Y * 120, 18)));
            // the hem: a darker band
            if (t < 0.13) col = Shade(col, 0.85);
            return col;
        }
        if (hero == "Doctor")
        {
            // an open pale lab coat over a grey-green shirt, a black lanyard and its badge, a dark
            // skirt, maroon tights, flat shoes
            Func<double, double, double[]> coat = (x, y) => Shade(C("coat", "C4CAD6"), 0.9 + 0.14 * fbm(x * 3, y * 6, 61) - 0.07 * Math.Pow(Math.Max(0, Math.Sin(x * 5 + y * 7)), 6));
            if (region == "collar") return Shade(coat(ph, t), t > 0.97 ? 0.8 : 1);
            if (region == "hand") return skinC;
            if (region == "shoe") return Shade(C("shoe", "1A1214"), 0.85 + 0.35 * Math.Pow(Math.Max(0, Math.Cos(ph)), 4));
            if (region == "arm") return t > 0.955 ? skinC : Shade(coat(ph, t * 2), Math.Abs(t - 0.84) < 0.006 ? 0.72 : 1);
            if (region == "leg")
            {
                if (t < 0.2) return Shade(C("skirt", "1E1A20"), 0.92 + 0.1 * fbm(ph * 4, t * 10, 4));
                return Mix(C("tights", "24090C"), C("tightslight", "6E2A28"), 0.8 * Math.Pow(Math.Max(0, Math.Cos(ph)), 5));
            }
            double X = ph * 0.15, Y = t * 0.57;
            double front = 0.30 + 0.22 * Smooth((t - 0.45) / 0.4);
            if (a > front) return Shade(coat(ph, t * 2), a < front + 0.05 ? 0.68 : a < front + 0.2 && t > 0.5 ? 1.08 : 1);
            if (t < 0.12) return C("skirt", "1E1A20");
            // the badge under the lanyard, on the chest
            if (Math.Abs(X - 0.012) < 0.021 && Y > 0.345 && Y < 0.385)
                return Y > 0.374 ? C("badgetop", "2C4C9C") : Math.Abs(X - 0.002) < 0.006 && Y < 0.371 && Y > 0.351 ? C("lanyard", "17171C") : C("badge", "D8DEE8");
            double strapAt = 0.004 + Math.Max(0, (Y - 0.385) / 0.16) * 0.055;
            if (Y > 0.385 && Math.Abs(Math.Abs(X - 0.008 * (1 - Math.Min(1, (Y - 0.385) / 0.05))) - strapAt) < 0.0035) return C("lanyard", "17171C");
            double neck = 0.42 * Smooth((t - 0.83) / 0.15);
            if (a < neck) return skinC;
            var blouse = Shade(C("shirt", "82958F"), 0.92 + 0.12 * fbm(X * 25, Y * 25, 62));
            if (a < neck + 0.035 && t > 0.83) return Shade(blouse, 1.15);
            if (a < 0.02) return Shade(blouse, (int)(t * 26) % 3 == 0 ? 1.4 : 0.8);
            return blouse;
        }
        if (hero == "Bruce")
        {
            var shirt = C("shirt", "D8AE3E");
            Func<double, double, double[]> print = (x, y) =>
            {
                // a palm print: dark green fronds over teal, pale highlights
                double n = Fbm(x * 18, y * 18, 31), m = Fbm(x * 40 + 3, y * 40, 32);
                var c = C("print", "5C9CA4");
                if (m > 0.56) c = C("printlight", "A8D8E0");
                // palms' trunks and the bush over them
                double trunk = (x + 0.012 * Math.Sin(y * 22 + Math.Floor(x / 0.1) * 2)) / 0.1; int ti = (int)Math.Floor(trunk);
                double tx = (trunk - ti - 0.5) * 0.1, ty = y - 0.2 - 0.03 * Math.Sin(ti * 2.4);
                if (Math.Abs(tx) < 0.0035 && ty < 0) c = C("frond", "2F5A3A");
                // each one's crown: drooping leaves round its top
                double ta = Math.Atan2(ty + 9 * tx * tx, tx), tr = Math.Sqrt(tx * tx + Math.Pow(ty + 9 * tx * tx, 2));
                if (tr < 0.036 * (0.35 + 0.65 * Math.Abs(Math.Cos(ta * 3.5)))) c = C("frond", "2F5A3A");
                if (y > 0.255 + 0.06 * n) c = C("frond", "2F5A3A");
                return c;
            };
            Func<double, double, double, double[]> cloth = (x, y, tt) =>
            {
                var c = Shade(shirt, 0.88 + 0.18 * Fbm(x * 8, y * 8, 23));
                double mix = Smooth((0.5 - tt) / 0.14);
                if (mix > 0) c = Mix(c, print(x, y), mix * Smooth(Fbm(x * 6, y * 6, 33) * 1.6 - 0.2 + mix * 0.6));
                return c;
            };
            if (region == "collar")
            {
                // the collar's leaves and the rolled sleeves: worn corduroy, a seam at the edges
                double wear = 0.84 + 0.3 * fbm(ph * 3, t * 8, 24) - 0.1 * Math.Pow(Math.Max(0, Math.Sin(ph * 4 + t * 11)), 6);
                return Shade(shirt, wear * (Math.Abs(t - 0.42) < 0.008 || (t > 0.93 && t < 0.95) ? 0.65 : 1));
            }
            if (region == "hand") return skinC;
            if (region == "shoe")
            {
                // sandals: the foot's skin, brown straps, a dark sole
                if (a > 2.2 || t > 0.92) return C("sole", "3A2A1E");
                if (Math.Abs(Math.Sin(t * 9)) > 0.75 || a > 1.6) return C("sandal", "6A4A2A");
                return skinC;
            }
            if (region == "arm")
            {
                if (t < 0.36) return t > 0.32 ? Shade(shirt, 0.75) : cloth(ph * 0.05, t * 0.3, 0.8);
                return skinC;
            }
            if (region == "leg")
            {
                if (t < 0.52)
                {
                    // camouflage cargo shorts, a pocket on the outside
                    double n = Fbm(ph * 2.5, t * 6, 41), q = Fbm(ph * 2.5 + 7, t * 6, 42);
                    var c = n > 0.58 ? C("camo2", "3E4E36") : q > 0.6 ? C("camo3", "8E9A6A") : C("camo", "5E7048");
                    c = Shade(c, 0.9 + 0.12 * fbm(ph * 9, t * 30, 43));
                    if (a > 1.2 && a < 2.0 && t > 0.24 && t < 0.44) c = Shade(c, (Math.Abs(t - 0.24) < 0.012 || Math.Abs(a - 1.2) < 0.03 || Math.Abs(a - 2.0) < 0.03) ? 0.6 : 1.05);
                    if (t > 0.49) c = Shade(c, 0.75);
                    return c;
                }
                return skinC;
            }
            double X = ph * 0.2, Y = t * 0.66;
            if (t < 0.07)
            {
                double n = Fbm(ph * 2.5, t * 6, 41);
                return Shade(n > 0.58 ? C("camo2", "3E4E36") : C("camo", "5E7048"), 0.9);
            }
            // the open front: the shirt unbuttoned down the chest
            double open = 0.55 * Smooth((t - 0.58) / 0.4);
            if (a < open)
            {
                // the chest: its middle's shadow, hair over the breastbone
                double hairy = Math.Exp(-Math.Pow(a / 0.16, 2)) * Math.Exp(-Math.Pow((t - 0.78) / 0.12, 2)) * (0.35 + 0.65 * Fbm(X * 160, Y * 60, 52));
                return Mix(Shade(skinC, 0.95 - 0.1 * Fbm(X * 40, Y * 40, 51)), C("hair", "3A2C22"), 0.6 * hairy);
            }
            if (t <= 0.62 && a < 0.012) return Shade(shirt, 0.6);
            foreach (double bt in new[] { 0.2, 0.32, 0.44, 0.55 })
                if (Math.Sqrt(X * X + Math.Pow(Y - bt * 0.66, 2)) < 0.008) return C("button", "8E8468");
            if (a < open + 0.05 && t > 0.45) return Shade(shirt, 0.72);
            return cloth(X, Y, t);
        }
        return skinC;
    }

    // ---- hair ----

    /// A hair texture of strands (lost-objects.tsv stand-in `strands:<base>/<highlight>/<dark>`,
    /// RRGGBB): 512 square, u across a card, v from the root (0) to the tips; strands of
    /// uneven lengths and shades, gaps between them (alpha 0: the hair shader's alpha test), a
    /// lighter band; v under 0.06 opaque (the cap under the cards).
    static byte[] StrandTexture(string name, string spec)
    {
        var c = spec.Split('/').Select(h => { int x = Convert.ToInt32(h, 16); return new[] { (x >> 16 & 255) / 255.0, (x >> 8 & 255) / 255.0, (x & 255) / 255.0 }; }).ToList();
        var baseC = c[0]; var light = c.Count > 1 ? c[1] : Shade(baseC, 1.5); var dark = c.Count > 2 ? c[2] : Shade(baseC, 0.55);
        double[] base0 = baseC, light0 = light, dark0 = dark;
        const int size = 512;
        var px = new byte[size * size * 4];
        var rnd = new Random(1234);
        int strands = 200;
        var len = new double[strands]; var shade = new double[strands]; var gap = new bool[strands]; var phase = new double[strands]; var hl = new double[strands];
        for (int i = 0; i < strands; i++)
        {
            len[i] = 0.55 + 0.45 * Math.Sqrt(rnd.NextDouble()); shade[i] = rnd.NextDouble(); gap[i] = rnd.NextDouble() < 0.22;
            phase[i] = rnd.NextDouble() * 6.28; hl[i] = 0.6 + 0.8 * rnd.NextDouble();
        }
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double u = (x + 0.5) / size, v = (y + 0.5) / size;
                // a fourth colour: the first 0.28 of the width, for the streaks' cards
                bool streak = c.Count > 3 && u < 0.28;
                baseC = streak ? c[3] : base0; light = streak ? Mix(c[3], new double[] { 1, 1, 1 }, 0.1) : light0; dark = streak ? Shade(c[3], 0.6) : dark0;
                double wob = 0.004 * Math.Sin(v * 9 + phase[(int)(u * strands) % strands]);
                double su = (u + wob) * strands; int si = Math.Max(0, Math.Min(strands - 1, (int)su)); double frac = su - si;
                double edge = Math.Pow(Math.Abs(2 * u - 1), 6);
                bool on = !gap[si] && frac > 0.12 && frac < 0.88 && v < len[si] * (1 - 0.35 * edge) && rnd.NextDouble() > edge * 0.5;
                if (v < 0.06) on = true;
                // the colour: dark roots, the strand's own shade, a lighter band, paler ends
                var col = Mix(dark, baseC, Smooth((v - 0.02) / 0.25));
                col = Mix(col, shade[si] > 0.5 ? light : dark, Math.Abs(shade[si] - 0.5) * 0.7);
                double band = Math.Exp(-Math.Pow((v - 0.3 - 0.05 * Math.Sin(u * 20)) / 0.07, 2)) * hl[si];
                col = Mix(col, light, Math.Min(1, 0.55 * band));
                col = Mix(col, light, 0.25 * Smooth((v - 0.6) / 0.4));
                if (v < 0.06) col = Mix(dark, baseC, 0.6);
                int o = (y * size + x) * 4;
                for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Max(0, Math.Min(255, col[k] * 255));
                px[o + 3] = (byte)(on ? 255 : 0);
            }
        if (HeroPreview != null)
        {
            WritePpm(Path.Combine(HeroPreview, name + ".ppm"), size, size, px);
            WritePpm(Path.Combine(HeroPreview, name + "-alpha.ppm"), size, size, px.Select((b, i) => i % 4 == 3 ? b : px[i - i % 4 + 3]).ToArray());
        }
        return MipTexture(name, size, size, px, 0, true);
    }

    /// A lost texture painted part by part on its readable mesh's UVs
    /// (`parts:<assets>:<mesh>:<base RRGGBB>;<|x|>,<y>,<z>=<RRGGBB>[,glow];...`): a part is the
    /// triangles joined by their places, named by the middle of its bounds (either side of x = 0);
    /// a little noise and the worn, lighter edges of metal; `glow`: a lit glass ball.
    static byte[] PartsTexture(string folder, string name, string spec)
    {
        var rows = spec.Split(';'); var head = rows[0].Split(':');
        var src = ReadPlainMesh(SerializedFile.Read(Path.Combine(folder, head[0])).Objects.Single(o => o.PathId == long.Parse(head[1]) && o.ClassId == MeshClass).Data, head[0] + ":" + head[1]);
        int n = src.Pos.Count;
        var parent = Enumerable.Range(0, n).ToArray();
        Func<int, int> find = null;
        find = i => { while (parent[i] != i) i = parent[i] = parent[parent[i]]; return i; };
        var at = new Dictionary<string, int>();
        for (int i = 0; i < n; i++)
        {
            string key = string.Join(",", src.Pos[i].Select(x => Math.Round(x * 1e5).ToString(Inv)));
            int j; if (at.TryGetValue(key, out j)) parent[find(i)] = find(j); else at[key] = i;
        }
        for (int t = 0; t < src.Tris.Count; t += 3) for (int k = 1; k < 3; k++) parent[find(src.Tris[t + k])] = find(src.Tris[t]);
        var middle = Enumerable.Range(0, n).GroupBy(find).ToDictionary(g => g.Key, g => Enumerable.Range(0, 3).Select(k => (g.Min(i => src.Pos[i][k]) + g.Max(i => src.Pos[i][k])) / 2.0).ToArray());
        var paint = new Dictionary<int, string[]>();
        foreach (var r in rows.Skip(1))
        {
            var eq = r.Split('='); var c = Nums(eq[0]); int hits = 0;
            foreach (var m in middle.Where(m => Math.Abs(Math.Abs(m.Value[0]) - c[0]) < 0.0015 && Math.Abs(m.Value[1] - c[1]) < 0.0015 && Math.Abs(m.Value[2] - c[2]) < 0.0015)) { paint[m.Key] = eq[1].Split(','); hits++; }
            if (hits == 0) throw new InvalidDataException(name + ": no part at " + eq[0]);
        }
        const int size = 1024;
        var colour = new double[size * size][];
        Func<string, double[]> rgb = h => Rgb(h).Select(x => x / 255.0).ToArray();
        var plain = new[] { head[2] };
        for (int t = 0; t < src.Tris.Count; t += 3)
        {
            var q = src.Tris.Skip(t).Take(3).ToArray(); int part = find(q[0]);
            string[] p; if (!paint.TryGetValue(part, out p)) p = plain;
            var c = rgb(p[0]); bool glow = p.Length > 1 && p[1] == "glow";
            var a = q.Select(i => new[] { src.Uv[i][0] * size, src.Uv[i][1] * size }).ToArray();
            double det = (a[1][1] - a[2][1]) * (a[0][0] - a[2][0]) + (a[2][0] - a[1][0]) * (a[0][1] - a[2][1]);
            if (Math.Abs(det) < 1e-9) continue;
            for (int y = Math.Max(0, (int)a.Min(v => v[1]) - 1); y <= Math.Min(size - 1, (int)a.Max(v => v[1]) + 1); y++)
                for (int x = Math.Max(0, (int)a.Min(v => v[0]) - 1); x <= Math.Min(size - 1, (int)a.Max(v => v[0]) + 1); x++)
                {
                    double w0 = ((a[1][1] - a[2][1]) * (x + 0.5 - a[2][0]) + (a[2][0] - a[1][0]) * (y + 0.5 - a[2][1])) / det;
                    double w1 = ((a[2][1] - a[0][1]) * (x + 0.5 - a[2][0]) + (a[0][0] - a[2][0]) * (y + 0.5 - a[2][1])) / det, w2 = 1 - w0 - w1;
                    if (w0 < -0.001 || w1 < -0.001 || w2 < -0.001) continue;
                    var at3 = Enumerable.Range(0, 3).Select(k => w0 * src.Pos[q[0]][k] + w1 * src.Pos[q[1]][k] + w2 * src.Pos[q[2]][k]).ToArray();
                    double noise = Fbm(at3[1] * 90 + at3[0] * 40, at3[2] * 90, 5);
                    double[] col;
                    if (glow)
                    {
                        // brightest at the top, a white glint; deeper blue below
                        double h = Math.Max(0, Math.Min(1, 0.5 + (at3[2] - middle[part][2]) / 0.045)), gy = (at3[1] - middle[part][1]) / 0.009, gz = (at3[2] - middle[part][2] - 0.011) / 0.006;
                        col = Mix(Shade(c, 0.75), Mix(c, new[] { 0.8, 0.95, 1 }, 0.6), h);
                        col = Mix(col, new double[] { 1, 1, 1 }, 0.85 * Math.Exp(-gy * gy - gz * gz));
                    }
                    else col = Shade(c, 0.86 + 0.28 * noise);
                    colour[y * size + x] = col;
                }
        }
        var has = colour.Select(c => c != null).ToArray();
        var px = new byte[size * size * 4]; var bare = rgb(head[2]);
        // a part's edge (a texel next to none) worn lighter, then the parts grown over the gaps
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                int o = y * size + x; if (!has[o]) continue;
                bool edge = false;
                for (int d = 1; d <= 3 && !edge; d++) edge = x < d || y < d || x >= size - d || y >= size - d || !has[o - d] || !has[o + d] || !has[o - d * size] || !has[o + d * size];
                if (edge) colour[o] = Mix(colour[o], new[] { 0.62, 0.62, 0.66 }, 0.25);
            }
        for (int step = 0; step < 6; step++)
        {
            var next = (double[][])colour.Clone();
            for (int y = 1; y < size - 1; y++)
                for (int x = 1; x < size - 1; x++)
                {
                    int o = y * size + x; if (colour[o] != null) continue;
                    next[o] = colour[o - 1] ?? colour[o + 1] ?? colour[o - size] ?? colour[o + size];
                }
            colour = next;
        }
        for (int o = 0; o < size * size; o++)
        {
            var c = colour[o] ?? bare;
            for (int k = 0; k < 3; k++) px[o * 4 + k] = (byte)Math.Max(0, Math.Min(255, c[k] * 255));
            px[o * 4 + 3] = 255;
        }
        if (HeroPreview != null) WritePpm(Path.Combine(HeroPreview, name + ".ppm"), size, size, px);
        Console.WriteLine("{0}: painted on {1}:{2}'s UVs, {3} of {4} parts coloured", name, head[0], head[1], paint.Count, middle.Count);
        return MipTexture(name, size, size, px, 0, true);
    }

    /// The UV of the strands texture's opaque root zone (the cap under the cards).
    static readonly float[] StrandCapUv = { 0.5f, 0.03f };

    /// A hero's hair of strand cards over the face mesh's head (hero-bodies.tsv `hair` row):
    /// locks from roots over the scalp above the hairline, each a ribbon of 8 segments flat on
    /// the head, lifted off it a little more toward its tip, kept out of it; `style=swept`: from
    /// a crown (`crown=x,y,z`) outward, the front's toward `sweep=x,y,z`, drooping (`droop=`);
    /// `style=parted`: from a middle part to both sides (`fringe=`: out, up, forward), falling
    /// straight, held low by the hair's own bones;
    /// `style=ponytail`: drawn back to the ponytail's root (the `ponytail=` chain's first bone)
    /// but the fringe's (front roots) falling beside the face; `chains=`: the hair bones' chains,
    /// cards round each (`chaincards=`), skinned along them. Lengths in eye distances
    /// (`shag=`: the fringe's uneven lengths, `taper=`: the locks' pointed ends;
    /// `streaks=x0,x1,...`: the front locks rooted between those are of the texture's streak
    /// colour, `streakshare=` of the others too; `fringeend=y`: the front locks cut there;
    /// `part=x`: where the front parts)
    /// (`len=front,side,back`), `n=` roots, `width=`, `layers=`.
    static void HairCards(Face f, string hero, Rig rig, MeshLists m, int headBone)
    {
        var row = BodyRow(hero, "hair");
        if (row.Count == 0) return;
        int first = m.V.Count;
        var rnd = new Random(hero.GetHashCode() & 0xFFFF);
        string style = row.ContainsKey("style") ? row["style"] : "swept";
        int n = (int)RowNum(row, "n", 260), layers = (int)RowNum(row, "layers", 3);
        var len = RowNums(row, "len", new[] { 2.2, 2.0, 2.3 });
        double width = RowNum(row, "width", 0.55), droop = RowNum(row, "droop", 0.6);
        var crown = RowNums(row, "crown", new[] { 0.3, 2.3, -1.4 });
        var sweep = RowNums(row, "sweep", new[] { 0.6, -0.35, 0.6 });
        var fringe = RowNums(row, "fringe", new[] { 1.0, -0.6, 0.2 });
        var streaks = RowNums(row, "streaks", new double[0]); double streakShare = RowNum(row, "streakshare", 0), partX = RowNum(row, "part", 0);
        bool streaky = streaks.Length > 0 || streakShare > 0, streakNow = false;
        double lift = RowNum(row, "lift", 0.1), frontLen = RowNum(row, "frontdroop", droop);
        var hl = Opt3(f, "hairline", new[] { 0.6, -0.2, -1.9 });
        Func<double[], double> lineAt = p =>
        {
            double ang = f.Cyl(p)[0], a = Math.Abs(ang) / (Math.PI / 2);
            return a < 1 ? hl[0] + (hl[1] - hl[0]) * a : hl[1] + (hl[2] - hl[1]) * (a - 1);
        };
        var G = new double[] { 0, -1, 0 };
        Func<string, int> boneIndex = name => rig.Names.IndexOf(name);
        // the chains (bone names by prefix: "hair01" -> hair01 01, hair01 02...) in local space
        var chains = new Dictionary<string, List<KeyValuePair<int, double[]>>>();
        foreach (var pre in (row.ContainsKey("chains") ? row["chains"] : "").Split(',').Where(x => x.Length > 0))
        {
            var list = rig.Names.Select((nm, i) => new { nm, i }).Where(x => x.nm.StartsWith(pre + " ")).OrderBy(x => x.nm, StringComparer.Ordinal)
                .Select(x => new KeyValuePair<int, double[]>(x.i, f.ToLocal(rig.Position(rig.Bones[x.i])))).ToList();
            if (list.Count > 0) chains[pre] = list;
        }
        string ponytail = row.ContainsKey("ponytail") ? row["ponytail"] : null;
        double[] tailRoot = ponytail != null && chains.ContainsKey(ponytail) ? chains[ponytail][0].Value : null;
        // a ribbon through local points, its side across (local), widths, skins
        Action<List<double[]>, List<double[]>, List<double>, List<KeyValuePair<int, double>[]>> ribbon = (pts, across, widths, skins) =>
        {
            double u0 = streakNow ? 0.01 : streaky ? 0.28 + rnd.NextDouble() * 0.45 : rnd.NextDouble() * 0.72, du = 0.26;
            int f0 = m.V.Count;
            for (int k = 0; k < pts.Count; k++)
            {
                float v = (float)(0.06 + 0.93 * k / (pts.Count - 1));
                int[] bi; float[] bw; SkinOf(skins[k], out bi, out bw);
                var nrm = Norm(Sub(pts[k], f.C));
                for (int side = 0; side < 2; side++)
                {
                    var p = Add(pts[k], Scale(across[k], (side == 0 ? -0.5 : 0.5) * widths[k]));
                    m.Add(f.ToWorld(p), new[] { (float)(u0 + du * side), v }, bi, bw);
                    m.N[m.N.Count - 1] = Norm(f.DirToWorld(nrm));
                }
            }
            for (int k = 0; k + 1 < pts.Count; k++)
            {
                int a0 = f0 + 2 * k, a1 = a0 + 1, b0 = a0 + 2, b1 = a0 + 3;
                m.T.AddRange(new[] { a0, b0, a1, a1, b0, b1 });
            }
        };
        Func<double[], double, double[]> keepOut = (p, off) =>
        {
            var q = Sub(p, f.C); double r = Len(q); var d = Scale(q, 1 / r);
            double rmin = f.Radius(d) + off;
            return r < rmin ? Add(f.C, Scale(d, rmin)) : p;
        };
        var head = new[] { new KeyValuePair<int, double>(headBone, 1) };
        // the scalp's roots: a spiral of directions, those above the hairline
        var roots = new List<double[]>();
        int tries = 4000;   // the whole scalp, `n` of them taken at random
        for (int i = 0; i < tries; i++)
        {
            double y = 1 - 2 * (i + 0.5) / tries, r = Math.Sqrt(1 - y * y), ph = i * Math.PI * (3 - Math.Sqrt(5));
            var d = new[] { r * Math.Cos(ph), y, r * Math.Sin(ph) };
            var p = f.Surface(d);
            if (p[1] < lineAt(p) + 0.15) continue;
            roots.Add(p);
        }
        roots = roots.OrderBy(x => rnd.NextDouble()).Take(n).ToList();
        for (int layer = 0; layer < layers; layer++)
            foreach (var p0 in roots)
            {
                var nrm0 = Norm(Sub(p0, f.C));
                double ang = f.Cyl(p0)[0], aa = Math.Abs(ang);
                bool front = aa < 0.95 && p0[1] < 2.0;
                double L = (aa < 0.9 ? len[0] : aa < 2.0 ? len[1] : len[2]) * (0.75 + 0.45 * rnd.NextDouble()) * (1 - 0.12 * layer);
                double off0 = 0.06 + 0.07 * layer;
                var dir = new double[3];
                bool toTail = false, parted = style == "parted";
                if (parted)
                {
                    // the back's fall straight down, the lower the root the shorter
                    double back = Smooth((aa - 1.3) / 0.7);
                    dir = Norm(Perp(new[] { (p0[0] < 0 ? -1.0 : 1.0) * fringe[0] * (1 - 0.92 * back), fringe[1] - back, fringe[2] * (1 - back) }, nrm0));
                    if (back > 0) L = Lerp(L, Math.Max(0.6, Math.Min(L, p0[1] + 2.9)), back);
                }
                else if (style == "ponytail" && tailRoot != null && !front) { toTail = true; L = Len(Sub(tailRoot, p0)) * 1.2; dir = Norm(Perp(Sub(tailRoot, p0), nrm0)); }
                else if (front) dir = Norm(Perp(style == "ponytail" ? new[] { Math.Sign(p0[0] - partX + 1e-3) * fringe[0], fringe[1], fringe[2] } : sweep, nrm0));
                else dir = Norm(Perp(Sub(p0, crown), nrm0));
                if (front && row.ContainsKey("fringeend")) L = Math.Max(0.45, (p0[1] - RowNum(row, "fringeend", 0)) * 1.15 + RowNum(row, "shag", 0.35) * (rnd.NextDouble() - 0.5));
                bool aside = parted || style == "ponytail" && front;
                streakNow = front && Enumerable.Range(0, streaks.Length / 2).Any(k => p0[0] > streaks[2 * k] && p0[0] < streaks[2 * k + 1]) || rnd.NextDouble() < streakShare;
                if (style == "ponytail" && front) L = len[0] * (0.8 + 0.4 * rnd.NextDouble());
                // each lock a little its own way
                double jit = RowNum(row, "jitter", 0.25);
                dir = Norm(Perp(Add(dir, new[] { jit * (rnd.NextDouble() - 0.5), jit * (rnd.NextDouble() - 0.5), jit * (rnd.NextDouble() - 0.5) }), nrm0));
                const int K = 8;
                var pts = new List<double[]>(); var across = new List<double[]>(); var widths = new List<double>(); var skins = new List<KeyValuePair<int, double>[]>();
                var p = Add(p0, Scale(nrm0, off0));
                double w0 = width * (0.75 + 0.5 * rnd.NextDouble()) * (front ? 0.8 : 1);
                // a fringe lock's chain: the nearer side lock's bones
                List<KeyValuePair<int, double[]>> sideChain = null;
                if (front && style == "ponytail")
                    sideChain = chains.Where(c => c.Key != ponytail).OrderBy(c => Math.Abs(c.Value[0].Value[0] - p0[0])).Select(c => c.Value).FirstOrDefault();
                for (int k = 0; k <= K; k++)
                {
                    double t = (double)k / K;
                    if (k > 0)
                    {
                        if (toTail) dir = Norm(Perp(Sub(tailRoot, p), Norm(Sub(p, f.C))));
                        else dir = Norm(Add(dir, Scale(G, (front ? frontLen : droop) * t)));
                        p = Add(p, Scale(dir, L / K));
                        if (aside)
                        {
                            // round the face, not over it: farther to the side the lower it falls
                            var cyl = f.Cyl(p);
                            double side = 0.05 + 1.0 * Smooth((2.0 - p[1]) / 1.6);
                            if (Math.Abs(cyl[0]) < side)
                            {
                                double rr = Math.Sqrt(p[0] * p[0] + (p[2] - f.C[2]) * (p[2] - f.C[2])), at = p0[0] < partX ? -side : side;
                                p = new[] { rr * Math.Sin(at), p[1], f.C[2] + rr * Math.Cos(at) };
                            }
                        }
                        p = keepOut(p, off0 + (toTail ? 0.05 : lift) * t);
                        if (toTail && Len(Sub(p, tailRoot)) < L / K) p = Add(tailRoot, Scale(Norm(Sub(p, tailRoot)), 0.1));
                    }
                    pts.Add(p);
                    var nn = Norm(Sub(p, f.C));
                    across.Add(Norm(Cross(dir, nn)));
                    widths.Add(w0 * (1 - RowNum(row, "taper", 0.6) * t * t) * (toTail ? 1 - 0.5 * t : 1));
                    if (parted && k > 0)
                    {
                        // held by the nearest of the hair's own bones below the ears
                        double hang = Smooth((0.2 - p[1]) / 1.5);
                        int nb = Enumerable.Range(0, rig.Bones.Count).Where(b => b != headBone).OrderBy(b => Len(Sub(f.ToLocal(rig.Position(rig.Bones[b])), p))).First();
                        skins.Add(new[] { new KeyValuePair<int, double>(headBone, 1 - hang), new KeyValuePair<int, double>(nb, hang) });
                    }
                    else if (sideChain != null && k > 0)
                    {
                        // skinned down the side lock by its nearest bone
                        int nb = sideChain.OrderBy(c => Len(Sub(c.Value, p))).First().Key;
                        skins.Add(new[] { new KeyValuePair<int, double>(headBone, 1 - t), new KeyValuePair<int, double>(nb, t) });
                    }
                    else skins.Add(head);
                }
                ribbon(pts, across, widths, skins);
            }
        streakNow = false;
        // the chains' own locks (the ponytail, the side locks): cards round each bone chain
        int perChain = (int)RowNum(row, "chaincards", 10);
        foreach (var ch in chains)
        {
            var q = ch.Value.Select(x => x.Value).ToList();
            bool tail = ch.Key == ponytail;
            var tip = Add(q[q.Count - 1], Scale(Sub(q[q.Count - 1], q[q.Count - 2]), tail ? 1.0 : 0.35));
            q.Add(tip);
            int cards = tail ? perChain : Math.Max(3, perChain / 2);
            for (int c = 0; c < cards * 2; c++)
            {
                double th = 2 * Math.PI * (c + 0.5 * (c / cards)) / cards + rnd.NextDouble() * 0.3;
                double spread = (tail ? RowNum(row, "tailwidth", 0.45) : 0.22) * (c < cards ? 1 : 0.5);
                var pts = new List<double[]>(); var across = new List<double[]>(); var widths = new List<double>(); var skins = new List<KeyValuePair<int, double>[]>();
                const int sub = 3;
                for (int k = 0; k < q.Count - 1; k++)
                    for (int s2 = 0; s2 < sub || (k == q.Count - 2 && s2 == sub); s2++)
                    {
                        double t = (double)s2 / sub, along = (k + t) / (q.Count - 1);
                        var axis = Norm(Sub(q[k + 1], q[k]));
                        var e1 = Norm(Perp(new double[] { 0, 0, -1 }, axis)); if (Len(Perp(new double[] { 0, 0, -1 }, axis)) < 0.2) e1 = Norm(Perp(new double[] { 1, 0, 0 }, axis));
                        var e2 = Cross(axis, e1);
                        var radial = Add(Scale(e1, Math.Cos(th)), Scale(e2, Math.Sin(th)));
                        // fuller below the tie, tapering to the tips
                        double rad = spread * (tail ? (0.6 + 1.4 * Math.Sin(Math.Min(1, along * 1.6) * Math.PI / 2)) * (1 - 0.6 * along * along) : 1 - 0.5 * along);
                        var pc = Add(Add(q[k], Scale(Sub(q[k + 1], q[k]), t)), Scale(radial, rad));
                        pc = keepOut(pc, 0.08);
                        pts.Add(pc);
                        across.Add(Norm(Cross(axis, radial)));
                        widths.Add(width * (tail ? 1.3 : 1.0) * (1 - 0.7 * along));
                        int b0 = ch.Value[Math.Min(k, ch.Value.Count - 1)].Key, b1 = ch.Value[Math.Min(k + 1, ch.Value.Count - 1)].Key;
                        skins.Add(new[] { new KeyValuePair<int, double>(b0, 1 - t), new KeyValuePair<int, double>(b1, t) });
                    }
                ribbon(pts, across, widths, skins);
            }
        }
        Console.WriteLine("{0}: hair, {1} card vertices ({2} roots, {3} chains)", hero, m.V.Count - first, roots.Count, chains.Count);
    }
}

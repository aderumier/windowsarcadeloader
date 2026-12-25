// Monster Eye 5D: Chinatown's two gates (Scene01's archway_md, Scene02's archway_large, whose lower
// roof the heroes land on after the ride and fight the wasps from).
//
// `gate:<carved spec>:<zc>:<roof>[:<roof>]`: the partial decode's parts (mended,
// MonsterEyeMend.cs), each part missing on one side from its mirror image about z = <zc>, and the
// roofs, whose tiles are nearly all lost, laid new on the sizes the few known ones give:
// <roof> = `<cx>,<eave half width>,<eave y>,<ridge half width>,<ridge y>,<half length at the
// eaves>,<at the ridge>,<ridge cap height>`: slabs, hipped ends, half-round tiles, flat ridge cap,
// on the gate's own texture; `post=<x>,<z>,<radius>,<y0>,<y1>`: a pillar (between the roofs).
using System;
using System.Collections.Generic;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    sealed class Solid
    {
        public List<double[]> V = new List<double[]>(), N = new List<double[]>(); public List<float[]> Uv = new List<float[]>(); public List<int> T = new List<int>();

        /// A flat convex face seen from the side of `n`.
        public void Face(double[] n, params double[][] p) { Face(n, null, p); }
        public void Face(double[] n, double[][] uv, params double[][] p)
        {
            int f = V.Count; var c = Cross(Sub(p[1], p[0]), Sub(p[2], p[0])); double l = Len(c); if (l < 1e-9) return;
            bool turn = Dot(c, n) < 0; c = Scale(c, (turn ? -1 : 1) / l);
            for (int i = 0; i < p.Length; i++) { V.Add(p[i]); N.Add(c); Uv.Add(uv == null ? new float[2] : new[] { (float)uv[i][0], (float)uv[i][1] }); }
            for (int i = 1; i + 1 < p.Length; i++) T.AddRange(turn ? new[] { f, f + i + 1, f + i } : new[] { f, f + i, f + i + 1 });
        }
    }

    static byte[] GateMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        if (CarvedMesh(f[0] + ":" + f[1] + ":" + f[2], name) == null) return null;
        var m = partsPool.Single(q => q.Key == f[0] + ":" + f[1]);
        // the parts as mended, their triangles as found (parsed again: the triangles make new ones)
        m = ReadParts(m.Key, m.D, m.Kb);
        double zc = F(f[3]);
        var roofs = f.Skip(4).Where(r => !r.StartsWith("post=")).Select(r => r.Split(',').Select(F).ToArray()).ToList();
        var s = new Solid(); var at = new List<double[]>(); var part = new List<int>();
        for (int c = 0; c < m.Sig.Length; c++)
        {
            if (!m.Known[c]) continue;
            var vs = Enumerable.Range(m.First[c], m.Count[c]).ToList();
            double top = vs.Max(v => m.P[v][1]), low = vs.Min(v => m.P[v][1]);
            // the old roofs' few pieces: the new ones take their place
            if (roofs.Any(r => low > r[2] - 0.3 && top < r[4] + r[7] + 0.2 && low > r[2] - 0.3 && vs.Any(v => Math.Abs(m.N[v][1]) > 0.2 && Math.Abs(m.N[v][1]) < 0.97))) continue;
            part.Add(c);
            var box = new double[6];
            for (int x = 0; x < 3; x++) { box[x] = vs.Min(v => m.P[v][x]); box[x + 3] = vs.Max(v => m.P[v][x]); }
            at.Add(box);
        }
        Action<int, bool> add = (c, mirror) =>
        {
            int b = s.V.Count;
            for (int i = 0; i < m.Count[c]; i++)
            {
                var p = m.P[m.First[c] + i]; var n = m.N[m.First[c] + i]; int o = m.L.DataAt + (m.First[c] + i) * m.Stride + 24;
                s.V.Add(mirror ? new[] { p[0], p[1], 2 * zc - p[2] } : p); s.N.Add(mirror ? new[] { n[0], n[1], -n[2] } : n);
                s.Uv.Add(new[] { BitConverter.ToSingle(m.D, o), BitConverter.ToSingle(m.D, o + 4) });
            }
            foreach (var t in PartTriangles(m, c)) s.T.AddRange(mirror ? new[] { b + t[0], b + t[2], b + t[1] } : new[] { b + t[0], b + t[1], b + t[2] });
        };
        int mirrored = 0;
        for (int i = 0; i < part.Count; i++)
        {
            add(part[i], false);
            var a = at[i]; var w = new[] { a[0], a[1], 2 * zc - a[5], a[3], a[4], 2 * zc - a[2] };
            if (at.Any(b => Enumerable.Range(0, 6).All(x => Math.Abs(b[x] - w[x]) < 0.04))) continue;
            add(part[i], true); mirrored++;
        }
        foreach (var r in roofs) TiledRoof(s, r[0], r[1], r[2], r[3], r[4], zc, r[5], r[6], r[7]);
        foreach (var o in f.Skip(4).Where(r => r.StartsWith("post=")).Select(r => r.Substring(5).Split(',').Select(F).ToArray()))
            for (int k = 0; k < 12; k++)
            {
                Func<int, double, double[]> at0 = (i, y) => new[] { o[0] + o[2] * Math.Cos(Math.PI * i / 6), y, o[1] + o[2] * Math.Sin(Math.PI * i / 6) };
                double a = Math.PI * (k + 0.5) / 6, u0 = 0.53 + 0.145 * k / 12, u1 = 0.53 + 0.145 * (k + 1) / 12;
                s.Face(new[] { Math.Cos(a), 0, Math.Sin(a) }, new[] { new[] { u0, 0.3 }, new[] { u1, 0.3 }, new[] { u1, 0.41 }, new[] { u0, 0.41 } }, at0(k, o[3]), at0(k + 1, o[3]), at0(k + 1, o[4]), at0(k, o[4]));
            }
        return StaticMeshBytes(folder, name, s.V, s.N, s.Uv, s.T, part.Count + " known parts, " + mirrored + " from their mirror image, " + roofs.Count + " roofs");
    }

    static void TiledRoof(Solid s, double cx, double eave, double ey, double ridge, double ry, double zc, double he, double hr, double cap)
    {
        const double unit = 1.927, pitch = 0.482, radius = 0.125, thick = 0.14;
        Func<double, double, double, double[]> P = (x, y, z) => new[] { cx + x, y, zc + z };
        // the texture: tiles' bed, one round tile (along v), the ridge's plain glaze
        Func<double, double, double[]> bed = (z, h) => { double u = z / unit; u -= Math.Floor(u); return new[] { 0.871 + 0.1 * u, 0.572 + 0.134 * h }; };
        Func<double, double, double[]> glaze = (z, h) => { double u = z / 6; u = Math.Abs(2 * (u - Math.Floor(u)) - 1); return new[] { 0.53 + 0.19 * u, 0.905 + 0.055 * h }; };
        // one slope: from its eave edge (a0-a1) to its ridge edge (b0-b1), tiles down it
        Action<double[], double[], double[], double[]> slope = (a0, a1, b0, b1) =>
        {
            var along = Sub(a1, a0); double length = Len(along); along = Scale(along, 1 / length);
            Func<double[], double> on = p => Dot(Sub(p, a0), along);
            double s0 = on(b0), s1 = on(b1);
            var foot = new[] { a0[0] + along[0] * s0, a0[1] + along[1] * s0, a0[2] + along[2] * s0 };
            var down = Sub(foot, b0); double run = Len(down); var up = Scale(down, -1 / run);
            var n = Cross(along, up); if (n[1] < 0) n = Scale(n, -1);
            Func<double, double, double, double[]> Q = (l, h, o) => new[] { a0[0] + along[0] * l + up[0] * h + n[0] * o, a0[1] + along[1] * l + up[1] * h + n[1] * o, a0[2] + along[2] * l + up[2] * h + n[2] * o };
            // the bed, in strips one texture unit long
            int strips = (int)Math.Ceiling(length / unit);
            for (int i = 0; i < strips; i++)
            {
                double l0 = i * unit, l1 = Math.Min(length, l0 + unit);
                Func<double, double> reach = l => l < s0 ? (s0 < 1e-6 ? 1 : l / s0) : l > s1 ? (length - l) / Math.Max(1e-6, length - s1) : 1;
                var cuts = new List<double> { l0 }; foreach (double q in new[] { s0, s1 }) if (q > l0 + 1e-4 && q < l1 - 1e-4) cuts.Add(q); cuts.Add(l1);
                for (int k = 0; k + 1 < cuts.Count; k++)
                {
                    double c0 = cuts[k], c1 = cuts[k + 1], r0 = reach(c0), r1 = reach(c1); double u0 = (c0 - l0) / unit * 0.999, u1 = (c1 - l0) / unit * 0.999;
                    s.Face(n, new[] { bed(u0 * unit, 0), bed(u1 * unit, 0), bed(u1 * unit, r1), bed(u0 * unit, r0) }, Q(c0, 0, 0), Q(c1, 0, 0), Q(c1, r1 * run, 0), Q(c0, r0 * run, 0));
                    s.Face(Scale(n, -1), new[] { glaze(c0, 0), glaze(c1, 0), glaze(c1, r1), glaze(c0, r0) }, Q(c0, 0, -thick), Q(c1, 0, -thick), Q(c1, r1 * run, -thick), Q(c0, r0 * run, -thick));
                }
                s.Face(Scale(up, -1), new[] { glaze(l0, 0), glaze(l1, 0), glaze(l1, 0.2), glaze(l0, 0.2) }, Q(l0, 0, 0), Q(l1, 0, 0), Q(l1, 0, -thick), Q(l0, 0, -thick));
            }
            // the round tiles
            int tiles = Math.Max(1, (int)Math.Round(length / pitch)); double step = length / tiles;
            for (int i = 0; i < tiles; i++)
            {
                double l = (i + 0.5) * step, r = l < s0 ? l / Math.Max(1e-6, s0) : l > s1 ? (length - l) / Math.Max(1e-6, length - s1) : 1, h1 = r * run, h0 = -0.14;
                if (h1 < 0.1) continue;
                const int sides = 6; int b = s.V.Count;
                for (int k = 0; k <= sides; k++)
                {
                    double a = Math.PI * k / sides, dl = -Math.Cos(a), dn = Math.Sin(a);
                    var nn = new[] { along[0] * dl + n[0] * dn, along[1] * dl + n[1] * dn, along[2] * dl + n[2] * dn };
                    foreach (double h in new[] { h0, h1 }) { s.V.Add(Q(l + dl * radius, h, dn * radius)); s.N.Add(nn); s.Uv.Add(new[] { (float)(0.116 + 0.042 * k / sides), (float)(h == h0 ? 0.287 : 0.287 + 0.14 * r) }); }
                }
                for (int k = 0; k < sides; k++)
                {
                    int p = b + 2 * k; var c = Cross(Sub(s.V[p + 2], s.V[p]), Sub(s.V[p + 1], s.V[p]));
                    s.T.AddRange(Dot(c, s.N[p]) >= 0 ? new[] { p, p + 2, p + 1, p + 1, p + 2, p + 3 } : new[] { p, p + 1, p + 2, p + 1, p + 3, p + 2 });
                }
                var end = Enumerable.Range(0, sides + 1).Select(k => s.V[b + 2 * k]).ToArray();
                s.Face(Scale(up, -1), end.Select((q, k) => new[] { 0.057 + 0.006 * Math.Cos(k), 0.765 + 0.006 * Math.Sin(k) }).ToArray(), end);
            }
        };
        double[] A = P(-eave, ey, -he), B = P(-eave, ey, he), C = P(eave, ey, he), D = P(eave, ey, -he);
        double[] A1 = P(-ridge, ry, -hr), B1 = P(-ridge, ry, hr), C1 = P(ridge, ry, hr), D1 = P(ridge, ry, -hr);
        slope(A, B, A1, B1); slope(D, C, D1, C1); slope(A, D, A1, D1); slope(B, C, B1, C1);
        // a bar with bevelled edges and a flat top, along a line; w: half width, h: height
        Action<double[], double[], double, double> bar = (p, q, w, h) =>
        {
            var dir = Sub(q, p); double length = Len(dir); dir = Scale(dir, 1 / length);
            var side = Cross(new double[] { 0, 1, 0 }, dir); side = Scale(side, 1 / Len(side)); var up = Cross(dir, side); if (up[1] < 0) up = Scale(up, -1);
            double[][] profile = { new[] { -w, 0 }, new[] { -w, h * 0.45 }, new[] { -w * 0.93, h * 0.6 }, new[] { -w * 0.97, h * 0.8 }, new[] { -w * 0.9, h }, new[] { w * 0.9, h }, new[] { w * 0.97, h * 0.8 }, new[] { w * 0.93, h * 0.6 }, new[] { w, h * 0.45 }, new[] { w, 0 } };
            Func<double[], int, double[]> O = (o, i) => new[] { o[0] + side[0] * profile[i][0] + up[0] * profile[i][1], o[1] + side[1] * profile[i][0] + up[1] * profile[i][1], o[2] + side[2] * profile[i][0] + up[2] * profile[i][1] };
            int pieces = Math.Max(1, (int)Math.Ceiling(length / unit));
            for (int j = 0; j < pieces; j++)
            {
                var p0 = new double[3]; var p1 = new double[3];
                for (int x = 0; x < 3; x++) { p0[x] = p[x] + dir[x] * length * j / pieces; p1[x] = p[x] + dir[x] * length * (j + 1) / pieces; }
                double z0 = length * j / pieces, z1 = length * (j + 1) / pieces;
                for (int i = 0; i + 1 < profile.Length; i++)
                {
                    var mid = new[] { (profile[i][0] + profile[i + 1][0]) / 2, (profile[i][1] + profile[i + 1][1]) / 2 - h * 0.4 };
                    var n = new[] { side[0] * mid[0] + up[0] * mid[1], side[1] * mid[0] + up[1] * mid[1], side[2] * mid[0] + up[2] * mid[1] };
                    double v0 = i == 4 ? 0 : 0.1 * i, v1 = i == 4 ? 1 : v0 + 0.1;
                    s.Face(n, new[] { glaze(z0, v0), glaze(z1, v0), glaze(z1, v1), glaze(z0, v1) }, O(p0, i), O(p1, i), O(p1, i + 1), O(p0, i + 1));
                }
            }
            foreach (var e in new[] { p, q })
            {
                var ring = Enumerable.Range(0, profile.Length).Select(i => O(e, i)).ToArray(); var n = Scale(dir, e == p ? -1 : 1);
                s.Face(n, new[] { glaze(0, 0), glaze(0, 1), glaze(1, 1), glaze(1, 0) }, ring[0], ring[4], ring[5], ring[9]);
            }
        };
        bar(P(0, ry, -hr - 0.15), P(0, ry, hr + 0.15), 0.4, cap);
        foreach (var e in new[] { new[] { A, A1 }, new[] { B, B1 }, new[] { C, C1 }, new[] { D, D1 } }) bar(e[0], e[1], 0.14, 0.24);
    }

    /// `tower:<carved spec>:<floors>`: Scene02's brick building (building_b131_4f_merge), its
    /// windows and roof lost: the known walls, windows set in the front's holes, a roof. With 7
    /// floors, building_b131_7f_merge (nearly all lost, the same building taller): the walls' three
    /// lower floors under the four, turned as that mesh lies.
    static byte[] TowerMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        if (CarvedMesh(f[0] + ":" + f[1] + ":" + f[2], name) == null) return null;
        var pool = partsPool.Single(q => q.Key == f[0] + ":" + f[1]); var m = ReadParts(pool.Key, pool.D, pool.Kb);
        bool tall = f[3] == "7"; double stack = tall ? 37.88 / 35.8 : 1;
        var s = new Solid();
        Action<double, double, double> floors = (dz, lo, hi) =>
        {
            for (int c = 0; c < m.Sig.Length; c++)
            {
                if (!m.Known[c]) continue;
                double z = Enumerable.Range(m.First[c], m.Count[c]).Average(v => m.P[v][2]);
                if (z < lo || z >= hi) continue;
                int b = s.V.Count;
                for (int i = 0; i < m.Count[c]; i++)
                {
                    var p = m.P[m.First[c] + i]; int o = m.L.DataAt + (m.First[c] + i) * m.Stride + 24;
                    s.V.Add(new[] { p[0], p[1], p[2] + dz }); s.N.Add(m.N[m.First[c] + i]); s.Uv.Add(new[] { BitConverter.ToSingle(m.D, o), BitConverter.ToSingle(m.D, o + 4) });
                }
                foreach (var t in PartTriangles(m, c)) s.T.AddRange(new[] { b + t[0], b + t[1], b + t[2] });
            }
        };
        if (tall) { floors(0, -1, 15); floors(15, -1, 99); } else floors(0, -1, 99);
        double top = tall ? 35 : 20, x0 = 0.55, x1 = 10.3, y0 = -17.35, y1 = -0.25; int n = (int)(top / 5);
        // the inner side of the brick walls (their few lost pieces), then the roof
        for (int k = 0; k < n; k++)
        {
            double[] a = { 0.342, 0.912 }, b = { 0.38, 0.912 }, c = { 0.38, 0.958 }, d = { 0.342, 0.958 }; var uv = new[] { a, b, c, d };
            double z0 = 5 * k, z1 = z0 + 5;
            for (int j = 0; j < 4; j++)
            {
                double p0 = y0 + (y1 - y0) * j / 4, p1 = y0 + (y1 - y0) * (j + 1) / 4;
                s.Face(new double[] { -1, 0, 0 }, uv, new[] { x0, p0, z0 }, new[] { x0, p1, z0 }, new[] { x0, p1, z1 }, new[] { x0, p0, z1 });
            }
            for (int j = 0; j < 2; j++)
            {
                double p0 = x0 + (x1 - x0) * j / 2, p1 = x0 + (x1 - x0) * (j + 1) / 2;
                s.Face(new double[] { 0, 1, 0 }, uv, new[] { p0, y1, z0 }, new[] { p1, y1, z0 }, new[] { p1, y1, z1 }, new[] { p0, y1, z1 });
                s.Face(new double[] { 0, -1, 0 }, uv, new[] { p0, y0, z0 }, new[] { p1, y0, z0 }, new[] { p1, y0, z1 }, new[] { p0, y0, z1 });
            }
        }
        s.Face(new double[] { 0, 0, 1 }, new[] { new[] { 0.395, 0.82 }, new[] { 0.475, 0.82 }, new[] { 0.475, 0.89 }, new[] { 0.395, 0.89 } },
            new[] { x0, y0, top - 0.2 }, new[] { x1, y0, top - 0.2 }, new[] { x1, y1, top - 0.2 }, new[] { x0, y1, top - 0.2 });
        int first = s.T.Count;
        // the windows, behind the front's holes: one in each bay of each floor
        for (int k = 0; k < n; k++)
            for (int j = 0; j < 6; j++)
            {
                double p0 = -17.45 + 2.9 * j, p1 = p0 + 2.9, z0 = 5 * k, x = x1 - 0.12;
                s.Face(new double[] { 1, 0, 0 }, new[] { new[] { 0.356, 0.168 }, new[] { 0.495, 0.168 }, new[] { 0.495, 0.22 }, new[] { 0.356, 0.22 } },
                    new[] { x, p0, z0 }, new[] { x, p1, z0 }, new[] { x, p1, z0 + 5 }, new[] { x, p0, z0 + 5 });
            }
        if (tall)
            for (int v = 0; v < s.V.Count; v++)
            {
                var p = s.V[v]; var q = s.N[v];
                s.V[v] = new[] { p[1] + 17.45, 0.5 - p[0], p[2] * stack }; s.N[v] = new[] { q[1], -q[0], q[2] };
            }
        return StaticMeshBytes(folder, name, s.V, s.N, s.Uv, s.T, n + " floors", first);
    }

    /// A carved mesh's known (and mended) triangles, for a mesh made of them: the parts
    /// before vertex `until` (a mesh's first sub-mesh).
    static void AddCarved(Solid s, string spec, string name, int until, Func<double[], double[]> place, Func<double[], double[]> turn)
    {
        var f = spec.Split(':');
        if (CarvedMesh(spec, name) == null) throw new System.IO.InvalidDataException(spec + ": no mesh");
        var pool = partsPool.Single(q => q.Key == f[0] + ":" + f[1]); var m = ReadParts(pool.Key, pool.D, pool.Kb);
        for (int c = 0; c < m.Sig.Length; c++)
        {
            if (!m.Known[c] || m.First[c] >= until) continue;
            int b = s.V.Count;
            for (int i = 0; i < m.Count[c]; i++)
            {
                int v = m.First[c] + i, o = m.L.DataAt + v * m.Stride + 24;
                s.V.Add(place(m.P[v])); s.N.Add(turn(m.N[v])); s.Uv.Add(new[] { BitConverter.ToSingle(m.D, o), BitConverter.ToSingle(m.D, o + 4) });
            }
            foreach (var t in PartTriangles(m, c))
                s.T.AddRange(new[] { b + t[0], b + t[1], b + t[2] });
        }
    }

    /// The houses' atlas (material 31), its square wall panels: plaster, brick, the shop's front.
    static readonly Dictionary<char, double[]> WallPanels = new Dictionary<char, double[]> { { 'P', new[] { 0.002, 0.502, 0.248, 0.748 } }, { 'B', new[] { 0.002, 0.753, 0.248, 0.998 } }, { 'S', new[] { 0.254, 0.755, 0.497, 0.997 } } };

    /// `panels`: walls of 4 m panels a house lost, `<kind><axis><at>,<from>,<y>,<count>[;...]`, kind of
    /// WallPanels, axis x+ x- z+ z- the way the wall faces, from: its other coordinate's start.
    static void AddPanels(Solid s, string panels)
    {
        foreach (var p in panels.Split(';'))
        {
            var u = WallPanels[p[0]]; bool x = p[1] == 'x'; double side = p[2] == '+' ? 1 : -1; var q = p.Substring(3).Split(',').Select(F).ToArray();
            for (int k = 0; k < (int)q[3]; k++)
            {
                double a = q[1] + 4 * k, b = a + 4, y = q[2];
                Func<double, double, double[]> at = (w, h) => x ? new[] { q[0], h, w } : new[] { w, h, q[0] };
                s.Face(x ? new double[] { side, 0, 0 } : new double[] { 0, 0, side }, new[] { new[] { u[0], u[1] }, new[] { u[2], u[1] }, new[] { u[2], u[3] }, new[] { u[0], u[3] } },
                    at(a, y), at(b, y), at(b, y + 4), at(a, y + 4));
            }
        }
    }

    /// `house:<carved spec>:<panels>`: a carved house and the wall panels its partial lost.
    static byte[] HouseMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':'); var s = new Solid();
        AddCarved(s, f[0] + ":" + f[1] + ":" + f[2], name, int.MaxValue, p => p, n => n);
        AddPanels(s, f[3]);
        return StaticMeshBytes(folder, name, s.V, s.N, s.Uv, s.T, "panels " + f[3]);
    }

    /// `corner:<own carved spec>:<vertices of its first sub-mesh>:<twin's carved spec>:<panels>`: the corner house the first big
    /// scorpion breaks through (Object110): 99.6% of its few known vertices are those of the house
    /// next to it (3house_02) 31.6 m on, so it is that house, open where its shop front stood (a mesh
    /// of its own, Object112). First sub-mesh: its own known rubble.
    static byte[] CornerMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':'); var s = new Solid();
        AddCarved(s, f[0] + ":" + f[1] + ":" + f[2], name, (int)F(f[3]), p => p, n => n);
        int first = s.T.Count;
        // the twin's space -> this mesh's (both placements in Scene01)
        double k = 0.54289, a = 0.41487, b = 0.35005;
        Func<double[], double[]> turn = n => { double x = (-a * n[0] + b * n[2]) / k, y = (b * n[0] + a * n[2]) / k; return new[] { x, y, n[1] }; };
        Func<double[], double[]> place = p => new[] { -a * p[0] + b * p[2] + 3.69166, b * p[0] + a * p[2] - 8.06525, k * p[1] - 0.07856 };
        var twin = new Solid();
        AddCarved(twin, f[4] + ":" + f[5] + ":" + f[6], name + " (twin)", int.MaxValue, p => p, n => n);
        AddPanels(twin, f[7]);
        // its shop front, x (along the street) and height, in the twin's space
        double x0 = 7.6, x1 = 16.6, top = 4.85, front = 8.0;
        for (int t = 0; t < twin.T.Count; t += 3)
        {
            var ids = new[] { twin.T[t], twin.T[t + 1], twin.T[t + 2] };
            var poly = ids.Select(i => twin.V[i].Concat(twin.N[i]).Concat(twin.Uv[i].Select(x => (double)x)).ToArray()).ToList();
            var parts = new List<List<double[]>>();
            if (poly.Average(p => p[2]) < front) parts.Add(poly);
            else
            {
                // what is outside the opening: left of it, right of it, above it
                parts.Add(Clip(poly, 0, x0, -1)); var rest = Clip(poly, 0, x0, 1);
                parts.Add(Clip(rest, 0, x1, 1)); rest = Clip(rest, 0, x1, -1);
                parts.Add(Clip(rest, 1, top, 1));
            }
            foreach (var q in parts.Where(q => q.Count > 2))
            {
                int o = s.V.Count;
                foreach (var p in q) { s.V.Add(place(p)); s.N.Add(turn(p.Skip(3).Take(3).ToArray())); s.Uv.Add(new[] { (float)p[6], (float)p[7] }); }
                for (int i = 2; i < q.Count; i++) s.T.AddRange(new[] { o, o + i - 1, o + i });
            }
        }
        return StaticMeshBytes(folder, name, s.V, s.N, s.Uv, s.T, "from its twin", first);
    }

    /// The part of a polygon whose coordinate `axis` is above (side 1) or below (-1) `at`.
    static List<double[]> Clip(List<double[]> poly, int axis, double at, int side)
    {
        var r = new List<double[]>();
        for (int i = 0; i < poly.Count; i++)
        {
            double[] p = poly[i], q = poly[(i + 1) % poly.Count]; double d = (p[axis] - at) * side, e = (q[axis] - at) * side;
            if (d >= 0) r.Add(p);
            if (d > 0 && e < 0 || d < 0 && e > 0) { double w = d / (d - e); r.Add(p.Select((x, j) => x + (q[j] - x) * w).ToArray()); }
        }
        return r;
    }
}

// Monster Eye 5D: Chinatown's square where the scorpion boss comes up (Scene02's BossShowUp),
// two skinned meshes of fracture pieces whose triangles are lost and whose vertices are partly
// known (sharedassets27 113 and 119; docs/IMPLEMENTATION.md, Monster Eye 5D).
//
// - `shards:<scene>:<object>:<x0>,<z0>,<x1>,<z1>,<y>:<still bone>`: the square's floor. The hole
//   left in the static ground filled by Voronoi cells round the pieces' own bones (their readable
//   clip heaves them), other cells on the still bone; edges shared, so no seam shows at rest.
// - `faces:<scene>:<object>:<carved spec>`: the pavilion over the fountain. The known vertices of
//   one bone with one normal in one plane, near each other in the vertex order, are one flat face
//   (its convex outline); the same faces turned half round the pavilion's centre are its lost
//   half; a hipped roof in twelve pieces, on the lost roof pieces' bones.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    static byte[] ShardsMesh(string folder, string[] f, long id, string name)
    {
        var rig = Rig.Read(folder, f[1], f[2], id);
        var worlds = rig.Bones.Select(rig.World).ToList();
        var r = Floats(f[3]); double y = r[4];
        int still = rig.Names.IndexOf(f[4]);
        if (still < 0) throw new InvalidDataException(name + ": no bone " + f[4]);
        var seeds = new List<double[]>();   // x, z, bone
        for (int b = 0; b < worlds.Count; b++)
        {
            double x = worlds[b][3], z = worlds[b][11];
            if (Math.Abs(worlds[b][7] - y) < 3 && x > r[0] && x < r[2] && z > r[1] && z < r[3] && !seeds.Any(s => Math.Abs(s[0] - x) + Math.Abs(s[1] - z) < 0.6)) seeds.Add(new[] { x, z, b });
        }
        var rng = new Random(11); int own = seeds.Count;
        for (double x = r[0] + 2.5; x < r[2]; x += 5)
            for (double z = r[1] + 2.5; z < r[3]; z += 5)
            {
                double sx = x + 3 * (rng.NextDouble() - 0.5), sz = z + 3 * (rng.NextDouble() - 0.5);
                if (seeds.Take(own).All(s => (s[0] - sx) * (s[0] - sx) + (s[1] - sz) * (s[1] - sz) > 12)) seeds.Add(new[] { sx, sz, still });
            }
        var m = new Shards();
        foreach (var s in seeds)
        {
            var poly = new List<double[]> { new[] { (double)r[0], r[1] }, new[] { (double)r[0], r[3] }, new[] { (double)r[2], r[3] }, new[] { (double)r[2], r[1] } };
            foreach (var o in seeds)
            {
                if (o == s) continue;
                double nx = o[0] - s[0], nz = o[1] - s[1], c = nx * (o[0] + s[0]) / 2 + nz * (o[1] + s[1]) / 2;
                var cut = new List<double[]>();
                for (int i = 0; i < poly.Count; i++)
                {
                    var a = poly[i]; var b = poly[(i + 1) % poly.Count];
                    double da = nx * a[0] + nz * a[1] - c, db = nx * b[0] + nz * b[1] - c;
                    if (da <= 0) cut.Add(a);
                    if (da < 0 && db > 0 || da > 0 && db < 0) { double t = da / (da - db); cut.Add(new[] { a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t }); }
                }
                poly = cut;
                if (poly.Count < 3) break;
            }
            if (poly.Count < 3) continue;
            var top = poly.Select(p => new[] { p[0], y, p[1] }).ToList();
            m.Face(top, new double[] { 0, 1, 0 }, (int)s[2], p => new[] { (float)(p[0] / 8), (float)(p[2] / 8) }, 0);
            for (int i = 0; i < top.Count; i++)
            {
                var a = top[i]; var b = top[(i + 1) % top.Count];
                var n = new[] { (a[0] + b[0]) / 2 - s[0], 0, (a[2] + b[2]) / 2 - s[1] };
                if (Len(Sub(a, b)) < 1e-3) continue;
                m.Face(new List<double[]> { a, b, new[] { b[0], y - 0.35, b[2] }, new[] { a[0], y - 0.35, a[2] } }, Scale(n, 1 / Len(n)), (int)s[2], p => new[] { (float)((p[0] + p[2]) / 8), (float)(p[1] / 2) }, 1);
            }
        }
        return m.Bytes(folder, rig, worlds, name, "the square's floor, " + seeds.Count + " pieces");
    }

    static byte[] FacesMesh(string folder, string[] f, long id, string name)
    {
        var rig = Rig.Read(folder, f[1], f[2], id);
        var worlds = rig.Bones.Select(rig.World).ToList();
        var d = CarvedMesh(f[3] + ":" + f[4] + ":" + f[5], name);
        if (d == null) return null;
        var src = ReadPlainMesh(d, name);
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        int subs = BitConverter.ToInt32(d, p), second = subs > 1 ? BitConverter.ToInt32(d, p + 4 + 44 + 12) : int.MaxValue;
        p += 4 + subs * 44 + 16;
        int poses = BitConverter.ToInt32(d, p); p += 4;
        var place = new List<double[]>();
        for (int b = 0; b < poses; b++, p += 64) { int at = p; place.Add(Mul(worlds[b], Enumerable.Range(0, 16).Select(i => (double)BitConverter.ToSingle(d, at + 4 * i)).ToArray())); }
        p += 4 + BitConverter.ToInt32(d, p) * 4 + 4 + 8;
        p += 4 + (BitConverter.ToInt32(d, p) + 3) / 4 * 4 + 4;
        var faces = new List<FlatFace>(); var open = new Dictionary<int, List<FlatFace>>();
        int good = 0;
        for (int v = 0; v < src.Pos.Count; v++)
        {
            float w = BitConverter.ToSingle(d, p + v * 32); int bone = BitConverter.ToInt32(d, p + v * 32 + 16);
            var n = D3(src.Normal[v]);
            if (w < 0.5 || bone < 0 || bone >= poses || Math.Abs(Len(n) - 1) > 0.02) continue;
            good++;
            var pos = Point(place[bone], D3(src.Pos[v])); n = Dir(place[bone], n); n = Scale(n, 1 / Len(n));
            int key = bone * 2 + (v >= second ? 1 : 0);
            List<FlatFace> list; if (!open.TryGetValue(key, out list)) open[key] = list = new List<FlatFace>();
            var face = list.AsEnumerable().Reverse().FirstOrDefault(c => v - c.Last < 60 && Dot(c.N, n) > 0.995 && Math.Abs(Dot(Sub(pos, c.P[0]), c.N)) < 0.01);
            if (face == null) { face = new FlatFace { N = n, Bone = bone, Sub = key % 2 }; list.Add(face); faces.Add(face); }
            face.P.Add(pos); face.Uv.Add(src.Uv[v]); face.Last = v;
        }
        var m = new Shards();
        double cx = 0, cz = 0;
        var centre = Floats(f[6]); cx = centre[0]; cz = centre[1];
        foreach (var c in faces)
        {
            var o = Outline(c.P, c.N);
            if (o.Count < 3) continue;
            var pts = o.Select(i => c.P[i]).ToList(); var uv = o.Select(i => c.Uv[i]).ToList();
            m.Face(pts, c.N, c.Bone, null, c.Sub, uv);
            m.Face(pts.Select(q => new[] { 2 * cx - q[0], q[1], 2 * cz - q[2] }).ToList(), new[] { -c.N[0], c.N[1], -c.N[2] }, c.Bone, null, c.Sub, uv);
        }
        // the roof: eaves, a ridge along x, turned-up corners; each slope in three pieces
        double eave = centre[2], ridge = eave + 2.1, hx = 8.6, hz = 5.2, rx = 4.2;
        var high = Enumerable.Range(0, worlds.Count).Where(b => worlds[b][7] > eave - 0.5 && !faces.Any(c => c.Bone == b)).ToList();
        if (high.Count == 0) high.Add(0);
        int piece = 0;
        Func<double, double, double> up = (x, z) => 0.5 * Math.Pow(Math.Abs(x) / hx, 6) * Math.Pow(Math.Abs(z) / hz, 6);
        Action<double[], double[], double[], double[]> slope = (e0, e1, t0, t1) =>
        {
            for (int k = 0; k < 3; k++)
            {
                double a = k / 3.0, b = (k + 1) / 3.0;
                Func<double[], double[], double, double[]> mix = (q0, q1, t) => new[] { cx + q0[0] + (q1[0] - q0[0]) * t, 0, cz + q0[1] + (q1[1] - q0[1]) * t };
                var pts = new List<double[]> { mix(e0, e1, a), mix(e0, e1, b), mix(t0, t1, b), mix(t0, t1, a) };
                for (int i = 0; i < 4; i++) pts[i][1] = i < 2 ? eave + up(pts[i][0] - cx, pts[i][2] - cz) : ridge;
                if (Len(Sub(pts[2], pts[3])) < 1e-6) pts.RemoveAt(3);
                var n = Cross(Sub(pts[1], pts[0]), Sub(pts[2], pts[0])); n = Scale(n, (n[1] < 0 ? -1 : 1) / Len(n));
                int bone = high[piece++ * 7 % high.Count];
                m.Face(pts, n, bone, q => new[] { (float)((q[0] + q[2]) / 3), (float)(q[1] / 2) }, 1);
                var low = pts.Select(q => new[] { q[0], q[1] - 0.18, q[2] }).ToList();
                m.Face(low, Scale(n, -1), bone, q => new[] { (float)((q[0] + q[2]) / 3), (float)(q[1] / 2) }, 1);
                var side = new[] { n[0], 0, n[2] }; side = Scale(side, 1 / Math.Max(1e-6, Len(side)));
                m.Face(new List<double[]> { pts[0], pts[1], low[1], low[0] }, side, bone, q => new[] { (float)((q[0] + q[2]) / 3), (float)(q[1] / 2) }, 1);
            }
        };
        double[] A = { -hx, -hz }, B = { hx, -hz }, C = { hx, hz }, D = { -hx, hz }, L = { -rx, 0 }, R = { rx, 0 };
        slope(A, B, L, R); slope(D, C, L, R); slope(A, D, L, L); slope(B, C, R, R);
        Console.WriteLine("{0}: {1} known vertices of {2}, {3} faces", name, good, src.Pos.Count, faces.Count);
        return m.Bytes(folder, rig, worlds, name, "the square's pavilion");
    }

    sealed class FlatFace
    {
        public List<double[]> P = new List<double[]>(); public List<float[]> Uv = new List<float[]>();
        public double[] N; public int Bone, Sub, Last;
    }

    /// The convex outline of points of one plane (indices).
    static List<int> Outline(List<double[]> p, double[] n)
    {
        var u = Cross(n, Math.Abs(n[1]) < 0.9 ? new double[] { 0, 1, 0 } : new double[] { 1, 0, 0 }); u = Scale(u, 1 / Len(u));
        var w = Cross(n, u);
        var q = p.Select(x => new[] { Dot(x, u), Dot(x, w) }).ToArray();
        var order = Enumerable.Range(0, p.Count).OrderBy(i => q[i][0]).ThenBy(i => q[i][1]).ToList();
        Func<IEnumerable<int>, List<int>> half = o =>
        {
            var h = new List<int>();
            foreach (int i in o)
            {
                while (h.Count > 1)
                {
                    var a = q[h[h.Count - 2]]; var b = q[h[h.Count - 1]];
                    if ((b[0] - a[0]) * (q[i][1] - a[1]) - (b[1] - a[1]) * (q[i][0] - a[0]) > 1e-9) break;
                    h.RemoveAt(h.Count - 1);
                }
                h.Add(i);
            }
            h.RemoveAt(h.Count - 1);
            return h;
        };
        if (p.Count < 3) return new List<int>();
        var all = half(order); order.Reverse(); all.AddRange(half(order));
        return all;
    }

    /// Flat convex faces, each on one bone, in two sub-meshes.
    sealed class Shards
    {
        readonly List<double[]> v = new List<double[]>(), n = new List<double[]>(); readonly List<float[]> uv = new List<float[]>();
        readonly List<int[]> bi = new List<int[]>(); readonly List<float[]> bw = new List<float[]>();
        readonly List<int>[] t = { new List<int>(), new List<int>() };

        public void Face(List<double[]> pts, double[] normal, int bone, Func<double[], float[]> map, int sub, List<float[]> uvs = null)
        {
            int first = v.Count;
            for (int i = 0; i < pts.Count; i++)
            {
                v.Add(pts[i]); n.Add(normal); uv.Add(uvs != null ? uvs[i] : map(pts[i]));
                bi.Add(new[] { bone, 0, 0, 0 }); bw.Add(new[] { 1f, 0, 0, 0 });
            }
            for (int i = 1; i + 1 < pts.Count; i++)
            {
                var c = Cross(Sub(pts[i], pts[0]), Sub(pts[i + 1], pts[0]));
                t[sub].AddRange(Dot(c, normal) >= 0 ? new[] { first, first + i, first + i + 1 } : new[] { first, first + i + 1, first + i });
            }
        }

        public byte[] Bytes(string folder, Rig rig, List<double[]> worlds, string name, string what)
        {
            foreach (var s in t) if (s.Count == 0) s.AddRange(new[] { 0, 0, 0 });
            return SkinnedMeshBytes(folder, name, rig.Bones, worlds, rig.World(rig.Renderer), v, n, uv, bi, bw, t[0].Concat(t[1]).ToList(), what,
                v.Max(p => p[1]) - v.Min(p => p[1]), 2, new List<int> { t[0].Count, t[1].Count });
        }
    }
}

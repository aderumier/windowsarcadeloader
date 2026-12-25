// Monster Eye 5D: the tour bus's lost meshes (sharedassets16 59-68, the tourbus object of Stage 5
// Cut02, where it lies on its side in the street and the rats walk over it, and of Cut13's
// throws) generated (docs/IMPLEMENTATION.md, Monster Eye 5D, "Stage 5's tour bus").
//
// `bus:<part>` mesh rows (lost-objects.tsv), each in its renderer's own frame (the parts' 3ds Max
// export: +x the bus's right side, +y up, +z its front; the wheels' frames on their axles):
// - `body` (tourbus_body): a 2.5 m wide, 3.4 m tall, 10 m long coach: red lower body and roof,
//   a dark window band all round (windscreen and back window too) split by red pillars, a white
//   stripe, dark bumpers, headlights; its floor 0.38 above the ground, under the wheels' tops;
// - `wheels` (tourbus_wheels_1-3): the axle's two dark tyres (0.5 radius) and grey hubs;
// - `real[:<dy>]` (tourbus_body): the cabinet's own open-top bus, readable in Stage 1-1's Cut31
//   (sharedassets21:2, its three left wheels sharedassets21:3), in the body's frame; `lying` in
//   its own (z up, -y ahead: the cutscenes' ani@..._tourbus), `realwheel` one left wheel (the
//   right ones are the body's);
// - `none` (the interior, its seats and steering wheel: not seen through the dark windows):
//   one degenerate triangle.
// UVs: the red paint u < 0.4, the windows 0.4-0.55, the stripe 0.55-0.65, tyres and bumpers
// 0.65-0.8, the lights 0.8-0.9, the hubs 0.9-1 (the `uv:` texture of TourBus_Diff, sharedassets15:4).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// A `bus` mesh row (see the file's comment).
    static byte[] BusMesh(string folder, string part, string name)
    {
        if (part == "real" || part == "lying" || part == "realwheel")
            return RealBusMesh(folder, part, name);
        var h = new HeliParts();
        const float red = 0.2f, window = 0.475f, white = 0.6f, dark = 0.725f, light = 0.85f, hub = 0.95f;
        var x = new double[] { 1, 0, 0 }; var y = new double[] { 0, 1, 0 };
        // box helper: centre and half sizes along x, y, z (Box's third axis is x cross y = z)
        Action<double, double, double, double, double, double, float> box = (cx, cy, cz, hx, hy, hz, u) =>
            h.Box(new[] { cx, cy, cz }, x, y, new[] { hx, hy, hz }, u);
        if (part == "body")
        {
            const double ground = -2.13, floor = ground + 0.38, sill = -0.2, top = 0.85, roof = 1.25;
            const double front = 5.0, rear = -5.0, half = 1.25;
            // the lower body and the roof, red; the window band between them, a little inside
            box(0, (floor + sill) / 2, 0, half, (sill - floor) / 2, (front - rear) / 2, red);
            box(0, (top + roof) / 2, 0, half, (roof - top) / 2, (front - rear) / 2, red);
            box(0, (sill + top) / 2, 0, half - 0.02, (top - sill) / 2, (front - rear) / 2 - 0.02, window);
            // pillars between the side windows, and the corner posts
            for (double z = rear + 0.05; z <= front; z += 1.65)
                foreach (double s in new[] { -1, 1 })
                    box(s * (half - 0.03), (sill + top) / 2, Math.Min(z, front - 0.06), 0.04, (top - sill) / 2, 0.07, red);
            // a white stripe along both sides and the front, under the windows
            box(0, -0.62, 0, half + 0.01, 0.07, (front - rear) / 2 + 0.01, white);
            // bumpers, headlights and tail lights
            box(0, floor + 0.12, front + 0.06, half - 0.05, 0.14, 0.08, dark);
            box(0, floor + 0.12, rear - 0.06, half - 0.05, 0.14, 0.08, dark);
            foreach (double s in new[] { -1, 1 })
            {
                box(s * 0.85, floor + 0.55, front + 0.02, 0.22, 0.1, 0.03, light);
                box(s * 0.95, floor + 0.7, rear - 0.02, 0.15, 0.18, 0.03, dark);
            }
        }
        else if (part == "wheels")
        {
            foreach (double s in new[] { -1, 1 })
            {
                h.Cylinder(new[] { s * 0.92, 0.0, 0.0 }, new[] { s * 1.24, 0.0, 0.0 }, 0.5, dark, 16);
                h.Cylinder(new[] { s * 1.2, 0.0, 0.0 }, new[] { s * 1.26, 0.0, 0.0 }, 0.26, hub, 12);
            }
        }
        else if (part == "none")
        {
            h.V.AddRange(new[] { new double[3], new double[3], new double[3] });
            h.N.AddRange(new[] { y, y, y });
            h.UV.AddRange(new[] { new[] { dark, 0.5f }, new[] { dark, 0.5f }, new[] { dark, 0.5f } });
            h.T.AddRange(new[] { 0, 1, 2 });
        }
        else throw new InvalidDataException("bus:" + part + ": unknown part");
        return StaticMeshBytes(folder, name, h.V, h.N, h.UV, h.T, "tour bus " + part);
    }

    static PlainMesh Bus21(string folder, long id)
    {
        return ReadPlainMesh(SerializedFile.Read(Path.Combine(folder, "sharedassets21.assets")).Objects.Single(o => o.PathId == id && o.ClassId == MeshClass).Data, "sharedassets21:" + id);
    }

    /// The left wheels' places in the bus's frame (Cut31_1's Object140-142).
    static readonly double[][] BusWheels = { new[] { -0.93, -2.22, 0.59 }, new[] { -0.93, 1.81, 0.59 }, new[] { -0.93, 3.19, 0.59 } };

    static byte[] RealBusMesh(string folder, string part, string name)
    {
        var v = new List<double[]>(); var n = new List<double[]>(); var uv = new List<float[]>(); var t = new List<int>();
        Action<PlainMesh, double[]> add = (m, at) =>
        {
            int first = v.Count;
            foreach (var p in m.Pos) v.Add(new[] { p[0] + at[0], p[1] + at[1], p[2] + at[2] });
            foreach (var q in m.Normal) n.Add(new double[] { q[0], q[1], q[2] });
            foreach (var u in m.Uv) uv.Add(u);
            foreach (int i in m.Tris) t.Add(first + i);
        };
        var wheel = Bus21(folder, 3);
        if (part == "realwheel")
            add(wheel, new[] { BusWheels[0][0], 0.0, 0.0 });
        else
        {
            add(Bus21(folder, 2), new double[3]);
            if (part == "lying")
                foreach (var w in BusWheels) add(wheel, w);
            else
            {
                // the body's renderer stands at (0, -2.55, 2.21), turned a quarter about x, and
                // this family's bus 2.55 m further ahead than Cut31's: only the height is left
                v = v.Select(p => new[] { p[0], p[2] - 2.21, -p[1] }).ToList();
                n = n.Select(p => new[] { p[0], p[2], -p[1] }).ToList();
            }
        }
        return StaticMeshBytes(folder, name, v, n, uv, t, "the tour bus of sharedassets21");
    }

    /// The bus's lost colours (TourBus_Diff, `bus:<size>`) painted on its own unwrapping: every
    /// texel coloured by where it lies on the model, after the cabinet's video: red panels with
    /// a cream sweep, dark windows, a cream sill at the windscreen, red seats with cream backs, cream rails,
    /// a grey deck, dark bumpers and tyres.
    static byte[] BusTexture(string folder, string spec, string name)
    {
        int size = int.Parse(spec);
        var px = new byte[size * size * 4];
        var drawn = new bool[size * size];
        for (int i = 0; i < size * size; i++) { px[4 * i] = 120; px[4 * i + 1] = 30; px[4 * i + 2] = 28; px[4 * i + 3] = 255; }
        var m = Bus21(folder, 2);
        // connected parts, by position
        var keys = new Dictionary<string, int>(); var id = new int[m.Pos.Count];
        for (int i = 0; i < id.Length; i++)
        {
            string k = string.Join(",", m.Pos[i].Select(c => Math.Round(c, 3).ToString("0.000", System.Globalization.CultureInfo.InvariantCulture)));
            int at; if (!keys.TryGetValue(k, out at)) keys[k] = at = keys.Count;
            id[i] = at;
        }
        var parent = Enumerable.Range(0, keys.Count).ToArray();
        Func<int, int> find = a => { while (parent[a] != a) a = parent[a] = parent[parent[a]]; return a; };
        for (int i = 0; i < m.Tris.Count; i += 3)
            for (int k = 1; k < 3; k++) parent[find(id[m.Tris[i + k]])] = find(id[m.Tris[i]]);
        var parts = Enumerable.Range(0, m.Tris.Count / 3).GroupBy(i => find(id[m.Tris[3 * i]])).OrderByDescending(g => g.Count()).ToList();
        int body = parts[0].Key;
        int[] red = { 176, 26, 30 }, cream = { 222, 210, 176 }, glass = { 22, 26, 30 }, deck = { 128, 124, 116 }, pink = { 186, 78, 80 }, dark = { 34, 34, 36 }, inner = { 176, 160, 132 }, metal = { 120, 122, 124 };
        // the texels are shared: the inside first, the outer skin over it
        for (int pass = 0; pass < 2; pass++)
        foreach (var g in parts)
        {
            var ps = g.SelectMany(i => new[] { 0, 1, 2 }.Select(k => m.Pos[m.Tris[3 * i + k]])).ToList();
            double lo = ps.Min(p => p[2]), hi = ps.Max(p => p[2]), y0 = ps.Min(p => p[1]), y1 = ps.Max(p => p[1]), x0 = ps.Min(p => p[0]), x1 = ps.Max(p => p[0]);
            bool wheel = g.Count() == 168 && hi < 1.2, seat = lo > 3.2 && (g.Count() == 124 || g.Count() == 180) || g.Count() == 124,
                rail = lo > 3.4 && !seat || g.Count() == 72 && hi - lo > 0.5, trim = x1 - x0 < 0.06 && lo > 1.5;
            foreach (int i in g)
            {
                var a = Enumerable.Range(0, 3).Select(k => m.Tris[3 * i + k]).ToArray();
                var n = Cross(Sub(D3(m.Pos[a[1]]), D3(m.Pos[a[0]])), Sub(D3(m.Pos[a[2]]), D3(m.Pos[a[0]])));
                n = Scale(n, 1 / Math.Max(1e-9, Len(n)));
                double cx = a.Average(k => m.Pos[k][0]), cy = a.Average(k => m.Pos[k][1]);
                bool skin = Math.Abs(cx) > 1.08 && Math.Abs(n[0]) > 0.5 || cy < -4.55 && n[1] < -0.3 || cy > 4.6 && n[1] > 0.5;
                if (skin != (pass == 1)) continue;
                Func<double[], int[]> colour = p =>
                {
                    double x = p[0], y = p[1], z = p[2];
                    if (wheel) { double r = Math.Sqrt((y - (y0 + y1) / 2) * (y - (y0 + y1) / 2) + (z - (lo + hi) / 2) * (z - (lo + hi) / 2)); return r > 0.33 ? dark : r > 0.12 ? metal : dark; }
                    if (seat) return n[1] < -0.3 ? pink : cream; // quilted red in front, a cream shell behind
                    if (rail) return cream;
                    if (trim) return dark;
                    bool side = Math.Abs(x) > 1.08 && Math.Abs(n[0]) > 0.5, front = y < -4.55 && n[1] < -0.3, back = y > 4.6 && n[1] > 0.5;
                    // panels, doors and hatches are parts of their own: the body's colours outside
                    if (g.Key != body && (hi < 0.7 || lo > 2.8 || !(side || front || back))) return hi < 0.7 ? dark : lo > 2.8 ? cream : metal;
                    if (z < 0.5) return dark;
                    if (side)
                    {
                        if (z > 1.7 && z < 2.62 && y > -4.3 && y < 4.25) return glass;
                        return z > 2.7 && Math.Abs(y - 1.2 - (z - 2.7) * 1.6) < 0.45 || z > 0.5 && z < 0.62 ? cream : red;
                    }
                    if (front) return z > 1.35 && z < 2.55 ? glass : z > 1.15 && z < 1.36 ? cream : red;
                    if (back) return z > 1.75 && z < 2.55 ? glass : red;
                    if (n[2] > 0.6 && z > 2.5) return deck;
                    return z > 2.75 ? inner : metal;
                };
                double[][] c = a.Select(k => new[] { Frac(m.Uv[k][0]) * size, Frac(m.Uv[k][1]) * size }).ToArray();
                double area = (c[1][0] - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (c[1][1] - c[0][1]);
                if (Math.Abs(area) < 1e-6) continue;
                int u0 = (int)Math.Floor(c.Min(q => q[0])) - 1, u1 = (int)Math.Ceiling(c.Max(q => q[0])) + 1, v0 = (int)Math.Floor(c.Min(q => q[1])) - 1, v1 = (int)Math.Ceiling(c.Max(q => q[1])) + 1;
                for (int v = Math.Max(0, v0); v <= Math.Min(size - 1, v1); v++)
                    for (int u = Math.Max(0, u0); u <= Math.Min(size - 1, u1); u++)
                    {
                        double px0 = u + 0.5, py0 = v + 0.5;
                        double w1 = ((px0 - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (py0 - c[0][1])) / area;
                        double w2 = ((c[1][0] - c[0][0]) * (py0 - c[0][1]) - (px0 - c[0][0]) * (c[1][1] - c[0][1])) / area, w0 = 1 - w1 - w2;
                        // the triangle and, where nothing else is, a texel around it
                        double edge = 1.5 / Math.Sqrt(Math.Abs(area));
                        bool inside = w0 >= 0 && w1 >= 0 && w2 >= 0;
                        int o = v * size + u;
                        if (!inside && (drawn[o] || w0 < -edge || w1 < -edge || w2 < -edge)) continue;
                        var p = Enumerable.Range(0, 3).Select(k => w0 * m.Pos[a[0]][k] + w1 * m.Pos[a[1]][k] + w2 * m.Pos[a[2]][k]).ToArray();
                        var col = colour(p);
                        double grain = 0.94 + 0.06 * ((u * 7919 + v * 104729) % 17) / 16.0;
                        for (int k = 0; k < 3; k++) px[4 * o + k] = (byte)(col[k] * grain);
                        if (inside) drawn[o] = true;
                    }
            }
        }
        return MipTexture(name, size, size, px, 0, false);
    }

    static double[] D3(float[] p) { return new double[] { p[0], p[1], p[2] }; }

    /// A plain (unskinned) mesh in its renderer's frame: one sub-mesh, position, normal, uv, tangent.
    static byte[] StaticMeshBytes(string folder, string name, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int> tris, string what, int first = -1)
    {
        // two sub-meshes when `first` tells how many of the indices the first has
        if (verts.Count > 65535)
            throw new InvalidDataException(name + ": too many vertices");
        var min = new double[3]; var max = new double[3];
        for (int a = 0; a < 3; a++) { min[a] = verts.Min(v => v[a]); max[a] = verts.Max(v => v[a]); }
        Func<Writer, Writer> aabb = w => w.Float((float)((min[0] + max[0]) / 2)).Float((float)((min[1] + max[1]) / 2)).Float((float)((min[2] + max[2]) / 2))
            .Float((float)((max[0] - min[0]) / 2)).Float((float)((max[1] - min[1]) / 2)).Float((float)((max[2] - min[2]) / 2));
        // Mesh (4.6), as SkinnedMeshBytes without bind poses, bones or skin
        var m = new Writer().Str(name).Int(first < 0 ? 1 : 2).Int(0).Int(first < 0 ? tris.Count : first).Int(0).Int(0).Int(verts.Count);
        aabb(m);
        if (first >= 0) { m.Int(first * 2).Int(tris.Count - first).Int(0).Int(0).Int(verts.Count); aabb(m); }
        m.Int(0).Int(0).Int(0).Int(0);
        m.Int(0);
        m.Int(0);
        m.UInt(0);
        m.Raw(new byte[] { 0, 0, 1, 1, 1 }).Align();
        m.Int(tris.Count * 2);
        foreach (int t in tris) m.Raw(BitConverter.GetBytes((ushort)t));
        m.Align();
        m.Int(0);
        const int stride = 48;
        m.UInt(1 | 2 | 8 | 32).UInt((uint)verts.Count);
        m.Int(6);
        foreach (var ch in new[] { new byte[] { 0, 0, 0, 3 }, new byte[] { 0, 12, 0, 3 }, new byte[4], new byte[] { 0, 24, 0, 2 }, new byte[4], new byte[] { 0, 32, 0, 4 } }) m.Raw(ch);
        m.Int(4);
        m.UInt(1 | 2 | 8 | 32).UInt(0).Raw(new byte[] { stride, 0, 0, 0 });
        for (int i = 0; i < 3; i++) m.UInt(0).UInt(0).Raw(new byte[4]);
        m.Int(verts.Count * stride);
        for (int i = 0; i < verts.Count; i++)
        {
            var v = verts[i]; var n = normals[i];
            var t = Math.Abs(n[1]) < 0.9 ? Cross(n, new double[] { 0, 1, 0 }) : Cross(n, new double[] { 1, 0, 0 });
            t = Scale(t, 1 / Math.Max(1e-9, Len(t)));
            m.Float((float)v[0]).Float((float)v[1]).Float((float)v[2]).Float((float)n[0]).Float((float)n[1]).Float((float)n[2])
                .Float(uvs[i][0]).Float(uvs[i][1]).Float((float)t[0]).Float((float)t[1]).Float((float)t[2]).Float(1);
        }
        m.Align();
        var tail = MeshTail(SerializedFile.Read(Path.Combine(folder, "sharedassets61.assets")).Objects.Single(o => o.PathId == 16 && o.ClassId == MeshClass).Data);
        m.Raw(tail.Take(tail.Length - 28).ToArray());
        aabb(m);
        m.Int(BitConverter.ToInt32(tail, tail.Length - 4));
        Console.WriteLine("{0}: {1} vertices ({2})", name, verts.Count, what);
        return m.Bytes();
    }
}

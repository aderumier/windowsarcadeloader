// Monster Eye 5D: stand-in walls for the lost wall meshes of Stage 5's buildings (sharedassets119:
// b419's rounded corner, b428, b407c, b416, b420, b426: their window panels and roofs readable,
// the walls behind them lost, so the street and the sky showed through the buildings; docs/
// IMPLEMENTATION.md, Monster Eye 5D, "Stage 5's lost building walls").
//
// `hull:<y0>,<y1>:<u0>,<v0>,<u1>,<v1>:<tile w>,<tile h>:<x,z;x,z;...>` mesh rows (lost-objects.tsv),
// in the renderer's frame: the footprint polygon (its first point a centre the rest are seen
// from: the roof is a fan round it) extruded from y0 to y1, its walls facing out (away from the
// first point), a flat roof; the walls tiled by tile w x tile h metre squares, each square the
// texture's <u0,v0,u1,v1> rectangle (a plain wall patch of the building's own facade atlas), the
// roof one tile per square too. The footprints come from the readable window panels and the
// partial decode's known vertices and bounding boxes (scratch tools).
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// A `hull` mesh row (see the file's comment).
    static byte[] HullMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        if (f.Length != 4) throw new InvalidDataException("hull:" + spec + ": four fields expected");
        Func<string, double[]> nums = s => s.Split(',').Select(v => double.Parse(v, CultureInfo.InvariantCulture)).ToArray();
        var ys = nums(f[0]); var uv = nums(f[1]); var tile = nums(f[2]);
        var poly = f[3].Split(';').Select(nums).ToList();
        if (poly.Count < 4) throw new InvalidDataException("hull:" + spec + ": a centre and three points at least");
        var centre = poly[0];
        var V = new List<double[]>(); var N = new List<double[]>(); var UV = new List<float[]>(); var T = new List<int>();
        Func<double, double, float[]> tuv = (s, t) => new[] { (float)(uv[0] + (uv[2] - uv[0]) * s), (float)(uv[1] + (uv[3] - uv[1]) * t) };
        // one quad, its corners counter-clockwise seen from outside
        Action<double[], double[], double[], double[], double[], float[][]> quad = (a, b, c, d, n, q) =>
        {
            int k = V.Count;
            V.AddRange(new[] { a, b, c, d }); N.AddRange(new[] { n, n, n, n }); UV.AddRange(q);
            // Unity's front faces are clockwise seen from outside
            T.AddRange(new[] { k, k + 2, k + 1, k, k + 3, k + 2 });
        };
        for (int i = 1; i < poly.Count; i++)
        {
            var p0 = poly[i]; var p1 = poly[i == poly.Count - 1 ? 1 : i + 1];
            double dx = p1[0] - p0[0], dz = p1[1] - p0[1], len = Math.Sqrt(dx * dx + dz * dz);
            if (len < 1e-6) continue;
            var n = new[] { dz / len, 0, -dx / len };
            // outward: away from the centre point
            double mx = (p0[0] + p1[0]) / 2 - centre[0], mz = (p0[1] + p1[1]) / 2 - centre[1];
            bool flip = n[0] * mx + n[2] * mz < 0;
            if (flip) n = new[] { -n[0], 0, -n[2] };
            int cols = Math.Max(1, (int)Math.Ceiling(len / tile[0] - 0.25)), rows = Math.Max(1, (int)Math.Ceiling((ys[1] - ys[0]) / tile[1] - 0.25));
            for (int c = 0; c < cols; c++)
                for (int r = 0; r < rows; r++)
                {
                    double s0 = (double)c / cols, s1 = (double)(c + 1) / cols;
                    double y0 = ys[0] + (ys[1] - ys[0]) * r / rows, y1 = ys[0] + (ys[1] - ys[0]) * (r + 1) / rows;
                    var a = new[] { p0[0] + dx * s0, y0, p0[1] + dz * s0 }; var b = new[] { p0[0] + dx * s1, y0, p0[1] + dz * s1 };
                    var cc = new[] { b[0], y1, b[2] }; var d = new[] { a[0], y1, a[2] };
                    var q = new[] { tuv(0, 0), tuv(1, 0), tuv(1, 1), tuv(0, 1) };
                    if (flip) quad(b, a, d, cc, n, new[] { q[0], q[1], q[2], q[3] });
                    else quad(a, b, cc, d, n, q);
                }
        }
        // the roof: a fan round the centre point, facing up
        var up = new double[] { 0, 1, 0 };
        int ctr = V.Count;
        V.Add(new[] { centre[0], ys[1], centre[1] }); N.Add(up); UV.Add(tuv(0.5, 0.5));
        for (int i = 1; i < poly.Count; i++)
        {
            var p0 = poly[i]; var p1 = poly[i == poly.Count - 1 ? 1 : i + 1];
            int k = V.Count;
            V.Add(new[] { p0[0], ys[1], p0[1] }); V.Add(new[] { p1[0], ys[1], p1[1] }); N.Add(up); N.Add(up);
            UV.Add(tuv(Frac(p0[0] / tile[0]), Frac(p0[1] / tile[0]))); UV.Add(tuv(Frac(p1[0] / tile[0]), Frac(p1[1] / tile[0])));
            // clockwise seen from above
            double cross = (p0[0] - centre[0]) * (p1[1] - centre[1]) - (p0[1] - centre[1]) * (p1[0] - centre[0]);
            if (cross < 0) T.AddRange(new[] { ctr, k, k + 1 }); else T.AddRange(new[] { ctr, k + 1, k });
        }
        return StaticMeshBytes(folder, name, V, N, UV, T, "building walls, " + (poly.Count - 1) + " sides, " + ys[0] + "-" + ys[1] + " m");
    }

    static double Frac(double v) { return v - Math.Floor(v); }

    /// A `moved` row, `<file>:<path id>:<dx>,<dy>,<dz>[:x90]`: a readable plain mesh (one
    /// sub-mesh) translated (turned a quarter about x first with x90: the car park's flat wall
    /// pieces D, E, H are modelled thin along z, the readable sibling A along y), for a lost mesh whose namesake was modelled in another frame (Scene01's b414:
    /// its readable window panels b414_0 stand 503.6 m along x in its own frame, sharedassets55's
    /// panels and walls at the origin).
    static byte[] MovedMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        var src = ReadPlainMesh(SerializedFile.Read(Path.Combine(folder, f[0])).Objects.Single(o => o.PathId == long.Parse(f[1]) && o.ClassId == MeshClass).Data, f[0] + ":" + f[1]);
        var d = Floats(f[2]);
        bool turn = f.Length > 3 && f[3] == "x90";
        if (f.Length > (turn ? 4 : 3))
            throw new InvalidDataException(name + ": " + spec);
        Func<float[], double[]> axes = p => turn ? new double[] { p[0], -p[2], p[1] } : new double[] { p[0], p[1], p[2] };
        var verts = src.Pos.Select(axes).Select(p => new[] { p[0] + d[0], p[1] + d[1], p[2] + d[2] }).ToList();
        var normals = src.Normal.Select(axes).ToList();
        var uvs = src.Uv.Select(u => u ?? new float[2]).ToList();
        return StaticMeshBytes(folder, name, verts, normals, uvs, src.Tris, name + " (" + f[0] + ":" + f[1] + " moved)");
    }
}

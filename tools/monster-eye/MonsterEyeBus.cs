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

    /// A plain (unskinned) mesh in its renderer's frame: one sub-mesh, position, normal, uv, tangent.
    static byte[] StaticMeshBytes(string folder, string name, List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int> tris, string what)
    {
        if (verts.Count > 65535)
            throw new InvalidDataException(name + ": too many vertices");
        var min = new double[3]; var max = new double[3];
        for (int a = 0; a < 3; a++) { min[a] = verts.Min(v => v[a]); max[a] = verts.Max(v => v[a]); }
        Func<Writer, Writer> aabb = w => w.Float((float)((min[0] + max[0]) / 2)).Float((float)((min[1] + max[1]) / 2)).Float((float)((min[2] + max[2]) / 2))
            .Float((float)((max[0] - min[0]) / 2)).Float((float)((max[1] - min[1]) / 2)).Float((float)((max[2] - min[2]) / 2));
        // Mesh (4.6), as SkinnedMeshBytes without bind poses, bones or skin
        var m = new Writer().Str(name).Int(1).Int(0).Int(tris.Count * 2).Int(0).Int(0).Int(verts.Count);
        aabb(m);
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

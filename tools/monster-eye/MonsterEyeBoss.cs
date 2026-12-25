// Monster Eye 5D: the scorpion boss's lost model (Stage 1-1 Cuts 21-34, sharedassets16 57 and the
// parts that fall off, 60 and 61), made from the street's medium scorpion (sharedassets3:54, the
// same creature, readable) on the boss's own skeleton (docs/IMPLEMENTATION.md, Monster Eye 5D).
//
// `boss:<scene>:<renderer's object>` mesh rows (lost-objects.tsv). Both rigs name their bones the
// same way and their axes lie alike: a vertex goes from its bones there to the same bones here,
// `Size` times larger, along the bone as much as the bone itself is longer. Sub-meshes, the
// renderer's materials: head, pincers, legs, crystals, body (all on the medium scorpion's UVs),
// the crystals (hexagonal spikes on the back, the arms, the claws, the tail) generated.
// `Tail`/`LArm1`: only the triangles of the renderer's own bones (legs, crystals, body; pincer).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// The medium scorpion's bones, in its mesh's order, by the boss's names (without the prefix).
    static readonly string[] MediumBones = ("Hub001 Tail1 Tail2 Tail3 Tail4 Tail5 Tail6 Tail7 Tail8 Tail9 Tail10 RRearLeg1 LRearLeg1 Head Spine Fang_Left Fang_Right "
        + "Pinscer_Right_02 Pinscer_Right_01 Pinscer_Left_01 Pinscer_Left_02 LRearLeg3 LRearLeg2 LRearLegAnkle LFrontLeg3 LFrontLegAnkle LRearMidLegAnkle LFrontMidLeg3 "
        + "LFrontMidLegAnkle LFrontMidLeg2 LRearMidLeg2 LFrontLeg2 LFrontMidLeg1 LRearMidLeg3 LRearMidLeg1 LFrontLeg1 LArm2 LArmPalm LArm1 LArmCollarbone RRearLeg3 "
        + "RRearLeg2 RRearLegAnkle RFrontLeg3 RFrontLegAnkle RRearMidLegAnkle RFrontMidLeg3 RFrontMidLegAnkle RFrontMidLeg2 RRearMidLeg2 RFrontLeg2 RFrontMidLeg1 "
        + "RRearMidLeg3 RRearMidLeg1 RFrontLeg1 RArm2 RArmPalm RArm1 RArmCollarbone LPalmBone001 LPalmBone002 RPalmBone001 RPalmBone002 YuckyThing_Right3 "
        + "YuckyThing_Right2 YuckyThing_Right4 YuckyThing_Left3 YuckyThing_Left2 YuckyThing_Left4").Split(' ');

    /// The bone each one points at (its length is the distance between the two).
    static string NextBone(string n)
    {
        if (n.StartsWith("Tail")) return n == "Tail10" ? null : "Tail" + (int.Parse(n.Substring(4)) + 1);
        if (n == "Hub001") return "Tail1";
        if (n == "Spine") return "Head";
        if (n.EndsWith("ArmCollarbone")) return n.Substring(0, 4) + "1";
        if (n.EndsWith("Arm1")) return n.Substring(0, 4) + "2";
        if (n.EndsWith("Arm2")) return n.Substring(0, 4) + "Palm";
        if (n.EndsWith("_01")) return n.Substring(0, n.Length - 1) + "2";
        if (n.EndsWith("Leg3")) return n.Substring(0, n.Length - 1) + "Ankle";
        if (n.EndsWith("Leg1") || n.EndsWith("Leg2")) return n.Substring(0, n.Length - 1) + (n[n.Length - 1] == '1' ? "2" : "3");
        return null;
    }

    static byte[] BossMesh(string folder, string scene, string objectName, long meshId, string name)
    {
        const double Size = 7.2;
        const string prefix = "ScorpionBoss";
        var rig = Rig.Read(folder, scene, objectName, meshId);
        var worlds = rig.Bones.Select(rig.World).ToList();
        var bones = rig.Names.Select(n => n.StartsWith(prefix) ? n.Substring(prefix.Length) : n).ToList();
        bool whole = bones.Count == 71, hand = bones.Contains("LArmPalm") && !whole;

        var d = SerializedFile.Read(Path.Combine(folder, "sharedassets3.assets")).Objects.Single(o => o.PathId == 54 && o.ClassId == MeshClass).Data;
        var src = ReadPlainMesh(d, "sharedassets3:54");
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        p += 4 + BitConverter.ToInt32(d, p) * 44 + 16;
        int poses = BitConverter.ToInt32(d, p); p += 4;
        if (poses != MediumBones.Length) throw new InvalidDataException("sharedassets3:54: " + poses + " bones");
        var bind = new List<double[]>();
        for (int b = 0; b < poses; b++, p += 64) { int at = p; bind.Add(Enumerable.Range(0, 16).Select(i => (double)BitConverter.ToSingle(d, at + 4 * i)).ToArray()); }
        p += 4 + BitConverter.ToInt32(d, p) * 4 + 4 + 8;
        p += 4 + (BitConverter.ToInt32(d, p) + 3) / 4 * 4;
        int skins = BitConverter.ToInt32(d, p); p += 4;
        if (skins != src.Pos.Count) throw new InvalidDataException("sharedassets3:54: " + skins + " skins");

        // each medium bone's matrix: its bind pose, the size, the boss's bone
        var rest = bind.Select(Inverse).ToList();
        Func<double[], double[]> origin = m => new[] { m[3], m[7], m[11] };
        var to = new int[poses]; var move = new double[poses][];
        double ground = whole ? rig.Position(rig.Find(prefix))[1] : 0;
        for (int b = 0; b < poses; b++)
        {
            to[b] = bones.IndexOf(MediumBones[b]);
            if (to[b] < 0) { if (whole) throw new InvalidDataException(objectName + ": no bone " + MediumBones[b]); continue; }
            string next = NextBone(MediumBones[b]);
            int nm = next == null ? -1 : Array.IndexOf(MediumBones, next), nb = next == null ? -1 : bones.IndexOf(next);
            double along = Size;
            if (nm >= 0 && nb >= 0) along = Len(Sub(origin(worlds[nb]), origin(worlds[to[b]]))) / Len(Sub(origin(rest[nm]), origin(rest[b])));
            else if (whole && MediumBones[b].EndsWith("Ankle")) along = (origin(worlds[to[b]])[1] - ground) / rest[b][11];
            move[b] = Mul(worlds[to[b]], Mul(new double[] { along, 0, 0, 0, 0, Size, 0, 0, 0, 0, Size, 0, 0, 0, 0, 1 }, bind[b]));
        }

        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>();
        var skinIndex = new List<int[]>(); var skinWeight = new List<float[]>();
        var place = new int[skins]; var main = new int[skins];
        for (int v = 0; v < skins; v++)
        {
            var w = Enumerable.Range(0, 4).Select(k => BitConverter.ToSingle(d, p + v * 32 + 4 * k)).ToArray();
            var idx = Enumerable.Range(0, 4).Select(k => BitConverter.ToInt32(d, p + v * 32 + 16 + 4 * k)).ToArray();
            main[v] = idx[Array.IndexOf(w, w.Max())];
            place[v] = -1;
            var keep = Enumerable.Range(0, 4).Where(k => w[k] > 0 && move[idx[k]] != null).ToArray();
            if (keep.Length == 0 || move[main[v]] == null) continue;
            double sum = keep.Sum(k => w[k]);
            var at = D3(src.Pos[v]); var n0 = D3(src.Normal[v]);
            var pos = new double[3]; var n = new double[3];
            foreach (int k in keep)
            {
                pos = Add(pos, Scale(Point(move[idx[k]], at), w[k] / sum));
                n = Add(n, Scale(Dir(move[idx[k]], n0), w[k] / sum));
            }
            place[v] = verts.Count;
            verts.Add(pos); normals.Add(Scale(n, 1 / Math.Max(1e-9, Len(n)))); uvs.Add(src.Uv[v]);
            skinIndex.Add(Enumerable.Range(0, 4).Select(k => k < keep.Length ? to[idx[keep[k]]] : 0).ToArray());
            skinWeight.Add(Enumerable.Range(0, 4).Select(k => k < keep.Length ? (float)(w[keep[k]] / sum) : 0f).ToArray());
        }
        // the renderer's sub-meshes: head 0, pincers 1, legs 2, crystals 3, body 4 (tail: 2, 3, 4; claw: 1)
        var parts = Enumerable.Range(0, 5).Select(i => new List<int>()).ToArray();
        for (int i = 0; i < src.Tris.Count; i += 3)
        {
            int a = src.Tris[i], b = src.Tris[i + 1], c = src.Tris[i + 2];
            if (place[a] < 0 || place[b] < 0 || place[c] < 0) continue;
            string n = MediumBones[main[a]];
            int part = n.StartsWith("Head") || n.StartsWith("Fang") || n.StartsWith("Pinscer") || n.StartsWith("Yucky") ? 0
                : n.Contains("Arm") || n.Contains("Palm") ? 1 : n.Contains("Leg") ? 2 : 4;
            parts[part].AddRange(new[] { place[a], place[b], place[c] });
        }
        // crystals: clusters on the surface over a bone's place, out of it
        var rng = new Random(3);
        var clusters = whole ? new[] { "Spine:0:-0.6:6:1.5", "Hub001:0.9:-1.6:3:0.9", "Hub001:-0.9:-1.6:3:0.9", "Hub001:0:-3.6:4:1.1", "Tail2:0:0:3:1.0", "Tail4:0:0:3:0.9", "Tail7:0:0:4:1.0",
                "LArm1:-1.4:0.6:4:1.0", "RArm1:1.4:0.6:4:1.0", "LArmPalm:0:0.8:5:1.3", "RArmPalm:0:0.8:5:1.3" }
            : hand ? new[] { "LArmPalm:0:0.8:5:1.3" } : new[] { "Tail7:0:0:4:1.0" };
        int bodyVerts = verts.Count;
        foreach (string spec in clusters)
        {
            var c = spec.Split(':'); int bone = bones.IndexOf(c[0]);
            double size = F(c[4]);
            var centre = Add(origin(worlds[bone]), new double[] { F(c[1]), 0, F(c[2]) });
            for (int k = 0; k < int.Parse(c[3]); k++)
            {
                double ang = k * 2.4, off = k == 0 ? 0 : 0.45 * size;
                double cx = centre[0] + off * Math.Cos(ang), cz = centre[2] + off * Math.Sin(ang);
                int best = -1;
                for (int v = 0; v < bodyVerts; v++)
                {
                    if (skinIndex[v][0] != bone && !(skinIndex[v][1] == bone && skinWeight[v][1] > 0.2)) continue;
                    double h = Math.Sqrt((verts[v][0] - cx) * (verts[v][0] - cx) + (verts[v][2] - cz) * (verts[v][2] - cz));
                    if (best < 0 || verts[v][1] - 2.5 * h > verts[best][1] - 2.5 * Math.Sqrt((verts[best][0] - cx) * (verts[best][0] - cx) + (verts[best][2] - cz) * (verts[best][2] - cz))) best = v;
                }
                if (best < 0) continue;
                var dir = Add(Add(normals[best], new double[] { 0, 0.8, 0 }), new[] { 0.5 * Math.Cos(ang) * (k == 0 ? 0 : 1), 0, 0.5 * Math.Sin(ang) * (k == 0 ? 0 : 1) });
                dir = Scale(dir, 1 / Len(dir));
                double len = size * (k == 0 ? 1.25 : 0.6 + 0.5 * rng.NextDouble()), rad = 0.16 * size;
                var foot = Sub(verts[best], Scale(dir, 0.25));
                var u = Cross(dir, Math.Abs(dir[1]) < 0.9 ? new double[] { 0, 1, 0 } : new double[] { 1, 0, 0 }); u = Scale(u, 1 / Len(u)); var w2 = Cross(dir, u);
                // a hexagonal prism, wider half way, to a point; flat facets
                var ring = new Func<double, double, int, double[]>((t, r, i) => Add(foot, Add(Scale(dir, t * len + 0.25 * t), Add(Scale(u, r * Math.Cos(i * Math.PI / 3)), Scale(w2, r * Math.Sin(i * Math.PI / 3))))));
                Action<double[], double[], double[], double[]> face = (q0, q1, q2, outward) =>
                {
                    var fn = Cross(Sub(q1, q0), Sub(q2, q0)); fn = Scale(fn, 1 / Math.Max(1e-9, Len(fn)));
                    if (Dot(fn, outward) < 0) { var s = q1; q1 = q2; q2 = s; fn = Scale(fn, -1); }
                    foreach (var q in new[] { q0, q1, q2 })
                    {
                        parts[3].Add(verts.Count); verts.Add(q); normals.Add(fn); uvs.Add(new[] { 0.5f, 0.5f });
                        skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                    }
                };
                for (int i = 0; i < 6; i++)
                {
                    var outward = Add(Scale(u, Math.Cos((i + 0.5) * Math.PI / 3)), Scale(w2, Math.Sin((i + 0.5) * Math.PI / 3)));
                    var a0 = ring(0, rad * 0.8, i); var a1 = ring(0, rad * 0.8, i + 1); var b0 = ring(0.65, rad, i); var b1 = ring(0.65, rad, i + 1); var tip = ring(1.0, 0, 0);
                    face(a0, b0, a1, outward); face(a1, b0, b1, outward); face(b0, tip, b1, outward);
                }
            }
        }
        var order = whole ? new[] { 0, 1, 2, 3, 4 } : hand ? new[] { 1 } : new[] { 2, 3, 4 };
        if (hand) parts[1].AddRange(parts[3]);
        var tris = new List<int>(); var counts = new List<int>();
        foreach (int o in order)
        {
            if (parts[o].Count == 0) parts[o].AddRange(new[] { 0, 0, 0 });
            tris.AddRange(parts[o]); counts.Add(parts[o].Count);
        }
        return SkinnedMeshBytes(folder, name, rig.Bones, worlds, rig.World(rig.Renderer), verts, normals, uvs, skinIndex, skinWeight, tris,
            "the boss, " + objectName + " " + scene, verts.Max(v => v[1]) - verts.Min(v => v[1]), counts.Count, counts);
    }
}

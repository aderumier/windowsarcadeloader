// Monster Eye 5D: Ocean Park's opening (Stage 1-2, level30): the visitors, the gun case and the
// Doctor's hologram, all lost with sharedassets2 (docs/IMPLEMENTATION.md, Monster Eye 5D, "Stage
// 1-2's opening"). Their skeletons, clips and places are in the readable levels: only the meshes,
// materials and textures are made here (lost-objects.tsv rows).
//
// - `crowd:<file>:<id>:<source bone of each bone>[~<stretch>],...` (mesh): one of the two readable
//   visitors (sharedassets31:32 Npc_m08, 27 Npc_f06) on a lost one's bones, all the same biped in
//   another order (-1 a bone the source lacks: the fingers). `stretch`: the lost visitor's limb
//   over the source's, along the bone (a biped bone's own x), in its bind pose: the skin follows
//   the longer or shorter leg without the rest pose of either.
// - `guncase` (mesh): Bruce's flat case, two half shells hinged on the bones' z axis, each in its
//   own bone's frame (x -0.46..0 away from the hinge, y down to its bottom, opening at y = 0).
// - `stall:<scorpion|tail>:<file>:<id>*<scale>`, `stall:stick:<length>,<radius>` (mesh): Stage
//   1-1's opening, the barbecue's skewers and the great scorpion's tail (StallMesh).
// - `copy:... || <start> copy:...` (lost-clips.tsv): clips one after another (SequenceClip).
// - `holo:<screen|frame|beams>:<width>,<height>` (mesh): the projection's planes (x, z).
// - `outfit:<file>:<id>:<x0>,<y0>,<x1>,<y1>=<RRGGBB>[/<RRGGBB>/<period>];...` (texture): a readable
//   visitor's atlas (places in texels of its 1024 square, from the top left) with parts dyed, the
//   cloth's own folds kept; a second colour: stripes across, `period` texels each pair.
//   `=*<RRGGBB>` instead brightens or tints a part (its colours times RRGGBB / 40: a paler skin,
//   eyes and brows kept), `=^<RRGGBB>` dyes only its dark texels (hair).
// - `movie:<file under data/>:<seconds>:<x>,<y>,<w>,<h>:<size>` (texture): a piece of a frame of one
//   of the game's own movies (1920 x 1080), blue and white as a hologram.
// - `gait:<file>:<id>~<from>,<to>[,<speed>][|back]` (lost-clips.tsv): a visitor's walk, run or stand
//   (GaitClip).
// - `holoframe`, `holobeams` (texture): the glowing border and the rays.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// A `crowd` mesh row (see the file's comment).
    static byte[] CrowdMesh(string folder, string spec, string name)
    {
        int cut = spec.LastIndexOf(':');
        var bones = spec.Substring(cut + 1).Split(',').Select(b => b.Split('~')).ToArray();
        var d = RebonedMesh(folder, spec.Substring(0, cut) + "*1:" + string.Join(",", bones.Select(b => b[0])), name);
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        p += 4 + BitConverter.ToInt32(d, p) * 44 + 16;
        if (BitConverter.ToInt32(d, p) != bones.Length) throw new InvalidDataException(spec + ": bind poses");
        p += 4;
        for (int b = 0; b < bones.Length; b++, p += 64)
        {
            if (bones[b].Length < 2) continue;
            float s = float.Parse(bones[b][1], CultureInfo.InvariantCulture);
            // the bone's x row of mesh -> bone: the first of each column when the bottom row (0 0 0
            // 1) is the last of each, else the first four
            bool columns = BitConverter.ToSingle(d, p + 12) == 0 && BitConverter.ToSingle(d, p + 28) == 0 && BitConverter.ToSingle(d, p + 44) == 0;
            for (int i = 0; i < 4; i++)
            {
                int at = p + 4 * (columns ? 4 * i : i);
                Array.Copy(BitConverter.GetBytes(BitConverter.ToSingle(d, at) * s), 0, d, at, 4);
            }
        }
        return d;
    }

    /// The gun case (`guncase`); its texture is `uv:` strips: leather u < 0.4, lining 0.4-0.7,
    /// brass 0.7-1.
    static byte[] GunCaseMesh(string folder, string name)
    {
        const float leather = 0.2f, lining = 0.55f, brass = 0.85f;
        const double width = 0.46, half = 0.36, depth = 0.09, wall = 0.018;
        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>();
        var index = new List<int[]>(); var weight = new List<float[]>(); var tris = new List<int>();
        var x = new double[] { 1, 0, 0 }; var y = new double[] { 0, 1, 0 };
        for (int bone = 0; bone < 2; bone++)
        {
            var h = new HeliParts();
            // the open faces look to -y: the bottom shell, its four walls, the lining, the latches
            // (the lid's own frame is the closed one's turned over, so its opening is to -y too)
            Action<double, double, double, double, double, double, float> box = (x0, x1, y0, y1, z0, z1, u) =>
                h.Box(new[] { (x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2 }, x, y, new[] { (x1 - x0) / 2, (y1 - y0) / 2, (z1 - z0) / 2 }, u);
            box(-width, 0, depth - wall, depth, -half, half, leather);
            box(-width, -width + wall, 0, depth, -half, half, leather);
            box(-wall, 0, 0, depth, -half, half, leather);
            box(-width, 0, 0, depth, -half, -half + wall, leather);
            box(-width, 0, 0, depth, half - wall, half, leather);
            box(-width + wall, -wall, depth - wall - 0.012, depth - wall - 0.001, -half + wall, half - wall, lining);
            foreach (double z in new[] { -0.22, 0.22 })
                box(-width - 0.006, -width, 0.005, 0.045, z - 0.03, z + 0.03, brass);
            if (bone == 0)
            {
                // the handle, on the base's front
                box(-width - 0.035, -width - 0.02, 0.01, 0.03, -0.08, 0.08, lining);
                foreach (double z in new[] { -0.08, 0.08 }) box(-width - 0.035, -width, 0.01, 0.03, z - 0.008, z + 0.008, lining);
            }
            int first = verts.Count;
            verts.AddRange(h.V); normals.AddRange(h.N); uvs.AddRange(h.UV);
            tris.AddRange(h.T.Select(t => t + first));
            for (int i = 0; i < h.V.Count; i++) { index.Add(new[] { bone, 0, 0, 0 }); weight.Add(new[] { 1f, 0f, 0f, 0f }); }
        }
        var one = new double[] { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 };
        return SkinnedMeshBytes(folder, name, new List<long> { 0, 0 }, new List<double[]> { one, one }, one, verts, normals, uvs, index, weight, tris, "Bruce's gun case", depth);
    }

    /// A `holo` mesh row: `screen`, `frame` a flat width x height sheet about its origin; `beams` the
    /// rays from the origin to a line `width` wide `height` away along z, three sheets crossed a
    /// little so they show from the side too.
    static byte[] HoloMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        var size = f[1].Split(',').Select(v => double.Parse(v, CultureInfo.InvariantCulture)).ToArray();
        var v_ = new List<double[]>(); var n = new List<double[]>(); var uv = new List<float[]>(); var t = new List<int>();
        Action<double[], double[], double[], double[]> quad = (a, b, c, e) =>
        {
            int k = v_.Count;
            v_.AddRange(new[] { a, b, c, e });
            for (int i = 0; i < 4; i++) n.Add(new double[] { 0, -1, 0 });
            uv.AddRange(new[] { new[] { 0f, 0f }, new[] { 1f, 0f }, new[] { 1f, 1f }, new[] { 0f, 1f } });
            // both faces: the materials cull nothing, but a readable shader might
            t.AddRange(new[] { k, k + 1, k + 2, k, k + 2, k + 3, k, k + 2, k + 1, k, k + 3, k + 2 });
        };
        double w = size[0] / 2, h = size[1] / 2;
        if (f[0] == "beams")
            foreach (double y in new[] { -0.04, 0, 0.04 })
                quad(new[] { -0.02 * size[0], 0.0, 0 }, new[] { 0.02 * size[0], 0.0, 0 }, new[] { w, y, size[1] }, new[] { -w, y, size[1] });
        else
            quad(new[] { -w, 0.0, -h }, new[] { w, 0.0, -h }, new[] { w, 0.0, h }, new[] { -w, 0.0, h });
        return StaticMeshBytes(folder, name, v_, n, uv, t, "hologram " + f[0]);
    }

    /// A `stall` mesh row (Stage 1-1's opening), from the readable medium scorpion (its unposed body: flat on its legs, long along y, its back to +z):
    /// `scorpion:<file>:<path id>*<scale>`: the whole, centred, on the barbecue's skewers;
    /// `tail:<file>:<path id>*<scale>`: its tail alone, the big one's that stabs at Bruce;
    /// `stick:<length>,<radius>`: a skewer, from the origin along -z.
    static byte[] StallMesh(string folder, string spec, string name)
    {
        int colon = spec.IndexOf(':');
        string kind = spec.Substring(0, colon);
        if (kind == "stick")
        {
            var size = Floats(spec.Substring(colon + 1));
            var h = new HeliParts();
            h.Box(new[] { 0, 0, -size[0] / 2.0 }, new double[] { 1, 0, 0 }, new double[] { 0, 1, 0 }, new double[] { size[1], size[1], size[0] / 2.0 }, 0.5f);
            return StaticMeshBytes(folder, name, h.V, h.N, h.UV, h.T, "a skewer");
        }
        float scale;
        var src = ReadPlainMesh(ReadableObject(folder, spec.Substring(colon + 1), MeshClass, out scale), spec);
        var keep = new int[src.Pos.Count];
        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>(); var tris = new List<int>();
        for (int i = 0; i < src.Pos.Count; i++)
        {
            var p = src.Pos[i].Select(v => (double)v * scale).ToArray();
            // the tail: above the back, narrower than the legs
            if (kind == "tail" && !(p[2] > 0.9 && Math.Abs(p[0]) < 0.25)) { keep[i] = -1; continue; }
            keep[i] = verts.Count;
            if (kind == "scorpion") { p[1] -= 0.2 * scale; p[2] -= 0.4 * scale; }
            verts.Add(p); normals.Add(src.Normal[i].Select(v => (double)v).ToArray()); uvs.Add(src.Uv[i] ?? new float[2]);
        }
        for (int t = 0; t < src.Tris.Count; t += 3)
            if (Enumerable.Range(t, 3).All(k => keep[src.Tris[k]] >= 0))
                tris.AddRange(Enumerable.Range(t, 3).Select(k => keep[src.Tris[k]]));
        return StaticMeshBytes(folder, name, verts, normals, uvs, tris, "the barbecue's " + kind);
    }

    /// Copied clips of one rig one after another (`copy:... || <start> copy:... || ...`, starts in
    /// seconds): each is held after its end until the next one starts, there without a move
    /// between (a hero running past, out of sight, then back with another gesture).
    static byte[] SequenceClip(string folder, string spec, string name)
    {
        var parts = spec.Split(new[] { " || " }, StringSplitOptions.None).Select((p, i) =>
        {
            int space = i == 0 ? -1 : p.IndexOf(' ');
            var d = ScaledClip(folder, p.Substring(space + 1).Substring(5), name, "");
            int head = 4 + (System.Text.Encoding.UTF8.GetByteCount(name) + 3) / 4 * 4;
            return new { Start = i == 0 ? 0f : F(p.Substring(0, space)), Data = d.Skip(head).ToArray() };
        }).ToList();
        List<byte[]> rots, poss; int rest;
        ClipCurves(parts[0].Data, out rots, out poss, out rest);
        for (int i = 1; i < parts.Count; i++)
        {
            List<byte[]> r2, p2; int rest2;
            ClipCurves(parts[i].Data, out r2, out p2, out rest2);
            float start = parts[i].Start;
            Func<List<byte[]>, List<byte[]>, int, List<byte[]>> join = (a, b, floats) => a.Select(e =>
            {
                string path = CurvePath(e, floats);
                var next = b.FirstOrDefault(x => CurvePath(x, floats) == path);
                if (next == null) return e;
                int n = BitConverter.ToInt32(e, 0), m = BitConverter.ToInt32(next, 0), size = floats * 4;
                int values = (floats - 1) / 3;
                var keys = Enumerable.Range(0, n).Select(k => e.Skip(4 + k * size).Take(size).ToArray()).Where(k => BitConverter.ToSingle(k, 0) < start - 0.002f).ToList();
                // the last pose held: flat slopes, and again just before the next clip
                var hold = (byte[])keys[keys.Count - 1].Clone();
                Array.Clear(hold, 4 + values * 4, size - 4 - values * 4);
                Array.Clear(keys[keys.Count - 1], 4 + 2 * values * 4, values * 4);
                Array.Copy(BitConverter.GetBytes(start - 0.001f), 0, hold, 0, 4);
                keys.Add(hold);
                for (int k = 0; k < m; k++)
                {
                    var key = next.Skip(4 + k * size).Take(size).ToArray();
                    Array.Copy(BitConverter.GetBytes(BitConverter.ToSingle(key, 0) + start), 0, key, 0, 4);
                    if (k == 0) Array.Clear(key, 4 + values * 4, values * 4);
                    keys.Add(key);
                }
                return new Writer().Int(keys.Count).Raw(keys.SelectMany(k => k).ToArray()).Raw(e.Skip(4 + n * size).ToArray()).Bytes();
            }).ToList();
            rots = join(rots, r2, 13);
            poss = join(poss, p2, 10);
        }
        return new Writer().Str(name).Raw(JoinClip(parts[0].Data, rots, poss, rest)).Bytes();
    }

    /// An `outfit` texture row (see the file's comment).
    static byte[] OutfitTexture(string folder, string spec, string name)
    {
        var f = spec.Split(new[] { ':' }, 3);
        int w, h;
        var px = DecodeTexture(folder, f[0], long.Parse(f[1]), out w, out h);
        foreach (string part in f[2].Split(';'))
        {
            var kv = part.Split('=');
            var r = kv[0].Split(',').Select(int.Parse).ToArray();
            char how = kv[1][0];
            var dye = kv[1].TrimStart('*', '^').Split('/');
            var first = Rgb(dye[0]); var second = dye.Length > 1 ? Rgb(dye[1]) : first;
            int period = dye.Length > 2 ? int.Parse(dye[2]) : 1024;
            int x0 = r[0] * w / 1024, x1 = r[2] * w / 1024, y0 = r[1] * h / 1024, y1 = r[3] * h / 1024;
            Func<int, int, int> at = (x, y) => ((h - 1 - y) * w + x) * 4;
            Func<int, double> lum = o => 0.3 * px[o] + 0.59 * px[o + 1] + 0.11 * px[o + 2];
            double mean = 0;
            for (int y = y0; y < y1; y++) for (int x = x0; x < x1; x++) mean += lum(at(x, y));
            mean = Math.Max(1, mean / Math.Max(1, (x1 - x0) * (y1 - y0)));
            for (int y = y0; y < y1; y++)
                for (int x = x0; x < x1; x++)
                {
                    int o = at(x, y);
                    if (how == '*')
                    {
                        for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Min(255, px[o + k] * first[k] / 64);
                        continue;
                    }
                    if (how == '^')
                    {
                        if (lum(o) < 60)
                            for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Min(255, first[k] * (0.55 + lum(o) / 60 * 0.6));
                        continue;
                    }
                    // the cloth's folds: its light and dark about the mean, softened
                    double m = Math.Max(0.55, Math.Min(1.3, 1 + 0.7 * (lum(o) / mean - 1)));
                    var c = (y * 1024 / h) % period * 2 < period ? first : second;
                    for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Max(0, Math.Min(255, Math.Round(c[k] * m)));
                }
        }
        return MipTexture(name, w, h, px, 0, false);
    }

    /// A `movie` texture row (see the file's comment); plain blue without the movie or ffmpeg.
    static byte[] MovieTexture(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        string movie = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(folder)), "data", f[0]);
        var r = f[2].Split(',').Select(int.Parse).ToArray();
        int size = int.Parse(f[3]), w = 0, h = 0;
        var img = File.Exists(movie) ? VideoFrame(movie, double.Parse(f[1], CultureInfo.InvariantCulture), out w, out h) : null;
        if (img == null) Console.WriteLine("{0}: no {1}, a plain blue", name, movie);
        var px = new byte[size * size * 4];
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double l = 0.4;
                if (img != null)
                {
                    double sx = r[0] + (x + 0.5) * r[2] / size, sy = r[1] + (size - y - 0.5) * r[3] / size;
                    int ix = Math.Min(w - 2, (int)sx), iy = Math.Min(h - 2, (int)sy); double fx = sx - ix, fy = sy - iy;
                    Func<int, int, double> g = (a, b) => { int o = (b * w + a) * 3; return (0.3 * img[o] + 0.59 * img[o + 1] + 0.11 * img[o + 2]) / 255; };
                    l = (g(ix, iy) * (1 - fx) + g(ix + 1, iy) * fx) * (1 - fy) + (g(ix, iy + 1) * (1 - fx) + g(ix + 1, iy + 1) * fx) * fy;
                }
                // hard contrast, dark blue to white, as on the cabinet
                l = Math.Max(0, Math.Min(1, (l - 0.08) / 0.3));
                double line = (y * 180 / size) % 2 == 0 ? 1 : 0.9;
                int q = (y * size + x) * 4;
                px[q] = (byte)(255 * line * l * l); px[q + 1] = (byte)(255 * line * (0.16 + 0.84 * l)); px[q + 2] = (byte)(255 * line * (0.62 + 0.38 * l));
                px[q + 3] = 235;
            }
        return MipTexture(name, size, size, px, 1, false);
    }

    /// `holoframe`: a glowing cyan border, clear inside; `holobeams`: white-blue rays fanning out
    /// from the bottom, fading toward the top.
    static byte[] HoloTexture(string kind, string name)
    {
        const int size = 256;
        var px = new byte[size * size * 4];
        var rays = new Random(12);
        var ray = Enumerable.Range(0, 64).Select(i => Math.Pow(rays.NextDouble(), 2.2)).ToArray();
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double u = (x + 0.5) / size, v = (y + 0.5) / size, a;
                if (kind == "holoframe")
                {
                    double e = Math.Min(Math.Min(u, 1 - u), Math.Min(v, 1 - v));   // to the border
                    a = Math.Exp(-Math.Pow((e - 0.045) / 0.016, 2)) + 0.35 * Math.Exp(-Math.Pow((e - 0.045) / 0.04, 2));
                }
                else
                {
                    double k = u * (ray.Length - 1); int i = (int)k;
                    double s = ray[i] + (ray[Math.Min(i + 1, ray.Length - 1)] - ray[i]) * (k - i);
                    a = (0.04 + 0.96 * s) * Math.Pow(1 - v, 1.3) * Math.Min(1, 8 * Math.Min(u, 1 - u));
                }
                int o = (y * size + x) * 4;
                px[o] = 90; px[o + 1] = 205; px[o + 2] = 255;
                px[o + 3] = (byte)Math.Round(255 * Math.Max(0, Math.Min(1, a)));
            }
        return MipTexture(name, size, size, px, 1, false);
    }

    /// A visitor's lost walk, run or stand (sharedassets2's 17 clips, shared by the crowds of the
    /// prologue, Stage 1-1's and Stage 1-2's openings): a window of a readable clip of anyone on
    /// the same biped (three visitors flee in Stage 1-1's Cut28; the heroes walk and stand), looped
    /// on the spot. The window is one stride, its end eased into its start, or played there and
    /// back (`|back`). The body is turned to the visitors' own heading, the pelvis lowered so that
    /// the lower foot stays on the floor; it moves from where each skeleton rests, so tall and
    /// short visitors all stand on it.
    static byte[] GaitClip(string folder, string spec, string name)
    {
        string root = "Bip001", pelvis = root + "/Bip001 Pelvis", spine = pelvis + "/Bip001 Spine", neck = spine + "/Bip001 Spine1/Bip001 Neck";
        var bones = new List<string> { pelvis, spine, spine + "/Bip001 Spine1", neck, neck + "/Bip001 Head" };
        foreach (string s in new[] { "L", "R" })
        {
            foreach (var chain in new[] { spine + "|Thigh,Calf,Foot,Toe0", neck + "|Clavicle,UpperArm,Forearm,Hand" })
            {
                string at = chain.Split('|')[0];
                foreach (string b in chain.Split('|')[1].Split(','))
                    bones.Add(at += "/Bip001 " + s + " " + b);
            }
        }
        // Npc_f01's resting leg (the rest of the skeletons are in the levels)
        var bind = new[] { -.5, .5, .5, .5 };
        var place = new Dictionary<string, double[]> {
            { "Bip001 Spine", new[] { -.077, 0, 0 } }, { "Bip001 L Thigh", new[] { .077, 0, .118 } }, { "Bip001 R Thigh", new[] { .077, 0, -.118 } },
            { "Calf", new[] { -.364, 0, 0 } }, { "Foot", new[] { -.457, 0, 0 } }, { "Toe0", new[] { -.133, .115, 0 } } };
        double restDrop = .364 + .457 + .133;

        bool back = spec.EndsWith("|back");
        if (back) spec = spec.Substring(0, spec.Length - 5);
        int tilde = spec.IndexOf('~');
        var window = Floats(spec.Substring(tilde + 1));
        double from = window[0], to = window[1], speed = window.Length > 2 ? window[2] : 1;
        float one;
        var d = ReadableObject(folder, spec.Substring(0, tilde) + "*1", AnimationClipClass, out one);
        List<byte[]> rots, poss; int rest;
        ClipCurves(d.Skip(4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4).ToArray(), out rots, out poss, out rest);
        var curves = rots.Where(c => BitConverter.ToInt32(c, 0) > 0).ToDictionary(c => CurvePath(c, 13));
        var paths = curves.Keys.GroupBy(k => k.Substring(k.LastIndexOf('/') + 1)).ToDictionary(g => g.Key, g => g.First());

        Func<double[], double[]> unit = q => { double l = Math.Sqrt(q.Sum(v => v * v)); return q.Select(v => v / l).ToArray(); };
        Func<double[], double[], double[]> mul = (a, b) => new[] {
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1], a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3], a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2] };
        Func<double[], double[]> inv = q => new[] { -q[0], -q[1], -q[2], q[3] };
        Func<double[], double[], double[]> turn = (q, v) => mul(mul(q, new[] { v[0], v[1], v[2], 0 }), inv(q)).Take(3).ToArray();
        Func<double[], double[], double, double[]> mix = (a, b, u) =>
        {
            double sign = a.Zip(b, (x, y) => x * y).Sum() < 0 ? -1 : 1;
            return unit(a.Zip(b, (x, y) => x * (1 - u) + sign * y * u).ToArray());
        };
        Func<string, double, double[]> key = (path, t) =>
        {
            var c = curves[path];
            int n = BitConverter.ToInt32(c, 0), i = 0;
            Func<int, int, double> f = (k, o) => BitConverter.ToSingle(c, 4 + (k * 13 + o) * 4);
            while (i < n - 1 && f(i, 0) < t) i++;
            int j = Math.Max(0, i - 1);
            double u = f(i, 0) > f(j, 0) ? Math.Max(0, Math.Min(1, (t - f(j, 0)) / (f(i, 0) - f(j, 0)))) : 1;
            Func<int, double[]> q = k => Enumerable.Range(1, 4).Select(o => f(k, o)).ToArray();
            return mix(q(j), q(i), u);
        };
        // the bone's rotation in the source's space, down its own chain (Bruce's thighs hang on
        // the pelvis, the visitors' on the spine)
        Func<string, double, double[]> world = (bone, t) =>
        {
            var q = new double[] { 0, 0, 0, 1 };
            string path = paths[bone];
            for (int i = path.IndexOf('/'); ; i = path.IndexOf('/', i + 1))
            {
                string p = i < 0 ? path : path.Substring(0, i);
                if (curves.ContainsKey(p)) q = mul(q, key(p, t));
                if (i < 0) return q;
            }
        };

        double length = to - from;
        int steps = Math.Max(2, (int)Math.Round(length / speed * 30)), count = (back ? 2 * steps : steps) + 1;
        // the heroes' clips lie down (z up: their root objects stand them)
        double half = Math.Sqrt(.5);
        var samples = Enumerable.Range(0, steps + 1).Select(k => from + length * k / steps).ToArray();
        bool lying = Math.Abs(samples.Average(t => turn(world("Bip001 Pelvis", t), new[] { -1.0, 0, 0 })[1])) < .6;
        var stand = lying ? new[] { -half, 0, 0, half } : new double[] { 0, 0, 0, 1 };
        var restSide = turn(mul(bind, bind), new[] { 0.0, 0, 1 });
        var sides = samples.Select(t => turn(mul(stand, world("Bip001 Pelvis", t)), new[] { 0.0, 0, 1 })).ToArray();
        double yaw = Math.Atan2(restSide[0], restSide[2]) - Math.Atan2(sides.Average(v => v[0]), sides.Average(v => v[2]));
        stand = mul(new[] { 0, Math.Sin(yaw / 2), 0, Math.Cos(yaw / 2) }, stand);

        var kept = bones.Where(b => paths.ContainsKey(b.Substring(b.LastIndexOf('/') + 1))).ToList();
        Func<string, string> last = b => b.Substring(b.LastIndexOf('/') + 1), above = b => b.Substring(0, b.LastIndexOf('/'));
        foreach (string b in kept.Skip(1))
            if (!kept.Contains(above(b)))
                throw new InvalidDataException(spec + ": no curve of " + above(b));
        var local = kept.ToDictionary(b => b, b => new double[count][]);
        var lift = new double[count];
        for (int k = 0; k < count; k++)
        {
            bool returning = k > steps;
            double at = samples[returning ? 2 * steps - k : k], u = Math.Max(0, ((double)k / steps - .7) / .3);
            u = u * u * (3 - 2 * u);
            var w = new Dictionary<string, double[]> { { root, bind } };
            var p = new Dictionary<string, double[]> { { root, new double[3] }, { pelvis, new double[3] } };
            double low = 0;
            foreach (string b in kept)
            {
                var q = world(last(b), at);
                if (!back && u > 0) q = mix(q, world(last(b), at - length), u);
                w[b] = mul(stand, q);
                local[b][k] = unit(mul(inv(w[above(b)]), w[b]));
                double[] o;
                if (p.ContainsKey(above(b)) && (place.TryGetValue(last(b), out o) || place.TryGetValue(last(b).Split(' ').Last(), out o)))
                {
                    p[b] = p[above(b)].Zip(turn(w[above(b)], o), (x, y) => x + y).ToArray();
                    low = Math.Min(low, p[b][1]);
                }
            }
            lift[k] = -low - restDrop;
        }

        Func<string, double[][], byte[]> curve = (path, v) =>
        {
            for (int k = 1; k < count; k++)
                if (v[k].Length == 4 && v[k].Zip(v[k - 1], (x, y) => x * y).Sum() < 0) v[k] = v[k].Select(x => -x).ToArray();
            var o = new Writer().Int(count);
            for (int k = 0; k < count; k++)
            {
                o.Float(k / 30f);
                foreach (double x in v[k]) o.Float((float)x);
                int a = Math.Max(0, k - 1), b = Math.Min(count - 1, k + 1);
                for (int side = 0; side < 2; side++)
                    for (int f = 0; f < v[k].Length; f++) o.Float((float)((v[b][f] - v[a][f]) * 30 / (b - a)));
            }
            return o.Int(2).Int(2).Str(path).Bytes();
        };
        var up = turn(inv(bind), new[] { 0.0, 1, 0 });
        var empty = PathClip(null, name, "still:1", "");
        empty = empty.Skip(4 + (BitConverter.ToInt32(empty, 0) + 3) / 4 * 4).ToArray();
        List<byte[]> none, nowhere;
        ClipCurves(empty, out none, out nowhere, out rest);
        Array.Copy(BitConverter.GetBytes(2), 0, empty, rest + 16, 4);   // m_WrapMode: loop
        Console.WriteLine("{0}: {1:0.00} s, {2} bones, pelvis {3:0.000} to {4:0.000}{5}", name, (count - 1) / 30.0, kept.Count, lift.Min(), lift.Max(), lying ? ", stood up" : "");
        return new Writer().Str(name).Raw(JoinClip(empty, kept.Select(b => curve(b, local[b])).ToList(),
            new List<byte[]> { curve(pelvis, lift.Select(l => up.Select(x => x * l).ToArray()).ToArray()) }, rest)).Bytes();
    }
}

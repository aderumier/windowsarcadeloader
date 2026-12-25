// Monster Eye 5D: Stage 5 (Adam City) stand-ins for the heroes' car and the city's lost
// textures (docs/IMPLEMENTATION.md, Monster Eye 5D, "Stage 5's car and city textures").
//
// - `partial[@<width>x<format>+<data offset>]:<fill>` textures (lost-objects.tsv): the first
//   image of a texture of a partial decode (build.sh's partials folder), its known DXT blocks
//   decoded, the others from <fill>: `inpaint` (pulled from the known blocks around them),
//   `color:RRGGBB`, `<file>:<path id>` (a readable texture, resampled) or
//   `partial-of:<file>:<path id>` (another partial texture, inpainted). The header (size,
//   format) is read from the partial unless the row gives it (a header block not known).
// - `recolor:<file>:<path id>:<RRGGBB>:<file>:<path id>` textures: a readable car texture with
//   its paint (the blue-violet of Chinatown's DB9) turned to <RRGGBB>, its shading kept and
//   modulated by the grime of a second texture where that one shows the same paint.
// - `car:<file>:<path id>:<options>` meshes: a readable car (a MeshFilter mesh) as the skinned
//   car of a scene: its roof cut off (a convertible), fitted to the lost mesh's box, every
//   vertex on bone 0 with the lost mesh's bind pose.
// - `partialmesh:<file>:<path id>` meshes: a mesh of a partial decode, every block known, under
//   another path ID (the Cut03 car's copies of sharedassets101's glass and brake calipers).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

public static partial class MonsterEyeRebuild
{
    /// build.sh's partials folder (null without one: `partial` rows then use their fill alone)
    static string PartialsDir;

    /// An object of a partial decode: its bytes (unknown blocks zero) and which bytes are known.
    static byte[] PartialObject(string file, long id, out Func<int, int, bool> known)
    {
        known = null;
        if (PartialsDir == null)
            return null;
        string partial = Path.Combine(PartialsDir, file + ".partial");
        if (!File.Exists(partial))
            return null;
        byte[] b = File.ReadAllBytes(partial), mask = File.ReadAllBytes(Path.Combine(PartialsDir, file + ".known-blocks"));
        uint metaSize = BigEndian(b, 0), dataOffset = BigEndian(b, 12);
        // the object table (as RecoveredObjects reads it)
        var r = new BinaryReader(new MemoryStream(b, 20, (int)metaSize));
        while (r.ReadByte() != 0) { }
        r.ReadInt32(); r.ReadInt32(); r.ReadInt32();
        int count = r.ReadInt32();
        for (int i = 0; i < count; i++)
        {
            long pid = r.ReadInt32();
            long start = dataOffset + r.ReadUInt32();
            int size = (int)r.ReadUInt32();
            r.ReadInt32(); r.ReadInt16(); r.ReadUInt16();
            if (pid != id) continue;
            var d = new byte[size];
            Array.Copy(b, start, d, 0, size);
            known = (at, n) =>
            {
                for (long k = (start + at) / 16; k <= (start + at + n - 1) / 16; k++)
                    if (k >= mask.Length || mask[k] != 1) return false;
                return true;
            };
            return d;
        }
        return null;
    }

    /// A `partial` texture row's stand-in (see the file's comment).
    static byte[] PartialTexture(string folder, string file, long id, string spec, string name)
    {
        int colon = spec.IndexOf(':');
        string head = spec.Substring(0, colon), fill = spec.Substring(colon + 1);
        Func<int, int, bool> known;
        var d = PartialObject(file, id, out known);
        int w = 0, format = 0, data = 0;
        if (head.StartsWith("partial@"))
        {
            var f = head.Substring(8).Split('x', '+');
            w = int.Parse(f[0]); format = int.Parse(f[1]); data = int.Parse(f[2]);
        }
        else if (d != null)
        {
            if (!known(0, 4)) throw new InvalidDataException(file + ":" + id + ": texture header not known (give partial@<width>x<format>+<data offset>)");
            int at = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
            if (!known(at, 16)) throw new InvalidDataException(file + ":" + id + ": texture header not known");
            w = BitConverter.ToInt32(d, at); format = BitConverter.ToInt32(d, at + 12);
            data = at + 56;     // size, format, flags, image count ... colour space, data size
        }
        if (w == 0)
        {
            // no partial: the fill alone, at the fill's size
            int fw; var only = FillPixels(folder, fill, 0, out fw);
            return MipTexture(name, fw, fw, only, 0, false);
        }
        int h = w;
        var px = new byte[w * h * 4];
        var have = new bool[w * h];
        int block = format == 10 ? 8 : 16, bw = w / 4, knownBlocks = 0;
        if (format != 10 && format != 12) throw new InvalidDataException(file + ":" + id + ": format " + format);
        for (int by = 0; by < h / 4; by++)
            for (int bx = 0; bx < bw; bx++)
            {
                int at = data + (by * bw + bx) * block;
                if (d == null || at + block > d.Length || !known(at, block)) continue;
                DecodeBlock(d, at, format, px, w, bx, by);
                for (int i = 0; i < 16; i++) have[(by * 4 + i / 4) * w + bx * 4 + i % 4] = true;
                knownBlocks++;
            }
        int fillWidth;
        var fp = fill == "inpaint" ? null : FillPixels(folder, fill, w, out fillWidth);
        if (fp == null)
            Inpaint(px, have, w, h);
        else
            for (int i = 0; i < w * h; i++)
                if (!have[i]) for (int k = 0; k < 4; k++) px[i * 4 + k] = fp[i * 4 + k];
        Console.WriteLine("{0} ({1}:{2}): {3} of {4} blocks of the partial decode, the rest {5}", name, file, id, knownBlocks, bw * (h / 4), fill);
        return MipTexture(name, w, h, px, 0, false);
    }

    /// A partial decode whose object table is lost: its bytes and block mask (null without one).
    static string partialFile; static byte[] partialBytes, partialMask;
    static bool PartialRaw(string file)
    {
        if (PartialsDir == null || !File.Exists(Path.Combine(PartialsDir, file + ".partial"))) return false;
        if (partialFile == file) return true;
        partialBytes = File.ReadAllBytes(Path.Combine(PartialsDir, file + ".partial"));
        partialMask = File.ReadAllBytes(Path.Combine(PartialsDir, file + ".known-blocks"));
        partialFile = file;
        return true;
    }

    static bool RawKnown(int at, int n)
    {
        for (int k = at / 16; k <= (at + n - 1) / 16; k++)
            if (k >= partialMask.Length || partialMask[k] != 1) return false;
        return true;
    }

    /// A `mips` texture (`mips:<file>:<image offset>:<width>x<height>+<format>:<largest side>`): a
    /// DXT texture of a partial decode without its object table, each texel from the sharpest of
    /// its mip levels that has it known (a level's unknown blocks: the level below enlarged).
    static byte[] MipsTexture(string spec, string name)
    {
        var f = spec.Split(':');
        var g = f[2].Split('x', '+');
        int at = int.Parse(f[1]), w = int.Parse(g[0]), h = int.Parse(g[1]), format = int.Parse(g[2]), most = int.Parse(f[3]);
        int block = format == 10 ? 8 : 16;
        if (!PartialRaw(f[0]))
            return StandInTexture(null, "color:6E6964", name);
        var levels = new List<int[]>();
        for (int lw = w, lh = h; lw >= 4 && lh >= 4; lw /= 2, lh /= 2)
        {
            levels.Add(new[] { lw, lh, at });
            at += (lw / 4) * (lh / 4) * block;
        }
        levels = levels.Where(l => Math.Max(l[0], l[1]) <= most).ToList();
        byte[] px = null; bool[] have = null; int pw = 0;
        var shares = new List<string>();
        for (int i = levels.Count - 1; i >= 0; i--)
        {
            int lw = levels[i][0], lh = levels[i][1], known = 0;
            var p = new byte[lw * lh * 4]; var k = new bool[lw * lh];
            if (px != null)
                for (int y = 0; y < lh; y++)
                    for (int x = 0; x < lw; x++)
                    {
                        // bilinear, so the enlarged parts show no squares
                        double sx = Math.Max(0, Math.Min(pw - 1, x / 2.0 - 0.25)), sy = Math.Max(0, Math.Min(lh / 2 - 1, y / 2.0 - 0.25));
                        int x0 = (int)sx, y0 = (int)sy, x1 = Math.Min(pw - 1, x0 + 1), y1 = Math.Min(lh / 2 - 1, y0 + 1);
                        double fx = sx - x0, fy = sy - y0;
                        k[y * lw + x] = have[(y / 2) * pw + x / 2];
                        for (int c = 0; c < 4; c++)
                            p[(y * lw + x) * 4 + c] = (byte)Math.Round((px[(y0 * pw + x0) * 4 + c] * (1 - fx) + px[(y0 * pw + x1) * 4 + c] * fx) * (1 - fy)
                                + (px[(y1 * pw + x0) * 4 + c] * (1 - fx) + px[(y1 * pw + x1) * 4 + c] * fx) * fy);
                    }
            for (int by = 0; by < lh / 4; by++)
                for (int bx = 0; bx < lw / 4; bx++)
                {
                    int b = levels[i][2] + (by * (lw / 4) + bx) * block;
                    if (!RawKnown(b, block)) continue;
                    DecodeBlock(partialBytes, b, format, p, lw, bx, by);
                    for (int j = 0; j < 16; j++) k[(by * 4 + j / 4) * lw + bx * 4 + j % 4] = true;
                    known++;
                }
            if (lw == lh) Inpaint(p, k, lw, lh);
            px = p; have = k; pw = lw;
            shares.Add(lw + ":" + (known * 100 / (lw / 4 * (lh / 4))) + "%");
        }
        int tw = levels[0][0], th = levels[0][1], wrap = 0;
        foreach (string option in f.Skip(4))
        {
            var o = option.Split('=');
            if (o[0] == "clamp") wrap = 1;      // a sky face
            else if (o[0] == "relief")
            {
                // a normal map's (x in alpha, y in green) lit relief on a paint (`relief=<paint>/<strength>`)
                var a = o[1].Split('/'); var c = Rgb(a[0]); double strength = F(a[1]);
                for (int i = 0; i < tw * th; i++)
                {
                    double m = 1 + strength * ((px[i * 4 + 1] - 128) + (128 - px[i * 4 + 3])) / 128.0;
                    m *= 0.86 + 0.28 * Fbm(i % tw / 16.0, i / tw / 16.0, 5) * (0.75 + 0.5 * ValueNoise(i % tw * 0.9, i / tw * 0.9, 6));
                    for (int j = 0; j < 3; j++) px[i * 4 + j] = (byte)Math.Max(0, Math.Min(255, c[j] * m));
                    px[i * 4 + 3] = 255;
                }
            }
            else if (o[0] == "cells")
                // a mask's cells painted between two colours by its red
                // (`cells=<u0>,<v0>,<u1>,<v1>,<dark>,<light>|...`)
                foreach (string cell in o[1].Split('|'))
                {
                    var a = cell.Split(','); var c0 = Rgb(a[4]); var c1 = Rgb(a[5]);
                    for (int y = (int)(F(a[1]) * th); y < (int)(F(a[3]) * th); y++)
                        for (int x = (int)(F(a[0]) * tw); x < (int)(F(a[2]) * tw); x++)
                        {
                            int i = (y * tw + x) * 4; double t = Math.Max(0, Math.Min(1, (px[i] - 25) / 180.0));
                            for (int j = 0; j < 3; j++) px[i + j] = (byte)(c0[j] + (c1[j] - c0[j]) * t);
                        }
                }
            else throw new InvalidDataException(spec + ": option " + option);
        }
        Console.WriteLine("{0}: {1}:{2}, known {3}", name, f[0], f[1], string.Join(" ", shares));
        return MipTexture(name, levels[0][0], levels[0][1], px, wrap, false);
    }

    /// A `carved` mesh (`carved:<file>:<offset>:<length>`): a mesh of a partial decode without its
    /// object table, its triangles whose vertices are all known (the others drawn as nothing).
    static byte[] CarvedMesh(string spec, string name)
    {
        var f = spec.Split(':');
        if (!PartialRaw(f[0])) return null;
        if (partsPool == null) MendAll(File.ReadAllLines(Path.Combine(ToolDir, "lost-objects.tsv")).Select(l => l.Split('\t')));
        PartialRaw(f[0]);
        var mended = partsPool.FirstOrDefault(m => m.Key == f[0] + ":" + f[1]);
        if (mended != null) return HoleBytes((byte[])mended.D.Clone(), (bool[])mended.Kb.Clone(), f[0] + ":" + f[1], name);
        int at = int.Parse(f[1]), n = int.Parse(f[2]);
        var d = new byte[n]; var kb = new bool[n];
        Array.Copy(partialBytes, at, d, 0, n);
        for (int i = 0; i < n; i++) kb[i] = partialMask[(at + i) / 16] == 1;
        return HoleBytes(d, kb, f[0] + ":" + f[1], name);
    }

    /// A fill's pixels at width `w` (0: its own size, returned in `width`).
    static byte[] FillPixels(string folder, string fill, int w, out int width)
    {
        width = w;
        if (fill.StartsWith("color:"))
        {
            if (w == 0) width = w = 8;
            var c = Rgb(fill.Substring(6));
            var p = new byte[w * w * 4];
            for (int i = 0; i < w * w; i++) { p[i * 4] = (byte)c[0]; p[i * 4 + 1] = (byte)c[1]; p[i * 4 + 2] = (byte)c[2]; p[i * 4 + 3] = 255; }
            return p;
        }
        byte[] src; int sw, sh;
        if (fill.StartsWith("partial-of:"))
        {
            var f = fill.Substring(11).Split(':');
            var t = PartialTexture(folder, f[0], long.Parse(f[1]), "partial:inpaint", "fill");
            src = TexturePixels(t, out sw, out sh);
        }
        else
        {
            int colon = fill.IndexOf(':');
            src = DecodeTexture(folder, fill.Substring(0, colon), long.Parse(fill.Substring(colon + 1)), out sw, out sh);
        }
        if (w == 0) { width = sw; return src; }
        var o = new byte[w * w * 4];
        for (int y = 0; y < w; y++)
            for (int x = 0; x < w; x++)
            {
                int s = ((y * sh / w) * sw + x * sw / w) * 4;
                for (int k = 0; k < 4; k++) o[(y * w + x) * 4 + k] = src[s + k];
            }
        return o;
    }

    /// The first image of a Texture2D MipTexture wrote (RGBA32).
    static byte[] TexturePixels(byte[] t, out int w, out int h)
    {
        int at = 4 + (BitConverter.ToInt32(t, 0) + 3) / 4 * 4;
        w = BitConverter.ToInt32(t, at); h = BitConverter.ToInt32(t, at + 4);
        var px = new byte[w * h * 4];
        Array.Copy(t, at + 56, px, 0, px.Length);
        return px;
    }

    static void DecodeBlock(byte[] d, int b, int format, byte[] px, int w, int bx, int by)
    {
        var alpha = new byte[16];
        for (int i = 0; i < 16; i++) alpha[i] = 255;
        if (format == 12)
        {
            int a0 = d[b], a1 = d[b + 1];
            ulong bits = 0; for (int i = 0; i < 6; i++) bits |= (ulong)d[b + 2 + i] << (8 * i);
            for (int i = 0; i < 16; i++)
            {
                int k = (int)(bits >> (3 * i) & 7);
                alpha[i] = (byte)(k == 0 ? a0 : k == 1 ? a1 : a0 > a1 ? ((8 - k) * a0 + (k - 1) * a1) / 7 : k == 6 ? 0 : k == 7 ? 255 : ((6 - k) * a0 + (k - 1) * a1) / 5);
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

    /// Unknown texels filled from the known ones (pull-push: the known texels averaged down a
    /// pyramid, the holes filled from the coarsest level that has them, back up).
    static void Inpaint(byte[] px, bool[] have, int w, int h)
    {
        var levels = new List<double[]>(); var sizes = new List<int>();
        var l0 = new double[w * h * 5];
        for (int i = 0; i < w * h; i++)
            if (have[i]) { for (int k = 0; k < 4; k++) l0[i * 5 + k] = px[i * 4 + k]; l0[i * 5 + 4] = 1; }
        levels.Add(l0); sizes.Add(w);
        int s = w;
        while (s > 1)
        {
            int n = s / 2; var prev = levels[levels.Count - 1]; var next = new double[n * n * 5];
            for (int y = 0; y < n; y++)
                for (int x = 0; x < n; x++)
                    for (int dy = 0; dy < 2; dy++)
                        for (int dx = 0; dx < 2; dx++)
                        {
                            int a = ((2 * y + dy) * s + 2 * x + dx) * 5, o = (y * n + x) * 5;
                            for (int k = 0; k < 4; k++) next[o + k] += prev[a + k];
                            next[o + 4] += prev[a + 4];
                        }
            levels.Add(next); sizes.Add(n); s = n;
        }
        // normalise each level to averages (weight kept as coverage)
        for (int l = levels.Count - 1; l >= 0; l--)
        {
            var c = levels[l]; int n = sizes[l];
            for (int i = 0; i < n * n; i++)
            {
                double wt = c[i * 5 + 4];
                if (wt > 0) { for (int k = 0; k < 4; k++) c[i * 5 + k] /= wt; c[i * 5 + 4] = 1; }
                else if (l < levels.Count - 1)
                {
                    int x = i % n, y = i / n, m = sizes[l + 1];
                    var up = levels[l + 1]; int u = ((y / 2) * m + x / 2) * 5;
                    for (int k = 0; k < 4; k++) c[i * 5 + k] = up[u + k];
                }
            }
        }
        for (int i = 0; i < w * h; i++)
            if (!have[i]) for (int k = 0; k < 4; k++) px[i * 4 + k] = (byte)Math.Max(0, Math.Min(255, Math.Round(l0[i * 5 + k])));
    }

    /// A `recolor` texture (see the file's comment).
    static byte[] RecolorTexture(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        int w, h, gw, gh;
        var px = DecodeTexture(folder, f[0], long.Parse(f[1]), out w, out h);
        var to = Rgb(f[2]);
        var grime = DecodeTexture(folder, f[3], long.Parse(f[4]), out gw, out gh);
        // the paint: blue well above red and green (the DB9's median paint 101 101 148)
        Func<byte[], int, bool> paint = (p, o) => p[o + 2] - Math.Max(p[o], p[o + 1]) > 25;
        const double paintLum = 0.3 * 101 + 0.59 * 101 + 0.11 * 148;
        // the grime's paint: yellow (red and green well above blue), its median luminance
        Func<byte[], int, bool> yellow = (p, o) => p[o] > 90 && p[o + 1] > 80 && p[o + 2] < p[o + 1] - 30;
        const double grimeLum = 0.3 * 115 + 0.59 * 105 + 0.11 * 41;
        double toLum = 0.3 * to[0] + 0.59 * to[1] + 0.11 * to[2];
        int changed = 0;
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
            {
                int o = (y * w + x) * 4;
                if (!paint(px, o)) continue;
                double lum = 0.3 * px[o] + 0.59 * px[o + 1] + 0.11 * px[o + 2];
                double m = lum / paintLum;
                int g = ((y * gh / h) * gw + x * gw / w) * 4;
                if (yellow(grime, g))
                    m *= Math.Max(0.6, Math.Min(1.3, (0.3 * grime[g] + 0.59 * grime[g + 1] + 0.11 * grime[g + 2]) / grimeLum));
                for (int k = 0; k < 3; k++) px[o + k] = (byte)Math.Max(0, Math.Min(255, Math.Round(to[k] * m)));
                changed++;
            }
        Console.WriteLine("{0}: {1:0.0}% of {2}:{3} repainted {4}", name, 100.0 * changed / (w * h), f[0], f[1], f[2]);
        return MipTexture(name, w, h, px, 0, false);
    }

    /// A mesh's vertex channel (floats), its index buffer and sub-meshes' index ranges.
    sealed class PlainMesh
    {
        public List<float[]> Pos = new List<float[]>(), Normal = new List<float[]>(), Uv = new List<float[]>(), Tangent = new List<float[]>();
        public List<int> Tris = new List<int>();
    }

    static PlainMesh ReadPlainMesh(byte[] d, string what)
    {
        int at = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        int subs = BitConverter.ToInt32(d, at); at += 4 + subs * 44;
        for (int i = 0; i < 4; i++) { if (BitConverter.ToInt32(d, at) != 0) throw new InvalidDataException(what + ": blend shapes"); at += 4; }
        at += 4 + BitConverter.ToInt32(d, at) * 64;
        at += 4 + BitConverter.ToInt32(d, at) * 4;
        at += 4 + 8;
        if (d[at - 8] != 0) throw new InvalidDataException(what + ": compressed");
        int ib = BitConverter.ToInt32(d, at), ibAt = at + 4; at += 4 + (ib + 3) / 4 * 4;
        at += 4 + BitConverter.ToInt32(d, at) * 32;
        int vertices = BitConverter.ToInt32(d, at + 4); at += 8;
        int channels = BitConverter.ToInt32(d, at); at += 4;
        var ch = Enumerable.Range(0, channels).Select(i => new[] { d[at + 4 * i], d[at + 4 * i + 1], d[at + 4 * i + 2], d[at + 4 * i + 3] }).ToArray();
        at += 4 * channels;
        int streams = BitConverter.ToInt32(d, at); at += 4;
        var st = Enumerable.Range(0, streams).Select(i => new[] { (int)BitConverter.ToUInt32(d, at + 12 * i + 4), d[at + 12 * i + 8] }).ToArray();
        at += 12 * streams;
        int dataAt = at + 4;
        var m = new PlainMesh();
        Func<int, int, float[]> read = (c, v) =>
        {
            var x = ch[c]; if (x[3] == 0) return null;
            if (x[2] != 0) throw new InvalidDataException(what + ": channel " + c + " not floats");
            int o = dataAt + st[x[0]][0] + v * st[x[0]][1] + x[1];
            return Enumerable.Range(0, x[3]).Select(k => BitConverter.ToSingle(d, o + 4 * k)).ToArray();
        };
        for (int v = 0; v < vertices; v++)
        {
            m.Pos.Add(read(0, v)); m.Normal.Add(read(1, v)); m.Uv.Add(read(3, v));
            m.Tangent.Add(ch.Length > 5 && ch[5][3] == 4 ? read(5, v) : new float[] { 1, 0, 0, 1 });
        }
        for (int i = 0; i < ib / 2; i++) m.Tris.Add(BitConverter.ToUInt16(d, ibAt + 2 * i));
        return m;
    }

    /// A `car` mesh row (see the file's comment). Options: `belt=<z>` and `cabin=<x0>,<x1>`
    /// (the source's triangles above the belt line between x0 and x1 cut away), `fit=<x0>,<x1>,<z0>`
    /// (the lost mesh's length and bottom: the source scaled to that length, centred on the length
    /// and width, its bottom on z0), `bind=<scale>,<tx>,<ty>,<tz>` (bone 0's bind pose: the lost
    /// mesh's), `bones=<n>` (identity bind poses after the first), `submeshes=<n>` (the first the
    /// car, the others one degenerate triangle: the renderer's other materials draw nothing).
    static byte[] CarMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        var src = ReadPlainMesh(SerializedFile.Read(Path.Combine(folder, f[0])).Objects.Single(o => o.PathId == long.Parse(f[1]) && o.ClassId == MeshClass).Data, f[0] + ":" + f[1]);
        var opt = f.Skip(2).Select(o => o.Split('=')).ToDictionary(o => o[0], o => o[1]);
        float belt = F(opt["belt"]); var cabin = Floats(opt["cabin"]); var fit = Floats(opt["fit"]); var bind = Floats(opt["bind"]);
        int bones = opt.ContainsKey("bones") ? int.Parse(opt["bones"]) : 1, subs = opt.ContainsKey("submeshes") ? int.Parse(opt["submeshes"]) : 1;
        var tris = new List<int>();
        for (int t = 0; t < src.Tris.Count; t += 3)
        {
            double cx = 0, cz = 0;
            for (int k = 0; k < 3; k++) { cx += src.Pos[src.Tris[t + k]][0] / 3; cz += src.Pos[src.Tris[t + k]][2] / 3; }
            if (cz > belt && cx > cabin[0] && cx < cabin[1]) continue;
            tris.AddRange(src.Tris.Skip(t).Take(3));
        }
        var used = tris.Distinct().ToList();
        double x0 = used.Min(i => src.Pos[i][0]), x1 = used.Max(i => src.Pos[i][0]);
        double y0 = used.Min(i => src.Pos[i][1]), y1 = used.Max(i => src.Pos[i][1]), z0 = used.Min(i => src.Pos[i][2]);
        double s = (fit[1] - fit[0]) / (x1 - x0);
        Func<float[], float[]> place = p => new[] { (float)((p[0] - (x0 + x1) / 2) * s + (fit[0] + fit[1]) / 2), (float)((p[1] - (y0 + y1) / 2) * s), (float)((p[2] - z0) * s + fit[2]) };
        var pos = src.Pos.Select(place).ToList();
        var bytes = RigidMeshBytes(folder, name, src, pos, tris, subs, bones, new[] { bind[0], 0, 0, bind[1], 0, bind[0], 0, bind[2], 0, 0, bind[0], bind[3], 0, 0, 0, 1 });
        Console.WriteLine("{0}: {1} ({2} of {3} triangles: the roof cut away), {4:0.00} times, {5} bones, {6} sub-meshes", name, f[0] + ":" + f[1], tris.Count / 3, src.Tris.Count / 3, s, bones, subs);
        return bytes;
    }

    /// Mesh (4.6) bytes of a one-bone (rigid) skinned mesh: `tris` of `src` with positions `pos`, every vertex
    /// on bone 0, `bind0` its bind pose (row-major) and identity ones for the `bones` - 1 others; `subs`
    /// sub-meshes, the first the triangles, the others one degenerate triangle (their materials draw nothing).
    static byte[] RigidMeshBytes(string folder, string name, PlainMesh src, List<float[]> pos, List<int> tris, int subs, int bones, float[] bind0)
    {
        var used = tris.Distinct().ToList();
        var min = new double[3]; var max = new double[3];
        for (int a = 0; a < 3; a++) { min[a] = used.Min(i => pos[i][a]); max[a] = used.Max(i => pos[i][a]); }
        Func<Writer, Writer> aabb = w => w.Float((float)((min[0] + max[0]) / 2)).Float((float)((min[1] + max[1]) / 2)).Float((float)((min[2] + max[2]) / 2))
            .Float((float)((max[0] - min[0]) / 2)).Float((float)((max[1] - min[1]) / 2)).Float((float)((max[2] - min[2]) / 2));
        int n = pos.Count;
        // Mesh (4.6), as SkinnedMeshBytes writes it, with sub-meshes: the car, then degenerate ones
        var m = new Writer().Str(name).Int(subs);
        m.Int(0).Int(tris.Count).Int(0).Int(0).Int(n); aabb(m);
        for (int i = 1; i < subs; i++) { m.Int(tris.Count * 2 + 6 * (i - 1)).Int(3).Int(0).Int(0).Int(n); aabb(m); }
        m.Int(0).Int(0).Int(0).Int(0);
        m.Int(bones);
        for (int b = 0; b < bones; b++)
        {
            var e = b == 0 ? bind0 : new float[] { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 };
            foreach (float v in e) m.Float(v);
        }
        m.Int(bones);
        for (int b = 0; b < bones; b++) m.UInt(0);
        m.UInt(0);
        m.Raw(new byte[] { 0, 0, 1, 1, 1 }).Align();
        int indices = tris.Count + 3 * (subs - 1);
        m.Int(indices * 2);
        foreach (int t in tris) m.Raw(BitConverter.GetBytes((ushort)t));
        for (int i = 3; i < 3 * subs; i++) m.Raw(BitConverter.GetBytes((ushort)used[0]));
        m.Align();
        m.Int(n);
        for (int i = 0; i < n; i++) m.Float(1).Float(0).Float(0).Float(0).Int(0).Int(0).Int(0).Int(0);
        const int stride = 48;
        m.UInt(1 | 2 | 8 | 32).UInt((uint)n);
        m.Int(6);
        foreach (var ch in new[] { new byte[] { 0, 0, 0, 3 }, new byte[] { 0, 12, 0, 3 }, new byte[4], new byte[] { 0, 24, 0, 2 }, new byte[4], new byte[] { 0, 32, 0, 4 } }) m.Raw(ch);
        m.Int(4);
        m.UInt(1 | 2 | 8 | 32).UInt(0).Raw(new byte[] { stride, 0, 0, 0 });
        for (int i = 0; i < 3; i++) m.UInt(0).UInt(0).Raw(new byte[4]);
        m.Int(n * stride);
        for (int i = 0; i < n; i++)
        {
            var p = pos[i]; var nm = src.Normal[i]; var uv = src.Uv[i]; var t = src.Tangent[i];
            m.Float(p[0]).Float(p[1]).Float(p[2]).Float(nm[0]).Float(nm[1]).Float(nm[2]).Float(uv[0]).Float(uv[1]).Float(t[0]).Float(t[1]).Float(t[2]).Float(t[3]);
        }
        m.Align();
        var tail = MeshTail(SerializedFile.Read(Path.Combine(folder, "sharedassets61.assets")).Objects.Single(o => o.PathId == 16 && o.ClassId == MeshClass).Data);
        m.Raw(tail.Take(tail.Length - 28).ToArray());
        aabb(m);
        m.Int(BitConverter.ToInt32(tail, tail.Length - 4));
        return m.Bytes();
    }

    /// A `rigid` mesh row, `<file>:<path id>:clip=<x0>,<y0>,<z0>,<x1>,<y1>,<z1>`: the readable mesh's
    /// triangles whose centre lies in the box (a lost one-bone skinned mesh's renderer bounds: the
    /// part of an intact copy of the object that it kept), as a skinned mesh on one bone, identity
    /// bind pose (Scene03's parking tower: Scene02's intact meshes, its broken end cut away).
    static byte[] RigidMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        var src = ReadPlainMesh(SerializedFile.Read(Path.Combine(folder, f[0])).Objects.Single(o => o.PathId == long.Parse(f[1]) && o.ClassId == MeshClass).Data, f[0] + ":" + f[1]);
        var opt = f.Skip(2).Select(o => o.Split('=')).ToDictionary(o => o[0], o => o[1]);
        var box = Floats(opt["clip"]);
        var keep = new List<int>();
        for (int t = 0; t < src.Tris.Count; t += 3)
        {
            var c = new double[3];
            for (int k = 0; k < 3; k++) for (int a = 0; a < 3; a++) c[a] += src.Pos[src.Tris[t + k]][a] / 3;
            if (Enumerable.Range(0, 3).All(a => c[a] >= box[a] && c[a] <= box[a + 3]))
                keep.AddRange(src.Tris.Skip(t).Take(3));
        }
        if (keep.Count == 0)
            throw new InvalidDataException(spec + ": no triangle in the box");
        // only the kept vertices, renumbered
        var map = new Dictionary<int, int>();
        var m = new PlainMesh();
        foreach (int v in keep)
            if (!map.ContainsKey(v))
            {
                map[v] = m.Pos.Count;
                m.Pos.Add(src.Pos[v]); m.Normal.Add(src.Normal[v]); m.Uv.Add(src.Uv[v] ?? new float[2]); m.Tangent.Add(src.Tangent[v]);
            }
        m.Tris.AddRange(keep.Select(v => map[v]));
        Console.WriteLine("{0}: {1} ({2} of {3} triangles in the box), one bone", name, f[0] + ":" + f[1], keep.Count / 3, src.Tris.Count / 3);
        return RigidMeshBytes(folder, name, m, m.Pos, m.Tris, 1, 1, new float[] { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 });
    }

    /// A `holes` row, `<file>:<path id>[:set=<byte offset>:<int>,<int>...]...`: a mesh of a partial
    /// decode with unknown blocks in its vertices or indices. Its header, tables and tail must be
    /// known (`set` gives fields that are not, as little-endian ints: a vertex count from the data
    /// size, a channel the kit's meshes share); the triangles whose indices and vertices (every
    /// stream) are known are kept, the others made degenerate on a known vertex (nothing drawn
    /// there: a lost building's known 80% rather than nothing). A one-bone skinned mesh's vertices
    /// all go on bone 0 (its skin array may be unknown too).
    static byte[] HoleMesh(string spec, string name)
    {
        var f = spec.Split(':');
        Func<int, int, bool> partKnown;
        var d = PartialObject(f[0], long.Parse(f[1]), out partKnown);
        if (d == null)
            throw new InvalidDataException(spec + ": not in the partial decode (build.sh's partials folder)");
        var kb = new bool[d.Length];
        for (int i = 0; i < d.Length; i++)
            kb[i] = partKnown(i, 1);   // the decode's blocks are the file's, not the object's
        for (int o = 2; o < f.Length; o++)
        {
            if (!f[o].StartsWith("set=")) throw new InvalidDataException(spec + ": option " + f[o]);
            int at0 = int.Parse(f[o].Substring(4));
            var vals = f[++o].Split(',');
            for (int v = 0; v < vals.Length; v++)
            {
                Array.Copy(BitConverter.GetBytes(int.Parse(vals[v])), 0, d, at0 + 4 * v, 4);
                for (int j = 0; j < 4; j++) kb[at0 + 4 * v + j] = true;
            }
        }
        return HoleBytes(d, kb, spec, name);
    }

    /// The offsets of a readable (or completed) 4.6 mesh's parts: index buffer, skin, vertex data, bind poses.
    struct MeshLayout { public int Body, Subs, SubAt, Bones, BindAt, IbAt, Ib, SkinAt, Skins, Vertices, ChanAt, StreamAt, DataAt, DataSize; }

    static MeshLayout LayoutOf(byte[] d)
    {
        var l = new MeshLayout();
        int at = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        l.Body = at;
        l.Subs = BitConverter.ToInt32(d, at); l.SubAt = at + 4; at += 4 + l.Subs * 44 + 16;
        l.Bones = BitConverter.ToInt32(d, at); l.BindAt = at + 4; at += 4 + 64 * l.Bones;
        at += 4 + 4 * BitConverter.ToInt32(d, at) + 4 + 8;
        l.Ib = BitConverter.ToInt32(d, at); l.IbAt = at + 4; at += 4 + (l.Ib + 3) / 4 * 4;
        l.Skins = BitConverter.ToInt32(d, at); l.SkinAt = at + 4; at += 4 + 32 * l.Skins;
        l.Vertices = BitConverter.ToInt32(d, at + 4); at += 8;
        l.ChanAt = at + 4; at += 4 + 4 * BitConverter.ToInt32(d, at);
        l.StreamAt = at + 4; at += 4 + 12 * BitConverter.ToInt32(d, at);
        l.DataSize = BitConverter.ToInt32(d, at); l.DataAt = at + 4;
        return l;
    }

    /// A `mirror` row, `<file>:<path id>:<from file>:<from path id>:map=<bone>,...:n=<x>,<y>,<z>`: a
    /// partial mesh whose header is lost but whose vertices are known, the mirror image (x negated)
    /// of a readable mesh with the same layout (the boss's right foot, of its left): its unknown
    /// header and tail bytes from the readable one, its bind poses the readable one's mirrored,
    /// bone i's = diag(n) * from's bone map[i] * diag(-1, 1, 1) (the rig's mirrored bones flip one
    /// local axis: n, chosen so the bones that share a vertex agree on where it is), its sub-mesh
    /// bounds its own (the tail's); then the triangles as `holes` rows keep them.
    static byte[] MirrorMesh(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        Func<int, int, bool> partKnown;
        var d = PartialObject(f[0], long.Parse(f[1]), out partKnown);
        var e = SerializedFile.Read(Path.Combine(folder, f[2])).Objects.Single(o => o.PathId == long.Parse(f[3]) && o.ClassId == MeshClass).Data;
        if (d == null || d.Length != e.Length)
            throw new InvalidDataException(spec + ": not in the partial decode, or not the readable mesh's size");
        var opt = f.Skip(4).Select(o => o.Split('=')).ToDictionary(o => o[0], o => o[1]);
        var map = opt["map"].Split(',').Select(int.Parse).ToArray();
        var n = Floats(opt["n"]);
        var l = LayoutOf(e);
        var kb = new bool[d.Length];
        for (int i = 0; i < d.Length; i++)
        {
            kb[i] = partKnown(i, 1);
            bool data = (i >= l.IbAt && i < l.IbAt + l.Ib) || (i >= l.SkinAt && i < l.SkinAt + 32 * l.Skins) || (i >= l.DataAt && i < l.DataAt + l.DataSize);
            if (!kb[i] && !data) { d[i] = e[i]; kb[i] = true; }
        }
        if (map.Length != l.Bones) throw new InvalidDataException(spec + ": " + l.Bones + " bones");
        for (int b = 0; b < l.Bones; b++)
            for (int r = 0; r < 4; r++)
                for (int c = 0; c < 4; c++)
                {
                    float v = BitConverter.ToSingle(e, l.BindAt + 64 * map[b] + 4 * (4 * r + c)) * (r < 3 ? n[r] : 1) * (c == 0 ? -1 : 1);
                    Array.Copy(BitConverter.GetBytes(v), 0, d, l.BindAt + 64 * b + 4 * (4 * r + c), 4);
                }
        for (int sm = 0; sm < l.Subs; sm++)
            Array.Copy(d, d.Length - 28, d, l.SubAt + 44 * sm + 20, 24);
        if (opt.ContainsKey("tris"))
            MirrorTriangles(d, e, l, kb);
        return HoleBytes(d, kb, spec, name);
    }

    /// `tris=from`: the lost index buffer from the readable mesh's triangles, its vertices matched to
    /// the partial's (position mirrored, normal mirrored, uv: each readable vertex to the nearest
    /// partial one, one to one, the closest pairs first), the winding reversed (a mirror image).
    static void MirrorTriangles(byte[] d, byte[] e, MeshLayout l, bool[] kb)
    {
        Func<byte[], int, int, float[]> channel = (b, c, v) =>
        {
            int s = b[l.ChanAt + 4 * c], off = b[l.ChanAt + 4 * c + 1], dim = b[l.ChanAt + 4 * c + 3];
            int so = BitConverter.ToInt32(b, l.StreamAt + 12 * s + 4), stride = b[l.StreamAt + 12 * s + 8];
            return Enumerable.Range(0, dim).Select(k => BitConverter.ToSingle(b, l.DataAt + so + v * stride + off + 4 * k)).ToArray();
        };
        int n = l.Vertices;
        var feat = new Func<byte[], bool, double[][]>((b, mirror) => Enumerable.Range(0, n).Select(v =>
        {
            var p = channel(b, 0, v); var nm = channel(b, 1, v); var uv = channel(b, 3, v);
            float sx = mirror ? -1 : 1;
            return new double[] { sx * p[0], p[1], p[2], 2 * sx * nm[0], 2 * nm[1], 2 * nm[2], 20 * uv[0], 20 * uv[1] };
        }).ToArray());
        var to = feat(d, false); var from = feat(e, true);
        var pairs = new List<Tuple<double, int, int>>();
        for (int j = 0; j < n; j++)
        {
            var best = Enumerable.Range(0, n).Select(i => Tuple.Create(Math.Sqrt(Enumerable.Range(0, 3).Sum(k => (to[i][k] - from[j][k]) * (to[i][k] - from[j][k])))
                + Math.Sqrt(Enumerable.Range(3, 3).Sum(k => (to[i][k] - from[j][k]) * (to[i][k] - from[j][k])))
                + Math.Sqrt(Enumerable.Range(6, 2).Sum(k => (to[i][k] - from[j][k]) * (to[i][k] - from[j][k]))), i, j)).OrderBy(t => t.Item1).Take(6);
            pairs.AddRange(best);
        }
        var map = Enumerable.Repeat(-1, n).ToArray(); var used = new bool[n];
        foreach (var t in pairs.OrderBy(t => t.Item1))
            if (map[t.Item3] < 0 && !used[t.Item2]) { map[t.Item3] = t.Item2; used[t.Item2] = true; }
        if (map.Contains(-1)) throw new InvalidDataException("mirror: vertices left unmatched");
        for (int t = 0; t < l.Ib / 2; t += 3)
            for (int k = 0; k < 3; k++)
            {
                int src = BitConverter.ToUInt16(e, l.IbAt + 2 * (t + (k == 0 ? 0 : 3 - k)));
                Array.Copy(BitConverter.GetBytes((ushort)map[src]), 0, d, l.IbAt + 2 * (t + k), 2);
                kb[l.IbAt + 2 * (t + k)] = kb[l.IbAt + 2 * (t + k) + 1] = true;
            }
    }

    /// The triangles of a mesh some of whose blocks are unknown (`kb`), as `holes` rows keep them.
    static byte[] HoleBytes(byte[] d, bool[] kb, string spec, string name)
    {
        var f = spec.Split(':');
        Func<int, int, bool> known = (a, n) => { for (int j = a; j < a + n; j++) if (j >= d.Length || !kb[j]) return false; return true; };
        int at = 0;
        Func<string, int, int> need = (what, n) => { if (!known(at, n)) throw new InvalidDataException(spec + ": " + what + " not known (at " + at + ")"); int r = at; at += n; return r; };
        Func<string, int> i32 = what => BitConverter.ToInt32(d, need(what, 4));
        int nameLength = i32("name"); need("name", (nameLength + 3) / 4 * 4);
        int body = at;
        int subs = i32("sub-mesh count");
        int subAt = need("sub-meshes", subs * 44);
        for (int i = 0; i < 4; i++) if (i32("blend shapes") != 0) throw new InvalidDataException(spec + ": blend shapes");
        int bones = i32("bind poses"); need("bind poses", bones * 64);
        int hashes = i32("bone hashes"); need("bone hashes", hashes * 4 + 4);
        int flags = need("flags", 8);
        if (d[flags] != 0) throw new InvalidDataException(spec + ": compressed");
        int ib = i32("index buffer size"), ibAt = at; at += (ib + 3) / 4 * 4;
        if (bones == 0) StaticLayout(d, kb, spec, subs, subAt, at);
        int skins = i32("skin count"), skinAt = at; at += skins * 32;
        i32("channels mask");
        int vertices = i32("vertex count");
        int channels = i32("channel count"), channelAt = need("channels", channels * 4);
        int streams = i32("stream count"), streamAt = need("streams", streams * 12);
        int dataSize = i32("vertex data size"), dataAt = at; at += (dataSize + 3) / 4 * 4;
        if (bones == 0)      // what follows the vertices of a mesh with no bone: all 0 but its bounds
            for (int i = 0; i < d.Length - at; i++)
                if (!kb[at + i] && d.Length - at == 200 && i < 172) { d[at + i] = 0; kb[at + i] = true; }
        need("tail", d.Length - at);
        if (bones == 1)
            for (int v = 0; v < skins; v++)
            {
                for (int k = 0; k < 8; k++) Array.Copy(BitConverter.GetBytes(k == 0 ? 1f : 0f), 0, d, skinAt + 32 * v + 4 * k, 4);
                for (int j = 0; j < 32; j++) kb[skinAt + 32 * v + j] = true;
            }
        var vertexKnown = new bool[vertices];
        // with no bone and one stream: a vertex is good with its position and its UV; a normal
        // or a tangent not known is made below, from the triangles
        int uvAt = bones == 0 && channels == 6 && d[streamAt + 12 * 1 + 8] == 0 && d[channelAt + 3] == 3 && d[channelAt + 15] == 2 ? d[channelAt + 13] : -1;
        int vertexSize = d[streamAt + 8];
        for (int v = 0; v < vertices; v++)
        {
            bool k = true;
            if (uvAt > 0)
            {
                vertexKnown[v] = known(dataAt + v * vertexSize, 12) && known(dataAt + v * vertexSize + uvAt, 8);
                continue;
            }
            for (int s = 0; s < streams && k; s++)
            {
                int offset = BitConverter.ToInt32(d, streamAt + 12 * s + 4), stride = d[streamAt + 12 * s + 8];
                if (stride != 0) k = known(dataAt + offset + v * stride, stride);
            }
            if (bones > 1 && k && skins > 0) k = known(skinAt + 32 * v, 32);
            vertexKnown[v] = k;
        }
        int kept = 0, total = 0;
        for (int sm = 0; sm < subs; sm++)
        {
            int first = BitConverter.ToInt32(d, subAt + 44 * sm) / 2, count = BitConverter.ToInt32(d, subAt + 44 * sm + 4);
            int topology = BitConverter.ToInt32(d, subAt + 44 * sm + 8), firstVertex = BitConverter.ToInt32(d, subAt + 44 * sm + 12);
            if (topology != 0) throw new InvalidDataException(spec + ": sub-mesh " + sm + " not triangles");
            var tri = new List<int>();
            int anchor = -1;
            for (int t = first; t < first + count; t += 3)
            {
                total++;
                bool ok = known(ibAt + 2 * t, 6);
                for (int k = 0; k < 3 && ok; k++) { int v = BitConverter.ToUInt16(d, ibAt + 2 * (t + k)); ok = v < vertices && vertexKnown[v]; }
                if (ok) { kept++; if (anchor < 0) anchor = BitConverter.ToUInt16(d, ibAt + 2 * t); }
                else tri.Add(t);
            }
            if (anchor < 0) anchor = firstVertex;
            foreach (int t in tri)
                for (int k = 0; k < 3; k++) Array.Copy(BitConverter.GetBytes((ushort)anchor), 0, d, ibAt + 2 * (t + k), 2);
        }
        if (uvAt > 0) MissingNormals(d, known, vertexKnown, ibAt, ib, dataAt, vertexSize);
        Console.WriteLine("{0}: {1} ({2} of {3} triangles known, {4} vertices)", name, f[0] + ":" + f[1], kept, total, vertices);
        return new Writer().Str(name).Raw(d.Skip(body).ToArray()).Bytes();
    }

    /// Normals and tangents not known, of vertices whose position is: the normal from the triangles
    /// around the vertex, the tangent any direction across it; the other bytes not known, 0.
    static void MissingNormals(byte[] d, Func<int, int, bool> known, bool[] vertexKnown, int ibAt, int ib, int dataAt, int size)
    {
        int n = vertexKnown.Length;
        var sum = new double[n * 3];
        Func<int, int, float> p = (v, k) => BitConverter.ToSingle(d, dataAt + v * size + 4 * k);
        for (int t = 0; t + 6 <= ib; t += 6)
        {
            int a = BitConverter.ToUInt16(d, ibAt + t), b = BitConverter.ToUInt16(d, ibAt + t + 2), c = BitConverter.ToUInt16(d, ibAt + t + 4);
            if (a >= n || b >= n || c >= n || a == b || b == c || a == c || !vertexKnown[a] || !vertexKnown[b] || !vertexKnown[c]) continue;
            double ux = p(b, 0) - p(a, 0), uy = p(b, 1) - p(a, 1), uz = p(b, 2) - p(a, 2);
            double wx = p(c, 0) - p(a, 0), wy = p(c, 1) - p(a, 1), wz = p(c, 2) - p(a, 2);
            double nx = uy * wz - uz * wy, ny = uz * wx - ux * wz, nz = ux * wy - uy * wx;
            foreach (int v in new[] { a, b, c }) { sum[3 * v] += nx; sum[3 * v + 1] += ny; sum[3 * v + 2] += nz; }
        }
        int tangentAt = size - 16;
        for (int v = 0; v < n; v++)
        {
            int at = dataAt + v * size;
            bool normal = known(at + 12, 12), tangent = known(at + tangentAt, 16);
            if (normal && tangent) continue;
            double x, y, z;
            if (normal) { x = p(v, 3); y = p(v, 4); z = p(v, 5); }
            else
            {
                x = sum[3 * v]; y = sum[3 * v + 1]; z = sum[3 * v + 2];
                double l = Math.Sqrt(x * x + y * y + z * z);
                if (l < 1e-12) { x = 0; y = 1; z = 0; } else { x /= l; y /= l; z /= l; }
                Put(d, at + 12, x, y, z);
            }
            if (tangent) continue;
            double tx = Math.Abs(y) < 0.9 ? z : 0, ty = Math.Abs(y) < 0.9 ? 0 : -z, tz = Math.Abs(y) < 0.9 ? -x : y;
            double m = Math.Sqrt(tx * tx + ty * ty + tz * tz);
            if (m < 1e-9) { tx = 1; ty = tz = 0; m = 1; }
            Put(d, at + tangentAt, tx / m, ty / m, tz / m, 1);
        }
    }

    static void Put(byte[] d, int at, params double[] values)
    {
        for (int i = 0; i < values.Length; i++) Array.Copy(BitConverter.GetBytes((float)values[i]), 0, d, at + 4 * i, 4);
    }

    /// The 96 bytes between a mesh's indices and its vertices, where not known, for a mesh with
    /// no bone: no skin, the vertex count its sub-meshes end at, one stream whose size the
    /// object's length leaves (what follows the vertices of such a mesh is of a fixed length),
    /// position, normal, UV, maybe UV2, tangent.
    static void StaticLayout(byte[] d, bool[] kb, string spec, int subs, int subAt, int at)
    {
        const int header = 96, tail = 200;
        bool whole = true;
        for (int i = at; i < at + header && whole; i++) whole = kb[i];
        if (whole) return;
        int vertices = 0;
        for (int i = 0; i < subs; i++)
            vertices = Math.Max(vertices, BitConverter.ToInt32(d, subAt + 44 * i + 12) + BitConverter.ToInt32(d, subAt + 44 * i + 16));
        int size = d.Length - at - header - tail;
        int stride = size / vertices;
        if (stride * vertices != size || (stride != 48 && stride != 56))
            throw new InvalidDataException(spec + ": " + vertices + " vertices in " + size + " bytes");
        bool uv2 = stride == 56;
        var w = new Writer().Int(0).Int(uv2 ? 59 : 43).Int(vertices).Int(6)
            .Raw(new byte[] { 0, 0, 0, 3, 0, 12, 0, 3, 0, 0, 0, 0, 0, 24, 0, 2, 0, (byte)(uv2 ? 32 : 0), 0, (byte)(uv2 ? 2 : 0), 0, (byte)(uv2 ? 40 : 32), 0, 4 })
            .Int(4).Int(uv2 ? 59 : 43).Int(0).Int(stride);
        for (int i = 0; i < 9; i++) w.Int(0);
        var h = w.Int(size).Bytes();
        for (int i = 0; i < header; i++)
        {
            if (kb[at + i] && d[at + i] != h[i])
                throw new InvalidDataException(spec + ": layout byte " + i + " is " + d[at + i] + ", not " + h[i]);
            d[at + i] = h[i]; kb[at + i] = true;
        }
    }

    /// A `partialmesh` row: a whole mesh of a partial decode under another name and path ID.
    static byte[] PartialMesh(string spec, string name)
    {
        var f = spec.Split(':');
        Func<int, int, bool> known;
        var d = PartialObject(f[0], long.Parse(f[1]), out known);
        if (d == null || !known(0, d.Length))
            throw new InvalidDataException(spec + ": not whole in the partial decode (build.sh's partials folder)");
        int rest = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        return new Writer().Str(name).Bytes().Concat(d.Skip(rest)).ToArray();
    }
}

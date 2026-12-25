// Monster Eye 5D: the runs of vertices a partial decode's meshes lost, from the meshes' own repeats
// (docs/IMPLEMENTATION.md, Monster Eye 5D).
//
// Chinatown's houses are made of the same windows, balconies, doors and tiles many times over, and
// most of their index buffers are whole: a mesh is a sequence of small connected parts, and a lost
// run of parts nearly always follows (or precedes) known ones in an order found elsewhere, in the
// same house or another one. The move that puts the other place's known neighbours on this one's
// puts its next parts where the lost ones were. A copy is taken only while the parts' triangles
// agree and enough neighbours fall in place.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;

public static partial class MonsterEyeRebuild
{
    /// One mesh of a partial decode as parts in vertex order.
    sealed class Parts
    {
        public string Key; public byte[] D; public bool[] Kb; public MeshLayout L; public int Stride;
        public int[] First, Count, Sig; public bool[] Known; public double[][] P, N; public Dictionary<int, List<int[]>> Tris;
        public int Vertices { get { return L.Vertices; } }
    }

    static List<Parts> partsPool; static Dictionary<string, int> partSigs;
    const int MendContext = 5;          // parts that must agree before a lost one
    const double MendSlack = 0.012;     // metres

    static Parts ReadParts(string key, byte[] d, bool[] kb)
    {
        MeshLayout l;
        try
        {
            int body = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4, subs = BitConverter.ToInt32(d, body), at = body + 4 + subs * 44 + 16;
            if (BitConverter.ToInt32(d, at) == 0) { at += 4; at += 4 + 4 * BitConverter.ToInt32(d, at) + 4 + 8; StaticLayout(d, kb, key, subs, body + 4, at + 4 + (BitConverter.ToInt32(d, at) + 3) / 4 * 4); }
            l = LayoutOf(d);
        } catch (Exception) { return null; }
        if (l.Bones != 0 || l.Vertices <= 0 || l.Vertices > 65535 || l.DataAt + l.DataSize > d.Length || l.Ib > d.Length) return null;
        int stride = d[l.StreamAt + 8];
        if (stride < 32 || l.DataSize < stride * l.Vertices) return null;
        var m = new Parts { Key = key, D = d, Kb = kb, L = l, Stride = stride };
        int n = l.Vertices; var up = Enumerable.Range(0, n).ToArray();
        Func<int, int> root = null; root = a => { while (up[a] != a) a = up[a] = up[up[a]]; return a; };
        var tris = new List<int[]>();
        for (int t = 0; t + 6 <= l.Ib; t += 6)
        {
            bool ok = true; for (int j = 0; j < 6; j++) ok &= kb[l.IbAt + t + j];
            if (!ok) continue;
            var v = new[] { (int)BitConverter.ToUInt16(d, l.IbAt + t), (int)BitConverter.ToUInt16(d, l.IbAt + t + 2), (int)BitConverter.ToUInt16(d, l.IbAt + t + 4) };
            if (v.Max() >= n || v[0] == v[1] || v[1] == v[2] || v[0] == v[2]) continue;
            tris.Add(v);
            int r0 = root(v[0]), r1 = root(v[1]), r2 = root(v[2]), r = Math.Min(r0, Math.Min(r1, r2)); up[r0] = up[r1] = up[r2] = r;
        }
        var by = tris.GroupBy(t => root(t[0])).OrderBy(g => g.Key).ToList();
        m.P = new double[n][]; m.N = new double[n][];
        for (int v = 0; v < n; v++) ReadVertex(m, v);
        m.First = new int[by.Count]; m.Count = new int[by.Count]; m.Sig = new int[by.Count]; m.Known = new bool[by.Count];
        for (int c = 0; c < by.Count; c++)
        {
            int first = by[c].Key, last = by[c].Max(t => t.Max());
            var s = new StringBuilder(); s.Append(last - first);
            foreach (var t in by[c].Select(t => { int k = Array.IndexOf(t, t.Min()); return new[] { t[k] - first, t[(k + 1) % 3] - first, t[(k + 2) % 3] - first }; }).OrderBy(t => t[0]).ThenBy(t => t[1]).ThenBy(t => t[2]))
                s.Append(';').Append(t[0]).Append(',').Append(t[1]).Append(',').Append(t[2]);
            int id; string text = s.ToString();
            if (!partSigs.TryGetValue(text, out id)) partSigs[text] = id = partSigs.Count;
            m.First[c] = first; m.Count[c] = last - first + 1; m.Sig[c] = id;
            m.Known[c] = Enumerable.Range(first, m.Count[c]).All(v => m.P[v] != null && m.N[v] != null);
        }
        return m;
    }

    static void ReadVertex(Parts m, int v)
    {
        int at = m.L.DataAt + v * m.Stride; bool p = true, nk = true;
        for (int j = 0; j < 12; j++) { p &= m.Kb[at + j]; nk &= m.Kb[at + 12 + j]; }
        for (int j = 24; j < 32; j++) nk &= m.Kb[at + j];
        Func<int, double[]> f = o => new double[] { BitConverter.ToSingle(m.D, at + o), BitConverter.ToSingle(m.D, at + o + 4), BitConverter.ToSingle(m.D, at + o + 8) };
        m.P[v] = p ? f(0) : null; m.N[v] = nk ? f(12) : null;
    }

    static bool Near(double[] a, double[] b, double e) { return Math.Abs(a[0] - b[0]) < e && Math.Abs(a[1] - b[1]) < e && Math.Abs(a[2] - b[2]) < e; }

    /// The move (3x4) taking part `b` of `from` onto part `a` of `to`: their first edge and normal.
    static double[] PartMove(Parts from, int b, Parts to, int a)
    {
        int fb = from.First[b], fa = to.First[a], n = to.Count[a], far = -1; double best = 1e-3;
        for (int i = 1; i < n; i++) { double x = Len(Sub(to.P[fa + i], to.P[fa])); if (x > best) { best = x; far = i; } }
        if (far < 0) return null;
        Func<Parts, int, double[][]> frame = (m, f) =>
        {
            var u = Sub(m.P[f + far], m.P[f]); double l = Len(u); if (l < 1e-6) return null;
            u = Scale(u, 1 / l); var w = m.N[f]; w = Sub(w, Scale(u, Dot(w, u))); double k = Len(w);
            if (k < 0.2) return null;
            w = Scale(w, 1 / k); return new[] { u, w, Cross(u, w) };
        };
        var A = frame(to, fa); var B = frame(from, fb);
        if (A == null || B == null) return null;
        var r = new double[12];
        for (int i = 0; i < 3; i++) for (int j = 0; j < 3; j++) r[i * 4 + j] = A[0][i] * B[0][j] + A[1][i] * B[1][j] + A[2][i] * B[2][j];
        for (int i = 0; i < 3; i++) r[i * 4 + 3] = to.P[fa][i] - (r[i * 4] * from.P[fb][0] + r[i * 4 + 1] * from.P[fb][1] + r[i * 4 + 2] * from.P[fb][2]);
        return r;
    }

    static double[] MovePoint(double[] r, double[] p) { return new[] { r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3], r[4] * p[0] + r[5] * p[1] + r[6] * p[2] + r[7], r[8] * p[0] + r[9] * p[1] + r[10] * p[2] + r[11] }; }
    static double[] MoveDir(double[] r, double[] p) { return new[] { r[0] * p[0] + r[1] * p[1] + r[2] * p[2], r[4] * p[0] + r[5] * p[1] + r[6] * p[2], r[8] * p[0] + r[9] * p[1] + r[10] * p[2] }; }

    /// Whether part `b` of `from`, moved, agrees with what is known of part `a` of `to`.
    static bool PartFits(double[] r, Parts from, int b, Parts to, int a)
    {
        if (from.Sig[b] != to.Sig[a]) return false;
        for (int i = 0; i < to.Count[a]; i++)
        {
            var p = to.P[to.First[a] + i]; var q = from.P[from.First[b] + i];
            if (p != null && q != null && !Near(MovePoint(r, q), p, MendSlack)) return false;
            var n = to.N[to.First[a] + i]; var o = from.N[from.First[b] + i];
            if (n != null && o != null && !Near(MoveDir(r, o), n, 0.05)) return false;
        }
        return true;
    }

    sealed class Copy { public Parts From; public int At; public double[] Move; public int Agree, Verts, Reach, Beyond, Rival; public double Spread; }

    /// The best place to copy part `a` from, its known neighbours on the side `-dir`.
    static Copy FindCopy(Parts to, int a, int dir, Dictionary<long, List<int[]>> index)
    {
        int near = a - dir; if (near < 0 || near >= to.Sig.Length || !to.Known[near]) return null;
        List<int[]> at;
        if (!index.TryGetValue(((long)(to.Sig[a] + 1) << 32 | (uint)to.Sig[near]) * dir, out at)) return null;
        Copy best = null; var all = new List<Copy>();
        foreach (var c in at)
        {
            var from = partsPool[c[0]]; int b = c[1], nb = b - dir;
            if (from == to && b == a || !from.Known[b] || !from.Known[nb]) continue;
            var r = PartMove(from, nb, to, near);
            if (r == null || !PartFits(r, from, b, to, a)) continue;
            var k = new Copy { From = from, At = b, Move = r };
            double[] lo = { 1e9, 1e9, 1e9 }, hi = { -1e9, -1e9, -1e9 };
            for (int i = near, j = nb, gap = 0; i >= 0 && j >= 0 && i < to.Sig.Length && j < from.Sig.Length && k.Agree < 60; i -= dir, j -= dir)
            {
                if (!PartFits(r, from, j, to, i)) break;
                if (!to.Known[i] || !from.Known[j]) { if (++gap > 40) break; continue; }
                k.Agree++; k.Verts += to.Count[i];
                for (int v = 0; v < to.Count[i]; v++) for (int x = 0; x < 3; x++) { double q = to.P[to.First[i] + v][x]; lo[x] = Math.Min(lo[x], q); hi[x] = Math.Max(hi[x], q); }
            }
            k.Spread = hi[0] - lo[0] + hi[1] - lo[1] + hi[2] - lo[2];
            // how far it goes on, and what it meets after the lost run
            for (int i = a, j = b; i >= 0 && j >= 0 && i < to.Sig.Length && j < from.Sig.Length && k.Beyond < 20; i += dir, j += dir)
            {
                if (!PartFits(r, from, j, to, i)) break;
                k.Reach++; if (to.Known[i] && from.Known[j]) k.Beyond++;
            }
            if (k.Agree + k.Beyond < MendContext) continue;
            all.Add(k);
            if (best == null || k.Agree + 2 * k.Beyond > best.Agree + 2 * best.Beyond || k.Agree + 2 * k.Beyond == best.Agree + 2 * best.Beyond && k.Reach > best.Reach) best = k;
        }
        if (best != null)
        {
            Func<Copy, double[]> put = k => MovePoint(k.Move, k.From.P[k.From.First[k.At] + to.Count[a] - 1]);
            var here = put(best);
            foreach (var k in all) if (k.Agree + 2 * k.Beyond > best.Rival && !Near(put(k), here, 0.03)) best.Rival = k.Agree + 2 * k.Beyond;
        }
        return best;
    }

    /// Whether a copied part lies in the mesh's own bounds (its header's).
    static bool Inside(Copy k, int b, Parts to)
    {
        int at = to.L.SubAt + 20;       // the first sub-mesh's bounds: centre, half size
        if (to.L.Subs != 1) at = -1;
        if (at < 0) return true;
        for (int i = 0; i < k.From.Count[b]; i++)
        {
            var p = MovePoint(k.Move, k.From.P[k.From.First[b] + i]);
            for (int x = 0; x < 3; x++) if (Math.Abs(p[x] - BitConverter.ToSingle(to.D, at + 4 * x)) > BitConverter.ToSingle(to.D, at + 12 + 4 * x) + 0.05) return false;
        }
        return true;
    }

    static void PutPart(Copy k, int b, Parts to, int a)
    {
        for (int i = 0; i < to.Count[a]; i++)
        {
            int s = k.From.L.DataAt + (k.From.First[b] + i) * k.From.Stride, t = to.L.DataAt + (to.First[a] + i) * to.Stride;
            var p = MovePoint(k.Move, k.From.P[k.From.First[b] + i]); var n = MoveDir(k.Move, k.From.N[k.From.First[b] + i]);
            var v = new byte[to.Stride];
            Array.Copy(k.From.D, s, v, 0, Math.Min(to.Stride, k.From.Stride));
            for (int x = 0; x < 3; x++) { Array.Copy(BitConverter.GetBytes((float)p[x]), 0, v, 4 * x, 4); Array.Copy(BitConverter.GetBytes((float)n[x]), 0, v, 12 + 4 * x, 4); }
            int ta = to.Stride - 16, sa = k.From.Stride - 16;
            var g = MoveDir(k.Move, new double[] { BitConverter.ToSingle(k.From.D, s + sa), BitConverter.ToSingle(k.From.D, s + sa + 4), BitConverter.ToSingle(k.From.D, s + sa + 8) });
            for (int x = 0; x < 3; x++) Array.Copy(BitConverter.GetBytes((float)g[x]), 0, v, ta + 4 * x, 4);
            Array.Copy(k.From.D, s + sa + 12, v, ta + 12, 4);
            for (int j = 0; j < to.Stride; j++) if (!to.Kb[t + j]) { to.D[t + j] = v[j]; to.Kb[t + j] = true; }
            ReadVertex(to, to.First[a] + i);
        }
        to.Known[a] = true;
    }

    static Dictionary<long, List<int[]>> PartIndex()
    {
        var index = new Dictionary<long, List<int[]>>();
        for (int m = 0; m < partsPool.Count; m++)
            for (int c = 0; c < partsPool[m].Sig.Length; c++)
                foreach (int dir in new[] { 1, -1 })
                {
                    if (c - dir < 0 || c - dir >= partsPool[m].Sig.Length) continue;
                    long key = ((long)(partsPool[m].Sig[c] + 1) << 32 | (uint)partsPool[m].Sig[c - dir]) * dir;
                    List<int[]> l; if (!index.TryGetValue(key, out l)) index[key] = l = new List<int[]>();
                    l.Add(new[] { m, c });
                }
        return index;
    }

    /// Fills what it can of one mesh; the number of parts filled.
    static Dictionary<int, int> how = new Dictionary<int, int>();
    static int MendParts(Parts m, Dictionary<long, List<int[]>> index)
    {
        int filled = 0; how.Clear(); int[] steps = { 1000, 24, 12, 8, MendContext, 20 }; int step = 0;
        for (int pass = 0; pass < 60; pass++)
        {
            int before = filled;
            for (int a = 0; a < m.Sig.Length; a++)
            {
                if (m.Known[a] || a == 0 || !m.Known[a - 1]) continue;
                int e = a; while (e < m.Sig.Length && !m.Known[e]) e++;
                var l = FindCopy(m, a, 1, index); var r = e < m.Sig.Length ? FindCopy(m, e - 1, -1, index) : null;
                int enough = steps[step];
                // first the runs a copy spans, meeting the known parts after them; then those one
                // side tells, the surest first
                Func<Copy, int> score = c => c == null ? -1 : c.Beyond >= 3 && c.Reach >= e - a + 3 ? 1000 + c.Agree + c.Beyond : step < 5 && c.Rival * 5 > (c.Agree + 2 * c.Beyond) * 4 ? 0 : c.Agree + 2 * c.Beyond;
                if (Math.Max(score(l), score(r)) < enough) { a = e - 1; continue; }
                bool left = score(l) >= score(r); var k = left ? l : r; int dir = left ? 1 : -1;
                for (int i = left ? a : e - 1, j = k.At; i >= a && i < e && j >= 0 && j < k.From.Sig.Length; i += dir, j += dir)
                {
                    if (!k.From.Known[j] || !PartFits(k.Move, k.From, j, m, i) || !Inside(k, j, m)) break;
                    PutPart(k, j, m, i); filled++; how[i] = Math.Min(1000, score(k));
                }
                a = Math.Max(a, e - 1);
            }
            if (filled == before && ++step == steps.Length) break;
        }
        return filled;
    }

    /// The pool of parts: every mesh of the partial decodes in lost-objects.tsv, mended together.
    static void ReadPool(IEnumerable<string[]> rows)
    {
        partsPool = new List<Parts>(); partSigs = new Dictionary<string, int>();
        var seen = new HashSet<string>();
        foreach (var c in rows)
        {
            if (c.Length < 4 || c[2] != "mesh" || !c[3].StartsWith("carved:") && !c[3].StartsWith("gate:") && !c[3].StartsWith("tower:") && !c[3].StartsWith("house:") && !c[3].StartsWith("corner:")) continue;
            var f = c[3].Split(':'); string key = f[1] + ":" + f[2];
            if (!seen.Add(key) || !PartialRaw(f[1])) continue;
            int at = int.Parse(f[2]), n = int.Parse(f[3]);
            var d = new byte[n]; var kb = new bool[n];
            Array.Copy(partialBytes, at, d, 0, n);
            for (int i = 0; i < n; i++) kb[i] = partialMask[(at + i) / 16] == 1;
            var m = ReadParts(key, d, kb);
            if (m != null) partsPool.Add(m);
        }
    }

    static void MendAll(IEnumerable<string[]> rows)
    {
        ReadPool(rows);
        MendRound();
        // the parts the triangles found make are neighbours too
        for (int i = 0; i < partsPool.Count; i++)
        {
            var m = partsPool[i];
            if (MendTriangles(m, partShapes) > 0) partsPool[i] = ReadParts(m.Key, m.D, m.Kb);
        }
        MendRound();
        foreach (var m in partsPool) MendTriangles(m, partShapes);
    }

    static Dictionary<long, List<int[]>> partShapes;

    static void MendRound()
    {
        var index = PartIndex();
        for (int round = 0; round < 3; round++)
        {
            int all = 0;
            foreach (var m in partsPool)
            {
                int lost = m.Known.Count(k => !k); if (lost == 0) continue;
                int got = MendParts(m, index); all += got;
                if (got > 0) Console.WriteLine("mended {0}: {1} of {2} lost parts from their repeats", m.Key, got, lost);
            }
            if (all == 0) break;
        }
        partShapes = new Dictionary<long, List<int[]>>();
        for (int i = 0; i < partsPool.Count; i++)
        {
            var m = partsPool[i]; m.Tris = null; var seen = new HashSet<string>();
            for (int c = 0; c < m.Sig.Length; c++)
            {
                if (!m.Known[c] || m.Count[c] < 3 || !seen.Add(m.Sig[c] + ":" + string.Join(",", Enumerable.Range(0, Math.Min(8, m.Count[c]) - 1).Select(k => Edge(m, m.First[c] + k))))) continue;
                long key = (long)Edge(m, m.First[c]) << 32 | (uint)Edge(m, m.First[c] + 1);
                List<int[]> l; if (!partShapes.TryGetValue(key, out l)) partShapes[key] = l = new List<int[]>();
                l.Add(new[] { i, c });
            }
        }
        foreach (var m in partsPool) PartTriangles(m, 0);
    }

    /// Triangles for the known vertices no known triangle uses (an index buffer's lost runs): vertices
    /// in a row spaced as those of a part known elsewhere get its triangles; those left, four of
    /// one plane and normal in a row are a flat face. They take the lost triangles' places.
    static int MendTriangles(Parts m, Dictionary<long, List<int[]>> shapes)
    {
        int n = m.Vertices; var used = new bool[n]; var slots = new Queue<int>();
        for (int t = 0; t + 6 <= m.L.Ib; t += 6)
        {
            bool ok = true; for (int j = 0; j < 6; j++) ok &= m.Kb[m.L.IbAt + t + j];
            if (!ok) { slots.Enqueue(t); continue; }
            for (int j = 0; j < 3; j++) { int v = BitConverter.ToUInt16(m.D, m.L.IbAt + t + 2 * j); if (v < n) used[v] = true; }
        }
        if (slots.Count < 20) return 0;
        int all = slots.Count, parts = 0, flats = 0;
        Action<int, int, int> put = (a, b, c) =>
        {
            if (slots.Count == 0) return;
            int t = m.L.IbAt + slots.Dequeue(); int j = 0;
            foreach (int v in new[] { a, b, c }) { Array.Copy(BitConverter.GetBytes((ushort)v), 0, m.D, t + 2 * j, 2); m.Kb[t + 2 * j] = m.Kb[t + 2 * j + 1] = true; j++; }
        };
        Func<int, bool> free = v => v < n && !used[v] && m.P[v] != null;
        for (int v = 0; v < n; v++)
        {
            if (!free(v) || !free(v + 1) || !free(v + 2)) continue;
            Parts bf = null; int bp = -1;
            int e0 = Edge(m, v), e1 = Edge(m, v + 1);
            for (int d0 = -1; d0 <= 1; d0++)
                for (int d1 = -1; d1 <= 1; d1++)
                {
                    List<int[]> l; if (!shapes.TryGetValue((long)(e0 + d0) << 32 | (uint)(e1 + d1), out l)) continue;
                    foreach (var c in l)
                    {
                        var f = partsPool[c[0]]; int q = c[1], k = f.Count[q];
                        if (bf != null && k <= bf.Count[bp]) continue;
                        bool ok = true;
                        for (int i = 0; i < k && ok; i++)
                        {
                            ok = free(v + i);
                            if (ok && i > 0) ok = Math.Abs(Len(Sub(m.P[v + i], m.P[v])) - Len(Sub(f.P[f.First[q] + i], f.P[f.First[q]]))) < 0.004
                                && Math.Abs(Len(Sub(m.P[v + i], m.P[v + i - 1])) - Len(Sub(f.P[f.First[q] + i], f.P[f.First[q] + i - 1]))) < 0.004;
                            if (ok && i > 0 && m.N[v] != null && m.N[v + i] != null) ok = Math.Abs(Dot(m.N[v], m.N[v + i]) - Dot(f.N[f.First[q]], f.N[f.First[q] + i])) < 0.02;
                        }
                        if (ok) { bf = f; bp = q; }
                    }
                }
            if (bf == null) continue;
            foreach (var t in PartTriangles(bf, bp)) put(v + t[0], v + t[1], v + t[2]);
            for (int i = 0; i < bf.Count[bp]; i++) used[v + i] = true;
            parts++; v += bf.Count[bp] - 1;
        }
        for (int v = 0; v < n; v++)
        {
            int k = 0;
            while (k < 4 && free(v + k) && m.N[v + k] != null && Dot(m.N[v + k], m.N[v]) > 0.999 && Math.Abs(Dot(Sub(m.P[v + k], m.P[v]), m.N[v])) < 0.01) k++;
            if (k < 3) continue;
            var o = Outline(Enumerable.Range(v, k).Select(i => m.P[i]).ToList(), m.N[v]);
            for (int i = 1; i + 1 < o.Count; i++)
            {
                var c = Cross(Sub(m.P[v + o[i]], m.P[v + o[0]]), Sub(m.P[v + o[i + 1]], m.P[v + o[0]]));
                if (Dot(c, m.N[v]) >= 0) put(v + o[0], v + o[i], v + o[i + 1]); else put(v + o[0], v + o[i + 1], v + o[i]);
            }
            for (int i = 0; i < k; i++) used[v + i] = true;
            flats++; v += k - 1;
        }
        Console.WriteLine("mended {0}: {1} of {2} lost triangles, {3} parts and {4} flat faces from the vertices", m.Key, all - slots.Count, all, parts, flats);
        return all - slots.Count;
    }

    static int Edge(Parts m, int v) { return (int)Math.Round(Len(Sub(m.P[v + 1], m.P[v])) * 100); }

    static List<int[]> PartTriangles(Parts m, int c)
    {
        var l = new List<int[]>(); int f = m.First[c], e = f + m.Count[c];
        List<int[]> of; if (m.Tris == null) { m.Tris = new Dictionary<int, List<int[]>>(); for (int t = 0; t + 6 <= m.L.Ib; t += 6) { bool ok = true; for (int j = 0; j < 6; j++) ok &= m.Kb[m.L.IbAt + t + j]; if (!ok) continue; var v = new[] { (int)BitConverter.ToUInt16(m.D, m.L.IbAt + t), (int)BitConverter.ToUInt16(m.D, m.L.IbAt + t + 2), (int)BitConverter.ToUInt16(m.D, m.L.IbAt + t + 4) }; int low = v.Min(), p = Array.BinarySearch(m.First, low); if (p < 0) p = ~p - 1; if (p < 0) continue; if (!m.Tris.TryGetValue(p, out of)) m.Tris[p] = of = new List<int[]>(); of.Add(v); } }
        if (m.Tris.TryGetValue(c, out of)) foreach (var v in of) if (v.All(i => i >= f && i < e)) l.Add(new[] { v[0] - f, v[1] - f, v[2] - f });
        return l;
    }

    /// `MonsterEyeRebuild.exe mend-test <partials> <lost-objects.tsv>`: how many parts come back,
    /// and how right the copies are: runs of known parts hidden, mended, compared.
    static int MendTest(string partials, string tsv)
    {
        PartialsDir = partials;
        var rows = File.ReadAllLines(tsv).Select(l => l.Split('\t')).ToList();
        ReadPool(rows);
        var index = PartIndex(); var rng = new Random(5);
        int right = 0, wrong = 0, left = 0; var tally = new SortedDictionary<int, int[]>();
        foreach (var m in partsPool.Where(m => m.Sig.Length > 300 && m.Known.Any(k => !k)))
        {
            var save = (byte[])m.D.Clone(); var kb = (bool[])m.Kb.Clone(); var was = (bool[])m.Known.Clone(); var P = (double[][])m.P.Clone();
            var hid = new List<int>();
            for (int h = 0; h < 4; h++)
            {
                int c = rng.Next(20, m.Sig.Length - 120), e = c + rng.Next(10, 100);
                for (int i = c; i < e; i++)
                {
                    if (!was[i]) continue;
                    hid.Add(i); m.Known[i] = false;
                    for (int v = m.First[i]; v < m.First[i] + m.Count[i]; v++) { for (int j = 0; j < m.Stride; j++) m.Kb[m.L.DataAt + v * m.Stride + j] = false; m.P[v] = m.N[v] = null; }
                }
            }
            MendParts(m, index);
            int ok = 0, bad = 0, un = 0;
            foreach (int i in hid.Distinct())
                if (!m.Known[i]) un++;
                else
                {
                    bool good = Enumerable.Range(m.First[i], m.Count[i]).All(v => Near(m.P[v], P[v], 0.03)); if (good) ok++; else bad++;
                    int b = how[i] / 10; if (!tally.ContainsKey(b)) tally[b] = new int[2]; tally[b][good ? 0 : 1]++;
                }
            Console.WriteLine("{0}: hidden {1}: right {2}, wrong {3}, left {4}; lost before {5} of {6}", m.Key, hid.Count, ok, bad, un, was.Count(k => !k), was.Length);
            right += ok; wrong += bad; left += un;
            Array.Copy(save, m.D, save.Length); Array.Copy(kb, m.Kb, kb.Length); Array.Copy(was, m.Known, was.Length);
            for (int v = 0; v < m.Vertices; v++) ReadVertex(m, v);
        }
        Console.WriteLine("all: right {0}, wrong {1}, left {2}", right, wrong, left);
        foreach (var t in tally) Console.WriteLine("score {0}: right {1} wrong {2}", t.Key * 10, t.Value[0], t.Value[1]);
        var lost = partsPool.ToDictionary(m => m.Key, m => m.Known.Count(k => !k));
        MendAll(rows);
        foreach (var m in partsPool) if (lost.ContainsKey(m.Key) && lost[m.Key] > 0) Console.WriteLine("{0}: lost {1} -> {2}", m.Key, lost[m.Key], m.Known.Count(k => !k));
        return 0;
    }
}

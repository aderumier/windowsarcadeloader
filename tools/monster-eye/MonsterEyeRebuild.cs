// Monster Eye 5D: rebuilds what the cabinet's disk lost to its encryption, in the game folder
// tools/monster-eye/prepare.sh made (docs/IMPLEMENTATION.md, Monster Eye 5D).
//
//   MonsterEyeRebuild.exe <game folder> <monoscripts.tsv> <shaders folder> <lost-objects.tsv> <standins folder>
//                         <damaged-objects.tsv> [<recovered-objects.tsv> <partials folder>]
//
// - sharedassets0.assets: the build's MonoScripts (every script component's link to its class).
//   Unity 4 keeps them with the first scene's assets: encrypted, so every component of every
//   scene was "missing". Rebuilt from monoscripts.tsv: each script's path ID (mainData's
//   MonoManager list) and its class, found by matching the class's serialized layout against
//   every component using it in the readable scenes; the path IDs no readable scene uses get the
//   remaining classes (AddComponent<T>() needs T's MonoScript). The first scene's other assets
//   (its prefabs, sounds, subtitles) are lost: Unity reads their references as null.
//   With them, the shaders of shaders/*.shader (each file's "path id N" comment): stand-ins,
//   fixed function ShaderLab or Direct3D 9 assembly, for the lost shaders the code finds by name
//   (Shader.Find) or the AVPro manager references; and the movie planes' quad and material
//   (see MoviePlane()).
// - mainData: its ScriptMapper (Shader.Find's name table) points each of those names at its
//   stand-in in sharedassets0.assets instead of an encrypted file or nothing. Its Root object
//   gets an AutoPlay component (reconstructed: see AddScript()).
// - level0 (Stage_Empty), level10 (Stage1-1_Cut13_battle), level111 (Stage5_Cut12) and
//   level113 (Stage5_Cut14), encrypted: an empty scene with
//   the root object the game's SceneManager finds (the scene name after its first '_'), made
//   from a readable empty scene of the same build (level51).
// - the encrypted asset files of lost-objects.tsv: stand-ins for the shaders and materials that
//   readable files reference in them (see LostFiles()).
// - every other encrypted asset file: an empty one (no objects), so references into it read
//   as null. Unity does not reject an encrypted file cleanly: loading Stage 1-2 (with the
//   encrypted sharedassets34/36/39) crashed in MeshFilter's wake-up on a corrupt mesh.
// - damaged-objects.tsv: objects of readable files that hold encrypted clusters (garbage to
//   Unity: a length_error loading Stage 4-1's Jack clip), dropped (see DamagedObjects()).
// - recovered-objects.tsv (with a partials folder): encrypted asset files written back with the
//   objects a partial decode knows whole (prefabs only whole), beside their stand-ins (see
//   RecoveredObjects(), WholePrefabs()).
//
// Unity 4.6's serialized files (version 9, type trees stripped, little-endian data).
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;

public sealed class SerializedFile
{
    public sealed class Obj
    {
        public long PathId;
        public int TypeId;
        public short ClassId;
        public ushort Destroyed;
        public byte[] Data;
    }

    public sealed class External
    {
        public byte[] Guid = new byte[16];
        public int Type;
        public string Path;
    }

    public string UnityVersion = "4.6.6f2";
    public int Platform = 5;
    public bool BigIds;
    public uint DataAlign = 4096;
    public List<Obj> Objects = new List<Obj>();
    public List<External> Externals = new List<External>();
    public string UserInfo = "";

    static uint BE(byte[] b, int at) { return (uint)(b[at] << 24 | b[at + 1] << 16 | b[at + 2] << 8 | b[at + 3]); }

    static string CString(BinaryReader r)
    {
        var bytes = new List<byte>();
        for (byte c; (c = r.ReadByte()) != 0;)
            bytes.Add(c);
        return Encoding.UTF8.GetString(bytes.ToArray());
    }

    public static SerializedFile Read(string path)
    {
        byte[] b = File.ReadAllBytes(path);
        uint metaSize = BE(b, 0), fileSize = BE(b, 4), version = BE(b, 8), dataOffset = BE(b, 12);
        if (version != 9 || fileSize != b.Length || b[16] != 0)
            throw new InvalidDataException(path + ": not a Unity 4 serialized file (encrypted?)");
        var f = new SerializedFile();
        var r = new BinaryReader(new MemoryStream(b, 20, (int)metaSize));
        f.UnityVersion = CString(r);
        f.Platform = r.ReadInt32();
        if (r.ReadInt32() != 0)
            throw new InvalidDataException(path + ": type trees present (unsupported)");
        f.BigIds = r.ReadInt32() != 0;
        int count = r.ReadInt32();
        for (int i = 0; i < count; i++)
        {
            var o = new Obj();
            o.PathId = f.BigIds ? r.ReadInt64() : r.ReadInt32();
            uint start = r.ReadUInt32(), size = r.ReadUInt32();
            o.TypeId = r.ReadInt32();
            o.ClassId = r.ReadInt16();
            o.Destroyed = r.ReadUInt16();
            o.Data = new byte[size];
            Array.Copy(b, dataOffset + start, o.Data, 0, size);
            f.Objects.Add(o);
        }
        int externals = r.ReadInt32();
        for (int i = 0; i < externals; i++)
        {
            var e = new External();
            CString(r);
            e.Guid = r.ReadBytes(16);
            e.Type = r.ReadInt32();
            e.Path = CString(r);
            f.Externals.Add(e);
        }
        f.UserInfo = CString(r);
        if (r.BaseStream.Position != metaSize)
            throw new InvalidDataException(path + ": metadata size mismatch");
        return f;
    }

    public byte[] Write()
    {
        var meta = new MemoryStream();
        var w = new BinaryWriter(meta);
        Action<string> cstr = s => { w.Write(Encoding.UTF8.GetBytes(s)); w.Write((byte)0); };
        cstr(UnityVersion);
        w.Write(Platform);
        w.Write(0);
        w.Write(BigIds ? 1 : 0);
        w.Write(Objects.Count);
        uint at = 0;
        var starts = new List<uint>();
        foreach (var o in Objects)
        {
            starts.Add(at);
            at += (uint)o.Data.Length;
            at = (at + 7) & ~7u;
        }
        for (int i = 0; i < Objects.Count; i++)
        {
            var o = Objects[i];
            if (BigIds) w.Write(o.PathId); else w.Write((int)o.PathId);
            w.Write(starts[i]);
            w.Write((uint)o.Data.Length);
            w.Write(o.TypeId);
            w.Write(o.ClassId);
            w.Write(o.Destroyed);
        }
        w.Write(Externals.Count);
        foreach (var e in Externals)
        {
            cstr("");
            w.Write(e.Guid);
            w.Write(e.Type);
            cstr(e.Path);
        }
        cstr(UserInfo);
        w.Flush();
        uint metaSize = (uint)meta.Length;
        uint dataOffset = (20 + metaSize + DataAlign - 1) / DataAlign * DataAlign;
        uint fileSize = dataOffset + (Objects.Count == 0 ? 0 : starts[starts.Count - 1] + (uint)Objects[Objects.Count - 1].Data.Length);
        var file = new byte[fileSize];
        Action<int, uint> be = (p, v) => { file[p] = (byte)(v >> 24); file[p + 1] = (byte)(v >> 16); file[p + 2] = (byte)(v >> 8); file[p + 3] = (byte)v; };
        be(0, metaSize);
        be(4, fileSize);
        be(8, 9);
        be(12, dataOffset);
        Array.Copy(meta.ToArray(), 0, file, 20, metaSize);
        for (int i = 0; i < Objects.Count; i++)
            Array.Copy(Objects[i].Data, 0, file, dataOffset + starts[i], Objects[i].Data.Length);
        return file;
    }
}

/// Unity's serialization of the plain fields (little-endian, strings 4-aligned).
sealed class Writer
{
    readonly MemoryStream s = new MemoryStream();
    readonly BinaryWriter w;
    public Writer() { w = new BinaryWriter(s); }
    public Writer Int(int v) { w.Write(v); return this; }
    public Writer UInt(uint v) { w.Write(v); return this; }
    public Writer Bool(bool v) { w.Write((byte)(v ? 1 : 0)); return this; }
    public Writer Float(float v) { w.Write(v); return this; }
    public Writer Raw(byte[] v) { w.Write(v); return this; }
    public Writer Align() { while (s.Length % 4 != 0) w.Write((byte)0); return this; }
    public Writer Str(string v)
    {
        byte[] b = Encoding.UTF8.GetBytes(v);
        w.Write(b.Length);
        w.Write(b);
        return Align();
    }
    public byte[] Bytes() { w.Flush(); return s.ToArray(); }
}

public static partial class MonsterEyeRebuild
{
    const short GameObjectClass = 1, TransformClass = 4, MaterialClass = 21, TextureClass = 28, CubemapClass = 89, MeshClass = 43, ShaderClass = 48, ScriptMapperClass = 94, MonoScriptClass = 115;

    sealed class StandIn
    {
        public long PathId;
        public string Name;
        public string Script;
    }

    /// shaders/*.shader: the ShaderLab text (comment lines dropped), its name and path ID.
    static List<StandIn> Shaders(string folder)
    {
        var list = new List<StandIn>();
        foreach (string path in Directory.GetFiles(folder, "*.shader").OrderBy(p => p, StringComparer.Ordinal))
        {
            string[] lines = File.ReadAllLines(path);
            var id = System.Text.RegularExpressions.Regex.Match(lines[0], @"path id (\d+)");
            var name = System.Text.RegularExpressions.Regex.Match(string.Join("\n", lines), "Shader \"([^\"]+)\"");
            if (!id.Success || !name.Success)
                throw new InvalidDataException(path + ": no \"path id N\" comment or Shader name");
            string script = string.Join("\n", lines.Where(l => !l.TrimStart().StartsWith("//"))) + "\n";
            list.Add(new StandIn { PathId = long.Parse(id.Groups[1].Value), Name = name.Groups[1].Value, Script = script });
        }
        return list;
    }

    /// mainData: Shader.Find's name table (ScriptMapper: count, then (PPtr<Shader>, name) each)
    /// points the stand-ins' names at them, in sharedassets0.assets.
    static void Mapper(string mainData, string output, List<StandIn> shaders, string table)
    {
        var file = SerializedFile.Read(mainData);
        file.DataAlign = BigEndian(File.ReadAllBytes(mainData), 12);
        int shared0 = file.Externals.FindIndex(e => e.Path == "sharedassets0.assets") + 1;
        if (shared0 == 0)
            throw new InvalidDataException(mainData + ": no sharedassets0.assets external");
        var mapper = file.Objects.Single(o => o.ClassId == ScriptMapperClass);
        var r = new BinaryReader(new MemoryStream(mapper.Data));
        int count = r.ReadInt32(), patched = 0;
        for (int i = 0; i < count; i++)
        {
            int pptr = (int)r.BaseStream.Position;
            r.ReadBytes(8);
            int len = r.ReadInt32();
            string name = Encoding.UTF8.GetString(r.ReadBytes(len));
            r.ReadBytes((4 - len % 4) % 4);
            var standIn = shaders.FirstOrDefault(s => s.Name == name);
            if (standIn == null)
                continue;
            BitConverter.GetBytes(shared0).CopyTo(mapper.Data, pptr);
            BitConverter.GetBytes((int)standIn.PathId).CopyTo(mapper.Data, pptr + 4);
            patched++;
        }
        bool added = AddScript(file, shared0, "Root", Script(table, "IdleStagesResources"), Script(table, "AutoPlay"));
        File.WriteAllBytes(output, file.Write());
        Console.WriteLine("mainData: {0} shader names pointed at their stand-ins{1}", patched,
            added ? ", AutoPlay added to Root" : "");
    }

    /// A class's MonoScript path ID in the table.
    static int Script(string table, string cls)
    {
        foreach (string line in File.ReadAllLines(table))
        {
            string[] c = line.Split('\t');
            if (line.Length > 0 && line[0] != '#' && c[3] == cls)
                return int.Parse(c[0]);
        }
        throw new InvalidDataException(table + ": no " + cls);
    }

    /// The pages' AutoPlay singleton (AwaitPageBase.Start) has no component in any readable
    /// scene: its scene is lost. It has no serialized fields, so it is added to the first scene's
    /// Root object (the one with IdleStagesResources, which lives as long as the attract pages):
    /// a MonoBehaviour (GameObject PPtr, enabled, script PPtr, empty name) and its entry in the
    /// object's component list (count, then (classID, PPtr) each). False if it is already there.
    static bool AddScript(SerializedFile file, int shared0, string goName, int beside, int script)
    {
        const short MonoBehaviourClass = 114;
        Func<SerializedFile.Obj, int> scriptOf = o => BitConverter.ToInt32(o.Data, 16);
        var behaviours = file.Objects.Where(o => o.ClassId == MonoBehaviourClass && BitConverter.ToInt32(o.Data, 12) == shared0).ToList();
        var host = behaviours.Where(o => scriptOf(o) == beside).ToList();
        if (host.Count != 1)
            throw new InvalidDataException("mainData: " + host.Count + " components of script " + beside);
        long goId = BitConverter.ToInt32(host[0].Data, 4);
        var go = file.Objects.Single(o => o.PathId == goId && o.ClassId == GameObjectClass);
        int components = BitConverter.ToInt32(go.Data, 0);
        int nameAt = 4 + components * 12 + 4;
        string name = Encoding.UTF8.GetString(go.Data, nameAt + 4, BitConverter.ToInt32(go.Data, nameAt));
        if (name != goName)
            throw new InvalidDataException("mainData: script " + beside + " is on " + name + ", not " + goName);
        // added by an earlier run (the object has one script in the build): the class's path ID
        // may have changed since
        var earlier = behaviours.Where(o => o != host[0] && BitConverter.ToInt32(o.Data, 4) == goId).ToList();
        if (earlier.Count > 0)
        {
            foreach (var o in earlier)
                BitConverter.GetBytes(script).CopyTo(o.Data, 16);
            return false;
        }
        long id = file.Objects.Max(o => o.PathId) + 1;
        int typeId = file.Objects.Min(o => o.TypeId) - 1;
        var data = new Writer().Int(0).Int((int)goId).Bool(true).Align().Int(shared0).Int(script).Str("").Bytes();
        file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = typeId, ClassId = MonoBehaviourClass, Data = data });
        var entry = new Writer().Int(MonoBehaviourClass).Int(0).Int((int)id).Bytes();
        int end = 4 + components * 12;
        go.Data = BitConverter.GetBytes(components + 1).Concat(go.Data.Skip(4).Take(end - 4)).Concat(entry).Concat(go.Data.Skip(end)).ToArray();
        return true;
    }

    /// An empty scene whose root object is `root`, from the empty scene `template` (a root
    /// GameObject and its Transform, the scene's settings).
    static void EmptyScene(string template, string output, string root)
    {
        var scene = SerializedFile.Read(template);
        var go = scene.Objects.Single(o => o.ClassId == GameObjectClass);
        // GameObject: components (int count, (int classID, PPtr) each), layer, name, tag, active
        var r = new BinaryReader(new MemoryStream(go.Data));
        int components = r.ReadInt32();
        r.ReadBytes(components * 12);
        r.ReadInt32();
        int nameAt = (int)r.BaseStream.Position;
        int nameLen = r.ReadInt32();
        int after = nameAt + 4 + ((nameLen + 3) & ~3);
        var name = new Writer().Str(root).Bytes();
        go.Data = go.Data.Take(nameAt).Concat(name).Concat(go.Data.Skip(after)).ToArray();
        File.WriteAllBytes(output, scene.Write());
        Console.WriteLine("{0}: an empty scene, root object {1}", Path.GetFileName(output), root);
    }

    /// The first scene's movie planes (OP, CoinPage, HowToPlay, SponsorLogoPage: a MeshFilter
    /// and MeshRenderer scaled to 1920x1080, 20 in front of its page's camera, which looks
    /// along +Z) lost their mesh (path ID 3, Resources' "builtin models/quad_center") and their
    /// material (path ID 2, AVProWindowsMediaMaterialApply puts the movie in it). Reconstructed:
    /// a unit quad centred on its origin facing -Z, made from a readable 4-vertex mesh of the
    /// build (sharedassets17's EffectPlane_2: position, normal, uv, tangent, triangles 0 1 2 and
    /// 1 0 3), and a material of the Unlit/Texture stand-in (path ID 4).
    static IEnumerable<SerializedFile.Obj> MoviePlane(string folder)
    {
        const long MaterialId = 2, MeshId = 3, UnlitTexture = 4;
        var template = SerializedFile.Read(Path.Combine(folder, "sharedassets17.assets")).Objects.Single(o => o.PathId == 67 && o.ClassId == MeshClass).Data;
        int nameEnd = 4 + ((BitConverter.ToInt32(template, 0) + 3) & ~3);
        byte[] rest = template.Skip(nameEnd).ToArray();
        // sub-meshes: count, then firstByte, indexCount, topology, firstVertex, vertexCount, AABB
        if (BitConverter.ToInt32(rest, 0) != 1 || BitConverter.ToInt32(rest, 8) != 6 || BitConverter.ToInt32(rest, 20) != 4)
            throw new InvalidDataException("sharedassets17.assets: EffectPlane_2 is not a 4-vertex quad");
        byte[] aabb = rest.Skip(24).Take(24).ToArray();
        // vertex data: a 192-byte array (4 vertices, 48 bytes each), found by its length
        var vertexAt = Enumerable.Range(0, rest.Length / 4).Select(i => i * 4).Where(p => BitConverter.ToInt32(rest, p) == 192).ToList();
        var aabbAt = Enumerable.Range(0, rest.Length - 23).Where(p => rest.Skip(p).Take(24).SequenceEqual(aabb)).ToList();
        if (vertexAt.Count != 1 || aabbAt.Count != 2)
            throw new InvalidDataException("sharedassets17.assets: EffectPlane_2's layout is not the expected one");
        // corners bottom-left, top-right, bottom-right, top-left: both triangles clockwise seen from -Z
        float[,] corners = { { -0.5f, -0.5f }, { 0.5f, 0.5f }, { 0.5f, -0.5f }, { -0.5f, 0.5f } };
        var vertices = new Writer();
        for (int i = 0; i < 4; i++)
            vertices.Float(corners[i, 0]).Float(corners[i, 1]).Float(0).Float(0).Float(0).Float(-1)
                .Float(corners[i, 0] + 0.5f).Float(corners[i, 1] + 0.5f).Float(1).Float(0).Float(0).Float(-1);
        vertices.Bytes().CopyTo(rest, vertexAt[0] + 4);
        byte[] bounds = new Writer().Float(0).Float(0).Float(0).Float(0.5f).Float(0.5f).Float(0).Bytes();
        foreach (int p in aabbAt)
            bounds.CopyTo(rest, p);
        yield return new SerializedFile.Obj { PathId = MeshId, TypeId = MeshClass, ClassId = MeshClass, Data = new Writer().Str("quad_center").Raw(rest).Bytes() };
        // Material: name, shader, keywords, render queue, then textures (name, texture, scale,
        // offset), floats and colours
        var material = new Writer().Str("Movie").Int(0).Int((int)UnlitTexture).Int(0).Int(-1)
            .Int(1).Str("_MainTex").Int(0).Int(0).Float(1).Float(1).Float(0).Float(0)
            .Int(0).Int(0).Bytes();
        yield return new SerializedFile.Obj { PathId = MaterialId, TypeId = MaterialClass, ClassId = MaterialClass, Data = material };
    }

    /// sharedassets0.assets: the MonoScripts of the table (path ID, assembly, namespace, class).
    static void Scripts(string table, List<StandIn> shaders, string folder, string output)
    {
        var file = new SerializedFile { DataAlign = 16 };
        int count = 0;
        // the execution orders (lost with the file): the table's execution-order.tsv
        var orders = new Dictionary<string, int>();
        string orderTable = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(table)), "execution-order.tsv");
        if (File.Exists(orderTable))
            foreach (string line in File.ReadAllLines(orderTable))
                if (line.Length > 0 && line[0] != '#')
                {
                    string[] c = line.Split('\t');
                    orders[c[0]] = int.Parse(c[1]);
                }
        foreach (string line in File.ReadAllLines(table))
        {
            if (line.Length == 0 || line[0] == '#')
                continue;
            string[] c = line.Split('\t');
            string assembly = c[1], ns = c[2], cls = c[3];
            // MonoScript: name, execution order, properties hash, class, namespace, assembly, is editor script
            var data = new Writer().Str(cls).Int(orders.TryGetValue(cls, out int order) ? order : 0).UInt(0).Str(cls).Str(ns).Str(assembly).Bool(false).Bytes();
            file.Objects.Add(new SerializedFile.Obj { PathId = long.Parse(c[0]), TypeId = MonoScriptClass, ClassId = MonoScriptClass, Data = data });
            count++;
        }
        foreach (var shader in shaders)
        {
            // Shader: name, script, path name, dependencies, baked
            var data = new Writer().Str(shader.Name.Replace("/", " - ")).Str(shader.Script).Str("").Int(0).Bool(true).Align().Bytes();
            file.Objects.Add(new SerializedFile.Obj { PathId = shader.PathId, TypeId = ShaderClass, ClassId = ShaderClass, Data = data });
        }
        file.Objects.AddRange(MoviePlane(folder));
        if (file.Objects.GroupBy(o => o.PathId).Any(g => g.Count() > 1))
            throw new InvalidDataException("sharedassets0.assets: a path ID used twice");
        file.Objects.Sort((a, b) => a.PathId.CompareTo(b.PathId));
        File.WriteAllBytes(output, file.Write());
        Console.WriteLine("sharedassets0.assets: {0} MonoScripts, {1} shaders", count, shaders.Count);
    }

    /// The marker of the files LostFiles writes (the serialized file's user information).
    const string StandInMarker = "MonsterEyeRebuild stand-in";

    /// lost-objects.tsv: encrypted asset files replaced by a file of stand-ins for the objects
    /// readable files reference in them: shaders (standins/<template>.shader, the shader's name
    /// in place of %NAME%) and materials (lost with their textures: a material of a shader that
    /// draws nothing, instead of Unity's magenta for a renderer without one). Their other objects
    /// stay lost, as they were. A shader's template "<file>:<path id>" is instead a readable
    /// shader of the game, compiled for the same features (the lost TMDShader variants: a
    /// sibling with the same programs and properties), under the lost shader's name.
    static void LostFiles(string folder, string table, string standins)
    {
        Func<string, string, string> template = (name, shaderName) =>
        {
            int colon = name.IndexOf(':');
            if (colon < 0)
                return string.Join("\n", File.ReadAllLines(Path.Combine(standins, name + ".shader"))
                    .Where(l => !l.TrimStart().StartsWith("//"))).Replace("%NAME%", shaderName) + "\n";
            long id = long.Parse(name.Substring(colon + 1));
            var data = SerializedFile.Read(Path.Combine(folder, name.Substring(0, colon))).Objects
                .Single(o => o.PathId == id && o.ClassId == ShaderClass).Data;
            // Shader: name, then the script (both 4-byte aligned strings)
            int at = 4 + (BitConverter.ToInt32(data, 0) + 3) / 4 * 4;
            string script = System.Text.Encoding.UTF8.GetString(data, at + 4, BitConverter.ToInt32(data, at));
            int line = script.IndexOf('\n');
            if (!script.StartsWith("Shader \"") || line < 0)
                throw new InvalidDataException(name + ": not a shader script");
            return "Shader \"" + shaderName + "\" {" + script.Substring(line);
        };
        Func<string, string, byte[]> shader = (name, script) =>
            new Writer().Str(name.Replace("/", " - ")).Str(script).Str("").Int(0).Bool(true).Align().Bytes();
        var rows = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'));
        foreach (var group in rows.GroupBy(c => c[0]))
        {
            string path = Path.Combine(folder, group.Key);
            SerializedFile old = null;
            try { old = SerializedFile.Read(path); } catch (InvalidDataException) { }
            if (old != null && old.UserInfo != StandInMarker)
                throw new InvalidDataException(path + ": readable, not replaced by stand-ins");
            var file = new SerializedFile { DataAlign = 16, UserInfo = StandInMarker };
            // the materials' shader: a path ID no file references (max + 1 was a lost mesh's ID
            // in sharedassets25 and 125: MeshFilters linked their renderers into a shader, a crash)
            const long hidden = int.MaxValue, lit = int.MaxValue - 1, sky = int.MaxValue - 2;
            int litMaterials = 0, skyMaterials = 0, shadedMaterials = 0;
            // a sky material's faces (path IDs below its shader's), in m_TexEnvs' order (by name)
            string[] faces = { "back", "down", "front", "left", "right", "up" };
            int shaders = 0, materials = 0, textures = 0, meshes = 0;
            var atlases = new List<string[]>();
            var fonts = new List<string[]>();
            foreach (var c in group)
            {
                long id = long.Parse(c[1]);
                if (c[2] == "shader")
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = ShaderClass, ClassId = ShaderClass, Data = shader(c[4], template(c[3], c[4])) });
                    shaders++;
                }
                else if (c[2] == "material" && c[3] == "invisible")
                {
                    // Material: name, shader, keywords, render queue, no texture, float or colour
                    var data = new Writer().Str("Lost").Int(0).Int((int)hidden).Int(0).Int(-1).Int(0).Int(0).Int(0).Bytes();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MaterialClass, ClassId = MaterialClass, Data = data });
                    materials++;
                }
                else if (c[2] == "material" && (c[3] == "sky" || c[3].StartsWith("sky:")))
                {
                    // Material: name, the sky stand-in shader, keywords, render queue, the six faces
                    // (generated, in this file), no float, _Tint grey (RenderFX/Skybox's default);
                    // `sky:<back>,<down>,<front>,<left>,<right>,<up>`: textures of this file
                    var own = c[3].Length > 4 ? c[3].Substring(4).Split(',').Select(int.Parse).ToArray() : null;
                    var w = new Writer().Str(c[4].Length > 0 ? c[4] : "Lost sky").Int(0).Int((int)sky).Int(0).Int(-1).Int(faces.Length);
                    for (int f = 0; f < faces.Length; f++)
                        w.Str("_" + char.ToUpper(faces[f][0]) + faces[f].Substring(1) + "Tex").Int(0).Int(own != null ? own[f] : (int)(sky - 1 - f)).Float(1).Float(1).Float(0).Float(0);
                    var data = w.Int(0).Int(1).Str("_Tint").Float(0.5f).Float(0.5f).Float(0.5f).Float(0.5f).Bytes();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MaterialClass, ClassId = MaterialClass, Data = data });
                    skyMaterials++;
                }
                else if (c[2] == "material" && c[3].StartsWith("lit:"))
                {
                    // Material: name, shader, keywords, render queue, _MainTex (a texture of this
                    // file), no float, _Color white (`lit:<texture>@<grey>`: grey, the lost
                    // character materials' tint)
                    var lit_ = c[3].Substring(4).Split('@');
                    float grey = lit_.Length > 1 ? float.Parse(lit_[1], System.Globalization.CultureInfo.InvariantCulture) : 1;
                    var data = new Writer().Str(c[4].Length > 0 ? c[4] : "Lost").Int(0).Int((int)lit).Int(0).Int(-1)
                        .Int(1).Str("_MainTex").Int(0).Int(int.Parse(lit_[0])).Float(1).Float(1).Float(0).Float(0)
                        .Int(0).Int(1).Str("_Color").Float(grey).Float(grey).Float(grey).Float(1).Bytes();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MaterialClass, ClassId = MaterialClass, Data = data });
                    litMaterials++;
                }
                else if (c[2] == "material" && c[3].StartsWith("shaded:"))
                {
                    // Material: name, a shader of this file (a stand-in shader row), keywords, render
                    // queue, _MainTex (a texture of this file), _Cutoff, _Color
                    // (`shaded:<shader path id>:<texture path id>:<RRGGBB colour>:<cutoff>`: the
                    // lost foliage materials, on their readable sibling's shader and tint)
                    var s_ = c[3].Substring(7).Split(':');
                    var rgb = Rgb(s_[2]);
                    var data = new Writer().Str(c[4].Length > 0 ? c[4] : "Lost").Int(0).Int(int.Parse(s_[0])).Int(0).Int(-1)
                        .Int(1).Str("_MainTex").Int(0).Int(int.Parse(s_[1])).Float(1).Float(1).Float(0).Float(0)
                        .Int(1).Str("_Cutoff").Float(F(s_[3]))
                        .Int(1).Str("_Color").Float(rgb[0] / 255f).Float(rgb[1] / 255f).Float(rgb[2] / 255f).Float(1).Bytes();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MaterialClass, ClassId = MaterialClass, Data = data });
                    shadedMaterials++;
                }
                else if (c[2] == "material" && c[3].StartsWith("particle:"))
                {
                    // Material: name, a shader of this file (a particle shader row), keywords,
                    // render queue, _MainTex (a texture of this file), no float, _TintColor
                    // (`particle:<shader path id>:<texture path id>:<RRGGBBAA tint>`: the lost
                    // smoke and fire materials, as their readable namesakes)
                    var p_ = c[3].Substring(9).Split(':');
                    uint tint = Convert.ToUInt32(p_[2], 16);
                    var data = new Writer().Str(c[4].Length > 0 ? c[4] : "Lost").Int(0).Int(int.Parse(p_[0])).Int(0).Int(-1)
                        .Int(1).Str("_MainTex").Int(0).Int(int.Parse(p_[1])).Float(1).Float(1).Float(0).Float(0)
                        .Int(0).Int(1).Str("_TintColor").Float((tint >> 24) / 255f).Float(((tint >> 16) & 255) / 255f)
                        .Float(((tint >> 8) & 255) / 255f).Float((tint & 255) / 255f).Bytes();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MaterialClass, ClassId = MaterialClass, Data = data });
                    shadedMaterials++;
                }
                else if (c[2] == "cubemap")
                {
                    // a readable cube map's copy (Cubemap: Texture2D's fields, its six faces, the
                    // source textures), under the lost name
                    int colon = c[3].IndexOf(':');
                    long from = long.Parse(c[3].Substring(colon + 1));
                    var copy = SerializedFile.Read(Path.Combine(folder, c[3].Substring(0, colon))).Objects
                        .Single(o => o.PathId == from && o.ClassId == CubemapClass).Data;
                    int rest = 4 + (BitConverter.ToInt32(copy, 0) + 3) / 4 * 4;
                    var data = new Writer().Str(c[4]).Bytes().Concat(copy.Skip(rest)).ToArray();
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = CubemapClass, ClassId = CubemapClass, Data = data });
                    textures++;
                }
                else if (c[2] == "texture")
                {
                    var data = c[3].StartsWith("mips:") ? MipsTexture(c[3].Substring(5), c[4])
                        : c[3].StartsWith("partial") ? PartialTexture(folder, group.Key, id, c[3], c[4])
                        : c[3].StartsWith("recolor:") ? RecolorTexture(folder, c[3].Substring(8), c[4])
                        : StandInTexture(folder, c[3], c[4]);
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = TextureClass, ClassId = TextureClass, Data = data });
                    textures++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("scaled:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = ScaledMesh(folder, c[3].Substring(7), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("mirror:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = MirrorMesh(folder, c[3].Substring(7), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("boss:"))
                {
                    string[] at = c[3].Split(':');
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = BossMesh(folder, at[1], at[2], id, c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && (c[3].StartsWith("shards:") || c[3].StartsWith("faces:")))
                {
                    string[] at = c[3].Split(':');
                    // the pavilion's vertices are in the partials folder: without it the mesh stays lost
                    var mesh = at[0] == "shards" ? ShardsMesh(folder, at, id, c[4]) : PartialsDir == null ? null : FacesMesh(folder, at, id, c[4]);
                    if (mesh == null) continue;
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = mesh });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("reboned:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = RebonedMesh(folder, c[3].Substring(8), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && (c[3].StartsWith("crowd:") || c[3] == "guncase" || c[3].StartsWith("holo:") || c[3].StartsWith("stall:")))
                {
                    var data = c[3] == "guncase" ? GunCaseMesh(folder, c[4]) : c[3][0] == 's' ? StallMesh(folder, c[3].Substring(6), c[4]) : c[3][0] == 'c' ? CrowdMesh(folder, c[3].Substring(6), c[4]) : HoloMesh(folder, c[3].Substring(5), c[4]);
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = data });
                    meshes++;
                }
                else if (c[2] == "prefab")
                {
                    CopyPrefab(folder, file, group.Key, id, c[3], c[4]);
                }
                else if (c[2] == "mesh" && (c[3].StartsWith("carved:") || c[3].StartsWith("gate:") || c[3].StartsWith("tower:") || c[3].StartsWith("house:") || c[3].StartsWith("corner:")))
                {
                    var data = c[3][0] == 'g' ? GateMesh(folder, c[3].Substring(5), c[4]) : c[3][0] == 't' ? TowerMesh(folder, c[3].Substring(6), c[4]) : c[3].StartsWith("house:") ? HouseMesh(folder, c[3].Substring(6), c[4]) : c[3].StartsWith("corner:") ? CornerMesh(folder, c[3].Substring(7), c[4]) : CarvedMesh(c[3].Substring(7), c[4]);
                    if (data == null) continue;     // no partials folder: lost as before
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = data });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("holes:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = HoleMesh(c[3].Substring(6), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("moved:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = MovedMesh(folder, c[3].Substring(6), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("rigid:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = RigidMesh(folder, c[3].Substring(6), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("car:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = CarMesh(folder, c[3].Substring(4), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("heli:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = HelicopterMesh(folder, c[3].Substring(5), id, c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("hull:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = HullMesh(folder, c[3].Substring(5), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("bus:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = BusMesh(folder, c[3].Substring(4), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("partialmesh:"))
                {
                    // without the partials folder the mesh stays lost
                    if (PartialsDir == null) continue;
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = PartialMesh(c[3].Substring(12), c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("body:"))
                {
                    string[] at = c[3].Split(':');
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = BodyMesh(folder, at[1], at[2], id, c[4], at.Skip(3).ToArray()) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("face:"))
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = FaceMesh(folder, c[3].Substring(5), id, c[4]) });
                    meshes++;
                }
                else if (c[2] == "mesh" && c[3].StartsWith("hair:"))
                {
                    string[] at = c[3].Split(':');
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = MeshClass, ClassId = MeshClass, Data = HairMesh(folder, at[1], at[2], at[3], id, c[4], at.Length > 4 && at[4].StartsWith("face=") ? at[4].Substring(5) : null) });
                    meshes++;
                }
                else if (c[2] == "atlas")
                    atlases.Add(c);
                else if (c[2] == "font")
                    fonts.Add(c);
                else
                    throw new InvalidDataException(table + ": unknown row " + string.Join(" ", c));
            }
            string scripts = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(table)), "monoscripts.tsv");
            if (atlases.Count > 0)
            {
                Atlases(file, group.Key, atlases, Script(scripts, "UIAtlas"));
                materials++;
                textures++;
            }
            if (fonts.Count > 0)
            {
                Fonts(file, folder, group.Key, fonts, Script(scripts, "UIFont"), Script(scripts, "UILabel"));
                materials += fonts.Count;
                textures += fonts.Count;
            }
            if (skyMaterials > 0)
            {
                const string name = "Hidden/MonsterEye/Sky stand-in";
                file.Objects.Add(new SerializedFile.Obj { PathId = sky, TypeId = ShaderClass, ClassId = ShaderClass, Data = shader(name, template("skybox", name)) });
                for (int f = 0; f < faces.Length; f++)
                    file.Objects.Add(new SerializedFile.Obj { PathId = sky - 1 - f, TypeId = TextureClass, ClassId = TextureClass, Data = SkyTexture("Sky_" + faces[f], faces[f]) });
                materials += skyMaterials;
                textures += faces.Length;
            }
            if (litMaterials > 0)
            {
                const string name = "Hidden/MonsterEye/Lit stand-in";
                file.Objects.Add(new SerializedFile.Obj { PathId = lit, TypeId = ShaderClass, ClassId = ShaderClass, Data = shader(name, template("surface", name)) });
                materials += litMaterials;
            }
            materials += shadedMaterials;
            if (materials - litMaterials - skyMaterials - shadedMaterials > 0)
            {
                const string name = "Hidden/MonsterEye/Lost material";
                file.Objects.Add(new SerializedFile.Obj { PathId = hidden, TypeId = ShaderClass, ClassId = ShaderClass, Data = shader(name, template("invisible", name)) });
            }
            if (file.Objects.GroupBy(o => o.PathId).Any(g => g.Count() > 1))
                throw new InvalidDataException(group.Key + ": a path ID used twice");
            file.Objects.Sort((a, b) => a.PathId.CompareTo(b.PathId));
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} stand-in shaders, {2} stand-in materials, {3} stand-in textures, {4} stand-in meshes", group.Key, shaders, materials, textures, meshes);
        }
    }

    // ---- lost NGUI atlases: the weak point ring's pictures (MonsterEyeHud.cs packs them) ----

    /// The weak point ring's pictures (reconstructed after the cabinet's videos and the ring in
    /// resources.assets' Loading tips picture): white and grey, the widgets' tint colours them.
    /// Each sprite is drawn at its widget's size in level129 (the ring prefab is 300 pixels
    /// across for the hit frame's circle, HunterUIHitFrame.m_pixelSize): three concentric bars
    /// (Bar3 on top, inside, then Bar2 and Bar1) making one band from 0.68 to 1.0 of the
    /// circle's radius, each with a dark inner edge line and fine rings; the triangle (64x79,
    /// pivot at its bottom, the outer side: its tip toward the centre), lighter at its edges; the
    /// glow behind the ring (Bottom, 322x323); TargetDeco2 (three 236x90 strips across the
    /// ring, not seen on the cabinet) transparent. RGBA32 1024x1024, sprite rects in pixels from
    /// the top left (NGUI's), the image stored bottom row first.
    static byte[] WeakRingAtlas(Dictionary<string, int[]> sprites)
    {
        const int size = 1024;
        var pixels = new byte[size * size * 4];
        Action<int, int, double, double> put = (x, y, grey, alpha) =>
        {
            int i = ((size - 1 - y) * size + x) * 4;
            byte g = (byte)Math.Round(255 * Math.Max(0, Math.Min(1, grey)));
            pixels[i] = pixels[i + 1] = pixels[i + 2] = g;
            pixels[i + 3] = (byte)Math.Round(255 * Math.Max(0, Math.Min(1, alpha)));
        };
        Func<double, double> clamp = v => Math.Max(0, Math.Min(1, v));
        // a bar: its band from `inner` to `outer` pixels from its centre
        Action<string, int, int, int, double, double> bar = (name, x0, y0, side, inner, outer) =>
        {
            sprites[name] = new[] { x0, y0, side, side };
            double o = side / 2.0;
            for (int y = 0; y < side; y++)
                for (int x = 0; x < side; x++)
                {
                    double d = Math.Sqrt((x + 0.5 - o) * (x + 0.5 - o) + (y + 0.5 - o) * (y + 0.5 - o));
                    double alpha = clamp(d - inner + 0.5) * clamp(outer - d + 0.5);
                    if (alpha <= 0)
                        continue;
                    double t = (d - inner) / (outer - inner);
                    double grey = 0.92 + 0.08 * Math.Cos(d * 1.3);
                    if (d - inner < 2.5)
                        grey = 0.38;
                    else if (outer - d < 1.5)
                        grey = 1.0;
                    else
                        grey *= 0.86 + 0.14 * t;
                    put(x0 + x, y0 + y, grey, alpha);
                }
        };
        bar("WeakRingNEW_Bar1", 0, 0, 304, 136, 150.5);
        bar("WeakRingNEW_Bar2", 304, 0, 276, 118, 137.5);
        bar("WeakRingNEW_Bar3", 580, 0, 260, 102, 129.5);
        // the triangle: tip at the top centre, base along the bottom
        {
            const int x0 = 324, y0 = 304, w = 64, h = 79;
            sprites["WeakRingNEW_TargetDeco"] = new[] { x0, y0, w, h };
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++)
                {
                    double px = x + 0.5, py = y + 0.5;
                    // distances inside the three edges (base, left and right sides)
                    double half = (w / 2.0 - 2) * (py - 2) / (h - 4);
                    double side = (half - Math.Abs(px - w / 2.0)) * (h - 4) / Math.Sqrt((h - 4) * (h - 4) + (w / 2.0 - 2) * (w / 2.0 - 2));
                    double inside = Math.Min(side, (h - 2) - py);
                    double alpha = clamp(inside + 0.5) * clamp(py - 1.5);
                    if (alpha <= 0)
                        continue;
                    put(x0 + x, y0 + y, inside < 5 ? 1.0 : 0.55 + 0.25 * (py / h), alpha);
                }
        }
        // the glow behind the ring
        {
            const int x0 = 0, y0 = 304, side = 324;
            sprites["WeakRingNEW_Bottom"] = sprites["WeakRingNEW_Bottom2"] = new[] { x0, y0, side, side };
            double o = side / 2.0;
            for (int y = 0; y < side; y++)
                for (int x = 0; x < side; x++)
                {
                    double d = Math.Sqrt((x + 0.5 - o) * (x + 0.5 - o) + (y + 0.5 - o) * (y + 0.5 - o));
                    double alpha = 0.5 * Math.Exp(-Math.Pow((d - 142) / 14.0, 2)) * clamp(o - 1 - d);
                    if (alpha > 0.004)
                        put(x0 + x, y0 + y, 1.0, alpha);
                }
        }
        // transparent: the first sprite and TargetDeco2
        sprites["Lost"] = sprites["WeakRingNEW_TargetDeco2"] = new[] { size - 4, size - 4, 4, 4 };
        return Texture("WeakRing", size, pixels, 1);
    }

    // ---- lost path clips: a monster's path (CombatPath's animation) written from a table ----

    const short AnimationClipClass = 74;

    /// The rows of lost-clips.tsv written as AnimationClips into their encrypted asset files'
    /// stand-ins (beside LostFiles()' objects, before RecoveredObjects()): a lost cut's monsters
    /// then walk the paths reconstructed from the cabinet's video instead of failing to start.
    static void LostClips(string folder, string table)
    {
        if (!File.Exists(table))
            return;
        var rows = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'));
        foreach (var group in rows.GroupBy(c => c[0]))
        {
            string path = Path.Combine(folder, group.Key);
            SerializedFile file = null;
            try { file = SerializedFile.Read(path); } catch (InvalidDataException) { }
            if (file != null && file.UserInfo != StandInMarker)
                throw new InvalidDataException(path + ": readable, not replaced by stand-ins");
            if (file == null)
                file = new SerializedFile { DataAlign = 16, UserInfo = StandInMarker };
            foreach (var c in group)
            {
                long id = long.Parse(c[1]);
                if (PartialsDir == null && c[3].StartsWith("mended:"))
                    continue;
                file.Objects.RemoveAll(o => o.PathId == id);
                var data = c[3].StartsWith("copy:") && c[3].Contains(" || ") ? SequenceClip(folder, c[3], c[2])
                    : c[3].StartsWith("copy:")
                    ? ScaledClip(folder, c[3].Substring(5), c[2], c.Length > 4 ? c[4] : "")
                    : c[3].StartsWith("gait:") ? GaitClip(folder, c[3].Substring(5), c[2])
                    : c[3].StartsWith("mended:") ? MendedClip(group.Key, id, long.Parse(c[3].Substring(7)), c[2], c.Length > 4 ? c[4] : "")
                    : c[3].Contains(" && ") ? PathClips(file, c[2], c[3], c.Length > 4 ? c[4] : "")
                    : PathClip(file, c[2], c[3], c.Length > 4 ? c[4] : "");
                file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = AnimationClipClass, ClassId = AnimationClipClass, Data = data });
            }
            file.Objects.Sort((a, b) => a.PathId.CompareTo(b.PathId));
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} path clips", group.Key, group.Count());
        }
    }

    /// Path clip keys joined by " && " (each its own "on:<child path>|"): one clip moving several
    /// children, the events the first's (Cut01's blocks falling one after the other).
    static byte[] PathClips(SerializedFile file, string name, string keys, string events)
    {
        int head = 4 + (System.Text.Encoding.UTF8.GetByteCount(name) + 3) / 4 * 4;
        byte[] data = null;
        foreach (string k in keys.Split(new[] { " && " }, StringSplitOptions.None))
        {
            var d = PathClip(file, name, k, data == null ? events : "").Skip(head).ToArray();
            data = data == null ? d : AddCurves(data, d);
        }
        return new Writer().Str(name).Raw(data).Bytes();
    }

    /// A clip of a partial decode with some blocks unknown (`mended:<path id>`): that readable
    /// clip of the same file animates the same rig, its curves (their order and paths) tell
    /// where the unknown ones lie. The keys not known are held at the curve's nearest known one,
    /// the other clip's first key without any; the events are the clip's own.
    static byte[] MendedClip(string file, long id, long siblingId, string name, string events)
    {
        if (events.Trim().Length > 0)
            throw new InvalidDataException(name + ": a mended clip keeps its own events");
        Func<int, int, bool> known, whole;
        byte[] d = PartialObject(file, id, out known), s = PartialObject(file, siblingId, out whole);
        if (d == null || s == null)
            throw new InvalidDataException(file + ":" + id + ": not in the partial decode (build.sh's partials folder)");
        var widths = new[] { 13, 0, 10, 10 };   // rotations, compressed rotations, positions, scales
        Func<int, int> pad = n => (n + 3) / 4 * 4;
        int at = 4 + pad(BitConverter.ToInt32(d, 0)) + 8, from = 4 + pad(BitConverter.ToInt32(s, 0)) + 8, held = 0, keys = 0;
        foreach (int w in widths)
        {
            int key = w * 4, theirCount = BitConverter.ToInt32(s, from);
            var theirs = new int[theirCount];   // where each of the other clip's curves starts
            from += 4;
            for (int c = 0; c < theirCount && w > 0; c++)
            {
                theirs[c] = from;
                from += 4 + BitConverter.ToInt32(s, from) * key + 8;
                from += 4 + pad(BitConverter.ToInt32(s, from));
            }
            int count = known(at, 4) ? BitConverter.ToInt32(d, at) : theirCount;
            if (w == 0 && (count != 0 || theirCount != 0))
                throw new InvalidDataException(file + ":" + id + ": compressed rotation curves");
            Array.Copy(BitConverter.GetBytes(count), 0, d, at, 4);
            at += 4;
            for (int c = 0; c < count; c++)
            {
                if (known(at, 4)) keys = BitConverter.ToInt32(d, at);
                Array.Copy(BitConverter.GetBytes(keys), 0, d, at, 4);
                int tail = at + 4 + keys * key, path = known(tail + 8, 4) ? 4 + pad(BitConverter.ToInt32(d, tail + 8)) : 0;
                var good = Enumerable.Range(0, keys).Where(k => known(at + 4 + k * key, key)).ToArray();
                if (good.Length < keys || path == 0 || !known(tail, 8 + path))
                {
                    if (c >= theirCount)
                        throw new InvalidDataException(string.Format("{0}:{1}: curve {2} lost, not in {3}", file, id, c, siblingId));
                    int of = theirs[c], theirKeys = BitConverter.ToInt32(s, of), theirTail = of + 4 + theirKeys * key;
                    int theirPath = 4 + pad(BitConverter.ToInt32(s, theirTail + 8));
                    if (path == 0 || !known(tail, 8 + path)) { path = theirPath; Array.Copy(s, theirTail, d, tail, 8 + path); }
                    if (!d.Skip(tail + 8).Take(path).SequenceEqual(s.Skip(theirTail + 8).Take(theirPath)))
                        throw new InvalidDataException(string.Format("{0}:{1}: curve {2} is not {3}'s", file, id, c, siblingId));
                    held++;
                    float first = BitConverter.ToSingle(s, of + 4), step = BitConverter.ToSingle(s, of + 4 + key) - first;
                    for (int k = 0; k < keys; k++)
                    {
                        int o = at + 4 + k * key;
                        if (known(o, key)) continue;
                        if (good.Length > 0) Array.Copy(d, at + 4 + good.OrderBy(g => Math.Abs(g - k)).First() * key, d, o, key);
                        else Array.Copy(s, of + 4, d, o, key);
                        Array.Copy(BitConverter.GetBytes(first + k * step), 0, d, o, 4);
                        int slopes = w == 13 ? 20 : 16;
                        Array.Clear(d, o + slopes, key - slopes);
                    }
                }
                at = tail + 8 + path;
            }
        }
        for (int o = at; o < d.Length; o += 4)
            if (!known(o, Math.Min(4, d.Length - o)))
                throw new InvalidDataException(file + ":" + id + ": lost after its curves");
        Console.WriteLine("{0} ({1}:{2}): {3} curves with lost keys held", name, file, id, held);
        return new Writer().Str(name).Raw(d.Skip(4 + pad(BitConverter.ToInt32(d, 0))).ToArray()).Bytes();
    }

    /// A readable object's bytes: `spec` is `<file>:<path id>*<scale>`; the scale parsed out.
    static byte[] ReadableObject(string folder, string spec, short classId, out float scale)
    {
        int star = spec.IndexOf('*'), colon = spec.IndexOf(':');
        if (star < 0 || colon < 0 || colon > star)
            throw new InvalidDataException(spec + ": not <file>:<path id>*<scale>");
        scale = F(spec.Substring(star + 1));
        long from = long.Parse(spec.Substring(colon + 1, star - colon - 1));
        var objects = SerializedFile.Read(Path.Combine(folder, spec.Substring(0, colon))).Objects.Where(o => o.PathId == from).ToList();
        if (objects.Count != 1 || objects[0].ClassId != classId)
            throw new InvalidDataException(spec + ": not one object of class " + classId + " (" + string.Join(", ", objects.Select(o => o.ClassId + "/" + o.TypeId)) + ")");
        return objects[0].Data;
    }

    /// A readable legacy clip under another name, its position curves (values and slopes)
    /// scaled: a body clip of a smaller copy of a monster's rig on the bigger one (Stage 5's
    /// 150X boss clips on the 300X boss, whose own were lost). Rotations, scales, float curves
    /// and events stay the source's.
    static byte[] ScaledClip(string folder, string spec, string name, string events)
    {
        if (events.Trim().Length > 0)
            throw new InvalidDataException(name + ": a copied clip keeps its source's events");
        // "^<bone>=x,y,z,w" at the end, repeated: that bone (the last part of its path) held at
        // this local rotation (Cut13's boss: its hands planted on the two roofs, its head and jaw)
        var held = new Dictionary<string, float[]>();
        int caret = spec.IndexOf('^');
        if (caret >= 0)
        {
            foreach (var h in spec.Substring(caret + 1).Split('^'))
            {
                var kv = h.Split('=');
                held.Add(kv[0].Trim(), Floats(kv[1]));
            }
            spec = spec.Substring(0, caret);
        }
        // "-<path>" after the spec: that object's curves dropped (Cut10's helicopter clip spins
        // the rotors but also holds the body bone where Cut10's copy stands)
        // "+<path clip keys>" at the end: that path clip's curves added, the copy's own looped
        // over its length (Cut03's helicopter flies a path, its rotors spinning)
        string extra = null;
        int plus = spec.IndexOf('+');
        if (plus >= 0) { extra = spec.Substring(plus + 1); spec = spec.Substring(0, plus); }
        // "~<from>,<to>[,<speed>[,<times>,<dx>,<dy>,<dz>]]" after that: only that window of the clip, from 0 s on (Cut20's
        // heroes: the moments of their other cuts' clips that show the same gesture)
        double[] window = null;
        int tilde = spec.IndexOf('~');
        if (tilde >= 0) { window = Floats(spec.Substring(tilde + 1)).Select(v => (double)v).ToArray(); spec = spec.Substring(0, tilde); }
        // "@x,y,z,yaw" after the scale: the clip's @Root turned by yaw (degrees) and moved there
        // (a boss body clip of another cut placed where this cut's boss stands)
        double[] place = null;
        int atSign = spec.IndexOf('@');
        if (atSign >= 0) { place = Floats(spec.Substring(atSign + 1)).Select(v => (double)v).ToArray(); spec = spec.Substring(0, atSign); }
        string drop = null;
        int minus = spec.IndexOf('-');
        if (minus >= 0) { drop = spec.Substring(minus + 1); spec = spec.Substring(0, minus); }
        float scale;
        var d = ReadableObject(folder, spec, AnimationClipClass, out scale);
        if (drop != null)
            d = DropClipPath(d, drop);
        int p = 0;
        Func<int> i32 = () => { int v = BitConverter.ToInt32(d, p); p += 4; return v; };
        Action str = () => { int n = i32(); p += (n + 3) / 4 * 4; };
        str();
        int body = p;
        p += 4 + 4;   // m_AnimationType, m_Compressed, m_UseHighQualityCurve, align
        for (int c = 0, n = i32(); c < n; c++) { int keys = i32(); p += keys * 13 * 4 + 8; str(); }
        if (i32() != 0)
            throw new InvalidDataException(spec + ": compressed rotation curves");
        var copy = (byte[])d.Clone();
        for (int c = 0, n = i32(); c < n; c++)
        {
            int keys = i32();
            for (int k = 0; k < keys; k++, p += 40)
                for (int f = 1; f < 10; f++)
                    Array.Copy(BitConverter.GetBytes(BitConverter.ToSingle(d, p + 4 * f) * scale), 0, copy, p + 4 * f, 4);
            p += 8; str();
        }
        var data = copy.Skip(body).ToArray();
        if (held.Count > 0)
            data = HoldBones(data, held, name);
        if (place != null)
            data = PlaceRoot(data, "@Root", place);
        if (window != null)
            data = Window(data, (float)window[0], (float)window[1], window.Length > 2 ? (float)window[2] : 1f,
                window.Length > 6 ? (int)window[3] : 1, window.Length > 6 ? window.Skip(4).Take(3).Select(x => (float)x).ToArray() : new float[3]);
        if (extra != null)
            data = AddCurves(data, PathClip(null, name, extra, "").Skip(4 + (System.Text.Encoding.UTF8.GetByteCount(name) + 3) / 4 * 4).ToArray());
        return new Writer().Str(name).Raw(data).Bytes();
    }

    /// Some bones' rotation curves made constant (two keys over the curve's own time).
    static byte[] HoldBones(byte[] d, Dictionary<string, float[]> held, string name)
    {
        List<byte[]> rots, poss;
        int rest;
        ClipCurves(d, out rots, out poss, out rest);
        var left = new HashSet<string>(held.Keys);
        for (int i = 0; i < rots.Count; i++)
        {
            string path = CurvePath(rots[i], 13), bone = path.Substring(path.LastIndexOf('/') + 1);
            float[] q;
            if (!held.TryGetValue(bone, out q))
                continue;
            left.Remove(bone);
            int keys = BitConverter.ToInt32(rots[i], 0);
            var w = new Writer().Int(2);
            foreach (float t in new[] { BitConverter.ToSingle(rots[i], 4), CurveEnd(rots[i], 13) })
            {
                w.Float(t);
                foreach (float v in q) w.Float(v);
                for (int z = 0; z < 8; z++) w.Float(0);
            }
            rots[i] = w.Raw(rots[i].Skip(4 + keys * 52).ToArray()).Bytes();
        }
        if (left.Count > 0)
            throw new InvalidDataException(name + ": no rotation curve of " + string.Join(", ", left));
        return JoinClip(d, rots, poss, rest);
    }

    /// The curve lists of a clip's data (after its name): rotation curves (13 floats a key) and
    /// position curves (10), each entry's bytes, and where the rest starts.
    static void ClipCurves(byte[] d, out List<byte[]> rots, out List<byte[]> poss, out int rest)
    {
        int p = 8;
        Func<int> i32 = () => { int v = BitConverter.ToInt32(d, p); p += 4; return v; };
        Func<int, List<byte[]>> list = floats =>
        {
            var l = new List<byte[]>();
            for (int c = 0, n = i32(); c < n; c++)
            {
                int start = p, keys = i32();
                p += keys * floats * 4 + 8;
                int len = i32(); p += (len + 3) / 4 * 4;
                l.Add(d.Skip(start).Take(p - start).ToArray());
            }
            return l;
        };
        rots = list(13);
        if (i32() != 0)
            throw new InvalidDataException("compressed rotation curves");
        poss = list(10);
        rest = p;
    }

    static string CurvePath(byte[] e, int floats)
    {
        int keys = BitConverter.ToInt32(e, 0), at = 4 + keys * floats * 4 + 8;
        return System.Text.Encoding.UTF8.GetString(e, at + 4, BitConverter.ToInt32(e, at));
    }

    static float CurveEnd(byte[] e, int floats)
    {
        return BitConverter.ToSingle(e, 4 + (BitConverter.ToInt32(e, 0) - 1) * floats * 4);
    }

    static byte[] JoinClip(byte[] d, List<byte[]> rots, List<byte[]> poss, int rest)
    {
        var o = new List<byte>(d.Take(8));
        o.AddRange(BitConverter.GetBytes(rots.Count)); foreach (var e in rots) o.AddRange(e);
        o.AddRange(BitConverter.GetBytes(0));
        o.AddRange(BitConverter.GetBytes(poss.Count)); foreach (var e in poss) o.AddRange(e);
        o.AddRange(d.Skip(rest));
        return o.ToArray();
    }

    /// A curve entry's keys repeated (time + k * its length) until they cover `until`.
    static byte[] LoopCurve(byte[] e, int floats, float until)
    {
        int keys = BitConverter.ToInt32(e, 0);
        float len = CurveEnd(e, floats);
        if (keys < 2 || len <= 0 || len >= until)
            return e;
        int reps = (int)Math.Ceiling(until / len);
        var o = new List<byte>(BitConverter.GetBytes(1 + (keys - 1) * reps));
        for (int r = 0; r < reps; r++)
            for (int k = r == 0 ? 0 : 1; k < keys; k++)
            {
                var key = e.Skip(4 + k * floats * 4).Take(floats * 4).ToArray();
                Array.Copy(BitConverter.GetBytes(BitConverter.ToSingle(key, 0) + r * len), 0, key, 0, 4);
                o.AddRange(key);
            }
        o.AddRange(e.Skip(4 + keys * floats * 4));
        return o.ToArray();
    }

    /// A clip's data with another's curves added, its own looped over the other's length.
    static byte[] AddCurves(byte[] d, byte[] extra)
    {
        List<byte[]> ra, pa, rb, pb; int resta, restb;
        ClipCurves(d, out ra, out pa, out resta);
        ClipCurves(extra, out rb, out pb, out restb);
        float until = Math.Max(rb.Max(e => CurveEnd(e, 13)), pb.Max(e => CurveEnd(e, 10)));
        var rots = ra.Select(e => LoopCurve(e, 13, until)).Concat(rb).ToList();
        var poss = pa.Select(e => LoopCurve(e, 10, until)).Concat(pb).ToList();
        return JoinClip(d, rots, poss, resta);
    }

    /// A clip's data with only its keys between two times, moved to 0 and played at `speed`; the
    /// ends interpolated. With `times` > 1 the window is played that many times over, the clip's
    /// top bones moved by `step` more each time (a run cycle carried on).
    static byte[] Window(byte[] d, float from, float to, float speed, int times, float[] step)
    {
        List<byte[]> rots, poss; int rest;
        ClipCurves(d, out rots, out poss, out rest);
        Func<byte[], int, byte[]> cut = (e, floats) =>
        {
            int n = BitConverter.ToInt32(e, 0);
            var k = Enumerable.Range(0, n).Select(i => Enumerable.Range(0, floats).Select(f => BitConverter.ToSingle(e, 4 + (i * floats + f) * 4)).ToArray()).ToList();
            Func<float, float[]> at = t =>
            {
                int i = k.FindIndex(q => q[0] >= t);
                if (i < 0) i = n - 1;
                var b = k[i]; var a = k[Math.Max(0, i - 1)];
                float s = b[0] > a[0] ? Math.Max(0, Math.Min(1, (t - a[0]) / (b[0] - a[0]))) : 1;
                var r = new float[floats];
                r[0] = t;
                for (int f = 1; f < floats; f++) r[f] = a[f] * (1 - s) + b[f] * s;
                return r;
            };
            var keep = new List<float[]> { at(from) };
            keep.AddRange(k.Where(q => q[0] > from + 1e-3f && q[0] < to - 1e-3f));
            keep.Add(at(to));
            int values = (floats - 1) / 3;
            bool top = floats == 10 && CurvePath(e, floats).IndexOf('/') < 0;
            int per = keep.Count - (times > 1 ? 1 : 0);
            var w = new Writer().Int(per * times + (times > 1 ? 1 : 0));
            for (int r = 0; r < times; r++)
                for (int j = 0; j < (r == times - 1 ? keep.Count : per); j++)
                {
                    var q = keep[j];
                    w.Float((q[0] - from + r * (to - from)) / speed);
                    for (int f = 1; f < floats; f++) w.Float((f > values ? q[f] * speed : q[f]) + (top && f <= values ? step[f - 1] * r : 0));
                }
            return w.Raw(e.Skip(4 + n * floats * 4).ToArray()).Bytes();
        };
        return JoinClip(d, rots.Select(e => cut(e, 13)).ToList(), poss.Select(e => cut(e, 10)).ToList(), rest);
    }

    /// A clip's data with one object's curves turned by yaw degrees about y and moved by x, y, z.
    static byte[] PlaceRoot(byte[] d, string path, double[] place)
    {
        List<byte[]> rots, poss; int rest;
        ClipCurves(d, out rots, out poss, out rest);
        double h = place[3] * Math.PI / 180;
        float qy = (float)Math.Sin(h / 2), qw = (float)Math.Cos(h / 2), cs = (float)Math.Cos(h), sn = (float)Math.Sin(h);
        bool found = false;
        // a hero's clip has no @Root of its own at the top (JackRoot/@Root, Bone107): all its
        // top bones are placed
        Func<string, bool> placed = c => c == path;
        if (!rots.Any(e => CurvePath(e, 13) == path) && !poss.Any(e => CurvePath(e, 10) == path))
            placed = c => c.IndexOf('/') < 0;
        foreach (var e in rots.Where(e => placed(CurvePath(e, 13))))
        {
            found = true;
            int keys = BitConverter.ToInt32(e, 0);
            for (int k = 0; k < keys; k++)
                for (int part = 0; part < 3; part++)   // value, in slope, out slope: q' = yaw * q
                {
                    int at = 4 + k * 52 + 4 + part * 16;
                    float x = BitConverter.ToSingle(e, at), y = BitConverter.ToSingle(e, at + 4), z = BitConverter.ToSingle(e, at + 8), w = BitConverter.ToSingle(e, at + 12);
                    var q = new[] { qw * x + qy * z, qw * y + qy * w, qw * z - qy * x, qw * w - qy * y };
                    for (int c = 0; c < 4; c++) Array.Copy(BitConverter.GetBytes(q[c]), 0, e, at + 4 * c, 4);
                }
        }
        foreach (var e in poss.Where(e => placed(CurvePath(e, 10))))
        {
            found = true;
            int keys = BitConverter.ToInt32(e, 0);
            for (int k = 0; k < keys; k++)
                for (int part = 0; part < 3; part++)   // value (moved), in and out slopes (turned)
                {
                    int at = 4 + k * 40 + 4 + part * 12;
                    float x = BitConverter.ToSingle(e, at), y = BitConverter.ToSingle(e, at + 4), z = BitConverter.ToSingle(e, at + 8);
                    var v = new[] { cs * x + sn * z, y, -sn * x + cs * z };
                    if (part == 0) { v[0] += (float)place[0]; v[1] += (float)place[1]; v[2] += (float)place[2]; }
                    for (int c = 0; c < 3; c++) Array.Copy(BitConverter.GetBytes(v[c]), 0, e, at + 4 * c, 4);
                }
        }
        if (!found)
            throw new InvalidDataException(path + ": no such curve to place");
        return JoinClip(d, rots, poss, rest);
    }


    /// A readable clip (its data after the name) without one object's rotation and position curves.

    static byte[] DropClipPath(byte[] d, string path)
    {
        int p = 0;
        Func<int> i32 = () => { int v = BitConverter.ToInt32(d, p); p += 4; return v; };
        Func<string> str = () => { int n = i32(); string v = System.Text.Encoding.UTF8.GetString(d, p, n); p += (n + 3) / 4 * 4; return v; };
        str();
        p += 4 + 4;
        int head = p;
        var o = new List<byte>(d.Take(head));
        foreach (int floats in new[] { 13, 0, 10 })
        {
            if (floats == 0)
            {
                if (i32() != 0)
                    throw new InvalidDataException(path + ": compressed rotation curves");
                o.AddRange(BitConverter.GetBytes(0));
                continue;
            }
            var kept = new List<byte[]>();
            for (int c = 0, n = i32(); c < n; c++)
            {
                int start = p, keys = i32();
                p += keys * floats * 4 + 8;
                string cp = str();
                if (cp != path)
                    kept.Add(d.Skip(start).Take(p - start).ToArray());
            }
            o.AddRange(BitConverter.GetBytes(kept.Count));
            foreach (var k in kept) o.AddRange(k);
        }
        o.AddRange(d.Skip(p));
        return o.ToArray();
    }

    // ---- retargeted clips: a lost rig's body clips made from a smaller look-alike rig's ----

    /// retarget-clips.tsv: lost legacy clips of a monster's own rig (Stage 1-1's scorpion boss,
    /// all 85 lost with sharedassets11 and 16) written from the readable clips of a look-alike
    /// rig (the medium scorpion's, sharedassets3): `rename` rows map bone names (a path
    /// component, exact), `prefix` rows the rest of the names' prefix, `drop` rows drop the
    /// bones whose name holds the text (the medium's leg platforms, which the boss lacks),
    /// `move` rows the bones whose position curves are kept (scaled by the clip row's scale:
    /// the root and the hips); the other bones keep their own bind positions, scale and float
    /// curves are dropped. `clip` rows: file, path id, name (unique: the game finds a clip's
    /// state by its name), `<file>:<path id>*<scale>` of the source, speed (key times divided
    /// by it), wrap mode (`-`: the source's), why.
    static void RetargetClips(string folder, string table)
    {
        if (!File.Exists(table))
            return;
        // a `skeleton` row starts another skeleton's section: its own names, moves and clips
        var sections = new List<List<string[]>> { new List<string[]>() };
        foreach (var c in File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t')))
            if (c[0] == "skeleton") sections.Add(new List<string[]>());
            else sections[sections.Count - 1].Add(c);
        foreach (var section in sections)
            RetargetSection(folder, section);
    }

    static void RetargetSection(string folder, List<string[]> rows)
    {
        var renames = rows.Where(c => c[0] == "rename").ToDictionary(c => c[1], c => c[2]);
        var prefixes = rows.Where(c => c[0] == "prefix").Select(c => new[] { c[1], c[2] }).ToList();
        var drops = rows.Where(c => c[0] == "drop").Select(c => c[1]).ToList();
        var moves = new HashSet<string>(rows.Where(c => c[0] == "move").Select(c => c[1]));
        Func<string, string> map = path =>
        {
            if (path.Split('/').Any(b => drops.Any(d => b.Contains(d))))
                return null;
            return string.Join("/", path.Split('/').Select(b =>
            {
                string to;
                if (renames.TryGetValue(b, out to))
                    return to;
                foreach (var p in prefixes)
                    if (b.StartsWith(p[0], StringComparison.Ordinal))
                        return p[1] + b.Substring(p[0].Length);
                return b;
            }));
        };
        foreach (var group in rows.Where(c => c[0] == "clip").GroupBy(c => c[1]))
        {
            string path = Path.Combine(folder, group.Key);
            SerializedFile file = null;
            try { file = SerializedFile.Read(path); } catch (InvalidDataException) { }
            if (file != null && file.UserInfo != StandInMarker)
                throw new InvalidDataException(path + ": readable, not replaced by stand-ins");
            if (file == null)
                file = new SerializedFile { DataAlign = 16, UserInfo = StandInMarker };
            var names = new HashSet<string>();
            foreach (var c in group)
            {
                long id = long.Parse(c[2]);
                if (file.Objects.Any(o => o.PathId == id))
                    throw new InvalidDataException(group.Key + " " + id + ": already written (lost-clips.tsv?)");
                if (!names.Add(c[3]))
                    throw new InvalidDataException(group.Key + " " + c[3] + ": two clips of one name");
                var data = RetargetedClip(folder, c[4], c[3], F(c[5]), c[6] == "-" ? (int?)null : int.Parse(c[6]), map, moves);
                file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = AnimationClipClass, ClassId = AnimationClipClass, Data = data });
            }
            file.Objects.Sort((a, b) => a.PathId.CompareTo(b.PathId));
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} retargeted clips", group.Key, group.Count());
        }
    }

    /// One retargeted clip (RetargetClips): the source's rotation curves on the mapped bones,
    /// its position curves on the `moves` bones scaled, its bounds scaled; the rest of the clip
    /// (sample rate, the empty muscle clip, events) the source's.
    static byte[] RetargetedClip(string folder, string spec, string name, float speed, int? wrap, Func<string, string> map, HashSet<string> moves)
    {
        float scale;
        var d = ReadableObject(folder, spec, AnimationClipClass, out scale);
        int p = 0;
        Func<int> i32 = () => { int v = BitConverter.ToInt32(d, p); p += 4; return v; };
        Func<float> f32 = () => { float v = BitConverter.ToSingle(d, p); p += 4; return v; };
        Func<string> str = () => { int n = i32(); string s = Encoding.UTF8.GetString(d, p, n); p += (n + 3) / 4 * 4; return s; };
        str();
        int type = i32();
        bool highQuality = d[p + 1] != 0;
        p += 4;
        var w = new Writer().Str(name).Int(type).Bool(false).Bool(highQuality).Align();
        // a curve list of `width`-float values: keys (time, value, in slope, out slope), pre and
        // post infinity, path; written back when its bone maps (scaled when `scaled`)
        Func<int, Func<string, bool>, List<byte[]>> curves = (width, keep) =>
        {
            var list = new List<byte[]>();
            for (int c = 0, n = i32(); c < n; c++)
            {
                int keys = i32();
                var k = new float[keys, 1 + 3 * width];
                for (int i = 0; i < keys; i++)
                    for (int f = 0; f < 1 + 3 * width; f++)
                        k[i, f] = f32();
                int pre = i32(), post = i32();
                string from = str(), to = map(from);
                if (to == null || !keep(from))
                    continue;
                bool scaled = width == 3 && moves.Contains(from);
                var cw = new Writer().Int(keys);
                for (int i = 0; i < keys; i++)
                {
                    cw.Float(k[i, 0] / speed);
                    for (int f = 1; f < 1 + 3 * width; f++)
                        cw.Float(k[i, f] * (scaled ? scale : 1) * (f > width ? speed : 1));
                }
                list.Add(cw.Int(pre).Int(post).Str(to).Bytes());
            }
            return list;
        };
        var rotations = curves(4, b => true);
        if (i32() != 0)
            throw new InvalidDataException(spec + ": compressed rotation curves");
        var positions = curves(3, moves.Contains);
        curves(3, b => false);   // scales
        if (i32() != 0 || i32() != 0)
            throw new InvalidDataException(spec + ": float or PPtr curves");
        w.Int(rotations.Count);
        rotations.ForEach(c => w.Raw(c));
        w.Int(0).Int(positions.Count);
        positions.ForEach(c => w.Raw(c));
        w.Int(0).Int(0).Int(0);
        // m_SampleRate, m_WrapMode, m_Bounds (centre, extent), then the source's rest
        var tail = d.Skip(p).ToArray();
        if (wrap.HasValue)
            Array.Copy(BitConverter.GetBytes(wrap.Value), 0, tail, 4, 4);
        for (int f = 0; f < 6; f++)
            Array.Copy(BitConverter.GetBytes(BitConverter.ToSingle(tail, 8 + 4 * f) * scale), 0, tail, 8 + 4 * f, 4);
        return w.Raw(tail).Bytes();
    }
    /// A lost skinned mesh's stand-in: a readable mesh with the same vertices for a smaller copy
    /// of the rig, its bind poses scaled (the boss's 100X, 150X and 300X meshes differ only so:
    /// 150X's are 1.5 times 100X's, every entry but the bottom row).
    static byte[] ScaledMesh(string folder, string spec, string name)
    {
        float scale;
        var d = ReadableObject(folder, spec, MeshClass, out scale);
        int p = 0;
        Func<int> i32 = () => { int v = BitConverter.ToInt32(d, p); p += 4; return v; };
        { int n = i32(); p += (n + 3) / 4 * 4; }
        int body = p;
        int subMeshes = i32();
        p += subMeshes * 44;   // m_SubMeshes: first byte, index count, topology, first vertex, vertex count, AABB
        for (int list = 0; list < 4; list++)   // m_Shapes: vertices, shapes, channels, full weights
            if (i32() != 0)
                throw new InvalidDataException(spec + ": blend shapes");
        var copy = (byte[])d.Clone();
        int bones = i32();
        for (int b = 0; b < bones; b++, p += 64)
        {
            var m = Enumerable.Range(0, 16).Select(i => BitConverter.ToSingle(d, p + 4 * i)).ToArray();
            // the bottom row (0 0 0 1): the last of each column (column-major) or the last four
            bool columns = m[3] == 0 && m[7] == 0 && m[11] == 0 && m[15] == 1;
            bool rows = m[12] == 0 && m[13] == 0 && m[14] == 0 && m[15] == 1;
            if (!columns && !rows)
                throw new InvalidDataException(spec + ": bind pose " + b + " not affine");
            for (int i = 0; i < 16; i++)
                if (columns ? i % 4 != 3 : i < 12)
                    Array.Copy(BitConverter.GetBytes(m[i] * scale), 0, copy, p + 4 * i, 4);
        }
        return new Writer().Str(name).Raw(copy.Skip(body).ToArray()).Bytes();
    }

    /// A lost skinned mesh's stand-in from a mesh of the same creature at another size with its
    /// bones in another order (`reboned:<file>:<id>*<scale>:<source bone of each bone>,...`, -1 a
    /// bone the source lacks): the bind poses scaled and reordered, the weights' bones renumbered.
    static byte[] RebonedMesh(string folder, string spec, string name)
    {
        int cut = spec.LastIndexOf(':');
        var order = spec.Substring(cut + 1).Split(',').Select(int.Parse).ToArray();
        var d = ScaledMesh(folder, spec.Substring(0, cut), name);
        int p = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        p += 4 + BitConverter.ToInt32(d, p) * 44 + 16;
        int posesAt = p, bones = BitConverter.ToInt32(d, p);
        p += 4 + bones * 64;
        int hashes = BitConverter.ToInt32(d, p);
        int hashesAt = p + 4;
        p += 4 + hashes * 4;
        int rest = p;               // the root bone's hash, flags, indices, weights, vertices
        p += 4;
        if (d[p] != 0) throw new InvalidDataException(spec + ": compressed");
        p += 8;
        p += 4 + (BitConverter.ToInt32(d, p) + 3) / 4 * 4;
        int skins = BitConverter.ToInt32(d, p); p += 4;
        for (int v = 0; v < skins; v++)
            for (int k = 0; k < 4; k++)
            {
                int at = p + v * 32 + 16 + 4 * k, to = Array.IndexOf(order, BitConverter.ToInt32(d, at));
                if (to < 0 && BitConverter.ToSingle(d, at - 16) > 0) throw new InvalidDataException(spec + ": bone " + BitConverter.ToInt32(d, at) + " has no place");
                Array.Copy(BitConverter.GetBytes(Math.Max(to, 0)), 0, d, at, 4);
            }
        var w = new Writer().Raw(d.Take(posesAt).ToArray()).Int(order.Length);
        foreach (int b in order) w.Raw(d.Skip(posesAt + 4 + Math.Max(b, 0) * 64).Take(64).ToArray());
        w.Int(hashes == 0 ? 0 : order.Length);
        if (hashes > 0) foreach (int b in order) w.Raw(d.Skip(hashesAt + Math.Max(b, 0) * 4).Take(4).ToArray());
        return w.Raw(d.Skip(rest).ToArray()).Bytes();
    }

    /// A lost prefab's stand-in: a readable file's prefab (`<file>:<root game object>`) copied
    /// whole under the lost root's path ID, its other objects at new path IDs. References (a file
    /// index and a path ID, 4-byte aligned) between the copied objects follow the copies, those to
    /// other files are given this file's index for them.
    static void CopyPrefab(string folder, SerializedFile file, string fileName, long id, string spec, string name)
    {
        int colon = spec.IndexOf(':');
        string from = spec.Substring(0, colon);
        var source = SerializedFile.Read(Path.Combine(folder, from));
        var by = source.Objects.ToDictionary(o => o.PathId);
        var ids = new Dictionary<int, int>();
        int next = 3000000 + (int)id * 1000;
        var todo = new Queue<int>(); todo.Enqueue(int.Parse(spec.Substring(colon + 1)));
        while (todo.Count > 0)
        {
            int go = todo.Dequeue();
            ids[go] = ids.Count == 0 ? (int)id : next++;
            var g = by[go].Data;
            int components = BitConverter.ToInt32(g, 0);
            for (int i = 0; i < components; i++)
            {
                int comp = BitConverter.ToInt32(g, 4 + 12 * i + 8);
                ids[comp] = next++;
                if (BitConverter.ToInt32(g, 4 + 12 * i) != TransformClass) continue;
                // Transform: its game object, rotation, position, scale, children, father
                var t = by[comp].Data;
                int children = BitConverter.ToInt32(t, 48);
                for (int k = 0; k < children; k++)
                    todo.Enqueue(BitConverter.ToInt32(by[BitConverter.ToInt32(t, 52 + 8 * k + 4)].Data, 4));
            }
        }
        foreach (var pair in ids)
        {
            var o = by[pair.Key];
            var d = (byte[])o.Data.Clone();
            for (int at = 0; at + 8 <= d.Length; at += 4)
            {
                int f = BitConverter.ToInt32(d, at), to = BitConverter.ToInt32(d, at + 4), mapped;
                if (f == 0 && ids.TryGetValue(to, out mapped))
                {
                    Array.Copy(BitConverter.GetBytes(mapped), 0, d, at + 4, 4);
                    at += 4;
                }
            }
            // the other files' references, in the fields that hold them
            if (o.ClassId == 114) External(d, 12, source, file, fileName);                    // m_Script
            if (o.ClassId == 137)
                for (int at = 8; at + 8 <= d.Length; at += 4)
                {
                    // SkinnedMeshRenderer: its materials and its mesh
                    int f = BitConverter.ToInt32(d, at), to = BitConverter.ToInt32(d, at + 4);
                    if (f > 0 && f <= source.Externals.Count && to > 1 && to < 100000 && source.Externals[f - 1].Path == fileName)
                        External(d, at, source, file, fileName);
                }
            file.Objects.Add(new SerializedFile.Obj { PathId = pair.Value, TypeId = o.TypeId, ClassId = o.ClassId, Data = d });
        }
        Console.WriteLine("{0}:{1} {2}: {3} objects of {4}", fileName, id, name, ids.Count, spec);
    }

    static void External(byte[] d, int at, SerializedFile source, SerializedFile file, string fileName)
    {
        int f = BitConverter.ToInt32(d, at);
        if (f == 0) return;
        string path = source.Externals[f - 1].Path;
        Array.Copy(BitConverter.GetBytes(path == fileName ? 0 : External(file, path)), 0, d, at, 4);
    }

    /// A creature's texture in another one's colours (`twotone:<file>:<id>:<size>:<cool>:<warm>`):
    /// its dark blue parts in the first colour, its red ones in the second, their detail kept.
    static byte[] TwoToneTexture(string folder, string spec, string name)
    {
        var f = spec.Split(':');
        int w, h, size = int.Parse(f[2]);
        var src = DecodeTexture(folder, f[0], long.Parse(f[1]), out w, out h);
        var cool = Rgb(f[3]); var warm = Rgb(f[4]);
        var px = new byte[size * size * 4];
        int step = w / size;
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double r = 0, g = 0, b = 0;
                for (int dy = 0; dy < step; dy++)
                    for (int dx = 0; dx < step; dx++)
                    {
                        int o = ((y * step + dy) * w + x * step + dx) * 4;
                        r += src[o]; g += src[o + 1]; b += src[o + 2];
                    }
                r /= step * step; g /= step * step; b /= step * step;
                double t = Math.Max(0, Math.Min(1, (r - b) / 60)); t = t * t * (3 - 2 * t);
                double lum = (0.3 * r + 0.59 * g + 0.11 * b) / 255;
                double shade = (1 - t) * Math.Max(0.45, Math.Min(1.25, 0.55 + 7 * lum)) + t * Math.Max(0.45, Math.Min(1.35, 0.5 + 2.2 * lum));
                int i = (y * size + x) * 4;
                for (int k = 0; k < 3; k++) px[i + k] = (byte)Math.Min(255, (cool[k] + (warm[k] - cool[k]) * t) * shade);
                px[i + 3] = 255;
            }
        return MipTexture(name, size, size, px, 0, false);
    }

    static float F(string v) { return float.Parse(v, System.Globalization.CultureInfo.InvariantCulture); }

    static float[] Floats(string v) { return v.Split(',').Select(F).ToArray(); }

    /// A clip's slope at each key (one component): the centred difference, zero at an extremum
    /// and clamped to three times the smaller side (Fritsch-Carlson: no overshoot past a key,
    /// a monster holding still between two equal keys stays still).
    static float[] Slopes(float[] t, float[] v)
    {
        int n = t.Length;
        var m = new float[n];
        for (int i = 1; i < n - 1; i++)
        {
            float a = (v[i] - v[i - 1]) / (t[i] - t[i - 1]), b = (v[i + 1] - v[i]) / (t[i + 1] - t[i]);
            if (a * b <= 0)
                continue;
            float s = (v[i + 1] - v[i - 1]) / (t[i + 1] - t[i - 1]);
            m[i] = Math.Sign(s) * Math.Min(Math.Abs(s), 3 * Math.Min(Math.Abs(a), Math.Abs(b)));
        }
        return m;
    }

    /// Quaternion.LookRotation(forward, up) of Unity (x, y, z, w).
    static float[] LookRotation(double[] f)
    {
        double[] z = Scale(f, 1 / Len(f)), x = Cross(new double[] { 0, 1, 0 }, z);
        if (Len(x) < 1e-6)
            x = new double[] { 1, 0, 0 };
        x = Scale(x, 1 / Len(x));
        double[] y = Cross(z, x);
        double m00 = x[0], m11 = y[1], m22 = z[2], tr = m00 + m11 + m22;
        double qx, qy, qz, qw;
        if (tr > 0) { double s = Math.Sqrt(tr + 1) * 2; qw = s / 4; qx = (y[2] - z[1]) / s; qy = (z[0] - x[2]) / s; qz = (x[1] - y[0]) / s; }
        else if (m00 > m11 && m00 > m22) { double s = Math.Sqrt(1 + m00 - m11 - m22) * 2; qw = (y[2] - z[1]) / s; qx = s / 4; qy = (y[0] + x[1]) / s; qz = (z[0] + x[2]) / s; }
        else if (m11 > m22) { double s = Math.Sqrt(1 + m11 - m00 - m22) * 2; qw = (z[0] - x[2]) / s; qx = (y[0] + x[1]) / s; qy = s / 4; qz = (z[1] + y[2]) / s; }
        else { double s = Math.Sqrt(1 + m22 - m00 - m11) * 2; qw = (x[1] - y[0]) / s; qx = (z[0] + x[2]) / s; qy = (z[1] + y[2]) / s; qz = s / 4; }
        return new[] { (float)qx, (float)qy, (float)qz, (float)qw };
    }

    /// An AnimationClip (Unity 4.6, legacy) moving its object's root: `keys` are
    /// `time:x,y,z` (world, the path objects sit at the origin), `time:x,y,z>x,y,z` facing that
    /// point (turned about the vertical only) instead of along the path, `time:x,y,z>>x,y,z`
    /// looking at it (a camera's clip: pitched too), `;` between keys; the
    /// rotation follows the path (the model's forward +z, as the readable paths turn it).
    /// `events` are `time|function|string|float|<file>:<path id>` (object, may be empty; no file:
    /// this clip's own file, as a camera clip hands its paths their clips), `;`
    /// between them: the monster's own animations (_PlayAnimation) and attacks (_AttackPlayer).
    static byte[] PathClip(SerializedFile file, string name, string keys, string events)
    {
        // "still:<seconds>": a clip that moves nothing (its curves on a child no object has) but
        // lasts, for objects others move: a flock's boids (the rigidbody Flock steers), whose
        // CombatPath does not go live without a clip
        string curvePath = "";
        if (keys.StartsWith("still:"))
        {
            keys = "0:0,0,0; " + keys.Substring(6) + ":0,0,0";
            curvePath = "still";
        }
        // "on:<child path>|<keys>": the curves move that child (S5_C04_Car's Car_Bone_Bady: the
        // car's clips move its body bone, not its root); a key's "@x,y,z,w" gives its rotation
        // itself (a bone whose axes are not the look rotation's)
        if (keys.StartsWith("on:"))
        {
            int bar = keys.IndexOf('|');
            curvePath = keys.Substring(3, bar - 3);
            keys = keys.Substring(bar + 1);
        }
        // "lying:": the object's own axes lie down (z up, -y ahead: the cutscenes' buses, 3ds Max
        // exports), its keys the same as any path's
        // "fov:<degrees>[,<degrees at the end>]|<keys>": a camera's field of view (40 without it)
        var fov = new[] { 40f };
        if (keys.StartsWith("fov:"))
        {
            int bar = keys.IndexOf('|');
            fov = Floats(keys.Substring(4, bar - 4));
            keys = keys.Substring(bar + 1);
        }
        bool lying = keys.StartsWith("lying:");
        if (lying) keys = keys.Substring(6);
        var ks = keys.Split(';').Select(k => k.Trim()).Where(k => k.Length > 0).ToArray();
        int n = ks.Length;
        if (n < 2)
            throw new InvalidDataException(name + ": a path clip needs two keys");
        var t = new float[n];
        var pos = new float[3][];
        for (int c = 0; c < 3; c++) pos[c] = new float[n];
        var face = new double[n][];
        var given = new float[n][];
        for (int i = 0; i < n; i++)
        {
            int colon = ks[i].IndexOf(':');
            t[i] = F(ks[i].Substring(0, colon));
            string rest = ks[i].Substring(colon + 1);
            int at = rest.IndexOf('@');
            if (at >= 0)
            {
                given[i] = Floats(rest.Substring(at + 1)).Select(v => (float)v).ToArray();
                rest = rest.Substring(0, at);
            }
            string[] parts = rest.Split('>');
            var p = Floats(parts[0]);
            for (int c = 0; c < 3; c++) pos[c][i] = p[c];
            if (parts.Length == 3 && parts[1].Length == 0)
            {
                var f = Floats(parts[2]);
                face[i] = new double[] { f[0] - p[0], f[1] - p[1], f[2] - p[2] };
            }
            else if (parts.Length > 1)
            {
                var f = Floats(parts[1]);
                face[i] = new double[] { f[0] - p[0], 0, f[2] - p[2] };
            }
            if (i > 0 && t[i] <= t[i - 1])
                throw new InvalidDataException(name + ": key times not increasing");
        }
        // the rotation at each key: toward its face point, else along the path there (the
        // centred difference), else the key before's (holding still)
        var rot = new float[4][];
        for (int c = 0; c < 4; c++) rot[c] = new float[n];
        float[] last = null;
        for (int i = 0; i < n; i++)
        {
            double[] d = face[i];
            if (d == null)
            {
                int a = Math.Max(0, i - 1), b = Math.Min(n - 1, i + 1);
                d = new double[] { pos[0][b] - pos[0][a], pos[1][b] - pos[1][a], pos[2][b] - pos[2][a] };
            }
            float[] q = given[i] ?? (Len(d) > 1e-3 ? LookRotation(d) : (last ?? new float[] { 0, 0, 0, 1 }));
            if (lying && given[i] == null && (Len(d) > 1e-3 || last == null))
            {
                float r = (float)Math.Sqrt(0.5);
                q = new[] { r * (q[0] - q[3]), r * (q[1] - q[2]), r * (q[2] + q[1]), r * (q[3] + q[0]) };
            }
            if (last != null && q[0] * last[0] + q[1] * last[1] + q[2] * last[2] + q[3] * last[3] < 0)
                q = q.Select(v => -v).ToArray();
            for (int c = 0; c < 4; c++) rot[c][i] = q[c];
            last = q;
        }
        var ps = pos.Select(v => Slopes(t, v)).ToArray();
        var rs = rot.Select(v => Slopes(t, v)).ToArray();
        var w = new Writer().Str(name).Int(1).Bool(false).Bool(true).Align();
        // m_RotationCurves: one quaternion curve on the root
        w.Int(1).Int(n);
        for (int i = 0; i < n; i++)
        {
            w.Float(t[i]);
            for (int c = 0; c < 4; c++) w.Float(rot[c][i]);
            for (int s = 0; s < 2; s++)
                for (int c = 0; c < 4; c++) w.Float(rs[c][i]);
        }
        w.Int(2).Int(2).Str(curvePath);
        // m_CompressedRotationCurves, then m_PositionCurves: one vector curve on the root
        w.Int(0).Int(1).Int(n);
        for (int i = 0; i < n; i++)
        {
            w.Float(t[i]);
            for (int c = 0; c < 3; c++) w.Float(pos[c][i]);
            for (int s = 0; s < 2; s++)
                for (int c = 0; c < 3; c++) w.Float(ps[c][i]);
        }
        w.Int(2).Int(2).Str(curvePath);
        // m_ScaleCurves; m_FloatCurves: a camera's clip (its keys look at a point) holds the
        // field of view the readable battle cameras hold (40), else the camera keeps the last
        // clip's (Stage 3 Cut01's second shot zooms to 7.6 and Cut02's rebuilt camera kept it);
        // m_PPtrCurves; m_SampleRate, m_WrapMode, m_Bounds
        w.Int(0);
        bool camera = ks.Any(k => k.Contains(">>"));
        if (camera)
        {
            w.Int(1).Int(2);
            float zoom = (fov[fov.Length - 1] - fov[0]) / t[n - 1];
            foreach (float time in new[] { 0f, t[n - 1] })
                w.Float(time).Float(time == 0 ? fov[0] : fov[fov.Length - 1]).Float(zoom).Float(zoom);
            w.Int(2).Int(2).Str("field of view").Str("").Int(20).Int(0).Int(0);
        }
        else
            w.Int(0);
        w.Int(0).Float(60).Int(0);
        for (int i = 0; i < 6; i++) w.Float(0);
        // m_MuscleClipSize, m_MuscleClip: a legacy clip's empty one (as the readable paths')
        Action xform = () => { for (int i = 0; i < 7; i++) w.Float(0); for (int i = 0; i < 5; i++) w.Float(1); };
        Action<int> zeros = k => { for (int i = 0; i < k; i++) w.Float(0); };
        w.Int(0);
        xform(); zeros(8);
        w.Int(4);
        for (int g = 0; g < 4; g++) { xform(); zeros(2); }
        for (int h = 0; h < 2; h++) { xform(); w.Int(20); zeros(20); zeros(4); }
        w.Int(52); zeros(52);
        for (int x = 0; x < 5; x++) xform();
        zeros(4);
        // m_Clip (streamed, dense, constant, binding: empty)
        w.Int(0).Int(0).Int(0).Int(0).Float(0).Float(0).Int(0).Int(0).Int(0);
        // start, stop, orientation offset, level, cycle offset, average angular speed
        w.Float(0).Float(1).Float(0).Float(0).Float(0).Float(0);
        w.Int(134);
        for (int i = 0; i < 134; i++) w.Int(-1);
        w.Int(0);
        // mirror, loop time, loop blends (4), keep original orientation, position Y (set), XZ, height from feet
        foreach (bool b in new[] { false, false, false, false, false, false, false, true, false, false }) w.Bool(b);
        w.Align();
        // m_ClipBindingConstant (generic bindings, PPtr curve mapping)
        w.Int(0).Int(0);
        // in time order (stable): Unity fires a legacy clip's events from a sorted list, an
        // event listed after a later one is skipped
        var evs = events.Split(';').Select(e => e.Trim()).Where(e => e.Length > 0).OrderBy(e => F(e.Split('|')[0])).ToArray();
        w.Int(evs.Length);
        foreach (var e in evs)
        {
            string[] f = e.Split('|');
            if (f.Length != 5)
                throw new InvalidDataException(name + ": event " + e);
            int fileId = 0, pathId = 0;
            if (f[4].Length > 0)
            {
                int colon = f[4].LastIndexOf(':');
                string other = f[4].Substring(0, colon);
                fileId = other.Length == 0 ? 0 : file.Externals.FindIndex(x => x.Path == other) + 1;
                if (fileId == 0 && other.Length > 0)
                {
                    file.Externals.Add(new SerializedFile.External { Guid = new byte[16], Type = 0, Path = other });
                    fileId = file.Externals.Count;
                }
                pathId = int.Parse(f[4].Substring(colon + 1));
            }
            w.Float(F(f[0])).Str(f[1]).Str(f[2]).Int(fileId).Int(pathId).Float(F(f[3])).Int(0).Int(0);
        }
        return w.Bytes();
    }

    // ---- invented bodies: a lost character mesh replaced by a mannequin over its skeleton ----

    /// A 4x4 matrix, row-major (as Unity serializes Matrix4x4f: e00 e01 e02 e03 e10 ...).
    static double[] Mul(double[] a, double[] b)
    {
        var r = new double[16];
        for (int i = 0; i < 4; i++)
            for (int j = 0; j < 4; j++)
                for (int k = 0; k < 4; k++)
                    r[i * 4 + j] += a[i * 4 + k] * b[k * 4 + j];
        return r;
    }

    static double[] Trs(float[] q, float[] t, float[] sc)
    {
        double x = q[0], y = q[1], z = q[2], w = q[3];
        return new double[] {
            (1 - 2 * (y * y + z * z)) * sc[0], (2 * (x * y - z * w)) * sc[1], (2 * (x * z + y * w)) * sc[2], t[0],
            (2 * (x * y + z * w)) * sc[0], (1 - 2 * (x * x + z * z)) * sc[1], (2 * (y * z - x * w)) * sc[2], t[1],
            (2 * (x * z - y * w)) * sc[0], (2 * (y * z + x * w)) * sc[1], (1 - 2 * (x * x + y * y)) * sc[2], t[2],
            0, 0, 0, 1 };
    }

    static double[] Inverse(double[] m)
    {
        // general 4x4 inverse (Gauss-Jordan)
        var a = new double[4, 8];
        for (int i = 0; i < 4; i++)
        {
            for (int j = 0; j < 4; j++) a[i, j] = m[i * 4 + j];
            a[i, 4 + i] = 1;
        }
        for (int c = 0; c < 4; c++)
        {
            int p = c;
            for (int r = c + 1; r < 4; r++) if (Math.Abs(a[r, c]) > Math.Abs(a[p, c])) p = r;
            for (int j = 0; j < 8; j++) { double t = a[c, j]; a[c, j] = a[p, j]; a[p, j] = t; }
            double d = a[c, c];
            for (int j = 0; j < 8; j++) a[c, j] /= d;
            for (int r = 0; r < 4; r++)
                if (r != c)
                {
                    double f = a[r, c];
                    for (int j = 0; j < 8; j++) a[r, j] -= f * a[c, j];
                }
        }
        var inv = new double[16];
        for (int i = 0; i < 4; i++) for (int j = 0; j < 4; j++) inv[i * 4 + j] = a[i, 4 + j];
        return inv;
    }

    static double[] Point(double[] m, double[] v)
    {
        return new double[] { m[0] * v[0] + m[1] * v[1] + m[2] * v[2] + m[3], m[4] * v[0] + m[5] * v[1] + m[6] * v[2] + m[7], m[8] * v[0] + m[9] * v[1] + m[10] * v[2] + m[11] };
    }

    static double[] Dir(double[] m, double[] v)
    {
        var r = new double[] { m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[4] * v[0] + m[5] * v[1] + m[6] * v[2], m[8] * v[0] + m[9] * v[1] + m[10] * v[2] };
        double l = Math.Sqrt(r[0] * r[0] + r[1] * r[1] + r[2] * r[2]);
        return l > 0 ? new[] { r[0] / l, r[1] / l, r[2] / l } : r;
    }

    static double[] Sub(double[] a, double[] b) { return new[] { a[0] - b[0], a[1] - b[1], a[2] - b[2] }; }
    static double Len(double[] a) { return Math.Sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]); }
    static double[] Scale(double[] a, double k) { return new[] { a[0] * k, a[1] * k, a[2] * k }; }
    static double[] Add(double[] a, double[] b) { return new[] { a[0] + b[0], a[1] + b[1], a[2] + b[2] }; }
    static double[] Cross(double[] a, double[] b) { return new[] { a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0] }; }

    /// A segment's radius, as a part of the character's height, by its bone's name.
    static double PartRadius(string from, string to)
    {
        Func<string, string, bool> has = (n, w) => n.IndexOf(w, StringComparison.OrdinalIgnoreCase) >= 0;
        if (has(to, "Thigh")) return 0.085;   // the hips
        if (has(from, "Pelvis")) return 0.12;
        if (has(from, "Spine")) return has(to, "Neck") || has(to, "Clavicle") ? 0.125 : 0.13;
        if (has(from, "Neck")) return 0.05;
        if (has(from, "Clavicle")) return 0.05;
        if (has(from, "UpperArm")) return 0.05;
        if (has(from, "Forearm")) return 0.04;
        if (has(from, "Hand")) return 0.035;
        if (has(from, "Thigh")) return 0.075;
        if (has(from, "Calf")) return 0.055;
        if (has(from, "Foot")) return 0.045;
        return 0.04;
    }

    /// A scene's skinned renderer and its skeleton: the GameObject `objectName` whose
    /// `SkinnedMeshRenderer` references mesh `meshId` (its path id), its bones (Transforms) by name.
    sealed class Rig
    {
        public SerializedFile File;
        public Dictionary<long, SerializedFile.Obj> ById;
        public List<long> Bones;
        public List<string> Names;
        public long Renderer;          // the renderer's Transform
        public Dictionary<long, List<long>> ChildrenOf;

        static long Pid(byte[] d, int at) { return BitConverter.ToInt32(d, at + 4); }

        public string GoName(long g)
        {
            var d = ById[g].Data;
            int n = BitConverter.ToInt32(d, 0), at = 4 + n * 12 + 4;
            return Encoding.UTF8.GetString(d, at + 4, BitConverter.ToInt32(d, at));
        }

        public string TName(long t) { return GoName(Pid(ById[t].Data, 0)); }

        // Transform: game object, rotation, position, scale, children, father
        public long FatherOf(long t) { var d = ById[t].Data; return Pid(d, 52 + 8 * BitConverter.ToInt32(d, 48)); }

        public double[] World(long t)
        {
            var d = ById[t].Data;
            Func<int, int, float[]> fl = (at, n) => Enumerable.Range(0, n).Select(i => BitConverter.ToSingle(d, at + 4 * i)).ToArray();
            var own = Trs(fl(8, 4), fl(24, 3), fl(36, 3));
            long father = FatherOf(t);
            return father == 0 ? own : Mul(World(father), own);
        }

        public static Rig Read(string folder, string scene, string objectName, long meshId)
        {
            var r = new Rig { File = SerializedFile.Read(Path.Combine(folder, scene)) };
            r.ById = r.File.Objects.ToDictionary(o => o.PathId);
            // the renderer: its game object's SkinnedMeshRenderer (class 137), the mesh reference then the bones
            // (several objects of that name, Scene02's CombinedPoly: the one with this mesh)
            var gos = r.File.Objects.Where(o => o.ClassId == GameObjectClass && r.GoName(o.PathId) == objectName
                && Enumerable.Range(0, BitConverter.ToInt32(o.Data, 0)).Any(i => BitConverter.ToInt32(o.Data, 4 + i * 12) == 137)).ToList();
            foreach (var go in gos)
            {
                if (r.Bones != null) break;
                var comps = Enumerable.Range(0, BitConverter.ToInt32(go.Data, 0)).Select(i => new { Class = BitConverter.ToInt32(go.Data, 4 + i * 12), Id = Pid(go.Data, 8 + i * 12) }).ToList();
                r.Renderer = comps.Single(x => x.Class == TransformClass).Id;
                var smr = r.ById[comps.Single(x => x.Class == 137).Id].Data;
                for (int at = 0; at + 12 <= smr.Length && r.Bones == null; at += 4)
                {
                    if (BitConverter.ToInt32(smr, at) == 0 || Pid(smr, at) != meshId) continue;
                    int n = BitConverter.ToInt32(smr, at + 8);
                    if (n <= 0 || at + 12 + 8 * n > smr.Length) continue;
                    var ids = Enumerable.Range(0, n).Select(i => Pid(smr, at + 12 + 8 * i)).ToList();
                    if (ids.All(i => r.ById.ContainsKey(i) && r.ById[i].ClassId == TransformClass)) r.Bones = ids;
                }
            }
            if (r.Bones == null)
                throw new InvalidDataException(scene + " " + objectName + ": no bones after mesh " + meshId);
            r.Names = r.Bones.Select(r.TName).ToList();
            r.ChildrenOf = r.File.Objects.Where(o => o.ClassId == TransformClass).GroupBy(o => r.FatherOf(o.PathId)).ToDictionary(g => g.Key, g => g.Select(o => o.PathId).ToList());
            return r;
        }

        /// The face's direction from the head bone: toward its face rig's nose marker (the
        /// `<name>Face:NoseTop` under the head: Betty's head bone is not a Biped one), else the
        /// Biped head's local +y.
        public double[] FaceFront(long head)
        {
            long nose = Under(head, "Face:NoseTop");
            if (nose != 0)
            {
                var d = Sub(Position(nose), Position(head));
                if (Len(d) > 0) return Scale(d, 1 / Len(d));
            }
            return Dir(World(head), new double[] { 0, 1, 0 });
        }

        /// The head's ball centre: 0.06 of the height above the head bone, 0.01 toward the face.
        /// (The face rigs' eye joints sit higher than the faces' eyes: a ball on them floated.)
        public double[] HeadCentre(long head, double[] up, double height)
        {
            var front = FaceFront(head);
            front = Sub(front, Scale(up, Dot(front, up))); front = Scale(front, 1 / Len(front));
            return Add(Position(head), Add(Scale(up, 0.06 * height), Scale(front, 0.01 * height)));
        }

        public double[] Position(long t) { var w = World(t); return new[] { w[3], w[7], w[11] }; }

        /// A transform under `t` whose name ends with `suffix`.
        public long Under(long t0, string suffix)
        {
            var todo = new Stack<long>(); todo.Push(t0);
            while (todo.Count > 0)
            {
                long t = todo.Pop();
                if (TName(t).EndsWith(suffix)) return t;
                List<long> k;
                if (ChildrenOf.TryGetValue(t, out k)) foreach (long c in k) todo.Push(c);
            }
            return 0;
        }

        /// A transform of the character by name: the nearest, under the renderer's fathers.
        public long Find(string name)
        {
            for (long root = FatherOf(Renderer); root != 0; root = FatherOf(root))
            {
                var todo = new Stack<long>(); todo.Push(root);
                while (todo.Count > 0)
                {
                    long t = todo.Pop();
                    if (TName(t).Equals(name, StringComparison.OrdinalIgnoreCase)) return t;
                    List<long> k;
                    if (ChildrenOf.TryGetValue(t, out k)) foreach (long c in k) todo.Push(c);
                }
            }
            return 0;
        }
    }

    /// A readable uncompressed mesh (4.6): vertices, normals, first UVs, skin, triangles, bind poses.
    sealed class SkinMesh
    {
        public List<double[]> V = new List<double[]>(), N = new List<double[]>();
        public List<float[]> UV = new List<float[]>();
        public List<int[]> BoneIndex = new List<int[]>();
        public List<float[]> Weight = new List<float[]>();
        public List<int> Tris = new List<int>();
        public List<double[]> Bind = new List<double[]>();

        public static SkinMesh Read(byte[] d)
        {
            var m = new SkinMesh();
            Func<int, int> I = a => BitConverter.ToInt32(d, a);
            Func<int, float> F = a => BitConverter.ToSingle(d, a);
            int at = 4 + (I(0) + 3) / 4 * 4;
            var subs = new List<int[]>();
            int ns = I(at); at += 4;
            for (int i = 0; i < ns; i++, at += 44) subs.Add(new[] { I(at), I(at + 4), I(at + 8) });
            for (int i = 0; i < 4; i++, at += 4)
                if (I(at) != 0) throw new InvalidDataException("mesh with blend shapes");
            int nb = I(at); at += 4;
            for (int i = 0; i < nb; i++, at += 64) m.Bind.Add(Enumerable.Range(0, 16).Select(k => (double)F(at + 4 * k)).ToArray());
            at += 4 + I(at) * 4;          // bone name hashes
            at += 4 + 8;                  // root bone hash, flags
            int ib = I(at); at += 4;
            int index = at; at += (ib + 3) / 4 * 4;
            int nskin = I(at); at += 4;
            for (int i = 0; i < nskin; i++, at += 32)
            {
                m.Weight.Add(new[] { F(at), F(at + 4), F(at + 8), F(at + 12) });
                m.BoneIndex.Add(new[] { I(at + 16), I(at + 20), I(at + 24), I(at + 28) });
            }
            at += 4;                      // current channels
            int count = I(at); at += 4;
            int nch = I(at); at += 4;
            var ch = new List<byte[]>();
            for (int i = 0; i < nch; i++, at += 4) ch.Add(new[] { d[at], d[at + 1], d[at + 2], d[at + 3] });
            int nst = I(at); at += 4;
            var st = new List<int[]>();
            for (int i = 0; i < nst; i++, at += 12) st.Add(new[] { I(at + 4), d[at + 8] });
            at += 4;
            int data = at;
            Func<int, int, int, double[]> read = (c, v, dim) =>
            {
                if (ch[c][2] != 0 || ch[c][3] < dim) throw new InvalidDataException("mesh channel " + c + ": not float");
                int a = data + st[ch[c][0]][0] + v * st[ch[c][0]][1] + ch[c][1];
                return Enumerable.Range(0, dim).Select(k => (double)F(a + 4 * k)).ToArray();
            };
            for (int v = 0; v < count; v++)
            {
                m.V.Add(read(0, v, 3));
                m.N.Add(read(1, v, 3));
                var uv = read(3, v, 2);
                m.UV.Add(new[] { (float)uv[0], (float)uv[1] });
            }
            foreach (var s in subs)
            {
                if (s[2] != 0) throw new InvalidDataException("mesh topology " + s[2]);
                for (int i = 0; i < s[1]; i++) m.Tris.Add(BitConverter.ToUInt16(d, index + s[0] + 2 * i));
            }
            return m;
        }
    }

    /// A side's mirror name (Biped: "Bip01 L Hand" <-> "Bip01 R Hand", "chest l" <-> "chest r").
    static string MirrorName(string n)
    {
        var w = n.Split(' ');
        for (int i = 0; i < w.Length; i++)
        {
            if (w[i] == "L") w[i] = "R"; else if (w[i] == "R") w[i] = "L";
            else if (w[i] == "l") w[i] = "r"; else if (w[i] == "r") w[i] = "l";
            else if (w[i].StartsWith("L") && w[i].Length > 1 && char.IsUpper(w[i][1])) w[i] = "R" + w[i].Substring(1);
            else if (w[i].StartsWith("R") && w[i].Length > 1 && char.IsUpper(w[i][1])) w[i] = "L" + w[i].Substring(1);
        }
        return string.Join(" ", w);
    }

    /// The stand-in bodies' texture layouts: where on the character's texture a body part looks.
    /// `jack`: Jack_Diffuse's own atlas (readable in sharedassets61): the vest, the trousers, the
    /// boots, the half face (mirrored); `sheet`: the generated textures of `SheetTexture` (a 4x4
    /// grid of cells, one per part). u runs round the part from its front (|angle| 0) to its back
    /// (pi), v along it (0 at the part's start: the hip for a leg, the pelvis for the torso).
    static readonly string[] SheetCells = { "skin", "hair", "top", "sleeve", "hips", "thigh", "calf", "shoe", "hat", "shoulder", "forearm", "hand", "face", "glasses", "band" };

    static float[] PartUv(string layout, string part, double angle, double t)
    {
        double a = Math.Min(1, Math.Abs(angle) / Math.PI);   // 0 front, 1 back
        t = Math.Max(0, Math.Min(1, t));
        Func<double, double, double, double, float[]> rect = (u0, u1, v0, v1) =>
            new[] { (float)(u1 + (u0 - u1) * a), (float)(v0 + (v1 - v0) * t) };
        if (layout == "jack")
        {
            switch (part)
            {
                case "top": return rect(0.02, 0.45, 0.03, 0.43);           // the striped vest (buttons at the front)
                case "hips": return rect(0.54, 0.74, 0.40, 0.47);          // the trousers' top
                case "thigh": return rect(0.54, 0.74, 0.47, 0.26);
                case "calf": return rect(0.54, 0.74, 0.26, 0.04);
                case "shoe": case "hand": return new[] { 0.33f, 0.80f };   // black leather (boots, gloves)
                case "shoulder": case "sleeve": return rect(0.30, 0.45, 0.52, 0.58);   // the shirt
                case "face":
                    // the half face (nose at the atlas' left edge, the ear at 0.2), mirrored
                    double b = Math.Min(1, Math.Abs(angle) / (Math.PI / 2));
                    if (b < 1) return new[] { (float)(0.005 + 0.2 * b), (float)(0.64 + 0.33 * t) };
                    return new[] { 0.10f, 0.63f };                                 // the back: skin (the hair's cap over it)
                default: return new[] { 0.10f, 0.63f };                    // skin (the neck)
            }
        }
        int cell = Array.IndexOf(SheetCells, part);
        if (cell < 0) cell = 0;
        // a cell of the 4x4 grid, image rows from the top (v = 1), 1/32 kept clear at each edge
        double cu = (cell % 4) / 4.0, cv = 1 - (cell / 4 + 1) / 4.0, e = 1 / 32.0;
        if (part == "face")
        {
            // the face cell: the front half of the head (the back is hair)
            if (Math.Abs(angle) > Math.PI / 2) return PartUv(layout, "hair", angle, t);
            a = Math.Abs(angle) / (Math.PI / 2);
        }
        return new[] { (float)(cu + e + (0.25 - 2 * e) * (1 - a)), (float)(cv + e + (0.25 - 2 * e) * (part == "top" ? t : 1 - t)) };
    }

    /// A generated character texture for the `sheet` layout (lost-objects.tsv kind `texture`,
    /// stand-in `sheet:<part>=RRGGBB[/stripes=RRGGBB][/fade=RRGGBB][/split=RRGGBB@fraction],...`):
    /// each cell its part's colour, after a cabinet video (skin for the parts not named);
    /// `stripes` draws 6 vertical stripes round the part, `fade` blends to a colour at the cell's
    /// bottom (a print's lower half), `split` paints the cell's top fraction another colour
    /// (shorts over a bare thigh).
    static byte[] SheetTexture(string name, string spec)
    {
        var parts = spec.Split(',').Select(p => p.Split('=')).ToDictionary(p => p[0], p => string.Join("=", p.Skip(1)));
        Func<string, int[]> rgb = h => { int c = Convert.ToInt32(h, 16); return new[] { c >> 16 & 255, c >> 8 & 255, c & 255 }; };
        string skin = parts.ContainsKey("skin") ? parts["skin"] : "C8987C";
        // `face=RRGGBB/photo=<hero>`: the face cell painted from the cabinet video (FacePhoto), the
        // sheet 1024 wide then
        byte[] photo = null;
        if (parts.ContainsKey("face") && parts["face"].Contains("/photo="))
        {
            var f = parts["face"].Split('/');
            photo = FacePhoto(f.First(x => x.StartsWith("photo=")).Substring(6), 256, rgb(f[0]));
        }
        int size = photo != null ? 1024 : 256, cs = size / 4;
        var pixels = new byte[size * size * 4];
        for (int cell = 0; cell < 16; cell++)
        {
            string part = cell < SheetCells.Length ? SheetCells[cell] : "skin";
            string desc = parts.ContainsKey(part) ? parts[part] : skin;
            var fields = desc.Split('/');
            var baseColor = rgb(fields[0]);
            int x0 = cell % 4 * cs, y0 = cell / 4 * cs;
            for (int y = 0; y < cs; y++)
                for (int x = 0; x < cs; x++)
                {
                    double fx = x / (cs - 1.0), fy = y / (cs - 1.0);
                    if (part == "face" && photo != null)
                    {
                        // the photo's rows from the bottom, as the sheet's
                        int pp = ((size - 1 - (y0 + y)) * size + x0 + x) * 4, po = ((cs - 1 - y) * cs + x) * 4;
                        for (int k = 0; k < 4; k++) pixels[pp + k] = photo[po + k];
                        continue;
                    }
                    var c = baseColor.Select(v => (double)v).ToArray();
                    foreach (var f in fields.Skip(1))
                    {
                        var kv = f.Split('=');
                        if (kv[0] == "stripes")
                        {
                            // soft vertical stripes (6 across the cell: round the part)
                            double s = 0.5 + 0.5 * Math.Cos(fx * Math.PI * 12);
                            var o = rgb(kv[1]);
                            for (int k = 0; k < 3; k++) c[k] = c[k] + (o[k] - c[k]) * s * 0.8;
                        }
                        else if (kv[0] == "fade")
                        {
                            double s = Math.Max(0, Math.Min(1, (fy - 0.45) / 0.5));
                            var o = rgb(kv[1]);
                            for (int k = 0; k < 3; k++) c[k] = c[k] + (o[k] - c[k]) * s;
                        }
                        else if (kv[0] == "split")
                        {
                            var at = kv[1].Split('@');
                            if (fy < double.Parse(at[1], System.Globalization.CultureInfo.InvariantCulture))
                            {
                                var o = rgb(at[0]);
                                for (int k = 0; k < 3; k++) c[k] = o[k];
                            }
                        }
                    }
                    int p = ((size - 1 - (y0 + y)) * size + x0 + x) * 4;   // rows from the bottom (v = 0)
                    pixels[p] = (byte)c[0]; pixels[p + 1] = (byte)c[1]; pixels[p + 2] = (byte)c[2]; pixels[p + 3] = 255;
                }
        }
        return Texture(name, size, pixels, 1);
    }

    /// A lost skinned character mesh's stand-in (lost-objects.tsv kind `mesh`, stand-in
    /// `body:<scene>:<object>[:option=value...]`): a mannequin made over the skeleton of the
    /// character's `SkinnedMeshRenderer` (the GameObject `objectName` in `scene`, whose mesh is
    /// `meshId`): a rounded segment from each bone to each of its child bones (no fingers, twist
    /// bones or the face's markers), a ball for the head, each held whole by its bone, its UVs on
    /// the character's texture by `layout` (`PartUv`). Options: `layout=jack|sheet`; `arm=<file>/
    /// <mesh id>/<scene>/<object>`: a readable mesh of one of the character's arms (the first
    /// person arms of Stage 3's punch QTE, sharedassets61) put on in place of the mannequin's
    /// arms, posed on the body's skeleton through its own bones (by name) and mirrored for the
    /// other arm (Biped: a side's bone frame is the other's mirrored, local z negated);
    /// `armuv=keep` keeps its UVs (its texture is the body's), else they are the hand's part;
    /// `hat=1` a straw hat over the head. Bind
    /// poses from the scene's pose, the mesh in the renderer's space; the rest of the mesh (the
    /// empty compressed mesh) is a readable mesh's (sharedassets61's Jack arm).
    static byte[] BodyMesh(string folder, string scene, string objectName, long meshId, string name, string[] options)
    {
        var opt = options.Select(o => o.Split('=')).ToDictionary(o => o[0], o => o.Length > 1 ? o[1] : "1");
        string layout = opt.ContainsKey("layout") ? opt["layout"] : "jack";
        var rig = Rig.Read(folder, scene, objectName, meshId);
        var bones = rig.Bones; var names = rig.Names;
        var worlds = bones.Select(rig.World).ToList();
        var pos = worlds.Select(w => new[] { w[3], w[7], w[11] }).ToList();
        var rendererWorld = rig.World(rig.Renderer);
        var toRenderer = Inverse(rendererWorld);
        Func<string, int> find = w => names.FindIndex(n => n.Equals(w.Trim(), StringComparison.OrdinalIgnoreCase) || n.EndsWith(w, StringComparison.OrdinalIgnoreCase));
        int head = find(" Head"), pelvis = find(" Pelvis"), neck = find(" Neck"), spine = find(" Spine");
        string bodyPart = opt.ContainsKey("part") ? opt["part"] : null;
        if (bodyPart == "down")
        {
            // `part=down`: the legs' own mesh (the Doctor's doctor_down: no head bone)
            var legs = new MeshLists();
            LoftBody(rig, opt["shape"], false, legs, uv => uv, bodyPart);
            return SkinnedMeshBytes(folder, name, bones, worlds, rendererWorld, legs.V, legs.N, legs.UV, legs.BI, legs.BW, legs.T, objectName + " " + scene, 1);
        }
        if (head < 0 || pelvis < 0)
            throw new InvalidDataException(objectName + ": no head or pelvis bone");
        // the height: pelvis to head is about 0.62 of it
        double height = Len(Sub(pos[head], pos[pelvis])) / 0.62;
        // the character's front: Biped's spine and head frames look along their local +y
        var front = Dir(worlds[spine >= 0 ? spine : pelvis], new double[] { 0, 1, 0 });
        var headFront = rig.FaceFront(bones[head]);
        var up = Sub(pos[neck >= 0 ? neck : head], pos[pelvis]); up = Scale(up, 1 / Len(up));
        // the whole skeleton under the pelvis (bones the mesh does not use too: Bruce's forearms)
        Func<long, string> tName = rig.TName;
        Func<string, bool> skipped = n => new[] { "Finger", "Twist", "Nub", "chest", "hair", "Marker", "face", "Ponytail", "bag", "hat", "Bone_", "Footsteps" }
            .Any(w => n.IndexOf(w, StringComparison.OrdinalIgnoreCase) >= 0);
        // a transform's bone in the mesh: itself, a used child (a twist bone) or the nearest used father
        Func<long, int> weightBone = t =>
        {
            int i = bones.IndexOf(t);
            if (i >= 0) return i;
            List<long> kids0;
            if (rig.ChildrenOf.TryGetValue(t, out kids0))
                foreach (long k in kids0) if (bones.Contains(k)) return bones.IndexOf(k);
            for (long f = rig.FatherOf(t); f != 0; f = rig.FatherOf(f))
                if (bones.Contains(f)) return bones.IndexOf(f);
            return pelvis;
        };
        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>(); var tris = new List<int>();
        var skinIndex = new List<int[]>(); var skinWeight = new List<float[]>();
        // a rounded segment (an ellipsoid from a to b), its UVs by part: round from the reference
        // front, along from a; tAt maps a point to its v (null: along the segment)
        Action<double[], double[], double, double, int, string, double[], Func<double[], double>> ellipsoid = (a, b, r, extra, bone, part, reference, tAt) =>
        {
            var axis = Sub(b, a); double l = Len(axis);
            var u = l > 1e-6 ? Scale(axis, 1 / l) : new double[] { 0, 1, 0 };
            var c = Scale(Add(a, b), 0.5);
            double half = l / 2 + extra;
            var f = Sub(reference, Scale(u, Dot(reference, u)));
            if (Len(f) < 0.2) { f = Math.Abs(u[1]) < 0.9 ? Cross(u, new double[] { 0, 1, 0 }) : Cross(u, new double[] { 1, 0, 0 }); }
            var p = Scale(f, 1 / Len(f)); var q = Cross(u, p);
            const int rings = 10, sides = 16;
            int first = verts.Count;
            for (int i = 0; i <= rings; i++)
            {
                double th = Math.PI * i / rings, along = -Math.Cos(th), around = Math.Sin(th);
                for (int j = 0; j <= sides; j++)
                {
                    double ph = 2 * Math.PI * j / sides;
                    var radial = Add(Scale(p, Math.Cos(ph)), Scale(q, Math.Sin(ph)));
                    var v = Add(c, Add(Scale(u, along * half), Scale(radial, around * r)));
                    verts.Add(v);
                    var n = Add(Scale(u, along / half), Scale(radial, around / r));
                    normals.Add(Scale(n, 1 / Len(n)));
                    double t = tAt != null ? tAt(v) : l > 1e-6 ? (along * half + l / 2) / l : (along + 1) / 2;
                    uvs.Add(PartUv(layout, part, ph > Math.PI ? ph - 2 * Math.PI : ph, t));
                    skinIndex.Add(new[] { bone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                }
            }
            for (int i = 0; i < rings; i++)
                for (int j = 0; j < sides; j++)
                {
                    int a0 = first + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                    tris.AddRange(new[] { a0, b0, a1, a1, b0, b1 });
                }
        };
        Func<long, double[]> at3 = t => { var w = rig.World(t); return new[] { w[3], w[7], w[11] }; };
        Func<string, string, bool> has = (n, w) => n.IndexOf(w, StringComparison.OrdinalIgnoreCase) >= 0;
        // the torso's v: from the pelvis (0) to the neck (1)
        var neckAt = pos[neck >= 0 ? neck : head];
        Func<double[], double> torsoT = v => Dot(Sub(v, pos[pelvis]), Sub(neckAt, pos[pelvis])) / Dot(Sub(neckAt, pos[pelvis]), Sub(neckAt, pos[pelvis]));
        bool arms = opt.ContainsKey("arm");
        // `wide=1`: the texture is a readable atlas (left) beside the painted sheet (right)
        bool wide = opt.ContainsKey("wide");
        Func<float[], float[]> sheetUv = uv => wide ? new[] { 0.5f + uv[0] / 2, uv[1] } : uv;
        var walk = new Stack<long>();
        if (opt.ContainsKey("shape"))
            // `shape=<hero>`: the lofted body of hero-bodies.tsv (MonsterEyeHeroes.cs)
            LoftBody(rig, opt["shape"], arms, new MeshLists { V = verts, N = normals, UV = uvs, T = tris, BI = skinIndex, BW = skinWeight }, sheetUv, bodyPart);
        else
            walk.Push(bones[pelvis]);
        while (walk.Count > 0)
        {
            long t = walk.Pop();
            string n = tName(t);
            List<long> all;
            if (!rig.ChildrenOf.TryGetValue(t, out all)) all = new List<long>();
            var kids = all.Where(k => !skipped(tName(k))).ToList();
            foreach (long k in kids) walk.Push(k);
            if (has(n, "Head") && !has(n, "Point")) continue;   // the ball below
            if (arms && (has(n, "UpperArm") || has(n, "Forearm") || has(n, "Hand"))) continue;   // the readable arms below
            bool leg = has(n, "Thigh") || has(n, "Calf") || has(n, "Foot") || has(n, "Toe");
            bool hand = has(n, "Hand");
            int bone = weightBone(t);
            var from = at3(t);
            if (hand)
            {
                // the fingers' first bones give the hand's direction
                var fingers = all.Where(k => has(tName(k), "Finger")).ToList();
                if (fingers.Count > 0)
                {
                    var end = Scale(fingers.Select(at3).Aggregate(new double[3], Add), 1.0 / fingers.Count);
                    ellipsoid(from, Add(from, Scale(Sub(end, from), 1.6)), 0.035 * height, 0.02 * height, bone, "hand", front, null);
                }
                continue;
            }
            if (has(n, "Toe")) continue;
            foreach (long k in kids)
            {
                string kn = tName(k);
                double r = PartRadius(n, kn) * height;
                string part = has(kn, "Thigh") ? "hips" : has(n, "Thigh") ? "thigh" : has(n, "Calf") ? "calf" : has(n, "Foot") ? "shoe"
                    : has(n, "Clavicle") ? "shoulder" : has(n, "UpperArm") ? "sleeve" : has(n, "Forearm") ? "forearm" : has(n, "Neck") && has(kn, "Head") ? "skin" : "top";
                ellipsoid(from, at3(k), r, r * 0.4, bone, part, front, part == "top" ? torsoT : null);
            }
            if (kids.Count == 0 && has(n, "Foot"))
            {
                // no toe bone: the foot forward along the bone's own axis
                var fwd = Dir(rig.World(t), new double[] { 0, 1, 0 });
                ellipsoid(from, Add(from, Scale(fwd, 0.14 * height)), 0.045 * height, 0.02 * height, bone, "shoe", front, null);
            }
        }
        var headUp = neck >= 0 ? Sub(pos[head], pos[neck]) : up;
        headUp = Scale(headUp, 1 / Len(headUp));
        var headCentre = rig.HeadCentre(bones[head], headUp, height);
        if (!opt.ContainsKey("face"))
        {
            // the head: a ball above the head bone, away from the neck, the face toward the head's front
            var a = Sub(headCentre, Scale(headUp, 0.03 * height)); var b = Add(headCentre, Scale(headUp, 0.03 * height));
            ellipsoid(a, b, 0.065 * height, 0.045 * height, head, "face", headFront, v => (Dot(Sub(v, headCentre), headUp) / (0.075 * height) + 1) / 2);
        }
        if (opt.ContainsKey("hat") && opt.ContainsKey("face"))
        {
            // the hat over the face rig's head (`face=<hero>`: hero-faces.tsv)
            FaceHat(Face.Get(folder, opt["face"]), head, PartUv(layout, "hat", 0, 0.5), PartUv(layout, "band", 0, 0.5), verts, normals, uvs, tris, skinIndex, skinWeight);
        }
        else if (opt.ContainsKey("hat"))
        {
            // a straw hat: a brim and a crown
            var brim = Add(headCentre, Scale(headUp, 0.05 * height));
            ellipsoid(Sub(brim, Scale(headUp, 0.004 * height)), Add(brim, Scale(headUp, 0.004 * height)), 0.16 * height, 0.004 * height, head, "hat", headFront, null);
            var crown = Add(headCentre, Scale(headUp, 0.075 * height));
            ellipsoid(Sub(crown, Scale(headUp, 0.025 * height)), Add(crown, Scale(headUp, 0.025 * height)), 0.072 * height, 0.02 * height, head, "hat", headFront, null);
        }
        if (arms)
        {
            // the readable arm, posed on this skeleton (its bones by name), then mirrored
            var a = opt["arm"].Split('/');
            var source = SkinMesh.Read(SerializedFile.Read(Path.Combine(folder, a[0])).Objects.Single(o => o.PathId == long.Parse(a[1]) && o.ClassId == MeshClass).Data);
            var sourceRig = Rig.Read(folder, a[2], a[3], long.Parse(a[1]));
            bool keepUv = opt.ContainsKey("armuv") && opt["armuv"] == "keep";
            foreach (bool mirror in new[] { false, true })
            {
                // the source's bones on this skeleton (the other side's when mirrored); the spine's
                // and the clavicle's (the first person rig holds its shoulders elsewhere) are the
                // upper arm's, the sleeve's top carried on with the arm
                string clavicle = sourceRig.Names.First(n => n.EndsWith("Clavicle"));
                string upperArm = sourceRig.Names.First(n => n.EndsWith("UpperArm"));
                Func<string, bool> middle = n => MirrorName(n) == n;
                Func<string, bool> carried = n => middle(n) || n == clavicle;
                var targetT = sourceRig.Names.Select(n =>
                {
                    if (carried(n)) n = upperArm;
                    string tn = mirror ? MirrorName(n) : n;
                    int i = names.IndexOf(tn);
                    long tt = i >= 0 ? bones[i] : rig.Find(tn);
                    if (tt == 0) throw new InvalidDataException(objectName + ": no bone " + tn + " for the arm");
                    return tt;
                }).ToList();
                var target = targetT.Select(weightBone).ToList();
                // bone k: mesh -> bone local (bind pose), the mirror (local z negated), the target bone's world
                var mats = Enumerable.Range(0, sourceRig.Names.Count).Select(k =>
                {
                    var local = source.Bind[k];
                    if (carried(sourceRig.Names[k]))
                    {
                        long sc = sourceRig.Bones[sourceRig.Names.IndexOf(upperArm)];
                        local = Mul(Mul(Inverse(sourceRig.World(sc)), sourceRig.World(sourceRig.Bones[k])), local);
                    }
                    if (mirror) local = Mul(new double[] { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, -1, 0, 0, 0, 0, 1 }, local);
                    return Mul(rig.World(targetT[k]), local);
                }).ToList();
                int first = verts.Count;
                for (int i = 0; i < source.V.Count; i++)
                {
                    var p = new double[3]; var n = new double[3];
                    for (int k = 0; k < 4; k++)
                    {
                        float w = source.Weight[i][k];
                        if (w <= 0) continue;
                        var m = mats[source.BoneIndex[i][k]];
                        p = Add(p, Scale(Point(m, source.V[i]), w));
                        var dn = new[] { m[0] * source.N[i][0] + m[1] * source.N[i][1] + m[2] * source.N[i][2], m[4] * source.N[i][0] + m[5] * source.N[i][1] + m[6] * source.N[i][2], m[8] * source.N[i][0] + m[9] * source.N[i][1] + m[10] * source.N[i][2] };
                        n = Add(n, Scale(dn, w));
                    }
                    verts.Add(p);
                    normals.Add(Len(n) > 0 ? Scale(n, 1 / Len(n)) : new double[] { 0, 1, 0 });
                    uvs.Add(keepUv ? (wide ? new[] { source.UV[i][0] / 2, source.UV[i][1] } : source.UV[i])
                        : opt.ContainsKey("shape") ? sheetUv(RegionUv("neck", 0, 0.5)) : PartUv(layout, "hand", 0, 0.5));
                    skinIndex.Add(source.BoneIndex[i].Select((k, j) => source.Weight[i][j] > 0 ? target[k] : 0).ToArray());
                    skinWeight.Add(source.Weight[i]);
                }
                // the first person mesh's shoulder end (the shirt flared round a shoulder the first
                // person camera never saw, a collar piece) is left out, the mannequin's shoulder
                // there: the vertices in its own pose before a fifth of the upper arm
                var ua = sourceRig.Position(sourceRig.Bones[sourceRig.Names.IndexOf(upperArm)]);
                var fa = sourceRig.Position(sourceRig.Bones[sourceRig.Names.FindIndex(n => n.EndsWith("Forearm"))]);
                Func<int, bool> shoulder = v =>
                {
                    var p0 = new double[3];
                    for (int k = 0; k < 4; k++)
                        if (source.Weight[v][k] > 0)
                            p0 = Add(p0, Scale(Point(Mul(sourceRig.World(sourceRig.Bones[source.BoneIndex[v][k]]), source.Bind[source.BoneIndex[v][k]]), source.V[v]), source.Weight[v][k]));
                    return Dot(Sub(p0, ua), Sub(fa, ua)) / Dot(Sub(fa, ua), Sub(fa, ua)) < 0.2;
                };
                for (int i = 0; i < source.Tris.Count; i += 3)
                    if (shoulder(source.Tris[i]) || shoulder(source.Tris[i + 1]) || shoulder(source.Tris[i + 2])) continue;
                    else if (mirror) tris.AddRange(new[] { first + source.Tris[i], first + source.Tris[i + 2], first + source.Tris[i + 1] });
                    else tris.AddRange(new[] { first + source.Tris[i], first + source.Tris[i + 1], first + source.Tris[i + 2] });
            }
        }
        return SkinnedMeshBytes(folder, name, bones, worlds, rendererWorld, verts, normals, uvs, skinIndex, skinWeight, tris, objectName + " " + scene, height);
    }

    static double Dot(double[] a, double[] b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }

    /// A lost hair mesh's stand-in (lost-objects.tsv kind `mesh`, stand-in `hair:<scene>:<hair
    /// object>:<body object>`): a cap over the body's head ball (down to the brow at the front,
    /// the nape at the back) and, for the hair's own bones (Betty's ponytail and locks), a
    /// tapering segment from each to its child, each held by its bone.
    static byte[] HairMesh(string folder, string scene, string objectName, string bodyObject, long meshId, string name, string faceHero = null)
    {
        var rig = Rig.Read(folder, scene, objectName, meshId);
        var bones = rig.Bones; var names = rig.Names;
        var worlds = bones.Select(rig.World).ToList();
        var rendererWorld = rig.World(rig.Renderer);
        Func<long, double[]> at3 = t => { var w = rig.World(t); return new[] { w[3], w[7], w[11] }; };
        Func<string, long> bone = n => { long t = rig.Find(n); if (t == 0) throw new InvalidDataException(objectName + ": no " + n); return t; };
        // the body's head, neck and pelvis (its skeleton's names)
        long headT = bones.FirstOrDefault(t => rig.TName(t).EndsWith("head", StringComparison.OrdinalIgnoreCase));
        if (headT == 0) throw new InvalidDataException(objectName + ": no head bone");
        var headP = at3(headT);
        // the nearest skeleton's neck and pelvis (Bip01: Jack, Bip001: Betty and Bruce)
        string pre = new[] { "Bip01", "Bip001" }.Where(n => rig.Find(n + " Neck") != 0).OrderBy(n => Len(Sub(at3(rig.Find(n + " Neck")), headP))).First();
        var neckP = at3(bone(pre + " Neck")); var pelvisP = at3(bone(pre + " Pelvis"));
        double height = Len(Sub(headP, pelvisP)) / 0.62;
        var headUp = Sub(headP, neckP); headUp = Scale(headUp, 1 / Len(headUp));
        var front = rig.FaceFront(headT);
        front = Sub(front, Scale(headUp, Dot(front, headUp))); front = Scale(front, 1 / Len(front));
        var side = Cross(headUp, front);
        var centre = rig.HeadCentre(headT, headUp, height);
        int headBone = names.IndexOf(rig.TName(headT));
        if (headBone < 0) headBone = 0;
        var verts = new List<double[]>(); var normals = new List<double[]>(); var uvs = new List<float[]>(); var tris = new List<int>();
        var skinIndex = new List<int[]>(); var skinWeight = new List<float[]>();
        bool cards = faceHero != null && BodyRow(faceHero, "hair").Count > 0;
        if (faceHero != null)
            FaceCap(Face.Get(folder, faceHero), headBone, verts, normals, uvs, tris, skinIndex, skinWeight, cards ? StrandCapUv : null);
        if (cards)
        {
            // strand cards (MonsterEyeHeroes.cs, hero-bodies.tsv), the hair bones' locks among them
            HairCards(Face.Get(folder, faceHero), faceHero, rig, new MeshLists { V = verts, N = normals, UV = uvs, T = tris, BI = skinIndex, BW = skinWeight }, headBone);
            return SkinnedMeshBytes(folder, name, bones, worlds, rendererWorld, verts, normals, uvs, skinIndex, skinWeight, tris, objectName + " " + scene, height);
        }
        else
        {
            // the cap: a ball a little larger than the head's, cut below a line from the brow to the nape
            const int rings = 14, sides = 20;
            double rx = 0.074 * height, ry = 0.085 * height;   // over the head's ball (0.065 and 0.075)
            var index = new int[(rings + 1) * (sides + 1)];
            for (int i = 0; i <= rings; i++)
                for (int j = 0; j <= sides; j++)
                {
                    double th = Math.PI * i / rings, ph = 2 * Math.PI * j / sides;
                    var dir = Add(Scale(headUp, Math.Cos(th)), Add(Scale(front, Math.Sin(th) * Math.Cos(ph)), Scale(side, Math.Sin(th) * Math.Sin(ph))));
                    double f = Dot(dir, front), upness = Dot(dir, headUp);
                    index[i * (sides + 1) + j] = -1;
                    if (upness < -0.125 + 0.475 * f) continue;
                    index[i * (sides + 1) + j] = verts.Count;
                    verts.Add(Add(centre, Add(Scale(headUp, upness * ry), Add(Scale(front, f * rx), Scale(side, Dot(dir, side) * rx)))));
                    normals.Add(dir);
                    uvs.Add(new[] { (float)j / sides, (float)i / rings });
                    skinIndex.Add(new[] { headBone, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                }
            for (int i = 0; i < rings; i++)
                for (int j = 0; j < sides; j++)
                {
                    int a0 = index[i * (sides + 1) + j], a1 = index[i * (sides + 1) + j + 1], b0 = index[(i + 1) * (sides + 1) + j], b1 = index[(i + 1) * (sides + 1) + j + 1];
                    if (a0 >= 0 && b0 >= 0 && a1 >= 0) tris.AddRange(new[] { a0, b0, a1 });
                    if (a1 >= 0 && b0 >= 0 && b1 >= 0) tris.AddRange(new[] { a1, b0, b1 });
                }
        }
        // the hair's own bones: a tapering segment to each child (the last one on along its father's line)
        for (int k = 0; k < bones.Count; k++)
        {
            if (k == headBone || !names[k].StartsWith("hair", StringComparison.OrdinalIgnoreCase)) continue;
            var from = at3(bones[k]);
            List<long> kids;
            var to = rig.ChildrenOf.TryGetValue(bones[k], out kids) && kids.Count > 0 ? at3(kids[0])
                : Add(from, Scale(Sub(from, at3(rig.FatherOf(bones[k]))), 0.8));
            double r = 0.022 * height;
            var axis = Sub(to, from); double l = Len(axis);
            if (l < 1e-6) continue;
            var u = Scale(axis, 1 / l);
            var p = Math.Abs(u[1]) < 0.9 ? Cross(u, new double[] { 0, 1, 0 }) : Cross(u, new double[] { 1, 0, 0 });
            p = Scale(p, 1 / Len(p)); var q = Cross(u, p);
            const int rings = 6, sides = 8;
            int first = verts.Count;
            for (int i = 0; i <= rings; i++)
            {
                double th = Math.PI * i / rings, along = -Math.Cos(th), around = Math.Sin(th);
                for (int j = 0; j <= sides; j++)
                {
                    double ph = 2 * Math.PI * j / sides;
                    var radial = Add(Scale(p, Math.Cos(ph)), Scale(q, Math.Sin(ph)));
                    verts.Add(Add(Scale(Add(from, to), 0.5), Add(Scale(u, along * (l / 2 + r * 0.5)), Scale(radial, around * r))));
                    normals.Add(radial);
                    uvs.Add(new[] { (float)j / sides, (float)i / rings });
                    skinIndex.Add(new[] { k, 0, 0, 0 }); skinWeight.Add(new[] { 1f, 0, 0, 0 });
                }
            }
            for (int i = 0; i < rings; i++)
                for (int j = 0; j < sides; j++)
                {
                    int a0 = first + i * (sides + 1) + j, a1 = a0 + 1, b0 = a0 + sides + 1, b1 = b0 + 1;
                    tris.AddRange(new[] { a0, b0, a1, a1, b0, b1 });
                }
        }
        return SkinnedMeshBytes(folder, name, bones, worlds, rendererWorld, verts, normals, uvs, skinIndex, skinWeight, tris, objectName + " " + scene, height);
    }

    /// A skinned mesh (4.6) from world-space vertices, bind poses from the bones' world matrices.
    static byte[] SkinnedMeshBytes(string folder, string name, List<long> bones, List<double[]> worlds, double[] rendererWorld,
        List<double[]> verts, List<double[]> normals, List<float[]> uvs, List<int[]> skinIndex, List<float[]> skinWeight, List<int> tris, string what, double height, int subMeshes = 1, List<int> counts = null)
    {
        if (verts.Count > 65535)
            throw new InvalidDataException(name + ": too many vertices");
        var toRenderer = Inverse(rendererWorld);
        // into the renderer's space; bind poses: bone from the renderer's space
        var normalMatrix = Inverse(toRenderer); // its transpose is used below (inverse transpose of toRenderer)
        var bind = worlds.Select(w => Mul(Inverse(w), rendererWorld)).ToList();
        var local = verts.Select(v => Point(toRenderer, v)).ToList();
        var localNormals = normals.Select(n =>
        {
            var t = new[] { normalMatrix[0] * n[0] + normalMatrix[4] * n[1] + normalMatrix[8] * n[2], normalMatrix[1] * n[0] + normalMatrix[5] * n[1] + normalMatrix[9] * n[2], normalMatrix[2] * n[0] + normalMatrix[6] * n[1] + normalMatrix[10] * n[2] };
            return Scale(t, 1 / Len(t));
        }).ToList();
        var min = new double[3]; var max = new double[3];
        for (int a = 0; a < 3; a++) { min[a] = local.Min(v => v[a]); max[a] = local.Max(v => v[a]); }
        Func<Writer, Writer> aabb = w => w.Float((float)((min[0] + max[0]) / 2)).Float((float)((min[1] + max[1]) / 2)).Float((float)((min[2] + max[2]) / 2))
            .Float((float)((max[0] - min[0]) / 2)).Float((float)((max[1] - min[1]) / 2)).Float((float)((max[2] - min[2]) / 2));

        // Mesh (4.6): name, sub-meshes, blend shapes, bind poses, bone name hashes, root bone hash,
        // compression and keep flags, index buffer, skin, vertex data, compressed mesh, AABB, usage
        // `subMeshes`: the renderer's other materials get an empty triangle each (Unity draws the
        // last sub-mesh again with a material past the sub-meshes)
        // (`counts`: the sub-meshes' own index counts, `tris` one after the other)
        int padded = counts == null ? subMeshes - 1 : 0;
        var m = new Writer().Str(name).Int(subMeshes).Int(0).Int(counts == null ? tris.Count : counts[0]).Int(0).Int(0).Int(verts.Count);
        aabb(m);
        for (int i = 1, first = counts == null ? 0 : counts[0]; counts != null && i < subMeshes; first += counts[i++]) { m.Int(first * 2).Int(counts[i]).Int(0).Int(0).Int(verts.Count); aabb(m); }
        for (int i = 1; counts == null && i < subMeshes; i++) { m.Int(tris.Count * 2 + 6 * (i - 1)).Int(3).Int(0).Int(0).Int(verts.Count); aabb(m); }
        m.Int(0).Int(0).Int(0).Int(0);
        m.Int(bind.Count);
        foreach (var b in bind) foreach (double e in b) m.Float((float)e);
        m.Int(bones.Count);
        foreach (var b in bones) m.UInt(0);
        m.UInt(0);
        m.Raw(new byte[] { 0, 0, 1, 1, 1 }).Align();
        m.Int(tris.Count * 2 + 6 * padded);
        foreach (int t in tris) m.Raw(BitConverter.GetBytes((ushort)t));
        m.Raw(new byte[6 * padded]);
        m.Align();
        m.Int(verts.Count);
        for (int i = 0; i < verts.Count; i++)
        {
            foreach (float w in skinWeight[i]) m.Float(w);
            foreach (int b in skinIndex[i]) m.Int(b);
        }
        // one stream: position, normal, uv, tangent (48 bytes)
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
            var v = local[i]; var n = localNormals[i];
            var t = Math.Abs(n[1]) < 0.9 ? Cross(n, new double[] { 0, 1, 0 }) : Cross(n, new double[] { 1, 0, 0 });
            t = Scale(t, 1 / Len(t));
            m.Float((float)v[0]).Float((float)v[1]).Float((float)v[2]).Float((float)n[0]).Float((float)n[1]).Float((float)n[2])
                .Float(uvs[i][0]).Float(uvs[i][1]).Float((float)t[0]).Float((float)t[1]).Float((float)t[2]).Float(1);
        }
        m.Align();
        var tail = MeshTail(SerializedFile.Read(Path.Combine(folder, "sharedassets61.assets")).Objects.Single(o => o.PathId == 16 && o.ClassId == MeshClass).Data);
        // the template's compressed mesh (empty), then the AABB and usage flags
        m.Raw(tail.Take(tail.Length - 28).ToArray());
        aabb(m);
        m.Int(BitConverter.ToInt32(tail, tail.Length - 4));
        Console.WriteLine("{0}: {1} vertices over {2} bones ({3} m tall, {4})", name, verts.Count, bones.Count, height.ToString("0.00"), what);
        if (HeroPreview != null) WriteObj(Path.Combine(HeroPreview, name + ".obj"), verts, normals, uvs, tris);
        return m.Bytes();
    }

    /// An uncompressed mesh's bytes after its vertex data: the compressed mesh, AABB, usage flags.
    static byte[] MeshTail(byte[] d)
    {
        int at = 4 + (BitConverter.ToInt32(d, 0) + 3) / 4 * 4;
        at += 4 + BitConverter.ToInt32(d, at) * 44;                       // sub-meshes
        for (int i = 0; i < 4; i++)
        {
            if (BitConverter.ToInt32(d, at) != 0) throw new InvalidDataException("template mesh has blend shapes");
            at += 4;
        }
        at += 4 + BitConverter.ToInt32(d, at) * 64;                       // bind poses
        at += 4 + BitConverter.ToInt32(d, at) * 4;                        // bone name hashes
        at += 4 + 8;                                                      // root bone hash, flags
        if (d[at - 8] != 0) throw new InvalidDataException("template mesh is compressed");
        at += 4 + (BitConverter.ToInt32(d, at) + 3) / 4 * 4;             // index buffer
        at += 4 + BitConverter.ToInt32(d, at) * 32;                       // skin
        at += 8;                                                          // channels in use, vertex count
        at += 4 + BitConverter.ToInt32(d, at) * 4;                        // channels
        at += 4 + BitConverter.ToInt32(d, at) * 12;                       // streams
        at += 4 + (BitConverter.ToInt32(d, at) + 3) / 4 * 4;              // data
        return d.Skip(at).ToArray();
    }

    /// A lost texture's stand-in: `dot` (DotTexture), `smoke` (SmokeTexture), `uv:` (UvTexture), `leaves:`
    /// (LeavesTexture), `color:RRGGBB` (a plain opaque colour), `color:RRGGBBAA` or
    /// `<file>:<path id>`, a readable copy of the same picture (its data, under the lost name).
    static byte[] StandInTexture(string folder, string standIn, string name)
    {
        if (standIn == "dot")
            return DotTexture(name);
        if (standIn == "smoke")
            return SmokeTexture(name);
        if (standIn.StartsWith("outfit:"))
            return OutfitTexture(folder, standIn.Substring(7), name);
        if (standIn.StartsWith("movie:"))
            return MovieTexture(folder, standIn.Substring(6), name);
        if (standIn == "holoframe" || standIn == "holobeams")
            return HoloTexture(standIn, name);
        if (standIn.StartsWith("sky:"))
            return SkyTexture(name, standIn.Substring(4));
        if (standIn.StartsWith("sheet:"))
            return SheetTexture(name, standIn.Substring(6));
        if (standIn.StartsWith("hero:"))
            return HeroTexture(folder, name, standIn.Substring(5));
        if (standIn.StartsWith("strands:"))
            return StrandTexture(name, standIn.Substring(8));
        if (standIn.StartsWith("parts:"))
            return PartsTexture(folder, name, standIn.Substring(6));
        if (standIn.StartsWith("twotone:"))
            return TwoToneTexture(folder, standIn.Substring(8), name);
        if (standIn.StartsWith("bus:"))
            return BusTexture(folder, standIn.Substring(4), name);
        if (standIn.StartsWith("uv:"))
            return UvTexture(folder, name, standIn.Substring(3));
        if (standIn.StartsWith("leaves:"))
            return LeavesTexture(name, standIn.Substring(7));
        if (standIn.StartsWith("color:"))
        {
            // RRGGBB, or RRGGBBAA (a flat normal map: 8080FF80, x and y in alpha and green)
            string hex = standIn.Substring(6);
            uint rgba = Convert.ToUInt32(hex.Length == 8 ? hex : hex + "FF", 16);
            const int size = 8;
            var pixels = new byte[size * size * 4];
            for (int i = 0; i < pixels.Length; i += 4)
            {
                pixels[i] = (byte)(rgba >> 24); pixels[i + 1] = (byte)(rgba >> 16); pixels[i + 2] = (byte)(rgba >> 8); pixels[i + 3] = (byte)rgba;
            }
            return Texture(name, size, pixels, 0);
        }
        int colon = standIn.IndexOf(':');
        if (colon < 0)
            throw new InvalidDataException(standIn + ": not a texture stand-in");
        long id = long.Parse(standIn.Substring(colon + 1));
        var data = SerializedFile.Read(Path.Combine(folder, standIn.Substring(0, colon))).Objects
            .Single(o => o.PathId == id && o.ClassId == TextureClass).Data;
        // the name (a 4-byte aligned string) replaced
        int rest = 4 + (BitConverter.ToInt32(data, 0) + 3) / 4 * 4;
        var head = new Writer().Str(name).Bytes();
        return head.Concat(data.Skip(rest)).ToArray();
    }

    /// A lost skybox face's stand-in (RenderFX/Skybox: front +Z, back -Z, left +X, right -X, up +Y,
    /// down -Y): a sunny sky by the view direction, blue from the zenith to a pale horizon, soft
    /// clouds low over it (3D noise of the direction: they go on across the faces), haze below.
    static byte[] SkyTexture(string name, string face)
    {
        const int size = 256;
        var pixels = new byte[size * size * 4];
        Func<int, int, int, double> hash = (x, y, z) =>
        {
            uint h = (uint)(x * 374761393 + y * 668265263 + z * 1274126177);
            h = (h ^ (h >> 13)) * 1274126177;
            return ((h ^ (h >> 16)) & 0xFFFF) / 65535.0;
        };
        Func<double, double, double, double> noise = (x, y, z) =>
        {
            int x0 = (int)Math.Floor(x), y0 = (int)Math.Floor(y), z0 = (int)Math.Floor(z);
            double fx = x - x0, fy = y - y0, fz = z - z0;
            Func<double, double> fade = t => t * t * (3 - 2 * t);
            double u = fade(fx), v = fade(fy), w = fade(fz), sum = 0;
            for (int i = 0; i < 8; i++)
            {
                int dx = i & 1, dy = (i >> 1) & 1, dz = (i >> 2) & 1;
                sum += hash(x0 + dx, y0 + dy, z0 + dz) * (dx == 1 ? u : 1 - u) * (dy == 1 ? v : 1 - v) * (dz == 1 ? w : 1 - w);
            }
            return sum;
        };
        Func<double, double, double, double> fbm = (x, y, z) =>
        {
            double sum = 0, amp = 0.5, f = 1;
            for (int o = 0; o < 5; o++, amp *= 0.5, f *= 2.03)
                sum += amp * noise(x * f, y * f, z * f);
            return sum;
        };
        Func<double, double, double, int, double> lerp = (a, b, t, _) => a + (b - a) * Math.Max(0, Math.Min(1, t));
        double[] zenith = { 62, 120, 200 }, horizon = { 214, 226, 238 }, below = { 140, 154, 168 };
        for (int py = 0; py < size; py++)
            for (int px = 0; px < size; px++)
            {
                // rows from the bottom (Unity's), the face as seen from inside
                double a = (px + 0.5) / size * 2 - 1, b = (py + 0.5) / size * 2 - 1;
                double x, y, z;
                switch (face)
                {
                    case "front": x = a; y = b; z = 1; break;
                    case "back": x = -a; y = b; z = -1; break;
                    case "left": x = 1; y = b; z = -a; break;
                    case "right": x = -1; y = b; z = a; break;
                    case "up": x = a; y = 1; z = -b; break;
                    default: x = a; y = -1; z = b; break;
                }
                double len = Math.Sqrt(x * x + y * y + z * z);
                double el = Math.Asin(y / len) / (Math.PI / 2); // -1 down, 1 up
                var c = new double[3];
                for (int k = 0; k < 3; k++)
                    c[k] = el >= 0 ? lerp(horizon[k], zenith[k], Math.Pow(el, 0.6), 0) : lerp(horizon[k], below[k], -el * 4, 0);
                // clouds: low over the horizon, fading out up high
                double band = el < 0 ? 0 : Math.Min(1, el * 12) * Math.Max(0, 1 - el / 0.45);
                double n = fbm(x / len * 3.2 + 7, y / len * 6.0, z / len * 3.2 + 3);
                double cloud = Math.Max(0, Math.Min(1, (n - 0.48) * 4)) * band;
                double shade = 0.82 + 0.18 * Math.Min(1, (n - 0.48) * 6);
                int i = (py * size + px) * 4;
                for (int k = 0; k < 3; k++)
                    pixels[i + k] = (byte)Math.Round(Math.Min(255, c[k] * (1 - cloud) + 250 * shade * cloud));
                pixels[i + 3] = 255;
            }
        return Texture(name, size, pixels, 1);
    }

    /// A lost effect texture's stand-in: a soft white dot fading to nothing at its edge (RGBA32
    /// 64x64, premultiplied: right for the alpha-blended and the additive effect shaders alike;
    /// the null texture Unity read drew each particle as a white square).
    static byte[] DotTexture(string name)
    {
        const int size = 64;
        var pixels = new byte[size * size * 4];
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double dx = (x + 0.5) / size * 2 - 1, dy = (y + 0.5) / size * 2 - 1;
                double a = Math.Max(0, 1 - Math.Sqrt(dx * dx + dy * dy));
                byte v = (byte)Math.Round(255 * a * a);
                int i = (y * size + x) * 4;
                pixels[i] = pixels[i + 1] = pixels[i + 2] = pixels[i + 3] = v;
            }
        return Texture(name, size, pixels, 1);
    }

    /// A lost smoke texture's stand-in: a grey cloudy puff, thin at its edge (RGBA32 128x128, the
    /// colour a plain grey, the alpha at most 8 %: dozens of additive low-res steam emitters sum
    /// it in Stage 3's factory, where the dot drew white balls).
    static byte[] SmokeTexture(string name)
    {
        const int size = 128;
        var pixels = new byte[size * size * 4];
        Func<int, int, double> hash = (x, y) =>
        {
            uint h = (uint)((x & 15) * 374761393 + (y & 15) * 668265263);
            h = (h ^ (h >> 13)) * 1274126177;
            return ((h ^ (h >> 16)) & 0xFFFF) / 65535.0;
        };
        Func<double, double, double> noise = (x, y) =>
        {
            int x0 = (int)Math.Floor(x), y0 = (int)Math.Floor(y);
            double u = x - x0, v = y - y0;
            u = u * u * (3 - 2 * u); v = v * v * (3 - 2 * v);
            return hash(x0, y0) * (1 - u) * (1 - v) + hash(x0 + 1, y0) * u * (1 - v)
                + hash(x0, y0 + 1) * (1 - u) * v + hash(x0 + 1, y0 + 1) * u * v;
        };
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double dx = (x + 0.5) / size * 2 - 1, dy = (y + 0.5) / size * 2 - 1;
                double fall = Math.Max(0, 1 - Math.Sqrt(dx * dx + dy * dy));
                double n = 0, amp = 0.5, f = 4.0 / size;
                for (int o = 0; o < 4; o++, amp *= 0.5, f *= 2)
                    n += amp * noise(x * f + o * 3.1, y * f + o * 1.7);
                double a = fall * fall * (3 - 2 * fall) * Math.Max(0, Math.Min(1, 0.25 + n * 1.1));
                int i = (y * size + x) * 4;
                byte g = (byte)Math.Round(140 + 40 * n);
                pixels[i] = pixels[i + 1] = pixels[i + 2] = g;
                pixels[i + 3] = (byte)Math.Round(255 * 0.08 * a);
            }
        return Texture(name, size, pixels, 1);
    }

    /// Hashed value noise in [0, 1] (bilinear, smooth-stepped) and its 4-octave sum, for the
    /// generated textures below: (x, y) in noise cells, `seed` a different field.
    static double ValueNoise(double x, double y, int seed)
    {
        Func<int, int, double> hash = (i, j) =>
        {
            uint h = (uint)(i * 374761393 + j * 668265263 + seed * 1274126177);
            h = (h ^ (h >> 13)) * 1274126177;
            return ((h ^ (h >> 16)) & 0xFFFF) / 65535.0;
        };
        int x0 = (int)Math.Floor(x), y0 = (int)Math.Floor(y);
        double u = x - x0, v = y - y0;
        u = u * u * (3 - 2 * u); v = v * v * (3 - 2 * v);
        return hash(x0, y0) * (1 - u) * (1 - v) + hash(x0 + 1, y0) * u * (1 - v)
            + hash(x0, y0 + 1) * (1 - u) * v + hash(x0 + 1, y0 + 1) * u * v;
    }

    static double Fbm(double x, double y, int seed)
    {
        double sum = 0, amp = 0.5, total = 0;
        for (int o = 0; o < 4; o++, amp *= 0.5, x *= 2.03, y *= 2.03)
        {
            sum += amp * ValueNoise(x, y, seed + o);
            total += amp;
        }
        return sum / total;
    }

    static int[] Rgb(string hex)
    {
        int c = Convert.ToInt32(hex, 16);
        return new[] { c >> 16 & 255, c >> 8 & 255, c & 255 };
    }

    /// A lost atlas's stand-in drawn by UV regions (`uv:<size>:<base RRGGBB>;<u0>,<v0>,<u1>,<v1>=<pattern>;...`,
    /// v up as the meshes' UVs, later regions over earlier ones; a region with r<radius> after
    /// its rectangle: only the disc of that radius around (u0, v1), a parasol's quarter canopy).
    /// Patterns: `RRGGBB` (plain), `noise:A/B/<cells per UV unit>` (stone, wood: a smooth mix of
    /// two colours), `grass:A/B/<cells>` (the smooth mix speckled pixel by pixel: blades and
    /// leaves seen from above), `checker:A/B/<cells>` (a check of two colours, squares of
    /// 1/<cells> UV), `stripes:A/B/<cells>` (diagonal bands), `tex:<file>/<path id>/<u0>,<v0>,<u1>,<v1>[/t]`
    /// (that part of a readable texture, its alpha too; t: u and v swapped). The lost prop atlas of the
    /// cafe chairs, tables, red-checkered parasols, planters and kiosk (sharedassets27:47).
    static byte[] UvTexture(string folder, string name, string spec)
    {
        var parts = spec.Split(';');
        var head = parts[0].Split(':');
        int size = int.Parse(head[0]);
        var pixels = new byte[size * size * 4];
        var base_ = Rgb(head[1]);
        for (int i = 0; i < pixels.Length; i += 4)
        {
            pixels[i] = (byte)base_[0]; pixels[i + 1] = (byte)base_[1]; pixels[i + 2] = (byte)base_[2]; pixels[i + 3] = 255;
        }
        var inv = System.Globalization.CultureInfo.InvariantCulture;
        int seed = 0;
        foreach (string region in parts.Skip(1))
        {
            seed++;
            int eq = region.IndexOf('=');
            var rect = region.Substring(0, eq).Split(',');
            double u0 = double.Parse(rect[0], inv), v0 = double.Parse(rect[1], inv), u1 = double.Parse(rect[2], inv);
            double v1 = double.Parse(rect[3], inv), radius = rect.Length > 4 ? double.Parse(rect[4].Substring(1), inv) : 0;
            var pattern = region.Substring(eq + 1).Split(':');
            var args = pattern.Length > 1 ? pattern[1].Split('/') : new[] { pattern[0] };
            if (pattern[0] == "tex")
            {
                int tw, th;
                var from = DecodeTexture(folder, args[0], long.Parse(args[1]), out tw, out th);
                var part = args[2].Split(',').Select(q => double.Parse(q, inv)).ToArray();
                for (int y = (int)Math.Floor(v0 * size); y < Math.Min(size, Math.Ceiling(v1 * size)); y++)
                    for (int x = (int)Math.Floor(u0 * size); x < Math.Min(size, Math.Ceiling(u1 * size)); x++)
                    {
                        double s = ((x + 0.5) / size - u0) / (u1 - u0), t = ((y + 0.5) / size - v0) / (v1 - v0);
                        if (args.Length > 3)
                        {
                            double swap = s; s = t; t = swap;
                        }
                        int tx = Math.Max(0, Math.Min(tw - 1, (int)((part[0] + (part[2] - part[0]) * s) * tw)));
                        int ty = Math.Max(0, Math.Min(th - 1, (int)((part[1] + (part[3] - part[1]) * t) * th)));
                        Array.Copy(from, (ty * tw + tx) * 4, pixels, (y * size + x) * 4, 4);
                    }
                continue;
            }
            var a = Rgb(args[0]);
            var b = args.Length > 1 ? Rgb(args[1]) : a;
            double cells = args.Length > 2 ? double.Parse(args[2], inv) : 1;
            for (int y = (int)Math.Floor(v0 * size); y < Math.Ceiling(v1 * size); y++)
                for (int x = (int)Math.Floor(u0 * size); x < Math.Ceiling(u1 * size); x++)
                {
                    if (x < 0 || y < 0 || x >= size || y >= size)
                        continue;
                    double u = (x + 0.5) / size, v = (y + 0.5) / size;
                    if (radius > 0 && (u - u0) * (u - u0) + (v - v1) * (v - v1) > radius * radius)
                        continue;
                    double t;
                    switch (pattern[0])
                    {
                        case "noise": t = Fbm(u * cells, v * cells, seed * 16); break;
                        case "grass":
                            t = 0.45 * Fbm(u * cells, v * cells, seed * 16) + 0.55 * ValueNoise(x * 0.9, y * 0.9, seed * 16 + 8);
                            t = t * t * (3 - 2 * t);
                            break;
                        case "checker": t = ((int)Math.Floor((u - u0) * cells) + (int)Math.Floor((v1 - v) * cells)) & 1; break;
                        case "stripes": t = (int)Math.Floor((u + v) * cells) & 1; break;
                        default: t = 0; break;
                    }
                    int i = (y * size + x) * 4;
                    for (int k = 0; k < 3; k++)
                        pixels[i + k] = (byte)Math.Round(a[k] + (b[k] - a[k]) * t);
                }
        }
        return Texture(name, size, pixels, 0);
    }

    /// A lost foliage atlas's stand-in, alpha-tested (`leaves:<size>:<dark RRGGBB>/<light RRGGBB>:<patches per UV unit>/<cover>;<u0>,<v0>,<u1>,<v1>;...`):
    /// small overlapping leaves of greens between the two colours in ivy patches over the
    /// texture (the vines' strips: smooth noise over 1 - <cover>, the strips' planes otherwise
    /// drew as solid green walls), and in each rectangle a shrub's side view, full (a card of
    /// the planters' crossed-card bushes, L4_TreeB001: its foot at v0, a ragged dome to v1).
    /// The lost texture of the Stage 4-1 bushes and vines (sharedassets26:64).
    static byte[] LeavesTexture(string name, string spec)
    {
        var parts = spec.Split(';');
        var head = parts[0].Split(':');
        int size = int.Parse(head[0]);
        var colours = head[1].Split('/');
        int[] dark = Rgb(colours[0]), light = Rgb(colours[1]);
        var inv = System.Globalization.CultureInfo.InvariantCulture;
        var patches = head[2].Split('/');
        double patchCells = double.Parse(patches[0], inv), cover = double.Parse(patches[1], inv);
        var bushes = parts.Skip(1).Select(r => r.Split(',').Select(s => double.Parse(s, inv)).ToArray()).ToList();
        var pixels = new byte[size * size * 4];
        Func<int, int, int, double> hash = (i, j, k) =>
        {
            uint h = (uint)(i * 374761393 + j * 668265263 + k * 1274126177 + 977);
            h = (h ^ (h >> 13)) * 1274126177;
            return ((h ^ (h >> 16)) & 0xFFFF) / 65535.0;
        };
        // the bush rectangle a point is on (-1: none), and whether it is in the shrub's ragged
        // dome there (full width at the foot)
        Func<double, double, int> rectAt = (u, v) =>
            bushes.FindIndex(r => u >= r[0] && u <= r[2] && v >= r[1] && v <= r[3]);
        Func<int, double, double, bool> inDome = (b, u, v) =>
        {
            var r = bushes[b];
            double s = (u - r[0]) / (r[2] - r[0]) * 2 - 1, t = (v - r[1]) / (r[3] - r[1]);
            double edge = Math.Sqrt(Math.Max(0, 1 - s * s)) * (0.78 + 0.22 * Fbm(s * 3 + 7, 0.5, 31 + b));
            return t < 0.2 + 0.75 * edge && Math.Abs(s) < 0.94;
        };
        // leaves: per cell of `cell` pixels, `per` leaves (ellipses, a random angle and shade);
        // a pixel takes the last leaf over it (the cells and leaves in a fixed order). On a
        // bush's rectangle only the leaves centred in its dome, off it only the leaves centred
        // off every rectangle: the shrub's outline made of whole leaves, the cards' edges clean.
        const int cell = 8, per = 3;
        const double length = 6.0, width = 2.6;
        int grid = size / cell;
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                double shade = -1, best = -1;
                int here = rectAt((x + 0.5) / size, (y + 0.5) / size);
                int cx = x / cell, cy = y / cell;
                for (int dy = -1; dy <= 1; dy++)
                    for (int dx = -1; dx <= 1; dx++)
                        for (int k = 0; k < per; k++)
                        {
                            int gx = ((cx + dx) % grid + grid) % grid, gy = ((cy + dy) % grid + grid) % grid;
                            double lx = (cx + dx + hash(gx, gy, k * 4)) * cell, ly = (cy + dy + hash(gx, gy, k * 4 + 1)) * cell;
                            int on = rectAt(lx / size, ly / size);
                            if (on != here || on >= 0 && !inDome(on, lx / size, ly / size)
                                || on < 0 && Fbm(lx / size * patchCells, ly / size * patchCells, 41) < 1 - cover)
                                continue;
                            double ang = hash(gx, gy, k * 4 + 2) * Math.PI;
                            double px = x + 0.5 - lx, py = y + 0.5 - ly;
                            double along = px * Math.Cos(ang) + py * Math.Sin(ang), across = -px * Math.Sin(ang) + py * Math.Cos(ang);
                            double r = along * along / (length * length) + across * across / (width * width);
                            double order = hash(gx, gy, k * 4 + 3);
                            if (r < 1 && order > best)
                            {
                                best = order;
                                // lighter at the leaf's middle rib, a random shade per leaf
                                shade = Math.Min(1, 0.15 + 0.85 * order * (0.8 + 0.2 * (1 - Math.Abs(across) / width)));
                                if (on >= 0)
                                {
                                    // a shrub: darker inside, toward its foot
                                    var b = bushes[on];
                                    shade *= 0.5 + 0.5 * (ly / size - b[1]) / (b[3] - b[1]);
                                }
                            }
                        }
                int i = (y * size + x) * 4;
                if (shade < 0)
                {
                    // the colour of the leaves around (bilinear filtering at the cut's edge)
                    pixels[i] = (byte)dark[0]; pixels[i + 1] = (byte)dark[1]; pixels[i + 2] = (byte)dark[2];
                    continue;
                }
                for (int k = 0; k < 3; k++)
                    pixels[i + k] = (byte)Math.Round(dark[k] + (light[k] - dark[k]) * shade);
                pixels[i + 3] = 255;
            }
        return Texture(name, size, pixels, 0);
    }

    static byte[] Texture(string name, int size, byte[] pixels, int wrap)
    {
        // Texture2D (4.6): name, width, height, image size, format (RGBA32), mipmaps, readable,
        // read allowed, image count, dimension (2D), filter (bilinear), aniso, mip bias, wrap
        // (0 repeat, 1 clamp), lightmap format, colour space, the image
        return new Writer().Str(name).Int(size).Int(size).Int(pixels.Length).Int(4)
            .Bool(false).Bool(false).Bool(true).Align()
            .Int(1).Int(2).Int(1).Int(1).Int(0).Int(wrap).Int(0).Int(1)
            .Int(pixels.Length).Raw(pixels).Align().Bytes();
    }

    /// retarget.tsv: lost prefabs that readable components name (an EffectObjectTriggerAction's
    /// effects: a monster's death burst), pointed at a readable prefab of the same kind instead.
    /// The readable files are patched in place (a second run finds nothing left to change); the
    /// replacement's file is added to a file's externals when it was not there.
    static void Retarget(string folder, string table)
    {
        if (!File.Exists(table))
            return;
        var all = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t')).ToList();
        var rows = all.Where(c => c[0] != "(empty)").ToDictionary(c => c[0] + ":" + c[1], c => new { File = c[2], Id = long.Parse(c[3]) });
        // "(empty)" rows: a texture property left empty in materials, given a readable texture
        var empty = all.Where(c => c[0] == "(empty)").ToDictionary(c => c[1], c => new { File = c[2], Id = long.Parse(c[3]) });
        const short MonoBehaviourClass = 114;
        const int EffectObjectSlot = 1279;
        foreach (string path in Directory.GetFiles(folder).Where(p => { var n = Path.GetFileName(p); return n.StartsWith("level") || n.EndsWith(".assets"); }).OrderBy(p => p))
        {
            SerializedFile file;
            try { file = SerializedFile.Read(path); } catch (InvalidDataException) { continue; }
            if (file.UserInfo == StandInMarker)
                continue;
            // the script components' MonoScripts (sharedassets0): none in a file of materials only
            int shared0 = file.Externals.FindIndex(e => e.Path == "sharedassets0.assets") + 1;
            int changed = 0;
            Func<string, int> external = name =>
            {
                int at = file.Externals.FindIndex(e => e.Path == name) + 1;
                if (at == 0)
                {
                    file.Externals.Add(new SerializedFile.External { Guid = new byte[16], Type = 0, Path = name });
                    at = file.Externals.Count;
                }
                return at;
            };
            foreach (var o in file.Objects.Where(o => o.ClassId == MaterialClass && empty.Count > 0))
            {
                // Material (4.6): name, shader, keywords, render queue, then the texture
                // properties: name, texture, scale, offset each
                var d = o.Data;
                Func<int, int> skip = at => at + 4 + (BitConverter.ToInt32(d, at) + 3) / 4 * 4;
                int p = skip(0) + 8;
                p = skip(p) + 4;
                int count = BitConverter.ToInt32(d, p);
                p += 4;
                for (int i = 0; i < count && p + 4 <= d.Length; i++)
                {
                    string prop = Encoding.UTF8.GetString(d, p + 4, BitConverter.ToInt32(d, p));
                    p = skip(p);
                    if (empty.ContainsKey(prop) && BitConverter.ToInt32(d, p) == 0 && BitConverter.ToInt32(d, p + 4) == 0)
                    {
                        var to = empty[prop];
                        Array.Copy(BitConverter.GetBytes(external(to.File)), 0, d, p, 4);
                        Array.Copy(BitConverter.GetBytes((int)to.Id), 0, d, p + 4, 4);
                        changed++;
                    }
                    p += 8 + 16;
                }
            }
            foreach (var o in file.Objects.Where(o => shared0 > 0 && o.ClassId == MonoBehaviourClass && o.Data.Length >= 28))
            {
                var d = o.Data;
                // MonoBehaviour: game object, enabled, script, name
                if (BitConverter.ToInt32(d, 12) != shared0 || BitConverter.ToInt32(d, 16) != EffectObjectSlot)
                    continue;
                // TriggerAction's five fields (20 bytes), then EffectData[]: weight, prefab, attach, rotation
                int at = 24 + (BitConverter.ToInt32(d, 20) + 3) / 4 * 4 + 20;
                int count = BitConverter.ToInt32(d, at);
                for (int i = 0; i < count && at + 4 + (i + 1) * 20 <= d.Length; i++)
                {
                    int pptr = at + 4 + i * 20 + 4;
                    int fileId = BitConverter.ToInt32(d, pptr);
                    long id = BitConverter.ToInt32(d, pptr + 4);
                    if (fileId <= 0 || fileId > file.Externals.Count)
                        continue;
                    var to = rows.ContainsKey(file.Externals[fileId - 1].Path + ":" + id) ? rows[file.Externals[fileId - 1].Path + ":" + id] : null;
                    if (to == null)
                        continue;
                    int target = external(to.File);
                    Array.Copy(BitConverter.GetBytes(target), 0, d, pptr, 4);
                    Array.Copy(BitConverter.GetBytes((int)to.Id), 0, d, pptr + 4, 4);
                    changed++;
                }
            }
            if (changed == 0)
                continue;
            file.DataAlign = BigEndian(File.ReadAllBytes(path), 12);
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} lost or empty references retargeted", Path.GetFileName(path), changed);
        }
    }

    /// Scenes whose lightmaps are lost keep renderers marked as lightmapped (Stage 3's hillside
    /// plants: index 0 and 2 of a table of none): Unity draws them with the lightmap pass and
    /// unity_Lightmap unbound, black under Wine, stale video memory on native Windows (green and
    /// magenta specks). Their lightmap index set to 255 (none), in place, in a scene whose own
    /// lightmaps are all lost, or that has none of its own when no scene of its stage (the scene
    /// name's StageN-N, BuildSettings) has a readable one or one of them lost its own (Unity 4 keeps one lightmap table: a cut
    /// scene's renderers may index its stage scene's).
    static void LightmapIndexes(string folder)
    {
        const short LightmapSettingsClass = 157, MeshRendererClass = 23, SkinnedMeshRendererClass = 137, BuildSettingsClass = 141;
        // BuildSettings: the scenes' paths, level N's at N
        var build = SerializedFile.Read(Path.Combine(folder, "mainData")).Objects.Single(o => o.ClassId == BuildSettingsClass).Data;
        var scenes = new List<string>();
        for (int i = 0, n = BitConverter.ToInt32(build, 0), at = 4; i < n; i++)
        {
            int len = BitConverter.ToInt32(build, at);
            scenes.Add(Encoding.UTF8.GetString(build, at + 4, len));
            at += 4 + (len + 3) / 4 * 4;
        }
        Func<int, string> stage = level =>
        {
            string[] parts = Path.GetFileNameWithoutExtension(scenes[level]).Split('_');
            return parts[0] == "Stage" && parts.Length > 1 ? parts[1] : parts[0];
        };
        var cache = new Dictionary<string, HashSet<long>>();
        Func<string, long, bool> exists = (name, id) =>
        {
            HashSet<long> ids;
            if (!cache.TryGetValue(name, out ids))
            {
                ids = new HashSet<long>();
                try { ids = new HashSet<long>(SerializedFile.Read(Path.Combine(folder, name)).Objects.Where(o => o.ClassId == TextureClass).Select(o => o.PathId)); }
                catch (Exception) { }
                cache[name] = ids;
            }
            return ids.Contains(id);
        };
        // each scene's lightmaps: readable, lost, or none of its own (empty table, null entries)
        var state = new Dictionary<int, string>();
        var files = new Dictionary<int, SerializedFile>();
        for (int level = 0; level < scenes.Count; level++)
        {
            string path = Path.Combine(folder, "level" + level);
            SerializedFile file;
            try { file = SerializedFile.Read(path); } catch (Exception) { continue; }
            var settings = file.Objects.FirstOrDefault(o => o.ClassId == LightmapSettingsClass);
            if (settings == null)
                continue;
            // LightmapSettings: light probes, then the lightmaps (far, near references each)
            var d = settings.Data;
            int count = BitConverter.ToInt32(d, 8);
            bool readable = false, lost = false;
            for (int i = 0; i < count; i++)
            {
                int fileId = BitConverter.ToInt32(d, 12 + i * 16);
                long id = BitConverter.ToInt32(d, 16 + i * 16);
                if (id == 0)
                    continue;
                bool ok = fileId == 0 ? file.Objects.Any(o => o.PathId == id && o.ClassId == TextureClass)
                    : fileId <= file.Externals.Count && exists(file.Externals[fileId - 1].Path, id);
                if (ok) readable = true; else lost = true;
            }
            state[level] = readable ? "readable" : lost ? "lost" : "none";
            files[level] = file;
        }
        var lit = new HashSet<string>(state.Where(kv => kv.Value == "readable").Select(kv => stage(kv.Key)));
        // Chinatown: one scene's lightmaps readable, the others' lost, theirs is not the table meant
        lit.ExceptWith(state.Where(kv => kv.Value == "lost").Select(kv => stage(kv.Key)));
        foreach (var kv in state.OrderBy(kv => kv.Key))
        {
            if (kv.Value == "readable" || (kv.Value == "none" && lit.Contains(stage(kv.Key))))
                continue;
            var file = files[kv.Key];
            // Renderer: game object, enabled, cast shadows, receive shadows, lightmap index
            int changed = 0;
            foreach (var o in file.Objects.Where(o => (o.ClassId == MeshRendererClass || o.ClassId == SkinnedMeshRendererClass) && o.Data.Length > 11 && o.Data[11] != 0xFF))
            {
                o.Data[11] = 0xFF;
                changed++;
            }
            if (changed == 0)
                continue;
            string path = Path.Combine(folder, "level" + kv.Key);
            file.DataAlign = BigEndian(File.ReadAllBytes(path), 12);
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("level{0} ({1}): {2} renderers no longer lightmapped (lightmaps {3})", kv.Key, Path.GetFileNameWithoutExtension(scenes[kv.Key]), changed, kv.Value);
        }
    }

    static void DamagedObjects(string folder, string table)
    {
        var rows = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'));
        foreach (var group in rows.GroupBy(c => c[0]))
        {
            string path = Path.Combine(folder, group.Key);
            var file = SerializedFile.Read(path);
            file.DataAlign = BigEndian(File.ReadAllBytes(path), 12);
            var ids = new HashSet<long>(group.Select(c => long.Parse(c[1])));
            int dropped = file.Objects.RemoveAll(o => ids.Contains(o.PathId));
            if (dropped == 0)
                continue; // a rerun: dropped already
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} damaged objects dropped", group.Key, dropped);
        }
    }

    /// recovered-objects.tsv: encrypted asset files of which a partial decode (Codex's sharedassets
    /// analysis: <file>.partial, zero placeholders, and <file>.known-blocks, one byte per 16-byte
    /// block, 1 known) holds a known header and object table. Each is written back with its
    /// objects whose every block is known, and the stand-ins LostFiles() made for the others.
    static void RecoveredObjects(string folder, string table, string partials)
    {
        var rows = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'));
        foreach (var c in rows)
        {
            string name = c[0], path = Path.Combine(folder, name);
            // the classes left out (Unity class IDs, comma separated): those its stages showed wrong
            var leftOut = new HashSet<int>(c[1].Split(new[] { ',' }, StringSplitOptions.RemoveEmptyEntries).Select(int.Parse));
            string partial = Path.Combine(partials, name + ".partial");
            byte[] b = File.ReadAllBytes(partial), mask = File.ReadAllBytes(Path.Combine(partials, name + ".known-blocks"));
            // the last, partial block: known when the decode's report.json says so (tail_known)
            var tail = System.Text.RegularExpressions.Regex.Match(File.ReadAllText(Path.Combine(partials, "report.json")),
                "\"name\": \"" + System.Text.RegularExpressions.Regex.Escape(name) + "\"[^}]*?\"tail_known\": (true|false)");
            bool tailKnown = tail.Success && tail.Groups[1].Value == "true";
            // a byte range known: every 16-byte block it touches
            Func<long, long, bool> known = (at, size) =>
            {
                for (long k = at / 16; k <= (at + size - 1) / 16; k++)
                    if (k < mask.Length ? mask[k] != 1 : !(tailKnown && k * 16 < b.Length))
                        return false;
                return true;
            };
            uint metaSize = BigEndian(b, 0), dataOffset = BigEndian(b, 12);
            if (!known(0, 20 + metaSize))
                throw new InvalidDataException(partial + ": header or object table not known");
            var file = SerializedFile.Read(partial);
            file.DataAlign = dataOffset;
            var starts = new Dictionary<long, long>();
            {
                // each object's start in the file (SerializedFile keeps the data only)
                var r = new BinaryReader(new MemoryStream(b, 20, (int)metaSize));
                while (r.ReadByte() != 0) { }
                r.ReadInt32(); r.ReadInt32(); r.ReadInt32();
                int count = r.ReadInt32();
                for (int i = 0; i < count; i++)
                {
                    long id = file.BigIds ? r.ReadInt64() : r.ReadInt32();
                    starts[id] = dataOffset + r.ReadUInt32();
                    r.ReadUInt32(); r.ReadInt32(); r.ReadInt16(); r.ReadUInt16();
                }
            }
            int total = file.Objects.Count;
            file.Objects.RemoveAll(o => !known(starts[o.PathId], o.Data.Length) || leftOut.Contains(o.ClassId));
            int partialPrefabs = WholePrefabs(file);
            var kept = new HashSet<long>(file.Objects.Select(o => o.PathId));
            SerializedFile old = null;
            try { old = SerializedFile.Read(path); } catch (InvalidDataException) { }
            int standIns = 0;
            if (old != null && old.UserInfo == StandInMarker)
            {
                var rest = old.Objects.Where(o => !kept.Contains(o.PathId)).ToList();
                // the stand-in materials' shader (LostFiles()), when no stand-in material is left
                if (!rest.Any(o => o.ClassId == MaterialClass))
                    rest.RemoveAll(o => o.PathId == int.MaxValue);
                file.Objects.AddRange(rest);
                standIns = rest.Count;
            }
            file.Objects.Sort((x, y) => x.PathId.CompareTo(y.PathId));
            file.UserInfo = StandInMarker;
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} of {2} objects recovered ({3} partly known prefabs left out), {4} stand-ins", name, kept.Count, total, partialPrefabs, standIns);
        }
    }

    /// Drops the prefabs (game object hierarchies) of which an object is not in the file: a
    /// game object, one of its components or a child transform. Unity crashed in its main loop on
    /// Stage 1-2's partly known prefabs (sharedassets37: particle systems whose renderers were
    /// unknown). Returns the number of hierarchies dropped.
    static int WholePrefabs(SerializedFile file)
    {
        var byId = file.Objects.ToDictionary(o => o.PathId);
        // a PPtr in this file (file ID 0): its path ID, else 0
        Func<byte[], int, long> local = (d, at) => BitConverter.ToInt32(d, at) == 0 ? BitConverter.ToInt32(d, at + 4) : 0;
        var root = new Dictionary<long, long>();
        Func<long, long> find = null;
        find = x => { long r; if (!root.TryGetValue(x, out r) || r == x) return x; return root[x] = find(r); };
        Action<long, long> join = (a, b) => { root[find(a)] = find(b); };
        var broken = new HashSet<long>();
        foreach (var o in file.Objects.Where(o => o.ClassId == GameObjectClass))
        {
            // m_Component: count, then (class ID, PPtr) each
            int n = BitConverter.ToInt32(o.Data, 0);
            for (int i = 0; i < n; i++)
            {
                long c = local(o.Data, 4 + i * 12 + 4);
                join(c, o.PathId);
                if (c == 0 || !byId.ContainsKey(c))
                    broken.Add(o.PathId);
            }
        }
        foreach (var o in file.Objects.Where(o => o.ClassId != GameObjectClass && o.Data.Length >= 8 && local(o.Data, 0) != 0
                                                 && byId.ContainsKey(local(o.Data, 0)) && byId[local(o.Data, 0)].ClassId == GameObjectClass))
            join(o.PathId, local(o.Data, 0));
        foreach (var o in file.Objects.Where(o => o.ClassId == TransformClass))
        {
            // m_GameObject, rotation, position, scale, m_Children (count, PPtrs), m_Father
            int at = 8 + 16 + 12 + 12, n = BitConverter.ToInt32(o.Data, at);
            var links = Enumerable.Range(0, n).Select(i => local(o.Data, at + 4 + i * 8)).ToList();
            links.Add(local(o.Data, at + 4 + n * 8));
            for (int i = 0; i < links.Count; i++)
            {
                bool father = i == links.Count - 1;
                if (links[i] == 0 && father)
                    continue; // a root
                join(links[i], o.PathId);
                if (!byId.ContainsKey(links[i]))
                    broken.Add(o.PathId);
            }
            // a component whose game object is not in the file
            long go = local(o.Data, 0);
            if (!byId.ContainsKey(go))
                broken.Add(o.PathId);
        }
        // components (their first field is m_GameObject) of game objects not in the file
        var components = new HashSet<int> { 4, 20, 23, 33, 54, 59, 64, 65, 81, 82, 92, 95, 96, 108, 111, 114, 119, 120, 124, 135, 136, 137, 143, 144, 145, 146, 153, 154, 198, 199, 205, 212 };
        var orphans = new HashSet<long>(file.Objects.Where(o => components.Contains(o.ClassId) && o.Data.Length >= 8
                                                               && !byId.ContainsKey(local(o.Data, 0))).Select(o => o.PathId));
        var dropRoots = new HashSet<long>(broken.Select(find));
        file.Objects.RemoveAll(o => orphans.Contains(o.PathId) || (root.ContainsKey(o.PathId) && dropRoots.Contains(find(o.PathId))));
        return dropRoots.Count + orphans.Count;
    }

    /// patches.tsv: bytes of readable objects rewritten where the game's own data softlocks it
    /// (file, path id, offset in the object, old bytes, new bytes, hex): each old must be there,
    /// a rerun finds the new ones and leaves them.
    static void Patches(string folder, string table)
    {
        if (!File.Exists(table))
            return;
        var rows = File.ReadAllLines(table).Where(l => l.Length > 0 && l[0] != '#').Select(l => l.Split('\t'));
        Func<string, byte[]> hex = h => Enumerable.Range(0, h.Length / 2).Select(i => Convert.ToByte(h.Substring(i * 2, 2), 16)).ToArray();
        foreach (var group in rows.GroupBy(c => c[0]))
        {
            string path = Path.Combine(folder, group.Key);
            var file = SerializedFile.Read(path);
            file.DataAlign = BigEndian(File.ReadAllBytes(path), 12);
            int changed = 0;
            foreach (var c in group)
            {
                long id = long.Parse(c[1]);
                int at = int.Parse(c[2]);
                byte[] old = hex(c[3]), now = hex(c[4]);
                var obj = file.Objects.SingleOrDefault(o => o.PathId == id);
                // a file of stand-ins (built without the partial decode): its object not there
                if (obj == null && file.UserInfo == StandInMarker)
                    continue;
                var d = obj.Data;
                Func<byte[], bool> holds = b => at + b.Length <= d.Length && b.Select((v, i) => d[at + i] == v).All(x => x);
                if (holds(now))
                    continue;
                // a shorter stand-in object of a file of stand-ins (built without the partial decode)
                if (file.UserInfo == StandInMarker && at + old.Length > d.Length)
                    continue;
                if (!holds(old))
                    throw new InvalidDataException(group.Key + ":" + id + ": not the bytes patches.tsv expects at " + at);
                Array.Copy(now, 0, d, at, now.Length);
                changed++;
            }
            if (changed == 0)
                continue;
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} patches", group.Key, changed);
        }
    }

    static void EmptyFiles(string folder)
    {
        foreach (string path in Directory.GetFiles(folder, "sharedassets*.assets"))
        {
            try { SerializedFile.Read(path); continue; } catch (InvalidDataException) { }
            var file = new SerializedFile { DataAlign = 16, UserInfo = StandInMarker };
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: encrypted, emptied", Path.GetFileName(path));
        }
    }

    static uint BigEndian(byte[] b, int at) { return (uint)(b[at] << 24 | b[at + 1] << 16 | b[at + 2] << 8 | b[at + 3]); }

    static void Replace(string path, Action<string> make)
    {
        // a new file, never written through the extraction's shared extents (reflinks)
        string tmp = path + ".new";
        make(tmp);
        File.Delete(path);
        File.Move(tmp, path);
    }

    public static int Main(string[] args)
    {
        // a check of the reader and writer: a file written back byte for byte
        if (args.Length == 2 && args[0] == "--roundtrip")
        {
            var f = SerializedFile.Read(args[1]);
            f.DataAlign = BigEndian(File.ReadAllBytes(args[1]), 12);
            bool same = f.Write().SequenceEqual(File.ReadAllBytes(args[1]));
            Console.WriteLine("{0}: {1}", args[1], same ? "identical" : "DIFFERENT");
            return same ? 0 : 1;
        }
        if (args.Length == 3 && args[0] == "--mend")
            return MendTest(args[1], args[2]);
        if (args.Length == 4 && args[0] == "--faces")
            return FacePreviews(args[1], args[2], args[3]);
        if (args.Length == 4 && args[0] == "--heroes")
            return HeroPreviews(args[1], args[2], args[3]);
        if (args.Length == 4 && args[0] == "--face")
            return DumpFace(args[1], args[2], args[3]);
        if (args.Length == 5 && args[0] == "--bones")
            return DumpBones(args[1], args[2], args[3], long.Parse(args[4]));
        if (args.Length != 6 && args.Length != 8)
        {
            Console.Error.WriteLine("usage: MonsterEyeRebuild <game folder> <monoscripts.tsv> <shaders folder> <lost-objects.tsv> <standins folder> <damaged-objects.tsv> [<recovered-objects.tsv> <partials folder>]");
            return 2;
        }
        string data = Path.Combine(args[0], "MonsterEye_Data");
        ToolDir = Path.GetDirectoryName(Path.GetFullPath(args[3])); DataDir = data;
        if (args.Length == 8) PartialsDir = args[7];
        var shaders = Shaders(args[2]);
        Replace(Path.Combine(data, "sharedassets0.assets"), p => Scripts(args[1], shaders, data, p));
        Replace(Path.Combine(data, "mainData"), p => Mapper(Path.Combine(data, "mainData"), p, shaders, args[1]));
        string empty = Path.Combine(data, "level51");
        Replace(Path.Combine(data, "level0"), p => EmptyScene(empty, p, "Empty"));
        Replace(Path.Combine(data, "level10"), p => EmptyScene(empty, p, "Cut13_battle"));
        Replace(Path.Combine(data, "level111"), p => EmptyScene(empty, p, "Cut12"));
        Replace(Path.Combine(data, "level113"), p => EmptyScene(empty, p, "Cut14"));
        LostFiles(data, args[3], args[4]);
        LostClips(data, Path.Combine(Path.GetDirectoryName(Path.GetFullPath(args[3])), "lost-clips.tsv"));
        RetargetClips(data, Path.Combine(Path.GetDirectoryName(Path.GetFullPath(args[3])), "retarget-clips.tsv"));
        if (args.Length == 8)
            RecoveredObjects(data, args[6], args[7]);
        EmptyFiles(data);
        DamagedObjects(data, args[5]);
        Retarget(data, Path.Combine(Path.GetDirectoryName(Path.GetFullPath(args[3])), "retarget.tsv"));
        LightmapIndexes(data);
        Patches(data, Path.Combine(Path.GetDirectoryName(Path.GetFullPath(args[3])), "patches.tsv"));
        return 0;
    }
}

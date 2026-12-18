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

public static class MonsterEyeRebuild
{
    const short GameObjectClass = 1, TransformClass = 4, MaterialClass = 21, TextureClass = 28, MeshClass = 43, ShaderClass = 48, ScriptMapperClass = 94, MonoScriptClass = 115;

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
            const long hidden = int.MaxValue;
            int shaders = 0, materials = 0, textures = 0;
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
                else if (c[2] == "texture" && c[3] == "dot")
                {
                    file.Objects.Add(new SerializedFile.Obj { PathId = id, TypeId = TextureClass, ClassId = TextureClass, Data = DotTexture(c[4]) });
                    textures++;
                }
                else
                    throw new InvalidDataException(table + ": unknown row " + string.Join(" ", c));
            }
            if (materials > 0)
            {
                const string name = "Hidden/MonsterEye/Lost material";
                file.Objects.Add(new SerializedFile.Obj { PathId = hidden, TypeId = ShaderClass, ClassId = ShaderClass, Data = shader(name, template("invisible", name)) });
            }
            if (file.Objects.GroupBy(o => o.PathId).Any(g => g.Count() > 1))
                throw new InvalidDataException(group.Key + ": a path ID used twice");
            file.Objects.Sort((a, b) => a.PathId.CompareTo(b.PathId));
            Replace(path, p => File.WriteAllBytes(p, file.Write()));
            Console.WriteLine("{0}: {1} stand-in shaders, {2} stand-in materials, {3} stand-in textures", group.Key, shaders, materials, textures);
        }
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
        // Texture2D (4.6): name, width, height, image size, format (RGBA32), mipmaps, readable,
        // read allowed, image count, dimension (2D), filter (bilinear), aniso, mip bias, wrap
        // (clamp), lightmap format, colour space, the image
        return new Writer().Str(name).Int(size).Int(size).Int(pixels.Length).Int(4)
            .Bool(false).Bool(false).Bool(true).Align()
            .Int(1).Int(2).Int(1).Int(1).Int(0).Int(1).Int(0).Int(1)
            .Int(pixels.Length).Raw(pixels).Align().Bytes();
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
        if (args.Length != 6 && args.Length != 8)
        {
            Console.Error.WriteLine("usage: MonsterEyeRebuild <game folder> <monoscripts.tsv> <shaders folder> <lost-objects.tsv> <standins folder> <damaged-objects.tsv> [<recovered-objects.tsv> <partials folder>]");
            return 2;
        }
        string data = Path.Combine(args[0], "MonsterEye_Data");
        var shaders = Shaders(args[2]);
        Replace(Path.Combine(data, "sharedassets0.assets"), p => Scripts(args[1], shaders, data, p));
        Replace(Path.Combine(data, "mainData"), p => Mapper(Path.Combine(data, "mainData"), p, shaders, args[1]));
        string empty = Path.Combine(data, "level51");
        Replace(Path.Combine(data, "level0"), p => EmptyScene(empty, p, "Empty"));
        Replace(Path.Combine(data, "level10"), p => EmptyScene(empty, p, "Cut13_battle"));
        Replace(Path.Combine(data, "level111"), p => EmptyScene(empty, p, "Cut12"));
        Replace(Path.Combine(data, "level113"), p => EmptyScene(empty, p, "Cut14"));
        LostFiles(data, args[3], args[4]);
        if (args.Length == 8)
            RecoveredObjects(data, args[6], args[7]);
        EmptyFiles(data);
        DamagedObjects(data, args[5]);
        return 0;
    }
}

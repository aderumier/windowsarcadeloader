// The game's types and members, by reflection (cached).
using System;
using System.Collections.Generic;
using System.Reflection;

namespace WAL.HotdArcade
{
    public static class Game
    {
        private const BindingFlags All = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static;
        private static readonly Dictionary<string, Type> types = new Dictionary<string, Type>();
        private static readonly Dictionary<string, FieldInfo> fields = new Dictionary<string, FieldInfo>();
        private static readonly Dictionary<string, PropertyInfo> properties = new Dictionary<string, PropertyInfo>();
        private static readonly Dictionary<string, MethodInfo> methods = new Dictionary<string, MethodInfo>();

        // A type of the game's (Assembly-CSharp) or of a loaded assembly ("Name, Assembly"),
        // null when absent.
        public static Type T(string name)
        {
            Type t;
            if (types.TryGetValue(name, out t))
                return t;
            t = Type.GetType(name.Contains(",") ? name : name + ", Assembly-CSharp");
            if (t == null)
            {
                string bare = name.Split(',')[0].Trim();
                foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
                {
                    t = a.GetType(bare);
                    if (t != null)
                        break;
                }
            }
            if (t == null)
                Detour.Log("type " + name + " not found");
            types[name] = t;
            return t;
        }

        public static MethodInfo Method(Type type, string name, int args)
        {
            if (type == null)
                return null;
            string key = type.FullName + "." + name + "/" + args;
            MethodInfo m;
            if (methods.TryGetValue(key, out m))
                return m;
            foreach (MethodInfo c in type.GetMethods(All | BindingFlags.DeclaredOnly))
            {
                if (c.Name == name && !c.IsGenericMethodDefinition && (args < 0 || c.GetParameters().Length == args))
                {
                    m = c;
                    break;
                }
            }
            methods[key] = m;
            return m;
        }

        private static FieldInfo Field(Type type, string name)
        {
            string key = type.FullName + "." + name;
            FieldInfo f;
            if (fields.TryGetValue(key, out f))
                return f;
            for (Type t = type; t != null && f == null; t = t.BaseType)
                f = t.GetField(name, All | BindingFlags.DeclaredOnly);
            fields[key] = f;
            return f;
        }

        private static PropertyInfo Property(Type type, string name)
        {
            string key = type.FullName + "." + name;
            PropertyInfo p;
            if (properties.TryGetValue(key, out p))
                return p;
            for (Type t = type; t != null && p == null; t = t.BaseType)
            {
                try
                {
                    p = t.GetProperty(name, All | BindingFlags.DeclaredOnly);
                }
                catch (AmbiguousMatchException)
                {
                    p = t.GetProperty(name, BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly);
                }
            }
            if (p == null && Field(type, name) == null)
                Detour.Log("member " + key + " not found");
            properties[key] = p;
            return p;
        }

        // A field or property of an object (`obj` null: of the static `type`), by name.
        public static object Get(object obj, string name, Type type = null)
        {
            Type t = type ?? obj.GetType();
            FieldInfo f = Field(t, name);
            if (f != null)
                return f.GetValue(obj);
            PropertyInfo p = Property(t, name);
            return p != null ? p.GetValue(obj, null) : null;
        }

        public static void Set(object obj, string name, object value, Type type = null)
        {
            Type t = type ?? obj.GetType();
            FieldInfo f = Field(t, name);
            if (f != null)
            {
                f.SetValue(obj, value);
                return;
            }
            PropertyInfo p = Property(t, name);
            if (p != null)
                p.SetValue(obj, value, null);
        }

        public static T Get<T>(object obj, string name, Type type = null)
        {
            object v = Get(obj, name, type);
            return v is T ? (T)v : default(T);
        }

        // A method of an object (`obj` null: of the static `type`), by name and argument count.
        public static object Call(object obj, string name, params object[] args)
        {
            return CallOn(obj.GetType(), obj, name, args);
        }

        public static object CallStatic(Type type, string name, params object[] args)
        {
            return CallOn(type, null, name, args);
        }

        private static object CallOn(Type type, object obj, string name, object[] args)
        {
            for (Type t = type; t != null; t = t.BaseType)
            {
                foreach (MethodInfo m in t.GetMethods(All | BindingFlags.DeclaredOnly))
                {
                    if (m.Name == name && !m.IsGenericMethodDefinition && Accepts(m.GetParameters(), args))
                        return m.Invoke(obj, args);
                }
            }
            Detour.Log("method " + type.Name + "." + name + "/" + args.Length + " not found");
            return null;
        }

        // The overload taking these arguments (null: any reference).
        private static bool Accepts(ParameterInfo[] ps, object[] args)
        {
            if (ps.Length != args.Length)
                return false;
            for (int i = 0; i < ps.Length; i++)
            {
                Type p = ps[i].ParameterType;
                if (p.IsByRef)
                    p = p.GetElementType();
                if (args[i] == null ? p.IsValueType : !p.IsInstanceOfType(args[i]))
                    return false;
            }
            return true;
        }

        // An enum value of the game's by name.
        public static object Enum(string type, string name)
        {
            Type t = T(type);
            return t == null ? null : System.Enum.Parse(t, name);
        }

        // Unity's "null" (a destroyed object compares equal to null through its operator).
        public static bool Alive(object o)
        {
            if (o == null)
                return false;
            Type u = T("UnityEngine.Object, UnityEngine.CoreModule");
            if (u != null && u.IsInstanceOfType(o))
                return !o.Equals(null);
            return true;
        }
    }
}

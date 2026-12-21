// Unity, by reflection: objects, components, values, and our coroutines (run by the tick).
using System;
using System.Collections;
using System.Collections.Generic;

namespace WAL.HotdArcade
{
    public static class U
    {
        public static Type Object { get { return Game.T("UnityEngine.Object, UnityEngine.CoreModule"); } }
        public static Type GameObject { get { return Game.T("UnityEngine.GameObject, UnityEngine.CoreModule"); } }
        public static Type Component { get { return Game.T("UnityEngine.Component, UnityEngine.CoreModule"); } }
        public static Type Transform { get { return Game.T("UnityEngine.Transform, UnityEngine.CoreModule"); } }
        public static Type RectTransform { get { return Game.T("UnityEngine.RectTransform, UnityEngine.CoreModule"); } }
        public static Type Time { get { return Game.T("UnityEngine.Time, UnityEngine.CoreModule"); } }
        public static Type Input { get { return Game.T("UnityEngine.Input, UnityEngine.InputLegacyModule"); } }
        public static Type Screen { get { return Game.T("UnityEngine.Screen, UnityEngine.CoreModule"); } }
        public static Type Text { get { return Game.T("TMPro.TMP_Text, Unity.TextMeshPro"); } }

        public static object V2(float x, float y)
        {
            return Activator.CreateInstance(Game.T("UnityEngine.Vector2, UnityEngine.CoreModule"), x, y);
        }

        public static object V3(float x, float y, float z)
        {
            return Activator.CreateInstance(Game.T("UnityEngine.Vector3, UnityEngine.CoreModule"), x, y, z);
        }

        public static object Color(float r, float g, float b, float a)
        {
            return Activator.CreateInstance(Game.T("UnityEngine.Color, UnityEngine.CoreModule"), r, g, b, a);
        }

        public static float DeltaTime
        {
            get { return Game.Get<float>(null, "deltaTime", Time); }
        }

        public static bool KeyDown(int key)
        {
            return Input != null && (bool)Game.CallStatic(Input, "GetKeyDown", Enum.ToObject(Game.T("UnityEngine.KeyCode, UnityEngine.CoreModule"), key));
        }

        public static bool KeyUp(int key)
        {
            return Input != null && (bool)Game.CallStatic(Input, "GetKeyUp", Enum.ToObject(Game.T("UnityEngine.KeyCode, UnityEngine.CoreModule"), key));
        }

        // A component's game object, a game object itself.
        public static object GO(object o)
        {
            if (!Game.Alive(o))
                return null;
            return GameObject.IsInstanceOfType(o) ? o : Game.Get(o, "gameObject");
        }

        public static void SetActive(object o, bool active)
        {
            object go = GO(o);
            if (go != null && Game.Get<bool>(go, "activeSelf") != active)
                Game.Call(go, "SetActive", active);
        }

        // The game object of that name (active ones only), null when none.
        public static object Find(string name)
        {
            object go = Game.CallStatic(GameObject, "Find", name);
            return Game.Alive(go) ? go : null;
        }

        public static string Name(object o)
        {
            return Game.Alive(o) ? Game.Get<string>(o, "name") : null;
        }

        // The transforms under `o` (itself included), the inactive ones too when `all`.
        public static IEnumerable<object> Children(object o, bool all)
        {
            if (!Game.Alive(o))
                yield break;
            object go = GO(o);
            MethodInfoCache.Get(GameObject);
            Array trs = (Array)MethodInfoCache.ComponentsInChildren.Invoke(go, new object[] { Transform, all });
            foreach (object t in trs)
                yield return t;
        }

        // The first transform of that name under `o`.
        public static object Child(object o, string name, bool all = true)
        {
            foreach (object t in Children(o, all))
            {
                if (Name(t) == name)
                    return t;
            }
            return null;
        }

        // A component of `o`'s game object by type name (the first in its children with `inChildren`).
        public static object Get(object o, string type, bool inChildren = false)
        {
            object go = GO(o);
            Type t = Game.T(type);
            if (go == null || t == null)
                return null;
            object c = Game.Call(go, inChildren ? "GetComponentInChildren" : "GetComponent", t);
            return Game.Alive(c) ? c : null;
        }

        public static void SetText(object text, string value)
        {
            if (Game.Alive(text))
                Game.Set(text, "text", value);
        }

        // A graphic's (TMP text, image) alpha, its color kept.
        public static void SetAlpha(object graphic, float alpha)
        {
            if (!Game.Alive(graphic))
                return;
            object c = Game.Get(graphic, "color");
            Type ct = c.GetType();
            object n = Color((float)ct.GetField("r").GetValue(c), (float)ct.GetField("g").GetValue(c), (float)ct.GetField("b").GetValue(c), alpha);
            Game.Set(graphic, "color", n);
        }

        public static float Alpha(object graphic)
        {
            if (!Game.Alive(graphic))
                return 0f;
            object c = Game.Get(graphic, "color");
            return (float)c.GetType().GetField("a").GetValue(c);
        }

        // A RectTransform's anchors, pivot and position in one call.
        public static void Place(object rect, float minX, float minY, float maxX, float maxY, float pivotX, float pivotY, float x, float y)
        {
            if (!Game.Alive(rect))
                return;
            Game.Set(rect, "anchorMin", V2(minX, minY));
            Game.Set(rect, "anchorMax", V2(maxX, maxY));
            Game.Set(rect, "pivot", V2(pivotX, pivotY));
            Game.Set(rect, "anchoredPosition", V2(x, y));
        }

        public static object Instantiate(object original, object parent)
        {
            foreach (System.Reflection.MethodInfo m in Object.GetMethods())
            {
                if (m.Name == "Instantiate" && !m.IsGenericMethod && m.GetParameters().Length == 3 && m.GetParameters()[1].ParameterType == Transform)
                    return m.Invoke(null, new object[] { original, parent, false });
            }
            return null;
        }

        // An FMOD sound event of the game's (its UI sounds: "event:/UI/...").
        public static void Sound(string path)
        {
            try
            {
                Type rm = Game.T("FMODUnity.RuntimeManager, FMODUnity");
                foreach (System.Reflection.MethodInfo m in rm.GetMethods())
                {
                    if (m.Name == "PlayOneShot" && m.GetParameters().Length == 2 && m.GetParameters()[0].ParameterType == typeof(string))
                    {
                        m.Invoke(null, new object[] { path, V3(0, 0, 0) });
                        return;
                    }
                }
            }
            catch (Exception e)
            {
                Detour.Log("sound " + path + ": " + e.Message);
            }
        }
    }

    internal static class MethodInfoCache
    {
        internal static System.Reflection.MethodInfo ComponentsInChildren;

        internal static void Get(Type gameObject)
        {
            if (ComponentsInChildren != null)
                return;
            foreach (System.Reflection.MethodInfo m in gameObject.GetMethods())
            {
                System.Reflection.ParameterInfo[] ps = m.GetParameters();
                if (m.Name == "GetComponentsInChildren" && !m.IsGenericMethod && ps.Length == 2 && ps[0].ParameterType == typeof(Type))
                {
                    ComponentsInChildren = m;
                    return;
                }
            }
        }
    }

    // Our coroutines: iterators advanced once a frame by the tick (`yield return null`: the
    // next frame); one throwing is dropped (logged).
    public static class Coroutines
    {
        private static readonly List<IEnumerator> running = new List<IEnumerator>();
        private static readonly List<string> names = new List<string>();

        public static void Start(string name, IEnumerator routine)
        {
            running.Add(routine);
            names.Add(name);
        }

        public static bool Running(string name)
        {
            return names.Contains(name);
        }

        public static void Stop(string name)
        {
            for (int i = names.Count - 1; i >= 0; i--)
            {
                if (names[i] == name)
                {
                    running.RemoveAt(i);
                    names.RemoveAt(i);
                }
            }
        }

        internal static void Tick()
        {
            for (int i = 0; i < running.Count; i++)
            {
                bool more;
                try
                {
                    more = running[i].MoveNext();
                }
                catch (Exception e)
                {
                    Detour.Log("coroutine " + names[i] + ": " + e);
                    more = false;
                }
                if (!more)
                {
                    running.RemoveAt(i);
                    names.RemoveAt(i);
                    i--;
                }
            }
        }

        // Waits `seconds` of game time (frames).
        public static IEnumerator Wait(float seconds)
        {
            while (seconds > 0f)
            {
                seconds -= U.DeltaTime;
                yield return null;
            }
        }
    }
}

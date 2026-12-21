// The House of the Dead: Remake's arcade mode (WAL_ARCADEPC_BOARD=hotdr): the payload
// (payload-arcadepc's hotdr.rs) loads this assembly into the game's Mono and calls
// Arcade.Init with its native helpers. No game or Unity reference at build time: the game is
// reached by reflection (Game.cs), its methods detoured to ours (this file).
using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.InteropServices;

namespace WAL.HotdArcade
{
    // The payload's helpers: a prefix / postfix stub around compiled code (mono.rs hook_at),
    // a method marked NoInlining (its MonoMethod*), the payload's log.
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate int HookFn(IntPtr code, IntPtr prefix, IntPtr postfix, IntPtr args, IntPtr stackArgs);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate int NoInliningFn(IntPtr method);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate void LogFn([MarshalAs(UnmanagedType.LPWStr)] string text);

    // Harmony's prefix and postfix, done by the payload's native stub. A hook is a static method
    // of ours taking the game method's parameters (the instance first: object; references as
    // object, ints / bools / enums as int, floats as float, `ref` as IntPtr) and returning a
    // long; a postfix takes the original's result (a long: rax) last, when the method has
    // fewer than 4 parameters with the instance. A prefix returns Run to let the original run,
    // anything else is returned in its place (the original skipped: 0 for a void method).
    // Hooks must catch their exceptions (none crosses the native stub).
    public static class Detour
    {
        public const long Run = long.MinValue;
        private static HookFn hook;
        private static NoInliningFn noInlining;
        private static LogFn log;

        internal static void Init(IntPtr hookFn, IntPtr noInliningFn, IntPtr logFn)
        {
            hook = (HookFn)Marshal.GetDelegateForFunctionPointer(hookFn, typeof(HookFn));
            noInlining = (NoInliningFn)Marshal.GetDelegateForFunctionPointer(noInliningFn, typeof(NoInliningFn));
            log = (LogFn)Marshal.GetDelegateForFunctionPointer(logFn, typeof(LogFn));
        }

        public static void Log(string text)
        {
            if (log != null)
                log("hotdr: " + text);
        }

        public static int Installed;

        // A struct of more than 8 bytes returned through a buffer (an argument after the
        // instance).
        private static bool HiddenReturn(Type t)
        {
            if (!t.IsValueType || t.IsPrimitive || t.IsEnum || t == typeof(void))
                return false;
            try
            {
                return Marshal.SizeOf(t) > 8;
            }
            catch (ArgumentException)
            {
                return true;
            }
        }

        // The game's `typeName.name` (`args` parameters, -1: any) given our `prefix` and / or
        // `postfix` (static methods of `host`, null: none).
        public static bool Hook(string typeName, string name, int args, Type host, string prefix, string postfix = null)
        {
            // WAL_HOTDR_SKIP: hooks left out (debugging), by "Type.method", type or host class
            string skip = "," + (Environment.GetEnvironmentVariable("WAL_HOTDR_SKIP") ?? "") + ",";
            if (skip.Contains("," + typeName + "." + name + ",") || skip.Contains("," + typeName + ",") || skip.Contains("," + host.Name + ","))
            {
                Log(typeName + "." + name + ": skipped");
                return false;
            }
            Type type = Game.T(typeName);
            MethodInfo target = Game.Method(type, name, args);
            MethodInfo pre = prefix == null ? null : host.GetMethod(prefix, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            MethodInfo post = postfix == null ? null : host.GetMethod(postfix, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            if (target == null || (prefix != null && pre == null) || (postfix != null && post == null))
            {
                Log(typeName + "." + name + ": " + (target == null ? "not found" : "no hook " + (pre == null ? prefix : postfix)));
                return false;
            }
            int count = target.GetParameters().Length + (target.IsStatic ? 0 : 1) + (HiddenReturn(target.ReturnType) ? 1 : 0);
            // called only through its code (small enough for its callers to inline it otherwise)
            noInlining(target.MethodHandle.Value);
            IntPtr code = target.MethodHandle.GetFunctionPointer();
            IntPtr p = pre == null ? IntPtr.Zero : pre.MethodHandle.GetFunctionPointer();
            IntPtr q = post == null ? IntPtr.Zero : post.MethodHandle.GetFunctionPointer();
            if (hook(code, p, q, new IntPtr(count), new IntPtr(Math.Max(0, count - 4))) == 0)
            {
                Log(typeName + "." + name + ": not hooked");
                return false;
            }
            Installed++;
            return true;
        }
    }
}

// The arcade mode's entry and state: Arcade.Init, called by the payload once Assembly-CSharp is
// loaded (before the first scene); the players, the credits, the continue timers, the inputs
// (the payload's block) and the outputs, all advanced by the tick (MP_ApplicationManager.Update,
// every frame from the boot on).
using System;
using System.Runtime.InteropServices;

namespace WAL.HotdArcade
{
    public enum Button { Start, Trigger, Reload }

    public class Player
    {
        // not in the game (the attract mode, a game over): start joins
        public bool Waiting = true;
        // the continue countdown (seconds; below 0 a moment of GAME OVER, then the player waits)
        public bool Counting;
        public float Countdown = Config.ContinueSeconds;
        public readonly bool[] Held = new bool[3];
        public readonly bool[] Pressed = new bool[3];
        public float X, Y;

        public void StartCountdown()
        {
            if (Counting)
                return;
            Countdown = Config.ContinueSeconds;
            Counting = true;
        }

        public void StopCountdown()
        {
            Counting = false;
        }
    }

    public static class Arcade
    {
        public static readonly Player[] Players = { new Player(), new Player() };
        public static int Credits;
        // both players down: one countdown for the game
        public static bool GameCounting;
        public static float GameCountdown = Config.ContinueSeconds;
        // lamps off while a screen waits for no start (level end, rank)
        public static bool LampsOff;
        private static float lampClock;
        // the payload's block: the guns' inputs, the outputs after them
        private static IntPtr block;

        // `hook`, `noInlining`, `log`: the payload's helpers; `inputs`: its block. Returns the
        // hooks installed (-1: none).
        public static int Init(IntPtr hook, IntPtr noInlining, IntPtr log, IntPtr inputs)
        {
            Detour.Init(hook, noInlining, log);
            block = inputs;
            try
            {
                Detour.Log("arcade mode: " + Config.Describe());
                Hooks.Install();
                Detour.Log(Detour.Installed + " hooks");
                return Detour.Installed;
            }
            catch (Exception e)
            {
                Detour.Log("arcade mode not installed: " + e);
                return -1;
            }
        }

        // A button pressed this frame (once: the next call is false until it is released).
        public static bool Pressed(int player, Button b)
        {
            Player p = Players[player];
            if (p.Pressed[(int)b])
            {
                p.Pressed[(int)b] = false;
                return true;
            }
            return false;
        }

        private static void SetButton(int player, Button b, bool held)
        {
            Player p = Players[player];
            if (held && !p.Held[(int)b])
                p.Pressed[(int)b] = true;
            if (!held)
                p.Pressed[(int)b] = false;
            p.Held[(int)b] = held;
        }

        public static int CreditsNeeded(int player)
        {
            return Players[player].Waiting ? Config.CreditsToStart : Config.CreditsToContinue;
        }

        // The credits paid for a player's start or continue (free play: always).
        public static bool Pay(int player)
        {
            if (Config.Freeplay)
                return true;
            int needed = CreditsNeeded(player);
            if (Credits < needed)
                return false;
            Credits -= needed;
            return true;
        }

        // "PRESS START" / "INSERT COIN" and the credits, for a start (`needed` credits).
        public static string StartText(int needed)
        {
            string credits = Texts.Get(Texts.Id.Credits) + " : " + Credits.ToString("D2");
            if (Config.Freeplay)
                return Texts.Get(Texts.Id.PressStart) + "<br>" + Texts.Get(Texts.Id.FreePlay);
            if (Credits <= 0)
                return Texts.Get(Texts.Id.InsertCoin) + "<br>" + credits;
            if (needed > 1)
                return Texts.Get(Credits < needed ? Texts.Id.InsertMoreCoins : Texts.Id.PressStart) + "<br>" + credits + " / " + needed.ToString("D2");
            return Texts.Get(Texts.Id.PressStart) + "<br>" + credits;
        }

        public static string PlayerText(int player)
        {
            return StartText(CreditsNeeded(player));
        }

        // A player's continue: its countdown, then GAME OVER.
        public static string ContinueText(int player)
        {
            Player p = Players[player];
            if (!p.Counting || p.Waiting)
                return "";
            if (p.Countdown >= 0f)
                return "<size=120>" + Texts.Get(Texts.Id.Continue) + "<br><size=300>" + (int)p.Countdown + "</size>";
            return Texts.Get(Texts.Id.GameOver);
        }

        public static string GameContinueText()
        {
            if (!GameCounting || GameCountdown < 0f)
                return "";
            return "<size=120>" + Texts.Get(Texts.Id.Continue) + "<br><size=300>" + (int)GameCountdown + "</size>";
        }

        // Every frame (MP_ApplicationManager.Update's prefix).
        internal static void Tick()
        {
            float dt = U.DeltaTime;
            // a press not taken by the next frame is dropped (no shot queued in a menu)
            foreach (Player p in Players)
            {
                for (int b = 0; b < p.Pressed.Length; b++)
                    p.Pressed[b] = false;
            }
            ReadInputs();
            bool cutscene = Game.Get<bool>(null, "IsCutsceneActive", Game.T("HD_Cutscene"));
            if (!cutscene)
            {
                foreach (Player p in Players)
                {
                    if (!p.Counting)
                        continue;
                    p.Countdown -= dt;
                    // GAME OVER shown 3 s, then the player waits for a start
                    if (p.Countdown <= -3f)
                    {
                        p.StopCountdown();
                        p.Waiting = true;
                    }
                }
                if (GameCounting)
                    GameCountdown -= dt;
            }
            lampClock += dt;
            Coroutines.Tick();
            WriteOutputs();
        }

        private static void ReadInputs()
        {
            // start: 1 / 2, coin: 5 (the payload's posted keys)
            for (int i = 0; i < 2; i++)
            {
                if (U.KeyDown(49 + i))
                    SetButton(i, Button.Start, true);
                if (U.KeyUp(49 + i))
                    SetButton(i, Button.Start, false);
            }
            if (U.KeyDown(53) && Credits < 99)
            {
                object loader = Game.Get(null, "Instance", Game.T("MP_LevelLoader"));
                if (!Game.Alive(loader) || !Game.Get<bool>(loader, "IsLoadingScreenVisible"))
                {
                    Credits++;
                    // a coin restarts the continue countdowns
                    foreach (Player p in Players)
                    {
                        if (p.Counting && p.Countdown >= 0f)
                            p.Countdown = Config.ContinueSeconds;
                    }
                    if (GameCounting)
                        GameCountdown = Config.ContinueSeconds;
                    U.Sound("event:/UI/UI_achievementUnlocked");
                }
            }
            if (block == IntPtr.Zero)
                return;
            // per player: aim x, y (floats: Unity's screen pixels, y from the bottom), then the
            // triggers (16, 17) and the reloads (18, 19)
            for (int i = 0; i < 2; i++)
            {
                Players[i].X = BitConverter.ToSingle(BitConverter.GetBytes(Marshal.ReadInt32(block, 8 * i)), 0);
                Players[i].Y = BitConverter.ToSingle(BitConverter.GetBytes(Marshal.ReadInt32(block, 8 * i + 4)), 0);
                SetButton(i, Button.Trigger, Marshal.ReadByte(block, 16 + i) != 0);
                SetButton(i, Button.Reload, Marshal.ReadByte(block, 18 + i) != 0);
            }
        }

        // The outputs, after the inputs (32 on): start lamps 32/33, lives 34/35, ammo 36/37,
        // recoil 38/39 and damage 40/41 (pulses: set by their hooks, cleared by the payload),
        // credits 42.
        public const int Outputs = 32;
        public const int RecoilOutput = Outputs + 6;
        public const int DamageOutput = Outputs + 8;

        private static void WriteOutputs()
        {
            if (block == IntPtr.Zero)
                return;
            bool blink = ((int)(lampClock * 2f) & 1) == 0;
            object loader = Game.Get(null, "Instance", Game.T("MP_LevelLoader"));
            bool loading = Game.Alive(loader) && Game.Get<bool>(loader, "IsLoadingScreenVisible");
            for (int i = 0; i < 2; i++)
            {
                byte life = 0, ammo = 0;
                object hp = Hooks.GamePlayer(i);
                bool canJoin = Players[i].Waiting;
                if (hp != null)
                {
                    object health = Game.Get(hp, "HealthScript");
                    int current = health == null ? 0 : Game.Get<int>(health, "HealthCurrent");
                    if (current > 0)
                    {
                        life = (byte)(current >> 1);
                        object holder = Game.Get(hp, "WeaponHolder");
                        object weapon = Game.Alive(holder) ? Game.Get(holder, "CurrentWeapon") : null;
                        int a = Game.Alive(weapon) ? Game.Get<int>(weapon, "Ammo") : 0;
                        ammo = (byte)Math.Max(0, Math.Min(255, a));
                    }
                    if (!Players[i].Waiting && (bool)Game.Call(hp, "CanBeRevived"))
                        canJoin = true;
                }
                bool lamp = blink && canJoin && !LampsOff && !loading;
                Marshal.WriteByte(block, Outputs + i, (byte)(lamp ? 1 : 0));
                Marshal.WriteByte(block, Outputs + 2 + i, life);
                Marshal.WriteByte(block, Outputs + 4 + i, ammo);
            }
            Marshal.WriteByte(block, Outputs + 10, (byte)(Config.Freeplay ? 0 : Credits));
        }

        public static void Pulse(int output)
        {
            if (block != IntPtr.Zero)
                Marshal.WriteByte(block, output, 1);
        }
    }
}
